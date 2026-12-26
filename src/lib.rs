// SPDX-License-Identifier: GPL-3.0-or-later
//! PengFM: local-music FM radio station for PengVIn (title build 1.0.2.1, ABI v1.6).
//!
//! Controls: native radio wheel navigation; RB next, LB previous on PengFM.
//! - Track Next / Prev / Pause: END / HOME / PAUSE (or Numpad 6 / 4 / 5) · Gamepad: RB / LB on the selected radio wheel
//! - Scrubbing (fast-forward / rewind): Open selected wheel + RT (fwd) / LT (back) (half-press = 1s,
//!   full-press = 5s, repeating every 0.25s) · Keyboard: Hold Numpad 3 / Numpad 1 (or Ctrl+] / Ctrl+[)
//! - Volume: ] / [ (or Numpad 8 / 2) · Gamepad on open wheel (no bumpers): Y (+5%) / B (-5%)
//! - Shuffle: Numpad * (or Ctrl+Shift+S)

mod config_file;
mod diagnostics;
mod dsp;
mod library;
mod loudness;
mod mem;
mod metadata;
mod overlay;
mod player;
mod session;
mod spectrum;
mod station_label;
mod title;
mod wheel;

use std::io::{self, Read};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::task::Poll;

use pengvin_mod::actions::{ActionId, KeyChord};
use pengvin_mod::config::ConfigId;
use pengvin_mod::input::{
    MOD_CTRL, MOD_SHIFT, PAD_B,
    PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER, PAD_X, PAD_Y, Pad, VK_END, VK_HOME, VK_M,
    VK_LEFT, VK_RIGHT, VK_MULTIPLY, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6,
    VK_NUMPAD8, VK_OEM_4, VK_OEM_6, VK_PAUSE, VK_R, VK_S,
};
use pengvin_mod::overlay::Overlay;
use pengvin_mod::{Host, LogLevel, NativeMod, declare_mod};

use crate::config_file::{
    CUSTOM_PRESET_INDEX, DEFAULT_PRESET_INDEX, FolderPreset, UserConfig, discover_folder_presets,
};
use crate::dsp::AcousticParams;
use crate::mem::{TitleServices, now_ns};
use crate::metadata::WheelMetadata;
use crate::overlay::OverlaySnapshot;
use crate::player::{AudioState, PlayerHandle, Transport};
use crate::title::Title;

const EXIT_MODES: &[&str] = &["3D exterior acoustics (muffled)", "Pause on vehicle exit"];
const ICON_MODES: &[&str] = &["Album art (fallback to logo)", "Always PengFM logo"];
const CARD_MODES: &[&str] = &["On track change", "Always visible", "Off"];

// Transport repeat timing constants
const SCRUB_REPEAT_NS: u64 = 250_000_000; // 0.25s (4 Hz)
const SCRUB_BANNER_NS: u64 = 1_200_000_000; // show [MM:SS / MM:SS] on native wheel line for 1.2s
const VOL_FIRST_DELAY_NS: u64 = 450_000_000; // 0.45s initial hold delay
const VOL_REPEAT_NS: u64 = 120_000_000; // 0.12s repeat while held
const VOL_TOAST_MIN_GAP_NS: u64 = 350_000_000; // avoid toast spam when holding Y/B
const SCRUB_FAST_STEP_SECS: f64 = 5.0;

struct PengFmMod {
    host: Host,
    services: TitleServices,
    data_dir: PathBuf,
    folder_presets: Vec<FolderPreset>,
    user_cfg: Mutex<UserConfig>,
    title: Mutex<Title>,
    player: PlayerHandle,
    reg_error_logged: AtomicBool,
    // Live PengVIn settings
    folder_cfg_id: AtomicU32,
    folder_preset_idx: AtomicU32,
    folder_picker: Mutex<Option<FolderPicker>>,
    volume_cfg_id: AtomicU32,
    volume_boost_bits: AtomicU64,
    last_vol_toast_ns: AtomicU64,
    auto_level: AtomicBool,
    shuffle_cfg_id: AtomicU32,
    shuffle: AtomicBool,
    repeat_cfg_id: AtomicU32,
    repeat_one: AtomicBool,
    exit_mode: AtomicU32,
    radio_clock: AtomicBool,
    wheel_icon_mode: AtomicU32,
    card_mode: AtomicU32,
    show_spectrum: AtomicBool,
    manual_card_at_ns: AtomicU64,
    last_scrub_at_ns: AtomicU64,
    // Live input state for contextual gamepad and numpad controls
    track_controls_ready: AtomicBool,
    direct_keys_held: AtomicU32,
    radio_active: AtomicBool,
    radio_selected: AtomicBool,
    wheel_open_unpaused: AtomicBool,
    wheel_native_selected: AtomicBool,
    prev_pad_buttons: [AtomicU32; 4],
    pad_hold_mask: [AtomicU32; 4],
    pad_scrub_next_ns: [AtomicU64; 4],
    pad_scrub_armed: [AtomicBool; 4],
    pad_vol_next_ns: [AtomicU64; 4],
    key_scrub_next_ns: AtomicU64,
}

impl NativeMod for PengFmMod {
    const HAS_OVERLAY: bool = true;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_GAMEPAD_LISTENER: bool = true;

