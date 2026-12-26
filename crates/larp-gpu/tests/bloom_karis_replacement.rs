//! The bloom's two downsampling programs as native code against their translations, on the
//! card: `CS_BloomDownsampleKaris` (93cbd0fbe56c13e3) and
//! `CS_BloomDownsampleKarisWithOpticalMask` (84cab312955c0693), one source
//! (`shaders/replace/bloom_karis_downsample.hlsli`; the second with `BLOOM_OPTICAL_MASK`). Each
//! form the build makes of each main file must leave the translation's bits in every word of
//! the target: the plain form (constants through the lists) and, for 84cab312955c0693, whose
//! main file names its constants with `LARP_DIRECT_VIEW`, the direct form (constants on a root
//! view; it is given lists without that view's entry).
//!
//! A scene is a source, a target of half its size or of a size of its own, the pass's
//! constants and the exposure, from a seeded generator. Sources are 32-bit floats (every bit
//! pattern can be planted) or half floats (the kind the title filters). Planted: zeros,
//! negative zeros, denormals, huge values whose weights underflow, infinities and NaNs in
//! the source; weights' constants that make a box's weights sum to zero; targets whose
//! size is no multiple of the group's 14 pixels; the mask's ramps below their floor, past
//! both ends of their stretches and with NaN parameters.
//!
//! Needs the title's console containers, which stay out of the repository, and dxc:
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with 93cbd0fbe56c13e3.compute.cdxil and 84cab312955c0693.compute.cdxil>
//! set DXC=<dxc.exe>
//! cargo test --release -p larp-gpu --test bloom_karis_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_SCENES` (120 seeds a program), `LARP_REPL_FIRST` (1), `LARP_REPL_TIME=1`
//! to time the forms, interleaved, on the chain's sizes.
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss)]

mod native_harness;
use native_harness::*;

const PLAIN: &str = "93cbd0fbe56c13e3";
const MASKED: &str = "84cab312955c0693";

/// A float for a source texel or a constant: mostly an ordinary HDR value, sometimes one of
/// the planted kinds.
fn planted(r: &mut Rng, rare: f32) -> u32 {
    if !r.chance(rare) {
        return r.f(0.0, 4.0).to_bits();
    }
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
        10 => r.f(100.0, 70_000.0).to_bits(),
        _ => r.f(-1.0e30, -1.0e10).to_bits(),
    }
}

/// The pass on a target of `w` x `h` pixels: the source of `sw` x `sh` as `fmt`, the target as
/// `out`, with `rare` the share of planted values in the source and the constants. `plain`:
/// the constants as the title has them (the texel 1 / target size, a positive k, exposure and
/// floor), for timings.
fn scene(r: &mut Rng, w: u32, h: u32, sw: u32, sh: u32, fmt: Fmt, out: Fmt, rare: f32, plain: bool) -> Scene {
    let source = Tex::colours(fmt, sw, sh, |_, _| [planted(r, rare), planted(r, rare), planted(r, rare), planted(r, rare)]);
    let parameters = Tex::colours(Fmt::Rgba32F, 8, 2, |_, _| [planted(r, rare), planted(r, rare), planted(r, rare), planted(r, rare)]);
    // The constants: the colour scale and alpha, the texel, the weights' k; the mask's from 0x20.
    let mut k = Words::random(r, 256, -1.5, 1.5);
    for at in (0..16).step_by(4) {
        k.f(at, r.f(0.0, 2.0));
    }
    // Mostly the title's texel, 1 / target size; sometimes another.
    let (tx, ty) = if plain || r.chance(0.8) { (1.0 / w as f32, 1.0 / h as f32) } else { (r.f(-0.01, 0.05), r.f(-0.01, 0.05)) };
    k.f(0x10, tx).f(0x14, ty);
    k.f(0x1c, if plain || r.chance(0.7) { r.f(0.0, 2.0) } else { r.f(-3.0, 0.0) });
    // The mask's floor: mostly small.
    k.f(0xb0, if plain || r.chance(0.7) { r.f(0.0, 0.2) } else { r.f(-1.0, 1.0) });
    for at in (0..0xc0).step_by(4) {
        if r.chance(rare) {
            k.u(at, planted(r, 1.0));
        }
    }
    let mut exposure = vec![0x5a5a_5a5a; 64];
    exposure[0] = if plain || r.chance(0.8) { r.f(0.0, 8.0).to_bits() } else { planted(r, 1.0) };
    Scene {
        entries: vec![
            ((0, 0x80), View::Raw(exposure)),
            ((1, 0x00), View::Tex(parameters)),
            ((1, 0x20), View::Tex(source)),
            ((1, 0x40), View::RwTex(Tex::filled(out, w, h, 0x7fc0_dead))),
            ((1, 0x80), View::Raw(k.0)),
        ],
        groups: [w.div_ceil(14), h.div_ceil(14), 1],
        root_constants: Vec::new(),
    }
}

