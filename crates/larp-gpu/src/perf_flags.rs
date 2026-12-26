//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// Whether an opt-in flag's value turns its path on: `1`, `on` or `true`
/// (any case, trimmed); unset or anything else leaves it off.
fn flag_set(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true"))
}

/// An opt-in flag: the parts of Darner's hot-path bundle (698373f4) are off
/// until A/B runs prove them, on with `<FLAG>=1`.
#[inline]
pub(crate) fn opt_in(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_set(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var}, opt-in)");
        on
    })
}

/// Fence waits for a value already reached and copy-queue waits already
/// enqueued or reached skip the waiters' lock (`LARP_HOT_FENCE=1`; Darner
/// 698373f4, trustno1-coder).
#[inline]
pub(crate) fn hot_fence() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_FENCE", "lock-free completed fence and copy-queue waits")
}

/// The frame pacer's wait ends at the tick counted from the clock sample it
/// was worked out from (`LARP_HOT_PACING=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_pacing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_PACING", "frame-pacing deadline from the clock sample")
}

/// Submissions' lists detached by ranges, with a map of the lists seen past
/// 32, recycled with a membership look-up, and the flights in the air read
/// without a vector for up to eight (`LARP_HOT_LISTS=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_LISTS", "list detach/recycle by ranges, flights without a vector")
}

/// The layer's texture barriers recorded through each host list's kept
/// `ID3D12GraphicsCommandList7`, one call each way with no interface query
/// (`LARP_HOT_BARRIERS=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_barriers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_BARRIERS", "barriers through the kept list7")
}

/// A draw's pipeline and root signature kept by its list under one hold of
/// the list's lock (`LARP_HOT_KEEP=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_keep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_KEEP", "pipeline and root kept under one lock")
}

/// Pipelines' CPU side: shader interning in 32 shards, disk blobs used in
/// place, table slots from bit sets, the shared pipeline's key cloned only
/// when new (`LARP_HOT_PIPELINES=1`; Darner 698373f4). Read at the first
/// shader interned, so it holds for the run.
#[inline]
pub(crate) fn hot_pipelines() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_PIPELINES", "sharded shader interning, blobs in place, slot bit sets")
}

/// Identical index or position decodes in one ray-tracing build call share
/// one output (`LARP_HOT_RT_DECODE=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_rt_decode() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_RT_DECODE", "identical RT decodes share one output")
}

/// Host copies' refresh: wide jobs as a FIFO queue with one wake for the
/// waiter, the changed-byte scan by edges, pool buffers made outside the
/// lock (`LARP_HOT_SHADOW=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_shadow() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_SHADOW", "shadow refresh FIFO and edge scan")
}

/// Host textures' layouts copied out under their lock and made into barrier
/// ranges after it, the first one read without a list
/// (`LARP_HOT_LAYOUTS=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_layouts() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_LAYOUTS", "texture layouts copied out, expanded after the lock")
}

/// Texture events' drain: a texture upload the next one in the same drain
/// writes over whole is not copied, and the queue's waiting uploads are
/// found and the queue taken under one hold of its lock
/// (`LARP_HOT_UPLOADS=1`; Darner 698373f4).
#[inline]
pub(crate) fn hot_uploads() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_HOT_UPLOADS", "superseded texture uploads skipped, one-lock drain")
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_FENCE_WAIT", "title fence wait")
}

#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_SKIP_UNTOUCHED_LISTS",
        "skip submitting untouched title command lists",
    )
}

/// Read-only title textures committed not resident and made resident by the
/// paging queue, the host queues waiting for it (`crate::asyncres`,
/// `LARP_ASYNC_RESIDENT`, default on; VODKA a3afc7a).
#[inline]
pub(crate) fn async_resident() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_ASYNC_RESIDENT", "asynchronous residency of new read-only textures")
}

/// Texture events' upload arenas (`crate::texevents`): one thread makes the
/// next arena while the others wait for it, arenas made and not needed are
/// kept as spares (`LARP_UPLOAD_ARENA_SHARED`, default on; VODKA a3afc7a).
/// Off: every thread short of room makes an arena of its own and all but
/// one are let go.
#[inline]
pub(crate) fn upload_arena_shared() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_UPLOAD_ARENA_SHARED", "shared texture upload arenas")
}

/// The next upload arena made in the background once a quarter of the
/// current one is used (`LARP_UPLOAD_ARENA_AHEAD`, default on; needs
/// `LARP_UPLOAD_ARENA_SHARED`).
#[inline]
pub(crate) fn upload_arena_ahead() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_UPLOAD_ARENA_AHEAD", "background texture upload arena refill")
}

/// Heaps of placed buffers (`crate::heaps`): one thread at a time makes a
/// heap of a kind and the others short of room wait for it; upload heaps are
/// made ahead in the background when their room runs low
/// (`LARP_HEAP_GROW_ONE`, default on; VODKA a3afc7a).
#[inline]
pub(crate) fn heap_grow_one() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_HEAP_GROW_ONE", "one heap creation per kind at a time, upload heaps ahead")
}

