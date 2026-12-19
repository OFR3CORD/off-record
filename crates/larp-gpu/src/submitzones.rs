//! The submit path's zones in the profiler (builds that are its client,
//! `larp_tracy::ON`; nothing otherwise): the title's queue calls and
//! present, the frame event wait, the layer's places around a submission
//! ([`enter`]), the stages of a submission one after another inside it
//! ([`submission`], [`to`]), and the waits and host calls inside those
//! ([`within`], [`host`]).
//!
//! A place entered is a zone until its guard goes; a stage is a zone from
//! its [`to`] until the next one or the end of the place it is in. A place
//! entered inside a stage is a zone inside the stage's, its own stages end
//! with it, and the stage goes on after it: zones end in the order they
//! began.
//! A reader of the trace finds the frames by "the title's present".
//!
//! The same places and stages are also summed in any build, with the
//! memory line on (`LARP_MEMORY_LINE=1`, `crate::hostmem::memory_line_info`):
//! each thread's time from one [`to`] (or [`enter`], [`submission`]) to the
//! next goes to the place it was in, in microseconds ([`SUMS`]), and the
//! frame line is followed by those per frame, the heaviest first ([`take`]).
//! A place entered inside a stage has its own time, not the stage's: the
//! sums are each place's own, and those of a submission add up to its
//! whole. Release logs had only the submission's whole preparing (some
//! 1 us a draw at 9-13k draws) and nothing of where it went. With the line
//! off, each call costs one relaxed load ([`counting`]); with it on, a
//! look at the clock and a relaxed add, some tens of nanoseconds, at each
//! of the 39 stage changes of a submission.

use larp_tracy::Zone;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// A place or stage that has a zone.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    // `Host::submit`, stage by stage.
    /// Waiting for the submission lock.
    Lock,
    /// `plan_card_order`.
    Plan,
    /// `late_blocked` and the settle or wait it asks for.
    Blocked,
    /// The sweep, with the settle made for it.
    Sweep,
    /// `make_waiting`, `shadow::preparing`.
    Begin,
    /// The one write-watch asking, its rechecks and the settles they ask for.
    AskOnce,
    /// `run_deferred` of each list (with its planned fills' wait).
    Steps,
    /// `prelude` of each list.
    Preludes,
    /// `Batch::flush`.
    Flush,
    /// `ask_once_end`, `take_snapshots`, the settle for card results.
    Snapshots,
    PiecesSend,
    TextureSend,
    /// `small_send`: buffer objects' and taken buffers' bytes.
    SmallSend,
    /// `crate::heapfeed::send`: the fed graphics heap's copies, recorded
    /// and sent (once a part of `small_send`'s stage, which was 4.4-6 ms a
    /// frame in the city on 12-08 with nothing to tell the two apart).
    HeapSend,
    /// The copy queue's signal behind the uploads and the tile mappings of
    /// reserved buffers (`crate::sparse::send`), ahead of the lists.
    TileMaps,
    CardBefore,
    /// The host's `ExecuteCommandLists` of the lists, its `Signal`, the
    /// card clock's signal.
    Execute,
    /// After the send: the ranges the flight declares, until the return.
    After,
    /// A submission that is waited for: from its execute to the return.
    Sync,
    // Outside `Host::submit`.
    /// The title's `ExecuteCommandLists`, outside what is below.
    Queue,
    /// `execute_late` around its submission: joining the line of flights.
    Join,
    /// `execute_late` after the join: the settle or wait it asks for
    /// (fewer than 256 lists in the air; bottom-of-pipe writes).
    Most,
    /// `land`: landed flights' lists reset and kept.
    Land,
    /// `queue::release_held`, outside the submissions it makes.
    Release,
    /// `queue::release_held` waiting for another thread's pass to end (its
    /// lock), which may be making a submission: apart from the pass's own
    /// work.
    ReleaseWait,
    /// The title's present, outside the above.
    Present,
    /// The title's queue `Signal`.
    Signal,
    /// The title's queue `Wait`.
    Wait,
    /// The frame event wait (`frame::wait`, sleeping to the tick).
    FrameWait,
}

/// A wait or host call inside a place ([`within`]).
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Waiting for flights to land, or for the card.
    Landings,
    /// Waiting for the submission lock outside a submission.
    Lock,
    /// A host call of the layer's own: list resets and closes,
    /// `ExecuteCommandLists`, `UpdateTileMappings`, signals.
    Host,
}

thread_local! {
    /// The zone of the stage this thread is in.
    static STAGE: RefCell<Option<Zone>> = const { RefCell::new(None) };
    /// The place or stage this thread is in for the sums, and since when
    /// ([`counting`]): `None` outside every place.
    static AT: Cell<Option<(Place, Instant)>> = const { Cell::new(None) };
}

