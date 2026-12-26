//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`BLOCK`]
//! bytes in two pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! No heap goes back to the driver when its last texture goes. A heap given
//! back that moment was followed, seconds later, by a read of the title's
//! inside the range given back and a device removal; the title on the
//! console cuts its textures from ranges it owns, where a late read of a
//! texture gone finds old data and never faults. Once a frame the empty
//! heaps of all the pools are held under one ceiling in bytes, which
//! `crate::cardmem` sets by the card's room (`crate::cardmem::spare_bytes`),
//! and those past it go back at once, the one empty the longest first
//! ([`keep_empty`]). Kept heaps are counted with the budget's line.
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! A mip handle's texture (`crate::mips`) is placed in heaps of those alone
//! (two pools: at the default alignment and on 4 KiB). They are the ones
//! the layer may let go when it likes, the kept ones being a cache, and a
//! heap goes back to the system only when it is empty: among the textures
//! the title places and holds, the kept textures left no heap they filled
//! alone (a run of 12-07: 3.6 GB of them over 95 heaps, 16 minutes over the
//! target with nothing to give back).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4,
};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn larp_d3d12ma_create(
        device: *mut c_void,
        adapter: *mut c_void,
        block: u64,
        target_priority: u32,
        heaps: *mut *mut c_void,
    ) -> HRESULT;
    fn larp_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        mip: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn larp_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn larp_d3d12ma_blocks(
        heaps: *mut c_void,
        count: *mut u64,
        bytes: *mut u64,
        mip_count: *mut u64,
        spare: *mut u64,
    );
    fn larp_d3d12ma_heap_of(texture: *mut c_void, heap: *mut *mut c_void, bytes: *mut u64);
    fn larp_d3d12ma_heap_bytes(heap: *mut c_void) -> u64;
    fn larp_d3d12ma_empty_bytes(heaps: *mut c_void) -> u64;
    fn larp_d3d12ma_oldest_empty_ms(heaps: *mut c_void) -> u64;
    fn larp_d3d12ma_keep_empty(heaps: *mut c_void, max_bytes: u64);
    fn larp_d3d12ma_options(flags: u32);
    // LarpCity PR #5691 (VODKA 3fa131b): heap compaction.
    fn larp_d3d12ma_sparse(
        heaps: *mut c_void,
        pools: u32,
        most: u64,
        sparse: *mut u64,
        cap: u64,
        count: *mut u64,
        free: *mut u64,
    );
    fn larp_d3d12ma_relocate(
        heaps: *mut c_void,
        device: *mut c_void,
        old: *mut c_void,
        state: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
    ) -> HRESULT;
    #[cfg(test)]
    fn larp_d3d12ma_info_key_equal(a: *const D3D12_RESOURCE_DESC, b: *const D3D12_RESOURCE_DESC) -> i32;
}

/// `larp_d3d12ma_options`' flags (`d3d12ma/shim.cpp`; VODKA a3afc7a).
const INFO_CACHE: u32 = 1;
const NARROW_SEARCH: u32 = 2;

/// Whether the device's allocation answers for a description are kept
/// (`LARP_TEXTURE_ALLOC_INFO_CACHE`, default on).
fn info_cache() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXTURE_ALLOC_INFO_CACHE", "placed textures' allocation info asked once")
}

/// Whether the allocator's search of a heap looks only where a texture
/// could fit (`LARP_TEXHEAP_FAST_SEARCH`, default on).
fn narrow_search() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXHEAP_FAST_SEARCH", "placed textures' heap search narrowed")
}

fn allocator_flags() -> u32 {
    u32::from(info_cache()) * INFO_CACHE | u32::from(narrow_search()) * NARROW_SEARCH
}

/// The size of a heap of the pools': textures of up to this are cut from
/// such heaps (the allocator's own default size for its heaps).
pub(crate) const BLOCK: u64 = 64 << 20;
/// The heap size where the card's budget allows ([`select_block_size`]):
/// larger heaps spread the driver's heap creation over bursts of streaming
/// (VODKA 88d765f, skuza-oss).
const BLOCK_STREAMING: u64 = 128 << 20;
/// The heap size the allocator was made with ([`block`]).
static CHOSEN_BLOCK: AtomicU64 = AtomicU64::new(BLOCK);

