//! A watch on the title's per-frame table of model handles
//! (`larp_game::hooks::ModelSlots`), for the hang that ends in the title's
//! watchdog (a write to address 0 at image +0x2215C35 some 25 s after the
//! last frame): a view's finish job looks a model's handle up in the table
//! with a probe that stops only when it finds the handle, so a handle that
//! is not there loops for ever; the table's clear waits for that reader, the
//! title's main thread waits for the clear, and no frame begins again.
//!
//! Each lookup is probed first here with the stop the title's probe lacks
//! (a group with an empty control byte ends the search: the table is never
//! erased from, only cleared whole). A handle not found is probed again for
//! a short while (an insert on another thread may be under way), then told
//! once with what decides why it is missing: the handle's pool, slot and
//! generation; whether the slot is in the table under another generation;
//! whether and when the handle was last inserted, counted in clears; the
//! table's size and its readers. The inserts and the clears are counted
//! (inserts and growths while views read the table as well), and a line
//! every 900 clears (about 30 s) sums them up.
//!
//! On unless `LARP_MODEL_SLOTS_CHECK=0`. `LARP_MODEL_SLOTS_SKIP=1` (a
//! workaround, off by default) leaves a missing handle's draw item out of
//! the view instead of calling the title's lookup, which would loop.
//!
//! The fix for that hang: the title's pool flush (`ModelSlots::flush`),
//! which gives freed slots their next generation, waits here until no view
//! reads the table, as the title's own clear does. The streaming requests'
//! remove phases flush the pools while views of the frame may still run
//! (at a cutscene cut, a tester's run of 12-07); with the wait nothing is left out, the
//! slots are only recycled after the views. On unless
//! `LARP_MODEL_SLOTS_FLUSH_WAIT=0`, apart from the check's switch.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use larp_game::hooks::ModelSlots;

/// The build's table and the image's base, set before the first detour is
/// placed.
static TABLE: OnceLock<(ModelSlots, usize)> = OnceLock::new();

/// The functions as they were, by the indices below.
static ORIGINALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
const LOOKUP: usize = 0;
const INSERT: usize = 1;
const CLEAR: usize = 2;
const FLUSH: usize = 3;

/// Bytes of one group: 16 control bytes, then 16 entries of 8 bytes.
const GROUP: usize = 0x90;
/// The key's pool and slot, without its generation.
const SLOT_BITS: u32 = 0x3F_FFFF;

/// Clears finished: the epoch the inserts are stamped with.
static CLEARS: AtomicU64 = AtomicU64::new(0);
/// Clears under way (waiting for the readers, or emptying the table).
static CLEARING: AtomicU32 = AtomicU32::new(0);
/// Inserts in all; of them, those made while views read the table.
static INSERTS: AtomicU64 = AtomicU64::new(0);
static INSERTS_READ: AtomicU64 = AtomicU64::new(0);
/// Growths of the table (a new array); of them, those while views read it.
static GROWS: AtomicU64 = AtomicU64::new(0);
static GROWS_READ: AtomicU64 = AtomicU64::new(0);
/// Lookups whose handle was not in the table: found after the wait, and
/// not found.
static LATE: AtomicU64 = AtomicU64::new(0);
static MISSING: AtomicU64 = AtomicU64::new(0);
/// The last insert of each handle by a hash of it: the key in the high
/// half, the low 32 bits of the clear epoch in the low half.
const RECENT: usize = 1 << 16;
static INSERTED: [AtomicU64; RECENT] = [const { AtomicU64::new(0) }; RECENT];

/// How long a handle not found is probed again before it counts as missing.
const RETRY: Duration = Duration::from_millis(5);
/// Missing handles told in full; late ones told.
const TOLD_MISSING: u64 = 16;
const TOLD_LATE: u64 = 8;
/// Clears between summary lines (about 30 s at 30 frames a second).
const SUMMARY_EVERY: u64 = 900;

/// Pool flushes in all; of them, those that found views reading the table
/// and waited, and those that gave up waiting. The wait's total and its
/// longest, in microseconds.
static FLUSHES: AtomicU64 = AtomicU64::new(0);
static FLUSH_WAITS: AtomicU64 = AtomicU64::new(0);
static FLUSH_GAVE_UP: AtomicU64 = AtomicU64::new(0);
static FLUSH_WAITED_US: AtomicU64 = AtomicU64::new(0);
static FLUSH_LONGEST_US: AtomicU64 = AtomicU64::new(0);
/// The longest a flush waits for the views. A view finish takes well under
/// a frame; a wait this long means a view that cannot finish (or one on the
/// flushing thread itself), and the flush goes ahead as the title would.
const FLUSH_WAIT_MOST: Duration = Duration::from_secs(2);
/// Waits told one by one.
const TOLD_WAITS: u64 = 8;

fn flush_wait() -> bool {
    static WAIT: OnceLock<bool> = OnceLock::new();
    *WAIT.get_or_init(|| {
        std::env::var("LARP_MODEL_SLOTS_FLUSH_WAIT").map_or(true, |v| v.trim() != "0")
    })
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_MODEL_SLOTS_CHECK").map_or(true, |v| v.trim() != "0"))
}

fn skip() -> bool {
    static SKIP: OnceLock<bool> = OnceLock::new();
    *SKIP.get_or_init(|| std::env::var("LARP_MODEL_SLOTS_SKIP").is_ok_and(|v| v.trim() == "1"))
}

/// # Safety
/// Slot `row` of [`ORIGINALS`] holds the function as it was, of type `F`.
unsafe fn original<F: Copy>(row: usize) -> F {
    let at = ORIGINALS[row].load(Ordering::Acquire);
    // SAFETY: by the contract, a function pointer of type `F`.
    unsafe { std::mem::transmute_copy(&at) }
}

