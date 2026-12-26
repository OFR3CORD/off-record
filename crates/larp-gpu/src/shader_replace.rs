//! Our own compiled shaders in place of the translator's output, chosen by
//! the title program's hash (the binding contract: `shaders/replace/README.md`).
//!
//! The folder ([`folder`]) is `LARP_SHADER_REPLACE=<folder>` when that is
//! set, else the first that exists of `shader-replace` in the executable's
//! folder (a distribution's layout), then the build tree's
//! `target\shader-replace`, where the build compiles the replacements
//! ([`candidates`] lists them). The folder taken is logged, with any other set
//! that exists beside it, so a package's older shaders shadowing a local build
//! are visible instead of inferred (#2918).
//! `off-record run` and `translate` stop at their start, with the folders
//! they looked for, when none is found or it cannot be read ([`open`]):
//! the programs the layer runs are those with their replacements.
//!
//! The folder holds `<hash>.<stage>.dxil`: the 16 hex digits the layer
//! prints for a program, and `vertex`, `pixel`, `compute` or `mesh`. Only
//! the code is replaced: the translation still runs (or comes from the
//! shader cache, which therefore never holds a replacement) and its
//! [`HostShader`] is kept, its `dxil` swapped for the file's bytes. So a
//! replacement binds a subset of what the translation binds; that is
//! checked against the container's `PSV0` at the program's first use.
//!
//! The folder is read once per process, at [`open`]; every file is checked
//! then and a file that is not a usable container is refused with one
//! line. A refused file, or a replacement whose bindings the host does not
//! declare, leaves the translation in place.
//!
//! Beside a container, `<hash>.<stage>.views` declares the structure views
//! the replacement traces with ray queries ([`View`]): what the translation
//! of a program in `sites::TABLE` declares when its walk is substituted, for
//! a program whose walk is not. [`apply`] adds them to the translation's
//! interface. A view declared with `positions` also has its top level's
//! instance array and the pool of the triangles' positions (`crate::rt`) and
//! the counters (`u252`) bound, for the replacement's position reads. A
//! `heap` line says the replacement also traces structures it picks from the
//! view heap by index, which the layer shows in their slots (`crate::rt`
//! "heap slots").
//!
//! A program that does not translate has no interface to take. Its
//! replacement comes with `<hash>.<stage>.interface` ([`Interface`]): the
//! interface is made from the console's layout and that file
//! ([`without_translation`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use larp_shader::emit::sites::{RTAS_VIEWS, SLOT_RT_COUNTS, SLOT_RTAS, USER_RTAS, is_rtas_slot};
use larp_shader::emit::{
    HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, StaticSampler, USER_DATA_SPACE,
    USER_GROUP_BASE, UserData,
};
use larp_shader::{Container, DxilProgram, FourCC, HwStage, NativeProgram, ResourceType, RootType, ShaderKind};

/// The stages a replacement can be for, as the layer names them.
const STAGES: [(&str, ShaderKind); 4] = [
    ("vertex", ShaderKind::Vertex),
    ("pixel", ShaderKind::Pixel),
    ("compute", ShaderKind::Compute),
    ("mesh", ShaderKind::Mesh),
];

/// The layer's name of a translated program's stage.
pub fn stage_name(stage: HwStage) -> Option<&'static str> {
    match stage {
        HwStage::Vs => Some("vertex"),
        HwStage::Ps => Some("pixel"),
        HwStage::Cs => Some("compute"),
        HwStage::Ms => Some("mesh"),
        _ => None,
    }
}

/// A resource bound by register, as `PSV0` lists it.
#[derive(Debug, Clone, Copy)]
struct Binding {
    /// PSV resource type: 1 sampler, 2 CBV, 3 to 5 SRV (typed, raw,
    /// structured), 6 to 9 UAV (the same, and structured with a counter).
    kind: u32,
    space: u32,
    lower: u32,
    upper: u32,
    /// Whether the resource is a `RaytracingAccelerationStructure` (DXIL
    /// resource kind 16, in the records of `PSV0` version 1 and later; a raw
    /// SRV by its type).
    structure: bool,
}

/// DXIL's resource kind of a `RaytracingAccelerationStructure`.
const KIND_STRUCTURE: u32 = 16;

/// A structure view a replacement declares: the host top level bound at
/// `t<SLOT_RTAS + k> space1` is the one the title's view names that begins
/// at dword `dword` of the descriptor table at root parameter `slot`, as the
/// translation of a substituted walk declares it (`emit::sites`: root SRV
/// `SLOT_RTAS + k` and a user-data dword of kind `USER_RTAS + k` naming the
/// table and dword, which the shader does not read).
///
/// With `positions` (the word after the dword): also the root UAVs
/// `u<SLOT_INSTANCES + k> space1`, the instance array of that top level,
/// `u<SLOT_POOL> space1`, the pool of the bottom levels' copies of their
/// triangles' positions, and `u<SLOT_RT_COUNTS> space1`, the counters the
/// replacement adds to (`crate::rt::POSITION_COUNTS_AT`), all read only but
/// the counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    k: u8,
    slot: u8,
    dword: u32,
    positions: bool,
}

impl std::fmt::Display for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (class, what) = match self.kind {
            4 if self.structure => ('t', "ray-tracing structure"),
            1 => ('s', "sampler"),
            2 => ('b', "constant buffer"),
            3 => ('t', "typed SRV"),
            4 => ('t', "raw SRV"),
            5 => ('t', "structured SRV"),
            6 => ('u', "typed UAV"),
            7 => ('u', "raw UAV"),
            8 => ('u', "structured UAV"),
            9 => ('u', "structured UAV with a counter"),
            _ => ('?', "resource of unknown type"),
        };
        write!(f, "{what} {class}{}", self.lower)?;
        if self.upper != self.lower {
            write!(f, "..{}", self.upper)?;
        }
        write!(f, " space{}", self.space)
    }
}

/// A compact key for the replacement filename's 16 hexadecimal digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ReplacementHash(u64);

impl ReplacementHash {
    fn parse(hash: &str) -> Option<Self> {
        if hash.len() != 16 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        u64::from_str_radix(hash, 16).ok().map(Self)
    }
}

/// A usable file of the folder.
struct File {
    path: PathBuf,
    /// The container, its digest set if the file's did not match.
    bytes: Vec<u8>,
    /// Whether the file's digest was wrong (zero: compiled without
    /// validation) and was set.
    digest_set: bool,
    bindings: Vec<Binding>,
    /// The structure views its `.views` file declares (none without one).
    views: Vec<View>,
    /// Its `.views` file has a `heap` line: it picks structures from the view heap.
    heap: bool,
    /// Its `.interface` file, for a program that does not translate.
    interface: Option<Interface>,
    /// Same program and interface compiled for the 2M-slot descriptor heap.
    wide: Option<Box<File>>,
    /// Sidecar `-Od` build for drivers whose compiler OOMs on the `-O3` binary.
    od: Option<Box<File>>,
    /// The same program pinned to waves of 32 lanes (`[WaveSize(32)]`), for AMD
    /// (`larp_shader::emit::amd_replace_wave32`), with its own wide form.
    wave32: Option<Box<File>>,
    /// A pixel program's quad mask variant (`quad/`, with its own wide form):
    /// the same source compiled with `LARP_QUAD_MASK`, which kills the
    /// pixels a draw's quad sample mask leaves out ([`apply_quad`]).
    quad: Option<Box<File>>,
    /// The same program compiled with `LARP_DIRECT_CONSTANTS` (`direct/`, with its own wide
    /// form): it reads the table constant views its `.direct` file names through root SRVs
    /// of their own ([`DIRECT`], [`with_direct`]), not through the lists.
    direct: Option<Box<File>>,
    /// Of a [`File::direct`] form: the views its `.direct` file names.
    direct_constants: Vec<larp_shader::emit::DirectConstant>,
}

/// The usable files of the folder, or why the folder was not read.
static FOLDER: OnceLock<Result<HashMap<(ReplacementHash, &'static str), File>, String>> =
    OnceLock::new();

/// Programs replaced; files refused (when the folder was read, or at a
/// program's first use); files whose program does not translate.
static REPLACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static UNTRANSLATED: AtomicU64 = AtomicU64::new(0);
/// Programs replaced without a translation (an interface from the layout and the file).
static WITHOUT: AtomicU64 = AtomicU64::new(0);

/// What the folder [`open`] read holds, taken just before [`read`]: its path
/// and every file of it and of its variant folders, by name and bytes
/// ([`folder_identity`]).
static READ_IDENTITY: OnceLock<[u8; 32]> = OnceLock::new();

/// What identifies the replacements this run uses, for the pipelines' warm
/// manifest (`pipeline::manifest`): whether they are switched off, whether
/// and why the folder was not read, and what it holds ([`READ_IDENTITY`]).
pub(crate) fn identity() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&[u8::from(switched_off())]);
    hash.update(&[u8::from(shadow_rewrite())]);
    hash.update(&[u8::from(vodka_clouds())]);
    hash.update(&[crate::sun_rays::chosen().count() as u8]);
    hash.update(&[u8::from(sun_full_rate())]);
    hash.update(&[u8::from(shadow_least_width_off())]);
    hash.update(&[u8::from(replace_direct())]);
    // (nothing where they are used, so that a card with rows keeps its manifest)
    for (name, _) in crate::waverows::NATIVES_ON_ROWS {
        if !crate::waverows::native_allowed(name) {
            hash.update(b"refused for its rows");
            hash.update(name.as_bytes());
        }
    }
    match FOLDER.get() {
        None => {
            hash.update(b"unopened");
        }
        Some(Err(why)) => {
            hash.update(b"unread");
            hash.update(why.as_bytes());
        }
        Some(Ok(_)) => {
            hash.update(b"read");
            hash.update(READ_IDENTITY.get().map_or(&[0u8; 32][..], |id| &id[..]));
        }
    }
    *hash.finalize().as_bytes()
}

/// The folder's path and its files and those of its variant folders
/// ([`attach_variants`]), each by its path in the folder and its bytes, in
/// sorted order; a file that does not read counts by its error's kind.
fn folder_identity(dir: &Path) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    let mut part = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    part(dir.as_os_str().as_encoded_bytes());
    for sub in [
        "",
        "heap-2097152",
        "nvidia-od",
        "nvidia-od/heap-2097152",
        WAVE32,
        "wave32/heap-2097152",
        SHADOW_BATCHED,
        "shadow-batched/heap-2097152",
        QUAD,
        "quad/heap-2097152",
        RR,
        "rr/heap-2097152",
        "sun-rays-1",
        "sun-rays-1/heap-2097152",
        "sun-rays-1/wave32",
        "sun-rays-1/wave32/heap-2097152",
        "sun-rays-2",
        "sun-rays-2/heap-2097152",
        "sun-rays-2/wave32",
        "sun-rays-2/wave32/heap-2097152",
        SUN_FULL_RATE,
        "sun-full-rate/heap-2097152",
        "shadow-least-width-0",
        "shadow-least-width-0/heap-2097152",
        DIRECT,
        "direct/heap-2097152",
    ] {
        let at = if sub.is_empty() { dir.to_path_buf() } else { dir.join(sub) };
        let Ok(entries) = std::fs::read_dir(&at) else {
            part(format!("{sub}: none").as_bytes());
            continue;
        };
        let mut names: Vec<_> =
            entries.flatten().filter(|e| e.path().is_file()).map(|e| e.file_name()).collect();
        names.sort();
        part(format!("{sub}: {}", names.len()).as_bytes());
        for name in names {
            part(name.as_encoded_bytes());
            match std::fs::read(at.join(&name)) {
                Ok(bytes) => part(&bytes),
                Err(e) => part(format!("unreadable: {:?}", e.kind()).as_bytes()),
            }
        }
    }
    *hash.finalize().as_bytes()
}

/// The programs whose replacement in use picks structures from the view heap, by hash.
static HEAP: std::sync::Mutex<Vec<ReplacementHash>> = std::sync::Mutex::new(Vec::new());

/// What `<hash>.<stage>.interface` declares, one per line (`#` begins a comment):
/// - `user <index> group-base`: user-data dword `index` is the number of the first thread
///   group in x (`USER_GROUP_BASE`), which a dispatch in parts sets;
/// - `strides`: the root SRV `t<SLOT_STRIDES> space1`, the stride table of the view heap's
///   buffer views, which also has those views made ready for the dispatch;
/// - `sampler <n> <w0> <w1> <w2> <w3> [compare]`: the immediate sampler `s<n> space0`, the
///   console's four sampler words in hex (a comparison sampler with `compare`), `n` from 0
///   without gaps.
///
/// The rest of the interface is the console layout's (see [`without_translation`]).
#[derive(Debug, Clone, Default)]
struct Interface {
    group_base: Option<u32>,
    strides: bool,
    samplers: Vec<([u32; 4], bool)>,
}

