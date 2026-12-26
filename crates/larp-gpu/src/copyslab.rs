//! The card buffers of buffer objects' copies (`crate::shadow`'s uploaded
//! copies: streamed vertex and index buffers), placed in heaps whose
//! ranges are given out again.
//!
//! Each such copy was a committed buffer made at its first use: a call into
//! the kernel, 1 to 5 ms, on the thread that records the list, and for the
//! buffers shaders pick by index inside the once-a-frame pass over the
//! heap's views. While the world streams that pass ran 15 ms or more about
//! a hundred times in a 172 s flight, 2.0 to 2.5 s in all and up to 136 ms
//! in one frame, 70 % of it in those calls. Placing a buffer in a heap made
//! already takes microseconds.
//!
//! The owned copies' heaps (`crate::ownedslab`) never place a range twice,
//! so a heap stays whole while one copy in it lives: with these copies in
//! them the card held 250 MB more, and copies over 1 MiB stayed committed.
//! Here a range goes back to its heap when its copy goes:
//!
//! - **Free on the card, not only in the books.** A copy's buffer is held
//!   by every list that reads it until the list is reset
//!   (`HostList::hold_copy`), so the copy goes after its last reader. The
//!   range is still kept back ([`Cooling`]) until every submission started
//!   by then has finished and [`COOL_FRAMES`] frames have begun: what holds
//!   the buffer by itself and not the copy is behind that too.
//! - **Zeroed, as a committed buffer was.** A heap is made zeroed. A range
//!   given out a second time is said so ([`Place::used`]), and the copy's
//!   first upload then carries zeros for the bytes past the object's own up
//!   to the buffer's end (`crate::shadow`): the object's bytes go up whole
//!   at its first use, so nothing of the range's earlier copy is left.
//! - **The bound.** A heap is added only while the heaps kept, with it,
//!   hold no more than the copies alive, the copy asked for, an eighth of
//!   them or [`SLACK`] if that is more, and one heap ([`may_grow`]). So the
//!   heaps never hold more than the most bytes of copies alive at once so
//!   far, `max(that / 8, 64 MiB)` and two heaps (one of them made ahead).
//!   Nothing is moved: after copies go, a heap stays while one copy in it
//!   lives, its free ranges taken first by the next copies (the oldest
//!   heap first, so the newest empties). A heap whose ranges are all free
//!   and cooled is let go while another heap has room.
//! - **No heap is made by a recording thread.** A thread of its own keeps
//!   one heap made ahead ([`ahead`]). A copy that finds no room and no heap
//!   ready is committed on its own, as before (counted), and the next finds
//!   the heap.
//!
//! A copy larger than [`LARGEST`] is committed as before, and so is every
//! copy where the heaps are off ([`on`]: `LARP_UPLOADED_SLAB`; off by
//! default on AMD cards, as the owned copies' heaps are).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, ID3D12Heap,
};

/// The bytes of a heap.
const HEAP: u64 = 32 << 20;
/// The largest copy placed: a heap holds four of them.
const LARGEST: u64 = 8 << 20;
/// A buffer's placement alignment, and the unit ranges are counted in.
const ALIGN: u64 = 1 << 16;
/// What the heaps may hold past the copies alive, where an eighth of them
/// is less.
const SLACK: u64 = 64 << 20;
/// Frames that begin before a freed range is given out again.
const COOL_FRAMES: u64 = 4;

/// Whether one more heap may be kept for a copy of `size` bytes, with
/// `live` bytes of copies alive and `kept` bytes of heaps (module comment,
/// "The bound").
fn may_grow(live: u64, kept: u64, size: u64) -> bool {
    let live = live.saturating_add(size);
    kept.saturating_add(HEAP) <= live.saturating_add((live / 8).max(SLACK)).saturating_add(HEAP)
}

/// What the card has done and the frame, as a free and a look read them:
/// submissions started and finished, the frame begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Clock {
    pub(crate) started: u64,
    pub(crate) finished: u64,
    pub(crate) frame: u64,
}

/// A range freed and not yet given out again: the heap's serial, the
/// range, and the clock at its free.
struct Cooling {
    heap: u64,
    at: u64,
    len: u64,
    started: u64,
    frame: u64,
}

impl Cooling {
    /// Whether the card is done with whatever read the range: every
    /// submission started by its free has finished, and the frames have
    /// begun.
    fn cooled(&self, now: Clock) -> bool {
        now.finished >= self.started && now.frame >= self.frame.saturating_add(COOL_FRAMES)
    }
}

