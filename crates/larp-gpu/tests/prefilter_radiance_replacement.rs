//! The replacement of `CS_ScreenProbes_PrefilterRadianceMips` (17e736204a05a105) against its
//! translation, on the card (`shaders/replace/prefilter_radiance_mips.hlsli`). It must leave the
//! translation's bits in every word of the seven targets: the harmonics' buffer and the three
//! mips' targets in both of their forms.
//!
//! A scene is an atlas of probes' radiance (8 x 8 texels a probe, 256 probes a row), the probes'
//! records (in use or not, a normal of three bytes), the probes' count as three factors, the two
//! scales, the firefly weight's k as a constant and a texel, and the flag that picks the mips'
//! form, from a seeded generator. Planted in every float input: zeros and negative zeros,
//! denormals, huge values, infinities, NaNs, negative values; counts of 0, odd counts (a group
//! with one probe), counts past the dispatch's groups and groups past the count; scales that put
//! the harmonics among the halves' denormals and past the halves' range; texel sizes that are
//! not one over the atlas' size; atlases smaller than the probes need.
//!
//! The replacement's tables (the texel and N.L of every mip sample, the direction of every texel)
//! are checked first: the source's `PREFILTER_COMPUTED` form computes them on the card as the
//! console code does, and the tables in the source must hold those words. With
//! `LARP_PREFILTER_TABLES=<file>` the test writes the card's values there (to put into the
//! source) and does not fail on a difference.
//!
//! Needs the title's console container, which stays out of the repository, and dxc:
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with 17e736204a05a105.compute.cdxil>
//! set DXC=<dxc.exe>
//! cargo test --release -p larp-gpu --test prefilter_radiance_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_SCENES` (120 seeds), `LARP_REPL_FIRST` (1), `LARP_REPL_TIME=1` to time the
//! translation and the replacement's forms, interleaved; `LARP_PREFILTER_ONLY=tables|floor` to
//! run only the tables' check, or only the timing of the translation against an empty program
//! and the pass's reads and writes alone.
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::too_many_arguments)]

mod native_harness;
use native_harness::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

const HASH: &str = "17e736204a05a105";
const FILE: &str = "17e736204a05a105.compute.hlsl";
/// What the targets hold before a run.
const UNTOUCHED: u32 = 0x7fc0_dead;
/// The harmonics' buffer: table 1 +0x40.
const HARMONICS: (u8, u32) = (1, 0x40);
/// Where the `PREFILTER_DUMP` forms put the tables, in dwords of the harmonics' buffer.
const DUMP: usize = 4096 / 4;

fn planted(r: &mut Rng, rare: f32, lo: f32, hi: f32) -> u32 {
    if !r.chance(rare) {
        return r.f(lo, hi).to_bits();
    }
    match r.u(14) {
        0 | 1 => 0,
        2 => 0x8000_0000,
        3 => 1 + r.u(0x007f_fffe),
        4 => 0x7f80_0000,
        5 => 0xff80_0000,
        6 => 0x7fc0_0000 | r.u(0x003f_ffff),
        7 => 0xffa0_0001,
        8 => r.f(1.0e18, 3.0e38).to_bits(),
        9 => r.f(-8.0, 0.0).to_bits(),
        10 => r.f(1.0e-8, 1.0e-4).to_bits(),
        11 => r.f(30_000.0, 140_000.0).to_bits(),
        12 => r.f(1.0e-30, 1.0e-20).to_bits(),
        _ => r.f(-1.0e30, -1.0e10).to_bits(),
    }
}

struct Shape {
    /// The probes' count as its three factors (the frame's two and the constants' one).
    factors: [u32; 3],
    groups: u32,
    atlas: (u32, u32),
    /// One over the atlas' size, or not.
    texel: [u32; 2],
    fmt: Fmt,
    /// How often a float input is a planted value.
    rare: f32,
    /// The scale written: its range.
    written: (f32, f32),
    packed: bool,
    /// Every probe in use and every input an ordinary value (for timings).
    plain: bool,
}

