//! The title's alias pool on the host: its resources' host copies share
//! memory where the title has them share physical pages.
//!
//! The title's render targets, the other textures its passes write and its
//! pass-lifetime buffers lie in one reservation, the alias pool, whose
//! address pages show few physical pages: resources whose passes do not
//! overlap are given the same pages.
//! A drive as a Series S had 1,739 MiB of addresses over 360 MiB of pages.
//! A host copy of memory of its own for each resource holds what the
//! addresses come to, not what the pages do: 1,072 MiB for the 530
//! resources used in one run, 1,645 for all 644.
//!
//! Here the pool's resources are placed in one heap, and two of them
//! overlap in it only if the title has them share a physical page. That
//! restriction is what makes the title's own records enough: the title
//! takes a resource into use by a barrier from the undefined layout, with
//! the discard flag or a clear behind it for a texture, and at that barrier
//! puts every resource that shares a page with it back to undefined
//! (`crate::barriers` passes them unchanged), which is what D3D12 asks of
//! resources that share memory. Two resources the title does not have
//! share get no such barriers between them, however far apart their passes
//! are, so they never overlap here. The title's pages cannot be followed
//! page by page: it gives a resource pages that are not next to each
//! other, and a placed resource is one range of its heap. So the layer
//! packs them itself under the restriction, which came to 387 MiB for
//! those 530 resources and 476 for the 644.
//!
//! **The members** are the title's objects at addresses in the pool
//! ([`member`], at `crate::resource` `create_at_address`; [`gone`] at their
//! end). The title places the pool and creates every object of it before
//! any is used, at start-up and again at a frame reset, where it frees the
//! reservation and takes a new one.
//!
//! **The layout** of a reservation is made at the first host copy asked
//! for in it ([`texture`], [`buffer`]): each member's size and alignment
//! from the device, the physical pages under it from `larp_hle`
//! (`crate::regions::pool_pages`), the members packed largest first at the
//! lowest offset where everything they would overlap shares a page with
//! them, and a heap of what that comes to. A host whose heaps hold one kind
//! of resource gets a heap for targets, one for other textures and one for
//! buffers. A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! A placed resource holds its heap (private data), so the heap of a layout
//! the title has replaced goes with the last resource in it. The title
//! releases its members before it places the pool again, but a view slot
//! keeps what it shows until something looks at the slot, and the title need
//! not write it again: so a replaced layout is kept here ([`Replaced`]) while
//! a submission has the slots that still show a resource in its heaps made
//! again from their records (`crate::host` `let_replaced_pools_go`), and
//! until nothing is placed in them.
//!
//! **How much two members overlap.** Two members that share a page of the
//! title's usually share only part of their bytes, and the title reads what
//! it keeps in the rest even across the barrier from the undefined layout.
//! Overlapping them freely on the host wrote over those bytes: bright
//! red, blue and purple outlines along water edges and silhouettes over
//! water (issue #215 / larpcity #1816). So two members overlap on the host
//! by no more than the bytes they share on the title's pages, scaled to
//! their host sizes ([`allowed_overlap`], `LARP_ALIAS_OVERLAP_LIMIT`,
//! default on). The shoreline's RGBA32F target and the R11G11B10 one that
//! shares part of it are kept apart whatever they share: their host layouts
//! are opaque, and matching the title's offsets still left a blue fringe
//! (PR #443, issues #295 / #322; [`is_shoreline_float_pair`]). With
//! `LARP_ALIAS_HDR_APART=1` (default off) every pair of HDR float targets of
//! different formats that share only part of their bytes is kept apart too
//! ([`incompatible_hdr_pair`]), the rule #729 made for the tiled layout.
//! Ported from SHADDER 02ce6d8 (shadder6), there from the authors named at
//! each rule (#215/#1816 hasmangreg and ivorycrayon, #443 rison1337, #729
//! adwen-007).
//!
//! Sharing is for a card that has no room for a host copy each
//! (`crate::cardmem::share_pool`). Where that hangs on what the members
//! come to (`crate::cardmem::share_pool_of`), it is decided for a whole
//! placement at the first host copy asked for in it, so no member of it is
//! made one way and the next another; with room, nothing else here is used.
//!
//! The memory of a texture taken into use holds what the member before it
//! left: `crate::barriers` gives it zeros where the title's shaders may read
//! it unwritten.
//!
//! Lock order: [`STATE`] is taken under a texture's own lock
//! (`crate::resource` `hosted`); a buffer's copy asks for its place with no
//! lock of `crate::shadow`'s held. Under it only the reservations' lock
//! (`crate::regions`) and the card's figures' (`crate::cardmem`) are taken,
//! and `larp_hle`'s table of pages is asked without waiting for it. A place
//! is fixed per member and nothing is reserved by asking: a copy made and
//! let go unused (another thread's was stored first) leaves nothing behind.
//! A submission takes it for its look at the replaced layouts with only its
//! own lock held, and never while it looks at or makes slots.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAGS,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_HEAP_TIER_2, ID3D12Heap,
    ID3D12Resource,
};

const PAGE: usize = 64 << 10;

/// A title object at an address of the pool.
struct Member {
    /// The object (several may be made at one address; the last is the
    /// member).
    object: usize,
    /// The end of its title memory.
    end: usize,
    /// Its host copy's description (a buffer's: its bytes on 64 KiB), and
    /// the formats a texture's host copy is made castable to
    /// (`crate::formatviews::casts_for`).
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
}

/// Where a member's host copy lies.
struct Place {
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
    /// It overlaps another member in the heap ([`overlapped`]).
    overlaps: bool,
}

/// A reservation's layout.
struct Layout {
    range: (usize, usize),
    /// Which placement of the pool it is of
    /// (`crate::regions::pool_placements`).
    placement: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
}

