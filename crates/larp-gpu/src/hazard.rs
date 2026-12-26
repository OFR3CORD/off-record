//! Release check (12-07, a tester's pose pop): per-frame title
//! data that lists read (bone palettes, skinning and other per-draw
//! constants), rewritten or read at the wrong moment. One person's body was
//! drawn for three frames in another pose while their head stayed right:
//! the body's draw read other bones than the title meant for it.
//!
//! What is checked, each only where the layer already looks (no new lookups
//! on the draw paths):
//!
//! - [`Kind::LockOverRead`]: the title opens a write lock (`tex_lock`, any
//!   mode but read and no-overwrite) over a final range of the
//!   write-combined heap (`crate::finals`) that a submission not yet landed
//!   read. The console's GPU could still be reading those bytes; here the
//!   next upload of them may reach the card while that submission runs, or
//!   the title meant the new bytes for it and it ran with the old ones.
//! - [`Kind::ObjectLockOverRead`]: the same for a buffer object of
//!   `crate::bufobj` (whole object uploaded at each lock close). Read on
//!   12-08 (175k-293k a run): the title's normal reuse of its rings and
//!   double buffers, behind its own fences, and harmless here. An object's
//!   upload takes title memory's bytes when it is queued (at the close or
//!   the submission), and the copy queue goes behind all the work the host
//!   queues were sent so far (`crate::host`'s `copies_behind_work`), so a
//!   later lock's bytes never reach a submission already sent. (A list
//!   holds every copy its tables name, so "read" is a bound.)
//! - [`Kind::ReadUnderLock`]: a submission goes to the card with a list
//!   that reads a buffer object whose write lock is still open: its bytes
//!   would go up half written. This was the pose pop: the submission now
//!   waits for the close and sends what it leaves ([`settled`],
//!   `crate::bufobj::settle`); the count stays, and the line says how many
//!   were settled at the close and how many still went up open.
//! - [`Kind::ViewAcross`]: a root view of the engine's size
//!   (`crate::rootsize`) reaches from one write-combined buffer's final
//!   range into another's: the view and the buffer it was meant for do not
//!   match.
//!
//! Each hit is counted; the first [`LINES`] of each kind are said at warn
//! with the frames above the call outside our executable ([`title_frames`],
//! raw addresses: the title image is mapped at its preferred base, so they
//! are its offsets), and the counts since the last are said with the
//! 30-second memory line (`crate::hostmem`). `LARP_HAZARD_CHECK=0` turns
//! it all off, except the counts of the fix's waits ([`settled`]), which
//! are taken whenever the fix runs (`LARP_OPEN_LOCK_WAIT_US=0` turns it
//! off), and those of the sends made without the wait
//! (`LARP_OPEN_LOCK_LATE`, [`open_send`], [`open_send_closed`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Lines said per kind; then only counted.
pub(crate) const LINES: u64 = 32;

/// What was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Kind {
    LockOverRead = 0,
    ObjectLockOverRead = 1,
    ReadUnderLock = 2,
    ViewAcross = 3,
}

const KINDS: usize = 4;

const WORDS: [&str; KINDS] = [
    "the title opened a write lock over a write-combined buffer a submission still on the card reads",
    "the title opened a write lock on a buffer object a submission still on the card reads",
    "a list read a buffer object under a write lock still open when its submission was taken (what went up, the \
     close's bytes or the bytes as they were, is counted on the hazard line)",
    "a root view of the engine's size reaches from one write-combined buffer into another",
];

/// Short names for the count line.
const SHORT: [&str; KINDS] = [
    "locks over read buffers",
    "locks over read objects",
    "reads under open locks",
    "views across buffers",
];

/// Since the last count line, per kind.
static SINCE: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
/// In all, per kind (the said limit).
static TOTAL: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
/// No-overwrite locks over read ranges since the last line (not said: the
/// title promises not to write what is in use).
static NO_OVERWRITE: AtomicU64 = AtomicU64::new(0);

