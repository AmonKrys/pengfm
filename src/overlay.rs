// SPDX-License-Identifier: GPL-3.0-or-later
//! PengFM HUD overlay: FM wheel icon/cover art, contextual control panel, Lafy-style "Now Playing" card
//! with live 16-band neon spectrum visualizer.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};

use pengvin_mod::overlay::Overlay;

use crate::mem::now_ns;
use crate::spectrum::{BAND_COUNT, LIVE_SPECTRUM};
use crate::title::HOOK_GATE;
use crate::wheel::{self, Tile};

const DEFAULT_LOGO: &[u8] = include_bytes!("../assets/logo.png");
pub const LOGO_KEY: u64 = 0x504E_4746_4C4F_474F;
pub const COVER_KEY: u64 = 0x504E_4746_434F_5652;

const CARD_HOLD_NS: u64 = 5_500_000_000;
const CARD_FADE_IN_NS: u64 = 250_000_000;
const CARD_FADE_OUT_NS: u64 = 650_000_000;

// PengFM palette: deep navy + neon cyan + electric violet
pub const BG_NAVY: [f32; 4] = [0.04, 0.06, 0.13, 0.90];
pub const BORDER_CYAN: [f32; 4] = [0.00, 0.90, 1.00, 0.85];
pub const ACCENT_CYAN: [f32; 4] = [0.00, 0.90, 1.00, 1.00];
pub const ACCENT_VIOLET: [f32; 4] = [0.55, 0.36, 0.96, 1.00];
pub const TRACK_BG: [f32; 4] = [1.00, 1.00, 1.00, 0.14];
pub const TEXT_WHITE: [f32; 4] = [0.96, 0.98, 1.00, 1.00];
pub const TEXT_MUTED: [f32; 4] = [0.70, 0.78, 0.90, 0.95];

#[derive(Clone, Debug)]
pub struct OverlaySnapshot {
    pub station_name: String,
    pub title: String,
    pub artist: String,
    pub format_badge: String,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub track_revision: u64,
    pub track_changed_at_ns: u64,
    pub cover_bytes: Option<Arc<[u8]>>,
    pub playing: bool,
    pub user_paused: bool,
    pub shuffle: bool,
    pub repeat_one: bool,
    pub wheel_open: bool,
    pub paused: bool,
    pub cinematic: bool,
    pub selected: bool,
    pub has_tracks: bool,
    pub active_folder: Option<String>,
    pub can_cycle_source: bool,
    pub volume_gain: f32,
    /// 0 = album cover (fallback PengFM logo), 1 = always PengFM logo
    pub wheel_icon_mode: u32,
    /// 0 = on track change, 1 = always while playing, 2 = off
    pub card_mode: u32,
    pub show_spectrum: bool,
    pub exterior_active: bool,
    pub manual_card_at_ns: u64,
}

impl Default for OverlaySnapshot {
    fn default() -> Self {
        Self {
            station_name: String::new(),
            title: String::new(),
            artist: String::new(),
            format_badge: String::new(),
            position_secs: 0.0,
            duration_secs: 0.0,
            track_revision: 0,
            track_changed_at_ns: 0,
            cover_bytes: None,
            playing: false,
            user_paused: false,
            shuffle: true,
            repeat_one: false,
            wheel_open: false,
            paused: false,
            cinematic: false,
            selected: false,
            has_tracks: false,
            active_folder: None,
            can_cycle_source: false,
            volume_gain: 1.0,
            wheel_icon_mode: 0,
            card_mode: 0,
            show_spectrum: true,
            exterior_active: false,
            manual_card_at_ns: 0,
        }
    }
}

struct GpuCache {
    custom_logo: Option<Vec<u8>>,
    logo_uploaded: bool,
    cover_uploaded_rev: Option<u64>,
    has_cover: bool,
    snap: OverlaySnapshot,
}

static STATE: OnceLock<Mutex<GpuCache>> = OnceLock::new();

fn state() -> &'static Mutex<GpuCache> {
    STATE.get_or_init(|| {
        Mutex::new(GpuCache {
            custom_logo: None,
            logo_uploaded: false,
            cover_uploaded_rev: None,
            has_cover: false,
            snap: OverlaySnapshot::default(),
        })
    })
}

