//! Four replacements held against the title's own programs on what the game bound: the final
//! gather's two (2dc364df5d3278b8, 940c2635dc1312f4), the lighting history (34fb51b8a0312e82) and
//! the material masks (f0c91b4d2578f5bf), whose powers of 0, directions of nothing, specular curve
//! and integer textures were put right on 2026-12-26 (after Darner 024aed9c and cd1ef4ba).
//!
//! They are not bit for bit the title's (their sums are not `precise`), so each output is read as what
//! it holds and a texel counts as far off where it is visibly not the title's ([`far`]). Each pass
//! runs as the title's translation, as the replacement before the repairs and as it is now:
//!
//! - as recorded: now no texel more is far off than before (but for one in a thousand, which a
//!   rounding may tip over a random choice), and nothing is broken (no number, endless) that the
//!   title has whole. The masks must come closer: their curve was wrong;
//! - with zeros planted where they were broken ([`plant`]: powers of 0 of a 0, a bent normal
//!   without length, eyes without axes): the old form must fail there, or the plant reaches nothing and
//!   the test says so; the new one must hold.
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with <hash>.compute.cdxil>
//! set LARP_REPL_CAPTURES=<folder with m1, m2, ..>   whose directly bound constants were lost
//! set LARP_REPL_CONSTANTS=<a whole recording of 34fb51b8a0312e82 (m1\34fb51b8a0312e82), whose constants they get>
//! set LARP_REPL_OLD=<folder with the four sources before the repairs>
//! set DXC=<dxc.exe>
//! cargo test --release -p larp-gpu --test gather_and_masks_replacement -- --ignored --nocapture --test-threads=1
//! ```
#![cfg(windows)]
#![allow(clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::cast_sign_loss)]

mod native_harness;
use std::path::{Path, PathBuf};

use native_harness::capture::*;
use native_harness::*;

const GATHER: &str = "2dc364df5d3278b8";
const GATHER_THROUGH: &str = "940c2635dc1312f4";
const HISTORY: &str = "34fb51b8a0312e82";
const MASKS: &str = "f0c91b4d2578f5bf";

fn folder(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set (the head of this file says to what)")))
}

/// The constant views read through root views that a recording of `LARP_REPL_CAPTURES` lacks, from a
/// whole one: the frame's (3,424 bytes), the pass's settings (544) and the picture's (832). The
/// others it has.
fn give_constants(pass: &mut Pass, whole: &Pass) {
    for (table, entry, to) in pass.direct.clone() {
        let from = match to.len {
            3424 => whole.entry_bytes(0, 123),
            544 => whole.entry_bytes(1, 28),
            832 => whole.entry_bytes(0, 120),
            _ => continue,
        };
        let n = from.len.min(to.len);
        assert!(n >= 512, "entry {entry} of table {table}: {n} bytes");
        pass.data[to.at..to.at + to.len].fill(0);
        pass.data[to.at..to.at + n].copy_from_slice(&whole.data[from.at..from.at + n]);
    }
}

fn set_f(pass: &mut Pass, at: usize, v: f32) {
    pass.set_u(at, v.to_bits());
}

/// Whether zeros are planted at pixel (x, y): every other square of 32.
fn planted_at(x: u32, y: u32) -> bool {
    (x / 32 + y / 32) % 2 == 0
}

/// The one level of the texture an entry shows: its resource, and that level.
fn only_level(pass: &Pass, table: u8, entry: u32) -> (usize, Sub) {
    let res = pass.entry_texture(table, entry);
    let Res::Texture { subs, .. } = &pass.res[res] else { panic!("a texture") };
    assert_eq!(subs.len(), 1, "entry {entry} of table {table}: one level");
    (res, subs[0].clone())
}