/// Whether the folder that was read has a file for the program, used on this card or not.
pub(crate) fn has_file(hash: &str, stage: &str) -> bool {
    let Some(stage) = STAGES.iter().find(|s| s.0 == stage).map(|s| s.0) else { return false };
    matches!(FOLDER.get(), Some(Ok(_))) && ReplacementHash::parse(hash).is_some_and(|hash| files().contains_key(&(hash, stage)))
}

fn entry(hash: &str, stage: &str) -> Option<&'static File> {
    let stage = STAGES.iter().find(|s| s.0 == stage)?.0;
    if skipped().iter().any(|s| s == hash) {
        return None;
    }
    // (a source that takes its waves for rows of threads, on a card that showed another layout)
    if stage == "compute" && !crate::waverows::native_allowed(hash) {
        return None;
    }
    let hash = ReplacementHash::parse(hash)?;
    files().get(&(hash, stage))
}

fn pick_heap_variant(file: &File) -> Option<&File> {
    let file = file.wave32.as_deref().filter(|_| larp_shader::emit::amd_replace_wave32()).unwrap_or(file);
    if larp_shader::emit::view_heap_limit() == (1 << 21) - 1 {
        return file.wide.as_deref();
    }
    Some(file)
}

/// Whether the folder has a replacement for program `hash` of `stage`, which
/// [`apply`] may put in place of its translation: its code reads the
/// translation's table constant views through the lists
/// (`larp_shader::emit::translate_with_lists`).
pub(crate) fn has(hash: &str, stage: &str) -> bool {
    entry(hash, stage).is_some()
}

/// The usable file for program `hash` of `stage`.
fn file(hash: &str, stage: &str) -> Option<&'static File> {
    entry(hash, stage).and_then(pick_heap_variant)
}

/// Reads the folder, once. Called at the start of `off-record run` and
/// `translate`, before any program is translated; each stops on the error,
/// which names the folders looked for.
pub fn open() -> Result<(), String> {
    FOLDER
        .get_or_init(|| {
            if switched_off() {
                tracing::info!(
                    "shader replacements: off (LARP_SHADER_REPLACE=0), every shader is the translation's"
                );
                return Ok(HashMap::new());
            }
            folder().and_then(|dir| {
                // Before the files load: an edit while reading changes this, so it fails closed.
                let _ = READ_IDENTITY.set(folder_identity(&dir));
                read(&dir).map(compact)
            })
        })
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}

/// `LARP_SHADER_REPLACE=0` (or `off`): no replacement is read and every
/// shader is the translation's, to tell a fault that goes with a
/// replacement from one that does not without moving the folder.
fn switched_off() -> bool {
    std::env::var("LARP_SHADER_REPLACE").is_ok_and(|v| off_value(&v))
}

/// `LARP_SHADER_REPLACE_SKIP=<hash>[,<hash>...]`: these programs' replacements are not used, their
/// translations are: one build with and without them, for a timed pair or to find the one a fault
/// goes with. (The variable is not in the manifest's list of names without effect on pipelines, so
/// a run with it has a manifest of its own.) Read once and said.
fn skipped() -> &'static [String] {
    static SKIP: OnceLock<Vec<String>> = OnceLock::new();
    SKIP.get_or_init(|| {
        let skip = parse_skip(&std::env::var("LARP_SHADER_REPLACE_SKIP").unwrap_or_default());
        if !skip.is_empty() {
            tracing::info!(?skip, "shader replacements: left out, the translations run (LARP_SHADER_REPLACE_SKIP)");
        }
        skip
    })
}

fn parse_skip(value: &str) -> Vec<String> {
    value.split([',', ';', ' ']).map(|h| h.trim().to_ascii_lowercase()).filter(|h| ReplacementHash::parse(h).is_some()).collect()
}

/// Whether a `LARP_SHADER_REPLACE` value is an off value: `0`, `off` or
/// `none`, in any case, the spaces around it left out. (`OFF` was taken
/// for a folder of that name, and `off-record run` stopped at the start.)
fn off_value(value: &str) -> bool {
    let value = value.trim();
    ["0", "off", "none"].iter().any(|off| value.eq_ignore_ascii_case(off))
}

/// The folder a `LARP_SHADER_REPLACE` value names, the spaces around it
/// left out: a cmd line's `set X=<folder> && ...` keeps the one before
/// `&&`, no Windows name ends in a space, and the folder with it could not
/// be read, which stopped `off-record run` at the start. Spaces alone name none
/// (the default folders are looked for, as when it is unset).
fn named_folder(value: &std::ffi::OsStr) -> Option<PathBuf> {
    match value.to_str() {
        Some(text) => Some(text.trim()).filter(|t| !t.is_empty()).map(PathBuf::from),
        None => Some(PathBuf::from(value)),
    }
}

/// The usable files, read by [`open`] at the start.
fn files() -> &'static HashMap<(ReplacementHash, &'static str), File> {
    FOLDER.get().and_then(|f| f.as_ref().ok()).expect("shader_replace::open succeeded at the start")
}

/// Active replacements that cannot be used with the wide descriptor heap, by name
/// (`<hash>.<stage>`), in order. The build refuses a source that would become one.
pub(super) fn missing_wide_variants() -> Vec<String> {
    let mut names: Vec<String> = FOLDER.get().and_then(|folder| folder.as_ref().ok()).map_or_else(Vec::new, |files| {
        files
            .iter()
            .filter(|(_, file)| file.wide.is_none())
            .map(|((hash, stage), _)| format!("{:016x}.{stage}", hash.0))
            .collect()
    });
    names.sort_unstable();
    names
}

/// A built folder, asked as the layer asks it at the start: no replacement may keep a run on the
/// smaller view heap. (`set LARP_SHADER_REPLACE=<the build's target\shader-replace>`, then
/// `cargo test -p larp-gpu --lib form_for_the_larger_heap -- --ignored`)
#[test]
#[ignore = "needs a built folder, named in LARP_SHADER_REPLACE"]
fn every_replacement_of_a_build_has_its_form_for_the_larger_heap() {
    assert!(std::env::var_os("LARP_SHADER_REPLACE").is_some(), "LARP_SHADER_REPLACE names no built folder");
    open().expect("the folder");
    assert!(!files().is_empty(), "the folder holds no replacement");
    assert_eq!(missing_wide_variants(), Vec::<String>::new(), "of {} replacements", files().len());
}

/// The replacements' folder: `LARP_SHADER_REPLACE` when set (and not
/// [`switched_off`]), else the first of [`candidates`] that holds a
/// compiled replacement, or failing that the first that exists
/// ([`first_folder`]).
fn folder() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("LARP_SHADER_REPLACE").as_deref().and_then(named_folder) {
        return Ok(dir);
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("no replacement shaders: the executable's folder is not known ({e})"))?;
    let at = exe.parent().unwrap_or(Path::new("."));
    let looked = candidates(at);
    let taken = first_folder(&looked).ok_or_else(|| {
        let looked: Vec<String> = looked.iter().map(|d| d.display().to_string()).collect();
        format!(
            "no replacement shaders: none of these folders exists: {} (LARP_SHADER_REPLACE=<folder> names another)",
            looked.join(", ")
        )
    })?;
    // #2918: a set that lost, or that the search path never reached, was invisible.
    tracing::info!(folder = %taken.display(), "shader replacements: the folder taken");
    let cwd = std::env::current_dir().ok();
    let others = other_sets(&taken, &looked, cwd.as_deref());
    if !others.is_empty() {
        let others: Vec<String> = others.iter().map(|d| d.display().to_string()).collect();
        tracing::info!(
            folders = %others.join(", "),
            "shader replacements: these other sets exist and are not the one taken"
        );
    }
    Ok(taken)
}

/// The folder the build compiles shaders into, for what it puts there beside the replacements
/// and the layer reads whether or not replacements are on (`crate::waverows`'s probes, in
/// `probe/`): the folder `LARP_SHADER_REPLACE` names, unless that is an off value, else the
/// one [`folder`] finds from the executable's place. Nothing is logged and nothing is read.
pub(crate) fn built_folder() -> Result<PathBuf, String> {
    let named = std::env::var_os("LARP_SHADER_REPLACE");
    let exe = std::env::current_exe().map_err(|e| format!("the executable's folder is not known ({e})"))?;
    built_folder_from(named.as_deref(), exe.parent().unwrap_or(Path::new(".")))
}

/// [`built_folder`] for a `LARP_SHADER_REPLACE` of `named` and an executable in `at`.
fn built_folder_from(named: Option<&std::ffi::OsStr>, at: &Path) -> Result<PathBuf, String> {
    let off = named.and_then(std::ffi::OsStr::to_str).is_some_and(off_value);
    if let Some(dir) = named.filter(|_| !off).and_then(named_folder) {
        return Ok(dir);
    }
    let looked = candidates(at);
    first_folder(&looked).ok_or_else(|| {
        let looked: Vec<String> = looked.iter().map(|d| d.display().to_string()).collect();
        format!("none of these folders exists: {}", looked.join(", "))
    })
}

/// A named folder is taken as it is, an off value and no value fall back to the folders
/// beside the executable, and where none of those exists the error names them.
#[cfg(test)]
#[test]
fn the_built_folder_is_the_named_one_or_the_one_by_the_executable() {
    use std::ffi::OsStr;
    let nowhere = Path::new(r"Z:\no-such-larp-folder\bin");
    assert_eq!(built_folder_from(Some(OsStr::new(r" D:\x\shaders ")), nowhere), Ok(PathBuf::from(r"D:\x\shaders")));
    for off in [None, Some("0"), Some("off"), Some(" NONE "), Some("   ")] {
        let err = built_folder_from(off.map(OsStr::new), nowhere).expect_err("no folder there");
        assert!(err.contains("no-such-larp-folder") && err.contains("shader-replace"), "{off:?}: {err}");
    }
    // The control: an off value is never taken for a folder's name.
    assert_ne!(built_folder_from(Some(OsStr::new("0")), nowhere), Ok(PathBuf::from("0")));
}

/// Where the replacements' folder is looked for, in order, from the
/// executable's folder `at`: beside the executable (a distribution's
/// layout), then the build tree's `target\shader-replace`, which `build.rs`
/// writes: one level up from `target\<profile>\` (a plain `cargo build`,
/// as the README builds) and two levels up from `target\<target>\<profile>\`
/// (a build with `--target`). `build.rs` writes only `target\shader-replace`,
/// so the folder one level up is tried only when it is `target`: under
/// `--target` it is `target\<target>`, and a stale `shader-replace` left
/// there must not win over the real one. The folder two levels up likewise
/// counts only when it is `target`: a player's exe two folders below an
/// older package's `shader-replace` took that set (872 old shaders in place
/// of the 86 the exe carries; night scenes came out dark). Ported from
/// Darner f98c0f45 (trustno1-coder, 2026-12-13, GPL-3.0-or-later).
fn candidates(at: &Path) -> Vec<PathBuf> {
    let target = |d: &&Path| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("target"));
    let up = at.parent().filter(target);
    let two_up = at.parent().and_then(Path::parent).filter(target);
    [Some(at), up, two_up]
        .into_iter()
        .flatten()
        .map(|d| d.join("shader-replace"))
        .collect()
}

/// The first of `looked` that holds a compiled replacement ([`holds_replacements`]); when none
/// does, the first that is a folder (so the warning of [`nothing_usable`] still names it). An
/// empty or emptied folder beside the exe (a player's leftover from an older package) no longer
/// wins over the set the build or the package wrote: every program ran translated, with ray
/// traced shadows and reflections missing. After Darner dcbbec68 (trustno1-coder, 2026-12-12,
/// GPL-3.0-or-later), whose fix is in its bundled-shader writer; ours has none, so the rule is
/// here.
fn first_folder(looked: &[PathBuf]) -> Option<PathBuf> {
    looked.iter().find(|d| holds_replacements(d)).or_else(|| looked.iter().find(|d| d.is_dir())).cloned()
}

/// Whether `dir` is a folder with at least one compiled replacement (`<hash>.<stage>.dxil`,
/// the extension in any case). Darner dcbbec68.
fn holds_replacements(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("dxil")))
    })
}

/// The sets that exist and are not `taken`: the candidates after it, and the
/// checkout's own build output when the working directory `cwd` is a
/// repository root -- a set a package's layout never searches, which is the
/// one #2918's report was shadowed by. Named in the log only: the folder
/// taken stays [`first_folder`]'s, so a distribution's install is never
/// overridden by whichever checkout the shell happens to be in.
fn other_sets(taken: &Path, looked: &[PathBuf], cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut others: Vec<PathBuf> =
        looked.iter().filter(|dir| dir.as_path() != taken && dir.is_dir()).cloned().collect();
    let built = cwd
        .and_then(checkout_build_output)
        .filter(|built| built != taken && !others.contains(built));
    if let Some(built) = built {
        others.push(built);
    }
    others
}