/// Up to eight empty upload heaps kept across bursts, the cold ones let go
/// after 10 s and all under memory pressure (`LARP_UPLOAD_HEAP_RETAIN`,
/// default on; VODKA a3afc7a).
#[inline]
pub(crate) fn upload_heap_retain() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_UPLOAD_HEAP_RETAIN", "bounded upload heap reserve")
}

/// Every empty heap of the buffer pools given back while the card's use is
/// over its budget (`LARP_OVERBUDGET_RECLAIM`, default on; jaxe ef06405).
#[inline]
pub(crate) fn overbudget_reclaim() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OVERBUDGET_RECLAIM", "empty buffer-pool heaps given back over the budget")
}

#[cfg(test)]
mod tests {
    use super::{flag_on, flag_set};
    use std::ffi::OsStr;

    #[test]
    fn opt_in_flags_are_on_only_when_set() {
        assert!(!flag_set(None));
        for v in ["0", "off", "", "yes"] {
            assert!(!flag_set(Some(OsStr::new(v))), "{v:?}");
        }
        for v in ["1", " 1 ", "on", "ON", "true"] {
            assert!(flag_set(Some(OsStr::new(v))), "{v:?}");
        }
    }

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }
}

/// The sizes of an acceleration structure known by the shape of its inputs (`crate::rtsizes`;
/// `LARP_PREBUILD_MEMO=0` turns it off; larp-more-better PR #517).
#[inline]
pub(crate) fn prebuild_memo() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_PREBUILD_MEMO", "acceleration structure sizes known by their shape")
}

/// The buffers the card writes compacted sizes into used again (`LARP_POST_BUILD_POOL=0` turns
/// it off; larp-more-better PR #517).
#[inline]
pub(crate) fn post_build_pool() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_POST_BUILD_POOL", "compacted-size buffers pooled")
}

/// A lock for each kind of heap of placed buffers (`LARP_HEAP_LOCKS=0`: one for all;
/// larp-more-better PR #517).
#[inline]
pub(crate) fn heap_locks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_HEAP_LOCKS", "placed buffers' heaps locked by kind")
}

/// The copies of any title buffer found again by the thread that found them
/// (`LARP_KEPT_ANSWERS=0`: the fed heap's alone; larp-more-better PR #516).
#[inline]
pub(crate) fn kept_answers() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_KEPT_ANSWERS", "title buffers' copies found again without the table")
}

/// The end of a released texture's linger looked for only once one may be over
/// (`LARP_LINGER_MARKS=0` turns it off; larp-more-better PR #518).
#[inline]
pub(crate) fn linger_marks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_LINGER_MARKS", "released textures' lingers looked at when one may be over")
}

/// A view slot written several times before a drain made once in it
/// (`LARP_MIRROR_ONCE=0` turns it off; larp-more-better PR #518).
#[inline]
pub(crate) fn mirror_once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_MIRROR_ONCE", "a drain's view slots made once each")
}

/// Upload arenas in the card's memory are made ahead by a thread of ours, and idle ones kept
/// (`crate::staging::reserve`; `LARP_ARENA_RESERVE=0`: made by the thread that needs one and
/// released by the one that presents, up to four fifths of the budget, as before).
#[inline]
pub(crate) fn arena_reserve() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_ARENA_RESERVE", "upload arenas in card memory made ahead")
}

/// With them, upload arenas stay in the card's memory up to the layer's target instead of four
/// fifths of the budget (`crate::cardmem::may_upload`; `LARP_ARENA_TO_TARGET=0`: four fifths).
#[inline]
pub(crate) fn arena_to_target() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_ARENA_TO_TARGET", "upload arenas in card memory up to the target")
}

/// The bind path's kept host copies lent to their asks, no count taken on the
/// copy, and the in-place constant views counted per thread
/// (`LARP_MEMO_LEND=1`; off until measured: `crate::draw`'s `Lent`).
#[inline]
pub(crate) fn memo_lend() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_MEMO_LEND", "the bind path's host copies lent to their asks, not counted")
}

/// A list's views of the fed heap's bytes made once per record, not at every
/// bind that reads them (`LARP_BYTE_VIEWS_KEPT=1`; off until measured:
/// `crate::draw`'s `ByteViews`).
#[inline]
pub(crate) fn byte_views_kept() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_BYTE_VIEWS_KEPT", "a list's views of heap bytes made once per record")
}

/// Buffer objects' copies and copies too large to hold found again by the
/// thread that found them, by a weak count, without the table of title
/// buffers (`LARP_KEPT_WIDE=1`; off until measured: `crate::shadow`'s `Wide`).
#[inline]
pub(crate) fn kept_wide() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_KEPT_WIDE", "buffer objects' and large copies found again without the table")
}

/// A root view with the word of the bind before, and nothing changed that
/// its address rests on, not resolved again (`LARP_ROOT_SAME=1`; off until
/// measured: `crate::draw`'s `RootSame`).
#[inline]
pub(crate) fn root_same() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    opt_in(&ON, "LARP_ROOT_SAME", "root views equal to the bind before not resolved again")
}
