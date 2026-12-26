//! How often a list may pick a buffer view the title wrote after its frame's
//! pass over them, for the log's line every five seconds ([`line`]).
//!
//! Why. A buffer slot the title writes is null on the host until a draw
//! through a table or the pass over the heap's buffer views makes it
//! (`HostHeap::make_from`), and the pass runs once a frame, at the first list
//! that picks buffers (`State::heap_buffers`). A slot that showed a view and is
//! written after that reads zeros for the rest of the frame, where the console
//! reads the new view. The two counts say how often that can have happened.
//!
//! What they are. Slots: exact. Lists: those that pick buffers and came after
//! such a write with no pass since: an upper bound, since which slot a list
//! picks is not known, and a draw through a table may have made it meanwhile.
//!
//! What it costs: at a title's write of a buffer view two loads and an
//! addition, at a list one load, at a pass two stores. Nothing waits.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

struct Counts {
    /// The newest frame whose pass has ended, plus one.
    ended: AtomicU64,
    /// Buffer views the title wrote; of them late ones, to slots that showed a view.
    written: AtomicU64,
    late: AtomicU64,
    /// Late ones since the last pass began, and the lists that came after one.
    since: AtomicU64,
    lists: AtomicU64,
}

static COUNTS: Counts = Counts::new();

impl Counts {
    const fn new() -> Counts {
        Counts {
            ended: AtomicU64::new(0),
            written: AtomicU64::new(0),
            late: AtomicU64::new(0),
            since: AtomicU64::new(0),
            lists: AtomicU64::new(0),
        }
    }

    fn wrote(&self, frame: u64, showed: bool) {
        self.written.fetch_add(1, Relaxed);
        if showed && self.ended.load(Relaxed) > frame {
            self.late.fetch_add(1, Relaxed);
            self.since.fetch_add(1, Relaxed);
        }
    }

    fn list(&self) {
        if self.since.load(Relaxed) != 0 {
            self.lists.fetch_add(1, Relaxed);
        }
    }

    fn pass_begins(&self) {
        self.since.store(0, Relaxed);
    }

    fn pass_ended(&self, frame: u64) {
        self.ended.fetch_max(frame.saturating_add(1), Relaxed);
    }

    /// The line, and everything counted since the last taken.
    fn take(&self) -> Option<String> {
        let [written, late, lists] = [&self.written, &self.late, &self.lists].map(|n| n.swap(0, Relaxed));
        (written != 0).then(|| {
            format!(
                "buffer views the title wrote: {written}; {late} of them to slots that showed a view and after their frame's \
                 pass over the views (null until made again); lists that pick buffers and came after such a write, before \
                 the next pass: {lists} (which slots they pick is not known)"
            )
        })
    }
}

/// The title wrote a buffer view into a slot, which `showed` a view.
pub(crate) fn wrote(showed: bool) {
    COUNTS.wrote(crate::frame::current(), showed);
}

/// A list that picks buffers goes on without a pass: its frame had one, or has one under way.
pub(crate) fn list() {
    COUNTS.list();
}

pub(crate) fn pass_begins() {
    COUNTS.pass_begins();
}

pub(crate) fn pass_ended(frame: u64) {
    COUNTS.pass_ended(frame);
}

/// With the frame line.
pub(crate) fn line() {
    if let Some(text) = COUNTS.take() {
        tracing::info!("  {text}");
    }
}

#[cfg(test)]
mod tests {
    use super::Counts;

    #[test]
    fn a_shown_slot_written_after_its_frames_pass_counts_and_the_lists_after_it() {
        let c = Counts::new();
        c.wrote(7, true);
        c.list();
        c.pass_begins();
        // Beside the pass, before it has ended: not late.
        c.wrote(7, true);
        c.pass_ended(7);
        c.list();
        let line = c.take().unwrap();
        assert!(line.starts_with("buffer views the title wrote: 2; 0 of them") && line.contains("next pass: 0 ("), "{line}");
        // After it: one that showed a view, and one that showed nothing.
        c.wrote(7, true);
        c.wrote(7, false);
        c.list();
        c.list();
        // The next frame's pass makes the slot; its lists see it.
        c.wrote(8, true);
        c.pass_begins();
        c.list();
        let line = c.take().unwrap();
        assert!(line.starts_with("buffer views the title wrote: 3; 1 of them") && line.contains("next pass: 2 ("), "{line}");
        assert!(c.take().is_none(), "taken");
    }

    /// Recorders' passes can end out of order: an older frame's end does not make a newer one's undone.
    #[test]
    fn passes_that_end_out_of_order_keep_the_newest() {
        let c = Counts::new();
        c.pass_ended(9);
        c.pass_ended(8);
        c.wrote(9, true);
        assert!(c.take().unwrap().contains("; 1 of them"));
    }
}