/// One heap: its free ranges in order (offset, bytes), apart from each
/// other, and the offset below which a range was given out before.
struct Slab<H> {
    serial: u64,
    heap: H,
    free: Vec<(u64, u64)>,
    used_below: u64,
}

impl<H> Slab<H> {
    /// The first free range that holds `bytes`, taken: its offset.
    fn take(&mut self, bytes: u64) -> Option<u64> {
        let i = self.free.iter().position(|&(_, len)| len >= bytes)?;
        let (at, len) = self.free[i];
        if len == bytes {
            self.free.remove(i);
        } else {
            self.free[i] = (at + bytes, len - bytes);
        }
        Some(at)
    }

    /// `[at, at + len)` is free again, joined with the free ranges beside it.
    fn give(&mut self, at: u64, len: u64) {
        let i = self.free.partition_point(|&(start, _)| start < at);
        self.free.insert(i, (at, len));
        if i + 1 < self.free.len() && self.free[i].0 + self.free[i].1 == self.free[i + 1].0 {
            self.free[i].1 += self.free[i + 1].1;
            self.free.remove(i + 1);
        }
        if i > 0 && self.free[i - 1].0 + self.free[i - 1].1 == self.free[i].0 {
            self.free[i - 1].1 += self.free[i].1;
            self.free.remove(i);
        }
    }

    /// Whether nothing is placed in it.
    fn empty(&self) -> bool {
        self.free == [(0, HEAP)]
    }
}

/// What a placement gave.
pub(crate) struct Place<H> {
    pub(crate) heap: H,
    pub(crate) offset: u64,
    /// Whether the range, or a part of it, was given out before: its bytes
    /// are an earlier copy's, not zeros.
    pub(crate) used: bool,
    serial: u64,
    bytes: u64,
}

/// The heaps, of `H` (a host heap; a stand-in in the tests).
struct Slabs<H> {
    slabs: Vec<Slab<H>>,
    cooling: Vec<Cooling>,
    /// A heap made ahead, not yet among `slabs`.
    ready: Option<H>,
    /// Bytes of copies placed and alive.
    live: u64,
    serials: u64,
}

/// What a look left for after the lock: heaps to let go (a release waits in
/// the driver), and whether a heap is to be made ahead.
struct After<H> {
    gone: Vec<H>,
    ask: bool,
}

impl<H: Clone> Slabs<H> {
    const fn new() -> Self {
        Slabs { slabs: Vec::new(), cooling: Vec::new(), ready: None, live: 0, serials: 0 }
    }

    /// The bytes of the heaps kept, with the one made ahead.
    fn kept(&self) -> u64 {
        (self.slabs.len() as u64 + u64::from(self.ready.is_some())) * HEAP
    }

    /// The ranges whose time is over go back to their heaps; a heap left
    /// empty is let go while another has room.
    fn settle(&mut self, now: Clock, gone: &mut Vec<H>) {
        let mut i = 0;
        while i < self.cooling.len() {
            if self.cooling[i].cooled(now) {
                let c = self.cooling.swap_remove(i);
                if let Some(slab) = self.slabs.iter_mut().find(|s| s.serial == c.heap) {
                    slab.give(c.at, c.len);
                }
            } else {
                i += 1;
            }
        }
        // An empty heap goes if what the others have free, or a heap made
        // ahead, covers a largest copy: the next copies do not wait for it.
        let mut i = 0;
        while i < self.slabs.len() {
            let others = self.ready.is_some()
                || self.slabs.iter().enumerate().any(|(j, s)| j != i && s.free.iter().any(|&(_, len)| len >= LARGEST));
            if self.slabs[i].empty() && others && !self.cooling.iter().any(|c| c.heap == self.slabs[i].serial) {
                gone.push(self.slabs.remove(i).heap);
            } else {
                i += 1;
            }
        }
    }

