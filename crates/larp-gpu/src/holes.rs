//! Where the card's graphics queue ran dry inside the title's frames, for the
//! log's line every five seconds ([`line`]): how many sends of a frame found it
//! empty, and of each frame the longest hole, how long it was and behind which
//! send of the frame it stood.
//!
//! Why. In a kitchen the card stood empty 5.9 ms of a 25.2 ms frame
//! (measured in one run), one hole a frame between the title's first batch and its
//! main one, while the driver's Reflex slept before the tick; the card clock's
//! line ("nothing of ours queued") adds up a frame's holes and does not tell
//! one hole in a set place from many small ones.
//!
//! From the card clock (`crate::host`, `CardClock`), which knows at every send
//! whether the queue had run everything sent before it, and since when: no wait,
//! no fence and no time stamp of its own. A hole is short by what the clock's
//! thread takes to wake (some 0.05 ms). What frame generation holds the queue
//! for counts as work here, as in the clock: [`reflex`] is the driver's own
//! count of that.
//!
//! What it costs: at a send, under the clock's lock, an addition and, where the
//! queue was dry, a comparison; at a present, one value into a list. The line is
//! made on a thread of its own ([`teller`]): the thread that presents, which the
//! frame waits for, only hands the counts over. There a sort of some 200 values
//! and one call into Streamline, whose time the line says.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, OnceLock};

/// Holes shorter than this are the step from one send to the next.
const LEAST_US: u32 = 100;
/// Frames kept between two lines at most (20 s at 200 a second).
const MOST: usize = 4096;

/// A hole: its length in microseconds, and how many sends of its frame had been
/// made before it.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Hole {
    us: u32,
    behind: u32,
}

#[derive(Default)]
struct Holes {
    /// The frame under way: its sends, and its longest hole.
    sends: u32,
    longest: Hole,
    /// Since the last line: the frames' longest holes, the frames, their sends,
    /// the sends that found the queue dry.
    frames: Vec<Hole>,
    count: u32,
    all_sends: u64,
    dry: u64,
}

static HOLES: Mutex<Holes> = Mutex::new(Holes {
    sends: 0,
    longest: Hole { us: 0, behind: 0 },
    frames: Vec::new(),
    count: 0,
    all_sends: 0,
    dry: 0,
});

impl Holes {
    fn sent(&mut self, empty_us: Option<u32>) {
        if let Some(us) = empty_us.filter(|&us| us >= LEAST_US) {
            self.dry += 1;
            if us > self.longest.us {
                self.longest = Hole { us, behind: self.sends };
            }
        }
        self.sends += 1;
        self.all_sends += 1;
    }

    fn presented(&mut self) {
        if self.frames.len() < MOST {
            self.frames.push(self.longest);
        }
        self.count += 1;
        (self.sends, self.longest) = (0, Hole::default());
    }

    /// What was counted since the last line; the frame under way stays.
    fn hand_over(&mut self) -> Holes {
        let going = Holes { sends: self.sends, longest: self.longest, ..Default::default() };
        std::mem::replace(self, going)
    }

    /// The line, and everything counted since the last taken.
    fn take(&mut self) -> Option<String> {
        let mut frames = std::mem::take(&mut self.frames);
        let (count, sends, dry) = (self.count, self.all_sends, self.dry);
        (self.count, self.all_sends, self.dry) = (0, 0, 0);
        if frames.is_empty() || sends == 0 {
            return None;
        }
        frames.sort_unstable_by_key(|h| h.us);
        let ms = |h: &Hole| f64::from(h.us) / 1000.0;
        let at = |part: f64| ms(&frames[((frames.len() - 1) as f64 * part) as usize]);
        let of_a_millisecond = frames.iter().filter(|h| h.us >= 1000).count();
        // The place most frames' longest hole stands in, of those with one of a millisecond.
        let mut places: Vec<(u32, u32)> = Vec::new();
        for h in frames.iter().filter(|h| h.us >= 1000) {
            match places.iter_mut().find(|p| p.0 == h.behind) {
                Some(p) => p.1 += 1,
                None => places.push((h.behind, 1)),
            }
        }
        let place = places.iter().max_by_key(|p| (p.1, std::cmp::Reverse(p.0))).map_or_else(String::new, |&(behind, n)| {
            format!(", most often behind send {behind} of the frame ({n} of {of_a_millisecond})")
        });
        let n = f64::from(count.max(1));
        Some(format!(
            "the graphics queue run dry inside a frame, over {count} frames: {:.1} of {:.1} sends a frame found it empty for \
             0.1 ms or more; the frame's longest hole: median {:.2} ms, 90th percentile {:.2}, the longest {:.2}; of 1 ms or \
             more in {of_a_millisecond} of {} frames{place}",
            dry as f64 / n,
            sends as f64 / n,
            at(0.5),
            at(0.9),
            at(1.0),
            frames.len(),
        ))
    }
}

