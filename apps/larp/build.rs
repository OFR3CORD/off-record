//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), and compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled. They are compiled
//! here so that no build of the program leaves them out or behind their
//! sources: each `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.dxil` when
//! that is missing or older than the source, any include (`*.hlsli`, `*.h`
//! under `shaders/`), or the compiler; and a `.views` or `.interface` file
//! beside a source of the same name is copied beside the output. A file that fails,
//! is misnamed, or names no source, and a subdirectory under
//! `shaders/replace`, fails the build.
//!
//! The compiler is dxc: the one `DXC` names, else on a Windows host the
//! newest of the Windows Kits, else `dxc` on the path: the file `PATH` (with
//! `PATHEXT` on Windows) gives for it, as for a bare name in `DXC`
//! (`build_support/dxc_path.rs`). Flags: `-O3` (dxc's
//! default, stated); validation on, which also writes the container's hash
//! (native D3D12 refuses a container without one outside developer mode);
//! `-Qstrip_reflect` drops the reflection part, which no runtime reads;
//! `-Qstrip_debug` defensively ensures no debug container section is emitted
//! (without `-Zi`/`-Zs`, current SDK 10.0.26100 emits none, keeping `.dxil`
//! outputs byte-for-byte identical).
//!
//! A compute source that declares no wave size (and has one `[numthreads]` line) is also
//! compiled with `[WaveSize(32)]` (`build_support/wave_pin.rs`) into `wave32/` (and
//! `wave32/heap-2097152/`): the replacements were made and tested in NVIDIA's 32-lane waves,
//! and an AMD card (waves of 32 or 64), which takes that variant (`LARP_AMD_REPLACE_WAVE32`),
//! then runs them so too. The pin goes into a copy under `OUT_DIR`; the source is not changed,
//! and the files other cards take are compiled as before.
//!
//! A pixel source that mentions `LARP_QUAD_MASK` is also compiled with
//! `-DLARP_QUAD_MASK=1` into `quad/` (and `quad/heap-2097152/`): its quad mask
//! variant, which kills the pixels a draw's quad sample mask leaves out
//! (`shaders/replace/README.md`, "Quad mask variants").
//!
//! A source that mentions `LARP_SUN_RAYS` (the sun's ray-traced shadow programs,
//! `shaders/replace/sun_supersample.hlsli`) is also compiled with `-DLARP_SUN_RAYS=1` into
//! `sun-rays-1/` and with `-DLARP_SUN_RAYS=2` into `sun-rays-2/`, each with the forms the
//! plain file has (`heap-2097152/`, `wave32/`, `wave32/heap-2097152/`): the programs that
//! trace one and two rays a pixel where the plain file traces four
//! (`larp_gpu::sun_rays`, `LARP_SUN_RAYS`).
//!
//! The wave-rows probe (`shaders/probe/wave_rows.compute.hlsl`, `build_support/wave_probe.rs`)
//! is compiled for each group size `LARP_WAVE_ROWS` covers, with `-DTHREADS=<n>`, into
//! `probe/wave-rows-<n>.compute.dxil`: the layer runs it once at start when that switch is on
//! (`larp_gpu`'s `waverows.rs`).
//!
//! The script runs again when anything under `shaders/` changes, when the
//! resolved dxc.exe does (with `DXC`, and `PATH` and `PATHEXT` when the
//! compiler is found by them; one that is no file cannot be watched, and the
//! build warns), and when the output folder does: a compiled file
//! taken out of it (to see a fault go with a replacement) is put back by the
//! next build. A build that wrote into that folder is therefore followed by
//! one more run of the script, which writes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

#[path = "build_support/shader_sources.rs"]
mod shader_sources;
#[path = "build_support/dxc_path.rs"]
mod dxc_path;
#[path = "build_support/wave_pin.rs"]
mod wave_pin;
#[path = "build_support/wave_probe.rs"]
mod wave_probe;
use shader_sources::source_files;

