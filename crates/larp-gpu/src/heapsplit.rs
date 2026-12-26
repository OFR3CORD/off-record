//! The part of the title's graphics heap that its processor only writes, written by the title
//! straight into the card's memory (`LARP_HEAP_SPLIT=1`; off without it).
//!
//! The heap (`crate::heapfeed`) is three reservations side by side. The first two, the pages of
//! per-frame constants and behind them the materials' constants, the records and frame heaps 4
//! and 5 (27 + 47 MB), are write-combined on the console: the title writes them and does not
//! read them. The third (frame heaps 1 to 3 and the pools of lasting data, 100 MB) is cached
//! there, and the title reads it. The feed writes every announced byte of all three a second
//! time, from title memory into the card buffer it has mapped.
//!
//! With the split the title's own address of the first two parts IS that mapping, so its stores
//! are the card's bytes and an announcement of them has nothing left to copy. The third part
//! stays where it is and is fed as before. Nothing changes for the card: the same buffer, the
//! same addresses in it, the same programs.
//!
//! How the title finds the parts (read in the code of the supported build): it keeps the card's address
//! of the heap in one variable and the processor's address of each part in three others. All
//! are the same number on the console. From a pointer into the heap it makes the card's address
//! as `pointer - processor's first + card's first`, in few places: one small function that gives
//! the difference ([`offset_in_heap`] stands in for it), two that bind constants (the caller's
//! detours use [`offset`]), and five that hand the difference to `ExecuteIndirect`
//! ([`indirect`]). The third part's pointers do not move, so for them the difference is taken
//! from the card's address, which is what it was before.
//!
//! A card's address from the title (`[card, card + part)`) then names bytes that title memory
//! does not have. Whoever of the layer reads title memory there is given the card's bytes
//! ([`read`]), in lines of 64 bytes: a word read from that memory by an ordinary load costs
//! about 650 ns. Those reads are counted and named in the log's line ([`line`]). And an address
//! of the mapping that the title hands to a call of the device in the card's place is turned
//! back ([`title_address`]) and counted.
//!
//! The idea, that these parts can lie in memory the processor writes in place and that the
//! title keeps its own address of them which one hook can move, is Darner's (Darner
//! by TrustNo1, `native/crates/darner-pc/src/render/engine.rs` `move_frames`, `space.rs`
//! `arena` and `title_address`, `docs/PC_RENDER.md` "Memory", b71ed859, GPL-3.0-or-later).
//! Darner moves all three parts, into two heaps that happen to be mapped side by side. Here
//! the third stays.

use std::panic::Location;
use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Mutex, OnceLock};

/// Whether the split is asked for.
pub fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_HEAP_SPLIT").is_ok_and(|v| v.trim() == "1"))
}

/// Where the parts lie.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Split {
    /// The mapping's address of the heap's first byte: the title's pointer to it.
    cpu: usize,
    /// The card's address of it, as the title has it (and where title memory begins).
    card: usize,
    /// The bytes from there on that the title writes in place.
    part: usize,
    /// The heap's bytes.
    whole: usize,
}

impl Split {
    /// Where a pointer into the heap lies from its beginning, as the title counts: a pointer
    /// into the mapping from the mapping's address, any other from the card's.
    fn offset(&self, pointer: usize) -> usize {
        let at = pointer.wrapping_sub(self.cpu);
        if at < self.part { at } else { pointer.wrapping_sub(self.card) }
    }

    /// The card's address of what lies at `address`, if that is a pointer into the mapping.
    fn turned(&self, address: u64) -> Option<u64> {
        let at = address.wrapping_sub(self.cpu as u64);
        (at < self.part as u64).then(|| self.card as u64 + at)
    }

    /// The card's address of arguments the title named by the heap's buffer and a pointer less
    /// the processor's first address: right for a pointer into the mapping, and for one into
    /// the third part, which did not move, off by what lies between the two.
    fn indirect(&self, address: u64) -> u64 {
        let (card, whole) = (self.card as u64, self.whole as u64);
        if address.wrapping_sub(card) < whole {
            return address;
        }
        let pointer = address.wrapping_sub(card).wrapping_add(self.cpu as u64);
        if pointer.wrapping_sub(card) < whole { pointer } else { address }
    }