/// The places, for the sums: [`Place::FrameWait`] is the last.
const PLACES: usize = Place::FrameWait as usize + 1;

/// Microseconds spent in each place ([`Place`] as the index) by all threads
/// since the last [`take`], each place's own time ([`counting`]).
static SUMS: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];

/// Frames presented since the last [`take`] ([`frame`]).
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// Whether the sums are kept: 0 not asked yet, 1 no, 2 yes.
static COUNTING: AtomicU8 = AtomicU8::new(0);

/// Whether the places' times are summed ([`SUMS`]): with the memory line at
/// info. One relaxed load once asked; the first asking reads the setting.
#[inline(always)]
fn counting() -> bool {
    match COUNTING.load(Relaxed) {
        2 => true,
        1 => false,
        _ => counting_first(),
    }
}

#[cold]
fn counting_first() -> bool {
    let on = crate::hostmem::memory_line_info();
    COUNTING.store(if on { 2 } else { 1 }, Relaxed);
    on
}

/// This thread goes to `next` (`None`: out of every place) at `now`: the
/// place it was in has its time since it went there. Returns that place.
fn go(next: Option<Place>, now: Instant) -> Option<Place> {
    let was = AT.replace(next.map(|p| (p, now)));
    was.map(|(place, since)| {
        let us = now.saturating_duration_since(since).as_micros() as u64;
        SUMS[place as usize].fetch_add(us, Relaxed);
        place
    })
}

/// A frame was presented: what the sums are divided by.
#[inline(always)]
pub(crate) fn frame() {
    if counting() {
        FRAMES.fetch_add(1, Relaxed);
    }
}

/// The name of a place in the line ([`take`]).
fn name(place: Place) -> &'static str {
    match place {
        Place::Lock => "the submission lock",
        Place::Plan => "plan_card_order",
        Place::Blocked => "late_blocked",
        Place::Sweep => "sweep",
        Place::Begin => "make_waiting",
        Place::AskOnce => "the write-watch asking",
        Place::Steps => "steps (copies, refreshes, fills)",
        Place::Preludes => "preludes",
        Place::Flush => "flushes",
        Place::Snapshots => "snapshots",
        Place::PiecesSend => "pieces_send",
        Place::TextureSend => "texture_send",
        Place::SmallSend => "small_send",
        Place::HeapSend => "heap_send",
        Place::TileMaps => "copy signal and tile mappings",
        Place::CardBefore => "card_before",
        Place::Execute => "execute and signal",
        Place::After => "after the send",
        Place::Sync => "waited-for submission (card)",
        Place::Queue => "the title's ExecuteCommandLists",
        Place::Join => "execute_late: join the line",
        Place::Most => "execute_late: the wait under 256 lists",
        Place::Land => "land: lists reset",
        Place::Release => "release_held",
        Place::ReleaseWait => "release_held: waiting for another release",
        Place::Present => "the title's present",
        Place::Signal => "the title's queue Signal",
        Place::Wait => "the title's queue Wait",
        Place::FrameWait => "frame event wait",
    }
}

/// Every place, in [`Place`]'s order.
const ALL: [Place; PLACES] = [
    Place::Lock,
    Place::Plan,
    Place::Blocked,
    Place::Sweep,
    Place::Begin,
    Place::AskOnce,
    Place::Steps,
    Place::Preludes,
    Place::Flush,
    Place::Snapshots,
    Place::PiecesSend,
    Place::TextureSend,
    Place::SmallSend,
    Place::HeapSend,
    Place::TileMaps,
    Place::CardBefore,
    Place::Execute,
    Place::After,
    Place::Sync,
    Place::Queue,
    Place::Join,
    Place::Most,
    Place::Land,
    Place::Release,
    Place::ReleaseWait,
    Place::Present,
    Place::Signal,
    Place::Wait,
    Place::FrameWait,
];

/// The sums since the last call, per frame presented since: the frames,
/// then the stages of `Host::submit` and the places outside it, each as
/// (name, milliseconds a frame), the heaviest first and those with none
/// left out. `None` where the sums are not kept.
pub(crate) fn take() -> Option<Stages> {
    if !counting() {
        return None;
    }
    let frames = FRAMES.swap(0, Relaxed).max(1) as f64;
    let us = SUMS.each_ref().map(|s| s.swap(0, Relaxed));
    Some(Stages::of(frames, &us))
}

