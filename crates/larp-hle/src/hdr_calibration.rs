//! The saved HDR calibration at start. Found and fixed by PengVIn 9293224
//! (`crates/pengvin-loader/src/hdr_calibration.rs`, GPL-3.0-or-later);
//! ported to larp's hook table and loader.
//!
//! The title loads the saved profile on a thread of its own while its main
//! thread runs the renderer's init. The renderer takes the HDR calibration
//! only from its settings listener, as a change, and registers that listener
//! in stage 2 of its init. A profile that is applied before then (once seen:
//! 11 ms before stage 2 returned) leaves the calibration at the renderer's
//! defaults until the player changes it in the menu. The title assumes the
//! other order; this makes it hold. Until stage 2 has returned, the
//! manager's commit of its pending block leaves the block pending: the
//! update clears the pending flag after the commit, and
//! [`updated`] raises it again. The first update after stage 2 applies it,
//! as the title applies any change.
//!
//! Placed only for a run with HDR on (`LARP_HDR=1`): a held block holds
//! every setting in it, and without HDR there is no calibration to lose.
//! The block is held at most [`HOLD_LIMIT`], so a run that never reaches
//! stage 2 still gets its settings. See `larp_game::hooks::HdrCalibration`
//! for the sites.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use larp_game::hooks::{HdrCalibration, SettingsManager};

/// How long a pending block is held for stage 2 at most, from the first
/// time it was held.
const HOLD_LIMIT: Duration = Duration::from_secs(20);

/// The build's table, set before the hooks go in.
static TABLE: OnceLock<(HdrCalibration, SettingsManager)> = OnceLock::new();
static ORIGINAL_PENDING_APPLY: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_RENDER_INIT: AtomicUsize = AtomicUsize::new(0);
/// The renderer's init stage 2 has returned (or nothing is held): every
/// listener it registers is in the manager's list.
static LISTENERS_READY: AtomicBool = AtomicBool::new(false);
/// When a pending block was first held back.
static HELD_SINCE: OnceLock<Instant> = OnceLock::new();
/// The commit held its block back in the update now running: the update
/// raises the flag it cleared again.
static HELD_NOW: AtomicBool = AtomicBool::new(false);
/// A held block has been applied (logged once).
static HELD_APPLIED: AtomicBool = AtomicBool::new(false);

/// Whether a pending block is held back for the renderer's listeners. Its
/// flag drops for a moment inside each update, so whoever would set the
/// manager's block on a lowered flag asks this too: a set then would put the
/// current block over the held profile.
pub fn holding() -> bool {
    HELD_SINCE.get().is_some() && !LISTENERS_READY.load(Ordering::Acquire)
}

/// What the commit does with a pending block.
#[derive(Debug, PartialEq, Eq)]
enum Commit {
    /// Applies it: the listeners are registered.
    Apply,
    /// Leaves it pending.
    Hold,
    /// Applies it: it was held [`HOLD_LIMIT`] and stage 2 never came.
    GiveUp,
}

fn commit(listeners_ready: bool, held_for: Duration) -> Commit {
    if listeners_ready {
        Commit::Apply
    } else if held_for >= HOLD_LIMIT {
        Commit::GiveUp
    } else {
        Commit::Hold
    }
}

fn pending_calibration(t: &HdrCalibration, manager: usize) -> u32 {
    // SAFETY: `manager` is the title's settings manager, whose pending block
    // holds the field.
    unsafe { ((manager + t.pending_block_at + t.calibration_at) as *const u32).read_unaligned() }
}

