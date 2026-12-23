// SPDX-License-Identifier: GPL-3.0-or-later
//! Interactive in-game PengFM Queue & Subfolder Playlist overlay (playback controls only;
//! folder selection lives exclusively in PengVIn's Mods menu).

use std::sync::Mutex;

use pengvin_mod::input::{
    PAD_A, PAD_B, PAD_DPAD_DOWN, PAD_DPAD_UP, PAD_LEFT_SHOULDER, PAD_RIGHT_SHOULDER, PAD_X, PAD_Y,
    VK_DOWN, VK_ESCAPE, VK_F9, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
    VK_UP,
};
use pengvin_mod::overlay::Overlay;

use crate::overlay::{
    ACCENT_CYAN, ACCENT_VIOLET, BG_NAVY, BORDER_CYAN, COVER_KEY, LOGO_KEY, OverlaySnapshot,
    TEXT_MUTED, TEXT_WHITE, TRACK_BG, draw_crisp_text, draw_spectrum_bars, fmt_time, hud_sanitize,
    native_body_scale, native_title_scale, truncate_fit,
};
use crate::spectrum::LIVE_SPECTRUM;

const VISIBLE_ROWS: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub enum BrowserAction {
    None,
    Close,
    PlayTrack(usize),
    Prev,
    Next,
    TogglePause,
    SeekDelta(f64),
    ToggleShuffle,
    ToggleRepeat,
    SetFolder(Option<String>),
}

#[derive(Clone, Copy, Default)]
struct HitRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl HitRect {
    fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone, Copy, Default)]
enum TransportKind {
    #[default]
    SeekBack,
    Prev,
    PlayPause,
    Next,
    SeekFwd,
    Shuffle,
    RepeatOne,
}

#[derive(Default)]
struct LayoutHit {
    close_btn: HitRect,
    transport: [(HitRect, TransportKind); 7],
    folder_tabs: Vec<(HitRect, Option<String>)>,
    rows: Vec<(HitRect, usize)>,
}

struct BrowserState {
    open: bool,
    selected_row: usize,
    scroll: usize,
    pointer: Option<(f32, f32)>,
    prev_mouse_left: bool,
    prev_pad_buttons: u32,
    hit: LayoutHit,
}

impl BrowserState {
    const fn new() -> Self {
        Self {
            open: false,
            selected_row: 0,
            scroll: 0,
            pointer: None,
            prev_mouse_left: false,
            prev_pad_buttons: 0,
            hit: LayoutHit {
                close_btn: HitRect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                },
                transport: [(
                    HitRect {
                        x: 0.0,
                        y: 0.0,
                        w: 0.0,
                        h: 0.0,
                    },
                    TransportKind::SeekBack,
                ); 7],
                folder_tabs: Vec::new(),
                rows: Vec::new(),
            },
        }
    }

    fn clamp_cursor(&mut self, len: usize) {
        if len == 0 {
            self.selected_row = 0;
            self.scroll = 0;
            return;
        }
        if self.selected_row >= len {
            self.selected_row = len - 1;
        }
        if self.selected_row < self.scroll {
            self.scroll = self.selected_row;
        } else if self.selected_row >= self.scroll + VISIBLE_ROWS {
            self.scroll = self.selected_row + 1 - VISIBLE_ROWS;
        }
        let max_scroll = len.saturating_sub(VISIBLE_ROWS);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }
}

static UI: Mutex<BrowserState> = Mutex::new(BrowserState::new());

pub fn is_open() -> bool {
    UI.lock().map(|g| g.open).unwrap_or(false)
}

pub fn set_open(open: bool, snap: &OverlaySnapshot) {
    if let Ok(mut g) = UI.lock() {
        g.open = open;
        g.prev_mouse_left = false;
        g.prev_pad_buttons = 0;
        if open {
            if let Some(cur) = snap.current_track_index
                && let Some(pos) = snap.tracks.iter().position(|t| t.index == cur)
            {
                g.selected_row = pos;
            }
            g.clamp_cursor(snap.tracks.len());
        }
    }
}