pub fn set_custom_logo(bytes: Option<Vec<u8>>) {
    if let Ok(mut g) = state().lock() {
        g.custom_logo = bytes;
        g.logo_uploaded = false;
    }
}

pub fn publish(snap: OverlaySnapshot) {
    if let Ok(mut g) = state().try_lock() {
        g.snap = snap;
    }
}

pub fn draw(o: &Overlay) {
    if HOOK_GATE.load(Ordering::Acquire) == 0 {
        return;
    }
    let Ok(mut g) = state().try_lock() else {
        return;
    };

    let now = now_ns();
    ensure_textures(o, &mut g);

    let tile = wheel::latest_tile();
    let wheel_active = HOOK_GATE.load(Ordering::Acquire) != 0
        && g.snap.wheel_open
        && !g.snap.paused
        && tile.visible
        && tile.at_ns != 0
        && now.saturating_sub(tile.at_ns) <= 250_000_000;

    if wheel_active {
        draw_wheel_icon(o, &g, tile);
        if tile.selected && !g.snap.cinematic { draw_wheel_controls(o, &g.snap, tile); }
    }

    if !g.snap.paused && !g.snap.cinematic && !g.snap.wheel_open && g.snap.has_tracks {
        draw_now_playing_card(o, &g, now);
    }

}

fn ensure_textures(o: &Overlay, g: &mut GpuCache) {
    if !g.logo_uploaded {
        o.image_release_memory(LOGO_KEY);
        let bytes = g.custom_logo.as_deref().unwrap_or(DEFAULT_LOGO);
        g.logo_uploaded = o.image_load_memory(LOGO_KEY, bytes).is_some();
        if !g.logo_uploaded && g.custom_logo.is_some() {
            g.logo_uploaded = o.image_load_memory(LOGO_KEY, DEFAULT_LOGO).is_some();
        }
    }

    if g.cover_uploaded_rev != Some(g.snap.track_revision) {
        o.image_release_memory(COVER_KEY);
        g.has_cover = g
            .snap
            .cover_bytes
            .as_deref()
            .filter(|b| !b.is_empty())
            .is_some_and(|b| o.image_load_memory(COVER_KEY, b).is_some());
        g.cover_uploaded_rev = Some(g.snap.track_revision);
    }
}

fn active_image_key(g: &GpuCache) -> u64 {
    if g.snap.wheel_icon_mode == 0 && g.has_cover {
        COVER_KEY
    } else {
        LOGO_KEY
    }
}

fn draw_wheel_icon(o: &Overlay, g: &GpuCache, tile: Tile) {
    let r = tile.rect;
    let c = tile.clip;
    o.push_clip(
        c.x * o.width,
        c.y * o.height,
        c.w * o.width,
        c.h * o.height,
    );
    o.image_draw_memory(
        active_image_key(g),
        r.x * o.width,
        r.y * o.height,
        r.w * o.width,
        r.h * o.height,
        [1.0, 1.0, 1.0, 1.0],
        false,
    );
    o.pop_clip();
}

