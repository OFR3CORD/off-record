//! The pipelines' blobs in a packed file that stays open (`crate::pack`), in place of one
//! file each (`LARP_PACK_BLOBS=1`; off, nothing here runs and every blob is a file as
//! before).
//!
//! The pack is in the blobs' own folder (`blobs-windows-v1-...`, beside the `xx` folders
//! of the files): `pack.bin` and `pack.idx`. A blob's key is its name (32 hex digits, 16
//! bytes; the key's other 16 are zero); the entry is the host's blob alone, without the
//! files' header (the pack has its own check of the bytes).
//!
//! - A pipeline's blob is looked for in the writer's queue, then in the pack, then as a
//!   file: a cache of files keeps working as it is, with no new pre-compile.
//! - A blob made new is stored in the pack, and as a file only when the pack cannot take
//!   it (another process writes the pack, or a write failed): `super::write` as before.
//! - A blob found as a file is copied into the pack by the writer at its first use, and
//!   its file is left where it is. Files are removed by the pre-compile alone: with
//!   `LARP_PACK_MOVE=1`, `off-record warm` packs every file of the folder at its end
//!   ([`pack_loose`]) and removes each once the pack was flushed to the disk and the copy
//!   read back whole ([`Moved::settle`]). A run of the game removes nothing (its end only
//!   flushes the pack), a file is never removed before its copy is verified, and never by
//!   a process that does not write the pack: only the writer can have the pack written out.
//!   `LARP_PACK_MOVE` is one-way: a build without the pack, or this one with
//!   `LARP_PACK_BLOBS` off again, finds no files and compiles every pipeline anew.
//! - An entry of the pack whose bytes fail their check is absent (`Pack::get`): the
//!   pipeline is compiled and its blob stored again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::pack::{Key, Pack, Put};

/// Whether blobs are kept in a pack (`LARP_PACK_BLOBS`).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_PACK_BLOBS"))
}

/// Whether a file is removed once its packed copy is verified, and `off-record warm` packs the
/// whole folder (`LARP_PACK_MOVE`).
pub(super) fn moving() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_PACK_MOVE"))
}

/// Blobs read from the pack, and files opened for a blob (found or not), since the start.
pub(super) static FROM_PACK: AtomicU64 = AtomicU64::new(0);
pub(super) static FILES_OPENED: AtomicU64 = AtomicU64::new(0);
/// Files copied into the pack at first use, copies not queued because the writer was far
/// behind, and files removed after their copy was verified.
pub(super) static COPIED: AtomicU64 = AtomicU64::new(0);
pub(super) static NOT_COPIED: AtomicU64 = AtomicU64::new(0);
pub(super) static REMOVED: AtomicU64 = AtomicU64::new(0);

/// The writer's queue past which a file found is not copied into the pack now (each
/// queued copy holds its blob in memory): it is copied at a later first use, or by
/// `off-record warm`.
pub(super) const COPY_QUEUE_MOST: u64 = 2048;

/// The pack's key of the blob named `name` (`super::name`: 32 hex digits); `None` for any
/// other name, which is kept as a file.
pub(super) fn key_of(name: &str) -> Option<Key> {
    let digits = name.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let mut key = [0u8; 32];
    for (byte, pair) in key.iter_mut().zip(digits.chunks_exact(2)) {
        let digit = |d: u8| (d as char).to_digit(16);
        *byte = (digit(pair[0])? << 4 | digit(pair[1])?) as u8;
    }
    Some(key)
}

/// The pack of the blobs' folder `entries`, opened; `None` (said) when it cannot be: the
/// blobs are then files, as before.
pub(super) fn open(entries: &Path) -> Option<Arc<Pack>> {
    match Pack::open(entries, "pipeline blobs") {
        Ok(pack) => Some(Arc::new(pack)),
        Err(error) => {
            tracing::warn!(%error, folder = %entries.display(), "pipeline blobs: no pack (LARP_PACK_BLOBS), they are kept as files in this run");
            None
        }
    }
}