    fn init(host: Host) -> Result<Self, String> {
        let data_dir = PathBuf::from(host.data_dir());
        let (cfg, cfg_warn) = UserConfig::load_or_create(&data_dir);
        if let Some(warn) = cfg_warn {
            host.log(LogLevel::Warn, &warn);
        }

        let folder_presets = discover_folder_presets(&data_dir);
        station_label::init_name(&cfg.station_name);
        overlay::set_custom_logo(cfg.load_custom_logo());

        let services = TitleServices::from_host(host);
        let title = Title::validate(&services)?;
        title.stage_hooks(host, &services)?;

        let music_dir = cfg.resolved_music_dir(&data_dir);
        host.log(
            LogLevel::Info,
            &format!(
                concat!("PengFM ", env!("CARGO_PKG_VERSION"), " initialized (station='{}', folder={})"),
                cfg.station_name,
                music_dir.display()
            ),
        );

        let player = PlayerHandle::spawn(host, services, data_dir.clone())?;

        Ok(Self {
            host,
            services,
            data_dir,
            folder_presets,
            user_cfg: Mutex::new(cfg),
            title: Mutex::new(title),
            player,
            reg_error_logged: AtomicBool::new(false),
            folder_cfg_id: AtomicU32::new(0),
            folder_preset_idx: AtomicU32::new(0),
            folder_picker: Mutex::new(None),
            volume_cfg_id: AtomicU32::new(0),
            volume_boost_bits: AtomicU64::new(1.0_f64.to_bits()),
            last_vol_toast_ns: AtomicU64::new(0),
            auto_level: AtomicBool::new(true),
            shuffle_cfg_id: AtomicU32::new(0),
            shuffle: AtomicBool::new(true),
            repeat_cfg_id: AtomicU32::new(0),
            repeat_one: AtomicBool::new(false),
            exit_mode: AtomicU32::new(0),
            radio_clock: AtomicBool::new(false),
            wheel_icon_mode: AtomicU32::new(0),
            card_mode: AtomicU32::new(0),
            show_spectrum: AtomicBool::new(true),
            manual_card_at_ns: AtomicU64::new(0),
            last_scrub_at_ns: AtomicU64::new(0),
            track_controls_ready: AtomicBool::new(false),
            direct_keys_held: AtomicU32::new(0),
            radio_active: AtomicBool::new(false),
            radio_selected: AtomicBool::new(false),
            wheel_open_unpaused: AtomicBool::new(false),
            wheel_native_selected: AtomicBool::new(false),
            prev_pad_buttons: [const { AtomicU32::new(0) }; 4],
            pad_hold_mask: [const { AtomicU32::new(0) }; 4],
            pad_scrub_next_ns: [const { AtomicU64::new(0) }; 4],
            pad_scrub_armed: [const { AtomicBool::new(false) }; 4],
            pad_vol_next_ns: [const { AtomicU64::new(0) }; 4],
            key_scrub_next_ns: AtomicU64::new(0),
        })
    }