/// In place of the manager's commit of its pending block `(manager)`.
extern "system" fn pending_applied(manager: usize) -> u64 {
    // SAFETY: the function as it was, with its own argument.
    let original: extern "system" fn(usize) -> u64 =
        unsafe { std::mem::transmute(ORIGINAL_PENDING_APPLY.load(Ordering::Acquire)) };
    let Some((t, _)) = TABLE.get() else {
        return original(manager);
    };
    if manager <= 0x10000 {
        return original(manager);
    }
    let ready = LISTENERS_READY.load(Ordering::Acquire);
    let held_for = if ready {
        Duration::ZERO
    } else {
        HELD_SINCE
            .get_or_init(|| {
                tracing::info!(
                    calibration = pending_calibration(t, manager),
                    "HDR calibration: a settings change waits for the renderer's init to register its listeners"
                );
                Instant::now()
            })
            .elapsed()
    };
    match commit(ready, held_for) {
        Commit::Apply => {
            if HELD_SINCE.get().is_some() && !HELD_APPLIED.swap(true, Ordering::AcqRel) {
                tracing::info!(
                    calibration = pending_calibration(t, manager),
                    "HDR calibration: the held settings apply now, the listeners are registered"
                );
            }
            original(manager)
        }
        Commit::GiveUp => {
            LISTENERS_READY.store(true, Ordering::Release);
            tracing::warn!("HDR calibration: the renderer's init did not come; the held settings apply now");
            original(manager)
        }
        Commit::Hold => {
            HELD_NOW.store(true, Ordering::Release);
            0
        }
    }
}

/// After the manager's update `(manager)` returned (`apps/larp` `hooks.rs`
/// hooks the update): its pending flag raised again if the commit held its
/// block in it.
///
/// # Safety
/// `manager` is the title's settings manager, whose update has just run.
pub unsafe fn updated(manager: usize) {
    if HELD_NOW.swap(false, Ordering::AcqRel)
        && let Some((_, m)) = TABLE.get()
    {
        // SAFETY: the caller's; the pending flag is a byte in the manager.
        unsafe { ((manager + m.pending_flag_at) as *mut u8).write_volatile(1) };
    }
}

/// In place of the renderer's staged init `(stage)`.
extern "system" fn render_inited(stage: u32) -> u64 {
    // SAFETY: the function as it was, with its own argument.
    let original: extern "system" fn(u32) -> u64 =
        unsafe { std::mem::transmute(ORIGINAL_RENDER_INIT.load(Ordering::Acquire)) };
    let result = original(stage);
    if TABLE.get().is_some_and(|(t, _)| stage == t.listeners_stage)
        && !LISTENERS_READY.swap(true, Ordering::AcqRel)
    {
        tracing::info!(
            held = HELD_SINCE.get().is_some(),
            "HDR calibration: the renderer's init has registered its settings listeners; held settings apply at the next update"
        );
    }
    result
}

/// Places the hold in the image at `base`. Call before the title runs, only
/// for a run with HDR on, and only once the manager's update is hooked to
/// call [`updated`]: without it a held block would lose its flag.
///
/// # Safety
/// `t` and `m` are the table of the image mapped at `base`.
pub unsafe fn install(t: &HdrCalibration, m: &SettingsManager, base: usize) {
    let _ = TABLE.set((*t, *m));
    // The commit before the init: without the init, holding would only wait
    // out HOLD_LIMIT.
    let hooks = [
        ("the pending block's commit", t.pending_apply, pending_applied as *const () as usize, &ORIGINAL_PENDING_APPLY),
        ("the renderer's init", t.render_init, render_inited as *const () as usize, &ORIGINAL_RENDER_INIT),
    ];
    for (what, f, hook, original) in hooks {
        // SAFETY: the caller's, and no title code runs yet; the detour
        // compares the entry before it writes.
        if let Err(e) = unsafe { larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // Whatever is hooked by now passes everything through.
            LISTENERS_READY.store(true, Ordering::Release);
            tracing::warn!(
                "HDR calibration: {what} at title+{:#x} not hooked: {e}; a saved calibration may wait for a change in the menu",
                f.rva
            );
            return;
        }
    }
    tracing::info!("hook: a saved HDR calibration waits for the renderer's settings listeners");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_block_waits_for_the_listeners_at_most_the_limit() {
        assert_eq!(commit(false, Duration::ZERO), Commit::Hold);
        assert_eq!(commit(false, HOLD_LIMIT - Duration::from_millis(1)), Commit::Hold);
        assert_eq!(commit(false, HOLD_LIMIT), Commit::GiveUp);
        assert_eq!(commit(true, Duration::ZERO), Commit::Apply);
        assert_eq!(commit(true, HOLD_LIMIT * 2), Commit::Apply);
    }
}
