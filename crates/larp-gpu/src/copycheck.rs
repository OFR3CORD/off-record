//! `LARP_COPY_CHECK=N`: whether a table's constant view copied for a root
//! constant buffer holds the bytes the card would have read in place.
//!
//! A table's constant view in the fed heap that begins off 256 bytes is no
//! root constant buffer's where it lies: `crate::draw`'s `direct_for` gives
//! it a copy in the list's scratch memory, filled from title memory when
//! the list is closed (the transient pool, `crate::fillclose`) or when it
//! is submitted (`Step::Fill`, on the submitting thread). Before root
//! constant buffers the card read the same view in the fed
//! heap's card buffer when it ran the draw: the bytes the title's
//! announcements had put there by then (`crate::heapfeed`), on to the end
//! of what the program reads, whatever the view's size.
//!
//! The two can differ in two ways, and this check counts both for one copy
//! in `N` (every copy with `1`):
//!
//! - in time: title memory when the copy is made against the card buffer
//!   between then and the list's run. The card buffer is read where the
//!   direct feed has it mapped (`LARP_FEED_DIRECT`), when the copy is made
//!   and once the list has run, before the title is told so; the card's
//!   read in place lay between the two. With both the same, the card would
//!   have read exactly those bytes, and the copy either holds them (the
//!   same: cleared for that copy) or does not (different: said, with the
//!   program, the view and the times). With the two different the old path
//!   was itself open to the change, and the copy holds the earlier bytes,
//!   the later ones or neither;
//! - in reach: a view shorter than what the program reads of it is copied
//!   up to its size and zeros follow, where the card read on in place into
//!   the bytes that follow the view in the title's memory (as the console's
//!   card does). Counted, and said once per program and view, where those
//!   bytes are not zeros.
//!
//! And whether the title wrote the bytes again between the bind and the
//! copy (what bytes taken at the bind would have differed by).
//!
//! What the draw read is taken from the copy itself, in the list's scratch
//! memory, once the list has run: no other reading stands for it. A run
//! that compared nothing says so (`0 compared`): it clears nothing.
//!
//! In every build: the switch alone turns it on, and off it costs one load
//! a copy.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The most bytes of a copy that are compared.
const MOST: usize = 4096;
/// The most lines said about copies that differ, and about views cut short.
const SAID_MOST: u64 = 48;

/// One copy in this many is checked; 0: none (`LARP_COPY_CHECK`).
fn every() -> u64 {
    static EVERY: OnceLock<u64> = OnceLock::new();
    *EVERY.get_or_init(|| {
        let n = std::env::var("LARP_COPY_CHECK").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
        if n != 0 {
            tracing::info!(
                "copy check (LARP_COPY_CHECK={n}): one in {n} copies of a table's constant view off 256 bytes, made for a \
                 root constant buffer, is compared with the fed heap's card buffer when it is made and once its list has run"
            );
        }
        n
    })
}

/// Whether the check is on.
pub(crate) fn on() -> bool {
    every() != 0
}

/// Since the last line, by the indices of [`at`]; and since the start.
static COUNTS: [AtomicU64; at::N] = [const { AtomicU64::new(0) }; at::N];
static TOTALS: [AtomicU64; at::N] = [const { AtomicU64::new(0) }; at::N];
/// Copies met (checked or not), for the one in `N`.
static MET: AtomicU64 = AtomicU64::new(0);
/// Lines said: copies that differ, views cut short.
static SAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The (program, table parameter, entry) of the views cut short already said.
static SHORT_SAID: Mutex<Vec<(u64, u8, u32)>> = Mutex::new(Vec::new());

mod at {
    /// Copies taken for the check.
    pub(super) const TAKEN: usize = 0;
    /// Compared once their list had run.
    pub(super) const COMPARED: usize = 1;
    /// The card buffer held the same bytes when the copy was made and after the run, and the
    /// copy holds them: what the card would have read in place.
    pub(super) const SAME: usize = 2;
    /// The card buffer held the same bytes at both moments and the copy holds others.
    pub(super) const DIFFERENT: usize = 3;
    /// The card buffer changed between the two moments (the read in place was open to it):
    /// the copy holds the earlier bytes, the later ones, or neither.
    pub(super) const FED_MOVED_EARLIER: usize = 4;
    pub(super) const FED_MOVED_LATER: usize = 5;
    pub(super) const FED_MOVED_NEITHER: usize = 6;
    /// The title's bytes at the bind are not the copy's (written again in between).
    pub(super) const REWRITTEN: usize = 7;
    /// The view is shorter than what the program reads of it, and the bytes that follow it
    /// in the title's memory, which the card read in place, are not the copy's zeros.
    pub(super) const CUT_SHORT: usize = 8;
    /// No card buffer mapped to read (the heap is fed through copies): only title memory
    /// when the copy was made against the copy; not a comparison with the read in place.
    pub(super) const NO_CARD_BUFFER: usize = 9;
    /// The title's bytes at the bind could not be read (not shown): nothing to say of a
    /// write between bind and copy; still compared with the card buffer.
    pub(super) const NOT_READ: usize = 10;
    /// Taken, and their list was reset before it was reported run: not compared.
    pub(super) const NEVER_RAN: usize = 11;
    /// The differing bytes of the copies counted [`DIFFERENT`] and [`FED_MOVED_NEITHER`].
    pub(super) const DIFFERENT_BYTES: usize = 12;
    pub(super) const N: usize = 13;
}