    /// A range for a buffer of `size` bytes; `None` for a copy to commit on
    /// its own (too large, or no room and no heap ready).
    fn place(&mut self, size: u64, now: Clock) -> (Option<Place<H>>, After<H>) {
        let mut after = After { gone: Vec::new(), ask: false };
        if size == 0 || size > LARGEST {
            return (None, after);
        }
        let bytes = size.next_multiple_of(ALIGN);
        self.settle(now, &mut after.gone);
        // The oldest heap with room first: the newest empties and goes.
        let mut found = None;
        for (i, slab) in self.slabs.iter_mut().enumerate() {
            if let Some(at) = slab.take(bytes) {
                found = Some((i, at));
                break;
            }
        }
        if found.is_none()
            && let Some(heap) = self.ready.take()
        {
            self.serials += 1;
            self.slabs.push(Slab { serial: self.serials, heap, free: vec![(0, HEAP)], used_below: 0 });
            let i = self.slabs.len() - 1;
            found = self.slabs[i].take(bytes).map(|at| (i, at));
        }
        let placed = found.map(|(i, at)| {
            let slab = &mut self.slabs[i];
            let used = at < slab.used_below;
            slab.used_below = slab.used_below.max(at + bytes);
            Place { heap: slab.heap.clone(), offset: at, used, serial: slab.serial, bytes }
        });
        if placed.is_some() {
            self.live += bytes;
        }
        // One made ahead while the bound allows it and no heap has room for
        // a largest copy.
        let room = self.slabs.iter().any(|s| s.free.iter().any(|&(_, len)| len >= LARGEST));
        after.ask = self.ready.is_none() && !room && may_grow(self.live, self.kept(), bytes);
        (placed, after)
    }

    /// The copy placed at `at` of heap `serial` is gone: its range cools.
    fn free(&mut self, serial: u64, at: u64, bytes: u64, now: Clock) {
        self.live = self.live.saturating_sub(bytes);
        self.cooling.push(Cooling { heap: serial, at, len: bytes, started: now.started, frame: now.frame });
    }

    /// A heap made ahead is taken if none is ready and the bound still
    /// allows one; else it is given back to be let go.
    fn made(&mut self, heap: H) -> Option<H> {
        if self.ready.is_none() && may_grow(self.live, self.kept(), 0) {
            self.ready = Some(heap);
            None
        } else {
            Some(heap)
        }
    }
}

static SLABS: Mutex<Slabs<ID3D12Heap>> = Mutex::new(Slabs::new());

/// Copies placed, copies not placed for their size, copies not placed for
/// want of room (committed), heaps made, heaps let go.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// [`COUNTS`], the bytes of copies alive and of the heaps kept: for the
/// memory line and the line of a long pass.
pub(crate) fn counts() -> [u64; 7] {
    let (live, kept) = {
        let s = SLABS.lock().unwrap_or_else(|e| e.into_inner());
        (s.live, s.kept())
    };
    let c: [u64; 5] = std::array::from_fn(|i| COUNTS[i].load(Relaxed));
    [c[0], c[1], c[2], c[3], c[4], live, kept]
}

/// The memory line's part: what the heaps hold past the copies alive.
pub(crate) fn line() -> String {
    let c = counts();
    format!(
        "buffer objects' copies in shared heaps (LARP_UPLOADED_SLAB): {} MB alive in {} MB of heaps; so far {} placed, {} \
         committed for their size (over {} MiB), {} committed for want of a heap; {} heaps made, {} let go",
        c[5] >> 20,
        c[6] >> 20,
        c[0],
        c[1],
        LARGEST >> 20,
        c[2],
        c[3],
        c[4],
    )
}

fn clock() -> Clock {
    Clock { started: crate::host::started(), finished: crate::host::finished(), frame: crate::frame::current() }
}

/// A copy's place, kept with the copy: its range cools when this goes.
pub(crate) struct Placed {
    serial: u64,
    at: u64,
    bytes: u64,
}

impl Drop for Placed {
    fn drop(&mut self) {
        SLABS.lock().unwrap_or_else(|e| e.into_inner()).free(self.serial, self.at, self.bytes, clock());
    }
}

/// A heap and an offset in it for a buffer of `size` bytes, whether the
/// range was given out before (module comment, "Zeroed"), and the place to
/// keep with the copy; `None` for a copy to commit on its own.
pub(crate) fn place(size: u64) -> Option<(ID3D12Heap, u64, bool, Placed)> {
    if !on() {
        return None;
    }
    let (placed, after) = SLABS.lock().unwrap_or_else(|e| e.into_inner()).place(size, clock());
    // After the lock: a heap's release waits in the driver.
    COUNTS[4].fetch_add(after.gone.len() as u64, Relaxed);
    drop(after.gone);
    if after.ask {
        ahead();
    }
    match placed {
        Some(p) => {
            COUNTS[0].fetch_add(1, Relaxed);
            Some((p.heap, p.offset, p.used, Placed { serial: p.serial, at: p.offset, bytes: p.bytes }))
        }
        None => {
            COUNTS[if size > LARGEST { 1 } else { 2 }].fetch_add(1, Relaxed);
            None
        }
    }
}

