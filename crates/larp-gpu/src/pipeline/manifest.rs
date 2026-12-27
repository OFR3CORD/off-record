//! The warm manifest: for each title pipeline made in an earlier run of the
//! same build, the name of its blob on disk (`super::blobs::name`), so that a
//! start after the first passes over a pipeline made only for its blob
//! (`super::make`, `Pending::make`) without translating its shaders or
//! describing its host pipeline (`HostPipeline::new`) to learn that name.
//!
//! A blob's name is a hash of the host description, which follows from the
//! title pipeline's key only for one build of everything between them: the
//! executable (translator, root signatures, the host's description of the
//! state), the translation's settings ([`translation_settings`]), the
//! shader replacements, the driver, the static samplers' places
//! (`super::samplers`), the host's D3D12 runtime and the environment's
//! switches. The file holds a hash of all of them ([`Parts`]); a file of
//! another identity is not read, and the next save writes it anew. A name
//! with this run's own sampler places is never kept ([`note`]). A pipeline
//! passed over by the manifest still has its blob checked on disk
//! (`super::blobs::on_disk`), so a missing or deleted blob is made as before.
//!
//! The file, `warm-manifest-v1.bin` beside the blobs: [`MAGIC`], the
//! identity (32 bytes), then records of 32 bytes: the title pipeline's key
//! and its blob's name, 16 bytes each (both are 32 hex digits). A torn last
//! record is ignored; of two records of one key the later wins. It is written
//! whole, to a temporary name renamed over it, by whoever saves the list of
//! creations (`super::blobs::save_created`), when something changed.
//!
//! `LARP_WARM_MANIFEST` (read as `larp_core::switch::word_in` reads a word):
//! unset, empty, `1`, `on`, `true` or `yes` on; `0`, `off`, `false` or `no`
//! off; `verify` makes each pipeline the manifest would pass over anyway and
//! warns of an entry whose name differs. Any other value warns and is on. Off
//! with the blobs off (`LARP_PIPELINE_BLOBS=0`) or kept in process.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const FILE: &str = "warm-manifest-v1.bin";
const MAGIC: &[u8; 8] = b"VICMAN01";
/// The first of the identity's parts: a change of the format or of what a
/// name follows from changes it.
const VERSION: &[u8] = b"warm-manifest-v1";
const IDENTITY: usize = 32;
const HEADER: usize = MAGIC.len() + IDENTITY;
const RECORD: usize = 32;

