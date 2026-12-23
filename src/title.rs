// SPDX-License-Identifier: GPL-3.0-or-later
//! Title build 1.0.2.1 RadioStationManager injection and live vehicle/radio/3D-camera state sampling.
//!
//! Derived from PengVIn's bundled Spotify Radio (`mods/spotify-radio`, GPL-3.0-or-later).
//!
//! Uses the game's built-in silent station template (`0xC774FDE1`) constructed via
//! `TITLE_ALLOCATE` (`0x4F97130`), constructor (`0x1984410`), and initializer (`0x242ECB0`).

use std::sync::atomic::{AtomicU64, Ordering};

use pengvin_mod::{Host, LogLevel};

use crate::dsp::AcousticParams;
use crate::mem::TitleServices;

pub static HOOK_GATE: AtomicU64 = AtomicU64::new(0);

/// Private PengFM station identity (`"PNGF"`), distinct from Spotify Radio and Custom Radio.
pub const STATION_KEY: u32 = 0x504E_4746;
pub const WKTT_KEY: u32 = 0x8AA1_5692;

const STOCK_COUNT: usize = 141;
const MIN_UNLOCKED: usize = 22;
const MAX_ALLOCATIONS: u8 = 8;
const TABLE_BYTES: usize = (STOCK_COUNT + 1) * 8;
const MANAGER: usize = 0x0AB5_CDF8;

const NATIVE_NAMES: [&str; 11] = [
    "AUDIO::GET_NUM_UNLOCKED_RADIO_STATIONS",
    "AUDIO::GET_PLAYER_RADIO_STATION_INDEX",
    "AUDIO::GET_RADIO_STATION_NAME",
    "AUDIO::IS_RADIO_RETUNING",
    "PLAYER::PLAYER_PED_ID",
    "PED::IS_PED_SITTING_IN_ANY_VEHICLE",
    "PED::GET_VEHICLE_PED_IS_USING",
    "ENTITY::DOES_ENTITY_EXIST",
    "ENTITY::GET_ENTITY_COORDS",
    "AUDIO::_IS_ANY_SPEECH_OR_CONVERSATION_PLAYING",
    "CAMERA::IS_CINEMATIC_CAM_RENDERING",
];

/// Every 1.0.2.1 title contract verified before staging hooks or touching station tables.
pub const SIGNATURES: &[(usize, &[u8])] = &[
    (
        0x53a58c0,
        &[
            0x89, 0xc8, 0x48, 0x8d, 0x15, 0xcb, 0x05, 0xb7, 0x04, 0x8b, 0x04, 0x82, 0xc4, 0xe1,
            0xfa, 0x2a, 0xc0, 0xc5, 0xfa, 0x59, 0x05, 0x07, 0x61, 0xdb, 0x00, 0x8b, 0x05, 0xcd,
            0x05, 0xb7, 0x04, 0xc4, 0xe1, 0xf2, 0x2a, 0xc8, 0xc5, 0xfa, 0x59, 0xc1, 0xc3,
        ],
    ),
    (0x615b9e0, &[0x0b, 0xd7, 0x23, 0x3c]),
    (
        0x4c08390,
        &[
            0x48, 0x8b, 0x05, 0x61, 0x4a, 0xf5, 0x05, 0x8b, 0x80, 0x64, 0x09, 0, 0, 0xc3,
        ],
    ),
    (
        0x5335960,
        &[
            0x39, 0x91, 0x40, 0x08, 0, 0, 0x76, 0x08, 0x89, 0xd0, 0x48, 0x8b, 0x44, 0xc1, 0x40,
            0xc3, 0x31, 0xc0, 0xc3,
        ],
    ),
    (
        0x4f97130,
        &[0xba, 0x10, 0, 0, 0, 0xe9, 0x36, 0x50, 0xe0, 0xff],
    ),
    (
        0x1984410,
        &[
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x29, 0x74, 0x24,
            0x20, 0x48, 0x89, 0xd7, 0x48, 0x89, 0xce, 0xe8,
        ],
    ),
    (
        0x242ecb0,
        &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x80, 0,
            0, 0, 0xc5, 0xf9, 0x7f, 0x7c, 0x24, 0x70, 0xc5,
        ],
    ),
    (
        0x4b40,
        &[
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69,
            0x1c, 0x48,
        ],
    ),
    (
        0x4d9dab0,
        &[
            0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0, 0, 0, 0, 0xff, 0xff,
        ],
    ),
    (
        0x350170,
        &[0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x56, 0x71, 0x0e, 0x00],
    ),
    (
        0x1be5130,
        &[
            0x0f, 0xb6, 0x41, 0x30, 0x49, 0x89, 0xc8, 0x83, 0xf8, 0x02, 0x75, 0x08,
        ],
    ),
    (
        0x51235f0,
        &[
            0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x74, 0x3f,
        ],
    ),
    (
        0x520bd90,
        &[
            0xc5, 0xf9, 0x6f, 0x15, 0xd8, 0x11, 0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x05, 0xb0, 0x11,
            0xe2, 0x04, 0xc5, 0xfc, 0x10, 0x1d, 0x98, 0x11, 0xe2, 0x04,
        ],
    ),
    (0x4df8430, &[0x48, 0x8d, 0x41, 0x18, 0xc3]),
    (
        0x12ac20,
        &[
            0x48, 0x8b, 0x05, 0xb1, 0xff, 0x86, 0x09, 0x0f, 0xb7, 0x50, 0x28, 0x41, 0xb8, 0x9c,
            0x0e, 0x79, 0x2c, 0x48, 0x8b, 0x48, 0x20, 0xe9, 0x76, 0xdb, 0xfb, 0xff,
        ],
    ),
];