fn scene(r: &mut Rng, s: &Shape) -> Scene {
    let probes = s.groups * 2;
    let rows = probes.div_ceil(256).max(1);
    let (aw, ah) = s.atlas;
    let atlas = Tex::colours(s.fmt, aw, ah, |_, _| [planted(r, s.rare, 0.0, 4.0), planted(r, s.rare, 0.0, 4.0), planted(r, s.rare, 0.0, 4.0), planted(r, s.rare, 0.0, 4.0)]);
    let special = (s.rare * 4.0).min(0.5);
    let mut pick = |r: &mut Rng, lo: f32, hi: f32| if s.plain || !r.chance(special) { r.f(lo, hi).to_bits() } else { planted(r, 1.0, lo, hi) };

    let mut levels = vec![0x5a5a_5a5a; 64];
    levels[0] = pick(r, 0.25, 2.0);
    levels[1] = pick(r, s.written.0, s.written.1);

    let mut frame = vec![0x5a5a_5a5a; 512];
    frame[0x704 / 4] = s.factors[0];
    frame[0x708 / 4] = s.factors[1];
    frame[0x714 / 4] = s.texel[0];
    frame[0x718 / 4] = s.texel[1];

    let mut records = Vec::with_capacity(probes as usize * 3 + 64);
    for _ in 0..probes {
        let in_use = if s.plain || r.chance(0.8) {
            r.f(0.0, 1.0).to_bits()
        } else {
            [(-1.0f32).to_bits(), 0x8000_0000, 0, 0x7fc0_0000, 0xffc0_0001, 0x7f80_0000, 0xff80_0000, 1, 0x8000_0001, (-1.0e-30f32).to_bits()][r.u(10) as usize]
        };
        let normal = if s.plain || r.chance(0.8) {
            r.next() as u32
        } else {
            [0x0080_8080, 0x007f_7f7f, 0x00ff_8080, 0, 0xffff_ffff, 0x007f_ff00, 0x0080_00ff, 0x0000_7f80, 0x00ff_7f7f, 0x0100_0000][r.u(10) as usize]
        };
        records.extend_from_slice(&[0x5a5a_5a5a, in_use, normal]);
    }
    records.resize(records.len() + 64, 0x5a5a_5a5a);

    let k = pick(r, 0.0, 4.0);
    let k_texture = Tex::colours(Fmt::Rgba32F, 2, 2, |x, y| if (x, y) == (0, 0) { [k, 0x7fc0_0000, 0x7fc0_0000, 0x7fc0_0000] } else { [0x7fc0_0000; 4] });

    let mut constants = Words::random(r, 512, -1.5, 1.5);
    constants.u(0x2c, if s.packed { 1 + r.u(1000) } else { 0 });
    constants.u(0x1d0, pick(r, 0.0, 2.0));
    constants.u(0x1f4, s.factors[2]);

    let target = |w: u32, h: u32| View::RwTex(Tex::filled(Fmt::Rgba32F, w, h, UNTOUCHED));
    Scene {
        entries: vec![
            ((0, 0x2e0), View::Raw(levels)),
            ((0, 0x380), View::Raw(frame)),
            ((0, 0x460), View::Raw(records)),
            ((0, 0xa00), View::Tex(k_texture)),
            ((1, 0x20), View::Tex(atlas)),
            // (given a raw view after the scene is placed: `raw_harmonics`)
            (HARMONICS, View::RwTyped(vec![UNTOUCHED; (probes as usize * 14 + 16).max(DUMP + 1024)])),
            ((1, 0x60), target(512, rows * 2)),
            ((1, 0x80), target(256, rows)),
            ((1, 0xa0), target(512, rows * 2)),
            ((1, 0xc0), target(1024, rows * 4)),
            ((1, 0xe0), target(1024, rows * 4)),
            ((1, 0x100), target(256, rows)),
            ((1, 0x140), View::Raw(constants.0)),
        ],
        groups: [s.groups, 1, 1],
        root_constants: Vec::new(),
    }
}

const TARGETS: [&str; 7] = ["harmonics", "2 x 2 floats", "1 x 1 floats", "2 x 2 packed", "4 x 4 floats", "4 x 4 packed", "1 x 1 packed"];

