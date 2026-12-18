//! The title's script update, shared by the features that call its script
//! functions (the supported build only, Windows only): Xbox impulse triggers
//! (`crate::impulse`), and whatever else registers a tick ([`on_tick`]).
//!
//! An entry hook on the script update (`0x144f677a0`) takes its return; when
//! it returns, on the title's script thread, each registered tick runs. A
//! script function is called by its RVA in the supported build after the hash its
//! argument-count guard names was checked ([`check`]).
//!
//! Ported from Darner (Darner by TrustNo1, GPL-3.0-or-later),
//! `crates/darner-hle/src/scripthook.rs` as of 3ebf9147 (trustno1-coder,
//! 2026-12-14; first in 06c8e662). Darner took it out of its `impulse.rs`,
//! which ports ImpulseTriggersVI by okone1995
//! (`github.com/okone1995/ImpulseTriggersVI`, commit `5256d9d`, GPL-3.0): the
//! script functions' handlers recognised by their guard's hash, and the call
//! context layout ImpulseTriggersVI adapted from gta6master (MIT, Copyright
//! (c) 2026 gta6master contributors). Ours runs the ticks registered with
//! [`on_tick`] in place of Darner's fixed list, so features add themselves
//! without touching this file.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

/// The first 16 hex digits of the supported build's BLAKE3 hash.
pub(crate) const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// The script update (`rcx` = the thread collection), and its first
/// instructions: `push r15; push r14; push rsi; push rdi; push rbp; push rbx;
/// sub rsp, 0x28`.
const UPDATE_ALL: usize = 0x4f6_77a0;
const UPDATE_ALL_PROLOGUE: [u8; 12] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28,
];

/// A script function: its RVA in the supported build and the hash it is known by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Native {
    pub rva: usize,
    pub hash: u64,
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);

/// How many ticks can be registered.
const MAX_TICKS: usize = 8;
/// The registered ticks (`fn()` as an address, 0 for none), run in order
/// after each script update. Read without a lock on the script thread.
static TICKS: [AtomicUsize; MAX_TICKS] = [const { AtomicUsize::new(0) }; MAX_TICKS];