    fn register(&self, host: Host) -> Result<(), String> {
        let user = std::ptr::from_ref(self) as usize;
        let cfg = host.config();

        let preset_labels: Vec<&str> = self
            .folder_presets
            .iter()
            .map(|p| p.label.as_str())
            .collect();
        if let Some(id) = cfg.register_choice(
            "music_folder",
            "Music folder",
            "Select the folder PengFM scans for local audio files.",
            &preset_labels,
            DEFAULT_PRESET_INDEX,
            Some(on_folder_preset_change),
            user,
        ) {
            self.folder_cfg_id.store(id, Ordering::Release);
            self.folder_preset_idx
                .store(cfg.get_choice(id), Ordering::Release);
        }

        let _ = cfg.register_button(
            "pick_folder",
            "Choose folder (File Manager)",
            "Open the Linux folder picker (zenity, kdialog, or yad) to select any directory.",
            on_pick_folder_press,
            user,
        );

        let _ = cfg.register_button(
            "reload_folder",
            "Rescan music folder",
            "Reload tracks from the selected folder without restarting.",
            on_reload_press,
            user,
        );

        if let Some(id) = cfg.register_float(
            "volume_boost",
            "Volume gain",
            "Playback gain multiplier (also adjustable with ] / [ or Y / B on the radio wheel).",
            1.0,
            0.0,
            2.0,
            0.05,
            Some(on_volume_change),
            user,
        ) {
            self.volume_cfg_id.store(id, Ordering::Release);
            let gain = cfg.get_float(id);
            self.volume_boost_bits.store((if gain.is_finite() { gain.clamp(0.0, 2.0) } else { 1.0 }).to_bits(), Ordering::Release);
        }

        if let Some(id) = cfg.register_bool(
            "auto_level",
            "Automatic loudness leveling (LUFS)",
            "Normalize track loudness to -12 LUFS using ReplayGain tags or cached EBU R128 scans.",
            true,
            Some(on_auto_level_change),
            user,
        ) {
            self.auto_level.store(cfg.get_bool(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_choice(
            "exit_mode",
            "On vehicle exit",
            "Keep playing with 3D exterior muffling around the vehicle, or pause when exiting.",
            EXIT_MODES,
            0,
            Some(on_exit_mode_change),
            user,
        ) {
            self.exit_mode.store(cfg.get_choice(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_bool(
            "shuffle",
            "Shuffle",
            "Play tracks in random order without repeating until the cycle finishes.",
            true,
            Some(on_shuffle_change),
            user,
        ) {
            self.shuffle_cfg_id.store(id, Ordering::Release);
            self.shuffle.store(cfg.get_bool(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_bool(
            "repeat_one",
            "Repeat current track",
            "Loop the active track when playback reaches the end.",
            false,
            Some(on_repeat_change),
            user,
        ) {
            self.repeat_cfg_id.store(id, Ordering::Release);
            self.repeat_one.store(cfg.get_bool(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_bool(
            "radio_clock",
            "Continuous radio clock",
            "Keep advancing track time while tuned to other stations.",
            false,
            Some(on_radio_clock_change),
            user,
        ) {
            self.radio_clock
                .store(cfg.get_bool(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_choice(
            "wheel_icon",
            "Radio wheel icon",
            "Display current album cover art or keep the PengFM logo on the wheel.",
            ICON_MODES,
            0,
            Some(on_icon_mode_change),
            user,
        ) {
            self.wheel_icon_mode
                .store(cfg.get_choice(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_choice(
            "card_mode",
            "Now Playing card",
            "Show the bottom-left track card.",
            CARD_MODES,
            0,
            Some(on_card_mode_change),
            user,
        ) {
            self.card_mode
                .store(cfg.get_choice(id), Ordering::Release);
        }

        if let Some(id) = cfg.register_bool(
            "show_spectrum",
            "Spectrum visualizer",
            "Draw 16 live frequency bars on the Now Playing card.",
            true,
            Some(on_spectrum_change),
            user,
        ) {
            self.show_spectrum
                .store(cfg.get_bool(id), Ordering::Release);
        }

        // The desktop manager requests the stable Custom preset on next startup.
        let marker = self.data_dir.join("select-custom-on-start");
        if marker.is_file() {
            let id = self.folder_cfg_id.load(Ordering::Acquire);
            if id != 0 && (cfg.get_choice(id) == CUSTOM_PRESET_INDEX || cfg.set_choice(id, CUSTOM_PRESET_INDEX))
                && cfg.get_choice(id) == CUSTOM_PRESET_INDEX {
                self.folder_preset_idx.store(CUSTOM_PRESET_INDEX, Ordering::Release);
                let _ = std::fs::remove_file(&marker);
                host.log(LogLevel::Info, "PengFM: manager custom folder selected");
            } else { host.log(LogLevel::Warn, "PengFM: manager folder selection not confirmed"); }
        }
        let music_dir = self.active_music_dir();
        let recursive = self.user_cfg.lock().map_or(true, |c| c.recursive);
        let shuffle = self.shuffle.load(Ordering::Acquire);
        let repeat_one = self.repeat_one.load(Ordering::Acquire);
        self.player
            .load_initial(music_dir, recursive, shuffle, repeat_one);

        // Default keyboard bindings (all remappable in Pause -> Settings -> PengVIn -> Mods).
        let actions = host.actions();
        let registered = actions
            .action("next_track", "Next track")
            .description("Skip to the next track (END, Numpad 6, or RB).")
            .default_key(KeyChord::key(VK_END))
            .consume(false)
            .on_trigger(on_next_track, user);
        self.player.trace_control("registration", "next_track", if registered.is_some() { "accepted" } else { "rejected" });

        let registered = actions
            .action("prev_track", "Previous track")
            .description("Go to the previous track (HOME, Numpad 4, or LB).")
            .default_key(KeyChord::key(VK_HOME))
            .consume(false)
            .on_trigger(on_prev_track, user);
        self.player.trace_control("registration", "prev_track", if registered.is_some() { "accepted" } else { "rejected" });

        let registered = actions
            .action("toggle_pause", "Pause / Resume")
            .description("Pause or resume playback (PAUSE or Numpad 5).")
            .default_key(KeyChord::key(VK_PAUSE))
            .on_trigger(on_toggle_pause, user);
        self.player.trace_control("registration", "toggle_pause", if registered.is_some() { "accepted" } else { "rejected" });

        let _ = actions
            .action("vol_up", "Volume up (+5%)")
            .description("Increase PengFM volume gain (], Numpad 8, or Y on the radio wheel).")
            .default_key(KeyChord::key(VK_OEM_6))
            .consume(false)
            .on_trigger(on_vol_up, user);

        let _ = actions
            .action("vol_down", "Volume down (-5%)")
            .description("Decrease PengFM volume gain ([, Numpad 2, or B on the radio wheel).")
            .default_key(KeyChord::key(VK_OEM_4))
            .consume(false)
            .on_trigger(on_vol_down, user);

        let _ = actions
            .action("seek_fwd", "Fast-forward (+5s)")
            .description("Seek forward 5 seconds (hold RT on the selected wheel or Numpad 3).")
            .default_key(KeyChord::new(VK_OEM_6, MOD_CTRL))
            .on_trigger(on_seek_fwd, user);

        let _ = actions
            .action("seek_back", "Rewind (-5s)")
            .description("Seek backward 5 seconds (hold LT on the selected wheel or Numpad 1).")
            .default_key(KeyChord::new(VK_OEM_4, MOD_CTRL))
            .on_trigger(on_seek_back, user);

        let _ = actions
            .action("toggle_shuffle", "Toggle shuffle")
            .description("Turn shuffle on or off (Numpad * or Ctrl+Shift+S).")
            .default_key(KeyChord::new(VK_S, MOD_CTRL | MOD_SHIFT))
            .on_trigger(on_toggle_shuffle, user);

        let _ = actions
            .action("toggle_repeat", "Toggle repeat one")
            .description("Loop the current track on or off.")
            .default_key(KeyChord::new(VK_R, MOD_CTRL | MOD_SHIFT))
            .on_trigger(on_toggle_repeat, user);

        let _ = actions
            .action("cycle_source", "Switch local source")
            .description("Cycle music subfolders while PengFM is selected (Ctrl+Shift+M or X on radio wheel).")
            .default_key(KeyChord::new(VK_M, MOD_CTRL | MOD_SHIFT))
            .on_trigger(on_cycle_source, user);

        let _ = actions
            .action("show_card", "Show Now Playing card")
            .description("Display the Now Playing card briefly.")
            .default_key(KeyChord::new(VK_M, MOD_CTRL))
            .on_trigger(on_show_card, user);

        // Remappable numpad transport bindings.
        let registered = actions
            .action("numpad_next", "Next track (Numpad)")
            .description("Skip to the next track using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD6))
            .consume(false)
            .on_trigger(on_next_track, user);
        self.player.trace_control("registration", "numpad_next", if registered.is_some() { "accepted" } else { "rejected" });

        let registered = actions
            .action("numpad_prev", "Previous track (Numpad)")
            .description("Go to the previous track using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD4))
            .consume(false)
            .on_trigger(on_prev_track, user);
        self.player.trace_control("registration", "numpad_prev", if registered.is_some() { "accepted" } else { "rejected" });

        let registered = actions
            .action("numpad_pause", "Pause / Resume (Numpad)")
            .description("Pause or resume playback using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD5))
            .consume(false)
            .on_trigger(on_toggle_pause, user);
        self.player.trace_control("registration", "numpad_pause", if registered.is_some() { "accepted" } else { "rejected" });

        let _ = actions
            .action("numpad_vol_up", "Volume up (+5%, Numpad)")
            .description("Increase PengFM volume gain using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD8))
            .consume(false)
            .on_trigger(on_vol_up, user);

        let _ = actions
            .action("numpad_vol_down", "Volume down (-5%, Numpad)")
            .description("Decrease PengFM volume gain using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD2))
            .consume(false)
            .on_trigger(on_vol_down, user);

        let _ = actions
            .action("numpad_shuffle", "Toggle shuffle (Numpad)")
            .description("Turn shuffle on or off using the numpad.")
            .default_key(KeyChord::key(VK_MULTIPLY))
            .consume(false)
            .on_trigger(on_toggle_shuffle, user);

        Ok(())
    }

    fn tick(&self, _frame: u32, _dt: f64, player_ready: bool) {
        self.poll_folder_picker();
        // Dedicated transport keys do not depend on the radio index or receiver.
        if !player_ready {
            self.suspend_audio();
            return;
        }

        let Ok(mut title) = self.title.lock() else {
            self.suspend_audio();
            return;
        };

        match title.ensure_registered(&self.services) {
            Ok(true) => {
                self.reg_error_logged.store(false, Ordering::Relaxed);
            }
            Ok(false) => {
                self.suspend_audio();
                return;
            }
            Err(err) => {
                if !self.reg_error_logged.swap(true, Ordering::Relaxed) {
                    self.host.log(
                        LogLevel::Error,
                        &format!("PengFM: radio wheel registration failed: {err}"),
                    );
                }
                self.suspend_audio();
                return;
            }
        }

        let Some(state) = title.sample(&self.services) else {
            self.suspend_audio();
            return;
        };

        let boost = f64::from_bits(self.volume_boost_bits.load(Ordering::Acquire)) as f32;
        let auto_level = self.auto_level.load(Ordering::Acquire);
        let pause_on_exit = self.exit_mode.load(Ordering::Acquire) == 1;
        let radio_clock = self.radio_clock.load(Ordering::Acquire);

        let (should_play, base_factor, acoustics) = if state.audible_in_vehicle() {
            let duck = if state.dialogue { 0.35 } else { 1.0 };
            (true, duck, AcousticParams::interior())
        } else if !pause_on_exit && state.audible_outside_vehicle(title.last_vehicle_ours()) {
            let duck = if state.dialogue { 0.45 } else { 1.0 };
            (true, duck, state.acoustics)
        } else {
            (false, 0.0, AcousticParams::interior())
        };

        let target_gain = if should_play {
            (state.radio_volume * boost * base_factor).clamp(0.0, 2.0)
        } else {
            0.0
        };

        self.radio_active
            .store(should_play && !state.paused, Ordering::Release);
        self.radio_selected.store(
            !state.paused && (should_play || (state.selected && (state.seated || state.wheel_open))),
            Ordering::Release,
        );
        // The wheel preview can differ from the currently tuned station. Prefer the
        // measured, fresh tile; only fall back to the native station index if unavailable.
        self.wheel_native_selected.store(state.selected, Ordering::Release);
        self.wheel_open_unpaused.store(
            state.wheel_open && !state.paused && !state.cinematic, Ordering::Release);
        self.track_controls_ready.store(!state.paused && !state.cinematic, Ordering::Release);

        // Held-key scrubbing (Numpad 3 forward / Numpad 1 rewind).
        if !state.paused && !state.cinematic && self.host.input().window_focused() {
            self.poll_keyboard_seek(should_play);
        } else {
            self.key_scrub_next_ns.store(0, Ordering::Relaxed);
        }

        self.player.update_audio_state(AudioState {
            should_play,
            target_gain,
            auto_level,
            radio_clock,
            acoustics,
        });

        let snap = self.player.snapshot();
        let station_name = self
            .user_cfg
            .lock()
            .map(|c| c.station_name.clone())
            .unwrap_or_else(|_| "PengFM".to_owned());

        let now = now_ns();
        let last_scrub = self.last_scrub_at_ns.load(Ordering::Acquire);
        let scrubbing = last_scrub != 0 && now.saturating_sub(last_scrub) <= SCRUB_BANNER_NS;

        metadata::publish(WheelMetadata {
            station_name: station_name.clone(),
            title: snap.title.clone(),
            artist: snap.artist.clone(),
            source: snap.active_folder.clone(),
            user_paused: snap.user_paused,
            has_tracks: snap.track_count > 0,
            scrubbing,
            position_secs: snap.position_secs,
            duration_secs: snap.duration_secs,
        });

        overlay::publish(OverlaySnapshot {
            station_name,
            title: snap.title,
            artist: snap.artist,
            format_badge: snap.format_badge,
            position_secs: snap.position_secs,
            duration_secs: snap.duration_secs,
            track_revision: snap.track_revision,
            track_changed_at_ns: snap.track_changed_at_ns,
            cover_bytes: snap.cover_bytes,
            playing: snap.playing,
            user_paused: snap.user_paused,
            shuffle: snap.shuffle,
            repeat_one: snap.repeat_one,
            wheel_open: state.wheel_open,
            paused: state.paused,
            cinematic: state.cinematic,
            selected: state.selected,
            has_tracks: snap.track_count > 0,
            active_folder: snap.active_folder,
            can_cycle_source: snap.can_cycle_source,
            volume_gain: boost,
            wheel_icon_mode: self.wheel_icon_mode.load(Ordering::Acquire),
            card_mode: self.card_mode.load(Ordering::Acquire),
            show_spectrum: self.show_spectrum.load(Ordering::Acquire),
            exterior_active: acoustics.exterior && should_play,
            manual_card_at_ns: self.manual_card_at_ns.load(Ordering::Acquire),
        });
    }

    fn overlay(&self, surface: &Overlay) {
        overlay::draw(surface);
    }

    fn on_key(&self, vk: u8, down: bool, _repeats: u16, modifiers: u8) -> bool {
        // Independent fallback chords, not registered as host actions (avoids default double dispatch).
        let direct = match vk {
            VK_LEFT => Some((1, Transport::Previous)),
            VK_RIGHT => Some((2, Transport::Next)),
            _ => None,
        };
        if let Some((bit, action)) = direct {
            if !down {
                let was_held = self.direct_keys_held.fetch_and(!bit, Ordering::AcqRel) & bit != 0;
                if was_held { return true; }
            } else if self.direct_keys_held.load(Ordering::Acquire) & bit != 0 {
                return true;
            } else if modifiers == MOD_CTRL
                && self.host.input().window_focused()
                && self.track_controls_ready.load(Ordering::Acquire)
                && self.request_transport(action, "direct_key", false)
            {
                self.direct_keys_held.fetch_or(bit, Ordering::AcqRel);
                return true;
            }
        }
        false
    }

    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        let idx = slot as usize;
        if idx >= 4 {
            return 0;
        }
        if !connected {
            self.prev_pad_buttons[idx].store(0, Ordering::Release);
            self.pad_hold_mask[idx].store(0, Ordering::Release);
            self.pad_scrub_next_ns[idx].store(0, Ordering::Relaxed);
            self.pad_scrub_armed[idx].store(false, Ordering::Release);
            self.pad_vol_next_ns[idx].store(0, Ordering::Relaxed);
            return 0;
        }
        let prev = self.prev_pad_buttons[idx].swap(pad.buttons, Ordering::AcqRel);
        let rising = pad.buttons & !prev;
        let prev_hold = self.pad_hold_mask[idx].load(Ordering::Acquire);
        let now = now_ns();
        let mut newly_consumed = 0u32;

        let wheel_visible = self.wheel_open_unpaused.load(Ordering::Acquire)
            && self.track_controls_ready.load(Ordering::Acquire)
            && self.host.input().window_focused();
        let wheel_open = wheel_visible && wheel_selection(
            self.wheel_native_selected.load(Ordering::Acquire), wheel::latest_tile(), now);
        // RB/LB belong to transport ONLY in the selected PengFM wheel. No face-button
        // chord and no stick modification. Both shoulders together are an ambiguous no-op.
        if wheel_open {
            let shoulders = PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER;
            newly_consumed |= rising & shoulders;
            if let Some((action, _)) = pad_transport(prev, pad.buttons, prev_hold, true) {
                self.request_transport(action, "wheel_shoulder", true);
            }
            if pad.buttons & shoulders == 0 && rising & PAD_X != 0
                && self.player.snapshot().can_cycle_source {
                self.player.cycle_source();
                newly_consumed |= PAD_X;
            }
            if pad.buttons & shoulders == 0 {
                newly_consumed |= rising & (PAD_Y | PAD_B);
            }
        } else if wheel_visible && rising & (PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER) != 0 {
            self.player.trace_control("wheel_shoulder", "transport", "blocked: another station selected");
        }
        let hold = advance_hold_mask(prev_hold, pad.buttons, newly_consumed);
        self.pad_hold_mask[idx].store(hold, Ordering::Release);
        let mut consumed = hold;

        // 2. Radio-wheel seeking (open wheel + RT = forward, LT = rewind):
        //    half trigger (0.12..0.78) = 1s steps; full trigger (>0.78) = 5s steps; repeats at 4 Hz.
        let armed = scrub_armed(self.pad_scrub_armed[idx].load(Ordering::Acquire), wheel_open, pad.left_trigger, pad.right_trigger);
        self.pad_scrub_armed[idx].store(armed, Ordering::Release);
        let scrub_hold = armed && ((pad.right_trigger > 0.12) ^ (pad.left_trigger > 0.12));
        if scrub_hold {
            let (dir, trig) = if pad.right_trigger >= pad.left_trigger {
                (1.0, pad.right_trigger)
            } else {
                (-1.0, pad.left_trigger)
            };
            let step = if trig > 0.78 { SCRUB_FAST_STEP_SECS } else { 1.0 };
            let next_at = self.pad_scrub_next_ns[idx].load(Ordering::Relaxed);
            if next_at == 0 || now >= next_at {
                self.player.seek_delta(dir * step);
                self.last_scrub_at_ns.store(now, Ordering::Release);
                self.manual_card_at_ns.store(now, Ordering::Release);
                self.pad_scrub_next_ns[idx]
                    .store(now + SCRUB_REPEAT_NS, Ordering::Relaxed);
            }
        } else {
            self.pad_scrub_next_ns[idx].store(0, Ordering::Relaxed);
        }

        // Consume triggers on the selected wheel even while waiting for their release.
        if wheel_open && (pad.right_trigger > 0.12 || pad.left_trigger > 0.12) {
            pad.right_trigger = 0.0; pad.left_trigger = 0.0;
        }

        // 3. Radio-wheel volume (on open FM wheel, no LB/RB held):
        //    Y = Volume +5%, B = Volume -5% (immediate first step, 0.45s delay, then 0.12s repeat).
        let shoulders_held = pad.buttons & (PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER) != 0;
        let wheel_vol_up = wheel_open && !shoulders_held && (hold & PAD_Y != 0);
        let wheel_vol_down = wheel_open && !shoulders_held && (hold & PAD_B != 0);
        if wheel_vol_up ^ wheel_vol_down {
            let first = rising & (PAD_Y | PAD_B) != 0;
            let next_at = self.pad_vol_next_ns[idx].load(Ordering::Relaxed);
            if first {
                self.adjust_volume(if wheel_vol_up { 0.05 } else { -0.05 }, true);
                self.pad_vol_next_ns[idx]
                    .store(now + VOL_FIRST_DELAY_NS, Ordering::Relaxed);
            } else if next_at != 0 && now >= next_at {
                self.adjust_volume(if wheel_vol_up { 0.05 } else { -0.05 }, true);
                self.pad_vol_next_ns[idx]
                    .store(now + VOL_REPEAT_NS, Ordering::Relaxed);
            }
            if wheel_vol_up {
                consumed |= PAD_Y;
            }
            if wheel_vol_down {
                consumed |= PAD_B;
            }
        } else {
            self.pad_vol_next_ns[idx].store(0, Ordering::Relaxed);
        }

        consumed
    }

    fn shutdown(&self) {
        if let Ok(mut picker) = self.folder_picker.lock() {
            picker.take();
        }
        self.player.shutdown();
        if let Ok(title) = self.title.lock() {
            title.restore(&self.services);
        }
        self.host.log(LogLevel::Info, "PengFM shut down");
    }
}

impl PengFmMod {
    fn request_transport(&self, action: Transport, origin: &'static str, wheel_selected: bool) -> bool {
        let eligible = transport_allowed(
            self.track_controls_ready.load(Ordering::Acquire),
            self.host.input().window_focused(),
            self.radio_selected.load(Ordering::Acquire),
            wheel_selected,
        );
        if !eligible {
            self.player.trace_control(origin, action.label(), "blocked: gameplay/focus");
            return false;
        }
        if !self.player.transport(action, origin) {
            self.host.log(LogLevel::Warn, "PengFM: transport worker unavailable");
            return false;
        }
        true
    }

    fn suspend_audio(&self) {
        for armed in &self.pad_scrub_armed { armed.store(false, Ordering::Release); }
        self.player.update_audio_state(AudioState::default());
        self.radio_active.store(false, Ordering::Release);
        self.radio_selected.store(false, Ordering::Release);
        self.wheel_open_unpaused.store(false, Ordering::Release);
        self.wheel_native_selected.store(false, Ordering::Release);
        self.track_controls_ready.store(false, Ordering::Release);
        self.key_scrub_next_ns.store(0, Ordering::Relaxed);
        metadata::publish(WheelMetadata::default());
        overlay::publish(OverlaySnapshot { paused: true, ..OverlaySnapshot::default() });
    }
    fn poll_keyboard_seek(&self, active: bool) {
        let input = self.host.input();
        let now = now_ns();

        // Held Numpad 3 = scrub forward (+1s every 0.25s), Numpad 1 = scrub backward (-1s every 0.25s).
        let fwd = input.is_key_down(VK_NUMPAD3);
        let back = input.is_key_down(VK_NUMPAD1);
        if active && (fwd ^ back) {
            let next_at = self.key_scrub_next_ns.load(Ordering::Relaxed);
            if next_at == 0 || now >= next_at {
                let dir = if fwd { 1.0 } else { -1.0 };
                self.player.seek_delta(dir);
                self.last_scrub_at_ns.store(now, Ordering::Release);
                self.manual_card_at_ns.store(now, Ordering::Release);
                self.key_scrub_next_ns
                    .store(now + SCRUB_REPEAT_NS, Ordering::Relaxed);
            }
        } else {
            self.key_scrub_next_ns.store(0, Ordering::Relaxed);
        }
    }

    fn default_music_dir(&self) -> PathBuf {
        self.data_dir.join("music")
    }

    fn active_music_dir(&self) -> PathBuf {
        let idx = self.folder_preset_idx.load(Ordering::Acquire) as usize;
        if let Some(preset) = self.folder_presets.get(idx)
            && let Some(path) = &preset.path
        {
            return path.clone();
        }
        self.user_cfg
            .lock()
            .map(|c| c.resolved_music_dir(&self.data_dir))
            .unwrap_or_else(|_| self.default_music_dir())
    }

    fn adjust_volume(&self, delta: f64, show_toast: bool) {
        let cur = f64::from_bits(self.volume_boost_bits.load(Ordering::Acquire));
        let next = ((cur + delta) * 20.0).round() / 20.0;
        let next = next.clamp(0.0, 2.0);
        if next == cur { return; }
        let cfg_id = self.volume_cfg_id.load(Ordering::Acquire);
        let effective = if cfg_id != 0 {
            if !self.host.config().set_float(cfg_id, next) {
                self.player.trace_control("volume", "adjust", "configuration update refused");
                return;
            }
            let observed = self.host.config().get_float(cfg_id);
            if !observed.is_finite() || !(0.0..=2.0).contains(&observed) {
                self.player.trace_control("volume", "adjust", "configuration readback invalid");
                return;
            }
            observed
        } else { next };
        self.volume_boost_bits.store(effective.to_bits(), Ordering::Release);
        if (effective - next).abs() > 0.001 {
            self.player.trace_control("volume", "adjust", "readback differs from requested gain");
        }
        if show_toast {
            let now = now_ns();
            let prev = self.last_vol_toast_ns.load(Ordering::Relaxed);
            if prev == 0 || now.saturating_sub(prev) >= VOL_TOAST_MIN_GAP_NS {
                self.last_vol_toast_ns.store(now, Ordering::Relaxed);
                let pct = (effective * 100.0).round() as u32;
                self.host.toast(&format!("PengFM: Volume {pct}%"), 1_400);
            }
        }
    }

    fn launch_graphical_folder_picker(&self) {
        let Ok(mut picker) = self.folder_picker.lock() else {
            return;
        };
        if picker.is_some() {
            self.host
                .toast("PengFM: folder picker is already open", 2_000);
            return;
        }
        *picker = pick_directory_dialog(self.host, &self.active_music_dir());
        if picker.is_none() {
            self.host
                .toast("PengFM: could not open zenity, kdialog, or yad", 3_500);
        }
    }

    fn poll_folder_picker(&self) {
        let chosen = {
            let Ok(mut picker) = self.folder_picker.lock() else {
                return;
            };
            let Some(Poll::Ready(result)) = picker.as_mut().map(FolderPicker::poll) else {
                return;
            };
            picker.take();
            result
        };
        let Some(chosen) = chosen else {
            return;
        };
        let recursive = if let Ok(mut cfg) = self.user_cfg.lock() {
            cfg.music_dir = chosen.to_string_lossy().into_owned();
            if let Err(err) = cfg.save(&self.data_dir) {
                self.host.log(
                    LogLevel::Warn,
                    &format!("PengFM: failed to save config.toml: {err}"),
                );
            }
            cfg.recursive
        } else {
            true
        };
        let folder_cfg_id = self.folder_cfg_id.load(Ordering::Acquire);
        let previous = self
            .folder_preset_idx
            .swap(CUSTOM_PRESET_INDEX, Ordering::AcqRel);
        if previous == CUSTOM_PRESET_INDEX
            || folder_cfg_id == 0
            || !self
                .host
                .config()
                .set_choice(folder_cfg_id, CUSTOM_PRESET_INDEX)
        {
            self.player.reload_library(chosen.clone(), recursive);
        }
        let name = chosen
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("selected folder");
        self.host
            .toast(&format!("PengFM: folder set to {name}"), 3_000);
    }

    fn toggle_shuffle(&self) {
        let next = !self.shuffle.load(Ordering::Acquire);
        self.shuffle.store(next, Ordering::Release);
        self.player.set_shuffle(next);
        let cfg_id = self.shuffle_cfg_id.load(Ordering::Acquire);
        if cfg_id != 0 {
            let _ = self.host.config().set_bool(cfg_id, next);
        }
        self.host.toast(
            if next {
                "PengFM: Shuffle on"
            } else {
                "PengFM: Shuffle off"
            },
            2_000,
        );
    }

    fn toggle_repeat(&self) {
        let next = !self.repeat_one.load(Ordering::Acquire);
        self.repeat_one.store(next, Ordering::Release);
        self.player.set_repeat_one(next);
        let cfg_id = self.repeat_cfg_id.load(Ordering::Acquire);
        if cfg_id != 0 {
            let _ = self.host.config().set_bool(cfg_id, next);
        }
        self.host.toast(
            if next {
                "PengFM: Repeat track on"
            } else {
                "PengFM: Repeat track off"
            },
            2_000,
        );
    }

}

fn with_mod(user: usize, f: impl FnOnce(&PengFmMod)) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if user == 0 {
            return;
        }
        let m = unsafe { &*(user as *const PengFmMod) };
        f(m);
    }));
}

unsafe extern "C" fn on_folder_preset_change(user: usize, _id: ConfigId, index: u32) {
    with_mod(user, |m| {
        m.folder_preset_idx.store(index, Ordering::Release);
        let music_dir = m.active_music_dir();
        let recursive = m.user_cfg.lock().map_or(true, |c| c.recursive);
        m.player.reload_library(music_dir, recursive);
    });
}

unsafe extern "C" fn on_volume_change(user: usize, _id: ConfigId, value: f64) {
    with_mod(user, |m| {
        m.volume_boost_bits
            .store((if value.is_finite() { value.clamp(0.0, 2.0) } else { 1.0 }).to_bits(), Ordering::Release);
    });
}

unsafe extern "C" fn on_auto_level_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.auto_level.store(value, Ordering::Release);
    });
}

unsafe extern "C" fn on_exit_mode_change(user: usize, _id: ConfigId, index: u32) {
    with_mod(user, |m| {
        m.exit_mode.store(index, Ordering::Release);
    });
}

unsafe extern "C" fn on_shuffle_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.shuffle.store(value, Ordering::Release);
        m.player.set_shuffle(value);
    });
}

unsafe extern "C" fn on_repeat_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.repeat_one.store(value, Ordering::Release);
        m.player.set_repeat_one(value);
    });
}

unsafe extern "C" fn on_radio_clock_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.radio_clock.store(value, Ordering::Release);
    });
}

unsafe extern "C" fn on_icon_mode_change(user: usize, _id: ConfigId, index: u32) {
    with_mod(user, |m| {
        m.wheel_icon_mode.store(index, Ordering::Release);
    });
}

unsafe extern "C" fn on_card_mode_change(user: usize, _id: ConfigId, index: u32) {
    with_mod(user, |m| {
        m.card_mode.store(index, Ordering::Release);
    });
}

unsafe extern "C" fn on_spectrum_change(user: usize, _id: ConfigId, value: bool) {
    with_mod(user, |m| {
        m.show_spectrum.store(value, Ordering::Release);
    });
}

unsafe extern "C" fn on_pick_folder_press(user: usize, _id: ConfigId) {
    with_mod(user, |m| {
        m.launch_graphical_folder_picker();
    });
}

unsafe extern "C" fn on_reload_press(user: usize, _id: ConfigId) {
    with_mod(user, |m| {
        let (cfg, warn) = UserConfig::load_or_create(&m.data_dir);
        if let Some(w) = warn {
            m.host.log(LogLevel::Warn, &w);
        }
        overlay::set_custom_logo(cfg.load_custom_logo());
        let recursive = cfg.recursive;
        if let Ok(mut g) = m.user_cfg.lock() {
            *g = cfg;
        }
        let music_dir = m.active_music_dir();
        m.player.reload_library(music_dir, recursive);
    });
}

unsafe extern "C" fn on_next_track(user: usize, _id: ActionId) {
    with_mod(user, |m| { m.request_transport(Transport::Next, "host_hotkey", false); });
}

unsafe extern "C" fn on_prev_track(user: usize, _id: ActionId) {
    with_mod(user, |m| { m.request_transport(Transport::Previous, "host_hotkey", false); });
}

unsafe extern "C" fn on_seek_back(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_active.load(Ordering::Acquire) {
            m.player.seek_delta(-SCRUB_FAST_STEP_SECS);
            let now = now_ns();
            m.last_scrub_at_ns.store(now, Ordering::Release);
            m.manual_card_at_ns.store(now, Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_seek_fwd(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_active.load(Ordering::Acquire) {
            m.player.seek_delta(SCRUB_FAST_STEP_SECS);
            let now = now_ns();
            m.last_scrub_at_ns.store(now, Ordering::Release);
            m.manual_card_at_ns.store(now, Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_vol_up(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_selected.load(Ordering::Acquire) {
            m.adjust_volume(0.05, true);
        }
    });
}

unsafe extern "C" fn on_vol_down(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_selected.load(Ordering::Acquire) {
            m.adjust_volume(-0.05, true);
        }
    });
}

unsafe extern "C" fn on_toggle_pause(user: usize, _id: ActionId) {
    with_mod(user, |m| { m.request_transport(Transport::TogglePause, "host_hotkey", false); });
}

unsafe extern "C" fn on_toggle_shuffle(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_selected.load(Ordering::Acquire) {
            m.toggle_shuffle();
        }
    });
}

unsafe extern "C" fn on_toggle_repeat(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_selected.load(Ordering::Acquire) {
            m.toggle_repeat();
        }
    });
}

unsafe extern "C" fn on_cycle_source(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.track_controls_ready.load(Ordering::Acquire) && m.host.input().window_focused() && m.radio_selected.load(Ordering::Acquire) {
            m.player.cycle_source();
        }
    });
}

unsafe extern "C" fn on_show_card(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        m.manual_card_at_ns.store(now_ns(), Ordering::Release);
    });
}

