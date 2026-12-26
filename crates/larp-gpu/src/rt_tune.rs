//! The host structure builds by what they are: their card time, their counts, and the
//! switches that change how a structure is built without changing what a ray hits.
//!
//! A structure's build flags choose its shape (how fast it is built, how fast it is traced,
//! whether it takes updates), never its triangles: a ray's hits on a structure built for fast
//! building are the hits on the same one built for fast tracing. So every switch here leaves
//! the picture as it is, except [`all_opaque`], which is a measurement and says so.
//!
//! - **Card time by kind of build.** The builds of a call are marked for the card's times
//!   (`crate::cardzones`) under four names ([`Kind::zone`]): bottom levels built, bottom
//!   levels updated, rehydrates, top levels. A mark is a timestamp only where the kind
//!   changes, and only while the card's times are on.
//! - **`LARP_RT_BUILD_STATS=1`** ([`stats`]): every five seconds, per frame of that time: the
//!   builds of each kind, their triangles or instances, their build flags as the title asked
//!   them, the triangles of geometries not flagged opaque (the ones whose hits a shader looks
//!   at), and the top levels built again before anything was bound to the build before.
//! - **`LARP_RT_TOP_PREFER=build|trace`** and **`LARP_RT_DYNAMIC_PREFER=build|trace`**
//!   ([`flags`]): the build preference (PREFER_FAST_BUILD or PREFER_FAST_TRACE) of every top
//!   level, and of every bottom level that takes updates, in place of the title's. Unset, or
//!   any other value: the title's own flags. The title is told the sizes of the flags the host
//!   builds with (`rt::header` gives both the prebuild and the build their flags), so a
//!   structure fits the memory the title gives it. Static bottom levels are
//!   `LARP_RT_PREFER_STATIC_TRACE`'s.
//! - **`LARP_RT_ALL_OPAQUE=1`** ([`all_opaque`]): a measurement, not for play. Every geometry
//!   is built opaque, so no query has a candidate to look at and no alpha test runs: cut-outs
//!   shadow and reflect as whole triangles. What the tracing programs then cost is the least an
//!   opacity micromap could bring them to.
//! - **`LARP_RT_BATCH_TOPS=1`** ([`batch_tops`]): the top-level builds of the title's calls
//!   that follow one another are recorded as one batch behind one barrier
//!   (`rt::PendingTop`, `rt::flush_tops`), before the first thing that reads or writes a
//!   structure. The card builds a batch together; with a barrier behind each it builds them
//!   one after another. Off unless asked.
//! - **`LARP_RT_BATCH_BOTTOMS`** ([`batch_bottoms`]): the bottom-level builds, updates and
//!   rehydrates of the title's calls that follow one another on a list are recorded as one
//!   batch (`rt::PendingBottoms`, `rt::flush_bottoms`), before the first command of the
//!   title's that can write what a build reads or read what it writes ([`Between`]). On;
//!   `0` turns it off. The line of `LARP_RT_BUILD_STATS` says, with the switch off too, how many
//!   of the title's bottom-level calls follow the call before with nothing between, and
//!   what stood between the others: what the batch can join at most.
//! - **`LARP_RT_REUSE=1`** ([`reuse`]): a rehydrate at an address where a structure stands
//!   that was rehydrated from the same inputs (`rt::rehydrate_signature`) is not built
//!   again and its copy of positions not written again. Off unless asked; the line counts
//!   such rehydrates with the switch off too.
//! - **`LARP_RT_AB=<variant>[+<variant>]`** ([`Variant`]): a measurement inside one run. The
//!   run goes through phases, one for each dump of the card's kinds (`LARP_CARD_KINDS_SECS`
//!   makes them short): phase 0 is the run as it is, phase k has variant k on, then phase 0
//!   again. Variants: `batch` (`LARP_RT_BATCH_TOPS` for that phase), `top:build` and
//!   `top:trace` (`LARP_RT_TOP_PREFER` for that phase; a top
//!   level is built in full each time, so it takes the phase's flags at once), `opaque` (every
//!   instance FORCE_OPAQUE: as `LARP_RT_ALL_OPAQUE` for every ray that does not force
//!   non-opaque itself; not for play), `bottoms` (`LARP_RT_BATCH_BOTTOMS` for that phase; it
//!   shows something only with `LARP_RT_BATCH_BOTTOMS=0` beside it, for the other phases),
//!   `reuse` (`LARP_RT_REUSE` for that phase). Each dump then holds one phase's card times,
//!   and the phases see the same route by turns. A bottom level's build preference
//!   (`LARP_RT_DYNAMIC_PREFER`) is no variant: an update repeats its build's flags and the
//!   title sized the structure's memory for them, so it cannot change inside a run.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// D3D12's build flags the switches read (the title's descriptions use the same bits).
const ALLOW_UPDATE: u32 = 0x1;
const PREFER_FAST_TRACE: u32 = 0x4;
const PREFER_FAST_BUILD: u32 = 0x8;
const PERFORM_UPDATE: u32 = 0x20;

