// SPDX-License-Identifier: GPL-3.0-or-later
//! Dedicated background local audio decoder (`symphonia`) streaming 48 kHz stereo f32 to PengVIn.
//!
//! Features: ALAC/FLAC/MP3/WAV/OGG/AAC decoding, automatic ReplayGain + EBU R128 LUFS leveling
//! with on-disk cache, real-time 3D exterior car-acoustics DSP, pause monitoring, +/-10s seeking,
//! track jumping, subfolder playlists, repeat-one, and 16-band live FFT spectrum.

use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pengvin_mod::{Host, LogLevel};
use pengvin_mod::audio::Audio;
use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::diagnostics::Diagnostics;
use crate::session::Resume;
use crate::dsp::{AcousticParams, AcousticProcessor};
use crate::library::{LibraryIndex, Playlist, Track};
#[cfg(test)]
use crate::library::scan_folder;
use crate::loudness::{LoudnessCache, measure_track_lufs_until};
use crate::mem::{TitleServices, now_ns};
use crate::spectrum::SpectrumAnalyzer;

pub const OUTPUT_RATE: u32 = 48_000;
pub const OUTPUT_CHANNELS: u16 = 2;
const TARGET_BUFFER_FRAMES: usize = 7_200; // 150 ms at 48 kHz