/// Read-only wheel controls; choose a screen region outside the measured radio viewport.
fn draw_wheel_controls(o: &Overlay, snap: &OverlaySnapshot, tile: Tile) {
    if !o.width.is_finite() || !o.height.is_finite() || o.width < 480.0 || o.height < 360.0 { return; }
    let ui = (o.height / 1080.0).clamp(0.65, 2.2);
    let margin = 24.0 * ui;
    let scale = native_body_scale(o.height);
    let (_, text_h) = o.measure("Hg", scale);
    let row_h = (text_h + 7.0 * ui).max(18.0 * ui);
    let width = (340.0 * ui).min(o.width * 0.40);
    let height = row_h * 6.0 + 26.0 * ui;
    let (cx, cy, cw, ch) = (tile.clip.x * o.width, tile.clip.y * o.height,
                          tile.clip.w * o.width, tile.clip.h * o.height);
    let candidates = [(o.width-width-margin, margin), (margin, margin),
                      (o.width-width-margin, o.height-height-margin), (margin, o.height-height-margin)];
    let Some((x,y)) = candidates.into_iter().find(|&(x,y)| x >= 0.0 && y >= 0.0
        && x+width <= o.width && y+height <= o.height
        && (x+width+margin <= cx || x >= cx+cw+margin || y+height+margin <= cy || y >= cy+ch+margin)) else { return; };
    o.rect(x,y,width,height,[0.035,0.045,0.065,0.90],6.0*ui);
    let pad = 12.0*ui;
    let max_w = width - 2.0*pad;
    let source = hud_sanitize(snap.active_folder.as_deref().unwrap_or("All music"));
    let status = if !snap.has_tracks { "No tracks - add music" }
        else if snap.user_paused { "Paused" } else if snap.playing { "Playing" } else { "Ready / preview" };
    let rows = [format!("{source} | {status}"),
                if snap.duration_secs.is_finite() && snap.duration_secs > 0.0 {
                    format!("{} / {}  |  Gain {}%", fmt_time(snap.position_secs), fmt_time(snap.duration_secs), (snap.volume_gain*100.0).round() as u32)
                } else { format!("{}  |  Gain {}%", fmt_time(snap.position_secs), (snap.volume_gain*100.0).round() as u32) },
                "LB  Previous       RB  Next".into(),
                "LT  Rewind          RT  Forward".into(),
                "B  Volume -         Y  Volume +".into(),
                if snap.can_cycle_source { "X  Music source  |  Stick  Radio".into() }
                else { "Stick  Radio  |  Pause key: Pause".into() }];
    o.push_clip(x,y,width,height);
    for (i, row) in rows.iter().enumerate() {
        let text = truncate_fit(o,row,scale,max_w);
        draw_crisp_text(o,x+pad,y+pad+i as f32*row_h,&text,scale,
                        if i==0 { TEXT_WHITE } else { TEXT_MUTED },0);
    }
    let bar_y = y+height-8.0*ui;
    o.rect(x+pad,bar_y,max_w,3.0*ui,TRACK_BG,1.5*ui);
    if snap.position_secs.is_finite() && snap.duration_secs.is_finite() && snap.duration_secs > 0.0 {
        let fraction = (snap.position_secs/snap.duration_secs).clamp(0.0,1.0) as f32;
        if fraction>0.0 { o.rect(x+pad,bar_y,max_w*fraction,3.0*ui,ACCENT_CYAN,1.5*ui); }
    }
    o.pop_clip();
}

fn card_alpha(snap: &OverlaySnapshot, now: u64) -> f32 {
    if snap.card_mode == 2 {
        return 0.0;
    }
    if snap.card_mode == 1 {
        return if snap.playing || (snap.selected && snap.user_paused) {
            1.0
        } else {
            0.0
        };
    }
    let trigger_at = snap.track_changed_at_ns.max(snap.manual_card_at_ns);
    if trigger_at == 0 || (!snap.playing && snap.manual_card_at_ns < trigger_at) {
        return 0.0;
    }
    let elapsed = now.saturating_sub(trigger_at);
    let total = CARD_FADE_IN_NS + CARD_HOLD_NS + CARD_FADE_OUT_NS;
    if elapsed >= total {
        return 0.0;
    }
    if elapsed < CARD_FADE_IN_NS {
        elapsed as f32 / CARD_FADE_IN_NS as f32
    } else if elapsed <= CARD_FADE_IN_NS + CARD_HOLD_NS {
        1.0
    } else {
        let out = elapsed - (CARD_FADE_IN_NS + CARD_HOLD_NS);
        1.0 - (out as f32 / CARD_FADE_OUT_NS as f32)
    }
}

