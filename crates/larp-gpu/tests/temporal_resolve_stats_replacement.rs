//! The opaque reflections' temporal resolve, `CS_TemporalResolve2_Opaque_FrameStatistics`
//! (71883e40620a567a), as native code against its translation, on the card. The translation
//! is of the program as `by_hash::CODE` patches it (the cache of 16 entries a column), so that
//! is what the replacement (`shaders/replace/71883e40620a567a.compute.hlsl`) is held to. Both
//! forms the build makes of the file (plain: constants through the lists; direct: the two
//! constant views on root views, with lists that lack their entries) must leave the
//! translation's bits:
//!
//! - in every word of the three targets (the colour at table 1 + 0x200, the statistics word at
//!   + 0x220, the packed colour at + 0x240), written or not;
//! - in the counter (table 1 + 0x1c0, one atomic add a group that reserves);
//! - in the list (table 1 + 0x1e0): the entries reserved, compared AS A SET (which group gets
//!   which element is open, on the console too: one atomic add a group, the groups in any
//!   order), and every element outside them word for word.
//!
//! A scene is a screen (ragged sizes: the last tiles hang over the edge), reflections at the
//! screen's size or half of it, a shuffled list of tiles (some left out), and every view the
//! program reads, from a seeded generator. Four kinds: flat (one depth and class, so that the
//! history is found and blended), flat with noise, random, and random with planted values:
//! zeros, negative zeros, denormals, infinities, NaNs and huge values in the float textures and
//! constants. Planted besides: texels nothing was traced for, hit distances of exactly 10000,
//! old depths behind the plane, masks of zero and with bit 2 (in and out of whole quads), a
//! threshold nothing passes with the "flagged groups only" constant set (no reservation at
//! all) and clear (every group reserves), a counter that does not start at 0, constants in the
//! title's heap view and raw views that begin 4 to 12 bytes early.
//!
//! The test asserts that words were compared and that the scenes reached the branches
//! (history blended, flags raised, texels without a trace), and ends with a control: the
//! replacement run on a scene whose exposure constant differs must NOT match.
//!
//! Needs the title's console container, which stays out of the repository, and dxc. The rig
//! makes no root constant buffers, so:
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with 71883e40620a567a.compute.cdxil>
//! set DXC=<dxc.exe>
//! set LARP_ROOT_CONSTANTS=0
//! cargo test --release -p larp-gpu --test temporal_resolve_stats_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_SCENES` (96 seeds), `LARP_REPL_FIRST` (1), `LARP_REPL_TIME=1` to time
//! the three forms, interleaved, on 1280 x 720 (reflections at half and at full size) and
//! 2560 x 1440.
//!
//! Two more controls and one count (12-24): the same source compiled to fill a column and a
//! row of the cache too few (`RESOLVE_FILL_SHORT`) must be seen in the first scenes; the times
//! take the source that fills every entry (`RESOLVE_FILL_ALL`) beside the one that fills what a
//! group reads; and every raw word that differs must be a reserved list entry (the checker of
//! 12-24 counted 2,268 such words and the control's own run as differences; `LARP_REPL_RAW=1`
//! prints them by output). Runs with `LARP_ROOT_CONSTANTS=1` too (the rig binds them now).
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::too_many_arguments, dead_code)]

mod native_harness;
use native_harness::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

const HASH: &str = "71883e40620a567a";
const FILE: &str = "71883e40620a567a.compute.hlsl";
/// What a word no form should write holds.
const UNTOUCHED: u32 = 0x7fc0_0bad;

/// A float's bits: mostly between `lo` and `hi`, with a share `rare` of planted kinds.
fn planted(r: &mut Rng, rare: f32, lo: f32, hi: f32) -> u32 {
    if !r.chance(rare) {
        return r.f(lo, hi).to_bits();
    }
    match r.u(11) {
        0 => 0,
        1 => 0x8000_0000,
        2 => 1 + r.u(0x007f_fffe),
        3 => 0x8000_0001 + r.u(0x007f_fffe),
        4 => 0x7f80_0000,
        5 => 0xff80_0000,
        6 => 0x7fc0_0000 | r.u(0x003f_ffff),
        7 => 0xffa0_0001,
        8 => r.f(1.0e18, 3.0e38).to_bits(),
        9 => r.f(-1.0e30, -1.0e10).to_bits(),
        _ => r.f(1.0e-30, 1.0e-20).to_bits(),
    }
}

