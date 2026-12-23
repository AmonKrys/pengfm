// SPDX-License-Identifier: GPL-3.0-or-later
//! PengFM: local-music FM radio station for PengVIn (title build 1.0.2.1, ABI v1.6).
//!
//! Controls match Lafy Music defaults:
//! - Track Next / Prev / Pause: END / HOME / PAUSE (or Numpad 6 / 4 / 5) · Gamepad: RB+A / RB+B / RB+X
//! - Scrubbing (fast-forward / rewind): Hold D-Pad Left + RT (fwd) / LT (back) (half-press = 1s,
//!   full-press = 5s, repeating every 0.25s) · Keyboard: Hold Numpad 3 / Numpad 1 (or Ctrl+] / Ctrl+[)
//! - Volume: ] / [ (or Numpad 8 / 2) · Gamepad on open wheel (no bumpers): Y (+5%) / B (-5%)
//! - Shuffle: Numpad * (or Ctrl+Shift+S) · Queue overlay: F9

mod browser_ui;
mod config_file;
mod dsp;
mod library;
mod loudness;
mod mem;
mod metadata;
mod overlay;
mod player;
mod spectrum;
mod station_label;
mod title;
mod wheel;

use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use pengvin_mod::actions::{ActionId, KeyChord};
use pengvin_mod::config::ConfigId;
use pengvin_mod::input::{
    BLOCK_KEYBOARD, BLOCK_MOUSE, BLOCK_PAD_NAV, MOD_CTRL, MOD_SHIFT, PAD_A, PAD_B, PAD_DPAD_LEFT,
    PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER, PAD_X, PAD_Y, Pad, VK_END, VK_F9, VK_HOME, VK_M,
    VK_MULTIPLY, VK_NUMPAD1, VK_NUMPAD2, VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6,
    VK_NUMPAD8, VK_OEM_4, VK_OEM_6, VK_PAUSE, VK_R, VK_S,
};
use pengvin_mod::overlay::Overlay;
use pengvin_mod::{Host, LogLevel, NativeMod, declare_mod};

use crate::browser_ui::BrowserAction;
use crate::config_file::{
    CUSTOM_PRESET_INDEX, DEFAULT_PRESET_INDEX, FolderPreset, UserConfig, discover_folder_presets,
};
use crate::dsp::AcousticParams;
use crate::mem::{TitleServices, now_ns};
use crate::metadata::WheelMetadata;
use crate::overlay::OverlaySnapshot;
use crate::player::{AudioState, PlayerHandle};
use crate::title::Title;

const EXIT_MODES: &[&str] = &["3D exterior acoustics (muffled)", "Pause on vehicle exit"];
const ICON_MODES: &[&str] = &["Album art (fallback to logo)", "Always PengFM logo"];
const CARD_MODES: &[&str] = &["On track change", "Always visible", "Off"];

// Lafy Music exact repeat timings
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
    user_cfg: Arc<Mutex<UserConfig>>,
    title: Mutex<Title>,
    player: Arc<PlayerHandle>,
    reg_error_logged: AtomicBool,
    // Live PengVIn settings
    folder_cfg_id: AtomicU32,
    folder_preset_idx: Arc<AtomicU32>,
    folder_picker_busy: Arc<AtomicBool>,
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
    // Live input state for Lafy-style gamepad & numpad controls
    radio_active: AtomicBool,
    radio_selected: AtomicBool,
    wheel_open_unpaused: AtomicBool,
    prev_pad_buttons: [AtomicU32; 4],
    pad_hold_mask: [AtomicU32; 4],
    pad_scrub_next_ns: AtomicU64,
    pad_vol_next_ns: AtomicU64,
    key_scrub_next_ns: AtomicU64,
}

