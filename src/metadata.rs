// SPDX-License-Identifier: GPL-3.0-or-later
//! Radio wheel layout hook (`0x530D5E0`) updating station name and track/artist text fields.
//!
//! Derived from PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later).

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::Ordering;

use pengvin_mod::Host;
use pengvin_mod::hooks::Regs;

use crate::mem::TitleServices;
use crate::title::HOOK_GATE;
use crate::wheel::{CLASS_TEXT, SCREEN};

const MEDIA: u32 = 0xf73e_c61a;
const SONG: u32 = 0x9809_dd82;
const ARTIST: u32 = 0x9cd9_cb41;
const TEXT: u32 = 0xb5a7_cd47;
const RAW: u32 = 0x6844_ca32;

#[derive(Clone, Debug, Default)]
pub struct WheelMetadata {
    pub station_name: String,
    pub title: String,
    pub artist: String,
    pub source: Option<String>,
    pub user_paused: bool,
    pub has_tracks: bool,
    pub scrubbing: bool,
    pub position_secs: f64,
    pub duration_secs: f64,
}

static META: Mutex<WheelMetadata> = Mutex::new(WheelMetadata {
    station_name: String::new(),
    title: String::new(),
    artist: String::new(),
    source: None,
    user_paused: false,
    has_tracks: false,
    scrubbing: false,
    position_secs: 0.0,
    duration_secs: 0.0,
});

static SERVICES: OnceLock<TitleServices> = OnceLock::new();

thread_local! {
    static SETTING: Cell<bool> = const { Cell::new(false) };
    static WRITTEN: RefCell<[Option<WrittenText>; 3]> = const { RefCell::new([None, None, None]) };
}

struct WrittenText {
    context: usize,
    slots: usize,
    index: usize,
    widget: usize,
    original: Vec<u8>,
    value: Vec<u8>,
}

pub fn publish(meta: WheelMetadata) {
    if let Ok(mut guard) = META.lock() {
        *guard = meta;
    }
}

pub fn validate(s: &TitleServices) -> bool {
    [
        (
            0x530d5e0,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b][..],
        ),
        (
            0x530d3f2,
            &[0x48, 0x89, 0xf1, 0xe8, 0xe6, 0x01, 0x00, 0x00][..],
        ),
        (
            0x530d61d,
            &[
                0x48, 0x8b, 0x86, 0xe8, 0x12, 0x00, 0x00, 0x48, 0x8b, 0x0c, 0xf8,
            ][..],
        ),
        (
            0x22b8850,
            &[
                0x56, 0x48, 0x83, 0xec, 0x30, 0x8b, 0x02, 0x3d, 0x31, 0xca, 0x44, 0x68,
            ][..],
        ),
        (
            0xb84d20,
            &[
                0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0xe8, 0x23, 0x03, 0, 0,
            ][..],
        ),
    ]
    .iter()
    .all(|(r, b)| s.matches(*r, b))
        && s.ptr(s.base + CLASS_TEXT + 0x168) == Some(s.base + 0x22b8850)
}

pub fn stage(host: Host, s: &TitleServices) -> bool {
    let _ = SERVICES.set(*s);
    unsafe {
        host.hooks().stage_entry(
            s.base + 0x530d5e0,
            &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20],
            Some(layout_hook),
            None,
            0,
            Some(&HOOK_GATE),
        )
    }
}

fn read_text(s: &TitleServices, widget: usize) -> Option<Vec<u8>> {
    let p = s.u64(widget + 0x190)? as usize;
    if p == 0 {
        return Some(vec![0]);
    }
    let mut out = Vec::new();
    for i in 0..512 {
        let b = s.u8(p + i)?;
        out.push(b);
        if b == 0 {
            return Some(out);
        }
    }
    None
}