/// A checkout's own `target\shader-replace`, when `cwd` is the repository root
/// (`Cargo.toml` beside it). `build.rs` writes that folder.
fn checkout_build_output(cwd: &Path) -> Option<PathBuf> {
    let built = cwd.join("target").join("shader-replace");
    (cwd.join("Cargo.toml").is_file() && built.is_dir()).then_some(built)
}

fn read(dir: &Path) -> Result<HashMap<(String, &'static str), File>, String> {
    let mut files = HashMap::new();
    let mut refused = 0u64;
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("the replacement shaders' folder {} cannot be read: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    paths.sort();
    // The names as this pass saw them, for the warning below (no second listing).
    let names = file_names(&paths);
    let (declarations, paths): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.into_iter().partition(|p| p.extension().is_some_and(|e| e == "views"));
    let (interfaces, paths): (Vec<PathBuf>, Vec<PathBuf>) =
        paths.into_iter().partition(|p| p.extension().is_some_and(|e| e == "interface"));
    for path in paths {
        match load(&path) {
            Ok((key, file)) => {
                files.insert(key, file);
            }
            Err(why) => {
                refused += 1;
                tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
            }
        }
    }
    for path in declarations {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let declared = key(name, ".views").ok_or_else(|| {
            "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.views".to_owned()
        });
        let declared = declared.and_then(|(hash, stage, _)| {
            let key = (hash, stage);
            if !files.contains_key(&key) {
                return Err(format!(
                    "a declaration of structure views with no usable {}.{}.dxil beside it",
                    key.0, key.1
                ));
            }
            let views = views(&path);
            match views {
                Ok((views, heap)) => {
                    let file = files.get_mut(&key).expect("checked above");
                    file.views = views;
                    file.heap = heap;
                    Ok(())
                }
                Err(why) => {
                    // The container was written to trace these views: without them it is not used.
                    let name = files.remove(&key).map(|f| f.path.display().to_string()).unwrap_or_default();
                    Err(format!("{why}; the replacement {name} beside it is not used"))
                }
            }
        });
        if let Err(why) = declared {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
        }
    }
    for path in interfaces {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let declared = key(name, ".interface")
            .ok_or_else(|| "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.interface".to_owned())
            .and_then(|(hash, stage, _)| {
                let key = (hash, stage);
                if !files.contains_key(&key) {
                    return Err(format!("an interface with no usable {}.{}.dxil beside it", key.0, key.1));
                }
                let interface = read_interface(&path)?;
                files.get_mut(&key).expect("checked above").interface = Some(interface);
                Ok(())
            });
        if let Err(why) = declared {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement interface refused: {why}");
        }
    }
    attach_variants(dir, &mut files, &mut refused, larp_shader::emit::rr_enabled());
    REFUSED.fetch_add(refused, Relaxed);
    tracing::info!(
        folder = %dir.display(),
        usable = files.len(),
        with_structure_views = files.values().filter(|f| !f.views.is_empty()).count(),
        with_interface = files.values().filter(|f| f.interface.is_some()).count(),
        refused,
        "shader replacements: folder read"
    );
    if let Some(why) = nothing_usable(files.len(), &names) {
        tracing::warn!(folder = %dir.display(), "shader replacements: {why}");
    }
    Ok(files)
}

fn load_variant(path: &Path, base: &File, label: &str, refused: &mut u64) -> Option<File> {
    if !path.is_file() {
        return None;
    }
    match load(path) {
        Ok((_, mut variant)) => {
            variant.views.clone_from(&base.views);
            variant.interface.clone_from(&base.interface);
            variant.heap = base.heap;
            Some(variant)
        }
        Err(why) => {
            *refused += 1;
            tracing::warn!(file = %path.display(), "{label} shader replacement refused: {why}");
            None
        }
    }
}

fn compact(
    files: HashMap<(String, &'static str), File>,
) -> HashMap<(ReplacementHash, &'static str), File> {
    files
        .into_iter()
        .map(|((hash, stage), file)| {
            let hash =
                ReplacementHash::parse(&hash).expect("key() validated the replacement hash");
            ((hash, stage), file)
        })
        .collect()
}

/// The variant folder of our batched flat `191ecaed66eea3b1` (CS_ShadowRenderTiledCascades,
/// 9d5ce5bf), which `LARP_SHADOW_REWRITE=0` puts back in place of upstream's structured
/// rewrite (#5603, the default file). The build writes it from `shaders/replace-alt/shadow-batched`.
const SHADOW_BATCHED: &str = "shadow-batched";
/// The build's folder of compute replacements pinned to 32-lane waves, for AMD
/// (`apps/larp/build_support/wave_pin.rs`).
const WAVE32: &str = "wave32";
/// The build's folder of pixel replacements' quad mask variants ([`apply_quad`]).
const QUAD: &str = "quad";
/// The build's folder of the replacements that differ under DLSS Ray Reconstruction (sources
/// that read `LARP_RR_HISTORY`), which `LARP_RR=1` takes in place of the default files.
const RR: &str = "rr";
/// The build's folder of replacements compiled with `LARP_DIRECT_CONSTANTS`: each with a
/// `<hash>.<stage>.direct` file beside it, one line per table constant view the form reads
/// through a root SRV of its own, `<register> <root parameter of the table> <entry> <end>`
/// (the raw SRV `t<register> space1`, 128 to 143; the view at that entry of the table, 32
/// bytes an entry; the end of the bytes the code reads of it, at most 65536; decimal or
/// `0x` hex, `#` begins a comment). The host binds each as it binds a translation's
/// (`larp_shader::emit::DirectConstant`, `crate::draw`'s `direct_constants`): the view's
/// bytes, zeros past what a list read. The form must read such a view through its root SRV
/// only: its entry is in no list. The plain file stays the form for a pipeline whose root
/// signature has no room, for the quad mask variant and for AMD's pinned form.
const DIRECT: &str = "direct";

/// Whether replacements' [`DIRECT`] forms are used (on unless `LARP_REPLACE_DIRECT` is an
/// off word), read once. It changes the pipelines made.
fn replace_direct() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LARP_REPLACE_DIRECT").is_none() || larp_core::switch::on("LARP_REPLACE_DIRECT")
    })
}

/// A [`DIRECT`] form's `.direct` file.
fn read_direct(path: &Path) -> Result<Vec<larp_shader::emit::DirectConstant>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_direct(&text).map_err(|why| format!("{}: {why}", path.display()))
}

/// [`read_direct`]'s lines.
fn parse_direct(text: &str) -> Result<Vec<larp_shader::emit::DirectConstant>, String> {
    let number = |w: &str| match w.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => w.parse().ok(),
    };
    let mut out: Vec<larp_shader::emit::DirectConstant> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<u32> = line.split_whitespace().map_while(number).collect();
        let &[slot, table, entry, end] = &words[..] else {
            return Err(format!("line {}: not `<register> <root parameter> <entry> <end>`", n + 1));
        };
        let root_slot = u8::try_from(slot).ok().filter(|&s| larp_shader::emit::is_direct_constant_slot(s));
        let (Some(root_slot), Ok(table_param), true) = (root_slot, u8::try_from(table), (1..=1 << 16).contains(&end)) else {
            return Err(format!("line {}: a register outside 128..143, or an end outside 1..65536", n + 1));
        };
        if out.iter().any(|d| d.root_slot == root_slot || (d.table_param, d.entry) == (table_param, entry)) {
            return Err(format!("line {}: a register or a view named twice", n + 1));
        }
        out.push(larp_shader::emit::DirectConstant { root_slot, table_param, entry, end });
    }
    if out.is_empty() {
        return Err("it names no view".to_owned());
    }
    out.sort_by_key(|d| d.root_slot);
    Ok(out)
}

/// `host` (a replaced program's interface: its translation through the lists, [`with_views`])
/// with the views a [`DIRECT`] form reads through root SRVs of their own, as a translation
/// declares its own; why not otherwise (the plain form is used then): a table the program
/// has none of, or no room in the stage's share of the root signature.
fn with_direct(host: &HostShader, direct: &[larp_shader::emit::DirectConstant], stage: &str) -> Result<HostShader, String> {
    let mut with = host.clone();
    for d in direct {
        if !host.user_data.iter().any(|u| u.root == RootType::Table && u.slot == d.table_param) {
            return Err(format!("its .direct file names root parameter {}, which is no table of the program's", d.table_param));
        }
        if !with.root_srvs.contains(&d.root_slot) {
            with.root_srvs.push(d.root_slot);
        }
    }
    with.direct_constants = direct.to_vec();
    let budget = if stage == "compute" {
        larp_shader::emit::DIRECT_BUDGET_COMPUTE
    } else {
        larp_shader::emit::DIRECT_BUDGET_GRAPHICS
    };
    let dwords = with.root_dwords_bound();
    if dwords > budget {
        return Err(format!("with its .direct file's views its bindings take {dwords} root signature dwords, past the stage's {budget}"));
    }
    Ok(with)
}

/// Whether `191ecaed66eea3b1` is upstream's structured rewrite (on unless
/// `LARP_SHADOW_REWRITE` is an off word), read once. It changes the pipeline made.
fn shadow_rewrite() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LARP_SHADOW_REWRITE").is_none() || larp_core::switch::on("LARP_SHADOW_REWRITE")
    })
}

/// Whether VODKA's cheaper clouds `0908c3a85098c08c` (4-6x fewer samples, a quality
/// change) replace the translation: on unless `LARP_VODKA_CLOUDS` is an off word, read
/// once. It changes the pipeline made.
fn vodka_clouds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LARP_VODKA_CLOUDS").is_none() || larp_core::switch::on("LARP_VODKA_CLOUDS")
    })
}

/// The file of `fname` compiled for a count of sun shadow rays other than four
/// (`crate::sun_rays`, the build's `sun-rays-<n>` folder `sub`), in place of `base`: with its
/// own wide form and its own form pinned to waves of 32 (and that one's wide form). None
/// where the folder has no such file: the program is not one of the sun's, or the folder is
/// of a build before the counts.
fn sun_rays_variant(sub: &Path, fname: &std::ffi::OsStr, base: &File, refused: &mut u64) -> Option<File> {
    let mut variant = load_variant(&sub.join(fname), base, "sun rays", refused)?;
    variant.wide = load_variant(&sub.join("heap-2097152").join(fname), base, "sun rays wide", refused).map(Box::new);
    let pinned = sub.join(WAVE32);
    if let Some(mut wave32) = load_variant(&pinned.join(fname), base, "sun rays wave32", refused) {
        wave32.wide =
            load_variant(&pinned.join("heap-2097152").join(fname), base, "sun rays wave32 wide", refused).map(Box::new);
        variant.wave32 = Some(Box::new(wave32));
    }
    Some(variant)
}

/// The build's folder of the two sun shadow tile sorting replacements (`67353810417f6c19`,
/// `4e9b58cc637d9272`) compiled with `SUN_FULL_RATE`: every traced tile in the class of the
/// fullest ray rate (`shaders/replace/sun_tile_classes.hlsli`).
const SUN_FULL_RATE: &str = "sun-full-rate";
/// The two programs with such a variant.
const SUN_TILE_SORTS: [&str; 2] = ["67353810417f6c19.compute.dxil", "4e9b58cc637d9272.compute.dxil"];

/// Whether the sun shadow's tile sorting replacements are their full-rate variants: only
/// with `LARP_SUN_FULL_RATE` an on word (the title's own classes otherwise), or unset with
/// `LARP_RR=1` and `LARP_RR_SUN_RAW=1`, which want a sample of this frame for every pixel (`crate::dlss::rr`'s `sun`;
/// Fidelity fd1500e, 808squigg, does the same), read once. It
/// changes the pipeline made. Both programs take it or neither: the second writes a tile
/// into the list the first counted it in.
fn sun_full_rate() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        larp_core::switch::on("LARP_SUN_FULL_RATE")
            || (crate::dlss::rr::sun::raw_asked() && std::env::var_os("LARP_SUN_FULL_RATE").is_none())
    })
}

/// The local lights' ray-traced shadows: whether the Poisson denoiser
/// (CS_DenoiseShadowMaskPoissonDisc, `b1eb5db361c10621`) runs with the console's rule
/// (`LARP_LOCAL_SHADOW_LEAST_WIDTH=0`), which stores a tile of width 0 as traced: one black or
/// white ray a pixel, the same every frame, so a narrow shadow edge has teeth and specks that
/// stand still. Without the switch every tile is denoised with a width of at least 5 render
/// pixels (the plain file): an improvement on the console's picture, not a
/// repair of ours. It changes the pipeline made.
fn shadow_least_width_off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LARP_LOCAL_SHADOW_LEAST_WIDTH").is_ok_and(|v| v.trim() == "0"))
}
/// The program with that form.
const DENOISE_POISSON: &str = "b1eb5db361c10621.compute.dxil";

