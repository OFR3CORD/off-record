//! A packed file of cache entries that stays open: many small entries in one file, read by
//! position, so that an entry's first use opens no file (Windows Defender looks at every
//! file a process opens; the pipelines' blobs alone are about 100,000 small files, each
//! opened, read whole and closed at its pipeline's first use).
//!
//! Two files in the pack's folder, as the storage cache keeps its own
//! (`larp_hle` `dstorage/store.rs`):
//! - `pack.bin`: a header, then records appended one after another: a 64-byte head (a
//!   tag, the entry's length, its 32-byte key, the first 8 bytes of the BLAKE3 of its
//!   bytes, the time it was written, the first 8 bytes of the BLAKE3 of the head before
//!   them) and the entry's bytes.
//! - `pack.idx`: a header, then one 64-byte record per entry written after its data
//!   record (key, where the data record starts, length, time, the bytes' check, the
//!   record's own check). It is read whole when the pack is opened. Without it (deleted,
//!   or of another format and put aside) it is made again from the data records' heads;
//!   that finds every entry whose head is whole (an entry with a damaged head is served
//!   through the index only, and lost with it).
//!
//! What can go wrong, and what it costs:
//! - A crash or a power cut while an entry is written: the entry. Its index record is
//!   written after its data, so a record the index names with bytes that never reached
//!   the disk fails its check when read ([`Pack::get`]) and is taken as absent; data
//!   whose index record was lost is found again at the next open (the data past the last
//!   indexed record is scanned by its heads); a torn tail of either file is written over.
//!   Nothing already indexed is ever written again: both files only grow.
//! - Two processes at once (the launcher's pre-compile and the game): the first to open
//!   the pack writes it (it opens the files without write sharing); the other reads what
//!   is indexed, looks for new index records when it misses ([`Pack::get`], at most every
//!   two seconds), and is told that it cannot store ([`Put::NotWriter`]): its caller keeps
//!   the entry as it did before there was a pack (a file of its own, written whole and
//!   renamed), and a later writer packs that file.
//! - A damaged entry (bytes that fail their check): taken as absent and forgotten for the
//!   run; the caller makes it again and stores it, and the later record wins from then on.
//!   A damaged index record costs its entry the same way.
//! - A file that is not a pack of this format (another build's format, a damaged
//!   header): put aside under another name by the writer, untouched, with a warning, and
//!   a new pack started. Nothing here ever empties a file. A read error leaves it alone:
//!   the pack is then not used in this run.
//! - A damaged head in the data file matters only when the index is made again from the
//!   data: it is stepped over to the next whole head, so it costs its own entry, and new
//!   entries are written behind the last whole record, never over one.
//!
//! Replaced and damaged entries stay in the data file as dead bytes until [`compact`]
//! writes the pack anew with the entries a caller keeps (a clean-up's work, done while no
//! process has the pack open).

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

/// An entry's key. Shorter names are padded with zeros by their callers.
pub(crate) type Key = [u8; 32];

/// The two files' names in the pack's folder. The launcher reads them for the cache's
/// size and entry count (`pack.idx`: `(length - 32) / 64` records).
pub(crate) const DATA: &str = "pack.bin";
pub(crate) const INDEX: &str = "pack.idx";

const MAGIC: &[u8; 16] = b"larp pack file\0\0";
/// The layout of the two files.
const FORMAT: u32 = 1;
/// Magic, the file's kind, the format, eight zero bytes.
const HEADER: u64 = 32;
/// A data record's head, and an index record.
const RECORD: usize = 64;
const RECORD_TAG: [u8; 4] = *b"LPKR";
/// Entries up to this size go out in one write with their head.
const MERGE_MAX: usize = 64 << 10;
/// Index records read at once when the pack is opened.
const INDEX_CHUNK: usize = 1024;
/// A process that only reads looks for new index records at most this often.
const LOOK_EVERY: Duration = Duration::from_secs(2);

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const ERROR_SHARING_VIOLATION: i32 = 32;

fn header(kind: &[u8; 4]) -> [u8; HEADER as usize] {
    let mut h = [0u8; HEADER as usize];
    h[..16].copy_from_slice(MAGIC);
    h[16..20].copy_from_slice(kind);
    h[20..24].copy_from_slice(&FORMAT.to_le_bytes());
    h
}

/// The first 8 bytes of the BLAKE3 of `bytes`.
fn check8(bytes: &[u8]) -> [u8; 8] {
    let mut check = [0u8; 8];
    check.copy_from_slice(&blake3::hash(bytes).as_bytes()[..8]);
    check
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().unwrap_or_default())
}

/// Seconds since 1970, as records keep them.
fn unix_now() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u32::try_from(d.as_secs()).unwrap_or(u32::MAX))
}

/// Where an entry is in the data file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Loc {
    /// Where its data record (the head) starts.
    offset: u64,
    len: u32,
    time: u32,
    check: [u8; 8],
}

impl Loc {
    fn bytes_at(&self) -> u64 {
        self.offset + RECORD as u64
    }

    fn end(&self) -> u64 {
        self.bytes_at() + u64::from(self.len)
    }
}

fn head_record(key: &Key, loc: &Loc) -> [u8; RECORD] {
    let mut r = [0u8; RECORD];
    r[..4].copy_from_slice(&RECORD_TAG);
    r[4..8].copy_from_slice(&loc.len.to_le_bytes());
    r[8..40].copy_from_slice(key);
    r[40..48].copy_from_slice(&loc.check);
    r[48..52].copy_from_slice(&loc.time.to_le_bytes());
    let own = check8(&r[..56]);
    r[56..].copy_from_slice(&own);
    r
}

/// The entry a data record's head at `offset` names, if it is a whole head.
fn parse_head(r: &[u8], offset: u64) -> Option<(Key, Loc)> {
    if r.len() != RECORD || r[..4] != RECORD_TAG || r[56..] != check8(&r[..56]) {
        return None;
    }
    let key: Key = r[8..40].try_into().ok()?;
    let check: [u8; 8] = r[40..48].try_into().ok()?;
    Some((key, Loc { offset, len: word(&r[4..8]), time: word(&r[48..52]), check }))
}

