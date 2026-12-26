//! Translated programs in a packed file that stays open (`crate::pack`), in front of the
//! shader cache's one file a translation (`LARP_PACK_SHADERS=1`; off, nothing here runs and
//! every translation is read through `crate::shader_cache` as before).
//!
//! `shader_cache.rs` is left as it is, to the byte: its own text is part of the key of
//! every translation, so a change to it would have every player translate everything
//! again. It finds an entry by a metadata call and reads it with an open, a read and a
//! close; this module sits before it at its three callers and serves an entry from the
//! pack without either.
//!
//! - The pack is in the shader cache's own folder (`pack.bin`, `pack.idx` beside the `xx`
//!   folders). An entry's key is the shader cache's own key for it (the 32 bytes whose
//!   hex is its file's name), so the two stores name a translation alike.
//! - That key needs the translator's identity, which is private to `shader_cache.rs`. It
//!   is not computed a second time here: the first translation of a run goes through the
//!   shader cache, watched (`larp_pipeline::watch`), and the identity is read from that
//!   look-up (the first 32 bytes of its input). Every look-up that goes through the
//!   shader cache afterwards is held against the key computed here; one that differs (the
//!   shader cache keys otherwise than this module believes) turns the pack off for the
//!   run, before anything is stored under a wrong key.
//! - A translation not in the pack is read (or made) through the shader cache as before,
//!   then stored in the pack in an encoding of this module's own, with its code last so
//!   that the code alone can be read again ([`code`], for `pipeline::code`). So a cache of
//!   files keeps working with no new pre-compile, and `off-record warm` packs what it reads.
//! - The shader cache's own file stays unless `LARP_PACK_MOVE=1`, and then it is removed
//!   by the pre-compile alone (`off-record warm`): a run of the game removes nothing, and its end
//!   waits at most two seconds for the pack's flush ([`end`]). In `off-record warm` a file is
//!   removed once the pack was flushed to the disk and the packed entry read back and
//!   decoded ([`Translations::settle`], on the pack's own thread), never before, and only
//!   by the process that writes the pack; and at its end every file of the folder whose
//!   translation is in the pack goes the same way ([`Translations::remove_packed_files`]:
//!   the files of game runs, of runs that crashed, of runs before the switch was on).
//!   (A translation made new is still written as a file first by the shader cache.)
//! - `LARP_PACK_MOVE` is ONE-WAY. Once the files are gone, every reader that does not read
//!   the pack translates everything anew (15 to 30 minutes): a build without this module,
//!   this build with `LARP_PACK_SHADERS` off again, and a run in which the pack turns
//!   itself off (a look-up keyed otherwise than expected). And in every run after a move,
//!   the run's FIRST translation is made anew: its file is gone and the identity that
//!   would find it in the pack is learned only from that look-up. It is written as a file
//!   again and removed again at the next settle: one translation and one file each run.
//! - An entry that fails the pack's check or does not decode is taken as absent: the
//!   translation comes through the shader cache again and replaces it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use larp_pipeline::CacheKey;
use larp_shader::emit::{DirectConstant, HostShader, StaticSampler, UserData};
use larp_shader::resource::RootIndexedView;
use larp_shader::{HwStage, RootType};

use crate::pack::{Pack, Put};

/// Whether translations are kept in a pack (`LARP_PACK_SHADERS`).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_PACK_SHADERS"))
}

/// Whether the shader cache's file of a translation is removed once its packed copy is
/// verified (`LARP_PACK_MOVE`). One-way: see the module's notes before turning it on.
fn moving() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_PACK_MOVE"))
}

/// The shader cache's folder.
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// The folder the shader cache keeps its translations in (`shader_cache::use_shader_cache`
/// is given the same): the pack is kept there too.
pub fn use_dir(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// Whether the run has a shader cache folder: without one every translation read again
/// would be a translation (`pipeline::settle` keeps the code then).
pub(crate) fn has_dir() -> bool {
    DIR.get().is_some()
}

/// Which of a container's translations: the shader cache has an entry for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `shader_cache::host_shader`.
    Plain,
    /// `shader_cache::host_shader_with_lists`.
    Lists,
    /// `shader_cache::host_shader_quad_masked`.
    Quad,
}

impl Kind {
    /// The shader cache's converter id for it.
    fn id(self) -> &'static str {
        match self {
            Kind::Plain => "shader.dxil",
            Kind::Lists => "shader-lists.dxil",
            Kind::Quad => "shader-quad-mask.dxil",
        }
    }
}

/// The bytes of the shader cache's input before the container: the translator's identity
/// (32), the host's wave mode (1), the diagnostics mark (1), the rules (32).
const KEYED: usize = 32 + 1 + 1 + 32;

/// What the shader cache keys a container's translation with, besides the translator's
/// identity and the container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parts {
    wave32: bool,
    diagnostics: bool,
    rules: [u8; 32],
}

impl Parts {
    /// As `shader_cache::translation` takes them for `container`.
    fn of(container: &[u8]) -> Parts {
        use larp_shader::emit;
        let asked = emit::postfx_asked();
        let strips = if asked.any() { emit::postfx_strips_for(container, asked) } else { asked };
        Parts {
            wave32: emit::host_uses_wave32(),
            diagnostics: emit::differs_by_diagnostics(container),
            rules: emit::postfx_key(emit::rules_for(container), strips),
        }
    }
}

/// The translator's identity and the converter's version, as the run's first look-up of
/// the shader cache had them.
struct Learned {
    build: [u8; 32],
    version: u32,
}

/// The packed translations of one shader cache folder.
pub(crate) struct Translations {
    pack: Pack,
    /// The shader cache's folder: a translation's own file is `<2 hex>/<62 hex>` of its key.
    dir: PathBuf,
    learned: OnceLock<Learned>,
    /// A look-up of the shader cache was not keyed as expected: nothing more is read from
    /// the pack or stored in it in this run.
    off: AtomicBool,
    /// With [`moving`]: the shader cache's files whose translations are in the pack and
    /// wait to be verified.
    moved: Mutex<Vec<(CacheKey, PathBuf)>>,
    moving: bool,
    /// Every this many files noted, [`Translations::ask`] is called.
    settle_at: usize,
    /// Asks for a [`Translations::settle`] on a thread that no translation waits for (the
    /// run's: `ask_worker`). Never the settle itself: it syncs the disk and reads and removes
    /// every noted file, and [`Translations::keep`] runs on a translating thread.
    ask: Box<dyn Fn() + Send + Sync>,
    /// From the pack, through the shader cache, stored, the code alone read, entries that
    /// did not decode, translations that did not encode back to themselves, files removed.
    counts: [AtomicU64; 7],
}