/// The bent normals (a table's entry, R10G10B10A2) as four half floats a texel, those of the
/// planted squares without length: 0.5 in each channel, which the program takes for 0.
fn bent_normals_of_no_length(pass: &mut Pass, table: u8, entry: u32) {
    let (res, sub) = only_level(pass, table, entry);
    let pitch = (sub.w * 8).next_multiple_of(256);
    let at = pass.data.len();
    pass.data.resize(at + (pitch * sub.h) as usize, 0);
    for y in 0..sub.h {
        for x in 0..sub.w {
            let packed = pass.u(sub.before.at + (y * sub.pitch + 4 * x) as usize);
            let channel = |k: u32| {
                let v = if planted_at(x, y) { 0.5 } else { (packed >> (10 * k) & 1023) as f32 / 1023.0 };
                half(v)
            };
            let words = [channel(0) | channel(1) << 16, channel(2) | half(1.0) << 16];
            let to = at + (y * pitch + 8 * x) as usize;
            pass.set_u(to, words[0]);
            pass.set_u(to + 4, words[1]);
        }
    }
    const HALVES: u32 = 10; // R16G16B16A16_FLOAT
    let len = (pitch * sub.h) as usize;
    if let Res::Texture { format, subs, .. } = &mut pass.res[res] {
        *format = HALVES;
        subs[0] = Sub { format: HALVES, pitch, before: Blob { at, len }, ..sub };
    }
    for (_, view) in &mut pass.slots {
        if let SlotView::Texture { res: of, desc, .. } = view
            && *of == res
        {
            desc[..4].copy_from_slice(&HALVES.to_le_bytes());
        }
    }
}

/// Zeros where the old forms were broken.
fn plant(hash: &str, pass: &Pass) -> Vec<(&'static str, Pass)> {
    let mut out = Vec::new();
    if hash == GATHER || hash == GATHER_THROUGH {
        let settings = pass.entry_bytes(1, 18).at;
        // The bent normal without length, and its powers 0 (its own, the foliage's, the general one,
        // and those of the reflected light's occlusion, the skin's too).
        let mut bent = pass.clone();
        bent_normals_of_no_length(&mut bent, 0, 100);
        for at in [224, 228, 232, 236, 240, 244, 508] {
            set_f(&mut bent, settings + at, 0.0);
        }
        out.push(("bent normals of no length, powers 0", bent));
        // The sky's height term 0 and its power 0; every probe as old as can be and that power 0.
        let mut sky = pass.clone();
        for at in [128, 432, 436] {
            set_f(&mut sky, settings + at, 0.0);
        }
        let shared = sky.entry_bytes(0, 28).at;
        set_f(&mut sky, shared + 1868, 0.0);
        let ages = sky.entry_bytes(0, 46);
        (0..12960.min(ages.len)).skip(1).step_by(2).for_each(|k| sky.data[ages.at + k] = 0xff);
        out.push(("sky height and probe age 0, powers 0", sky));
    }
    if hash == GATHER_THROUGH {
        // Skin as thick as can be, and the power of its depth 0.
        let mut skin = pass.clone();
        let profiles = skin.entry_bytes(0, 51);
        (0..6144 / 48).for_each(|k| set_f(&mut skin, profiles.at + 48 * k + 36, 0.0));
        let ((_, colour), (_, thick)) = (only_level(&skin, 0, 70), only_level(&skin, 0, 78));
        for (sub, set) in [(&colour, 19u8), (&thick, 255)] {
            for (x, y) in (0..sub.h).flat_map(|y| (0..sub.w).map(move |x| (x, y))).filter(|&(x, y)| planted_at(x, y)) {
                skin.data[sub.before.at + (y * sub.pitch + 4 * x) as usize + 3] = set;
            }
        }
        out.push(("skin of full thickness, power 0", skin));
    }
    if hash == MASKS {
        // Eyes (material 21) in the planted squares, with an iris in the second pass only: without axes an
        // iris is broken in the title too.
        let eyes = |pass: &mut Pass, iris: bool| {
            let ((_, colour), (_, extra)) = (only_level(pass, 0, 73), only_level(pass, 0, 158));
            for (x, y) in (0..colour.h).flat_map(|y| (0..colour.w).map(move |x| (x, y))).filter(|&(x, y)| planted_at(x, y)) {
                let at = |s: &Sub| s.before.at + (y * s.pitch + 4 * x) as usize;
                pass.data[at(&colour) + 3] = 21;
                // Eye 1; bit 3 of the second: no iris; the third: how far the eye's own bumps count, and the iris.
                let words = if iris { [1, 0, 0x80] } else { [1, 8, 0x40] };
                pass.data[at(&extra)..at(&extra) + 3].copy_from_slice(&words);
            }
        };
        let axes = pass.entry_bytes(0, 31).at + 32;
        let mut flat = pass.clone();
        eyes(&mut flat, false);
        // (Both directions the same: across them there is nothing.)
        for (k, v) in [1.0, 0.0, 0.0, 1.0, 0.0, 0.0].into_iter().enumerate() {
            set_f(&mut flat, axes + 4 * k, v);
        }
        out.push(("eyes without axes", flat));
        let mut iris = pass.clone();
        eyes(&mut iris, true);
        for (k, v) in [1.0, 0.0, 0.0, 0.0, 0.0, 1.0].into_iter().enumerate() {
            set_f(&mut iris, axes + 4 * k, v);
        }
        let material = iris.entry_bytes(0, 174).at;
        set_f(&mut iris, material + 80, 0.0);
        set_f(&mut iris, material + 88, 0.0);
        out.push(("iris of width 0, power 0", iris));
    }
    out
}