/// A variant inherits the portable file's interface and structure views.
/// Only installed replacements qualify, so removing one also removes its variant.
/// `rr`: DLSS Ray Reconstruction is asked for, whose forms ([`RR`]) go in place of the default files.
fn attach_variants(dir: &Path, files: &mut HashMap<(String, &'static str), File>, refused: &mut u64, rr: bool) {
    attach_variants_for(dir, files, refused, rr, crate::sun_rays::chosen());
}

/// [`attach_variants`] for a count of sun shadow rays.
fn attach_variants_for(
    dir: &Path,
    files: &mut HashMap<(String, &'static str), File>,
    refused: &mut u64,
    rr: bool,
    rays: crate::sun_rays::SunRays,
) {
    let sun = rays.folder().map(|folder| dir.join(folder));
    let mut sun_taken = 0usize;
    if !vodka_clouds()
        && files.remove(&("0908c3a85098c08c".to_owned(), "compute")).is_some()
    {
        tracing::info!("shader replacements: 0908c3a85098c08c (clouds) is the translation's (LARP_VODKA_CLOUDS=0)");
    }
    for file in files.values_mut() {
        let fname = file
            .path
            .file_name()
            .expect("loaded from the folder")
            .to_owned();
        if !shadow_rewrite() && fname == "191ecaed66eea3b1.compute.dxil" {
            let batched = dir.join(SHADOW_BATCHED);
            if let Some(mut flat) = load_variant(&batched.join(&fname), file, "batched", refused) {
                // No -Od build of the flat form: on Blackwell 616-620 it is skipped (SkipMissingOd).
                flat.wide =
                    load_variant(&batched.join("heap-2097152").join(&fname), file, "batched wide", refused)
                        .map(Box::new);
                tracing::info!("shader replacements: 191ecaed66eea3b1 is the batched flat form (LARP_SHADOW_REWRITE=0)");
                *file = flat;
                continue;
            }
            tracing::warn!(
                "shader replacements: LARP_SHADOW_REWRITE=0 but {} is missing; the rewrite is used",
                batched.join(&fname).display()
            );
        }
        if rr
            && let Some(mut rr) = load_variant(&dir.join(RR).join(&fname), file, "Ray Reconstruction", refused)
        {
            rr.wide = load_variant(&dir.join(RR).join("heap-2097152").join(&fname), file, "Ray Reconstruction wide", refused)
                .map(Box::new);
            tracing::info!(program = %fname.to_string_lossy(), "shader replacements: Ray Reconstruction's form (LARP_RR=1)");
            *file = rr;
            continue;
        }
        // The sun's shadow programs compiled for the rays chosen (`crate::sun_rays`).
        if let Some(sub) = &sun
            && let Some(variant) = sun_rays_variant(sub, &fname, file, refused)
        {
            *file = variant;
            sun_taken += 1;
            continue;
        }
        if sun_full_rate() && SUN_TILE_SORTS.iter().any(|name| fname == *name) {
            let folder = dir.join(SUN_FULL_RATE);
            if let Some(mut full) = load_variant(&folder.join(&fname), file, "full rate", refused) {
                full.wide =
                    load_variant(&folder.join("heap-2097152").join(&fname), file, "full rate wide", refused).map(Box::new);
                tracing::info!(file = ?fname, "shader replacements: the sun shadow's tiles all in the full-rate class (LARP_SUN_FULL_RATE=1)");
                *file = full;
                continue;
            }
            tracing::warn!(
                "shader replacements: LARP_SUN_FULL_RATE=1 but {} is missing; the title's classes are used",
                folder.join(&fname).display()
            );
        }
        if shadow_least_width_off() && fname == DENOISE_POISSON {
            let folder = dir.join("shadow-least-width-0");
            if let Some(mut console) = load_variant(&folder.join(&fname), file, "shadow least width 0", refused) {
                console.wide =
                    load_variant(&folder.join("heap-2097152").join(&fname), file, "shadow least width 0 wide", refused)
                        .map(Box::new);
                tracing::info!(file = ?fname, "shader replacements: the local shadows' denoiser stores a tile of width 0 as traced, the console's rule (LARP_LOCAL_SHADOW_LEAST_WIDTH=0)");
                *file = console;
                continue;
            }
            tracing::warn!(
                "shader replacements: LARP_LOCAL_SHADOW_LEAST_WIDTH=0 but {} is missing; the least width of 5 is used",
                folder.join(&fname).display()
            );
        }
        file.wide = load_variant(&dir.join("heap-2097152").join(&fname), file, "wide", refused).map(Box::new);
        if let Some(mut od) = load_variant(&dir.join("nvidia-od").join(&fname), file, "-Od", refused) {
            od.wide = load_variant(
                &dir.join("nvidia-od").join("heap-2097152").join(&fname),
                file,
                "-Od wide",
                refused,
            )
            .map(Box::new);
            file.od = Some(Box::new(od));
        }
        if let Some(mut pinned) = load_variant(&dir.join(WAVE32).join(&fname), file, "wave32", refused) {
            pinned.wide =
                load_variant(&dir.join(WAVE32).join("heap-2097152").join(&fname), file, "wave32 wide", refused)
                    .map(Box::new);
            file.wave32 = Some(Box::new(pinned));
        }
        if let Some(mut direct) = load_variant(&dir.join(DIRECT).join(&fname), file, "direct constants", refused) {
            let list = Path::new(&fname).with_extension("direct");
            match read_direct(&dir.join(DIRECT).join(list)) {
                Ok(views) => {
                    direct.wide = load_variant(
                        &dir.join(DIRECT).join("heap-2097152").join(&fname),
                        file,
                        "direct constants wide",
                        refused,
                    )
                    .map(|mut wide| {
                        wide.direct_constants.clone_from(&views);
                        Box::new(wide)
                    });
                    direct.direct_constants = views;
                    file.direct = Some(Box::new(direct));
                }
                Err(why) => {
                    *refused += 1;
                    tracing::warn!("direct constants shader replacement refused: {why}; the plain form is used");
                }
            }
        }
        if let Some(mut quad) = load_variant(&dir.join(QUAD).join(&fname), file, "quad mask", refused) {
            quad.wide =
                load_variant(&dir.join(QUAD).join("heap-2097152").join(&fname), file, "quad mask wide", refused)
                    .map(Box::new);
            file.quad = Some(Box::new(quad));
        }
    }
    if let Some(sub) = &sun {
        if sun_taken == 0 {
            tracing::warn!(
                rays = rays.count(),
                "shader replacements: LARP_SUN_RAYS chose {} but {} has no program: the sun's shadows trace four rays a pixel",
                rays.count(),
                sub.display()
            );
        } else {
            tracing::info!(rays = rays.count(), programs = sun_taken, "shader replacements: the sun's shadow programs trace this many rays a pixel");
        }
    }
}

/// The file names of `paths` (those that are not valid Unicode left out).
fn file_names(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().filter_map(|p| p.file_name()?.to_str().map(str::to_owned)).collect()
}

/// Whether `name` is an HLSL source, by its extension in any case.
fn is_hlsl(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("hlsl"))
}

/// Why a folder that gave no usable replacement deserves a warning: every
/// program then runs as translated, and the ray tracing programs among them
/// (the distant shadow traces, the shadow rays, the VBuffer trace) walk the
/// console's own structures, which nothing builds under host ray tracing, so
/// their effects silently miss (`rt::walks_unbuilt`). The usual cause is
/// naming the HLSL sources (`shaders\replace`) in place of the compiled
/// folder the build writes (`target\shader-replace`). `None` when something
/// is usable.
fn nothing_usable(usable: usize, names: &[String]) -> Option<String> {
    if usable > 0 {
        return None;
    }
    let sources = names.iter().filter(|n| is_hlsl(n)).count();
    Some(if sources > 0 {
        format!(
            "no usable replacement: the folder holds {sources} HLSL sources (.hlsl), not compiled .dxil files; \
             name the compiled folder the build writes (target\\shader-replace, or bin\\shader-replace in the \
             package). Without them ray traced shadows and reflections are missing"
        )
    } else {
        "no usable replacement in the folder: every program runs as translated, and ray traced shadows and \
         reflections are missing (LARP_SHADER_REPLACE=0 is the way to run without them on purpose)"
            .to_owned()
    })
}

#[cfg(test)]
#[test]
fn a_folder_of_sources_or_of_nothing_is_warned_about_and_a_usable_one_is_not() {
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let sources = names(&["002e93a6cc2aa355.compute.hlsl", "002e93a6cc2aa355.compute.views"]);
    assert!(nothing_usable(0, &sources).is_some_and(|w| w.contains("1 HLSL sources") && w.contains("target\\shader-replace")));
    assert!(nothing_usable(0, &names(&[])).is_some_and(|w| w.contains("no usable replacement in the folder")));
    assert_eq!(nothing_usable(85, &sources), None);
    // Any case of the extension.
    assert!(nothing_usable(0, &names(&["002E93A6CC2AA355.COMPUTE.HLSL"])).is_some_and(|w| w.contains("1 HLSL sources")));
}

#[cfg(test)]
#[test]
fn a_folder_of_hlsl_sources_reads_as_nothing_usable_and_its_names_give_the_hint() {
    let dir = std::env::temp_dir().join(format!("larp-shader-replace-sources-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["002e93a6cc2aa355.compute.hlsl", "02737aba304c298a.compute.HLSL", "002e93a6cc2aa355.compute.views"] {
        std::fs::write(dir.join(name), b"// source, not a container").unwrap();
    }
    let files = read(&dir).expect("a readable folder");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
    paths.sort();
    let warning = nothing_usable(files.len(), &file_names(&paths));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(files.is_empty());
    assert!(warning.is_some_and(|w| w.contains("2 HLSL sources") && w.contains("target\\shader-replace")));
}

/// The (hash, stage name, stage) a file of the folder is for, by its name:
/// `<16 lower-case hex digits>.<stage><suffix>`.
fn key(name: &str, suffix: &str) -> Option<(String, &'static str, ShaderKind)> {
    name.strip_suffix(suffix)
        .and_then(|stem| stem.split_once('.'))
        .filter(|(hash, _)| ReplacementHash::parse(hash).is_some())
        .and_then(|(hash, stage)| STAGES.iter().find(|s| s.0 == stage).map(|s| (hash.to_owned(), s.0, s.1)))
}

/// The structure views a `.views` file declares: one per line, `<k> <root
/// parameter> <dword>` (decimal; `#` begins a comment), `k` below
/// `RTAS_VIEWS` and each at most once, the dword a multiple of 8 (a view
/// descriptor is 32 bytes), optionally followed by the word `positions`
/// ([`View`]); and a line `heap` for a replacement that also picks
/// structures from the view heap. Whether it has that line.
fn views(path: &Path) -> Result<(Vec<View>, bool), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    let mut views: Vec<View> = Vec::new();
    let mut heap = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line == "heap" {
            heap = true;
            continue;
        }
        let bad =
            |what: &str| format!("line {}: {what} (a line is `<k> <root parameter> <dword>` [positions])", n + 1);
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let positions = words.len() == 4 && words[3] == "positions";
        if positions {
            words.pop();
        }
        let words: Vec<u32> = words
            .into_iter()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| bad("not three decimal numbers"))?;
        let &[k, slot, dword] = words.as_slice() else {
            return Err(bad("not three numbers"));
        };
        if k >= u32::from(RTAS_VIEWS) {
            return Err(bad(&format!("structure view {k}: there are {RTAS_VIEWS} (t{SLOT_RTAS}..)")));
        }
        let slot = u8::try_from(slot).map_err(|_| bad(&format!("root parameter {slot}")))?;
        if dword % 8 != 0 {
            return Err(bad(&format!("dword {dword} is not the start of a descriptor (a multiple of 8)")));
        }
        if views.iter().any(|v| u32::from(v.k) == k) {
            return Err(bad(&format!("structure view {k} declared twice")));
        }
        views.push(View { k: k as u8, slot, dword, positions });
    }
    if views.is_empty() {
        return Err("it declares no structure view".to_owned());
    }
    Ok((views, heap))
}

/// What an `.interface` file declares ([`Interface`]).
fn read_interface(path: &Path) -> Result<Interface, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    let mut f = Interface::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["user", index, "group-base"] => {
                let index = index.parse().map_err(|_| bad("not a decimal user-data dword"))?;
                if f.group_base.replace(index).is_some() {
                    return Err(bad("the group base declared twice"));
                }
            }
            ["strides"] => f.strides = true,
            ["sampler", at, w @ ..] if (4..=5).contains(&w.len()) => {
                let at: usize = at.parse().map_err(|_| bad("not a decimal sampler number"))?;
                if at != f.samplers.len() {
                    return Err(bad(&format!("sampler {at} where s{} comes next", f.samplers.len())));
                }
                let compare = match w.get(4) {
                    None => false,
                    Some(&"compare") => true,
                    Some(_) => return Err(bad("the word after the sampler's four is not `compare`")),
                };
                let mut words = [0u32; 4];
                for (k, word) in w[..4].iter().enumerate() {
                    words[k] = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                        .map_err(|_| bad("a sampler word that is not hex"))?;
                }
                f.samplers.push((words, compare));
            }
            _ => {
                return Err(bad(
                    "not `user <index> group-base`, `strides` or `sampler <n> <four hex words> [compare]`",
                ));
            }
        }
    }
    Ok(f)
}