/// Variables of these names change nothing a blob's name follows from:
/// runtime knobs, logging, stall and crash diagnostics, and this switch
/// itself.
const RUNTIME_ONLY: [&str; 199] = [
    // Of the watch of late frames, the look at threads that stand: a part of its line.
    "LARP_LATE_STANDS",
    // The watch of late frames (`larp_loader::watch_late_frames`): lines in the log.
    "LARP_LATE_FRAMES",
    // A check of bytes bound (`crate::copycheck`): no pipeline changes.
    "LARP_COPY_CHECK",
    // Reads of buffer objects under an open write lock (`crate::bufobj`): when their bytes go up, not what shaders are;
    // and the check that counts them (`crate::hazard`).
    "LARP_OPEN_LOCK_LATE",
    "LARP_OPEN_LOCK_LATE_MB",
    "LARP_OPEN_LOCK_WAIT_US",
    "LARP_HAZARD_CHECK",
    "LARP_COMPACT_TEXTURES",
    "LARP_TEX_BLOCK_128",
    "LARP_OVERBUDGET_RECLAIM",
    "LARP_TEXTURE_ALLOC_INFO_CACHE",
    "LARP_TEXHEAP_FAST_SEARCH",
    "LARP_MIPS_READ_POOL",
    "LARP_HEAP_GROW_ONE",
    "LARP_HEAP_LOCKS",
    "LARP_KEPT_ANSWERS",
    "LARP_MEMO_LEND",
    "LARP_BYTE_VIEWS_KEPT",
    "LARP_KEPT_WIDE",
    "LARP_ROOT_SAME",
    "LARP_PREBUILD_MEMO",
    "LARP_POST_BUILD_POOL",
    "LARP_LINGER_MARKS",
    "LARP_MIRROR_ONCE",
    "LARP_UPLOAD_HEAP_RETAIN",
    "LARP_UPLOAD_ARENA_SHARED",
    "LARP_UPLOAD_ARENA_AHEAD",
    "LARP_ASYNC_RESIDENT",
    "LARP_PRELOAD",
    "LARP_KEEP_GRAPHICS_PIPELINES",
    "LARP_KEEP_DRAWN_PIPELINES",
    "LARP_KEEP_WORLD_LOAD",
    "LARP_QUAD_PREWARM",
    "LARP_QUAD_VARIANT_WAIT",
    "LARP_PIPELINE_WAIT_MS",
    "LARP_PIPELINE_HOLD_PRIORITY",
    "LARP_PIPELINE_BLOBS_MEMORY_MB",
    "LARP_WORKER_STACK_MB",
    "LARP_LOG",
    "LARP_CARD_TIMES",
    "LARP_TRACY_FINE",
    "LARP_TRACY_WAIT",
    "LARP_WARM_MANIFEST",
    "LARP_STALL_S",
    "LARP_STACKS",
    "LARP_STACKS_AT_KILL",
    "LARP_TITLE_WATCHDOG",
    "LARP_CAPTURE_FULL",
    // When pipeline blobs are written, not what.
    "LARP_BLOB_WRITER",
    "LARP_BLOB_FLUSH_S",
    // Where streamed geometry lives, not what pipelines are made.
    "LARP_GEOMETRY_TILED",
    // Thread priorities, scheduling and submission: no pipeline changes.
    "LARP_PROCESS_PRIORITY",
    "LARP_TITLE_PRIORITIES",
    "LARP_TITLE_PRIORITY_MAX",
    "LARP_HELPERS_RAISED",
    "LARP_HELPER_PRIORITY",
    "LARP_COMPUTE_AT_ONCE",
    "LARP_SENDPREP",
    "LARP_WC_NO_BACK",
    "LARP_COPY_WORKER_BATCH",
    "LARP_COPY_WORKER_MOST",
    // The upscaler, frame generation, Reflex and the sharpener run after the title's
    // passes and name no title pipeline, so a DLSS preset or frame generation changed
    // between the pre-compile and a run keeps every blob (Darner 66e0c0f).
    "LARP_UPSCALER",
    "LARP_UPSCALER_SCALE",
    "LARP_DLSS_PRESET",
    "LARP_DLSS_REMAKE_SETTLE_MS",
    "LARP_DLSS_PATH",
    "LARP_DLSS_JITTER",
    "LARP_DLSS_LOG",
    "LARP_FSR_PATH",
    "LARP_FSR_PRE_EXPOSURE",
    "LARP_FSR_AUTO_EXPOSURE",
    "LARP_DITTOSR_PATH",
    "LARP_FRAME_GENERATION",
    "LARP_FRAME_GENERATOR",
    "LARP_FG_BACKEND",
    "LARP_FG_PACE_MADE",
    "LARP_FG_HUDLESS",
    "LARP_MVFG_OFF",
    "LARP_STREAMLINE_DIR",
    "LARP_STREAMLINE_VERIFY",
    "LARP_STREAMLINE_LOG",
    "LARP_REFLEX",
    "LARP_REFLEX_SLEEP",
    // Whose wait comes before the title's tick (`crate::pace`).
    "LARP_OWN_PACE",
    "LARP_SHARPENING",
    "LARP_HEAP_COALESCE",
    "LARP_FEED_DIRECT",
    // Where a part of the title's graphics heap lies (`crate::heapsplit`): the same buffer for the card.
    "LARP_HEAP_SPLIT",
    "LARP_BUFOBJ_BAR",
    "LARP_BUFOBJ_BAR_MB",
    "LARP_ARENA_RESERVE",
    "LARP_ARENA_TO_TARGET",
    "LARP_TWIN_SKIP",
    "LARP_FOLD_SENDS",
    "LARP_SUBMIT_MERGE",
    // Frame generation through Streamline (`crate::slfg`): rests while the window is behind.
    "LARP_FG_PAUSE_BEHIND",
    "LARP_SUBMIT_AHEAD",
    "LARP_ASYNC_COMPUTE",
    "LARP_CATALOG_MMAP",
    "LARP_JOIN_WAKE",
    "LARP_FIRST_SPEED",
    "LARP_ALIAS_DIRECT",
    "LARP_DEFER_LISTS",
    "LARP_THIN_THREADS",
    "LARP_THIN_PRIORITY",
    "LARP_PRIORITY_BOOST",
    "LARP_THIN_CORES",
    // The driver's shader cache views out of the working set (Vertex drivercache).
    "LARP_DRIVER_CACHE_TRIM",
    "LARP_COMPILE_CRASH_GUARD",
    "LARP_DRIVER_CACHE_PRESSURE_MB",
    // Plug-in DLLs mapped into the title (a launcher's mods): no pipeline changes.
    "LARP_TITLE_PLUGINS",
    // The layer's rows in the title's own settings menu (`larp_hle::titlemenu`): no pipeline changes.
    "LARP_TITLE_MENU",
    // The bench run standing without the camera turning (`larp_hle` `benchrun`): which stick is held.
    "LARP_BENCH_STAND_STILL",
    // Owned copies placed in shared heaps or committed on their own (`crate::ownedslab`).
    "LARP_OWNED_SLAB",
    // How many pipeline workers an AMD host runs by default (`super::make`).
    "LARP_AMD_WORKER_CAP",
    // How many pipeline workers run (the Shader compile speed, `super::make`).
    "LARP_COMPILE_SPEED",
    // Water set A zeroed on the card at the title's clear (apps/larp copyback.rs).
    "LARP_WATER_CLEAR",
    // Indirect mesh records rewritten by our clamp, not the title's pipelines (indirect.rs).
    "LARP_MESH_ONE_DIM",
    // What LARP_MESH_CARRY moved in a folded mesh shader, on standard error: the translation is the same.
    "LARP_MESH_CARRY_REPORT",
    // The streaming pool's budget (Darner 6fad0617): what the title streams, not how.
    "LARP_STREAM_HARD_CAP",
    // A six-byte patch of the title's camera code (Darner 8d7b3f74): no pipeline changes.
    "LARP_TURN_LIMIT",
    // How indirect dispatches are split (the layer's own clamp pass), not what pipelines are made.
    "LARP_INDIRECT_SPLIT",
    "LARP_INDIRECT_UNREAD_PARTS",
    // Supersampling (Darner 3054daf6): the output's size and the present pass's
    // filter; pipelines are described the same at any size.
    "LARP_SUPERSAMPLING",
    "LARP_SUPERSAMPLING_MAX",
    "LARP_SUPERSAMPLING_FILTER",
    // The temporal pass's scene scale (Darner 43f6a740, c87806e6): a four-byte
    // patch of the title's data, the scene's size only.
    "LARP_NATIVE_1440P",
    "LARP_RENDER_1080P",
    // Darner 698373f4's hot-path parts, each opt-in for A/B: locks, waits and
    // allocations on the CPU side, no pipeline changes.
    "LARP_HOT_FENCE",
    "LARP_HOT_PACING",
    "LARP_HOT_LISTS",
    "LARP_HOT_BARRIERS",
    "LARP_HOT_KEEP",
    "LARP_HOT_PIPELINES",
    "LARP_HOT_RT_DECODE",
    "LARP_HOT_SHADOW",
    "LARP_HOT_LAYOUTS",
    "LARP_HOT_UPLOADS",
    "LARP_HOT_STORE_AHEAD",
    // Xbox impulse triggers (`larp_hle::impulse`): pad output only.
    "LARP_IMPULSE_TRIGGERS",
    "LARP_IMPULSE_GAIN",
    "LARP_IMPULSE_TEST",
    "LARP_IMPULSE_LOG",
    // The perf panel's GPU temperature row (`crate::host::temps`).
    "LARP_PANEL_GPU_TEMP",
    "LARP_MENU_LOOK",
    // DLSS Ray Reconstruction's preset and guide passes: NGX's and the layer's own passes
    // (`crate::dlss::rr`); `LARP_RR` itself changes translations and stays in.
    "LARP_RR_PRESET",
    "LARP_RR_BEFORE_TRANSPARENCY",
    "LARP_RR_DOF_GUIDE",
    "LARP_RR_SSS_GUIDE",
    "LARP_RR_GLASS_ALBEDO",
    "LARP_RR_GLASS_SMUDGE",
    "LARP_RR_GLASS_SMUDGE_MV",
    "LARP_RR_RESPONSIVITY",
    "LARP_RR_KEPT_LIGHT",
    // How the title averages its reflections (numbers of its constants; apps/larp `reflections`).
    "LARP_RT_REFLECTIONS",
    // Screen effects left out by title code patches (apps/larp run.rs `screen_patches`);
    // the shader ones (`LARP_NO_VIGNETTE` and the like) change translations and stay in.
    "LARP_NO_AIM_VIGNETTE",
    "LARP_NO_LENS_FLARE",
    // When an in-place top-level rebuild's holds reach the slots (`crate::rt::shown_built`).
    "LARP_RT_SWAP_AT_RECORD",
    // The streamed pool's refusal path parks instead of yielding (`crate::pager`).
    "LARP_REFUSAL_PARK",
    // The bench run and its per-frame record (`crate::route`, `crate::bench`).
    "LARP_BENCH",
    "LARP_BENCH_CSV",
    // The title's wall clock for the bench run (`larp_hle` modules::clock).
    "LARP_BENCH_CLOCK",
    // Set by the launcher on every start; none reaches a host description.
    // The title's frame-rate cap (`larp_game::settings`, a field of its settings).
    "LARP_FRAME_RATE",
    // HDR10 output: the swap chain's colour space and what the title is told of the
    // display. The title's targets name their formats in its own pipelines (the key),
    // and the present and overlay passes that draw to the swap chain are ours.
    "LARP_HDR",
    "LARP_HDR_PAPER_WHITE",
    // The memory line in the log (`crate::hostmem`).
    "LARP_MEMORY_LINE",
    // Input, button prompts (font hooks) and the store's owned add-ons.
    "LARP_MNK_BINDINGS",
    "LARP_CONTROLS",
    "LARP_PROMPTS",
    "LARP_OWNED",
    // Device-removed data (and the object names it turns on): device settings and reports.
    "LARP_D3D12_DRED",
    // Alias-pool sharing selects resources' backing memory, not what
    // pipelines are made (upstream 47cffcc3).
    "LARP_ALIAS_SHARE",
    // When ray tracing's reserved-buffer chunks are unmapped (`crate::sparse`).
    "LARP_RT_DEFER_UNMAP",
    // Zeros for every texture the title discards, not only the alias pool's (`crate::barriers`).
    "LARP_DISCARD_ZERO",
    // The log's writer thread (larp_core::logging).
    "LARP_SYNC_LOG",
    // Audio threads' placement and MMCSS (larp_hle placement).
    "LARP_AUDIO_CORES",
    "LARP_AUDIO_MMCSS",
    // How much the alias pool's host copies overlap where they share (`crate::poolheap`).
    "LARP_ALIAS_OVERLAP_LIMIT",
    "LARP_ALIAS_HDR_APART",
    // Whether translations' code stays in memory between makings (`super::code`): the same
    // code names and makes the pipelines either way.
    "LARP_DROP_PROGRAMS",
    "LARP_DROP_PROGRAMS_IDLE_S",
    // Where blobs and translations are kept on disk (`crate::pack`): in packed files or
    // one file each, the same bytes under the same names.
    "LARP_PACK_BLOBS",
    "LARP_PACK_SHADERS",
    "LARP_PACK_MOVE",
    // What a play start takes over from the settings menu's file (apps/larp `run::menu_choices`) and
    // `off-record warm` does not: the window, the pads, the panel, the advisor. With them in the identity the
    // first play after a pre-compile refused the list that had just been written, for any player with
    // one of these set. The choices that do change pipelines (LARP_RR, LARP_ANISO, LARP_SUN_RAYS) stay
    // in, and `off-record warm` takes them over too (`run::pipeline_choices`).
    "LARP_DISPLAY_MODE",
    "LARP_DS_HAPTICS",
    "LARP_DS_LIGHTBAR",
    "LARP_DS_TRIGGERS",
    "LARP_DS_TRIGGER_STRENGTH",
    "LARP_HAPTICS_GAIN_DB",
    "LARP_MFG_UNLOCKER",
    "LARP_NO_ADVISOR",
    "LARP_PANEL_COLOR",
    "LARP_PANEL_CORNER",
    "LARP_PANEL_OPACITY",
    "LARP_PANEL_SCALE",
    "LARP_PANEL_SMALL_DETAIL",
    "LARP_PERF_OVERLAY",
    "LARP_STRETCH",
];
/// Nor do those with these prefixes.
const RUNTIME_ONLY_PREFIXES: [&str; 2] = ["LARP_PRELOAD_", "LARP_LOG_"];