const MAX_PICKER_OUTPUT: usize = 4096;

struct FolderPicker {
    process: pengvin_mod::programs::Started,
    bytes: Vec<u8>,
}

impl FolderPicker {
    fn new(process: pengvin_mod::programs::Started) -> io::Result<Self> {
        use std::os::fd::AsFd;
        set_nonblocking(process.output.as_fd())?;
        set_nonblocking(process.errors.as_fd())?;
        Ok(Self {
            process,
            bytes: Vec::new(),
        })
    }

    fn poll(&mut self) -> Poll<Option<PathBuf>> {
        // Drain stderr so a noisy picker can finish. Both reads are bounded and nonblocking.
        let _ = self.process.errors.read(&mut [0; MAX_PICKER_OUTPUT]);
        let remaining = MAX_PICKER_OUTPUT + 1 - self.bytes.len();
        let read = (&mut self.process.output)
            .take(remaining as u64)
            .read_to_end(&mut self.bytes);
        if self.bytes.len() > MAX_PICKER_OUTPUT {
            return Poll::Ready(None);
        }
        match read {
            Ok(_) => Poll::Ready(picker_path(&self.bytes)),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
            Err(_) => Poll::Ready(None),
        }
    }
}

fn set_nonblocking(fd: BorrowedFd<'_>) -> io::Result<()> {
    // SAFETY: the descriptor is borrowed from an open file for both fcntl calls.
    let result = unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags == -1 {
            -1
        } else {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK)
        }
    };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn picker_path(bytes: &[u8]) -> Option<PathBuf> {
    let raw = std::str::from_utf8(bytes).ok()?;
    let picked = raw.strip_suffix('\n').unwrap_or(raw);
    let path = PathBuf::from(picked);
    path.is_dir().then_some(path)
}