fn main() {
    // A profile-guided training build (Darner 698373f4): `LARP_PROFILE_TRAIN=1`
    // at build time only; the release build is as before.
    println!("cargo:rustc-check-cfg=cfg(larp_profile_train)");
    println!("cargo:rerun-if-env-changed=LARP_PROFILE_TRAIN");
    if std::env::var("LARP_PROFILE_TRAIN").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=larp_profile_train");
    }
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        // A `winmm.dll` proxy beside the program is loaded by `mods::load_all`,
        // not while Windows starts the process: mods that read the host's
        // name then see `LARP_HOST_NAME` (`src/host_name.rs`).
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:winmm.dll");
        // Windows reads `D3D12SDKVersion` when `d3d12.dll` is loaded: on
        // its first use, after `agility::choose` set it in `main`.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:d3d12.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
        // The program names its PDB by file name only, not by the folder it was built in.
        println!("cargo:rustc-link-arg-bins=/PDBALTPATH:%_PDB%");
    }
    replacements();
}

/// The folders of the sun shadow programs compiled for fewer rays a pixel than the plain
/// file's four, and each one's define (`larp_gpu::sun_rays::SunRays::folder`).
const SUN_RAYS: [(&str, &str); 2] = [("sun-rays-1", "LARP_SUN_RAYS=1"), ("sun-rays-2", "LARP_SUN_RAYS=2")];

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [("compute", "cs_6_6"), ("pixel", "ps_6_6"), ("vertex", "vs_6_6"), ("mesh", "ms_6_6")];

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Walks `dir` for the shaders' inputs: a rerun line for every file the
/// compile reads (sources, includes, and the `.views`/`.interface` copies),
/// and the newest include's modification time, since every `.hlsl` output
/// depends on any include.
fn shader_inputs(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            shader_inputs(&path, newest);
            continue;
        }
        let Some(kind) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(kind, "hlsl" | "hlsli" | "h" | "views" | "interface") {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        if matches!(kind, "hlsli" | "h") {
            *newest = (*newest).max(modified(&path));
        }
    }
}

/// Whether a source takes the view heap's layout (`view_heap_layout.hlsli`), by its own line or through a
/// file it includes: it is compiled for both sizes of the heap then. A source whose larger form is missing
/// keeps every program of a run on the smaller heap (`shader_replace::missing_wide_variants`), so one that
/// takes the layout through `table_views.hlsli` or `mesh_common.hlsli` alone must not be passed over.
fn takes_layout(dir: &Path, source: &str, seen: &mut Vec<String>) -> bool {
    source
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("#include")?.split('"').nth(1))
        .any(|name| {
            if name == "view_heap_layout.hlsli" {
                return true;
            }
            if seen.iter().any(|s| s == name) {
                return false;
            }
            seen.push(name.to_owned());
            std::fs::read_to_string(dir.join(name)).is_ok_and(|text| takes_layout(dir, &text, seen))
        })
}