/// A field of title memory that other threads may store meanwhile.
///
/// # Safety
/// `address` is readable for a `T`.
unsafe fn load<T: Copy>(address: usize) -> T {
    // SAFETY: by the contract.
    unsafe { (address as *const T).read_volatile() }
}

/// The title's hash of a key (MurmurHash3's finalizer).
fn hash(key: u32) -> u32 {
    let mut h = key;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

/// A model's key as the title's lookup makes it, with its parts.
#[derive(Clone, Copy)]
struct Key {
    key: u32,
    pool: u8,
    slot: u32,
    generation: u32,
}

/// The key of `model`, or `None` when its pool is not readable as the
/// lookup reads it (the title's own lookup then does what it does).
///
/// # Safety
/// `model` is 0 or a model the title passes its lookup.
unsafe fn key(t: &ModelSlots, image: usize, model: usize) -> Option<Key> {
    if model == 0 {
        return Some(Key {
            key: 0x1_FFFF,
            pool: 0,
            slot: 0x1_FFFF,
            generation: 0,
        });
    }
    // SAFETY: the reads the title's lookup makes, in its order.
    unsafe {
        let pool_id: u8 = load(model + 0x30);
        let pool: usize = load(image + t.pools + 8 * usize::from(pool_id));
        if pool == 0 {
            return None;
        }
        let base: usize = load(pool);
        let stride = load::<u32>(pool + 8) as usize;
        let generations: usize = load(pool + 0x28);
        if stride == 0 || generations == 0 {
            return None;
        }
        let slot = (model.wrapping_sub(base) / stride) as u32 & 0x1_FFFF;
        let generation: u32 = load(generations + 4 * slot as usize);
        let key = (u32::from(pool_id & 0x1F) << 17) | slot | ((generation << 5) & 0xFFC0_0000);
        Some(Key {
            key,
            pool: pool_id,
            slot,
            generation,
        })
    }
}

/// Where a probe ended.
enum Probe {
    Found,
    /// Not in the table: after this many groups, an empty slot or the whole
    /// table.
    Missing(u32),
    /// No table (null, or a group count that is not a power of two).
    NoTable,
}

/// # Safety
/// The table's globals are the build's.
unsafe fn probe(t: &ModelSlots, image: usize, key: u32) -> Probe {
    // SAFETY: the globals, and the groups the title's lookup reads.
    unsafe {
        let table: usize = load(image + t.table);
        let groups: u32 = load(image + t.groups);
        if table == 0 || !groups.is_power_of_two() {
            return Probe::NoTable;
        }
        let h = hash(key);
        let tag = (h & 0x7F) as u8;
        let mut group = (h >> 7) & (groups - 1);
        for walked in 1..=groups {
            let at = table + GROUP * group as usize;
            let mut empty = false;
            for i in 0..16 {
                let control: u8 = load(at + i);
                if control == tag && load::<u32>(at + 0x10 + 8 * i) == key {
                    return Probe::Found;
                }
                empty |= control & 0x80 != 0;
            }
            if empty {
                return Probe::Missing(walked);
            }
            group = (group + 1) & (groups - 1);
        }
        Probe::Missing(groups)
    }
}

/// The keys in the table with `key`'s pool and slot (other generations),
/// at most four, and how many there are.
///
/// # Safety
/// As [`probe`].
unsafe fn same_slot(t: &ModelSlots, image: usize, key: u32) -> (usize, [u32; 4]) {
    let mut found = (0, [0; 4]);
    // SAFETY: as `probe`, every group.
    unsafe {
        let table: usize = load(image + t.table);
        let groups: u32 = load(image + t.groups);
        if table == 0 || !groups.is_power_of_two() {
            return found;
        }
        for group in 0..groups as usize {
            let at = table + GROUP * group;
            for i in 0..16 {
                if load::<u8>(at + i) & 0x80 == 0 {
                    let other: u32 = load(at + 0x10 + 8 * i);
                    if other & SLOT_BITS == key & SLOT_BITS {
                        if found.0 < 4 {
                            found.1[found.0] = other;
                        }
                        found.0 += 1;
                    }
                }
            }
        }
    }
    found
}

/// Whether views read the table now (the readers' count without the
/// clear's bit).
///
/// # Safety
/// The build's globals.
unsafe fn readers(t: &ModelSlots, image: usize) -> u32 {
    // SAFETY: by the contract.
    unsafe { load::<u32>(image + t.readers) }
}

/// What the last insert of `key` says: `Some(epoch)` (low 32 bits) when
/// the slot of its hash holds it.
fn last_insert(key: u32) -> Option<u32> {
    let v = INSERTED[hash(key) as usize & (RECENT - 1)].load(Ordering::Relaxed);
    ((v >> 32) as u32 == key).then_some(v as u32)
}

/// In place of the title's lookup: probes first; a handle not in the table
/// is waited for briefly, then told, and left out under
/// `LARP_MODEL_SLOTS_SKIP=1`.
extern "system" fn lookup(
    a: u64,
    model: usize,
    item: usize,
    d: u64,
    e: u64,
    f: u64,
    g: u64,
) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64, usize, usize, u64, u64, u64, u64) -> u64 =
        unsafe { original(LOOKUP) };
    if on()
        && let Some((t, image)) = TABLE.get()
        // SAFETY: the model the title passes, the build's globals.
        && !unsafe { present(t, *image, model, item) }
        && skip()
    {
        return 0;
    }
    original(a, model, item, d, e, f, g)
}