thread_local! {
    /// Return addresses of the script updates being run on this thread.
    static RETURNS: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// Whether the script update is hooked (its ticks run).
pub(crate) fn hooked() -> bool {
    HOOKED.load(Ordering::Acquire)
}

/// Runs `tick` after each script update, on the title's script thread, from
/// now on. False (and said in the log) when all [`MAX_TICKS`] places are
/// taken; registering the same tick twice runs it once.
pub(crate) fn on_tick(tick: fn()) -> bool {
    let address = tick as usize;
    for slot in &TICKS {
        match slot.compare_exchange(0, address, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(taken) if taken == address => return true,
            Err(_) => {}
        }
    }
    tracing::warn!("script update: no room for another tick ({MAX_TICKS} taken)");
    false
}

/// Hooks the script update of the supported build; another build is left alone.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !cfg!(windows) || hooked() {
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::info!("script update: not hooked (the script functions are known for the supported build)");
        return;
    }
    let stub = match callhook::after_stub(updated) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "script update: not hooked (after_stub failed)");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` compares the prologue first.
    match unsafe { callhook::hook_entry(base + UPDATE_ALL, &UPDATE_ALL_PROLOGUE, updating) } {
        Ok(()) => {
            HOOKED.store(true, Ordering::Release);
            tracing::info!("script update: hooked");
        }
        Err(e) => tracing::warn!(error = %e, "script update: not hooked"),
    }
}

/// The title image's base once the update is hooked (else 0).
pub(crate) fn base() -> usize {
    if hooked() { BASE.load(Ordering::Acquire) } else { 0 }
}

/// Whether every one of `natives` is where the supported build has it (its guard names
/// its hash). False when the update is not hooked.
pub(crate) fn check(natives: &[Native]) -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !hooked() {
        return false;
    }
    let size = crate::runtime::image_size(base);
    natives.iter().all(|n| {
        // SAFETY: inside the mapped image (checked in `stub_hash`).
        let found = unsafe { stub_hash(base, size, base + n.rva) };
        if found != Some(n.hash) {
            tracing::warn!(rva = format_args!("{:#x}", n.rva), hash = format_args!("{:#x}", n.hash), "script function not where the supported build has it");
        }
        found == Some(n.hash)
    })
}

/// The hash a script function's argument-count guard names: at its start
/// `cmp dword [rcx+0x10], 0` and a `js`, whose target loads the hash with
/// `mov r64, imm64`. `None` for anything else.
///
/// # Safety
/// `[base, base + size)` is the mapped image.
pub(crate) unsafe fn stub_hash(base: usize, size: usize, at: usize) -> Option<u64> {
    let end = base + size;
    let read = |from: usize, len: usize| -> Option<&[u8]> {
        // SAFETY: bounded to the mapped image.
        (from >= base && from.checked_add(len)? <= end)
            .then(|| unsafe { std::slice::from_raw_parts(from as *const u8, len) })
    };
    let code = read(at, 64)?;
    let guard = (0..code.len() - 10).find(|&i| code[i..i + 4] == [0x83, 0x79, 0x10, 0x00])?;
    let mut target = None;
    for j in guard + 4..(guard + 16).min(code.len() - 1) {
        if code[j] == 0x78 {
            target = Some((at + j + 2).wrapping_add_signed(isize::from(code[j + 1] as i8)));
            break;
        }
        if j + 6 <= code.len() && code[j] == 0x0f && code[j + 1] == 0x88 {
            let rel = i32::from_le_bytes([code[j + 2], code[j + 3], code[j + 4], code[j + 5]]);
            target = Some((at + j + 6).wrapping_add_signed(rel as isize));
            break;
        }
    }
    let branch = read(target?, 26)?;
    (0..16)
        .find(|&j| branch[j] == 0x48 && (0xb8..=0xbf).contains(&branch[j + 1]))
        .map(|j| u64::from_le_bytes(branch[j + 2..j + 10].try_into().unwrap()))
        .filter(|&h| h != 0)
}

/// Before the script update: its return is taken so [`updated`] runs after it.
unsafe extern "C" fn updating(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers and stack return slot.
    let regs = unsafe { &mut *regs };
    RETURNS.with(|r| r.borrow_mut().push(regs.ret));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn updated(_rax: u64, slot: *mut u64) {
    let Some(ret) = RETURNS.with(|r| r.borrow_mut().pop()) else {
        crate::hook_return_lost("the script update hook");
    };
    // SAFETY: the after stub's return-address slot on the stack.
    unsafe { *slot = ret };
    for tick in &TICKS {
        let address = tick.load(Ordering::Acquire);
        if address == 0 {
            break;
        }
        // SAFETY: only `fn()`s are stored ([`on_tick`]).
        let tick: fn() = unsafe { std::mem::transmute::<usize, fn()>(address) };
        let _ = std::panic::catch_unwind(tick);
    }
}

/// The call context script functions take: argument and return slots, and
/// the argument count the guard checks (+0x10).
#[repr(C, align(16))]
struct Context {
    args_at: *mut u64,
    ret_at: *mut u64,
    count: i32,
    reserved: u32,
    _pad: u64,
    args: [u64; 32],
    ret: [u64; 4],
}

const _: () = {
    assert!(std::mem::offset_of!(Context, count) == 0x10);
    assert!(std::mem::offset_of!(Context, args) == 0x20);
    assert!(std::mem::offset_of!(Context, ret) == 0x120);
};

/// Calls `native` with `args` (16-byte handles take two slots) and returns
/// its return slots.
///
/// # Safety
/// On the title's script thread, in a tick, with `native` passed by [`check`].
pub(crate) unsafe fn call(native: Native, args: &[u64]) -> [u64; 4] {
    let mut c = Context {
        args_at: std::ptr::null_mut(),
        ret_at: std::ptr::null_mut(),
        count: args.len().min(32) as i32,
        reserved: 0,
        _pad: 0,
        args: [0; 32],
        ret: [0; 4],
    };
    let n = args.len().min(32);
    c.args[..n].copy_from_slice(&args[..n]);
    c.args_at = c.args.as_mut_ptr();
    c.ret_at = c.ret.as_mut_ptr();
    let handler: extern "system" fn(*mut Context) =
        // SAFETY: a script function's entry, checked by its hash.
        unsafe { std::mem::transmute(BASE.load(Ordering::Acquire) + native.rva) };
    handler(&mut c);
    c.ret
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_stub_names_its_hash() {
        // cmp dword [rcx+0x10], 0; js +2; ret; ret; mov rax, imm64
        let mut code = vec![0x83, 0x79, 0x10, 0x00, 0x78, 0x02, 0xc3, 0xc3, 0x48, 0xb8];
        code.extend(0x1122_3344_5566_7788u64.to_le_bytes());
        code.resize(128, 0xcc);
        let base = code.as_ptr() as usize;
        // SAFETY: the buffer is the "image".
        assert_eq!(unsafe { stub_hash(base, code.len(), base) }, Some(0x1122_3344_5566_7788));
        // SAFETY: as above; a plain return has no guard.
        let other = vec![0xc3u8; 128];
        let b = other.as_ptr() as usize;
        assert_eq!(unsafe { stub_hash(b, other.len(), b) }, None);
    }

    fn first() {
        std::hint::black_box(1);
    }
    fn second() {
        std::hint::black_box(2);
    }

    #[test]
    fn a_tick_registers_once_and_others_follow_it() {
        // (The places are shared with the process: only what this test adds is checked.)
        assert!(on_tick(first));
        assert!(on_tick(first), "the same tick again is no second place");
        assert!(on_tick(second));
        let taken: Vec<usize> = TICKS.iter().map(|t| t.load(Ordering::Acquire)).filter(|&a| a != 0).collect();
        assert_eq!(taken.iter().filter(|&&a| a == first as fn() as usize).count(), 1);
        assert_eq!(taken.iter().filter(|&&a| a == second as fn() as usize).count(), 1);
    }
}