/// A layout the title replaced: it placed the pool again, or freed the
/// reservation. Nothing is placed in its heaps any more.
struct Replaced {
    placement: u64,
    /// Held here so that a resource placed in one is known by it
    /// ([`heap_of`]): no other heap has its address meanwhile.
    heaps: Vec<ID3D12Heap>,
    /// The view slots that let go of a resource in them, the looks made
    /// for such slots, and when the next is due (`crate::host::now_ms`).
    slots: usize,
    looks: u64,
    due: u64,
}

/// A replaced layout's end here ([`State::ended`], [`State::looked`]).
struct Ended {
    layout: Replaced,
    /// How many resources are still placed in its heaps.
    left: usize,
}

/// The looks made for the slots of a replaced layout, the second this long
/// after the first and each later one that much longer after the one before:
/// the last is 45 seconds after the first.
const LOOKS: u64 = 10;
const LOOK_AGAIN_MS: u64 = 1000;

#[derive(Default)]
struct State {
    /// By address.
    members: BTreeMap<usize, Member>,
    layouts: Vec<Layout>,
    replaced: Vec<Replaced>,
    /// Reservations (with their placement) whose members each have memory
    /// of their own: no heap could be made, or the card has room. Not tried
    /// again.
    refused: Vec<(usize, usize, u64)>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

impl State {
    /// The layouts of placements before `placement`, and of reservations
    /// not in `live`, are replaced.
    fn replace(&mut self, placement: u64, live: &[(usize, usize)]) {
        for l in self.layouts.extract_if(.., |l| l.placement < placement || !live.contains(&l.range)) {
            self.replaced.push(Replaced { placement: l.placement, heaps: l.heaps, slots: 0, looks: 0, due: 0 });
        }
    }

    /// Takes the replaced layouts with nothing placed in their heaps
    /// (`left`: how many resources are).
    fn ended(&mut self, left: impl Fn(&Replaced) -> usize) -> Vec<Ended> {
        self.replaced.extract_if(.., |r| left(r) == 0).map(|layout| Ended { layout, left: 0 }).collect()
    }

    /// The slots of replaced layouts were looked for at time `now`, and
    /// `slots` of them let go of resources in a layout's heaps (`None`: that
    /// layout was not looked for). Takes the ones with nothing placed in
    /// their heaps now, and those looked for [`LOOKS`] times.
    fn looked(
        &mut self,
        now: u64,
        slots: impl Fn(&Replaced) -> Option<usize>,
        left: impl Fn(&Replaced) -> usize,
    ) -> Vec<Ended> {
        for r in &mut self.replaced {
            if let Some(slots) = slots(r) {
                r.slots += slots;
                r.looks += 1;
                r.due = now + LOOK_AGAIN_MS * r.looks;
            }
        }
        let mut ended = self.ended(&left);
        ended.extend(self.replaced.extract_if(.., |r| r.looks >= LOOKS).map(|layout| Ended { left: left(&layout), layout }));
        ended
    }