/// Whether the thread that makes heaps ahead has one to make.
static ASKED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Asks for a heap made ahead, on a thread of its own (started here, once):
/// no thread that records a list makes one.
fn ahead() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("larp-copy-heaps".into()).spawn(|| {
            loop {
                {
                    let mut asked = ASKED.0.lock().unwrap_or_else(|e| e.into_inner());
                    while !*asked {
                        asked = ASKED.1.wait(asked).unwrap_or_else(|e| e.into_inner());
                    }
                    *asked = false;
                }
                let Some(heap) = make() else { continue };
                COUNTS[3].fetch_add(1, Relaxed);
                let back = SLABS.lock().unwrap_or_else(|e| e.into_inner()).made(heap);
                if back.is_some() {
                    COUNTS[4].fetch_add(1, Relaxed);
                }
                drop(back);
            }
        });
    });
    *ASKED.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    ASKED.1.notify_one();
}

fn make() -> Option<ID3D12Heap> {
    let host = crate::host::host()?;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(error = ?made.err(), "buffer objects' copies: no heap to place them in: each is committed on its own (said once)")
        });
        return None;
    };
    crate::hostmem::heap(crate::hostmem::Pool::Copies, &heap);
    crate::host::name(&heap, || "buffer objects' copies".to_owned());
    Some(heap)
}

/// Whether buffer objects' copies are placed here (`LARP_UPLOADED_SLAB`,
/// read once): on by default, but off on an AMD card, where the owned
/// copies' shared heaps froze and removed the GPU (`crate::ownedslab`).
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let amd = crate::host::host().is_some_and(|h| h.is_amd());
        let on = slab_on(std::env::var_os("LARP_UPLOADED_SLAB").as_deref(), amd);
        tracing::info!(
            on,
            amd,
            heap_mib = HEAP >> 20,
            largest_mib = LARGEST >> 20,
            "buffer objects' copies: placed in shared heaps whose ranges are given out again (LARP_UPLOADED_SLAB; by \
             default off on AMD)"
        );
        if on {
            // The first heap, before the first copy asks.
            ahead();
        }
        on
    })
}

