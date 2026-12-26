//! A replacement of a tiled cascade shadow program (`shaders/replace/<hash>.compute.hlsl`)
//! against the translation of the program, on the card: both run on the same made-up
//! scenes and must write the same bits.
//!
//! The programs of `CS_ShadowRenderTiledCascades*` share one binding layout (two view
//! tables; the entries are [`entries`]), so one scene serves each. A scene is a few
//! 16 x 16 tiles of a target whose edges cut tiles, with a G-buffer, shadow maps, a
//! colored (see-through) shadow map, constants and flags drawn from a seeded generator
//! so that the program's paths are taken: lit and shadowed, cascades 0 to 3, the
//! penumbra search and its skip, console waves whose colored shadow is all white and
//! waves where it is not, contact shadows in both modes, the atmospheric and cloud
//! terms. Every output bit is compared: the two targets the program writes (as 32-bit
//! floats, finer than the title's formats) and the tile list it marks.
//!
//! Needs the title's console container of the program, which stays out of the
//! repository:
//!
//! ```text
//! set LARP_REPL_CONSOLE=<the program's console container, e.g. a dump's ..._Wrapped.bin>
//! cargo test --release -p larp-gpu --test tiled_cascades_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_DXIL` (the replacement; default `target\shader-replace\<hash>.compute.dxil`,
//! `<hash>` the layer's name of the container or `LARP_REPL_HASH`), `LARP_REPL_SCENES` (48) and
//! `LARP_REPL_FIRST` (1) for the seeds, `LARP_REPL_TIME=120` to time both programs on a scene of
//! 120 x 120 tiles, `LARP_REPL_SAVE_TRANSLATION=<path>` to keep the translation's DXIL. The same
//! test serves 191ecaed66eea3b1 (`CS_ShadowRenderTiledCascades`) with its container, and the Misc
//! programs (31d703207b51549a and its like), which bind the same tables less the coarse map.
//! `LARP_REPL_PLANT=1` plants zeros, -0, denormals, infinities and NaNs in the scenes' float
//! textures, `=2` in a few of their float constants too. `LARP_REPL_HIST=1` compares nothing and
//! prints how often each word was written to the color target: for a replacement built to
//! write the paths it took in place of its colors (`MISC_COVERAGE`). `LARP_REPL_PIXEL=x,y`
//! prints what both programs wrote at that pixel of every scene. `LARP_REPL_FAR=1` puts about a
//! third of the pixels 70 to 90 units from the camera, where the Misc programs fade their
//! contact march (75 to 85), which the scenes' depths otherwise do not reach.
//!
//! The hair programs of the Misc family (240cb516c1af0bc3 `CS_ShadowRenderTiledMiscHair` and
//! 1d44a723bdebbf27 `CS_ShadowRenderTiledMiscHairAlpha`) bind one more map, the hair shadow map
//! at table 0 +0x5c0, and no penumbra mask (+0x760; 240cb516 no +0x360 either). Every scene has
//! the hair map (the other programs do not read it; it comes from a generator of its own and is
//! placed last, so their scenes are what they were before it): strands a few texels wide over
//! open stretches, so that the three compares pass, fail and fall between, the blocker search
//! hits with all, some or none of its taps, and the penumbra runs from its floor past the
//! long-reach term. What matters for them among the options: the plain seeds take the filter's
//! paths; `LARP_REPL_PLANT` puts edge values into the hair map as into the other maps (`=2` into
//! the radii and scales as well); `LARP_REPL_FAR` does nothing for them (they have no fade by
//! distance: their blend and march fade with the cascades' edge, which the seeds reach in the
//! scenes whose constant at table 1 +0xe0 byte 136 is set, about 7 in 10); a `MISC_COVERAGE`
//! build under `LARP_REPL_HIST=1` counts the paths. 1d44a723 marks its tiles (bit 14 of a tile's
//! word), so its tile list differs from the scene's: the list is compared word for word.
//!
//! `LARP_REPL_CONTROL=1` is the control, a run that must find differences: the replacement runs
//! with one constant changed (the ambient lift at table 1 +0x120 byte 88, which every pixel of
//! the shadow block that is not fully lit carries into both targets), and the test passes only
//! if the comparison then reports differing scenes. Run it beside every proof: a comparison
//! that cannot see this change proves nothing. Every comparing run also asserts that the
//! translation wrote pixels at all.
#![cfg(windows)]
#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss
)]

use std::path::PathBuf;

use larp_shader::RootType;
use larp_shader::emit::{self, HostShader};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
use windows::core::Interface;

#[path = "ncheck/mod.rs"]
mod ncheck;

/// The view heap: as the host's, 1,000,000 views ending in the null slot.
const HEAP: u32 = 1_000_000;
const NULL_SLOT: u32 = HEAP - 1;
/// Byte offsets of the two tables' lists in the lists' buffer (`t252`).
const LIST_0: u32 = 0;
const LIST_1: u32 = 1024;
/// The target's size in tiles of 16 x 16 pixels for the comparisons (the outputs cover whole tiles).
const TILES: u32 = 3;
/// The hair shadow map's place: (table, byte offset of its descriptor).
const HAIR_MAP: (u8, u32) = (0, 0x5c0);
/// The pass's constants (table 1 +0x120) and the dword of the ambient lift in them (byte 88).
const PASS_CONSTANTS: (u8, u32) = (1, 0x120);
const LIFT_DWORD: usize = 22;

// -------------------------------------------------------------------------------------------
// Scenes.

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn u(&mut self, n: u32) -> u32 {
        (self.next() % u64::from(n.max(1))) as u32
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn f(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fmt {
    Rgba32F,
    Rg32F,
    R32F,
    Rgba32U,
    R32U,
}

impl Fmt {
    fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Fmt::Rgba32F => DXGI_FORMAT_R32G32B32A32_FLOAT,
            Fmt::Rg32F => DXGI_FORMAT_R32G32_FLOAT,
            Fmt::R32F => DXGI_FORMAT_R32_FLOAT,
            Fmt::Rgba32U => DXGI_FORMAT_R32G32B32A32_UINT,
            Fmt::R32U => DXGI_FORMAT_R32_UINT,
        }
    }
    fn channels(self) -> usize {
        match self {
            Fmt::Rgba32F | Fmt::Rgba32U => 4,
            Fmt::Rg32F => 2,
            Fmt::R32F | Fmt::R32U => 1,
        }
    }
}

/// A texture: `words` per subresource (mip-major within each layer), 32 bits a channel.
struct Tex {
    fmt: Fmt,
    w: u32,
    h: u32,
    layers: u32,
    array: bool,
    mips: u32,
    words: Vec<Vec<u32>>,
}

impl Tex {
    /// A texture whose texel (x, y) of mip m, channel c is `f(m, x, y, c)`.
    fn make(fmt: Fmt, w: u32, h: u32, mips: u32, mut f: impl FnMut(u32, u32, u32, usize) -> u32) -> Tex {
        let mut words = Vec::new();
        for m in 0..mips {
            let (mw, mh) = ((w >> m).max(1), (h >> m).max(1));
            let mut v = Vec::with_capacity((mw * mh) as usize * fmt.channels());
            for y in 0..mh {
                for x in 0..mw {
                    for c in 0..fmt.channels() {
                        v.push(f(m, x, y, c));
                    }
                }
            }
            words.push(v);
        }
        Tex { fmt, w, h, layers: 1, array: false, mips, words }
    }
}

enum View {
    Tex(Tex),
    /// A typed buffer read through a float view (`Buffer<float4>`), as the translation does.
    Typed(Vec<u32>),
    /// Bytes: a raw view, or a constant view's constants (a raw view too: the dword in
    /// the list has no top bit).
    Raw(Vec<u32>),
    /// The tile list, read and written through a float view.
    RwTyped(Vec<u32>),
    /// An output target.
    RwTex,
}

struct Scene {
    /// (table, byte offset of the descriptor in the table), view.
    entries: Vec<((u8, u32), View)>,
    /// The depth the contact march samples, taken from the heap by an index in a constant.
    heap_tex: (u32, Tex),
    groups: u32,
    /// The outputs' side in pixels.
    side: u32,
}

/// Little-endian constants by byte offset.
struct Words(Vec<u32>);