/// Reads under open locks whose bytes went up as the close left them
/// (`crate::bufobj::settle`), since the last line: count, microseconds
/// waited in all, the longest wait; then the count in all.
static SETTLED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Reads under open locks whose bytes still went up with the lock open,
/// since the last line, by why ([`OPEN_WORDS`]).
static STILL_OPEN: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Sends not waited for (`LARP_OPEN_LOCK_LATE`, `crate::bufobj::open_send`),
/// since the last line: made in the object's send memory, left to the close
/// that came meanwhile, sent as before because the memory was another
/// lock's for a submission on the card, sent as before for want of memory;
/// then their closes: those that wrote over the send while its submission
/// was on the card, those that came after it had finished, and those that
/// came with another lock open on the object.
static OPEN_SENDS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

#[cfg(test)]
thread_local! {
    /// Whether this thread's sends not waited for are counted: only the
    /// line's own test's (the others' models run beside it).
    static COUNTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the caller's sends not waited for are counted (always, but in
/// the tests).
fn counted() -> bool {
    #[cfg(test)]
    return COUNTED.with(|c| c.get());
    #[cfg(not(test))]
    true
}

/// What came of a send not waited for (counted for the line).
pub(crate) fn open_send(sent: crate::bufobj::OpenSent) {
    use crate::bufobj::OpenSent;
    if !counted() {
        return;
    }
    let i = match sent {
        OpenSent::Sent => 0,
        OpenSent::Closed => 1,
        OpenSent::Busy => 2,
        OpenSent::NoMemory => 3,
    };
    OPEN_SENDS[i].fetch_add(1, Relaxed);
}

/// The close of a lock a send was made under and not waited for came, and
/// did `how` for it (counted for the line).
pub(crate) fn open_send_closed(how: crate::bufobj::Late) {
    use crate::bufobj::Late;
    if !counted() {
        return;
    }
    let i = match how {
        Late::InTime => 4,
        Late::Finished => 5,
        Late::OtherLock => 6,
    };
    OPEN_SENDS[i].fetch_add(1, Relaxed);
}

/// Bytes of title memory copied for the sends not waited for (at the
/// submission and by the closes that wrote over them) and the microseconds
/// it took, since the last line: what the switch costs where the wait cost
/// its time.
static OPEN_SEND_COPIED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `bytes` of an object were copied for a send not waited for, in `took`.
pub(crate) fn open_send_copied(bytes: u64, took: std::time::Duration) {
    if !counted() {
        return;
    }
    OPEN_SEND_COPIED[0].fetch_add(bytes, Relaxed);
    OPEN_SEND_COPIED[1].fetch_add(took.as_micros() as u64, Relaxed);
}

/// The part of the line of the sends not waited for, taken; `None` when
/// nothing was counted.
fn open_sends_line() -> Option<String> {
    let n = OPEN_SENDS.each_ref().map(|c| c.swap(0, Relaxed));
    let copied = OPEN_SEND_COPIED.each_ref().map(|c| c.swap(0, Relaxed));
    if n.iter().all(|&n| n == 0) {
        return None;
    }
    Some(format!(
        "sends not waited for {} (their closes wrote over them while the submission was on the card {}, came after \
         it had finished {}, came with another lock open {}; the lock closed while the send was made {}, sent as \
         before: the memory another lock's {}, no memory {}; {:.1} MB copied for them in {:.1} ms)",
        n[0],
        n[4],
        n[5],
        n[6],
        n[1],
        n[2],
        n[3],
        copied[0] as f64 / 1048576.0,
        copied[1] as f64 / 1e3
    ))
}

/// Since the last line: submissions whose lists' locks had closed (their
/// closes queued the bytes) while a later write lock on the object was open
/// ([`later_lock`]); not waited for, and its half-written bytes not sent.
static LATER: AtomicU64 = AtomicU64::new(0);

/// Since the last line: closes that came after their object's bytes went
/// up with the lock open (`crate::bufobj::close_sent`), by how much later
/// ([`LATE_WITHIN_MS`], the last past them all), and of them those that
/// came after the card had run that submission.
static LATE_CLOSES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static LATE_AFTER_CARD: AtomicU64 = AtomicU64::new(0);
const LATE_WITHIN_MS: [u64; 3] = [8, 16, 33];

/// A submission found the locks its lists read an object under closed and a
/// later one open (counted for the line).
pub(crate) fn later_lock() {
    LATER.fetch_add(1, Relaxed);
}

/// A close came `after` the object's bytes went up with the lock open;
/// `landed`: the card had run that submission by then (it read the
/// half-written bytes; otherwise a wait on the card's side would have had
/// the close's).
pub(crate) fn late_close(after: std::time::Duration, landed: bool) {
    let ms = after.as_millis() as u64;
    let bucket = LATE_WITHIN_MS.iter().position(|&w| ms < w).unwrap_or(LATE_WITHIN_MS.len());
    LATE_CLOSES[bucket].fetch_add(1, Relaxed);
    if landed {
        LATE_AFTER_CARD.fetch_add(1, Relaxed);
    }
}

/// The later locks' and late closes' part of the line, taken; `None` when
/// nothing was counted.
fn late_line() -> Option<String> {
    let later = LATER.swap(0, Relaxed);
    let late = LATE_CLOSES.each_ref().map(|c| c.swap(0, Relaxed));
    let after_card = LATE_AFTER_CARD.swap(0, Relaxed);
    let all: u64 = late.iter().sum();
    if later == 0 && all == 0 {
        return None;
    }
    Some(format!(
        "locks closed with a later one open at the submission {later} (the close's bytes sent); closes after the \
         bytes went up open {all} (under 8 ms {}, 16 ms {}, 33 ms {}, later {}; after the card had run that \
         submission {after_card})",
        late[0], late[1], late[2], late[3]
    ))
}

const OPEN_WORDS: [&str; 6] = [
    "timed out",
    "the wait used up",
    "opened by the submitting thread",
    "late closer left out",
    "wait off",
    "not waited for",
];

/// What became of the wait for an open lock's close before a submission's
/// upload of an object (`crate::bufobj::lock_event`): counted for the line.
pub(crate) fn settled(how: crate::bufobj::Settled) {
    use crate::bufobj::Settled;
    let open = match how {
        Settled::NotOpen => return,
        Settled::Closed(waited) => {
            let us = waited.as_micros() as u64;
            SETTLED[0].fetch_add(1, Relaxed);
            SETTLED[1].fetch_add(us, Relaxed);
            SETTLED[2].fetch_max(us, Relaxed);
            SETTLED[3].fetch_add(1, Relaxed);
            return;
        }
        Settled::TimedOut(_) => 0,
        Settled::Spent => 1,
        Settled::OwnThread => 2,
        Settled::Skipped => 3,
        Settled::Off => 4,
        Settled::Late => 5,
    };
    STILL_OPEN[open].fetch_add(1, Relaxed);
}

/// The fix's part of the line, from its counts since the last (taken);
/// `None` when nothing was counted.
fn settled_line() -> Option<String> {
    let settled = [0, 1, 2].map(|i| SETTLED[i].swap(0, Relaxed));
    let open: Vec<u64> = STILL_OPEN.iter().map(|c| c.swap(0, Relaxed)).collect();
    if settled[0] == 0 && open.iter().all(|&n| n == 0) {
        return None;
    }
    let open: Vec<String> = open
        .iter()
        .zip(OPEN_WORDS)
        .map(|(n, w)| format!("{w} {n}"))
        .collect();
    Some(format!(
        "reads under open locks sent as the close left them {} ({} in all; waited {:.1} ms in all, longest {:.2} \
         ms), sent with the lock open: {}",
        settled[0],
        SETTLED[3].load(Relaxed),
        settled[1] as f64 / 1e3,
        settled[2] as f64 / 1e3,
        open.join(", ")
    ))
}

/// Whether the check runs: `LARP_HAZARD_CHECK` decides where it is set
/// (`=0` off); where it is not, on for the test channel only
/// ([`crate::channel::measuring`]).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::channel::measuring("LARP_HAZARD_CHECK"))
}

