//! Our own wait before the title's tick, in the place of the driver's Reflex sleep, where that
//! sleep leaves the card standing in the middle of the frame (`LARP_OWN_PACE=1`; off without it;
//! `watch` measures and leaves the sleep to the driver).
//!
//! The driver's sleep lets a frame's first lists arrive as the card gets through with the frame
//! before. The title's lists come over some ten milliseconds, and in calm places the card is done
//! with the first of them before the main ones are there. It then stands in every frame; the frame
//! is longer for it, and for the longer frame the driver sleeps longer still (24 December, a
//! kitchen, no generated frames: 25.2 ms with 5.9 of standing, 20.8 right after the sleep was left
//! out for a while, at the same work of the card).
//!
//! Here a tick begins so much before the card's end of the frame before (the lead) that every batch
//! of its lists is there a little before the card wants it, and ticks come as far apart as the card
//! works on a frame. The lead grows while a batch comes late and shrinks while all are early. That
//! way of measuring and pacing is Darner's (Darner by TrustNo1,
//! `native/crates/darner-pc/src/render/lead.rs`, f6191ebe, b71ed859, GPL-3.0-or-later).
//!
//! Two things are different here, because the title's chain is as long as it is and because the
//! player generates frames through Streamline:
//!
//! - Darner holds a frame to 1.75 times what lies between two of them. In our model of the frame
//!   that gives away a good part of the gain in the kitchen, and in the street, where the driver
//!   leaves no hole, it makes frames longer. Here the limit is what the driver's own sleep took
//!   from the tick to the card's end at the place where ours took over, and [`FEW`] more.
//! - The driver's sleep stays wherever it leaves the card standing for less than [`GATE`] a frame,
//!   and comes back where ours does not take most of the standing away (the title's own threads are
//!   the slow side there).
//!
//! What the card does is known from the card clock (`crate::host` `CardClock`): a signal behind
//! every send to the graphics queue, and here one more behind the present, so that the work of a
//! generated picture belongs to its frame. The clock's thread waits for each signal and not only
//! for the newest: some hundred wakes a second.
//!
//! Streamline's frame generation wants Reflex on and its markers; both stay as they are, only the
//! sleep's call is left out. Should it say that it does not see Reflex, the driver's sleep comes
//! back for good ([`waits`]).

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Times below are milliseconds.
///
/// The driver's sleep is left to it while the card stands less than this a frame.
const GATE: f64 = 1.5;
/// How much longer than with the driver's sleep a frame may take from its tick to the card's end.
const FEW: f64 = 3.0;
/// Ours stays only where the card stands for less than this part of what it stood before, or for
/// less than [`LITTLE`]; looked at after [`SETTLE`] frames.
const KEEP: f64 = 0.6;
const LITTLE: f64 = 1.0;
const SETTLE: u32 = 160;
/// So many frames with the driver's sleep before ours is tried, and after it was given back; each
/// time that comes soon again twice as many, three times at most. Ours that lasted [`LASTED`]
/// frames was no failure.
const LOOK: u32 = 64;
const SHUT: u32 = 300;
const LASTED: u32 = 600;

