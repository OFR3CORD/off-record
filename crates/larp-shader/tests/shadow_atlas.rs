//! Issue #2806: the two shadow-mask atlases of the constant-cost local shadows.
//!
//! The title keeps two atlases of 8 x 8 tiles and writes one byte into both: round(63 sqrt(v))
//! in bits 0-5 and a class (the frames gathered, 0 to 3) in bits 6-7. Its tracers and denoisers
//! decode that; the lighting reads the second atlas as a plain visibility, byte / 255. So a
//! settled pixel in full shadow (0xC0) is lit at 75 %, and only the tiles of one value, which
//! have no place in the atlas, stay dark: blocks of 8 x 8 pixels around local lights.
//!
//! The first atlas (the denoisers') keeps the title's byte. The second (the lighting's, which is
//! also the tracers' history a frame on) holds `lit_byte` of it: v over 255 with the class in
//! which bytes are used, black exactly 0 and white exactly 255, as a tile of one value reads.
//! Every writer of the second atlas stores `lit_byte` and every reader of the history decodes
//! with `packed_byte` (`shaders/replace/shadow_atlas_byte.hlsli`): the seven replacements, and
//! the two translated writers by `by_hash::LIT_SHADOW_BYTES` (`Lower::lit_shadow_byte`).
//! From Jaxe 6282ec2 by DexterZoo (GPL-3.0-or-later); the tests of the bytes are his.
//!
//! An earlier layout of ours (`round(63 v) << 2 | class` in both atlases, with three rules in
//! `code.rs`) left a black pixel at 3/255 beside tiles at 0, a white one at 252/255 beside tiles
//! at 1, and the Checkerboard writer (e6ac855a4cddb16d) on the square root: tiles in three
//! layouts. These tests fail on it.
//!
//! The atlas's two denoise programs also store, in a lane of their eight lane reads, the mean
//! of the nine values: the console stores their sum, up to 9 where the byte's 6 bits hold 0..1.
//!
//! Here, not in `src/`: `emit/by_hash.rs` is among `larp_shader::sources`, and a test added to
//! it would change the key of every kept translation.

use std::path::Path;

fn replacement(hash: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap()
}

/// The lines of `text` that are code, trimmed.
fn code(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|l| !l.starts_with("//")).collect()
}

/// `lit_byte` of `shaders/replace/shadow_atlas_byte.hlsli`, which `Lower::lit_shadow_byte`
/// emits too.
fn lit_byte(p: u32) -> u32 {
    const ONE: u32 = 63 * 63;
    let (q, k) = (p & 63, p >> 6 & 3);
    let n = q * q * 255;
    match k {
        0 => 4 * ((n + ONE) / (4 * ONE)).min(63) + 1,
        1 if n >= 7 * ONE => 8 * ((n + ONE) / (8 * ONE)).min(31) + 3,
        _ if q == 63 => 255,
        _ => 2 * ((n + ONE) / (2 * ONE)),
    }
}

/// `packed_byte` of the same file.
fn packed_byte(b: u32) -> u32 {
    let young = b & 1 != 0 && b != 255;
    let k = match b {
        _ if !young => 3,
        _ if b & 3 == 1 => 0,
        _ => 1,
    };
    let q = match b {
        _ if young && b == 1 => 0,
        _ if young && b >= 247 => 63,
        _ => nearest_q(b),
    };
    // a settled byte: the least q that `lit_byte` stores as it
    let q = if young || b == 255 { q } else { (0..=q).find(|&q| lit_byte(3 << 6 | q) == b).unwrap_or(q) };
    k << 6 | q
}

/// The q nearest to a byte's value: what `packed_byte` read a settled byte as before 12-24.
fn nearest_q(b: u32) -> u32 {
    (63.0 * (b as f32 / 255.0).sqrt() + 0.5) as u32
}

/// A settled pixel's byte in the lighting's atlas after `frames` frames of black rays, as the
/// tracers blend them: the history read by `read`, a third of the new ray, stored as
/// `lit_byte` (002e93a6cc2aa355: `min(3.0f, 1 + class)`, `mad(1 / that, new - old, old)`).
fn bytes_going_dark(read: impl Fn(u32) -> u32, q: u32, frames: usize) -> u32 {
    let mut b = lit_byte(3 << 6 | q);
    for _ in 0..frames {
        let v = ((read(b) & 63) as f32 / 63.0).powi(2) * (2.0 / 3.0);
        b = lit_byte(3 << 6 | (63.0 * v.sqrt() + 0.5) as u32);
    }
    b
}

/// A pixel that had light and goes into shadow ends black, whatever it held: the history's
/// read gives the least q of a byte. Control: with the nearest q it stops at 4 of 255.
#[test]
fn a_settled_pixel_in_shadow_goes_black() {
    for q in 0..64 {
        assert_eq!(bytes_going_dark(packed_byte, q, 40), 0, "from q {q}");
        // every settled byte reads back to a q that is stored as the same byte
        let b = lit_byte(3 << 6 | q);
        assert_eq!(lit_byte(packed_byte(b)), b, "byte {b}");
        assert!(packed_byte(b) & 63 <= q, "byte {b}: not above what was stored");
    }
    let stuck = (0..64).filter(|&q| bytes_going_dark(|b| 3 << 6 | nearest_q(b), q, 40) == 4).count();
    assert!(stuck > 50, "the control: the nearest q stops at byte 4 from most values ({stuck} of 64)");
}

