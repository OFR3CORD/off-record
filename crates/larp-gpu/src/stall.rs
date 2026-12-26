//! What our threads are waiting for when the title stops making frames.
//!
//! Each thread that waits at one of our locks or conditions notes what it
//! waits for in a slot of its own ([`doing`]: a word, an address or number,
//! and since when), and puts back what it noted before when the wait ends.
//! The noting is a few atomic stores, made only where a thread is about to
//! block (a lock found held, a condition waited on), so it costs nothing
//! on the paths that do not wait.
//!
//! A thread of ours ([`start`]) looks at the frame count once a second.
//! When no frame has begun for `LARP_STALL_S` seconds (20 by default; 0
//! turns it off) it says, once per stall, every slot that is not idle: the
//! thread (its id and name), what it waits for, where, and for how long;
//! and the state of the locks it can look at without waiting (the guards'
//! and the journal's: held or free, and the thread that last took each).
//! One run stopped for 4 min 30 s with nothing said; this says who waits for
//! whom.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// What a thread is doing, as noted in its slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(crate) enum Doing {
    /// Nothing noted (running, or never waited).
    Nothing = 0,
    /// A kept thread with nothing to do (`crate::shadow`'s wide refresh).
    Idle,
    /// Waiting for the guards' lock (`crate::watch`).
    GuardsLock,
    /// Waiting for the write-watch journal's lock.
    JournalLock,
    /// Waiting to read title memory in place while the runtime changes its
    /// mapping (argument: the address).
    ReadingWait,
    /// The runtime waiting to change title memory's mapping until reads in
    /// place end (argument: the address).
    ChangeWait,
    /// Our handler of a write to a guarded block (argument: the address).
    Handler,
    /// Waiting for the card (a fence).
    CardWait,
    /// Waiting for the line of submissions sent ahead to move (a flight
    /// landed, joined, or the relay moved).
    LineWait,
    /// Waiting for the other threads' jobs of a wide refresh.
    WideWait,
    /// Waiting for a pipeline another thread makes.
    PipelineWait,
    /// Making a pipeline on this thread (a draw or dispatch waits for it).
    PipelineMake,
}

impl Doing {
    fn from(n: u32) -> Doing {
        const ALL: [Doing; 12] = [
            Doing::Nothing,
            Doing::Idle,
            Doing::GuardsLock,
            Doing::JournalLock,
            Doing::ReadingWait,
            Doing::ChangeWait,
            Doing::Handler,
            Doing::CardWait,
            Doing::LineWait,
            Doing::WideWait,
            Doing::PipelineWait,
            Doing::PipelineMake,
        ];
        ALL.get(n as usize).copied().unwrap_or(Doing::Nothing)
    }
}

/// Threads with a slot at most; later ones note nothing.
const SLOTS: usize = 256;

/// A cache line of its own: only its thread writes it, and a slot shared
/// a line with two others before (each store of one thread took the line
/// from the others).
#[repr(align(64))]
struct Slot {
    /// The thread's id (0: free).
    thread: AtomicU32,
    what: AtomicU32,
    arg: AtomicU64,
    /// Milliseconds since the process's clock began, as [`COARSE`] had it.
    since: AtomicU64,
    /// Notes made ([`doing`]) and locks taken ([`took`]) by the thread
    /// (diagnostics; only the thread itself counts, with a plain store).
    #[cfg(feature = "diagnostics")]
    counts: [AtomicU64; 2],
}

static SLOT: [Slot; SLOTS] = [const {
    Slot {
        thread: AtomicU32::new(0),
        what: AtomicU32::new(0),
        arg: AtomicU64::new(0),
        since: AtomicU64::new(0),
        #[cfg(feature = "diagnostics")]
        counts: [const { AtomicU64::new(0) }; 2],
    }
}; SLOTS];

/// The process's clock in milliseconds ([`now_ms`]) as the thread that
/// watches for stalls last read it (every 100 ms): what a note stores,
/// with no clock read of its own. One run: 8,346 notes and 26,239 locks
/// taken a frame, each with a read of the clock.
static COARSE: AtomicU64 = AtomicU64::new(0);