    /// Where the card's bytes for title memory `[at, at + len)` are mapped and how many of them,
    /// if it begins in the part (named by the card's address or by the title's pointer).
    fn place(&self, at: usize, len: usize) -> Option<(usize, usize)> {
        let from = [at.wrapping_sub(self.card), at.wrapping_sub(self.cpu)].into_iter().find(|&o| o < self.part)?;
        Some((self.cpu + from, len.min(self.part - from)))
    }
}

/// [`Split`], in words that [`offset_in_heap`] reads too: `CPU` is stored last and 0 while there
/// is no split.
static CPU: AtomicUsize = AtomicUsize::new(0);
static CARD: AtomicUsize = AtomicUsize::new(0);
static PART: AtomicUsize = AtomicUsize::new(0);
static WHOLE: AtomicUsize = AtomicUsize::new(0);
/// Where the title keeps the card's address of the heap ([`card_kept_at`]).
static CARD_KEPT_AT: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn now() -> Option<Split> {
    let cpu = CPU.load(Acquire);
    (cpu != 0).then(|| Split {
        cpu,
        card: CARD.load(Relaxed),
        part: PART.load(Relaxed),
        whole: WHOLE.load(Relaxed),
    })
}

/// Whether the heap is split.
pub fn on() -> bool {
    CPU.load(Relaxed) != 0
}

/// The title's variable that holds the card's address of the heap: what [`offset_in_heap`]
/// counts from. Told before that function can be reached.
pub fn card_kept_at(address: usize) {
    CARD_KEPT_AT.store(address, Release);
}

/// The heap `[card, card + whole)` is laid out and nothing is written into it yet: the title is
/// to write its first `part` bytes in place. The processor's address of the first, or why not.
/// (Once: on the thread that sets the renderer up.)
pub fn begin(card: usize, part: usize, whole: usize) -> Result<usize, &'static str> {
    if !asked() {
        return Err("it is not asked for");
    }
    if on() {
        return Err("the heap is split already");
    }
    if part == 0 || part > whole || !card.is_multiple_of(GRANULE) || !part.is_multiple_of(GRANULE) {
        return Err("the parts are not what they were read to be");
    }
    let cpu = crate::heapfeed::mapping(card, whole)?;
    // (The title aligns by the pointer in places and by the offset in others.)
    if !cpu.is_multiple_of(GRANULE) {
        return Err("the card buffer is not mapped on 64 KiB");
    }
    if cpu < card + whole && card < cpu + whole {
        return Err("the card buffer is mapped over the heap's own addresses");
    }
    CARD.store(card, Relaxed);
    WHOLE.store(whole, Relaxed);
    PART.store(part, Relaxed);
    CPU.store(cpu, Release);
    Ok(cpu)
}

const GRANULE: usize = 64 << 10;

/// `heap_offset(pointer) -> pointer - processor's first address`, in the title's place: from the
/// mapping for a pointer into it, from the card's address for any other ([`Split::offset`]).
/// The title's function changes `rax` and the flags alone, and so does this one: its 82 callers
/// were compiled together with it. Without a split `PART` is 0 and every pointer is counted from
/// the card's address, which is what the title does.
#[unsafe(naked)]
pub extern "system" fn offset_in_heap(_pointer: usize) -> usize {
    core::arch::naked_asm!(
        "mov rax, rcx",
        "sub rax, [rip + {cpu}]",
        "cmp rax, [rip + {part}]",
        "jb 2f",
        "mov rax, [rip + {kept}]",
        "mov rax, [rax]",
        "neg rax",
        "add rax, rcx",
        "2:",
        "ret",
        cpu = sym CPU,
        part = sym PART,
        kept = sym CARD_KEPT_AT,
    )
}

/// The same for a detour of ours, with the card's address the title keeps.
pub fn offset(pointer: usize, card: usize) -> usize {
    now().map_or_else(|| pointer.wrapping_sub(card), |s| s.offset(pointer))
}

/// What of the device's calls an address came with ([`title_address`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Constants,
    Placed,
    Root,
    Vertices,
    Indices,
    Structure,
    /// A search for the copy of title memory: an address that no call above turned back.
    Search,
}