/// What a build is, for the card's times and the counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Built = 0,
    Updated = 1,
    Rehydrated = 2,
    Top = 3,
}

impl Kind {
    /// The kind of a build: a rehydrate call's, a top level, an update the host makes as one,
    /// else a full build of a bottom level.
    pub(crate) fn of(rehydrate: bool, top: bool, updating: bool) -> Kind {
        match (rehydrate, top, updating) {
            (true, ..) => Kind::Rehydrated,
            (_, true, _) => Kind::Top,
            (_, _, true) => Kind::Updated,
            _ => Kind::Built,
        }
    }

    /// Its name among the card's times.
    pub(crate) fn zone(self) -> &'static str {
        match self {
            Kind::Built => "layer: ray-tracing structure builds: bottom levels built",
            Kind::Updated => "layer: ray-tracing structure builds: bottom levels updated",
            Kind::Rehydrated => "layer: ray-tracing structure builds: rehydrates",
            Kind::Top => "layer: ray-tracing structure builds: top levels",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Built => "bottom levels built",
            Kind::Updated => "bottom levels updated",
            Kind::Rehydrated => "rehydrates",
            Kind::Top => "top levels",
        }
    }
}

const KINDS: [Kind; 4] = [Kind::Built, Kind::Updated, Kind::Rehydrated, Kind::Top];

/// A build preference asked by a switch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Prefer {
    Build,
    Trace,
}

fn prefer_of(value: Option<&str>) -> Option<Prefer> {
    match value.map(str::trim) {
        Some("build") => Some(Prefer::Build),
        Some("trace") => Some(Prefer::Trace),
        _ => None,
    }
}

/// (`LARP_RT_TOP_PREFER`, `LARP_RT_DYNAMIC_PREFER`), read once, said once where set.
fn prefers() -> (Option<Prefer>, Option<Prefer>) {
    static ON: OnceLock<(Option<Prefer>, Option<Prefer>)> = OnceLock::new();
    *ON.get_or_init(|| {
        let top = prefer_of(std::env::var("LARP_RT_TOP_PREFER").ok().as_deref());
        let dynamic = prefer_of(std::env::var("LARP_RT_DYNAMIC_PREFER").ok().as_deref());
        if top.is_some() || dynamic.is_some() {
            tracing::info!(
                ?top,
                ?dynamic,
                "ray tracing: build preference in place of the title's (LARP_RT_TOP_PREFER for top levels, \
                 LARP_RT_DYNAMIC_PREFER for bottom levels that take updates); the hits are the same"
            );
        }
        (top, dynamic)
    })
}

/// `flags` with the preference `prefer` in place of its own (the two exclude each other).
fn with_preference(flags: u32, prefer: Option<Prefer>) -> u32 {
    let bare = flags & !(PREFER_FAST_TRACE | PREFER_FAST_BUILD);
    match prefer {
        Some(Prefer::Build) => bare | PREFER_FAST_BUILD,
        Some(Prefer::Trace) => bare | PREFER_FAST_TRACE,
        None => flags,
    }
}

/// [`flags`] for the switches' values `top_prefer` and `dynamic_prefer`.
fn flags_for(top: bool, flags: u32, top_prefer: Option<Prefer>, dynamic_prefer: Option<Prefer>) -> u32 {
    if top {
        with_preference(flags, top_prefer)
    } else if flags & (ALLOW_UPDATE | PERFORM_UPDATE) != 0 {
        with_preference(flags, dynamic_prefer)
    } else {
        flags
    }
}