/// Launches the user's native Linux graphical folder picker (`zenity`, `kdialog`, or `yad`)
/// directly via `host.programs().start` (no shell, `network = false`).
fn pick_directory_dialog(host: Host, start_dir: &std::path::Path) -> Option<FolderPicker> {
    let programs = host.programs();
    let start_str = start_dir.to_string_lossy();
    let zenity_dir = format!("--filename={}/", start_str.trim_end_matches('/'));
    let kdialog_dir = start_str.into_owned();

    let attempts: [Vec<&str>; 3] = [
        vec![
            "zenity",
            "--file-selection",
            "--directory",
            "--title=PengFM - Choose music folder",
            &zenity_dir,
        ],
        vec![
            "kdialog",
            "--getexistingdirectory",
            &kdialog_dir,
            "--title",
            "PengFM - Choose music folder",
        ],
        vec![
            "yad",
            "--file",
            "--directory",
            "--title=PengFM - Choose music folder",
            &zenity_dir,
        ],
    ];

    for argv in attempts {
        match programs
            .start(&argv, None, 0, false)
            .and_then(FolderPicker::new)
        {
            Ok(picker) => return Some(picker),
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => host.log(
                LogLevel::Warn,
                &format!("PengFM: folder picker '{}' failed: {err}", argv[0]),
            ),
        }
    }

    None
}