fn add(i: usize, n: u64) {
    COUNTS[i].fetch_add(n, Relaxed);
    TOTALS[i].fetch_add(n, Relaxed);
}

/// FNV-1a over `bytes`.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3))
}

/// What the check found for one copy ([`verdict`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The copy holds what the card would have read in place.
    Same,
    /// The card buffer did not change and the copy holds other bytes.
    Different,
    /// The card buffer changed while the list was in flight; the copy holds what it held
    /// when the copy was made.
    Earlier,
    /// As [`Verdict::Earlier`]; the copy holds what the card buffer held after the run.
    Later,
    /// As [`Verdict::Earlier`]; the copy holds neither.
    Neither,
}

/// The verdict for a copy with hash `copy`, the card buffer's bytes hashing to `fed_made`
/// when the copy was made and to `fed_ran` once its list had run. The card ran the draw
/// between those two moments.
pub(crate) fn verdict(copy: u64, fed_made: u64, fed_ran: u64) -> Verdict {
    match (fed_made == fed_ran, copy == fed_made, copy == fed_ran) {
        (true, true, _) => Verdict::Same,
        (true, false, _) => Verdict::Different,
        (false, true, _) => Verdict::Earlier,
        (false, false, true) => Verdict::Later,
        (false, false, false) => Verdict::Neither,
    }
}

/// One copy taken for the check.
struct Sample {
    /// The view's first byte in title memory, its size, the end of what the program reads,
    /// and the bytes copied (compared up to [`MOST`]).
    address: u64,
    size: u32,
    end: u32,
    copy: usize,
    /// Whether its bytes lie in the transient pool: copied at the list's close
    /// (`crate::fillclose::AtClose::hold`), not at its submission.
    at_close: bool,
    /// The copy, in the list's scratch memory.
    dst: usize,
    /// The program (its hash as a number, 0 unknown) and the view's place in its tables.
    program: u64,
    place: (u8, u32),
    /// The bind: when, in which frame, and the title's bytes then.
    bound: Instant,
    frame: u64,
    title_bound: Option<u64>,
    /// When the copy was made, whether at the list's close, and the card buffer's bytes
    /// then (None: no card buffer mapped).
    made: Option<(Instant, bool, Option<u64>)>,
}

/// A list's copies taken for the check.
#[derive(Default)]
pub(crate) struct Held {
    samples: Vec<Sample>,
}

/// `len` bytes of title memory at `address`, hashed; None where they cannot be read.
fn title_hash(address: u64, len: usize, buffer: &mut Vec<u8>) -> Option<u64> {
    buffer.clear();
    buffer.resize(len, 0);
    crate::host::read_title(address as *const u8, buffer).then(|| hash(buffer))
}

/// `len` bytes of the fed heap's card buffer at title address `address`, hashed; None
/// where no card buffer is mapped.
fn fed_hash(address: u64, len: usize, buffer: &mut Vec<u8>) -> Option<u64> {
    buffer.clear();
    buffer.resize(len, 0);
    crate::heapfeed::card_bytes(address, buffer).then(|| hash(buffer))
}