/// Stores the blob named `name` in `pack` (the writer's thread); whether it is there
/// now. False (no pack, a name that is no key, another process writes the pack, a write
/// failed): the caller writes it as a file.
pub(super) fn store(pack: Option<&Pack>, name: &str, blob: &[u8], replace: bool) -> bool {
    let (Some(pack), Some(key)) = (pack, key_of(name)) else { return false };
    let began = Instant::now();
    let put = pack.put(&key, blob, replace);
    super::COUNTS.write.add(began.elapsed());
    match put {
        Put::Stored => {
            super::COUNTS.written.fetch_add(1, Relaxed);
            super::COUNTS.written_bytes.fetch_add(blob.len() as u64, Relaxed);
            true
        }
        Put::Already => true,
        Put::NotWriter | Put::Failed => false,
    }
}

/// Files whose blobs were copied into the pack and that wait to be removed: none is
/// removed before the pack is on disk and its copy reads back whole.
#[derive(Default)]
pub(super) struct Moved(Vec<(Key, PathBuf)>);

impl Moved {
    pub(super) fn note(&mut self, key: Key, file: PathBuf) {
        self.0.push((key, file));
    }

    pub(super) fn waiting(&self) -> usize {
        self.0.len()
    }

    /// Has the pack written to the disk, then removes each noted file whose packed copy
    /// reads back whole; the others stay (and are read as files, as before). The files
    /// removed. In a process that does not write the pack nothing is removed and nothing
    /// stays noted: it cannot know that the writer's entries are on disk.
    pub(super) fn settle(&mut self, pack: &Pack) -> u64 {
        if !pack.writer() {
            self.0.clear();
            return 0;
        }
        if !pack.flush() {
            return 0;
        }
        let waiting = std::mem::take(&mut self.0);
        let mut removed = 0;
        for (key, file) in waiting {
            if pack.get(&key).is_some() && std::fs::remove_file(&file).is_ok() {
                removed += 1;
            }
        }
        REMOVED.fetch_add(removed, Relaxed);
        removed
    }
}

/// What [`pack_loose`] did with the folder's files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Loose {
    /// Copied into the pack now, and there already.
    pub(super) packed: u64,
    pub(super) already: u64,
    /// Files that are no whole entry (left where they are).
    pub(super) damaged: u64,
    /// Files removed after their copy was verified (with `remove`).
    pub(super) removed: u64,
    /// The pack took no more (another process writes it, or a write failed): the rest stay files.
    pub(super) stopped: bool,
}

fn hex(name: &std::ffi::OsStr, digits: usize) -> Option<&str> {
    let name = name.to_str()?;
    (name.len() == digits && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then_some(name)
}

/// Copies every blob kept as a file in `dir` (`xx/<30 hex digits>`) into `pack`, and with
/// `remove` removes each file once its copy is verified ([`Moved::settle`], in batches).
/// `blob_of` gives a file's blob if the file is a whole entry (`super::entry_blob`).
/// For the end of `off-record warm`: it opens every file of the folder once.
pub(super) fn pack_loose(dir: &Path, pack: &Pack, remove: bool, blob_of: impl Fn(&[u8]) -> Option<&[u8]>) -> Loose {
    let mut done = Loose::default();
    let mut moved = Moved::default();
    let folders = std::fs::read_dir(dir).into_iter().flatten().flatten();
    'folders: for folder in folders {
        let folder_name = folder.file_name();
        let Some(first) = hex(&folder_name, 2) else { continue };
        for file in std::fs::read_dir(folder.path()).into_iter().flatten().flatten() {
            let file_name = file.file_name();
            let Some(rest) = hex(&file_name, 30) else { continue };
            let Some(key) = key_of(&format!("{first}{rest}")) else { continue };
            let path = file.path();
            if pack.contains(&key) {
                done.already += 1;
            } else {
                let Ok(bytes) = std::fs::read(&path) else { continue };
                let Some(blob) = blob_of(&bytes) else {
                    done.damaged += 1;
                    continue;
                };
                match pack.put(&key, blob, false) {
                    Put::Stored | Put::Already => done.packed += 1,
                    Put::NotWriter | Put::Failed => {
                        done.stopped = true;
                        break 'folders;
                    }
                }
            }
            // (only the pack's writer removes: `Moved::settle`)
            if remove && pack.writer() {
                moved.note(key, path);
                if moved.waiting() >= 512 {
                    done.removed += moved.settle(pack);
                }
            }
        }
    }
    done.removed += moved.settle(pack);
    done
}