const FROM_PACK: usize = 0;
const THROUGH: usize = 1;
const STORED: usize = 2;
const CODE_ALONE: usize = 3;
const UNREADABLE: usize = 4;
const NOT_ENCODED: usize = 5;
const REMOVED: usize = 6;

/// Files noted for removal before they are settled without waiting for the end.
const SETTLE_AT: usize = 1024;

impl Translations {
    pub(crate) fn open(dir: PathBuf, moving: bool) -> std::io::Result<Translations> {
        Ok(Translations {
            pack: Pack::open(&dir, "shader translations")?,
            dir,
            learned: OnceLock::new(),
            off: AtomicBool::new(false),
            moved: Mutex::new(Vec::new()),
            moving,
            settle_at: SETTLE_AT,
            ask: Box::new(|| {}),
            counts: [const { AtomicU64::new(0) }; 7],
        })
    }

    fn count(&self, what: usize) {
        self.counts[what].fetch_add(1, Relaxed);
    }

    /// The shader cache's key of the `kind` translation of `container`.
    fn key(&self, learned: &Learned, kind: Kind, parts: &Parts, container: &[u8]) -> CacheKey {
        let (wave, diagnostics) = ([u8::from(parts.wave32)], [u8::from(parts.diagnostics)]);
        CacheKey::from_parts(
            kind.id(),
            learned.version,
            &[&learned.build[..], &wave[..], &diagnostics[..], &parts.rules[..], container],
        )
    }

    /// The shader cache's own file of the translation of `key`.
    fn file_of(&self, key: &CacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.dir.join(&hex[..2]).join(&hex[2..])
    }

    /// The `kind` translation of `container`: from the pack, else by `through` (the shader
    /// cache's function for it), whose result is then stored in the pack.
    pub(crate) fn host_shader(
        &self,
        container: &[u8],
        kind: Kind,
        parts: &Parts,
        through: impl FnOnce() -> Result<HostShader, String>,
    ) -> Result<HostShader, String> {
        if self.off.load(Relaxed) {
            return through();
        }
        let mut replace = false;
        if let Some(learned) = self.learned.get() {
            let key = self.key(learned, kind, parts, container);
            if let Some(entry) = self.pack.get(key.as_bytes()) {
                if let Some(shader) = decode(&entry) {
                    self.count(FROM_PACK);
                    return Ok(shader);
                }
                // Stored by a build that encodes otherwise: made again below, over it.
                self.count(UNREADABLE);
                replace = true;
            }
        }
        let (result, asked) = larp_pipeline::watch(through);
        let shader = result?;
        self.count(THROUGH);
        // (No look-up: the shader cache has no folder in this run. Nothing to store under.)
        let Some(asked) = asked else { return Ok(shader) };
        let learned = self.learned.get_or_init(|| Learned { build: asked.head, version: asked.version });
        let key = self.key(learned, kind, parts, container);
        if asked.id != kind.id() || asked.input_len != KEYED + container.len() || asked.key != key {
            if !self.off.swap(true, Relaxed) {
                tracing::warn!(
                    asked = asked.id,
                    expected = kind.id(),
                    "shader translations' pack: the shader cache keyed a look-up otherwise than expected (its key \
                     layout, a converter id or what it keys with changed); the pack is not used in this run"
                );
            }
            return Ok(shader);
        }
        self.keep(&key, &shader, replace);
        Ok(shader)
    }

    /// Stores `shader` under `key`, and with [`moving`] notes the shader cache's file of it
    /// for removal once the stored entry is verified.
    fn keep(&self, key: &CacheKey, shader: &HostShader, replace: bool) {
        let entry = encode(shader);
        // An entry that would not give the translation back is not stored (a field this
        // encoding does not carry as it is).
        if decode(&entry).as_ref() != Some(shader) {
            self.count(NOT_ENCODED);
            return;
        }
        match self.pack.put(key.as_bytes(), &entry, replace) {
            Put::Stored => self.count(STORED),
            Put::Already => {}
            Put::NotWriter | Put::Failed => return,
        }
        if !self.moving {
            return;
        }
        let waiting = {
            let mut moved = self.moved.lock().unwrap_or_else(|e| e.into_inner());
            moved.push((*key, self.file_of(key)));
            moved.len()
        };
        if waiting % self.settle_at.max(1) == 0 {
            (self.ask)();
        }
    }

    /// Has the pack written to the disk, then removes each noted file of the shader cache
    /// whose packed entry reads back and decodes; the others stay. The files removed.
    /// Disk syncs, whole reads and removals: for a thread nothing waits for.
    pub(crate) fn settle(&self) -> u64 {
        let waiting = std::mem::take(&mut *self.moved.lock().unwrap_or_else(|e| e.into_inner()));
        if !self.pack.flush() {
            // Not on disk for sure: every file stays, noted for the next time.
            self.moved.lock().unwrap_or_else(|e| e.into_inner()).extend(waiting);
            return 0;
        }
        let mut removed = 0;
        for (key, file) in waiting {
            let whole = self.pack.get(key.as_bytes()).is_some_and(|entry| decode(&entry).is_some());
            if whole && std::fs::remove_file(&file).is_ok() {
                removed += 1;
            }
        }
        self.counts[REMOVED].fetch_add(removed, Relaxed);
        removed
    }

    /// The code alone of the `kind` translation of `container`, from the pack: one read by
    /// position, no decode. `rest` is the translation without its code (as the caller keeps
    /// it) and `len` the code's length: they say where the code lies in the entry
    /// ([`code_at`]), so the entry's head is not read first. `None` when the pack has no
    /// entry (or the identity is not learned yet) or the entry is not that long. Not held
    /// against the pack's check, and other bytes if the entry is another translation's: the
    /// caller holds them against the BLAKE3 of the code it first had (`pipeline::code`).
    pub(crate) fn code(
        &self,
        container: &[u8],
        kind: Kind,
        parts: &Parts,
        rest: &HostShader,
        len: usize,
    ) -> Option<Vec<u8>> {
        if self.off.load(Relaxed) {
            return None;
        }
        let key = self.key(self.learned.get()?, kind, parts, container);
        let code = self.pack.get_part(key.as_bytes(), code_at(rest)?, u32::try_from(len).ok()?)?;
        self.count(CODE_ALONE);
        Some(code)
    }

