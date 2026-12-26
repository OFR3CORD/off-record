//! Where the threads are while a frame runs long (`LARP_HITCH_MS`).
//!
//! The long frames of play (over 100 ms, a few a minute while the world
//! streams) arrive in the log with their length only: nearly all of them
//! have no wait for the card and a few milliseconds of preparing
//! (`crate::host`'s long-frame note), and the card stands idle through
//! them, so the time is spent on the title's threads, in its own code or
//! in ours under it, and no counter of the submitting thread sees it.
//!
//! `LARP_HITCH_MS=<n>` (not set, or 0: off) starts a thread that looks
//! every two milliseconds at when the last frame was presented. Once a
//! frame in play has run `n` ms without its present, it prints every
//! thread's stack (the stall watch's dump, `crate::stall`), and once more
//! if the frame is still not presented after another `n` ms: where the
//! title's main and render threads stand in the middle of the hitch. At
//! most [`MOST`] dumps a run (`LARP_HITCH_MOST`). A dump stops each thread
//! for the copy of its stack, so it lengthens the frame it looks at, and no
//! other; a run with it is for finding causes, not for timing.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What a title thread stood for, timed where it stands (a few such
/// places, each entered rarely): the microseconds add up over the run, and
/// the note of a long frame (`crate::host`) says what each added since the
/// present before. A long frame with none of them is the title's own.
#[derive(Clone, Copy)]
pub enum Cost {
    /// A draw or dispatch waiting for its pipeline, made here or by a worker.
    PipelineWait = 0,
    /// The pass over the heap's buffer views picked by index.
    HeapPass = 1,
    /// The title's main thread in a task-graph join (its workers' jobs).
    MainJoin = 2,
    /// Committed host buffers being made (a call into the kernel each), on
    /// whatever thread asked for a copy; also inside the pass above.
    NewBuffers = 3,
    /// Of the pipelines draws waited for, each counted once however many
    /// threads waited (`crate::pipeline`'s `wait_for`): from the first wait
    /// until a maker began on it (the makers' queue).
    PipelineQueue = 4,
    /// Their makers reading blobs from our store (a file read: the disk, if
    /// the system no longer holds the pages).
    PipelineRead = 5,
    /// The driver creating them from a blob.
    PipelineLoad = 6,
    /// The driver creating them with no blob: a compile.
    PipelineCompile = 7,
    /// The rest of their making: translations, descriptions, root signatures.
    PipelineOther = 8,
    /// A title thread in the title's own fence wait past its spin (the
    /// `larp` binary's hook): it stands until the card has run what the
    /// fence follows.
    TitleFence = 9,
    /// A recording thread waiting for another thread's rewrite of a global
    /// block's table (the `larp` binary's hook: one thread at a time).
    GlobalTables = 10,
    /// Card memory the CPU maps being made ([`card_mapped`]).
    CardMapped = 11,
}
pub(crate) const COSTS: usize = 12;
pub(crate) const COST_NAMES: [&str; COSTS] = [
    "waiting for pipelines",
    "the pass over the heap's views",
    "the main thread in task-graph joins",
    "making committed host buffers (all threads, also inside the pass)",
    "the waited pipelines, once each: before a maker began",
    "their blobs read",
    "the driver creating them from blobs",
    "the driver compiling them with no blob",
    "the rest of their making",
    "the title's own fence waits",
    "recording threads waiting for a global table's rewrite",
    "making card memory the CPU maps (all threads)",
];
/// Committed host buffers made so far ([`Cost::NewBuffers`] has their time).
static NEW_BUFFERS: AtomicU64 = AtomicU64::new(0);

/// Times the making of one committed host buffer: from this call to the
/// drop of what it gives.
pub(crate) fn new_buffer() -> impl Drop {
    struct Timed(std::time::Instant);
    impl Drop for Timed {
        fn drop(&mut self) {
            NEW_BUFFERS.fetch_add(1, Relaxed);
            cost(Cost::NewBuffers, self.0.elapsed().as_micros() as u64);
        }
    }
    Timed(std::time::Instant::now())
}

/// Who has card memory the CPU maps made (`Host::card_mapped_buffer`).
#[derive(Clone, Copy)]
pub(crate) enum CardUse {
    /// Upload arenas of buffer objects and taken buffers (`crate::staging`).
    Arena = 0,
    /// Chunks of the lists' scratch memory.
    Scratch = 1,
    /// Copies of title buffers of their own (`crate::shadow`).
    Copy = 2,
    /// Tables made once (the view heap's strides, the memory's directory).
    Table = 3,
}
const CARD_USES: [&str; 4] = ["upload arenas", "list scratch", "buffers' own copies", "tables"];
/// By use: how many, their microseconds, the longest.
static CARD_MADE: [[AtomicU64; 3]; 4] = [const { [const { AtomicU64::new(0) }; 3] }; 4];