impl Words {
    fn random(r: &mut Rng, bytes: u32, lo: f32, hi: f32) -> Words {
        Words((0..bytes / 4).map(|_| r.f(lo, hi).to_bits()).collect())
    }
    fn f(&mut self, at: u32, v: f32) -> &mut Self {
        self.0[(at / 4) as usize] = v.to_bits();
        self
    }
    fn u(&mut self, at: u32, v: u32) -> &mut Self {
        self.0[(at / 4) as usize] = v;
        self
    }
}

fn smooth(x: u32, y: u32, seed: u32, scale: f32) -> f32 {
    let (fx, fy) = (x as f32 * scale, y as f32 * scale);
    let s = seed as f32 * 0.37;
    0.5 + 0.25 * (fx * 1.3 + s).sin() * (fy * 0.7 - s).cos() + 0.25 * (fx * 0.4 + fy * 0.9 + s * 2.0).sin()
}

fn tiled_cascades_scene(r: &mut Rng, tiles: u32) -> Scene {
    let side = 16 * tiles;
    let mut e: Vec<((u8, u32), View)> = Vec::new();
    // Target: edges that cut the last row and column of tiles.
    let tw = side - r.u(14) - 1;
    let th = side - r.u(14) - 1;
    let (w, h) = (side, side);
    let px = |x: u32, y: u32| x < tw && y < th;
    let _ = px;

    // ---- Table 1 ----
    // +0x0: light direction at 272.
    let mut l = Words::random(r, 512, -1.0, 1.0);
    let (lx, ly) = (r.f(-0.6, 0.6), r.f(-0.6, 0.6));
    let lz = -(1.0 - lx * lx - ly * ly).max(0.05).sqrt();
    l.f(272, lx).f(276, ly).f(280, lz);
    e.push(((1, 0x0), View::Raw(l.0)));
    // +0x20: the tile list's first index at the byte the constant at +0xc0 names.
    let k = r.u(32);
    let base = r.u(4);
    let mut t20 = Words::random(r, 512, 0.0, 1.0);
    t20.u(k << 3, base);
    e.push(((1, 0x20), View::Raw(t20.0)));
    let mut tc0 = Words::random(r, 64, 0.0, 1.0);
    tc0.u(0, k | (r.u(8) << 5));
    e.push(((1, 0xc0), View::Raw(tc0.0)));
    // +0x80: projection and the target's size.
    let mut t80 = Words::random(r, 256, -0.05, 0.05);
    t80.f(8, r.f(0.8, 1.2)).f(12, r.f(-0.02, 0.02));
    t80.f(16, 1.0 + r.f(-0.1, 0.1)).f(20, r.f(-0.1, 0.1)).f(24, r.f(-0.1, 0.1));
    t80.f(28, r.f(-0.1, 0.1)).f(32, 1.0 + r.f(-0.1, 0.1)).f(36, r.f(-0.1, 0.1));
    t80.f(40, r.f(-0.1, 0.1)).f(44, r.f(-0.1, 0.1)).f(48, 1.0 + r.f(-0.1, 0.1));
    t80.f(68, tw as f32).f(72, th as f32).f(76, 1.0 / tw as f32).f(80, 1.0 / th as f32);
    e.push(((1, 0x80), View::Raw(t80.0)));
    // +0xe0: cascades.
    let mut ce = Words::random(r, 1024, -0.2, 0.2);
    // Light space: a rotation near the identity.
    for (i, at) in [0u32, 4, 8, 16, 20, 24, 32, 36, 40].iter().enumerate() {
        let diag = matches!(i, 0 | 4 | 8);
        ce.f(*at, if diag { 1.0 } else { 0.0 } + r.f(-0.2, 0.2));
    }
    ce.f(44, r.f(0.0, 0.08)); // s71: the threshold's jitter
    ce.u(60, u32::from(!r.chance(0.05)));
    ce.f(76, r.f(0.1, 2.0));
    ce.f(80, r.f(0.5, 2.0)).f(84, r.f(0.0, 2.0)).f(88, r.f(0.2, 3.0)).f(92, r.f(0.0, 1.0));
    for c in 0..4 {
        // Penumbra radius per cascade: some below 2 (the search skipped).
        ce.f(96 + 4 * c, if r.chance(0.2) { r.f(0.5, 2.0) } else { r.f(2.0, 7.0) });
        ce.f(112 + 4 * c, r.f(5.0, 400.0));
    }
    ce.u(136, u32::from(r.chance(0.7)));
    ce.f(140, if r.chance(0.5) { 3.0 } else { 4.0 });
    let reach = [r.f(4.0, 10.0), r.f(10.0, 18.0), r.f(16.0, 30.0), r.f(30.0, 60.0)];
    for c in 0..4u32 {
        let s = 0.5 / reach[c as usize];
        ce.f(144 + 16 * c, s * r.f(0.9, 1.1)).f(148 + 16 * c, s * r.f(0.9, 1.1));
        ce.f(152 + 16 * c, r.f(0.015, 0.03)).f(156 + 16 * c, r.f(-1.0, 1.0));
        ce.f(208 + 16 * c, r.f(-0.05, 0.05)).f(212 + 16 * c, r.f(-0.05, 0.05));
        ce.f(216 + 16 * c, r.f(0.3, 0.6)).f(220 + 16 * c, r.f(-1.0, 1.0));
        ce.f(272 + 4 * c, r.f(0.0, 0.004)).f(288 + 4 * c, r.f(0.0, 0.01)).f(304 + 4 * c, r.f(0.002, 0.02));
    }
    ce.f(336, r.f(0.5, 2.0)).f(340, r.f(0.0, 1.0)).f(344, 1.0 / 256.0).f(348, 1.0 / 1024.0);
    ce.u(452, u32::from(r.chance(0.5)));
    // The cloud shadow's projection (528..575): world to [0, 1].
    for (at, v) in [(528u32, 0.02f32), (532, 0.0), (536, 0.0), (540, 0.5), (544, 0.0), (548, 0.02), (552, 0.0), (556, 0.5)] {
        ce.f(at, v + r.f(-0.005, 0.005));
    }
    ce.f(560, r.f(-0.05, 0.05)).f(564, r.f(-0.05, 0.05)).f(568, r.f(0.0, 0.1)).f(572, r.f(0.0, 1.0));
    e.push(((1, 0xe0), View::Raw(ce.0)));
    // +0x100: camera origin (192) and the depth rows of the march's projection (360..423).
    let mut t100 = Words::random(r, 512, -0.1, 0.1);
    t100.f(192, r.f(-2.0, 2.0)).f(196, r.f(-2.0, 2.0)).f(200, r.f(-5.0, 5.0));
    t100.f(360, r.f(-0.05, 0.05)).f(364, r.f(-0.05, 0.05));
    t100.f(376, r.f(-0.05, 0.05)).f(380, r.f(-0.05, 0.05));
    t100.f(392, r.f(0.0, 0.1)).f(396, 1.0 + r.f(-0.1, 0.1));
    t100.f(408, r.f(0.5, 1.0)).f(412, r.f(-0.2, 0.2));
    e.push(((1, 0x100), View::Raw(t100.0)));
    // +0x120: the view.
    let mut cam = Words::random(r, 1024, -0.1, 0.1);
    cam.f(0, 1.0 + r.f(-0.1, 0.1)).f(4, r.f(-0.1, 0.1)).f(8, r.f(-0.1, 0.1)).f(12, r.f(0.5, 1.5));
    cam.f(16, r.f(-0.1, 0.1)).f(20, 1.0 + r.f(-0.1, 0.1)).f(24, r.f(-0.1, 0.1)).f(28, r.f(0.5, 1.5));
    cam.f(32, r.f(-0.2, 0.2)).f(36, r.f(-0.2, 0.2)).f(40, -1.0 + r.f(-0.1, 0.1));
    cam.f(48, r.f(-50.0, 50.0)).f(52, r.f(-50.0, 50.0)).f(56, r.f(-5.0, 5.0)).f(60, r.f(-0.01, 0.01));
    cam.f(64, r.f(-0.01, 0.01)).f(68, r.f(-0.01, 0.01));
    cam.f(88, if r.chance(0.5) { 0.0 } else { r.f(0.0, 0.3) });
    cam.f(96, r.f(0.5, 2.0)).f(100, r.f(0.0, 1.0)).f(104, r.f(0.0, 1.0)).f(108, r.f(0.0, 0.05));
    for at in [112u32, 116, 120, 152, 156, 180, 184, 240, 244, 248, 272, 276] {
        cam.f(at, r.f(0.0, 1.0));
    }
    cam.u(252, r.u(0x400) & 0x234);
    cam.f(256, r.f(0.0, 5.0)).f(260, r.f(6.0, 30.0)).f(264, r.f(0.0, 1.0)).f(268, r.f(0.5, 2.0));
    cam.u(280, r.u(4));
    cam.u(292, u32::from(r.chance(0.5)));
    cam.u(296, u32::from(r.chance(0.5)));
    // The march's view-projection (496..559): near the identity, w from z.
    for i in 0..16u32 {
        let v = match i {
            0 | 5 => 1.0,
            10 => 0.5,
            11 => 1.0,
            14 => 0.5,
            15 => 0.0,
            _ => 0.0,
        };
        cam.f(496 + 4 * i, v + r.f(-0.05, 0.05));
    }
    e.push(((1, 0x120), View::Raw(cam.0)));

    // ---- Table 0 ----
    // +0x60: per-entity words (24: bits 20, 21), stride 32; +0x260: entity to index (12: >> 16), stride 48.
    let mut ents = Words((0..256 * 8).map(|_| r.next() as u32).collect());
    for i in 0..256u32 {
        ents.u(i * 32 + 24, (r.next() as u32) & 0xffcf_ffff | (r.u(4) << 20));
    }
    e.push(((0, 0x60), View::Raw(ents.0)));
    let mut map = Words((0..256 * 12).map(|_| r.next() as u32).collect());
    for i in 0..256u32 {
        map.u(i * 48 + 12, (r.u(256) << 16) | (r.next() as u32 & 0xffff));
    }
    e.push(((0, 0x260), View::Raw(map.0)));
    // +0xa0: one bit a pixel.
    e.push(((0, 0xa0), View::Typed((0..256).map(|_| r.next() as u32).collect())));
    // +0x120: the cloud shadow's two constants (580).
    let mut t120 = Words::random(r, 1024, 0.0, 1.0);
    t120.f(580, r.f(0.0, 1.0)).f(584, r.f(0.0, 0.5));
    e.push(((0, 0x120), View::Raw(t120.0)));
    // +0x140: slope (308), the cascade-0 test's switch (1324), the frame (1520), a jitter (1532).
    let mut t140 = Words::random(r, 2048, 0.0, 1.0);
    t140.f(308, r.f(0.0, 0.05));
    t140.u(1324, if r.chance(0.5) { 0x3f80_0000 } else { 0 });
    t140.u(1520, r.next() as u32);
    t140.u(1532, r.u(1000)).u(1536, r.u(1000));
    e.push(((0, 0x140), View::Raw(t140.0)));
    // +0x1e0: decal frames (stride 32); +0x220: one bit a pixel (stride 4).
    e.push(((0, 0x1e0), View::Raw(Words::random(r, 2048 * 32, -1.0, 1.0).0)));
    e.push(((0, 0x220), View::Raw((0..512).map(|_| r.next() as u32).collect())));
    // Constant views.
    let mut c840 = Words::random(r, 256, 0.0, 1.0);
    c840.f(56, r.f(0.0, 1.0)).f(60, r.f(0.5, 8.0)).f(64, r.f(0.0, 1.0));
    c840.f(80, r.f(0.5, 2.0)).f(84, r.f(0.0, 1.0)).f(88, r.f(0.5, 4.0));
    e.push(((0, 0x840), View::Raw(c840.0)));
    let mut c860 = Words::random(r, 2048, 0.0, 1.0);
    c860.u(1852, r.u(64));
    c860.f(1868, r.f(-10.0, 30.0));
    e.push(((0, 0x860), View::Raw(c860.0)));
    let heap_slot = 2000 + r.u(1000);
    let mut c880 = Words::random(r, 1024, 0.0, 1.0);
    c880.u(536, heap_slot);
    e.push(((0, 0x880), View::Raw(c880.0)));
    let mut c8a0 = Words::random(r, 256, 0.0, 1.0);
    c8a0.f(0, r.f(-60.0, -20.0)).f(4, r.f(-60.0, -20.0)).f(8, r.f(80.0, 120.0)).f(12, r.f(80.0, 120.0));
    c8a0.f(16, r.f(-30.0, -10.0)).f(20, r.f(-30.0, -10.0)).f(24, r.f(40.0, 60.0)).f(28, r.f(40.0, 60.0));
    e.push(((0, 0x8a0), View::Raw(c8a0.0)));

    // G-buffer.
    let seed = r.u(1000);
    let neg = r.f(0.0, 0.2);
    let depth = Tex::make(Fmt::R32F, w, h, 1, |_, x, y, _| {
        let d = (0.3 + 0.6 * smooth(x, y, seed, 0.2)).clamp(0.0, 0.97);
        let n = ((x * 7 + y * 13 + seed) % 11) as f32 * 0.004;
        let v = d + n;
        (if ((x * 31 + y * 17 + seed) % 100) as f32 / 100.0 < neg { -v } else { v }).to_bits()
    });
    e.push(((0, 0x540), View::Tex(depth)));
    let gb = |r: &mut Rng, f: &mut dyn FnMut(&mut Rng, usize) -> f32| {
        let mut words = Vec::new();
        for _ in 0..w * h {
            for c in 0..4 {
                words.push(f(r, c).to_bits());
            }
        }
        Tex { fmt: Fmt::Rgba32F, w, h, layers: 1, array: false, mips: 1, words: vec![words] }
    };
    let byte = |r: &mut Rng| r.u(256) as f32 / 255.0;
    let g680 = gb(r, &mut |r, c| if c == 0 && r.chance(0.2) { 1.0 } else if c == 0 { r.unit() } else { byte(r) });
    let g3c0 = gb(r, &mut |r, _| byte(r));
    let g560 = gb(r, &mut |r, c| match c {
        3 => 0.0,
        _ => byte(r),
    });
    let g440 = gb(r, &mut |r, c| if c == 3 && r.chance(0.3) { 0.0 } else { r.unit() });
    let g480 = gb(r, &mut |r, _| r.unit());
    let g740 = gb(r, &mut |r, c| if c == 2 && r.chance(0.3) { 1.0 } else { byte(r) });
    e.push(((0, 0x680), View::Tex(g680)));
    e.push(((0, 0x3c0), View::Tex(g3c0)));
    e.push(((0, 0x560), View::Tex(g560)));
    e.push(((0, 0x440), View::Tex(g440)));
    e.push(((0, 0x480), View::Tex(g480)));
    e.push(((0, 0x740), View::Tex(g740)));
    let stencil = {
        let mut words = Vec::new();
        for _ in 0..w * h {
            let lo = if r.chance(0.6) { 0 } else { r.u(8) };
            let y = lo | (r.u(2) << 3) | (r.u(2) << 6) | (r.u(2) << 4);
            words.extend([r.next() as u32, y, r.next() as u32, r.next() as u32]);
        }
        Tex { fmt: Fmt::Rgba32U, w, h, layers: 1, array: false, mips: 1, words: vec![words] }
    };
    e.push(((0, 0x320), View::Tex(stencil)));
    e.push(((0, 0x4a0), View::Tex(Tex::make(Fmt::R32F, w, h, 1, |_, x, y, _| (0.2 + 0.7 * smooth(x, y, seed + 1, 0.3)).to_bits()))));
    e.push(((0, 0x760), View::Tex(Tex::make(Fmt::R32F, w, h, 1, |_, x, y, _| {
        (if (x + y) % 5 == 0 { 0.0 } else { smooth(x, y, seed + 2, 0.5).clamp(0.0, 1.0) }).to_bits()
    }))));
    // Half resolution depth and flags.
    let (hw, hh) = (w / 2 + 1, h / 2 + 1);
    e.push(((0, 0x6a0), View::Tex(Tex::make(Fmt::R32F, hw, hh, 1, |_, x, y, _| {
        let lz = 1.0 / (1.0 - (0.3 + 0.6 * smooth(2 * x, 2 * y, seed, 0.2)).clamp(0.0, 0.97));
        (lz * if (x + y) % 3 == 0 { 1.2 } else { 1.0 }).to_bits()
    }))));
    let mut hf = Rng(u64::from(seed) * 77 + 5);
    e.push(((0, 0x6e0), View::Tex(Tex::make(Fmt::R32U, hw, hh, 1, |_, _, _, _| {
        (hf.next() as u32) & if hf.chance(0.8) { !0x2000 } else { !0 }
    }))));
    // Blue noise.
    let mut bn = Rng(u64::from(seed) * 31 + 7);
    let mut noise = Tex::make(Fmt::R32F, 64, 64, 1, |_, _, _, _| bn.unit().to_bits());
    noise.array = true;
    e.push(((0, 0x5e0), View::Tex(noise)));
    // Sampled maps, three levels each, the levels unlike.
    let mut sr = Rng(r.next());
    let color = |sr: &mut Rng, w: u32, h: u32| {
        let s = sr.u(1000);
        let mut cr = Rng(sr.next());
        Tex::make(Fmt::Rgba32F, w, h, 3, move |m, x, y, c| {
            (smooth(x, y, s + m * 3 + c as u32, 0.4) + cr.f(-0.05, 0.05)).to_bits()
        })
    };
    e.push(((0, 0x2c0), View::Tex(color(&mut sr, 64, 64))));
    e.push(((0, 0x340), View::Tex(color(&mut sr, 64, 64))));
    e.push(((0, 0x380), View::Tex(color(&mut sr, 64, 64))));
    e.push(((0, 0x4c0), View::Tex(color(&mut sr, 64, 64))));
    e.push(((0, 0x720), View::Tex(color(&mut sr, 64, 64))));
    e.push(((0, 0x4e0), View::Tex(color(&mut sr, 64, 64))));
    // Shadow maps: four cascades stacked in v.
    let ss = sr.u(1000);
    let mut nr = Rng(sr.next());
    let sm = Tex::make(Fmt::R32F, 256, 1024, 3, |m, x, y, _| {
        (0.2 + 0.6 * smooth(x << m, y << m, ss, 0.05) + nr.f(-0.08, 0.08)).to_bits()
    });
    e.push(((0, 0x360), View::Tex(sm)));
    // The see-through casters' depth: none (1.0) over much of the map.
    let sa = sr.u(1000);
    let mut ar = Rng(sr.next());
    let clear = sr.f(0.2, 0.8);
    let am = Tex::make(Fmt::R32F, 256, 1024, 3, |m, x, y, _| {
        let open = smooth(x << m, y << m, sa + 5, 0.02) < clear;
        if open { 1.0f32.to_bits() } else { (0.15 + 0.6 * smooth(x << m, y << m, sa, 0.07) + ar.f(-0.05, 0.05)).to_bits() }
    });
    e.push(((0, 0x420), View::Tex(am)));
    // Their color: white in blocks (so whole console waves read white), colors elsewhere.
    let sc = sr.u(1000);
    let white = sr.f(0.3, 0.9);
    let mut cr = Rng(sr.next());
    let tint = Tex::make(Fmt::Rgba32F, 256, 1024, 3, |m, x, y, c| {
        let block = smooth((x << m) / 32, (y << m) / 32, sc, 1.7) < white;
        if block || c == 3 { 1.0f32.to_bits() } else { (0.2 + 0.7 * smooth(x << m, y << m, sc + c as u32, 0.1) + cr.f(-0.05, 0.05)).to_bits() }
    });
    e.push(((0, 0x3e0), View::Tex(tint)));
    let coarse = Tex::make(Fmt::Rg32F, 64, 256, 1, |_, x, y, c| {
        if c == 0 { (0.1 + 0.6 * smooth(x * 4, y * 4, ss, 0.05)).to_bits() } else { (0.3 + 0.6 * smooth(x, y, ss + 9, 0.2)).to_bits() }
    });
    e.push(((0, 0x520), View::Tex(coarse)));

    // Outputs and the tile list: tiles in a shuffled order with random flags, words past them random.
    let n = tiles * tiles;
    let mut order: Vec<u32> = (0..n).collect();
    for i in (1..order.len()).rev() {
        let j = r.u(i as u32 + 1) as usize;
        order.swap(i, j);
    }
    let mut list: Vec<u32> = (0..3 * n + 64).map(|_| r.next() as u32 & !0x4000_0000).collect();
    for (g, t) in order.iter().enumerate() {
        let flags = (r.next() as u32 & 0xbffb) | if r.chance(0.5) { 0x2004 } else { 0 };
        list[base as usize + g] = (t % tiles) | ((t / tiles) << 8) | (flags << 16);
    }
    e.push(((0, 0x780), View::RwTyped(list)));
    e.push(((0, 0x7c0), View::RwTex));
    e.push(((0, 0x7e0), View::RwTex));

    // The contact march's depth (signed: below 0 is a mark).
    let sd = sr.u(1000);
    let mut dr = Rng(sr.next());
    let march = Tex::make(Fmt::R32F, 64, 64, 1, |_, x, y, _| {
        let v = 0.2 + 0.7 * smooth(x, y, sd, 0.3) + dr.f(-0.05, 0.05);
        (if dr.chance(0.15) { -v } else { v }).to_bits()
    });

    // The hair shadow map (the hair programs' compares and blocker search), four cascades stacked
    // in v as the other shadow maps: strands a few texels wide over open stretches (1.0). From a
    // generator of its own, seeded by numbers the scene has drawn already, and placed last: the
    // views, their slots and the draws of every scene are what they were without it.
    let mut hr = Rng(u64::from(seed) * 977 + u64::from(ss) * 131 + 0x5c0);
    let hs = hr.u(1000);
    let open = hr.f(0.25, 0.6);
    let strand = 2 + hr.u(5);
    let hair = Tex::make(Fmt::R32F, 256, 1024, 3, |m, x, y, _| {
        let (fx, fy) = (x << m, y << m);
        if smooth(fx, fy, hs + 5, 0.03) < open || (fx / strand + fy / (strand * 6)) % 2 == 1 {
            1.0f32.to_bits()
        } else {
            (0.15 + 0.6 * smooth(fx, fy, hs, 0.06) + hr.f(-0.04, 0.04)).to_bits()
        }
    });
    e.push((HAIR_MAP, View::Tex(hair)));
    Scene { entries: e, heap_tex: (heap_slot, march), groups: n, side }
}

