// SPDX-License-Identifier: GPL-3.0-or-later
//! Automatic loudness leveling (ReplayGain tags + ITU-R BS.1770 / EBU R128 K-weighted LUFS
//! measurement with persistent on-disk cache in `<data_dir>/loudness_cache_v2.toml`).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use lofty::file::TaggedFileExt;
use lofty::tag::ItemKey;
use serde::{Deserialize, Serialize};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Target integrated loudness matching Lafy Music's default (`level_target = -12 LUFS`).
pub const TARGET_LUFS: f32 = -12.0;
const MIN_GAIN_DB: f32 = -12.0;
const MAX_GAIN_DB: f32 = 9.0;
/// Cap loudness scan at 45s of decoded audio per uncached track so analysis stays fast (~25 ms).
const MAX_SCAN_SECONDS: f64 = 45.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedTrack {
    size: u64,
    mtime: u64,
    lufs: f32,
}

#[derive(Default, Serialize, Deserialize)]
pub struct LoudnessCache {
    #[serde(default)]
    entries: BTreeMap<String, CachedTrack>,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    dirty: bool,
}

impl LoudnessCache {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("loudness_cache_v2.toml");
        let mut cache = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| toml::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        cache.path = path;
        cache.dirty = false;
        cache
    }

    pub fn save_if_dirty(&mut self) {
        if !self.dirty || self.path.as_os_str().is_empty() {
            return;
        }
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(raw) = toml::to_string(&self) {
            let tmp = self.path.with_extension("toml.tmp");
            if fs::write(&tmp, raw).is_ok() && fs::rename(&tmp, &self.path).is_ok() {
                self.dirty = false;
            }
        }
    }

    /// Fast non-blocking lookup: checks ReplayGain tags and the on-disk LUFS cache without
    /// decoding the file. Returns `None` on a cache miss so playback can start immediately while
    /// a background thread measures the track.
    pub fn lookup_fast(&self, track_path: &Path) -> Option<(f32, f32)> {
        if let Some(rg_db) = read_replaygain_db(track_path) {
            let gain_db = (rg_db + (TARGET_LUFS + 18.0)).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            return Some((db_to_linear(gain_db), TARGET_LUFS - gain_db));
        }
        let key = track_path.to_string_lossy();
        let (size, mtime) = file_signature(track_path)?;
        let hit = self.entries.get(key.as_ref())?;
        if hit.size == size && hit.mtime == mtime && hit.lufs.is_finite() {
            return Some((lufs_to_linear(hit.lufs), hit.lufs));
        }
        None
    }

    /// Inserts a newly measured LUFS value into the cache and persists it atomically.
    pub fn record_measurement(&mut self, track_path: &Path, lufs: f32) -> f32 {
        if lufs.is_finite()
            && let Some((size, mtime)) = file_signature(track_path)
        {
            let key = track_path.to_string_lossy().into_owned();
            self.entries.insert(key, CachedTrack { size, mtime, lufs });
            self.dirty = true;
            self.save_if_dirty();
        }
        lufs_to_linear(lufs)
    }

    /// Synchronous convenience helper (used in unit tests).
    #[cfg(test)]
    pub fn gain_for_track(&mut self, track_path: &Path) -> (f32, Option<f32>) {
        if let Some((gain, lufs)) = self.lookup_fast(track_path) {
            return (gain, Some(lufs));
        }
        if let Some(lufs) = measure_track_lufs(track_path) {
            let gain = self.record_measurement(track_path, lufs);
            return (gain, Some(lufs));
        }
        (1.0, None)
    }
}

pub fn lufs_to_linear(measured_lufs: f32) -> f32 {
    if !measured_lufs.is_finite() || measured_lufs < -65.0 {
        return 1.0;
    }
    let gain_db = (TARGET_LUFS - measured_lufs).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
    db_to_linear(gain_db)
}