const BY: [&str; 7] = [
    "constant views",
    "views of placed memory",
    "root views",
    "vertex buffers",
    "index buffers",
    "inputs of ray tracing structures",
    "searches",
];
static TURNED: [AtomicU64; BY.len()] = [const { AtomicU64::new(0) }; BY.len()];

/// The card's address of what the title names by `address`: another one only where the title
/// handed its own pointer into the part it writes in place.
#[inline]
pub(crate) fn title_address(address: u64, by: By) -> u64 {
    let cpu = CPU.load(Relaxed) as u64;
    if cpu == 0 || address.wrapping_sub(cpu) >= PART.load(Relaxed) as u64 {
        return address;
    }
    TURNED[by as usize].fetch_add(1, Relaxed);
    now().and_then(|s| s.turned(address)).unwrap_or(address)
}

/// Whether a search is made with an address that should have been turned back before it came
/// here (counted, the first of each asker said): such a search finds nothing.
#[inline]
#[track_caller]
pub(crate) fn unturned(address: u64) -> bool {
    let cpu = CPU.load(Relaxed) as u64;
    if cpu == 0 || address.wrapping_sub(cpu) >= PART.load(Relaxed) as u64 {
        return false;
    }
    let who = Location::caller();
    TURNED[By::Search as usize].fetch_add(1, Relaxed);
    static SAID: Mutex<Vec<&'static Location<'static>>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() < 32 && !said.contains(&who) {
        said.push(who);
        tracing::warn!(
            "graphics heap split: {who} looks for the copy of {address:#x}, the title's pointer into the part it writes in \
             place, which no call turned back into the card's address: it finds none"
        );
    }
    true
}

/// Title memory's address of what lies at the title's pointer `at`: `at` itself, but for a
/// pointer into the part it writes in place.
pub(crate) fn in_title(at: usize) -> usize {
    now().and_then(|s| s.turned(at as u64)).map_or(at, |a| a as usize)
}

/// [`Split::indirect`], for the address of an `ExecuteIndirect`'s arguments.
pub(crate) fn indirect(address: u64) -> u64 {
    now().map_or(address, |s| s.indirect(address))
}

/// Whether the bytes of title memory `[at, at + len)` begin in the part that lies on the card
/// alone.
#[inline]
pub(crate) fn holds(at: u64, len: u64) -> bool {
    len != 0 && now().is_some_and(|s| s.place(at as usize, 1).is_some())
}

/// Announcements of bytes the title wrote in place, by `crate::heapfeed::Event`: how many, and
/// their bytes, which are not written a second time.
static SPARED: [[AtomicU64; 2]; crate::heapfeed::EVENTS] = [const { [const { AtomicU64::new(0) }; 2] }; crate::heapfeed::EVENTS];
/// Announcements that name the part by title memory's address, though the title has none of its
/// pointers there any more.
static OLD_PLACE: AtomicU64 = AtomicU64::new(0);

/// The title says `[address, address + len)` is written. True where that is the part it writes
/// in place: the bytes are the card's already, once this thread's stores have left it.
pub(crate) fn in_place(address: usize, len: usize, event: crate::heapfeed::Event) -> bool {
    let Some(s) = now() else { return false };
    if address.wrapping_sub(s.cpu) < s.part {
        let [n, bytes] = &SPARED[event as usize];
        n.fetch_add(1, Relaxed);
        bytes.fetch_add(len as u64, Relaxed);
        crate::heapfeed::store_fence();
        return true;
    }
    if event != crate::heapfeed::Event::Layer && address.wrapping_sub(s.card) < s.part {
        OLD_PLACE.fetch_add(1, Relaxed);
    }
    false
}

/// Reads of the card's part by the layer: how many, their bytes and nanoseconds.
static READS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// And who read, how often and how much.
static READERS: Mutex<Vec<(&'static Location<'static>, u64, u64)>> = Mutex::new(Vec::new());