/// The build flags the host uses for a structure the title describes with `flags` (its D3D12
/// bits): the title's, with the preference of a switch where one is set for its kind. A
/// build and its updates get the same answer (the update bits are not changed, and an update
/// carries ALLOW_UPDATE as its build did), so D3D12's rule that an update repeats its build's
/// flags holds as it did. (A phase of `LARP_RT_AB` changes top levels only: no top level the
/// title builds takes updates across a phase's end unseen, an update of other flags than its
/// build's being made a full build by `rt::takes_update`.)
pub(crate) fn flags(top: bool, flags: u32) -> u32 {
    let (top_prefer, dynamic_prefer) = prefers();
    let top_prefer = match variant() {
        Some(Variant::Top(prefer)) => Some(prefer),
        _ => top_prefer,
    };
    flags_for(top, flags, top_prefer, dynamic_prefer)
}

/// A variant of `LARP_RT_AB`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Variant {
    /// `top:build`, `top:trace`: the top levels' build preference.
    Top(Prefer),
    /// `opaque`: every instance FORCE_OPAQUE.
    Opaque,
    /// `batch`: the top-level builds held back for one batch.
    Batch,
    /// `bottoms`: the bottom-level builds held back for one batch.
    Bottoms,
    /// `reuse`: a rehydrate of the inputs its structure was rehydrated from is not built again.
    Reuse,
}

/// The variants `LARP_RT_AB` names, in its order; none where any name is not one.
fn variants_of(value: Option<&str>) -> Vec<Variant> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else { return Vec::new() };
    // ('+' between them: the run kits split their lists of switches at commas)
    value
        .split(['+', ','])
        .map(|v| match v.trim() {
            "top:build" => Some(Variant::Top(Prefer::Build)),
            "top:trace" => Some(Variant::Top(Prefer::Trace)),
            "opaque" => Some(Variant::Opaque),
            "batch" => Some(Variant::Batch),
            "bottoms" => Some(Variant::Bottoms),
            "reuse" => Some(Variant::Reuse),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// The variant of the phase after `dumps` dumps of the card's kinds: none in phase 0.
fn variant_at(variants: &[Variant], dumps: u64) -> Option<Variant> {
    let phase = (dumps % (variants.len() as u64 + 1)) as usize;
    phase.checked_sub(1).map(|k| variants[k])
}

/// The variant on now (`LARP_RT_AB`): none without the switch, and in phase 0.
fn variant() -> Option<Variant> {
    static VARIANTS: OnceLock<Vec<Variant>> = OnceLock::new();
    let variants = VARIANTS.get_or_init(|| {
        let variants = variants_of(std::env::var("LARP_RT_AB").ok().as_deref());
        if !variants.is_empty() {
            tracing::warn!(
                ?variants,
                "ray tracing: a measurement in phases (LARP_RT_AB): phase 0 as it is, then one phase a variant, a phase                  for each dump of the card's kinds; not for play"
            );
        }
        variants
    });
    if variants.is_empty() {
        return None;
    }
    let dumps = crate::cardzones::dumps();
    let now = variant_at(variants, dumps);
    static SAID: AtomicU64 = AtomicU64::new(u64::MAX);
    if SAID.swap(dumps, Ordering::Relaxed) != dumps {
        tracing::info!(dumps, phase = ?now, frame = crate::frame::current(), "ray tracing: LARP_RT_AB phase");
    }
    now
}

/// Whether the title's calls of top-level builds are held back for one batch
/// (`rt::flush_tops`): `LARP_RT_BATCH_TOPS=1`, or `LARP_RT_AB`'s `batch` in its phase.
pub(crate) fn batch_tops() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_BATCH_TOPS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "ray tracing: top-level builds of calls that follow one another are recorded as one batch                  (LARP_RT_BATCH_TOPS)"
            );
        }
        on
    });
    on || variant() == Some(Variant::Batch)
}