struct Made {
    scene: Scene,
    /// The counter before the pass.
    start: u32,
    groups: u32,
    w: u32,
    h: u32,
    /// The counter's place in `scene.entries` (its view is made raw after placing).
    counter: usize,
    what: String,
}

/// Indices of the outputs in a run's result (the scene's order).
const COUNTER: usize = 0;
const LIST: usize = 1;
const COLOUR: usize = 2;
const WORDS: usize = 3;
const PACKED: usize = 4;

/// A scene from `seed`. `size`: a screen of that size and reflection ratio with the title's kind
/// of values, for timings. `other_exposure`: the same scene with constant +0x90 changed (the
/// control).
fn scene(seed: u64, size: Option<(u32, u32, u32)>, other_exposure: bool) -> Made {
    let mut r = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x7188_3e40);
    let kind = if size.is_some() { 0 } else { seed % 4 };
    let rare = [0.0, 0.0, 0.02, 0.25][kind as usize];
    let flat = kind < 2;
    let ratio = size.map_or(if seed % 3 == 0 { 1 } else { 2 }, |s| s.2);
    let (w, h) = match (size, seed % 5) {
        (Some(s), _) => (s.0, s.1),
        (_, 0) => (64, 48),
        (_, 1) => (16 + r.u(80), 16 + r.u(60)),
        (_, 2) => (33, 17),
        (_, 3) => (16 * (1 + r.u(5)) + 1 + r.u(15), 16 * (1 + r.u(3)) + 1 + r.u(15)),
        _ => (48 + r.u(48), 32 + r.u(32)),
    };
    let (tw, th) = (w.div_ceil(ratio), h.div_ceil(ratio));
    let n = |r: &mut Rng| r.f(-0.04, 0.04);

    // The tiles, shuffled, a few left out.
    let mut tiles = Vec::new();
    for y in 0..h.div_ceil(16) {
        for x in 0..w.div_ceil(16) {
            if size.is_some() || !r.chance(0.1) {
                tiles.push(x * 16 | (y * 16) << 16);
            }
        }
    }
    if tiles.is_empty() {
        tiles.push(0);
    }
    for i in (1..tiles.len()).rev() {
        tiles.swap(i, r.u(i as u32 + 1) as usize);
    }
    let groups = tiles.len() as u32 * 4;
    tiles.resize(tiles.len().max(64), UNTOUCHED);

    // The pass's constants (table 0 + 0x1020).
    let tan = r.f(0.4, 1.2);
    let mut k = Words::random(&mut r, 0x340, -1.0, 1.0);
    k.f(0x00, tw as f32).f(0x04, th as f32);
    k.f(0x30, w as f32).f(0x34, h as f32).f(0x38, 1.0 / w as f32).f(0x3c, 1.0 / h as f32);
    k.u(0x80, 1 + r.u(40));
    k.f(0x88, r.f(0.5, 1.5)).f(0x8c, r.f(1.5, 4.0));
    k.f(0x90, r.f(0.2, 2.0));
    k.u(0xa0, u32::from(size.is_some() || !r.chance(0.3)));
    k.f(0x194, r.f(0.0, 0.3));
    k.f(0x1b0, tan + n(&mut r)).f(0x1b4, n(&mut r)).f(0x1b8, n(&mut r));
    k.f(0x1c0, n(&mut r)).f(0x1c4, tan + n(&mut r)).f(0x1c8, n(&mut r));
    k.f(0x1d0, n(&mut r)).f(0x1d4, n(&mut r)).f(0x1d8, 1.0 + n(&mut r));
    k.f(0x1e0, n(&mut r)).f(0x1e4, n(&mut r)).f(0x1e8, n(&mut r));
    k.u(0x200, r.next() as u32).u(0x204, r.next() as u32);
    k.u(0x274, u32::from(size.is_some() || !r.chance(0.15)));
    // The flag's threshold: sometimes one nothing passes.
    let nothing_flagged = size.is_none() && seed % 7 == 3;
    k.f(0x284, if nothing_flagged { 1.0e9 } else { r.f(0.0, 0.3) });
    k.u(0x288, u32::from(seed % 3 != 0));
    k.u(0x2a0, u32::from(seed % 4 >= 2));
    k.f(0x304, r.f(-0.05, 0.05));
    for at in [0x88, 0x8c, 0x90, 0x194, 0x1b0, 0x1b4, 0x1b8, 0x1c0, 0x1c4, 0x1c8, 0x1d0, 0x1d4, 0x1d8, 0x1e0, 0x1e4, 0x1e8, 0x284, 0x304] {
        if r.chance(rare * 0.3) {
            k.u(at, planted(&mut r, 1.0, 0.0, 1.0));
        }
    }
    // The control's one change, made after everything the generator gave (the rest of the scene
    // is the same, word for word).
    if other_exposure {
        let was = f32::from_bits(k.0[0x90 / 4]);
        k.f(0x90, if was.is_finite() { was * 1.75 + 0.5 } else { 1.0 });
    }

    // The camera (table 1 + 0x20) and last frame's projection (table 1 + 0x260).
    let mut camera = Words::random(&mut r, 0x80, -1.0, 1.0);
    let depth_scale = r.f(0.5, 2.0);
    let depth_bias = r.f(0.01, 0.2);
    camera.f(0x08, depth_scale).f(0x0c, depth_bias);
    camera.f(0x10, tan + n(&mut r)).f(0x14, n(&mut r)).f(0x18, n(&mut r));
    camera.f(0x1c, n(&mut r)).f(0x20, tan + n(&mut r)).f(0x24, n(&mut r));
    camera.f(0x28, n(&mut r)).f(0x2c, n(&mut r)).f(0x30, 1.0 + n(&mut r));
    camera.f(0x4c, r.f(-1.0, 1.0)).f(0x50, r.f(-1.0, 1.0));
    let mut last = Words::random(&mut r, 0x200, -1.0, 1.0);
    last.f(0xa0, r.f(-1.0, 1.0)).f(0xa4, r.f(-1.0, 1.0)).f(0xa8, r.f(-1.0, 1.0));
    last.f(0x1a0, 1.0 / tan + n(&mut r)).f(0x1a4, n(&mut r)).f(0x1ac, n(&mut r));
    last.f(0x1b0, n(&mut r)).f(0x1b4, 1.0 / tan + n(&mut r)).f(0x1bc, n(&mut r));
    last.f(0x1c0, n(&mut r)).f(0x1c4, n(&mut r)).f(0x1cc, 1.0 + n(&mut r));
    last.f(0x1d0, n(&mut r)).f(0x1d4, n(&mut r)).f(0x1dc, n(&mut r));
    for at in [0xa0, 0xa4, 0xa8, 0x1a0, 0x1a4, 0x1ac, 0x1b0, 0x1b4, 0x1bc, 0x1c0, 0x1c4, 0x1cc, 0x1d0, 0x1d4, 0x1dc] {
        if r.chance(rare * 0.3) {
            last.u(at, planted(&mut r, 1.0, 0.0, 1.0));
        }
    }
    for at in [0x08, 0x0c, 0x10, 0x14, 0x18, 0x1c, 0x20, 0x24, 0x28, 0x2c, 0x30, 0x4c, 0x50] {
        if r.chance(rare * 0.3) {
            camera.u(at, planted(&mut r, 1.0, 0.0, 1.0));
        }
    }

    // The views by pixels of the screen.
    let depth0 = r.f(0.2, 0.8);
    let z0 = depth_scale / (depth_bias + 1.0 - depth0);
    let class0 = r.u(8);
    let px = (w * h) as usize;
    let mut masks = vec![0u32; px];
    for qy in 0..h.div_ceil(2) {
        for qx in 0..w.div_ceil(2) {
            let whole = r.chance(if size.is_some() { 0.8 } else { 0.5 });
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (x, y) = (qx * 2 + dx, qy * 2 + dy);
                if x >= w || y >= h {
                    continue;
                }
                let good = [1, 2, 3, 8, 9, 16, 0xffff_fffb][r.u(7) as usize];
                masks[(y * w + x) as usize] = if whole {
                    good
                } else {
                    match r.u(10) {
                        0..=2 => 0,
                        3 => [4, 5, 7, 0xffff_ffff][r.u(4) as usize],
                        _ => good,
                    }
                };
            }
        }
    }
    let mask_view = Tex::make(Fmt::Rgba32U, w, h, 1, |_, x, y, c| if c == 1 { masks[(y * w + x) as usize] } else { 0x1111_0000 * (c as u32 + 1) + x });
    let depths = Tex::make(Fmt::R32F, w, h, 1, |_, _, _, _| {
        if flat {
            (depth0 + if kind == 1 { r.f(-0.01, 0.01) } else { 0.0 }).to_bits()
        } else if r.chance(0.08) {
            0
        } else {
            planted(&mut r, rare, 0.0, 0.98)
        }
    });
    let classes = Tex::make(Fmt::Rgba32U, w, h, 1, |_, _, _, c| {
        if c != 1 {
            r.next() as u32
        } else if flat && !r.chance(0.05) {
            class0 | r.u(1 << 20) << 3
        } else {
            r.next() as u32
        }
    });
    let motions = Tex::make(Fmt::Rg32F, w, h, 1, |_, _, _, _| planted(&mut r, rare, -0.05, 0.05));
    let normals = Tex::colours(Fmt::Rgba32F, w, h, |_, _| {
        if flat {
            [r.f(0.45, 0.55).to_bits(), r.f(0.45, 0.55).to_bits(), r.f(0.45, 0.55).to_bits(), r.f(0.0, 1.0).to_bits()]
        } else {
            [planted(&mut r, rare, 0.0, 1.0), planted(&mut r, rare, 0.0, 1.0), planted(&mut r, rare, 0.0, 1.0), planted(&mut r, rare, 0.0, 1.0)]
        }
    });
    let old_normals = Tex::colours(Fmt::Rgba32F, w, h, |_, _| {
        if flat {
            [r.f(0.45, 0.55).to_bits(), r.f(0.45, 0.55).to_bits(), r.f(0.45, 0.55).to_bits(), r.f(0.0, 1.0).to_bits()]
        } else {
            [planted(&mut r, rare, 0.0, 1.0), planted(&mut r, rare, 0.0, 1.0), planted(&mut r, rare, 0.0, 1.0), planted(&mut r, rare, 0.0, 1.0)]
        }
    });
    let old_depths = Tex::make(Fmt::R32F, w, h, 1, |_, _, _, _| {
        if flat {
            (z0 * r.f(0.97, 1.03) * if r.chance(0.15) { -1.0 } else { 1.0 }).to_bits()
        } else {
            planted(&mut r, rare, -3.0, 3.0)
        }
    });
    let old_words = Tex::make(Fmt::R32U, w, h, 1, |_, _, _, _| {
        let class = if flat && !r.chance(0.1) { class0 } else { r.u(8) };
        r.u(128) | r.u(8) << 10 | class << 13 | r.u(1 << 16) << 16
    });
    let history_format = if seed % 3 == 1 { Fmt::Rgba16F } else { Fmt::Rgba32F };
    let history = Tex::colours(history_format, w, h, |_, _| {
        if r.chance(0.1) {
            [0, 0, 0, 0]
        } else {
            [planted(&mut r, rare, 0.0, 4.0), planted(&mut r, rare, 0.0, 4.0), planted(&mut r, rare, 0.0, 4.0), 0]
        }
    });
    let traced = Tex::colours(Fmt::Rgba32F, w, h, |_, _| {
        if r.chance(0.08) {
            [0, 0, 0, 0]
        } else {
            [planted(&mut r, rare, 0.0, 4.0), planted(&mut r, rare, 0.0, 4.0), planted(&mut r, rare, 0.0, 4.0), 0]
        }
    });
    // The views by texels of the reflections.
    let sample_format = if seed % 2 == 0 { Fmt::R32U } else { Fmt::R32F };
    let samples = Tex::make(sample_format, tw, th, 1, |_, _, _, _| if r.chance(0.2) { 0xffff_ffff } else { r.u(4) << 24 | r.u(1 << 20) });
    let hits = Tex::colours(Fmt::Rgba32F, tw, th, |_, _| {
        let distance = if r.chance(0.1) {
            10000.0f32.to_bits()
        } else if flat {
            r.f(-0.3, 0.3).to_bits()
        } else {
            planted(&mut r, rare, -2.0, 20.0)
        };
        [distance, planted(&mut r, rare, -0.3, 0.3), planted(&mut r, rare, -0.3, 0.3), planted(&mut r, rare, -0.3, 0.3)]
    });
    let exposure = Tex::filled(Fmt::R32F, 1, 1, if kind == 3 && r.chance(0.2) { planted(&mut r, 1.0, 0.0, 1.0) } else { r.f(0.1, 2.0).to_bits() });
    let scales = vec![r.f(0.5, 2.0).to_bits(), r.f(0.5, 2.0).to_bits(), 0x5a5a_5a5a, 0x5a5a_5a5a];
    let history_scales = vec![r.f(0.5, 2.0).to_bits(), 0x5a5a_5a5a, 0x5a5a_5a5a, 0x5a5a_5a5a];

    // The outputs.
    let start = if seed % 2 == 0 { 0 } else { 3 };
    let mut count = vec![UNTOUCHED; 64];
    count[0] = start;
    let list = vec![UNTOUCHED; (start + groups + 16).max(64) as usize];
    let word_format = if seed % 4 == 1 { Fmt::R32F } else { Fmt::R32U };

    // Constants as the title's (in its heap view) or in views of their own; raw views that begin
    // on 16 bytes or 4 to 12 bytes before the title's.
    let constants = |words: Vec<u32>, heap: bool| if heap { View::InHeap(words) } else { View::Raw(words) };
    let raw = |words: Vec<u32>, shift: u32| if shift == 0 { View::Raw(words) } else { View::Shifted(words, shift) };
    let in_heap = size.is_some() || seed % 2 == 1;
    let shift = if size.is_some() { 0 } else { [0, 4, 8, 12][(seed / 2 % 4) as usize] };
    let entries = vec![
        ((1, 0x1c0), View::RwTyped(count)),
        ((1, 0x1e0), View::RwTyped(list)),
        ((1, 0x200), View::RwTex(Tex::filled(Fmt::Rgba32F, w, h, UNTOUCHED))),
        ((1, 0x220), View::RwTex(Tex::filled(word_format, w, h, UNTOUCHED))),
        ((1, 0x240), View::RwTex(Tex::filled(word_format, w, h, UNTOUCHED))),
        ((0, 0x2c0), raw(scales, shift)),
        ((0, 0x440), raw(history_scales, (shift + 8) % 16)),
        ((0, 0x700), View::Tex(classes)),
        ((0, 0x840), View::Tex(motions)),
        ((0, 0xac0), View::Tex(exposure)),
        ((0, 0xbc0), View::Tex(depths)),
        ((0, 0x1020), constants(k.0, in_heap)),
        ((1, 0x00), View::Typed(tiles)),
        ((1, 0x20), raw(camera.0, (shift + 4) % 16)),
        ((1, 0x40), View::Tex(hits)),
        ((1, 0xa0), View::Tex(old_words)),
        ((1, 0xc0), View::Tex(samples)),
        ((1, 0xe0), View::Tex(mask_view)),
        ((1, 0x100), View::Tex(history)),
        ((1, 0x120), View::Tex(old_depths)),
        ((1, 0x140), View::Tex(old_normals)),
        ((1, 0x160), View::Tex(normals)),
        ((1, 0x1a0), View::Tex(traced)),
        ((1, 0x260), constants(last.0, in_heap)),
    ];
    Made {
        scene: Scene { entries, groups: [groups, 1, 1], root_constants: vec![0; 16] },
        start,
        groups,
        w,
        h,
        counter: 0,
        what: format!(
            "{w} x {h}, reflections {tw} x {th}, {groups} groups, kind {kind}, samples {sample_format:?}, words {word_format:?}, history {history_format:?}, counter from {start}, constants {}",
            if in_heap { "in the heap view" } else { "in views of their own" }
        ),
    }
}