/// The heap size of the pools: [`BLOCK`], or 128 MiB where the budget
/// allowed it when the allocator was made.
pub(crate) fn block() -> u64 {
    CHOSEN_BLOCK.load(Ordering::Relaxed)
}

/// Whether 128 MiB heaps may be chosen (`LARP_TEX_BLOCK_128=1`; default off since
/// 12-15: the smaller heaps hold less empty room, and with the 128 MiB kept-mip
/// ceiling the A/B K0-K3 kept 0.9 GB less on the card at the same fps).
fn streaming_blocks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = matches!(std::env::var("LARP_TEX_BLOCK_128").ok().as_deref().map(str::trim), Some(v) if !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("off"));
        tracing::info!(on, "perf: 128 MiB streamed-texture heaps where the budget allows (LARP_TEX_BLOCK_128, default off)");
        on
    })
}

/// 128 MiB heaps on a card of a budget of 6 GiB or more with 4 GiB under
/// the target free; [`BLOCK`] otherwise and with no figures.
fn select_block_size(figures: Option<crate::cardmem::Figures>, allowed: bool) -> u64 {
    match figures {
        Some(f) if allowed && f.budget >= 6 << 30 && f.target().saturating_sub(f.used) >= 4 << 30 => {
            BLOCK_STREAMING
        }
        _ => BLOCK,
    }
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator(*mut c_void);
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

/// The most bytes of empty heaps a look found since the last line
/// ([`empty_bytes`], [`empty_since_line`]).
static EMPTY_MOST: AtomicU64 = AtomicU64::new(0);
/// The ceiling last said to [`keep_empty`].
static EMPTY_CEILING: AtomicU64 = AtomicU64::new(0);

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    if let Some(made) = ALLOCATOR.get() {
        return made.as_ref();
    }
    // The budget asked before `get_or_init`: `cardmem::look` may reach
    // this module's counts.
    let block = select_block_size(crate::cardmem::figures(), streaming_blocks());
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    let mut allocator = std::ptr::null_mut();
                    // The pool of targets' heaps at the targets' residency priority; the
                    // streamed textures' pools at the default (`crate::residency`, from
                    // larpcity/larp 6308c71 (#1450), GPL-3.0-or-later).
                    let target_priority = crate::residency::for_target_heaps(block);
                    larp_d3d12ma_options(allocator_flags());
                    larp_d3d12ma_create(
                        host.device.as_raw(),
                        adapter.as_raw(),
                        block,
                        target_priority,
                        &mut allocator,
                    )
                    .ok()?;
                    CHOSEN_BLOCK.store(block, Ordering::Relaxed);
                    Ok(Allocator(allocator))
                })()
            };
            match made {
                Ok(allocator) => {
                    tracing::info!(
                        "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB in the \
                         layer's pools, a heap made while the card's budget allows",
                        block >> 20
                    );
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `mip`: a mip handle's texture (`crate::mips`), placed in
/// heaps of those alone, so that the kept ones, a cache, fill heaps that
/// nothing the title holds keeps (`d3d12ma/shim.cpp`). `None`, said once,
/// if the allocator or the host refuses it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    mip: bool,
) -> Option<(ID3D12Resource, u64)> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let grow = crate::cardmem::may_grow(block());
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        larp_d3d12ma_texture(
            allocator.0,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            mip.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some((unsafe { ID3D12Resource::from_raw(texture) }, bytes))
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { larp_d3d12ma_bytes(allocator.0, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, the bytes of all the
/// allocator's heaps (the rest are heaps of one texture), and the count of
/// the heaps of mip handles' textures, and how many of the pools' heaps are
/// empty and kept (larpcity/larp #4256); `None` before the first texture. A
/// pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 5]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut all, mut taken, mut mip, mut spare) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        larp_d3d12ma_blocks(allocator.0, &mut count, &mut pooled, &mut mip, &mut spare);
        larp_d3d12ma_bytes(allocator.0, &mut all, &mut taken);
    }
    Some([count, pooled, all, mip, spare])
}

/// Where a texture of the allocator's lies: the heap of its piece (an
/// identity only) and the piece's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lies {
    /// In a heap of the pools, shared with other pieces.
    Shared { heap: usize, bytes: u64 },
    /// In a heap of its own (larger than a pool's heap): letting it go gives
    /// its bytes back.
    Own { bytes: u64 },
}

/// Where `texture` lies; `None`: not a texture of the allocator's.
pub(crate) fn lies(texture: &ID3D12Resource) -> Option<Lies> {
    let (mut heap, mut bytes) = (std::ptr::null_mut(), 0u64);
    // SAFETY: a live texture; the shim reads its private data and releases
    // what it got; the out pointers are ours.
    unsafe { larp_d3d12ma_heap_of(texture.as_raw(), &mut heap, &mut bytes) };
    match (heap.is_null(), bytes) {
        (_, 0) => None,
        (true, bytes) => Some(Lies::Own { bytes }),
        (false, bytes) => Some(Lies::Shared {
            heap: heap as usize,
            bytes,
        }),
    }
}

/// The bytes of the pieces taken in `heap` now (a heap of [`Lies::Shared`]).
pub(crate) fn heap_bytes(heap: usize) -> u64 {
    // SAFETY: the shim only looks the pointer up in its own map.
    unsafe { larp_d3d12ma_heap_bytes(heap as *mut c_void) }
}

/// The bytes of the pools' empty heaps together, 0 before the first
/// texture. A count the pools keep as heaps empty and fill, not a pass over
/// the heaps: said once a frame.
pub(crate) fn empty_bytes() -> u64 {
    let Some(allocator) = ALLOCATOR.get().and_then(Option::as_ref) else {
        return 0;
    };
    // SAFETY: the allocator is live for the run.
    let empty = unsafe { larp_d3d12ma_empty_bytes(allocator.0) };
    EMPTY_MOST.fetch_max(empty, Ordering::Relaxed);
    empty
}

/// Gives the pools' empty heaps back to the driver until they hold `most`
/// bytes or fewer together, the heap empty the longest first, whichever
/// pool holds it. The ceiling is `crate::cardmem::spare_bytes`'s, said once
/// a frame. The late reads that removed the device came 5.0 s and 5.4 s
/// after the texture went, so the heaps kept are the ones emptied last.
pub(crate) fn keep_empty(most: u64) {
    EMPTY_CEILING.store(most, Ordering::Relaxed);
    let Some(allocator) = ALLOCATOR.get().and_then(Option::as_ref) else {
        return;
    };
    // SAFETY: the allocator is live for the run.
    unsafe { larp_d3d12ma_keep_empty(allocator.0, most) };
}

/// For the budget's line: the most bytes of empty heaps a look found since
/// the last line, the ceiling said last, and how long the heap empty the
/// longest has been empty, in ms; `None` before the first texture. A pass
/// over the heaps: for a line, not a frame.
pub(crate) fn empty_since_line() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    // SAFETY: the allocator is live for the run.
    let oldest = unsafe { larp_d3d12ma_oldest_empty_ms(allocator.0) };
    Some([
        EMPTY_MOST.swap(0, Ordering::Relaxed),
        EMPTY_CEILING.load(Ordering::Relaxed),
        oldest,
    ])
}