/// [`COARSE`], or the clock itself while nothing keeps it (the watching
/// thread not started, or `LARP_STALL_S=0`).
fn coarse() -> u64 {
    match COARSE.load(Relaxed) {
        0 => now_ms(),
        at => at,
    }
}
static TAKEN: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// This thread's slot (`u32::MAX`: none yet; `SLOTS`: none left).
    static MINE: std::cell::Cell<u32> = const { std::cell::Cell::new(u32::MAX) };
}

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

fn thread_id() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

fn slot() -> Option<&'static Slot> {
    let i = MINE.try_with(|m| {
        if m.get() == u32::MAX {
            let i = TAKEN.fetch_add(1, Relaxed).min(SLOTS as u32);
            if (i as usize) < SLOTS {
                SLOT[i as usize].thread.store(thread_id(), Relaxed);
            }
            m.set(i);
        }
        m.get()
    });
    i.ok().and_then(|i| SLOT.get(i as usize))
}

/// What [`doing`] returns: puts the slot back as it was when dropped.
pub(crate) struct Noted {
    before: Option<(u32, u64, u64)>,
    /// The profiler's zone of it (`larp_tracy`).
    #[allow(dead_code)]
    zone: larp_tracy::Zone,
}

/// The profiler's zone of `what`.
fn zone(what: Doing) -> larp_tracy::Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return larp_tracy::Zone::off();
    }
    larp_tracy::Zone::at(match what {
        Doing::Nothing => return larp_tracy::Zone::off(),
        Doing::Idle => at!("idle"),
        Doing::GuardsLock => at!("wait: the guards' lock"),
        Doing::JournalLock => at!("wait: the write-watch journal's lock"),
        Doing::ReadingWait => at!("wait: reading in place while the mapping changes"),
        Doing::ChangeWait => at!("wait: a mapping change until reads in place end"),
        Doing::Handler => at!("guard fault: a write to a guarded block"),
        Doing::CardWait => at!("wait: the card (a fence)"),
        Doing::LineWait => at!("wait: the line of flights"),
        Doing::WideWait => at!("wait: the other threads' refresh jobs"),
        Doing::PipelineWait => at!("pipeline: wait for another thread's"),
        Doing::PipelineMake => at!("pipeline: make here"),
    })
}

impl Drop for Noted {
    fn drop(&mut self) {
        if let (Some((what, arg, since)), Some(s)) = (self.before, slot()) {
            s.what.store(what, Relaxed);
            s.arg.store(arg, Relaxed);
            s.since.store(since, Relaxed);
        }
    }
}

/// Notes in this thread's slot that it is doing `what` (at `arg`) until
/// what this returns is dropped: plain stores into the thread's own cache
/// line, the time from [`COARSE`].
pub(crate) fn doing(what: Doing, arg: u64) -> Noted {
    let zone = zone(what);
    let Some(s) = slot() else {
        return Noted { before: None, zone };
    };
    #[cfg(feature = "diagnostics")]
    s.counts[0].store(s.counts[0].load(Relaxed) + 1, Relaxed);
    let before = (s.what.load(Relaxed), s.arg.load(Relaxed), s.since.load(Relaxed));
    s.arg.store(arg, Relaxed);
    s.since.store(coarse(), Relaxed);
    s.what.store(what as u32, Relaxed);
    Noted { before: Some(before), zone }
}

/// Diagnostics: notes made ([`doing`]) and locks taken ([`took`]) since
/// the last call, all threads: summed from the slots.
#[cfg(feature = "diagnostics")]
pub(crate) fn notes() -> [u64; 2] {
    static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let taken = (TAKEN.load(Relaxed) as usize).min(SLOTS);
    std::array::from_fn(|i| {
        let all: u64 = SLOT[..taken].iter().map(|s| s.counts[i].load(Relaxed)).sum();
        all.saturating_sub(LAST[i].swap(all, Relaxed))
    })
}

/// The thread that last took a lock of [`crate::watch`] (0 the guards', 1
/// the journal's), and when ([`COARSE`]).
pub(crate) static TAKER: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];