#[derive(Clone, Debug)]
pub struct PlaybackSnapshot {
    pub title: String,
    pub artist: String,
    pub format_badge: String,
    pub measured_lufs: Option<f32>,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub track_count: usize,
    pub track_revision: u64,
    pub track_changed_at_ns: u64,
    pub cover_bytes: Option<Arc<[u8]>>,
    pub playing: bool,
    pub user_paused: bool,
    pub shuffle: bool,
    pub repeat_one: bool,
    pub active_folder: Option<String>,
    pub can_cycle_source: bool,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            format_badge: String::new(),
            measured_lufs: None,
            position_secs: 0.0,
            duration_secs: 0.0,
            track_count: 0,
            track_revision: 0,
            track_changed_at_ns: 0,
            cover_bytes: None,
            playing: false,
            user_paused: false,
            shuffle: true,
            repeat_one: false,
            active_folder: None,
            can_cycle_source: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioState {
    pub should_play: bool,
    /// Full desired gain (`0.0..=2.0`); `> 1.0` is applied safely in PCM.
    pub target_gain: f32,
    pub auto_level: bool,
    pub radio_clock: bool,
    pub acoustics: AcousticParams,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport { Next, Previous, TogglePause }
impl Transport {
    pub fn label(self) -> &'static str { match self { Self::Next => "next", Self::Previous => "previous", Self::TogglePause => "pause_toggle" } }
}

enum Command {
    LoadInitial {
        music_dir: PathBuf,
        recursive: bool,
        shuffle: bool,
        repeat_one: bool,
    },
    Transport(Transport, &'static str),
    TraceControl(&'static str, &'static str, &'static str),
    CycleSource,
    SeekDelta(f64),
    SetShuffle(bool),
    SetRepeatOne(bool),
    SetFolderFilter(Option<String>),
    Reload {
        music_dir: PathBuf,
        recursive: bool,
    },
    ScanComplete(ScanResult),
    Shutdown,
}

struct ScanJob { generation: u64, root: PathBuf, recursive: bool, manual: bool }
struct ScanResult { job: ScanJob, tracks: Result<(Vec<Track>, bool), String> }

pub struct PlayerHandle {
    tx: mpsc::Sender<Command>,
    audio_state: Arc<Mutex<AudioState>>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl PlayerHandle {
    pub fn spawn(host: Host, services: TitleServices, data_dir: PathBuf) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let audio_state = Arc::new(Mutex::new(AudioState::default()));
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let stop = Arc::new(AtomicBool::new(false));

        let worker_state = Arc::clone(&audio_state);
        let worker_snap = Arc::clone(&snapshot);
        let worker_stop = Arc::clone(&stop);

        let join = thread::Builder::new()
            .name("pengfm-player".to_owned())
            .spawn(move || {
                run_worker(
                    host,
                    services,
                    data_dir,
                    rx,
                    worker_state,
                    worker_snap,
                    worker_stop,
                );
            })
            .map_err(|e| format!("PengFM player thread: {e}"))?;

        Ok(Self {
            tx,
            audio_state,
            snapshot,
            stop,
            join: Mutex::new(Some(join)),
        })
    }

    pub fn load_initial(
        &self,
        music_dir: PathBuf,
        recursive: bool,
        shuffle: bool,
        repeat_one: bool,
    ) {
        let _ = self.tx.send(Command::LoadInitial {
            music_dir,
            recursive,
            shuffle,
            repeat_one,
        });
    }

    pub fn update_audio_state(&self, state: AudioState) {
        if let Ok(mut g) = self.audio_state.lock() {
            *g = state;
        }
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn transport(&self, action: Transport, origin: &'static str) -> bool {
        self.tx.send(Command::Transport(action, origin)).is_ok()
    }

    pub fn trace_control(&self, origin: &'static str, action: &'static str, detail: &'static str) {
        let _ = self.tx.send(Command::TraceControl(origin, action, detail));
    }

    pub fn cycle_source(&self) {
        let _ = self.tx.send(Command::CycleSource);
    }

    pub fn seek_delta(&self, delta_secs: f64) {
        let _ = self.tx.send(Command::SeekDelta(delta_secs));
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        let _ = self.tx.send(Command::SetShuffle(shuffle));
    }

    pub fn set_repeat_one(&self, repeat: bool) {
        let _ = self.tx.send(Command::SetRepeatOne(repeat));
    }

    pub fn reload_library(&self, music_dir: PathBuf, recursive: bool) {
        let _ = self.tx.send(Command::Reload {
            music_dir,
            recursive,
        });
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.tx.send(Command::Shutdown);
        if let Ok(mut g) = self.join.lock()
            && let Some(handle) = g.take()
        {
            let _ = handle.join();
        }
    }
}

#[derive(Debug, PartialEq)]
enum SeekTarget { Position(f64), Next }

fn seek_target(position: f64, delta: f64, duration: f64) -> Option<SeekTarget> {
    if !position.is_finite() || !delta.is_finite() || position < 0.0 { return None; }
    let target = position + delta;
    if !target.is_finite() { return None; }
    if delta > 0.0 && duration.is_finite() && duration > 0.0 && target >= duration {
        Some(SeekTarget::Next)
    } else { Some(SeekTarget::Position(target.max(0.0))) }
}

#[cfg(test)]
#[test]
fn seek_crosses_end_without_clamping_forever() {
    assert_eq!(seek_target(95.0, 5.0, 100.0), Some(SeekTarget::Next));
    assert_eq!(seek_target(98.0, 1.0, 100.0), Some(SeekTarget::Position(99.0)));
    assert_eq!(seek_target(99.0, 5.0, 100.0), Some(SeekTarget::Next));
    assert_eq!(seek_target(1.0, -5.0, 100.0), Some(SeekTarget::Position(0.0)));
    assert_eq!(seek_target(0.0, 5.0, 0.0), Some(SeekTarget::Position(5.0)));
    assert_eq!(seek_target(0.0, f64::NAN, 100.0), None);
}

// Stable file identity for a decoder and its asynchronous loudness result.
fn file_revision(path: &std::path::Path) -> Option<(u64, std::time::SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

impl Drop for PlayerHandle {
    fn drop(&mut self) { self.shutdown(); }
}

struct OpenDecoder {
    path: PathBuf,
    revision: Option<(u64, std::time::SystemTime)>,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    duration_secs: f64,
    lufs_gain: f32,
    measured_lufs: Option<f32>,
    needs_lufs_scan: bool,
    resampler: LinearResampler,
    pending_out: Vec<f32>,
    pending_pos: usize,
}

impl OpenDecoder {
    fn open(track: &Track, loudness: &LoudnessCache) -> Result<Self, String> {
        let file = File::open(&track.path).map_err(|e| format!("open failed: {e}"))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = track.path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions {
                    enable_gapless: true,
                    ..Default::default()
                },
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("probe failed: {e}"))?;

        let format = probed.format;
        let audio_track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| "no audio track found".to_owned())?;

        let track_id = audio_track.id;
        let sample_rate = audio_track.codec_params.sample_rate.unwrap_or(OUTPUT_RATE);

        let duration_secs = if track.duration_secs > 0.0 {
            track.duration_secs
        } else if let (Some(n_frames), Some(tb)) = (
            audio_track.codec_params.n_frames,
            audio_track.codec_params.time_base,
        ) {
            let t = tb.calc_time(n_frames);
            t.seconds as f64 + t.frac
        } else {
            0.0
        };

        let decoder = symphonia::default::get_codecs()
            .make(&audio_track.codec_params, &DecoderOptions::default())
            .map_err(|e| format!("decoder init failed: {e}"))?;

        let (lufs_gain, measured_lufs, needs_lufs_scan) = match loudness.lookup_fast(&track.path) {
            Some((gain, lufs)) => (gain, Some(lufs), false),
            None => (1.0, None, true),
        };

        Ok(Self {
            path: track.path.clone(),
            revision: file_revision(&track.path),
            format,
            decoder,
            track_id,
            sample_rate,
            duration_secs,
            lufs_gain,
            measured_lufs,
            needs_lufs_scan,
            resampler: LinearResampler::new(sample_rate, OUTPUT_RATE),
            pending_out: Vec::new(),
            pending_pos: 0,
        })
    }

    fn seek_to(&mut self, secs: f64) -> Result<f64, String> {
        if !secs.is_finite() || secs < 0.0 { return Err("invalid seek position".into()); }
        let clamped = secs.max(0.0);
        let whole = clamped.floor() as u64;
        let frac = (clamped - whole as f64).clamp(0.0, 0.999_999);
        let seeked = self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time: Time::new(whole, frac),
                track_id: Some(self.track_id),
            },
        ).map_err(|e| format!("seek failed: {e}"))?;
        let actual = self.format.tracks().iter().find(|t| t.id == self.track_id)
            .and_then(|t| t.codec_params.time_base)
            .map(|tb| { let t = tb.calc_time(seeked.actual_ts); t.seconds as f64 + t.frac })
            .unwrap_or(clamped);
        self.decoder.reset();
        self.resampler.reset();
        self.pending_out.clear();
        self.pending_pos = 0;
        Ok(actual)
    }

    fn next_chunk(&mut self, max_frames: usize, out: &mut Vec<f32>) -> Result<usize, String> {
        out.clear();
        let want_samples = max_frames * OUTPUT_CHANNELS as usize;

        while out.len() < want_samples {
            if self.pending_pos < self.pending_out.len() {
                let take =
                    (want_samples - out.len()).min(self.pending_out.len() - self.pending_pos);
                out.extend_from_slice(&self.pending_out[self.pending_pos..self.pending_pos + take]);
                self.pending_pos += take;
                continue;
            }

            self.pending_out.clear();
            self.pending_pos = 0;

            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => return Err(format!("packet read failed: {e}")),
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let stereo = to_stereo_f32(&decoded);
                    let spec_rate = decoded.spec().rate;
                    if spec_rate != self.sample_rate && spec_rate > 0 {
                        self.sample_rate = spec_rate;
                        self.resampler.set_input_rate(spec_rate);
                    }
                    self.resampler.process(&stereo, &mut self.pending_out);
                }
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(SymphoniaError::IoError(_)) => break,
                Err(e) => return Err(format!("decode failed: {e}")),
            }
        }

        Ok(out.len() / OUTPUT_CHANNELS as usize)
    }
}

fn to_stereo_f32(buf: &AudioBufferRef<'_>) -> Vec<f32> {
    let spec = *buf.spec();
    let channels = spec.channels.count().max(1);
    let frames = buf.frames();
    if frames == 0 {
        return Vec::new();
    }
    let mut sample_buf = SampleBuffer::<f32>::new(frames as u64, spec);
    sample_buf.copy_interleaved_ref(buf.clone());
    let src = sample_buf.samples();

    if channels == 2 {
        return src.to_vec();
    }
    let mut out = Vec::with_capacity(frames * 2);
    if channels == 1 {
        for &s in src {
            out.push(s);
            out.push(s);
        }
    } else {
        for frame in src.chunks_exact(channels) {
            out.push(frame[0]);
            out.push(frame[1]);
        }
    }
    out
}

fn apply_pcm_gain(samples: &mut [f32], gain: f32) {
    if (gain - 1.0).abs() <= 0.002 {
        for s in samples.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
        return;
    }
    for s in samples.iter_mut() {
        let v = if s.is_finite() { *s * gain } else { 0.0 };
        *s = if v.abs() <= 0.9 {
            v
        } else {
            v.signum() * (0.9 + 0.1 * ((v.abs() - 0.9) * 10.0).tanh())
        };
    }
}