/// Snapshot of live game radio & 3D spatial state sampled on the script tick thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct GameState {
    pub valid: bool,
    pub paused: bool,
    pub seated: bool,
    pub selected: bool,
    pub vehicle_ours: bool,
    pub vehicle_powered: bool,
    pub wheel_open: bool,
    pub dialogue: bool,
    pub cinematic: bool,
    pub radio_volume: f32,
    pub acoustics: AcousticParams,
}

impl GameState {
    pub fn audible_in_vehicle(&self) -> bool {
        self.valid && !self.paused && self.seated && self.vehicle_ours && self.vehicle_powered
    }

    pub fn audible_outside_vehicle(&self, last_vehicle_ours: bool) -> bool {
        self.valid
            && !self.paused
            && !self.seated
            && last_vehicle_ours
            && self.acoustics.distance_gain > 0.005
    }
}

pub fn unlocked_count(s: &TitleServices) -> Option<u32> {
    let manager = s.ptr(s.base + MANAGER)?;
    let count = s.u32(manager + 0x964)?;
    (s.u32(manager + 0x840)? == (STOCK_COUNT + 1) as u32
        && (MIN_UNLOCKED as u32 + 1..=STOCK_COUNT as u32 + 1).contains(&count))
    .then_some(count)
}

pub struct Title {
    natives: [u64; 11],
    pub station: usize,
    allocations: u8,
    pub manager: usize,
    last_vehicle: [u64; 2],
    last_vehicle_pos: [f32; 3],
    last_vehicle_ours: bool,
}

impl Title {
    pub fn validate(s: &TitleServices) -> Result<Self, String> {
        if s.base == 0 || s.timestamp != 1_794_606_036 || s.image_size != 0x0b06_d000 {
            return Err(format!(
                "PengFM: unsupported title build (timestamp={}, image_size={:#x}; expected 1.0.2.1)",
                s.timestamp, s.image_size
            ));
        }
        for &(rva, sig) in SIGNATURES {
            if !s.matches(rva, sig) {
                return Err(format!("PengFM: title byte signature mismatch at RVA {rva:#x}"));
            }
        }
        if !crate::metadata::validate(s) {
            return Err("PengFM: metadata UI hook signatures failed validation".to_owned());
        }
        if !crate::station_label::validate(s) {
            return Err("PengFM: station label hook signature failed validation".to_owned());
        }
        let mut natives = [0u64; 11];
        for (slot, name) in natives.iter_mut().zip(NATIVE_NAMES) {
            let Some(hash) = s.resolve_native(name) else {
                return Err(format!("PengFM: required native missing: {name}"));
            };
            *slot = hash;
        }
        Ok(Self {
            natives,
            station: 0,
            allocations: 0,
            manager: 0,
            last_vehicle: [0, 0],
            last_vehicle_pos: [0.0; 3],
            last_vehicle_ours: false,
        })
    }