/// Whether `model`'s handle is in the table (or cannot be checked); tells
/// a missing one.
///
/// # Safety
/// As [`key`] and [`probe`].
unsafe fn present(t: &ModelSlots, image: usize, model: usize, item: usize) -> bool {
    // SAFETY: by the contract.
    let Some(k) = (unsafe { key(t, image, model) }) else {
        return true;
    };
    // SAFETY: by the contract.
    let walked = match unsafe { probe(t, image, k.key) } {
        Probe::Found | Probe::NoTable => return true,
        Probe::Missing(walked) => walked,
    };
    let start = Instant::now();
    while start.elapsed() < RETRY {
        std::thread::yield_now();
        // SAFETY: by the contract.
        if matches!(unsafe { probe(t, image, k.key) }, Probe::Found) {
            let n = LATE.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= TOLD_LATE {
                tracing::warn!(
                    "model table: a view's handle {:#010x} (pool {}, slot {:#x}) was in the table only after {} us \
                     (late {n}; inserts while views read the table race the lookup)",
                    k.key,
                    k.pool,
                    k.slot,
                    start.elapsed().as_micros()
                );
            }
            return true;
        }
    }
    // The frees the watch caught, the one behind this most likely among
    // them, before the line that names the handle.
    watch::drain();
    let n = MISSING.fetch_add(1, Ordering::Relaxed) + 1;
    if n <= TOLD_MISSING {
        // SAFETY: by the contract.
        let (others, keys) = unsafe { same_slot(t, image, k.key) };
        // SAFETY: the build's globals.
        let (table, groups, count, readers) = unsafe {
            (
                load::<usize>(image + t.table),
                load::<u32>(image + t.groups),
                load::<u32>(image + t.count),
                readers(t, image),
            )
        };
        let clears = CLEARS.load(Ordering::Relaxed);
        let inserted = match last_insert(k.key) {
            Some(epoch) if epoch == clears as u32 => "inserted since the last clear".to_owned(),
            Some(epoch) => format!(
                "last inserted {} clears ago",
                (clears as u32).wrapping_sub(epoch)
            ),
            None => "not inserted lately (or its record was overwritten)".to_owned(),
        };
        let generations = keys[..others.min(4)]
            .iter()
            .map(|o| format!("{:#x}", o >> 22))
            .collect::<Vec<_>>()
            .join(", ");
        tracing::error!(
            "model table: a view's handle is not in the table, so the title's lookup would loop for ever (missing {n}): \
             key {:#010x} = pool {} slot {:#x} generation {:#x} (the pool's word {:#x}), model {model:#x} item {item:#x}; \
             {inserted}; the same pool slot under other generations {others} [{generations}]; table {table:#x}, \
             {groups} groups, {count} entries, probed {walked} groups; readers {readers:#x}, clears {clears} \
             ({} under way), inserts {} ({} while views read), growths {} ({} while views read); {}",
            k.key,
            k.pool,
            k.slot,
            k.key >> 22,
            k.generation,
            CLEARING.load(Ordering::Relaxed),
            INSERTS.load(Ordering::Relaxed),
            INSERTS_READ.load(Ordering::Relaxed),
            GROWS.load(Ordering::Relaxed),
            GROWS_READ.load(Ordering::Relaxed),
            if skip() {
                "its item is left out (LARP_MODEL_SLOTS_SKIP=1)"
            } else {
                "the title's lookup runs as it is"
            },
        );
    }
    false
}

/// In place of the title's insert: stamps the handle with the clear epoch
/// and counts the inserts and growths made while views read the table.
extern "system" fn inserted(out: usize, key: usize) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(usize, usize) -> u64 = unsafe { original(INSERT) };
    if !on() || key == 0 {
        return original(out, key);
    }
    let Some((t, image)) = TABLE.get() else {
        return original(out, key);
    };
    // SAFETY: the key the title passes, and the build's globals.
    let (k, groups, reading) = unsafe {
        (
            load::<u32>(key),
            load::<u32>(image + t.groups),
            readers(t, *image) & 0x7FFF_FFFF != 0,
        )
    };
    let result = original(out, key);
    INSERTS.fetch_add(1, Ordering::Relaxed);
    if reading {
        INSERTS_READ.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: the build's globals.
    if unsafe { load::<u32>(image + t.groups) } != groups {
        GROWS.fetch_add(1, Ordering::Relaxed);
        if reading {
            GROWS_READ.fetch_add(1, Ordering::Relaxed);
        }
    }
    let epoch = CLEARS.load(Ordering::Relaxed) as u32;
    INSERTED[hash(k) as usize & (RECENT - 1)]
        .store((u64::from(k) << 32) | u64::from(epoch), Ordering::Relaxed);
    result
}

/// In place of the title's clear: counts it, and sums up every
/// [`SUMMARY_EVERY`] clears.
extern "system" fn cleared() -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { original(CLEAR) };
    if !on() {
        return original();
    }
    CLEARING.fetch_add(1, Ordering::Relaxed);
    let result = original();
    CLEARING.fetch_sub(1, Ordering::Relaxed);
    let clears = CLEARS.fetch_add(1, Ordering::Relaxed) + 1;
    if let Some((t, image)) = TABLE.get() {
        // SAFETY: the build's globals, on the title's thread that clears.
        unsafe { watch::tick(t, *image) };
        if clears.is_multiple_of(SUMMARY_EVERY) {
            // SAFETY: the build's globals.
            let groups = unsafe { load::<u32>(image + t.groups) };
            tracing::info!(
                "model table: clears {clears}, inserts {} ({} while views read), growths {} ({} while views read), \
                 {groups} groups; lookups not found at first {} (then found), never {}; {}; {}",
                INSERTS.load(Ordering::Relaxed),
                INSERTS_READ.load(Ordering::Relaxed),
                GROWS.load(Ordering::Relaxed),
                GROWS_READ.load(Ordering::Relaxed),
                LATE.load(Ordering::Relaxed),
                MISSING.load(Ordering::Relaxed),
                flush_summary(),
                watch::summary(),
            );
        }
    }
    result
}