fn index_record(key: &Key, loc: &Loc) -> [u8; RECORD] {
    let mut r = [0u8; RECORD];
    r[..32].copy_from_slice(key);
    r[32..40].copy_from_slice(&loc.offset.to_le_bytes());
    r[40..44].copy_from_slice(&loc.len.to_le_bytes());
    r[44..48].copy_from_slice(&loc.time.to_le_bytes());
    r[48..56].copy_from_slice(&loc.check);
    let own = check8(&r[..56]);
    r[56..].copy_from_slice(&own);
    r
}

fn parse_index(r: &[u8]) -> Option<(Key, Loc)> {
    if r.len() != RECORD || r[56..] != check8(&r[..56]) {
        return None;
    }
    let key: Key = r[..32].try_into().ok()?;
    let check: [u8; 8] = r[48..56].try_into().ok()?;
    let offset = u64::from_le_bytes(r[32..40].try_into().ok()?);
    Some((key, Loc { offset, len: word(&r[40..44]), time: word(&r[44..48]), check }))
}

fn read_all_at(file: &File, mut out: &mut [u8], mut at: u64) -> io::Result<()> {
    while !out.is_empty() {
        match file.seek_read(out, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                out = &mut out[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

fn write_all_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, at)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => {
                bytes = &bytes[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

/// Whether `file` starts with `expected`; an error is a read that failed, not another file.
fn has_header(file: &File, expected: &[u8; HEADER as usize]) -> io::Result<bool> {
    if file.metadata()?.len() < HEADER {
        return Ok(false);
    }
    let mut found = [0u8; HEADER as usize];
    read_all_at(file, &mut found, 0)?;
    Ok(found == *expected)
}

/// Which of the two files the writer must put aside before it starts a pack: a data file
/// that is not empty and has not this format's header (with its index, which names its
/// bytes), or an index of another format, or one left without its data. An error is a read
/// that failed, not another file: nothing is put aside then, and the pack is not used.
fn not_ours(data: &File, index: &File) -> io::Result<Vec<&'static str>> {
    let (data_len, index_len) = (data.metadata()?.len(), index.metadata()?.len());
    let data_ours = data_len == 0 || has_header(data, &header(b"DATA"))?;
    let index_ours = index_len == 0 || has_header(index, &header(b"INDX"))?;
    Ok(if !data_ours {
        if index_len > 0 { vec![DATA, INDEX] } else { vec![DATA] }
    } else if !index_ours || (data_len == 0 && index_len > 0) {
        vec![INDEX]
    } else {
        Vec::new()
    })
}

/// Renames the file `name` of `dir` to `<name>.aside-<seconds since 1970>[-<n>]`, a name no
/// build reads: its bytes stay as they are, for a build of its format to be given back by
/// hand, or to be deleted by the user. Nothing here ever empties or deletes it.
fn set_aside(dir: &Path, name: &str, what: &'static str) -> io::Result<()> {
    let from = dir.join(name);
    let bytes = std::fs::metadata(&from).map_or(0, |m| m.len());
    let now = unix_now();
    let to = (0..100)
        .map(|n| dir.join(if n == 0 { format!("{name}.aside-{now}") } else { format!("{name}.aside-{now}-{n}") }))
        .find(|to| !to.exists())
        .ok_or_else(|| io::Error::other("no free name to put a pack's file aside under"))?;
    std::fs::rename(&from, &to)?;
    tracing::warn!(
        what,
        file = %from.display(),
        kept_as = %to.display(),
        mb = bytes >> 20,
        "pack: a file that is no pack of this build's format (another format, a damaged header, or an index \
         without its data) was put aside under another name, untouched, and a new pack is started; it takes \
         disk space until it is deleted by hand"
    );
    Ok(())
}

/// The first whole head of a data record at or after `from` whose bytes lie inside the
/// file: where the records go on behind bytes that are no record. Every byte is looked at
/// (records are not aligned), so this is slow over gigabytes; it runs only behind a head
/// that does not parse.
fn find_head(data: &File, from: u64, data_len: u64) -> io::Result<Option<(Key, Loc)>> {
    const CHUNK: usize = 1 << 20;
    let mut chunk = vec![0u8; CHUNK.min(data_len.saturating_sub(from) as usize)];
    let mut at = from;
    while at + RECORD as u64 <= data_len {
        let n = chunk.len().min((data_len - at) as usize);
        read_all_at(data, &mut chunk[..n], at)?;
        for i in 0..=n - RECORD {
            if chunk[i..i + 4] != RECORD_TAG {
                continue;
            }
            if let Some(found) = parse_head(&chunk[i..i + RECORD], at + i as u64)
                && found.1.end() <= data_len
            {
                return Ok(Some(found));
            }
        }
        // (the next chunk begins where a head could still start in this one)
        at += (n - (RECORD - 1)) as u64;
    }
    Ok(None)
}

/// Where the writer appends next.
struct Ends {
    data: u64,
    index: u64,
    /// A write failed: nothing more is stored in this run.
    failed: bool,
}

/// A process that only reads: how far it has read the index, and when it last looked for more.
struct Seen {
    index: u64,
    looked: Option<Instant>,
}

/// What [`Pack::put`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Put {
    /// Appended: readable from now, on disk for good after the next [`Pack::flush`].
    Stored,
    /// An entry of this key is there and `replace` was not asked.
    Already,
    /// Another process writes this pack: the caller keeps the entry its old way.
    NotWriter,
    /// A write failed (now or earlier in this run), or the entry is over 4 GiB.
    Failed,
}

/// The pack's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stats {
    pub(crate) writer: bool,
    pub(crate) entries: u64,
    /// The data file's bytes that records take (dead ones included).
    pub(crate) data_bytes: u64,
    /// Since the open: entries read, entries that failed their check, entries stored and
    /// their bytes.
    pub(crate) read: u64,
    pub(crate) bad: u64,
    pub(crate) stored: u64,
    pub(crate) stored_bytes: u64,
}

/// An open pack.
pub(crate) struct Pack {
    /// What it holds, for the log.
    what: &'static str,
    data: File,
    index: File,
    entries: RwLock<HashMap<Key, Loc>>,
    /// In the process that writes. Locked before `entries`.
    ends: Option<Mutex<Ends>>,
    /// In a process that only reads.
    seen: Option<Mutex<Seen>>,
    said_failed: AtomicBool,
    /// Read, bad, stored, stored bytes, data end.
    counts: [AtomicU64; 5],
}

/// Reads the index records from `from` to the last whole one before `index_len` into
/// `entries` (a later record of a key wins), leaving out records that fail their check or
/// name data past `data_len`. Gives where the last whole record ends, the highest end of
/// the data they name, and how many were left out.
fn load_index(
    index: &File,
    from: u64,
    index_len: u64,
    data_len: u64,
    entries: &mut HashMap<Key, Loc>,
) -> io::Result<(u64, u64, u64)> {
    let mut remaining = (index_len.saturating_sub(from) / RECORD as u64) as usize;
    let (mut at, mut data_end, mut bad) = (from, HEADER, 0u64);
    let mut chunk = vec![0u8; INDEX_CHUNK.min(remaining.max(1)) * RECORD];
    while remaining > 0 {
        let take = remaining.min(INDEX_CHUNK);
        let bytes = take * RECORD;
        read_all_at(index, &mut chunk[..bytes], at)?;
        for record in chunk[..bytes].chunks_exact(RECORD) {
            match parse_index(record) {
                Some((key, loc)) if loc.offset >= HEADER && loc.end() <= data_len => {
                    data_end = data_end.max(loc.end());
                    entries.insert(key, loc);
                }
                _ => bad += 1,
            }
        }
        remaining -= take;
        at += bytes as u64;
    }
    Ok((at, data_end, bad))
}

/// Appends one entry: its data record, then its index record.
fn append(data: &File, index: &File, ends: &mut Ends, key: &Key, bytes: &[u8], time: u32) -> io::Result<Loc> {
    let len = u32::try_from(bytes.len()).map_err(|_| io::Error::other("an entry over 4 GiB"))?;
    let loc = Loc { offset: ends.data, len, time, check: check8(bytes) };
    let head = head_record(key, &loc);
    if bytes.len() <= MERGE_MAX {
        let mut whole = Vec::with_capacity(RECORD + bytes.len());
        whole.extend_from_slice(&head);
        whole.extend_from_slice(bytes);
        write_all_at(data, &whole, loc.offset)?;
    } else {
        write_all_at(data, &head, loc.offset)?;
        write_all_at(data, bytes, loc.bytes_at())?;
    }
    write_all_at(index, &index_record(key, &loc), ends.index)?;
    ends.data = loc.end();
    ends.index += RECORD as u64;
    Ok(loc)
}

impl Pack {
    /// Opens the pack in `dir` (made if it is not there): as its writer, or to read only
    /// when another process writes it. An error leaves the files as they are; the caller
    /// then works without a pack.
    ///
    /// A file there that is no pack of this format (another build's format, a damaged
    /// header, an index without its data) is never emptied: the writer puts it aside
    /// under another name ([`set_aside`]) and starts a new pack beside it.
    pub(crate) fn open(dir: &Path, what: &'static str) -> io::Result<Pack> {
        std::fs::create_dir_all(dir)?;
        let own = |name: &str| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                // A second process does not write the same pack.
                .share_mode(FILE_SHARE_READ)
                .open(dir.join(name))
        };
        // Twice at most: once to put files aside (they cannot be renamed while open here).
        for _ in 0..2 {
            let (data, index) = match own(DATA).and_then(|data| Ok((data, own(INDEX)?))) {
                Ok(files) => files,
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => return Self::open_reading(dir, what),
                Err(e) => return Err(e),
            };
            let aside = not_ours(&data, &index)?;
            if aside.is_empty() {
                return Self::open_writing(dir, what, data, index);
            }
            drop((data, index));
            for name in aside {
                set_aside(dir, name, what)?;
            }
        }
        Err(io::Error::other("the pack's files are not of this format and could not be put aside"))
    }

    /// `data` and `index` are empty or have this format's headers ([`not_ours`]).
    fn open_writing(dir: &Path, what: &'static str, data: File, index: File) -> io::Result<Pack> {
        let mut data_len = data.metadata()?.len();
        if data_len == 0 {
            write_all_at(&data, &header(b"DATA"), 0)?;
            data_len = HEADER;
        }
        let mut entries = HashMap::new();
        let mut ends = Ends { data: HEADER, index: HEADER, failed: false };
        let index_len = index.metadata()?.len();
        let (mut left_out, mut torn) = (0, 0);
        if index_len == 0 {
            // No index: made again from the data records below.
            write_all_at(&index, &header(b"INDX"), 0)?;
        } else {
            let (end, data_end, bad) = load_index(&index, HEADER, index_len, data_len, &mut entries)?;
            (ends.index, ends.data, left_out, torn) = (end, data_end, bad, index_len - end);
            if torn > 0 {
                // (less than one record, never whole: an index record cut by a crash)
                index.set_len(end)?;
            }
        }
        // Data records the index does not name (their index records were lost, or the whole
        // index was): by their heads. A head that is not whole (a damaged one, or the record
        // a crash cut) is stepped over to the next whole head, so one damaged head costs its
        // own entry and not every entry behind it; and what is written next goes behind the
        // last whole record found, never over one.
        let (mut found_again, mut stepped_over) = (0u64, 0u64);
        let mut head = [0u8; RECORD];
        while ends.data + RECORD as u64 <= data_len {
            read_all_at(&data, &mut head, ends.data)?;
            let here = parse_head(&head, ends.data).filter(|(_, loc)| loc.end() <= data_len);
            let (key, loc) = match here {
                Some(found) => found,
                None => match find_head(&data, ends.data + 1, data_len)? {
                    Some(found) => {
                        stepped_over += found.1.offset - ends.data;
                        found
                    }
                    None => break,
                },
            };
            write_all_at(&index, &index_record(&key, &loc), ends.index)?;
            ends.index += RECORD as u64;
            ends.data = loc.end();
            entries.insert(key, loc);
            found_again += 1;
        }
        tracing::info!(
            what,
            dir = %dir.display(),
            entries = entries.len(),
            mb = ends.data >> 20,
            index_records_left_out = left_out,
            torn_index_bytes = torn,
            found_again_in_the_data = found_again,
            damaged_bytes_stepped_over = stepped_over,
            data_bytes_past_the_last_record = data_len - ends.data,
            "pack: opened, this process writes it"
        );
        let counts = [const { AtomicU64::new(0) }; 5];
        counts[4].store(ends.data, Relaxed);
        Ok(Pack {
            what,
            data,
            index,
            entries: RwLock::new(entries),
            ends: Some(Mutex::new(ends)),
            seen: None,
            said_failed: AtomicBool::new(false),
            counts,
        })
    }

    fn open_reading(dir: &Path, what: &'static str) -> io::Result<Pack> {
        let shared = |name: &str| {
            OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE).open(dir.join(name))
        };
        let (data, index) = (shared(DATA)?, shared(INDEX)?);
        if !has_header(&data, &header(b"DATA"))? || !has_header(&index, &header(b"INDX"))? {
            return Err(io::Error::other("the pack another process writes has no header yet, or another format"));
        }
        let mut entries = HashMap::new();
        let (end, data_end, _) =
            load_index(&index, HEADER, index.metadata()?.len(), data.metadata()?.len(), &mut entries)?;
        tracing::info!(
            what,
            dir = %dir.display(),
            entries = entries.len(),
            "pack: opened to read; another process writes it, so this one keeps its new entries as files"
        );
        let counts = [const { AtomicU64::new(0) }; 5];
        counts[4].store(data_end, Relaxed);
        Ok(Pack {
            what,
            data,
            index,
            entries: RwLock::new(entries),
            ends: None,
            seen: Some(Mutex::new(Seen { index: end, looked: None })),
            said_failed: AtomicBool::new(false),
            counts,
        })
    }

    /// Whether this process writes the pack.
    pub(crate) fn writer(&self) -> bool {
        self.ends.is_some()
    }

    /// In a process that only reads: takes in the index records the writer added since the
    /// last look, at most every [`LOOK_EVERY`] unless `now`. Whether any came.
    fn look(&self, now: bool) -> bool {
        let Some(seen) = &self.seen else { return false };
        let Ok(mut seen) = seen.try_lock() else { return false };
        if !now && seen.looked.is_some_and(|at| at.elapsed() < LOOK_EVERY) {
            return false;
        }
        seen.looked = Some(Instant::now());
        let (Ok(index), Ok(data)) = (self.index.metadata(), self.data.metadata()) else { return false };
        if index.len() < seen.index + RECORD as u64 {
            return false;
        }
        let mut new = HashMap::new();
        let Ok((end, data_end, _)) = load_index(&self.index, seen.index, index.len(), data.len(), &mut new) else {
            return false;
        };
        seen.index = end;
        self.counts[4].fetch_max(data_end, Relaxed);
        let came = !new.is_empty();
        self.entries.write().unwrap_or_else(|e| e.into_inner()).extend(new);
        came
    }

    fn loc(&self, key: &Key) -> Option<Loc> {
        let found = self.entries.read().unwrap_or_else(|e| e.into_inner()).get(key).copied();
        if found.is_some() || !self.look(false) {
            return found;
        }
        self.entries.read().unwrap_or_else(|e| e.into_inner()).get(key).copied()
    }

    /// Whether the pack has an entry of `key` (its bytes are checked only when read).
    pub(crate) fn contains(&self, key: &Key) -> bool {
        self.loc(key).is_some()
    }

    /// Forgets the entry at `loc` for this run (its bytes failed): a later one stays.
    fn forget(&self, key: &Key, loc: &Loc) {
        let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
        if entries.get(key) == Some(loc) {
            entries.remove(key);
        }
        self.counts[1].fetch_add(1, Relaxed);
    }

    /// The entry of `key`, read from the data file and held against its check; `None` when
    /// there is none or its bytes fail (it is then forgotten, and made again by the caller).
    pub(crate) fn get(&self, key: &Key) -> Option<Vec<u8>> {
        let loc = self.loc(key)?;
        let mut bytes = vec![0u8; loc.len as usize];
        if read_all_at(&self.data, &mut bytes, loc.bytes_at()).is_err() || check8(&bytes) != loc.check {
            self.forget(key, &loc);
            return None;
        }
        self.counts[0].fetch_add(1, Relaxed);
        Some(bytes)
    }

    /// `len` bytes at `at` of the entry of `key`, not held against the entry's check (the
    /// caller holds them against a check of its own). `None` when there is no entry, the
    /// part is not inside it, or the read fails.
    pub(crate) fn get_part(&self, key: &Key, at: u32, len: u32) -> Option<Vec<u8>> {
        let loc = self.loc(key)?;
        if at.checked_add(len)? > loc.len {
            return None;
        }
        let mut bytes = vec![0u8; len as usize];
        read_all_at(&self.data, &mut bytes, loc.bytes_at() + u64::from(at)).ok()?;
        self.counts[0].fetch_add(1, Relaxed);
        Some(bytes)
    }

    /// Stores `bytes` under `key`: appended unless an entry of the key is there, or over it
    /// with `replace` (the one there was refused by its reader; the new record wins).
    pub(crate) fn put(&self, key: &Key, bytes: &[u8], replace: bool) -> Put {
        let Some(ends) = &self.ends else { return Put::NotWriter };
        let mut ends = ends.lock().unwrap_or_else(|e| e.into_inner());
        if ends.failed {
            return Put::Failed;
        }
        if !replace && self.entries.read().unwrap_or_else(|e| e.into_inner()).contains_key(key) {
            return Put::Already;
        }
        match append(&self.data, &self.index, &mut ends, key, bytes, unix_now()) {
            Ok(loc) => {
                self.entries.write().unwrap_or_else(|e| e.into_inner()).insert(*key, loc);
                self.counts[2].fetch_add(1, Relaxed);
                self.counts[3].fetch_add(bytes.len() as u64, Relaxed);
                self.counts[4].store(ends.data, Relaxed);
                Put::Stored
            }
            Err(error) => {
                // What was written of it lies past the ends kept: never indexed, and written
                // over by a later run.
                ends.failed = true;
                if !self.said_failed.swap(true, Relaxed) {
                    tracing::warn!(what = self.what, %error, "pack: a write failed, nothing more is stored in it in this run");
                }
                Put::Failed
            }
        }
    }

    /// Has the system write what was stored to the disk, the data before the index. True
    /// only in the process that writes the pack, when every entry stored before the call is
    /// on disk. A process that only reads gets false: it cannot have the writer's entries
    /// written out, and what it reads back may still be in the system's file cache alone, so
    /// nothing may be removed on its word.
    ///
    /// The append lock is not held over the two syncs (tens to hundreds of ms on a busy
    /// disk): threads that store meanwhile go on. What they store during the call is on disk
    /// or not; an index record that got there without its data fails its check when read.
    /// Call it from a thread no frame waits for.
    pub(crate) fn flush(&self) -> bool {
        let Some(ends) = &self.ends else { return false };
        if ends.lock().unwrap_or_else(|e| e.into_inner()).failed {
            return false;
        }
        #[cfg(test)]
        {
            if let Some(meanwhile) = BEFORE_SYNC.get() {
                meanwhile(self);
            }
            if SYNC_FAILS.get() {
                return false;
            }
        }
        self.data.sync_data().is_ok() && self.index.sync_data().is_ok()
    }

    pub(crate) fn stats(&self) -> Stats {
        let n = |i: usize| self.counts[i].load(Relaxed);
        Stats {
            writer: self.writer(),
            entries: self.entries.read().unwrap_or_else(|e| e.into_inner()).len() as u64,
            data_bytes: n(4),
            read: n(0),
            bad: n(1),
            stored: n(2),
            stored_bytes: n(3),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: this thread's flushes fail (as a disk that does not sync).
    pub(crate) static SYNC_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: run by this thread's flushes where they sync, as another thread would run
    /// meanwhile.
    static BEFORE_SYNC: std::cell::Cell<Option<fn(&Pack)>> = const { std::cell::Cell::new(None) };
}

/// What [`compact`] did.
// (Not called yet outside the tests: the clean-up that calls it is still to be wired to a
// command the launcher can run.)
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Compacted {
    pub(crate) kept: u64,
    pub(crate) dropped: u64,
    pub(crate) bytes_before: u64,
    pub(crate) bytes_after: u64,
}

/// Writes the pack in `dir` anew with the entries `keep` says to keep (by key and the time
/// the entry was written, seconds since 1970) and whose bytes still pass their check, then
/// puts the new files in place of the old. Refused while another process has the pack
/// open. A crash on the way leaves a pack that opens: the old data with its index, the old
/// or the new data with no index (made again from the data), or the new pair.
#[allow(dead_code)]
pub(crate) fn compact(dir: &Path, what: &'static str, keep: &dyn Fn(&Key, u32) -> bool) -> io::Result<Compacted> {
    let old = Pack::open(dir, what)?;
    if !old.writer() {
        return Err(io::Error::other("the pack is open in another process"));
    }
    let mut all: Vec<(Key, Loc)> =
        old.entries.read().unwrap_or_else(|e| e.into_inner()).iter().map(|(key, loc)| (*key, *loc)).collect();
    all.sort_by_key(|(_, loc)| loc.offset);
    let (new_data, new_index) = (dir.join(format!("{DATA}.new")), dir.join(format!("{INDEX}.new")));
    let make = |path: &Path| OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path);
    let (data, index) = (make(&new_data)?, make(&new_index)?);
    write_all_at(&data, &header(b"DATA"), 0)?;
    write_all_at(&index, &header(b"INDX"), 0)?;
    let mut ends = Ends { data: HEADER, index: HEADER, failed: false };
    let (mut kept, mut dropped) = (0u64, 0u64);
    for (key, loc) in all {
        let bytes = if keep(&key, loc.time) { old.get(&key) } else { None };
        let Some(bytes) = bytes else {
            dropped += 1;
            continue;
        };
        append(&data, &index, &mut ends, &key, &bytes, loc.time)?;
        kept += 1;
    }
    data.sync_all()?;
    index.sync_all()?;
    let bytes_before = old.stats().data_bytes;
    drop((data, index, old));
    let (data, index, aside) = (dir.join(DATA), dir.join(INDEX), dir.join(format!("{INDEX}.old")));
    let _ = std::fs::remove_file(&aside);
    std::fs::rename(&index, &aside)?;
    if let Err(e) = std::fs::rename(&new_data, &data) {
        // Back to the old pair.
        let _ = std::fs::rename(&aside, &index);
        let _ = std::fs::remove_file(&new_data);
        let _ = std::fs::remove_file(&new_index);
        return Err(e);
    }
    std::fs::rename(&new_index, &index)?;
    let _ = std::fs::remove_file(&aside);
    tracing::info!(what, dir = %dir.display(), kept, dropped, mb_before = bytes_before >> 20, mb_after = ends.data >> 20, "pack: written anew");
    Ok(Compacted { kept, dropped, bytes_before, bytes_after: ends.data })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A folder of this test's own under the system's temporary folder, removed at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static MADE: AtomicU64 = AtomicU64::new(0);
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "larp-pack-test-{}-{nonce}-{}",
                std::process::id(),
                MADE.fetch_add(1, Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn open(&self) -> Pack {
            Pack::open(&self.0, "test").unwrap()
        }

        /// The file `name` with `change` applied to its bytes.
        fn change(&self, name: &str, change: impl FnOnce(&mut Vec<u8>)) {
            let path = self.0.join(name);
            let mut bytes = std::fs::read(&path).unwrap();
            change(&mut bytes);
            std::fs::write(&path, bytes).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(n: u8) -> Key {
        [n; 32]
    }

    fn entry(n: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| n.wrapping_add((i as u8).wrapping_mul(7))).collect()
    }

    #[test]
    fn an_entry_reads_back_now_and_after_the_pack_is_opened_again() {
        let dir = Scratch::new();
        let pack = dir.open();
        assert!(pack.writer());
        assert_eq!(pack.get(&key(1)), None);
        assert_eq!(pack.put(&key(1), &entry(1, 1000), false), Put::Stored);
        // One over the size that goes out in one write with its head.
        assert_eq!(pack.put(&key(2), &entry(2, MERGE_MAX + 1), false), Put::Stored);
        assert_eq!(pack.put(&key(3), &[], false), Put::Stored);
        assert_eq!(pack.put(&key(1), &entry(9, 10), false), Put::Already);
        assert_eq!(pack.get(&key(1)), Some(entry(1, 1000)));
        assert!(pack.flush());
        drop(pack);
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 3);
        assert_eq!(pack.get(&key(1)), Some(entry(1, 1000)));
        assert_eq!(pack.get(&key(2)), Some(entry(2, MERGE_MAX + 1)));
        assert_eq!(pack.get(&key(3)), Some(Vec::new()));
        assert_eq!(pack.get_part(&key(1), 10, 5), Some(entry(1, 1000)[10..15].to_vec()));
        assert_eq!(pack.get_part(&key(1), 999, 2), None, "a part past the entry's end");
        // The control: a key never stored is not there.
        assert!(!pack.contains(&key(4)));
        assert_eq!(pack.stats().bad, 0);
    }

    #[test]
    fn a_replaced_entry_reads_as_the_later_one() {
        let dir = Scratch::new();
        let pack = dir.open();
        pack.put(&key(1), &entry(1, 300), false);
        assert_eq!(pack.put(&key(1), &entry(5, 200), true), Put::Stored);
        assert_eq!(pack.get(&key(1)), Some(entry(5, 200)));
        drop(pack);
        assert_eq!(dir.open().get(&key(1)), Some(entry(5, 200)));
    }

    #[test]
    fn a_write_cut_short_costs_only_the_entry_being_written() {
        let dir = Scratch::new();
        let pack = dir.open();
        pack.put(&key(1), &entry(1, 500), false);
        pack.put(&key(2), &entry(2, 500), false);
        drop(pack);
        // A third entry's data record cut in its bytes, and no index record for it.
        let cut = {
            let loc = Loc { offset: 0, len: 4000, time: 1, check: check8(&entry(3, 4000)) };
            let mut record = head_record(&key(3), &loc).to_vec();
            record.extend_from_slice(&entry(3, 4000)[..1234]);
            record
        };
        dir.change(DATA, |bytes| bytes.extend_from_slice(&cut));
        // And an index record torn in the middle.
        dir.change(INDEX, |bytes| bytes.extend_from_slice(&[0xEE; 20]));
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 2);
        assert_eq!(pack.get(&key(1)), Some(entry(1, 500)));
        assert_eq!(pack.get(&key(2)), Some(entry(2, 500)));
        assert_eq!(pack.get(&key(3)), None);
        // The next entry is written over the torn tails and reads back, also after another open.
        assert_eq!(pack.put(&key(3), &entry(3, 4000), false), Put::Stored);
        assert_eq!(pack.get(&key(3)), Some(entry(3, 4000)));
        drop(pack);
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 3);
        assert_eq!(pack.get(&key(3)), Some(entry(3, 4000)));
        assert_eq!(pack.stats().bad, 0);
    }

    #[test]
    fn data_whose_index_record_was_lost_is_found_again() {
        let dir = Scratch::new();
        let pack = dir.open();
        for n in 1..=3 {
            pack.put(&key(n), &entry(n, 100 * usize::from(n)), false);
        }
        drop(pack);
        // The last index record never reached the disk.
        dir.change(INDEX, |bytes| bytes.truncate(bytes.len() - RECORD));
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 3);
        assert_eq!(pack.get(&key(3)), Some(entry(3, 300)));
        drop(pack);
        // The whole index gone, or not an index: made again from the data.
        std::fs::remove_file(dir.0.join(INDEX)).unwrap();
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 3);
        drop(pack);
        dir.change(INDEX, |bytes| bytes[3] ^= 0xFF);
        let pack = dir.open();
        for n in 1..=3 {
            assert_eq!(pack.get(&key(n)), Some(entry(n, 100 * usize::from(n))), "entry {n}");
        }
    }

    #[test]
    fn a_damaged_entry_is_absent_and_can_be_stored_again() {
        let dir = Scratch::new();
        let pack = dir.open();
        for n in 1..=3 {
            pack.put(&key(n), &entry(n, 256), false);
        }
        drop(pack);
        // One byte of the second entry's bytes.
        let at = HEADER as usize + (RECORD + 256) + RECORD + 100;
        dir.change(DATA, |bytes| bytes[at] ^= 1);
        let pack = dir.open();
        assert_eq!(pack.get(&key(2)), None);
        assert_eq!(pack.stats().bad, 1);
        assert!(!pack.contains(&key(2)), "forgotten once it failed");
        assert_eq!(pack.get(&key(1)), Some(entry(1, 256)));
        assert_eq!(pack.get(&key(3)), Some(entry(3, 256)));
        // Made again by the caller and stored: the later record wins, now and from the next open.
        assert_eq!(pack.put(&key(2), &entry(2, 256), false), Put::Stored);
        assert_eq!(pack.get(&key(2)), Some(entry(2, 256)));
        drop(pack);
        let pack = dir.open();
        assert_eq!(pack.get(&key(2)), Some(entry(2, 256)));
        assert_eq!(pack.stats().bad, 0);
    }

    #[test]
    fn a_damaged_index_record_costs_its_entry_alone() {
        let dir = Scratch::new();
        let pack = dir.open();
        for n in 1..=3 {
            pack.put(&key(n), &entry(n, 64), false);
        }
        drop(pack);
        // The second index record's offset.
        dir.change(INDEX, |bytes| bytes[HEADER as usize + RECORD + 33] ^= 0x40);
        let pack = dir.open();
        assert_eq!(pack.get(&key(2)), None);
        assert_eq!(pack.get(&key(1)), Some(entry(1, 64)));
        assert_eq!(pack.get(&key(3)), Some(entry(3, 64)));
    }

    /// The files set aside in `dir`: those named `<name>.aside-...`, with their bytes.
    fn aside(dir: &Scratch, name: &str) -> Vec<Vec<u8>> {
        std::fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().starts_with(&format!("{name}.aside-")))
            .map(|f| std::fs::read(f.path()).unwrap())
            .collect()
    }

    #[test]
    fn a_file_that_is_not_a_pack_is_put_aside_whole_and_never_emptied() {
        let dir = Scratch::new();
        std::fs::write(dir.0.join(DATA), vec![7u8; 5000]).unwrap();
        std::fs::write(dir.0.join(INDEX), vec![9u8; 640]).unwrap();
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 0);
        assert_eq!(pack.put(&key(1), &entry(1, 10), false), Put::Stored);
        drop(pack);
        assert_eq!(dir.open().get(&key(1)), Some(entry(1, 10)));
        assert_eq!(aside(&dir, DATA), [vec![7u8; 5000]], "the other file's bytes are all there");
        assert_eq!(aside(&dir, INDEX), [vec![9u8; 640]]);
    }

    /// A pack of this build with one byte of its header changed, as a pack of a later
    /// format would look (or a damaged header): every record of it stays on disk.
    #[test]
    fn a_pack_of_another_format_keeps_its_bytes_under_another_name() {
        let dir = Scratch::new();
        let pack = dir.open();
        for n in 1..=3 {
            pack.put(&key(n), &entry(n, 2000), false);
        }
        drop(pack);
        // The format word.
        dir.change(DATA, |bytes| bytes[20] ^= 3);
        let before = std::fs::read(dir.0.join(DATA)).unwrap();
        let before_index = std::fs::read(dir.0.join(INDEX)).unwrap();
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 0, "not read as this format");
        assert_eq!(pack.put(&key(9), &entry(9, 10), false), Put::Stored);
        drop(pack);
        assert_eq!(aside(&dir, DATA), [before]);
        assert_eq!(aside(&dir, INDEX), [before_index]);
        // Given back by hand under its name with its header as it was, it is the pack it was.
        let kept = std::fs::read_dir(&dir.0)
            .unwrap()
            .flatten()
            .find(|f| f.file_name().to_string_lossy().starts_with(&format!("{DATA}.aside-")))
            .unwrap()
            .path();
        std::fs::remove_file(dir.0.join(INDEX)).unwrap();
        std::fs::rename(&kept, dir.0.join(DATA)).unwrap();
        dir.change(DATA, |bytes| bytes[20] ^= 3);
        let pack = dir.open();
        for n in 1..=3 {
            assert_eq!(pack.get(&key(n)), Some(entry(n, 2000)), "entry {n}");
        }
    }

    /// An index of another format alone, and an index whose data file is gone: the index
    /// is put aside, the data stays the pack it is.
    #[test]
    fn an_index_that_is_not_this_packs_is_put_aside_and_made_again() {
        let dir = Scratch::new();
        let pack = dir.open();
        pack.put(&key(1), &entry(1, 300), false);
        drop(pack);
        dir.change(INDEX, |bytes| bytes[3] ^= 0xFF);
        let pack = dir.open();
        assert_eq!(pack.get(&key(1)), Some(entry(1, 300)));
        drop(pack);
        assert_eq!(aside(&dir, INDEX).len(), 1);
        assert!(aside(&dir, DATA).is_empty());
        std::fs::remove_file(dir.0.join(DATA)).unwrap();
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 0);
        drop(pack);
        assert_eq!(aside(&dir, INDEX).len(), 2);
    }

    /// The index is gone and one head in the middle of the data is damaged: the entries
    /// behind it are found by their own heads, and the next entry stored is written behind
    /// them, not over them.
    #[test]
    fn a_damaged_head_costs_its_entry_alone_when_the_index_is_made_again() {
        let dir = Scratch::new();
        let pack = dir.open();
        for n in 1..=4 {
            pack.put(&key(n), &entry(n, 3000), false);
        }
        drop(pack);
        std::fs::remove_file(dir.0.join(INDEX)).unwrap();
        // A byte of the second record's head (its key).
        let second = HEADER as usize + RECORD + 3000;
        dir.change(DATA, |bytes| bytes[second + 10] ^= 1);
        let pack = dir.open();
        assert_eq!(pack.get(&key(2)), None, "its head is damaged: not found without the index");
        for n in [1, 3, 4] {
            assert_eq!(pack.get(&key(n)), Some(entry(n, 3000)), "entry {n}");
        }
        // Stored anew and a new one: behind the fourth, over nothing.
        assert_eq!(pack.put(&key(2), &entry(2, 3000), false), Put::Stored);
        assert_eq!(pack.put(&key(5), &entry(5, 9000), false), Put::Stored);
        drop(pack);
        let pack = dir.open();
        for n in 1..=4 {
            assert_eq!(pack.get(&key(n)), Some(entry(n, 3000)), "entry {n} after the next open");
        }
        assert_eq!(pack.get(&key(5)), Some(entry(5, 9000)));
        assert_eq!(pack.stats().bad, 0);
        // With the index there, a damaged head costs nothing: entries are read through it.
        drop(pack);
        dir.change(DATA, |bytes| bytes[HEADER as usize + 10] ^= 1);
        assert_eq!(dir.open().get(&key(1)), Some(entry(1, 3000)));
    }

    /// The same when the damage is long, and behind the last whole record: a record cut by
    /// a crash is written over, a whole one behind damage is not.
    #[test]
    fn records_are_found_behind_bytes_that_are_no_record() {
        let dir = Scratch::new();
        let pack = dir.open();
        pack.put(&key(1), &entry(1, 100), false);
        drop(pack);
        // Junk, a whole record the index does not name, then a record cut short.
        let whole = {
            let loc = Loc { offset: 0, len: 500, time: 5, check: check8(&entry(2, 500)) };
            let mut record = head_record(&key(2), &loc).to_vec();
            record.extend_from_slice(&entry(2, 500));
            record
        };
        dir.change(DATA, |bytes| {
            bytes.extend_from_slice(&[0x4C; 777]);
            bytes.extend_from_slice(&whole);
            bytes.extend_from_slice(&whole[..200]);
        });
        let pack = dir.open();
        assert_eq!(pack.get(&key(2)), Some(entry(2, 500)));
        assert_eq!(pack.put(&key(3), &entry(3, 50), false), Put::Stored);
        drop(pack);
        let pack = dir.open();
        for (n, len) in [(1, 100), (2, 500), (3, 50)] {
            assert_eq!(pack.get(&key(n)), Some(entry(n, len)), "entry {n}");
        }
    }

    #[test]
    fn a_second_opener_reads_and_does_not_write() {
        let dir = Scratch::new();
        let writer = dir.open();
        writer.put(&key(1), &entry(1, 700), false);
        // As another process would: the files are open without write sharing.
        let reader = dir.open();
        assert!(writer.writer() && !reader.writer());
        assert_eq!(reader.get(&key(1)), Some(entry(1, 700)));
        assert_eq!(reader.put(&key(2), &entry(2, 5), false), Put::NotWriter);
        assert!(!reader.flush(), "a reader cannot say that the writer's entries are on disk");
        assert!(writer.flush());
        // What the writer stores later comes to the reader when it looks.
        assert_eq!(writer.put(&key(3), &entry(3, 900), false), Put::Stored);
        assert!(reader.look(true));
        assert_eq!(reader.get(&key(3)), Some(entry(3, 900)));
        assert!(!reader.look(true), "nothing new since");
        // The reader changed nothing: the writer's pack is whole, with its two entries.
        drop(reader);
        drop(writer);
        let pack = dir.open();
        assert!(pack.writer(), "the pack is free again once both are closed");
        assert_eq!(pack.stats().entries, 2);
        assert_eq!(pack.get(&key(2)), None);
    }

    #[test]
    fn a_flush_does_not_hold_the_lock_that_storing_threads_take() {
        fn store_meanwhile(pack: &Pack) {
            assert!(pack.ends.as_ref().unwrap().try_lock().is_ok(), "the append lock is held over the disk syncs");
            assert_eq!(pack.put(&[0xEE; 32], b"stored during the flush", false), Put::Stored);
        }
        let dir = Scratch::new();
        let pack = dir.open();
        pack.put(&key(1), &entry(1, 100), false);
        BEFORE_SYNC.set(Some(store_meanwhile));
        let flushed = pack.flush();
        BEFORE_SYNC.set(None);
        assert!(flushed);
        assert_eq!(pack.get(&[0xEE; 32]).as_deref(), Some(&b"stored during the flush"[..]));
    }

    #[test]
    fn a_flush_that_fails_says_so() {
        let dir = Scratch::new();
        let pack = dir.open();
        pack.put(&key(1), &entry(1, 100), false);
        SYNC_FAILS.set(true);
        let failed = pack.flush();
        SYNC_FAILS.set(false);
        assert!(!failed);
        assert!(pack.flush(), "the control: it syncs when the disk does");
    }

    #[test]
    fn entries_stored_from_many_threads_all_read_back() {
        let dir = Scratch::new();
        let pack = dir.open();
        std::thread::scope(|scope| {
            for t in 0..8u8 {
                let pack = &pack;
                scope.spawn(move || {
                    for i in 0..25u8 {
                        let n = t * 25 + i;
                        assert_eq!(pack.put(&key(n), &entry(n, 100 + usize::from(n) * 13), false), Put::Stored);
                        assert_eq!(pack.get(&key(n)), Some(entry(n, 100 + usize::from(n) * 13)));
                    }
                });
            }
        });
        drop(pack);
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 200);
        for n in 0..200u8 {
            assert_eq!(pack.get(&key(n)), Some(entry(n, 100 + usize::from(n) * 13)), "entry {n}");
        }
    }

    #[test]
    fn compacting_keeps_what_is_asked_and_drops_dead_bytes() {
        let dir = Scratch::new();
        let pack = dir.open();
        for n in 1..=4 {
            pack.put(&key(n), &entry(n, 1000), false);
        }
        // A replaced entry leaves dead bytes behind.
        pack.put(&key(1), &entry(11, 1000), true);
        let before = pack.stats().data_bytes;
        // Refused while the pack is open elsewhere, and nothing is changed.
        assert!(compact(&dir.0, "test", &|_, _| true).is_err());
        assert_eq!(pack.get(&key(2)), Some(entry(2, 1000)));
        drop(pack);
        let done = compact(&dir.0, "test", &|k, _| *k != key(3)).unwrap();
        assert_eq!((done.kept, done.dropped, done.bytes_before), (3, 1, before));
        assert_eq!(done.bytes_after, HEADER + 3 * (RECORD as u64 + 1000));
        let pack = dir.open();
        assert_eq!(pack.stats().entries, 3);
        assert_eq!(pack.get(&key(1)), Some(entry(11, 1000)));
        assert_eq!(pack.get(&key(2)), Some(entry(2, 1000)));
        assert_eq!(pack.get(&key(3)), None);
        assert_eq!(pack.get(&key(4)), Some(entry(4, 1000)));
        assert!(!dir.0.join(format!("{INDEX}.old")).exists() && !dir.0.join(format!("{DATA}.new")).exists());
    }

    #[test]
    fn records_parse_only_when_whole() {
        let loc = Loc { offset: 4096, len: 77, time: 123, check: [1, 2, 3, 4, 5, 6, 7, 8] };
        let head = head_record(&key(9), &loc);
        assert_eq!(parse_head(&head, 4096), Some((key(9), loc)));
        let index = index_record(&key(9), &loc);
        assert_eq!(parse_index(&index), Some((key(9), loc)));
        for at in [0, 5, 20, 45, 50, 60] {
            let mut bad = head;
            bad[at] ^= 1;
            assert_eq!(parse_head(&bad, 4096), None, "head byte {at}");
            let mut bad = index;
            bad[at] ^= 1;
            assert_eq!(parse_index(&bad), None, "index byte {at}");
        }
        assert_eq!(parse_head(&[0u8; RECORD], 0), None, "zeros are no record");
        assert_eq!(parse_index(&[0u8; RECORD]), None);
    }
}