fn draw_now_playing_card(o: &Overlay, g: &GpuCache, now: u64) {
    let alpha = card_alpha(&g.snap, now);
    if alpha <= 0.01 {
        return;
    }

    let ui = (o.height / 1080.0).clamp(0.65, 2.2);
    let margin_x = (28.0 * ui).round();
    let margin_bottom = (240.0 * ui).round();

    let show_spec = g.snap.show_spectrum;
    let spec_h = if show_spec { (26.0 * ui).round() } else { 0.0 };
    let art_size = (82.0 * ui).round();
    let pad = (14.0 * ui).round();
    let card_w = (448.0 * ui).min(o.width * 0.42).round();
    let bar_h = (4.0 * ui).round().max(3.0);
    let spec_gap = if show_spec { (8.0 * ui).round() } else { 0.0 };
    let bar_gap = (8.0 * ui).round();
    let card_h = (pad + art_size + spec_gap + spec_h + bar_gap + bar_h + pad).round();
    let x = margin_x;
    let y = (o.height - margin_bottom - card_h).max((24.0 * ui).round()).round();

    let bg = mul_alpha([BG_NAVY[0], BG_NAVY[1], BG_NAVY[2], 0.93], alpha);
    let border = mul_alpha(BORDER_CYAN, alpha * 0.88);
    o.rect(x, y, card_w, card_h, bg, (10.0 * ui).round());
    o.outline(x, y, card_w, card_h, border, (10.0 * ui).round(), (1.5 * ui).max(1.0));

    let thumb_key = if g.has_cover { COVER_KEY } else { LOGO_KEY };
    let art_x = (x + pad).round();
    let art_y = (y + pad).round();
    o.image_draw_memory(
        thumb_key,
        art_x,
        art_y,
        art_size,
        art_size,
        [1.0, 1.0, 1.0, alpha],
        false,
    );
    o.outline(
        art_x,
        art_y,
        art_size,
        art_size,
        mul_alpha([0.0, 0.90, 1.0, 0.35], alpha),
        0.0,
        1.0,
    );

    let tx = (art_x + art_size + 14.0 * ui).round();
    let right_edge = (x + card_w - pad).round();
    let max_text_w = (right_edge - tx).max(0.0);
    if max_text_w < 32.0 { return; }

    let station = if g.snap.station_name.is_empty() {
        "PENGFM".to_owned()
    } else {
        g.snap.station_name.to_uppercase()
    };
    let station = format!("{} / {}", station, g.snap.active_folder.as_deref().unwrap_or("All music"));
    let status_badge = if g.snap.user_paused {
        format!("{station} \u{00B7} PAUSED")
    } else if g.snap.exterior_active {
        format!("{station} \u{00B7} 3D EXTERIOR")
    } else if !g.snap.format_badge.is_empty() {
        format!("{station} \u{00B7} {}", g.snap.format_badge)
    } else if g.snap.repeat_one {
        format!("{station} \u{00B7} REPEAT")
    } else if g.snap.shuffle {
        format!("{station} \u{00B7} SHUFFLE")
    } else {
        station
    };

    // Exact 1:1 native Inter atlas scales (PengVIn already scales by display height).
    let s_body = native_body_scale(o.height);
    let s_title = native_title_scale(o.height);

    let (_, h_body) = o.measure("Hg", s_body);
    let (_, h_title) = o.measure("Hg", s_title);
    let line_gap = ((art_size - (h_body * 2.0 + h_title)) * 0.5).clamp(4.0 * ui, 12.0 * ui);
    let y_head = art_y + 1.0;
    let y_title = (y_head + h_body + line_gap).round();
    let y_artist = (y_title + h_title + line_gap).round();

    o.push_clip(tx, y, max_text_w, card_h);
    let head_clean = hud_sanitize(&status_badge);
    let head_fit = truncate_fit(o, &head_clean, s_body, max_text_w);
    draw_crisp_text(
        o,
        tx,
        y_head,
        &head_fit,
        s_body,
        mul_alpha(ACCENT_CYAN, alpha),
        0,
    );

    let title_clean = hud_sanitize(&g.snap.title);
    let title = truncate_fit(o, &title_clean, s_title, max_text_w);
    draw_crisp_text(
        o,
        tx,
        y_title,
        &title,
        s_title,
        mul_alpha(TEXT_WHITE, alpha),
        0,
    );

    let time_str = if g.snap.duration_secs > 0.0 {
        format!(
            "{} / {}",
            fmt_time(g.snap.position_secs),
            fmt_time(g.snap.duration_secs)
        )
    } else {
        String::new()
    };
    let time_w = if time_str.is_empty() {
        0.0
    } else {
        o.measure(&time_str, s_body).0 + 12.0 * ui
    };
    let artist_max_w = (max_text_w - time_w).max(0.0);

    let sub = if !g.snap.artist.is_empty() {
        hud_sanitize(&g.snap.artist)
    } else {
        fmt_time(g.snap.position_secs)
    };
    let sub_fit = if artist_max_w > 20.0 { truncate_fit(o, &sub, s_body, artist_max_w) } else { String::new() };
    draw_crisp_text(
        o,
        tx,
        y_artist,
        &sub_fit,
        s_body,
        mul_alpha([0.82, 0.88, 0.96, 0.98], alpha),
        0,
    );

    if !time_str.is_empty() {
        draw_crisp_text(
            o,
            right_edge,
            y_artist,
            &time_str,
            s_body,
            mul_alpha(TEXT_MUTED, alpha),
            2,
        );
    }
    o.pop_clip();

    let bar_w = (card_w - pad * 2.0).round();
    let bar_x = (x + pad).round();

    if show_spec {
        let bars = LIVE_SPECTRUM.read();
        let sy = (art_y + art_size + spec_gap).round();
        draw_spectrum_bars(o, bar_x, sy, bar_w, spec_h, &bars, alpha);
    }

    let bar_y = (y + card_h - pad - bar_h).round();
    o.rect(
        bar_x,
        bar_y,
        bar_w,
        bar_h,
        mul_alpha(TRACK_BG, alpha),
        bar_h * 0.5,
    );
    if g.snap.duration_secs > 0.0 {
        let ratio = (g.snap.position_secs / g.snap.duration_secs).clamp(0.0, 1.0) as f32;
        let fill_w = bar_w * ratio;
        if fill_w > 1.0 {
            let corners = [
                mul_alpha(ACCENT_CYAN, alpha),
                mul_alpha(ACCENT_VIOLET, alpha),
                mul_alpha(ACCENT_VIOLET, alpha),
                mul_alpha(ACCENT_CYAN, alpha),
            ];
            o.rect_gradient(bar_x, bar_y, fill_w, bar_h, &corners);
        }
    }
}

