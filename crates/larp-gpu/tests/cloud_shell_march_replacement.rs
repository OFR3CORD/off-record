//! The cloud shell's checkerboard march (ef05293f6107fc99) as native code against its
//! translation, on the card: `shaders/replace/ef05293f6107fc99.compute.hlsl` in its two forms,
//! with the two constant views on root SRVs (`LARP_DIRECT_CONSTANTS`, what the game runs) and
//! through the tables' lists. Each must leave the translation's bits in every word of the map.
//!
//! Two tests:
//!
//! - `captured_frames`: the pass as the game ran it, from the replay tool's captures
//!   (`LARP_REPL_CAPTURES`, a folder of moments `m1`, `m2`, .. each with a folder of the
//!   program's name): the real textures and constants, the map of 1536 x 1536. The translation
//!   must write what the game wrote, and both forms what the translation writes. With
//!   `LARP_REPL_TIME=1` the forms are timed on those inputs, interleaved. (A capture whose
//!   constant views on root SRVs were not copied holds zeros for them: every ray misses, and
//!   the first comparison fails. The first captures were so; their constants were taken from
//!   a dump of the title's heap of the same frame.)
//! - `made_up_scenes`: seeded scenes that reach what the frames do not: maps of odd sizes and
//!   ragged groups, rays that miss the shell, a zero direction, a floor above the start, zeros,
//!   negative zeros, denormals, infinities and NaNs among the constants and in the textures,
//!   coverage of no layer, marches of two steps and of hundreds, marches the translation's
//!   guard of 4,096 steps ends, buffer views that begin up to 12 bytes before their console view.
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with ef05293f6107fc99.compute.cdxil>
//! set LARP_REPL_CAPTURES=<folder with m1, m2, m3>
//! set DXC=<dxc.exe>
//! cargo test --release -p larp-gpu --test cloud_shell_march_replacement -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Optional: `LARP_REPL_SCENES` (120 seeds), `LARP_REPL_FIRST` (1), `LARP_REPL_ROUNDS` (15),
//! `LARP_REPL_EXTRA=<name>=<file.hlsl>[+DEFINE=1..],..` adds forms compiled from files
//! elsewhere (probes; includes are taken from `shaders/replace`): compared and timed, not asserted.
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss)]

mod native_harness;
use native_harness::volumes::RawTex;
use native_harness::*;
use windows::Win32::Graphics::Direct3D12::{ID3D12PipelineState, ID3D12RootSignature};

const PROGRAM: &str = "ef05293f6107fc99";
const UNWRITTEN: u32 = 0x7fc0_dead;

struct Program {
    t: larp_shader::emit::HostShader,
    root: ID3D12RootSignature,
    /// The translation, the direct form, the lists form, then `LARP_REPL_EXTRA`'s.
    forms: Vec<(String, ID3D12PipelineState)>,
    /// The translation a program with a plain replacement gets (`emit::translate_with_lists`: no
    /// root views of constants), with its own binding: what the lists form stands beside.
    with_lists: (larp_shader::emit::HostShader, ID3D12RootSignature, ID3D12PipelineState),
}

/// A file outside `shaders/replace`, compiled as `compile` does, with that folder for includes.
fn compile_elsewhere(file: &str, defines: &[&str]) -> Vec<u8> {
    let includes = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native-harness");
    std::fs::create_dir_all(&out).unwrap();
    let name = std::path::Path::new(file).file_name().unwrap().to_string_lossy().into_owned();
    let out = out.join(format!("extra.{name}.{}.dxil", defines.join(".").replace('=', "-")));
    let mut command = std::process::Command::new(std::env::var_os("DXC").unwrap_or_else(|| "dxc".into()));
    command.args(["-nologo", "-T", "cs_6_6", "-E", "main", "-HV", "2021", "-enable-16bit-types", "-O3", "-Qstrip_reflect", "-Qstrip_debug"]);
    command.arg(format!("-DLARP_VIEW_HEAP_SIZE={HEAP}u")).arg("-I").arg(includes);
    for d in defines {
        command.arg(format!("-D{d}"));
    }
    let run = command.arg(file).arg("-Fo").arg(&out).output().expect("dxc starts (name it in DXC)");
    assert!(run.status.success(), "{file} {defines:?}:\n{}", String::from_utf8_lossy(&run.stderr));
    std::fs::read(&out).unwrap()
}