/// Times the making of `bytes` of card memory the CPU maps for `by`, from this
/// call to the drop of what it gives. It is calls into the kernel that were
/// seen to stand 13 to 75 ms in play, title threads with them; one of 5 ms
/// and more is said, with what each use took so far.
pub(crate) fn card_mapped(by: CardUse, bytes: u64) -> impl Drop {
    struct Timed(std::time::Instant, CardUse, u64);
    impl Drop for Timed {
        fn drop(&mut self) {
            let us = self.0.elapsed().as_micros() as u64;
            cost(Cost::CardMapped, us);
            let [n, sum, longest] = &CARD_MADE[self.1 as usize];
            n.fetch_add(1, Relaxed);
            sum.fetch_add(us, Relaxed);
            longest.fetch_max(us, Relaxed);
            if us >= 5_000 {
                static SAID: AtomicU64 = AtomicU64::new(0);
                let nth = SAID.fetch_add(1, Relaxed) + 1;
                if nth <= 200 || nth.is_power_of_two() {
                    tracing::info!(
                        "card memory the CPU maps: {} KiB for {} took {:.1} ms (slow one {nth}); so far {}",
                        self.2 >> 10,
                        CARD_USES[self.1 as usize],
                        us as f64 / 1e3,
                        card_made_text()
                    );
                }
            }
        }
    }
    Timed(std::time::Instant::now(), by, bytes)
}

/// What was made by each use so far.
pub(crate) fn card_made_text() -> String {
    let each: Vec<String> = CARD_USES
        .iter()
        .zip(&CARD_MADE)
        .map(|(name, c)| (name, c.each_ref().map(|v| v.load(Relaxed))))
        .filter(|(_, [n, ..])| *n != 0)
        .map(|(name, [n, us, most])| format!("{name} {n} in {:.1} ms, the longest {:.1}", us as f64 / 1e3, most as f64 / 1e3))
        .collect();
    each.join("; ")
}

/// Committed host buffers made so far, and their microseconds.
pub(crate) fn new_buffers() -> (u64, u64) {
    (NEW_BUFFERS.load(Relaxed), COST_US[Cost::NewBuffers as usize].load(Relaxed))
}
static COST_US: [AtomicU64; COSTS] = [const { AtomicU64::new(0) }; COSTS];

/// `us` microseconds of `what` on a title thread.
pub fn cost(what: Cost, us: u64) {
    COST_US[what as usize].fetch_add(us, Relaxed);
}

/// Times a wait of a title thread as `what`, from this call to the drop of
/// what it gives: for waits that leave by several ways.
pub fn timed(what: Cost) -> impl Drop {
    struct Timed(Cost, std::time::Instant);
    impl Drop for Timed {
        fn drop(&mut self) {
            cost(self.0, self.1.elapsed().as_micros() as u64);
        }
    }
    Timed(what, std::time::Instant::now())
}

/// The microseconds of each [`Cost`] so far.
pub(crate) fn costs() -> [u64; COSTS] {
    std::array::from_fn(|i| COST_US[i].load(Relaxed))
}

/// The costs between two reads as text: those of a tenth of a millisecond
/// or more, or that there were none.
pub(crate) fn costs_text(before: &[u64; COSTS], now: &[u64; COSTS]) -> String {
    let said: Vec<String> = (0..COSTS)
        .map(|i| (COST_NAMES[i], now[i].saturating_sub(before[i])))
        .filter(|&(_, us)| us >= 100)
        .map(|(name, us)| format!("{name} {:.1} ms", us as f64 / 1e3))
        .collect();
    if said.is_empty() { "none of the timed waits of the title's threads".into() } else { said.join(", ") }
}

/// Dumps a run at most where `LARP_HITCH_MOST` does not say.
const MOST: u64 = 40;

/// When the last frame was presented (ms since the process's first look,
/// never 0 once a frame was), and how many were.
static PRESENTED_MS: AtomicU64 = AtomicU64::new(0);
static PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Every title present of the run, when the last was (microseconds since the first look, plus one) and
/// the thread that made it ([`frame_now`]).
static TITLE_PRESENTS: AtomicU64 = AtomicU64::new(0);
static LAST_PRESENT: AtomicU64 = AtomicU64::new(0);
static PRESENTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn now_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64 + 1
}