/// The heap of the pools `texture` was placed in, as a number (never 0);
/// `None` for a texture with a heap of its own, or one not placed here.
/// (LarpCity PR #5691: heap compaction.)
pub(crate) fn heap_of(texture: &ID3D12Resource) -> Option<u64> {
    match lies(texture)? {
        Lies::Shared { heap, .. } => Some(heap as u64),
        Lies::Own { .. } => None,
    }
}

/// The pools of the mip handles' textures (`d3d12ma/shim.cpp` pools 3 and
/// 4): the only textures the compaction moves (`crate::mips`).
pub(crate) const MIP_POOLS: u32 = 1 << 3 | 1 << 4;

/// The heaps of the pools of `pools` (bit i: pool i; never the targets')
/// that hold at most `most_milli` thousandths of a heap's size, those that
/// hold least first (at most `cap`), and the free bytes of the other heaps
/// of those pools. (LarpCity PR #5691: heap compaction.)
pub(crate) fn sparse(pools: u32, most_milli: u64, cap: usize) -> Option<(Vec<u64>, u64)> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let mut heaps = vec![0u64; cap];
    let (mut count, mut free) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; `heaps` has room for `cap`
    // numbers; the out pointers are ours.
    unsafe {
        larp_d3d12ma_sparse(allocator.0, pools, most_milli, heaps.as_mut_ptr(), cap as u64, &mut count, &mut free)
    };
    heaps.truncate(count as usize);
    Some((heaps, free))
}