    /// Tells [`replaced_due`] what there is to look at.
    fn publish(&self) {
        OLDEST.store(self.layouts.iter().map(|l| l.placement).min().unwrap_or(u64::MAX), Relaxed);
        DUE.store(self.replaced.iter().map(|r| r.due).min().unwrap_or(u64::MAX), Relaxed);
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// The earliest placement a layout stands for, and when the next look for
/// the slots of a replaced one is due (`u64::MAX`: none): what
/// [`replaced_due`] goes by without the lock.
static OLDEST: AtomicU64 = AtomicU64::new(u64::MAX);
static DUE: AtomicU64 = AtomicU64::new(u64::MAX);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED_TEXTURES: usize = 1;
const PLACED_BUFFERS: usize = 2;
/// A host copy asked for at a pool address that the layout does not have
/// (made after it), and one whose description is not the one laid out.
const LATE: usize = 3;
const UNLIKE: usize = 4;
/// The pages could not be asked without waiting; a heap was refused; a
/// placement was refused (the caller then makes the copy on its own).
const BUSY: usize = 5;
const NO_HEAP: usize = 6;
const REFUSED: usize = 7;
const COUNTS: usize = 8;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// Of the layout made last: members, the bytes of a host copy each, the
/// heaps' bytes.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title made `object`, of host description `desc`, at `[address,
/// end)` (a buffer's: its bytes on 64 KiB): a member, if the address is in
/// the pool.
/// `casts`: the formats a texture's host copy is made castable to.
pub(crate) fn member(
    object: usize,
    address: usize,
    end: usize,
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
) {
    if crate::regions::pool_range_of(address).is_none() {
        return;
    }
    state().get_or_insert_with(State::default).members.insert(
        address,
        Member {
            object,
            end,
            desc,
            casts,
        },
    );
}

/// `object` at `address` ended.
pub(crate) fn gone(object: usize, address: usize) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    if s.members.get(&address).is_some_and(|m| m.object == object) {
        s.members.remove(&address);
    }
}

/// Where the host copy of the texture at `address`, of host description
/// `desc`, is placed: the heap and the offset. `None`: it is made with
/// memory of its own.
/// The `bool`: it overlaps another member there, which [`mark_overlapped`]
/// is to note on the resource made.
pub(crate) fn texture(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64, bool)> {
    let found = place(address, desc);
    if found.is_some() {
        COUNT[PLACED_TEXTURES].fetch_add(1, Relaxed);
    }
    found
}

/// As [`texture`], for the host copy of the buffer at `address` of `size`
/// bytes (on 64 KiB).
pub(crate) fn buffer(address: usize, size: u64) -> Option<(ID3D12Heap, u64)> {
    let found = place(address, &buffer_desc(size));
    if found.is_some() {
        COUNT[PLACED_BUFFERS].fetch_add(1, Relaxed);
    }
    found.map(|(heap, offset, _)| (heap, offset))
}

/// A placement the host refused: the caller made the copy on its own.
pub(crate) fn refused() {
    COUNT[REFUSED].fetch_add(1, Relaxed);
}

/// The private data under which a placed resource holds its heap ([`hold`]).
// {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);

/// Whether host resource `resource` was placed in a pool's heap ([`hold`]):
/// its memory is other members' too, so what it held before the title took
/// it into use again is not what it was left with.
pub(crate) fn pooled(resource: &ID3D12Resource) -> bool {
    let mut size = 0u32;
    // SAFETY: a plain query on a live object; no data is asked for, only its size.
    let asked = unsafe { resource.GetPrivateData(&KEY, &mut size, None) };
    held(&asked, size)
}

/// The private data under which a placed texture notes that it overlaps
/// another member in its heap ([`mark_overlapped`]).
// {3C5A9E17-8B42-4F0D-B6E1-7A2D94C0F538}
const OVERLAPPED: windows::core::GUID = windows::core::GUID::from_u128(0x3c5a9e17_8b42_4f0d_b6e1_7a2d94c0f538);

/// Notes on `resource`, placed in a pool's heap where it overlaps another
/// member ([`texture`]'s `bool`), that it does ([`overlapped`]).
pub(crate) fn mark_overlapped(resource: &ID3D12Resource) {
    let one = 1u8;
    // SAFETY: a plain call on a live object, with one byte of ours to copy.
    let _ = unsafe { resource.SetPrivateData(&OVERLAPPED, 1, Some(std::ptr::from_ref(&one).cast())) };
}

/// Whether `resource` overlaps another member in the pool's heap it was
/// placed in ([`mark_overlapped`]): what the title kept in it may be written
/// over by a member that shares memory with it. Not: no other member's
/// memory is its, as for memory of its own.
pub(crate) fn overlapped(resource: &ID3D12Resource) -> bool {
    let mut size = 0u32;
    // SAFETY: a plain query on a live object; no data is asked for, only its size.
    let asked = unsafe { resource.GetPrivateData(&OVERLAPPED, &mut size, None) };
    held(&asked, size)
}

/// The address of the heap `resource` was made to hold ([`hold`]), if any:
/// to compare with heaps held meanwhile ([`replaced_due`]).
pub(crate) fn heap_of(resource: &ID3D12Resource) -> Option<usize> {
    let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
    let mut size = size_of_val(&raw) as u32;
    // SAFETY: a plain query on a live object, into a place of the size given
    // for the one pointer `hold` keeps there.
    unsafe { resource.GetPrivateData(&KEY, &mut size, Some((&raw mut raw).cast())) }.ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: the host took a reference for the caller with the pointer it
    // gave; it ends here.
    drop(unsafe { <ID3D12Heap as windows::core::Interface>::from_raw(raw) });
    Some(raw as usize)
}

/// The heaps, by address, of the layouts the title has replaced whose slots
/// are to be looked for at time `now` ([`Replaced`]); `None`, at the cost of
/// three loads, while there are none. They stay until [`replaced_looked`]:
/// both are called under the submission lock alone.
pub(crate) fn replaced_due(now: u64) -> Option<Vec<usize>> {
    // A placement of the pool is seen here before anything is placed in it:
    // the old heaps can go before the new ones are made.
    let placement = crate::regions::pool_placements();
    if OLDEST.load(Relaxed) >= placement && DUE.load(Relaxed) > now {
        return None;
    }
    let (ended, heaps) = {
        let mut g = state();
        let s = g.as_mut()?;
        s.replace(placement, &crate::regions::pool_ranges());
        let ended = s.ended(left);
        s.publish();
        (ended, s.replaced.iter().filter(|r| r.due <= now).flat_map(|r| r.heaps.iter().map(raw)).collect::<Vec<_>>())
    };
    ended.into_iter().for_each(Ended::say);
    (!heaps.is_empty()).then_some(heaps)
}

/// The slots that showed resources in `heaps` ([`replaced_due`]'s at `now`)
/// were looked for, and as many as `slots` has for each let go of them. A
/// layout's heaps are let go here with the last resource in them, or after
/// [`LOOKS`] looks: what is placed in them then holds them, as before.
pub(crate) fn replaced_looked(now: u64, heaps: &[usize], slots: &[usize]) {
    let of = |r: &Replaced| {
        let theirs = |heap: usize| r.heaps.iter().any(|own| raw(own) == heap);
        heaps.iter().zip(slots).filter(|&(&heap, _)| theirs(heap)).map(|(_, &n)| n).reduce(|a, b| a + b)
    };
    let ended = {
        let mut g = state();
        let Some(s) = g.as_mut() else { return };
        let ended = s.looked(now, of, left);
        s.publish();
        ended
    };
    ended.into_iter().for_each(Ended::say);
}

fn raw(heap: &ID3D12Heap) -> usize {
    windows::core::Interface::as_raw(heap) as usize
}

/// How many resources are placed in the heaps of `layout`: each holds its
/// heap once ([`hold`]), beside the reference the layout has. (A heap
/// [`place`] gave for a resource not made yet counts as one too.)
fn left(layout: &Replaced) -> usize {
    layout.heaps.iter().map(|heap| crate::host::references(heap).saturating_sub(1) as usize).sum()
}

impl Ended {
    /// Lets the layout's heaps go and says so: the line that tells whether
    /// view slots were what kept them.
    fn say(self) {
        let Replaced { placement, heaps, slots, looks, .. } = self.layout;
        // SAFETY: plain queries of live heaps.
        let bytes: u64 = heaps.iter().map(|heap| unsafe { heap.GetDesc() }.SizeInBytes).sum();
        drop(heaps);
        tracing::info!(
            "alias pool: the title replaced its placement {placement}, {} MB shared: {slots} view slots let go of what they \
             showed there in {looks} look(s), {} resources are still placed in it: {}",
            bytes >> 20,
            self.left,
            if self.left == 0 { "freed" } else { "not freed, they hold it; not looked at again" },
        );
    }
}

/// Whether a size query of private data ([`pooled`]) found some: the runtime
/// answers it with S_OK and the size; an answer of DXGI_ERROR_MORE_DATA (the
/// contract of a buffer too small) with a size is taken as found too, so the
/// answer does not hang on which of the two a runtime gives.
fn held(asked: &windows::core::Result<()>, size: u32) -> bool {
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_MORE_DATA;
    size != 0 && asked.as_ref().map_or_else(|e| e.code() == DXGI_ERROR_MORE_DATA, |()| true)
}

#[cfg(test)]
mod held_tests {
    use super::held;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_MORE_DATA, DXGI_ERROR_NOT_FOUND};