/// Prefer the live wheel preview when available, otherwise use the native index.
fn wheel_selection(native_selected: bool, tile: wheel::Tile, now: u64) -> bool {
    if tile.at_ns != 0 && now.saturating_sub(tile.at_ns) <= 250_000_000 {
        tile.visible && tile.selected
    } else { native_selected }
}

fn scrub_armed(armed: bool, wheel_open: bool, left: f32, right: f32) -> bool {
    wheel_open && (armed || (left <= 0.12 && right <= 0.12))
}

fn transport_allowed(ready: bool, focused: bool, selected: bool, wheel_selected: bool) -> bool {
    ready && focused && (selected || wheel_selected)
}

fn pad_transport(prev: u32, buttons: u32, held_mask: u32, wheel: bool) -> Option<(Transport, u32)> {
    if !wheel { return None; }
    let shoulders = PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER;
    let button = buttons & shoulders;
    let rising = buttons & !prev & !held_mask;
    match button {
        PAD_RIGHT_SHOULDER if rising & button != 0 => Some((Transport::Next, button)),
        PAD_LEFT_SHOULDER if rising & button != 0 => Some((Transport::Previous, button)),
        _ => None,
    }
}

/// Keeps consumed gamepad buttons masked on subsequent polls until physically released.
fn advance_hold_mask(prev_hold: u32, buttons: u32, newly_consumed: u32) -> u32 {
    (prev_hold & buttons) | (newly_consumed & buttons)
}