/// What [`take`] returns.
pub(crate) struct Stages {
    pub(crate) frames: f64,
    pub(crate) inside: Vec<(&'static str, f64)>,
    pub(crate) outside: Vec<(&'static str, f64)>,
}

impl Stages {
    fn of(frames: f64, us: &[u64; PLACES]) -> Stages {
        let mut inside = Vec::new();
        let mut outside = Vec::new();
        for place in ALL {
            let n = us[place as usize];
            if n == 0 {
                continue;
            }
            let side = if (place as usize) <= Place::Sync as usize {
                &mut inside
            } else {
                &mut outside
            };
            side.push((name(place), n as f64 / 1e3 / frames));
        }
        for side in [&mut inside, &mut outside] {
            side.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        Stages {
            frames,
            inside,
            outside,
        }
    }

    /// One side as text: `name ms; name ms`, at most `n`.
    pub(crate) fn text(side: &[(&'static str, f64)], n: usize) -> String {
        side.iter()
            .take(n)
            .map(|(name, ms)| format!("{name} {ms:.2}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

fn of(place: Place) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match place {
        Place::Lock => at!("submit: the submission lock"),
        Place::Plan => at!("submit: plan_card_order"),
        Place::Blocked => at!("submit: late_blocked"),
        Place::Sweep => at!("submit: sweep"),
        Place::Begin => at!("submit: make_waiting"),
        Place::AskOnce => at!("submit: the write-watch asking"),
        Place::Steps => at!("submit: steps (copies, refreshes, fills)"),
        Place::Preludes => at!("submit: preludes"),
        Place::Flush => at!("submit: flushes"),
        Place::Snapshots => at!("submit: snapshots"),
        Place::PiecesSend => at!("submit: pieces_send"),
        Place::TextureSend => at!("submit: texture_send"),
        Place::SmallSend => at!("submit: small_send"),
        Place::HeapSend => at!("submit: heap_send"),
        Place::TileMaps => at!("submit: copy signal and tile mappings"),
        Place::CardBefore => at!("submit: card_before"),
        Place::Execute => at!("submit: execute and signal"),
        Place::After => at!("submit: after the send"),
        Place::Sync => at!("submit: waited-for submission"),
        Place::Queue => at!("the title's ExecuteCommandLists"),
        Place::Join => at!("execute_late: join the line"),
        Place::Most => at!("execute_late: the wait under 256 lists"),
        Place::Land => at!("land: lists reset"),
        Place::Release => at!("release_held"),
        Place::ReleaseWait => at!("release_held: waiting for another release"),
        Place::Present => at!("the title's present"),
        Place::Signal => at!("the title's queue Signal"),
        Place::Wait => at!("the title's queue Wait"),
        Place::FrameWait => at!("frame event wait"),
    })
}

/// A place's zone and the stage it interrupts, until the guard goes.
#[must_use]
pub(crate) struct Opened {
    zone: Option<Zone>,
    outer: Option<Zone>,
    /// With the sums kept: the place this thread was in before (`None`:
    /// none), which goes on when the guard goes.
    counted: Option<Option<Place>>,
}

/// The sums' side of entering `place` ([`go`]): the place this thread was
/// in, for the guard to go back to.
#[inline(always)]
fn count_in(place: Place) -> Option<Option<Place>> {
    counting().then(|| go(Some(place), Instant::now()))
}

/// In `place` until the guard goes.
pub(crate) fn enter(place: Place) -> Opened {
    let counted = count_in(place);
    if !larp_tracy::ON {
        return Opened {
            zone: None,
            outer: None,
            counted,
        };
    }
    let zone = of(place);
    let outer = STAGE.with(|s| s.take());
    Opened {
        zone: Some(zone),
        outer,
        counted,
    }
}

/// `Host::submit` until the guard goes: its first stage is the lock.
pub(crate) fn submission() -> Opened {
    LAST_STAGE.store(Place::Lock as u8 + 1, Relaxed);
    let counted = count_in(Place::Lock);
    if !larp_tracy::ON {
        return Opened {
            zone: None,
            outer: None,
            counted,
        };
    }
    let zone = larp_tracy::zone!("submission");
    let outer = STAGE.with(|s| s.replace(Some(of(Place::Lock))));
    Opened {
        zone: Some(zone),
        outer,
        counted,
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        // The sums: the last stage has its time, and the place this one
        // interrupted goes on from now.
        if let Some(outer) = self.counted.take() {
            go(outer, Instant::now());
        }
        if !larp_tracy::ON {
            return;
        }
        // Its last stage, then itself, then the stage it interrupted
        // goes on: zones end in the order they began.
        drop(STAGE.with(|s| s.take()));
        drop(self.zone.take());
        let outer = self.outer.take();
        STAGE.with(|s| *s.borrow_mut() = outer);
    }
}

/// The stage a submission went to last, by any submitting thread
/// ([`Place`] as the index, plus one; 0: none yet): for a stall's line
/// (`crate::host::submitting_now`), which another thread writes while the
/// submitting thread may be stuck in it. One relaxed store a stage.
static LAST_STAGE: AtomicU8 = AtomicU8::new(0);

/// The stage a submission went to last ([`LAST_STAGE`]), named as in the
/// stage line; `None` before the first.
pub(crate) fn last_stage() -> Option<&'static str> {
    match LAST_STAGE.load(Relaxed) {
        0 => None,
        n => ALL.get(usize::from(n) - 1).map(|&p| name(p)),
    }
}

/// The next stage of a submission (or the next part of a place).
pub(crate) fn to(place: Place) {
    LAST_STAGE.store(place as u8 + 1, Relaxed);
    // The sums: only inside a place ([`enter`], [`submission`]), whose
    // guard ends the stage; a stage begun outside every place would run
    // on until the thread's next one.
    if counting() && AT.get().is_some() {
        go(Some(place), Instant::now());
    }
    if !larp_tracy::ON {
        return;
    }
    drop(STAGE.with(|s| s.take()));
    let next = of(place);
    STAGE.with(|s| *s.borrow_mut() = Some(next));
}

/// A wait or host call, a zone until it goes.
pub(crate) fn within(kind: Kind) -> Zone {
    use larp_tracy::location as at;
    if !larp_tracy::connected() {
        return Zone::off();
    }
    Zone::at(match kind {
        Kind::Landings => at!("wait: landings or the card"),
        Kind::Lock => at!("wait: the submission lock"),
        Kind::Host => at!("host call"),
    })
}

/// `f`, a host call of the layer's own ([`Kind::Host`]).
pub(crate) fn host<R>(f: impl FnOnce() -> R) -> R {
    let _host = within(Kind::Host);
    f()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The last stage's number ([`LAST_STAGE`]: the place's index plus
    /// one) names the place it was stored for.
    #[test]
    fn last_stage_names_its_place() {
        for place in ALL {
            assert_eq!(ALL[place as usize] as usize, place as usize);
            let n = place as u8 + 1;
            assert_eq!(ALL.get(usize::from(n) - 1).map(|&p| name(p)), Some(name(place)));
        }
        assert_eq!(name(ALL[Place::HeapSend as usize]), "heap_send");
    }

    /// The sums of one thread: each place's own time, a place entered inside
    /// a stage not counted in the stage, and the stage going on after it.
    #[test]
    fn places_have_their_own_time() {
        COUNTING.store(2, Relaxed);
        let us = |place: Place| SUMS[place as usize].load(Relaxed);
        let before = [Place::Lock, Place::Plan, Place::Land, Place::Flush].map(us);
        {
            let _submission = submission();
            std::thread::sleep(Duration::from_millis(5));
            to(Place::Plan);
            std::thread::sleep(Duration::from_millis(5));
            {
                let _land = enter(Place::Land);
                std::thread::sleep(Duration::from_millis(200));
            }
            to(Place::Flush);
        }
        assert_eq!(AT.get().map(|a| a.0), None, "out of every place again");
        let after = [Place::Lock, Place::Plan, Place::Land, Place::Flush].map(us);
        let d: [u64; 4] = std::array::from_fn(|i| (after[i] - before[i]) / 1000);
        // Short sleeps overshoot by up to a timer tick (15.6 ms on a default
        // Windows timer, more on a busy machine), so the bounds only tell the
        // 200 ms land apart from the 5 ms stages around it.
        assert!(d[0] >= 5, "the lock {d:?}");
        assert!(d[1] >= 5 && d[1] < 150, "the plan without the land {d:?}");
        assert!(d[2] >= 200, "the land {d:?}");
        assert!(d[3] < 150, "the flush, ended by the guard {d:?}");
        // A stage outside every place is not begun.
        to(Place::Sweep);
        assert_eq!(AT.get().map(|a| a.0), None);
    }

    /// The line's order: the heaviest first, the stages of a submission
    /// apart from the places outside it, nothing for what had no time.
    #[test]
    fn stages_heaviest_first() {
        let mut us = [0u64; PLACES];
        us[Place::Steps as usize] = 2_000;
        us[Place::Flush as usize] = 6_000;
        us[Place::Sync as usize] = 1_000;
        us[Place::FrameWait as usize] = 40_000;
        us[Place::Present as usize] = 4_000;
        let s = Stages::of(2.0, &us);
        assert_eq!(
            s.inside,
            vec![
                ("flushes", 3.0),
                ("steps (copies, refreshes, fills)", 1.0),
                ("waited-for submission (card)", 0.5)
            ]
        );
        assert_eq!(
            s.outside,
            vec![("frame event wait", 20.0), ("the title's present", 2.0)]
        );
        assert_eq!(
            Stages::text(&s.inside, 2),
            "flushes 3.00; steps (copies, refreshes, fills) 1.00"
        );
    }
}