/// The lead goes to where a frame's lists are there this much before the card wants them, and once
/// what that varies by; by this part of what is missing with each frame, of which no more than
/// [`AT_ONCE`] counts: one long frame is no reason to begin the next ones late.
const EARLY: f64 = 0.3;
const STEP: f64 = 0.15;
const AT_ONCE: f64 = 3.0;
const FARTHEST: f64 = 60.0;
/// Towards the limit the lead goes by this part of the room that is left, a frame.
const GIVES: f64 = 0.05;
/// And a tick does not come sooner after the one before than a hold, which grows by this part of
/// what a frame takes too long: where the card does not set the pace, the lead alone holds nothing.
const HOLDS: f64 = 0.04;
/// A frame counts in the averages with at most so much more than they are (standing: [`CUT`]).
const SPIKE: f64 = 8.0;
const CUT: f64 = 6.0;
/// When the card will be through is reckoned from the frames before, and put right by this part of
/// what it was wrong by; and a tick is moved from an even pace by this part of what it would have to
/// be. (Darner's `PUT_RIGHT` and `PULL`, with his reasons: a long frame came back as a late tick
/// three frames on, and uneven ticks are long frames.)
const PUT_RIGHT: f64 = 0.25;
const PULL: f64 = 0.25;
/// So many frames' time too late is a pause, and so is a frame of this length.
const PAUSE: f64 = 4.0;
const LONG: f64 = 250.0;
/// No tick waits longer than this; slept in pieces, for what is known of the card changes
/// meanwhile; and what is not worth sleeping for.
const MOST: f64 = 60.0;
const PIECE: f64 = 2.0;
const NEAR: f64 = 0.3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Off,
    /// Measures, and leaves every sleep to the driver: the other side of a comparison.
    Watch,
    On,
}

fn parse(value: Option<&str>) -> Asked {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on") => Asked::On,
        Some("watch") => Asked::Watch,
        _ => Asked::Off,
    }
}

fn asked_for() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let asked = parse(std::env::var("LARP_OWN_PACE").ok().as_deref());
        if asked != Asked::Off {
            tracing::info!(
                taken = asked == Asked::On,
                "our own pace (LARP_OWN_PACE): the card's work is timed send by send; where the driver's Reflex sleep leaves \
                 it standing {GATE} ms a frame or more, ours takes its place (watch: it never does)"
            );
        }
        asked
    })
}

/// Whether the card's work is to be timed for this.
pub(crate) fn asked() -> bool {
    asked_for() != Asked::Off
}

/// Lists sent to the graphics queue in one go, or the present.
struct Batch {
    /// The clock's signal behind it.
    n: u64,
    sent: f64,
    /// The present: the frame it ends.
    ends: Option<u64>,
}

/// Averages over some 24 frames.
#[derive(Clone, Copy, Default, Debug)]
struct Means {
    /// What the card works on a frame, and stands in it.
    work: f64,
    stood: f64,
    /// From a tick's beginning to the card's end of its frame, and to its first lists' sending.
    took: f64,
    ready: f64,
    /// By how much a frame's lists were there before the card wanted them, at the least (below
    /// nought: it stood), and how far a frame is from that.
    usual: f64,
    spread: f64,
}

/// What the line says of the frames of one kind: their number, and summed what the card worked and
/// stood, what the tick waited, how long it was to the card's end, and the lead.
type Sums = [f64; 6];

struct Pace {
    /// Whether ours may take the driver's place at all.
    may: bool,
    batches: VecDeque<Batch>,
    /// When the card was through with the last batch.
    done: Option<f64>,
    /// Of the frame the card is at: its first lists' sending, the least it was early by, what the
    /// card worked and stood.
    first: Option<f64>,
    early: f64,
    worked: f64,
    stood: f64,
    /// The frames on their way: number, the tick's beginning, what the tick waited.
    frames: VecDeque<(u64, f64, f64)>,
    /// The last frame the card is through with, and when, as reckoned ([`PUT_RIGHT`]).
    last: Option<(u64, f64)>,
    seen: u32,
    means: Means,
    /// Ours or the driver's, since how many frames; how many are to pass before ours is tried, and
    /// how often it was given back soon.
    own: bool,
    since: u32,
    shut: u32,
    fails: u32,
    /// How it was with the driver's sleep when ours took over.
    base: Means,
    /// How long before the card's end of one frame the next one's tick begins, and how long after
    /// the title could begin it at the least.
    lead: f64,
    hold: f64,
    /// For the line: the driver's frames and ours; how often ours took over and was given back, and
    /// why the last time.
    sums: [Sums; 2],
    taken: u32,
    given_back: u32,
    why: Option<(f64, f64)>,
}