/// Lists went to the graphics queue, which had been empty for `empty` (`None`: it had
/// work, or it is not known). By the card clock, under its lock.
pub(crate) fn sent(empty: Option<std::time::Duration>) {
    let us = empty.map(|e| e.as_micros().min(u128::from(u32::MAX)) as u32);
    HOLES.lock().unwrap_or_else(|e| e.into_inner()).sent(us);
}

/// The title's frame has been presented: the next send is of the frame after.
pub(crate) fn presented() {
    // (Only the presenting thread counts it down and opens it.)
    if ASK_IN.load(Relaxed) != 0 && ASK_IN.fetch_sub(1, Relaxed) == 1 {
        tell(Told::LongWait(LONG_WAIT_US.swap(0, Relaxed)));
    }
    HOLES.lock().unwrap_or_else(|e| e.into_inner()).presented();
}

/// With the frame line, on the thread that presents: what was counted since the last goes to
/// the thread that says it, with where the camera stands.
pub(crate) fn line() {
    let counted = HOLES.lock().unwrap_or_else(|e| e.into_inner()).hand_over();
    if counted.count == 0 {
        return;
    }
    tell(Told::Line(counted, crate::slfg::camera_near()));
}

/// A frame that waited this long for the card is asked about in the driver's report.
const LONG_WAIT: u64 = 25_000;
/// So many presents later: the frame is in the report by then (it lags a few frames) and still
/// in it (it holds the last 64).
const ASK_AFTER: u32 = 16;
/// The presents until the report is asked (0: no question open), and the longest wait since the
/// question was opened.
static ASK_IN: AtomicU32 = AtomicU32::new(0);
static LONG_WAIT_US: AtomicU64 = AtomicU64::new(0);

/// A frame waited `us` for the card (the presenting thread, each frame).
pub(crate) fn waited(us: u64) {
    if us < LONG_WAIT {
        return;
    }
    LONG_WAIT_US.fetch_max(us, Relaxed);
    let _ = ASK_IN.compare_exchange(0, ASK_AFTER, Relaxed, Relaxed);
}

/// What the lines' thread is told: the counts of a line, and the camera's place where it is
/// known; or that a frame waited so many microseconds for the card.
enum Told {
    Line(Holes, Option<[i32; 3]>),
    LongWait(u64),
}

fn tell(told: Told) {
    if let Some(to) = teller() {
        let _ = to.lock().unwrap_or_else(|e| e.into_inner()).send(told);
    }
}

/// What the card did in a frame that waited `us` for it, as the driver's Reflex has it.
fn say_long_wait(us: u64) {
    if let Some(frames) = crate::slfg::reflex_long_frames() {
        tracing::info!("the card in a long wait ({:.1} ms, some 16 frames before this line): {frames}", us as f64 / 1e3);
    }
}

/// The thread that makes and writes the lines, made at the first.
fn teller() -> Option<&'static Mutex<Sender<Told>>> {
    static TO: OnceLock<Option<Mutex<Sender<Told>>>> = OnceLock::new();
    TO.get_or_init(|| {
        let (to, from) = std::sync::mpsc::channel::<Told>();
        std::thread::Builder::new()
            .name("larp holes line".into())
            .spawn(move || {
                for told in from {
                    match told {
                        Told::Line(counted, camera) => say(counted, camera),
                        Told::LongWait(us) => say_long_wait(us),
                    }
                }
            })
            .ok()
            .map(|_| Mutex::new(to))
    })
    .as_ref()
}