/// The float constants of the scene's constant views, by (table, descriptor byte offset): the
/// byte offsets [`plant_edge_values`] may overwrite (no flags, counts or indices).
fn float_constants(table: u8, at: u32) -> Vec<u32> {
    let span = |a: u32, b: u32| (a..b).step_by(4);
    match (table, at) {
        (1, 0x0) => span(272, 284).collect(),
        (1, 0xe0) => span(0, 48)
            .chain([76])
            .chain(span(80, 128))
            .chain(span(144, 272))
            .chain(span(272, 320))
            .chain(span(336, 352))
            .chain(span(528, 576))
            .collect(),
        (1, 0x100) => vec![192, 196, 200, 360, 364, 376, 380, 392, 396, 408, 412],
        (1, 0x120) => span(0, 44)
            .chain(span(48, 72))
            .chain([88])
            .chain(span(96, 124))
            .chain([152, 156, 180, 184, 240, 244, 248])
            .chain(span(256, 280))
            .chain(span(496, 560))
            .collect(),
        (0, 0x860) => span(1792, 1824).chain(span(1840, 1872)).collect(),
        (0, 0x8a0) => span(0, 32).collect(),
        (0, 0x840) => vec![56, 60, 64, 80, 84, 88],
        (0, 0x140) => vec![308],
        (0, 0x120) => vec![580, 584],
        _ => Vec::new(),
    }
}