/// `LARP_WARM_MANIFEST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    On,
    Verify,
}

/// The words `LARP_WARM_MANIFEST` takes.
const WORDS: [&str; 9] = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];

/// `LARP_WARM_MANIFEST`'s mode: on unless an off word or `verify`; a value
/// that is none of [`WORDS`] warns (`larp_core::switch::word_in`) and is on.
fn parse_mode(value: Option<&OsStr>) -> Mode {
    match larp_core::switch::word_in("LARP_WARM_MANIFEST", value, &WORDS) {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("verify") => Mode::Verify,
        _ => Mode::On,
    }
}

/// What `Pending::make` does with a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Warm {
    /// Describes and makes it as without a manifest (`blobs::unless_on_disk`).
    Normal,
    /// Passes it over: its blob is on disk under the name the manifest has.
    Skip,
    /// Describes it as without a manifest and checks the name against it.
    Verify,
}

/// What `Pending::make` does with a pipeline made only for its blob
/// (`warming`), given whether the manifest has a name for it (`listed`) and
/// whether a blob of that name is on disk.
pub(crate) fn warm_decision(mode: Mode, warming: bool, listed: bool, on_disk: bool) -> Warm {
    if !warming || !listed || !on_disk {
        return Warm::Normal;
    }
    match mode {
        Mode::Off => Warm::Normal,
        Mode::On => Warm::Skip,
        Mode::Verify => Warm::Verify,
    }
}

/// Pipelines passed over by the manifest, and entries `verify` found wrong.
pub(crate) static SKIPPED: AtomicU64 = AtomicU64::new(0);
pub(crate) static MISMATCHED: AtomicU64 = AtomicU64::new(0);

type Entries = HashMap<[u8; 16], [u8; 16]>;

struct Loaded {
    mode: Mode,
    path: PathBuf,
    identity: [u8; IDENTITY],
    state: Mutex<State>,
}

struct State {
    entries: Entries,
    /// Changed since the file was read or written.
    dirty: bool,
}

static MANIFEST: OnceLock<Loaded> = OnceLock::new();
/// One save at a time, in the order their contents were taken.
static FLUSHING: Mutex<()> = Mutex::new(());

