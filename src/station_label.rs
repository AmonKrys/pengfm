// SPDX-License-Identifier: GPL-3.0-or-later
//! Localized text object hook (`0x4FFE10`) that provides our custom station name on the FM wheel.
//!
//! Closely follows the `station_label.rs` implementations in YTMusic Radio and Nightwave Plaza
//! Radio by Spelo (GPL-3.0-or-later).

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

use pengvin_mod::Host;
use pengvin_mod::hooks::Regs;

use crate::mem::TitleServices;
use crate::title::{STATION_KEY, WKTT_KEY};

const LOOKUP: usize = 0x4ffe10;
const SIGNATURE: &[u8] = &[
    0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xc8, 0xf7, 0xd0, 0xa9, 0xff, 0xff, 0x3f, 0,
];

thread_local! {
    static REQUESTS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

#[repr(C)]
struct TextObject {
    vtable: usize,
    text: usize,
}

struct LabelStrings {
    utf8: Vec<u8>,
    utf16: Vec<u16>,
}

static STRINGS: OnceLock<LabelStrings> = OnceLock::new();
static SERVICES: OnceLock<TitleServices> = OnceLock::new();
static LABEL: OnceLock<TextObject> = OnceLock::new();

/// Pins the configured station display name (must be called before the hook fires).
pub fn init_name(name: &str) {
    let clean = name.trim();
    let effective = if clean.is_empty() { "PengFM" } else { clean };
    let mut utf8 = effective.as_bytes().to_vec();
    utf8.push(0);
    let mut utf16: Vec<u16> = effective.encode_utf16().collect();
    utf16.push(0);
    let _ = STRINGS.set(LabelStrings { utf8, utf16 });
}

fn strings() -> &'static LabelStrings {
    STRINGS.get_or_init(|| LabelStrings {
        utf8: b"PengFM\0".to_vec(),
        utf16: "PengFM\0".encode_utf16().collect(),
    })
}

pub fn validate(s: &TitleServices) -> bool {
    s.matches(LOOKUP, SIGNATURE)
}

pub fn stage(host: Host, s: &TitleServices) -> bool {
    let _ = SERVICES.set(*s);
    unsafe {
        host.hooks().stage_entry(
            s.base + LOOKUP,
            &SIGNATURE[..5],
            Some(before),
            Some(after),
            0,
            None,
        )
    }
}

unsafe extern "C" fn before(_user: usize, regs: *mut Regs) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(regs) = (unsafe { regs.as_mut() }) else {
            return;
        };
        let ours = regs.rdx as u32 == STATION_KEY;
        REQUESTS.with(|requests| requests.borrow_mut().push(ours));
        if ours {
            regs.rdx = WKTT_KEY as u64;
        }
    }));
}

unsafe extern "C" fn after(_user: usize, regs: *mut Regs) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(regs) = (unsafe { regs.as_mut() }) else {
            return;
        };
        let ours = REQUESTS.with(|requests| requests.borrow_mut().pop().unwrap_or(false));
        if !ours {
            return;
        }
        let Some(s) = SERVICES.get() else {
            return;
        };
        if let Some(label) = get_or_create_label(s, regs.rax as usize) {
            regs.rax = std::ptr::from_ref(label) as u64;
        }
    }));
}

fn get_or_create_label(s: &TitleServices, object: usize) -> Option<&'static TextObject> {
    if let Some(label) = LABEL.get() {
        return Some(label);
    }
    let value = make_label(s, object)?;
    Some(LABEL.get_or_init(|| value))
}

fn make_label(s: &TitleServices, object: usize) -> Option<TextObject> {
    let vtable = s.ptr(object)?;
    let end = s.base.checked_add(s.image_size as usize)?;
    if !(s.base..end.checked_sub(16)?).contains(&vtable) {
        return None;
    }
    let getter = s.ptr(vtable + 8)?;
    if !(s.base..end).contains(&getter) {
        return None;
    }
    let text_ptr = s.ptr(object + 8)?;

    const WKTT_NAMES: &[&str] = &[
        "WKTT",
        "NSLV",
        "WKTT (Sabemos la verdad)",
        "~fo|FontName=$font7~WKTT~fo~",
        "洞若观火",
        "真相大揭秘",
    ];

    let mut utf8 = Vec::new();
    for i in 0..128 {
        let b = s.u8(text_ptr + i)?;
        if b == 0 {
            break;
        }
        utf8.push(b);
    }

    let strs = strings();
    let text = if WKTT_NAMES.iter().any(|name| name.as_bytes() == utf8) {
        strs.utf8.as_ptr() as usize
    } else {
        let mut utf16 = Vec::new();
        for i in 0..128 {
            let word = s.u16(text_ptr + i * 2)?;
            if word == 0 {
                break;
            }
            utf16.push(word);
        }
        let decoded = String::from_utf16(&utf16).ok()?;
        if !WKTT_NAMES.contains(&decoded.as_str()) {
            return None;
        }
        strs.utf16.as_ptr() as usize
    };

    Some(TextObject { vtable, text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::test_support::{put, services};

    #[test]
    fn preserves_utf8_and_utf16_text_contract() {
        init_name("PengFM");
        let s = services(None);
        let object = s.base + 0x1000;
        let vtable = s.base + 0x2000;
        let source = s.base + 0x3000;
        put(object, &(vtable as u64).to_le_bytes());
        put(object + 8, &(source as u64).to_le_bytes());
        put(vtable + 8, &((s.base + 0x4000) as u64).to_le_bytes());

        for name in ["WKTT", "真相大揭秘"] {
            let bytes = format!("{name}\0").into_bytes();
            put(source, &bytes);
            let label = make_label(&s, object).unwrap();
            assert_eq!(label.vtable, vtable);
            assert_eq!(label.text, strings().utf8.as_ptr() as usize);

            let bytes: Vec<u8> = name
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            put(source, &bytes);
            assert_eq!(
                make_label(&s, object).unwrap().text,
                strings().utf16.as_ptr() as usize
            );
        }
        put(object, &0u64.to_le_bytes());
        assert!(make_label(&s, object).is_none());
    }

    #[test]
    fn null_registers_do_not_change_request_stack() {
        REQUESTS.with(|r| r.borrow_mut().push(true));
        unsafe {
            before(0, std::ptr::null_mut());
            after(0, std::ptr::null_mut());
        }
        REQUESTS.with(|r| assert_eq!(r.borrow_mut().pop(), Some(true)));
    }

    #[test]
    fn stock_labels_untouched_and_nested_requests_isolated() {
        let mut regs = Regs {
            rdx: WKTT_KEY as u64,
            ..Default::default()
        };
        unsafe { before(0, &raw mut regs) };
        assert_eq!(regs.rdx, WKTT_KEY as u64);

        regs.rdx = STATION_KEY as u64;
        unsafe { before(0, &raw mut regs) };
        assert_eq!(regs.rdx, WKTT_KEY as u64);

        REQUESTS.with(|r| assert_eq!(*r.borrow(), vec![false, true]));
        REQUESTS.with(|r| {
            r.borrow_mut().pop();
        });
        regs.rax = 1234;
        unsafe { after(0, &raw mut regs) };
        assert_eq!(regs.rax, 1234);
    }
}