/// A hit of `kind`: counted; said with `details` while under [`LINES`].
pub(crate) fn hit(kind: Kind, details: impl FnOnce() -> String) {
    SINCE[kind as usize].fetch_add(1, Relaxed);
    let n = TOTAL[kind as usize].fetch_add(1, Relaxed);
    if n >= LINES {
        return;
    }
    let (started, finished) = crate::host::submissions();
    // The title's reuse of its rings and double buffers, harmless here
    // (the module's text): counted on the line, its hits said for a
    // debugging run only. As warnings, 33 lines of every session stood
    // beside the real ones.
    if !warned(kind) {
        tracing::debug!(
            target: "larp_gpu::hazard",
            submitted = started,
            landed = finished,
            frame = crate::frame::current(),
            title = %title_frames(),
            "hazard {}/{}: {}: {}",
            n + 1,
            LINES,
            WORDS[kind as usize],
            details()
        );
        return;
    }
    tracing::warn!(
        target: "larp_gpu::hazard",
        submitted = started,
        landed = finished,
        frame = crate::frame::current(),
        title = %title_frames(),
        "hazard {}/{}: {}: {}",
        n + 1,
        LINES,
        WORDS[kind as usize],
        details()
    );
    if n + 1 == LINES {
        tracing::warn!(
            target: "larp_gpu::hazard",
            "hazard: {} said {} times; from now on only counted on the memory line",
            SHORT[kind as usize],
            LINES
        );
    }
}