fn widget_name(s: &TitleServices, widget: usize) -> Option<u32> {
    if s.ptr(widget)? != s.base + CLASS_TEXT || s.u32(widget + 0x80)? != SCREEN {
        return None;
    }
    s.u32(widget + 0x134)
}

fn registry(s: &TitleServices, context: usize) -> Option<(usize, usize)> {
    let count = s.u32(context + 0x12e4)? as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    Some((s.ptr(context + 0x12e8)?, count))
}

fn live(s: &TitleServices, context: usize, index: usize, expected: u32) -> Option<usize> {
    let (slots, count) = registry(s, context)?;
    if index >= count {
        return None;
    }
    let widget = s.ptr(slots + index * 8)?;
    (widget_name(s, widget)? == expected && s.u32(widget + 0x130)? as usize == index)
        .then_some(widget)
}

fn bounded_cstr(value: &str) -> Vec<u8> {
    let raw = value.as_bytes();
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let mut end = end.min(191);
    while end > 0 && end < raw.len() && raw[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    let mut out = raw[..end].to_vec();
    out.push(0);
    out
}

fn matches_station_name(raw_nul: &[u8], station_name: &str) -> bool {
    let expected = if station_name.is_empty() {
        "PengFM"
    } else {
        station_name
    };
    raw_nul
        .strip_suffix(&[0])
        .is_some_and(|t| t.eq_ignore_ascii_case(expected.as_bytes()))
}

fn owned(s: &TitleServices, context: usize, label: usize, station_name: &str) -> bool {
    crate::wheel::selected(s, context).unwrap_or_else(|| {
        live(s, context, label, MEDIA)
            .and_then(|w| read_text(s, w))
            .is_some_and(|v| matches_station_name(&v, station_name))
    })
}

fn bind(
    s: &TitleServices,
    context: usize,
    label: usize,
    index: usize,
    expected: u32,
    station_name: &str,
    value: &[u8],
) -> Option<()> {
    if !owned(s, context, label, station_name) {
        return None;
    }
    let widget = live(s, context, index, expected)?;
    let original = read_text(s, widget)?;
    if original.as_slice() == value {
        return Some(());
    }
    s.call(0x22b8850, &[widget as u64, &TEXT as *const u32 as u64])?;
    if live(s, context, index, expected)? != widget || !owned(s, context, label, station_name) {
        return None;
    }
    s.call(0xb84d20, &[widget as u64, value.as_ptr() as u64])?;
    if live(s, context, index, expected)? != widget {
        return None;
    }
    if let Some(field) = [MEDIA, SONG, ARTIST].iter().position(|n| *n == expected) {
        let (slots, _) = registry(s, context)?;
        WRITTEN.with(|written| {
            let mut written = written.borrow_mut();
            let original = match written[field].take() {
                Some(previous)
                    if previous.context == context
                        && previous.slots == slots
                        && previous.index == index
                        && previous.widget == widget
                        && previous.value == original =>
                {
                    previous.original
                }
                _ => original,
            };
            written[field] = Some(WrittenText {
                context,
                slots,
                index,
                widget,
                original,
                value: value.to_vec(),
            });
        });
    }
    s.call(0x22b8850, &[widget as u64, &RAW as *const u32 as u64])?;
    Some(())
}

fn clear_written(s: &TitleServices, context: usize, label: usize, station_name: &str) {
    let written = WRITTEN.with(|w| std::mem::take(&mut *w.borrow_mut()));
    for (entry, expected) in written.into_iter().zip([MEDIA, SONG, ARTIST]) {
        let Some(entry) = entry else { continue };
        if entry.context != context
            || registry(s, context).map(|r| r.0) != Some(entry.slots)
            || live(s, context, entry.index, expected) != Some(entry.widget)
            || read_text(s, entry.widget).as_deref() != Some(entry.value.as_slice())
            || owned(s, context, label, station_name)
            || (expected == SONG && entry.value == b"OFF\0")
        {
            continue;
        }
        let value = if expected == MEDIA {
            entry.original.as_slice()
        } else {
            b" \0"
        };
        if s.call(0xb84d20, &[entry.widget as u64, value.as_ptr() as u64])
            .is_some()
            && live(s, context, entry.index, expected) == Some(entry.widget)
        {
            let _ = s.call(0x22b8850, &[entry.widget as u64, &RAW as *const u32 as u64]);
        }
    }
}

fn refresh(s: &TitleServices, context: usize) -> Option<()> {
    let (slots, count) = registry(s, context)?;
    let meta = META.try_lock().ok()?.clone();
    let Some(fields) = crate::wheel::fields(s, context, slots, count) else {
        return Some(());
    };
    crate::wheel::update(s, context);

    let label = fields[0]?;
    let station_name = if meta.station_name.is_empty() {
        "PengFM"
    } else {
        meta.station_name.as_str()
    };
    let preview = owned(s, context, label, station_name);
    if !preview {
        clear_written(s, context, label, station_name);
        return Some(());
    }

    let station_cstr = bounded_cstr(station_name);
    bind(s, context, label, label, MEDIA, station_name, &station_cstr)?;

    let song = fields[1]?;
    let base_song = if !meta.has_tracks {
        "No tracks in folder".to_owned()
    } else if meta.user_paused {
        format!("Paused | {}", meta.title)
    } else if fields[2].is_none() && !meta.artist.is_empty() && !meta.title.is_empty() {
        format!("{} - {}", meta.title, meta.artist)
    } else if !meta.title.is_empty() {
        meta.title.clone()
    } else {
        " ".to_owned()
    };

    let song_line = if meta.scrubbing && meta.duration_secs > 0.0 {
        let pos = crate::overlay::fmt_time(meta.position_secs);
        let dur = crate::overlay::fmt_time(meta.duration_secs);
        bounded_cstr(&format!("[{pos} / {dur}]  {base_song}"))
    } else {
        bounded_cstr(&base_song)
    };

    bind(s, context, label, song, SONG, station_name, &song_line)?;
    if let Some(artist) = fields[2] {
        let source = meta.source.as_deref().unwrap_or("All music");
        let line = if meta.artist.is_empty() { bounded_cstr(source) }
                   else { bounded_cstr(&format!("{} | {source}", meta.artist)) };
        bind(s, context, label, artist, ARTIST, station_name, &line)?;
    }
    Some(())
}

unsafe extern "C" fn layout_hook(_user: usize, regs: *mut Regs) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if regs.is_null() || HOOK_GATE.load(Ordering::Acquire) == 0 || SETTING.with(|v| v.replace(true)) {
            return;
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                SETTING.with(|v| v.set(false));
            }
        }
        let _reset = Reset;
        if let Some(s) = SERVICES.get() {
            let _ = refresh(s, unsafe { (*regs).rcx as usize });
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::test_support::{put, services};
    use crate::wheel::{CLASS_IMAGE, CLASS_LIST, CLASS_VIEWPORT};
    use std::ffi::CStr;

    fn raw(widget: usize, value: &[u8]) {
        put(widget + 0x190, &((widget + 0x300) as u64).to_le_bytes());
        put(widget + 0x300, value);
    }

    unsafe fn mock_call(at: usize, args: &[u64]) -> Option<u64> {
        match at - 0x1_4000_0000 {
            0xb84d20 => {
                let value = unsafe { CStr::from_ptr(args[1] as *const _) }.to_bytes_with_nul();
                raw(args[0] as usize, value);
            }
            0x22b8850 => {
                let prop = unsafe { *(args[1] as *const u32) };
                assert!(matches!(prop, TEXT | RAW));
            }
            other => panic!("unexpected call {other:#x}"),
        }
        Some(0)
    }

    #[test]
    fn updates_and_clears_wheel_text_cleanly_on_detune() {
        let s = services(Some(mock_call));
        let context = 0xa_0000_0000usize;
        let slots = context + 0x10000;
        put(context + 0x12e4, &8u32.to_le_bytes());
        put(context + 0x12e8, &(slots as u64).to_le_bytes());

        let fields: [usize; 3] = std::array::from_fn(|i| context + 0x20000 + i * 0x1000);
        for (i, (&widget, name)) in fields.iter().zip([MEDIA, SONG, ARTIST]).enumerate() {
            put(widget, &[0u8; 0x400]);
            put(widget, &((s.base + CLASS_TEXT) as u64).to_le_bytes());
            put(widget + 0x80, &SCREEN.to_le_bytes());
            put(widget + 0x130, &(i as u32).to_le_bytes());
            put(widget + 0x134, &name.to_le_bytes());
            put(slots + i * 8, &(widget as u64).to_le_bytes());
        }

        let nodes: [usize; 5] = std::array::from_fn(|i| context + 0x30000 + i * 0x1000);
        for (i, (&widget, (class, name))) in nodes
            .iter()
            .zip([
                (CLASS_LIST, 0x01d5_b133u32),
                (CLASS_VIEWPORT, 0x36f9_5c45),
                (0x6310470, 1),
                (0x6310470, 0x9b78_84f6),
                (CLASS_IMAGE, 0xfdfa_48e7),
            ])
            .enumerate()
        {
            put(widget, &[0u8; 0x220]);
            put(widget, &((s.base + class) as u64).to_le_bytes());
            put(widget + 0x80, &SCREEN.to_le_bytes());
            put(widget + 0x130, &((i + 3) as u32).to_le_bytes());
            put(widget + 0x134, &name.to_le_bytes());
            put(slots + (i + 3) * 8, &(widget as u64).to_le_bytes());
        }
        let [list, viewport, cell, content, image] = nodes;
        for (child, parent) in [
            (image, content),
            (content, cell),
            (cell, list),
            (list, viewport),
        ] {
            put(child + 0x70, &(parent as u64).to_le_bytes());
        }

        let manager = context + 0x40_0000;
        put(s.base + 0xab5cdf8, &(manager as u64).to_le_bytes());
        put(manager + 0x840, &142u32.to_le_bytes());
        put(manager + 0x964, &23u32.to_le_bytes());
        put(list + 0x1c4, &25u32.to_le_bytes());

        for (widget, rect) in [
            (context + 0x18, [3840f32, 2160.0, 0.0, 0.0]),
            (viewport, [1224.0, 232.0, 1308.0, 64.0]),
            (list, [6184.0, 232.0, 1060.0, 64.0]),
            (content, [216.0, 216.0, 2060.0, 72.0]),
        ] {
            put(
                widget + 0x118,
                &rect
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>(),
            );
        }

        let select = |ours: bool| {
            put(
                list + 0x120,
                &(if ours { 1060.0f32 } else { 812.0f32 }).to_le_bytes(),
            )
        };

        let [label, song, artist] = fields;
        publish(WheelMetadata {
            station_name: "PengFM".to_owned(),
            title: "Midnight City".to_owned(),
            artist: "M83".to_owned(),
            source: Some("Synth".to_owned()),
            user_paused: false,
            has_tracks: true,
            scrubbing: false,
            position_secs: 0.0,
            duration_secs: 240.0,
        });
        raw(label, b"OFF\0");
        raw(song, b"\0");
        raw(artist, b"\0");

        refresh(&s, context).unwrap();
        assert_eq!(read_text(&s, label).unwrap(), b"PengFM\0");
        assert_eq!(read_text(&s, song).unwrap(), b"Midnight City\0");
        assert_eq!(read_text(&s, artist).unwrap(), b"M83 | Synth\0");

        select(false);
        refresh(&s, context).unwrap();
        assert_eq!(read_text(&s, label).unwrap(), b"OFF\0");
        assert_eq!(read_text(&s, song).unwrap(), b" \0");
    }
}