/// [`on`] for the switch's value on a host that is AMD's or not.
fn slab_on(value: Option<&std::ffi::OsStr>, amd: bool) -> bool {
    const WORDS: [&str; 8] = ["1", "on", "true", "yes", "0", "off", "false", "no"];
    match larp_core::switch::word_in("LARP_UPLOADED_SLAB", value, &WORDS) {
        Some(w) => matches!(w, "1" | "on" | "true" | "yes"),
        None => !amd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(started: u64, finished: u64, frame: u64) -> Clock {
        Clock { started, finished, frame }
    }

    fn slabs(ready: u32) -> Slabs<u32> {
        let mut s = Slabs::new();
        s.ready = Some(ready);
        s
    }

    fn place(s: &mut Slabs<u32>, size: u64, now: Clock) -> Option<Place<u32>> {
        s.place(size, now).0
    }

    #[test]
    fn amd_commits_each_copy_unless_asked() {
        use std::ffi::OsStr;
        assert!(slab_on(None, false) && !slab_on(None, true));
        for (value, on) in [("1", true), ("yes", true), ("0", false), ("off", false)] {
            for amd in [false, true] {
                assert_eq!(slab_on(Some(OsStr::new(value)), amd), on, "{value} amd={amd}");
            }
        }
    }

    #[test]
    fn a_range_is_not_given_out_again_while_a_list_may_still_read_it() {
        let mut s = slabs(7);
        let now = at(10, 9, 100);
        // The whole heap in four copies.
        let all: Vec<Place<u32>> = (0..4).map(|_| place(&mut s, LARGEST, now).unwrap()).collect();
        assert_eq!(all.iter().map(|p| p.offset).collect::<Vec<_>>(), [0, LARGEST, 2 * LARGEST, 3 * LARGEST]);
        assert!(all.iter().all(|p| !p.used && p.heap == 7));
        // One goes while submission 12 is the last started.
        s.free(all[1].serial, all[1].offset, all[1].bytes, at(12, 9, 100));
        // Submission 12 not finished: the range stays back, whatever the frame.
        assert!(place(&mut s, LARGEST, at(14, 11, 200)).is_none(), "a list of submission 12 may read it");
        // Finished, but the frames have not begun.
        assert!(place(&mut s, LARGEST, at(14, 12, 100 + COOL_FRAMES - 1)).is_none());
        // Both: given out again, and said to hold an earlier copy's bytes.
        let again = place(&mut s, LARGEST, at(14, 12, 100 + COOL_FRAMES)).unwrap();
        assert_eq!((again.offset, again.used), (LARGEST, true));
    }

    #[test]
    fn a_full_heap_takes_the_one_made_ahead_and_else_the_copy_is_committed() {
        let mut s = slabs(1);
        let now = at(0, 0, 0);
        for _ in 0..4 {
            assert!(place(&mut s, LARGEST, now).is_some());
        }
        // No room and none ready: committed, and one is asked for.
        let (none, after) = s.place(ALIGN, now);
        assert!(none.is_none() && after.ask);
        // The thread made it: the next copy is placed in it, from its start.
        assert_eq!(s.made(2), None);
        let p = place(&mut s, ALIGN, now).unwrap();
        assert_eq!((p.heap, p.offset, p.used), (2, 0, false));
        // A second one made while one is ready is given back.
        s.ready = Some(3);
        assert_eq!(s.made(4), Some(4));
    }

    #[test]
    fn a_copy_larger_than_the_largest_is_never_placed() {
        let mut s = slabs(1);
        let (none, after) = s.place(LARGEST + 1, at(0, 0, 0));
        assert!(none.is_none() && !after.ask && s.live == 0);
        assert!(place(&mut s, 0, at(0, 0, 0)).is_none());
        const { assert!(LARGEST <= HEAP / 4 && LARGEST % ALIGN == 0 && HEAP % ALIGN == 0) };
    }

    #[test]
    fn freed_ranges_join_and_small_copies_fill_the_gaps_first() {
        let mut s = slabs(1);
        let now = at(0, 0, 0);
        let p: Vec<Place<u32>> = (0..6).map(|_| place(&mut s, ALIGN, now).unwrap()).collect();
        for i in [1, 3, 2] {
            s.free(p[i].serial, p[i].offset, p[i].bytes, now);
        }
        let later = at(5, 5, COOL_FRAMES);
        // Three 64 KiB ranges joined hold one of 192 KiB, at the first's place.
        let joined = place(&mut s, 3 * ALIGN - 1, later).unwrap();
        assert_eq!((joined.offset, joined.used), (ALIGN, true));
        // The next goes past the last placed: never used, so zeroed.
        let fresh = place(&mut s, ALIGN, later).unwrap();
        assert_eq!((fresh.offset, fresh.used), (6 * ALIGN, false));
        assert_eq!(s.live, 3 * ALIGN + 3 * ALIGN + ALIGN);
    }

    #[test]
    fn the_heaps_hold_little_more_than_the_copies_alive() {
        // With nothing alive: the slack and one heap.
        assert!(may_grow(0, 0, ALIGN));
        assert!(may_grow(0, SLACK, ALIGN));
        assert!(!may_grow(0, SLACK + HEAP, ALIGN));
        // With 1 GiB alive: an eighth of it and one heap.
        let live = 1 << 30;
        assert!(may_grow(live, live + live / 8, 0));
        assert!(!may_grow(live, live + live / 8 + HEAP, 0));
        // Over a run of copies made and let go at random the heaps never
        // pass the bound, and every heap but one goes when all copies do.
        let mut s: Slabs<u32> = Slabs::new();
        let mut alive: Vec<Place<u32>> = Vec::new();
        let (mut seed, mut next_heap, mut committed, mut most) = (0x9e37_79b9_7f4a_7c15u64, 0u32, 0u32, 0u64);
        for step in 0..20_000u64 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let now = at(step, step, step);
            if seed >> 60 < 9 || alive.is_empty() {
                let size = ((seed >> 20) % 96 + 1) * ALIGN;
                let (placed, after) = s.place(size, now);
                match placed {
                    Some(p) => alive.push(p),
                    None => committed += 1,
                }
                if after.ask {
                    next_heap += 1;
                    let _ = s.made(next_heap);
                }
            } else {
                let p = alive.swap_remove((seed >> 8) as usize % alive.len());
                s.free(p.serial, p.offset, p.bytes, now);
            }
            let live: u64 = alive.iter().map(|p| p.bytes).sum();
            assert_eq!(s.live, live);
            most = most.max(live);
            assert!(s.kept() <= most + (most / 8).max(SLACK) + 2 * HEAP, "step {step}: {} MiB kept, {} MiB alive at most", s.kept() >> 20, most >> 20);
        }
        assert!(committed < 2_000, "{committed} of about 11,000 copies found no heap ready");
        for p in alive.drain(..) {
            s.free(p.serial, p.offset, p.bytes, at(30_000, 30_000, 30_000));
        }
        let mut gone = Vec::new();
        s.settle(at(40_000, 40_000, 40_000), &mut gone);
        assert!(s.slabs.len() <= 1 && s.live == 0, "{} heaps left with nothing alive", s.slabs.len());
    }
}