/// Edge values in a scene's inputs: about one word in 300 of every float texture (each level)
/// becomes a zero, -0, a denormal, an infinity, a NaN, 1 or the least normal float; with
/// `constants`, one to three of the float constants too.
fn plant_edge_values(r: &mut Rng, s: &mut Scene, constants: bool) {
    const EDGE: [u32; 10] =
        [0, 0x8000_0000, 0x0001_16c2, 0x8001_16c2, 0x7f80_0000, 0xff80_0000, 0x7fc0_0000, 0xffc0_0000, 0x3f80_0000, 0x0080_0000];
    let edge = |r: &mut Rng| EDGE[r.u(EDGE.len() as u32) as usize];
    let plant_tex = |r: &mut Rng, t: &mut Tex| {
        if !matches!(t.fmt, Fmt::Rgba32F | Fmt::Rg32F | Fmt::R32F) {
            return;
        }
        for words in &mut t.words {
            for _ in 0..(words.len() / 300).max(1) {
                let i = r.u(words.len() as u32) as usize;
                words[i] = edge(r);
            }
        }
    };
    let mut places = Vec::new();
    for (i, ((table, at), view)) in s.entries.iter_mut().enumerate() {
        match view {
            // (the hair map after everything else, below)
            View::Tex(t) => {
                if (*table, *at) != HAIR_MAP {
                    plant_tex(r, t);
                }
            }
            View::Raw(_) => places.extend(float_constants(*table, *at).into_iter().map(|off| (i, off))),
            _ => {}
        }
    }
    plant_tex(r, &mut s.heap_tex.1);
    if constants {
        for _ in 0..=r.u(3) {
            let (i, off) = places[r.u(places.len() as u32) as usize];
            if let View::Raw(words) = &mut s.entries[i].1 {
                words[(off / 4) as usize] = edge(r);
            }
        }
    }
    // The hair map last: the draws for the views that were there before it stay as they were.
    for ((table, at), view) in &mut s.entries {
        if let (View::Tex(t), true) = (view, (*table, *at) == HAIR_MAP) {
            plant_tex(r, t);
        }
    }
}