/// A tick should wait `left` for the card and `even` for the ticks to be `each` apart: moved from
/// there by a part. What is a frame off is no matter of pace.
fn evened(left: f64, even: f64, each: f64) -> f64 {
    if (left - even).abs() >= each { left } else { (even + (left - even) * PULL).max(0.0) }
}

impl Pace {
    const fn new(may: bool) -> Pace {
        const NONE: Means = Means { work: 0.0, stood: 0.0, took: 0.0, ready: 0.0, usual: 0.0, spread: 0.0 };
        Pace {
            may,
            batches: VecDeque::new(),
            done: None,
            first: None,
            early: f64::MAX,
            worked: 0.0,
            stood: 0.0,
            frames: VecDeque::new(),
            last: None,
            seen: 0,
            means: NONE,
            own: false,
            since: 0,
            shut: LOOK,
            fails: 0,
            base: NONE,
            lead: 0.0,
            hold: 0.0,
            sums: [[0.0; 6]; 2],
            taken: 0,
            given_back: 0,
            why: None,
        }
    }

    fn sent(&mut self, n: u64, now: f64, ends: Option<u64>) {
        // (Bounded should the clock's thread not run.)
        if self.batches.len() < 4096 {
            self.batches.push_back(Batch { n, sent: now, ends });
        }
    }

    /// The card is through with signal `n`.
    fn done(&mut self, n: u64, now: f64) {
        while self.batches.front().is_some_and(|b| b.n <= n) {
            let Some(b) = self.batches.pop_front() else { return };
            let before = self.done.unwrap_or(b.sent);
            // (The present's signal is no work the title could have sent sooner.)
            if b.ends.is_none() {
                self.first.get_or_insert(b.sent);
                self.early = self.early.min(before - b.sent);
            }
            self.stood += (b.sent - before).max(0.0);
            self.worked += (now - before.max(b.sent)).max(0.0);
            self.done = Some(now);
            if let Some(frame) = b.ends {
                self.frame(frame, now);
            }
        }
    }

    /// The card is through with `frame`.
    fn frame(&mut self, frame: u64, now: f64) {
        let (worked, stood) = (std::mem::take(&mut self.worked), std::mem::take(&mut self.stood));
        let early = std::mem::replace(&mut self.early, f64::MAX);
        let first = self.first.take();
        // (Those of frames that never came.)
        while self.frames.front().is_some_and(|f| f.0 < frame) {
            self.frames.pop_front();
        }
        let ticked = if self.frames.front().is_some_and(|f| f.0 == frame) { self.frames.pop_front() } else { None };
        // A picture no tick made (the loading screen), or a pause: nothing to learn from.
        let (Some((_, began, waited)), Some(first)) = (ticked, first) else {
            self.last = Some((frame, now));
            return;
        };
        if worked + stood > LONG {
            self.last = Some((frame, now));
            return;
        }
        let took = now - began;
        let sums = &mut self.sums[usize::from(self.own)];
        for (sum, v) in sums.iter_mut().zip([1.0, worked, stood, waited, took, self.lead]) {
            *sum += v;
        }

        self.seen = self.seen.saturating_add(1);
        let m = &mut self.means;
        // (Whole at the first, then by a part.)
        let part = |frames: f64| (1.0 / f64::from(self.seen)).max(1.0 / frames);
        let new = self.seen == 1;
        let within = |v: f64, mean: f64, more: f64| if new { v } else { v.min(mean + more) };
        m.work += (within(worked, m.work, 2.0 * m.work) - m.work) * part(8.0);
        m.stood += (within(stood, m.stood, CUT) - m.stood) * part(40.0);
        m.took += (within(took, m.took, SPIKE) - m.took) * part(24.0);
        m.ready += (within(first - began, m.ready, SPIKE) - m.ready) * part(24.0);
        let e = if new { early } else { early.clamp(m.usual - SPIKE, m.usual + SPIKE) };
        m.spread += ((e - m.usual).abs().min(CUT) - m.spread) * 0.05;
        m.usual += (e - m.usual) * if new { 1.0 } else { 0.1 };
        let m = *m;

        self.last = Some((
            frame,
            match self.last {
                Some((_, before)) if now - before - m.work < PAUSE * m.work => {
                    before + m.work + (now - before - m.work) * PUT_RIGHT
                }
                _ => now,
            },
        ));

        self.since = self.since.saturating_add(1);
        self.shut = self.shut.saturating_sub(1);
        if !self.own {
            if self.may && self.shut == 0 && self.since >= LOOK && m.stood >= GATE {
                (self.own, self.since) = (true, 0);
                (self.base, self.lead, self.hold) = (m, m.ready, 0.0);
                self.taken += 1;
            }
            return;
        }
        let room = self.base.took + FEW - m.took;
        let late = (EARLY + m.spread - early).clamp(-AT_ONCE, AT_ONCE);
        self.lead = (self.lead + (STEP * late).min(GIVES * room)).clamp(0.0, FARTHEST);
        self.hold = (self.hold - HOLDS * room).clamp(0.0, MOST / 2.0);
        if self.since >= SETTLE && m.stood > (KEEP * self.base.stood).max(LITTLE) {
            self.fails = if self.since >= LASTED { 0 } else { (self.fails + 1).min(3) };
            self.shut = SHUT << self.fails;
            self.why = Some((m.stood, self.base.stood));
            self.give_back();
        }
    }

