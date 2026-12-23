// SPDX-License-Identifier: GPL-3.0-or-later
//! Guarded title memory, Win64 call, and native invocation helpers.

use std::sync::OnceLock;
use std::time::Instant;

use pengvin_mod::{Host, LogLevel};

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Monotonic timestamp in nanoseconds since mod initialization.
pub fn now_ns() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

pub type ReadFn = unsafe fn(usize, &mut [u8]) -> bool;
pub type WriteFn = unsafe fn(usize, &[u8]) -> bool;
pub type CallWin64Fn = unsafe fn(usize, &[u64]) -> Option<u64>;
pub type ResolveNativeFn = unsafe fn(&str) -> Option<u64>;
pub type NativeExistsFn = unsafe fn(u64) -> bool;
pub type InvokeNativeFn = unsafe fn(u64, &[u64]) -> Option<[u64; 4]>;

/// Host-independent view of title memory and natives so hook/wheel logic is unit-testable.
#[derive(Clone, Copy)]
pub struct TitleServices {
    pub host: Option<Host>,
    pub base: usize,
    pub image_size: u32,
    pub timestamp: u32,
    read_fn: ReadFn,
    write_fn: WriteFn,
    call_win64_fn: CallWin64Fn,
    resolve_native_fn: ResolveNativeFn,
    native_exists_fn: NativeExistsFn,
    invoke_native_fn: InvokeNativeFn,
}

// SAFETY: `Host` is `Send + Sync` and function pointers are static.
unsafe impl Send for TitleServices {}
unsafe impl Sync for TitleServices {}

static LIVE_HOST: OnceLock<Host> = OnceLock::new();

unsafe fn host_read(addr: usize, out: &mut [u8]) -> bool {
    LIVE_HOST
        .get()
        .is_some_and(|h| h.memory().read(addr, out))
}

unsafe fn host_write(addr: usize, data: &[u8]) -> bool {
    LIVE_HOST
        .get()
        .is_some_and(|h| unsafe { h.memory().write(addr, data) })
}

unsafe fn host_call_win64(func: usize, args: &[u64]) -> Option<u64> {
    let h = LIVE_HOST.get()?;
    unsafe { h.memory().call_win64(func, args) }.ok()
}

unsafe fn host_resolve_native(name: &str) -> Option<u64> {
    LIVE_HOST.get()?.natives().resolve(name)
}

unsafe fn host_native_exists(hash: u64) -> bool {
    LIVE_HOST.get().is_some_and(|h| h.natives().exists(hash))
}

unsafe fn host_invoke_native(hash: u64, args: &[u64]) -> Option<[u64; 4]> {
    let h = LIVE_HOST.get()?;
    unsafe { h.natives().call::<4>(hash, args) }
}