/// What a texel of an output holds.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    /// Flags and packed numbers: the title's or not.
    Bits,
    /// Light: R11G11B10_FLOAT, R9G9B9E5 in an R32_UINT, R16G16B16A16_FLOAT.
    Light,
    SharedLight,
    HalfLight,
    /// A direction in 24 bits (x the lower 12) and a byte beside it: the bytes in the order of memory
    /// that hold red, green, blue, alpha.
    Direction([usize; 4]),
    /// A 16 bit number.
    Sixteen,
}

fn small_float(bits: u32, mantissa: u32) -> f32 {
    let (e, m) = (bits >> mantissa & 31, (bits & ((1 << mantissa) - 1)) as f32 / (1u32 << mantissa) as f32);
    match e {
        0 => m * 2f32.powi(-14),
        31 if m == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + m) * 2f32.powi(e as i32 - 15),
    }
}

fn direction(t: &[u8], order: [usize; 4]) -> [f32; 3] {
    let p = u32::from(t[order[0]]) | u32::from(t[order[1]]) << 8 | u32::from(t[order[2]]) << 16;
    let e = [p & 0xfff, p >> 12].map(|q| q as f32 * (2.0 / 4095.0) - 1.0);
    let z = 1.0 - e[0].abs() - e[1].abs();
    let fold = (-z).clamp(0.0, 1.0);
    let v = [e[0] - fold.copysign(e[0]), e[1] - fold.copysign(e[1]), z];
    let l = v.iter().map(|c| c * c).sum::<f32>().sqrt();
    v.map(|c| c / l)
}

impl Holds {
    fn light(self, t: &[u8]) -> Option<[f32; 3]> {
        let word = || u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
        Some(match self {
            Holds::Light => [small_float(word() & 0x7ff, 6), small_float(word() >> 11 & 0x7ff, 6), small_float(word() >> 22, 5)],
            Holds::SharedLight => {
                let unit = 2f32.powi((word() >> 27) as i32 - 24);
                [0, 9, 18].map(|k| (word() >> k & 511) as f32 * unit)
            }
            Holds::HalfLight => [0, 2, 4].map(|k| {
                let h = u32::from(u16::from_le_bytes([t[k], t[k + 1]]));
                small_float(h & 0x7fff, 10) * if h >> 15 == 1 { -1.0 } else { 1.0 }
            }),
            _ => return None,
        })
    }

    /// Whether `b` is broken where the title's `a` is whole.
    fn broken(self, a: &[u8], b: &[u8]) -> bool {
        let whole = |t: &[u8]| self.light(t).is_none_or(|l| l.iter().all(|c| c.is_finite()));
        whole(a) && !whole(b)
    }
}