/// Whether a hit of `kind` is said as a warning: every kind but the one
/// read as the title's normal reuse of its buffers ([`Kind::ObjectLockOverRead`]).
fn warned(kind: Kind) -> bool {
    kind != Kind::ObjectLockOverRead
}

/// The calling thread's nearest frames outside our executable (the
/// title's, or a library's), nearest first, as text. Only for said lines.
fn title_frames() -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW, GetModuleHandleW,
    };
    let module_of = |address: usize| {
        let mut module = std::ptr::null_mut();
        // SAFETY: a lookup by address that takes no reference.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                address as *const u16,
                &mut module,
            )
        };
        module as usize
    };
    // SAFETY: our own executable's handle.
    let ours = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let mut frames = [std::ptr::null_mut(); 24];
    // SAFETY: room for the frames asked for.
    let n = unsafe {
        RtlCaptureStackBackTrace(
            1,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    let outside: Vec<String> = frames[..n as usize]
        .iter()
        .filter(|&&f| module_of(f as usize) != ours)
        .take(6)
        .map(|f| format!("{:#x}", *f as usize))
        .collect();
    if outside.is_empty() {
        "none (our own thread)".into()
    } else {
        outside.join(" < ")
    }
}

/// A write lock of `mode` opened over `[from, to)`; `newest` is the
/// newest submission that read a final range there (0: none). A hit if it
/// has not landed.
pub(crate) fn lock_opened(
    kind: Kind,
    mode: u8,
    from: usize,
    to: usize,
    newest: u64,
    what: impl FnOnce() -> String,
) {
    if newest == 0 || newest <= crate::host::finished() {
        return;
    }
    if mode == 5 {
        NO_OVERWRITE.fetch_add(1, Relaxed);
        return;
    }
    hit(kind, || {
        format!(
            "lock {from:#x}..{to:#x} ({} bytes) mode {mode}, read by submission {newest}, {}",
            to - from,
            what()
        )
    });
}

/// The counts since the last call, for the memory line; `None` when all
/// are 0.
pub(crate) fn line() -> Option<String> {
    let since: Vec<u64> = SINCE.iter().map(|c| c.swap(0, Relaxed)).collect();
    let no_overwrite = NO_OVERWRITE.swap(0, Relaxed);
    let settled = settled_line();
    let late = late_line();
    let open_sends = open_sends_line();
    if since.iter().all(|&n| n == 0)
        && no_overwrite == 0
        && settled.is_none()
        && late.is_none()
        && open_sends.is_none()
    {
        return None;
    }
    let parts: Vec<String> = since
        .iter()
        .zip(TOTAL.iter())
        .zip(SHORT)
        .map(|((n, t), s)| format!("{s} {n} ({} in all)", t.load(Relaxed)))
        .collect();
    Some(format!(
        "{}; no-overwrite locks over read ranges {no_overwrite} (not said){}{}{}",
        parts.join(", "),
        settled.map_or(String::new(), |s| format!("; {s}")),
        late.map_or(String::new(), |s| format!("; {s}")),
        open_sends.map_or(String::new(), |s| format!("; {s}"))
    ))
}

#[cfg(test)]
mod tests {
    /// The lock over an object a submission reads is the title's normal
    /// reuse (read 12-08, again 12-25: nothing goes to the card at a lock's
    /// opening); the other kinds are faults and stay warnings.
    #[test]
    fn only_the_harmless_kind_is_not_said_as_a_warning() {
        use super::{Kind, warned};
        assert!(!warned(Kind::ObjectLockOverRead));
        for kind in [Kind::LockOverRead, Kind::ReadUnderLock, Kind::ViewAcross] {
            assert!(warned(kind), "{kind:?}");
        }
    }

    use super::*;
    use std::time::Duration;

    /// The tests that take the line, one at a time (it empties the counts).
    static LINE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn settled_waits_on_the_line() {
        use crate::bufobj::Settled;
        let _one = LINE.lock().unwrap_or_else(|e| e.into_inner());
        settled(Settled::NotOpen);
        settled(Settled::Closed(Duration::from_micros(1_500)));
        settled(Settled::Closed(Duration::from_micros(500)));
        settled(Settled::TimedOut(Duration::from_millis(4)));
        settled(Settled::OwnThread);
        settled(Settled::Skipped);
        let said = line().expect("counts");
        assert!(
            said.contains(
                "reads under open locks sent as the close left them 2 (2 in all; waited 2.0 ms in all, \
                 longest 1.50 ms), sent with the lock open: timed out 1, the wait used up 0, opened by the \
                 submitting thread 1, late closer left out 1, wait off 0"
            ),
            "{said}"
        );
        // Taken: the next line has none of them.
        assert!(line().is_none_or(|l| !l.contains("sent as the close")));
    }

    #[test]
    fn late_closes_and_later_locks_on_the_line() {
        let _one = LINE.lock().unwrap_or_else(|e| e.into_inner());
        later_lock();
        late_close(Duration::from_millis(3), false);
        late_close(Duration::from_millis(12), true);
        late_close(Duration::from_millis(40), true);
        let said = line().expect("counts");
        assert!(
            said.contains(
                "locks closed with a later one open at the submission 1 (the close's bytes sent); closes after the \
                 bytes went up open 3 (under 8 ms 1, 16 ms 1, 33 ms 0, later 1; after the card had run that \
                 submission 2)"
            ),
            "{said}"
        );
        assert!(line().is_none_or(|l| !l.contains("later one open")));
    }

    #[test]
    fn sends_not_waited_for_on_the_line() {
        use crate::bufobj::{Late, OpenSent, Settled};
        let _one = LINE.lock().unwrap_or_else(|e| e.into_inner());
        COUNTED.with(|c| c.set(true));
        settled(Settled::Late);
        open_send(OpenSent::Sent);
        open_send(OpenSent::Sent);
        open_send(OpenSent::Closed);
        open_send(OpenSent::Busy);
        open_send_closed(Late::InTime);
        open_send_closed(Late::Finished);
        open_send_closed(Late::OtherLock);
        let said = line().expect("counts");
        assert!(said.contains("late closer left out 0, wait off 0, not waited for 1"), "{said}");
        assert!(
            said.contains(
                "sends not waited for 2 (their closes wrote over them while the submission was on the card 1, came \
                 after it had finished 1, came with another lock open 1; the lock closed while the send was made 1, \
                 sent as before: the memory another lock's 1, no memory 0; 0.0 MB copied for them in 0.0 ms)"
            ),
            "{said}"
        );
        assert!(line().is_none_or(|l| !l.contains("sends not waited for")));
    }

    #[test]
    fn counts_and_line() {
        let _one = LINE.lock().unwrap_or_else(|e| e.into_inner());
        for _ in 0..(LINES + 3) {
            hit(Kind::ViewAcross, || "test".into());
        }
        let line = line().expect("counts");
        assert!(
            line.contains(&format!(
                "views across buffers {} ({} in all)",
                LINES + 3,
                LINES + 3
            )),
            "{line}"
        );
    }

    #[test]
    fn landed_reads_are_no_hit() {
        // Nothing submitted in a test: a read by submission 0 never counts,
        // nor does a no-overwrite lock count as a hit.
        lock_opened(Kind::LockOverRead, 2, 0x1000, 0x2000, 0, || unreachable!());
        assert_eq!(TOTAL[Kind::LockOverRead as usize].load(Relaxed), 0);
        lock_opened(Kind::LockOverRead, 5, 0x1000, 0x2000, 7, || unreachable!());
        assert_eq!(TOTAL[Kind::LockOverRead as usize].load(Relaxed), 0);
        lock_opened(Kind::LockOverRead, 2, 0x1000, 0x2000, 7, || {
            "buffer x".into()
        });
        assert_eq!(TOTAL[Kind::LockOverRead as usize].load(Relaxed), 1);
    }
}