    /// A size query that found data says so by either answer, with a size; none
    /// found (DXGI_ERROR_NOT_FOUND, or no size) is not held.
    #[test]
    fn found_by_either_answer_with_a_size() {
        assert!(held(&Ok(()), 8));
        assert!(held(&Err(DXGI_ERROR_MORE_DATA.into()), 8));
        assert!(!held(&Ok(()), 0));
        assert!(!held(&Err(DXGI_ERROR_MORE_DATA.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 8));
    }
}

#[cfg(test)]
mod replaced_tests {
    use super::*;

    const POOL: (usize, usize) = (0x1000_0000, 0x2000_0000);
    const ELSEWHERE: (usize, usize) = (0x5000_0000, 0x6000_0000);

    /// A state with a layout per (range, placement); no heaps.
    fn laid_out(layouts: &[((usize, usize), u64)]) -> State {
        let layout = |&(range, placement): &_| Layout { range, placement, heaps: Vec::new(), places: HashMap::new() };
        State { layouts: layouts.iter().map(layout).collect(), ..Default::default() }
    }

    fn placements(s: &State) -> (Vec<u64>, Vec<u64>) {
        (s.layouts.iter().map(|l| l.placement).collect(), s.replaced.iter().map(|r| r.placement).collect())
    }

    /// The same range placed again replaces the layout it had; a thread
    /// that comes late with the placement before does not replace the new one.
    #[test]
    fn a_placement_of_the_same_range_replaces_the_layout_before_it() {
        let mut s = laid_out(&[(POOL, 1)]);
        s.replace(1, &[POOL]);
        assert_eq!(placements(&s), (vec![1], vec![]));
        s.replace(2, &[POOL]);
        assert_eq!(placements(&s), (vec![], vec![1]));

        let mut s = laid_out(&[(POOL, 2)]);
        s.replace(1, &[POOL]);
        assert_eq!(placements(&s), (vec![2], vec![]));
        // A reservation the title freed.
        s.replace(2, &[ELSEWHERE]);
        assert_eq!(placements(&s), (vec![], vec![2]));
    }

    /// A replaced layout stays until nothing is placed in its heaps,
    /// whatever becomes of another.
    #[test]
    fn a_replaced_layout_stays_until_nothing_is_placed_in_it() {
        let mut s = laid_out(&[(POOL, 1), (POOL, 2)]);
        s.replace(3, &[POOL]);
        let held = |r: &Replaced| if r.placement == 1 { 3 } else { 0 };
        let ended = s.ended(held);
        assert_eq!(ended.iter().map(|e| (e.layout.placement, e.left)).collect::<Vec<_>>(), [(2, 0)]);
        assert_eq!(placements(&s).1, [1]);

        // Its slots let go of two resources; the third is still there.
        assert!(s.looked(500, |_| Some(2), |_| 1).is_empty());
        assert_eq!((s.replaced[0].slots, s.replaced[0].looks, s.replaced[0].due), (2, 1, 500 + LOOK_AGAIN_MS));
        let ended = s.looked(1500, |_| Some(1), |_| 0);
        assert_eq!(ended.iter().map(|e| (e.left, e.layout.slots, e.layout.looks)).collect::<Vec<_>>(), [(0, 3, 2)]);
        assert_eq!(placements(&s).1, []);
    }

    /// What goes on holding a heap is looked for a number of times, ever
    /// further apart, and the layout is then let go with it; a look for
    /// another layout's slots does not count.
    #[test]
    fn looks_for_a_layout_still_in_use_end() {
        let mut s = laid_out(&[(POOL, 1), (POOL, 2)]);
        s.replace(3, &[POOL]);
        let of_first = |r: &Replaced| (r.placement == 1).then_some(0);
        let mut now = 0;
        for look in 1..LOOKS {
            assert!(s.looked(now, of_first, |_| 1).is_empty(), "look {look}");
            assert_eq!(s.replaced[0].due, now + look * LOOK_AGAIN_MS);
            now = s.replaced[0].due;
        }
        assert_eq!(now, 45_000);
        let ended = s.looked(now, of_first, |_| 1);
        assert_eq!(ended.iter().map(|e| (e.layout.placement, e.layout.looks, e.left)).collect::<Vec<_>>(), [(1, LOOKS, 1)]);
        assert_eq!(placements(&s).1, [2]);
        assert_eq!((s.replaced[0].looks, s.replaced[0].due), (0, 0));
    }
}

/// `resource`, placed in `heap`, holds it until the host destroys it.
/// `false` where it cannot be made to (said once): the caller lets the
/// resource go and makes the copy on its own.
pub(crate) fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap) -> bool {
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the heap and releases it when it destroys the resource.
    match unsafe { resource.SetPrivateDataInterface(&KEY, heap) } {
        Ok(()) => true,
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "alias pool: a resource placed in its heap could not be made to hold the heap: made on its own (said once)"));
            false
        }
    }
}

/// The description of a host buffer of `size` bytes, as
/// `Host::uav_buffer_from` makes it.
pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (
        a.Dimension,
        a.Width,
        a.Height,
        a.DepthOrArraySize,
        a.MipLevels,
        a.Format,
        a.SampleDesc.Count,
        a.SampleDesc.Quality,
        a.Flags,
    ) == (
        b.Dimension,
        b.Width,
        b.Height,
        b.DepthOrArraySize,
        b.MipLevels,
        b.Format,
        b.SampleDesc.Count,
        b.SampleDesc.Quality,
        b.Flags,
    )
}