/// The scene on the card. The harness makes every buffer the program writes a typed view; the
/// counter is added to through a raw one, so its view is made again as that.
fn place_made(gpu: &mut Gpu, made: &Made, hidden: &[(u8, u32)]) -> Placed {
    let placed = place_hiding(gpu, &made.scene, hidden);
    assert_eq!(placed.outputs[COUNTER].0, (1, 0x1c0));
    let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { NumElements: 64, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
        },
    };
    // SAFETY: a live buffer of 256 bytes made for unordered access, and its own slot of the heap
    // (`place_hiding` gives entry i slot 16 + i).
    unsafe { gpu.device.CreateUnorderedAccessView(&placed.outputs[COUNTER].1, None, Some(&d), gpu.slot(16 + made.counter as u32)) };
    placed
}

/// How many things differ between the translation's outputs and a form's; adds the words
/// compared to `compared`.
fn compare(what: &str, made: &Made, want: &[Vec<u32>], got: &[Vec<u32>], compared: &mut u64) -> usize {
    assert_eq!(want.len(), 5, "{what}: five outputs");
    assert_eq!(got.len(), 5, "{what}: five outputs");
    let mut bad = 0;
    // The counter, and nothing else of its buffer.
    bad += differences(&format!("{what}: counter"), &want[COUNTER], &got[COUNTER]);
    *compared += want[COUNTER].len() as u64;
    // The list: the entries reserved as a set, the rest word for word.
    let start = made.start as usize;
    let end = |v: &[Vec<u32>]| (v[COUNTER][0] as usize).clamp(start, v[LIST].len());
    let (end_want, end_got) = (end(want), end(got));
    let mut reserved_want = want[LIST][start..end_want].to_vec();
    let mut reserved_got = got[LIST][start..end_got].to_vec();
    reserved_want.sort_unstable();
    reserved_got.sort_unstable();
    if reserved_want != reserved_got {
        println!("  {what}: the reserved entries differ: {} against {}", reserved_want.len(), reserved_got.len());
        for (a, b) in reserved_want.iter().zip(&reserved_got).filter(|(a, b)| a != b).take(8) {
            println!("    translation {a:#010x}, replacement {b:#010x}");
        }
        bad += 1;
    }
    *compared += reserved_want.len() as u64;
    let last = end_want.max(end_got);
    bad += differences(&format!("{what}: list before"), &want[LIST][..start], &got[LIST][..start]);
    bad += differences(&format!("{what}: list after"), &want[LIST][last..], &got[LIST][last..]);
    *compared += (want[LIST].len() - (last - start)) as u64;
    for (i, name) in [(COLOUR, "colour"), (WORDS, "words"), (PACKED, "packed")] {
        bad += differences(&format!("{what}: {name}"), &want[i], &got[i]);
        *compared += want[i].len() as u64;
    }
    bad
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, dxc and the title's console container (LARP_REPL_CORPUS)"]
fn temporal_resolve_replacement_writes_what_the_translation_writes() {
    let mut gpu = Gpu::new();
    let forms = forms(&gpu, HASH, FILE, &[]);
    assert_eq!(forms.len(), 3, "a translation, a plain and a direct form");
    let hidden = hidden_views(&forms);
    assert_eq!(hidden, vec![(0, 0x1020), (1, 0x260)], "the two constant views on root views");
    // The native fills only the cache entries a group reads. Beside it: the same source filling
    // every entry as the console does (for the times), and one that leaves the last column and
    // row out, which must be seen (the second control).
    let every_plain = form(&gpu, "plain, every entry filled", &forms[1].host, &compile(FILE, &["RESOLVE_FILL_ALL=1"]), false);
    let every_direct =
        form(&gpu, "direct, every entry filled", &forms[2].host, &compile(FILE, &["RESOLVE_FILL_ALL=1", "LARP_DIRECT_CONSTANTS=1"]), true);
    let short = form(&gpu, "control: a column and a row too few", &forms[1].host, &compile(FILE, &["RESOLVE_FILL_SHORT=1"]), false);
    let mut short_seen = 0usize;

    let seeds: u64 = std::env::var("LARP_REPL_SCENES").ok().and_then(|s| s.parse().ok()).unwrap_or(96);
    let first: u64 = std::env::var("LARP_REPL_FIRST").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let (mut bad, mut runs, mut compared) = (0usize, 0u64, 0u64);
    let (mut raw_words, mut raw_list_inside) = (0usize, 0usize);
    // What the translation's outputs show the scenes reached.
    let (mut stored, mut blended, mut flagged, mut reserved, mut none_reserved, mut all_reserved) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut values = std::collections::HashSet::new();
    for seed in first..first + seeds {
        let made = scene(seed, None, false);
        let placed = place_made(&mut gpu, &made, &hidden);
        let want = run_form(&mut gpu, &forms[0], &made.scene, &placed);
        // The statistics words: a pixel stored; more than one frame counted means the history
        // was found and blended in.
        for &x in &want[WORDS] {
            if x != UNTOUCHED {
                stored += 1;
                blended += u64::from((x >> 10) & 7 > 1);
            }
        }
        for &x in want[COLOUR].iter().chain(&want[PACKED]) {
            if x != UNTOUCHED {
                values.insert(x);
            }
        }
        let count = u64::from(want[COUNTER][0].saturating_sub(made.start));
        reserved += count;
        none_reserved += u64::from(count == 0);
        all_reserved += u64::from(count == u64::from(made.groups));
        let end = (want[COUNTER][0] as usize).clamp(made.start as usize, want[LIST].len());
        flagged += want[LIST][made.start as usize..end].iter().filter(|&&e| e >> 24 != 0).count() as u64;
        for f in &forms[1..] {
            let got = run_form(&mut gpu, f, &made.scene, &placed);
            // Word for word, as a checker that knows nothing of the list's order counts: where the
            // raw words differ, by output, and how many of the list's lie outside the entries the
            // pass reserved (those may come in any order: the groups' atomics hand them out).
            let raw = |i: usize| want[i].iter().zip(&got[i]).filter(|(a, b)| a != b).count();
            let start = made.start as usize;
            let stop = (want[COUNTER][0].max(got[COUNTER][0]) as usize).clamp(start, want[LIST].len());
            let list_outside =
                want[LIST].iter().zip(&got[LIST]).enumerate().filter(|(i, (a, b))| a != b && !(start..stop).contains(i)).count();
            raw_words += [COUNTER, LIST, COLOUR, WORDS, PACKED].map(raw).iter().sum::<usize>();
            raw_list_inside += raw(LIST) - list_outside;
            if std::env::var_os("LARP_REPL_RAW").is_some() {
                println!(
                    "RAW {} seed {seed}: counter {}, list {} ({list_outside} outside the reserved entries {start}..{stop}), colour {}, words {}, packed {}",
                    f.name,
                    raw(COUNTER),
                    raw(LIST),
                    raw(COLOUR),
                    raw(WORDS),
                    raw(PACKED)
                );
            }
            let n = compare(&format!("{} seed {seed} ({})", f.name, made.what), &made, &want, &got, &mut compared);
            if n > 0 {
                println!("{} seed {seed}: {n} differences ({})", f.name, made.what);
                bad += 1;
            }
            runs += 1;
        }
        if seed < first + 6 {
            let got = run_form(&mut gpu, &short, &made.scene, &placed);
            let mut words = 0;
            short_seen += usize::from(compare(&format!("{} seed {seed}", short.name), &made, &want, &got, &mut words) > 0);
        }
    }
    println!("the fill that is a column and a row short: seen in {short_seen} of the first scenes (must not be 0)");
    println!("{runs} runs compared over {compared} words, {bad} with differences");
    println!(
        "word for word: {raw_words} words differ, {raw_list_inside} of them reserved list entries in another order (the rest must be 0: {})",
        raw_words - raw_list_inside
    );
    assert_eq!(raw_words, raw_list_inside, "words differ outside the list's reserved entries");
    println!(
        "the translation: {stored} pixels stored, {blended} with history, {} different colour words; {reserved} entries reserved, {flagged} of flagged groups; {none_reserved} scenes with none, {all_reserved} with every group",
        values.len()
    );

    // The control: the same scene with another exposure constant must not compare equal.
    let made = scene(first, None, false);
    let placed = place_made(&mut gpu, &made, &hidden);
    let want = run_form(&mut gpu, &forms[0], &made.scene, &placed);
    let other = scene(first, None, true);
    let other_placed = place_made(&mut gpu, &other, &hidden);
    let mut control_words = 0;
    let mut control = 0;
    for f in &forms[1..] {
        let got = run_form(&mut gpu, f, &other.scene, &other_placed);
        let n = compare(&format!("control, {}", f.name), &made, &want, &got, &mut control_words);
        println!("control, {}: {n} differences (must not be 0)", f.name);
        control += usize::from(n > 0);
    }

    if std::env::var_os("LARP_REPL_TIME").is_some() {
        for (w, h, ratio) in [(1280, 720, 2), (1280, 720, 1), (2560, 1440, 2)] {
            let made = scene(7, Some((w, h, ratio)), false);
            let placed = place_made(&mut gpu, &made, &hidden);
            let all: Vec<&Form> = forms.iter().chain([&every_plain, &every_direct]).collect();
            time_forms(&mut gpu, &format!("{HASH} {}", made.what), &all, &made.scene, &placed, 15);
        }
    }

    assert!(runs > 0 && compared > 0, "nothing was compared");
    assert_eq!(control, forms.len() - 1, "the control compared equal: the comparison sees nothing");
    assert_eq!(bad, 0, "the replacement differs from the translation");
    assert!(short_seen > 0, "a fill that is too short compared equal: the scenes do not read the cache's last entries");
    assert!(
        seeds < 24 || (stored > 1000 && blended > 50 && flagged > 0 && none_reserved > 0 && all_reserved > 0 && values.len() > 1000),
        "the scenes reach too little"
    );
}