/// A file of the folder: its key (hash, stage) and contents, or why it is
/// refused.
fn load(path: &Path) -> Result<((String, &'static str), File), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let Some((hash, stage, kind)) = key(name, ".dxil") else {
        return Err(
            "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.dxil (or .views, a declaration)".to_owned()
        );
    };
    let mut bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
    let c = Container::parse(&bytes).map_err(|e| format!("its container does not parse ({e})"))?;
    if c.size != bytes.len() {
        return Err(format!("{} bytes, its container {}", bytes.len(), c.size));
    }
    let part = c.part(FourCC::DXIL).ok_or("a container without a DXIL part")?;
    let program = DxilProgram::parse(part.data).map_err(|e| format!("its DXIL part does not parse: {e}"))?;
    if program.kind != kind {
        return Err(format!("a {:?} program, named {stage}", program.kind));
    }
    if c.part(FourCC::RTS0).is_some() {
        return Err("it has a root signature of its own (RTS0); the host's is made from the translation".to_owned());
    }
    let bindings = bindings(&c)?;
    let digest = larp_shader::emit::container_digest(&bytes);
    let digest_set = bytes[4..20] != digest;
    if digest_set {
        bytes[4..20].copy_from_slice(&digest);
    }
    let file = File {
        path: path.to_owned(),
        bytes,
        digest_set,
        bindings,
        views: Vec::new(),
        heap: false,
        interface: None,
        wide: None,
        od: None,
        wave32: None,
        quad: None,
        direct: None,
        direct_constants: Vec::new(),
    };
    Ok(((hash, stage), file))
}

/// The resources a container binds by register (`PSV0`: the runtime
/// info's size and the info, the resource count, the record size, the
/// records, each starting type, space, lower and upper register, from
/// version 1 (24-byte records) then the resource kind and flags).
fn bindings(c: &Container) -> Result<Vec<Binding>, String> {
    let psv = c.part(FourCC::PSV0).ok_or("no PSV0 part: its bindings cannot be checked")?.data;
    let word = |at: usize| {
        psv.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
            .ok_or_else(|| "a PSV0 part cut short".to_owned())
    };
    let info = word(0)? as usize;
    let count = word(4 + info)? as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let stride = word(8 + info)? as usize;
    if stride < 16 {
        return Err(format!("PSV0 resource records of {stride} bytes"));
    }
    (0..count)
        .map(|i| {
            let at = 12 + info + i * stride;
            Ok(Binding {
                kind: word(at)?,
                space: word(at + 4)?,
                lower: word(at + 8)?,
                upper: word(at + 12)?,
                structure: stride >= 24 && word(at + 16)? == KIND_STRUCTURE,
            })
        })
        .collect()
}

/// Whether the host's root signature declares register `register` of
/// binding `b`'s kind for a stage translated as `host`
/// (`pipeline::host::HostPipeline::new`): user data as root constants at
/// `b0 space0`, root views at `b/t/u<root parameter> space1` (SRVs and UAVs
/// are raw views or, the layer's own, root descriptors), immediate samplers
/// at `s<n> space0`. A structure binds only at a host structure's slot
/// (`t<SLOT_RTAS + k>`), and nothing else does.
fn declared(host: &HostShader, b: &Binding, register: u32) -> bool {
    let root = |slots: &[u8]| b.space == ROOT_CBV_SPACE && u8::try_from(register).is_ok_and(|r| slots.contains(&r));
    match b.kind {
        2 => {
            (b.space == USER_DATA_SPACE && register == 0 && host.user_data_dwords() > 0) || root(&host.root_cbvs)
        }
        4 => root(&host.root_srvs) && u8::try_from(register).is_ok_and(is_rtas_slot) == b.structure,
        7 => root(&host.root_uavs),
        1 => b.space == SAMPLER_SPACE && (register as usize) < host.static_samplers.len(),
        _ => false,
    }
}

/// What the host declares for a stage translated as `host`, for the log.
fn interface(host: &HostShader) -> String {
    let slots = |s: &[u8]| s.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let user = host
        .user_data
        .iter()
        .map(|u| format!("{}:{}/{:?}/{}", u.index, u.slot, u.root, u.dword))
        .collect::<Vec<_>>()
        .join(" ");
    let (structures, raw): (Vec<u8>, Vec<u8>) = host.root_srvs.iter().partition(|&&s| is_rtas_slot(s));
    format!(
        "user data b0 space0 {} dwords [dword:root parameter/type/dword {user}]; root CBVs b space1 [{}]; raw SRVs t \
         space1 [{}]; structures t space1 [{}]; raw UAVs u space1 [{}]; immediate samplers s0..s{} space0",
        host.user_data_dwords(),
        slots(&host.root_cbvs),
        slots(&raw),
        slots(&structures),
        slots(&host.root_uavs),
        host.static_samplers.len() as i64 - 1,
    )
}

/// The declared structure views, for the log: `t<slot>=<root parameter>/<dword>`, and
/// `+positions` for one declared with them.
fn views_text(views: &[View]) -> String {
    if views.is_empty() {
        return "none declared".to_owned();
    }
    let positions = |v: &View| {
        if v.positions {
            format!("+positions(u{},u{})", crate::rt::SLOT_INSTANCES + v.k, crate::rt::SLOT_POOL)
        } else {
            String::new()
        }
    };
    views
        .iter()
        .map(|v| format!("t{}={}/{}{}", SLOT_RTAS + v.k, v.slot, v.dword, positions(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a container binds the positions' pool (`u<SLOT_POOL> space1`).
fn reads_positions(file: &File) -> bool {
    file.bindings.iter().any(|b| {
        b.kind == 7 && b.space == ROOT_CBV_SPACE && (b.lower..=b.upper).contains(&u32::from(crate::rt::SLOT_POOL))
    })
}

/// vkd3d-proton's hash of a shader (`vkd3d_shader_hash`, FNV-1 over the
/// bytes): the name of its dumps (`VKD3D_SHADER_DUMP_PATH`).
fn fnv1(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| h.wrapping_mul(0x0000_0100_0000_01b3) ^ u64::from(b))
}

/// `host` with the structure views `views` declared as the translation of a
/// substituted walk declares them (`emit::sites`): root SRV `SLOT_RTAS + k`,
/// and a user-data dword of kind `USER_RTAS + k` naming the view's table and
/// dword, at the first dword after the translation's last (so the root
/// constants, `user_data_dwords`, cover it). A view the translation already
/// declares must be declared at the same place; why not otherwise.
fn with_views(host: &HostShader, views: &[View]) -> Result<HostShader, String> {
    let mut with = host.clone();
    for v in views {
        let root = RootType::Other(USER_RTAS + u32::from(v.k));
        if let Some(u) = host.user_data.iter().find(|u| u.root == root) {
            if (u.slot, u.dword) != (v.slot, v.dword) {
                return Err(format!(
                    "it declares structure view {} at root parameter {} dword {}, the translation at root parameter {} \
                     dword {}",
                    v.k, v.slot, v.dword, u.slot, u.dword
                ));
            }
        } else {
            let index = with.user_data.iter().map(|u| u.index + 1).max().unwrap_or(0);
            with.user_data.push(UserData { index, slot: v.slot, root, dword: v.dword });
        }
        let slot = SLOT_RTAS + v.k;
        if !with.root_srvs.contains(&slot) {
            with.root_srvs.push(slot);
        }
        if v.positions {
            for slot in [crate::rt::SLOT_INSTANCES + v.k, crate::rt::SLOT_POOL, SLOT_RT_COUNTS] {
                if !with.root_uavs.contains(&slot) {
                    with.root_uavs.push(slot);
                }
            }
        }
    }
    Ok(with)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NvidiaShadowPolicy {
    UseO3,
    UseOd,
    SkipByOverride,
    SkipMissingOd,
}

/// DXIL byte-size ceiling below which the refactored structured `-O3`
/// replacement for `191ecaed66eea3b1` (`CS_ShadowRenderTiledCascades`) avoids
/// NVIDIA Blackwell 616-620 `ptxas` OOM (#249/#230/#520/#750). The legacy flat
/// `-O3` DXIL is ~173 KB (~5,182 PHIs) and triggers `ptxas` OOM, whereas the
/// structured `-O3` DXIL is ~41 KB (~269 PHIs) and compiles cleanly in ~244 ms /
/// ~96 MB RAM. Any replacement larger than this ceiling keeps the `-Od` / skip
/// safety fallback.
const STRUCTURED_O3_MAX_BYTES: usize = 80_000;

/// Selects how `191ecaed66eea3b1` (`CS_ShadowRenderTiledCascades`) is loaded:
/// - Only NVIDIA Blackwell (`RTX 50xx`) on `616.00..621.00` triggers `ptxas` OOM
///   (#249/#230/#520/#750) on large flat `-O3` packs (`o3_bytes > STRUCTURED_O3_MAX_BYTES`);
///   those automatically select the `-Od` sidecar (falling back to `SkipMissingOd`
///   if `nvidia-od/` is absent).
/// - Compact structured `-O3` replacements (`o3_bytes <= STRUCTURED_O3_MAX_BYTES`)
///   compile cleanly on Blackwell 616-620 without OOM and are used directly (`UseO3`).
/// - Ada/Ampere/Turing (`#1201`) keep the `-O3` replacement so blocky shadows do not regress.
/// - `LARP_NVIDIA_SHADOW_REPLACE` overrides: `1`/`o3`/`on`, `od`, or `0`/`off`/`skip`.
fn nvidia_shadow_policy(
    hash: &str,
    stage: &str,
    env_override: Option<&str>,
    driver_version: Option<u32>,
    is_blackwell: bool,
    has_od: bool,
    o3_bytes: usize,
) -> NvidiaShadowPolicy {
    if stage != "compute" || hash != "191ecaed66eea3b1" {
        return NvidiaShadowPolicy::UseO3;
    }
    match env_override.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "o3" | "on") => return NvidiaShadowPolicy::UseO3,
        Some("od") => {
            return if has_od {
                NvidiaShadowPolicy::UseOd
            } else {
                NvidiaShadowPolicy::UseO3
            };
        }
        Some("0" | "off" | "skip") => return NvidiaShadowPolicy::SkipByOverride,
        _ => {}
    }
    if is_blackwell && driver_version.is_some_and(|v| (61600..62100).contains(&v)) {
        if o3_bytes <= STRUCTURED_O3_MAX_BYTES {
            return NvidiaShadowPolicy::UseO3;
        }
        return if has_od {
            NvidiaShadowPolicy::UseOd
        } else {
            NvidiaShadowPolicy::SkipMissingOd
        };
    }
    NvidiaShadowPolicy::UseO3
}

/// Reads NVIDIA driver/Blackwell metadata only if the host D3D12 device is
/// already initialized. Offline `off-record translate` runs without a host device and
/// must not lazily initialize D3D12 here, because host creation mutates the
/// process-wide `HOST_MAX_WAVE` mid-run (#3238).
fn initialized_nvidia_shadow_info<T>(
    cell: &std::sync::OnceLock<Option<T>>,
    inspect: impl FnOnce(&T) -> (Option<u32>, bool),
) -> (Option<u32>, bool) {
    match crate::host::initialized(cell) {
        Some(host) => inspect(host),
        None => (None, false),
    }
}

/// Puts the replacement for program `hash` of `stage`, if the folder has a
/// usable one, in place of `host`'s code, with the structure views it
/// declares added to the interface. The file's path when it did.
///
/// With `lists` the plain form, which reads every table constant view through the lists; without
/// it the [`DIRECT`] form where the folder has one for the program and it fits (not AMD's pinned
/// form, which has none).
pub fn apply(hash: &str, stage: &str, host: &mut HostShader, lists: bool) -> Option<&'static Path> {
    let base = entry(hash, stage)?;
    let o3_variant = pick_heap_variant(base);
    let od_variant = base.od.as_deref().and_then(pick_heap_variant);
    let env = std::env::var("LARP_NVIDIA_SHADOW_REPLACE").ok();
    let file = if stage == "compute" && hash == "191ecaed66eea3b1" {
        let (ver, blackwell) = initialized_nvidia_shadow_info(crate::host::host_cell(), |h| {
            (h.nvidia_driver_version(), h.is_nvidia_blackwell())
        });
        let o3_bytes = o3_variant.map_or(usize::MAX, |f| f.bytes.len());
        match nvidia_shadow_policy(
            hash,
            stage,
            env.as_deref(),
            ver,
            blackwell,
            od_variant.is_some(),
            o3_bytes,
        ) {
            NvidiaShadowPolicy::SkipByOverride => {
                tracing::warn!(hash, "shader replacement skipped by LARP_NVIDIA_SHADOW_REPLACE override");
                return None;
            }
            NvidiaShadowPolicy::SkipMissingOd => {
                if let Some(version) = ver {
                    tracing::warn!(
                        hash,
                        driver = format_args!("{}.{:02}", version / 100, version % 100),
                        "shader replacement skipped on NVIDIA Blackwell 616-620 driver (nvidia-od sidecar missing; set LARP_NVIDIA_SHADOW_REPLACE=1 to force)"
                    );
                } else {
                    tracing::warn!(hash, "shader replacement skipped (nvidia-od sidecar missing)");
                }
                return None;
            }
            NvidiaShadowPolicy::UseOd => {
                let driver = ver.map_or_else(|| "override".to_owned(), |v| format!("{}.{:02}", v / 100, v % 100));
                tracing::info!(
                    hash,
                    driver = %driver,
                    "shader replacement using -Od variant for 191ecaed66eea3b1 on NVIDIA Blackwell 616-620 driver to avoid compiler OOM (#249) while keeping shadow fixes (#1201/#1215)"
                );
                od_variant?
            }
            NvidiaShadowPolicy::UseO3 => {
                if env
                    .as_deref()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("od"))
                    && od_variant.is_none()
                {
                    tracing::warn!(
                        hash,
                        stage,
                        "LARP_NVIDIA_SHADOW_REPLACE=od requested, but nvidia-od variant is missing; falling back to default replacement"
                    );
                } else if blackwell
                    && ver.is_some_and(|v| (61600..62100).contains(&v))
                    && o3_bytes <= STRUCTURED_O3_MAX_BYTES
                {
                    let driver = ver.map_or_else(
                        || "unknown".to_owned(),
                        |v| format!("{}.{:02}", v / 100, v % 100),
                    );
                    tracing::info!(
                        hash,
                        driver = %driver,
                        o3_bytes,
                        max_bytes = STRUCTURED_O3_MAX_BYTES,
                        "shader replacement using compact structured -O3 variant directly on NVIDIA Blackwell 616-620 driver"
                    );
                }
                o3_variant?
            }
        }
    } else {
        o3_variant?
    };
    // Its direct form, with the views its `.direct` file names on root SRVs of their own.
    // (the form of the file chosen above: the plain one's or its wide one's; none of the others')
    let direct_form = if lists || !replace_direct() {
        None
    } else if std::ptr::eq(file, base) {
        base.direct.as_deref()
    } else if base.wide.as_deref().is_some_and(|w| std::ptr::eq(file, w)) {
        base.direct.as_deref().and_then(|d| d.wide.as_deref())
    } else {
        None
    };
    let direct = direct_form
        .and_then(|d| match with_views(host, &d.views).and_then(|with| with_direct(&with, &d.direct_constants, stage)) {
            Ok(with) => Some((d, with)),
            Err(why) => {
                tracing::warn!(hash, stage, file = %d.path.display(), "direct constants form not used: {why}; the plain form is");
                None
            }
        });
    let (file, with) = match direct {
        Some((d, with)) => (d, Ok(with)),
        None => (file, with_views(host, &file.views)),
    };
    let with = match with {
        Ok(with) => with,
        Err(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(
                hash,
                stage,
                file = %file.path.display(),
                "shader replacement refused: {why}; the translation is used"
            );
            return None;
        }
    };
    let undeclared = file.bindings.iter().find_map(|b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        (unbounded || (b.lower..=b.upper).any(|r| !declared(&with, b, r))).then_some(b)
    });
    if let Some(b) = undeclared {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: it binds {b}, which the host does not declare for this program (it \
             declares: {}); the translation is used",
            interface(&with)
        );
        return None;
    }
    *host = with;
    host.dxil = file.bytes.clone();
    // The replacement's own code says how it reads its views: no place is
    // shown an unsigned twin for it (`crate::halves`).
    host.half_views.clear();
    host.half_accesses = 0;
    // And it takes every entry of its tables as a view's slot alone: none
    // is named by its bytes' place for it
    // (`larp_shader::emit::BYTES_IN_HEAP`).
    host.slot_views = host
        .user_data
        .iter()
        .filter(|u| u.root == RootType::Table)
        .map(|u| (u.slot, larp_shader::emit::EVERY_ENTRY))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // (nor are the translation's meetings its)
    host.lds_meetings = [0; 2];
    host.waves = [0; 2];
    REPLACED.fetch_add(1, Relaxed);
    if file.heap {
        let mut heap = HEAP.lock().unwrap_or_else(|e| e.into_inner());
        let hash = ReplacementHash::parse(hash).expect("entry validated the replacement hash");
        if !heap.contains(&hash) {
            heap.push(hash);
        }
    }
    tracing::info!(
        hash,
        stage,
        file = %file.path.display(),
        size = file.bytes.len(),
        blake3 = %&blake3::hash(&file.bytes).to_hex()[..16],
        vkd3d_hash = format_args!("{:016x}", fnv1(&file.bytes)),
        digest = if file.digest_set { "set (the file's did not match)" } else { "kept" },
        structure_views = %views_text(&file.views),
        heap_structures = file.heap,
        positions = if reads_positions(file) { "read" } else { "not read" },
        interface = %interface(host),
        "shader replaced"
    );
    Some(&file.path)
}