    fn give_back(&mut self) {
        (self.own, self.since) = (false, 0);
        self.given_back += 1;
    }

    /// How long the tick of `frame`, which the title could have begun at `could`, is still to wait.
    fn left(&self, frame: u64, could: f64, now: f64) -> f64 {
        let each = self.means.work;
        let mut left = 0.0;
        if let Some((last, at)) = self.last {
            let before = frame.saturating_sub(last + 1).min(4) as f64;
            if before > 0.0 {
                left = (at + before * each - self.lead - now).max(0.0);
            }
        }
        if let Some(&(_, began, _)) = self.frames.back() {
            left = evened(left, each - (now - began), each);
        }
        left.max(could + self.hold - now)
    }

    fn begins(&mut self, frame: u64, now: f64, waited: f64) {
        self.frames.push_back((frame, now, waited));
        while self.frames.len() > 16 {
            self.frames.pop_front();
        }
    }

    /// The line, and what was counted since the last taken.
    fn take(&mut self) -> Option<String> {
        let [driver, own] = std::mem::take(&mut self.sums);
        let (taken, back) = (std::mem::take(&mut self.taken), std::mem::take(&mut self.given_back));
        if driver[0] + own[0] == 0.0 {
            return None;
        }
        let of = |s: &Sums| {
            let [_, worked, stood, waited, took, lead] = s.map(|v| v / s[0].max(1.0));
            let frames = s[0];
            if frames == 0.0 {
                return "no frame".to_owned();
            }
            format!(
                "{frames:.0} frames, the card worked {worked:.2} ms and stood {stood:.2} in each, the tick waited {waited:.1} and \
                 it was {took:.1} from there to the card's end{}",
                if lead > 0.0 { format!(", lead {lead:.1}") } else { String::new() }
            )
        };
        let why = self.why.map_or_else(String::new, |(stood, was)| {
            format!("; last given back because the card still stood {stood:.1} ms of {was:.1}")
        });
        Some(format!(
            "our own pace (LARP_OWN_PACE): with the driver's sleep {}; with ours {}; ours took over {taken} times and was given \
             back {back} times{why}",
            of(&driver),
            of(&own)
        ))
    }
}

static PACE: Mutex<Option<Pace>> = Mutex::new(None);