pub struct LinearResampler {
    ratio: f64,
    phase: f64,
    prev: [f32; 2],
    has_prev: bool,
}

impl LinearResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        Self {
            ratio: in_rate.max(1) as f64 / out_rate.max(1) as f64,
            phase: 0.0,
            prev: [0.0, 0.0],
            has_prev: false,
        }
    }

    pub fn set_input_rate(&mut self, in_rate: u32) {
        self.ratio = in_rate.max(1) as f64 / OUTPUT_RATE as f64;
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prev = [0.0, 0.0];
        self.has_prev = false;
    }

    pub fn process(&mut self, stereo_in: &[f32], out: &mut Vec<f32>) {
        let in_frames = stereo_in.len() / 2;
        if in_frames == 0 {
            return;
        }
        if (self.ratio - 1.0).abs() < 1e-6 {
            out.extend_from_slice(&stereo_in[..in_frames * 2]);
            self.prev = [
                stereo_in[(in_frames - 1) * 2],
                stereo_in[(in_frames - 1) * 2 + 1],
            ];
            self.has_prev = true;
            return;
        }

        let mut pos = self.phase;
        while pos < (in_frames as f64) - 1.0 {
            let idx = pos.floor() as isize;
            let frac = (pos - idx as f64) as f32;
            let s0 = if idx < 0 {
                if self.has_prev {
                    self.prev
                } else {
                    [stereo_in[0], stereo_in[1]]
                }
            } else {
                let i = idx as usize;
                [stereo_in[i * 2], stereo_in[i * 2 + 1]]
            };
            let next_i = ((idx + 1).max(0) as usize).min(in_frames - 1);
            let s1 = [stereo_in[next_i * 2], stereo_in[next_i * 2 + 1]];

            out.push(s0[0] + (s1[0] - s0[0]) * frac);
            out.push(s0[1] + (s1[1] - s0[1]) * frac);
            pos += self.ratio;
        }
        self.phase = pos - in_frames as f64;
        self.prev = [
            stereo_in[(in_frames - 1) * 2],
            stereo_in[(in_frames - 1) * 2 + 1],
        ];
        self.has_prev = true;
    }
}

fn seed_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x504E_4746)
}

fn sync_catalog_snapshot(snap: &Arc<Mutex<PlaybackSnapshot>>, playlist: &Playlist) {
    let active_folder = playlist.active_folder().map(str::to_owned);
    if let Ok(mut g) = snap.lock() {
        g.active_folder = active_folder;
        g.track_count = playlist.len();
        g.can_cycle_source = playlist.cycle_source().is_some();
    }
}

fn flush_output(audio: &Audio, stream: &mut Option<u32>, stream_paused: &mut bool, diag: &mut Diagnostics) {
    if let Some(h) = *stream && !audio.stream_flush(h) {
        diag.event("stream_flush_refused", "closing stream before track transition");
        audio.stream_close(h);
        *stream = None;
        *stream_paused = true;
    }
}