impl NativeMod for PengFmMod {
    const HAS_OVERLAY: bool = true;
    const HAS_KEY_LISTENER: bool = true;
    const HAS_MOUSE_LISTENER: bool = true;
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
                "PengFM 0.4.1 initialized (station='{}', folder={})",
                cfg.station_name,
                music_dir.display()
            ),
        );

        let player = Arc::new(PlayerHandle::spawn(host, services, data_dir.clone()));

        Ok(Self {
            host,
            services,
            data_dir,
            folder_presets,
            user_cfg: Arc::new(Mutex::new(cfg)),
            title: Mutex::new(title),
            player,
            reg_error_logged: AtomicBool::new(false),
            folder_cfg_id: AtomicU32::new(0),
            folder_preset_idx: Arc::new(AtomicU32::new(0)),
            folder_picker_busy: Arc::new(AtomicBool::new(false)),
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
            radio_active: AtomicBool::new(false),
            radio_selected: AtomicBool::new(false),
            wheel_open_unpaused: AtomicBool::new(false),
            prev_pad_buttons: [const { AtomicU32::new(0) }; 4],
            pad_hold_mask: [const { AtomicU32::new(0) }; 4],
            pad_scrub_next_ns: AtomicU64::new(0),
            pad_vol_next_ns: AtomicU64::new(0),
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
            0.25,
            2.0,
            0.05,
            Some(on_volume_change),
            user,
        ) {
            self.volume_cfg_id.store(id, Ordering::Release);
            self.volume_boost_bits
                .store(cfg.get_float(id).to_bits(), Ordering::Release);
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
            "Draw 16 live frequency bars on the Now Playing card and queue overlay.",
            true,
            Some(on_spectrum_change),
            user,
        ) {
            self.show_spectrum
                .store(cfg.get_bool(id), Ordering::Release);
        }

        let music_dir = self.active_music_dir();
        let recursive = self.user_cfg.lock().map_or(true, |c| c.recursive);
        let shuffle = self.shuffle.load(Ordering::Acquire);
        let repeat_one = self.repeat_one.load(Ordering::Acquire);
        self.player
            .load_initial(music_dir, recursive, shuffle, repeat_one);

        // Lafy Music keyboard defaults (all remappable in Pause -> Settings -> PengVIn -> Mods).
        let actions = host.actions();
        let _ = actions
            .action("next_track", "Next track")
            .description("Skip to the next track (END, Numpad 6, or RB+A).")
            .default_key(KeyChord::key(VK_END))
            .consume(false)
            .on_trigger(on_next_track, user);

        let _ = actions
            .action("prev_track", "Previous track")
            .description("Restart or go to the previous track (HOME, Numpad 4, or RB+B).")
            .default_key(KeyChord::key(VK_HOME))
            .consume(false)
            .on_trigger(on_prev_track, user);

        let _ = actions
            .action("toggle_pause", "Pause / Resume")
            .description("Pause or resume playback (PAUSE, Numpad 5, or RB+X).")
            .default_key(KeyChord::key(VK_PAUSE))
            .on_trigger(on_toggle_pause, user);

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
            .description("Seek forward 5 seconds (hold D-Pad Left + RT or Numpad 3).")
            .default_key(KeyChord::new(VK_OEM_6, MOD_CTRL))
            .on_trigger(on_seek_fwd, user);

        let _ = actions
            .action("seek_back", "Rewind (-5s)")
            .description("Seek backward 5 seconds (hold D-Pad Left + LT or Numpad 1).")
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
            .action("open_browser", "Open track queue")
            .description("Open the PengFM track queue and subfolder filter overlay.")
            .default_key(KeyChord::key(VK_F9))
            .on_trigger(on_toggle_browser, user);

        let _ = actions
            .action("show_card", "Show Now Playing card")
            .description("Display the Now Playing card briefly.")
            .default_key(KeyChord::new(VK_M, MOD_CTRL))
            .on_trigger(on_show_card, user);

        // Remappable Lafy numpad bindings (gated on PengFM being selected).
        let _ = actions
            .action("numpad_next", "Next track (Numpad)")
            .description("Skip to the next track using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD6))
            .consume(false)
            .on_trigger(on_next_track, user);

        let _ = actions
            .action("numpad_prev", "Previous track (Numpad)")
            .description("Restart or go to the previous track using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD4))
            .consume(false)
            .on_trigger(on_prev_track, user);

        let _ = actions
            .action("numpad_pause", "Pause / Resume (Numpad)")
            .description("Pause or resume playback using the numpad.")
            .default_key(KeyChord::key(VK_NUMPAD5))
            .consume(false)
            .on_trigger(on_toggle_pause, user);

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
        if !player_ready {
            self.player.update_audio_state(AudioState::default());
            self.radio_active.store(false, Ordering::Release);
            self.radio_selected.store(false, Ordering::Release);
            self.wheel_open_unpaused.store(false, Ordering::Release);
            return;
        }

        let Ok(mut title) = self.title.lock() else {
            return;
        };

        match title.ensure_registered(&self.services) {
            Ok(true) => {
                self.reg_error_logged.store(false, Ordering::Relaxed);
            }
            Ok(false) => {
                self.player.update_audio_state(AudioState::default());
                return;
            }
            Err(err) => {
                if !self.reg_error_logged.swap(true, Ordering::Relaxed) {
                    self.host.log(
                        LogLevel::Error,
                        &format!("PengFM: radio wheel registration failed: {err}"),
                    );
                }
                self.player.update_audio_state(AudioState::default());
                return;
            }
        }

        let Some(state) = title.sample(&self.services) else {
            self.player.update_audio_state(AudioState::default());
            return;
        };

        if browser_ui::is_open() {
            if state.paused {
                self.close_browser();
            } else {
                self.host
                    .input()
                    .block_title(BLOCK_KEYBOARD | BLOCK_MOUSE | BLOCK_PAD_NAV);
                browser_ui::set_pointer(self.host.input().pointer_pos());
            }
        }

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
            !state.paused && (should_play || (state.seated && state.selected)),
            Ordering::Release,
        );
        self.wheel_open_unpaused
            .store(state.wheel_open && !state.paused && state.selected, Ordering::Release);

        // Held-key Lafy scrubbing (Numpad 3 forward / Numpad 1 rewind).
        if !state.paused && !browser_ui::is_open() && self.host.input().window_focused() {
            self.poll_lafy_scrub(should_play);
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
            powered: snap.playing,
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
            current_track_index: snap.current_track_index,
            active_folder: snap.active_folder,
            folders: snap.folders,
            tracks: snap.tracks,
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

    fn on_key(&self, vk: u8, down: bool, _repeats: u16, _modifiers: u8) -> bool {
        if !browser_ui::is_open() {
            return false;
        }
        let snap = overlay::latest_snapshot();
        let (consumed, action) = browser_ui::handle_key(vk, down, &snap);
        self.apply_browser_action(action);
        consumed
    }

    fn on_mouse(&self, buttons: u8, _dx: i32, _dy: i32, wheel: i32) -> bool {
        if !browser_ui::is_open() {
            return false;
        }
        let snap = overlay::latest_snapshot();
        let pointer = self.host.input().pointer_pos();
        let (consumed, action) = browser_ui::handle_mouse(buttons, wheel, pointer, &snap);
        self.apply_browser_action(action);
        consumed
    }

    fn on_gamepad(&self, slot: u32, connected: bool, pad: &mut Pad) -> u32 {
        let idx = slot as usize;
        if idx >= 4 {
            return 0;
        }
        if !connected {
            self.prev_pad_buttons[idx].store(0, Ordering::Release);
            self.pad_hold_mask[idx].store(0, Ordering::Release);
            return 0;
        }
        if browser_ui::is_open() {
            let snap = overlay::latest_snapshot();
            let (mask, action) = browser_ui::handle_gamepad(pad.buttons, &snap);
            if matches!(action, BrowserAction::Close) {
                self.pad_hold_mask[idx].fetch_or(PAD_B, Ordering::AcqRel);
                self.prev_pad_buttons[idx].store(pad.buttons, Ordering::Release);
            }
            self.apply_browser_action(action);
            return mask;
        }

        let prev = self.prev_pad_buttons[idx].swap(pad.buttons, Ordering::AcqRel);
        let rising = pad.buttons & !prev;
        let prev_hold = self.pad_hold_mask[idx].load(Ordering::Acquire);
        let now = now_ns();
        let mut newly_consumed = 0u32;

        let active = self.radio_active.load(Ordering::Acquire);
        let selected = self.radio_selected.load(Ordering::Acquire);
        let wheel_open = self.wheel_open_unpaused.load(Ordering::Acquire);

        // 1. Lafy track controls (work anytime PengFM is selected/playing, wheel open or closed):
        //    RB + A = Next track, RB + B = Previous track, RB + X = Pause / Resume.
        let rb_held = pad.buttons & PAD_RIGHT_SHOULDER != 0;
        if selected && rb_held {
            if rising & PAD_A != 0 {
                self.player.next_track();
                self.manual_card_at_ns.store(now, Ordering::Release);
                newly_consumed |= PAD_A;
            } else if rising & PAD_B != 0 {
                self.player.prev_track();
                self.manual_card_at_ns.store(now, Ordering::Release);
                newly_consumed |= PAD_B;
            } else if rising & PAD_X != 0 {
                self.player.toggle_pause();
                self.manual_card_at_ns.store(now, Ordering::Release);
                newly_consumed |= PAD_X;
            }
        }

        let hold = advance_hold_mask(prev_hold, pad.buttons, newly_consumed);
        self.pad_hold_mask[idx].store(hold, Ordering::Release);
        let mut consumed = hold;

        // 2. Lafy scrubbing (hold D-Pad Left + RT = forward, LT = rewind):
        //    half trigger (0.12..0.78) = 1s steps; full trigger (>0.78) = 5s steps; repeats at 4 Hz.
        let scrub_hold = pad.buttons & PAD_DPAD_LEFT != 0;
        if active && scrub_hold && (pad.right_trigger > 0.12 || pad.left_trigger > 0.12) {
            let (dir, trig) = if pad.right_trigger >= pad.left_trigger {
                (1.0, pad.right_trigger)
            } else {
                (-1.0, pad.left_trigger)
            };
            let step = if trig > 0.78 { SCRUB_FAST_STEP_SECS } else { 1.0 };
            let next_at = self.pad_scrub_next_ns.load(Ordering::Relaxed);
            if next_at == 0 || now >= next_at {
                self.player.seek_delta(dir * step);
                self.last_scrub_at_ns.store(now, Ordering::Release);
                self.manual_card_at_ns.store(now, Ordering::Release);
                self.pad_scrub_next_ns
                    .store(now + SCRUB_REPEAT_NS, Ordering::Relaxed);
            }
        } else {
            self.pad_scrub_next_ns.store(0, Ordering::Relaxed);
        }

        // 3. Lafy wheel volume (on open FM wheel, no LB/RB held):
        //    Y = Volume +5%, B = Volume -5% (immediate first step, 0.45s delay, then 0.12s repeat).
        let shoulders_held = pad.buttons & (PAD_LEFT_SHOULDER | PAD_RIGHT_SHOULDER) != 0;
        let wheel_vol_up =
            wheel_open && !shoulders_held && (pad.buttons & PAD_Y != 0) && (hold & PAD_Y == 0);
        let wheel_vol_down =
            wheel_open && !shoulders_held && (pad.buttons & PAD_B != 0) && (hold & PAD_B == 0);
        if wheel_vol_up || wheel_vol_down {
            let first = rising & (PAD_Y | PAD_B) != 0;
            let next_at = self.pad_vol_next_ns.load(Ordering::Relaxed);
            if first {
                self.adjust_volume(if wheel_vol_up { 0.05 } else { -0.05 }, true);
                self.pad_vol_next_ns
                    .store(now + VOL_FIRST_DELAY_NS, Ordering::Relaxed);
            } else if next_at != 0 && now >= next_at {
                self.adjust_volume(if wheel_vol_up { 0.05 } else { -0.05 }, true);
                self.pad_vol_next_ns
                    .store(now + VOL_REPEAT_NS, Ordering::Relaxed);
            }
            if wheel_vol_up {
                consumed |= PAD_Y;
            }
            if wheel_vol_down {
                consumed |= PAD_B;
            }
        } else {
            self.pad_vol_next_ns.store(0, Ordering::Relaxed);
        }

        consumed
    }

    fn shutdown(&self) {
        if browser_ui::is_open() {
            self.close_browser();
        }
        self.player.shutdown();
        if let Ok(title) = self.title.lock() {
            title.restore(&self.services);
        }
        self.host.log(LogLevel::Info, "PengFM shut down");
    }
}

impl PengFmMod {
    fn poll_lafy_scrub(&self, active: bool) {
        let input = self.host.input();
        let now = now_ns();

        // Held Numpad 3 = scrub forward (+1s every 0.25s), Numpad 1 = scrub backward (-1s every 0.25s).
        let fwd = input.is_key_down(VK_NUMPAD3);
        let back = input.is_key_down(VK_NUMPAD1);
        if active && (fwd || back) {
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

    fn open_browser(&self) {
        let snap = overlay::latest_snapshot();
        if snap.paused {
            return;
        }
        browser_ui::set_open(true, &snap);
        let input = self.host.input();
        let _ = input.focus(true);
        input.set_cursor_visible(true);
    }

    fn close_browser(&self) {
        let snap = overlay::latest_snapshot();
        browser_ui::set_open(false, &snap);
        let input = self.host.input();
        input.set_cursor_visible(false);
        let _ = input.focus(false);
    }

    fn adjust_volume(&self, delta: f64, show_toast: bool) {
        let cur = f64::from_bits(self.volume_boost_bits.load(Ordering::Acquire));
        let next = ((cur + delta) * 20.0).round() / 20.0;
        let next = next.clamp(0.25, 2.0);
        self.volume_boost_bits
            .store(next.to_bits(), Ordering::Release);
        let cfg_id = self.volume_cfg_id.load(Ordering::Acquire);
        if cfg_id != 0 {
            let _ = self.host.config().set_float(cfg_id, next);
        }
        if show_toast {
            let now = now_ns();
            let prev = self.last_vol_toast_ns.load(Ordering::Relaxed);
            if prev == 0 || now.saturating_sub(prev) >= VOL_TOAST_MIN_GAP_NS {
                self.last_vol_toast_ns.store(now, Ordering::Relaxed);
                let pct = (next * 100.0).round() as u32;
                self.host.toast(&format!("PengFM: Volume {pct}%"), 1_400);
            }
        }
    }

    fn launch_graphical_folder_picker(&self) {
        if self.folder_picker_busy.swap(true, Ordering::AcqRel) {
            self.host
                .toast("PengFM: folder picker is already open", 2_000);
            return;
        }
        let host = self.host;
        let data_dir = self.data_dir.clone();
        let start_dir = self.active_music_dir();
        let user_cfg = Arc::clone(&self.user_cfg);
        let player = Arc::clone(&self.player);
        let preset_idx = Arc::clone(&self.folder_preset_idx);
        let folder_cfg_id = self.folder_cfg_id.load(Ordering::Acquire);
        let busy = Arc::clone(&self.folder_picker_busy);

        let spawned = thread::Builder::new()
            .name("pengfm-folder-picker".to_owned())
            .spawn(move || {
                struct ClearBusy(Arc<AtomicBool>);
                impl Drop for ClearBusy {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _guard = ClearBusy(busy);

                match pick_directory_dialog(host, &start_dir) {
                    PickerOutcome::Selected(chosen) => {
                        let recursive = if let Ok(mut cfg) = user_cfg.lock() {
                            cfg.music_dir = chosen.to_string_lossy().into_owned();
                            if let Err(err) = cfg.save(&data_dir) {
                                host.log(
                                    LogLevel::Warn,
                                    &format!("PengFM: failed to save config.toml: {err}"),
                                );
                            }
                            cfg.recursive
                        } else {
                            true
                        };
                        let prev_idx = preset_idx.swap(CUSTOM_PRESET_INDEX, Ordering::AcqRel);
                        if folder_cfg_id != 0 && prev_idx != CUSTOM_PRESET_INDEX {
                            if !host.config().set_choice(folder_cfg_id, CUSTOM_PRESET_INDEX) {
                                player.reload_library(chosen.clone(), recursive);
                            }
                        } else {
                            player.reload_library(chosen.clone(), recursive);
                        }
                        let name = chosen
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("selected folder");
                        host.toast(&format!("PengFM: folder set to {name}"), 3_000);
                    }
                    PickerOutcome::Cancelled => {}
                    PickerOutcome::NoTool => {
                        host.toast(
                            "PengFM: install zenity, kdialog, or yad for the folder picker",
                            3_500,
                        );
                    }
                }
            });

        if spawned.is_err() {
            self.folder_picker_busy.store(false, Ordering::Release);
        }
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

    fn apply_browser_action(&self, action: BrowserAction) {
        match action {
            BrowserAction::None => {}
            BrowserAction::Close => self.close_browser(),
            BrowserAction::PlayTrack(idx) => {
                self.player.jump_to_track(idx);
                self.manual_card_at_ns.store(now_ns(), Ordering::Release);
            }
            BrowserAction::Prev => self.player.prev_track(),
            BrowserAction::Next => self.player.next_track(),
            BrowserAction::TogglePause => self.player.toggle_pause(),
            BrowserAction::SeekDelta(delta) => {
                self.player.seek_delta(delta);
                self.last_scrub_at_ns.store(now_ns(), Ordering::Release);
            }
            BrowserAction::ToggleShuffle => self.toggle_shuffle(),
            BrowserAction::ToggleRepeat => self.toggle_repeat(),
            BrowserAction::SetFolder(folder) => self.player.set_folder_filter(folder),
        }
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
            .store(value.to_bits(), Ordering::Release);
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

unsafe extern "C" fn on_toggle_browser(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if browser_ui::is_open() {
            m.close_browser();
        } else {
            m.open_browser();
        }
    });
}

unsafe extern "C" fn on_next_track(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.player.next_track();
            m.manual_card_at_ns.store(now_ns(), Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_prev_track(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.player.prev_track();
            m.manual_card_at_ns.store(now_ns(), Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_seek_back(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_active.load(Ordering::Acquire) {
            m.player.seek_delta(-SCRUB_FAST_STEP_SECS);
            let now = now_ns();
            m.last_scrub_at_ns.store(now, Ordering::Release);
            m.manual_card_at_ns.store(now, Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_seek_fwd(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_active.load(Ordering::Acquire) {
            m.player.seek_delta(SCRUB_FAST_STEP_SECS);
            let now = now_ns();
            m.last_scrub_at_ns.store(now, Ordering::Release);
            m.manual_card_at_ns.store(now, Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_vol_up(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.adjust_volume(0.05, true);
        }
    });
}

unsafe extern "C" fn on_vol_down(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.adjust_volume(-0.05, true);
        }
    });
}

unsafe extern "C" fn on_toggle_pause(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.player.toggle_pause();
            m.manual_card_at_ns.store(now_ns(), Ordering::Release);
        }
    });
}

unsafe extern "C" fn on_toggle_shuffle(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.toggle_shuffle();
        }
    });
}

unsafe extern "C" fn on_toggle_repeat(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        if m.radio_selected.load(Ordering::Acquire) {
            m.toggle_repeat();
        }
    });
}

unsafe extern "C" fn on_show_card(user: usize, _id: ActionId) {
    with_mod(user, |m| {
        m.manual_card_at_ns.store(now_ns(), Ordering::Release);
    });
}

enum PickerOutcome {
    Selected(PathBuf),
    Cancelled,
    NoTool,
}

/// Launches the user's native Linux graphical folder picker (`zenity`, `kdialog`, or `yad`)
/// directly via `host.programs().start` (no shell, `network = false`).
fn pick_directory_dialog(host: Host, start_dir: &std::path::Path) -> PickerOutcome {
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
        match programs.start(&argv, None, 0, false) {
            Ok(started) => {
                let mut raw = String::new();
                let _ = started.output.take(4096).read_to_string(&mut raw);
                let picked = raw.trim();
                if picked.is_empty() {
                    return PickerOutcome::Cancelled;
                }
                let path = PathBuf::from(picked);
                if path.is_dir() {
                    return PickerOutcome::Selected(path);
                }
                return PickerOutcome::Cancelled;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                host.log(
                    LogLevel::Warn,
                    &format!("PengFM: folder picker '{}' failed: {err}", argv[0]),
                );
                continue;
            }
        }
    }

    PickerOutcome::NoTool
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
    fn gamepad_hold_mask_persists_until_release() {
        // Rising RB+A latches PAD_A.
        let hold1 = advance_hold_mask(0, PAD_RIGHT_SHOULDER | PAD_A, PAD_A);
        assert_eq!(hold1, PAD_A);

        // Poll 2: A still held (even with RB released) stays masked.
        let hold2 = advance_hold_mask(hold1, PAD_A, 0);
        assert_eq!(hold2, PAD_A);

        // Poll 3: A released clears the mask.
        let hold3 = advance_hold_mask(hold2, 0, 0);
        assert_eq!(hold3, 0);

        // Closing queue latches PAD_B; poll 2 keeps PAD_B masked until released.
        let b_latched = advance_hold_mask(PAD_B, PAD_B, 0);
        assert_eq!(b_latched, PAD_B);
        let b_held_with_other = advance_hold_mask(b_latched, PAD_B | PAD_X, 0);
        assert_eq!(b_held_with_other, PAD_B);
        assert_eq!(advance_hold_mask(b_held_with_other, PAD_X, 0), 0);
    }
}