/// What is known, made at the first ask.
fn with<R>(f: impl FnOnce(&mut Pace) -> R) -> R {
    let mut pace: MutexGuard<'_, Option<Pace>> = PACE.lock().unwrap_or_else(PoisonError::into_inner);
    f(pace.get_or_insert_with(|| Pace::new(asked_for() == Asked::On)))
}

/// Milliseconds since the first ask.
fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// Lists went to the graphics queue, the clock's signal `n` behind them.
pub(crate) fn sent(n: u64) {
    if asked() {
        with(|p| p.sent(n, now(), None));
    }
}

/// The present of `frame` was made (0: Reflex is off, no frame is numbered), the clock's signal `n`
/// behind it.
pub(crate) fn whole(n: u64, frame: u64) {
    with(|p| p.sent(n, now(), (frame != 0).then_some(frame)));
}

/// The card is through with the clock's signal `n` of the graphics queue.
pub(crate) fn done(n: u64) {
    with(|p| p.done(n, now()));
}

/// Before the tick of `frame`: waits until it may begin, if that is ours to say. False: the
/// driver's sleep is to be called.
pub(crate) fn waits(frame: u64) -> bool {
    if asked_for() != Asked::On {
        return false;
    }
    // Frame generation that does not see Reflex makes no frames: worth far more than the hole.
    if crate::slfg::reflex_not_seen() {
        with(|p| {
            if p.own {
                p.may = false;
                p.give_back();
                tracing::warn!(
                    "our own pace (LARP_OWN_PACE): Streamline's frame generation does not see Reflex without the driver's \
                     sleep, which is called again from now on"
                );
            }
        });
    }
    let could = now();
    loop {
        let at = now();
        let Some(left) = with(|p| p.own.then(|| p.left(frame, could, at))) else {
            // (Given back meanwhile: this tick has waited, the next one is the driver's.)
            return at - could > NEAR;
        };
        if left < NEAR || at - could > MOST {
            return true;
        }
        std::thread::sleep(Duration::from_secs_f64(left.min(PIECE) / 1000.0));
    }
}

/// The tick of `frame` begins now, after a wait of `waited_us` microseconds, ours or the driver's.
pub(crate) fn begins(frame: u64, waited_us: u64) {
    if asked() {
        with(|p| p.begins(frame, now(), waited_us as f64 / 1000.0));
    }
}