/// The user-data dword a replacement's quad mask variant reads the draw's
/// quad sample mask from: the first past the dwords of `base`, the
/// interface its replacement was given ([`apply`]), so the variant's source
/// declares one row more and reads that row's first dword
/// (`shaders/replace/README.md`, "Quad mask variants").
pub fn quad_mask_dword(base: &HostShader) -> u32 {
    base.user_data_dwords()
}

/// The quad mask variant of pixel program `hash`, whose replacement in use
/// was given the interface `base` ([`apply`]): its `quad/` file's code with
/// that interface and the quad sample mask in user-data dword
/// [`quad_mask_dword`] (`larp_shader::emit::USER_QUAD_MASK`), which the draw
/// sets. None if the folder has no variant for it or it is refused; its
/// draws with a quad sample mask are then drawn whole.
pub fn apply_quad(hash: &str, stage: &str, base: &HostShader) -> Option<HostShader> {
    let file = entry(hash, stage)?.quad.as_deref().and_then(pick_heap_variant)?;
    match quad_host(base, file) {
        Ok(host) => {
            tracing::info!(
                hash,
                stage,
                file = %file.path.display(),
                size = file.bytes.len(),
                blake3 = %&blake3::hash(&file.bytes).to_hex()[..16],
                quad_mask_dword = quad_mask_dword(base),
                interface = %interface(&host),
                "shader replaced: its quad mask variant"
            );
            Some(host)
        }
        Err(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(
                hash,
                stage,
                file = %file.path.display(),
                "quad mask variant of a shader replacement refused: {why}"
            );
            None
        }
    }
}

/// [`apply_quad`] with the variant's file `file`: `base` with the mask's
/// dword and the file's code, or why not (a binding the host does not
/// declare).
fn quad_host(base: &HostShader, file: &File) -> Result<HostShader, String> {
    let mut host = base.clone();
    host.user_data.push(UserData {
        index: quad_mask_dword(base),
        slot: 0,
        root: RootType::Other(larp_shader::emit::USER_QUAD_MASK),
        dword: 0,
    });
    let undeclared = file.bindings.iter().find(|b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        unbounded || (b.lower..=b.upper).any(|r| !declared(&host, b, r))
    });
    if let Some(b) = undeclared {
        return Err(format!(
            "it binds {b}, which the host does not declare for this program (it declares: {})",
            interface(&host)
        ));
    }
    host.dxil = file.bytes.clone();
    Ok(host)
}

/// Program `hash` of `stage` does not translate: said if the folder has a
/// replacement for it, which then is not used.
pub fn untranslated(hash: &str, stage: &str) {
    let Some(file) = file(hash, stage) else {
        return;
    };
    if file.interface.is_some() {
        // Its interface from the layout was refused: said there.
        return;
    }
    UNTRANSLATED.fetch_add(1, Relaxed);
    tracing::warn!(
        hash,
        stage,
        file = %file.path.display(),
        "shader replacement not used: the program does not translate, and its binding interface comes from the \
         translation"
    );
}

/// For program `hash` of `stage`, which does not translate, the interface
/// its replacement's `.interface` file asks for, if the folder has both: what
/// [`apply`] then puts the replacement in. Made from the console layout
/// `native`, as the translation binds the same parameters:
/// - user data for each `Constants` and `Table` parameter: dword `d` of the
///   parameter at index `user_data + d` (a parameter's ranges share it);
/// - the table lists `t<SLOT_TABLES>` when a table holds views;
/// - root descriptors (`Descriptor` parameters) as root views `b`, `t` or
///   `u<root parameter> space1` by the kind the used-resource list gives (a
///   root UAV gets no bias dword: the replacement reads it from its start);
/// - what the file adds ([`Interface`]).
///
/// A program with a spilled user-data table is refused (its parameters'
/// dwords are not where the layout says), as is a layout parameter of another
/// kind.
pub fn without_translation(hash: &str, stage: &str, native: &NativeProgram) -> Option<HostShader> {
    let file = file(hash, stage)?;
    let f = file.interface.as_ref()?;
    let refuse = |why: String| {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(hash, stage, file = %file.path.display(), "shader replacement refused: {why}");
        None
    };
    if larp_shader::spill::is_spilled(native) {
        return refuse("the program does not translate and has a spilled user-data table".to_owned());
    }
    let mut host = HostShader {
        stage: native.stage,
        dxil: Vec::new(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0; 2],
        waves: [0; 2],
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        direct_constants: Vec::new(),
    };
    for p in &native.layout {
        match p.root {
            RootType::Constants | RootType::Table => {
                for dword in 0..p.sgprs.max(1) {
                    let index = u32::from(p.user_data) + dword;
                    if !host.user_data.iter().any(|u| u.index == index) {
                        host.user_data.push(UserData { index, slot: p.slot, root: p.root, dword });
                    }
                }
            }
            RootType::Descriptor => {
                let kinds: Vec<ResourceType> =
                    native.used.iter().filter(|u| u.slot == p.slot && u.root == p.root).map(|u| u.kind).collect();
                let list = match kinds.first() {
                    Some(ResourceType::Cbv) => &mut host.root_cbvs,
                    Some(ResourceType::Srv) => &mut host.root_srvs,
                    Some(ResourceType::Uav) => &mut host.root_uavs,
                    _ => return refuse(format!("root descriptor parameter {} is read as {kinds:?}", p.slot)),
                };
                if !list.contains(&p.slot) {
                    list.push(p.slot);
                }
            }
            RootType::ImmediateSampler | RootType::ResourceHeap | RootType::SamplerHeap => {}
            RootType::Other(n) => return refuse(format!("a layout parameter of kind {n}")),
        }
    }
    let views_in_tables =
        native.used.iter().any(|u| u.root == RootType::Table && !matches!(u.kind, ResourceType::Sampler));
    if views_in_tables {
        host.root_srvs.push(SLOT_TABLES);
    }
    if f.strides {
        host.root_srvs.push(SLOT_STRIDES);
    }
    // The bytes each raw buffer view of the heap begins early by, as the
    // translation binds them for a program that reads views from tables or
    // the heap.
    if views_in_tables || f.strides {
        host.root_srvs.push(SLOT_SHIFTS);
    }
    if let Some(index) = f.group_base {
        if host.user_data.iter().any(|u| u.index == index) {
            return refuse(format!("user-data dword {index} is the layout's and the group base's"));
        }
        host.user_data.push(UserData { index, slot: 0, root: RootType::Other(USER_GROUP_BASE), dword: 0 });
    }
    for &(words, compare) in &f.samplers {
        let s = StaticSampler::from_words_for(words, compare);
        host.samplers.push(words);
        host.static_samplers.push(s);
    }
    host.user_data.sort_by_key(|u| u.index);
    WITHOUT.fetch_add(1, Relaxed);
    tracing::debug!(
        hash,
        stage,
        file = %file.path.display(),
        interface = %interface(&host),
        "shader replacement: the program does not translate, the replacement's interface is made from the console \
         layout and its .interface file"
    );
    Some(host)
}

/// Whether the replacement in use for program `hash` picks structures from
/// the view heap (its `.views` file's `heap` line).
pub fn heap_structures(hash: &str) -> bool {
    ReplacementHash::parse(hash).is_some_and(|hash| {
        HEAP.lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hash)
    })
}