fn place(address: usize, desc: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64, bool)> {
    let range = crate::regions::pool_range_of(address)?;
    if !crate::cardmem::share_pool() && !crate::cardmem::may_share_by_need() {
        return None;
    }
    let placement = crate::regions::pool_placements();
    let mut g = state();
    let s = g.as_mut()?;
    if !s.layouts.iter().any(|l| l.range == range && l.placement == placement) {
        // The layouts of placements before this one, and of reservations the
        // title freed, are replaced: a submission has their heaps let go.
        let live = crate::regions::pool_ranges();
        s.replace(placement, &live);
        s.publish();
        s.refused.retain(|r| r.2 == placement && live.contains(&(r.0, r.1)));
        if s.refused.contains(&(range.0, range.1, placement)) {
            return None;
        }
        match lay_out(&s.members, range, placement) {
            Ok(layout) => {
                s.layouts.push(layout);
                s.publish();
            }
            Err(Why::Busy) => {
                COUNT[BUSY].fetch_add(1, Relaxed);
                return None;
            }
            Err(why @ (Why::NoHeap | Why::Room)) => {
                COUNT[NO_HEAP].fetch_add(u64::from(matches!(why, Why::NoHeap)), Relaxed);
                s.refused.push((range.0, range.1, placement));
                return None;
            }
        }
    }
    let layout = s
        .layouts
        .iter()
        .find(|l| l.range == range && l.placement == placement)?;
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    Some((layout.heaps[place.heap].clone(), place.offset, place.overlaps))
}

enum Why {
    Busy,
    NoHeap,
    /// The card has room for a host copy each.
    Room,
}

/// Which heap a resource of `desc` goes in on a host whose heaps hold one
/// kind: targets, other textures, buffers.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else if (desc.Flags
        & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL))
        .0
        != 0
    {
        0
    } else {
        1
    }
}

/// The layout of reservation `range`, the pool's `placement`th, for
/// `members` (module comment).
fn lay_out(
    members: &BTreeMap<usize, Member>,
    range: (usize, usize),
    placement: u64,
) -> Result<Layout, Why> {
    let host = crate::host::host().ok_or(Why::NoHeap)?;
    let pages = crate::regions::pool_pages(range.0, range.1).ok_or(Why::Busy)?;
    // (The pages come in address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..]
            .iter()
            .take_while(move |p| p.0 < to)
            .map(|p| p.1)
    };
    struct One {
        address: usize,
        desc: D3D12_RESOURCE_DESC,
        size: u64,
        alignment: u64,
        heap: usize,
        /// Its bytes of title memory, and of each of its pages its bytes there
        /// (the page, from, to), for the bytes two members share (#1816).
        bytes: u64,
        spans: Vec<([usize; 2], usize, usize)>,
    }
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: a plain query into a structure of the size given.
    let one_heap = unsafe {
        host.device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&raw mut options).cast(),
            size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .is_ok()
        && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let mut ones: Vec<One> = Vec::new();
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (&address, m) in members.range(range.0..range.1) {
        // One the title gave no pages has no memory of the pool's.
        if under(address, m.end).next().is_none() {
            continue;
        }
        let (size, alignment) = if m.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            (m.desc.Width.next_multiple_of(PAGE as u64), PAGE as u64)
        } else {
            // SAFETY: a plain query on a live device.
            let info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
            if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
                continue;
            }
            // What it takes made castable, where the host says: no less
            // than that.
            let castable = castable_info(host, &m.desc, &m.casts);
            (
                info.SizeInBytes.max(castable.map_or(0, |c| c.0)),
                info.Alignment
                    .max(castable.map_or(0, |c| c.1))
                    .max(PAGE as u64),
            )
        };
        let mut spans = Vec::new();
        for (page_at, page) in pages_at(&pages, address, m.end) {
            by_page.entry(page).or_default().push(ones.len());
            spans.push((page, address.max(page_at) - page_at, m.end.min(page_at + PAGE) - page_at));
        }
        ones.push(One {
            address,
            desc: m.desc,
            size,
            alignment,
            heap: if one_heap { 0 } else { kind(&m.desc) },
            bytes: (m.end - address) as u64,
            spans,
        });
    }
    let own: u64 = ones.iter().map(|o| o.size).sum();
    // The figure [`crate::cardmem::share_pool_of`] goes by, for every run:
    // read once, so the line states the budget the decision was made on.
    let budget = crate::cardmem::figures().map(|f| f.budget);
    let said = format!(
        "alias pool: {} members, {} MB with memory of their own each ({}% of the card's budget of {} MB)",
        ones.len(),
        own >> 20,
        (u128::from(own) * 100).checked_div(u128::from(budget.unwrap_or(0))).unwrap_or(0),
        budget.unwrap_or(0) >> 20,
    );
    let Some(why) = crate::cardmem::share_pool_of(own, budget) else {
        tracing::info!("{said}: not shared, the card has room for it");
        return Err(Why::Room);
    };
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                shares[i][j] = i != j;
            }
        }
    }
    // The bytes each two members share on the title's pages (module
    // comment, "How much two members overlap"; #1816).
    let mut common = vec![vec![0u64; ones.len()]; ones.len()];
    {
        let mut on_page: HashMap<[usize; 2], Vec<(usize, usize, usize)>> = HashMap::new();
        for (i, one) in ones.iter().enumerate() {
            for &(page, from, to) in &one.spans {
                on_page.entry(page).or_default().push((i, from, to));
            }
        }
        for there in on_page.values() {
            for &(i, a0, a1) in there {
                for &(j, b0, b1) in there {
                    if i != j && a1.min(b1) > a0.max(b0) {
                        common[i][j] += (a1.min(b1) - a0.max(b0)) as u64;
                    }
                }
            }
        }
    }
    // Pairs kept apart whatever they share (#443; #729 with
    // `LARP_ALIAS_HDR_APART=1`).
    let hdr_apart = alias_hdr_apart();
    let mut apart = 0usize;
    for i in 0..ones.len() {
        for j in (i + 1)..ones.len() {
            let (a, b) = (&ones[i], &ones[j]);
            if shares[i][j] && keep_apart((&a.desc, a.bytes), (&b.desc, b.bytes), common[i][j], hdr_apart) {
                shares[i][j] = false;
                shares[j][i] = false;
                apart += 1;
            }
        }
    }
    let limit = alias_overlap_limit();
    let heaps_n = if one_heap { 1 } else { 3 };
    let packed: Vec<Packed> = ones
        .iter()
        .map(|o| Packed { size: o.size, alignment: o.alignment, heap: o.heap, address: o.address })
        .collect();
    let (offsets, placed) = pack(&packed, heaps_n, |i, j, overlap| {
        shares[i][j]
            && (!limit
                || overlap <= allowed_overlap(common[i][j], ones[i].bytes, ones[i].size, ones[j].bytes, ones[j].size))
    });
    let flags: [D3D12_HEAP_FLAGS; 3] = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 3]
    } else {
        [
            D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
            D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
            D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        ]
    };
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut held = 0u64;
    for (n, there) in placed.iter().enumerate() {
        let top = there
            .iter()
            .map(|p| p.1)
            .max()
            .unwrap_or(0)
            .max(PAGE as u64)
            .next_multiple_of(PAGE as u64);
        let alignment = there
            .iter()
            .map(|p| ones[p.2].alignment)
            .max()
            .unwrap_or(PAGE as u64);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: top.next_multiple_of(alignment),
            Properties: D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            Alignment: alignment,
            Flags: flags[n],
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
        let Some(heap) = made.as_ref().ok().and(heap) else {
            tracing::warn!(
                error = ?made.err(),
                bytes = desc.SizeInBytes,
                "alias pool: no heap for its host copies: each gets memory of its own"
            );
            return Err(Why::NoHeap);
        };
        crate::hostmem::heap(crate::hostmem::Pool::AliasPool, &heap);
        crate::host::name(&heap, || {
            format!(
                "the alias pool {:#x}+{:#x}, heap {n}",
                range.0,
                range.1 - range.0
            )
        });
        held += desc.SizeInBytes;
        heaps.push(heap);
    }
    COUNT[LAID_OUT].fetch_add(1, Relaxed);
    LAST[0].store(ones.len() as u64, Relaxed);
    LAST[1].store(own, Relaxed);
    LAST[2].store(held, Relaxed);
    tracing::info!(
        "{said}: shared in {} MB of {} heap(s), {why}; members overlap only where the title has them share a page{}; \
         {apart} pairs that share one kept apart (the shoreline's float pair{})",
        held >> 20,
        heaps.len(),
        if limit { ", by no more than the bytes they share there" } else { "" },
        if hdr_apart { ", HDR float pairs of two formats" } else { "" },
    );
    // Which members overlap another in their heap: the others' memory is
    // theirs alone, as a copy of memory of its own.
    let mut overlaps = vec![false; ones.len()];
    for there in &placed {
        for &(from, to, i) in there {
            overlaps[i] = there.iter().any(|&(f, t, j)| j != i && f < to && from < t);
        }
    }
    let places = ones
        .iter()
        .enumerate()
        .map(|(i, o)| {
            (
                o.address,
                Place {
                    heap: o.heap,
                    offset: offsets[i],
                    desc: o.desc,
                    overlaps: overlaps[i],
                },
            )
        })
        .collect();
    Ok(Layout {
        range,
        placement,
        heaps,
        places,
    })
}