fn state(loaded: &Loaded) -> std::sync::MutexGuard<'_, State> {
    loaded.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the manifest of this build, if it is on (`make::listed`, before
/// the listed pipelines are queued; until then every pipeline is made as
/// without one). Hashes the executable, on the calling thread.
pub(crate) fn load() {
    if MANIFEST.get().is_some() {
        return;
    }
    let mode = parse_mode(std::env::var_os("LARP_WARM_MANIFEST").as_deref());
    if mode == Mode::Off {
        tracing::info!("pipeline warm manifest: off (LARP_WARM_MANIFEST)");
        return;
    }
    let Some(dir) = super::blobs::entries_dir() else {
        tracing::debug!("pipeline warm manifest: off, the pipelines' blobs are not kept on disk");
        return;
    };
    let began = std::time::Instant::now();
    let Some(identity) = identity_now(dir) else { return };
    let path = dir.join(FILE);
    let (entries, found) = match std::fs::read(&path) {
        Ok(bytes) => match decode(&bytes, &identity) {
            Some(entries) => (entries, "this build's"),
            None => (Entries::new(), "another build's, replaced at the next save"),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Entries::new(), "none"),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: not read, written anew");
            (Entries::new(), "unreadable")
        }
    };
    let count = entries.len();
    let loaded = Loaded { mode, path, identity, state: Mutex::new(State { entries, dirty: false }) };
    if MANIFEST.set(loaded).is_err() {
        return;
    }
    let ms = began.elapsed().as_millis() as u64;
    if count > 0 {
        tracing::info!(entries = count, ?mode, ms, "pipeline warm manifest: loaded, pipelines with a blob on disk are passed over undescribed");
    } else {
        tracing::debug!(file = found, ?mode, ms, "pipeline warm manifest: no entries");
    }
}

/// The mode of a loaded manifest; [`Mode::Off`] without one.
pub(crate) fn mode() -> Mode {
    MANIFEST.get().map_or(Mode::Off, |loaded| loaded.mode)
}

/// The blob's name the manifest has for the title pipeline with `key`.
pub(crate) fn expected(key: &str) -> Option<String> {
    let loaded = MANIFEST.get()?;
    let key = hex16(key)?;
    let name = *state(loaded).entries.get(&key)?;
    Some(to_hex(&name))
}

/// The title pipeline with `key` was made, loaded or passed over under the
/// blob's name `name` (`blobs::take_last_name`). A key or name that is not
/// 32 lower-case hex digits is not kept. A name that holds this run's own
/// static sampler places (`run_own`, `super::samplers::take_run_own`) is not
/// kept either, and drops the key's entry: a later run never reads that blob,
/// and would pass the pipeline over for an older one of another name.
pub(crate) fn note(key: &str, name: Option<String>, run_own: bool) {
    let Some(loaded) = MANIFEST.get() else { return };
    let mut state = state(loaded);
    if described_into(&mut state.entries, key, name.as_deref(), run_own) {
        state.dirty = true;
    }
}

/// [`note`] in `entries`; whether that changed them.
fn described_into(entries: &mut Entries, key: &str, name: Option<&str>, run_own: bool) -> bool {
    if run_own {
        return hex16(key).is_some_and(|key| entries.remove(&key).is_some());
    }
    name.is_some_and(|name| note_into(entries, key, name))
}

/// Puts `key`'s `name` in `entries`; whether that changed them.
fn note_into(entries: &mut Entries, key: &str, name: &str) -> bool {
    let (Some(key), Some(name)) = (hex16(key), hex16(name)) else { return false };
    entries.insert(key, name) != Some(name)
}

/// Drops the entry of the title pipeline with `key`.
pub(crate) fn forget(key: &str) {
    let (Some(loaded), Some(key)) = (MANIFEST.get(), hex16(key)) else { return };
    let mut state = state(loaded);
    if state.entries.remove(&key).is_some() {
        state.dirty = true;
    }
}

/// `verify`: whether the name the pipeline with `key` was described under
/// (`actual`) is the one the manifest has; a mismatch is counted and said.
pub(crate) fn verified(key: &str, expected: &str, actual: Option<&str>) -> bool {
    if actual == Some(expected) {
        return true;
    }
    let n = MISMATCHED.fetch_add(1, Ordering::Relaxed);
    if n < 16 {
        tracing::warn!(
            pipeline = key,
            expected,
            actual = actual.unwrap_or("none"),
            "pipeline warm manifest: an entry names another blob than the pipeline's (LARP_WARM_MANIFEST=verify), it is replaced"
        );
    }
    false
}

/// Writes the manifest if it changed (`blobs::save_created`): the number of
/// entries written, `None` without a manifest or a change. A failed write
/// is tried again at the next save.
pub(crate) fn flush() -> Option<io::Result<usize>> {
    let loaded = MANIFEST.get()?;
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let entries: Vec<([u8; 16], [u8; 16])> = {
        let mut state = state(loaded);
        if !state.dirty {
            return None;
        }
        state.dirty = false;
        state.entries.iter().map(|(k, v)| (*k, *v)).collect()
    };
    let count = entries.len();
    let bytes = encode(&loaded.identity, entries);
    match write_whole(&loaded.path, &bytes) {
        Ok(()) => {
            tracing::debug!(
                entries = count,
                skipped = SKIPPED.load(Ordering::Relaxed),
                mismatched = MISMATCHED.load(Ordering::Relaxed),
                "pipeline warm manifest: written"
            );
            Some(Ok(count))
        }
        Err(e) => {
            state(loaded).dirty = true;
            Some(Err(e))
        }
    }
}

/// The file's entries, if it is a manifest of `identity`.
fn decode(bytes: &[u8], identity: &[u8; IDENTITY]) -> Option<Entries> {
    if bytes.len() < HEADER || &bytes[..MAGIC.len()] != MAGIC || bytes[MAGIC.len()..HEADER] != identity[..] {
        return None;
    }
    let mut entries = Entries::new();
    // `chunks_exact` leaves a torn last record out.
    for record in bytes[HEADER..].chunks_exact(RECORD) {
        let (key, name) = record.split_at(16);
        if let (Ok(key), Ok(name)) = (key.try_into(), name.try_into()) {
            entries.insert(key, name);
        }
    }
    Some(entries)
}

/// The file of `entries` (in sorted order, so that one content is one file).
fn encode(identity: &[u8; IDENTITY], mut entries: Vec<([u8; 16], [u8; 16])>) -> Vec<u8> {
    entries.sort_unstable();
    let mut bytes = Vec::with_capacity(HEADER + entries.len() * RECORD);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(identity);
    for (key, name) in entries {
        bytes.extend_from_slice(&key);
        bytes.extend_from_slice(&name);
    }
    bytes
}