/// Whether the title's calls of bottom-level builds are held back for one batch
/// (`rt::flush_bottoms`): yes unless `LARP_RT_BATCH_BOTTOMS=0`, or in `LARP_RT_AB`'s phase `bottoms`.
pub(crate) fn batch_bottoms() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_BATCH_BOTTOMS").map_or(true, |v| v.trim() != "0");
        if !on {
            tracing::info!(
                "ray tracing: bottom-level builds are recorded call by call, not as one batch \
                 (LARP_RT_BATCH_BOTTOMS=0)"
            );
        }
        on
    });
    on || variant() == Some(Variant::Bottoms)
}

/// Whether a rehydrate of the inputs its structure was rehydrated from is left out
/// (`rt::rehydrated`): `LARP_RT_REUSE=1`, or `LARP_RT_AB`'s `reuse` in its phase.
pub(crate) fn reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_REUSE").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!(
                "ray tracing: a rehydrate of the inputs its structure was rehydrated from is not built again \
                 (LARP_RT_REUSE)"
            );
        }
        on
    });
    on || variant() == Some(Variant::Reuse)
}

/// What the title records on a list between two of its bottom-level build calls: each can
/// write what a held build reads, read what it writes, or use memory its scratch lay in, so
/// the builds held back on the list (`rt::flush_bottoms`) are recorded before it. A barrier
/// of the title's that only orders shaders' reads and unordered access is none of these: it
/// is an order on the host (buffers have host copies, in one state), and the batch's own
/// barriers stand for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Between {
    /// A compute dispatch (it may write the vertices a later call builds from).
    Dispatch = 0,
    /// A draw, a mesh dispatch, an indirect execution.
    Draw = 1,
    /// A copy into a buffer or texture, title memory copied, queries resolved.
    Copy = 2,
    /// A build call with a top level in it.
    Tops = 3,
    /// A program that binds a structure view, or a copy of a structure.
    Reader = 4,
    /// The list's close (also where the list is cut at a value the title writes or waits for).
    Close = 5,
    /// A bottom-level call that is not held (the switch went off in between).
    Call = 6,
    /// A clear of a render target or a depth texture.
    Clear = 7,
    /// A resolve of a texture of several samples.
    Resolve = 8,
    /// A barrier that gives memory another use (`crate::barriers`, `begins_a_use`).
    Barrier = 9,
    /// The title's upscaler dispatch (DLSS or FSR in its place).
    Upscaler = 10,
}

const BETWEENS: [(Between, &str); 11] = [
    (Between::Dispatch, "a dispatch"),
    (Between::Draw, "a draw"),
    (Between::Copy, "a copy"),
    (Between::Tops, "a top-level call"),
    (Between::Reader, "a structure bound or copied"),
    (Between::Close, "the list's close"),
    (Between::Call, "a call not held"),
    (Between::Clear, "a clear"),
    (Between::Resolve, "a resolve"),
    (Between::Barrier, "a barrier for another use"),
    (Between::Upscaler, "the upscaler"),
];

/// The title's bottom-level calls; those that followed the call before on their list with
/// nothing of [`Between`] recorded since; what ended a run of such calls, by [`Between`].
static BOTTOM_CALLS: AtomicU64 = AtomicU64::new(0);
static FOLLOWING: AtomicU64 = AtomicU64::new(0);
static BETWEEN: [AtomicU64; BETWEENS.len()] = [const { AtomicU64::new(0) }; BETWEENS.len()];
/// Calls and builds held back; the batches they were recorded in and the groups of those
/// batches (a UAV barrier stands between two groups: builds whose bytes meet).
static BOTTOMS_HELD: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static BOTTOM_BATCHES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Build commands recorded with no barrier and no pass between them and the one before, of
/// all bottom-level build commands: the card may build such a run together.
static BOTTOM_RUNS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Rehydrates where a structure stands; of them from the inputs it was rehydrated from; of
/// them not built again.
static REHYDRATES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A bottom-level call of the title's recorded; `following`: nothing of [`Between`] was
/// recorded on its list since the bottom-level call before.
pub(crate) fn bottom_call(following: bool) {
    if !stats() {
        return;
    }
    BOTTOM_CALLS.fetch_add(1, Ordering::Relaxed);
    FOLLOWING.fetch_add(u64::from(following), Ordering::Relaxed);
}