    /// Removes every file of the shader cache's folder (`<2 hex>/<62 hex>`) whose
    /// translation is in the pack: after the pack was flushed, and each only once its
    /// packed entry read back and decoded. For the end of `off-record warm`: the files of
    /// translations packed by runs that do not remove (a game's), by a run that ended
    /// before its settle, or before `LARP_PACK_MOVE` was on are noted by nobody, since
    /// later runs have them from the pack and never ask the shader cache for them. Files
    /// the pack has no entry for stay (other translators', or never used since). Nothing
    /// in a process that does not write the pack, or when the pack turned itself off.
    pub(crate) fn remove_packed_files(&self) -> Walked {
        let mut walked = Walked::default();
        if self.off.load(Relaxed) || !self.pack.flush() {
            return walked;
        }
        for folder in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let folder_name = folder.file_name();
            let Some(first) = hex(&folder_name, 2) else { continue };
            for file in std::fs::read_dir(folder.path()).into_iter().flatten().flatten() {
                let file_name = file.file_name();
                let Some(key) = hex(&file_name, 62).and_then(|rest| key_of_name(first, rest)) else { continue };
                if !self.pack.contains(&key) {
                    walked.not_packed += 1;
                    continue;
                }
                let whole = self.pack.get(&key).is_some_and(|entry| decode(&entry).is_some());
                if whole && std::fs::remove_file(file.path()).is_ok() {
                    walked.removed += 1;
                } else {
                    walked.kept += 1;
                }
            }
        }
        self.counts[REMOVED].fetch_add(walked.removed, Relaxed);
        walked
    }

    fn say(&self, at: &str) {
        let n = |i: usize| self.counts[i].load(Relaxed);
        let stats = self.pack.stats();
        tracing::info!(
            at,
            writer = stats.writer,
            entries = stats.entries,
            pack_mb = stats.data_bytes >> 20,
            reads_of_the_pack = stats.read,
            from_pack = n(FROM_PACK),
            through_the_shader_cache = n(THROUGH),
            stored = n(STORED),
            code_alone = n(CODE_ALONE),
            failed_their_check = stats.bad,
            did_not_decode = n(UNREADABLE),
            not_stored = n(NOT_ENCODED),
            files_removed = n(REMOVED),
            off = self.off.load(Relaxed),
            "shader translations' pack (LARP_PACK_SHADERS): its entries and MB; since the start, reads of it by \
             position (whole entries and parts), translations read from it, translations that went through the \
             shader cache (a file opened, or a translation made), \
             stored in it, reads of the code alone, entries that failed their check or did not decode, translations \
             not stored (they did not encode back), the shader cache's files removed after their copy was verified \
             (LARP_PACK_MOVE), and whether it was turned off (a look-up keyed otherwise than expected)"
        );
    }
}

/// What [`Translations::remove_packed_files`] did with the folder's files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Walked {
    /// Removed: their translations read back from the pack.
    pub(crate) removed: u64,
    /// Left: the pack has no entry of their key.
    pub(crate) not_packed: u64,
    /// Left: the packed entry did not read back or decode, or the file could not be removed.
    pub(crate) kept: u64,
}

/// `name` if it is `digits` lower-case hex digits.
fn hex(name: &std::ffi::OsStr, digits: usize) -> Option<&str> {
    let name = name.to_str()?;
    (name.len() == digits && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then_some(name)
}

/// The key whose file the shader cache names `first`/`rest` (2 and 62 hex digits).
fn key_of_name(first: &str, rest: &str) -> Option<[u8; 32]> {
    let mut key = [0u8; 32];
    let digits = first.bytes().chain(rest.bytes()).map(|d| (d as char).to_digit(16));
    let mut digits = digits.collect::<Option<Vec<u32>>>()?.into_iter();
    for byte in &mut key {
        *byte = (digits.next()? << 4 | digits.next()?) as u8;
    }
    Some(key)
}

/// Whether this process removes the shader cache's files: with `LARP_PACK_MOVE`, and only
/// the pre-compile. A run of the game has other things to do at its end than read back and
/// remove thousands of files; what it packs is removed by the next `off-record warm`.
fn removes(move_switch: bool, warming: bool) -> bool {
    move_switch && warming
}

/// The run's packed translations: `None` without the switch, without the shader cache's
/// folder, or when the pack does not open (said).
fn global() -> Option<&'static Translations> {
    static ALL: OnceLock<Option<Translations>> = OnceLock::new();
    ALL.get_or_init(|| {
        if !on() {
            return None;
        }
        let dir = DIR.get()?;
        match Translations::open(dir.clone(), removes(moving(), crate::pipeline::warming())) {
            Ok(mut all) => {
                all.ask = Box::new(|| {
                    ask_worker(None);
                });
                Some(all)
            }
            Err(error) => {
                tracing::warn!(%error, folder = %dir.display(), "shader translations: no pack (LARP_PACK_SHADERS), they are read as files in this run");
                None
            }
        }
    })
    .as_ref()
}

/// The `kind` translation of `container`: from the pack when the switch is on and it is
/// there, else by `through`, the shader cache's function for it.
pub(crate) fn host_shader(
    container: &[u8],
    kind: Kind,
    through: impl FnOnce() -> Result<HostShader, String>,
) -> Result<HostShader, String> {
    match global() {
        Some(all) => all.host_shader(container, kind, &Parts::of(container), through),
        None => through(),
    }
}

/// The code alone of the `kind` translation of `container`, from the pack
/// ([`Translations::code`]); `None` without a pack.
pub(crate) fn code(container: &[u8], kind: Kind, rest: &HostShader, len: usize) -> Option<Vec<u8>> {
    let all = global()?;
    all.code(container, kind, &Parts::of(container), rest, len)
}