/// Renders 16 crisp vertical neon cyan->violet spectrum bars inside `[x..x+w, y..y+h]`.
pub fn draw_spectrum_bars(
    o: &Overlay,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bars: &[f32; BAND_COUNT],
    alpha: f32,
) {
    if w <= 8.0 || h <= 4.0 {
        return;
    }
    let gap = (w * 0.014).clamp(2.0, 5.0).round();
    let bw = ((w - gap * (BAND_COUNT - 1) as f32) / BAND_COUNT as f32).max(2.0);
    let radius = (h * 0.08).clamp(1.0, 2.5).min(bw * 0.25);
    let min_h = (h * 0.10).clamp(2.0, 3.5);

    for (i, &level) in bars.iter().enumerate() {
        let t = i as f32 / (BAND_COUNT - 1) as f32;
        let r = ACCENT_CYAN[0] + (ACCENT_VIOLET[0] - ACCENT_CYAN[0]) * t;
        let g = ACCENT_CYAN[1] + (ACCENT_VIOLET[1] - ACCENT_CYAN[1]) * t;
        let b = ACCENT_CYAN[2] + (ACCENT_VIOLET[2] - ACCENT_CYAN[2]) * t;

        let shaped = level.clamp(0.0, 1.0).powf(0.85);
        let bx = (x + i as f32 * (bw + gap)).round();
        let bh = (h * shaped).max(min_h).round();
        let by = (y + (h - bh)).round();

        // Subtle rectangular column slot behind each bar
        o.rect(bx, y, bw, h, [1.0, 1.0, 1.0, 0.06 * alpha], radius);
        // Active neon bar
        let bar_alpha = (0.45 + 0.55 * shaped) * alpha;
        o.rect(bx, by, bw, bh, [r, g, b, bar_alpha], radius);
    }
}

/// Exact 1:1 native PengVIn Inter atlas scale for body/secondary text (`Font::Value`).
/// PengVIn's `text_spec` already selects the base atlas (`1000` @ 1080p, `1333` @ 1440p, `2000` @ 4K).
pub fn native_body_scale(_height: f32) -> f32 {
    1.0
}

/// Exact 1:1 native PengVIn Inter atlas scale one step larger for crisp song titles (`Font::Value`).
pub fn native_title_scale(height: f32) -> f32 {
    if height >= 2160.0 {
        1.35
    } else if height >= 1440.0 {
        // 1333 * (2000 / 1333) == 2000 -> 1:1 texel-for-pixel on the 2000 atlas (20px cap)
        2000.0 / 1333.0
    } else {
        // 1000 * 1.333 == 1333 -> 1:1 texel-for-pixel on the 1333 atlas (13px cap)
        1333.0 / 1000.0
    }
}

