// SPDX-License-Identifier: GPL-3.0-or-later
//! Radio wheel widget discovery and live icon-slot geometry measurement.
//!
//! Derived from PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later).

use std::cell::RefCell;
use std::sync::Mutex;

use crate::mem::{TitleServices, now_ns};

pub const SCREEN: u32 = 0x2c79_0e9c;
pub const CLASS_TEXT: usize = 0x61a_2c90;
pub const CLASS_IMAGE: usize = 0x619_dba0;
pub const CLASS_LIST: usize = 0x631_b060;
pub const CLASS_VIEWPORT: usize = 0x631_1690;

pub const FIELD_NAMES: [u32; 3] = [0xf73e_c61a, 0x9809_dd82, 0x9cd9_cb41];

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn read(s: &TitleServices, widget: usize) -> Option<Self> {
        let mut bytes = [0u8; 16];
        s.bytes(widget + 0x118, &mut bytes)?;
        let f: [f32; 4] = std::array::from_fn(|i| {
            f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        });
        f.iter()
            .all(|v| v.is_finite() && v.abs() < 100_000.0)
            .then_some(Self {
                x: f[2],
                y: f[3],
                w: f[0],
                h: f[1],
            })
    }

    fn normalized(self, root: Self) -> Option<Self> {
        (root.w > 0.0 && root.h > 0.0 && self.w > 0.0 && self.h > 0.0).then_some(Self {
            x: self.x / root.w,
            y: self.y / root.h,
            w: self.w / root.w,
            h: self.h / root.h,
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Tile {
    pub rect: Rect,
    pub clip: Rect,
    pub selected: bool,
    pub visible: bool,
    pub at_ns: u64,
}

struct Registry {
    context: usize,
    slots: usize,
    count: usize,
    fields: [Option<usize>; 3],
    list: usize,
    images: Vec<usize>,
}

thread_local! {
    static REGISTRY: RefCell<Option<Registry>> = const { RefCell::new(None) };
}

static TILE: Mutex<Tile> = Mutex::new(Tile {
    rect: Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    },
    clip: Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    },
    selected: false,
    visible: false,
    at_ns: 0,
});

fn widget(
    s: &TitleServices,
    r: &Registry,
    index: usize,
    class: usize,
    name: u32,
) -> Option<usize> {
    if index >= r.count {
        return None;
    }
    let w = s.ptr(r.slots + index * 8)?;
    (s.ptr(w)? == s.base + class
        && s.u32(w + 0x80)? == SCREEN
        && s.u32(w + 0x130)? == index as u32
        && s.u32(w + 0x134)? == name)
        .then_some(w)
}

pub fn fields(
    s: &TitleServices,
    context: usize,
    slots: usize,
    count: usize,
) -> Option<[Option<usize>; 3]> {
    if s.u32(s.ptr(slots)? + 0x80)? != SCREEN {
        return None;
    }
    REGISTRY.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(r) = cache.as_ref()
            && (r.context, r.slots, r.count) == (context, slots, count)
            && FIELD_NAMES.iter().enumerate().all(|(i, n)| {
                r.fields[i].is_some_and(|index| widget(s, r, index, CLASS_TEXT, *n).is_some())
            })
        {
            return Some(r.fields);
        }

        let mut r = Registry {
            context,
            slots,
            count,
            fields: [None; 3],
            list: 0,
            images: Vec::new(),
        };
        for i in 0..count {
            let Some(w) = s.ptr(slots + i * 8) else {
                continue;
            };
            if s.u32(w + 0x80) != Some(SCREEN) || s.u32(w + 0x130) != Some(i as u32) {
                continue;
            }
            let class = s.ptr(w)?;
            let name = s.u32(w + 0x134)?;
            if class == s.base + CLASS_TEXT {
                if let Some(f) = FIELD_NAMES.iter().position(|n| *n == name)
                    && r.fields[f].replace(i).is_some()
                {
                    return None;
                }
            } else if class == s.base + CLASS_LIST && name == 0x01d5_b133 {
                r.list = i;
            } else if class == s.base + CLASS_IMAGE && name == 0xfdfa_48e7 {
                r.images.push(i);
            }
        }
        r.fields[0]?;
        let fields = r.fields;
        *cache = Some(r);
        Some(fields)
    })
}

fn is_visible(s: &TitleServices, mut w: usize, root: usize) -> bool {
    for _ in 0..64 {
        if s.u8(w + 0x155) != Some(1) {
            return false;
        }
        if w == root {
            return true;
        }
        let Some(parent) = s.ptr(w + 0x70) else {
            return false;
        };
        w = parent;
    }
    false
}