/// Reads title memory `[src, src + len)` into `dst` as far as it lies in the part on the card,
/// from there: how many bytes from the beginning were read (0: `src` is not in the part, all is
/// left to the caller). `dst` is writable memory of `len` bytes apart from the source.
#[inline]
#[track_caller]
pub(crate) fn read(src: *const u8, dst: *mut u8, len: usize) -> usize {
    if CPU.load(Relaxed) == 0 {
        return 0;
    }
    let Some((from, n)) = now().and_then(|s| s.place(src as usize, len)) else { return 0 };
    let began = std::time::Instant::now();
    // SAFETY: `[from, from + n)` lies in the card buffer's mapping, which is never undone
    // (`crate::heapfeed`), and which begins and ends on 64 KiB; `dst` is the caller's.
    unsafe { copy_from_card(from as *const u8, dst, n) };
    let [reads, bytes, ns] = &READS;
    reads.fetch_add(1, Relaxed);
    bytes.fetch_add(n as u64, Relaxed);
    ns.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
    let who = Location::caller();
    let mut readers = READERS.lock().unwrap_or_else(|e| e.into_inner());
    match readers.iter_mut().find(|r| r.0 == who) {
        Some(r) => (r.1, r.2) = (r.1 + 1, r.2 + n as u64),
        None => readers.push((who, 1, n as u64)),
    }
    n
}

/// Copies from write-combined memory: whole lines of 64 bytes by the loads made for it, where
/// the processor has them. (An ordinary load goes to the card once for 16 bytes at most.)
///
/// # Safety
/// Every line of 64 bytes that `[src, src + len)` touches is readable; `dst` is writable for
/// `len` bytes and apart from it.
unsafe fn copy_from_card(src: *const u8, dst: *mut u8, len: usize) {
    if is_x86_feature_detected!("sse4.1") {
        // SAFETY: the caller's, and the processor has the loads.
        unsafe { by_lines(src, dst, len) }
    } else {
        // SAFETY: the caller's.
        unsafe { std::ptr::copy_nonoverlapping(src, dst, len) }
    }
}

/// # Safety
/// As [`copy_from_card`]'s.
#[target_feature(enable = "sse4.1")]
unsafe fn by_lines(src: *const u8, dst: *mut u8, len: usize) {
    use std::arch::x86_64::{__m128i, _mm_mfence, _mm_store_si128, _mm_stream_load_si128};
    const LINE: usize = 64;
    #[repr(C, align(64))]
    struct Line([u8; LINE]);
    let (from, end) = (src as usize, src as usize + len);
    let mut held = Line([0; LINE]);
    let mut line = from & !(LINE - 1);
    // SAFETY: each load takes 16 bytes on 16 out of a line the range touches, each store puts
    // them into `held`, and `[a, b)` is what of the line lies in the range.
    unsafe {
        // (What such a load brought before may be kept beside the caches: not this one's bytes.)
        _mm_mfence();
        while line < end {
            for part in (0..LINE).step_by(size_of::<__m128i>()) {
                _mm_store_si128(
                    held.0.as_mut_ptr().add(part).cast(),
                    _mm_stream_load_si128((line + part) as *const __m128i),
                );
            }
            let (a, b) = (from.max(line), end.min(line + LINE));
            std::ptr::copy_nonoverlapping(held.0.as_ptr().add(a - line), dst.add(a - from), b - a);
            line += LINE;
        }
        _mm_mfence();
    }
}