/// Writes `bytes` to a temporary name beside `path`, renamed over it when
/// whole: the file under `path` is always a whole one.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_file_name(format!("warm-manifest-v1.{}.tmp", std::process::id()));
    let written = File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_data()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// 32 lower-case hex digits as 16 bytes; `None` for anything else.
fn hex16(text: &str) -> Option<[u8; 16]> {
    let digits = text.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0u8; 16];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(bytes)
}

fn to_hex(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(32), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// What a blob's name follows from, beyond the title pipeline's key.
#[derive(Clone)]
struct Parts {
    /// The blobs' folder (adapter, driver and PIX mode, or vkd3d-proton's host).
    dir: Vec<u8>,
    /// The executable's hash: the translator, the host's description of a
    /// pipeline and every other compiled part.
    exe: [u8; 32],
    /// The translation's settings ([`translation_settings`]); its sources
    /// are in [`Parts::exe`].
    translation: [u8; 32],
    diagnostics: bool,
    /// The shader replacements (`crate::shader_replace::identity`).
    replacements: [u8; 32],
    /// The NVIDIA driver's version and whether the GPU is a Blackwell
    /// (they choose a replacement's variant).
    driver: Option<u32>,
    blackwell: bool,
    /// What the static samplers' places in a name are this run
    /// (`super::samplers::identity`): the list's, none, or this run's own.
    samplers: &'static [u8],
    /// The loaded D3D12 runtime's modules: path, size and time.
    modules: [Vec<u8>; 2],
    /// The `LARP_` and `VKD3D_` variables that may change a description.
    env: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Parts {
    fn identity(&self) -> [u8; IDENTITY] {
        let mut hash = blake3::Hasher::new();
        let mut part = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(VERSION);
        part(&self.dir);
        part(&self.exe);
        part(&self.translation);
        part(&[u8::from(self.diagnostics)]);
        part(&self.replacements);
        let mut driver = vec![u8::from(self.driver.is_some())];
        driver.extend_from_slice(&self.driver.unwrap_or(0).to_le_bytes());
        driver.push(u8::from(self.blackwell));
        part(&driver);
        part(self.samplers);
        for module in &self.modules {
            part(module);
        }
        part(&(self.env.len() as u64).to_le_bytes());
        for (key, value) in &self.env {
            part(key);
            part(value);
        }
        *hash.finalize().as_bytes()
    }
}

/// This run's identity, `None` (no manifest) if the executable cannot be read.
fn identity_now(dir: &Path) -> Option<[u8; IDENTITY]> {
    let exe = match exe_hash() {
        Ok(exe) => exe,
        Err(e) => {
            tracing::warn!(error = %e, "pipeline warm manifest: off, the executable cannot be read");
            return None;
        }
    };
    let host = crate::host::host();
    let parts = Parts {
        dir: dir.as_os_str().as_encoded_bytes().to_vec(),
        exe,
        translation: translation_settings(),
        diagnostics: cfg!(feature = "diagnostics"),
        replacements: crate::shader_replace::identity(),
        driver: host.and_then(|h| h.nvidia_driver_version()),
        blackwell: host.is_some_and(|h| h.is_nvidia_blackwell()),
        // After the host is made: its device primes the samplers.
        samplers: super::samplers::identity(),
        modules: [module("d3d12.dll"), module("D3D12Core.dll")],
        env: blob_env(std::env::vars_os()),
    };
    Some(parts.identity())
}

/// The settings a translation runs with, as the shader cache's identity
/// takes them in: `build` in `crate::shader_cache` hashes the translator's
/// sources (`larp_shader::sources`), its own source,
/// the loop limit (`larp_shader::emit::loop_limit`), the view heap's null
/// slot (`view_heap_limit`) and the end of the title's slots there
/// (`view_title_limit`), whether the host runs waves of 32
/// (`host_uses_wave32`), the host's float lowering mode
/// (`host_float_bits`), whether the host is NVIDIA's (`host_nvidia`),
/// AMD's (`host_amd`) and runs native 16-bit operations (`host_native_16bit`),
/// every switch a translation reads
/// (`larp_shader::SWITCHES`) and the clean-up passes (`shader_opt`). This
/// hashes the same settings, by the same accessors, the switches by name
/// whatever their prefix, so none is left to [`blob_env`]; the sources, that
/// file are in the executable's hash
/// ([`Parts::exe`]). Not `build`'s hash itself: that file is left as it is.
/// An input added to `build` is to be added here.
fn translation_settings() -> [u8; 32] {
    translation_settings_for(larp_shader::emit::host_float_bits())
}

/// [`translation_settings`], with the host's float bits given so a test can
/// prove they change the identity.
fn translation_settings_for(float_bits: u32) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&larp_shader::emit::loop_limit().to_le_bytes());
    // The view heap's limits follow from the host's regions, known once
    // they are probed (as the shader cache's identity probes them).
    crate::descriptor::host::probe_view_limit();
    hash.update(&larp_shader::emit::view_heap_limit().to_le_bytes());
    hash.update(&larp_shader::emit::view_title_limit().to_le_bytes());
    hash.update(&[u8::from(larp_shader::emit::host_uses_wave32())]);
    // `LARP_HOST_FLOAT`: the shader cache hashes it, so a warm entry made
    // under another mode must not be reused.
    hash.update(&float_bits.to_le_bytes());
    hash.update(&[u8::from(larp_shader::emit::host_nvidia())]);
    // AMD's and native 16-bit operations: `OPT_F16_OPS` follows from them.
    hash.update(&[u8::from(larp_shader::emit::host_amd())]);
    hash.update(&[u8::from(larp_shader::emit::host_native_16bit())]);
    hash.update(&larp_shader::emit::shader_opt().to_le_bytes());
    hash.update(&(larp_shader::SWITCHES.len() as u64).to_le_bytes());
    for name in larp_shader::SWITCHES {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        match std::env::var_os(name) {
            Some(value) => {
                let value = value.as_encoded_bytes();
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value);
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    // `LARP_NO_LIVE_QUADS` as it comes out on this host (an AMD card's default included),
    // as the shader cache keys it: only where it takes programs.
    if let Some(value) = larp_shader::emit::no_live_quads_key() {
        hash.update(b"LARP_NO_LIVE_QUADS=");
        hash.update(value.as_bytes());
        hash.update(&[0]);
    }
    // The AMD switches on on this host, as the shader cache keys them: only where one is on.
    if let Some(value) = larp_shader::emit::amd_switches_key() {
        hash.update(b"AMD_SWITCHES=");
        hash.update(value.as_bytes());
        hash.update(&[0]);
    }
    // `LARP_WAVE_ROWS` as the card answered it (`crate::waverows`): the shader cache keys the
    // programs it changes on it (their rules, tag 26), so the names of their pipelines follow
    // from it. Only where the answer is yes: every other identity is what it was.
    wave_rows_setting(&mut hash, larp_shader::emit::wave_rows::asked() && larp_shader::emit::wave_rows::host_wave_rows());
    *hash.finalize().as_bytes()
}

/// [`translation_settings_for`]'s part for `LARP_WAVE_ROWS`: something only where the form is
/// on (`rows`: asked for, and the card laid its probes out as rows).
fn wave_rows_setting(hash: &mut blake3::Hasher, rows: bool) {
    if rows {
        hash.update(b"WAVE_ROWS=1");
        hash.update(&[0]);
    }
}

fn exe_hash() -> io::Result<[u8; 32]> {
    let file = File::open(std::env::current_exe()?)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)?;
    Ok(*hash.finalize().as_bytes())
}

/// The loaded module `name`: its path and the bytes of its file, or that it
/// is not loaded.
fn module(name: &str) -> Vec<u8> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    const ROOM: usize = 32_768;
    let mut out = name.as_bytes().to_vec();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken.
    let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if handle.is_null() {
        out.extend_from_slice(b": not loaded");
        return out;
    }
    let mut path = vec![0u16; ROOM];
    // SAFETY: a module's handle and a buffer of the length given.
    let length = unsafe { GetModuleFileNameW(handle, path.as_mut_ptr(), ROOM as u32) } as usize;
    // The whole buffer: a path cut short.
    let Some(path) = path.get(..length).filter(|p| !p.is_empty() && p.len() < ROOM) else {
        out.extend_from_slice(b": no path");
        return out;
    };
    let path = PathBuf::from(OsString::from_wide(path));
    out.extend_from_slice(b": ");
    out.extend_from_slice(path.as_os_str().as_encoded_bytes());
    match module_bytes(&path) {
        Ok(identity) => {
            out.push(1);
            out.extend_from_slice(&identity);
        }
        Err(e) => {
            out.push(0);
            out.extend_from_slice(format!(" unreadable {:?}", e.kind()).as_bytes());
        }
    }
    out
}

