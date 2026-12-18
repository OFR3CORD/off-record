//! Pipelines whose compile crashes the driver are found across restarts and
//! left out (a player's AMD RX 9070 XT, 12-12: `amdxc64.dll+0x861b9f`, a read
//! of 0x8, while pipelines were made, at a different count every run).
//!
//! Each compile writes the first 64 bits of its pipeline key into a slot of a
//! small file mapped into memory (`compiling.slots` in the pipeline cache's
//! folder) and clears it when the driver returns. A crash leaves the slot
//! written, and the next run reads it before its first compile:
//! - one found in a plain slot was compiling beside others when the process
//!   died: a suspect. A suspect is compiled alone (every other compile waits
//!   for it, [`ALONE`]), so a second crash names it.
//! - one found in a slot marked [`ALONE`] crashed the process with nothing
//!   else compiling: it is left out from then on, for this adapter and driver
//!   (`driver-crashes.txt`; a new driver tries it again).
//! - a suspect that compiles is cleared.
//!
//! A run that ends while pipelines compile (a kill, or a crash somewhere else)
//! makes suspects too; they compile alone once, and are cleared.
//! `LARP_COMPILE_CRASH_GUARD=0` turns it off: no file, nothing left out.

use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Slots in the file: compiles at once that are recorded (more compile
/// unrecorded).
const SLOTS: usize = 64;
/// Marks a slot whose compile ran with no other compile beside it.
const ALONE: u64 = 1 << 63;
const SLOTS_FILE: &str = "compiling.slots";
const LIST_FILE: &str = "driver-crashes.txt";

struct Guard {
    /// The mapped slots: `SLOTS` words, kept mapped for the process's life.
    slots: usize,
    /// Which slots are taken in this run.
    taken: AtomicU64,
    driver: u64,
    list: Mutex<List>,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct List {
    bad: BTreeSet<u64>,
    suspect: BTreeSet<u64>,
    /// Lines for other adapters or drivers, kept as they were.
    others: Vec<String>,
    path: PathBuf,
}

/// Held around one compile: every other compile waits while a suspect's
/// is held.
static COMPILES: RwLock<()> = RwLock::new(());

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_COMPILE_CRASH_GUARD").is_ok_and(|v| v.trim() == "0"))
}

fn guard() -> Option<&'static Guard> {
    static GUARD: OnceLock<Option<Guard>> = OnceLock::new();
    GUARD
        .get_or_init(|| {
            if !on() {
                return None;
            }
            let dir = super::blobs::dir()?;
            let guard = open(dir.clone(), super::blobs::driver_id());
            if guard.is_none() {
                tracing::warn!("pipelines: the compile crash guard could not map its file in {}", dir.display());
            }
            guard
        })
        .as_ref()
}

/// The pipeline's 64-bit name in a slot: the key's first 16 hex digits,
/// never 0 and never with [`ALONE`].
fn slot_value(key: &str) -> u64 {
    let v = key.get(..16).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or_else(|| {
        // Keys are hex; this is only for a malformed one.
        key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
    });
    (v & !ALONE) | 1
}

/// What the slots of the run before say: the ones that crashed alone, and
/// the suspects.
fn classify(slots: &[u64]) -> (Vec<u64>, Vec<u64>) {
    let mut bad = Vec::new();
    let mut suspect = Vec::new();
    for &v in slots.iter().filter(|&&v| v != 0) {
        if v & ALONE != 0 {
            bad.push(v & !ALONE);
        } else {
            suspect.push(v);
        }
    }
    (bad, suspect)
}

/// `driver-crashes.txt`: one line a pipeline, `<driver> bad|suspect <name>`
/// in hex.
fn parse_list(text: &str, driver: u64, path: PathBuf) -> List {
    let mut list = List { path, ..List::default() };
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let mut words = line.split_whitespace();
        let (Some(d), Some(state), Some(name)) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        let (Ok(d), Ok(name)) = (u64::from_str_radix(d, 16), u64::from_str_radix(name, 16)) else {
            continue;
        };
        if d != driver {
            list.others.push(line.to_owned());
        } else if state == "bad" {
            list.bad.insert(name);
        } else if state == "suspect" {
            list.suspect.insert(name);
        }
    }
    list.suspect.retain(|n| !list.bad.contains(n));
    list
}