#[test]
fn a_shadow_byte_reads_right_both_ways() {
    // by class: how far off the lighting and the tracers' history may be
    let (lit, back) = ([0.008, 0.016, 0.004, 0.004], [0.014, 0.032, 0.007, 0.007]);
    for p in 0..256u32 {
        let (k, v) = ((p >> 6) as usize, ((p & 63) as f32 / 63.0).powi(2));
        let b = lit_byte(p);
        assert!(b < 256 && (b as f32 / 255.0 - v).abs() < lit[k], "{p}: {b}");
        let again = packed_byte(b);
        assert!((((again & 63) as f32 / 63.0).powi(2) - v).abs() < back[k], "{p}: {again}");
        // what is new stays new (class 2 counts as 3 to the tracers, and a nearly black 1 too)
        let want = match k {
            0 => 0,
            1 if v * 255.0 >= 7.0 => 1,
            _ => 3,
        };
        assert_eq!(again >> 6, want, "{p}");
    }
    // black and white come back whole
    for k in 0..4 {
        assert_eq!(packed_byte(lit_byte(k << 6)) & 63, 0);
        assert_eq!(packed_byte(lit_byte(k << 6 | 63)) & 63, 63);
    }
    // A settled black pixel is what a tile of one value is, 0 (a new one 1), and a settled
    // white one 255: no step at a tile's edge.
    assert_eq!([0, 1, 2, 3].map(|k| lit_byte(k << 6)), [1, 0, 0, 0]);
    assert_eq!(lit_byte(3 << 6 | 63), 255);
    assert_eq!(lit_byte(2 << 6 | 63), 255);
}

/// The file the replacements include says the same arithmetic.
#[test]
fn the_shader_helper_is_the_tested_arithmetic() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let text = std::fs::read_to_string(dir.join("shadow_atlas_byte.hlsli")).unwrap();
    for part in [
        "const uint one = 3969u;",
        "uint n = q * q * 255u;",
        "return 4u * min((n + one) / (4u * one), 63u) + 1u;",
        "if (k == 1u && n >= 7u * one)",
        "return 8u * min((n + one) / (8u * one), 31u) + 3u;",
        "return q == 63u ? 255u : 2u * ((n + one) / (2u * one));",
        "bool young = (b & 1u) != 0u && b != 255u;",
        "uint k = !young ? 3u : (b & 3u) == 1u ? 0u : 1u;",
        "uint q = uint(63.0f * sqrt(float(b) / 255.0f) + 0.5f);",
        "q = b == 1u ? 0u : b >= 247u ? 63u : q;",
        "return (k << 6u) | q;",
    ] {
        assert!(text.contains(part), "{part}");
    }
}

/// The two translated writers: the stores into the lighting's atlas are named, and no rule of
/// `code.rs` rewrites their bytes any more.
#[test]
fn translated_writers_store_the_lighting_byte_at_the_store() {
    const LIT_SHADOW_BYTES: &[(u64, &[usize])] = include!("../src/emit/by_hash/lit_shadow_bytes.rs");
    let of = |h: u64| LIT_SHADOW_BYTES.iter().find(|e| e.0 == h).map(|e| e.1);
    assert_eq!(of(0xe6ac_855a_4cdd_b16d), Some(&[0x70b0usize, 0x70c4][..]));
    assert_eq!(of(0xeb9a_057a_81d1_8c42), Some(&[0x6410usize][..]));
    assert_eq!(LIT_SHADOW_BYTES.len(), 2);
    let rules = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/emit/by_hash/code.rs")).unwrap();
    // (the code hashes of ScreenSpaceOnlyFullRes and ScreenSpaceOnlyCheckerboard)
    for fnv in ["0x40c3_10aa_bce1_82f4", "0x342a_9848_c7dc_1377"] {
        assert!(!rules.contains(&format!("fnv: {fnv},")), "a code rule of {fnv} is left");
    }
    let lower = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/emit/lower.rs")).unwrap();
    assert!(lower.contains("if super::by_hash::lit_shadow_byte(inst.machine.offset) {"));
}