pub fn db_to_linear(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

fn file_signature(path: &Path) -> Option<(u64, u64)> {
    let md = fs::metadata(path).ok()?;
    let mtime = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some((md.len(), mtime))
}

fn read_replaygain_db(path: &Path) -> Option<f32> {
    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    for key in [ItemKey::ReplayGainTrackGain, ItemKey::ReplayGainAlbumGain] {
        if let Some(raw) = tag.get_string(&key)
            && let Some(db) = parse_db_string(raw)
        {
            return Some(db);
        }
    }
    None
}

fn parse_db_string(raw: &str) -> Option<f32> {
    let trimmed = raw
        .trim()
        .trim_end_matches("dB")
        .trim_end_matches("db")
        .trim_end_matches("DB")
        .trim();
    let v = trimmed.parse::<f32>().ok()?;
    (v.is_finite() && (-30.0..=30.0).contains(&v)).then_some(v)
}

/// Direct Form II Transposed biquad filter used for ITU-R BS.1770 K-weighting.
#[derive(Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    #[inline]
    fn step(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    /// Stage 1: ITU-R BS.1770-4 pre-filter high-shelf (+4 dB @ ~1681.97 Hz) computed for `fs`.
    fn k_shelf(fs: f64) -> Self {
        let db = 3.999_843_853_973_347;
        let f0 = 1_681.974_450_955_533;
        let q = 0.707_175_236_955_419_6;
        let k = (std::f64::consts::PI * f0 / fs).tan();
        let vh = 10.0f64.powf(db / 20.0);
        let vb = vh.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        Self {
            b0: (vh + vb * k / q + k * k) / a0,
            b1: 2.0 * (k * k - vh) / a0,
            b2: (vh - vb * k / q + k * k) / a0,
            a1: 2.0 * (k * k - 1.0) / a0,
            a2: (1.0 - k / q + k * k) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Stage 2: ITU-R BS.1770-4 RLB high-pass filter (~38.14 Hz) computed for `fs`.
    fn k_highpass(fs: f64) -> Self {
        let f0 = 38.135_470_876_024_44;
        let q = 0.500_327_037_323_877_3;
        let k = (std::f64::consts::PI * f0 / fs).tan();
        let a0 = 1.0 + k / q + k * k;
        Self {
            b0: 1.0 / a0,
            b1: -2.0 / a0,
            b2: 1.0 / a0,
            a1: 2.0 * (k * k - 1.0) / a0,
            a2: (1.0 - k / q + k * k) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }
}

/// Computes ITU-R BS.1770-4 gated integrated loudness (LUFS) from stereo f32 blocks.
pub struct LufsMeter {
    sample_rate: u32,
    block_frames: usize,
    recent: std::collections::VecDeque<f64>,
    shelf: [Biquad; 2],
    hp: [Biquad; 2],
    acc_sq: [f64; 2],
    acc_frames: usize,
    block_energies: Vec<f64>,
}

impl LufsMeter {
    pub fn new(sample_rate: u32) -> Self {
        let fs = sample_rate.max(8_000) as f64;
        let block_frames = ((fs * 0.1).round() as usize).max(1); // 100 ms hop, four hops = 400 ms
        Self {
            sample_rate,
            block_frames,
            recent: std::collections::VecDeque::with_capacity(4),
            shelf: [Biquad::k_shelf(fs), Biquad::k_shelf(fs)],
            hp: [Biquad::k_highpass(fs), Biquad::k_highpass(fs)],
            acc_sq: [0.0; 2],
            acc_frames: 0,
            block_energies: Vec::new(),
        }
    }

    pub fn push_stereo(&mut self, stereo: &[f32]) {
        for &[l, r] in stereo.as_chunks::<2>().0 {
            let fl = self.hp[0].step(self.shelf[0].step(if l.is_finite() { l as f64 } else { 0.0 }));
            let fr = self.hp[1].step(self.shelf[1].step(if r.is_finite() { r as f64 } else { 0.0 }));
            self.acc_sq[0] += fl * fl;
            self.acc_sq[1] += fr * fr;
            self.acc_frames += 1;

            if self.acc_frames >= self.block_frames {
                let z_l = self.acc_sq[0] / self.acc_frames as f64;
                let z_r = self.acc_sq[1] / self.acc_frames as f64;
                if self.recent.len() == 4 { self.recent.pop_front(); }
                self.recent.push_back(z_l + z_r);
                if self.recent.len() == 4 { self.block_energies.push(self.recent.iter().sum::<f64>() / 4.0); }
                self.acc_sq = [0.0; 2];
                self.acc_frames = 0;
            }
        }
    }

    pub fn integrated_lufs(&self) -> Option<f32> {
        let mut energies = self.block_energies.clone();
        if energies.is_empty() {
            let frames = self.recent.len() * self.block_frames + self.acc_frames;
            if frames > self.sample_rate as usize / 20 {
                let sum = self.recent.iter().sum::<f64>() * self.block_frames as f64 + self.acc_sq[0] + self.acc_sq[1];
                energies.push(sum / frames as f64);
            }
        }
        if energies.is_empty() {
            return None;
        }

        // Absolute gate: -70 LUFS -> energy threshold = 10^((-70 + 0.691) / 10)
        let abs_thresh = 10.0f64.powf((-70.0 + 0.691) / 10.0);
        let above_abs: Vec<f64> = energies.into_iter().filter(|&e| e > abs_thresh).collect();
        if above_abs.is_empty() {
            return None;
        }

        let mean_abs = above_abs.iter().sum::<f64>() / above_abs.len() as f64;
        let l_abs = -0.691 + 10.0 * mean_abs.log10();

        // Relative gate: -10 dB below ungated average
        let rel_thresh = 10.0f64.powf((l_abs - 10.0 + 0.691) / 10.0);
        let above_rel: Vec<f64> = above_abs.into_iter().filter(|&e| e > rel_thresh).collect();
        if above_rel.is_empty() {
            return Some(l_abs as f32);
        }

        let mean_rel = above_rel.iter().sum::<f64>() / above_rel.len() as f64;
        let lufs = -0.691 + 10.0 * mean_rel.log10();
        lufs.is_finite().then_some(lufs as f32)
    }
}

#[cfg(test)]
pub fn measure_track_lufs(path: &Path) -> Option<f32> {
    measure_track_lufs_until(path, &std::sync::atomic::AtomicBool::new(false))
}

pub fn measure_track_lufs_until(path: &Path, stop: &std::sync::atomic::AtomicBool) -> Option<f32> {
    let file = File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?;

    let audio_track = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)?;
    let track_id = audio_track.id;
    let sample_rate = audio_track.codec_params.sample_rate.unwrap_or(48_000);
    let mut decoder = symphonia::default::get_codecs()
        .make(&audio_track.codec_params, &DecoderOptions::default())
        .ok()?;

    let mut meter = LufsMeter::new(sample_rate);
    let max_frames = (sample_rate as f64 * MAX_SCAN_SECONDS) as usize;
    let mut scanned = 0usize;
    let mut stereo = Vec::new();

    while scanned < max_frames {
        if stop.load(std::sync::atomic::Ordering::Acquire) { return None; }
        let packet = match probed.format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let Ok(decoded) = decoder.decode(&packet) else {
            continue;
        };
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let mut sbuf = SampleBuffer::<f32>::new(frames as u64, spec);
        sbuf.copy_interleaved_ref(decoded);
        let src = sbuf.samples();
        stereo.clear();
        if ch == 2 {
            stereo.extend_from_slice(src);
        } else if ch == 1 {
            for &s in src {
                stereo.push(s);
                stereo.push(s);
            }
        } else {
            for f in src.chunks_exact(ch) {
                stereo.push(f[0]);
                stereo.push(f[1]);
            }
        }
        meter.push_stereo(&stereo);
        scanned += frames;
    }

    meter.integrated_lufs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn measures_1khz_sine_near_reference_lufs_and_parses_replaygain() {
        assert_eq!(parse_db_string("-6.50 dB"), Some(-6.5));
        assert_eq!(parse_db_string("+2.25 db"), Some(2.25));

        // 0 dBFS stereo 1 kHz sine has ITU-R BS.1770 loudness ~ -0.69 + 0 = ~ -0.7 LUFS;
        // at -12 dBFS amplitude (0.251), integrated loudness should land near -12.0 LUFS.
        let mut meter = LufsMeter::new(48_000);
        let amp = db_to_linear(-12.0);
        let mut buf = Vec::with_capacity(48_000 * 2);
        for i in 0..48_000 {
            let s = (i as f32 * 1000.0 * TAU / 48_000.0).sin() * amp;
            buf.push(s);
            buf.push(s);
        }
        meter.push_stereo(&buf);
        let lufs = meter.integrated_lufs().unwrap();
        assert!((-13.5..=-10.5).contains(&lufs), "expected ~-12 LUFS, got {lufs}");
        let gain = lufs_to_linear(lufs);
        assert!((0.85..=1.20).contains(&gain), "expected near-unity gain, got {gain}");
    }
}