struct Program {
    name: &'static str,
    /// The translation, the replacement's plain form and, where it has one, its direct form.
    forms: Vec<Form>,
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, dxc and the title's console containers (LARP_REPL_CORPUS)"]
fn bloom_downsample_replacements_write_what_the_translations_write() {
    let mut gpu = Gpu::new();
    let programs: Vec<Program> = [PLAIN, MASKED]
        .into_iter()
        .map(|name| {
            // One source (bloom_karis_downsample.hlsli); each program's main file as the build compiles it.
            let forms = forms(&gpu, name, &format!("{name}.compute.hlsl"), &[]);
            assert_eq!(forms.len(), if name == MASKED { 3 } else { 2 }, "{name}: a translation, a plain and (masked) a direct form");
            Program { name, forms }
        })
        .collect();

    let seeds: u64 = std::env::var("LARP_REPL_SCENES").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
    let first: u64 = std::env::var("LARP_REPL_FIRST").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let mut bad = 0;
    let mut runs = 0;
    let mut kinds = [0u64; 4];
    let mut values = std::collections::HashSet::new();
    for p in &programs {
        for seed in first..first + seeds {
            let mut r = Rng(seed ^ u64::from(p.name.as_bytes()[0]) << 32);
            // Sizes: whole groups, ragged edges, one pixel; the source twice the target or not.
            let (w, h) = match seed % 6 {
                0 => (28, 14),
                1 => (1 + r.u(60), 1 + r.u(40)),
                2 => (1, 1),
                3 => (14 * (1 + r.u(4)) + 1, 14 * (1 + r.u(3)) - 1),
                _ => (8 + r.u(90), 8 + r.u(50)),
            };
            let (sw, sh) = if seed % 5 == 4 { (1 + r.u(150), 1 + r.u(90)) } else { (2 * w, 2 * h) };
            let fmt = if seed % 3 == 0 { Fmt::Rgba16F } else { Fmt::Rgba32F };
            let out = if seed % 7 == 6 { Fmt::Rgba16F } else { Fmt::Rgba32F };
            let rare = [0.0, 0.02, 0.2, 0.6][(seed % 4) as usize];
            let s = scene(&mut r, w, h, sw, sh, fmt, out, rare, false);
            let placed = place_hiding(&mut gpu, &s, &hidden_views(&p.forms));
            let want = run_form(&mut gpu, &p.forms[0], &s, &placed);
            assert!(want[0].iter().all(|&x| x != 0x7fc0_dead) || out == Fmt::Rgba16F, "{} seed {seed}: the translation left a texel unwritten", p.name);
            // What the scenes reach, counted over the colour words of 32-bit targets: ordinary
            // values, zeros (a result that was not finite), and results held at the top.
            if out == Fmt::Rgba32F {
                for px in want[0].chunks(4) {
                    for &x in &px[..3] {
                        let f = f32::from_bits(x);
                        kinds[if f.is_nan() { 3 } else if f == 0.0 { 1 } else if f.is_infinite() { 2 } else { 0 }] += 1;
                        values.insert(x);
                    }
                }
            }
            for f in &p.forms[1..] {
                let form = &f.name;
                let got = run_form(&mut gpu, f, &s, &placed);
                let n = differences(&format!("{} {form} seed {seed} ({w} x {h} from {sw} x {sh} {fmt:?}, target {out:?}, planted {rare})", p.name), &want[0], &got[0]);
                if n > 0 {
                    println!("{} {form} seed {seed}: {n} of {} words differ", p.name, want[0].len());
                    bad += 1;
                }
                runs += 1;
            }
        }
    }
    println!("{runs} runs compared, {bad} with differences");
    println!(
        "the translations' colour words: {} ordinary, {} zero, {} infinite, {} NaN; {} different values",
        kinds[0],
        kinds[1],
        kinds[2],
        kinds[3],
        values.len()
    );

    if std::env::var_os("LARP_REPL_TIME").is_some() {
        // Both programs on the chain's sizes at 2560 x 1440 (the masked step makes 1280 x 720, the
        // plain ones the four below it) and at 1707 x 960. The card is kept busy for a moment before
        // each size, and a list holds as many dispatches as take about 8 ms, so that the clock of an
        // idle card is not what is measured.
        let rounds = 15;
        for p in &programs {
            for (w, h) in [(1280, 720), (854, 480), (640, 360), (427, 240), (320, 180), (160, 90), (80, 45)] {
                let mut r = Rng(7);
                let s = scene(&mut r, w, h, 2 * w, 2 * h, Fmt::Rgba16F, Fmt::Rgba16F, 0.0, true);
                let placed = place_hiding(&mut gpu, &s, &hidden_views(&p.forms));
                let all: Vec<&Form> = p.forms.iter().collect();
                time_forms(&mut gpu, &format!("{} target {w} x {h}", p.name), &all, &s, &placed, rounds);
            }
        }
    }
    assert_eq!(bad, 0, "replacements differ from the translations");
    assert!(seeds < 60 || (values.len() > 100_000 && kinds[1] > 1000), "the scenes reach too little");
}