/// The title's presents so far, the time since the last, whether the world is shown, and the thread
/// that presented last: the clock of the watch of late frames (`larp_loader::watch_late_frames`).
pub fn frame_now() -> (u64, std::time::Duration, bool, u32) {
    let presents = TITLE_PRESENTS.load(Relaxed);
    let runs = now_us().saturating_sub(LAST_PRESENT.load(Relaxed));
    let world = presents > 0 && crate::pipeline::world_loaded();
    (presents, std::time::Duration::from_micros(runs), world, PRESENTER.load(Relaxed))
}

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// `LARP_HITCH_MS` as a number of milliseconds; 0 (off) where it is not
/// set or not a number.
fn threshold_of(switch: Option<&str>) -> u64 {
    switch.and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

fn threshold() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| threshold_of(std::env::var("LARP_HITCH_MS").ok().as_deref()))
}

/// Which dump (1 or 2) a frame that has run `ran` ms is due, having had
/// `had` already, with the threshold `ms`: the first at `ms`, the second at
/// twice it, none after.
fn due(ran: u64, had: u32, ms: u64) -> bool {
    ms != 0 && had < 2 && ran >= ms * (u64::from(had) + 1)
}

/// A frame was presented: the watch's clock starts again. Starts the watch
/// at the first one where the switch is on.
pub(crate) fn presented() {
    LAST_PRESENT.store(now_us(), Relaxed);
    // SAFETY: this thread's own id.
    PRESENTER.store(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, Relaxed);
    TITLE_PRESENTS.fetch_add(1, Relaxed);
    if threshold() == 0 {
        return;
    }
    PRESENTED_MS.store(now_ms(), Relaxed);
    PRESENTS.fetch_add(1, Relaxed);
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let ms = threshold();
        let most = threshold_of(std::env::var("LARP_HITCH_MOST").ok().as_deref());
        let most = if most == 0 { MOST } else { most };
        tracing::info!(ms, most, "hitch watch: every thread's stack once a frame in play has run this long (LARP_HITCH_MS)");
        let _ = std::thread::Builder::new().name("larp-hitch".into()).spawn(move || {
            let (mut frame, mut had, mut dumps) = (0u64, 0u32, 0u64);
            while dumps < most {
                std::thread::sleep(std::time::Duration::from_millis(2));
                let presents = PRESENTS.load(Relaxed);
                if presents != frame {
                    (frame, had) = (presents, 0);
                }
                let ran = now_ms().saturating_sub(PRESENTED_MS.load(Relaxed));
                if !due(ran, had, ms) || !crate::pipeline::world_loaded() {
                    continue;
                }
                had += 1;
                dumps += 1;
                crate::stall::hitch_stacks(&format!(
                    "hitch: the frame after present {presents} has run {ran} ms with no present (look {had} of 2 at \
                     this frame, dump {dumps} of {most} this run)"
                ));
                tracing::info!(
                    "hitch: the dump after present {presents} took {} ms",
                    now_ms().saturating_sub(PRESENTED_MS.load(Relaxed)).saturating_sub(ran)
                );
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::{Cost, cost, costs, costs_text, due, threshold_of, timed};

    #[test]
    fn a_timed_wait_is_added_when_it_ends() {
        let before = costs()[Cost::GlobalTables as usize];
        {
            let _wait = timed(Cost::GlobalTables);
            std::thread::sleep(std::time::Duration::from_millis(2));
            assert_eq!(costs()[Cost::GlobalTables as usize], before, "nothing while it lasts");
        }
        assert!(costs()[Cost::GlobalTables as usize] >= before + 2_000);
    }


    #[test]
    fn a_long_frame_names_the_waits_that_added_to_it() {
        let before = costs();
        assert_eq!(costs_text(&before, &before), "none of the timed waits of the title's threads");
        cost(Cost::PipelineWait, 120_000);
        cost(Cost::MainJoin, 50);
        let text = costs_text(&before, &costs());
        assert!(text.contains("waiting for pipelines 120.") && !text.contains("joins"), "{text}");
    }

    #[test]
    fn the_switch_is_off_unless_it_is_a_number() {
        assert_eq!(threshold_of(None), 0);
        assert_eq!(threshold_of(Some("")), 0);
        assert_eq!(threshold_of(Some("fast")), 0);
        assert_eq!(threshold_of(Some(" 45 ")), 45);
    }

    #[test]
    fn a_long_frame_is_looked_at_twice_at_most() {
        assert!(!due(44, 0, 45));
        assert!(due(45, 0, 45));
        assert!(!due(60, 1, 45));
        assert!(due(90, 1, 45));
        assert!(!due(900, 2, 45));
        assert!(!due(900, 0, 0));
    }
}