/// Has the pack's own thread (`larp-shader-pack`, started at the first ask) settle the
/// run's translations ([`Translations::settle`]), and tell `done` when it has. Whether the
/// ask went. No translating thread and no thread a frame waits for settles itself.
fn ask_worker(done: Option<Sender<()>>) -> bool {
    static WORKER: OnceLock<Option<Mutex<Sender<Option<Sender<()>>>>>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (asks, asked) = channel::<Option<Sender<()>>>();
        let spawned = std::thread::Builder::new().name("larp-shader-pack".into()).spawn(move || {
            for done in asked {
                if let Some(all) = global() {
                    all.settle();
                }
                if let Some(done) = done {
                    let _ = done.send(());
                }
            }
        });
        match spawned {
            Ok(_) => Some(Mutex::new(asks)),
            Err(error) => {
                tracing::warn!(%error, "shader translations' pack: no thread to flush it; it is flushed at the end only");
                None
            }
        }
    });
    worker.as_ref().is_some_and(|asks| asks.lock().unwrap_or_else(|e| e.into_inner()).send(done).is_ok())
}

/// Asks for the pack to be flushed and the verified files removed, without waiting: with
/// the blobs' periodic save.
pub(crate) fn settle_soon() {
    if global().is_some() {
        ask_worker(None);
    }
}

/// At the end of a run of the game: the pack flushed on its own thread, waited for two
/// seconds at most. A game notes no file for removal ([`removes`]), so this is two disk
/// syncs; if they take longer the run ends without them, and what was not on disk yet is
/// found by its check at the next start and made again.
pub(crate) fn end() {
    if global().is_none() {
        return;
    }
    let (done, settled) = channel();
    if ask_worker(Some(done)) {
        let _ = settled.recv_timeout(Duration::from_secs(2));
    }
}

/// At the end of `off-record warm`, however long it takes (the pre-compile's progress is done
/// and nothing waits but its own end): the pack flushed and this run's noted files
/// removed, then, with `LARP_PACK_MOVE`, every other file of the folder whose translation
/// is in the pack ([`Translations::remove_packed_files`]).
pub(crate) fn finish_warm() {
    let Some(all) = global() else { return };
    let (done, settled) = channel();
    if ask_worker(Some(done)) {
        let _ = settled.recv();
    } else {
        all.settle();
    }
    if all.moving {
        let began = std::time::Instant::now();
        let walked = all.remove_packed_files();
        tracing::info!(
            ?walked,
            secs = format_args!("{:.1}", began.elapsed().as_secs_f64()),
            "shader translations: the shader cache's files whose translations are in the pack removed (LARP_PACK_MOVE)"
        );
    }
}

/// The pack's counts' line.
pub(crate) fn say(at: &str) {
    if let Some(all) = global() {
        all.say(at);
    }
}

// The entry: [`MAGIC`], the length of everything but the code, the code's length, then
// those two parts. Little-endian words and length-prefixed lists.
const MAGIC: &[u8; 4] = b"LPS2";
/// Magic and the two lengths.
const HEAD: usize = 12;

const STAGES: [HwStage; 8] = [
    HwStage::Ls,
    HwStage::Hs,
    HwStage::Es,
    HwStage::Gs,
    HwStage::Vs,
    HwStage::Ps,
    HwStage::Ms,
    HwStage::Cs,
];

fn root_code(root: RootType) -> u32 {
    match root {
        RootType::Constants => 0,
        RootType::Descriptor => 1,
        RootType::Table => 2,
        RootType::ImmediateSampler => 3,
        RootType::ResourceHeap => 4,
        RootType::SamplerHeap => 5,
        RootType::Other(x) => x.wrapping_add(6),
    }
}

fn root_type(code: u32) -> RootType {
    match code {
        0 => RootType::Constants,
        1 => RootType::Descriptor,
        2 => RootType::Table,
        3 => RootType::ImmediateSampler,
        4 => RootType::ResourceHeap,
        5 => RootType::SamplerHeap,
        x => RootType::Other(x - 6),
    }
}

/// The lengths an entry's first [`HEAD`] bytes give: of the part before the code, and of
/// the code.
fn lengths(head: &[u8]) -> Option<(u32, u32)> {
    if head.len() < HEAD || &head[..4] != MAGIC {
        return None;
    }
    let word = |at: usize| Some(u32::from_le_bytes(head[at..at + 4].try_into().ok()?));
    Some((word(4)?, word(8)?))
}

/// Where the code begins in the entry of a translation whose other fields are `rest`'s
/// (its own code, if it has any, is not counted): behind the head and the encoded rest.
fn code_at(rest: &HostShader) -> Option<u32> {
    u32::try_from(encode(rest).len() - rest.dxil.len()).ok()
}

/// Every field of the translation is named here: one added to `HostShader` does not
/// compile until it is encoded (and decoded below; [`MAGIC`] changes with it).
fn encode(shader: &HostShader) -> Vec<u8> {
    let HostShader {
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        half_views,
        half_accesses,
        lds_meetings,
        constant_reads,
        slot_views,
        direct_constants,
        waves,
    } = shader;
    let mut meta = Vec::new();
    let word = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    word(&mut meta, STAGES.iter().position(|s| s == stage).unwrap_or(0) as u32);
    word(&mut meta, user_data.len() as u32);
    for u in user_data {
        for v in [u.index, u32::from(u.slot), root_code(u.root), u.dword] {
            word(&mut meta, v);
        }
    }
    word(&mut meta, samplers.len() as u32);
    for sampler in samplers {
        for &v in sampler {
            word(&mut meta, v);
        }
    }
    word(&mut meta, static_samplers.len() as u32);
    for s in static_samplers {
        let [u, v, w] = s.address;
        let words = [
            s.filter,
            u,
            v,
            w,
            s.mip_lod_bias.to_bits(),
            s.max_anisotropy,
            s.comparison,
            s.border,
            s.min_lod.to_bits(),
            s.max_lod.to_bits(),
        ];
        for v in words {
            word(&mut meta, v);
        }
    }
    for slots in [root_cbvs, root_srvs, root_uavs] {
        word(&mut meta, slots.len() as u32);
        meta.extend_from_slice(slots);
    }
    word(&mut meta, root_indexed_views.len() as u32);
    for view in root_indexed_views {
        let words = [
            u32::from(view.table_slot),
            u32::from(view.constant_slot),
            view.constant_dword,
            view.byte_offset,
            u32::from(view.shift),
        ];
        for v in words {
            word(&mut meta, v);
        }
    }
    word(&mut meta, half_views.len() as u32);
    for &(slot, dword) in half_views {
        word(&mut meta, u32::from(slot));
        word(&mut meta, dword);
    }
    word(&mut meta, *half_accesses);
    for &n in lds_meetings {
        word(&mut meta, n);
    }
    word(&mut meta, constant_reads.len() as u32);
    for &(slot, dword, end, computed) in constant_reads {
        for v in [u32::from(slot), dword, end, computed] {
            word(&mut meta, v);
        }
    }
    word(&mut meta, slot_views.len() as u32);
    for &(slot, entry) in slot_views {
        word(&mut meta, u32::from(slot));
        word(&mut meta, entry);
    }
    word(&mut meta, direct_constants.len() as u32);
    for d in direct_constants {
        for v in [u32::from(d.root_slot), u32::from(d.table_param), d.entry, d.end] {
            word(&mut meta, v);
        }
    }
    // (`LPS2`: the census of a console wave run as two host waves, as the shader cache's record 4 keeps it)
    for &n in waves {
        word(&mut meta, n);
    }
    let mut out = Vec::with_capacity(HEAD + meta.len() + dxil.len());
    out.extend_from_slice(MAGIC);
    word(&mut out, meta.len() as u32);
    word(&mut out, dxil.len() as u32);
    out.extend_from_slice(&meta);
    out.extend_from_slice(dxil);
    out
}