/// The translation writes the harmonics through a raw view (`RWByteAddressBuffer`); the harness
/// makes written buffers typed ones. Puts a raw view of the buffer in its heap slot.
fn raw_harmonics(gpu: &Gpu, s: &Scene, p: &Placed) {
    let entry = s.entries.iter().position(|(at, _)| *at == HARMONICS).unwrap();
    let output = s.entries[..entry].iter().filter(|(_, v)| matches!(v, View::RwTyped(_) | View::RwTex(_))).count();
    let View::RwTyped(words) = &s.entries[entry].1 else { panic!("the harmonics' buffer") };
    let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { NumElements: words.len() as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
        },
    };
    // SAFETY: a live buffer and the heap slot the harness gave its entry.
    unsafe { gpu.device.CreateUnorderedAccessView(&p.outputs[output].1, None, Some(&d), gpu.slot(16 + entry as u32)) };
}

fn placed(gpu: &mut Gpu, s: &Scene, forms: &[Form]) -> Placed {
    let p = place_hiding(gpu, s, &hidden_views(forms));
    raw_harmonics(gpu, s, &p);
    p
}

/// A scene of `probes` probes, all in use, with ordinary values: for timings and the tables.
fn plain_scene(probes: u32, packed: bool) -> Scene {
    let groups = probes.div_ceil(2);
    let rows = (groups * 2).div_ceil(256);
    let atlas = (2048, rows * 8);
    let shape = Shape {
        factors: [probes, 1, 1],
        groups,
        atlas,
        texel: [(1.0 / atlas.0 as f32).to_bits(), (1.0 / atlas.1 as f32).to_bits()],
        fmt: Fmt::Rgba16F,
        rare: 0.0,
        written: (0.5, 2.0),
        packed,
        plain: true,
    };
    scene(&mut Rng(7), &shape)
}

/// Black probes whose normals lie near an axis: the scale written is 0, so every texel's colour
/// is +0, and a harmonic's factor has one sign at all 64 texels of a probe (the texels'
/// directions are a hemisphere). Every sum is then a sum of zeros whose sign depends on how the
/// first term is added: the console and the translation add it to a cleared sum and get +0.
fn black_scene(probes: u32) -> Scene {
    // Normals along -z, +z, -y, +y, -x, +x (a byte of 0x7f or 0x80 is the nearest to 0), and two ordinary ones.
    const NORMALS: [u32; 8] = [0x0000_7f80, 0x00ff_8080, 0x0080_007f, 0x007f_ff80, 0x0080_7f00, 0x007f_80ff, 0x0012_3456, 0x00c0_40a0];
    let mut s = plain_scene(probes, false);
    for (at, view) in &mut s.entries {
        let View::Raw(words) = view else { continue };
        if *at == (0, 0x2e0) {
            words[1] = 0;
        }
        if *at == (0, 0x460) {
            for (i, record) in words.chunks_mut(3).take(probes as usize).enumerate() {
                record[2] = NORMALS[i % NORMALS.len()];
            }
        }
    }
    s
}