/// The scene's constants of the pass (table 1 +0x120).
fn pass_constants(s: &Scene) -> Vec<u32> {
    s.entries
        .iter()
        .find_map(|((table, at), view)| match view {
            View::Raw(w) if (*table, *at) == PASS_CONSTANTS => Some(w.clone()),
            _ => None,
        })
        .expect("the pass's constants")
}

/// Writes `words` into the placed buffer of the constant view at `key` (the tables' lists and
/// the root SRVs of constants both read that buffer).
fn refill_constants(gpu: &mut Gpu, p: &Placed, key: (u8, u32), words: &[u32]) {
    let mut keep = Vec::new();
    gpu.begin();
    let (_, buffer) = p.raw.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("no constants at {key:?}"));
    gpu.fill(buffer, words, &mut keep);
    gpu.submit();
}

/// `LARP_REPL_FAR`: about a third of the pixels get a depth that puts them 70 to 90 units from
/// the camera (their signs, the marks, are kept).
fn far_depths(r: &mut Rng, s: &mut Scene) {
    let (proj_a, proj_b) = s
        .entries
        .iter()
        .find_map(|((table, at), view)| match view {
            View::Raw(w) if (*table, *at) == (1, 0x80) => Some((f32::from_bits(w[2]), f32::from_bits(w[3]))),
            _ => None,
        })
        .expect("the projection's constants");
    for ((table, at), view) in &mut s.entries {
        if let (View::Tex(depth), (0, 0x540)) = (view, (*table, *at)) {
            for w in &mut depth.words[0] {
                if r.chance(0.33) {
                    let d = 1.0 + proj_b - proj_a / r.f(70.0, 90.0);
                    *w = (*w & 0x8000_0000) | d.to_bits();
                }
            }
        }
    }
}

// -------------------------------------------------------------------------------------------
// The card.

struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    done: u64,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    view_size: u32,
    /// A copy lies on the open list with no barrier behind it: no dispatch may follow in that
    /// list (`record` refuses). On the 4080 a copy into an output could land after a fast
    /// program's stores.
    open_copy: std::cell::Cell<bool>,
}

fn heap_props(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }
}

fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

impl Gpu {
    fn new() -> Gpu {
        // SAFETY: plain object creation on the default adapter.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12CreateDevice");
            let device = device.unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: HEAP,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .expect("a view heap of 1,000,000");
            let samplers: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                    NumDescriptors: 16,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .unwrap();
            let view_size = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Gpu { device, queue, alloc, list, fence, done: 0, views, samplers, view_size, open_copy: std::cell::Cell::new(false) }
        }
    }

    fn begin(&self) {
        // SAFETY: the allocator's lists have run (`submit` waits).
        unsafe {
            self.alloc.Reset().unwrap();
            self.list.Reset(&self.alloc, None).unwrap();
        }
    }

    fn submit(&mut self) {
        // SAFETY: a recorded list; waits for it before returning.
        unsafe {
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast::<ID3D12CommandList>().unwrap())]);
            // (waited for below: whatever the list copied is there before the next list runs)
            self.open_copy.set(false);
            self.done += 1;
            self.queue.Signal(&self.fence, self.done).unwrap();
            while self.fence.GetCompletedValue() < self.done {
                std::thread::sleep(std::time::Duration::from_millis(1));
                if let Err(e) = self.device.GetDeviceRemovedReason() {
                    panic!("device removed: {e}");
                }
            }
        }
    }

    fn slot(&self, i: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a live heap.
        let start = unsafe { self.views.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + i as usize * self.view_size as usize }
    }

    fn resource(&self, kind: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        unsafe {
            self.device
                .CreateCommittedResource(&heap_props(kind), D3D12_HEAP_FLAG_NONE, desc, state, None, &mut r)
                .expect("CreateCommittedResource");
        }
        r.unwrap()
    }

    /// A buffer on the card holding `words` (copied in on the open list; `keep` holds the upload).
    fn buffer(&self, words: &[u32], uav: bool, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        // A buffer that is only read may be a table's constant view bound as a root constant
        // buffer (`LARP_ROOT_CONSTANTS=1`): the card may then read whole 256-byte rows up to the
        // 65536 bytes a constant view can have, so it gets that room. Views keep the words' size.
        let bytes = if uav { (words.len() as u64 * 4).max(256) } else { (words.len() as u64 * 4).max(1 << 16).next_multiple_of(256) };
        let flags = if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE };
        let b = self.resource(D3D12_HEAP_TYPE_DEFAULT, &buffer_desc(bytes, flags), D3D12_RESOURCE_STATE_COMMON);
        self.fill(&b, words, keep);
        b
    }

    fn fill(&self, b: &ID3D12Resource, words: &[u32], keep: &mut Vec<ID3D12Resource>) {
        let bytes = (words.len() as u64 * 4).max(256);
        let up = self.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
        // SAFETY: a mapped upload buffer of at least the words' size; an open list.
        unsafe {
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            std::ptr::copy_nonoverlapping(words.as_ptr(), p.cast::<u32>(), words.len());
            up.Unmap(0, None);
            self.list.CopyBufferRegion(b, 0, &up, 0, words.len() as u64 * 4);
        }
        self.open_copy.set(true);
        self.settle(b);
        keep.push(up);
    }

    /// The copy into `r` (a buffer or a texture made for simultaneous access, in the common
    /// state before the copy) is closed with a transition barrier back to the common state, so
    /// that nothing later in the list runs beside it.
    fn settle(&self, r: &ID3D12Resource) {
        // SAFETY: a live resource on an open list; the borrowed pointer is not released.
        unsafe {
            let barrier = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(r),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COPY_DEST,
                        StateAfter: D3D12_RESOURCE_STATE_COMMON,
                    }),
                },
            };
            self.list.ResourceBarrier(&[barrier]);
        }
        self.open_copy.set(false);
    }

    fn texture(&self, t: &Tex, uav: bool, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        let mut flags = D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;
        if uav {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(t.w),
            Height: t.h,
            DepthOrArraySize: t.layers as u16,
            MipLevels: t.mips as u16,
            Format: t.fmt.dxgi(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
            ..Default::default()
        };
        let tex = self.resource(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON);
        self.fill_texture(&tex, t, keep);
        tex
    }

    fn fill_texture(&self, tex: &ID3D12Resource, t: &Tex, keep: &mut Vec<ID3D12Resource>) {
        let n = t.words.len() as u32;
        let mut prints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n as usize];
        let mut rows = vec![0u32; n as usize];
        let mut total = 0u64;
        // SAFETY: a live texture; outputs sized for its subresources; an open list.
        unsafe {
            let desc = tex.GetDesc();
            self.device.GetCopyableFootprints(&desc, 0, n, 0, Some(prints.as_mut_ptr()), Some(rows.as_mut_ptr()), None, Some(&mut total));
            let up = self.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            let p = p.cast::<u8>();
            for (s, words) in t.words.iter().enumerate() {
                let f = prints[s];
                let row = (f.Footprint.Width as usize) * t.fmt.channels() * 4;
                for y in 0..rows[s] as usize {
                    std::ptr::copy_nonoverlapping(
                        words.as_ptr().cast::<u8>().add(y * row),
                        p.add(f.Offset as usize + y * f.Footprint.RowPitch as usize),
                        row,
                    );
                }
            }
            up.Unmap(0, None);
            for s in 0..n {
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(tex),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&up),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: prints[s as usize] },
                };
                self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
            keep.push(up);
        }
        self.open_copy.set(true);
        self.settle(tex);
    }

    /// Copies a buffer or one-level texture back; returns the readback buffer and, for a
    /// texture, its footprint.
    fn read_back(&self, r: &ID3D12Resource) -> (ID3D12Resource, Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>) {
        // SAFETY: a live resource; an open list.
        unsafe {
            let desc = r.GetDesc();
            if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
                let rb = self.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(desc.Width, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
                self.list.CopyBufferRegion(&rb, 0, r, 0, desc.Width);
                return (rb, None);
            }
            let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0;
            self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut f), None, None, Some(&mut total));
            let rb = self.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&rb),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            (rb, Some(f))
        }
    }
}