    pub fn stage_hooks(&self, host: Host, s: &TitleServices) -> Result<(), String> {
        if !crate::station_label::stage(host, s) {
            return Err("PengFM: failed to stage station_label hook".to_owned());
        }
        if !crate::metadata::stage(host, s) {
            return Err("PengFM: failed to stage metadata layout hook".to_owned());
        }
        Ok(())
    }

    fn n(&self, s: &TitleServices, i: usize, args: &[u64]) -> Option<[u64; 4]> {
        s.native(self.natives[i], args)
    }

    fn coords(&self, s: &TitleServices, entity: [u64; 2]) -> Option<[f32; 3]> {
        let v = self.n(s, 8, &[entity[0], entity[1], 1])?;
        Some([
            f32::from_bits(v[0] as u32),
            f32::from_bits((v[0] >> 32) as u32),
            f32::from_bits(v[1] as u32),
        ])
    }

    pub fn ensure_registered(&mut self, s: &TitleServices) -> Result<bool, &'static str> {
        let _lock = s.lock_radio().ok_or("radio lock unavailable")?;
        let Some(manager) = s.ptr(s.base + MANAGER) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        let Some(total) = s.u32(manager + 0x840) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        let Some(unlocked) = s.u32(manager + 0x964) else {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        };
        if total == 0 || unlocked < MIN_UNLOCKED as u32 {
            HOOK_GATE.store(0, Ordering::Release);
            return Ok(false);
        }
        let unlocked = unlocked as usize;
        if unlocked > total as usize || !(STOCK_COUNT..=STOCK_COUNT + 1).contains(&(total as usize))
        {
            return Err("unsupported radio registry counts (another radio mod may be active)");
        }