fn run_worker(
    host: Host,
    services: TitleServices,
    data_dir: PathBuf,
    rx: mpsc::Receiver<Command>,
    audio_state: Arc<Mutex<AudioState>>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    stop: Arc<AtomicBool>,
) {
    let mut diag = Diagnostics::new(&data_dir, host);
    diag.event("worker_started", "backend=pengvin_stream rate=48000 channels=2");
    let mut resume = match Resume::load(&data_dir) {
        Ok(value) => value,
        Err(e) => { diag.event("resume_read_failed", &e); None }
    };
    let mut library_root: Option<PathBuf> = None;
    let jobs = Arc::new(Mutex::new(None::<ScanJob>));
    let scanner_jobs = Arc::clone(&jobs);
    let scanner_stop = Arc::clone(&stop);
    let (scan_tx, scan_rx) = mpsc::channel::<ScanResult>();
    let scan_worker = thread::Builder::new().name("pengfm-index".into()).spawn(move || {
        let mut index = LibraryIndex::default();
        while !scanner_stop.load(Ordering::Acquire) {
            let job = scanner_jobs.lock().ok().and_then(|mut g| g.take());
            if let Some(job) = job {
                let tracks = index.scan(&job.root, job.recursive, &scanner_stop);
                if scan_tx.send(ScanResult { job, tracks }).is_err() { break; }
            } else { thread::sleep(Duration::from_millis(50)); }
        }
    }).ok();
    if scan_worker.is_none() { diag.event("index_unavailable", "could not spawn indexing worker"); }
    let mut scan_generation = 0u64;
    let mut scan_target: Option<(PathBuf, bool)> = None;
    let mut scan_pending = false;
    let mut last_scan = Instant::now();
    let submit_scan = |root: PathBuf, recursive: bool, manual: bool, generation: &mut u64| {
        if scan_worker.is_none() { return false; }
        if let Ok(mut slot) = jobs.lock() {
            *generation = generation.wrapping_add(1);
            *slot = Some(ScanJob { generation: *generation, root, recursive, manual });
            true
        } else { false }
    };
    let mut last_saved: Option<Resume> = None;
    let mut last_save = Instant::now();
    let mut last_status = Instant::now();
    let mut pcm_samples_accepted = 0u64;
    let audio = host.audio();
    let mut stream: Option<u32> = None;
    let mut stream_open_logged = false;
    let mut stalled_since: Option<Instant> = None;

    let mut loudness = LoudnessCache::load(&data_dir);
    let (lufs_req_tx, lufs_req_rx) = mpsc::sync_channel::<PathBuf>(16);
    let (lufs_res_tx, lufs_res_rx) = mpsc::channel::<(PathBuf, Option<(u64, std::time::SystemTime)>, Option<f32>)>();
    let lufs_stop = Arc::clone(&stop);
    let lufs_worker = thread::Builder::new()
        .name("pengfm-lufs".to_owned())
        .spawn(move || {
            while let Ok(mut path) = lufs_req_rx.recv() {
                // Coalesce rapid track skips so only the latest requested track is measured.
                while let Ok(newer) = lufs_req_rx.try_recv() {
                    path = newer;
                }
                if lufs_stop.load(Ordering::Acquire) { break; }
                let revision = file_revision(&path);
                let lufs = measure_track_lufs_until(&path, &lufs_stop);
                if lufs_res_tx.send((path, revision, lufs)).is_err() { break; }
            }
        })
        .ok();
    if lufs_worker.is_none() { diag.event("lufs_worker_failed", "worker unavailable"); }
    let mut playlist = Playlist::new(Vec::new(), true, seed_now());
    let mut shuffle = true;
    let mut decoder: Option<OpenDecoder> = None;
    let mut spectrum = SpectrumAnalyzer::new();
    let mut acoustic_dsp = AcousticProcessor::new();
    let mut track_revision = 0u64;
    let mut dsp_revision = 0u64;
    let mut user_paused = false;
    let mut stream_paused = true;
    let mut current_gain = 0.0f32;
    let mut position_secs = 0.0f64;
    let mut last_tick = Instant::now();
    let mut need_seek_for_clock = false;
    let mut pcm_buf = Vec::with_capacity(4800);
    let mut pending_write: Vec<f32> = Vec::new();
    let mut pending_write_pos = 0usize;
    let mut consecutive_errors = 0usize;
    let mut eof_pending = false;
    let mut decode_failed = false;

    let publish_track = |snap: &Arc<Mutex<PlaybackSnapshot>>,
                         playlist: &Playlist,
                         rev: u64,
                         pos: f64,
                         dur: f64,
                         lufs: Option<f32>,
                         playing: bool,
                         user_paused: bool,
                         shuffle: bool,
                         new_cover: Option<Option<Arc<[u8]>>>| {
        if let Ok(mut g) = snap.lock() {
            if let Some(tr) = playlist.current() {
                g.title = tr.title.clone();
                g.artist = tr.artist.clone();
                g.format_badge = tr.format_badge.clone();
                g.duration_secs = if dur > 0.0 { dur } else { tr.duration_secs };
            } else {
                g.title.clear();
                g.artist.clear();
                g.format_badge.clear();
                g.duration_secs = 0.0;
            }
            g.measured_lufs = lufs;
            g.track_count = playlist.len();
                g.position_secs = pos;
            g.playing = playing;
            g.user_paused = user_paused;
            g.shuffle = shuffle;
            g.repeat_one = playlist.repeat_one();
            if let Some(cover) = new_cover {
                g.cover_bytes = cover;
                g.track_revision = rev;
                g.track_changed_at_ns = now_ns();
            }
        }
    };

    let load_current = |playlist: &Playlist,
                        decoder: &mut Option<OpenDecoder>,
                        loudness: &LoudnessCache,
                        lufs_req_tx: &mpsc::SyncSender<PathBuf>,
                        rev: &mut u64,
                        pos: &mut f64,
                        pending_write: &mut Vec<f32>,
                        pending_write_pos: &mut usize,
                        host: Host,
                        snap: &Arc<Mutex<PlaybackSnapshot>>,
                        user_paused: bool,
                        shuffle: bool,
                        diag: &mut Diagnostics|
     -> bool {
        *decoder = None;
        *pos = 0.0;
        pending_write.clear();
        *pending_write_pos = 0;
        let Some(track) = playlist.current() else {
            *rev = rev.wrapping_add(1);
            publish_track(
                snap,
                playlist,
                *rev,
                0.0,
                0.0,
                None,
                false,
                user_paused,
                shuffle,
                Some(None),
            );
            return false;
        };
        match OpenDecoder::open(track, loudness) {
            Ok(dec) => {
                let dur = dec.duration_secs;
                let lufs = dec.measured_lufs;
                if dec.needs_lufs_scan
                    && let Err(e) = lufs_req_tx.try_send(track.path.clone())
                {
                    diag.event("lufs_request_failed", &e.to_string());
                }
                let cover = track.read_cover_art().map(Arc::<[u8]>::from);
                diag.event("decoder_opened", &format!("track={} duration={dur:.3}", track.path.display()));
                *decoder = Some(dec);
                *rev = rev.wrapping_add(1);
                publish_track(
                    snap,
                    playlist,
                    *rev,
                    0.0,
                    dur,
                    lufs,
                    false,
                    user_paused,
                    shuffle,
                    Some(cover),
                );
                true
            }
            Err(err) => {
                host.log(
                    LogLevel::Warn,
                    &format!("PengFM: skipping {} ({err})", track.path.display()),
                );
                diag.event("decoder_open_failed", &format!("track={} error={err}", track.path.display()));
                *rev = rev.wrapping_add(1);
                publish_track(snap, playlist, *rev, 0.0, 0.0, None, false, user_paused, shuffle, Some(None));
                false
            }
        }
    };

    let save_resume = |diag: &mut Diagnostics, root: Option<&PathBuf>, playlist: &Playlist,
                       decoder: &Option<OpenDecoder>, pos: f64, last: &mut Option<Resume>| {
        let (Some(root), Some(track), Some(dec)) = (root, playlist.current(), decoder.as_ref()) else { return; };
        if track.path != dec.path || !pos.is_finite() { return; }
        let state = Resume { version: 1, library: root.clone(), folder: playlist.active_folder().map(str::to_owned),
            track: track.path.clone(), position_secs: pos.max(0.0) };
        if last.as_ref() != Some(&state) {
            match state.save(&data_dir) {
                Ok(()) => *last = Some(state),
                Err(e) => diag.event("resume_save_failed", &e),
            }
        }
    };
    while !stop.load(Ordering::Acquire) {
        if last_save.elapsed() >= Duration::from_secs(5) {
            let queued = if need_seek_for_clock { 0.0 } else { stream.map_or(0.0, |h| audio.stream_queued(h) as f64 / OUTPUT_RATE as f64) };
            save_resume(&mut diag, library_root.as_ref(), &playlist, &decoder, position_secs - queued, &mut last_saved);
            last_save = Instant::now();
        }
        if last_status.elapsed() >= Duration::from_secs(5) {
            let st = audio_state.lock().map(|v| *v).unwrap_or_default();
            diag.event("health", &format!("tracks={} source={:?} requested={} stream_open={} stream_paused={} decoder_open={} accepted_samples={} queued_frames={}",
                playlist.len(), playlist.active_folder(), st.should_play, stream.is_some(), stream_paused, decoder.is_some(), pcm_samples_accepted,
                stream.map_or(0, |h| audio.stream_queued(h))));
            last_status = Instant::now();
        }
        while let Ok((measured_path, revision, result)) = lufs_res_rx.try_recv() {
            let Some(lufs) = result else {
                diag.event("lufs_unavailable", &format!("track={}", measured_path.display()));
                continue;
            };
            if revision.is_none() || revision != file_revision(&measured_path) {
                diag.event("lufs_stale", &format!("track={}", measured_path.display()));
                continue;
            }
            let gain = loudness.record_measurement(&measured_path, lufs);
            if let Some(dec) = decoder.as_mut()
                && dec.path == measured_path && dec.revision == revision
            {
                dec.lufs_gain = gain;
                dec.measured_lufs = Some(lufs);
                dec.needs_lufs_scan = false;
            }
        }
        if !scan_pending && last_scan.elapsed() >= Duration::from_secs(45)
            && let Some((root, recursive)) = &scan_target {
            scan_pending = submit_scan(root.clone(), *recursive, false, &mut scan_generation);
            last_scan = Instant::now();
        }
        for _ in 0..64 {
            // Commands take priority over completed scans, so a new target invalidates stale results.
            let cmd = match rx.try_recv() {
                Ok(cmd) => cmd,
                Err(_) => match scan_rx.try_recv() { Ok(result) => Command::ScanComplete(result), Err(_) => break },
            };
            let cmd = if matches!(&cmd, Command::CycleSource) {
                match playlist.cycle_source() {
                    Some(folder) => Command::SetFolderFilter(folder),
                    None => { diag.event("source_rejected", "no alternate local source"); host.toast("PengFM: add subfolders to switch sources", 2000); continue; }
                }
            } else { cmd };
            match cmd {
                Command::CycleSource => unreachable!(),
                Command::Shutdown => {
                    stop.store(true, Ordering::Release);
                    break;
                }
                Command::LoadInitial {
                    music_dir,
                    recursive,
                    shuffle: initial_shuffle,
                    repeat_one,
                } => {
                    shuffle = initial_shuffle;
                    playlist.set_shuffle(shuffle);
                    playlist.set_repeat_one(repeat_one);
                    scan_target = Some((music_dir.clone(), recursive));
                    scan_pending = submit_scan(music_dir, recursive, true, &mut scan_generation);
                    if !scan_pending { diag.event("scan_failed", "index worker unavailable"); }
                    last_scan = Instant::now();
                }
                Command::TraceControl(origin, action, detail) => {
                    diag.event("transport_diagnostic", &format!("origin={origin} action={action} {detail}"));
                }
                Command::Transport(action, origin) => {
                    let before = playlist.current().map(|t| t.path.clone());
                    let label = action.label();
                    diag.event("transport_request", &format!("origin={origin} action={label} tracks={}", playlist.len()));
                    if before.is_none() {
                        host.toast("PengFM: no tracks in this source", 1800);
                        diag.event("transport_result", &format!("origin={origin} action={label} result=rejected reason=empty_source"));
                        continue;
                    }
                    if action == Transport::TogglePause {
                        user_paused = !user_paused;
                        diag.event("transport_result", &format!("origin={origin} action={label} result=preference_changed user_paused={user_paused}"));
                        continue;
                    }
                    eof_pending = false; decode_failed = false;
                    flush_output(&audio, &mut stream, &mut stream_paused, &mut diag);
                    match action {
                        Transport::Next => { playlist.next(); }
                        Transport::Previous => { playlist.prev(); }
                        Transport::TogglePause => unreachable!(),
                    }
                    consecutive_errors = 0;
                    need_seek_for_clock = false;
                    let opened = load_current(
                        &playlist, &mut decoder, &loudness, &lufs_req_tx,
                        &mut track_revision, &mut position_secs, &mut pending_write,
                        &mut pending_write_pos, host, &snapshot, user_paused, shuffle, &mut diag,
                    );
                    let after = playlist.current().map(|t| t.path.clone());
                    let changed = before != after;
                    if !opened { host.toast("PengFM: track could not be decoded", 1800); }
                    let result = if !opened { "decoder_failed" } else if changed { "track_changed" } else { "same_track_reopened" };
                    diag.event("transport_result", &format!("origin={origin} action={label} result={result} decoder_open={opened} track_changed={changed} revision={track_revision}"));
                }
                Command::SeekDelta(delta) => {
                    let Some(dec) = decoder.as_ref() else { diag.event("seek_rejected", "no decoder"); continue; };
                    let base_pos = if need_seek_for_clock { position_secs } else { (position_secs - stream.map_or(0.0, |h| audio.stream_queued(h) as f64 / OUTPUT_RATE as f64)).max(0.0) };
                    let duration = if dec.duration_secs.is_finite() && dec.duration_secs > 0.0 {
                        dec.duration_secs
                    } else { playlist.current().map_or(0.0, |t| t.duration_secs) };
                    let Some(target) = seek_target(base_pos, delta, duration) else { diag.event("seek_rejected", "invalid position or delta"); continue; };
                    match target {
                        SeekTarget::Next => {
                            let before = playlist.current().map(|t| t.path.clone());
                            flush_output(&audio, &mut stream, &mut stream_paused, &mut diag);
                            playlist.next(); // explicit fast-forward bypasses repeat-one
                            eof_pending = false; decode_failed = false; need_seek_for_clock = false; consecutive_errors = 0;
                            let opened = load_current(&playlist, &mut decoder, &loudness, &lufs_req_tx,
                                &mut track_revision, &mut position_secs, &mut pending_write, &mut pending_write_pos,
                                host, &snapshot, user_paused, shuffle, &mut diag);
                            let changed = before != playlist.current().map(|t| t.path.clone());
                            diag.event("seek_crossed_end", &format!("decoder_open={opened} track_changed={changed} revision={track_revision}"));
                        }
                        SeekTarget::Position(next_pos) => {
                            if let Some(dec) = decoder.as_mut() {
                                match dec.seek_to(next_pos) {
                                    Ok(actual) => {
                                        flush_output(&audio, &mut stream, &mut stream_paused, &mut diag);
                                        position_secs = actual;
                                        pending_write.clear(); pending_write_pos = 0;
                                        need_seek_for_clock = false; eof_pending = false; decode_failed = false;
                                        diag.event("seek_applied", &format!("requested={next_pos:.3} actual={actual:.3}"));
                                    }
                                    Err(e) => diag.event("seek_failed", &e),
                                }
                            }
                        }
                    }
                }
                Command::SetShuffle(s) => {
                    shuffle = s;
                    playlist.set_shuffle(s);
                    diag.event("shuffle_changed", &format!("enabled={s}"));
                }
                Command::SetRepeatOne(r) => {
                    playlist.set_repeat_one(r);
                    diag.event("repeat_changed", &format!("enabled={r}"));
                }
                Command::SetFolderFilter(folder) => {
                    if !playlist.contains_source(folder.as_deref()) { diag.event("source_rejected", "source no longer in library"); continue; }
                    if playlist.active_folder() == folder.as_deref() { continue; }
                    let prev_idx = playlist.current_index();
                    playlist.set_folder_filter(folder);
                    let label = playlist.active_folder().unwrap_or("All music");
                    host.toast(&format!("PengFM: {label}"), 2000);
                    diag.event("source_selected", &format!("source={label} tracks={}", playlist.len()));
                    sync_catalog_snapshot(&snapshot, &playlist);
                    if playlist.current_index() != prev_idx {
                        eof_pending = false; decode_failed = false;
                        flush_output(&audio, &mut stream, &mut stream_paused, &mut diag);
                        consecutive_errors = 0;
                        need_seek_for_clock = false;
                        load_current(
                            &playlist,
                            &mut decoder,
                            &loudness,
                            &lufs_req_tx,
                            &mut track_revision,
                            &mut position_secs,
                            &mut pending_write,
                            &mut pending_write_pos,
                            host,
                            &snapshot,
                            user_paused,
                            shuffle, &mut diag,
                        );
                    }
                }
                Command::Reload { music_dir, recursive } => {
                    scan_target = Some((music_dir.clone(), recursive));
                    scan_pending = submit_scan(music_dir, recursive, true, &mut scan_generation);
                    if !scan_pending { diag.event("scan_failed", "index worker unavailable"); }
                    last_scan = Instant::now();
                }
                Command::ScanComplete(result) => {
                    if result.job.generation != scan_generation { continue; }
                    scan_pending = false;
                    let music_dir = result.job.root;
                    let (tracks, changed) = match result.tracks {
                        Ok(v) => v,
                        Err(e) => {
                            diag.event("library_scan_failed", &e);
                            if result.job.manual { host.toast("PengFM: library unavailable; previous library retained", 3000); }
                            continue;
                        }
                    };
                    let same_root = library_root.as_ref() == Some(&music_dir);
                    // A discarded scan can have populated the scanner cache; compare actual published library too.
                    let same_library = same_root && playlist.matches_tracks(&tracks);
                    if same_library && !changed {
                        if result.job.manual { host.toast("PengFM: library up to date", 2000); }
                        continue;
                    }
                    let prior_folder = playlist.active_folder().map(str::to_owned);
                    let prior_track = playlist.current().cloned();
                    let repeat = playlist.repeat_one();
                    let count = tracks.len();
                    let mut next_playlist = Playlist::new(tracks, shuffle, seed_now());
                    next_playlist.set_repeat_one(repeat);
                    let prior_pos = if need_seek_for_clock { position_secs } else { (position_secs - stream.map_or(0.0, |h| audio.stream_queued(h) as f64 / OUTPUT_RATE as f64)).max(0.0) };
                    let mut restore_position = None;
                    if same_root && next_playlist.contains_source(prior_folder.as_deref()) {
                        next_playlist.set_folder_filter(prior_folder);
                        if let Some(track) = &prior_track && next_playlist.jump_to_path(&track.path).is_some() {
                            restore_position = Some(prior_pos);
                        }
                    } else if library_root.is_none()
                        && let Some(saved) = resume.take().filter(|r| r.library == music_dir)
                        && next_playlist.contains_source(saved.folder.as_deref())
                    {
                        next_playlist.set_folder_filter(saved.folder);
                        if next_playlist.jump_to_path(&saved.track).is_some() {
                            restore_position = Some(saved.position_secs);
                        }
                    }
                    let keep_decoder = same_root && prior_track.as_ref() == next_playlist.current()
                        && decoder.as_ref().is_some_and(|d| d.revision.is_some()
                            && d.revision == file_revision(&d.path)
                            && next_playlist.current().is_some_and(|t| t.path == d.path));
                    playlist = next_playlist;
                    library_root = Some(music_dir.clone());
                    sync_catalog_snapshot(&snapshot, &playlist);
                    diag.event("library_loaded", &format!("tracks={count} root={} retained_decoder={keep_decoder}", music_dir.display()));
                    if result.job.manual { host.toast(&format!("PengFM: {count} tracks loaded"), 3000); }
                    if !keep_decoder {
                        flush_output(&audio, &mut stream, &mut stream_paused, &mut diag);
                        eof_pending = false; decode_failed = false; consecutive_errors = 0; need_seek_for_clock = false;
                        load_current(&playlist, &mut decoder, &loudness, &lufs_req_tx, &mut track_revision,
                            &mut position_secs, &mut pending_write, &mut pending_write_pos, host, &snapshot, user_paused, shuffle, &mut diag);
                        if let (Some(pos), Some(dec)) = (restore_position, decoder.as_mut()) {
                            let target = if dec.duration_secs > 0.0 { pos.min((dec.duration_secs - 0.5).max(0.0)) } else { pos };
                            match dec.seek_to(target) {
                                Ok(actual) => { position_secs = actual; diag.event("resume_restored", &format!("position={actual}")); }
                                Err(e) => diag.event("resume_seek_failed", &e),
                            }
                        }
                    }
                }
            }
        }

        if stop.load(Ordering::Acquire) {
            break;
        }

        if dsp_revision != track_revision { acoustic_dsp.reset(); stalled_since = None; dsp_revision = track_revision; }
        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64().min(0.5);
        last_tick = now;

        let st = audio_state.lock().map(|g| *g).unwrap_or_default();
        let title_paused = services.paused() != Some(false);
        let active = st.should_play && !title_paused && !user_paused && !playlist.is_empty();

        if !active {
            stalled_since = None;
            spectrum.decay();
            if let Some(h) = stream
                && !stream_paused
            {
                if audio.stream_set_paused(h, true) { stream_paused = true; } else { diag.event("stream_pause_refused", "inactive state"); audio.stream_close(h); stream = None; stream_paused = true; }
                current_gain = 0.0;
                if stream.is_some() { audio.stream_set_volume(h, 0.0); }
            }
            let queued_secs =
                stream.map_or(0.0, |h| audio.stream_queued(h) as f64 / OUTPUT_RATE as f64);
            if st.radio_clock && !title_paused && !user_paused && !playlist.is_empty() {
                if !need_seek_for_clock {
                    // Start the radio clock at the audible position and discard the old mix.
                    position_secs = (position_secs - queued_secs).max(0.0);
                    flush_output(&audio, &mut stream, &mut stream_paused, &mut diag);
                    acoustic_dsp.reset();
                    pending_write.clear();
                    pending_write_pos = 0;
                    need_seek_for_clock = true;
                }
                let dur = decoder
                    .as_ref()
                    .map(|d| d.duration_secs)
                    .or_else(|| playlist.current().map(|t| t.duration_secs))
                    .unwrap_or(0.0);
                position_secs += dt;
                if dur > 0.0 && position_secs >= dur {
                    let overflow = position_secs - dur;
                    if decode_failed { playlist.next(); } else { playlist.advance_auto(); }
                    eof_pending = false; decode_failed = false;
                    load_current(
                        &playlist,
                        &mut decoder,
                        &loudness,
                        &lufs_req_tx,
                        &mut track_revision,
                        &mut position_secs,
                        &mut pending_write,
                        &mut pending_write_pos,
                        host,
                        &snapshot,
                        user_paused,
                        shuffle, &mut diag,
                    );
                    position_secs = overflow;
                }
            }
            let (dur, lufs) = decoder
                .as_ref()
                .map_or((0.0, None), |d| (d.duration_secs, d.measured_lufs));
            publish_track(
                &snapshot,
                &playlist,
                track_revision,
                if need_seek_for_clock {
                    position_secs
                } else {
                    (position_secs - queued_secs).max(0.0)
                },
                dur,
                lufs,
                false,
                user_paused,
                shuffle,
                None,
            );
            thread::sleep(Duration::from_millis(20));
            continue;
        }

        let h = match stream {
            Some(h) => h,
            None => match audio.stream_open(OUTPUT_RATE, OUTPUT_CHANNELS, 0.0) {
                Some(h) => {
                    if !audio.stream_set_paused(h, true) { diag.event("stream_pause_refused", "initial pause"); audio.stream_close(h); thread::sleep(Duration::from_millis(100)); continue; }
                    stream = Some(h);
                    stream_paused = true;
                    stream_open_logged = false;
                    diag.event("stream_opened", &format!("handle={h}"));
                    h
                }
                None => {
                    if !stream_open_logged {
                        host.log(
                            LogLevel::Warn,
                            "PengFM: waiting for PengVIn audio stream...",
                        );
                        stream_open_logged = true;
                        diag.event("stream_unavailable", "PengVIn stream_open refused");
                    }
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            },
        };

        if decoder.is_none() {
            if !load_current(
                &playlist,
                &mut decoder,
                &loudness,
                &lufs_req_tx,
                &mut track_revision,
                &mut position_secs,
                &mut pending_write,
                &mut pending_write_pos,
                host,
                &snapshot,
                user_paused,
                shuffle, &mut diag,
            ) {
                consecutive_errors += 1;
                if consecutive_errors >= playlist.len().max(1) {
                    thread::sleep(Duration::from_millis(500));
                    consecutive_errors = 0;
                }
                playlist.next();
                continue;
            }
            consecutive_errors = 0;
        }

        if need_seek_for_clock {
            eof_pending = false; decode_failed = false;
            if let Some(dec) = decoder.as_mut() {
                match dec.seek_to(position_secs) {
                    Ok(actual) => position_secs = actual,
                    Err(e) => { diag.event("clock_seek_failed", &e); decoder = None; position_secs = 0.0; }
                }
            }
            pending_write.clear();
            pending_write_pos = 0;
            need_seek_for_clock = false;
            if decoder.is_none() { continue; }
        }

        if stream_paused {
            if !audio.stream_set_paused(h, false) {
                diag.event("stream_resume_refused", "cannot resume output");
                audio.stream_close(h); stream = None; thread::sleep(Duration::from_millis(100)); continue;
            }
            stream_paused = false;
        }

        let lufs_factor = if st.auto_level {
            decoder.as_ref().map_or(1.0, |d| d.lufs_gain)
        } else {
            1.0
        };
        let requested_gain = st.target_gain * lufs_factor;
        let target = if requested_gain.is_finite() { requested_gain.clamp(0.0, 3.0) } else { 0.0 };
        let alpha = (dt as f32 * 12.0).clamp(0.05, 1.0);
        current_gain += (target - current_gain) * alpha;
        let sink_gain = current_gain.min(1.0);
        let pcm_boost = if current_gain > 1.0 {
            current_gain
        } else {
            1.0
        };
        audio.stream_set_volume(h, sink_gain);

        if pending_write_pos < pending_write.len() {
            let slice = &pending_write[pending_write_pos..];
            let written = audio.stream_write(h, slice).min(slice.len());
            pcm_samples_accepted = pcm_samples_accepted.saturating_add(written as u64);
            if written > 0 {
                spectrum.push_stereo(&slice[..written]);
            }
            pending_write_pos += written;
            position_secs += (written / OUTPUT_CHANNELS as usize) as f64 / OUTPUT_RATE as f64;
            // A queued buffer can legitimately be full. An empty buffer rejecting writes
            // for several seconds is not progress; reopen and seek to the last audible point.
            if written == 0 && audio.stream_queued(h) == 0 {
                let started = stalled_since.get_or_insert_with(Instant::now);
                if started.elapsed() >= Duration::from_secs(3) {
                    diag.event("stream_stalled", "no accepted PCM and empty queue for 3s; reopening");
                    audio.stream_close(h);
                    stream = None;
                    stream_paused = true;
                    need_seek_for_clock = true;
                    pending_write.clear(); pending_write_pos = 0;
                    stalled_since = None;
                    continue;
                }
            } else { stalled_since = None; }
            if pending_write_pos >= pending_write.len() {
                pending_write.clear();
                pending_write_pos = 0;
            } else {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        }

        let queued = audio.stream_queued(h);
        if eof_pending {
            if queued == 0 {
                if decode_failed { playlist.next(); } else { playlist.advance_auto(); }
                decoder = None; eof_pending = false; decode_failed = false;
                continue;
            }
            thread::sleep(Duration::from_millis(12));
        } else if queued < TARGET_BUFFER_FRAMES {
            let need = (TARGET_BUFFER_FRAMES - queued).min(2_400);
            let mut eof_or_err = false;
            if let Some(dec) = decoder.as_mut() {
                match dec.next_chunk(need, &mut pcm_buf) {
                    Ok(0) => eof_or_err = true,
                    Ok(_) => {
                        apply_pcm_gain(&mut pcm_buf, pcm_boost);
                        acoustic_dsp.process(&mut pcm_buf, st.acoustics);
                        let written = audio.stream_write(h, &pcm_buf).min(pcm_buf.len());
                        pcm_samples_accepted = pcm_samples_accepted.saturating_add(written as u64);
                        if written > 0 {
                            spectrum.push_stereo(&pcm_buf[..written]);
                        }
                        position_secs +=
                            (written / OUTPUT_CHANNELS as usize) as f64 / OUTPUT_RATE as f64;
                        if written < pcm_buf.len() {
                            pending_write.clear();
                            pending_write.extend_from_slice(&pcm_buf[written..]);
                            pending_write_pos = 0;
                        }
                        consecutive_errors = 0;
                    }
                    Err(err) => {
                        host.log(LogLevel::Warn, &format!("PengFM: decode error ({err})"));
                        diag.event("decode_failed", &err);
                        decode_failed = true; eof_or_err = true;
                    }
                }
            }
            if eof_or_err { eof_pending = true; }
        } else {
            thread::sleep(Duration::from_millis(12));
        }

        let (dur, lufs) = decoder
            .as_ref()
            .map_or((0.0, None), |d| (d.duration_secs, d.measured_lufs));
        let audible_pos =
            (position_secs - audio.stream_queued(h) as f64 / OUTPUT_RATE as f64).max(0.0);
        publish_track(
            &snapshot,
            &playlist,
            track_revision,
            audible_pos,
            dur,
            lufs,
            !stream_paused && decoder.is_some() && audio.stream_queued(h) > 0,
            user_paused,
            shuffle,
            None,
        );
    }
    let queued = if need_seek_for_clock { 0.0 } else { stream.map_or(0.0, |h| audio.stream_queued(h) as f64 / OUTPUT_RATE as f64) };
    save_resume(&mut diag, library_root.as_ref(), &playlist, &decoder, position_secs - queued, &mut last_saved);
    diag.event("worker_stopping", &format!("accepted_samples={pcm_samples_accepted}"));
    if let Some(h) = stream.take() {
        let _ = audio.stream_flush(h);
        audio.stream_close(h);
    }
    if let Some(handle) = scan_worker { let _ = handle.join(); }
    drop(lufs_req_tx);
    if let Some(handle) = lufs_worker {
        let _ = handle.join();
    }
    loudness.save_if_dirty();
    diag.event("worker_stopped", "cleanup returned");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_test_wav(path: &std::path::Path, rate: u32, frames: usize) {
        let mut f = File::create(path).unwrap();
        let data_len = (frames * 2) as u32;
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_len).to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap();
        f.write_all(&rate.to_le_bytes()).unwrap();
        f.write_all(&(rate * 2).to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_len.to_le_bytes()).unwrap();
        for i in 0..frames {
            let s = ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 16000.0)
                as i16;
            f.write_all(&s.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn decodes_resamples_and_measures_lufs_for_wav() {
        let dir = std::env::temp_dir().join(format!("pengfm_wav_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("Daft Punk - Voyager.wav");
        write_test_wav(&wav, 44_100, 22_050); // 500 ms

        let tracks = scan_folder(&dir, true);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].artist, "Daft Punk");
        assert_eq!(tracks[0].title, "Voyager");

        let mut cache = LoudnessCache::load(&dir);
        // Uncached open must stay non-blocking (needs_lufs_scan = true).
        let dec_fast = OpenDecoder::open(&tracks[0], &cache).unwrap();
        assert!(dec_fast.needs_lufs_scan);
        assert!(dec_fast.measured_lufs.is_none());

        // Populate cache via measurement, then verify instant cached hit.
        let (_, lufs) = cache.gain_for_track(&tracks[0].path);
        assert!(lufs.is_some());
        assert!(dir.join("loudness_cache_v2.toml").exists());

        let mut dec = OpenDecoder::open(&tracks[0], &cache).unwrap();
        assert!(!dec.needs_lufs_scan);
        assert!(dec.measured_lufs.is_some());

        let mut out = Vec::new();
        let mut total_frames = 0usize;
        loop {
            let n = dec.next_chunk(2048, &mut out).unwrap();
            if n == 0 {
                break;
            }
            assert_eq!(out.len(), n * 2);
            total_frames += n;
        }
        assert!((23_500..=24_500).contains(&total_frames), "got {total_frames}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_revision_detects_replacement_or_removal() {
        let path = std::env::temp_dir().join(format!("pengfm-revision-{}", std::process::id()));
        std::fs::write(&path, b"first").unwrap();
        let revision = file_revision(&path);
        assert!(revision.is_some());
        std::fs::write(&path, b"replacement content").unwrap();
        assert_ne!(revision, file_revision(&path));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(file_revision(&path), None);
    }

    #[test]
    fn pcm_gain_soft_limits_without_clipping_or_nan() {
        let mut buf = vec![0.2, -0.5, 0.9, -1.0, f32::NAN];
        apply_pcm_gain(&mut buf, 2.0);
        assert!((buf[0] - 0.4).abs() < 1e-5);
        assert!(buf.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
        assert_eq!(buf[4], 0.0);
    }

    #[test]
    fn linear_resampler_matches_contiguous_across_packet_seams() {
        let frames = 2_000usize;
        let mut input = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = i as f32;
            input.push(v);
            input.push(-0.5 * v);
        }

        for in_rate in [44_100u32, 96_000u32] {
            let mut whole = LinearResampler::new(in_rate, OUTPUT_RATE);
            let mut whole_out = Vec::new();
            whole.process(&input, &mut whole_out);

            let mut split = LinearResampler::new(in_rate, OUTPUT_RATE);
            let mut split_out = Vec::new();
            let mut offset = 0usize;
            for chunk_frames in [500usize, 1, 700, 799] {
                let end = offset + chunk_frames;
                split.process(&input[offset * 2..end * 2], &mut split_out);
                offset = end;
            }
            assert_eq!(offset, frames);
            assert_eq!(
                whole_out.len(),
                split_out.len(),
                "rate {in_rate}: output length mismatch"
            );
            for (idx, (a, b)) in whole_out.iter().zip(split_out.iter()).enumerate() {
                assert!(
                    (a - b).abs() < 1e-4,
                    "rate {in_rate}: sample {idx} mismatch ({a} vs {b})"
                );
            }
        }
    }
}