fn program(gpu: &Gpu) -> Program {
    let t = translate_as_card(gpu, &console_program(PROGRAM));
    println!("{PROGRAM}: translation {} bytes", t.dxil.len());
    println!("  user data {:?}; root SRVs {:?}; direct constants {:?}", t.user_data, t.root_srvs, t.direct_constants);
    println!("  static samplers {:?}", t.static_samplers);
    // The source's LARP_DIRECT_VIEW lines name the translation's own root views.
    let direct: Vec<(u8, u8, u32)> = t.direct_constants.iter().map(|d| (d.root_slot, d.table_param, d.entry)).collect();
    assert_eq!(direct, [(128, 0, 101), (129, 1, 1)], "the translation's root views of constants");
    assert!(t.direct_constants[0].end <= 3412 && t.direct_constants[1].end <= 576, "the views' ends: {:?}", t.direct_constants);
    let root = root_signature(gpu, &t);
    let file = format!("{PROGRAM}.compute.hlsl");
    let mut forms = vec![
        ("translation".to_owned(), pipeline(gpu, &root, &t.dxil)),
        ("native, direct constants".to_owned(), pipeline(gpu, &root, &compile(&file, &["LARP_DIRECT_CONSTANTS=1"]))),
        ("native, constants by the lists".to_owned(), pipeline(gpu, &root, &compile(&file, &[]))),
    ];
    if let Ok(extra) = std::env::var("LARP_REPL_EXTRA") {
        for form in extra.split(',').filter(|f| !f.is_empty()) {
            let (name, rest) = form.split_once('=').expect("LARP_REPL_EXTRA: name=file[+DEFINE=1]");
            let mut parts = rest.split('+');
            let source = parts.next().unwrap();
            let defines: Vec<&str> = parts.collect();
            forms.push((name.to_owned(), pipeline(gpu, &root, &compile_elsewhere(source, &defines))));
        }
    }
    let lists = larp_shader::emit::translate_with_lists(&console_program(PROGRAM)).expect("the program translates with lists");
    assert!(lists.direct_constants.is_empty());
    let lists_root = root_signature(gpu, &lists);
    let lists_pso = pipeline(gpu, &lists_root, &lists.dxil);
    Program { t, root, forms, with_lists: (lists, lists_root, lists_pso) }
}