/// The title's pages in `[from, to)` (`pages`, in address order): each
/// page's address and the page.
fn pages_at(pages: &[(usize, [usize; 2])], from: usize, to: usize) -> impl Iterator<Item = (usize, [usize; 2])> + '_ {
    let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
    pages[first..].iter().take_while(move |p| p.0 < to).copied()
}

/// A member as [`pack`] lays it out.
struct Packed {
    size: u64,
    alignment: u64,
    heap: usize,
    address: usize,
}

/// The offsets of `ones` in `heaps_n` heaps, and each heap's members (from,
/// to, member): largest first, each at the lowest offset (0, or the end of
/// one placed) where every member placed that it would overlap, by the
/// bytes given, `may_overlap` it (sharing a page with it, by no more than
/// [`allowed_overlap`]).
fn pack(
    ones: &[Packed],
    heaps_n: usize,
    may_overlap: impl Fn(usize, usize, u64) -> bool,
) -> (Vec<u64>, Vec<Vec<(u64, u64, usize)>>) {
    let mut order: Vec<usize> = (0..ones.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(ones[i].size), ones[i].address));
    let mut placed: Vec<Vec<(u64, u64, usize)>> = vec![Vec::new(); heaps_n];
    let mut ends: Vec<Vec<u64>> = vec![vec![0]; heaps_n];
    let mut offsets = vec![0u64; ones.len()];
    for &i in &order {
        let one = &ones[i];
        let there = &mut placed[one.heap];
        let at = ends[one.heap]
            .iter()
            .map(|&end| end.next_multiple_of(one.alignment))
            .find(|&at| {
                there.iter().all(|&(from, to, j)| {
                    to <= at || from >= at + one.size || may_overlap(i, j, to.min(at + one.size) - from.max(at))
                })
            })
            .unwrap_or(0);
        offsets[i] = at;
        there.push((at, at + one.size, i));
        let end = at + one.size;
        let ends = &mut ends[one.heap];
        if let Err(spot) = ends.binary_search(&end) {
            ends.insert(spot, end);
        }
    }
    (offsets, placed)
}

/// The most two members that share `common` bytes of the title's pages may
/// overlap on the host: those bytes scaled to each one's host size (of
/// `size` for `bytes` of title memory), the smaller (#215 / larpcity #1816).
fn allowed_overlap(common: u64, bytes_a: u64, size_a: u64, bytes_b: u64, size_b: u64) -> u64 {
    let scaled = |bytes: u64, size: u64| (common.min(bytes) as u128 * size as u128 / bytes.max(1) as u128) as u64;
    scaled(bytes_a, size_a).min(scaled(bytes_b, size_b))
}