pub fn set_pointer(pos: Option<(f32, f32)>) {
    if let Ok(mut g) = UI.try_lock() {
        g.pointer = pos;
    }
}

pub fn handle_key(vk: u8, down: bool, snap: &OverlaySnapshot) -> (bool, BrowserAction) {
    let Ok(mut g) = UI.lock() else {
        return (false, BrowserAction::None);
    };
    if !g.open {
        return (false, BrowserAction::None);
    }
    if !down {
        return (true, BrowserAction::None);
    }

    let len = snap.tracks.len();
    g.clamp_cursor(len);

    let action = match vk {
        VK_ESCAPE | VK_F9 => {
            g.open = false;
            BrowserAction::Close
        }
        VK_UP => {
            if len > 0 {
                g.selected_row = if g.selected_row == 0 {
                    len - 1
                } else {
                    g.selected_row - 1
                };
                g.clamp_cursor(len);
            }
            BrowserAction::None
        }
        VK_DOWN => {
            if len > 0 {
                g.selected_row = (g.selected_row + 1) % len;
                g.clamp_cursor(len);
            }
            BrowserAction::None
        }
        VK_PRIOR => {
            g.selected_row = g.selected_row.saturating_sub(VISIBLE_ROWS);
            g.clamp_cursor(len);
            BrowserAction::None
        }
        VK_NEXT => {
            if len > 0 {
                g.selected_row = (g.selected_row + VISIBLE_ROWS).min(len - 1);
                g.clamp_cursor(len);
            }
            BrowserAction::None
        }
        VK_RETURN => snap
            .tracks
            .get(g.selected_row)
            .map_or(BrowserAction::None, |t| BrowserAction::PlayTrack(t.index)),
        VK_SPACE => BrowserAction::TogglePause,
        VK_LEFT => BrowserAction::SeekDelta(-10.0),
        VK_RIGHT => BrowserAction::SeekDelta(10.0),
        VK_TAB => cycle_folder(snap, 1, &mut g),
        _ => BrowserAction::None,
    };

    (true, action)
}

pub fn handle_mouse(
    buttons: u8,
    wheel: i32,
    pointer: Option<(f32, f32)>,
    snap: &OverlaySnapshot,
) -> (bool, BrowserAction) {
    let Ok(mut g) = UI.lock() else {
        return (false, BrowserAction::None);
    };
    if !g.open {
        return (false, BrowserAction::None);
    }
    if pointer.is_some() {
        g.pointer = pointer;
    }

    let len = snap.tracks.len();
    g.clamp_cursor(len);

    if wheel != 0 && len > VISIBLE_ROWS {
        let max_scroll = len - VISIBLE_ROWS;
        if wheel > 0 {
            g.scroll = g.scroll.saturating_sub(2);
        } else {
            g.scroll = (g.scroll + 2).min(max_scroll);
        }
    }

    let left_now = buttons & 1 != 0;
    let clicked = left_now && !g.prev_mouse_left;
    g.prev_mouse_left = left_now;

    if !clicked {
        return (true, BrowserAction::None);
    }

    let Some((px, py)) = g.pointer else {
        return (true, BrowserAction::None);
    };

    if g.hit.close_btn.contains(px, py) {
        g.open = false;
        return (true, BrowserAction::Close);
    }

    for (rect, kind) in g.hit.transport {
        if rect.contains(px, py) {
            let act = match kind {
                TransportKind::SeekBack => BrowserAction::SeekDelta(-10.0),
                TransportKind::Prev => BrowserAction::Prev,
                TransportKind::PlayPause => BrowserAction::TogglePause,
                TransportKind::Next => BrowserAction::Next,
                TransportKind::SeekFwd => BrowserAction::SeekDelta(10.0),
                TransportKind::Shuffle => BrowserAction::ToggleShuffle,
                TransportKind::RepeatOne => BrowserAction::ToggleRepeat,
            };
            return (true, act);
        }
    }

    if let Some(folder) = g
        .hit
        .folder_tabs
        .iter()
        .find(|(rect, _)| rect.contains(px, py))
        .map(|(_, folder)| folder.clone())
    {
        g.selected_row = 0;
        g.scroll = 0;
        return (true, BrowserAction::SetFolder(folder));
    }

    if let Some(track_idx) = g
        .hit
        .rows
        .iter()
        .find(|(rect, _)| rect.contains(px, py))
        .map(|(_, idx)| *idx)
    {
        if let Some(pos) = snap.tracks.iter().position(|t| t.index == track_idx) {
            g.selected_row = pos;
        }
        return (true, BrowserAction::PlayTrack(track_idx));
    }

    (true, BrowserAction::None)
}