fn format_list(list: &List, driver: u64) -> String {
    let mut out = String::from("# Pipelines that crashed the driver's compiler (Off Record's compile crash guard)\r\n");
    for line in &list.others {
        out.push_str(line);
        out.push_str("\r\n");
    }
    for name in &list.bad {
        out.push_str(&format!("{driver:016x} bad {name:016x}\r\n"));
    }
    for name in &list.suspect {
        out.push_str(&format!("{driver:016x} suspect {name:016x}\r\n"));
    }
    out
}

fn save(list: &List, driver: u64) {
    let tmp = list.path.with_extension("txt.tmp");
    if std::fs::write(&tmp, format_list(list, driver)).is_ok() {
        let _ = std::fs::rename(&tmp, &list.path);
    }
}

fn open(dir: PathBuf, driver: u64) -> Option<Guard> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE,
    };
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(SLOTS_FILE)).ok()?;
    let len = (SLOTS * 8) as u64;
    if file.metadata().ok()?.len() < len {
        file.set_len(len).ok()?;
    }
    // SAFETY: a section of our own file, mapped once and never unmapped; the
    // file handle may close after (the section keeps the file).
    let slots = unsafe {
        let section = CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READWRITE, 0, len as u32, std::ptr::null());
        if section.is_null() {
            return None;
        }
        let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, len as usize).Value as *mut AtomicU64;
        if view.is_null() {
            return None;
        }
        std::slice::from_raw_parts(view, SLOTS)
    };
    let before: Vec<u64> = slots.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    for s in slots {
        s.store(0, Ordering::Relaxed);
    }
    let path = dir.join(LIST_FILE);
    let mut list = parse_list(&std::fs::read_to_string(&path).unwrap_or_default(), driver, path);
    let (bad, suspect) = classify(&before);
    for name in &bad {
        tracing::warn!(pipeline = format!("{name:016x}"), "pipelines: this one crashed the driver's compiler with nothing else compiling: left out for this driver from now on");
        list.suspect.remove(name);
        list.bad.insert(*name);
    }
    for name in suspect.iter().filter(|n| !list.bad.contains(n)) {
        tracing::warn!(pipeline = format!("{name:016x}"), "pipelines: this one was compiling when the last run ended: compiled alone this run");
        list.suspect.insert(*name);
    }
    if !bad.is_empty() || !suspect.is_empty() {
        save(&list, driver);
    }
    if !list.bad.is_empty() || !list.suspect.is_empty() {
        tracing::info!(left_out = list.bad.len(), suspects = list.suspect.len(), "pipelines: the compile crash guard's list for this driver");
    }
    Some(Guard { slots: slots.as_ptr() as usize, taken: AtomicU64::new(0), driver, list: Mutex::new(list) })
}

impl Guard {
    fn slot(&self, i: usize) -> &AtomicU64 {
        // SAFETY: `slots` maps `SLOTS` words for the process's life.
        unsafe { &*(self.slots as *const AtomicU64).add(i) }
    }

    fn claim(&self) -> Option<usize> {
        let mut taken = self.taken.load(Ordering::Relaxed);
        loop {
            let free = (!taken).trailing_zeros() as usize;
            if free >= SLOTS {
                return None;
            }
            match self.taken.compare_exchange_weak(taken, taken | 1 << free, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some(free),
                Err(now) => taken = now,
            }
        }
    }
}

/// Whether the pipeline crashed this driver's compiler before.
pub(super) fn left_out(key: &str) -> bool {
    guard().is_some_and(|g| g.list.lock().unwrap_or_else(|e| e.into_inner()).bad.contains(&slot_value(key)))
}