/// A texture like `old` (its description, in the copy-destination state),
/// placed in the free space of a heap of its pool that holds at least as
/// much as `old`'s heap: no heap is made for it. `None` where there is no
/// such room, or `old` was not placed in a pool's heap. `old` is left as it
/// is: the caller copies it into the new texture and lets it go, and its
/// heap empties with the last. (LarpCity PR #5691: heap compaction.)
pub(crate) fn relocate(host: &crate::host::Host, old: &ID3D12Resource) -> Option<(ID3D12Resource, u64)> {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COPY_DEST;
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let mut texture = std::ptr::null_mut();
    let mut bytes = 0u64;
    // SAFETY: the allocator, the device and `old` are live; the out
    // pointers are ours.
    let made = unsafe {
        larp_d3d12ma_relocate(
            allocator.0,
            host.device.as_raw(),
            old.as_raw(),
            D3D12_RESOURCE_STATE_COPY_DEST.0,
            &mut texture,
            &mut bytes,
        )
    };
    if made.is_err() || texture.is_null() {
        return None;
    }
    // SAFETY: a reference the call gave us.
    Some((unsafe { ID3D12Resource::from_raw(texture) }, bytes))
}

/// Whether the pools' heaps hold enough free space for their textures to
/// be moved together ([`sparse`], `crate::mips` compaction): `heaps` bytes
/// of heaps, `taken` of them in pieces. Past [`COMPACT_SLACK_BLOCKS`]
/// heaps' worth and a quarter of the heaps, the free space is stranded in
/// heaps that hold a few textures each. With the card past its target
/// (`card_over`), the quarter is not waited for.
/// (LarpCity PR #5691: heap compaction.)
pub(crate) fn compaction_wanted(heaps: u64, taken: u64, block: u64, card_over: bool) -> bool {
    let free = heaps.saturating_sub(taken);
    block != 0 && free >= block * COMPACT_SLACK_BLOCKS && (card_over || free * 4 >= heaps)
}