/// The least time between two lines.
const EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// For the frame line (`crate::heapfeed::line`): what the split saved and what it cost, a frame,
/// every five seconds.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    /// The frames since the last line, and when that was.
    static SINCE: Mutex<(f64, Option<std::time::Instant>)> = Mutex::new((0.0, None));
    let frames = {
        let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        since.0 += frames;
        if since.1.is_some_and(|t| t.elapsed() < EVERY) || since.0 <= 0.0 {
            return;
        }
        since.1 = Some(std::time::Instant::now());
        std::mem::take(&mut since.0)
    };
    let take = |c: &AtomicU64| c.swap(0, Relaxed) as f64 / frames;
    let spared: Vec<[f64; 2]> = SPARED.iter().map(|[n, b]| [take(n), take(b) / 1e6]).collect();
    let [n, mb] = spared.iter().fold([0.0, 0.0], |[n, b], s| [n + s[0], b + s[1]]);
    use crate::heapfeed::Event;
    let of = |e: Event| format!("{:.1} ({:.2} MB)", spared[e as usize][0], spared[e as usize][1]);
    let old = OLD_PLACE.swap(0, Relaxed);
    let [reads, bytes, ns] = READS.each_ref().map(take);
    let mut readers = std::mem::take(&mut *READERS.lock().unwrap_or_else(|e| e.into_inner()));
    readers.sort_unstable_by_key(|r| std::cmp::Reverse(r.2));
    let who: Vec<String> = readers
        .iter()
        .take(8)
        .map(|(l, n, b)| format!("{}:{} {:.1} ({:.0} B)", l.file().rsplit(['/', '\\']).next().unwrap_or("?"), l.line(), *n as f64 / frames, *b as f64 / frames))
        .collect();
    let turned: Vec<String> = BY
        .iter()
        .zip(&TURNED)
        .take(By::Search as usize)
        .map(|(name, c)| format!("{name} {:.1}", take(c)))
        .collect();
    let lost = TURNED[By::Search as usize].swap(0, Relaxed);
    tracing::info!(
        "graphics heap split (LARP_HEAP_SPLIT), per frame: not written a second time {mb:.2} MB in {n:.0} announcements \
         (per-frame pages {}, kept pages at a kick {}, retired pages {}, materials {}, records {}, instance lists {}); read by \
         the layer from the card's part {reads:.1} times, {bytes:.0} bytes, {:.1} us ({}); the title's own pointers turned back \
         into the card's addresses: {}; since the last line, both must be 0: announcements of that part at its old address \
         {old}, searches with such a pointer that nothing turned back {lost}",
        of(Event::TransientRelease),
        of(Event::TransientKick),
        of(Event::TransientRetired),
        of(Event::Material),
        of(Event::RecordPool),
        of(Event::InstanceLists),
        ns / 1e3,
        if who.is_empty() { "nobody".to_owned() } else { who.join(", ") },
        turned.join(", "),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Split = Split { cpu: 0x1F5_69A2_0000, card: 0x3D75_0000, part: 0x4A0_0000, whole: 0xAE0_0000 };

    #[test]
    fn a_pointer_into_the_heap_counts_from_where_its_part_lies() {
        // The parts that moved, from the mapping; the third, which did not, from where it was.
        for at in [0, 16, 0x1B0_0000, S.part - 1] {
            assert_eq!(S.offset(S.cpu + at), at);
        }
        for at in [S.part, S.part + 0x40, S.whole - 1] {
            assert_eq!(S.offset(S.card + at), at);
        }
        // A pointer to nothing gives what the title's subtraction gave.
        assert_eq!(S.offset(0), 0usize.wrapping_sub(S.card));
    }

    #[test]
    fn only_pointers_into_the_mapping_are_turned_back() {
        let (cpu, card) = (S.cpu as u64, S.card as u64);
        assert_eq!(S.turned(cpu), Some(card));
        assert_eq!(S.turned(cpu + 0x123_4560), Some(card + 0x123_4560));
        for other in [0, card, card + 5, cpu - 1, cpu + S.part as u64, u64::MAX] {
            assert_eq!(S.turned(other), None, "{other:#x}");
        }
    }

    /// `ExecuteIndirect` names the heap's buffer (at the card's address) and `pointer - cpu`.
    #[test]
    fn the_arguments_of_an_indirect_call_are_found_in_every_part() {
        let named = |pointer: usize| (S.card as u64).wrapping_add((pointer as u64).wrapping_sub(S.cpu as u64));
        for at in [0, 0x20, S.part - 20] {
            assert_eq!(S.indirect(named(S.cpu + at)), (S.card + at) as u64, "moved, {at:#x}");
        }
        for at in [S.part, S.part + 0x1234, S.whole - 20] {
            assert_eq!(S.indirect(named(S.card + at)), (S.card + at) as u64, "not moved, {at:#x}");
        }
        // Arguments in another buffer stay.
        assert_eq!(S.indirect(0x1_8040_0000), 0x1_8040_0000);
        // A mapping below the heap's own address, too.
        let low = Split { cpu: 0x1000_0000, ..S };
        let named = |pointer: usize| (low.card as u64).wrapping_add((pointer as u64).wrapping_sub(low.cpu as u64));
        assert_eq!(low.indirect(named(low.card + low.part)), (low.card + low.part) as u64);
        assert_eq!(low.indirect(named(low.cpu + 64)), low.card as u64 + 64);
    }

    #[test]
    fn title_memory_of_the_part_is_read_where_the_card_has_it() {
        assert_eq!(S.place(S.card + 100, 50), Some((S.cpu + 100, 50)));
        assert_eq!(S.place(S.cpu + 100, 50), Some((S.cpu + 100, 50)));
        // Over the part's end: as far as it goes.
        assert_eq!(S.place(S.card + S.part - 10, 50), Some((S.cpu + S.part - 10, 10)));
        assert_eq!(S.place(S.card + S.part, 50), None);
        assert_eq!(S.place(S.card - 1, 50), None);
    }

    /// Any bytes at any place, and none beside them.
    #[test]
    fn a_copy_by_lines_copies_exactly_the_bytes() {
        #[repr(align(64))]
        struct Memory([u8; 512]);
        let from = Memory(std::array::from_fn(|i| (i * 7 + i / 251) as u8));
        for at in (0..130).chain([191, 192, 193]) {
            for len in [0, 1, 3, 4, 15, 16, 17, 48, 63, 64, 65, 127, 128, 129, 200, 256] {
                let mut to = [0xEEu8; 300];
                // SAFETY: inside both.
                unsafe { copy_from_card(from.0.as_ptr().add(at), to.as_mut_ptr().add(9), len) };
                assert_eq!(to[9..9 + len], from.0[at..at + len], "{at}+{len}");
                assert!(to[..9].iter().chain(&to[9 + len..]).all(|&b| b == 0xEE), "{at}+{len} wrote beside it");
            }
        }
    }

    /// The function in the title's place, on the module's own words: the one test that sets
    /// them (they are the process's).
    #[test]
    fn the_function_in_the_titles_place_counts_as_the_split_does() {
        static KEPT: AtomicUsize = AtomicUsize::new(S.card);
        card_kept_at(KEPT.as_ptr() as usize);
        // Before the split: the title's own subtraction.
        assert_eq!(offset_in_heap(S.card + 0x500), 0x500);
        assert_eq!(offset_in_heap(0), 0usize.wrapping_sub(S.card));
        assert_eq!(offset(S.card + 0x500, S.card), 0x500);
        assert_eq!(title_address(S.cpu as u64, By::Root), S.cpu as u64);
        assert_eq!(read(S.card as *const u8, std::ptr::null_mut(), 0), 0);
        CARD.store(S.card, Relaxed);
        WHOLE.store(S.whole, Relaxed);
        PART.store(S.part, Relaxed);
        CPU.store(S.cpu, Release);
        for pointer in [S.cpu, S.cpu + 0x40, S.cpu + S.part - 1, S.cpu + S.part, S.card, S.card + S.part, S.card + S.whole - 4, 0] {
            assert_eq!(offset_in_heap(pointer), S.offset(pointer), "{pointer:#x}");
            assert_eq!(offset(pointer, S.card), S.offset(pointer), "{pointer:#x}");
        }
        assert_eq!(title_address(S.cpu as u64 + 0x40, By::Root), S.card as u64 + 0x40);
        assert_eq!(title_address(S.card as u64 + 0x40, By::Root), S.card as u64 + 0x40);
        assert!(in_place(S.cpu + 0x100, 256, crate::heapfeed::Event::TransientRelease));
        // The third part's announcements, and a write of ours at the heap's own address, are the
        // feed's to carry out.
        assert!(!in_place(S.card + S.part, 256, crate::heapfeed::Event::WriteBack));
        assert!(!in_place(S.card, 8, crate::heapfeed::Event::Layer));
        assert_eq!(OLD_PLACE.load(Relaxed), 0);
        assert!(!in_place(S.card, 8, crate::heapfeed::Event::Material));
        assert_eq!(OLD_PLACE.load(Relaxed), 1);
        CPU.store(0, Release);
        PART.store(0, Relaxed);
        OLD_PLACE.store(0, Relaxed);
    }
}