enum Held {
    Shared(#[allow(dead_code)] RwLockReadGuard<'static, ()>),
    Alone(#[allow(dead_code)] RwLockWriteGuard<'static, ()>),
}

/// One compile in its slot, from [`compiling`] until dropped.
pub(super) struct Compiling {
    slot: Option<usize>,
    name: u64,
    held: Option<Held>,
}

/// Records the compile of `key` until the value is dropped; a suspect's
/// waits for every other compile and holds them off while it runs.
pub(super) fn compiling(key: &str) -> Compiling {
    let Some(g) = guard() else {
        return Compiling { slot: None, name: 0, held: None };
    };
    let name = slot_value(key);
    let suspect = g.list.lock().unwrap_or_else(|e| e.into_inner()).suspect.contains(&name);
    let held = if suspect {
        Held::Alone(COMPILES.write().unwrap_or_else(|e| e.into_inner()))
    } else {
        Held::Shared(COMPILES.read().unwrap_or_else(|e| e.into_inner()))
    };
    let slot = g.claim();
    if let Some(i) = slot {
        g.slot(i).store(if suspect { name | ALONE } else { name }, Ordering::Release);
    }
    Compiling { slot, name, held: Some(held) }
}

impl Drop for Compiling {
    fn drop(&mut self) {
        let Some(g) = guard() else { return };
        if let Some(i) = self.slot {
            g.slot(i).store(0, Ordering::Release);
            g.taken.fetch_and(!(1 << i), Ordering::AcqRel);
        }
        if matches!(self.held, Some(Held::Alone(_))) {
            let mut list = g.list.lock().unwrap_or_else(|e| e.into_inner());
            if list.suspect.remove(&self.name) {
                tracing::info!(pipeline = format!("{:016x}", self.name), "pipelines: a suspect compiled alone without a crash: cleared");
                save(&list, g.driver);
            }
        }
        self.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_values_are_the_keys_first_64_bits_never_zero_or_alone() {
        assert_eq!(slot_value("0123456789abcdef0123456789abcdef"), 0x0123_4567_89ab_cdef);
        assert_eq!(slot_value("ffffffffffffffff0000000000000000"), 0x7fff_ffff_ffff_ffff);
        assert_eq!(slot_value("0000000000000000aaaaaaaaaaaaaaaa"), 1);
        assert_ne!(slot_value("not hex at all"), 0);
        assert_eq!(slot_value("not hex at all") & ALONE, 0);
    }

    #[test]
    fn a_slot_marked_alone_is_bad_a_plain_one_a_suspect() {
        let (bad, suspect) = classify(&[0, 5 | ALONE, 7, 0, 9]);
        assert_eq!(bad, vec![5]);
        assert_eq!(suspect, vec![7, 9]);
        assert_eq!(classify(&[0; 4]), (vec![], vec![]));
    }

    #[test]
    fn the_list_keeps_other_drivers_and_round_trips() {
        let text = "# heading\r\n00000000000000aa bad 0000000000000001\r\n00000000000000bb bad 0000000000000002\r\n\
                    00000000000000aa suspect 0000000000000003\r\n00000000000000aa suspect 0000000000000001\r\nnonsense\r\n";
        let list = parse_list(text, 0xaa, PathBuf::from("x"));
        assert_eq!(list.bad, BTreeSet::from([1]));
        assert_eq!(list.suspect, BTreeSet::from([3]), "a bad one is no suspect");
        assert_eq!(list.others, vec!["00000000000000bb bad 0000000000000002".to_owned()]);
        let again = parse_list(&format_list(&list, 0xaa), 0xaa, PathBuf::from("x"));
        assert_eq!(again, list);
    }

    /// A "crash": slots written and never cleared; the next open reads them,
    /// clears them, and keeps the verdicts in the list file.
    #[test]
    fn slots_left_written_carry_over_to_the_next_open() {
        let dir = std::env::temp_dir().join(format!("larp-crashguard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = open(dir.clone(), 0xd).unwrap();
        assert!(first.list.lock().unwrap().bad.is_empty());
        first.slot(0).store(0x11 | ALONE, Ordering::Release);
        first.slot(3).store(0x22, Ordering::Release);
        let second = open(dir.clone(), 0xd).unwrap();
        {
            let list = second.list.lock().unwrap();
            assert_eq!(list.bad, BTreeSet::from([0x11]));
            assert_eq!(list.suspect, BTreeSet::from([0x22]));
        }
        assert!((0..SLOTS).all(|i| second.slot(i).load(Ordering::Acquire) == 0));
        // Another driver starts clean but keeps the first one's lines.
        let other = open(dir.clone(), 0xe).unwrap();
        assert!(other.list.lock().unwrap().bad.is_empty());
        let third = open(dir.clone(), 0xd).unwrap();
        assert_eq!(third.list.lock().unwrap().bad, BTreeSet::from([0x11]));
    }

    #[test]
    fn slots_are_claimed_once_each_until_all_are_taken() {
        let g = Guard {
            slots: Box::leak(Box::new([const { AtomicU64::new(0) }; SLOTS])).as_ptr() as usize,
            taken: AtomicU64::new(0),
            driver: 0,
            list: Mutex::new(List::default()),
        };
        let claimed: BTreeSet<usize> = (0..SLOTS).map(|_| g.claim().unwrap()).collect();
        assert_eq!(claimed.len(), SLOTS);
        assert_eq!(g.claim(), None);
        g.taken.fetch_and(!(1 << 5), Ordering::AcqRel);
        assert_eq!(g.claim(), Some(5));
    }
}