impl Held {
    /// A bind of `program` copies `copy` bytes of the view at `address` (`size` bytes, read
    /// to `end`; `place`: its table's root parameter and its entry) to `dst` in the list's
    /// scratch memory: taken for the check if it is this copy's turn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn note(
        &mut self,
        address: u64,
        size: u32,
        end: u32,
        copy: usize,
        dst: *mut u8,
        place: (u8, u32),
        program: impl FnOnce() -> u64,
    ) {
        let every = every();
        if every == 0 || copy == 0 || !MET.fetch_add(1, Relaxed).is_multiple_of(every) {
            return;
        }
        add(at::TAKEN, 1);
        let program = program();
        let mut buffer = Vec::new();
        let compared = copy.min(MOST);
        // A view shorter than what is read of it: the bytes that follow it, which the card
        // read in place and the copy has as zeros.
        if (size as usize) < end as usize && copy == size as usize {
            let after = (end - size) as usize;
            if crate::heapfeed::holds(address, u64::from(end))
                && title_hash(address + u64::from(size), after.min(MOST), &mut buffer).is_some()
                && buffer.iter().any(|&b| b != 0)
            {
                add(at::CUT_SHORT, 1);
                cut_short(program, place, address, size, end, &buffer);
            }
        }
        let title_bound = title_hash(address, compared, &mut buffer);
        if title_bound.is_none() {
            add(at::NOT_READ, 1);
        }
        self.samples.push(Sample {
            address,
            size,
            end,
            copy: compared,
            at_close: crate::regions::in_execute_read(address as usize, copy),
            dst: dst as usize,
            program,
            place,
            bound: Instant::now(),
            frame: crate::frame::current(),
            title_bound,
            made: None,
        });
    }

    /// The list's copies are made now: at its close (`closed`: those whose bytes lie in
    /// the transient pool, `crate::fillclose`) or at its submission (every other, and
    /// those a close did not make).
    pub(crate) fn made(&mut self, closed: bool) {
        if self.samples.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut buffer = Vec::new();
        for s in &mut self.samples {
            if s.made.is_some() || (closed && !s.at_close) {
                continue;
            }
            s.made = Some((now, closed, fed_hash(s.address, s.copy, &mut buffer)));
        }
    }

    /// The list has run and the title is not yet told so: each copy against the card
    /// buffer when it was made and now.
    pub(crate) fn ran(&mut self) {
        if self.samples.is_empty() {
            return;
        }
        let now = Instant::now();
        let (mut buffer, mut copied) = (Vec::new(), Vec::new());
        for s in self.samples.drain(..) {
            let Some((made, closed, fed_made)) = s.made else {
                add(at::NEVER_RAN, 1);
                continue;
            };
            // What the draw read: the copy itself, which the list holds until its reset.
            copied.clear();
            copied.resize(s.copy, 0);
            // SAFETY: `copy` bytes of the list's scratch memory, held until its reset, which
            // follows this call.
            unsafe { std::ptr::copy_nonoverlapping(s.dst as *const u8, copied.as_mut_ptr(), s.copy) };
            let copy = hash(&copied);
            match s.title_bound {
                Some(then) if then != copy => add(at::REWRITTEN, 1),
                _ => {}
            }
            let (Some(fed_made), Some(fed_ran)) = (fed_made, fed_hash(s.address, s.copy, &mut buffer)) else {
                add(at::NO_CARD_BUFFER, 1);
                continue;
            };
            add(at::COMPARED, 1);
            let found = verdict(copy, fed_made, fed_ran);
            add(
                match found {
                    Verdict::Same => at::SAME,
                    Verdict::Different => at::DIFFERENT,
                    Verdict::Earlier => at::FED_MOVED_EARLIER,
                    Verdict::Later => at::FED_MOVED_LATER,
                    Verdict::Neither => at::FED_MOVED_NEITHER,
                },
                1,
            );
            if matches!(found, Verdict::Different | Verdict::Neither) {
                // (`buffer` holds the card buffer's bytes now.)
                let differ = copied.iter().zip(&buffer).filter(|(a, b)| a != b).count();
                add(at::DIFFERENT_BYTES, differ as u64);
                if SAID[0].fetch_add(1, Relaxed) < SAID_MOST {
                    let first = copied.iter().zip(&buffer).position(|(a, b)| a != b).unwrap_or(0) & !3;
                    let dwords = |bytes: &[u8]| {
                        bytes[first..]
                            .chunks_exact(4)
                            .take(4)
                            .map(|d| format!("{:08x}", u32::from_le_bytes([d[0], d[1], d[2], d[3]])))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    tracing::warn!(
                        "copy check: a table constant view's copy for a root constant buffer is not what the card buffer \
                         held ({found:?}): program {:016x}, table parameter {} entry {}, view {:#x}+{:#x} read to {:#x} \
                         ({}); {differ} of {} bytes differ, from +{first:#x}: the copy {}, the card buffer now {}; the \
                         title's bytes at the bind were {}; bound in frame {}, copied {:.2} ms later at the list's {}, \
                         run {:.2} ms after that, now frame {} (the first {SAID_MOST})",
                        s.program,
                        s.place.0,
                        s.place.1,
                        s.address,
                        s.size,
                        s.end,
                        if s.at_close {
                            "the transient pool"
                        } else {
                            "outside the transient pool"
                        },
                        s.copy,
                        dwords(&copied),
                        dwords(&buffer),
                        match s.title_bound {
                            Some(then) if then == copy => "the copy's",
                            Some(_) => "others than the copy's",
                            None => "not read",
                        },
                        s.frame,
                        made.duration_since(s.bound).as_secs_f64() * 1e3,
                        if closed { "close" } else { "submission" },
                        now.duration_since(made).as_secs_f64() * 1e3,
                        crate::frame::current(),
                    );
                }
            }
        }
    }

    /// At the list's reset.
    pub(crate) fn reuse(&mut self) {
        use crate::host::Reuse;
        if !self.samples.is_empty() {
            add(at::NEVER_RAN, self.samples.len() as u64);
        }
        self.samples.reuse();
    }
}