/// [`compaction_wanted`]'s free space, in heaps. (LarpCity PR #5691.)
const COMPACT_SLACK_BLOCKS: u64 = 3;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn streaming_blocks_require_budget_and_headroom() {
        let card = |budget, used| Some(crate::cardmem::Figures { budget, used, system: 8 << 30 });
        let small = card(5 << 30, 0);
        let roomy = card(7 << 30, 1 << 30);
        assert_eq!(select_block_size(None, true), BLOCK);
        assert_eq!(select_block_size(small, true), BLOCK);
        assert_eq!(select_block_size(roomy, true), BLOCK_STREAMING);
        assert_eq!(select_block_size(roomy, false), BLOCK);
        assert_eq!(select_block_size(card(7 << 30, 3 << 30), true), BLOCK);
        assert_eq!(select_block_size(card(6 << 30, 8 << 30), true), BLOCK);
        assert_eq!(select_block_size(card(14_500 << 20, 3 << 30), true), BLOCK_STREAMING);
    }

    /// The allocation-info cache's key holds every field of a description:
    /// two that differ in any one are two keys (VODKA a3afc7a).
    #[test]
    fn every_field_of_a_description_is_in_its_key() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        let base = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: 512,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 10,
            Format: DXGI_FORMAT_BC7_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let equal = |a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC| {
            // SAFETY: two whole descriptions.
            unsafe { larp_d3d12ma_info_key_equal(a, b) == 1 }
        };
        assert!(equal(&base, &base.clone()));
        let changes: [fn(&mut D3D12_RESOURCE_DESC); 11] = [
            |d| d.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            |d| d.Alignment = 4096,
            |d| d.Width = 1024,
            |d| d.Height = 512,
            |d| d.DepthOrArraySize = 6,
            |d| d.MipLevels = 9,
            |d| d.Format = DXGI_FORMAT_R8G8B8A8_UNORM,
            |d| d.SampleDesc.Count = 4,
            |d| d.SampleDesc.Quality = 1,
            |d| d.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE,
            |d| d.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut other = base;
            change(&mut other);
            assert!(!equal(&base, &other), "field {i}");
        }
    }
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12CreateDevice, ID3D12Device,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

    const TEST_BLOCK: u64 = 8 << 20;

    /// A 1024 by 1024 RGBA texture with `flags`: 4 MB placed, two to a heap
    /// of [`TEST_BLOCK`]. A target goes to the targets' pool, apart from the
    /// others.
    fn texture_of_four_megabytes(flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: 1024,
            Height: 1024,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
        }
    }

    /// A texture of `desc` placed in a heap of the allocator's, which may
    /// make one.
    ///
    /// # Safety
    /// `allocator` is the shim's live `Heaps` over `device`.
    unsafe fn place_texture(
        allocator: *mut c_void,
        device: &ID3D12Device,
        desc: &D3D12_RESOURCE_DESC,
    ) -> ID3D12Resource {
        let mut texture = std::ptr::null_mut();
        let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
        // SAFETY: the caller's word; the out pointers are ours.
        unsafe {
            larp_d3d12ma_texture(
                allocator,
                device.as_raw(),
                desc,
                D3D12_RESOURCE_STATE_COMMON.0,
                1,
                0,
                &mut texture,
                &mut bytes,
                &mut how,
                &mut saved,
            )
            .ok()
            .unwrap();
            assert_eq!(bytes, 4 << 20);
            ID3D12Resource::from_raw(texture)
        }
    }

    /// The pools' heaps and, of them, the empty ones.
    fn heaps_and_empty(allocator: *mut c_void) -> [u64; 2] {
        let (mut count, mut bytes, mut mip, mut spare) = (0u64, 0u64, 0u64, 0u64);
        // SAFETY: the allocator is live; the out pointers are ours.
        unsafe { larp_d3d12ma_blocks(allocator, &mut count, &mut bytes, &mut mip, &mut spare) };
        [count, spare]
    }

    /// How long the heap empty the longest has been empty, in ms.
    fn oldest_empty_ms(allocator: *mut c_void) -> u64 {
        // SAFETY: the allocator is live.
        unsafe { larp_d3d12ma_oldest_empty_ms(allocator) }
    }

    /// Gives back empty heaps down to `most` bytes of them.
    fn keep_empty_in(allocator: *mut c_void, most: u64) {
        // SAFETY: the allocator is live.
        unsafe { larp_d3d12ma_keep_empty(allocator, most) };
    }

    /// A device on the default adapter and the allocator over it, with
    /// heaps of [`TEST_BLOCK`].
    fn device_and_allocator() -> (ID3D12Device, *mut c_void) {
        // SAFETY: plain creation on the default adapter, and the allocator
        // over that device and its adapter; the out pointers are ours and
        // outlive the calls.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let adapter: IDXGIAdapter =
                CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                    .unwrap()
                    .EnumAdapterByLuid(device.GetAdapterLuid())
                    .unwrap();
            let mut allocator = std::ptr::null_mut();
            larp_d3d12ma_create(
                device.as_raw(),
                adapter.as_raw(),
                TEST_BLOCK,
                crate::residency::for_target_heaps(TEST_BLOCK),
                &mut allocator,
            )
            .ok()
            .unwrap();
            (device, allocator)
        }
    }

    /// The allocator on a real device: no heap goes back as it empties, and
    /// a ceiling gives back the heaps empty the longest first, down to it.
    #[test]
    #[ignore = "requires a hardware D3D12 adapter"]
    fn the_heaps_empty_the_longest_go_first_down_to_the_ceiling() {
        let (device, allocator) = device_and_allocator();
        let desc = texture_of_four_megabytes(D3D12_RESOURCE_FLAG_NONE);
        let mut textures: Vec<ID3D12Resource> = (0..6)
            // SAFETY: the allocator is live over `device`.
            .map(|_| unsafe { place_texture(allocator, &device, &desc) })
            .collect();
        assert_eq!(
            heaps_and_empty(allocator),
            [3, 0],
            "six textures of 4 MB in heaps of 8 MB"
        );

        for _ in 0..3 {
            drop(textures.drain(..2));
            std::thread::sleep(Duration::from_millis(300));
        }
        assert_eq!(
            heaps_and_empty(allocator),
            [3, 3],
            "no heap is given back as it empties"
        );
        // SAFETY: the allocator is live.
        assert_eq!(
            unsafe { larp_d3d12ma_empty_bytes(allocator) },
            3 * TEST_BLOCK
        );

        let first = oldest_empty_ms(allocator);
        keep_empty_in(allocator, 3 * TEST_BLOCK);
        assert_eq!(
            heaps_and_empty(allocator),
            [3, 3],
            "at the ceiling, none goes"
        );

        keep_empty_in(allocator, 2 * TEST_BLOCK + TEST_BLOCK / 2);
        let second = oldest_empty_ms(allocator);
        assert_eq!(
            heaps_and_empty(allocator),
            [2, 2],
            "one heap past the ceiling goes"
        );
        assert!(
            second + 200 <= first,
            "the heap emptied first went: the oldest was empty for {first} ms and is now {second} ms"
        );

        keep_empty_in(allocator, TEST_BLOCK);
        let third = oldest_empty_ms(allocator);
        assert_eq!(heaps_and_empty(allocator), [1, 1]);
        assert!(
            third + 200 <= second,
            "the heap emptied second went: {second} ms then {third} ms"
        );

        keep_empty_in(allocator, 0);
        assert_eq!(
            heaps_and_empty(allocator),
            [0, 0],
            "with no ceiling, all go"
        );
        assert_eq!(oldest_empty_ms(allocator), 0);
    }

    /// The ceiling is over the pools together: a heap empty in one pool and
    /// one in another make two heaps against it, and the one empty the
    /// longest goes whichever pool holds it.
    #[test]
    #[ignore = "requires a hardware D3D12 adapter"]
    fn the_ceiling_holds_the_empty_heaps_of_all_the_pools_together() {
        let (device, allocator) = device_and_allocator();
        let target = texture_of_four_megabytes(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
        let plain = texture_of_four_megabytes(D3D12_RESOURCE_FLAG_NONE);
        // SAFETY: the allocator is live over `device`.
        let (in_targets, in_plain) = unsafe {
            (
                place_texture(allocator, &device, &target),
                place_texture(allocator, &device, &plain),
            )
        };
        assert_eq!(heaps_and_empty(allocator), [2, 0], "a heap in each pool");

        drop(in_targets);
        std::thread::sleep(Duration::from_millis(300));
        drop(in_plain);
        assert_eq!(heaps_and_empty(allocator), [2, 2]);

        keep_empty_in(allocator, TEST_BLOCK);
        assert_eq!(
            heaps_and_empty(allocator),
            [1, 1],
            "one empty heap for the pools together, not one for each"
        );
        assert!(
            oldest_empty_ms(allocator) < 200,
            "the heap kept is the one emptied last"
        );

        // SAFETY: as above.
        let again = unsafe { place_texture(allocator, &device, &target) };
        assert_eq!(
            heaps_and_empty(allocator),
            [2, 1],
            "a target makes a heap again: the targets' pool kept none"
        );
        drop(again);
    }
    // LarpCity PR #5691 (VODKA 3fa131b): heap compaction.
    #[test]
    fn compaction_waits_for_stranded_space() {
        const B: u64 = 32 << 20;
        // Full heaps, or one heap's worth free: nothing to gain.
        assert!(!compaction_wanted(20 * B, 20 * B, B, false));
        assert!(!compaction_wanted(20 * B, 19 * B, B, false));
        // 37 heaps holding 16 heaps' worth.
        assert!(compaction_wanted(37 * B, 16 * B, B, false));
        // Three heaps free of forty: under a quarter.
        assert!(!compaction_wanted(40 * B, 37 * B, B, false));
        // No heaps, or an allocator not made.
        assert!(!compaction_wanted(0, 0, B, false));
        assert!(!compaction_wanted(10 * B, 0, 0, false));
    }

    // LarpCity PR #5691 (VODKA 3fa131b): heap compaction.
    #[test]
    fn past_the_cards_target_the_slack_alone_decides() {
        const B: u64 = 32 << 20;
        let (heaps, taken) = (31 * B, 31 * B - (182 << 20));
        assert!(!compaction_wanted(heaps, taken, B, false));
        assert!(compaction_wanted(heaps, taken, B, true));
        assert!(!compaction_wanted(40 * B, 38 * B, B, true));
        assert!(!compaction_wanted(10 * B, 0, 0, true));
    }

    /// The sparse heaps of `allocator`'s first pool (plain textures, not a
    /// mip handle's), at most half full, and the free bytes of the others.
    fn sparse_in(allocator: *mut c_void) -> (Vec<u64>, u64) {
        let mut heaps = [0u64; 8];
        let (mut count, mut free) = (0u64, 0u64);
        // SAFETY: the allocator is live; `heaps` has room for 8.
        unsafe { larp_d3d12ma_sparse(allocator, 1, 500, heaps.as_mut_ptr(), 8, &mut count, &mut free) };
        (heaps[..count as usize].to_vec(), free)
    }

    /// `old` placed again in a fuller heap of its pool, or `None`.
    fn relocate_in(allocator: *mut c_void, device: &ID3D12Device, old: &ID3D12Resource) -> Option<(ID3D12Resource, u64)> {
        let (mut texture, mut bytes) = (std::ptr::null_mut(), 0u64);
        // SAFETY: the allocator is live over `device`; `old` is live; the
        // out pointers are ours.
        let hr = unsafe {
            larp_d3d12ma_relocate(
                allocator,
                device.as_raw(),
                old.as_raw(),
                D3D12_RESOURCE_STATE_COPY_DEST.0,
                &mut texture,
                &mut bytes,
            )
        };
        // SAFETY: a reference the call gave us.
        (hr.is_ok() && !texture.is_null()).then(|| (unsafe { ID3D12Resource::from_raw(texture) }, bytes))
    }

    /// The compaction's shim calls on a real device: the half-full heaps
    /// are found, a texture moves into the free space of the other one (no
    /// heap made), the heap it left empties once the old texture goes, and
    /// targets and a move with no room are refused. (LarpCity PR #5691.)
    #[test]
    #[ignore = "requires a hardware D3D12 adapter"]
    fn a_texture_moves_out_of_a_sparse_heap_into_a_fuller_one() {
        let (device, allocator) = device_and_allocator();
        let desc = texture_of_four_megabytes(D3D12_RESOURCE_FLAG_NONE);
        let mut textures: Vec<ID3D12Resource> = (0..4)
            // SAFETY: the allocator is live over `device`.
            .map(|_| unsafe { place_texture(allocator, &device, &desc) })
            .collect();
        assert_eq!(heaps_and_empty(allocator), [2, 0]);
        let first = heap_of_raw(&textures[0]);
        let other = textures.iter().map(heap_of_raw).find(|&h| h != first).unwrap();
        assert_eq!(sparse_in(allocator), (Vec::new(), 0), "full heaps are no sparse ones");
        // No room anywhere: refused, no heap made.
        assert!(relocate_in(allocator, &device, &textures[0]).is_none());
        assert_eq!(heaps_and_empty(allocator), [2, 0]);

        // One texture of each heap goes: both half full.
        let (mut in_first, mut in_other): (Vec<_>, Vec<_>) =
            textures.drain(..).partition(|t| heap_of_raw(t) == first);
        assert_eq!((in_first.len(), in_other.len()), (2, 2));
        drop((in_first.pop(), in_other.pop()));
        textures = in_first.into_iter().chain(in_other).collect();
        let (found, free) = sparse_in(allocator);
        assert_eq!(found.len(), 2);
        assert_eq!(free, 0);

        let at = textures.iter().position(|t| heap_of_raw(t) == first).unwrap();
        let (moved, bytes) = relocate_in(allocator, &device, &textures[at]).expect("room in the other heap");
        assert_eq!(bytes, 4 << 20);
        assert_eq!(heap_of_raw(&moved), other);
        assert_eq!(heaps_and_empty(allocator), [2, 0], "no heap made for it");
        drop(textures.remove(at));
        assert_eq!(heaps_and_empty(allocator), [2, 1], "the heap it left is empty");
        // SAFETY: the allocator is live.
        assert_eq!(unsafe { larp_d3d12ma_heap_bytes(other as *mut c_void) }, 8 << 20);

        // A target is never moved.
        let target = texture_of_four_megabytes(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET);
        // SAFETY: the allocator is live over `device`.
        let target = unsafe { place_texture(allocator, &device, &target) };
        assert!(relocate_in(allocator, &device, &target).is_none());
        drop((moved, textures, target));
        keep_empty_in(allocator, 0);
    }

    /// The heap `texture`'s piece lies in, as a number (0: none).
    fn heap_of_raw(texture: &ID3D12Resource) -> u64 {
        match lies(texture) {
            Some(Lies::Shared { heap, .. }) => heap as u64,
            _ => 0,
        }
    }
}
