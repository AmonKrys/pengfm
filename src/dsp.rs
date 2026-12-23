// SPDX-License-Identifier: GPL-3.0-or-later
//! Real-time 48 kHz stereo car-acoustics DSP: exterior door/glass low-pass muffling (2x oversampled
//! Chamberlin SVF), distance attenuation, and equal-power 3D stereo panning.

use std::f32::consts::PI;

use crate::player::OUTPUT_RATE;

/// Spatial/acoustic target calculated on the script thread from live vehicle & camera coordinates.
#[derive(Clone, Copy, Debug)]
pub struct AcousticParams {
    /// `false` = inside car (full-range stereo); `true` = outside car (muffled 3D spatial).
    pub exterior: bool,
    /// Linear distance attenuation (`0.0..=1.0`).
    pub distance_gain: f32,
    /// Stereo pan in `-1.0` (full left) .. `+1.0` (full right).
    pub pan: f32,
    /// Low-pass cutoff frequency in Hz (ignored when `exterior == false`).
    pub cutoff_hz: f32,
}

impl Default for AcousticParams {
    fn default() -> Self {
        Self::interior()
    }
}

impl AcousticParams {
    pub const fn interior() -> Self {
        Self {
            exterior: false,
            distance_gain: 1.0,
            pan: 0.0,
            cutoff_hz: 20_000.0,
        }
    }

    /// Computes realistic outside-car acoustic parameters from listener/camera and vehicle coords.
    pub fn from_3d(
        camera_pos: [f32; 3],
        camera_right: [f32; 3],
        vehicle_pos: [f32; 3],
    ) -> Self {
        let dx = vehicle_pos[0] - camera_pos[0];
        let dy = vehicle_pos[1] - camera_pos[1];
        let dz = vehicle_pos[2] - camera_pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();

        const NEAR_M: f32 = 2.5;
        const FAR_M: f32 = 28.0;
        if !dist.is_finite() || dist >= FAR_M {
            return Self {
                exterior: true,
                distance_gain: 0.0,
                pan: 0.0,
                cutoff_hz: 550.0,
            };
        }

        // Smooth inverse-distance rolloff from 0.65 right next to the closed door down to 0 at 28m.
        let norm = ((dist - NEAR_M) / (FAR_M - NEAR_M)).clamp(0.0, 1.0);
        let distance_gain = 0.65 * (1.0 - norm) * (1.0 - norm * 0.65);

        // Stereo panning from camera's right vector.
        let pan = if dist > 0.25 {
            let rx = camera_right[0];
            let ry = camera_right[1];
            let rz = camera_right[2];
            let rlen = (rx * rx + ry * ry + rz * rz).sqrt();
            if rlen > 1e-4 {
                ((dx * rx + dy * ry + dz * rz) / (dist * rlen)).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        } else {
            0.0
        };

        // Door/glass muffling: ~950 Hz right beside the vehicle, darkening toward ~520 Hz at distance.
        let cutoff_hz = 950.0 - 430.0 * norm;

        Self {
            exterior: true,
            distance_gain: distance_gain.clamp(0.0, 0.70),
            pan,
            cutoff_hz,
        }
    }
}

/// Per-channel Cytomic TPT/ZDF 2nd-order Butterworth State Variable Filter (unconditionally
/// stable at any cutoff frequency and immune to rapid cutoff modulation).
#[derive(Clone, Copy, Default)]
struct SvfChannel {
    ic1eq: f32,
    ic2eq: f32,
}

impl SvfChannel {
    #[inline]
    fn step(&mut self, input: f32, a1: f32, a2: f32, a3: f32) -> f32 {
        let v3 = input - self.ic2eq;
        let v1 = a1 * self.ic1eq + a2 * v3;
        let v2 = self.ic2eq + a2 * self.ic1eq + a3 * v3;
        self.ic1eq = 2.0 * v1 - self.ic1eq;
        self.ic2eq = 2.0 * v2 - self.ic2eq;
        v2
    }

    fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }
}

/// Stateful stereo acoustics processor with click-free smoothing between interior & exterior states.
pub struct AcousticProcessor {
    left: SvfChannel,
    right: SvfChannel,
    wet_mix: f32,
    cutoff_hz: f32,
    pan_l: f32,
    pan_r: f32,
    dist_gain: f32,
}

impl AcousticProcessor {
    pub fn new() -> Self {
        Self {
            left: SvfChannel::default(),
            right: SvfChannel::default(),
            wet_mix: 0.0,
            cutoff_hz: 12_000.0,
            pan_l: 1.0,
            pan_r: 1.0,
            dist_gain: 1.0,
        }
    }