/// Programs replaced, files refused and files for programs that do not
/// translate (and have no interface of their own), since the start.
pub fn counts() -> [u64; 3] {
    [REPLACED.load(Relaxed), REFUSED.load(Relaxed), UNTRANSLATED.load(Relaxed)]
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let [replaced, refused, untranslated] = counts();
    let without_translation = WITHOUT.load(Relaxed);
    tracing::debug!(
        replaced,
        without_translation,
        refused,
        untranslated,
        "shader replacements since the start: programs replaced, of which without a translation (an interface \
         from the layout), files refused (when the folder was read or at the program's first use), files for \
         programs that do not translate"
    );
}

#[cfg(test)]
mod tests {
    use super::{NvidiaShadowPolicy, nvidia_shadow_policy};

    #[test]
    fn replacement_folder_is_looked_for_beside_the_exe_then_in_both_build_tree_layouts() {
        use std::path::Path;
        let repo = Path::new("repo");
        let target = repo.join("target");
        // `cargo build --release -p larp`: target\release\off-record.exe, and build.rs
        // writes target\shader-replace, one level up.
        let plain = target.join("release");
        assert_eq!(super::candidates(&plain), vec![plain.join("shader-replace"), target.join("shader-replace")]);
        // A release exe in a player's folder: only beside it, never a `shader-replace`
        // further up the drive (Darner f98c0f45). The play copy's layout: bin\off-record.exe
        // beside bin\shader-replace.
        let game = Path::new("drive").join("games").join("title");
        assert_eq!(super::candidates(&game), vec![game.join("shader-replace")]);
        let bin = Path::new("Downloads").join("larp").join("bin");
        assert_eq!(super::candidates(&bin), vec![bin.join("shader-replace")]);
        // `--target x86_64-pc-windows-msvc`: target\<target>\release\off-record.exe,
        // two levels up, as before, and not target\<target>\shader-replace,
        // which the build never writes.
        let explicit = target.join("x86_64-pc-windows-msvc").join("release");
        assert_eq!(super::candidates(&explicit), vec![explicit.join("shader-replace"), target.join("shader-replace")]);
    }

    #[test]
    fn a_stale_target_triple_shader_replace_does_not_win_over_the_build_output() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let repo = std::env::temp_dir().join(format!("larp-shader-replace-order-{}-{unique}", std::process::id()));
        let triple = repo.join("target").join("x86_64-pc-windows-msvc");
        let built = repo.join("target").join("shader-replace");
        std::fs::create_dir_all(triple.join("shader-replace")).unwrap();
        std::fs::create_dir_all(triple.join("release")).unwrap();
        std::fs::create_dir_all(&built).unwrap();
        let found = super::first_folder(&super::candidates(&triple.join("release")));
        std::fs::remove_dir_all(&repo).unwrap();
        assert_eq!(found, Some(built));
    }

    /// An empty folder beside the exe does not win over one that holds replacements, but when
    /// none holds any the first that exists is still taken (Darner dcbbec68).
    #[test]
    fn an_empty_shader_replace_beside_the_exe_does_not_win() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let repo = std::env::temp_dir().join(format!("larp-shader-replace-empty-{}-{unique}", std::process::id()));
        let release = repo.join("target").join("release");
        let beside = release.join("shader-replace");
        let built = repo.join("target").join("shader-replace");
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::create_dir_all(&built).unwrap();
        let looked = super::candidates(&release);
        let both_empty = super::first_folder(&looked);
        std::fs::write(built.join("191ecaed66eea3b1.compute.dxil"), b"x").unwrap();
        let built_full = super::first_folder(&looked);
        std::fs::write(beside.join("002e93a6cc2aa355.pixel.DXIL"), b"x").unwrap();
        let both_full = super::first_folder(&looked);
        let beside_holds = super::holds_replacements(&beside);
        std::fs::remove_dir_all(&repo).unwrap();
        assert_eq!(both_empty, Some(beside.clone()));
        assert_eq!(built_full, Some(built));
        assert_eq!(both_full, Some(beside));
        assert!(beside_holds);
    }

    #[test]
    fn the_sets_that_lose_or_are_never_searched_are_named_and_the_taken_one_is_not() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("larp-shader-replace-others-{}-{unique}", std::process::id()));
        let repo = root.join("repo");
        let package_bin = root.join("Larp").join("bin");
        let packaged = package_bin.join("shader-replace");
        let sibling = root.join("Larp").join("shader-replace");
        let built = repo.join("target").join("shader-replace");
        std::fs::create_dir_all(&packaged).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(&built).unwrap();
        std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
        let looked = vec![packaged.clone(), sibling.clone()];
        // Started from the checkout: its build output is named although the
        // search path never reached it, and the candidates after `taken` too.
        let from_checkout = super::other_sets(&packaged, &looked, Some(&repo));
        // Started from a package: nothing of the checkout is named.
        let from_package = super::other_sets(&packaged, &looked, Some(&package_bin));
        // A build output that is already a candidate is not named twice.
        let candidate_copy = super::other_sets(&packaged, &looked, Some(&repo));
        let deduplicated = super::other_sets(&built, &[packaged.clone(), built.clone()], Some(&repo));
        // Every set is the taken one: nothing to say.
        let alone = super::other_sets(&packaged, std::slice::from_ref(&packaged), None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(from_checkout, vec![sibling.clone(), built.clone()]);
        assert_eq!(from_package, vec![sibling.clone()]);
        assert_eq!(candidate_copy, from_checkout);
        assert_eq!(deduplicated, vec![packaged]);
        assert!(alone.is_empty());
    }

    #[test]
    fn no_set_that_exists_is_reported_as_none() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("larp-shader-replace-none-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let looked = vec![root.join("bin").join("shader-replace"), root.join("target").join("shader-replace")];
        let taken = super::first_folder(&looked);
        let others = super::other_sets(&root, &looked, Some(&root));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(taken, None);
        assert!(others.is_empty());
    }

    #[test]
    fn replacement_hash_uses_inline_u64_and_preserves_filename_format() {
        assert_eq!(
            std::mem::size_of::<super::ReplacementHash>(),
            std::mem::size_of::<u64>()
        );
        let hash = super::ReplacementHash::parse("191ecaed66eea3b1").unwrap();
        assert_eq!(hash.0, 0x191ecaed66eea3b1);

        assert!(super::ReplacementHash::parse("191ECAED66EEA3B1").is_none());
        assert!(super::ReplacementHash::parse("191ecaed66eea3").is_none());
        assert!(super::ReplacementHash::parse("191ecaed66eea3bZ").is_none());
        let (parsed, stage, _) = super::key("191ecaed66eea3b1.compute.dxil", ".dxil").unwrap();
        assert_eq!(super::ReplacementHash::parse(&parsed), Some(hash));
        assert_eq!(stage, "compute");
        assert!(super::key("191ECAED66EEA3B1.compute.dxil", ".dxil").is_none());
    }

    #[test]
    fn nvidia_shadow_policy_scopes_oom_workaround_to_blackwell_and_selects_od() {
        const H: &str = "191ecaed66eea3b1";
        const LEGACY_O3: usize = 173_496;
        const COMPACT_O3: usize = 40_712;
        assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(61742), false, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(61692), false, false, LEGACY_O3), NvidiaShadowPolicy::UseO3);

        // Legacy large flat -O3 keeps the Blackwell 616-620 -Od / skip safety fallback.
        for drv in [61656, 61664, 61692, 61714] {
            assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, LEGACY_O3), NvidiaShadowPolicy::UseOd);
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, LEGACY_O3),
                NvidiaShadowPolicy::SkipMissingOd
            );
            // Compact structured -O3 avoids ptxas OOM and runs directly on Blackwell 616-620.
            assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, COMPACT_O3), NvidiaShadowPolicy::UseO3);
            assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, COMPACT_O3), NvidiaShadowPolicy::UseO3);
        }

        assert_eq!(nvidia_shadow_policy(H, "compute", None, Some(62147), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", None, None, true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);

        assert_eq!(nvidia_shadow_policy(H, "compute", Some("1"), Some(61664), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("o3"), Some(61664), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("od"), Some(61742), false, true, COMPACT_O3), NvidiaShadowPolicy::UseOd);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("od"), Some(61742), false, false, COMPACT_O3), NvidiaShadowPolicy::UseO3);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("0"), Some(61742), false, true, COMPACT_O3), NvidiaShadowPolicy::SkipByOverride);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("off"), Some(62147), true, true, COMPACT_O3), NvidiaShadowPolicy::SkipByOverride);
        assert_eq!(nvidia_shadow_policy(H, "compute", Some("0"), Some(62147), true, true, COMPACT_O3), NvidiaShadowPolicy::SkipByOverride);
        assert_eq!(nvidia_shadow_policy("07c93bfb77fecebb", "compute", Some("0"), Some(61664), true, true, LEGACY_O3), NvidiaShadowPolicy::UseO3);
    }

    #[test]
    fn nvidia_shadow_info_skips_uninitialized_host_without_creating_device() {
        use std::sync::OnceLock;
        const H: &str = "191ecaed66eea3b1";

        let uninitialized: OnceLock<Option<(Option<u32>, bool)>> = OnceLock::new();
        let mut called = false;
        let (ver, blackwell) = super::initialized_nvidia_shadow_info(&uninitialized, |&(v, b)| {
            called = true;
            (v, b)
        });
        assert!(!called);
        assert!(uninitialized.get().is_none());
        assert_eq!((ver, blackwell), (None, false));
        const LEGACY_O3: usize = 173_496;
        const COMPACT_O3: usize = 40_712;
        assert_eq!(
            nvidia_shadow_policy(H, "compute", None, ver, blackwell, true, LEGACY_O3),
            NvidiaShadowPolicy::UseO3
        );
        assert_eq!(
            nvidia_shadow_policy(H, "compute", Some("od"), ver, blackwell, true, COMPACT_O3),
            NvidiaShadowPolicy::UseOd
        );

        let initialized: OnceLock<Option<(Option<u32>, bool)>> = OnceLock::new();
        let _ = initialized.set(Some((Some(61714), true)));
        let (ver, blackwell) = super::initialized_nvidia_shadow_info(&initialized, |&(v, b)| (v, b));
        assert_eq!((ver, blackwell), (Some(61714), true));
        assert_eq!(
            nvidia_shadow_policy(H, "compute", None, ver, blackwell, true, LEGACY_O3),
            NvidiaShadowPolicy::UseOd
        );
        assert_eq!(
            nvidia_shadow_policy(H, "compute", None, ver, blackwell, true, COMPACT_O3),
            NvidiaShadowPolicy::UseO3
        );
    }

    #[test]
    fn compact_structured_o3_bypasses_blackwell_od_fallback_at_ceiling() {
        const H: &str = "191ecaed66eea3b1";
        let at_ceiling = super::STRUCTURED_O3_MAX_BYTES;
        let above_ceiling = at_ceiling + 1;

        for drv in [61600, 61664, 61714, 62099] {
            // Compact structured -O3 (<= STRUCTURED_O3_MAX_BYTES) runs directly on Blackwell 616-620,
            // even when no -Od sidecar is present.
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, at_ceiling),
                NvidiaShadowPolicy::UseO3
            );
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, at_ceiling),
                NvidiaShadowPolicy::UseO3
            );
            // Any pack above the ceiling keeps the -Od / skip safety guard against ptxas OOM.
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, true, above_ceiling),
                NvidiaShadowPolicy::UseOd
            );
            assert_eq!(
                nvidia_shadow_policy(H, "compute", None, Some(drv), true, false, above_ceiling),
                NvidiaShadowPolicy::SkipMissingOd
            );
            // Explicit user overrides remain honored for compact packs too.
            assert_eq!(
                nvidia_shadow_policy(H, "compute", Some("od"), Some(drv), true, true, at_ceiling),
                NvidiaShadowPolicy::UseOd
            );
            assert_eq!(
                nvidia_shadow_policy(H, "compute", Some("0"), Some(drv), true, true, at_ceiling),
                NvidiaShadowPolicy::SkipByOverride
            );
        }
    }
}

#[cfg(test)]
mod env_tests {
    use super::{named_folder, off_value, parse_skip};
    use std::ffi::OsStr;
    use std::path::PathBuf;

    #[test]
    fn programs_to_leave_out_are_named_by_their_hashes() {
        assert!(parse_skip("").is_empty());
        assert_eq!(parse_skip("2fe078146e7045ff"), ["2fe078146e7045ff"]);
        assert_eq!(parse_skip(" 2FE078146E7045FF, bad01f53f53248e5 ;x, 12"), ["2fe078146e7045ff", "bad01f53f53248e5"], "what is no hash is left out");
    }

    #[test]
    fn the_off_values_are_read_whatever_their_case_and_spaces() {
        for v in ["0", "off", "none", "OFF", "Off", " None ", "0 "] {
            assert!(off_value(v), "{v:?} turns the replacements off");
        }
        for v in ["1", r"D:\shaders", "offline"] {
            assert!(!off_value(v), "{v:?} is not an off value");
        }
    }