/// Median, least and greatest of the card's time for a dispatch, per form: `rounds` rounds of
/// one list a form, interleaved, each list long enough (about 8 ms) and the card busy before.
fn time_forms(gpu: &mut Gpu, p: &Program, s: &Scene, placed: &Placed, what: &str) {
    let rounds: u32 = std::env::var("LARP_REPL_ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(15);
    let mut first = 0.0;
    for _ in 0..4 {
        first = time(gpu, &p.t, &p.root, &p.forms[0].1, s, placed, 16, 1);
    }
    let times = ((8.0 / first) as u32).clamp(8, 2000);
    let mut ms = vec![Vec::new(); p.forms.len()];
    let mut ms_lists = Vec::new();
    for _ in 0..rounds {
        for (i, (_, pso)) in p.forms.iter().enumerate() {
            ms[i].push(time(gpu, &p.t, &p.root, pso, s, placed, times, 1));
        }
        ms_lists.push(time(gpu, &p.with_lists.0, &p.with_lists.1, &p.with_lists.2, s, placed, times, 1));
    }
    println!("{what}: {times} dispatches a list, {rounds} rounds, ms a dispatch: median (least to greatest), share of the translation");
    let mut base = 0.0;
    for ((form, _), m) in p.forms.iter().zip(&mut ms) {
        m.sort_by(f64::total_cmp);
        let median = m[m.len() / 2];
        if base == 0.0 {
            base = median;
        }
        println!("  {form:34} {median:.4} ({:.4} to {:.4})  {:.3}", m[0], m[m.len() - 1], median / base);
    }
    ms_lists.sort_by(f64::total_cmp);
    let median = ms_lists[ms_lists.len() / 2];
    println!("  {:34} {median:.4} ({:.4} to {:.4})  {:.3}", "translation with lists", ms_lists[0], ms_lists[ms_lists.len() - 1], median / base);
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, dxc, the console container (LARP_REPL_CORPUS) and captures (LARP_REPL_CAPTURES)"]
fn captured_frames() {
    let captures = std::path::PathBuf::from(std::env::var_os("LARP_REPL_CAPTURES").expect("LARP_REPL_CAPTURES: the folder of captured moments"));
    let mut gpu = Gpu::new();
    let p = program(&gpu);
    let mut moments: Vec<_> = std::fs::read_dir(&captures)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path().join(PROGRAM)))
        .filter(|d| d.join("pass.txt").is_file())
        .collect();
    moments.sort();
    assert!(!moments.is_empty(), "no capture of {PROGRAM} under {}", captures.display());
    let mut bad = 0;
    for dir in &moments {
        let moment = dir.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        if std::env::var_os("LARP_REPL_FIND").is_some() {
            // Only: does the translation write here what the game wrote? (To tell which of several
            // candidate sets of constants a capture was made with.)
            let c = captured::load(dir, true);
            let placed = place(&mut gpu, &c.scene);
            let want = run(&mut gpu, &p.t, &p.root, &p.forms[0].1, &c.scene, &placed);
            let n = c.after[0].iter().zip(&want[0]).filter(|(a, b)| a != b).count();
            println!("{moment}: game against translation: {n} of {} words differ", want[0].len());
            continue;
        }
        // Twice: the constant view the title keeps in its heap as the game's list names it
        // (the heap view), and in a view of its own.
        for in_heap in [true, false] {
            let c = captured::load(dir, in_heap);
            let placed = place(&mut gpu, &c.scene);
            let want = run(&mut gpu, &p.t, &p.root, &p.forms[0].1, &c.scene, &placed);
            let texels = want[0].len() / 2;
            let against_game = differences(&format!("{moment}: the game's map against the translation here"), &c.after[0], &want[0]);
            // What the frame reaches: pixels with nothing (a miss), not marched (below the floor), marched.
            let (mut miss, mut floor, mut values) = (0, 0, std::collections::HashSet::new());
            for px in want[0].chunks(2) {
                miss += usize::from(px[0] == 0 && px[1] & 0xffff == 0);
                floor += usize::from(px[0] >> 16 == 0x3c00 && px[1] & 0xffff == 0x70e2);
                values.insert((px[0], px[1]));
            }
            println!(
                "{moment} (heap view {in_heap}): {} x {} groups, {texels} texels; game against translation: {against_game} words differ; {miss} texels of a miss, {floor} below the floor, {} different texels",
                c.scene.groups[0],
                c.scene.groups[1],
                values.len()
            );
            bad += usize::from(against_game > 0);
            let lists = run(&mut gpu, &p.with_lists.0, &p.with_lists.1, &p.with_lists.2, &c.scene, &placed);
            let n = differences(&format!("{moment}: the translation with lists"), &want[0], &lists[0]);
            println!("  translation with lists: {n} words differ from the translation");
            for (form, pso) in &p.forms[1..] {
                let got = run(&mut gpu, &p.t, &p.root, pso, &c.scene, &placed);
                let n = differences(&format!("{moment} {form}"), &want[0], &got[0]);
                let game = differences(&format!("{moment} {form} against the game's map"), &c.after[0], &got[0]);
                println!("  {form}: {n} of {} words differ from the translation, {game} from the game's map", want[0].len());
                // Only the installed forms are held to it.
                bad += usize::from(n > 0 && (form.starts_with("native")));
            }
            if in_heap && std::env::var_os("LARP_REPL_TIME").is_some() {
                time_forms(&mut gpu, &p, &c.scene, &placed, &moment);
            }
        }
    }
    assert_eq!(bad, 0, "the forms differ on captured frames");
}