    pub fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
    }

    /// Processes interleaved 48 kHz stereo `f32` samples in-place.
    pub fn process(&mut self, stereo: &mut [f32], target: AcousticParams) {
        let target_wet = if target.exterior { 1.0 } else { 0.0 };
        let target_cutoff = if target.exterior {
            target.cutoff_hz.clamp(250.0, 12_000.0)
        } else {
            16_000.0
        };
        let target_dist = if target.exterior {
            target.distance_gain.clamp(0.0, 1.0)
        } else {
            1.0
        };

        // Equal-power stereo pan law; inside the car keep pure L=1, R=1.
        let (target_pan_l, target_pan_r) = if target.exterior {
            let angle = (target.pan.clamp(-1.0, 1.0) + 1.0) * 0.25 * PI; // 0..PI/2
            // Preserve slight crossfeed so the far ear still hears reflections (never hard-dead).
            let l = angle.cos() * 0.85 + 0.15;
            let r = angle.sin() * 0.85 + 0.15;
            (l, r)
        } else {
            (1.0, 1.0)
        };

        // Fast-path bypass when settled cleanly in interior mode.
        if !target.exterior
            && self.wet_mix < 0.001
            && (self.dist_gain - 1.0).abs() < 0.001
            && (self.pan_l - 1.0).abs() < 0.001
            && (self.pan_r - 1.0).abs() < 0.001
        {
            self.wet_mix = 0.0;
            self.dist_gain = 1.0;
            self.pan_l = 1.0;
            self.pan_r = 1.0;
            return;
        }

        // Smooth parameter changes (~40 ms time constant at 48 kHz) to prevent clicks/zipper noise.
        let smooth = 1.0 / (OUTPUT_RATE as f32 * 0.04);

        for frame in stereo.as_chunks_mut::<2>().0 {
            self.wet_mix += (target_wet - self.wet_mix) * smooth;
            self.cutoff_hz += (target_cutoff - self.cutoff_hz) * smooth;
            self.dist_gain += (target_dist - self.dist_gain) * smooth;
            self.pan_l += (target_pan_l - self.pan_l) * smooth;
            self.pan_r += (target_pan_r - self.pan_r) * smooth;

            const K: f32 = std::f32::consts::SQRT_2;
            let g = (PI * self.cutoff_hz.clamp(200.0, 18_000.0) / OUTPUT_RATE as f32).tan();
            let a1 = 1.0 / (1.0 + g * (g + K));
            let a2 = g * a1;
            let a3 = g * a2;

            let in_l = if frame[0].is_finite() { frame[0] } else { 0.0 };
            let in_r = if frame[1].is_finite() { frame[1] } else { 0.0 };

            // Collapse stereo slightly toward mono when outside (point-source vehicle).
            let mono = 0.5 * (in_l + in_r);
            let src_l = in_l * (1.0 - 0.65 * self.wet_mix) + mono * (0.65 * self.wet_mix);
            let src_r = in_r * (1.0 - 0.65 * self.wet_mix) + mono * (0.65 * self.wet_mix);

            let filt_l = self.left.step(src_l, a1, a2, a3);
            let filt_r = self.right.step(src_r, a1, a2, a3);

            let out_l = (in_l * (1.0 - self.wet_mix) + filt_l * self.wet_mix)
                * self.dist_gain
                * self.pan_l;
            let out_r = (in_r * (1.0 - self.wet_mix) + filt_r * self.wet_mix)
                * self.dist_gain
                * self.pan_r;

            frame[0] = out_l;
            frame[1] = out_r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn exterior_muffles_high_frequencies_and_pans_right() {
        let params = AcousticParams::from_3d([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [6.0, 0.0, 0.0]);
        assert!(params.exterior);
        assert!(params.distance_gain > 0.3 && params.distance_gain < 0.7);
        assert!((params.pan - 1.0).abs() < 1e-4);
        assert!(params.cutoff_hz < 1000.0);

        let mut dsp = AcousticProcessor::new();
        // Feed a 6 kHz tone for 150 ms so filter & smoothers settle.
        let mut buf = Vec::with_capacity(7200 * 2);
        for i in 0..7200 {
            let s = (i as f32 * 6000.0 * TAU / OUTPUT_RATE as f32).sin() * 0.8;
            buf.push(s);
            buf.push(s);
        }
        dsp.process(&mut buf, params);

        let tail = &buf[buf.len() - 2000..];
        let rms_l = (tail.iter().step_by(2).map(|v| v * v).sum::<f32>() / 1000.0).sqrt();
        let rms_r = (tail.iter().skip(1).step_by(2).map(|v| v * v).sum::<f32>() / 1000.0).sqrt();
        // Heavily attenuated 6 kHz through ~880 Hz LPF, and louder on the right ear.
        assert!(rms_r < 0.08, "6kHz should be muffled, got {rms_r}");
        assert!(rms_r > rms_l * 3.0, "expected strong right pan: L={rms_l} R={rms_r}");
    }

    #[test]
    fn beyond_far_distance_silences_cleanly() {
        let params = AcousticParams::from_3d([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [35.0, 0.0, 0.0]);
        assert_eq!(params.distance_gain, 0.0);
    }
}
