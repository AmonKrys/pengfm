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
use symphonia::core::audio::{AudioBufferRef, SampleBuffer};
use symphonia::core::codecs::{CODEC_TYPE_NULL, Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::dsp::{AcousticParams, AcousticProcessor};
use crate::library::{Playlist, Track, TrackListItem, scan_folder};
use crate::loudness::{LoudnessCache, measure_track_lufs};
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
    pub current_track_index: Option<usize>,
    pub track_revision: u64,
    pub track_changed_at_ns: u64,
    pub cover_bytes: Option<Arc<[u8]>>,
    pub playing: bool,
    pub user_paused: bool,
    pub shuffle: bool,
    pub repeat_one: bool,
    pub active_folder: Option<String>,
    pub folders: Arc<Vec<String>>,
    pub tracks: Arc<Vec<TrackListItem>>,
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
            current_track_index: None,
            track_revision: 0,
            track_changed_at_ns: 0,
            cover_bytes: None,
            playing: false,
            user_paused: false,
            shuffle: true,
            repeat_one: false,
            active_folder: None,
            folders: Arc::new(Vec::new()),
            tracks: Arc::new(Vec::new()),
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

enum Command {
    LoadInitial {
        music_dir: PathBuf,
        recursive: bool,
        shuffle: bool,
        repeat_one: bool,
    },
    Next,
    Prev,
    JumpToTrack(usize),
    SeekDelta(f64),
    TogglePause,
    SetShuffle(bool),
    SetRepeatOne(bool),
    SetFolderFilter(Option<String>),
    Reload {
        music_dir: PathBuf,
        recursive: bool,
    },
    Shutdown,
}

pub struct PlayerHandle {
    tx: mpsc::Sender<Command>,
    audio_state: Arc<Mutex<AudioState>>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    stop: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl PlayerHandle {
    pub fn spawn(host: Host, services: TitleServices, data_dir: PathBuf) -> Self {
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
            .ok();

        Self {
            tx,
            audio_state,
            snapshot,
            stop,
            join: Mutex::new(join),
        }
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

    pub fn next_track(&self) {
        let _ = self.tx.send(Command::Next);
    }

    pub fn prev_track(&self) {
        let _ = self.tx.send(Command::Prev);
    }

    pub fn jump_to_track(&self, track_index: usize) {
        let _ = self.tx.send(Command::JumpToTrack(track_index));
    }

    pub fn seek_delta(&self, delta_secs: f64) {
        let _ = self.tx.send(Command::SeekDelta(delta_secs));
    }

    pub fn toggle_pause(&self) {
        let _ = self.tx.send(Command::TogglePause);
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        let _ = self.tx.send(Command::SetShuffle(shuffle));
    }

    pub fn set_repeat_one(&self, repeat: bool) {
        let _ = self.tx.send(Command::SetRepeatOne(repeat));
    }

    pub fn set_folder_filter(&self, folder: Option<String>) {
        let _ = self.tx.send(Command::SetFolderFilter(folder));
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

struct OpenDecoder {
    path: PathBuf,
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

    fn seek_to(&mut self, secs: f64) {
        let clamped = secs.max(0.0);
        let whole = clamped.floor() as u64;
        let frac = (clamped - whole as f64).clamp(0.0, 0.999_999);
        let _ = self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time::new(whole, frac),
                track_id: Some(self.track_id),
            },
        );
        self.decoder.reset();
        self.resampler.reset();
        self.pending_out.clear();
        self.pending_pos = 0;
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
    let folders = Arc::new(playlist.folders());
    let tracks = Arc::new(playlist.list_items());
    let active_folder = playlist.active_folder().map(str::to_owned);
    if let Ok(mut g) = snap.lock() {
        g.folders = folders;
        g.tracks = tracks;
        g.active_folder = active_folder;
        g.track_count = playlist.len();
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
    let audio = host.audio();
    let mut stream: Option<u32> = None;
    let mut stream_open_logged = false;

    let mut loudness = LoudnessCache::load(&data_dir);
    let (lufs_req_tx, lufs_req_rx) = mpsc::channel::<PathBuf>();
    let (lufs_res_tx, lufs_res_rx) = mpsc::channel::<(PathBuf, f32)>();
    let lufs_worker = thread::Builder::new()
        .name("pengfm-lufs".to_owned())
        .spawn(move || {
            while let Ok(mut path) = lufs_req_rx.recv() {
                // Coalesce rapid track skips so only the latest requested track is measured.
                while let Ok(newer) = lufs_req_rx.try_recv() {
                    path = newer;
                }
                if let Some(lufs) = measure_track_lufs(&path) {
                    let _ = lufs_res_tx.send((path, lufs));
                }
            }
        })
        .ok();
    let mut playlist = Playlist::new(Vec::new(), true, seed_now());
    let mut shuffle = true;
    let mut decoder: Option<OpenDecoder> = None;
    let mut spectrum = SpectrumAnalyzer::new();
    let mut acoustic_dsp = AcousticProcessor::new();
    let mut track_revision = 0u64;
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
            g.current_track_index = playlist.current_index();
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
                        lufs_req_tx: &mpsc::Sender<PathBuf>,
                        rev: &mut u64,
                        pos: &mut f64,
                        pending_write: &mut Vec<f32>,
                        pending_write_pos: &mut usize,
                        host: Host,
                        snap: &Arc<Mutex<PlaybackSnapshot>>,
                        user_paused: bool,
                        shuffle: bool|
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
                if dec.needs_lufs_scan {
                    let _ = lufs_req_tx.send(track.path.clone());
                }
                let cover = track.read_cover_art().map(Arc::<[u8]>::from);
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
                false
            }
        }
    };

    while !stop.load(Ordering::Acquire) {
        while let Ok((measured_path, lufs)) = lufs_res_rx.try_recv() {
            let gain = loudness.record_measurement(&measured_path, lufs);
            if let Some(dec) = decoder.as_mut()
                && dec.path == measured_path
            {
                dec.lufs_gain = gain;
                dec.measured_lufs = Some(lufs);
                dec.needs_lufs_scan = false;
            }
        }
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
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
                    let tracks = scan_folder(&music_dir, recursive);
                    host.log(
                        LogLevel::Info,
                        &format!(
                            "PengFM: loaded {} tracks from {}",
                            tracks.len(),
                            music_dir.display()
                        ),
                    );
                    playlist = Playlist::new(tracks, shuffle, seed_now());
                    playlist.set_repeat_one(repeat_one);
                    sync_catalog_snapshot(&snapshot, &playlist);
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
                        shuffle,
                    );
                }
                Command::Next => {
                    if let Some(h) = stream {
                        let _ = audio.stream_flush(h);
                    }
                    playlist.next();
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
                        shuffle,
                    );
                }
                Command::Prev => {
                    if let Some(h) = stream {
                        let _ = audio.stream_flush(h);
                    }
                    pending_write.clear();
                    pending_write_pos = 0;
                    if position_secs > 3.0 {
                        if let Some(dec) = decoder.as_mut() {
                            dec.seek_to(0.0);
                        }
                        position_secs = 0.0;
                    } else {
                        playlist.prev();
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
                            shuffle,
                        );
                    }
                }
                Command::JumpToTrack(track_idx) => {
                    if let Some(h) = stream {
                        let _ = audio.stream_flush(h);
                    }
                    if playlist.jump_to_track(track_idx).is_some() {
                        sync_catalog_snapshot(&snapshot, &playlist);
                        user_paused = false;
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
                            shuffle,
                        );
                    }
                }
                Command::SeekDelta(delta) => {
                    if let Some(dec) = decoder.as_mut() {
                        let max_pos = if dec.duration_secs > 1.0 {
                            (dec.duration_secs - 0.5).max(0.0)
                        } else {
                            (position_secs + delta).max(0.0)
                        };
                        let next_pos = (position_secs + delta).clamp(0.0, max_pos);
                        if let Some(h) = stream {
                            let _ = audio.stream_flush(h);
                        }
                        dec.seek_to(next_pos);
                        position_secs = next_pos;
                        pending_write.clear();
                        pending_write_pos = 0;
                        need_seek_for_clock = false;
                    }
                }
                Command::TogglePause => {
                    user_paused = !user_paused;
                }
                Command::SetShuffle(s) => {
                    shuffle = s;
                    playlist.set_shuffle(s);
                }
                Command::SetRepeatOne(r) => {
                    playlist.set_repeat_one(r);
                }
                Command::SetFolderFilter(folder) => {
                    let prev_idx = playlist.current_index();
                    playlist.set_folder_filter(folder);
                    sync_catalog_snapshot(&snapshot, &playlist);
                    if playlist.current_index() != prev_idx {
                        if let Some(h) = stream {
                            let _ = audio.stream_flush(h);
                        }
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
                            shuffle,
                        );
                    }
                }
                Command::Reload {
                    music_dir,
                    recursive,
                } => {
                    if let Some(h) = stream {
                        let _ = audio.stream_flush(h);
                    }
                    let repeat = playlist.repeat_one();
                    let tracks = scan_folder(&music_dir, recursive);
                    let count = tracks.len();
                    host.log(
                        LogLevel::Info,
                        &format!(
                            "PengFM: reloaded {count} tracks from {}",
                            music_dir.display()
                        ),
                    );
                    host.toast(&format!("PengFM: {count} tracks loaded"), 3_000);
                    playlist = Playlist::new(tracks, shuffle, seed_now());
                    playlist.set_repeat_one(repeat);
                    sync_catalog_snapshot(&snapshot, &playlist);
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
                        shuffle,
                    );
                }
            }
        }

        if stop.load(Ordering::Acquire) {
            break;
        }

        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64().min(0.5);
        last_tick = now;

        let st = audio_state.lock().map(|g| *g).unwrap_or_default();
        let title_paused = services.paused() != Some(false);
        let active = st.should_play && !title_paused && !user_paused && !playlist.is_empty();

        if !active {
            spectrum.decay();
            if let Some(h) = stream
                && !stream_paused
            {
                let _ = audio.stream_set_paused(h, true);
                let _ = audio.stream_flush(h);
                stream_paused = true;
                current_gain = 0.0;
                audio.stream_set_volume(h, 0.0);
                acoustic_dsp.reset();
                pending_write.clear();
                pending_write_pos = 0;
            }
            if st.radio_clock && !title_paused && !user_paused && !playlist.is_empty() {
                let dur = decoder
                    .as_ref()
                    .map(|d| d.duration_secs)
                    .or_else(|| playlist.current().map(|t| t.duration_secs))
                    .unwrap_or(0.0);
                position_secs += dt;
                need_seek_for_clock = true;
                if dur > 1.0 && position_secs >= dur {
                    let overflow = position_secs - dur;
                    playlist.advance_auto();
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
                        shuffle,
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
                position_secs,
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
                    let _ = audio.stream_set_paused(h, true);
                    stream = Some(h);
                    stream_paused = true;
                    stream_open_logged = false;
                    h
                }
                None => {
                    if !stream_open_logged {
                        host.log(
                            LogLevel::Warn,
                            "PengFM: waiting for PengVIn audio stream...",
                        );
                        stream_open_logged = true;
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
                shuffle,
            ) {
                consecutive_errors += 1;
                if consecutive_errors >= playlist.len().max(1) {
                    thread::sleep(Duration::from_millis(200));
                } else {
                    playlist.next();
                }
                continue;
            }
            consecutive_errors = 0;
        }

        if need_seek_for_clock {
            if let Some(dec) = decoder.as_mut() {
                dec.seek_to(position_secs);
            }
            pending_write.clear();
            pending_write_pos = 0;
            need_seek_for_clock = false;
        }

        if stream_paused {
            let _ = audio.stream_set_paused(h, false);
            stream_paused = false;
        }

        let lufs_factor = if st.auto_level {
            decoder.as_ref().map_or(1.0, |d| d.lufs_gain)
        } else {
            1.0
        };
        let target = (st.target_gain * lufs_factor).clamp(0.0, 3.0);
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
            let written = audio.stream_write(h, slice);
            if written > 0 {
                spectrum.push_stereo(&slice[..written]);
            }
            pending_write_pos += written;
            position_secs += (written / OUTPUT_CHANNELS as usize) as f64 / OUTPUT_RATE as f64;
            if pending_write_pos >= pending_write.len() {
                pending_write.clear();
                pending_write_pos = 0;
            } else {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        }

        let queued = audio.stream_queued(h);
        if queued < TARGET_BUFFER_FRAMES {
            let need = (TARGET_BUFFER_FRAMES - queued).min(2_400);
            let mut eof_or_err = false;
            if let Some(dec) = decoder.as_mut() {
                match dec.next_chunk(need, &mut pcm_buf) {
                    Ok(0) => eof_or_err = true,
                    Ok(_) => {
                        apply_pcm_gain(&mut pcm_buf, pcm_boost);
                        acoustic_dsp.process(&mut pcm_buf, st.acoustics);
                        let written = audio.stream_write(h, &pcm_buf);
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
                        eof_or_err = true;
                    }
                }
            }
            if eof_or_err {
                playlist.advance_auto();
                decoder = None;
            }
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
            true,
            user_paused,
            shuffle,
            None,
        );
    }

    drop(lufs_req_tx);
    if let Some(handle) = lufs_worker {
        let _ = handle.join();
    }
    loudness.save_if_dirty();
    if let Some(h) = stream {
        let _ = audio.stream_flush(h);
        audio.stream_close(h);
    }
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
        assert!(dir.join("loudness_cache.toml").exists());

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