/// The words read back: a buffer's, or a texture's rows packed.
fn words_of(rb: &ID3D12Resource, f: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, row_words: usize) -> Vec<u32> {
    // SAFETY: a readback buffer the GPU finished writing.
    unsafe {
        let mut p = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut p)).unwrap();
        let p = p.cast::<u8>();
        let out = match f {
            None => {
                let n = rb.GetDesc().Width as usize / 4;
                std::slice::from_raw_parts(p.cast::<u32>(), n).to_vec()
            }
            Some(f) => {
                let mut v = Vec::new();
                for y in 0..f.Footprint.Height as usize {
                    let row = p.add(f.Offset as usize + y * f.Footprint.RowPitch as usize).cast::<u32>();
                    v.extend_from_slice(std::slice::from_raw_parts(row, row_words));
                }
                v
            }
        };
        rb.Unmap(0, None);
        out
    }
}

// -------------------------------------------------------------------------------------------
// The program's binding: the translation's interface, as the host builds it.

fn root_signature(gpu: &Gpu, t: &HostShader) -> ID3D12RootSignature {
    let mut params = Vec::new();
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: emit::USER_DATA_SPACE, Num32BitValues: t.user_data_dwords() },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    for (slots, kind) in [
        (&t.root_srvs, D3D12_ROOT_PARAMETER_TYPE_SRV),
        (&t.root_cbvs, D3D12_ROOT_PARAMETER_TYPE_CBV),
        (&t.root_uavs, D3D12_ROOT_PARAMETER_TYPE_UAV),
    ] {
        for &s in slots {
            params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: kind,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                        ShaderRegister: u32::from(s),
                        RegisterSpace: emit::ROOT_CBV_SPACE,
                        Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            });
        }
    }
    let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> = t
        .static_samplers
        .iter()
        .enumerate()
        .map(|(i, s)| D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER(s.filter as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
            MipLODBias: s.mip_lod_bias,
            MaxAnisotropy: s.max_anisotropy,
            ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
            BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
            MinLOD: s.min_lod,
            MaxLOD: s.max_lod,
            ShaderRegister: i as u32,
            RegisterSpace: emit::SAMPLER_SPACE,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
            },
        },
    };
    // SAFETY: the description points at live arrays.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)).is_err() {
            let e = error.unwrap();
            panic!(
                "root signature: {}",
                String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()))
            );
        }
        let blob = blob.unwrap();
        gpu.device
            .CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()))
            .unwrap()
    }
}

fn pipeline(gpu: &Gpu, root: &ID3D12RootSignature, code: &[u8]) -> ID3D12PipelineState {
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: borrowed for the call; the root signature outlives it.
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    // SAFETY: a valid description.
    let p = unsafe { gpu.device.CreateComputePipelineState(&desc) };
    p.expect("compute pipeline")
}

/// A scene on the card, its views in the heap.
struct Placed {
    lists: ID3D12Resource,
    shifts: ID3D12Resource,
    /// (table, byte offset) to the raw buffer of a constant view, for the root SRVs of
    /// constants (`HostShader::direct_constants`).
    raw: Vec<((u8, u32), ID3D12Resource)>,
    outputs: Vec<((u8, u32), ID3D12Resource)>,
    _inputs: Vec<ID3D12Resource>,
}

fn srv_tex(gpu: &Gpu, r: &ID3D12Resource, t: &Tex, slot: u32) {
    let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: t.fmt.dxgi(),
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    };
    if t.array {
        d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
        d.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MipLevels: t.mips, ArraySize: t.layers, ..Default::default() };
    } else {
        d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
        d.Anonymous.Texture2D = D3D12_TEX2D_SRV { MipLevels: t.mips, ..Default::default() };
    }
    // SAFETY: a live resource and a slot of the heap.
    unsafe { gpu.device.CreateShaderResourceView(r, Some(&d), gpu.slot(slot)) };
}

fn place(gpu: &mut Gpu, s: &Scene) -> Placed {
    let mut keep = Vec::new();
    let mut inputs = Vec::new();
    let mut raw = Vec::new();
    let mut outputs = Vec::new();
    let mut lists = vec![NULL_SLOT; 2048];
    gpu.begin();
    // Null views at slot 0 and the null slot.
    // SAFETY: null views at slots of the heap.
    unsafe {
        let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        gpu.device.CreateShaderResourceView(None, Some(&d), gpu.slot(0));
        gpu.device.CreateShaderResourceView(None, Some(&d), gpu.slot(NULL_SLOT));
    }
    for (i, ((table, at), view)) in s.entries.iter().enumerate() {
        let slot = 16 + i as u32;
        let list = if *table == 0 { LIST_0 } else { LIST_1 };
        lists[((list + at / 32 * 4) / 4) as usize] = slot;
        match view {
            View::Tex(t) => {
                let r = gpu.texture(t, false, &mut keep);
                srv_tex(gpu, &r, t, slot);
                inputs.push(r);
            }
            View::Typed(words) => {
                let r = gpu.buffer(words, false, &mut keep);
                let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_FLOAT,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: words.len() as u32, ..Default::default() },
                    },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(slot)) };
                inputs.push(r);
            }
            View::Raw(words) => {
                let r = gpu.buffer(words, false, &mut keep);
                let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: words.len() as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
                    },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(slot)) };
                raw.push(((*table, *at), r));
            }
            View::RwTyped(words) => {
                let r = gpu.buffer(words, true, &mut keep);
                let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_FLOAT,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: words.len() as u32, ..Default::default() } },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateUnorderedAccessView(&r, None, Some(&d), gpu.slot(slot)) };
                outputs.push(((*table, *at), r));
            }
            View::RwTex => {
                let t = Tex::make(Fmt::Rgba32F, s.side, s.side, 1, |_, _, _, _| 0x7fc0_dead);
                let r = gpu.texture(&t, true, &mut keep);
                let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                // SAFETY: a live texture and a slot.
                unsafe { gpu.device.CreateUnorderedAccessView(&r, None, Some(&d), gpu.slot(slot)) };
                outputs.push(((*table, *at), r));
            }
        }
    }
    let (hslot, ht) = &s.heap_tex;
    let r = gpu.texture(ht, false, &mut keep);
    srv_tex(gpu, &r, ht, *hslot);
    inputs.push(r);
    let lists = gpu.buffer(&lists, false, &mut keep);
    let shifts = gpu.buffer(&vec![0u32; 1 << 21], false, &mut keep);
    gpu.submit();
    drop(keep);
    Placed { lists, shifts, raw, outputs, _inputs: inputs }
}

/// Puts the outputs back as the scene made them.
fn reset_outputs(gpu: &mut Gpu, s: &Scene, p: &Placed) {
    let mut keep = Vec::new();
    gpu.begin();
    for ((key, view), (_, r)) in s.entries.iter().filter(|(_, v)| matches!(v, View::RwTyped(_) | View::RwTex)).zip(&p.outputs) {
        let _ = key;
        match view {
            View::RwTyped(words) => gpu.fill(r, words, &mut keep),
            _ => {
                let t = Tex::make(Fmt::Rgba32F, s.side, s.side, 1, |_, _, _, _| 0x7fc0_dead);
                gpu.fill_texture(r, &t, &mut keep);
            }
        }
    }
    gpu.submit();
}

