//! Whether the layer is taking memory out of the process's working set just now (`larp_gpu`'s driver
//! cache trim): the system's lock over the process's memory is held for much of that time, and what
//! needs it waits. The watch of late frames (`larp_loader`) stops no thread meanwhile.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// A clock of the process's: the first use of it.
static START: OnceLock<Instant> = OnceLock::new();
/// Trims that run.
static RUN: AtomicU32 = AtomicU32::new(0);
/// Milliseconds from [`START`] to the end of the last one, and 1 (0: there was none).
static ENDED: AtomicU64 = AtomicU64::new(0);

/// A trim that runs, until it is dropped.
pub struct Trim(());

/// Says that a trim begins.
pub fn begin() -> Trim {
    START.get_or_init(Instant::now);
    RUN.fetch_add(1, SeqCst);
    Trim(())
}

impl Drop for Trim {
    fn drop(&mut self) {
        // (The end first: between the two a trim is seen to run still.)
        ENDED.store(START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1, SeqCst);
        RUN.fetch_sub(1, SeqCst);
    }
}

/// Whether a trim runs, or ended less than `ago` ago.
pub fn runs_or_ended_within(ago: Duration) -> bool {
    if RUN.load(SeqCst) != 0 {
        return true;
    }
    let (Some(start), ended @ 1..) = (START.get(), ENDED.load(SeqCst)) else { return false };
    (start.elapsed().as_millis() as u64).saturating_sub(ended - 1) < ago.as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trim_is_known_while_it_runs_and_for_a_while_after() {
        let ago = Duration::from_millis(300);
        assert!(!runs_or_ended_within(ago), "there was none");
        let (one, two) = (begin(), begin());
        assert!(runs_or_ended_within(Duration::ZERO));
        drop(one);
        assert!(runs_or_ended_within(Duration::ZERO), "the other runs still");
        drop(two);
        assert!(runs_or_ended_within(ago), "it ended just now");
        std::thread::sleep(ago * 2);
        assert!(!runs_or_ended_within(ago), "it ended long ago");
    }
}