/// A float of one of the awkward kinds.
fn awkward(r: &mut Rng) -> u32 {
    match r.u(12) {
        0 => 0,
        1 => 0x8000_0000,
        2 => 1 + r.u(0x007f_fffe),
        3 => 0x7f80_0000,
        4 => 0xff80_0000,
        5 => 0x7fc0_0000 | r.u(0x003f_ffff),
        6 => 0xffa0_0001,
        7 => r.f(1.0e18, 3.0e38).to_bits(),
        8 => r.f(-8.0, 0.0).to_bits(),
        9 => r.f(1.0e-30, 1.0e-20).to_bits(),
        10 => 0x8000_0000 | (1 + r.u(0x007f_fffe)),
        _ => r.f(-1.0e30, -1.0e10).to_bits(),
    }
}

fn put(bytes: &mut [u8], at: usize, word: u32) {
    bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
}

/// What a made-up scene is about.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Rays through the shell, constants of the title's kind.
    Plain,
    /// The same with awkward floats among the constants (a share `rare` of the words read).
    Awkward,
    /// Rays through the shell, with awkward floats in the textures (32-bit float textures).
    AwkwardTextures,
    /// Rays through the shell with awkward floats only where the march reads them (extinction,
    /// layers, scales): results that are infinite or NaN.
    AwkwardMarch,
    /// Marches of hundreds of steps through thin cloud.
    Long,
    /// More steps than the translation's guard allows.
    Guard,
}