/// This thread took lock `which` of [`TAKER`]. Stored only where it
/// changes: a thread that takes the lock again and again within the same
/// tenth of a second reads the line and leaves it shared.
pub(crate) fn took(which: usize) {
    #[cfg(feature = "diagnostics")]
    if let Some(s) = slot() {
        s.counts[1].store(s.counts[1].load(Relaxed) + 1, Relaxed);
    }
    let (thread, at) = (u64::from(thread_id()), coarse());
    if TAKER[which][0].load(Relaxed) != thread {
        TAKER[which][0].store(thread, Relaxed);
    }
    if TAKER[which][1].load(Relaxed) != at {
        TAKER[which][1].store(at, Relaxed);
    }
}

/// The seconds without a new frame after which the stall is said
/// (`LARP_STALL_S`; 0: never): where it is not set, [`TEST_S`] for the test
/// channel (`crate::channel::test`) and 20 for main.
fn after_s() -> u64 {
    static S: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *S.get_or_init(|| after_s_of(std::env::var("LARP_STALL_S").ok().as_deref(), crate::channel::test()))
}

/// The test channel's [`after_s`] where `LARP_STALL_S` is not set. The
/// freezes players see in play last 2 to 10 s and end before 20 s
/// (a tester's run of 12-09: 2.5 s twice, the copy queue and `heap_send`);
/// at 20 s they left only the card times' longest stretch behind.
const TEST_S: u64 = 2;

/// [`after_s`] from `LARP_STALL_S` (`switch`, a whole number of seconds;
/// not set or not a number: the channel's) and whether the install is
/// the test channel's. Trimmed like the other env numbers: `set
/// LARP_STALL_S=0 && ...` in cmd keeps the space, and a padded `0` must
/// still turn the watcher off (larpcity/larp #1199).
fn after_s_of(switch: Option<&str>, test: bool) -> u64 {
    match switch.and_then(|v| v.trim().parse().ok()) {
        Some(s) => s,
        None if test => TEST_S,
        None => 20,
    }
}

/// Stalls said ([`say`]) by the watch in a run at most: at [`TEST_S`] a
/// run may have many; the stacks have a cap of their own ([`stacks`]).
const SAYS_MOST: u32 = 40;

/// Starts the thread that watches for stalls, once.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if after_s() == 0 {
        return;
    }
    ONCE.call_once(|| {
        COARSE.store(now_ms(), Relaxed);
        let _ = std::thread::Builder::new().name("larp-stall".into()).spawn(|| {
            let mut frame = crate::frame::current();
            let mut since = std::time::Instant::now();
            // Said at the time, and once more at three times it (what
            // moved between the two tells a slow wait from a stuck one).
            // Every thread's stack at the first report and 5 s after it:
            // the title's own watchdog ends the process about 30 s into a
            // hang (a tester's run of 12-07, leaving the binoculars), long before the
            // second report. Two dumps apart tell a spin from a wait.
            let mut said = 0;
            let mut dumped = 0;
            // (Per stall: a title that stops twice is shown both times,
            // 12-07, the tester's second stop was the one that ended the run.)
            // Besides, once a run, the stacks at the first EARLY_S seconds
            // without a frame ([`early_stacks`]).
            let mut early = false;
            // Stalls said this run ([`SAYS_MOST`]).
            let mut says = 0u32;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                COARSE.store(now_ms(), Relaxed);
                crate::host::tick();
                let now = crate::frame::current();
                if now != frame {
                    (frame, since, said, dumped) = (now, std::time::Instant::now(), 0, 0);
                    continue;
                }
                // Only in play (`crate::pipeline::world_loaded`): loading
                // screens stop the frames for seconds and would use up the
                // dumps before the world is entered. A stall that begins
                // in play keeps it: no frame, no window that ends it.
                if !crate::pipeline::world_loaded() {
                    continue;
                }
                let s = since.elapsed().as_secs();
                if !early && s >= EARLY_S && EARLY_S < after_s() {
                    early = true;
                    early_stacks(&format!("no frame begun for {s} s (frame {frame})"));
                }
                if (said == 0 && s >= after_s()) || (said == 1 && s >= 3 * after_s()) {
                    said += 1;
                    if says < SAYS_MOST {
                        says += 1;
                        let last = if says == SAYS_MOST { "; the last said this run" } else { "" };
                        say(&format!("no frame begun for {s} s (frame {frame}), in play{last}"));
                    }
                }
                if (dumped == 0 && said >= 1) || (dumped == 1 && s >= after_s() + 5) {
                    dumped += 1;
                    stacks(&format!("no frame begun for {s} s (frame {frame}), stacks {dumped} of 2 for this stall"));
                }
            }
        });
    });
}