/// Whether two members that share `common` bytes are kept apart whatever
/// they share: the shoreline's float pair where they share only part
/// (#443), and with `hdr` any HDR float pair of two formats that does
/// (#729).
fn keep_apart(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    common: u64,
    hdr: bool,
) -> bool {
    (is_shoreline_float_pair(a, b) && (common < bytes_a || common < bytes_b))
        || (hdr && incompatible_hdr_pair((a, bytes_a), (b, bytes_b), common))
}

/// The shoreline pass's RGBA32F UAV (written by 691c456b95e4519f, sampled
/// by ee153b918d4ef2c9) and the R11G11B10_FLOAT target and UAV that shares
/// part of it on the console (PR #443, rison1337; issues #295 / #322).
fn is_shoreline_float_pair(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT};
    let (storage, target) = match (a.Format, b.Format) {
        (DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R11G11B10_FLOAT) => (a, b),
        (DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT) => (b, a),
        _ => return false,
    };
    storage.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && target.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && storage.Flags == D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        && target.Flags == (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
}

/// Two 2D HDR float targets (R11G11B10, RGBA16F, RGBA32F, written as a
/// target or a UAV) of different formats that share only part of their
/// bytes: cross-format writes through shared memory left bright fringes on
/// foliage and water in the tiled layout (#729, adwen-007).
fn incompatible_hdr_pair(
    (a, bytes_a): (&D3D12_RESOURCE_DESC, u64),
    (b, bytes_b): (&D3D12_RESOURCE_DESC, u64),
    common: u64,
) -> bool {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT,
    };
    let written = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let hdr = |d: &D3D12_RESOURCE_DESC| {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && (d.Flags & written).0 != 0
            && matches!(
                d.Format,
                DXGI_FORMAT_R11G11B10_FLOAT | DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT
            )
    };
    a.Format != b.Format && hdr(a) && hdr(b) && (bytes_a != bytes_b || common < bytes_a)
}

/// `LARP_ALIAS_OVERLAP_LIMIT`: unset or on, members overlap by no more than
/// the bytes they share (#1816); `0` lets them overlap wholly wherever they
/// share a page, as before. Read once.
fn alias_overlap_limit() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LARP_ALIAS_OVERLAP_LIMIT").is_none_or(|_| larp_core::switch::on("LARP_ALIAS_OVERLAP_LIMIT"))
    })
}

/// `LARP_ALIAS_HDR_APART=1`: HDR float pairs of two formats that share only
/// part of their bytes kept apart (#729's rule, made for the tiled layout).
/// Off by default. Read once.
fn alias_hdr_apart() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_ALIAS_HDR_APART"))
}

/// The size and alignment of a texture of `desc` made castable to `casts`,
/// where there are any and the host has the call that says.
fn castable_info(
    host: &crate::host::Host,
    desc: &D3D12_RESOURCE_DESC,
    casts: &[u32],
) -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_MIP_REGION, D3D12_RESOURCE_DESC1, ID3D12Device12,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::Interface;
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = host.device.cast().ok()?;
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    };
    let formats: Vec<DXGI_FORMAT> = casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect();
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info =
        unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0)
        .then_some((info.SizeInBytes, info.Alignment))
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let members = state().as_ref().map_or(0, |s| s.members.len());
    tracing::debug!(
        "memory of the alias pool, shared on the host (on: {}): {members} title objects in it now; layouts made {}, the last \
         of {} members, {} MB with memory of its own each, {} MB in its heaps; host copies placed in a heap since the start: \
         {} textures, {} buffers; made with memory of their own: {} not in the layout (made after it), {} of another \
         description than laid out, {} whose placement the host refused (each expected 0); layouts put off because the \
         pages' table was busy {}, heaps refused {}",
        u8::from(crate::cardmem::share_pool()),
        c[LAID_OUT],
        LAST[0].load(Relaxed),
        LAST[1].load(Relaxed) >> 20,
        LAST[2].load(Relaxed) >> 20,
        c[PLACED_TEXTURES],
        c[PLACED_BUFFERS],
        c[LATE],
        c[UNLIKE],
        c[REFUSED],
        c[BUSY],
        c[NO_HEAP],
    );
}

#[cfg(test)]
mod kind_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAGS,
    };

    fn texture(flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Flags: flags, ..Default::default() }
    }

    /// On a host whose heaps hold one kind, a member with the render target
    /// flag added to its unordered access goes to the targets' heap.
    #[test]
    fn a_member_with_the_render_target_flag_goes_to_the_targets_heap() {
        let unordered = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        assert_eq!(kind(&texture(unordered)), 1);
        assert_eq!(kind(&texture(D3D12_RESOURCE_FLAGS(unordered.0 | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0))), 0);
        assert_eq!(kind(&buffer_desc(1 << 16)), 2);
    }

    /// The pool places a copy only where the description it is asked for has
    /// the flags of the member's, so the flag added to one must be added to
    /// the other.
    #[test]
    fn the_flags_of_a_description_tell_two_members_apart() {
        let unordered = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let flagged = texture(D3D12_RESOURCE_FLAGS(unordered.0 | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0));
        assert!(same(&flagged, &flagged));
        assert!(!same(&flagged, &texture(unordered)));
    }
}