/// The five tracers: every read of the history (table 1 +0xe0) goes through `packed_byte`,
/// every packed byte is the title's (class above the value's square root), each is stored
/// once as it is (the denoisers' atlas) and once as `lit_byte` (the lighting's).
#[test]
fn tracers_keep_the_title_byte_and_store_the_lighting_byte() {
    for hash in ["96ccb14ef981fd85", "0e64f14fae060d04", "002e93a6cc2aa355", "dbdbf36298727135", "07c93bfb77fecebb"] {
        let text = replacement(hash);
        let code = code(&text);
        assert!(code.contains(&"#include \"shadow_atlas_byte.hlsli\""), "{hash}: the include");
        let reads: Vec<&&str> = code.iter().filter(|l| l.contains("+ 224u)") && l.contains(".Load(int3(")).collect();
        assert!(!reads.is_empty(), "{hash}: history reads");
        for l in &reads {
            assert!(l.contains(" = packed_byte(asuint(heap_") && l.ends_with(".x));"), "{hash}: {l}");
        }
        assert_eq!(code.iter().filter(|l| l.contains("packed_byte(")).count(), reads.len(), "{hash}");
        // the title's bytes
        let packed: Vec<&&str> = code.iter().filter(|l| l.contains("uint(mad(63.0f, ")).collect();
        assert!(!packed.is_empty(), "{hash}: packed bytes");
        for l in &packed {
            assert!(l.contains(" << 6u) | uint(mad(63.0f, sqrt("), "{hash}: {l}");
        }
        for l in &code {
            assert!(!l.contains("<< 2u) | ((3u < "), "{hash}: the earlier layout: {l}");
            assert!(!l.contains("no square"), "{hash}: the earlier layout: {l}");
        }
        let lit = code.iter().filter(|l| l.contains("] = asfloat(lit_byte(asuint(_")).count();
        assert!(lit >= 1 && lit <= packed.len(), "{hash}: {lit} lit stores of {} bytes", packed.len());
    }
}

/// The two denoisers read the title's byte and store `lit_byte` of theirs.
#[test]
fn denoisers_store_the_lighting_byte() {
    for hash in ["b1eb5db361c10621", "c07823591d4c66c0"] {
        let text = replacement(hash);
        let code = code(&text);
        assert!(code.contains(&"#include \"shadow_atlas_byte.hlsli\""), "{hash}: the include");
        let packed: Vec<&&str> = code.iter().filter(|l| l.contains("uint(asfloat(") && l.contains("mad(63.0f, ")).collect();
        assert_eq!(packed.len(), 2, "{hash}: the two stored bytes");
        for l in packed {
            assert!(l.contains(" = lit_byte(") && l.contains("<< 6u) | ") && l.contains("asuint(sqrt(asfloat("), "{hash}: {l}");
        }
        assert!(!code.iter().any(|l| l.contains("packed_byte(") || l.contains("no square")), "{hash}: its input is the title's byte");
    }
}

/// The names in `precise float _m = <1/9> * _s;`: (`_m`, `_s`).
fn ninth(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim().strip_prefix("precise float ")?;
    let (mean, product) = rest.split_once(" = ")?;
    let sum = product
        .strip_prefix("0.111111111938953399658203125f * ")?
        .strip_suffix(';')?;
    (mean.starts_with('_') && sum.starts_with('_')).then_some((mean, sum))
}

#[test]
fn denoise_stores_the_mean_of_the_nine_lanes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    // The two denoise programs, and whether a group of the program is two tiles.
    for (hash, two_tiles) in [("b1eb5db361c10621", false), ("c07823591d4c66c0", true)] {
        let text = std::fs::read_to_string(dir.join(format!("{hash}.compute.hlsl"))).unwrap();
        let code: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//"))
            .collect();
        // Eight reads of other lanes' values.
        let reads = code.iter().filter(|l| l.contains("= xch[")).count();
        assert_eq!(reads, 8, "{hash}: reads");
        // Their sum with the lane's own, times 1/9, once. The lanes of the reads take that
        // mean, and nothing takes the sum.
        let means: Vec<(&str, &str)> = code.iter().filter_map(|l| ninth(l)).collect();
        assert_eq!(means.len(), 1, "{hash}: the mean");
        let (mean, sum) = means[0];
        let last_add = format!("precise float {sum} = asfloat(");
        assert!(
            code.iter().any(|l| l.starts_with(&last_add)),
            "{hash}: {sum} is not the reads' sum"
        );
        let takes = |name: &str| {
            let select = format!(" ? asuint({name}) : ");
            code.iter()
                .filter(|l| l.starts_with("uint ") && l.contains(&select))
                .count()
        };
        assert_eq!(takes(mean), 1, "{hash}: the mean is not what is stored");
        assert_eq!(takes(sum), 0, "{hash}: the sum is stored");
        // Where a group is two tiles, the columns two lanes away stay in the lane's own
        // tile (v0 & 4 at the least, v0 | 3 at the most); one tile needs no such bound.
        let low = code.iter().any(|l| l.contains("(_73 & 4u)"));
        let high = code.iter().any(|l| l.contains("(_73 | 3u)"));
        assert_eq!((low, high), (two_tiles, two_tiles), "{hash}: columns");
    }
    assert_eq!(
        ninth("    precise float _5348 = 0.111111111938953399658203125f * _5347;"),
        Some(("_5348", "_5347"))
    );
    assert_eq!(
        ninth("    precise float _5347 = asfloat(_5309) + asfloat(_5303);"),
        None
    );
}