/// The seconds without a new frame after which every thread's stack is
/// printed once a run ([`early_stacks`]), well before a stall is said.
const EARLY_S: u64 = 5;

/// What prints every thread's stack (`larp_loader::dump_stacks`,
/// [`stacks_with`]).
static STACKS: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Keeps `dump` for [`stacks`].
pub(crate) fn stacks_with(dump: fn()) {
    let _ = STACKS.set(dump);
}

/// Every thread's stack the first time in a run that no frame has begun
/// for [`EARLY_S`] seconds. Players see freezes of 3 to 10 s about a
/// minute after they enter the world, which end before a stall is said
/// (`LARP_STALL_S`, 20 s) and so left nothing behind; a dump at 5 s shows
/// where the title waits during one. Once a run, apart from the stall's
/// own dumps ([`stacks`]): it takes none of their six, and a stall that
/// goes on is still dumped at its report and 5 s after, as before. The
/// dump is the same (`larp_loader::dump_stacks`, with the inspection of
/// each thread's registers and chains its caller gave it). Before a stall
/// it costs nothing: the watch looks at the frame count every tenth of a
/// second either way.
fn early_stacks(why: &str) {
    let Some(dump) = STACKS.get() else { return };
    tracing::warn!(
        "stall: {why}; every thread's stack follows (the first {EARLY_S} s without a frame \
         this run, once a run)"
    );
    dump();
}

/// Every thread's stack, once per run: where each thread waits during a
/// stall (at a lock of ours, the title's, or in the system). At the second
/// report of a stall, three times `LARP_STALL_S` without a frame: a
/// title that has stopped for good says nothing else, and no debugger
/// attaches from outside under Proton. `LARP_STACKS` (diagnostics
/// builds) prints them at set times instead.
fn stacks(why: &str) {
    static DONE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let Some(dump) = STACKS.get() else { return };
    if DONE.fetch_add(1, Relaxed) >= 6 {
        return;
    }
    tracing::warn!("stall: {why}; every thread's stack follows (two per stall, six a run at most)");
    dump();
}

/// Every thread's stack for the hitch watch (`crate::hitch`), which keeps
/// its own count of them.
pub(crate) fn hitch_stacks(why: &str) {
    let Some(dump) = STACKS.get() else { return };
    tracing::warn!("{why}; every thread's stack follows");
    dump();
}

/// The name a thread was given (`SetThreadDescription`), if any.
fn name_of(thread: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened and closed here; the description is the
    // system's string, freed with `LocalFree`.
    unsafe {
        let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread);
        if handle.is_null() {
            return String::new();
        }
        let mut text: *mut u16 = std::ptr::null_mut();
        let ok = GetThreadDescription(handle, &mut text) >= 0 && !text.is_null();
        let mut name = String::new();
        if ok {
            let mut n = 0;
            while *text.add(n) != 0 && n < 256 {
                n += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            windows_sys::Win32::Foundation::LocalFree(text.cast());
        }
        CloseHandle(handle);
        name
    }
}

/// A stall line's part on pipelines ([`say`]): `waits` threads of ours
/// waiting for one (`Doing::PipelineWait`), the longest for `longest_ms`,
/// and `makes` making one.
fn pipeline_words(waits: u32, longest_ms: u64, makes: u32) -> String {
    if waits == 0 {
        format!("no thread waits for a pipeline ({makes} making one)")
    } else {
        format!(
            "{waits} thread{} waiting for a pipeline, the longest for {longest_ms} ms ({makes} making one)",
            if waits == 1 { "" } else { "s" }
        )
    }
}