/// The pack's line, said with the blobs' counts.
pub(super) fn say(at: &str, pack: &Pack) {
    let stats = pack.stats();
    tracing::info!(
        at,
        writer = stats.writer,
        entries = stats.entries,
        pack_mb = stats.data_bytes >> 20,
        read_from_pack = FROM_PACK.load(Relaxed),
        files_opened = FILES_OPENED.load(Relaxed),
        failed_their_check = stats.bad,
        stored = stats.stored,
        stored_mb = stats.stored_bytes >> 20,
        copied_from_files = COPIED.load(Relaxed),
        copies_put_off = NOT_COPIED.load(Relaxed),
        files_removed = REMOVED.load(Relaxed),
        "pipeline blobs' pack (LARP_PACK_BLOBS): its entries and MB; since the start, blobs read from it, files \
         opened for a blob (found or not), entries that failed their check, blobs stored, files copied into it \
         at first use, copies put off (the writer far behind), files removed after their copy was verified \
         (LARP_PACK_MOVE)"
    );
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    const ID: WindowsIdentity = WindowsIdentity { adapter: [0x5C; 32], driver: 77, pix: false };

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static MADE: AtomicU64 = AtomicU64::new(0);
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "larp-blobpack-test-{}-{nonce}-{}",
                std::process::id(),
                MADE.fetch_add(1, Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A store of files with a pack, as a run with `LARP_PACK_BLOBS=1` has it; nothing
        /// is copied behind the test's back (`copies` off).
        fn store(&self) -> Store {
            let mut blobs = Store::new(&self.0, Scope::NativeWindows(Some(ID)), 0);
            blobs.pack = open(blobs.entries.as_deref().unwrap());
            assert!(blobs.pack.is_some());
            blobs
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn name(n: u8) -> String {
        format!("{n:02x}0123456789abcdef0123456789abcd")
    }

    fn blob(n: u8) -> Vec<u8> {
        (0..3000u32).map(|i| n ^ (i * 13 % 251) as u8).collect()
    }

    fn found(blobs: &Store, name: &str) -> Option<Vec<u8>> {
        match read(blobs, name) {
            Found::Blob(data) => Some(data.payload().to_vec()),
            Found::Absent => None,
            Found::Damaged => panic!("{name}: damaged"),
        }
    }

    #[test]
    fn names_are_keys_only_when_32_hex_digits() {
        let key = key_of("00ff10abcdef0123456789abcdef0123").unwrap();
        assert_eq!(key[..3], [0x00, 0xff, 0x10]);
        assert_eq!(key[16..], [0u8; 16]);
        assert_ne!(key_of(&name(1)), key_of(&name(2)));
        assert_eq!(key_of("00ff10abcdef0123456789abcdef012"), None);
        assert_eq!(key_of("00ff10abcdef0123456789abcdef012g"), None);
        assert_eq!(key_of(""), None);
    }

    #[test]
    fn a_cache_of_files_keeps_working_beside_the_pack() {
        let dir = Scratch::new();
        let blobs = dir.store();
        let entries = blobs.entries.clone().unwrap();
        // An entry of an earlier build: a file.
        write(&entries, &name(1), &blob(1), false);
        assert!(path_of(&entries, &name(1)).is_file());
        assert_eq!(found(&blobs, &name(1)), Some(blob(1)));
        assert!(blobs.on_disk(&name(1)));
        // A blob made now goes into the pack, and no file is written for it.
        assert!(packed::store(blobs.pack.as_deref(), &name(2), &blob(2), false));
        assert!(!path_of(&entries, &name(2)).exists());
        assert_eq!(found(&blobs, &name(2)), Some(blob(2)));
        assert!(blobs.on_disk(&name(2)));
        // The control: one that is nowhere is absent.
        assert_eq!(found(&blobs, &name(3)), None);
        assert!(!blobs.on_disk(&name(3)));
        // The next run finds both.
        drop(blobs);
        let blobs = dir.store();
        assert_eq!(found(&blobs, &name(1)), Some(blob(1)));
        assert_eq!(found(&blobs, &name(2)), Some(blob(2)));
    }

    #[test]
    fn the_packed_blob_wins_over_a_file_of_its_name() {
        let dir = Scratch::new();
        let blobs = dir.store();
        let entries = blobs.entries.clone().unwrap();
        // A blob the host refused, as a file; made again, the new one is in the pack.
        write(&entries, &name(1), &blob(1), false);
        assert!(packed::store(blobs.pack.as_deref(), &name(1), &blob(9), true));
        assert_eq!(found(&blobs, &name(1)), Some(blob(9)));
    }

    #[test]
    fn a_file_is_removed_only_after_its_packed_copy_reads_back() {
        let dir = Scratch::new();
        let blobs = dir.store();
        let (entries, pack) = (blobs.entries.clone().unwrap(), blobs.pack.clone().unwrap());
        for n in 1..=2 {
            write(&entries, &name(n), &blob(n), false);
        }
        let mut moved = Moved::default();
        // The first is copied; the second is noted without a copy in the pack (a put that
        // never happened).
        assert_eq!(pack.put(&key_of(&name(1)).unwrap(), &blob(1), false), Put::Stored);
        moved.note(key_of(&name(1)).unwrap(), path_of(&entries, &name(1)));
        moved.note(key_of(&name(2)).unwrap(), path_of(&entries, &name(2)));
        assert!(path_of(&entries, &name(1)).is_file(), "not removed before the copy is verified");
        assert_eq!(moved.settle(&pack), 1);
        assert!(!path_of(&entries, &name(1)).exists());
        assert!(path_of(&entries, &name(2)).is_file(), "no copy in the pack: the file stays");
        assert_eq!(moved.waiting(), 0);
        assert_eq!(found(&blobs, &name(1)), Some(blob(1)));
        assert_eq!(found(&blobs, &name(2)), Some(blob(2)));
    }

    /// A flush that fails removes nothing, and the files stay noted for the next settle.
    #[test]
    fn a_settle_whose_flush_fails_removes_nothing_and_forgets_nothing() {
        let dir = Scratch::new();
        let blobs = dir.store();
        let (entries, pack) = (blobs.entries.clone().unwrap(), blobs.pack.clone().unwrap());
        write(&entries, &name(1), &blob(1), false);
        assert_eq!(pack.put(&key_of(&name(1)).unwrap(), &blob(1), false), Put::Stored);
        let mut moved = Moved::default();
        moved.note(key_of(&name(1)).unwrap(), path_of(&entries, &name(1)));
        crate::pack::SYNC_FAILS.set(true);
        let removed = moved.settle(&pack);
        crate::pack::SYNC_FAILS.set(false);
        assert_eq!((removed, moved.waiting()), (0, 1));
        assert!(path_of(&entries, &name(1)).is_file());
        assert_eq!(moved.settle(&pack), 1, "the control: removed once the pack is on disk");
        assert!(!path_of(&entries, &name(1)).exists());
    }

    #[test]
    fn a_whole_folder_of_files_is_packed_and_then_removed() {
        let dir = Scratch::new();
        let blobs = dir.store();
        let (entries, pack) = (blobs.entries.clone().unwrap(), blobs.pack.clone().unwrap());
        for n in 1..=5 {
            write(&entries, &name(n), &blob(n), false);
        }
        // A file cut short, a temporary file and the manifest are not entries.
        let cut = path_of(&entries, &name(6));
        std::fs::create_dir_all(cut.parent().unwrap()).unwrap();
        std::fs::write(&cut, &header(&blob(6))[..20]).unwrap();
        let tmp = path_of(&entries, &name(1)).with_extension("123.tmp");
        std::fs::write(&tmp, b"half").unwrap();
        std::fs::write(entries.join("warm-manifest-v1.bin"), b"VICMAN01").unwrap();
        // Without `remove` the files stay.
        let done = pack_loose(&entries, &pack, false, entry_blob);
        assert_eq!(done, Loose { packed: 5, already: 0, damaged: 1, removed: 0, stopped: false });
        assert!(path_of(&entries, &name(3)).is_file());
        // With it they go, each after its copy was read back; the others are left.
        let done = pack_loose(&entries, &pack, true, entry_blob);
        assert_eq!(done, Loose { packed: 0, already: 5, damaged: 1, removed: 5, stopped: false });
        for n in 1..=5 {
            assert!(!path_of(&entries, &name(n)).exists());
            assert_eq!(found(&blobs, &name(n)), Some(blob(n)), "blob {n}");
        }
        assert!(cut.is_file() && tmp.is_file() && entries.join("warm-manifest-v1.bin").is_file());
        // Nothing left to do.
        assert_eq!(pack_loose(&entries, &pack, true, entry_blob), Loose { damaged: 1, ..Loose::default() });
    }

    #[test]
    fn a_process_that_cannot_write_the_pack_keeps_its_blobs_as_files() {
        let dir = Scratch::new();
        let game = dir.store();
        // The pre-compile beside it: the same folder, opened second.
        let warm = dir.store();
        let entries = warm.entries.clone().unwrap();
        assert!(game.pack.as_ref().unwrap().writer() && !warm.pack.as_ref().unwrap().writer());
        assert!(!packed::store(warm.pack.as_deref(), &name(1), &blob(1), false));
        // (what the writer's thread does then)
        write(&entries, &name(1), &blob(1), false);
        assert_eq!(found(&warm, &name(1)), Some(blob(1)));
        assert_eq!(found(&game, &name(1)), Some(blob(1)));
        // Its folder walk stops at the first blob the pack does not take, and removes nothing.
        let done = pack_loose(&entries, warm.pack.as_ref().unwrap(), true, entry_blob);
        assert!(done.stopped && done.removed == 0);
        assert!(path_of(&entries, &name(1)).is_file());
    }

    /// The game copied a file's blob into the pack and has not flushed yet; the pre-compile
    /// beside it (`LARP_PACK_MOVE`) finds the blob in the pack. It must not remove the file:
    /// the copy may be in the system's file cache alone.
    #[test]
    fn a_process_that_does_not_write_the_pack_removes_no_file() {
        let dir = Scratch::new();
        let game = dir.store();
        let entries = game.entries.clone().unwrap();
        for n in 1..=3 {
            write(&entries, &name(n), &blob(n), false);
            // (what `Job::Copy` does at the blob's first use; no flush yet)
            assert_eq!(game.pack.as_ref().unwrap().put(&key_of(&name(n)).unwrap(), &blob(n), false), Put::Stored);
        }
        let warm = dir.store();
        let reader = warm.pack.clone().unwrap();
        assert!(!reader.writer() && reader.contains(&key_of(&name(1)).unwrap()));
        let done = pack_loose(&entries, &reader, true, entry_blob);
        assert_eq!(done, Loose { already: 3, ..Loose::default() });
        // And by hand, as the writer's thread would note them.
        let mut moved = Moved::default();
        moved.note(key_of(&name(1)).unwrap(), path_of(&entries, &name(1)));
        assert_eq!(moved.settle(&reader), 0);
        for n in 1..=3 {
            assert!(path_of(&entries, &name(n)).is_file(), "file {n}");
        }
        // The control: the writer, which can flush, does remove them.
        assert_eq!(pack_loose(&entries, game.pack.as_ref().unwrap(), true, entry_blob).removed, 3);
        assert!(!path_of(&entries, &name(1)).exists());
    }

    #[test]
    fn a_damaged_packed_blob_is_absent_and_made_again() {
        let dir = Scratch::new();
        let blobs = dir.store();
        let entries = blobs.entries.clone().unwrap();
        assert!(packed::store(blobs.pack.as_deref(), &name(1), &blob(1), false));
        assert!(packed::store(blobs.pack.as_deref(), &name(2), &blob(2), false));
        drop(blobs);
        // A byte of the first blob in the data file (32 bytes of header, 64 of the record's head).
        let data = entries.join(crate::pack::DATA);
        let mut bytes = std::fs::read(&data).unwrap();
        bytes[32 + 64 + 1000] ^= 0x10;
        std::fs::write(&data, bytes).unwrap();
        let blobs = dir.store();
        assert_eq!(found(&blobs, &name(1)), None, "taken as absent: the pipeline is compiled again");
        assert_eq!(found(&blobs, &name(2)), Some(blob(2)));
        // Its new blob is stored and found, now and by the next run.
        assert!(packed::store(blobs.pack.as_deref(), &name(1), &blob(1), false));
        assert_eq!(found(&blobs, &name(1)), Some(blob(1)));
        drop(blobs);
        assert_eq!(found(&dir.store(), &name(1)), Some(blob(1)));
    }
}