/// Beside Reflex's line.
pub(crate) fn line() {
    if asked()
        && let Some(line) = with(Pace::take)
    {
        tracing::info!("  {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_words_ask_for_it() {
        for (v, want) in [(None, Asked::Off), (Some(""), Asked::Off), (Some("0"), Asked::Off), (Some(" 1 "), Asked::On), (Some("on"), Asked::On), (Some("Watch"), Asked::Watch)] {
            assert_eq!(parse(v), want, "{v:?}");
        }
    }

    #[test]
    fn a_tick_is_moved_to_its_time_by_a_part_and_a_frame_off_by_all() {
        assert_eq!(evened(10.0, 10.0, 25.0), 10.0);
        assert_eq!(evened(6.0, 10.0, 25.0), 9.0);
        assert_eq!(evened(14.0, 10.0, 25.0), 11.0);
        assert_eq!(evened(0.0, -8.0, 25.0), 0.0);
        assert_eq!(evened(40.0, 10.0, 25.0), 40.0);
    }

    /// What a frame of the title needs (milliseconds): the update, from there to its first, main and
    /// last lists on the render thread, the card for the first and for the rest, and for the
    /// generated picture. (Fitted to the kitchen and the street of 24 December: `sim3.py`.)
    #[derive(Clone, Copy)]
    struct Place {
        update: f64,
        lists: [f64; 3],
        card: [f64; 2],
        made: f64,
    }

    const KITCHEN: Place = Place { update: 10.7, lists: [7.3, 17.2, 20.0], card: [4.0, 15.9], made: 2.5 };
    /// The main lists are there before the card is done with the first.
    const STREET: Place = Place { update: 10.7, lists: [7.3, 9.3, 17.0], card: [6.0, 14.9], made: 2.5 };
    /// The render thread is slower than the card.
    const SLOW_TITLE: Place = Place { update: 10.7, lists: [7.3, 22.0, 28.0], card: [4.0, 15.9], made: 2.5 };

    /// Numbers around 1 that vary by `by`, always the same ones.
    struct Noise(u64);

    impl Noise {
        fn around_one(&mut self, by: f64) -> f64 {
            let mut one = || {
                self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (self.0 >> 40) as f64 / (1u64 << 24) as f64
            };
            1.0 + ((0..12).map(|_| one()).sum::<f64>() - 6.0) * by
        }
    }

    /// `frames` frames at `place` (from frame `then.0` on at `then.1`), three in flight at the most.
    /// The driver's sleep is one that lets the first lists meet the free card. Of the frames from
    /// `from` on: the time between two, the tick to the card's end, and the part of them that was
    /// ours.
    fn run(may: bool, place: Place, then: Option<(usize, Place)>, frames: usize, from: usize) -> [f64; 3] {
        let mut p = Pace::new(may);
        let mut noise = Noise(7);
        let mut at = place;
        let (mut driver, mut could, mut render, mut card, mut n) = (10.0f64, 0.0f64, 0.0f64, 0.0f64, 0u64);
        let mut ends: Vec<f64> = Vec::new();
        // What the card will be through with, and when.
        let mut coming: VecDeque<(u64, f64)> = VecDeque::new();
        let (mut span, mut took, mut own) = (0.0, 0.0, 0.0);
        for i in 0..frames {
            if let Some((when, next)) = then
                && i == when
            {
                at = next;
            }
            let frame = i as u64 + 1;
            if i >= 3 {
                could = could.max(ends[i - 3]);
            }
            let mut tick = could;
            let tell = |p: &mut Pace, coming: &mut VecDeque<(u64, f64)>, now: f64| {
                while coming.front().is_some_and(|c| c.1 <= now) {
                    let (n, t) = coming.pop_front().unwrap();
                    p.done(n, t);
                }
            };
            tell(&mut p, &mut coming, tick);
            let ours = p.own;
            if ours {
                loop {
                    let left = p.left(frame, could, tick);
                    if left < NEAR || tick - could > MOST {
                        break;
                    }
                    tick += left.min(PIECE);
                    tell(&mut p, &mut coming, tick);
                }
            } else {
                tick += driver;
            }
            p.begins(frame, tick, tick - could);
            let built = (tick + at.update * noise.around_one(0.05)).max(render);
            let k = noise.around_one(0.05);
            let sent = at.lists.map(|l| built + l * k);
            (render, could) = (sent[2], built);
            let work = [at.card[0] * noise.around_one(0.05), at.card[1] * noise.around_one(0.05), 0.2];
            driver = (driver + 0.08 * (card - sent[0] - 0.3)).clamp(0.0, 40.0);
            for (s, w) in sent.into_iter().zip(work) {
                n += 1;
                p.sent(n, s, None);
                card = card.max(s) + w;
                coming.push_back((n, card));
            }
            n += 1;
            p.sent(n, sent[2] + 0.1, Some(frame));
            card += at.made;
            coming.push_back((n, card));
            ends.push(card - at.made);
            if i >= from {
                span += (ends[i] - ends[i - 1]) / (frames - from) as f64;
                took += (card - tick) / (frames - from) as f64;
                own += f64::from(ours) / (frames - from) as f64;
            }
        }
        [span, took, own]
    }

    #[test]
    fn a_hole_the_drivers_sleep_leaves_is_closed_for_little_delay() {
        let [each, took, own] = run(false, KITCHEN, None, 1200, 600);
        assert!((27.0..29.5).contains(&each) && own == 0.0, "the driver's: {each} {took}");
        let [ours, later, own] = run(true, KITCHEN, None, 1200, 600);
        assert!(own > 0.95, "ours stays: {own}");
        assert!(ours < each - 4.0, "{ours} for {each}");
        assert!(later < took + FEW + 0.5, "{later} for {took}");
    }

    #[test]
    fn the_drivers_sleep_stays_where_it_leaves_no_hole() {
        assert_eq!(run(true, STREET, None, 1200, 100), run(false, STREET, None, 1200, 100));
    }

    #[test]
    fn a_slow_title_is_no_worse_off() {
        let [each, took, _] = run(false, SLOW_TITLE, None, 3000, 600);
        let [ours, later, _] = run(true, SLOW_TITLE, None, 3000, 600);
        assert!(ours < each + 0.3, "{ours} for {each}");
        assert!(later < took + FEW + 1.5, "{later} for {took}");
    }

    #[test]
    fn out_of_the_kitchen_into_the_street_no_delay_stays_behind() {
        let [each, took, _] = run(false, STREET, None, 2000, 1400);
        let [ours, later, _] = run(true, KITCHEN, Some((800, STREET)), 2000, 1400);
        assert!(ours < each + 0.3 && later < took + 2.0, "{ours} for {each}, {later} for {took}");
    }

    /// One frame of 80 ms among even ones: the lead moves by less than a millisecond.
    #[test]
    fn one_long_frame_moves_the_lead_by_little() {
        let mut p = Pace::new(true);
        let (mut n, mut at) = (0, 0.0);
        let mut frame = |p: &mut Pace, i: u64, long: f64| {
            // The lists are there 1 ms before the card wants them; it works 20 ms.
            p.begins(i, at - 19.0, 5.0);
            n += 1;
            p.sent(n, at - 1.0 + long, None);
            at += 20.0 + long;
            p.done(n, at);
            n += 1;
            p.sent(n, at, Some(i));
            p.done(n, at);
        };
        (1..=200).for_each(|i| frame(&mut p, i, 0.0));
        p.own = true;
        (p.base, p.lead, p.since) = (p.means, 20.0, 0);
        let before = p.lead;
        frame(&mut p, 201, 60.0);
        frame(&mut p, 202, 0.0);
        assert!((p.lead - before).abs() < 1.0, "{} from {before}", p.lead);
    }

    #[test]
    fn a_picture_no_tick_made_and_a_pause_teach_nothing() {
        let mut p = Pace::new(true);
        p.sent(1, 0.0, None);
        p.sent(2, 1.0, Some(5));
        p.done(2, 10.0);
        assert_eq!((p.seen, p.last), (0, Some((5, 10.0))));
        p.begins(6, 11.0, 0.0);
        p.sent(3, 12.0, None);
        p.sent(4, 13.0, Some(6));
        p.done(4, 400.0);
        assert_eq!((p.seen, p.last), (0, Some((6, 400.0))));
        assert!(p.take().is_none());
    }

    #[test]
    fn the_line_tells_the_two_sleeps_apart() {
        let mut p = Pace::new(true);
        p.sums = [[10.0, 200.0, 50.0, 140.0, 440.0, 0.0], [20.0, 400.0, 10.0, 180.0, 900.0, 380.0]];
        (p.taken, p.given_back, p.why) = (1, 1, Some((3.0, 4.0)));
        let line = p.take().unwrap();
        assert!(line.contains("the driver's sleep 10 frames, the card worked 20.00 ms and stood 5.00 in each, the tick waited 14.0 and it was 44.0"), "{line}");
        assert!(line.contains("with ours 20 frames, the card worked 20.00 ms and stood 0.50 in each, the tick waited 9.0 and it was 45.0 from there to the card's end, lead 19.0"), "{line}");
        assert!(line.contains("still stood 3.0 ms of 4.0"), "{line}");
        assert!(p.take().is_none(), "taken");
    }
}