declare_mod!(PengFmMod);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_picker_waits_without_blocking_and_preserves_path_whitespace() {
        use std::io::Write;
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;

        let dir = std::env::temp_dir().join(format!("pengfm-picker-{}", std::process::id()));
        let music = dir.join("Music ");
        std::fs::create_dir_all(&music).unwrap();
        let (output, mut dialog_output) = UnixStream::pair().unwrap();
        let (errors, _dialog_errors) = UnixStream::pair().unwrap();
        let mut picker = FolderPicker::new(pengvin_mod::programs::Started {
            pid: 0,
            output: std::fs::File::from(OwnedFd::from(output)),
            errors: std::fs::File::from(OwnedFd::from(errors)),
            extra: Vec::new(),
        })
        .unwrap();
        assert_eq!(picker.poll(), Poll::Pending);
        dialog_output
            .write_all(music.as_os_str().as_encoded_bytes())
            .unwrap();
        assert_eq!(picker.poll(), Poll::Pending);
        dialog_output.write_all(b"\n").unwrap();
        drop(dialog_output);
        let result = picker.poll();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(result, Poll::Ready(Some(music)));
    }

    #[test]
    fn shoulder_transport_is_contextual_and_edge_triggered() {
        let rb = PAD_RIGHT_SHOULDER;
        let lb = PAD_LEFT_SHOULDER;
        assert_eq!(pad_transport(0, rb, 0, true), Some((Transport::Next, rb)));
        assert_eq!(pad_transport(0, lb, 0, true), Some((Transport::Previous, lb)));
        assert_eq!(pad_transport(rb, rb, 0, true), None);
        assert_eq!(pad_transport(0, rb, 0, false), None);
        assert_eq!(pad_transport(0, rb | lb, 0, true), None);
        assert_eq!(pad_transport(0, rb, rb, true), None);
        assert_eq!(pad_transport(0, PAD_X, 0, true), None);
        assert_eq!(pad_transport(rb, rb, 0, true), None);
    }

    #[test]
    fn gamepad_hold_mask_persists_until_release() {
        let rb = PAD_RIGHT_SHOULDER;
        let lb = PAD_LEFT_SHOULDER;
        let hold = advance_hold_mask(0, rb, rb);
        assert_eq!(hold, rb);
        assert_eq!(advance_hold_mask(hold, rb | lb, 0), rb);
        assert_eq!(advance_hold_mask(hold, 0, 0), 0);
    }

    #[test]
    fn seek_waits_for_both_triggers_to_be_released_each_time_wheel_opens() {
        assert!(!scrub_armed(false, true, 0.0, 0.8));
        assert!(!scrub_armed(false, true, 0.7, 0.0));
        assert!(scrub_armed(false, true, 0.0, 0.0));
        assert!(scrub_armed(true, true, 0.0, 0.8));
        assert!(!scrub_armed(true, false, 0.0, 0.8));
    }

    #[test]
    fn transport_requires_focus_and_station_or_wheel_selection() {
        assert!(!transport_allowed(true, true, false, false));
        assert!(transport_allowed(true, true, true, false));
        assert!(transport_allowed(true, true, false, true));
        assert!(!transport_allowed(false, true, true, false));
        assert!(!transport_allowed(true, false, true, false));
    }

    #[test]
    fn wheel_preview_overrides_stale_native_index() {
        let t = wheel::Tile { at_ns: 100, selected: false, visible: true, ..Default::default() };
        assert!(!wheel_selection(true, t, 101));
        assert!(wheel_selection(true, t, 300_000_000));
        assert!(wheel_selection(false, wheel::Tile { selected: true, ..t }, 101));
    }
}