        if self.station != 0 && total as usize == STOCK_COUNT + 1 {
            let mut current = [0u8; TABLE_BYTES];
            s.bytes(manager + 0x40, &mut current)
                .ok_or("unreadable station table")?;
            let mut slots = current
                .as_chunks::<8>()
                .0
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    (u64::from_le_bytes(*p) == self.station as u64).then_some(i)
                });
            if slots.next().is_some_and(|slot| slot < unlocked) && slots.next().is_none() {
                self.manager = manager;
                HOOK_GATE.store(1, Ordering::Release);
                return Ok(true);
            }
            return Err("radio registry changed unexpectedly");
        }

        HOOK_GATE.store(0, Ordering::Release);
        if total as usize != STOCK_COUNT {
            return Err("unsupported stock station count (another radio mod may be active)");
        }

        let index = self.n(s, 1, &[]).ok_or("radio index unavailable")?[0];
        if index >= unlocked as u64 && index != 255 {
            return Ok(false);
        }

        let mut descriptor: Option<Box<[u8; 80]>> = None;
        let mut original = vec![0u8; TABLE_BYTES];
        s.bytes(manager + 0x40, &mut original)
            .ok_or("unreadable station table")?;

        let mut max_order = 0u32;
        let mut plain = 0usize;
        let mut wktt = 0usize;

        for i in 0..STOCK_COUNT {
            let station = s.ptr(manager + 0x40 + i * 8).ok_or("unreadable station")?;
            let data = s.ptr(station + 0x360).ok_or("unreadable descriptor")?;
            let key = s.u32(data + 8).ok_or("unreadable station key")?;
            let flags = s.u32(data + 1).ok_or("unreadable flags")?;
            if s.u8(data) != Some(0x10) || key == STATION_KEY || station == self.station {
                return Err("unsupported station registry identity");
            }
            if key == WKTT_KEY {
                wktt += 1;
                if i >= unlocked || s.u32(data + 12) != Some(22000) {
                    return Err("unsupported WKTT station order");
                }
            }
            if i < unlocked {
                plain += usize::from(flags & 0x3c == 0);
                max_order = max_order.max(s.u32(data + 12).ok_or("unreadable station order")?);
            }
            if key == 0xc774_fde1 && s.u32(data + 0x3c) == Some(0) {
                let mut d = Box::new([0u8; 80]);
                s.bytes(data, &mut *d).ok_or("unreadable silent template")?;
                d[1..5].copy_from_slice(&(flags & !0x3c).to_le_bytes());
                d[8..12].copy_from_slice(&STATION_KEY.to_le_bytes());
                descriptor = Some(d);
            }
        }

        if wktt != 1 || plain < MIN_UNLOCKED {
            return Err("unexpected stock station table invariants");
        }
        if self.allocations >= MAX_ALLOCATIONS {
            return Err("station allocation limit reached for this session");
        }
        let mut d = descriptor.ok_or("silent station template 0xc774fde1 not found")?;
        d[12..16].copy_from_slice(
            &max_order
                .checked_add(1000)
                .ok_or("station order overflow")?
                .to_le_bytes(),
        );

        self.allocations += 1;
        let station = s
            .call(0x4f97130, &[0x660])
            .filter(|&v| v != 0)
            .ok_or("title station allocation failed")? as usize;

        let d = Box::leak(d);
        s.call(0x1984410, &[station as u64, d.as_ptr() as u64])
            .ok_or("station constructor failed")?;
        s.call(0x242ecb0, &[station as u64])
            .ok_or("station initializer failed")?;

        let mut current = vec![0u8; TABLE_BYTES];
        s.bytes(manager + 0x40, &mut current)
            .ok_or("unreadable station table")?;
        if current != original
            || s.ptr(s.base + MANAGER) != Some(manager)
            || s.u32(manager + 0x840) != Some(total)
            || s.u32(manager + 0x964) != Some(unlocked as u32)
        {
            return Err("station table mutated during construction");
        }

        let mut published = original.clone();
        published.copy_within(unlocked * 8..STOCK_COUNT * 8, (unlocked + 1) * 8);
        published[unlocked * 8..(unlocked + 1) * 8]
            .copy_from_slice(&(station as u64).to_le_bytes());

        if s.write(manager + 0x40, &published).is_none()
            || s.write(manager + 0x840, &((STOCK_COUNT + 1) as u32).to_le_bytes())
                .is_none()
            || s.write(manager + 0x964, &((unlocked + 1) as u32).to_le_bytes())
                .is_none()
        {
            let restored = s.write(manager + 0x40, &original).is_some()
                & s.write(manager + 0x840, &(STOCK_COUNT as u32).to_le_bytes())
                    .is_some()
                & s.write(manager + 0x964, &(unlocked as u32).to_le_bytes())
                    .is_some();
            return Err(if restored {
                "station publication failed; original registry restored"
            } else {
                "station publication and rollback failed"
            });
        }

        self.station = station;
        self.manager = manager;
        HOOK_GATE.store(1, Ordering::Release);
        s.log(
            LogLevel::Info,
            "PengFM: station registered on the FM radio wheel",
        );
        Ok(true)
    }

    pub fn restore(&self, s: &TitleServices) {
        HOOK_GATE.store(0, Ordering::Release);
        if self.station == 0 {
            return;
        }
        let Some(_lock) = s.lock_radio() else {
            return;
        };
        let Some(manager) = s.ptr(s.base + MANAGER) else {
            return;
        };
        let Some(unlocked) = s.u32(manager + 0x964) else {
            return;
        };
        if s.u32(manager + 0x840) != Some((STOCK_COUNT + 1) as u32)
            || !(MIN_UNLOCKED + 1..=STOCK_COUNT + 1).contains(&(unlocked as usize))
        {
            return;
        }
        let mut current = vec![0u8; TABLE_BYTES];
        if s.bytes(manager + 0x40, &mut current).is_none() {
            return;
        }
        let slots: Vec<usize> = current
            .as_chunks::<8>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| u64::from_le_bytes(**p) == self.station as u64)
            .map(|(i, _)| i)
            .collect();
        let [slot] = slots.as_slice() else { return };
        if *slot >= unlocked as usize {
            return;
        }
        let mut removed = current.clone();
        removed.copy_within((slot + 1) * 8..TABLE_BYTES, slot * 8);
        removed[STOCK_COUNT * 8..].fill(0);
        if s.write(manager + 0x40, &removed).is_none()
            || s.write(manager + 0x840, &(STOCK_COUNT as u32).to_le_bytes())
                .is_none()
            || s.write(manager + 0x964, &(unlocked - 1).to_le_bytes())
                .is_none()
        {
            let _ = s.write(manager + 0x40, &current);
            let _ = s.write(manager + 0x840, &((STOCK_COUNT + 1) as u32).to_le_bytes());
            let _ = s.write(manager + 0x964, &unlocked.to_le_bytes());
        }
    }

    pub fn sample(&mut self, s: &TitleServices) -> Option<GameState> {
        let paused = s.paused()?;
        let radio_volume = s.radio_volume()?;
        let p = self.n(s, 4, &[])?;
        let ped = [p[0], p[1]];
        if ped == [0, 0] {
            return None;
        }

        let seated = self.n(s, 5, &ped)?[0] & 0xff != 0;
        let index = self.n(s, 1, &[])?[0] as u32;
        let selected = index < (STOCK_COUNT + 1) as u32
            && self.n(s, 2, &[index as u64])?[0] as u32 == STATION_KEY;
        let retuning = self.n(s, 3, &[])?[0] & 0xff != 0;
        let dialogue = self.n(s, 9, &[])?[0] & 0xff != 0;
        let cinematic = self.n(s, 10, &[])?[0] & 0xff != 0;

        let mut vehicle_ours = false;
        let mut vehicle_powered = false;
        let mut acoustics = AcousticParams::interior();

        if seated {
            let v = self.n(s, 6, &[ped[0], ped[1], 0])?;
            let vehicle = [v[0], v[1]];
            if vehicle != [0, 0] && self.n(s, 7, &vehicle)?[0] & 0xff != 0 {
                if let Some(pos) = self.coords(s, vehicle) {
                    self.last_vehicle_pos = pos;
                }
                let _lock = s.lock_radio()?;
                let entity = s.call(0x350170, &[vehicle.as_ptr() as u64])?;
                let receiver = if entity != 0 {
                    s.call(0x1be5130, &[entity])? as usize
                } else {
                    0
                };
                if receiver != 0 {
                    vehicle_ours = s.ptr(receiver + 0x1c0) == Some(self.station);
                    vehicle_powered = vehicle_ours
                        && selected
                        && !retuning
                        && s.u8(receiver + 0x3d7) == Some(1)
                        && s.call(0x51235f0, &[entity])? & 0xff != 0;
                }
                self.last_vehicle = vehicle;
            }
            self.last_vehicle_ours = vehicle_ours && vehicle_powered;
        } else if self.last_vehicle_ours {
            // Player exited a vehicle tuned to PengFM: track its live 3D coords + camera matrix.
            let still_exists = self.last_vehicle != [0, 0]
                && self
                    .n(s, 7, &self.last_vehicle)
                    .is_some_and(|r| r[0] & 0xff != 0);
            if still_exists {
                if let Some(vpos) = self.coords(s, self.last_vehicle) {
                    self.last_vehicle_pos = vpos;
                }
                #[repr(C, align(16))]
                struct CameraMat([f32; 16]);
                let mut cam = CameraMat([0.0; 16]);
                let cam_ok = {
                    let _lock = s.lock_radio();
                    _lock.is_some()
                        && s.call(0x520bd90, &[cam.0.as_mut_ptr() as u64]).is_some()
                };
                let (cam_pos, cam_right) = if cam_ok {
                    (
                        [cam.0[12], cam.0[13], cam.0[14]],
                        [cam.0[0], cam.0[1], cam.0[2]],
                    )
                } else {
                    (
                        self.coords(s, ped).unwrap_or(self.last_vehicle_pos),
                        [1.0, 0.0, 0.0],
                    )
                };
                acoustics = AcousticParams::from_3d(cam_pos, cam_right, self.last_vehicle_pos);
            } else {
                self.last_vehicle_ours = false;
                self.last_vehicle = [0, 0];
            }
        }

        let wheel_open = s.call(0x12ac20, &[])? & 0xff != 0;

        Some(GameState {
            valid: true,
            paused,
            seated,
            selected,
            vehicle_ours,
            vehicle_powered,
            wheel_open,
            dialogue,
            cinematic,
            radio_volume,
            acoustics,
        })
    }

    pub fn last_vehicle_ours(&self) -> bool {
        self.last_vehicle_ours
    }
}