    #[test]
    fn a_named_folder_is_taken_without_the_spaces_around_it() {
        // `set LARP_SHADER_REPLACE=D:\x && larp ...` in cmd keeps the space
        // before `&&`; Windows names never end in a space.
        assert_eq!(named_folder(OsStr::new(r"D:\larp\shader-replace ")), Some(PathBuf::from(r"D:\larp\shader-replace")));
        assert_eq!(named_folder(OsStr::new(r"D:\larp\shader-replace")), Some(PathBuf::from(r"D:\larp\shader-replace")));
        // Only spaces: as if unset, the default folders are looked for.
        assert_eq!(named_folder(OsStr::new("  ")), None);
    }
}

#[cfg(test)]
mod rr_tests {
    use super::{HashMap, RR, attach_variants, load};
    use std::path::Path;

    /// The lighting history `34fb51b8a0312e82` has a form for Ray Reconstruction, in both heap
    /// sizes, that binds what the default does; only `LARP_RR=1` takes it. Needs the program's
    /// build (`apps/larp/build.rs`) to have run.
    #[test]
    fn ray_reconstruction_takes_the_history_that_leaves_rays_out() {
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
        let name = "34fb51b8a0312e82.compute.dxil";
        assert!(built.join(RR).join(name).is_file(), "build the program first");
        let taken = |rr: bool| {
            let (key, file) = load(&built.join(name)).expect("the default loads");
            let mut files = HashMap::from([(key, file)]);
            let mut refused = 0;
            attach_variants(&built, &mut files, &mut refused, rr);
            assert_eq!(refused, 0);
            files.into_values().next().expect("one file")
        };
        let bytes = |dir: &Path| load(&dir.join(name)).expect("it loads").1.bytes;
        let (plain, history) = (taken(false), taken(true));
        assert_eq!(plain.bytes, bytes(&built));
        assert_eq!(history.bytes, bytes(&built.join(RR)));
        assert_ne!(plain.bytes, history.bytes);
        assert_eq!(history.wide.as_ref().expect("a wide form").bytes, bytes(&built.join(RR).join("heap-2097152")));
        let shown = |f: &super::File| f.bindings.iter().map(|b| b.to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&plain), shown(&history), "the same interface");
    }
}

#[cfg(test)]
mod quad_tests {
    use super::{HostShader, QUAD, RootType, UserData, load, quad_host, quad_mask_dword};
    use std::path::Path;

    /// The live interface of `47ec43235084505f` and `b0e293b1b8fa5a77` (log
    /// 12-16): user data dwords 8 9 10 14 17, raw SRVs t252 t253 in space1,
    /// two immediate samplers.
    fn deferred_lighting_interface() -> HostShader {
        let user = |index, slot, root, dword| UserData { index, slot, root, dword };
        let sampler = larp_shader::emit::StaticSampler::from_words([0; 4]);
        HostShader {
            stage: larp_shader::HwStage::Ps,
            dxil: Vec::new(),
            user_data: vec![
                user(8, 0, RootType::Table, 0),
                user(9, 1, RootType::Table, 0),
                user(10, 2, RootType::Table, 0),
                user(14, 4, RootType::Constants, 1),
                user(17, 0, RootType::Other(larp_shader::emit::USER_ZERO), 0),
            ],
            samplers: vec![[0; 4]; 2],
            static_samplers: vec![sampler; 2],
            root_cbvs: Vec::new(),
            root_srvs: vec![252, 253],
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0; 2],
            waves: [0; 2],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
            direct_constants: Vec::new(),
        }
    }

    /// A replaced program's interface with a direct form's views: root SRVs of their own beside the
    /// lists', the views named as a translation names its own; refused for a table the program has
    /// not, and past the stage's share of the root signature.
    #[test]
    fn a_direct_form_adds_its_views_to_the_lists_interface() {
        use larp_shader::emit::{DIRECT_BUDGET_GRAPHICS, DirectConstant, SLOT_DIRECT_BASE};
        let host = deferred_lighting_interface();
        let d = |k: u8, table_param, entry| DirectConstant { root_slot: SLOT_DIRECT_BASE + k, table_param, entry, end: 64 };
        let with = super::with_direct(&host, &[d(0, 1, 28), d(1, 0, 123)], "compute").unwrap();
        assert_eq!(with.root_srvs, [252, 253, SLOT_DIRECT_BASE, SLOT_DIRECT_BASE + 1]);
        assert_eq!(with.direct_constants, [d(0, 1, 28), d(1, 0, 123)]);
        assert_eq!(with.root_dwords_bound(), host.root_dwords_bound() + 4);
        assert!(super::with_direct(&host, &[d(0, 3, 1)], "compute").is_err(), "no table at root parameter 3");
        let many: Vec<_> = (0..16).map(|k| d(k, 0, u32::from(k))).collect();
        assert!(host.root_dwords_bound() + 32 > DIRECT_BUDGET_GRAPHICS);
        assert!(super::with_direct(&host, &many, "pixel").is_err(), "past a pixel stage's share");
        assert!(super::with_direct(&host, &many, "compute").is_ok());
    }

    /// The quad mask variants the build makes of the two deferred lighting
    /// replacements bind what the host declares, with the mask in dword 20
    /// (the source's `ud_raw[5].x`), and differ from the plain files. Needs
    /// the program's build (`apps/larp/build.rs`) to have run.
    #[test]
    fn the_quad_mask_variants_take_the_mask_past_the_interface() {
        let base = deferred_lighting_interface();
        assert_eq!(base.user_data_dwords(), 20);
        assert_eq!(quad_mask_dword(&base), 20);
        let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
        for name in ["47ec43235084505f.pixel.dxil", "b0e293b1b8fa5a77.pixel.dxil"] {
            for dir in [built.join(QUAD), built.join(QUAD).join("heap-2097152")] {
                let path = dir.join(name);
                assert!(path.is_file(), "{} (build the program first)", path.display());
                let (_, file) = load(&path).expect("the variant loads");
                let host = quad_host(&base, &file).expect("the variant binds what the host declares");
                assert_eq!(host.user_data_dwords(), 24);
                let mask = host.user_data.last().expect("the mask's dword");
                assert_eq!((mask.index, mask.root), (20, RootType::Other(larp_shader::emit::USER_QUAD_MASK)));
                assert_eq!(host.dxil, file.bytes);
            }
            let (_, plain) = load(&built.join(name)).expect("the replacement loads");
            let (_, quad) = load(&built.join(QUAD).join(name)).expect("the variant loads");
            assert_ne!(plain.bytes, quad.bytes);
        }
    }
}

#[cfg(test)]
mod sun_rays_tests {
    use super::{attach_variants_for, load};
    use crate::sun_rays::SunRays;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    /// The twenty RTShadowTrace32HQ / RTShadowTrace32TemporalHQ programs.
    const SUN: [&str; 20] = [
        "1250dc0656b3c091", "221925bf9ed4e06e", "22f3f0f74693bff9", "43ce3255529b200a", "534b3645dd344ab2",
        "693d1d787d4a22eb", "7ec122fc9eedf367", "813783478ebb80e6", "881646f629ed5b13", "9701445db7a7e2f9",
        "9ad3577822ed8af2", "a41f0b553a07e79d", "a96bb7e19625fc8d", "b1e1f8b58b12a8bb", "c2d3fdeffa839418",
        "d50c03da6d935d87", "e9c39e7efe3c508d", "f656e96a62bb116b", "fb515ca95d694c18", "ffd9788ba9fec033",
    ];

    fn built() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace")
    }

    /// The folder's own files of the sun's programs and of one that is not the sun's, as `read` loads them.
    fn base() -> HashMap<(String, &'static str), super::File> {
        SUN.iter()
            .copied()
            .chain(["191ecaed66eea3b1"])
            .map(|hash| {
                let path = built().join(format!("{hash}.compute.dxil"));
                assert!(path.is_file(), "{} (build the program first)", path.display());
                load(&path).expect("the replacement loads")
            })
            .collect()
    }

    /// What a container binds, in order.
    fn bound(file: &super::File) -> Vec<(u32, u32, u32, u32, bool)> {
        let mut all: Vec<_> = file.bindings.iter().map(|b| (b.kind, b.space, b.lower, b.upper, b.structure)).collect();
        all.sort();
        all
    }

    /// The build makes every sun program for one and two rays, in every form the four-ray
    /// program has (the 2M-slot heap, waves of 32, both); each differs from the four-ray file
    /// and from the other count's, and binds nothing the four-ray file does not, so the
    /// interface the host makes for one fits the others. Needs the program's build
    /// (`apps/larp/build.rs`) to have run.
    #[test]
    fn every_sun_program_is_built_for_one_and_two_rays_and_fits_the_interface() {
        let four = base();
        for hash in SUN {
            let name = format!("{hash}.compute.dxil");
            let own = &four[&(hash.to_owned(), "compute")];
            let mut counts = Vec::new();
            for rays in [SunRays::One, SunRays::Two] {
                let sub = built().join(rays.folder().expect("a folder of its own"));
                for (form, plain) in [
                    (sub.clone(), built()),
                    (sub.join("heap-2097152"), built().join("heap-2097152")),
                    (sub.join("wave32"), built().join("wave32")),
                    (sub.join("wave32").join("heap-2097152"), built().join("wave32").join("heap-2097152")),
                ] {
                    assert_eq!(form.join(&name).is_file(), plain.join(&name).is_file(), "{}", form.join(&name).display());
                    if !plain.join(&name).is_file() {
                        continue;
                    }
                    let (_, file) = load(&form.join(&name)).expect("the variant loads");
                    let (_, plain) = load(&plain.join(&name)).expect("the four-ray form loads");
                    assert_ne!(file.bytes, plain.bytes, "{}", form.join(&name).display());
                    let allowed = bound(&plain);
                    for binding in bound(&file) {
                        assert!(allowed.contains(&binding), "{}: binds {binding:?}", form.join(&name).display());
                    }
                }
                let (_, file) = load(&sub.join(&name)).expect("the variant loads");
                assert!(file.bytes.len() < own.bytes.len(), "{hash}: fewer rays, less code");
                counts.push(file.bytes);
            }
            assert_ne!(counts[0], counts[1]);
            assert!(counts[0].len() < counts[1].len(), "{hash}: one ray is the least code");
        }
    }

    /// A count takes its files in place of the sun's programs and of nothing else; four takes
    /// the folder's own.
    #[test]
    fn a_count_replaces_the_sun_programs_only() {
        let four = base();
        for rays in [SunRays::One, SunRays::Two, SunRays::Four] {
            let mut files = base();
            let mut refused = 0;
            attach_variants_for(&built(), &mut files, &mut refused, false, rays);
            assert_eq!(refused, 0);
            for ((hash, stage), file) in &files {
                let own = &four[&(hash.clone(), *stage)];
                let sun = SUN.contains(&hash.as_str());
                let folder = file.path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
                match rays.folder().filter(|_| sun) {
                    Some(sub) => {
                        assert_eq!(folder, sub, "{hash}");
                        assert_ne!(file.bytes, own.bytes, "{hash}");
                        assert!(file.wide.is_some(), "{hash}: its wide form");
                        // (the sun's programs declare their wave size, so the build pins none of them)
                        let pinned = built().join("wave32").join(format!("{hash}.compute.dxil")).is_file();
                        assert_eq!(file.wave32.is_some(), pinned, "{hash}: its wave32 form, where the plain file has one");
                        assert_eq!(file.views.len(), own.views.len());
                    }
                    None => assert_eq!(file.bytes, own.bytes, "{hash}"),
                }
            }
        }
    }

    /// A folder of a build before the counts has no `sun-rays-<n>`: the four-ray files stay.
    #[test]
    fn a_folder_without_the_counts_keeps_four_rays() {
        let four = base();
        let mut files = base();
        let mut refused = 0;
        attach_variants_for(Path::new("no-such-folder"), &mut files, &mut refused, false, SunRays::One);
        assert_eq!(refused, 0);
        for (key, file) in &files {
            assert_eq!(file.bytes, four[key].bytes);
        }
    }
}

#[cfg(test)]
#[test]
fn a_direct_file_names_registers_tables_entries_and_ends() {
    use larp_shader::emit::DirectConstant;
    let d = |root_slot, table_param, entry, end| DirectConstant { root_slot, table_param, entry, end };
    assert_eq!(
        parse_direct("# the pass's constants\n129 0 123 0x9e0\n128 1 28 528 # first\n\n").unwrap(),
        [d(128, 1, 28, 528), d(129, 0, 123, 0x9e0)]
    );
    for bad in ["", "# nothing", "127 0 1 16", "144 0 1 16", "128 0 1 0", "128 0 1 65537", "128 0 1", "128 0 1 16 2", "128 0 1 16\n128 0 2 16", "128 0 1 16\n129 0 1 16", "128 x 1 16"] {
        assert!(parse_direct(bad).is_err(), "{bad:?}");
    }
}