#[cfg(test)]
mod overlap_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    };
    use windows::Win32::Graphics::Dxgi::Common::*;

    const P: u64 = PAGE as u64;

    fn one(size: u64, address: usize) -> Packed {
        Packed { size, alignment: P, heap: 0, address }
    }

    #[test]
    fn allowed_overlap_scales_common_bytes_to_host_sizes() {
        // 1 MiB shared of a 4 MiB member (host 4 MiB) and a 2 MiB one (host
        // 3 MiB): min(1, 1.5) MiB.
        assert_eq!(allowed_overlap(1 << 20, 4 << 20, 4 << 20, 2 << 20, 3 << 20), 1 << 20);
        // Nothing shared: no overlap, however the pages touch.
        assert_eq!(allowed_overlap(0, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 0);
        // All of the smaller shared: at most its host size.
        assert_eq!(allowed_overlap(2 << 20, 4 << 20, 4 << 20, 2 << 20, 2 << 20), 2 << 20);
        // A host copy larger than the title's (depth: 8 bytes for 5) scales up.
        assert_eq!(allowed_overlap(5 << 16, 5 << 16, 8 << 16, 5 << 16, 8 << 16), 8 << 16);
    }

    /// The bytes two members overlap at their offsets.
    fn overlap(offsets: &[u64], sizes: &[u64], i: usize, j: usize) -> u64 {
        let (a0, a1, b0, b1) = (offsets[i], offsets[i] + sizes[i], offsets[j], offsets[j] + sizes[j]);
        a1.min(b1).saturating_sub(a0.max(b0))
    }

    #[test]
    fn the_overlap_limit_bounds_what_sharing_members_overlap() {
        // 0 (8 tiles) shares 2 tiles' bytes with 1 (4 tiles); 2 (4 tiles)
        // shares a page with 0 but no bytes; 3 shares nothing.
        let sizes = [8 * P, 4 * P, 4 * P, 2 * P];
        let ones: Vec<Packed> = sizes.iter().enumerate().map(|(i, &s)| one(s, i)).collect();
        let mut shares = vec![vec![false; 4]; 4];
        let mut common = vec![vec![0u64; 4]; 4];
        for (i, j, c) in [(0, 1, 2 * P), (0, 2, 0)] {
            shares[i][j] = true;
            shares[j][i] = true;
            common[i][j] = c;
            common[j][i] = c;
        }
        let allow = |i: usize, j: usize| allowed_overlap(common[i][j], sizes[i], sizes[i], sizes[j], sizes[j]);
        // Unlimited (before #1816): 1 and 2 both lie wholly over 0.
        let (offsets, _) = pack(&ones, 1, |i, j, _| shares[i][j]);
        assert_eq!(overlap(&offsets, &sizes, 0, 1), 4 * P);
        assert_eq!(overlap(&offsets, &sizes, 0, 2), 4 * P);
        // Limited: by no more than the common bytes.
        let (offsets, placed) = pack(&ones, 1, |i, j, n| shares[i][j] && n <= allow(i, j));
        for i in 0..4 {
            for j in 0..4 {
                if i != j {
                    let n = overlap(&offsets, &sizes, i, j);
                    assert!(n == 0 || (shares[i][j] && n <= allow(i, j)), "{i} and {j} overlap by {n}");
                }
            }
        }
        assert_eq!(overlap(&offsets, &sizes, 0, 2), 0);
        // No more than a copy each.
        let top = placed[0].iter().map(|p| p.1).max().unwrap();
        assert!(top <= sizes.iter().sum::<u64>());
    }

    fn texture(format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Format: format, Flags: flags, ..Default::default() }
    }

    #[test]
    fn the_shoreline_float_pair_is_kept_apart_where_it_shares_part() {
        let storage = texture(DXGI_FORMAT_R32G32B32A32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let target = texture(
            DXGI_FORMAT_R11G11B10_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        );
        let (full, part) = (4 << 20, 960 << 10);
        for hdr in [false, true] {
            assert!(keep_apart((&storage, full), (&target, part), part, hdr));
            assert!(keep_apart((&target, part), (&storage, full), part, hdr));
            // All of both shared: as the title has them.
            assert!(!keep_apart((&storage, full), (&target, full), full, hdr));
        }
        // Another format, or a target not written as one, is not the pair.
        let mask = texture(DXGI_FORMAT_R8_UNORM, target.Flags);
        let sampled = texture(DXGI_FORMAT_R11G11B10_FLOAT, D3D12_RESOURCE_FLAG_NONE);
        assert!(!keep_apart((&storage, full), (&mask, part), part, false));
        assert!(!keep_apart((&storage, full), (&sampled, part), part, false));
    }

    #[test]
    fn hdr_pairs_of_two_formats_are_kept_apart_only_when_asked() {
        let hdr16 = texture(DXGI_FORMAT_R16G16B16A16_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
        let hdr11 = texture(DXGI_FORMAT_R11G11B10_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let (full, part) = (4 << 20, 1 << 20);
        assert!(!keep_apart((&hdr16, full), (&hdr11, part), part, false));
        assert!(keep_apart((&hdr16, full), (&hdr11, part), part, true));
        assert!(keep_apart((&hdr11, full), (&hdr16, full), part, true));
        // Wholly shared, or one format: shared.
        assert!(!keep_apart((&hdr16, full), (&hdr11, full), full, true));
        assert!(!keep_apart((&hdr16, full), (&hdr16, part), part, true));
        // Not HDR, not written, or not 2D: shared.
        let unorm = texture(DXGI_FORMAT_R8G8B8A8_UNORM, hdr11.Flags);
        let sampled = texture(DXGI_FORMAT_R11G11B10_FLOAT, D3D12_RESOURCE_FLAG_NONE);
        let volume = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D, ..hdr11 };
        for other in [unorm, sampled, volume] {
            assert!(!keep_apart((&hdr16, full), (&other, part), part, true));
        }
    }

    #[test]
    fn a_members_pages_are_those_under_its_bytes() {
        let page = |n: usize| (n * PAGE, [1, n]);
        let pages = [page(0), page(1), page(2), page(5)];
        let at = |from: usize, to: usize| pages_at(&pages, from, to).map(|p| p.1[1]).collect::<Vec<_>>();
        assert_eq!(at(PAGE + 16, 2 * PAGE + 1), [1, 2]);
        assert_eq!(at(0, PAGE), [0]);
        assert_eq!(at(3 * PAGE, 5 * PAGE), Vec::<usize>::new());
        assert_eq!(at(3 * PAGE, 6 * PAGE), [5]);
    }
}