/// `what` was recorded behind a bottom-level call, before the next one.
pub(crate) fn between(what: Between) {
    if stats() {
        BETWEEN[what as usize].fetch_add(1, Ordering::Relaxed);
    }
}

/// A bottom-level call of `builds` builds held back.
pub(crate) fn bottoms_held(builds: u64) {
    BOTTOMS_HELD[0].fetch_add(1, Ordering::Relaxed);
    BOTTOMS_HELD[1].fetch_add(builds, Ordering::Relaxed);
}

/// Held-back bottom-level builds recorded as one batch of `groups` groups.
pub(crate) fn bottoms_flushed(groups: u64) {
    BOTTOM_BATCHES[0].fetch_add(1, Ordering::Relaxed);
    BOTTOM_BATCHES[1].fetch_add(groups, Ordering::Relaxed);
}

/// `builds` bottom-level build commands recorded in `runs` runs (a run: commands with no
/// barrier and no pass between them), held back or not.
pub(crate) fn bottom_runs(runs: u64, builds: u64) {
    if stats() {
        BOTTOM_RUNS[0].fetch_add(runs, Ordering::Relaxed);
        BOTTOM_RUNS[1].fetch_add(builds, Ordering::Relaxed);
    }
}

/// A rehydrate where a structure stands: `same`, from the inputs that one was rehydrated
/// from; `kept`, not built again.
pub(crate) fn rehydrate_over(same: bool, kept: bool) {
    if !stats() {
        return;
    }
    REHYDRATES[0].fetch_add(1, Ordering::Relaxed);
    REHYDRATES[1].fetch_add(u64::from(same), Ordering::Relaxed);
    REHYDRATES[2].fetch_add(u64::from(kept), Ordering::Relaxed);
}

/// Top-level builds held back, and the batches they were recorded in.
static HELD: AtomicU64 = AtomicU64::new(0);
static BATCHES: AtomicU64 = AtomicU64::new(0);
static BATCHED: AtomicU64 = AtomicU64::new(0);

/// `builds` top-level builds of a call held back.
pub(crate) fn held(builds: u64) {
    HELD.fetch_add(builds, Ordering::Relaxed);
}

/// `builds` held-back top-level builds recorded as one batch.
pub(crate) fn flushed(builds: u64) {
    BATCHES.fetch_add(1, Ordering::Relaxed);
    BATCHED.fetch_add(builds, Ordering::Relaxed);
}

/// Whether the top levels' instances are all made FORCE_OPAQUE now (`LARP_RT_AB`'s `opaque`).
pub(crate) fn instances_opaque() -> bool {
    variant() == Some(Variant::Opaque)
}

/// `LARP_RT_ALL_OPAQUE=1`: every geometry is built opaque. A measurement (the module's text).
pub(crate) fn all_opaque() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_RT_ALL_OPAQUE").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::warn!(
                "ray tracing: EVERY geometry is built opaque (LARP_RT_ALL_OPAQUE=1): a measurement of what the tracing \
                 programs cost with no candidate to look at. Cut-outs shadow and reflect as whole triangles: not for play"
            );
        }
        on
    })
}

/// `LARP_RT_BUILD_STATS=1`: the builds are counted and said every five seconds.
pub(crate) fn stats() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_RT_BUILD_STATS").is_ok_and(|v| v.trim() == "1"))
}

/// Per kind and build flags (the title's six bits): builds, triangles (instances for a top
/// level), triangles of geometries not flagged opaque.
static BY_FLAGS: [[[AtomicU64; 3]; 64]; 4] = [const { [const { [const { AtomicU64::new(0) }; 3] }; 64] }; 4];

/// Top levels built again while nothing was bound to the build before; the title's build calls.
static UNREAD: AtomicU64 = AtomicU64::new(0);
static CALLS: AtomicU64 = AtomicU64::new(0);
static BINDS: AtomicU64 = AtomicU64::new(0);

/// A top level by its title address: whether a program was bound to it since its last build.
static TOPS: Mutex<Option<HashMap<u64, bool>>> = Mutex::new(None);