/// Records the program's binding and `times` dispatches of the placed scene (a UAV barrier
/// between them: each run marks the tile list the next one reads).
fn record(gpu: &Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, times: u32) {
    let mut user = vec![0u32; t.user_data_dwords() as usize];
    for u in &t.user_data {
        user[u.index as usize] = match u.root {
            RootType::Table if u.slot == 0 => LIST_0 * 8,
            RootType::Table if u.slot == 1 => LIST_1 * 8,
            RootType::Other(260) => 0,
            RootType::ResourceHeap => 0,
            other => panic!("user data {u:?}: {other:?} not made by this test"),
        };
    }
    // SAFETY: live objects on an open list; the scene's resources outlive the submit.
    unsafe {
        let l = &gpu.list;
        l.SetDescriptorHeaps(&[Some(gpu.views.clone()), Some(gpu.samplers.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
        for (at, &slot) in (1..).zip(&t.root_srvs) {
            let va = if slot == emit::SLOT_TABLES {
                p.lists.GetGPUVirtualAddress()
            } else if slot == emit::SLOT_SHIFTS {
                p.shifts.GetGPUVirtualAddress()
            } else if let Some(d) = t.direct_constants.iter().find(|d| d.root_slot == slot) {
                let key = (d.table_param, d.entry * 32);
                p.raw.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("no constants at {key:?}")).1.GetGPUVirtualAddress()
            } else {
                panic!("root SRV t{slot} not made by this test")
            };
            l.SetComputeRootShaderResourceView(at, va);
        }
        // The tables' constant views the translation of the combined build reads as root constant
        // buffers (`LARP_ROOT_CONSTANTS=1`): the same bytes a root SRV of them gets, at `b<slot>`.
        // (`root_signature` declares the root CBVs behind the root SRVs.)
        for (at, &slot) in (1 + t.root_srvs.len() as u32..).zip(&t.root_cbvs) {
            let d = t
                .direct_constants
                .iter()
                .find(|d| d.root_slot == slot)
                .unwrap_or_else(|| panic!("root CBV b{slot} is no table constant view's: not made by this test"));
            let key = (d.table_param, d.entry * 32);
            let r = &p.raw.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("no constants at {key:?}")).1;
            assert!(r.GetDesc().Width >= u64::from(d.end).next_multiple_of(256), "the constants at {key:?} are shorter than the {} bytes read", d.end);
            l.SetComputeRootConstantBufferView(at, r.GetGPUVirtualAddress());
        }
        assert!(t.root_uavs.is_empty(), "root UAVs not made by this test");
        // No dispatch behind a copy that no barrier closed, and none beside whatever wrote before it.
        assert!(!gpu.open_copy.get(), "a copy with no barrier behind it before a dispatch in the same list");
        let all = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        l.ResourceBarrier(&[all]);
        for i in 0..times {
            if i > 0 {
                let barrier = D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
                    },
                };
                l.ResourceBarrier(&[barrier]);
            }
            l.Dispatch(s.groups, 1, 1);
        }
    }
}

/// Runs `code` with the translation's binding on the placed scene; the outputs' words.
fn run(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed) -> Vec<Vec<u32>> {
    reset_outputs(gpu, s, p);
    gpu.begin();
    record(gpu, t, root, pso, s, p, 1);
    gpu.submit();
    gpu.begin();
    let backs: Vec<_> = p.outputs.iter().map(|(_, r)| gpu.read_back(r)).collect();
    gpu.submit();
    backs.iter().map(|(rb, f)| words_of(rb, *f, s.side as usize * 4)).collect()
}

/// The card's time for one dispatch of the placed scene: the median of `rounds` lists of `times`
/// dispatches each, in milliseconds.
fn time(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, times: u32, rounds: u32) -> f64 {
    let mut ms = time_samples(gpu, t, root, pso, s, p, times, rounds);
    ms.sort_by(f64::total_cmp);
    ms[ms.len() / 2]
}

/// [`time`]'s samples: the time of a dispatch in each of `rounds` lists, in the lists' order.
fn time_samples(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, times: u32, rounds: u32) -> Vec<f64> {
    // SAFETY: plain creation and queries; the readback is mapped after the GPU finished.
    unsafe {
        let mut heap: Option<ID3D12QueryHeap> = None;
        gpu.device
            .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
            .unwrap();
        let heap = heap.unwrap();
        let rb = gpu.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(256, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
        let freq = gpu.queue.GetTimestampFrequency().unwrap() as f64;
        let mut ms = Vec::new();
        for _ in 0..rounds {
            gpu.begin();
            gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            record(gpu, t, root, pso, s, p, times);
            gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &rb, 0);
            gpu.submit();
            let mut q = std::ptr::null_mut();
            rb.Map(0, None, Some(&mut q)).unwrap();
            let q = std::slice::from_raw_parts(q.cast::<u64>(), 2);
            ms.push((q[1] - q[0]) as f64 / freq * 1000.0 / f64::from(times));
            rb.Unmap(0, None);
        }
        ms
    }
}