/// Whether a texel is visibly not the title's: light off by more than a fiftieth, a direction by more
/// than a degree or its byte by more than two steps, a number by more than two, bits by any.
fn far(holds: Holds, a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return false;
    }
    match holds {
        Holds::Bits => true,
        Holds::Sixteen => u16::from_le_bytes([a[0], a[1]]).abs_diff(u16::from_le_bytes([b[0], b[1]])) > 2,
        Holds::Direction(order) => {
            let (x, y) = (direction(a, order), direction(b, order));
            let cosine: f32 = (0..3).map(|k| x[k] * y[k]).sum();
            // (No number compares as not near.)
            !(cosine > 0.999_85) || a[order[3]].abs_diff(b[order[3]]) > 2
        }
        _ => {
            let (x, y) = (holds.light(a).unwrap(), holds.light(b).unwrap());
            if !x.iter().all(|c| c.is_finite()) {
                return false; // the title's own is broken: nothing to be held to
            }
            let most = x.iter().chain(&y).fold(0f32, |m, c| m.max(c.abs()));
            !(0..3).all(|k| (x[k] - y[k]).abs() <= 0.02 * most + 1e-4)
        }
    }
}

/// What the outputs hold, by the table 1 entries of their views.
fn holds(hash: &str, entry: u32) -> Holds {
    match (hash, entry) {
        (GATHER | GATHER_THROUGH, 12 | 13) => Holds::Light,
        (GATHER | GATHER_THROUGH, 14 | 15) => Holds::SharedLight,
        (MASKS, 2) => Holds::Sixteen,
        (MASKS, 3) => Holds::Direction([2, 1, 0, 3]), // B8G8R8A8
        (MASKS, 5) => Holds::Direction([0, 1, 2, 3]),
        (MASKS, 7) => Holds::HalfLight,
        _ => Holds::Bits,
    }
}

/// The written textures in the order `run_pass` gives them: the first entry of table 1 that shows
/// each, and its texels.
fn outputs(pass: &Pass) -> Vec<(u32, usize)> {
    let mut out = Vec::new();
    for (i, r) in pass.res.iter().enumerate() {
        let Res::Texture { subs, .. } = r else { continue };
        for s in subs.iter().filter(|s| s.after.is_some()) {
            let entry = (0..pass.lists[1].len() as u32).find(|&k| {
                let word = pass.lists[1][k as usize];
                pass.slots.iter().any(|(slot, v)| *slot == word && matches!(v, SlotView::Texture { unordered: true, res, .. } if *res == i))
            });
            out.push((entry.expect("a written texture stands in table 1"), (s.w * s.h) as usize));
        }
    }
    out
}

/// The levels a pass writes, in the order `run_pass` gives them.
fn written(pass: &Pass) -> Vec<&Sub> {
    let textures = pass.res.iter().filter_map(|r| if let Res::Texture { subs, .. } = r { Some(subs) } else { None });
    textures.flatten().filter(|s| s.after.is_some()).collect()
}

/// An output's texels, of `each` bytes, without what fills its rows up.
fn texels<'a>(sub: &Sub, bytes: &'a [u8], each: usize) -> impl Iterator<Item = &'a [u8]> + use<'a> {
    let (pitch, width) = (sub.pitch as usize, sub.w as usize * each);
    bytes.chunks(pitch).flat_map(move |row| row[..width].chunks_exact(each))
}

/// The bytes of a texel of `format`, of those the four programs write.
fn texel_bytes(format: u32) -> usize {
    match format {
        10 => 8,                         // R16G16B16A16_FLOAT
        26 | 28 | 42 | 87 => 4,          // R11G11B10_FLOAT, R8G8B8A8_UNORM, R32_UINT, B8G8R8A8_UNORM
        49 | 53 | 54 | 56 | 57 => 2,     // R8G8_UNORM, R16_*
        60..=62 => 1,                    // R8_*
        _ => panic!("an output of format {format}"),
    }
}

/// Far off and broken texels of a form, over all outputs.
#[derive(Default, Clone, Copy, Debug)]
struct Count {
    texels: usize,
    far: usize,
    broken: usize,
}