fn decode(entry: &[u8]) -> Option<HostShader> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn word(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn byte(&mut self) -> Option<u8> {
            u8::try_from(self.word()?).ok()
        }
        fn count(&mut self) -> Option<usize> {
            // (no entry holds a list longer than its own bytes)
            let n = self.word()? as usize;
            (n <= self.0.len()).then_some(n)
        }
        fn list(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
    }
    let (meta_len, code_len) = lengths(entry)?;
    let rest = entry.get(HEAD..)?;
    if rest.len() as u64 != u64::from(meta_len) + u64::from(code_len) {
        return None;
    }
    let (meta, code) = rest.split_at(meta_len as usize);
    let mut r = Reader(meta);
    let stage = *STAGES.get(r.word()? as usize)?;
    let n = r.count()?;
    let mut user_data = Vec::with_capacity(n);
    for _ in 0..n {
        user_data.push(UserData { index: r.word()?, slot: r.byte()?, root: root_type(r.word()?), dword: r.word()? });
    }
    let n = r.count()?;
    let mut samplers = Vec::with_capacity(n);
    for _ in 0..n {
        samplers.push([r.word()?, r.word()?, r.word()?, r.word()?]);
    }
    let n = r.count()?;
    let mut static_samplers = Vec::with_capacity(n);
    for _ in 0..n {
        static_samplers.push(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        });
    }
    let root_cbvs = r.list()?;
    let root_srvs = r.list()?;
    let root_uavs = r.list()?;
    let n = r.count()?;
    let mut root_indexed_views = Vec::with_capacity(n);
    for _ in 0..n {
        root_indexed_views.push(RootIndexedView {
            table_slot: r.byte()?,
            constant_slot: r.byte()?,
            constant_dword: r.word()?,
            byte_offset: r.word()?,
            shift: r.byte()?,
        });
    }
    let n = r.count()?;
    let mut half_views = Vec::with_capacity(n);
    for _ in 0..n {
        half_views.push((r.byte()?, r.word()?));
    }
    let half_accesses = r.word()?;
    let lds_meetings = [r.word()?, r.word()?];
    let n = r.count()?;
    let mut constant_reads = Vec::with_capacity(n);
    for _ in 0..n {
        constant_reads.push((r.byte()?, r.word()?, r.word()?, r.word()?));
    }
    let n = r.count()?;
    let mut slot_views = Vec::with_capacity(n);
    for _ in 0..n {
        slot_views.push((r.byte()?, r.word()?));
    }
    let n = r.count()?;
    let mut direct_constants = Vec::with_capacity(n);
    for _ in 0..n {
        direct_constants.push(DirectConstant {
            root_slot: r.byte()?,
            table_param: r.byte()?,
            entry: r.word()?,
            end: r.word()?,
        });
    }
    let waves = [r.word()?, r.word()?];
    r.0.is_empty().then(|| HostShader {
        stage,
        dxil: code.to_vec(),
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        half_views,
        half_accesses,
        lds_meetings,
        constant_reads,
        slot_views,
        direct_constants,
        waves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_pipeline::{Cache, Converter};

    /// A translation with something in every field, its code and its numbers made of `tag`.
    fn shader(tag: u8) -> HostShader {
        let t = u32::from(tag);
        HostShader {
            stage: HwStage::Ps,
            dxil: (0..5000u32).map(|i| tag ^ (i % 253) as u8).collect(),
            user_data: vec![
                UserData { index: t, slot: 3, root: RootType::Table, dword: 9 },
                UserData { index: 1, slot: 0, root: RootType::Other(t + 40), dword: 0 },
            ],
            samplers: vec![[t, 2, 3, 4], [5, 6, 7, t]],
            static_samplers: vec![StaticSampler {
                filter: 0x15,
                address: [1, 2, 3],
                mip_lod_bias: -0.5,
                max_anisotropy: 16,
                comparison: 4,
                border: 1,
                min_lod: 0.0,
                max_lod: 1000.0,
            }],
            root_cbvs: vec![1, tag],
            root_srvs: vec![7],
            root_uavs: vec![8, 9, 10],
            root_indexed_views: vec![RootIndexedView {
                table_slot: 2,
                constant_slot: 4,
                constant_dword: t,
                byte_offset: 64,
                shift: 5,
            }],
            half_views: vec![(1, 8), (2, t)],
            half_accesses: 12,
            lds_meetings: [3, t],
            constant_reads: vec![(1, 2, 3, t)],
            slot_views: vec![(6, t), (6, 1)],
            direct_constants: vec![DirectConstant { root_slot: 200, table_param: 1, entry: t, end: 4096 }],
            waves: [t + 9, 2],
        }
    }

    /// A container whose translation is `shader(tag)`.
    fn container(tag: u8) -> Vec<u8> {
        let mut c = b"a console container ".to_vec();
        c.push(tag);
        c
    }

    const PARTS: Parts = Parts { wave32: true, diagnostics: false, rules: [0x33; 32] };

    /// A stand-in for `shader_cache`: the same input layout and converter ids in a
    /// `larp_pipeline::Cache`, the entry's file read and decoded after each look-up. (Its
    /// files hold this module's encoding; the real ones hold the shader cache's.)
    struct ShaderCache {
        dir: PathBuf,
        cache: Cache,
        build: [u8; 32],
        /// Translations made (conversions), and files opened for an entry.
        made: AtomicU64,
        opened: AtomicU64,
        /// One more byte before the container: a key layout this module does not expect.
        other_layout: bool,
    }

    struct Translate<'a>(&'static str, &'a AtomicU64);

    impl Converter for Translate<'_> {
        fn id(&self) -> &'static str {
            self.0
        }
        fn version(&self) -> u32 {
            4
        }
        fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
            self.1.fetch_add(1, Relaxed);
            Ok(encode(&shader(*input.last().expect("a container"))))
        }
    }

    impl ShaderCache {
        fn new() -> Self {
            static MADE: AtomicU64 = AtomicU64::new(0);
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "larp-shader-pack-test-{}-{nonce}-{}",
                std::process::id(),
                MADE.fetch_add(1, Relaxed)
            ));
            Self {
                cache: Cache::open(&dir).unwrap(),
                dir,
                build: [0xB1; 32],
                made: AtomicU64::new(0),
                opened: AtomicU64::new(0),
                other_layout: false,
            }
        }

        fn translations(&self, moving: bool) -> Translations {
            Translations::open(self.dir.clone(), moving).unwrap()
        }

        fn host_shader(&self, kind: Kind, parts: &Parts, container: &[u8]) -> Result<HostShader, String> {
            let mut input = self.build.to_vec();
            input.extend_from_slice(&[u8::from(parts.wave32), u8::from(parts.diagnostics)]);
            input.extend_from_slice(&parts.rules);
            if self.other_layout {
                input.push(0);
            }
            input.extend_from_slice(container);
            let path =
                self.cache.get_or_convert(&Translate(kind.id(), &self.made), &input).map_err(|e| e.to_string())?;
            self.opened.fetch_add(1, Relaxed);
            decode(&std::fs::read(path).map_err(|e| e.to_string())?).ok_or_else(|| "unreadable".to_owned())
        }

        /// The translation through `all`, as `pipeline::translate` asks for it.
        fn ask(&self, all: &Translations, kind: Kind, parts: &Parts, tag: u8) -> HostShader {
            let c = container(tag);
            all.host_shader(&c, kind, parts, || self.host_shader(kind, parts, &c)).unwrap()
        }
    }

    impl Drop for ShaderCache {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn an_entry_reads_back_as_the_translation_it_was_made_of() {
        let s = shader(7);
        let entry = encode(&s);
        assert_eq!(decode(&entry), Some(s.clone()));
        assert_eq!(lengths(&entry), Some(((entry.len() - HEAD - 5000) as u32, 5000)));
        // The code is the entry's end.
        assert_eq!(entry[entry.len() - 5000..], s.dxil[..]);
        // Cut short, with a byte too many, or with another magic: no translation.
        assert_eq!(decode(&entry[..entry.len() - 1]), None);
        let mut longer = entry.clone();
        longer.push(0);
        assert_eq!(decode(&longer), None);
        let mut other = entry.clone();
        other[3] ^= 0x40;
        assert_eq!(decode(&other), None);
        // The control: another translation is another entry, field by field.
        let mut t = s.clone();
        t.lds_meetings[0] += 1;
        assert_ne!(encode(&t), entry);
        assert_eq!(decode(&encode(&t)), Some(t));
        let empty = HostShader { dxil: Vec::new(), ..shader(1) };
        assert_eq!(decode(&encode(&empty)), Some(empty));
    }

    #[test]
    fn a_translation_goes_through_the_shader_cache_once_and_then_comes_from_the_pack() {
        let cache = ShaderCache::new();
        let all = cache.translations(false);
        // The run's first: through the shader cache (translated there), and stored.
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert_eq!((cache.made.load(Relaxed), cache.opened.load(Relaxed)), (1, 1));
        // Again: from the pack, no look-up of the shader cache and no file opened.
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert_eq!(cache.opened.load(Relaxed), 1);
        // Another container, another kind, other rules: each its own entry, once through.
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
        assert_eq!(cache.ask(&all, Kind::Lists, &PARTS, 1), shader(1));
        let rules = Parts { rules: [0x44; 32], ..PARTS };
        assert_eq!(cache.ask(&all, Kind::Plain, &rules, 1), shader(1));
        assert_eq!(cache.opened.load(Relaxed), 4);
        for (kind, parts, tag) in [(Kind::Plain, &PARTS, 2), (Kind::Lists, &PARTS, 1), (Kind::Plain, &rules, 1)] {
            assert_eq!(cache.ask(&all, kind, parts, tag), shader(tag));
        }
        assert_eq!(cache.opened.load(Relaxed), 4);
        // The next run learns the identity at its first look-up (a file opened once), and
        // has the rest from the pack.
        drop(all);
        let all = cache.translations(false);
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
        assert_eq!(cache.ask(&all, Kind::Lists, &PARTS, 1), shader(1));
        assert_eq!((cache.made.load(Relaxed), cache.opened.load(Relaxed)), (4, 5));
        // A translator of another identity finds none of them.
        // (the same folder; it is removed twice at the end, the second time to no effect)
        let other = ShaderCache {
            dir: cache.dir.clone(),
            cache: cache.cache.clone(),
            build: [0xB2; 32],
            made: AtomicU64::new(0),
            opened: AtomicU64::new(0),
            other_layout: false,
        };
        drop(all);
        let all = other.translations(false);
        assert_eq!(other.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert_eq!(other.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
        assert_eq!(other.made.load(Relaxed), 2, "translated anew for the other translator");
        // And back from the pack, with no translation and no file opened.
        assert_eq!(other.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
        assert_eq!((other.made.load(Relaxed), other.opened.load(Relaxed)), (2, 2));
    }

    #[test]
    fn the_code_alone_is_read_once_the_translation_is_in_the_pack() {
        let cache = ShaderCache::new();
        let all = cache.translations(false);
        // The translation as `pipeline::code` keeps it: without its code, and the code's length.
        let rest = HostShader { dxil: Vec::new(), ..shader(1) };
        let len = shader(1).dxil.len();
        let code = |tag: u8, kind: Kind| all.code(&container(tag), kind, &PARTS, &rest, len);
        assert_eq!(code(1, Kind::Plain), None, "nothing learned or stored yet");
        cache.ask(&all, Kind::Plain, &PARTS, 1);
        let reads = all.pack.stats().read;
        assert_eq!(code(1, Kind::Plain), Some(shader(1).dxil));
        assert_eq!(all.pack.stats().read, reads + 1, "one read by position");
        assert_eq!(code(1, Kind::Quad), None, "no entry of that kind");
        assert_eq!(code(2, Kind::Plain), None);
        assert_eq!(all.code(&container(1), Kind::Plain, &PARTS, &rest, len + 1), None, "past the entry's end");
        assert_eq!(code_at(&rest), code_at(&shader(1)), "the code's own bytes do not move its place");
        assert_eq!(cache.opened.load(Relaxed), 1);
    }

    #[test]
    fn a_look_up_keyed_otherwise_turns_the_pack_off_and_stores_nothing() {
        let mut cache = ShaderCache::new();
        cache.other_layout = true;
        let all = cache.translations(false);
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert!(all.off.load(Relaxed));
        assert_eq!(all.pack.stats().stored, 0);
        // From then on every translation goes through the shader cache, as without a pack.
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert_eq!(cache.opened.load(Relaxed), 2);
        assert_eq!(all.code(&container(1), Kind::Plain, &PARTS, &shader(1), 5000), None);
    }

    #[test]
    fn a_translation_with_no_look_up_is_passed_on_and_not_stored() {
        let cache = ShaderCache::new();
        let all = cache.translations(false);
        // The shader cache without a folder translates and asks no cache.
        let got = all.host_shader(&container(1), Kind::Plain, &PARTS, || Ok(shader(1))).unwrap();
        assert_eq!(got, shader(1));
        assert!(!all.off.load(Relaxed));
        assert_eq!(all.pack.stats().stored, 0);
        // And a translation that fails is the caller's error.
        let failed = all.host_shader(&container(2), Kind::Plain, &PARTS, || Err("does not translate".to_owned()));
        assert_eq!(failed, Err("does not translate".to_owned()));
    }

    #[test]
    fn an_entry_that_does_not_decode_is_made_again_over_it() {
        let cache = ShaderCache::new();
        let all = cache.translations(false);
        cache.ask(&all, Kind::Plain, &PARTS, 1);
        // An entry of another encoding under the second translation's key.
        let key = all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(2));
        assert_eq!(all.pack.put(key.as_bytes(), b"LPS0 another build's entry", false), Put::Stored);
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
        assert_eq!(cache.opened.load(Relaxed), 2);
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
        assert_eq!(cache.opened.load(Relaxed), 2, "from the pack now");
    }

    /// Storing runs on translating threads: at the mark it asks for a settle and does none
    /// itself (no disk sync, no file read back or removed on that thread).
    #[test]
    fn the_storing_thread_asks_for_a_settle_and_settles_nothing_itself() {
        let cache = ShaderCache::new();
        let mut all = cache.translations(true);
        let asked = std::sync::Arc::new(AtomicU64::new(0));
        let count = asked.clone();
        all.settle_at = 2;
        all.ask = Box::new(move || {
            count.fetch_add(1, Relaxed);
        });
        for tag in 1..=5 {
            cache.ask(&all, Kind::Plain, &PARTS, tag);
        }
        assert_eq!(asked.load(Relaxed), 2, "asked at the second and the fourth file noted");
        for tag in 1..=5 {
            let key = all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(tag));
            assert!(all.file_of(&key).is_file(), "file {tag} removed on the storing thread");
        }
        assert_eq!(all.settle(), 5, "the worker's part");
    }

    /// A flush that fails removes nothing, and the files stay noted: the next settle that
    /// can flush removes them.
    #[test]
    fn a_settle_whose_flush_fails_removes_nothing_and_forgets_nothing() {
        let cache = ShaderCache::new();
        let all = cache.translations(true);
        cache.ask(&all, Kind::Plain, &PARTS, 1);
        cache.ask(&all, Kind::Plain, &PARTS, 2);
        let file = |tag: u8| all.file_of(&all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(tag)));
        crate::pack::SYNC_FAILS.set(true);
        let removed = all.settle();
        crate::pack::SYNC_FAILS.set(false);
        assert_eq!(removed, 0);
        assert!(file(1).is_file() && file(2).is_file());
        assert_eq!(all.settle(), 2);
        assert!(!file(1).exists() && !file(2).exists());
    }

    /// What a move costs every later run: the first translation asked finds neither its
    /// file (removed) nor the identity that would find it in the pack (not learned yet). It
    /// is translated anew, written as a file again, and that file removed at the next settle.
    #[test]
    fn after_a_move_the_first_translation_of_every_run_is_made_anew() {
        let cache = ShaderCache::new();
        let all = cache.translations(true);
        cache.ask(&all, Kind::Plain, &PARTS, 1);
        cache.ask(&all, Kind::Plain, &PARTS, 2);
        assert_eq!((all.settle(), cache.made.load(Relaxed)), (2, 2));
        drop(all);
        for run in 1..=2 {
            let all = cache.translations(true);
            assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
            assert_eq!(cache.made.load(Relaxed), 2 + run, "run {run}: the first is translated anew");
            assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 2), shader(2));
            assert_eq!(cache.made.load(Relaxed), 2 + run, "run {run}: the rest come from the pack");
            let key = all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(1));
            assert!(all.file_of(&key).is_file(), "written as a file again by the shader cache");
            assert_eq!(all.settle(), 1);
            assert!(!all.file_of(&key).exists());
        }
    }

    /// The key computed here against the real `shader_cache`, for each kind: its converter
    /// ids, its version, the length and order of what it puts before the container, and
    /// `Parts::of`. The container is no console container, so nothing translates (the
    /// look-up is made before the translation, and `watch` sees it): its rules are the
    /// "no rules" ones and its diagnostics mark is off. That `Parts::of` follows the real
    /// rules of a real program is held at run time instead: every look-up that goes through
    /// is compared, and a difference turns the pack off.
    #[test]
    #[ignore = "makes the host device (the shader cache's identity probes it): run through with-gpu.sh"]
    fn the_key_is_the_real_shader_caches_for_each_kind() {
        use crate::shader_cache;
        let cache = ShaderCache::new();
        let real = cache.dir.join("real");
        shader_cache::use_shader_cache(real);
        let all = cache.translations(false);
        let container = b"no console container: the shader cache looks its folder up, then fails to translate";
        let asks: [(Kind, fn(&[u8]) -> Result<HostShader, String>); 3] = [
            (Kind::Plain, shader_cache::host_shader),
            (Kind::Lists, shader_cache::host_shader_with_lists),
            (Kind::Quad, shader_cache::host_shader_quad_masked),
        ];
        for (kind, ask) in asks {
            let (translated, asked) = larp_pipeline::watch(|| ask(container));
            assert!(translated.is_err(), "{kind:?}: bytes that are no container translated");
            let asked = asked.expect("the shader cache looked its folder up");
            let learned = Learned { build: asked.head, version: asked.version };
            assert_eq!(asked.id, kind.id(), "{kind:?}");
            assert_eq!(asked.input_len, KEYED + container.len(), "{kind:?}");
            assert_eq!(all.key(&learned, kind, &Parts::of(container), container), asked.key, "{kind:?}");
            // The control: another kind's key is not this look-up's.
            let other = if kind == Kind::Plain { Kind::Lists } else { Kind::Plain };
            assert_ne!(all.key(&learned, other, &Parts::of(container), container), asked.key);
        }
    }

    /// Files nobody notes: packed by a run that does not remove (a game's, or before the
    /// switch was on), or noted by a run that ended before its settle. Later runs have
    /// those translations from the pack and never ask the shader cache, so only a walk of
    /// the folder finds the files.
    #[test]
    fn files_left_by_earlier_runs_are_removed_by_the_folders_walk() {
        let cache = ShaderCache::new();
        // A game's run: packs, removes nothing.
        let all = cache.translations(false);
        for tag in 1..=3 {
            cache.ask(&all, Kind::Plain, &PARTS, tag);
        }
        let files: Vec<PathBuf> = (1..=4)
            .map(|tag| all.file_of(&all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(tag))))
            .collect();
        drop(all);
        // A pre-compile that crashed after noting the fourth, before its settle.
        let all = cache.translations(true);
        cache.ask(&all, Kind::Plain, &PARTS, 4);
        drop(all);
        // A file of another translator (no entry in the pack) and one that is no entry's.
        let foreign = cache.dir.join("ab").join("c".repeat(62));
        std::fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        std::fs::write(&foreign, b"another build's translation").unwrap();
        let tmp = files[0].with_file_name(".tmp-1-2");
        std::fs::write(&tmp, b"half").unwrap();
        // The next pre-compile asks for none of them through the shader cache...
        let all = cache.translations(true);
        cache.ask(&all, Kind::Plain, &PARTS, 1);
        for tag in 2..=4 {
            cache.ask(&all, Kind::Plain, &PARTS, tag);
        }
        assert_eq!(all.settle(), 1, "only the run's first went through the shader cache and was noted");
        assert!(files[1].is_file() && files[2].is_file() && files[3].is_file(), "the others are noted by nobody");
        // ...and its walk finds them.
        assert_eq!(all.remove_packed_files(), Walked { removed: 3, not_packed: 1, kept: 0 });
        assert!(files.iter().all(|file| !file.exists()));
        assert!(foreign.is_file() && tmp.is_file());
        for tag in 2..=4 {
            assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, tag), shader(tag));
        }
        assert_eq!(all.remove_packed_files(), Walked { not_packed: 1, ..Walked::default() });
    }

    /// The walk removes nothing in a process that does not write the pack, nor when the
    /// pack's flush fails.
    #[test]
    fn the_folders_walk_removes_nothing_it_cannot_vouch_for() {
        let cache = ShaderCache::new();
        let game = cache.translations(false);
        cache.ask(&game, Kind::Plain, &PARTS, 1);
        let file = game.file_of(&game.key(game.learned.get().unwrap(), Kind::Plain, &PARTS, &container(1)));
        // The pre-compile beside the game: the pack is the game's to write.
        let warm = cache.translations(true);
        assert!(!warm.pack.writer());
        assert_eq!(warm.remove_packed_files(), Walked::default());
        assert!(file.is_file());
        drop(warm);
        crate::pack::SYNC_FAILS.set(true);
        let walked = game.remove_packed_files();
        crate::pack::SYNC_FAILS.set(false);
        assert_eq!(walked, Walked::default());
        assert!(file.is_file());
        // The control: the writer, with a disk that syncs.
        assert_eq!(game.remove_packed_files().removed, 1);
        assert!(!file.exists());
    }

    #[test]
    fn only_the_pre_compile_removes_files() {
        assert!(removes(true, true));
        assert!(!removes(true, false), "a game's run packs and leaves the files to the next off-record warm");
        assert!(!removes(false, true));
        let key = key_of_name("0f", &"a1".repeat(31)).unwrap();
        assert_eq!((key[0], key[1], key[31]), (0x0f, 0xa1, 0xa1));
        assert_eq!(key_of_name("0g", &"a1".repeat(31)), None);
    }

    #[test]
    fn the_shader_caches_file_is_removed_only_after_the_packed_copy_reads_back() {
        let cache = ShaderCache::new();
        let all = cache.translations(true);
        cache.ask(&all, Kind::Plain, &PARTS, 1);
        cache.ask(&all, Kind::Plain, &PARTS, 2);
        let file = |tag: u8| all.file_of(&all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(tag)));
        assert!(file(1).is_file() && file(2).is_file(), "not before the pack is flushed and read back");
        assert_eq!(all.settle(), 2);
        assert!(!file(1).exists() && !file(2).exists());
        // Still served, with no file.
        assert_eq!(cache.ask(&all, Kind::Plain, &PARTS, 1), shader(1));
        assert_eq!(cache.opened.load(Relaxed), 2);
        // The control: without the switch the files stay.
        drop(all);
        let all = cache.translations(false);
        cache.ask(&all, Kind::Plain, &PARTS, 3);
        cache.ask(&all, Kind::Plain, &PARTS, 4);
        assert_eq!(all.settle(), 0);
        let key = all.key(all.learned.get().unwrap(), Kind::Plain, &PARTS, &container(4));
        assert!(all.file_of(&key).is_file());
    }
}