/// The tables of the source against what its computed form gives on the card.
fn check_tables(gpu: &mut Gpu, forms: &[Form]) -> usize {
    let lists = &forms[1].host;
    let computed = form(gpu, "computed, dump", lists, &compile(FILE, &["PREFILTER_COMPUTED=1", "PREFILTER_DUMP=1"]), false);
    let tables = form(gpu, "tables, dump", lists, &compile(FILE, &["PREFILTER_DUMP=1"]), false);
    let s = plain_scene(1, false);
    let p = placed(gpu, &s, forms);
    let card = run_form(gpu, &computed, &s, &p).swap_remove(0);
    let held = run_form(gpu, &tables, &s, &p).swap_remove(0);
    let samples = &card[DUMP..DUMP + 168 * 4];
    let directions = &card[DUMP + 168 * 4..DUMP + 168 * 4 + 192];
    assert!(samples.iter().chain(directions).all(|&w| w != UNTOUCHED), "the computed form wrote every table word");

    // How far the samples are from changing: the least N.L that counts, and the least distance
    // of a sample's position from a texel's edge (in texels).
    let (mut least_nol, mut least_edge, mut counted) = (f32::MAX, f32::MAX, 0);
    for e in samples.chunks(4) {
        let nol = f32::from_bits(e[0]);
        if nol > 0.0 {
            counted += 1;
            least_nol = least_nol.min(nol);
            for at in [f32::from_bits(e[2]), f32::from_bits(e[3])] {
                // (positions below 0 or from 8 on are held to the border texel: no edge there)
                if at > 0.0 && at < 8.0 {
                    least_edge = least_edge.min((at - at.round()).abs());
                }
            }
        }
    }
    println!("tables: {counted} of 168 samples count; the least N.L that counts {least_nol:e}; the nearest a sample comes to a texel's edge {least_edge:e} texels");

    if let Some(path) = std::env::var_os("LARP_PREFILTER_TABLES") {
        let mut text = String::new();
        for (name, words) in [
            ("nol", samples.chunks(4).map(|e| format!("0x{:08x}u", e[0])).collect::<Vec<_>>()),
            ("texel", samples.chunks(4).map(|e| format!("{}u", e[1])).collect()),
            ("dir", directions.iter().map(|w| format!("0x{w:08x}u")).collect()),
        ] {
            for row in words.chunks(8) {
                text.push_str(&format!("{name} {}\n", row.join(" ")));
            }
        }
        std::fs::write(&path, text).unwrap();
        println!("tables: the card's values written to {}", std::path::Path::new(&path).display());
    }
    let mut bad = 0;
    for (i, (c, h)) in samples.chunks(4).zip(held[DUMP..].chunks(4)).enumerate() {
        if c[..2] != h[..2] {
            if bad < 8 {
                println!("  tables: sample {i} (row {}, sample {}): the card {:#010x} texel {}, the source {:#010x} texel {}", i / 8, i % 8, c[0], c[1], h[0], h[1]);
            }
            bad += 1;
        }
    }
    bad += differences("tables: directions", directions, &held[DUMP + 168 * 4..DUMP + 168 * 4 + 192]);
    println!("tables: {bad} entries differ from the card's");
    bad
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, dxc and the title's console container (LARP_REPL_CORPUS)"]
fn prefilter_replacement_writes_what_the_translation_writes() {
    let mut gpu = Gpu::new();
    let only = std::env::var("LARP_PREFILTER_ONLY").unwrap_or_default();
    let forms = forms(&gpu, HASH, FILE, &[]);
    assert_eq!(forms.len(), 3, "a translation, a plain and a direct form");
    let lists = forms[1].host.clone();
    let direct = forms[2].host.clone();

    if only == "floor" || std::env::var_os("LARP_REPL_TIME").is_some() {
        // The translation against an empty program and against the pass's reads and writes alone.
        let empty = form(&gpu, "empty", &direct, &compile(FILE, &["LARP_DIRECT_CONSTANTS=1", "PREFILTER_EMPTY=1"]), true);
        let floor = form(&gpu, "reads and writes", &direct, &compile(FILE, &["LARP_DIRECT_CONSTANTS=1", "PREFILTER_FLOOR=1"]), true);
        for probes in [6420, 14400] {
            for packed in [true, false] {
                let s = plain_scene(probes, packed);
                let p = placed(&mut gpu, &s, &forms);
                time_forms(&mut gpu, &format!("floor: {probes} probes, mips {}", if packed { "packed" } else { "floats" }), &[&forms[0], &empty, &floor], &s, &p, 15);
            }
        }
        if only == "floor" {
            return;
        }
    }

    let table_differences = check_tables(&mut gpu, &forms);
    if only == "tables" {
        assert!(table_differences == 0 || std::env::var_os("LARP_PREFILTER_TABLES").is_some(), "the source's tables are not the card's");
        return;
    }

    // The source's other forms run beside the two built ones on every fourth seed: the computed
    // form (the console's operations, one for one), the harmonics' tree in two steps, and the
    // halves narrowed to their bits and widened as the console does.
    let computed = form(&gpu, "computed", &direct, &compile(FILE, &["LARP_DIRECT_CONSTANTS=1", "PREFILTER_COMPUTED=1"]), true);
    let tree_two = form(&gpu, "two-step tree", &direct, &compile(FILE, &["LARP_DIRECT_CONSTANTS=1", "PREFILTER_TREE_TWO=1"]), true);
    let console_halves = form(&gpu, "console halves", &direct, &compile(FILE, &["LARP_DIRECT_CONSTANTS=1", "PREFILTER_CONSOLE_HALVES=1"]), true);

    let seeds: u64 = std::env::var("LARP_REPL_SCENES").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
    let first: u64 = std::env::var("LARP_REPL_FIRST").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let (mut bad, mut runs, mut words) = (0, 0, 0usize);

    // The sums' first terms, on black probes. The control is the source with a literal 0 under
    // its sums (`PREFILTER_LITERAL_ZERO`): the card makes a bare product of the first
    // `mad(a, b, 0.0)` and a -0 stays -0. It must differ here, or the source's account of the
    // 20 runs in 330 that differed before `runtime_zero` is wrong.
    {
        const PROBES: u32 = 64;
        let literal_zero = form(&gpu, "literal zero (the control)", &direct, &compile(FILE, &["LARP_DIRECT_CONSTANTS=1", "PREFILTER_LITERAL_ZERO=1"]), true);
        let s = black_scene(PROBES);
        let p = placed(&mut gpu, &s, &forms);
        let want = run_form(&mut gpu, &forms[0], &s, &p);
        let harmonics = &want[0][..PROBES as usize * 14];
        assert!(harmonics.iter().all(|&w| w == 0), "black probes: the translation writes +0 in every half of every probe");
        for f in &forms[1..] {
            let got = run_form(&mut gpu, f, &s, &p);
            let mut n = 0;
            for (i, (w, g)) in want.iter().zip(&got).enumerate() {
                n += differences(&format!("{} black probes, {}", f.name, TARGETS[i]), w, g);
                words += w.len();
            }
            if n > 0 {
                println!("{} black probes: {n} words differ", f.name);
                bad += 1;
            }
            runs += 1;
        }
        let got = run_form(&mut gpu, &literal_zero, &s, &p);
        let control = differences("the control, black probes, harmonics", harmonics, &got[0][..PROBES as usize * 14]);
        println!("black probes: the control differs in {control} words of {}", harmonics.len());
        assert!(control > 0, "the control (a literal 0 under the sums) wrote the translation's words: the first terms are not what differed");
    }
    // The translation's halves of harmonics: zero, among the halves' denormals, at the range's end, other.
    let mut halves = [0u64; 4];
    // Its mips' float words: ordinary, zero, infinite, NaN; its packed words.
    let mut floats = [0u64; 4];
    let mut packed_words = 0u64;
    let mut values = std::collections::HashSet::new();
    let mut probes_written = 0u64;
    for seed in first..first + seeds {
        let mut r = Rng(seed ^ 0x17e7_3620 << 20);
        let count = match seed % 8 {
            0 => 2,
            1 => 1,
            2 => 1 + 2 * r.u(12),
            3 => 250 + r.u(20),
            4 => 0,
            _ => 1 + r.u(90),
        };
        // Groups: what the count needs, more (threads past the count), or fewer.
        let groups = match seed % 5 {
            1 => count.div_ceil(2) + 1 + r.u(2),
            3 => (count / 4).max(1),
            _ => count.div_ceil(2).max(1),
        };
        let factors = match seed % 7 {
            0 => [1, 1, count],
            1 if count % 2 == 0 => [2, count / 2, 1],
            2 => [1, count, 1],
            // A product past 32 bits that wraps to the count.
            5 if count > 0 => [0x8000_0001, count, 1 + 2 * (count % 2)],
            _ => [count, 1, 1],
        };
        let rows = (groups * 2).div_ceil(256).max(1);
        // The atlas the probes need, or (one seed in nine) a smaller one.
        let atlas = if seed % 9 == 8 { (8 * (1 + r.u(6)), 8) } else { (2048, rows * 8) };
        let texel = if seed % 6 == 5 {
            [r.f(0.0, 0.004).to_bits(), r.f(0.0, 0.2).to_bits()]
        } else {
            [(1.0 / atlas.0 as f32).to_bits(), (1.0 / atlas.1 as f32).to_bits()]
        };
        let shape = Shape {
            factors,
            groups,
            atlas,
            texel,
            fmt: if seed % 3 == 0 { Fmt::Rgba16F } else { Fmt::Rgba32F },
            rare: [0.0, 0.002, 0.02, 0.3][(seed % 4) as usize],
            // Ordinary, among the halves' denormals, past the halves' range.
            written: [(0.25, 4.0), (1.0e-6, 1.0e-3), (0.25, 4.0), (3.0e3, 3.0e6), (0.0, 1.0)][(seed % 5) as usize],
            packed: seed % 2 == 1,
            plain: false,
        };
        let s = scene(&mut r, &shape);
        let p = placed(&mut gpu, &s, &forms);
        let want = run_form(&mut gpu, &forms[0], &s, &p);
        for h in want[0][..(groups as usize * 2 * 14).min(DUMP)].chunks(14).filter(|e| e[0] != UNTOUCHED) {
            probes_written += 1;
            for half in h.iter().flat_map(|w| [w & 0xffff, w >> 16]) {
                halves[if half & 0x7fff == 0 { 0 } else if half & 0x7c00 == 0 { 1 } else if half & 0x7fff == 0x7bff { 2 } else { 3 }] += 1;
                values.insert(half);
            }
        }
        for (i, t) in want.iter().enumerate().skip(1) {
            for px in t.chunks(4).filter(|px| px[0] != UNTOUCHED) {
                if TARGETS[i].ends_with("packed") {
                    packed_words += 1;
                    values.insert(px[0]);
                } else {
                    for &x in &px[..3] {
                        let f = f32::from_bits(x);
                        floats[if f.is_nan() { 3 } else if f == 0.0 { 1 } else if f.is_infinite() { 2 } else { 0 }] += 1;
                        values.insert(x);
                    }
                }
            }
        }
        let mut others: Vec<&Form> = forms[1..].iter().collect();
        if seed % 4 == 0 {
            others.extend([&computed, &tree_two, &console_halves]);
        }
        for f in others {
            let got = run_form(&mut gpu, f, &s, &p);
            let mut n = 0;
            for (i, (w, g)) in want.iter().zip(&got).enumerate() {
                n += differences(&format!("{} seed {seed} ({count} probes, {groups} groups, planted {}), {}", f.name, shape.rare, TARGETS[i]), w, g);
                words += w.len();
            }
            if n > 0 {
                println!("{} seed {seed}: {n} words differ", f.name);
                bad += 1;
            }
            runs += 1;
        }
    }
    println!("{runs} runs compared ({words} words), {bad} with differences");
    println!(
        "the translation wrote {probes_written} probes; halves of harmonics: {} zero, {} among the halves' denormals, {} at the range's end, {} other; mips' float words: {} ordinary, {} zero, {} infinite, {} NaN; {packed_words} packed words; {} different values",
        halves[0],
        halves[1],
        halves[2],
        halves[3],
        floats[0],
        floats[1],
        floats[2],
        floats[3],
        values.len()
    );

    if std::env::var_os("LARP_REPL_TIME").is_some() {
        let plain_computed = form(&gpu, "computed, plain", &lists, &compile(FILE, &["PREFILTER_COMPUTED=1"]), false);
        for probes in [6420, 14400] {
            for packed in [true, false] {
                let s = plain_scene(probes, packed);
                let p = placed(&mut gpu, &s, &forms);
                let all = [&forms[0], &forms[1], &forms[2], &tree_two, &console_halves, &computed, &plain_computed];
                time_forms(&mut gpu, &format!("{probes} probes, mips {}", if packed { "packed" } else { "floats" }), &all, &s, &p, 15);
            }
        }
    }
    assert_eq!(bad, 0, "the replacement differs from the translation");
    assert!(table_differences == 0 || std::env::var_os("LARP_PREFILTER_TABLES").is_some(), "the source's tables are not the card's");
    assert!(
        seeds < 60 || (values.len() > 20_000 && halves[1] > 1000 && halves[2] > 1000 && halves[3] > 10_000 && floats[0] > 10_000 && packed_words > 5_000),
        "the scenes reach too little"
    );
}