fn count(hash: &str, what: &str, pass: &Pass, title: &[Vec<u8>], got: &[Vec<u8>]) -> Count {
    let mut all = Count::default();
    let mut line = String::new();
    let subs = written(pass);
    for (i, (entry, n)) in outputs(pass).into_iter().enumerate() {
        let kind = holds(hash, entry);
        let each = texel_bytes(subs[i].format);
        let mut c = Count { texels: n, ..Default::default() };
        for (a, b) in texels(subs[i], &title[i], each).zip(texels(subs[i], &got[i], each)) {
            c.far += usize::from(far(kind, a, b));
            c.broken += usize::from(kind.broken(a, b));
        }
        line += &format!("  [{entry}] {} / {}", c.far, c.broken);
        all = Count { texels: all.texels + c.texels, far: all.far + c.far, broken: all.broken + c.broken };
    }
    println!("    {what:28} far {} broken {} of {};{line}", all.far, all.broken, all.texels);
    all
}

struct Program {
    forms: Vec<Form>,
    /// The translation's interface with every constant view a form reads through a root view.
    with_all: larp_shader::emit::HostShader,
}

fn program(gpu: &Gpu, hash: &str) -> Program {
    let file = format!("{hash}.compute.hlsl");
    let mut forms = forms(gpu, hash, &file, &[]);
    let lists = forms[1].host.clone();
    let old = compile_at(&folder("LARP_REPL_OLD"), &file, &[]);
    forms.push(form(gpu, "old", &lists, &old, false));
    let mut with_all = forms[0].host.clone();
    for d in forms.iter().flat_map(|f| f.host.direct_constants.clone()) {
        if !with_all.direct_constants.iter().any(|x| x.table_param == d.table_param && x.entry == d.entry) {
            with_all.direct_constants.push(d);
        }
    }
    Program { forms, with_all }
}

/// Runs every form on `pass`: far off and broken texels of the plain, the direct and the old one.
fn compare(gpu: &mut Gpu, hash: &str, p: &Program, pass: &Pass, what: &str) -> (Vec<Count>, Count) {
    let mut pass = pass.clone();
    // A constant view in the title's heap view that a form reads through a root view of its own.
    for d in &p.with_all.direct_constants {
        if !pass.direct.iter().any(|x| x.0 == d.table_param && x.1 == d.entry) {
            let b = pass.entry_bytes(d.table_param, d.entry);
            pass.direct.push((d.table_param, d.entry, b));
        }
    }
    println!("  {what}: {:?} groups", pass.groups);
    let placed = place_pass(gpu, &pass, &p.with_all);
    let mut run = |f: &Form| run_pass(gpu, &f.host, &f.root, &f.pso, &placed);
    let title = run(&p.forms[0]);
    let again = run(&p.forms[0]);
    assert!(title == again, "{hash}, {what}: the title's program gives two pictures for one input");
    let mut new = Vec::new();
    let mut old = Count::default();
    for f in &p.forms[1..] {
        let got = run(f);
        let c = count(hash, &f.name, &pass, &title, &got);
        if f.name == "old" { old = c } else { new.push(c) }
    }
    (new, old)
}

fn moments(hash: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(folder("LARP_REPL_CAPTURES"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path().join(hash)))
        .filter(|d| d.join("pass.txt").is_file())
        .collect();
    out.sort();
    assert!(!out.is_empty(), "no recording of {hash}");
    out
}