/// A view cut short: said once per program and view.
fn cut_short(program: u64, place: (u8, u32), address: u64, size: u32, end: u32, after: &[u8]) {
    let key = (program, place.0, place.1);
    {
        let mut said = SHORT_SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() as u64 >= SAID_MOST || said.contains(&key) {
            return;
        }
        said.push(key);
    }
    SAID[1].fetch_add(1, Relaxed);
    let dwords = after
        .chunks_exact(4)
        .take(4)
        .map(|d| format!("{:08x}", u32::from_le_bytes([d[0], d[1], d[2], d[3]])))
        .collect::<Vec<_>>()
        .join(" ");
    tracing::warn!(
        "copy check: a table constant view's copy for a root constant buffer ends at the view's size where the card \
         read on in place: program {program:016x}, table parameter {} entry {}, view {address:#x}+{size:#x} read to \
         {end:#x}; the copy has zeros from +{size:#x}, the title's memory there holds {dwords} (once per program and \
         view, the first {SAID_MOST})",
        place.0,
        place.1,
    );
}

/// The check's line beside the frame-rate line: the counts a frame since the last, and
/// the totals since the start, which decide.
pub(crate) fn line(frames: f64) {
    if !on() || frames <= 0.0 {
        return;
    }
    let c: [u64; at::N] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let t: [u64; at::N] = std::array::from_fn(|i| TOTALS[i].load(Relaxed));
    tracing::info!(
        "copy check (LARP_COPY_CHECK), a frame over {frames:.0} frames: {:.1} copies taken, {:.1} compared; since the \
         start: {} taken, {} compared: {} the same as the card buffer held (when copied and after the run), {} different \
         with the card buffer unchanged, {} with the card buffer changed in flight ({} hold the earlier bytes, {} the \
         later, {} neither), {} bytes differ in all; {} whose bytes the title wrote again between bind and copy; {} of \
         views cut short over bytes that are not zeros; not compared: {} with no card buffer mapped, {} whose list \
         was reset first; {} whose bytes at the bind were not read",
        c[at::TAKEN] as f64 / frames,
        c[at::COMPARED] as f64 / frames,
        t[at::TAKEN],
        t[at::COMPARED],
        t[at::SAME],
        t[at::DIFFERENT],
        t[at::FED_MOVED_EARLIER] + t[at::FED_MOVED_LATER] + t[at::FED_MOVED_NEITHER],
        t[at::FED_MOVED_EARLIER],
        t[at::FED_MOVED_LATER],
        t[at::FED_MOVED_NEITHER],
        t[at::DIFFERENT_BYTES],
        t[at::REWRITTEN],
        t[at::CUT_SHORT],
        t[at::NO_CARD_BUFFER],
        t[at::NEVER_RAN],
        t[at::NOT_READ],
    );
}

#[cfg(test)]
mod tests {
    use super::{Verdict, hash, verdict};

    /// The verdicts: the copy against the card buffer when it was made and after the run.
    /// A copy is cleared only when the card buffer held its bytes at both moments, and
    /// confirmed different only when the card buffer did not change and held others.
    #[test]
    fn a_copy_is_cleared_only_by_the_card_buffer_at_both_moments() {
        let (old, new, other) = (hash(b"the bytes announced"), hash(b"the bytes written since"), hash(b"another block"));
        assert_ne!(old, new);
        assert_ne!(new, other);
        // The suspicion cleared: nothing moved, the copy is the card's bytes.
        assert_eq!(verdict(old, old, old), Verdict::Same);
        // The suspicion confirmed: the copy read title memory the card buffer never held
        // (written again and not announced by the run).
        assert_eq!(verdict(new, old, old), Verdict::Different);
        // The card buffer changed in flight: the read in place was open to it too.
        assert_eq!(verdict(old, old, new), Verdict::Earlier);
        assert_eq!(verdict(new, old, new), Verdict::Later);
        assert_eq!(verdict(other, old, new), Verdict::Neither);
        // The control: a check that called every copy the same would pass the first
        // assertion and fail these.
        for (copy, made, ran) in [(new, old, old), (old, old, new), (other, old, new)] {
            assert_ne!(verdict(copy, made, ran), Verdict::Same);
        }
    }

    /// The hash tells one byte's change and a swap of two bytes apart.
    #[test]
    fn the_hash_tells_small_changes() {
        let a = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut b = a;
        b[7] ^= 1;
        let mut c = a;
        c.swap(0, 1);
        assert_ne!(hash(&a), hash(&b));
        assert_ne!(hash(&a), hash(&c));
        assert_eq!(hash(&a), hash(&a.to_vec()));
    }
}