impl TitleServices {
    pub fn from_host(host: Host) -> Self {
        let _ = LIVE_HOST.set(host);
        Self {
            host: Some(host),
            base: host.title_base(),
            image_size: host.title_image_size(),
            timestamp: host.title_timestamp(),
            read_fn: host_read,
            write_fn: host_write,
            call_win64_fn: host_call_win64,
            resolve_native_fn: host_resolve_native,
            native_exists_fn: host_native_exists,
            invoke_native_fn: host_invoke_native,
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn mock(
        base: usize,
        image_size: u32,
        timestamp: u32,
        read_fn: ReadFn,
        write_fn: WriteFn,
        call_win64_fn: CallWin64Fn,
        resolve_native_fn: ResolveNativeFn,
        native_exists_fn: NativeExistsFn,
        invoke_native_fn: InvokeNativeFn,
    ) -> Self {
        Self {
            host: None,
            base,
            image_size,
            timestamp,
            read_fn,
            write_fn,
            call_win64_fn,
            resolve_native_fn,
            native_exists_fn,
            invoke_native_fn,
        }
    }

    pub fn log(&self, level: LogLevel, msg: &str) {
        if let Some(h) = self.host {
            h.log(level, msg);
        }
    }

    pub fn bytes(&self, address: usize, out: &mut [u8]) -> Option<()> {
        unsafe { (self.read_fn)(address, out) }.then_some(())
    }

    pub fn u8(&self, a: usize) -> Option<u8> {
        let mut b = [0u8; 1];
        self.bytes(a, &mut b)?;
        Some(b[0])
    }

    pub fn u16(&self, a: usize) -> Option<u16> {
        let mut b = [0u8; 2];
        self.bytes(a, &mut b)?;
        Some(u16::from_le_bytes(b))
    }

    pub fn u32(&self, a: usize) -> Option<u32> {
        let mut b = [0u8; 4];
        self.bytes(a, &mut b)?;
        Some(u32::from_le_bytes(b))
    }

    pub fn u64(&self, a: usize) -> Option<u64> {
        let mut b = [0u8; 8];
        self.bytes(a, &mut b)?;
        Some(u64::from_le_bytes(b))
    }

    pub fn ptr(&self, a: usize) -> Option<usize> {
        self.u64(a).map(|v| v as usize).filter(|v| *v != 0)
    }

    pub fn matches(&self, rva: usize, expected: &[u8]) -> bool {
        if rva
            .checked_add(expected.len())
            .is_none_or(|end| end > self.image_size as usize)
        {
            return false;
        }
        let mut actual = vec![0u8; expected.len()];
        let ok = unsafe { (self.read_fn)(self.base + rva, &mut actual) };
        ok && actual.as_slice() == expected
    }

    pub fn write(&self, address: usize, data: &[u8]) -> Option<()> {
        unsafe { (self.write_fn)(address, data) }.then_some(())
    }

    pub fn call(&self, rva: usize, args: &[u64]) -> Option<u64> {
        unsafe { (self.call_win64_fn)(self.base + rva, args) }
    }

    pub fn resolve_native(&self, name: &str) -> Option<u64> {
        let hash = unsafe { (self.resolve_native_fn)(name) }?;
        unsafe { (self.native_exists_fn)(hash) }.then_some(hash)
    }

    pub fn native(&self, hash: u64, args: &[u64]) -> Option<[u64; 4]> {
        unsafe { (self.invoke_native_fn)(hash, args) }
    }

    pub fn lock_radio(&self) -> Option<RadioLock<'_>> {
        self.call(0x4b40, &[(self.base + 0xaad44e0) as u64])?;
        Some(RadioLock(self))
    }

    /// Mirrors the title's applied category 1 (radio) * 0.01 * master volume slider calculation.
    pub fn radio_volume(&self) -> Option<f32> {
        let radio = self.u32(self.base + 0x9f15e98)?;
        let master = self.u32(self.base + 0x9f15eac)?;
        if radio > 10 || master > 10 {
            return None;
        }
        Some((radio as f32 * 0.01) * master as f32)
    }

    /// Reads the title's UI app manager to determine whether the pause menu is open.
    pub fn paused(&self) -> Option<bool> {
        let manager = self.ptr(self.base + 0x999abd8)?;
        let table = self.ptr(manager + 0x20)?;
        let count = self.u16(manager + 0x28)? as usize;
        if count == 0 || count > 1024 {
            return None;
        }
        let mut paused = false;
        for key in [0x8646b488u32, 0x01c46ad2u32] {
            let (mut first, mut end) = (0usize, count);
            while first < end {
                let mid = first + (end - first) / 2;
                if self.u32(table + mid * 16)? < key {
                    first = mid + 1;
                } else {
                    end = mid;
                }
            }
            if first == count || self.u32(table + first * 16)? != key {
                continue;
            }
            let app = self.ptr(table + first * 16 + 8)?;
            let vtable = self.ptr(app)?;
            if self.ptr(vtable + 0x28)? != self.base + 0x4df8430 {
                return None;
            }
            paused |= self.u8(app + 0x3a)? >= 2;
        }
        if self.ptr(manager + 0x20)? != table || self.u16(manager + 0x28)? as usize != count {
            return None;
        }
        Some(paused)
    }
}

pub struct RadioLock<'a>(&'a TitleServices);

impl Drop for RadioLock<'_> {
    fn drop(&mut self) {
        if self
            .0
            .call(0x4d9dab0, &[(self.0.base + 0xaad44e0) as u64])
            .is_none()
        {
            self.0
                .log(LogLevel::Warn, "PengFM: title radio lock release failed");
        }
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    thread_local! {
        static MEM: RefCell<BTreeMap<usize, u8>> = const { RefCell::new(BTreeMap::new()) };
    }

    pub fn clear() {
        MEM.with(|m| m.borrow_mut().clear());
    }

    pub fn put(addr: usize, bytes: &[u8]) {
        MEM.with(|m| {
            let mut map = m.borrow_mut();
            for (i, &b) in bytes.iter().enumerate() {
                map.insert(addr + i, b);
            }
        });
    }

    unsafe fn mock_read(addr: usize, out: &mut [u8]) -> bool {
        MEM.with(|m| {
            let map = m.borrow();
            for (i, slot) in out.iter_mut().enumerate() {
                let Some(&b) = map.get(&(addr + i)) else {
                    return false;
                };
                *slot = b;
            }
            true
        })
    }

    unsafe fn mock_write(addr: usize, data: &[u8]) -> bool {
        put(addr, data);
        true
    }

    unsafe fn noop_call(_: usize, _: &[u64]) -> Option<u64> {
        Some(0)
    }

    unsafe fn noop_resolve(_: &str) -> Option<u64> {
        Some(1)
    }

    unsafe fn noop_exists(_: u64) -> bool {
        true
    }

    unsafe fn noop_invoke(_: u64, _: &[u64]) -> Option<[u64; 4]> {
        Some([0; 4])
    }

    pub fn services(call_fn: Option<CallWin64Fn>) -> TitleServices {
        clear();
        TitleServices::mock(
            0x1_4000_0000,
            0x0b06_d000,
            1_794_606_036,
            mock_read,
            mock_write,
            call_fn.unwrap_or(noop_call),
            noop_resolve,
            noop_exists,
            noop_invoke,
        )
    }
}