fn hash_of(console: &[u8]) -> String {
    // As the layer names programs (`pipeline::shader_hashed`).
    blake3::hash(console).to_hex()[..16].to_owned()
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6 and the title's console container (LARP_REPL_CONSOLE)"]
fn tiled_cascades_replacement_writes_what_the_translation_writes() {
    let console_path = std::env::var_os("LARP_REPL_CONSOLE").expect("LARP_REPL_CONSOLE: the program's console container");
    let console = std::fs::read(&console_path).expect("the console container");
    let mut gpu = Gpu::new();
    // Translate as the layer does on this card (`host.rs`): its wave size, its vendor,
    // and the heap's clamps (`descriptor::translate_as_host`).
    // SAFETY: plain queries.
    unsafe {
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        if gpu.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut o1).cast(), size_of_val(&o1) as u32).is_ok() {
            emit::set_host_max_wave(o1.WaveLaneCountMax);
        }
        let mut o4 = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        let native16 = gpu.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, (&raw mut o4).cast(), size_of_val(&o4) as u32).is_ok()
            && o4.Native16BitShaderOpsSupported.as_bool();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let vendor = factory
            .EnumAdapterByLuid::<windows::Win32::Graphics::Dxgi::IDXGIAdapter1>(gpu.device.GetAdapterLuid())
            .ok()
            .and_then(|a| a.GetDesc1().ok())
            .map_or(0, |d| d.VendorId);
        emit::set_host_nvidia(vendor == 0x10de);
        emit::set_host_amd(vendor == 0x1002);
        emit::set_host_native_16bit(native16);
    }
    larp_gpu::descriptor::translate_as_host(NULL_SLOT);
    let t = emit::translate(&console).expect("the program translates");
    let hash = std::env::var("LARP_REPL_HASH").unwrap_or_else(|_| hash_of(&console));
    let dxil_path = std::env::var_os("LARP_REPL_DXIL").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace").join(format!("{hash}.compute.dxil")),
        PathBuf::from,
    );
    ncheck::made(&hash, "compute", t.root_cbvs.len(), t.root_srvs.len(), t.direct_constants.len());
    let replacement = std::fs::read(&dxil_path).unwrap_or_else(|e| panic!("{}: {e}", dxil_path.display()));
    println!("program {hash}: translation {} bytes, replacement {} ({} bytes)", t.dxil.len(), dxil_path.display(), replacement.len());
    println!("  user data {:?}", t.user_data);
    println!("  root SRVs {:?}; direct constants {:?}", t.root_srvs, t.direct_constants);
    println!("  samplers {:?}", t.samplers);
    if let Some(dump) = std::env::var_os("LARP_REPL_SAVE_TRANSLATION") {
        std::fs::write(&dump, &t.dxil).unwrap();
    }
    let root = root_signature(&gpu, &t);
    let translated = pipeline(&gpu, &root, &t.dxil);
    let ours = pipeline(&gpu, &root, &replacement);

    let scenes: u64 = std::env::var("LARP_REPL_SCENES").ok().and_then(|s| s.parse().ok()).unwrap_or(48);
    let first: u64 = std::env::var("LARP_REPL_FIRST").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let plant: u32 = std::env::var("LARP_REPL_PLANT").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let far = std::env::var_os("LARP_REPL_FAR").is_some();
    let hist = std::env::var_os("LARP_REPL_HIST").is_some();
    // The control: the replacement runs with another ambient lift than the translation, and the
    // comparison must report it.
    let control = std::env::var_os("LARP_REPL_CONTROL").is_some();
    assert!(!(control && hist), "LARP_REPL_CONTROL compares; LARP_REPL_HIST does not");
    let mut pixels_compared: u64 = 0;
    let pixel: Option<(usize, usize)> = std::env::var("LARP_REPL_PIXEL").ok().and_then(|s| {
        let (x, y) = s.split_once(',')?;
        Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
    });
    let mut written = std::collections::BTreeMap::<u32, u32>::new();
    let mut bad_scenes = 0;
    let names = ["tile list (0x780)", "colors (0x7c0)", "visibility (0x7e0)"];
    // `LARP_REPL_TILES`: tiles a side of the compared scenes (3): large scenes for differences of one sample in
    // millions (a coordinate one rounding off shows only where it lies on a texel's edge).
    let tiles_a_side: u32 = std::env::var("LARP_REPL_TILES").ok().and_then(|s| s.parse().ok()).unwrap_or(TILES);
    for seed in first..first + scenes {
        let mut r = Rng(seed);
        let mut scene = tiled_cascades_scene(&mut r, tiles_a_side);
        if plant > 0 {
            plant_edge_values(&mut Rng(seed ^ 0x51ed_270b_9f3c_4a11), &mut scene, plant > 1);
        }
        if far {
            far_depths(&mut Rng(seed ^ 0x0f4a_7c15_3d2e_9b61), &mut scene);
        }
        let placed = place(&mut gpu, &scene);
        let a = run(&mut gpu, &t, &root, &translated, &scene, &placed);
        // For the checker (not where `LARP_REPL_HIST` compares nothing): the translation's
        // outputs with what they held before the run, then the replacement's.
        if !hist {
            let before: Vec<Vec<u32>> = scene
                .entries
                .iter()
                .filter_map(|(_, v)| match v {
                    View::RwTyped(words) => Some(words.clone()),
                    View::RwTex => Some(vec![0x7fc0_dead; (scene.side * scene.side * 4) as usize]),
                    _ => None,
                })
                .collect();
            let case = format!("seed {seed}, {tiles_a_side}x{tiles_a_side} tiles, plant {plant}, far {far}");
            ncheck::reference(&hash, "compute", "translation", &case, Some(&before[..]), &a);
        }
        if control {
            let mut other = pass_constants(&scene);
            other[LIFT_DWORD] = if other[LIFT_DWORD] == 0.5f32.to_bits() { 0.25f32.to_bits() } else { 0.5f32.to_bits() };
            refill_constants(&mut gpu, &placed, PASS_CONSTANTS, &other);
        }
        let b = run(&mut gpu, &t, &root, &ours, &scene, &placed);
        if control {
            refill_constants(&mut gpu, &placed, PASS_CONSTANTS, &pass_constants(&scene));
        }
        if !hist && !control {
            ncheck::candidate(&hash, "compute", "replacement", &b);
        }
        // Repeat the translation: a difference between two runs of one program is the card's,
        // not the replacement's (the tile flag's read-modify-write between waves).
        let a2 = run(&mut gpu, &t, &root, &translated, &scene, &placed);
        if let Some((x, y)) = pixel {
            let at = (y * scene.side as usize + x) * 4;
            for (k, name) in names.iter().enumerate().skip(1) {
                let show = |w: &[u32]| w[at..at + 4].iter().map(|&v| format!("{v:#010x} ({:e})", f32::from_bits(v))).collect::<Vec<_>>().join(" ");
                println!("seed {seed}: {name} ({x}, {y}): translation {}; replacement {}", show(&a[k]), show(&b[k]));
            }
        }
        if hist {
            for &w in b[1].iter().step_by(4).filter(|&&w| w != 0x7fc0_dead) {
                *written.entry(w).or_default() += 1;
            }
            continue;
        }
        // Coverage: lit, shadowed and partly shadowed pixels, colored shadows.
        let vis = &a[2];
        let (mut lit, mut dark, mut part, mut colored) = (0, 0, 0, 0);
        for i in (0..vis.len()).step_by(4) {
            let v = f32::from_bits(vis[i]);
            if vis[i] == 0x7fc0_dead {
                continue;
            }
            if v >= 0.999 {
                lit += 1;
            } else if v <= 0.001 {
                dark += 1;
            } else {
                part += 1;
            }
            let c = &a[1][i..i + 3];
            if c.iter().any(|&x| f32::from_bits(x) < 0.999) {
                colored += 1;
            }
        }
        let mut diffs = 0;
        for (k, name) in names.iter().enumerate() {
            let (x, y, z) = (&a[k], &b[k], &a2[k]);
            if x != z {
                println!("seed {seed}: {name}: the translation's two runs differ");
            }
            let mut shown = 0;
            for i in 0..x.len().min(y.len()) {
                if x[i] != y[i] {
                    diffs += 1;
                    if shown < 6 {
                        shown += 1;
                        let (px, py, c) = if k == 0 { (i, 0, 0) } else { ((i / 4) % scene.side as usize, (i / 4) / scene.side as usize, i % 4) };
                        println!(
                            "seed {seed}: {name} ({px}, {py}).{c}: translation {:#010x} ({}), replacement {:#010x} ({})",
                            x[i],
                            f32::from_bits(x[i]),
                            y[i],
                            f32::from_bits(y[i])
                        );
                    }
                }
            }
        }
        println!("seed {seed}: lit {lit}, shadowed {dark}, partly {part}, colored {colored}; {diffs} words differ");
        pixels_compared += lit + dark + part;
        if diffs > 0 {
            bad_scenes += 1;
        }
    }
    if hist {
        println!("words written to the color target over {scenes} scenes ({} kinds):", written.len());
        for (w, n) in &written {
            println!("  {w:#010x}: {n}");
        }
        let any = |bit: u32| written.iter().filter(|(w, _)| *w >> bit & 1 == 1).map(|(_, n)| n).sum::<u32>();
        println!("  pixels with bit 0..27 set: {:?}", (0..28).map(any).collect::<Vec<_>>());
    }
    // A run that compared nothing is no pass: the translation must have written pixels.
    if scenes > 0 && !hist {
        assert!(pixels_compared > 0, "the translation wrote no pixel in {scenes} scenes: nothing was compared");
        println!("{pixels_compared} pixels of {scenes} scenes compared in both targets");
    }
    if control {
        assert!(scenes > 0, "LARP_REPL_CONTROL needs scenes");
        assert!(bad_scenes > 0, "the control: the replacement ran with another ambient lift and no scene of {scenes} differs");
        println!("the control: {bad_scenes} of {scenes} scenes differ with the lift changed, as they must");
        return;
    }
    assert_eq!(bad_scenes, 0, "{bad_scenes} of {scenes} scenes differ");

    // LARP_REPL_TIME=<tiles a side>: the card's time of both programs on one scene of that many
    // tiles (120 x 120 tiles has the pixels of 2560 x 1440), after a warm-up.
    if let Some(tiles) = std::env::var("LARP_REPL_TIME").ok().and_then(|s| s.parse::<u32>().ok()) {
        assert!((1..=255).contains(&tiles), "LARP_REPL_TIME: 1..=255 tiles a side");
        let scene = tiled_cascades_scene(&mut Rng(first), tiles);
        let placed = place(&mut gpu, &scene);
        reset_outputs(&mut gpu, &scene, &placed);
        let _ = time(&mut gpu, &t, &root, &translated, &scene, &placed, 4, 2);
        let _ = time(&mut gpu, &t, &root, &ours, &scene, &placed, 4, 2);
        // Nine lists of each in turn (the samples kept for the checker).
        let (mut sa, mut sb) = (Vec::new(), Vec::new());
        for _ in 0..9 {
            sa.extend(time_samples(&mut gpu, &t, &root, &translated, &scene, &placed, 20, 1));
            sb.extend(time_samples(&mut gpu, &t, &root, &ours, &scene, &placed, 20, 1));
        }
        let (sa, sb) = (ncheck::spread(&mut sa), ncheck::spread(&mut sb));
        let (a, b) = (sa[0], sb[0]);
        ncheck::timed(&hash, "compute", "replacement", &format!("{tiles}x{tiles} tiles"), u64::from(scene.groups), sb, sa, "test");
        println!("{tiles} x {tiles} tiles: translation {a:.4} ms, replacement {b:.4} ms a dispatch");
    }
}