/// In place of the title's pool flush: waits until no view reads the
/// table (the readers' count without the clear's bit is 0), then flushes.
extern "system" fn flushed() -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { original(FLUSH) };
    if let Some((t, image)) = TABLE.get() {
        // SAFETY: the build's globals.
        unsafe { wait_for_views(t, *image) };
    }
    original()
}

/// # Safety
/// The build's globals.
unsafe fn wait_for_views(t: &ModelSlots, image: usize) {
    FLUSHES.fetch_add(1, Ordering::Relaxed);
    // SAFETY: by the contract.
    let first = unsafe { readers(t, image) };
    if first & 0x7FFF_FFFF == 0 {
        return;
    }
    let start = Instant::now();
    let waits = FLUSH_WAITS.fetch_add(1, Ordering::Relaxed) + 1;
    loop {
        // SAFETY: by the contract.
        let now = unsafe { readers(t, image) };
        let waited = start.elapsed();
        let done = now & 0x7FFF_FFFF == 0;
        if done || waited >= FLUSH_WAIT_MOST {
            let us = waited.as_micros() as u64;
            FLUSH_WAITED_US.fetch_add(us, Ordering::Relaxed);
            FLUSH_LONGEST_US.fetch_max(us, Ordering::Relaxed);
            if !done {
                FLUSH_GAVE_UP.fetch_add(1, Ordering::Relaxed);
                tracing::error!(
                    "model table: a pool flush waited {} ms for the views (readers {first:#x}, now {now:#x}) and goes \
                     ahead; a view may now look up a recycled handle",
                    waited.as_millis()
                );
            } else if waits <= TOLD_WAITS {
                tracing::info!(
                    "model table: a pool flush waited {us} us for the views reading the table (readers {first:#x}, \
                     clears {}); wait {waits}",
                    CLEARS.load(Ordering::Relaxed)
                );
            }
            return;
        }
        if waited < Duration::from_micros(200) {
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_micros(250));
        }
    }
}

/// The flushes' line for the summary.
fn flush_summary() -> String {
    format!(
        "pool flushes {} (waited for views {}, {} us in all, longest {} us; gave up {})",
        FLUSHES.load(Ordering::Relaxed),
        FLUSH_WAITS.load(Ordering::Relaxed),
        FLUSH_WAITED_US.load(Ordering::Relaxed),
        FLUSH_LONGEST_US.load(Ordering::Relaxed),
        FLUSH_GAVE_UP.load(Ordering::Relaxed),
    )
}

/// Detours the model table's lookup, insert and clear in the image at
/// `base`, if it is a build we have them for and the check is on, and the
/// pool flush unless its wait is off. Call before the title runs.
pub fn model_slots(blake3_hex: &str, base: usize) {
    let Some(slots) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.model_slots) else {
        tracing::debug!("hook: none for this build (model table)");
        return;
    };
    let _ = TABLE.set((slots, base));
    let s = &slots;
    if flush_wait() {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe {
            larp_loader::detour(
                base + s.flush.rva,
                s.flush.entry,
                s.flush.rip_relative,
                flushed as *const () as usize,
                &ORIGINALS[FLUSH],
            )
        } {
            Ok(()) => tracing::info!(
                "model table: pool flushes wait for the views reading it (LARP_MODEL_SLOTS_FLUSH_WAIT=0 leaves them)"
            ),
            Err(e) => tracing::warn!(
                "hook: pool_flush at title+{:#x} not placed: {e}; flushes do not wait",
                s.flush.rva
            ),
        }
    } else {
        tracing::info!(
            "model table: pool flushes do not wait for the views (LARP_MODEL_SLOTS_FLUSH_WAIT=0)"
        );
    }
    if !on() {
        tracing::info!("model table: the check is off (LARP_MODEL_SLOTS_CHECK=0)");
        return;
    }
    // The insert and the clear before the lookup, whose report reads what
    // they count.
    let detours = [
        (
            "model_slot_table_insert",
            &s.insert,
            inserted as *const () as usize,
            INSERT,
        ),
        (
            "model_slot_table_clear",
            &s.clear,
            cleared as *const () as usize,
            CLEAR,
        ),
        (
            "drawitem_model_slot_lookup",
            &s.lookup,
            lookup as *const () as usize,
            LOOKUP,
        ),
    ];
    for (name, f, hook, row) in detours {
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe {
            larp_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, &ORIGINALS[row])
        } {
            Ok(()) => tracing::debug!("hook: {name} at title+{:#x} (model table)", f.rva),
            Err(e) => {
                tracing::warn!(
                    "hook: {name} at title+{:#x} not placed: {e}; the model table is not watched",
                    f.rva
                );
                return;
            }
        }
    }
    tracing::info!(
        "model table: watched (a handle missing from it is told; LARP_MODEL_SLOTS_SKIP=1 leaves its item out: {});          the free catcher {} (off unless LARP_MODEL_SLOTS_WATCH=1)",
        skip(),
        if watch::on() { "is on" } else { "is off" }
    );
}

