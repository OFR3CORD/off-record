//! The phone taken out or put away leaves the scene's exposure easing, as it
//! does everywhere else. Found and fixed by PengVIn 9293224
//! (`crates/pengvin-loader/src/phone_exposure.rs`, GPL-3.0-or-later); ported
//! to larp's hook table and loader.
//!
//! The phone's script sets a timecycle modifier as the phone comes up (the
//! depth of field that blurs the scene behind it) and clears it as the phone
//! goes away. The title's set and clear both end in its exposure reset
//! request with 3: for 3 frames the auto exposure drops its averaged history
//! and takes its target at once instead of easing to it. With the phone in
//! view the target is about half a stop away, so the scene stepped brighter
//! or darker for a frame as the phone came up, and back as it went.
//!
//! Both are hooked. Around the set of the phone's modifier, and around a
//! clear while the phone's modifier is the one set, the counter gets back
//! what it held before, if the call left only its own request there. The
//! modifier and its blur stay; every other set, clear and reset (camera
//! cuts) is the title's own. See `larp_game::hooks::PhoneExposure` for the
//! sites; each is compared before anything is written, and if one differs
//! nothing is placed.

use std::sync::OnceLock;
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize};

use larp_game::hooks::PhoneExposure;

/// The build's table and the image's base, set before the hooks go in.
static TABLE: OnceLock<(PhoneExposure, usize)> = OnceLock::new();
/// The set and the clear as they were.
static ORIGINAL_SET: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CLEAR: AtomicUsize = AtomicUsize::new(0);
/// The phone's modifier index, once its set has run (-1 before).
static PHONE_INDEX: AtomicI32 = AtomicI32::new(-1);

/// Runs `call`; when `phone`, puts back in `counter` what it held before, if
/// what it holds after is the call's own `request` (a frame that counted it
/// down in between keeps its count).
fn keep_counter(counter: &AtomicU32, request: u32, phone: bool, call: impl FnOnce()) {
    let before = counter.load(Relaxed);
    call();
    if phone {
        let _ = counter.compare_exchange(request, before, Relaxed, Relaxed);
    }
}

/// Whether the modifier set now, `current`, is the phone's (`phone`, its
/// index once known; -1 is none).
fn is_phone(current: i32, phone: i32) -> bool {
    current >= 0 && current == phone
}

fn counter(t: &PhoneExposure, base: usize) -> &'static AtomicU32 {
    // SAFETY: the title's aligned u32 in its mapped data, for the process.
    unsafe { AtomicU32::from_ptr((base + t.counter) as *mut u32) }
}

fn script_modifier(t: &PhoneExposure, base: usize) -> i32 {
    // SAFETY: the title's i32 in its mapped data.
    unsafe { ((base + t.script_modifier) as *const i32).read_volatile() }
}

/// In place of the set by hash `(hash)`: one argument in ecx.
extern "system" fn set(hash: u32) -> u64 {
    // SAFETY: the function as it was, with its argument.
    let original: extern "system" fn(u32) -> u64 = unsafe { std::mem::transmute(ORIGINAL_SET.load(Acquire)) };
    let Some((t, base)) = TABLE.get() else {
        return original(hash);
    };
    let phone = hash == t.phone;
    let mut made = 0;
    keep_counter(counter(t, *base), t.frames, phone, || made = original(hash));
    if phone {
        PHONE_INDEX.store(script_modifier(t, *base), Relaxed);
    }
    made
}

/// In place of the clear `()`.
extern "system" fn clear() -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(ORIGINAL_CLEAR.load(Acquire)) };
    let Some((t, base)) = TABLE.get() else {
        return original();
    };
    let phone = is_phone(script_modifier(t, *base), PHONE_INDEX.load(Relaxed));
    let mut made = 0;
    keep_counter(counter(t, *base), t.frames, phone, || made = original());
    made
}

/// Hooks the title's timecycle modifier set and clear in the image at
/// `base`, if it is a build we have them for. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(t) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.phone_exposure) else {
        tracing::warn!("hook: none for this build (phone exposure): the phone may still step the scene's exposure");
        return;
    };
    let code = [
        ("the set's body", t.set_body),
        ("the clear's body", t.clear_body),
        ("the reset request", t.request),
        ("the auto exposure's read", t.count_read),
        ("the auto exposure's count down", t.count_down),
    ];
    for (what, c) in code {
        // SAFETY: the table is for this exact image (its hash), mapped at `base`.
        let found = unsafe { std::slice::from_raw_parts((base + c.rva) as *const u8, c.bytes.len()) };
        if found != c.bytes {
            tracing::warn!(
                "phone exposure: {what} at title+{:#x} is not the bytes expected; nothing placed",
                c.rva
            );
            return;
        }
    }
    let _ = TABLE.set((t, base));
    for (f, hook, original) in [
        (t.set, set as *const () as usize, &ORIGINAL_SET),
        (t.clear, clear as *const () as usize, &ORIGINAL_CLEAR),
    ] {
        // SAFETY: as above, and no title code runs yet; the detour compares
        // the entry before it writes.
        if let Err(e) = unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // A set placed alone only ever puts back a phone request.
            tracing::warn!(
                "phone exposure: title+{:#x} not hooked: {e}; the phone may still step the scene's exposure",
                f.rva
            );
            return;
        }
    }
    tracing::info!("hook: the phone's depth of field leaves the exposure easing (title+{:#x}, +{:#x})", t.set.rva, t.clear.rva);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_s_request_gives_the_counter_back_what_it_held() {
        let cases = [
            ("nothing pending", true, 0, 3, 0),
            ("a camera cut's reset pending", true, 2, 3, 2),
            ("another modifier", false, 0, 3, 3),
            ("a frame counted it down", true, 0, 2, 2),
        ];
        for (name, phone, before, after, want) in cases {
            let counter = AtomicU32::new(before);
            keep_counter(&counter, 3, phone, || counter.store(after, Relaxed));
            assert_eq!(counter.load(Relaxed), want, "{name}");
        }
    }

    #[test]
    fn only_the_phone_s_modifier_is_the_phone_s() {
        assert!(is_phone(3553, 3553));
        assert!(!is_phone(63, 3553), "another modifier");
        assert!(!is_phone(-1, -1), "none set, and the phone's never set");
    }
}