struct Since {
    at: Instant,
    frame: u64,
    /// `rt::build_waits` then.
    waits: [u64; 4],
}

static SINCE: Mutex<Option<Since>> = Mutex::new(None);

/// A build recorded: its kind, the flags it is built with, its triangles (a top level: its
/// instances) and those of them in geometries not flagged opaque.
pub(crate) fn built(kind: Kind, flags: u32, amount: u64, not_opaque: u64) {
    if !stats() {
        return;
    }
    let cell = &BY_FLAGS[kind as usize][(flags & 63) as usize];
    cell[0].fetch_add(1, Ordering::Relaxed);
    cell[1].fetch_add(amount, Ordering::Relaxed);
    cell[2].fetch_add(not_opaque, Ordering::Relaxed);
}

/// A top level built at the title address `dest`.
pub(crate) fn top_built(dest: u64) {
    if !stats() {
        return;
    }
    let mut tops = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    if tops.get_or_insert_with(HashMap::new).insert(dest, false) == Some(false) {
        UNREAD.fetch_add(1, Ordering::Relaxed);
    }
}

/// A program bound to the top level at the title address `title`.
pub(crate) fn top_bound(title: u64) {
    if !stats() {
        return;
    }
    BINDS.fetch_add(1, Ordering::Relaxed);
    let mut tops = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(bound) = tops.get_or_insert_with(HashMap::new).get_mut(&title) {
        *bound = true;
    }
}

/// A build call of the title's recorded, at the frame `frame`: the counts are said when five
/// seconds have passed since they were last.
pub(crate) fn call(frame: u64) {
    if !stats() {
        return;
    }
    CALLS.fetch_add(1, Ordering::Relaxed);
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = since.as_mut() else {
        *since = Some(Since { at: Instant::now(), frame, waits: crate::rt::build_waits() });
        return;
    };
    if s.at.elapsed().as_secs_f64() < 5.0 {
        return;
    }
    let frames = frame.saturating_sub(s.frame).max(1) as f64;
    let now = crate::rt::build_waits();
    let waits = [0, 1, 2, 3].map(|i| now[i].saturating_sub(s.waits[i]) as f64 / frames);
    *s = Since { at: Instant::now(), frame, waits: now };
    drop(since);
    let mut kinds = Vec::new();
    for kind in KINDS {
        let mut cells = Vec::new();
        let (mut builds, mut amount, mut not_opaque) = (0, 0, 0);
        for (flags, cell) in BY_FLAGS[kind as usize].iter().enumerate() {
            let [n, a, o] = [0, 1, 2].map(|i| cell[i].swap(0, Ordering::Relaxed));
            if n == 0 {
                continue;
            }
            builds += n;
            amount += a;
            not_opaque += o;
            cells.push(format!("{flags:#x}: {:.2} with {:.0}", n as f64 / frames, a as f64 / frames));
        }
        let of = if kind == Kind::Top { "instances" } else { "triangles" };
        kinds.push(format!(
            "{} {:.2} with {:.0} {of} ({:.0} of them not opaque) [by flags: {}]",
            kind.name(),
            builds as f64 / frames,
            amount as f64 / frames,
            not_opaque as f64 / frames,
            if cells.is_empty() { "none".to_owned() } else { cells.join(", ") },
        ));
    }
    let alive = TOPS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, HashMap::len);
    tracing::info!(
        "ray tracing builds (LARP_RT_BUILD_STATS), per frame over {frames:.0} frames: the title's calls {:.2}; {}; top \
         levels built again with nothing bound to the build before {:.2} (top levels seen {alive}); structure views \
         bound {:.2}; barriers between the levels of a call {:.2}, between builds whose bytes meet {:.2}; updates made \
         full builds {:.2}; builds refused as larger than their range {:.2}; top-level builds held back {:.2}, recorded \
         {:.2} in {:.2} batches",
        CALLS.swap(0, Ordering::Relaxed) as f64 / frames,
        kinds.join("; "),
        UNREAD.swap(0, Ordering::Relaxed) as f64 / frames,
        BINDS.swap(0, Ordering::Relaxed) as f64 / frames,
        waits[0],
        waits[1],
        waits[2],
        waits[3],
        HELD.swap(0, Ordering::Relaxed) as f64 / frames,
        BATCHED.swap(0, Ordering::Relaxed) as f64 / frames,
        BATCHES.swap(0, Ordering::Relaxed) as f64 / frames,
    );
    let per = |c: &AtomicU64| c.swap(0, Ordering::Relaxed) as f64 / frames;
    let between: Vec<String> = BETWEENS
        .iter()
        .map(|&(what, name)| (name, per(&BETWEEN[what as usize])))
        .filter(|&(_, n)| n > 0.0)
        .map(|(name, n)| format!("{name} {n:.2}"))
        .collect();
    tracing::info!(
        "ray tracing builds (LARP_RT_BUILD_STATS), bottom levels per frame: the title's calls of them {:.2}, of them \
         behind the call before with nothing between {:.2}; behind a call, before the next: {}; build commands {:.2} in \
         {:.2} runs without a barrier or a pass between; calls held back {:.2} with {:.2} builds, recorded in {:.2} \
         batches of {:.2} groups; rehydrates where a structure stands {:.2}, of them from the inputs it was \
         rehydrated from {:.2}, of them not built again {:.2}",
        per(&BOTTOM_CALLS),
        per(&FOLLOWING),
        if between.is_empty() { "nothing".to_owned() } else { between.join(", ") },
        per(&BOTTOM_RUNS[1]),
        per(&BOTTOM_RUNS[0]),
        per(&BOTTOMS_HELD[0]),
        per(&BOTTOMS_HELD[1]),
        per(&BOTTOM_BATCHES[0]),
        per(&BOTTOM_BATCHES[1]),
        per(&REHYDRATES[0]),
        per(&REHYDRATES[1]),
        per(&REHYDRATES[2]),
    );
}