pub fn handle_gamepad(buttons: u32, snap: &OverlaySnapshot) -> (u32, BrowserAction) {
    let Ok(mut g) = UI.lock() else {
        return (0, BrowserAction::None);
    };
    if !g.open {
        g.prev_pad_buttons = 0;
        return (0, BrowserAction::None);
    }

    let rising = buttons & !g.prev_pad_buttons;
    g.prev_pad_buttons = buttons;

    let len = snap.tracks.len();
    g.clamp_cursor(len);

    let action = if rising & PAD_B != 0 {
        g.open = false;
        BrowserAction::Close
    } else if rising & PAD_DPAD_UP != 0 {
        if len > 0 {
            g.selected_row = if g.selected_row == 0 {
                len - 1
            } else {
                g.selected_row - 1
            };
            g.clamp_cursor(len);
        }
        BrowserAction::None
    } else if rising & PAD_DPAD_DOWN != 0 {
        if len > 0 {
            g.selected_row = (g.selected_row + 1) % len;
            g.clamp_cursor(len);
        }
        BrowserAction::None
    } else if rising & PAD_A != 0 {
        snap.tracks
            .get(g.selected_row)
            .map_or(BrowserAction::None, |t| BrowserAction::PlayTrack(t.index))
    } else if rising & PAD_X != 0 {
        BrowserAction::TogglePause
    } else if rising & PAD_Y != 0 {
        BrowserAction::ToggleShuffle
    } else if rising & PAD_LEFT_SHOULDER != 0 {
        cycle_folder(snap, -1, &mut g)
    } else if rising & PAD_RIGHT_SHOULDER != 0 {
        cycle_folder(snap, 1, &mut g)
    } else {
        BrowserAction::None
    };

    (
        PAD_A
            | PAD_B
            | PAD_X
            | PAD_Y
            | PAD_DPAD_UP
            | PAD_DPAD_DOWN
            | PAD_LEFT_SHOULDER
            | PAD_RIGHT_SHOULDER,
        action,
    )
}

fn cycle_folder(snap: &OverlaySnapshot, dir: isize, g: &mut BrowserState) -> BrowserAction {
    if snap.folders.is_empty() {
        return BrowserAction::None;
    }
    let total = snap.folders.len() + 1;
    let cur = match &snap.active_folder {
        None => 0usize,
        Some(active) => snap
            .folders
            .iter()
            .position(|f| f == active)
            .map_or(0, |i| i + 1),
    };
    let next = (cur as isize + dir).rem_euclid(total as isize) as usize;
    g.selected_row = 0;
    g.scroll = 0;
    let folder = if next == 0 {
        None
    } else {
        snap.folders.get(next - 1).cloned()
    };
    BrowserAction::SetFolder(folder)
}