fn scene(r: &mut Rng, w: u32, h: u32, kind: Kind, rare: f32) -> Scene {
    // The planet, the shell, a direction, and a plane placed so that the rays cross the shell.
    let radius = r.f(800.0, 3000.0);
    let centre = [r.f(-500.0, 500.0), r.f(-500.0, 500.0)];
    let inner = r.f(20.0, 200.0);
    let thickness = r.f(50.0, 400.0);
    let mut d = [r.f(-1.0, 1.0), r.f(-1.0, 1.0), r.f(-1.0, 1.0)];
    match r.u(10) {
        0 => d[2] = -1.0,
        1 => d[2] = 0.0,
        2 => d = [0.0, 0.0, if r.chance(0.5) { 1.0 } else { -1.0 }],
        3 => d = [0.0, 0.0, 0.0],
        _ => {}
    }
    let thin = kind == Kind::Long || kind == Kind::Guard;
    if thin {
        d[2] = r.f(0.3, 1.0) * if r.chance(0.5) { 1.0 } else { -1.0 };
    }
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0e-3);
    let unit = d.map(|x| x / len);
    // The jitter's length, which sets the steps' length, is 300 - 100 |z| of the direction as it
    // is, normalised or not: a direction with |z| just below 3 makes steps of a hundredth of a
    // unit, so marches of hundreds of steps (Long) and of more than the guard's 4,096 (Guard).
    let scale = match kind {
        Kind::Long => r.f(2.9, 2.98) / unit[2].abs(),
        Kind::Guard => 2.99998 / unit[2].abs(),
        _ if r.chance(0.8) => 1.0,
        _ => r.f(0.5, 2.0),
    };
    let d = unit.map(|x| x * scale);
    let back = r.f(300.0, 1500.0);
    let through = [centre[0] + r.f(-300.0, 300.0), centre[1] + r.f(-300.0, 300.0), inner + thickness * r.f(-0.5, 1.5)];
    // One scene in eight looks past the planet.
    let aside = if r.chance(0.125) { radius * 3.0 } else { 0.0 };
    let plane_centre = [through[0] - unit[0] * back + aside, through[1] - unit[1] * back, through[2] - unit[2] * back];
    let extent = r.f(50.0, 1500.0);

    let mut pass = Words::random(r, 576, -1.0, 1.0);
    for (at, scale) in [(0x210, extent), (0x220, extent), (0x230, 1.0)] {
        for c in 0..3 {
            let v = if at == 0x230 { d[c as usize] } else { r.f(-1.0, 1.0) * scale };
            pass.f(at + 4 * c, v);
        }
    }
    let mut frame = Words::random(r, 3424, -1.0, 1.0);
    let (longest, extinction) = match kind {
        Kind::Long => (1.0e6, 0.0005),
        Kind::Guard => (1.0e6, 0.0),
        _ => (r.f(100.0, 5000.0), 0.05),
    };
    frame.f(0x3b0, r.f(0.0, extinction)).f(0x3b4, r.f(0.0, extinction)).f(0x3b8, r.f(0.0, extinction));
    frame.f(0x3e0, inner).f(0x3e8, 1.0 / thickness).f(0x3ec, radius + inner + thickness * r.f(0.9, 1.2));
    frame.f(0x3f0, r.f(0.0005, 0.02));
    frame.f(0x440, if r.chance(0.7) { 1.0 / (2 * w.div_ceil(16) * 8) as f32 } else { 1.0 / r.f(8.0, 2048.0) }).f(0x44c, longest);
    frame.f(0x4e0, plane_centre[0]).f(0x4e4, plane_centre[1]).f(0x4e8, plane_centre[2]);
    frame.f(0x918, radius);
    frame.f(0x950, r.f(-0.5, 0.5)).f(0x954, r.f(0.0, 8.0)).f(0x958, r.f(0.0, 1.0)).f(0x95c, r.f(0.0, 2.0));
    frame.f(0x960, r.f(0.001, 0.05)).f(0x964, r.f(0.001, 0.05));
    for layer in 0..4 {
        let at = 0xba0 + layer * 0x70;
        for row in [0, 0x10] {
            frame.f(at + row, r.f(-1.0, 2.0)).f(at + row + 4, r.f(-1.0, 2.0)).f(at + row + 12, r.f(-1.0, 2.0));
        }
        frame.f(at + 0x20, r.f(0.0, 8.0)).f(at + 0x28, r.f(-1.0, 1.0)).f(at + 0x2c, r.f(-2.0, 4.0));
        frame.f(at + 0x3c, r.f(0.0, 1.5)).f(at + 0x4c, r.f(0.0, 1.5)).f(at + 0x60, r.f(0.0, 2.0));
    }
    let mut planet = Words::random(r, 2048, -1.0, 1.0);
    planet.f(0x258, centre[0]).f(0x25c, centre[1]);
    let mut floor = Words::random(r, 2048, -1.0, 1.0);
    // The floor: mostly far below, sometimes about the start's height, so that parts of a map are below it.
    floor.f(0x6d0, if r.chance(0.7) { -1.0e6 } else { through[2] + r.f(-200.0, 400.0) });
    if kind == Kind::AwkwardMarch {
        let read = |at: u32| matches!(at, 0x3b0..=0x3bb | 0x3f0 | 0x7b0..=0x7cb | 0x950..=0x967 | 0xba0..=0xd53);
        for at in (0..3424).step_by(4).filter(|&at| read(at)) {
            if r.chance(rare * 0.5) {
                frame.u(at, awkward(r));
            }
        }
        // And one of the extinction's colours: infinite, a NaN, or any awkward float.
        let colour = 0x3b0 + 4 * r.u(3);
        let v = match r.u(4) {
            0 => 0x7f80_0000,
            1 => 0x7fc0_0000,
            2 => 0xff80_0000,
            _ => awkward(r),
        };
        frame.u(colour, v);
    }
    if kind == Kind::Awkward {
        // Every word the program reads, each with the share `rare`.
        let read = |at: u32| matches!(at, 0x3b0..=0x3bb | 0x3e0..=0x3ef | 0x3f0 | 0x440 | 0x44c | 0x4e0..=0x4eb | 0x7b0..=0x7cb | 0x918 | 0x950..=0x967 | 0xba0..=0xd53);
        for at in (0..3424).step_by(4).filter(|&at| read(at)) {
            if r.chance(rare) {
                frame.u(at, awkward(r));
            }
        }
        for at in (0x210..0x23c).step_by(4) {
            if r.chance(rare) {
                pass.u(at, awkward(r));
            }
        }
        for at in [0x258, 0x25c] {
            if r.chance(rare) {
                planet.u(at, awkward(r));
            }
        }
        if r.chance(rare) {
            floor.u(0x6d0, awkward(r));
        }
    }

    // The textures: of the title's formats (8-bit coverage, 16-bit noise) or 32-bit floats.
    let floats = kind == Kind::AwkwardTextures || r.chance(0.3);
    let (cw, ch, cd) = (4 + r.u(20), 4 + r.u(20), 1 + r.u(12));
    let coverage = if floats {
        RawTex::volume(2, 16, cw, ch, cd, 1, |_, _, _, _, texel| {
            for c in 0..4 {
                let v = if kind == Kind::AwkwardTextures && r.chance(rare) { awkward(r) } else { r.f(-0.4, 1.0).to_bits() };
                put(texel, 4 * c, v);
            }
        })
    } else {
        // A third of the channels empty; thin scenes hold little cloud.
        RawTex::volume(28, 4, cw, ch, cd, 1, |_, _, _, _, texel| {
            for b in texel.iter_mut() {
                *b = if r.chance(if thin { 0.9 } else { 0.35 }) { 0 } else { r.u(256) as u8 };
            }
        })
    };
    let side = 8u32 << r.u(3);
    let detail = if floats {
        RawTex::volume(16, 8, side, side, side, 3 + r.u(2), |_, _, _, _, texel| {
            for c in 0..2 {
                let v = if kind == Kind::AwkwardTextures && r.chance(rare) { awkward(r) } else { r.f(-0.2, 1.2).to_bits() };
                put(texel, 4 * c, v);
            }
        })
    } else {
        RawTex::volume(49, 2, side, side, side, 3 + r.u(2), |_, _, _, _, texel| {
            texel[0] = r.u(256) as u8;
            texel[1] = r.u(256) as u8;
        })
    };
    let noise = if floats {
        RawTex::array(41, 4, 64, 64, 2, |_, _, _, texel| {
            let v = if kind == Kind::AwkwardTextures && r.chance(rare) { awkward(r) } else { r.f(-3.0, 3.0).to_bits() };
            put(texel, 0, v);
        })
    } else {
        RawTex::array(56, 2, 64, 64, 2, |_, _, _, texel| {
            let v = if r.chance(0.02) { 0xffff } else { r.u(65536) };
            texel.copy_from_slice(&(v as u16).to_le_bytes());
        })
    };
    Scene {
        entries: vec![
            // The planet's constants: in the title's heap, or a view of their own, begun early or not.
            ((0, 0x100), if r.chance(0.5) { View::InHeap(planet.0) } else { View::Shifted(planet.0, 4 * r.u(4)) }),
            ((0, 0x120), View::Shifted(floor.0, 4 * r.u(4))),
            ((0, 0x300), View::Volume(detail)),
            ((0, 0x340), View::Volume(coverage)),
            ((0, 0x960), View::Volume(noise)),
            ((0, 0xca0), View::Raw(frame.0)),
            ((1, 0x00), View::RwTex(Tex::filled(Fmt::Rgba32F, w, h, UNWRITTEN))),
            ((1, 0x20), View::Raw(pass.0)),
        ],
        groups: [w.div_ceil(16), h.div_ceil(8), 1],
        root_constants: Vec::new(),
    }
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, dxc and the console container (LARP_REPL_CORPUS)"]
fn made_up_scenes() {
    let mut gpu = Gpu::new();
    let p = program(&gpu);
    let seeds: u64 = std::env::var("LARP_REPL_SCENES").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
    let first: u64 = std::env::var("LARP_REPL_FIRST").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let (mut bad, mut runs) = (0, 0);
    // The translation's texels by kind: a miss, below the floor, marched, left unwritten by the guard.
    let mut reached = [0u64; 4];
    let mut odd = [0u64; 3]; // words that are zero or negative zero, infinite, NaN among the marched
    let mut by_kind = std::collections::BTreeMap::<String, [u64; 6]>::new();
    let mut values = std::collections::HashSet::new();
    for seed in first..first + seeds {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9) ^ 0xef05_293f);
        let kind = match seed % 12 {
            0..=2 => Kind::Plain,
            3..=4 => Kind::Awkward,
            5..=6 => Kind::AwkwardMarch,
            7..=8 => Kind::AwkwardTextures,
            9..=10 => Kind::Long,
            _ => Kind::Guard,
        };
        // Sizes: whole groups, ragged edges in x (a group is 16 pixels wide) and y, one pixel, odd widths.
        let (w, h) = match (kind, seed % 5) {
            (Kind::Guard | Kind::Long, _) => (16 + r.u(20), 8 + r.u(10)),
            (_, 0) => (32, 16),
            (_, 1) => (1 + r.u(70), 1 + r.u(40)),
            (_, 2) => (1 + 2 * r.u(3), 1 + r.u(3)),
            (_, 3) => (16 * (1 + r.u(5)) + 1, 8 * (1 + r.u(4)) - 1),
            _ => (20 + r.u(100), 10 + r.u(50)),
        };
        let rare = [0.02, 0.1, 0.3][(seed % 3) as usize];
        let s = scene(&mut r, w, h, kind, rare);
        let placed = place(&mut gpu, &s);
        let want = run(&mut gpu, &p.t, &p.root, &p.forms[0].1, &s, &placed);
        let mut unwritten = 0;
        for px in want[0].chunks(4) {
            let which = if px[0] == UNWRITTEN {
                3
            } else if px[..3] == [0, 0, 0] {
                0
            } else if px[1] == 1.0f32.to_bits() && px[2] == 10000.0f32.to_bits() {
                1
            } else {
                2
            };
            reached[which] += 1;
            unwritten += u64::from(which == 3);
            let of_kind = by_kind.entry(format!("{kind:?}")).or_default();
            of_kind[which] += 1;
            if which == 2 {
                of_kind[4] += u64::from(px[..3].iter().any(|&x| f32::from_bits(x).is_infinite()));
                of_kind[5] += u64::from(px[..3].iter().any(|&x| f32::from_bits(x).is_nan()));
            }
            if which == 2 {
                for &x in &px[..3] {
                    let f = f32::from_bits(x);
                    odd[0] += u64::from(f == 0.0);
                    odd[1] += u64::from(f.is_infinite());
                    odd[2] += u64::from(f.is_nan());
                    values.insert(x);
                }
            }
        }
        // The translation ends a thread whose march passes its guard with nothing written, and a
        // group's other threads then read that thread's group memory, which nothing wrote: such a
        // scene's texels are compared all the same, and reported apart.
        for (form, pso) in &p.forms[1..] {
            let got = run(&mut gpu, &p.t, &p.root, pso, &s, &placed);
            let n = differences(&format!("{form} seed {seed} ({kind:?}, {w} x {h}, awkward {rare}, {unwritten} texels unwritten)"), &want[0], &got[0]);
            if n > 0 {
                println!("{form} seed {seed} ({kind:?}): {n} of {} words differ", want[0].len());
                bad += usize::from(form.starts_with("native"));
            }
            runs += 1;
        }
    }
    println!("{runs} runs compared, {bad} with differences");
    for (kind, n) in &by_kind {
        println!("  {kind}: texels of a miss {}, below the floor {}, marched {} (with an infinite word {}, with a NaN {}), unwritten {}", n[0], n[1], n[2], n[4], n[5], n[3]);
    }
    println!(
        "the translation's texels: {} of a miss, {} below the floor, {} marched, {} left unwritten by the guard; the marched words: {} zero, {} infinite, {} NaN, {} different values",
        reached[0],
        reached[1],
        reached[2],
        reached[3],
        odd[0],
        odd[1],
        odd[2],
        values.len()
    );
    assert_eq!(bad, 0, "the forms differ from the translation");
    assert!(seeds < 60 || (reached.iter().all(|&n| n > 100) && values.len() > 20_000), "the scenes reach too little");
}
