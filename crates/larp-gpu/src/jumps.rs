//! Whether the view jumped in a frame that ran long: a camera cut or a change
//! of character, as against driving. One line of the log for each frame over
//! [`LONG_US`] (the first [`NOTED`] of a run), written at the present after it.
//!
//! Why. In a session of four hours (12-23) the long frames came in bursts, eight
//! in 45 s, and 15 of 34 drew far more or less than the seconds around them,
//! which looks like cuts; the log had draws per five seconds and no place, so it
//! could not be told.
//!
//! How to read it: at 60 m/s a view moves 6 m in a frame of 100 ms, so tens of
//! metres in one frame are a jump. The title draws a frame behind its world, so
//! the frames beside the long one are said too.
//!
//! What it costs: at a present, six numbers kept and compared with the last ones;
//! a text only at a long frame. The view is Streamline's constants' (`crate::slfg`),
//! so it is known with frame generation on only.

use std::sync::Mutex;

/// A frame this long has its line (microseconds).
const LONG_US: u32 = 60_000;
/// The most lines a run (some 400 bytes each).
const NOTED: u32 = 500;
/// Once they are used up a frame this long still has its line, up to [`NOTED_LONG`] lines in all: an
/// evening of two hours had used up the first [`NOTED`] on frames of 60 to 70 ms after 98 minutes, and
/// its later long frames had none.
const LONGER_US: u32 = 100_000;
const NOTED_LONG: u32 = 2_000;

/// Where the view stands (metres) and the way it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    at: [f32; 3],
    way: [f32; 3],
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// The view of the frame about to be presented.
pub(crate) fn view(at: [f32; 3], way: [f32; 3]) {
    *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some(View { at, way });
}

/// How far the view moved (metres) and turned (degrees) from one frame to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    metres: f32,
    degrees: f32,
}

impl Step {
    fn between(a: View, b: View) -> Step {
        let of = |f: &dyn Fn(usize) -> f32| (0..3).map(f).sum::<f32>();
        let metres = of(&|i| (b.at[i] - a.at[i]).powi(2)).sqrt();
        let lengths = (of(&|i| a.way[i] * a.way[i]) * of(&|i| b.way[i] * b.way[i])).sqrt();
        let cosine = if lengths > 0.0 { of(&|i| a.way[i] * b.way[i]) / lengths } else { 1.0 };
        Step { metres, degrees: cosine.clamp(-1.0, 1.0).acos().to_degrees() }
    }

    fn text(step: Option<Step>) -> String {
        step.map_or_else(|| "an unknown way".into(), |s| format!("{:.1} m and {:.0} degrees", s.metres, s.degrees))
    }
}

/// One presented frame: how its view stepped from the one before, and its draws.
#[derive(Clone, Copy, Default)]
struct Frame {
    step: Option<Step>,
    draws: u64,
}

/// The frame before, and a long one whose line waits for the frame after.
#[derive(Default)]
pub(crate) struct Jumps {
    view: Option<View>,
    last: Frame,
    waits: Option<(u32, Frame, Frame, String)>,
    noted: u32,
}

impl Jumps {
    /// A frame of `us` with `draws` was presented; `what` tells what the counters had of it
    /// (asked at a long one only).
    pub(crate) fn presented(&mut self, us: u32, draws: u64, what: impl FnOnce() -> String) {
        let view = VIEW.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(line) = self.frame(view, us, draws, what) {
            tracing::info!("{line}");
        }
    }

    fn frame(&mut self, view: Option<View>, us: u32, draws: u64, what: impl FnOnce() -> String) -> Option<String> {
        let step = self.view.zip(view).map(|(a, b)| Step::between(a, b));
        self.view = view;
        let now = Frame { step, draws };
        let line = self.waits.take().map(|(us, before, long, what)| {
            format!(
                "a frame of {:.1} ms: the view moved {} in it ({} in the frame before, {} in the one after); draws {} \
                 before, {} in it, {} after; {what}",
                f64::from(us) / 1e3,
                Step::text(long.step),
                Step::text(before.step),
                Step::text(now.step),
                before.draws,
                long.draws,
                now.draws,
            )
        });
        if us > LONG_US && (self.noted < NOTED || us >= LONGER_US && self.noted < NOTED_LONG) {
            self.noted += 1;
            self.waits = Some((us, self.last, now, what()));
        }
        self.last = now;
        line
    }
}

#[cfg(test)]
mod tests {
    use super::{Jumps, NOTED, NOTED_LONG, View};

    const NORTH: [f32; 3] = [0.0, 1.0, 0.0];

    fn at(x: f32, way: [f32; 3]) -> Option<View> {
        Some(View { at: [x, 0.0, 0.0], way })
    }

    #[test]
    fn a_cut_in_a_long_frame_is_told_from_driving() {
        let mut j = Jumps::default();
        let none = || unreachable!("asked at a long frame only");
        assert_eq!(j.frame(at(0.0, NORTH), 20_000, 5_000, none), None);
        assert_eq!(j.frame(at(1.0, NORTH), 20_000, 5_001, none), None);
        // A cut: 800 m away, looking the other way; its line comes with the frame after.
        assert_eq!(j.frame(at(801.0, [0.0, -1.0, 0.0]), 102_500, 1_710, || "the pass 11.2 ms".into()), None);
        let line = j.frame(at(803.0, [0.0, -1.0, 0.0]), 20_000, 4_900, none).unwrap();
        assert!(line.starts_with("a frame of 102.5 ms: the view moved 800.0 m and 180 degrees in it"), "{line}");
        assert!(line.contains("(1.0 m and 0 degrees in the frame before, 2.0 m and 0 degrees in the one after)"), "{line}");
        assert!(line.ends_with("draws 5001 before, 1710 in it, 4900 after; the pass 11.2 ms"), "{line}");
        // Said once.
        assert_eq!(j.frame(at(804.0, NORTH), 20_000, 4_900, none), None);
    }

    #[test]
    fn a_view_that_is_not_known_is_no_jump() {
        let mut j = Jumps::default();
        assert_eq!(j.frame(None, 20_000, 1, String::new), None);
        assert_eq!(j.frame(at(500.0, NORTH), 70_000, 2, String::new), None);
        let line = j.frame(None, 20_000, 3, String::new).unwrap();
        assert!(line.contains("the view moved an unknown way in it"), "{line}");
    }

    #[test]
    fn two_long_frames_running_have_a_line_each_and_a_run_has_a_most() {
        let mut j = Jumps::default();
        assert_eq!(j.frame(None, 70_000, 1, String::new), None);
        let lines = (0..NOTED + 20).filter(|_| j.frame(None, 80_000, 2, String::new).is_some()).count();
        assert_eq!(lines as u32, NOTED);
    }

    #[test]
    fn a_frame_of_a_tenth_of_a_second_has_its_line_after_that_too() {
        let mut j = Jumps::default();
        for _ in 0..NOTED + 20 {
            j.frame(None, 80_000, 2, String::new);
        }
        assert!(j.frame(None, 80_000, 2, String::new).is_none());
        assert!(j.frame(None, 150_000, 2, String::new).is_none(), "said at the frame after it");
        assert!(j.frame(None, 20_000, 2, String::new).is_some_and(|line| line.starts_with("a frame of 150.0 ms")));
        let more = (0..NOTED_LONG + 20).filter(|_| j.frame(None, 150_000, 2, String::new).is_some()).count() as u32;
        assert!(NOTED + more <= NOTED_LONG + 1, "{more}");
    }
}