/// Says what every thread with a slot is waiting for, and the locks'
/// state, under `why`.
pub(crate) fn say(why: &str) {
    let now = now_ms();
    let taken = (TAKEN.load(Relaxed) as usize).min(SLOTS);
    let mut lines = Vec::new();
    let mut idle = 0;
    // Threads waiting for a pipeline and making one, and the longest wait.
    let mut pipelines = (0u32, 0u32, 0u64);
    for s in &SLOT[..taken] {
        let what = Doing::from(s.what.load(Relaxed));
        match what {
            Doing::Nothing => continue,
            Doing::Idle => {
                idle += 1;
                continue;
            }
            _ => {}
        }
        let thread = s.thread.load(Relaxed);
        let arg = s.arg.load(Relaxed);
        let at = format!("at {arg:#x}");
        let ms = now.saturating_sub(s.since.load(Relaxed));
        match what {
            Doing::PipelineWait => (pipelines.0, pipelines.2) = (pipelines.0 + 1, pipelines.2.max(ms)),
            Doing::PipelineMake => pipelines.1 += 1,
            _ => {}
        }
        lines.push(format!(
            "thread {thread} \"{}\": {what:?} {at} for {ms} ms",
            name_of(thread),
        ));
    }
    // What waiting queues hold: a title thread may wait for a fence whose
    // signal a queue holds behind a wait (`crate::queue::held_report`).
    let queues = crate::queue::held_report();
    let locks = crate::watch::locks_state();
    let taker = |w: usize| {
        let (t, at) = (TAKER[w][0].load(Relaxed), TAKER[w][1].load(Relaxed));
        format!("last taken by thread {t} \"{}\" {} ms ago", name_of(t as u32), now.saturating_sub(at))
    };
    let head = format!(
        "stall: {why}; {}; {}; {}; {} threads of ours noted a wait ({idle} more idle); guards' lock {} ({}), journal's {} ({}); {}",
        crate::host::submitting_now(),
        crate::host::card_now(),
        pipeline_words(pipelines.0, pipelines.2, pipelines.1),
        lines.len(),
        if locks.0 { "held" } else { "free" },
        taker(0),
        if locks.1 { "held" } else { "free" },
        taker(1),
        locks.2
    );
    // Into a file of its own first (`stalls.log` in `LARP_DATA_DIR`):
    // if what stopped the title is the log itself (a writer that no
    // longer reads the output), the lines below never come out.
    if let Some(dir) = std::env::var_os("LARP_DATA_DIR") {
        use std::io::Write;
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(std::path::Path::new(&dir).join("stalls.log"))
        {
            let _ = writeln!(file, "{head}");
            for line in lines.iter().chain(&queues) {
                let _ = writeln!(file, "  {line}");
            }
        }
    }
    tracing::warn!("{head}");
    for line in lines.iter().chain(&queues) {
        tracing::warn!("  stall: {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::{TEST_S, after_s_of, pipeline_words};

    /// `LARP_STALL_S` decides where it is set; else 2 s for the test
    /// channel and 20 for main.
    #[test]
    fn stall_seconds() {
        for test in [false, true] {
            assert_eq!(after_s_of(Some("7"), test), 7);
            assert_eq!(after_s_of(Some(" 0\r\n"), test), 0);
        }
        assert_eq!(after_s_of(None, true), TEST_S);
        assert_eq!(after_s_of(None, false), 20);
        assert_eq!(after_s_of(Some("soon"), true), TEST_S);
        assert_eq!(after_s_of(Some("soon"), false), 20);
        // larpcity/larp #1199: padded numbers are read; a padded 0 still
        // disables (`start` checks == 0).
        assert_eq!(after_s_of(Some(" 30 "), false), 30);
        assert_eq!(after_s_of(Some("0 "), false), 0);
        assert_eq!(after_s_of(Some("-1"), false), 20);
    }

    /// The stall line's part on pipelines.
    #[test]
    fn stall_pipelines() {
        assert_eq!(pipeline_words(0, 0, 2), "no thread waits for a pipeline (2 making one)");
        assert_eq!(
            pipeline_words(1, 11700, 3),
            "1 thread waiting for a pipeline, the longest for 11700 ms (3 making one)"
        );
        assert_eq!(
            pipeline_words(2, 2400, 0),
            "2 threads waiting for a pipeline, the longest for 2400 ms (0 making one)"
        );
    }
}