/// The line, with the driver's own count of the card's work beside it, and what asking for
/// that took.
fn say(mut counted: Holes, camera: Option<[i32; 3]>) {
    let Some(text) = counted.take() else { return };
    let asked = std::time::Instant::now();
    let card = crate::slfg::reflex_card();
    let took = asked.elapsed().as_secs_f64() * 1000.0;
    let reflex = card.map_or_else(String::new, |(active, frame, frames)| {
        format!(
            "; Reflex's report of the last {frames} frames: the card active {active:.2} of {frame:.2} ms a frame (medians; \
             asked in {took:.3} ms on this line's own thread)"
        )
    });
    let camera = camera.map_or_else(String::new, |[x, y, z]| {
        format!("; the camera near {x}, {y}, {z} (to 50 m, height to 5)")
    });
    tracing::info!("  {text}{reflex}{camera}");
}

#[cfg(test)]
mod tests {
    use super::{Hole, Holes, MOST};

    fn frame(h: &mut Holes, sends: &[Option<u32>]) {
        for &s in sends {
            h.sent(s);
        }
        h.presented();
    }

    #[test]
    fn a_frames_longest_hole_and_its_place() {
        let mut h = Holes::default();
        frame(&mut h, &[Some(300), None, Some(5_800), Some(40), None]);
        assert_eq!(h.frames, [Hole { us: 5_800, behind: 2 }]);
        // (0.04 ms is the step from one send to the next, no hole.)
        assert_eq!((h.dry, h.all_sends, h.count), (2, 5, 1));
        // The next frame begins with nothing of this one.
        frame(&mut h, &[None, None]);
        assert_eq!(h.frames[1], Hole::default());
    }

    #[test]
    fn the_line_names_the_place_of_most_holes_and_starts_anew() {
        let mut h = Holes::default();
        for _ in 0..3 {
            frame(&mut h, &[None, None, Some(5_000)]);
        }
        frame(&mut h, &[Some(9_000), None]);
        frame(&mut h, &[None]);
        let line = h.take().unwrap();
        assert!(line.contains("over 5 frames"), "{line}");
        assert!(line.contains("0.8 of 2.4 sends a frame"), "{line}");
        assert!(line.contains("median 5.00 ms, 90th percentile 5.00, the longest 9.00"), "{line}");
        assert!(line.contains("of 1 ms or more in 4 of 5 frames, most often behind send 2 of the frame (3 of 4)"), "{line}");
        assert!(h.take().is_none(), "taken");
    }

    #[test]
    fn frames_without_a_hole_say_so() {
        let mut h = Holes::default();
        frame(&mut h, &[None, Some(99)]);
        let line = h.take().unwrap();
        assert!(line.ends_with("of 1 ms or more in 0 of 1 frames"), "{line}");
    }

    #[test]
    fn the_frame_under_way_stays_when_the_counts_are_handed_over() {
        let mut h = Holes::default();
        frame(&mut h, &[None, Some(2_000)]);
        h.sent(Some(4_000));
        let mut counted = h.hand_over();
        assert_eq!((counted.count, counted.frames.len()), (1, 1));
        assert!(counted.take().unwrap().contains("the longest 2.00"));
        h.sent(None);
        h.presented();
        assert_eq!(h.frames, [Hole { us: 4_000, behind: 0 }]);
        assert_eq!((h.count, h.all_sends), (1, 1));
    }

    #[test]
    fn what_is_kept_between_two_lines_is_bounded() {
        let mut h = Holes::default();
        for _ in 0..MOST + 10 {
            frame(&mut h, &[Some(200)]);
        }
        assert_eq!((h.frames.len(), h.count as usize), (MOST, MOST + 10));
    }
}
