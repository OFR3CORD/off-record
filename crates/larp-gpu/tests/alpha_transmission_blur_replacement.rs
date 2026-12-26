//! The replacements of the see-through layer's two Gaussian blur programs against their
//! translations, on the card: `CS_AlphaTransmissionBlurGaussianX` (3d002bca51069e01) and
//! `CS_AlphaTransmissionBlurGaussianY` (f753697c1c03772b), one source
//! (`shaders/replace/alpha_transmission_blur.hlsli`). Each must leave the translation's bits
//! in every word of the target.
//!
//! A scene is a source, a target (of the source's size or not), the exposure, the scale, the
//! weights' k and its flag, and the sizes' buffer with the pass's entry, from a seeded
//! generator. Planted in the source and the constants: zeros and negative zeros (a texel of
//! zeros counts no weight), denormals, huge values, infinities, NaNs, values whose halves
//! overflow or fall among the half denormals; targets smaller than their groups cover, of
//! one pixel, and larger than the source.
//!
//! Needs the title's console containers, which stay out of the repository, and dxc:
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with 3d002bca51069e01.compute.cdxil and f753697c1c03772b.compute.cdxil>
//! set DXC=<dxc.exe>
//! cargo test --release -p larp-gpu --test alpha_transmission_blur_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_SCENES` (120 seeds a program), `LARP_REPL_FIRST` (1), `LARP_REPL_TIME=1`
//! to time the translation and the replacement, interleaved.
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss)]

mod native_harness;
use native_harness::*;

const ALONG_X: &str = "3d002bca51069e01";
const ALONG_Y: &str = "f753697c1c03772b";

fn planted(r: &mut Rng, rare: f32) -> u32 {
    if !r.chance(rare) {
        return r.f(0.0, 4.0).to_bits();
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
        // Among the half denormals and at the halves' top.
        10 => r.f(1.0e-8, 1.0e-4).to_bits(),
        11 => r.f(30_000.0, 140_000.0).to_bits(),
        12 => r.f(1.0e-30, 1.0e-20).to_bits(),
        _ => r.f(-1.0e30, -1.0e10).to_bits(),
    }
}

/// The pass on a target of `w` x `h` pixels from a source of `sw` x `sh`. `plain`: constants as
/// the title would have them (for timings).
fn scene(r: &mut Rng, w: u32, h: u32, sw: u32, sh: u32, fmt: Fmt, out: Fmt, rare: f32, plain: bool) -> Scene {
    // A texel in six is all zeros where values are planted: it counts no weight.
    let source = Tex::colours(fmt, sw, sh, |_, _| {
        if rare > 0.0 && r.chance(0.15) {
            [if r.chance(0.5) { 0 } else { 0x8000_0000 }, 0, 0, 0]
        } else {
            [planted(r, rare), planted(r, rare), planted(r, rare), planted(r, rare)]
        }
    });
    let pick = |r: &mut Rng, lo: f32, hi: f32| if plain || !r.chance((rare * 4.0).min(0.5)) { r.f(lo, hi).to_bits() } else { planted(r, 1.0) };
    let mut levels = vec![0x5a5a_5a5a; 64];
    levels[0] = pick(r, 0.0, 8.0);
    levels[1] = pick(r, 0.0, 2.0);
    let k = pick(r, 0.0, 2.0);
    let k_texture = Tex::colours(Fmt::Rgba32F, 2, 2, |x, y| if (x, y) == (0, 0) { [k, 0x7fc0_0000, 0x7fc0_0000, 0x7fc0_0000] } else { [0x7fc0_0000; 4] });
    let entry = if plain { 0 } else { r.u(4) };
    let mut sizes = vec![0x0000_5a5a; 64];
    sizes[(entry * 8) as usize] = w;
    sizes[(entry * 8 + 1) as usize] = h;
    let mut constants = Words::random(r, 256, -1.5, 1.5);
    constants.u(0x38, if plain || r.chance(0.7) { 1 + r.u(3) } else { 0 });
    Scene {
        entries: vec![
            ((0, 0x4c0), View::Raw(levels)),
            ((0, 0x13e0), View::Tex(k_texture)),
            ((1, 0x00), View::Raw(sizes)),
            ((1, 0x20), View::Tex(source)),
            ((1, 0x40), View::RwTex(Tex::filled(out, w.div_ceil(8) * 8, h.div_ceil(8) * 8, 0x7fc0_dead))),
            ((1, 0x60), View::Raw(constants.0)),
        ],
        groups: [w.div_ceil(8), h.div_ceil(8), 1],
        root_constants: vec![entry],
    }
}

struct Program {
    name: &'static str,
    /// The translation, the replacement's plain form and its direct form.
    forms: Vec<Form>,
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, dxc and the title's console containers (LARP_REPL_CORPUS)"]
fn blur_replacements_write_what_the_translations_write() {
    let mut gpu = Gpu::new();
    let programs: Vec<Program> = [ALONG_X, ALONG_Y]
        .into_iter()
        .map(|name| {
            let forms = forms(&gpu, name, &format!("{name}.compute.hlsl"), &[]);
            assert_eq!(forms.len(), 3, "{name}: a translation, a plain and a direct form");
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
            let (w, h) = match seed % 6 {
                0 => (16, 16),
                1 => (1 + r.u(40), 1 + r.u(40)),
                2 => (1, 1),
                3 => (8 * (1 + r.u(4)) + 1, 8 * (1 + r.u(3)) - 1),
                _ => (4 + r.u(70), 4 + r.u(50)),
            };
            let (sw, sh) = if seed % 5 == 4 { (1 + r.u(60), 1 + r.u(40)) } else { (w, h) };
            let fmt = if seed % 3 == 0 { Fmt::Rgba16F } else { Fmt::Rgba32F };
            let out = if seed % 7 == 6 { Fmt::Rgba16F } else { Fmt::Rgba32F };
            let rare = [0.0, 0.002, 0.02, 0.3][(seed % 4) as usize];
            let s = scene(&mut r, w, h, sw, sh, fmt, out, rare, false);
            let placed = place_hiding(&mut gpu, &s, &hidden_views(&p.forms));
            let want = run_form(&mut gpu, &p.forms[0], &s, &placed);
            if out == Fmt::Rgba32F {
                for px in want[0].chunks(4) {
                    if px[0] == 0x7fc0_dead {
                        continue;
                    }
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
        let rounds = 15;
        for p in &programs {
            for (w, h) in [(2560, 1440), (1280, 720), (854, 480), (640, 360), (320, 180)] {
                let mut r = Rng(7);
                let s = scene(&mut r, w, h, w, h, Fmt::Rgba16F, Fmt::Rgba16F, 0.0, true);
                let placed = place_hiding(&mut gpu, &s, &hidden_views(&p.forms));
                let all: Vec<&Form> = p.forms.iter().collect();
                time_forms(&mut gpu, &format!("{} target {w} x {h}", p.name), &all, &s, &placed, rounds);
            }
        }
    }
    assert_eq!(bad, 0, "replacements differ from the translations");
    assert!(seeds < 60 || (values.len() > 50_000 && kinds[0] > kinds[3]), "the scenes reach too little");
}