/// Who frees an entity while the frame's table still holds its handle: the
/// generations of one pool (`LARP_MODEL_SLOTS_WATCH_POOL`, 4 by default:
/// the pool of a tester's hang) are made read-only. A write to them
/// faults into [`on_exception`], which notes the word, gives the page write
/// access back and steps the one writing instruction; the step's trap
/// compares the word: a new generation (a free) whose old key is in the
/// table is a caught free, kept with the writer's frames in [`CAUGHT`].
/// The handler allocates nothing and takes no lock; the caught frees are
/// told by the title's clear and by the lookup that finds a handle
/// missing. Only with `LARP_MODEL_SLOTS_WATCH=1`; else the pool is left alone.
///
/// A system call writing into the pages fails while they are read-only
/// (the pool's generations and the bytes sharing their first and last
/// page; none is known to). Another thread's write to a page in the one
/// instruction it is open for is not seen.
mod watch {
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use windows_sys::Win32::Foundation::{
        EXCEPTION_ACCESS_VIOLATION, EXCEPTION_SINGLE_STEP, NTSTATUS,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, RtlLookupFunctionEntry,
        RtlVirtualUnwind, UNW_FLAG_NHANDLER,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READONLY, PAGE_READWRITE, VirtualProtect,
        VirtualQuery,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentThreadId, GetCurrentThreadStackLimits};

    use super::{ModelSlots, Probe, TABLE, load, probe};

    const PAGE: usize = 0x1000;
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    const TRAP_FLAG: u32 = 0x100;
    /// Frames kept per caught free.
    const FRAMES: usize = 20;
    /// Caught frees kept (the first ones; later ones are counted).
    const KEPT: usize = 32;

