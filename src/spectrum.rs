// SPDX-License-Identifier: GPL-3.0-or-later
//! Real-time 16-band logarithmic FFT spectrum analyzer (pure Rust, lock-free reads for HUD).

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering};

pub const BAND_COUNT: usize = 16;
const FFT_SIZE: usize = 512;
const SAMPLE_RATE: f32 = 48_000.0;

/// Frequency edges (Hz) for 16 logarithmically spaced visual bands (45 Hz -> 16 kHz).
const BAND_EDGES_HZ: [f32; BAND_COUNT + 1] = [
    45.0, 70.0, 105.0, 155.0, 230.0, 340.0, 500.0, 740.0, 1100.0, 1600.0, 2350.0, 3450.0, 5000.0,
    7200.0, 10200.0, 13200.0, 16500.0,
];

/// Lock-free shared spectrum bars (`0.0..=1.0`) readable directly from the HUD overlay thread.
pub struct SharedSpectrum {
    bars: [AtomicU32; BAND_COUNT],
}

impl SharedSpectrum {
    pub const fn new() -> Self {
        Self {
            bars: [const { AtomicU32::new(0) }; BAND_COUNT],
        }
    }

    pub fn publish(&self, values: &[f32; BAND_COUNT]) {
        for (slot, &v) in self.bars.iter().zip(values) {
            slot.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn read(&self) -> [f32; BAND_COUNT] {
        std::array::from_fn(|i| f32::from_bits(self.bars[i].load(Ordering::Relaxed)))
    }
}

pub static LIVE_SPECTRUM: SharedSpectrum = SharedSpectrum::new();

pub struct SpectrumAnalyzer {
    ring: [f32; FFT_SIZE],
    write_pos: usize,
    filled: usize,
    window: [f32; FFT_SIZE],
    re: [f32; FFT_SIZE],
    im: [f32; FFT_SIZE],
    smoothed: [f32; BAND_COUNT],
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let window = std::array::from_fn(|i| {
            0.5 * (1.0 - (TAU * i as f32 / (FFT_SIZE - 1) as f32).cos())
        });
        Self {
            ring: [0.0; FFT_SIZE],
            write_pos: 0,
            filled: 0,
            window,
            re: [0.0; FFT_SIZE],
            im: [0.0; FFT_SIZE],
            smoothed: [0.0; BAND_COUNT],
        }
    }

    /// Feeds interleaved stereo 48 kHz f32 PCM and updates `LIVE_SPECTRUM`.
    pub fn push_stereo(&mut self, stereo: &[f32]) {
        let mut updated = false;
        for &[l, r] in stereo.as_chunks::<2>().0 {
            let mono = 0.5 * (l + r);
            self.ring[self.write_pos] = if mono.is_finite() { mono } else { 0.0 };
            self.write_pos = (self.write_pos + 1) % FFT_SIZE;
            self.filled += 1;
            if self.filled >= FFT_SIZE / 2 {
                self.filled = 0;
                self.compute_bands();
                updated = true;
            }
        }
        if updated {
            LIVE_SPECTRUM.publish(&self.smoothed);
        }
    }

    /// Smoothly decays bars toward zero when paused or silent.
    pub fn decay(&mut self) {
        let mut any = false;
        for b in &mut self.smoothed {
            *b *= 0.80;
            if *b < 0.005 {
                *b = 0.0;
            } else {
                any = true;
            }
        }
        if any || self.smoothed.iter().all(|&v| v == 0.0) {
            LIVE_SPECTRUM.publish(&self.smoothed);
        }
    }

    #[cfg(test)]
    pub fn bars(&self) -> [f32; BAND_COUNT] {
        self.smoothed
    }

    fn compute_bands(&mut self) {
        for i in 0..FFT_SIZE {
            let idx = (self.write_pos + i) % FFT_SIZE;
            self.re[i] = self.ring[idx] * self.window[i];
            self.im[i] = 0.0;
        }
        fft_in_place(&mut self.re, &mut self.im);

        let bin_hz = SAMPLE_RATE / FFT_SIZE as f32;
        let max_bin = FFT_SIZE / 2 - 1;
        let norm = 2.0 / (FFT_SIZE as f32 * 0.5); // compensate Hann window coherent gain

        for b in 0..BAND_COUNT {
            let lo = ((BAND_EDGES_HZ[b] / bin_hz).floor() as usize).clamp(1, max_bin);
            let hi = ((BAND_EDGES_HZ[b + 1] / bin_hz).ceil() as usize).clamp(lo, max_bin);

            let mut peak = 0.0f32;
            for k in lo..=hi {
                let mag = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt() * norm;
                if mag > peak {
                    peak = mag;
                }
            }
            // Slight perceptual tilt (+3 dB/octave toward highs) so vocals/hats shine visually.
            let tilt = 1.0 + (b as f32 / BAND_COUNT as f32) * 1.4;
            let db = 20.0 * (peak * tilt).max(1e-6).log10();
            let target = ((db + 52.0) / 46.0).clamp(0.0, 1.0);

            let cur = self.smoothed[b];
            self.smoothed[b] = if target > cur {
                cur + (target - cur) * 0.65 // fast attack
            } else {
                cur + (target - cur) * 0.22 // smooth decay
            };
        }
    }
}

fn fft_in_place(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len >> 1;
        let angle = -TAU / len as f32;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        let mut i = 0;
        while i < FFT_SIZE {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..half {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + half] * w_re - im[i + k + half] * w_im;
                let v_im = re[i + k + half] * w_im + im[i + k + half] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + half] = u_re - v_re;
                im[i + k + half] = u_im - v_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
            i += len;
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_440hz_tone_in_expected_band_and_decays_to_zero() {
        let mut an = SpectrumAnalyzer::new();
        let mut tone = Vec::with_capacity(2048 * 2);
        for i in 0..2048 {
            let s = (i as f32 * 440.0 * TAU / SAMPLE_RATE).sin() * 0.7;
            tone.push(s);
            tone.push(s);
        }
        an.push_stereo(&tone);
        let bars = an.bars();
        // Band 5 covers 340..500 Hz
        let max_idx = bars
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert!((5..=6).contains(&max_idx), "unexpected peak band {max_idx}: {bars:?}");
        assert!(bars[max_idx] > 0.5);

        for _ in 0..40 {
            an.decay();
        }
        assert!(an.bars().iter().all(|&v| v == 0.0));
    }
}