/// The compiler: a file's path wherever one can be told, so that it is
/// watched (`replacements`) and the file watched is the file run.
fn dxc() -> PathBuf {
    let named = std::env::var_os("DXC").filter(|d| !d.is_empty());
    if let Some(named) = &named
        && !dxc_path::is_bare(named)
    {
        return named.into();
    }
    if cfg!(windows) && named.is_none() {
        let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
        let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
            .into_iter()
            .flatten()
            .flatten()
            .map(|version| version.path().join("x64").join("dxc.exe"))
            .filter(|exe| exe.is_file())
            .collect();
        found.sort();
        if let Some(newest) = found.pop() {
            return newest;
        }
    }
    // A bare name (`DXC=dxc`, or no `DXC` and no Windows Kits) is looked for
    // on the path here, not left to the system when dxc is started: cargo
    // watches files, so only a file found now can be watched, and a path
    // that changes gives another one.
    println!("cargo:rerun-if-env-changed=PATH");
    println!("cargo:rerun-if-env-changed=PATHEXT");
    let name = named.unwrap_or_else(|| "dxc".into());
    let path = std::env::var_os("PATH").unwrap_or_default();
    let pathext = cfg!(windows).then(|| std::env::var("PATHEXT").unwrap_or_default());
    dxc_path::on_path(&name, &path, pathext.as_deref(), Path::is_file).unwrap_or_else(|| name.into())
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays.
/// The views a replacement's source names with `LARP_DIRECT_VIEW(register, root parameter, entry,
/// end)`: the four numbers of each (decimal or `0x` hex), in the source's order. Lines of
/// preprocessor directives and of `//` comments are not read; a use with anything but four
/// numbers fails the build.
fn direct_views(source: &str) -> Vec<[u32; 4]> {
    const MACRO: &str = "LARP_DIRECT_VIEW(";
    let mut out = Vec::new();
    for line in source.lines() {
        let code = line.split("//").next().unwrap_or_default();
        if code.trim_start().starts_with('#') {
            continue;
        }
        let mut rest = code;
        while let Some(at) = rest.find(MACRO) {
            let args = &rest[at + MACRO.len()..];
            let end = args.find(')').unwrap_or_else(|| panic!("LARP_DIRECT_VIEW without `)`: {line}"));
            let numbers: Vec<u32> = args[..end]
                .split(',')
                .map(|w| {
                    let w = w.trim().trim_end_matches('u');
                    match w.strip_prefix("0x") {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => w.parse(),
                    }
                    .unwrap_or_else(|_| panic!("LARP_DIRECT_VIEW takes four numbers: {line}"))
                })
                .collect();
            out.push(<[u32; 4]>::try_from(numbers).unwrap_or_else(|_| panic!("LARP_DIRECT_VIEW takes four numbers: {line}")));
            rest = &args[end..];
        }
    }
    out
}

fn compile(
    dxc: &Path,
    from: &Path,
    to: &Path,
    profile: &str,
    heap_size: Option<u32>,
    opt_flag: &str,
    defines: &[&str],
    include_dir: Option<&Path>,
) -> Result<(), String> {
    let part = to.with_extension("dxil.part");
    let mut command = Command::new(dxc);
    command.args([
        "-nologo",
        "-T",
        profile,
        "-E",
        "main",
        "-HV",
        "2021",
        "-enable-16bit-types",
        opt_flag,
        "-Qstrip_reflect",
        "-Qstrip_debug",
    ]);
    if let Some(size) = heap_size {
        // No -validator-version pin: dxc 1.8 (the current Windows SDK) rejects
        // 1.9, and the DXIL it emits is what every existing replacement uses.
        command.arg(format!("-DLARP_VIEW_HEAP_SIZE={size}u"));
    }
    for define in defines {
        command.arg(format!("-D{define}"));
    }
    // (a pinned copy under `OUT_DIR`: its `#include "..."` still find what is beside the source)
    if let Some(dir) = include_dir {
        command.arg("-I").arg(dir);
    }
    let run = command
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output()
        .map_err(|e| format!("dxc ({}) did not start: {e}; name the compiler in DXC", dxc.display()))?;
    if !run.status.success() {
        return Err(format!("{}:\n{}", from.display(), String::from_utf8_lossy(&run.stderr)));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// How many dxc runs go at once. Large sources need no serial pass: dxc peaks
/// near 260 MB on the largest (3 MiB) source and near 110 MB on
/// `191ecaed66eea3b1`, so the default four workers stay near 1 GB. (#249 is the
/// driver's compiler at runtime, not dxc.)
fn parallel_jobs() -> usize {
    if let Ok(val) = std::env::var("LARP_DXC_JOBS")
        && let Ok(n) = val.trim().parse::<usize>()
    {
        return n.clamp(1, 16);
    }
    std::thread::available_parallelism().map_or(2, |n| n.get().min(4))
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let shaders = repo.join("shaders");
    let sources = shaders.join("replace");
    let out = repo.join("target").join("shader-replace");
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-changed={}", out.display());
    println!("cargo:rerun-if-env-changed=DXC");
    println!("cargo:rerun-if-env-changed=LARP_DXC_JOBS");
    // The compiler is an input too: a newer dxc can emit different DXIL, and
    // an output kept from the old one would never be rebuilt. The compiler's
    // file is watched (`dxc` finds the one a bare name has on the path, and
    // watches `PATH` then); `DXC` itself is watched above. One that is no
    // file cannot be watched: say so, since its outputs are not rebuilt when
    // it is replaced.
    let compiler = dxc();
    if compiler.is_file() {
        println!("cargo:rerun-if-changed={}", compiler.display());
    } else {
        println!(
            "cargo:warning=dxc ({}) is not a file found by DXC, the Windows Kits or PATH: the compiler is not \
             cache-tracked, so replacing it does not rebuild target/shader-replace; name its file in DXC",
            compiler.display()
        );
    }
    let mut files = source_files(&sources).unwrap_or_else(|e| {
        panic!(
            "{e}; include `shaders/replace` (also in sparse checkouts); refusing incomplete build"
        )
    });
    // `source_files` lists one directory: a subdirectory under it would be
    // skipped without a word, so refuse it instead of building a smaller set.
    for path in &files {
        if path.is_dir() {
            panic!(
                "{}: subdirectories under shaders/replace are not compiled; move its files up",
                path.display()
            );
        }
    }
    files.sort();
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    let mut include = None;
    shader_inputs(&shaders, &mut include);
    // The compiler and build script are inputs like an include: an output older
    // than either is rebuilt, so a dxc or compile-flag update does not keep stale DXIL.
    if compiler.is_file() {
        include = include.max(modified(&compiler));
    }
    include = include.max(modified(&Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs")));
    // Release builds compile out the diagnostic RT position counters (u252 atomics);
    // `--features diagnostics` enables `-DLARP_RT_COUNTS=1`. Keep the stamp outside
    // `target/shader-replace` so `shader_replace::read` never sees it as a shader file.
    let rt_counts_enabled = std::env::var_os("CARGO_FEATURE_DIAGNOSTICS").is_some();
    let rt_counts_stamp = repo.join("target").join(".shader-replace-rt-counts");
    let rt_counts_tag = if rt_counts_enabled { "1" } else { "0" };
    let rt_counts_changed = std::fs::read_to_string(&rt_counts_stamp).ok().as_deref() != Some(rt_counts_tag);
    let mut failed: Vec<String> = Vec::new();
    // Our batched flat CS_ShadowRenderTiledCascades (9d5ce5bf), kept beside upstream's
    // structured rewrite in `shaders/replace`: `LARP_SHADOW_REWRITE=0` picks it
    // (shader_replace.rs, `SHADOW_BATCHED`). Built -O3 for both heap sizes.
    let batched = shaders.join("replace-alt").join("shadow-batched").join("191ecaed66eea3b1.compute.hlsl");
    // (from, to, profile, view heap size, optimisation, defines, include folder)
    type Job = (PathBuf, PathBuf, &'static str, Option<u32>, &'static str, Vec<&'static str>, Option<PathBuf>);
    let mut jobs: Vec<Job> = Vec::new();
    if batched.is_file() {
        let from = modified(&batched);
        for (dir, heap_size) in
            [(out.join("shadow-batched"), 1_000_000), (out.join("shadow-batched").join("heap-2097152"), 2_097_152)]
        {
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            let to = dir.join("191ecaed66eea3b1.compute.dxil");
            if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                continue;
            }
            jobs.push((batched.clone(), to, "cs_6_6", Some(heap_size), "-O3", Vec::new(), None));
        }
    }
    for path in &files {
        let (Some(name), Some(kind)) =
            (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str()))
        else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!("{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}", path.display()));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            // A `.views`/`.interface` is data for the `.hlsl` of the same
            // name (the stem): one without it would be copied for nothing.
            let source = sources.join(format!("{name}.hlsl"));
            if !source.is_file() {
                failed.push(format!(
                    "{}: no source named {}",
                    path.display(),
                    source.display()
                ));
                continue;
            }
            let to = out.join(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let uses_layout = takes_layout(&sources, &source, &mut Vec::new());
        if !uses_layout {
            failed.push(format!(
                "{}: takes no view_heap_layout.hlsli, itself or through an include, so it would have no version for \
                 the larger view heap (AMD), and one replacement without it keeps every program of a run on the \
                 smaller heap: include it",
                path.display()
            ));
            continue;
        }
        let uses_rt_counts = source.contains("LARP_RT_COUNTS");
        let rt_counts: Vec<&'static str> =
            (uses_rt_counts && rt_counts_enabled).then_some("LARP_RT_COUNTS=1").into_iter().collect();
        // A pixel source that reads the quad sample mask under `LARP_QUAD_MASK`
        // is compiled with it too, into `quad/` (and `quad/heap-2097152/`): its
        // quad mask variant (`shader_replace::apply_quad`).
        let quad_mask = profile == "ps_6_6" && source.contains("LARP_QUAD_MASK");
        // A source that reads `LARP_RR_HISTORY` is compiled with it too, into `rr/` (and
        // `rr/heap-2097152/`): what Ray Reconstruction takes in its place (`shader_replace::RR`).
        let ray_reconstruction = source.contains("LARP_RR_HISTORY");
        let needs_nvidia_od = name == "191ecaed66eea3b1.compute";
        let variants: Vec<(PathBuf, Option<u32>, &str)> = [
            (out.clone(), uses_layout.then_some(1_000_000), "-O3"),
        ]
        .into_iter()
        .chain(uses_layout.then(|| (out.join("heap-2097152"), Some(2_097_152), "-O3")))
        .chain(needs_nvidia_od.then(|| (out.join("nvidia-od"), uses_layout.then_some(1_000_000), "-Od")))
        .chain((needs_nvidia_od && uses_layout).then(|| {
            (out.join("nvidia-od").join("heap-2097152"), Some(2_097_152), "-Od")
        }))
        .collect();
        // A source that names table constant views with `LARP_DIRECT_VIEW(register, root
        // parameter, entry, end)` (`table_constants.hlsli`) is compiled with
        // `LARP_DIRECT_CONSTANTS` too, into `direct/` (and `direct/heap-2097152/`), with the
        // views listed in `direct/<name>.direct`: the form that reads them through root SRVs
        // of their own (`shader_replace`'s `DIRECT`).
        let direct_views = direct_views(&source);
        let direct_dir = out.join("direct");
        if !direct_views.is_empty() {
            std::fs::create_dir_all(&direct_dir).unwrap_or_else(|e| panic!("{}: {e}", direct_dir.display()));
            let list = direct_dir.join(format!("{name}.direct"));
            let text: String = direct_views.iter().map(|v| format!("{} {} {} {}\n", v[0], v[1], v[2], v[3])).collect();
            if std::fs::read_to_string(&list).ok().as_deref() != Some(text.as_str()) {
                std::fs::write(&list, &text).unwrap_or_else(|e| panic!("{}: {e}", list.display()));
            }
        }
        let direct: Vec<(PathBuf, Option<u32>, &str)> = [(direct_dir.clone(), uses_layout.then_some(1_000_000), "-O3")]
            .into_iter()
            .chain(uses_layout.then(|| (direct_dir.join("heap-2097152"), Some(2_097_152), "-O3")))
            .filter(|_| !direct_views.is_empty())
            .collect();
        let quad: Vec<(PathBuf, Option<u32>, &str)> = [(out.join("quad"), uses_layout.then_some(1_000_000), "-O3")]
            .into_iter()
            .chain(uses_layout.then(|| (out.join("quad").join("heap-2097152"), Some(2_097_152), "-O3")))
            .filter(|_| quad_mask)
            .collect();
        let rr: Vec<(PathBuf, Option<u32>, &str)> = [(out.join("rr"), uses_layout.then_some(1_000_000), "-O3")]
            .into_iter()
            .chain(uses_layout.then(|| (out.join("rr").join("heap-2097152"), Some(2_097_152), "-O3")))
            .filter(|_| ray_reconstruction)
            .collect();
        // A source that takes `LARP_SUN_RAYS` is compiled for one and two rays too, into
        // `sun-rays-1/` and `sun-rays-2/` (and their `heap-2097152/`).
        let sun_rays = source.contains("LARP_SUN_RAYS");
        let sun: Vec<((PathBuf, Option<u32>, &str), Option<&'static str>)> = SUN_RAYS
            .iter()
            .filter(|_| sun_rays)
            .flat_map(|(folder, define)| {
                [(out.join(folder), uses_layout.then_some(1_000_000), "-O3")]
                    .into_iter()
                    .chain(uses_layout.then(|| (out.join(folder).join("heap-2097152"), Some(2_097_152), "-O3")))
                    .map(|v| (v, Some(*define)))
            })
            .collect();
        // The two programs that sort the ray-traced sun shadow's tiles into ray-rate classes
        // (`sun_tile_classes.hlsli`) are compiled with `SUN_FULL_RATE` too, into `sun-full-rate/`
        // (and its `heap-2097152/`): every traced tile in the full-rate class
        // (`shader_replace`'s `SUN_FULL_RATE`, `LARP_SUN_FULL_RATE=1`).
        let sun_classes = source.lines().any(|line| {
            line.trim_start().starts_with("#include") && line.contains("sun_tile_classes.hlsli")
        });
        let full_rate: Vec<(PathBuf, Option<u32>, &str)> =
            [(out.join("sun-full-rate"), uses_layout.then_some(1_000_000), "-O3")]
                .into_iter()
                .chain(uses_layout.then(|| (out.join("sun-full-rate").join("heap-2097152"), Some(2_097_152), "-O3")))
                .filter(|_| sun_classes)
                .collect();
        // CS_DenoiseShadowMaskPoissonDisc (b1eb5db361c10621) is compiled with
        // `LARP_SHADOW_LEAST_WIDTH=0` too, into `shadow-least-width-0/` (and its `heap-2097152/`):
        // the console's rule, a cell of width 0 stored as traced (`shader_replace`'s
        // `shadow_least_width_off`, `LARP_LOCAL_SHADOW_LEAST_WIDTH=0`). The plain file has 5.
        let least_width: Vec<((PathBuf, Option<u32>, &str), Option<&str>)> =
            [("LARP_SHADOW_LEAST_WIDTH", "shadow-least-width-0", "LARP_SHADOW_LEAST_WIDTH=0")]
        .into_iter()
        .filter(|(mark, ..)| source.contains(mark))
        .flat_map(|(_, folder, define)| {
            [(out.join(folder), uses_layout.then_some(1_000_000), "-O3")]
                .into_iter()
                .chain(uses_layout.then(|| (out.join(folder).join("heap-2097152"), Some(2_097_152), "-O3")))
                .map(move |v| (v, Some(define)))
        })
        .collect();
        for ((dir, heap_size, opt_flag), define) in variants
            .into_iter()
            .map(|v| (v, None))
            .chain(quad.into_iter().map(|v| (v, Some("LARP_QUAD_MASK=1"))))
            .chain(rr.into_iter().map(|v| (v, Some("LARP_RR_HISTORY=1"))))
            .chain(sun)
            .chain(full_rate.into_iter().map(|v| (v, Some("SUN_FULL_RATE=1"))))
            .chain(least_width)
            // (the direct constants form: of the plain file only; the other variants are plain forms)
            .chain(direct.into_iter().map(|v| (v, Some("LARP_DIRECT_CONSTANTS=1"))))
        {
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
            let to = dir.join(format!("{name}.dxil"));
            if !(uses_rt_counts && rt_counts_changed)
                && modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include)
            {
                continue;
            }
            let mut defines = rt_counts.clone();
            defines.extend(define);
            jobs.push((path.clone(), to, profile, heap_size, opt_flag, defines, None));
        }
        // The AMD variant pinned to waves of 32 (`wave_pin`), -O3 for each heap size, compiled
        // from a pinned copy under `OUT_DIR`.
        let pinned = (profile == "cs_6_6").then(|| wave_pin::pin_wave32(&source, &path.display().to_string())).flatten();
        if let Some(pinned) = pinned {
            let copies = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set for build scripts")).join("wave32");
            std::fs::create_dir_all(&copies).unwrap_or_else(|e| panic!("{}: {e}", copies.display()));
            let copy = copies.join(format!("{name}.hlsl"));
            let wave32 = out.join("wave32");
            // (and, of a source that takes `LARP_SUN_RAYS`, under `sun-rays-<n>/wave32`)
            let pinned_sets = std::iter::once((wave32.clone(), None)).chain(
                SUN_RAYS.iter().filter(|_| sun_rays).map(|(folder, define)| (out.join(folder).join("wave32"), Some(*define))),
            );
            for (dir, heap_size, define) in pinned_sets.flat_map(|(wave32, define)| {
                [(wave32.clone(), uses_layout.then_some(1_000_000), define)]
                    .into_iter()
                    .chain(uses_layout.then(|| (wave32.join("heap-2097152"), Some(2_097_152), define)))
            }) {
                std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
                let to = dir.join(format!("{name}.dxil"));
                if !(uses_rt_counts && rt_counts_changed)
                    && modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include)
                {
                    continue;
                }
                if std::fs::read_to_string(&copy).ok().as_deref() != Some(pinned.as_str()) {
                    std::fs::write(&copy, &pinned).unwrap_or_else(|e| panic!("{}: {e}", copy.display()));
                }
                let mut defines = rt_counts.clone();
                defines.extend(define);
                jobs.push((copy.clone(), to, profile, heap_size, "-O3", defines, Some(sources.clone())));
            }
        }
    }
    // The wave-rows probe (`shaders/probe/wave_rows.compute.hlsl`; `larp_shader::emit::wave_rows`,
    // `larp_gpu`'s `waverows.rs`): compiled once for each group size the rule covers, into
    // `probe/`, a folder no replacement is read from. It declares its own wave size.
    let probe = shaders.join(wave_probe::SOURCE[0]).join(wave_probe::SOURCE[1]);
    if probe.is_file() {
        let from = modified(&probe);
        let dir = out.join(wave_probe::FOLDER);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        for (define, name) in wave_probe::FILES {
            let to = dir.join(name);
            if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include) {
                continue;
            }
            jobs.push((probe.clone(), to, "cs_6_6", None, "-O3", vec![define], None));
        }
    } else {
        failed.push(format!("{}: the wave-rows probe's source is missing", probe.display()));
    }
    if !jobs.is_empty() {
        // Every job runs in the pool (see `parallel_jobs`), largest first, so
        // the longest compiles never start last and run alone.
        jobs.sort_by_cached_key(|(from, ..)| std::cmp::Reverse(std::fs::metadata(from).map_or(0, |m| m.len())));
        let workers = parallel_jobs().min(jobs.len());
        let next = AtomicUsize::new(0);
        let compile_failed = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((from, to, profile, heap_size, opt_flag, defines, include_dir)) = jobs.get(index) else {
                            break;
                        };
                        if let Err(e) = compile(
                            &compiler,
                            from,
                            to,
                            profile,
                            *heap_size,
                            opt_flag,
                            defines,
                            include_dir.as_deref(),
                        ) {
                            compile_failed.lock().unwrap().push((index, e));
                        }
                    }
                });
            }
        });
        let mut compile_failed = compile_failed.into_inner().unwrap();
        compile_failed.sort_by_key(|(index, _)| *index);
        failed.extend(compile_failed.into_iter().map(|(_, e)| e));
    }
    assert!(failed.is_empty(), "replacement shaders:\n{}", failed.join("\n"));
    if rt_counts_changed {
        let _ = std::fs::write(&rt_counts_stamp, rt_counts_tag);
    }
}