/// The bytes of the file at `path`, hashed: a replaced module changes this
/// even when its size and modification time are put back.
fn module_bytes(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(&mut file)?;
    Ok(*hash.finalize().as_bytes())
}

/// Whether a run with the variable `key` set takes the warm list of a run without it, and the other
/// way round: for the tests of what sets variables (apps/larp's menu choices).
pub fn changes_no_pipeline(key: &str) -> bool {
    !affects_blobs(OsStr::new(key))
}

/// Whether the variable `key` may change what a pipeline is described as.
fn affects_blobs(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    (key.starts_with("LARP_") || key.starts_with("VKD3D_"))
        && !RUNTIME_ONLY.contains(&key.as_str())
        && !RUNTIME_ONLY_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

/// Those of `vars` that [`affects_blobs`], sorted by name and value.
fn blob_env(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut env: Vec<_> = vars
        .filter(|(key, _)| affects_blobs(key))
        .map(|(key, value)| (key.as_encoded_bytes().to_vec(), value.as_encoded_bytes().to_vec()))
        .collect();
    env.sort();
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts() -> Parts {
        Parts {
            dir: b"C:/cache/pipelines/blobs-windows-v1-x".to_vec(),
            exe: [1; 32],
            translation: [2; 32],
            diagnostics: false,
            replacements: [3; 32],
            driver: Some(61664),
            blackwell: false,
            samplers: b"title places",
            modules: [b"d3d12.dll: C:/w/d3d12.dll".to_vec(), b"D3D12Core.dll: not loaded".to_vec()],
            env: vec![(b"LARP_X".to_vec(), b"1".to_vec())],
        }
    }

    #[test]
    fn a_host_float_mode_changes_the_translation_identity() {
        // `shader_cache::build` hashes the same bits; a warm entry made under
        // one mode must not be reused under another.
        assert_ne!(translation_settings_for(0), translation_settings_for(1));
        assert_ne!(translation_settings_for(1), translation_settings_for(0b111));
        assert_eq!(translation_settings_for(0b101), translation_settings_for(0b101));
    }

    #[test]
    fn a_module_is_identified_by_its_bytes() {
        // A replaced module with the same size and time must change this.
        let dir = std::env::temp_dir().join(format!("larp-module-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("module.dll");
        std::fs::write(&path, b"abcd").unwrap();
        let first = module_bytes(&path).unwrap();
        let before = std::fs::metadata(&path).unwrap();
        std::fs::write(&path, b"abce").unwrap();
        // The point of the test: the bytes change, the size and the time do
        // not, so the old path/size/mtime identity would not see it.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        let second = module_bytes(&path).unwrap();
        assert_ne!(first, second);
        std::fs::write(&path, b"abcd").unwrap();
        assert_eq!(first, module_bytes(&path).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_part_changes_the_identity() {
        type Flip = fn(&mut Parts);
        let flips: [(&str, Flip); 15] = [
            ("dir", |p| p.dir.push(b'2')),
            ("exe", |p| p.exe[31] ^= 1),
            ("translation settings", |p| p.translation[0] ^= 1),
            ("diagnostics", |p| p.diagnostics = true),
            ("replacements", |p| p.replacements[5] ^= 1),
            ("driver version", |p| p.driver = Some(61665)),
            ("driver unknown", |p| p.driver = None),
            ("blackwell", |p| p.blackwell = true),
            // The static samplers' places: a refused list, or no order kept.
            ("samplers refused", |p| p.samplers = b"this run's places"),
            ("samplers unordered", |p| p.samplers = b"unordered"),
            ("d3d12", |p| p.modules[0].push(b'!')),
            ("d3d12core", |p| p.modules[1] = b"D3D12Core.dll: C:/w/D3D12Core.dll".to_vec()),
            ("env value", |p| p.env[0].1 = b"2".to_vec()),
            ("env added", |p| p.env.push((b"VKD3D_CONFIG".to_vec(), b"fault".to_vec()))),
            // Length prefixes: moving a byte between parts is a change.
            ("env split", |p| p.env[0] = (b"LARP_X1".to_vec(), Vec::new())),
        ];
        let base = parts().identity();
        assert_eq!(base, parts().identity(), "deterministic");
        let mut seen = std::collections::HashSet::from([base]);
        for (name, flip) in flips {
            let mut p = parts();
            flip(&mut p);
            assert!(seen.insert(p.identity()), "{name} did not change the identity");
        }
    }

    #[test]
    fn the_environment_leaves_out_runtime_knobs() {
        let vars = [
            "LARP_ASYNC_RESIDENT", "LARP_UPLOAD_ARENA_SHARED", "LARP_UPLOAD_ARENA_AHEAD", "LARP_HEAP_GROW_ONE",
            "LARP_UPLOAD_HEAP_RETAIN", "LARP_MIPS_READ_POOL",
            "LARP_TEXTURE_ALLOC_INFO_CACHE", "LARP_TEXHEAP_FAST_SEARCH", "LARP_TEX_BLOCK_128",
            "LARP_OVERBUDGET_RECLAIM", "LARP_COMPACT_TEXTURES",
            "LARP_PRELOAD", "LARP_PRELOAD_FLUSH_S", "LARP_KEEP_GRAPHICS_PIPELINES", "LARP_KEEP_DRAWN_PIPELINES",
            "LARP_KEEP_WORLD_LOAD", "LARP_QUAD_PREWARM", "LARP_QUAD_VARIANT_WAIT", "LARP_PIPELINE_BLOBS_MEMORY_MB",
            "LARP_PIPELINE_WAIT_MS", "LARP_PIPELINE_HOLD_PRIORITY", "LARP_WORKER_STACK_MB", "LARP_LOG",
            "LARP_LOG_FILE", "LARP_CARD_TIMES", "LARP_WARM_MANIFEST", "larp_log", "PATH", "LARPX",
            "LARP_SHADER_REPLACE", "VKD3D_CONFIG", "LARP_PRELOADX", "Larp_Pipeline_Blobs",
        ];
        let env = blob_env(vars.iter().rev().map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<&[u8]> = env.iter().map(|(k, _)| k.as_slice()).collect();
        assert_eq!(names, [&b"LARP_PRELOADX"[..], b"LARP_SHADER_REPLACE", b"Larp_Pipeline_Blobs", b"VKD3D_CONFIG"]);
    }

    #[test]
    fn changing_tracy_settings_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("LARP_TRACY_FINE", "1"),
            ("LARP_TRACY_WAIT", "10"),
            ("LARP_ALIAS_SHARE", "0"),
            ("LARP_ALIAS_SHARE", "1"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
    }

    /// The card's yes to `LARP_WAVE_ROWS` is a translation setting; its no, and the switch
    /// off, leave the settings as they were before the rule.
    #[test]
    fn the_wave_rows_answer_is_a_translation_setting_only_when_yes() {
        let with = |rows: bool| {
            let mut hash = blake3::Hasher::new();
            hash.update(b"the settings before it");
            wave_rows_setting(&mut hash, rows);
            *hash.finalize().as_bytes()
        };
        let before = *blake3::Hasher::new().update(b"the settings before it").finalize().as_bytes();
        assert_eq!(with(false), before);
        assert_ne!(with(true), before);
    }

    /// The stall, stack-dump and watchdog switches only change what a run
    /// reports or whether the title's watchdog may end it, so turning one on
    /// for a diagnostic run keeps the normal run's manifest, and the other
    /// way round. A description input still changes the identity.
    #[test]
    fn diagnostic_switches_keep_the_warm_manifest() {
        let with = |extra: Option<(&str, &str)>| {
            let mut p = parts();
            let vars = [("LARP_SHADER_REPLACE", "1")].into_iter().chain(extra);
            p.env = blob_env(vars.map(|(k, v)| (OsString::from(k), OsString::from(v))));
            p.identity()
        };
        let base = with(None);
        for (key, value) in [
            ("LARP_STALL_S", "20"),
            ("LARP_STALL_S", "0"),
            ("LARP_STACKS", "10,60"),
            ("LARP_STACKS_AT_KILL", "1"),
            ("LARP_TITLE_WATCHDOG", "0"),
        ] {
            assert_eq!(with(Some((key, value))), base, "{key}={value} changed the identity");
        }
        assert_ne!(with(Some(("LARP_RESOLUTION", "3840x2160"))), base);
    }

    /// No runtime knob, by name or prefix, leaves out of the identity a
    /// variable a blob's name follows from: the translator's switches, the
    /// shader replacements, or the blobs' own switch.
    #[test]
    fn runtime_knobs_never_name_a_description_input() {
        let inputs = larp_shader::SWITCHES.iter().copied().chain(["LARP_SHADER_REPLACE", "LARP_PIPELINE_BLOBS"]);
        for input in inputs {
            assert!(affects_blobs(OsStr::new(input)), "{input} is left out of the identity");
            assert!(!RUNTIME_ONLY.contains(&input), "{input} is listed as runtime-only");
        }
        for knob in RUNTIME_ONLY {
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
    }

    /// Ray Reconstruction and the screen effects the translator leaves out change the
    /// title's programs: in the identity. Their host-side knobs keep every blob.
    #[test]
    fn rr_and_screen_effect_switches_split_as_they_change_programs() {
        for input in ["LARP_RR", "LARP_NO_VIGNETTE", "LARP_NO_SCREEN_OVERLAY", "LARP_NO_SCREEN_GRADIENT", "LARP_NO_DOF", "LARP_NO_HEAT_HAZE", "LARP_POSTFX_GRID"] {
            assert!(affects_blobs(OsStr::new(input)), "{input}");
        }
        for knob in ["LARP_RR_PRESET", "LARP_RR_GLASS_SMUDGE", "LARP_NO_AIM_VIGNETTE", "LARP_NO_LENS_FLARE"] {
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
    }

    /// The switches the launcher sets on every start keep the warm manifest: a
    /// changed fps cap or paper white is no new identity. The size of the output
    /// stays in.
    #[test]
    fn launcher_switches_keep_the_manifest() {
        for knob in [
            "LARP_FRAME_RATE",
            "LARP_HDR",
            "LARP_HDR_PAPER_WHITE",
            "LARP_MEMORY_LINE",
            "LARP_MNK_BINDINGS",
            "LARP_CONTROLS",
            "LARP_PROMPTS",
            "LARP_OWNED",
            "LARP_D3D12_DRED",
            "LARP_COMPILE_SPEED",
        ] {
            assert!(RUNTIME_ONLY.contains(&knob), "{knob}");
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
        assert!(affects_blobs(OsStr::new("LARP_RESOLUTION")));
    }

    /// What only a play start sets, from the settings menu's file, keeps the list the pre-compile
    /// wrote; what changes pipelines does not.
    #[test]
    fn the_menus_window_pad_and_panel_choices_keep_the_manifest() {
        let of = |name: &str| (OsString::from(name), OsString::from("1"));
        let warm = blob_env([of("LARP_RR")].into_iter());
        let play = [
            "LARP_RR", "LARP_DISPLAY_MODE", "LARP_DS_HAPTICS", "LARP_DS_LIGHTBAR", "LARP_DS_TRIGGERS",
            "LARP_DS_TRIGGER_STRENGTH", "LARP_HAPTICS_GAIN_DB", "LARP_MFG_UNLOCKER", "LARP_NO_ADVISOR", "LARP_PANEL_COLOR",
            "LARP_PANEL_CORNER", "LARP_PANEL_OPACITY", "LARP_PANEL_SCALE", "LARP_PANEL_SMALL_DETAIL", "LARP_PERF_OVERLAY",
            "LARP_STRETCH",
        ];
        assert_eq!(blob_env(play.into_iter().map(of)), warm);
        for input in ["LARP_ANISO", "LARP_SUN_RAYS"] {
            assert_ne!(blob_env(["LARP_RR", input].into_iter().map(of)), warm, "{input}");
        }
    }

    fn name(n: u8) -> [u8; 16] {
        [n; 16]
    }

    #[test]
    fn the_file_round_trips_and_reads_safely() {
        let identity = [7u8; IDENTITY];
        let entries = vec![(name(1), name(2)), (name(3), name(4)), (name(5), name(6))];
        let bytes = encode(&identity, entries.clone());
        assert_eq!(bytes.len(), HEADER + 3 * RECORD);
        let expected: Entries = entries.iter().copied().collect();
        assert_eq!(decode(&bytes, &identity), Some(expected.clone()));
        // Sorted: one content is one file.
        assert_eq!(bytes, encode(&identity, entries.iter().rev().copied().collect()));

        // A torn last record is left out.
        let mut torn = bytes.clone();
        torn.extend_from_slice(&[9; RECORD - 1]);
        assert_eq!(decode(&torn, &identity), Some(expected.clone()));

        // Another build's, another format's, or no manifest at all.
        assert_eq!(decode(&bytes, &[8u8; IDENTITY]), None);
        let mut magic = bytes.clone();
        magic[0] ^= 1;
        assert_eq!(decode(&magic, &identity), None);
        assert_eq!(decode(&bytes[..HEADER - 1], &identity), None);
        assert_eq!(decode(&bytes[..HEADER], &identity), Some(Entries::new()));

        // Of two records of one key, the later wins.
        let mut twice = bytes.clone();
        twice.extend_from_slice(&name(3));
        twice.extend_from_slice(&name(9));
        assert_eq!(decode(&twice, &identity).unwrap().get(&name(3)), Some(&name(9)));

        // Written whole and read back.
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-manifest-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        write_whole(&path, &bytes).unwrap();
        write_whole(&path, &twice).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), twice);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_32_hex_digit_keys_and_names_are_kept() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        assert_eq!(hex16(key).map(|b| to_hex(&b)).as_deref(), Some(key));
        let mut entries = Entries::new();
        assert!(note_into(&mut entries, key, name));
        assert!(!note_into(&mut entries, key, name), "the same entry is no change");
        for bad in [
            "",
            "abc",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdé",
        ] {
            assert_eq!(hex16(bad), None, "{bad:?}");
            assert!(!note_into(&mut entries, bad, name));
            assert!(!note_into(&mut entries, key, bad));
        }
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.get(&hex16(key).unwrap()).map(to_hex).as_deref(), Some(name));
    }

    /// A name with this run's own static sampler places (`super::samplers`)
    /// is never kept: the next run would find this run's blob on disk under
    /// it and pass over a pipeline whose name by then is another.
    #[test]
    fn a_name_of_this_runs_own_is_never_kept_and_drops_the_entry() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        let later = "00112233445566778899aabbccddeeff";
        let mut entries = Entries::new();
        assert!(!described_into(&mut entries, key, Some(name), true), "nothing to drop");
        assert!(entries.is_empty());
        assert!(described_into(&mut entries, key, Some(name), false));
        assert!(!described_into(&mut entries, key, None, false), "no name leaves the entry");
        assert_eq!(entries.get(&hex16(key).unwrap()).map(to_hex).as_deref(), Some(name));
        // Described again under this run's own name: the older entry goes.
        assert!(described_into(&mut entries, key, Some(later), true));
        assert!(entries.is_empty());
        assert!(!described_into(&mut entries, key, None, true));
        assert!(!described_into(&mut entries, "not a key", Some(name), true));
    }

    #[test]
    fn the_decision_passes_over_only_a_listed_blob_only_pipeline_on_disk() {
        for mode in [Mode::Off, Mode::On, Mode::Verify] {
            for warming in [false, true] {
                for listed in [false, true] {
                    for on_disk in [false, true] {
                        let expected = match (mode, warming && listed && on_disk) {
                            (Mode::On, true) => Warm::Skip,
                            (Mode::Verify, true) => Warm::Verify,
                            _ => Warm::Normal,
                        };
                        assert_eq!(
                            warm_decision(mode, warming, listed, on_disk),
                            expected,
                            "{mode:?} warming={warming} listed={listed} on_disk={on_disk}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_switch_reads_off_verify_and_on() {
        let mode = |value: Option<&str>| parse_mode(value.map(OsStr::new));
        for off in ["0", "off", "OFF", " false ", "no", "No", "0\r"] {
            assert_eq!(mode(Some(off)), Mode::Off, "{off:?}");
        }
        assert_eq!(mode(Some("verify")), Mode::Verify);
        assert_eq!(mode(Some(" Verify")), Mode::Verify);
        for on in [None, Some("1"), Some(""), Some(" "), Some("on"), Some("TRUE"), Some("yes")] {
            assert_eq!(mode(on), Mode::On, "{on:?}");
        }
        // Not one of the words: warned of, and on.
        for bogus in ["2", "disabled", "verify-all", "\"0\""] {
            assert_eq!(mode(Some(bogus)), Mode::On, "{bogus:?}");
        }
    }
}