#[cfg(test)]
#[path = "rt_tune_gpu_tests.rs"]
mod gpu_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preference_replaces_the_titles_and_nothing_else() {
        for flags in 0u32..64 {
            for prefer in [Prefer::Build, Prefer::Trace] {
                let got = with_preference(flags, Some(prefer));
                let want = if prefer == Prefer::Build { PREFER_FAST_BUILD } else { PREFER_FAST_TRACE };
                assert_eq!(got & (PREFER_FAST_BUILD | PREFER_FAST_TRACE), want);
                assert_eq!(got & !(PREFER_FAST_BUILD | PREFER_FAST_TRACE), flags & !(PREFER_FAST_BUILD | PREFER_FAST_TRACE));
            }
            assert_eq!(with_preference(flags, None), flags);
        }
    }

    #[test]
    fn each_switch_takes_its_own_kind_only() {
        let (build, trace) = (Some(Prefer::Build), Some(Prefer::Trace));
        for flags in 0u32..64 {
            // No switch: the title's flags.
            assert_eq!(flags_for(true, flags, None, None), flags);
            assert_eq!(flags_for(false, flags, None, None), flags);
            // A top level takes the top levels' switch alone.
            assert_eq!(flags_for(true, flags, build, trace), with_preference(flags, build));
            assert_eq!(flags_for(true, flags, None, trace), flags);
            // A bottom level takes the other, and only where it takes updates.
            let dynamic = flags & (ALLOW_UPDATE | PERFORM_UPDATE) != 0;
            let want = if dynamic { with_preference(flags, trace) } else { flags };
            assert_eq!(flags_for(false, flags, build, trace), want);
            assert_eq!(flags_for(false, flags, build, None), flags);
        }
    }

    #[test]
    fn a_build_and_its_update_get_the_same_flags_but_the_update_bit() {
        for flags in (0u32..32).filter(|f| f & ALLOW_UPDATE != 0) {
            for prefer in [None, Some(Prefer::Build), Some(Prefer::Trace)] {
                let build = flags_for(false, flags, None, prefer);
                let update = flags_for(false, flags | PERFORM_UPDATE, None, prefer);
                assert_eq!(update, build | PERFORM_UPDATE);
            }
        }
    }

    #[test]
    fn only_build_and_trace_are_preferences() {
        assert_eq!(prefer_of(Some("build")), Some(Prefer::Build));
        assert_eq!(prefer_of(Some(" trace ")), Some(Prefer::Trace));
        for other in [None, Some(""), Some("1"), Some("title"), Some("fast")] {
            assert_eq!(prefer_of(other), None);
        }
    }

    #[test]
    fn the_phases_go_round_with_phase_0_as_it_is() {
        let v = variants_of(Some("top:build+opaque"));
        assert_eq!(v, [Variant::Top(Prefer::Build), Variant::Opaque]);
        assert_eq!(variants_of(Some("top:build, opaque")), v);
        let phases: Vec<_> = (0..7).map(|d| variant_at(&v, d)).collect();
        assert_eq!(
            phases,
            [None, Some(v[0]), Some(v[1]), None, Some(v[0]), Some(v[1]), None]
        );
        assert_eq!(variants_of(Some("top:trace")), [Variant::Top(Prefer::Trace)]);
        assert_eq!(variants_of(Some("batch+opaque")), [Variant::Batch, Variant::Opaque]);
        // The structure work's own arm: base, bottoms, reuse, base again.
        let s = variants_of(Some("bottoms+reuse"));
        assert_eq!(s, [Variant::Bottoms, Variant::Reuse]);
        assert_eq!((0..4).map(|d| variant_at(&s, d)).collect::<Vec<_>>(), [None, Some(s[0]), Some(s[1]), None]);
        // (a bottom level's preference is no variant: it cannot change inside a run)
        assert!(variants_of(Some("bottoms+dynamic:build")).is_empty());
        // Not set, empty, or a name that is none: no phases.
        for none in [None, Some(""), Some("top:build+fast"), Some("1")] {
            assert!(variants_of(none).is_empty());
            assert_eq!(variant_at(&variants_of(none), 5), None);
        }
    }

    /// What `LARP_RT_DYNAMIC_PREFER=build` changes of the flags the title gave in one run
    /// (its `LARP_RT_BUILD_STATS` lines): only the bottom levels built for fast tracing that
    /// take updates. The updates the title asks for fast building already (0x2b, 85 to 100 %
    /// of them) are as they were, and so is everything that takes no update.
    #[test]
    fn the_dynamic_preference_changes_only_what_the_title_built_for_tracing() {
        let build = |flags| flags_for(false, flags, None, Some(Prefer::Build));
        // Updated bottom levels: 0x27 (fast trace) becomes 0x2b; 0x2b stays.
        assert_eq!(build(0x27), 0x2b);
        assert_eq!(build(0x2b), 0x2b);
        // Their full builds: 0x7 becomes 0xb; 0xb stays.
        assert_eq!(build(0x07), 0x0b);
        assert_eq!(build(0x0b), 0x0b);
        // No update: static builds (0x6, 0xa), rehydrates (0x14), and every top level.
        for flags in [0x06, 0x0a, 0x14] {
            assert_eq!(build(flags), flags);
        }
        for flags in [0x00, 0x04] {
            assert_eq!(flags_for(true, flags, None, Some(Prefer::Build)), flags);
        }
        // The control: the other preference does change 0x2b.
        assert_eq!(flags_for(false, 0x2b, None, Some(Prefer::Trace)), 0x27);
    }

    #[test]
    fn what_stands_between_two_calls_has_one_name_each() {
        let names: std::collections::HashSet<_> = BETWEENS.iter().map(|b| b.1).collect();
        assert_eq!(names.len(), BETWEENS.len());
        for (i, (what, _)) in BETWEENS.iter().enumerate() {
            assert_eq!(*what as usize, i);
        }
    }

    #[test]
    fn a_build_is_one_kind() {
        assert_eq!(Kind::of(true, false, false), Kind::Rehydrated);
        assert_eq!(Kind::of(true, false, true), Kind::Rehydrated);
        assert_eq!(Kind::of(false, true, false), Kind::Top);
        assert_eq!(Kind::of(false, false, true), Kind::Updated);
        assert_eq!(Kind::of(false, false, false), Kind::Built);
        let zones: std::collections::HashSet<_> = KINDS.iter().map(|k| k.zone()).collect();
        assert_eq!(zones.len(), KINDS.len());
    }
}