    /// Off unless asked for (`LARP_MODEL_SLOTS_WATCH=1`), on the test channel
    /// too since 12-25: it only watches (the hang's cure is the flush's wait,
    /// [`super::FLUSH`]), and a watched write costs a fault and a single step
    /// (about 5-10 us) on the title's thread: 1.5 million in one evening, up
    /// to 78,764 in half a minute.
    pub(super) fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| asked(std::env::var("LARP_MODEL_SLOTS_WATCH").ok().as_deref()))
    }

    /// What `LARP_MODEL_SLOTS_WATCH` says: not set or `0` is off.
    fn asked(value: Option<&str>) -> bool {
        value.is_some_and(|v| v.trim() != "0")
    }

    fn pool_id() -> u8 {
        static POOL: OnceLock<u8> = OnceLock::new();
        *POOL.get_or_init(|| {
            std::env::var("LARP_MODEL_SLOTS_WATCH_POOL")
                .ok()
                .and_then(|v| v.trim().parse().ok())
                .filter(|&p| p < 32)
                .unwrap_or(4)
        })
    }

    /// The watched pages `[LOW, HIGH)` (0 0: none), the generations
    /// `[GENS, GENS + 4 * CAPACITY)`, the pool, the image's base.
    static LOW: AtomicUsize = AtomicUsize::new(0);
    static HIGH: AtomicUsize = AtomicUsize::new(0);
    static GENS: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY: AtomicUsize = AtomicUsize::new(0);
    static POOL: AtomicUsize = AtomicUsize::new(0);
    static IMAGE: AtomicUsize = AtomicUsize::new(0);
    /// Whether arming was tried and given up (said once).
    static GIVEN_UP: AtomicBool = AtomicBool::new(false);

    /// Writes taken: to the generations, to the bytes sharing their pages;
    /// generation changes (frees); of them, of a handle in the table, and of
    /// those, while views read it.
    static WRITES: AtomicU64 = AtomicU64::new(0);
    static WRITES_BESIDE: AtomicU64 = AtomicU64::new(0);
    static FREES: AtomicU64 = AtomicU64::new(0);
    static FREES_HELD: AtomicU64 = AtomicU64::new(0);
    static FREES_READ: AtomicU64 = AtomicU64::new(0);

    /// One caught free: thread, slot, old and new word, readers, clear
    /// epoch, the writing instruction, then the frames (0 ends them).
    struct Caught {
        ready: AtomicBool,
        told: AtomicBool,
        words: [AtomicU64; 7 + FRAMES],
    }
    static CAUGHT: [Caught; KEPT] = [const {
        Caught {
            ready: AtomicBool::new(false),
            told: AtomicBool::new(false),
            words: [const { AtomicU64::new(0) }; 7 + FRAMES],
        }
    }; KEPT];
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    thread_local! {
        /// The write this thread is stepping: (page, word, old word, rip);
        /// page 0 when none.
        static STEPPING: Cell<(usize, usize, u32, u64)> = const { Cell::new((0, 0, 0, 0)) };
    }

    /// Arms the watch once the pool exists (on the clear's thread, each
    /// clear: cheap when armed), and tells caught frees.
    ///
    /// # Safety
    /// The build's globals.
    pub(super) unsafe fn tick(t: &ModelSlots, image: usize) {
        if on() && LOW.load(Ordering::Acquire) == 0 && !GIVEN_UP.load(Ordering::Relaxed) {
            // SAFETY: by the contract.
            unsafe { arm(t, image) };
        }
        drain();
    }

    /// # Safety
    /// As [`tick`].
    unsafe fn arm(t: &ModelSlots, image: usize) {
        let id = pool_id();
        // SAFETY: the pools' table and the pool's fields the lookup reads
        // (+0xC: its slot count).
        let (pool, gens, capacity) = unsafe {
            let pool: usize = load(image + t.pools + 8 * usize::from(id));
            if pool == 0 {
                return;
            }
            (
                pool,
                load::<usize>(pool + 0x28),
                load::<u32>(pool + 0xC) as usize,
            )
        };
        if gens == 0 {
            return;
        }
        let give_up = |why: &str| {
            GIVEN_UP.store(true, Ordering::Relaxed);
            tracing::warn!("model table: pool {id}'s frees are not watched: {why}");
        };
        if capacity == 0 || capacity > 0x2_0000 || gens % 4 != 0 {
            return give_up(&format!(
                "its fields do not read as a pool (generations {gens:#x}, {capacity} slots)"
            ));
        }
        let (low, high) = (
            gens & !(PAGE - 1),
            (gens + 4 * capacity).next_multiple_of(PAGE),
        );
        // Every page plain committed read-write memory, or none is touched.
        let mut at = low;
        while at < high {
            // SAFETY: a query; `info` is ours.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            if unsafe {
                VirtualQuery(
                    at as *const _,
                    &mut info,
                    size_of::<MEMORY_BASIC_INFORMATION>(),
                )
            } == 0
                || info.State != MEM_COMMIT
                || info.Protect != PAGE_READWRITE
            {
                return give_up(&format!(
                    "the page {at:#x} is not plain read-write memory (state {:#x}, protection {:#x})",
                    info.State, info.Protect
                ));
            }
            at = (info.BaseAddress as usize + info.RegionSize).max(at + PAGE);
        }
        install();
        GENS.store(gens, Ordering::Relaxed);
        CAPACITY.store(capacity, Ordering::Relaxed);
        POOL.store(usize::from(id), Ordering::Relaxed);
        IMAGE.store(image, Ordering::Relaxed);
        HIGH.store(high, Ordering::Relaxed);
        LOW.store(low, Ordering::Release);
        let mut old = 0;
        // SAFETY: title memory checked above; only its protection changes.
        if unsafe { VirtualProtect(low as *const _, high - low, PAGE_READONLY, &mut old) } == 0 {
            LOW.store(0, Ordering::Release);
            return give_up("its pages cannot be made read-only");
        }
        tracing::info!(
            "model table: pool {id}'s frees watched: pool {pool:#x}, {capacity} slots, generations {gens:#x}, \
             pages {low:#x}..{high:#x} read-only (LARP_MODEL_SLOTS_WATCH=0 leaves them)"
        );
    }

    fn install() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: the handler touches only the watched pages' protection
        // and our own statics.
        ONCE.call_once(|| unsafe {
            AddVectoredExceptionHandler(1, Some(on_exception));
        });
    }

    /// The writes to the watched pages and the steps that follow them;
    /// everything else goes on.
    unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
        if record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION as NTSTATUS
            && record.NumberParameters >= 2
            && record.ExceptionInformation[0] == 1
        {
            let at = record.ExceptionInformation[1];
            let (low, high) = (LOW.load(Ordering::Acquire), HIGH.load(Ordering::Relaxed));
            if low == 0 || at < low || at >= high {
                return CONTINUE_SEARCH;
            }
            let page = at & !(PAGE - 1);
            let word = at & !3;
            // SAFETY: a readable watched page.
            let old = unsafe { (word as *const u32).read_volatile() };
            let mut was = 0;
            // SAFETY: our page; only its protection changes.
            unsafe { VirtualProtect(page as *const _, PAGE, PAGE_READWRITE, &mut was) };
            STEPPING.set((page, word, old, context.Rip));
            context.EFlags |= TRAP_FLAG;
            return CONTINUE_EXECUTION;
        }
        if record.ExceptionCode == EXCEPTION_SINGLE_STEP as NTSTATUS {
            let (page, word, old, rip) = STEPPING.get();
            if page == 0 {
                return CONTINUE_SEARCH;
            }
            STEPPING.set((0, 0, 0, 0));
            context.EFlags &= !TRAP_FLAG;
            // SAFETY: the word just written, still read-write.
            let new = unsafe { (word as *const u32).read_volatile() };
            // SAFETY: the context of this thread, stepped past the write.
            unsafe { stepped(word, old, new, rip, context) };
            let mut was = 0;
            // SAFETY: our page; read-only again.
            unsafe { VirtualProtect(page as *const _, PAGE, PAGE_READONLY, &mut was) };
            return CONTINUE_EXECUTION;
        }
        CONTINUE_SEARCH
    }

    /// The write to `word` (`old` before, `new` after) by the instruction at
    /// `rip`: counted, and kept when it frees a handle the table holds.
    ///
    /// # Safety
    /// `context` is this thread's.
    unsafe fn stepped(word: usize, old: u32, new: u32, rip: u64, context: &CONTEXT) {
        let (gens, capacity) = (
            GENS.load(Ordering::Relaxed),
            CAPACITY.load(Ordering::Relaxed),
        );
        if word < gens || word >= gens + 4 * capacity {
            WRITES_BESIDE.fetch_add(1, Ordering::Relaxed);
            return;
        }
        WRITES.fetch_add(1, Ordering::Relaxed);
        if old >> 17 == new >> 17 {
            return;
        }
        FREES.fetch_add(1, Ordering::Relaxed);
        let Some((t, image)) = TABLE.get() else {
            return;
        };
        let slot = ((word - gens) / 4) as u32;
        let key = ((POOL.load(Ordering::Relaxed) as u32 & 0x1F) << 17)
            | slot
            | ((old << 5) & 0xFFC0_0000);
        // SAFETY: the build's globals; reads only.
        if !matches!(unsafe { probe(t, *image, key) }, Probe::Found) {
            return;
        }
        FREES_HELD.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the build's globals.
        let readers = unsafe { load::<u32>(*image + t.readers) };
        if readers & 0x7FFF_FFFF != 0 {
            FREES_READ.fetch_add(1, Ordering::Relaxed);
        }
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        if n >= KEPT {
            return;
        }
        let c = &CAUGHT[n];
        // SAFETY: a thread id.
        let thread = unsafe { GetCurrentThreadId() };
        let head = [
            u64::from(thread),
            u64::from(slot),
            u64::from(old),
            u64::from(new),
            u64::from(readers),
            super::CLEARS.load(Ordering::Relaxed),
            rip,
        ];
        for (w, v) in c.words.iter().zip(head) {
            w.store(v, Ordering::Relaxed);
        }
        let mut frames = [0u64; FRAMES];
        // SAFETY: this thread's context.
        unsafe { unwind(context, &mut frames) };
        for (w, f) in c.words[7..].iter().zip(frames) {
            w.store(f, Ordering::Relaxed);
        }
        c.ready.store(true, Ordering::Release);
    }

    /// The return addresses above `context`, nearest first, into `frames`
    /// (0 after the last); no allocation.
    ///
    /// # Safety
    /// `context` is the calling thread's.
    unsafe fn unwind(context: &CONTEXT, frames: &mut [u64]) {
        #[repr(C, align(16))]
        struct Aligned(CONTEXT);
        let mut aligned = Aligned(*context);
        let c = &mut aligned.0;
        let (mut low, mut high) = (0, 0);
        // SAFETY: writes this thread's stack bounds.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        for f in frames.iter_mut() {
            let rsp = c.Rsp as usize;
            if rsp < low || rsp + 8 > high {
                break;
            }
            let mut base = 0;
            // SAFETY: a lookup of the function table entry for `Rip`.
            let entry = unsafe { RtlLookupFunctionEntry(c.Rip, &mut base, std::ptr::null_mut()) };
            if entry.is_null() {
                // SAFETY: inside this thread's stack.
                c.Rip = unsafe { (rsp as *const u64).read() };
                c.Rsp += 8;
            } else {
                let (mut data, mut frame) = (std::ptr::null_mut(), 0);
                // SAFETY: `entry` is of `base`; the context is our copy.
                unsafe {
                    RtlVirtualUnwind(
                        UNW_FLAG_NHANDLER,
                        base,
                        c.Rip,
                        entry,
                        c,
                        &mut data,
                        &mut frame,
                        std::ptr::null_mut(),
                    )
                };
            }
            if c.Rip == 0 {
                break;
            }
            *f = c.Rip;
        }
    }

    /// Tells the caught frees not told yet (outside the handler).
    pub(super) fn drain() {
        let n = NEXT.load(Ordering::Relaxed).min(KEPT);
        for (i, c) in CAUGHT[..n].iter().enumerate() {
            if !c.ready.load(Ordering::Acquire) || c.told.swap(true, Ordering::Relaxed) {
                continue;
            }
            let w = |k: usize| c.words[k].load(Ordering::Relaxed);
            let (old, new, readers) = (w(2) as u32, w(3) as u32, w(4) as u32);
            let frames: Vec<String> = c.words[7..]
                .iter()
                .map(|f| f.load(Ordering::Relaxed))
                .take_while(|&f| f != 0)
                .map(|f| larp_loader::locate(f as usize))
                .collect();
            tracing::error!(
                "model table: caught free {}: thread {} freed pool {} slot {:#x} (generation {:#x} -> {:#x}, word \
                 {old:#x} -> {new:#x}) while the table held it{}, readers {readers:#x}, clears {}; the write at {}; \
                 frames {}",
                i + 1,
                w(0),
                POOL.load(Ordering::Relaxed),
                w(1),
                old >> 17,
                new >> 17,
                if readers & 0x7FFF_FFFF != 0 {
                    " and views read it"
                } else {
                    ""
                },
                w(5),
                larp_loader::locate(w(6) as usize),
                frames.join(" < "),
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, VirtualAlloc};

        #[test]
        fn the_free_catcher_runs_only_when_asked_for() {
            assert!(!asked(None));
            assert!(!asked(Some("0")) && !asked(Some(" 0 ")));
            assert!(asked(Some("1")));
        }

        #[test]
        fn a_write_to_the_generations_is_stepped_counted_and_guarded_again() {
            // Two pages of generations (2048 slots) and a pool naming them.
            // SAFETY: a fresh allocation of our own.
            let gens = unsafe {
                VirtualAlloc(
                    std::ptr::null(),
                    2 * PAGE,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            } as usize;
            assert_ne!(gens, 0);
            let mut pool = vec![0u64; 8];
            pool[1] = 2048 << 32; // +0xC: the slot count
            pool[5] = gens as u64; // +0x28: the generations
            let mut image = vec![0u64; 16];
            image[4 + 4] = pool.as_ptr() as u64; // pools at +0x20, pool 4
            let f = larp_game::hooks::Function {
                rva: 0,
                entry: &[],
                rip_relative: &[],
            };
            let t = ModelSlots {
                lookup: f,
                insert: f,
                clear: f,
                flush: f,
                table: 0,
                groups: 8,
                count: 0xC,
                readers: 0x10,
                pools: 0x20,
            };
            // SAFETY: the fake image above.
            unsafe { arm(&t, image.as_ptr() as usize) };
            assert_eq!(LOW.load(Ordering::Relaxed), gens);
            let protection = |at: usize| {
                // SAFETY: a query.
                let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
                unsafe {
                    VirtualQuery(
                        at as *const _,
                        &mut info,
                        size_of::<MEMORY_BASIC_INFORMATION>(),
                    )
                };
                info.Protect
            };
            assert_eq!(protection(gens + PAGE), PAGE_READONLY);
            // A free of slot 1030 (second page): generation 3 -> 4.
            let word = (gens + 4 * 1030) as *mut u32;
            // SAFETY: our page; the watch takes the fault.
            unsafe { word.write_volatile(3 << 17) };
            unsafe { word.write_volatile((4 << 17) | 0x5) };
            // SAFETY: as above.
            assert_eq!(unsafe { word.read_volatile() }, (4 << 17) | 0x5);
            assert_eq!(WRITES.load(Ordering::Relaxed), 2);
            assert_eq!(FREES.load(Ordering::Relaxed), 2); // 0 -> 3, then 3 -> 4
            assert_eq!(protection(gens + PAGE), PAGE_READONLY);
            LOW.store(0, Ordering::Release);
        }
    }

    /// The watch's counts, for the summary line.
    pub(super) fn summary() -> String {
        if LOW.load(Ordering::Relaxed) == 0 {
            return format!("pool {}'s frees not watched", pool_id());
        }
        format!(
            "pool {} watched: writes {} (beside it {}), frees {}, of a handle in the table {} ({} while views read)",
            POOL.load(Ordering::Relaxed),
            WRITES.load(Ordering::Relaxed),
            WRITES_BESIDE.load(Ordering::Relaxed),
            FREES.load(Ordering::Relaxed),
            FREES_HELD.load(Ordering::Relaxed),
            FREES_READ.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build's globals over a fake image: the table pointer at +0, the
    /// group count at +8, the entry count at +0xC, the readers at +0x10,
    /// the pools' table at +0x20.
    fn slots() -> ModelSlots {
        let f = larp_game::hooks::Function {
            rva: 0,
            entry: &[],
            rip_relative: &[],
        };
        ModelSlots {
            lookup: f,
            insert: f,
            clear: f,
            flush: f,
            table: 0,
            groups: 8,
            count: 0xC,
            readers: 0x10,
            pools: 0x20,
        }
    }

    /// Inserts `key` as the title's insert does: the first group on its
    /// probe with an empty control byte.
    fn insert(table: &mut [u8], groups: u32, key: u32) {
        let h = hash(key);
        let mut group = (h >> 7) & (groups - 1);
        loop {
            let at = GROUP * group as usize;
            if let Some(i) = (0..16).find(|&i| table[at + i] & 0x80 != 0) {
                table[at + i] = (h & 0x7F) as u8;
                table[at + 0x10 + 8 * i..at + 0x14 + 8 * i].copy_from_slice(&key.to_le_bytes());
                return;
            }
            group = (group + 1) & (groups - 1);
        }
    }

    fn image(table: &[u8], groups: u32) -> Vec<u64> {
        let mut image = vec![0u64; 16];
        image[0] = table.as_ptr() as u64;
        image[1] = u64::from(groups);
        image
    }

    #[test]
    fn the_probe_finds_inserted_keys_and_stops_at_an_empty_slot() {
        let groups = 4;
        let mut table = vec![0x80u8; GROUP * groups as usize];
        for group in 0..groups as usize {
            table[GROUP * group + 16..GROUP * (group + 1)].fill(0);
        }
        let keys: Vec<u32> = (0..40).map(|i| 0x0042_0000 | i).collect();
        for &k in &keys {
            insert(&mut table, groups, k);
        }
        let image = image(&table, groups);
        let base = image.as_ptr() as usize;
        let t = slots();
        for &k in &keys {
            assert!(
                matches!(unsafe { probe(&t, base, k) }, Probe::Found),
                "{k:#x}"
            );
        }
        assert!(matches!(
            unsafe { probe(&t, base, 0x0042_0100) },
            Probe::Missing(_)
        ));
        let (others, found) = unsafe { same_slot(&t, base, 0x0042_0005 | (3 << 22)) };
        assert_eq!((others, found[0]), (1, 0x0042_0005));
    }

    #[test]
    fn a_full_table_is_walked_once() {
        let groups = 2;
        let mut table = vec![0x80u8; GROUP * groups as usize];
        for k in 0..32 {
            insert(&mut table, groups, k);
        }
        let image = image(&table, groups);
        assert!(matches!(
            unsafe { probe(&slots(), image.as_ptr() as usize, 0x999) },
            Probe::Missing(2)
        ));
    }

    #[test]
    fn a_key_is_pool_slot_and_generation() {
        // A pool of 0x40-byte models at `base`, generation 0x1234 at slot 3.
        let models = vec![0u8; 0x40 * 8];
        let mut generations = vec![0u32; 8];
        generations[3] = 0x1234;
        let base = models.as_ptr() as usize;
        let mut pool = vec![0u64; 8];
        pool[0] = base as u64;
        pool[1] = 0x40;
        pool[5] = generations.as_ptr() as u64;
        let mut image = vec![0u64; 16];
        image[4 + 7] = pool.as_ptr() as u64; // pools at +0x20, pool id 7
        let mut model_bytes = models.clone();
        model_bytes[3 * 0x40 + 0x30] = 7;
        let model = model_bytes.as_ptr() as usize + 3 * 0x40;
        pool[0] = model_bytes.as_ptr() as u64;
        let k = unsafe { key(&slots(), image.as_ptr() as usize, model) }.unwrap();
        assert_eq!((k.pool, k.slot, k.generation), (7, 3, 0x1234));
        assert_eq!(k.key, (7 << 17) | 3 | ((0x1234 << 5) & 0xFFC0_0000));
        assert_eq!(
            unsafe { key(&slots(), image.as_ptr() as usize, 0) }
                .unwrap()
                .key,
            0x1_FFFF
        );
    }
}