fn measure_tile(s: &TitleServices, r: &Registry) -> Option<Tile> {
    let list = widget(s, r, r.list, CLASS_LIST, 0x01d5_b133)?;
    // Unlocked stations plus two wraparound cells.
    if s.u32(list + 0x1c4)? != crate::title::unlocked_count(s)? + 2 {
        return None;
    }
    let viewport = s.ptr(list + 0x70)?;
    if s.ptr(viewport)? != s.base + CLASS_VIEWPORT {
        return None;
    }
    let clip = Rect::read(s, viewport)?;
    let scroll = Rect::read(s, list)?;
    let root = Rect::read(s, r.context + 0x18)?;

    let mut empty = None;
    for index in &r.images {
        let w = widget(s, r, *index, CLASS_IMAGE, 0xfdfa_48e7)?;
        // Our custom station is the only broadcast icon with no native texture binding.
        if s.u64(w + 0x178)? != 0 {
            continue;
        }
        let content = s.ptr(w + 0x70)?;
        let cell = s.ptr(content + 0x70)?;
        if s.ptr(cell + 0x70) != Some(list) {
            continue;
        }
        if empty.replace((w, content)).is_some() {
            return None;
        }
    }
    let (image, content) = empty?;
    let mut rect = Rect::read(s, content)?;
    rect.x += scroll.x - clip.x;
    rect.y += scroll.y - clip.y;
    let selected = (rect.x + rect.w * 0.5 - (clip.x + clip.w * 0.5)).abs() < 2.0;

    Some(Tile {
        rect: rect.normalized(root)?,
        clip: clip.normalized(root)?,
        selected,
        visible: is_visible(s, image, r.context + 0x18),
        at_ns: now_ns(),
    })
}

pub fn selected(s: &TitleServices, context: usize) -> Option<bool> {
    REGISTRY.with(|r| {
        let r = r.borrow();
        let r = r.as_ref()?;
        (r.context == context).then_some(())?;
        Some(measure_tile(s, r)?.selected)
    })
}

pub fn update(s: &TitleServices, context: usize) -> Option<bool> {
    let tile = REGISTRY.with(|r| {
        let r = r.borrow();
        let r = r.as_ref()?;
        (r.context == context).then_some(())?;
        measure_tile(s, r)
    });
    if let Ok(mut guard) = TILE.try_lock() {
        *guard = tile.unwrap_or_default();
    }
    tile.map(|t| t.selected)
}

pub fn latest_tile() -> Tile {
    TILE.try_lock().map(|g| *g).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::test_support::{put, services};

    fn word(at: usize, v: usize) {
        put(at, &(v as u64).to_le_bytes());
    }

    fn number(at: usize, v: u32) {
        put(at, &v.to_le_bytes());
    }

    fn rect(at: usize, x: f32, y: f32, w: f32, h: f32) {
        put(
            at + 0x118,
            &[w, h, x, y]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn tracks_scrolling_visibility_and_fails_closed() {
        let s = services(None);
        let context = 0x9_0000_0000usize;
        let slots = context + 0x10000;
        let count = 2223;
        put(slots, &vec![0u8; count * 8]);

        let make = |index: usize, class: usize, name: u32| {
            let w = context + 0x20000 + index * 0x400;
            put(w, &[0u8; 0x220]);
            word(slots + index * 8, w);
            word(w, s.base + class);
            number(w + 0x80, SCREEN);
            number(w + 0x130, index as u32);
            number(w + 0x134, name);
            w
        };

        make(0, 0x619f590, 0xd07eca29);
        for (i, n) in FIELD_NAMES.iter().enumerate() {
            make(2100 + i, CLASS_TEXT, *n);
        }
        let list = make(2200, CLASS_LIST, 0x01d5_b133);
        let viewport = make(2201, CLASS_VIEWPORT, 0x36f9_5c45);
        let cell = make(2202, 0x6310470, 1);
        let content = make(2203, 0x6310470, 0x9b78_84f6);
        let image = make(2204, CLASS_IMAGE, 0xfdfa_48e7);
        word(image + 0x70, content);
        word(content + 0x70, cell);
        word(cell + 0x70, list);
        word(list + 0x70, viewport);
        word(viewport + 0x70, context + 0x18);

        let ancestors = [image, content, cell, list, viewport, context + 0x18];
        for w in ancestors {
            put(w + 0x155, &[1]);
        }

        let manager = context + 0x40_0000;
        word(s.base + 0xab5cdf8, manager);
        number(manager + 0x840, 142);
        number(manager + 0x964, 23);
        number(list + 0x1c4, 25);

        rect(context + 0x18, 0.0, 0.0, 3840.0, 2160.0);
        rect(viewport, 1308.0, 64.0, 1224.0, 232.0);
        rect(list, 1060.0, 64.0, 6184.0, 232.0);
        rect(content, 2060.0, 72.0, 216.0, 216.0);

        assert_eq!(
            fields(&s, context, slots, count),
            Some([Some(2100), Some(2101), Some(2102)])
        );
        assert_eq!(selected(&s, context), Some(true));

        REGISTRY.with(|r| {
            let r = r.borrow();
            let t = measure_tile(&s, r.as_ref().unwrap()).unwrap();
            assert!((t.rect.x * 1280.0 - 604.0).abs() < 0.01);
            assert!((t.rect.y * 720.0 - 24.0).abs() < 0.01);
            assert!(t.visible);

            for w in ancestors {
                put(w + 0x155, &[0]);
                assert!(!measure_tile(&s, r.as_ref().unwrap()).unwrap().visible);
                put(w + 0x155, &[1]);
            }
        });

        rect(list, 812.0, 64.0, 6184.0, 232.0);
        assert_eq!(selected(&s, context), Some(false));
    }
}