/// Draws pixel-snapped HUD text with a subtle 1px dark drop-shadow for crisp readability.
pub fn draw_crisp_text(
    o: &Overlay,
    x: f32,
    y: f32,
    text: &str,
    scale: f32,
    color: [f32; 4],
    align: i32,
) {
    let sx = x.round();
    let sy = y.round();
    o.text(
        sx + 1.0,
        sy + 1.0,
        text,
        scale,
        [0.0, 0.0, 0.0, (0.72 * color[3]).clamp(0.0, 1.0)],
        align,
    );
    o.text(sx, sy, text, scale, color, align);
}

/// Folds accented Latin characters and common typographic punctuation into the 100 glyphs
/// supported by PengVIn's built-in `font.bin` (ASCII 32..=126 + `°µ·×–`) so tracks never show `?`.
pub fn hud_sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if (ch.is_ascii() && !ch.is_ascii_control())
            || matches!(ch, '\u{00B0}' | '\u{00B5}' | '\u{00B7}' | '\u{00D7}' | '\u{2013}')
        {
            out.push(ch);
            continue;
        }
        match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
            'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'Å' => out.push('A'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'É' | 'È' | 'Ê' | 'Ë' => out.push('E'),
            'í' | 'ì' | 'î' | 'ï' => out.push('i'),
            'Í' | 'Ì' | 'Î' | 'Ï' => out.push('I'),
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' => out.push('o'),
            'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => out.push('O'),
            'ú' | 'ù' | 'û' | 'ü' => out.push('u'),
            'Ú' | 'Ù' | 'Û' | 'Ü' => out.push('U'),
            'ç' => out.push('c'),
            'Ç' => out.push('C'),
            'ñ' => out.push('n'),
            'Ñ' => out.push('N'),
            'ý' | 'ÿ' => out.push('y'),
            'Ý' => out.push('Y'),
            '—' | '―' | '−' => out.push('-'),
            '•' | '∙' | '⋅' => out.push('\u{00B7}'),
            '’' | '‘' | '´' | '`' => out.push('\''),
            '“' | '”' | '«' | '»' => out.push('"'),
            '…' => out.push_str("..."),
            '\u{00A0}' | '\t' | '\n' | '\r' => out.push(' '),
            _ if ch.is_control() => {}
            _ => out.push(' '),
        }
    }
    out
}

fn mul_alpha(mut c: [f32; 4], alpha: f32) -> [f32; 4] {
    c[3] *= alpha;
    c
}

pub fn fmt_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}

pub fn truncate_fit(o: &Overlay, text: &str, scale: f32, max_w: f32) -> String {
    let (w, _) = o.measure(text, scale);
    if w <= max_w {
        return text.to_owned();
    }
    let mut out = String::new();
    for ch in text.chars() {
        out.push(ch);
        let probe = format!("{out}...");
        if o.measure(&probe, scale).0 > max_w {
            out.pop();
            return format!("{out}...");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_mm_ss_cleanly() {
        assert_eq!(fmt_time(0.0), "00:00");
        assert_eq!(fmt_time(65.9), "01:05");
        assert_eq!(fmt_time(3661.0), "61:01");
    }

    #[test]
    fn sanitizes_portuguese_accents_and_unsupported_punctuation_for_hud_font() {
        assert_eq!(
            hud_sanitize("Legião Urbana — Coração • Você"),
            "Legiao Urbana - Coracao \u{00B7} Voce"
        );
        assert_eq!(
            hud_sanitize("PENGFM \u{00B7} MP3 320k"),
            "PENGFM \u{00B7} MP3 320k"
        );
    }

    #[test]
    fn native_scales_match_pengvin_font_atlases_1_to_1() {
        // 1080p base=1000 -> title hits 1333 atlas exactly; 1440p base=1333 -> title hits 2000 atlas exactly.
        assert!((1000.0 * native_title_scale(1080.0) - 1333.0).abs() < 0.5);
        assert!((1333.0 * native_title_scale(1440.0) - 2000.0).abs() < 0.5);
        assert!((native_body_scale(1440.0) - 1.0).abs() < 1e-6);
    }
}