fn held_against_the_title(hash: &str) {
    let mut gpu = Gpu::new();
    let p = program(&gpu, hash);
    let whole = Pass::load(&folder("LARP_REPL_CONSTANTS"));
    let mut wrong = Vec::new();
    let (mut before, mut now) = (0, 0);
    let mut reached: Vec<(&'static str, usize)> = Vec::new();
    for dir in moments(hash) {
        let moment = Path::new(dir.parent().unwrap().file_name().unwrap()).display().to_string();
        let mut pass = Pass::load(&dir);
        give_constants(&mut pass, &whole);
        let (new, old) = compare(&mut gpu, hash, &p, &pass, &format!("{hash} {moment} as recorded"));
        before += old.far;
        for (k, c) in new.iter().enumerate() {
            if c.far > old.far + c.texels / 1000 || c.broken > 0 {
                wrong.push(format!("{moment} as recorded, form {k}: {c:?}, before {old:?}"));
            }
        }
        now += new[0].far;
        for (what, planted) in plant(hash, &pass) {
            let (new, old) = compare(&mut gpu, hash, &p, &planted, &format!("{hash} {moment} {what}"));
            match reached.iter_mut().find(|r| r.0 == what) {
                Some(r) => r.1 += old.far.saturating_sub(new[0].far),
                None => reached.push((what, old.far.saturating_sub(new[0].far))),
            }
            for (k, c) in new.iter().enumerate() {
                if c.far > old.far + c.texels / 1000 || c.broken > 0 {
                    wrong.push(format!("{moment} {what}, form {k}: {c:?}, before {old:?}"));
                }
            }
        }
    }
    println!("{hash}: far off as recorded: {before} before, {now} now; put right by plant: {reached:?}");
    for (what, better) in reached {
        // (A hundred texels: more than a rounding tips.)
        if better < 100 {
            wrong.push(format!("\"{what}\" reaches nothing ({better} texels): it proves nothing"));
        }
    }
    if hash == MASKS && now >= before {
        wrong.push(format!("the specular curve brings the masks no closer: {before} far off before, {now} now"));
    }
    assert!(wrong.is_empty(), "{hash}:\n{}", wrong.join("\n"));
}

#[test]
#[ignore = "needs a D3D12 card, dxc, the console containers and recordings (the head of this file)"]
fn the_final_gather_is_the_titles() {
    held_against_the_title(GATHER);
}

#[test]
#[ignore = "needs a D3D12 card, dxc, the console containers and recordings (the head of this file)"]
fn the_final_gather_of_light_through_is_the_titles() {
    held_against_the_title(GATHER_THROUGH);
}

#[test]
#[ignore = "needs a D3D12 card, dxc, the console containers and recordings (the head of this file)"]
fn the_lighting_history_is_the_titles() {
    held_against_the_title(HISTORY);
}

#[test]
#[ignore = "needs a D3D12 card, dxc, the console containers and recordings (the head of this file)"]
fn the_material_masks_are_the_titles() {
    held_against_the_title(MASKS);
}

/// The readings of the outputs, on numbers worked out by hand (no card).
#[test]
fn outputs_are_read_as_what_they_hold() {
    // 1.0 in each channel of R11G11B10_FLOAT, R9G9B9E5 and four halves.
    let one = (15u32 << 6 | 15 << 17 | 15 << 27).to_le_bytes();
    assert_eq!(Holds::Light.light(&one), Some([1.0; 3]));
    let shared = (256u32 | 256 << 9 | 256 << 18 | 16 << 27).to_le_bytes();
    assert_eq!(Holds::SharedLight.light(&shared), Some([1.0; 3]));
    let halves = [0, 0x3c, 0, 0xbc, 0, 0x40, 0, 0];
    assert_eq!(Holds::HalfLight.light(&halves), Some([1.0, -1.0, 2.0]));
    // Along x: all of the lower 12 bits, the middle of the upper.
    let x = direction(&[0xff, 0xff, 0x7f, 0], [0, 1, 2, 3]);
    assert!(x[0] > 0.999 && x[1].abs() < 1e-3 && x[2].abs() < 1e-3, "{x:?}");
    // No number is broken, and far from any light.
    let none = (31u32 << 6 | 1).to_le_bytes();
    assert!(Holds::Light.broken(&one, &none) && far(Holds::Light, &one, &none));
    assert!(!Holds::Light.broken(&none, &none) && !far(Holds::Light, &none, &one));
    assert!(far(Holds::Bits, &[1], &[2]) && !far(Holds::Sixteen, &[1, 0], &[3, 0]) && far(Holds::Sixteen, &[1, 0], &[4, 0]));
}