pub fn draw(o: &Overlay, snap: &OverlaySnapshot, has_cover: bool) {
    let Ok(mut g) = UI.try_lock() else {
        return;
    };
    if !g.open {
        return;
    }

    let len = snap.tracks.len();
    g.clamp_cursor(len);
    let pointer = g.pointer;

    let ui = (o.height / 1080.0).clamp(0.65, 2.0);
    let panel_w = (760.0 * ui).min(o.width * 0.78);
    let has_tabs = !snap.folders.is_empty();
    let header_h = 54.0 * ui;
    let now_h = 128.0 * ui;
    let tabs_h = if has_tabs { 36.0 * ui } else { 0.0 };
    let row_h = 34.0 * ui;
    let list_h = row_h * VISIBLE_ROWS as f32 + 8.0 * ui;
    let footer_h = 32.0 * ui;
    let pad = 16.0 * ui;

    let panel_h = (header_h + now_h + tabs_h + list_h + footer_h + pad * 2.0).min(o.height * 0.88);
    let px = (o.width - panel_w) * 0.5;
    let py = (o.height - panel_h) * 0.5;

    o.rect(0.0, 0.0, o.width, o.height, [0.01, 0.02, 0.05, 0.55], 0.0);

    let panel_bg = [BG_NAVY[0], BG_NAVY[1], BG_NAVY[2], 0.95];
    o.rect(px, py, panel_w, panel_h, panel_bg, 12.0 * ui);
    o.outline(px, py, panel_w, panel_h, BORDER_CYAN, 12.0 * ui, 1.5 * ui);

    let hx = px + pad;
    let hy = py + pad * 0.75;
    let logo_sz = 34.0 * ui;
    o.image_draw_memory(LOGO_KEY, hx, hy, logo_sz, logo_sz, [1.0; 4], false);

    let s_body = native_body_scale(o.height);
    let s_title = native_title_scale(o.height);

    let station = if snap.station_name.is_empty() {
        "PENGFM".to_owned()
    } else {
        hud_sanitize(&snap.station_name.to_uppercase())
    };
    draw_crisp_text(
        o,
        hx + logo_sz + 10.0 * ui,
        hy + 1.0 * ui,
        &format!("{station} - TRACK QUEUE"),
        s_title,
        ACCENT_CYAN,
        0,
    );
    let sub_info = hud_sanitize(&format!(
        "{} tracks{}",
        snap.tracks.len(),
        snap.active_folder
            .as_deref()
            .map_or(String::new(), |f| format!(" \u{00B7} Folder: {f}"))
    ));
    o.text(
        (hx + logo_sz + 10.0 * ui).round(),
        (hy + 23.0 * ui).round(),
        &sub_info,
        s_body,
        TEXT_MUTED,
        0,
    );

    let close_w = 32.0 * ui;
    let close_h = 28.0 * ui;
    let close_rect = HitRect {
        x: px + panel_w - pad - close_w,
        y: hy + 3.0 * ui,
        w: close_w,
        h: close_h,
    };
    draw_button(o, close_rect, "X", ui, pointer, false);
    g.hit.close_btn = close_rect;

    let mut cy = py + header_h;
    o.line(
        px + pad,
        cy,
        px + panel_w - pad,
        cy,
        [0.0, 0.90, 1.0, 0.25],
        1.0 * ui,
    );
    cy += 10.0 * ui;

    let inner_w = panel_w - pad * 2.0;
    let strip_bg = [0.07, 0.11, 0.21, 0.85];
    o.rect(px + pad, cy, inner_w, now_h - 10.0 * ui, strip_bg, 8.0 * ui);

    let art_sz = 68.0 * ui;
    let art_x = px + pad + 10.0 * ui;
    let art_y = cy + 10.0 * ui;
    let thumb_key = if has_cover { COVER_KEY } else { LOGO_KEY };
    o.image_draw_memory(thumb_key, art_x, art_y, art_sz, art_sz, [1.0; 4], false);

    let info_x = art_x + art_sz + 12.0 * ui;
    let spec_w = 136.0 * ui;
    let spec_x = px + panel_w - pad - 10.0 * ui - spec_w;
    let title_max_w = (spec_x - info_x - 10.0 * ui).max(80.0);

    let title_str = if !snap.has_tracks {
        "Empty folder - pick a music folder in PengVIn settings".to_owned()
    } else if snap.title.is_empty() {
        "PengFM ready".to_owned()
    } else {
        hud_sanitize(&snap.title)
    };
    let fit_title = truncate_fit(o, &title_str, s_title, title_max_w);
    draw_crisp_text(o, info_x, art_y + 1.0 * ui, &fit_title, s_title, TEXT_WHITE, 0);

    let artist_line = if !snap.artist.is_empty() {
        hud_sanitize(&snap.artist)
    } else if snap.has_tracks {
        "Unknown artist".to_owned()
    } else {
        String::new()
    };
    let fit_artist = truncate_fit(o, &artist_line, s_body, title_max_w);
    draw_crisp_text(
        o,
        info_x,
        art_y + 26.0 * ui,
        &fit_artist,
        s_body,
        TEXT_MUTED,
        0,
    );

    let mut badge_x = info_x;
    if !snap.format_badge.is_empty() {
        let bs = s_body;
        let (bw, bh) = o.measure(&snap.format_badge, bs);
        let pw = bw + 12.0 * ui;
        let ph = bh + 6.0 * ui;
        o.rect(
            badge_x,
            art_y + 44.0 * ui,
            pw,
            ph,
            [0.55, 0.36, 0.96, 0.28],
            4.0 * ui,
        );
        o.outline(
            badge_x,
            art_y + 44.0 * ui,
            pw,
            ph,
            [0.55, 0.36, 0.96, 0.75],
            4.0 * ui,
            1.0 * ui,
        );
        o.text(
            (badge_x + 6.0 * ui).round(),
            (art_y + 47.0 * ui).round(),
            &snap.format_badge,
            bs,
            ACCENT_CYAN,
            0,
        );
        badge_x += pw + 10.0 * ui;
    }
    if snap.duration_secs > 0.0 {
        let time_str = format!(
            "{} / {}",
            fmt_time(snap.position_secs),
            fmt_time(snap.duration_secs)
        );
        o.text(
            badge_x.round(),
            (art_y + 47.0 * ui).round(),
            &time_str,
            s_body,
            TEXT_MUTED,
            0,
        );
    }

    if snap.show_spectrum {
        let bars = LIVE_SPECTRUM.read();
        draw_spectrum_bars(
            o,
            spec_x,
            art_y + 4.0 * ui,
            spec_w,
            art_sz - 8.0 * ui,
            &bars,
            1.0,
        );
    }

    let prog_y = art_y + art_sz + 8.0 * ui;
    let prog_x = px + pad + 10.0 * ui;
    let prog_w = inner_w - 20.0 * ui;
    let prog_h = 4.0 * ui;
    o.rect(prog_x, prog_y, prog_w, prog_h, TRACK_BG, prog_h * 0.5);
    if snap.duration_secs > 0.0 {
        let ratio = (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0) as f32;
        let fw = prog_w * ratio;
        if fw > 1.0 {
            let corners = [ACCENT_CYAN, ACCENT_VIOLET, ACCENT_VIOLET, ACCENT_CYAN];
            o.rect_gradient(prog_x, prog_y, fw, prog_h, &corners);
        }
    }

    let btn_y = prog_y + prog_h + 7.0 * ui;
    let btn_h = 24.0 * ui;
    let pause_lbl = if snap.user_paused { "Resume" } else { "Pause" };
    let labels: [(&str, TransportKind, bool); 7] = [
        ("-10s", TransportKind::SeekBack, false),
        ("Prev", TransportKind::Prev, false),
        (pause_lbl, TransportKind::PlayPause, snap.user_paused),
        ("Next", TransportKind::Next, false),
        ("+10s", TransportKind::SeekFwd, false),
        ("Shuffle", TransportKind::Shuffle, snap.shuffle),
        ("Repeat 1", TransportKind::RepeatOne, snap.repeat_one),
    ];
    let gap = 6.0 * ui;
    let btn_w = (prog_w - gap * 6.0) / 7.0;
    for (i, (label, kind, active)) in labels.into_iter().enumerate() {
        let rect = HitRect {
            x: prog_x + i as f32 * (btn_w + gap),
            y: btn_y,
            w: btn_w,
            h: btn_h,
        };
        draw_button(o, rect, label, ui, pointer, active);
        g.hit.transport[i] = (rect, kind);
    }

    cy += now_h + 4.0 * ui;

    g.hit.folder_tabs.clear();
    if has_tabs {
        let mut tx = px + pad;
        let tab_h = 26.0 * ui;
        let ts = s_body;
        let max_x = px + panel_w - pad;

        let mut tab_defs: Vec<(String, Option<String>)> = vec![("All".to_owned(), None)];
        for f in snap.folders.iter() {
            tab_defs.push((hud_sanitize(f), Some(f.clone())));
        }

        for (name, val) in tab_defs {
            let label = truncate_fit(o, &name, ts, 130.0 * ui);
            let (tw, _) = o.measure(&label, ts);
            let w = tw + 18.0 * ui;
            if tx + w > max_x {
                break;
            }
            let rect = HitRect {
                x: tx,
                y: cy,
                w,
                h: tab_h,
            };
            let active = snap.active_folder == val;
            draw_button(o, rect, &label, ui, pointer, active);
            g.hit.folder_tabs.push((rect, val));
            tx += w + 6.0 * ui;
        }
        cy += tabs_h;
    }

    let list_x = px + pad;
    let list_w = inner_w;
    g.hit.rows.clear();

    o.rect(
        list_x,
        cy,
        list_w,
        list_h,
        [0.03, 0.05, 0.10, 0.85],
        8.0 * ui,
    );
    o.outline(
        list_x,
        cy,
        list_w,
        list_h,
        [1.0, 1.0, 1.0, 0.10],
        8.0 * ui,
        1.0 * ui,
    );

    o.push_clip(list_x + 2.0, cy + 2.0, list_w - 4.0, list_h - 4.0);
    let end = (g.scroll + VISIBLE_ROWS).min(len);
    for (vis_idx, row_idx) in (g.scroll..end).enumerate() {
        let item = &snap.tracks[row_idx];
        let ry = cy + 4.0 * ui + vis_idx as f32 * row_h;
        let r_rect = HitRect {
            x: list_x + 4.0 * ui,
            y: ry,
            w: list_w - 14.0 * ui,
            h: row_h - 2.0 * ui,
        };
        let is_current = snap.current_track_index == Some(item.index);
        let is_selected = row_idx == g.selected_row;
        let is_hover = pointer.is_some_and(|(mx, my)| r_rect.contains(mx, my));

        if is_selected || is_hover {
            let bg = if is_selected {
                [0.55, 0.36, 0.96, 0.34]
            } else {
                [0.0, 0.90, 1.0, 0.14]
            };
            o.rect(r_rect.x, r_rect.y, r_rect.w, r_rect.h, bg, 5.0 * ui);
        } else if is_current {
            o.rect(
                r_rect.x,
                r_rect.y,
                r_rect.w,
                r_rect.h,
                [0.0, 0.90, 1.0, 0.16],
                5.0 * ui,
            );
        }

        let num_str = if is_current {
            ">".to_owned()
        } else {
            format!("{:02}", row_idx + 1)
        };
        let num_color = if is_current { ACCENT_CYAN } else { TEXT_MUTED };
        o.text(
            (r_rect.x + 8.0 * ui).round(),
            (r_rect.y + 8.0 * ui).round(),
            &num_str,
            s_body,
            num_color,
            0,
        );

        let dur_str = if item.duration_secs > 0.0 {
            fmt_time(item.duration_secs)
        } else {
            "--:--".to_owned()
        };
        let right_x = (r_rect.x + r_rect.w - 8.0 * ui).round();
        o.text(right_x, (r_rect.y + 8.0 * ui).round(), &dur_str, s_body, TEXT_MUTED, 2);

        let fmt_x = (right_x - 56.0 * ui).round();
        let fmt_fit = truncate_fit(o, &item.format_badge, s_body, 115.0 * ui);
        o.text(
            fmt_x,
            (r_rect.y + 8.0 * ui).round(),
            &fmt_fit,
            s_body,
            [0.64, 0.56, 0.96, 0.95],
            2,
        );

        let title_x = (r_rect.x + 38.0 * ui).round();
        let text_max = (fmt_x - 120.0 * ui - title_x).max(80.0);
        let display = hud_sanitize(&if !item.artist.is_empty() {
            format!("{} - {}", item.title, item.artist)
        } else {
            item.title.clone()
        });
        let display_fit = truncate_fit(o, &display, s_body, text_max);
        let title_col = if is_current { ACCENT_CYAN } else { TEXT_WHITE };
        o.text(
            title_x,
            (r_rect.y + 8.0 * ui).round(),
            &display_fit,
            s_body,
            title_col,
            0,
        );

        g.hit.rows.push((r_rect, item.index));
    }

    if len > VISIBLE_ROWS {
        let sb_x = list_x + list_w - 7.0 * ui;
        let sb_y = cy + 6.0 * ui;
        let sb_h = list_h - 12.0 * ui;
        let thumb_h = (sb_h * VISIBLE_ROWS as f32 / len as f32).max(20.0 * ui);
        let max_scroll = (len - VISIBLE_ROWS) as f32;
        let thumb_y = sb_y + (sb_h - thumb_h) * (g.scroll as f32 / max_scroll);
        o.rect(sb_x, sb_y, 3.0 * ui, sb_h, TRACK_BG, 1.5 * ui);
        o.rect(sb_x, thumb_y, 3.0 * ui, thumb_h, ACCENT_CYAN, 1.5 * ui);
    }
    o.pop_clip();

    let foot_y = (py + panel_h - footer_h + 7.0 * ui).round();
    o.text(
        (px + panel_w * 0.5).round(),
        foot_y,
        "Arrows/Mouse: Navigate | Enter/A: Play | Tab/LB-RB: Folder | Space/X: Pause | Esc/F9/B: Close",
        s_body,
        TEXT_MUTED,
        1,
    );
}

fn draw_button(
    o: &Overlay,
    r: HitRect,
    label: &str,
    ui: f32,
    pointer: Option<(f32, f32)>,
    active: bool,
) {
    let hover = pointer.is_some_and(|(mx, my)| r.contains(mx, my));
    let bg = if active {
        [0.0, 0.90, 1.0, 0.28]
    } else if hover {
        [0.55, 0.36, 0.96, 0.32]
    } else {
        [1.0, 1.0, 1.0, 0.08]
    };
    let border = if active {
        BORDER_CYAN
    } else if hover {
        [0.55, 0.36, 0.96, 0.85]
    } else {
        [1.0, 1.0, 1.0, 0.18]
    };
    o.rect(r.x, r.y, r.w, r.h, bg, 5.0 * ui);
    o.outline(r.x, r.y, r.w, r.h, border, 5.0 * ui, 1.0 * ui);
    let ts = native_body_scale(o.height);
    let clean = hud_sanitize(label);
    let (_, th) = o.measure(&clean, ts);
    let fg = if active { ACCENT_CYAN } else { TEXT_WHITE };
    o.text(
        (r.x + r.w * 0.5).round(),
        (r.y + (r.h - th) * 0.5).round(),
        &clean,
        ts,
        fg,
        1,
    );
}
