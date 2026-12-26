//! The screen-space hair shadow, `CS_GenerateShadowMasksHairOnly_SampleHairScreenSpace`
//! (888af37a584acf98; a group of 8 x 8 pixels = one console wave of 64), in its two
//! translations, on the card, on TILES THAT HOLD HAIR:
//!
//! - A, "exchange": the translation as the card gets it today. A console wave is two host
//!   waves of 32 that exchange wave-wide values through group memory (145 group barriers).
//! - B, "lane pairs": the translation with `Rule::LanePairs` (`LARP_LANE_PAIRS_MORE`,
//!   `by_hash.rs`): one host wave of 32 threads holds the 64 lanes, no barrier. The switch is
//!   read once a process, so B comes from a file, `LARP_HAIR_PAIRS_DXIL`, and is bound with A's
//!   interface (the same console program: the test checks that both containers bind the same
//!   registers, and that B has half of A's threads).
//!
//! WHAT IT PROVES, when it passes: on made-up screens whose tiles are flagged as hair, B leaves
//! what A leaves in all five outputs, compared as the program's meaning allows (below), and
//! with `LARP_HAIR_TIME=1` what each form costs on such screens. Captured frames could not
//! show either: in all three the pass had no hair tile.
//!
//! WHAT IT DOES NOT PROVE:
//! - Nothing against the console or the game: A is the reference, and the scenes are made up
//!   (floats in tame ranges, not a real frame). A fault both translations share passes.
//! - Only the light paths that need no shadow map are taken: a light without a shadow record
//!   flag (0x1950 clear: no shadow term), and the two screen-space marches (0x2b30 and 0x42a8,
//!   six samples a pixel each, of the two depth views the pass constants name). The shadow-map
//!   paths (0x1cf8-0x2b04, 0x3090-0x4288, 0x5150-0x7258: views picked from the whole heap by a
//!   number in a shadow record) are NOT run: a record with a wrong view number hangs the
//!   device, and their layout was not read. So the time is the screen-space pass's, not a sun
//!   or lamp shadow's.
//! - The time is the rig's: two dispatches a list after the counters are reset, textures of
//!   32-bit formats where the game has 8-bit ones.
//!
//! THE SCENES (seeded; sizes from 17 x 9 to 256 x 144 pixels, ragged ones too), four kinds:
//! every 16-pixel tile flagged hair (bit 6 of the flag word); a checkerboard of hair tiles; a
//! few hair tiles with ONE hair pixel each; no hair. A group works when its tile is flagged,
//! its word in slice 0 of the light masks is not -1 and names a range of mask words; some
//! groups get -1 or an empty range. Lights (1 to 33, so one or two mask words) are of all four
//! kinds, with 0 to 3 planes, with and without the screen-space march, some with no place in
//! the tile map (skipped). Groups are flat (one value in all 64 pixels: the tile keeps its
//! mean) or noisy (the tile reserves a block). Some seeds plant zeros, -0, denormals,
//! infinities and NaN in the float textures and constants; some begin with counters that are
//! not 0; some pack two pixels a byte; some have too few blocks (the overflow).
//!
//! HOW EACH OUTPUT IS COMPARED (the listing around 0x4c98-0x5134; only lane 0 of a group
//! reserves, one atomic add a group and light, so WHICH block a group gets is open on the
//! console too, and nothing else is):
//! - the counters (table 1 + 0xe0, 13 words): word for word. Word 0 (blocks reserved) and word
//!   4 (records) are sums, word 1 (the highest block) is the sum less one; no order changes
//!   them. In an overflow scene word 4 is left out (which groups still fit is open).
//! - the records (table 1 + 0x100, 12 bytes each): those between the counter's start and its
//!   end AS A MULTISET (a record holds the tile's place and the group, not the block), every
//!   word outside them word for word.
//! - the tile map (table 1 + 0x1c0): a texel below 0x100 (a mean, or untouched) word for word;
//!   a texel of 0x100 + block must be one in both, each block inside the reserved range and
//!   named once in each form: the blocks of A and B are a permutation of each other.
//! - the two atlases (table 1 + 0x180 and + 0x1a0): for each such texel, block A's 8 rows
//!   against block B's, word for word; and no texel written outside the blocks the map names.
//! In an overflow scene only the counters (less word 4), the map's untouched texels and the
//! number of blocks named are compared.
//!
//! The test asserts that words were compared, that in every all-hair scene most groups wrote
//! their tile (and prints, per scene, the groups at work, texels, blocks, means, records and
//! atlas pixels), that blocks, means, records and atlas pixels all occurred, and ends with a
//! control that must fail: B on the scene with ONE hair flag cleared against A on the scene.
//!
//! MAKING B. Either the test writes it (the translation of a process that has the switch):
//!
//! ```text
//! set DXC=<dxc.exe>
//! set LARP_DXIL=<dxil.dll>
//! set LARP_ROOT_CONSTANTS=0
//! set LARP_REPL_CORPUS=<folder with <hash>.compute.cdxil>
//! set LARP_LANE_PAIRS_MORE=888af37a584acf98
//! set LARP_HAIR_WRITE=<pairs.dxil>
//! cargo test --release -p larp-gpu --test hair_masks_lane_pairs -- --ignored --nocapture is_written
//! ```
//!
//! or an offline translation with `LARP_LANE_PAIRS_MORE=888af37a584acf98` and the same
//! `LARP_ROOT_CONSTANTS=0` is named (the test refuses it if its registers are not A's).
//!
//! RUNNING (the rig makes no root constant buffers, hence `LARP_ROOT_CONSTANTS=0`; the
//! comparison must NOT have `LARP_LANE_PAIRS_MORE` set, or A would be B):
//!
//! ```text
//! set LARP_HAIR_PAIRS_DXIL=<pairs.dxil>
//! cargo test --release -p larp-gpu --test hair_masks_lane_pairs -- --ignored --nocapture writes_what
//! set LARP_HAIR_TIME=1
//! cargo test --release -p larp-gpu --test hair_masks_lane_pairs -- --ignored --nocapture timed
//! ```
//!
//! Optional: `LARP_HAIR_SCENES` (24 seeds), `LARP_HAIR_FIRST` (1); for the times
//! `LARP_HAIR_SIZE` (1712x960: 25,680 groups), `LARP_HAIR_LIGHTS` (4 lights a tile, at most
//! 16), `LARP_HAIR_ROUNDS` (15), `LARP_HAIR_KINDS` (full,checker,sparse,none);
//! `LARP_HAIR_COUNTER` = uint (default: the counters' view as the game's, typed R32_UINT, though
//! the translation adds through a raw handle), raw or float.
//!
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss, clippy::too_many_arguments, dead_code)]

mod native_harness;
use std::collections::HashSet;

use native_harness::volumes::RawTex;
use native_harness::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT};

const HASH: &str = "888af37a584acf98";
/// What a texel or record no form wrote holds (no mean and no block reaches it).
const UNTOUCHED: u32 = 0xdead_beef;
/// What a counter word no form should touch holds.
const SPARE: u32 = 0x5a5a_0000;
/// The outputs, in the scene's order.
const COUNTER: usize = 0;
const RECORDS: usize = 1;
const ATLAS_0: usize = 2;
const ATLAS_1: usize = 3;
const TILES: usize = 4;
/// The counters' words (the game's view: 52 bytes).
const COUNTER_WORDS: usize = 13;
/// A light's record: 512 bytes; the masks can name 12 words of 32.
const LIGHT_WORDS: usize = 128;
const LIGHTS: usize = 384;
/// A shadow record: 136 bytes; a light names one of 512.
const SHADOW_WORDS: usize = 34;
/// The heap slots `place` gives the scene's first two entries: the two depth views the
/// screen-space march picks from the whole heap (pass constants + 0x218 and + 0x21c).
const SLOT_DEPTH_A: u32 = 16;
const SLOT_DEPTH_B: u32 = 17;

/// One test at a time on the card, whatever the test threads.
static CARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Every tile flagged hair.
    Full,
    /// Every other tile.
    Checker,
    /// A few tiles, each with one hair pixel.
    Sparse,
    /// No tile.
    None,
}

#[derive(Clone, Copy, Debug)]
struct Opts {
    seed: u64,
    kind: Kind,
    /// The screen, in pixels.
    w: u32,
    h: u32,
    /// Lights a tile can name (1..=64).
    lights: u32,
    /// Planted zeros, -0, denormals, infinities and NaN.
    edge: bool,
    /// Fewer blocks than the scene reserves.
    overflow: bool,
    /// Two pixels a byte (pass constants + 0x88 bit 0).
    packed: bool,
    /// The blocks reserved before the pass.
    start: u32,
    /// The dispatches the blocks and records must hold without a reset.
    dispatches: u32,
    /// The scene for the times: every group names every light, all lights march.
    timing: bool,
    /// The hair tile whose flag is cleared (the control).
    clear: Option<(u32, u32)>,
}

struct Made {
    scene: Scene,
    what: String,
    /// The entries of the counters and the records in `scene.entries`.
    counter: usize,
    records: usize,
    /// Groups across and down.
    gxn: u32,
    gyn: u32,
    /// The groups that pass the three early-outs, as the scene was made.
    working: u32,
    /// The tile map's texels the scene should write (index into the map), as the scene was made.
    expected: HashSet<usize>,
    /// Blocks a row of the atlas, a block's width in texels (8, or 4 packed), the atlas's size.
    per_row: u32,
    cell: u32,
    atlas: (u32, u32),
    /// The tile map's size: a plane of the groups for each light.
    tiles: (u32, u32),
    start: u32,
    rec_start: u32,
    overflow: bool,
    all_hair: bool,
}

fn byte(k: u32) -> u32 {
    (k as f32 / 255.0).to_bits()
}

/// A float no arithmetic likes.
fn edge(r: &mut Rng) -> u32 {
    const KINDS: [u32; 10] =
        [0, 0x8000_0000, 1, 0x807f_ffff, 0x7f80_0000, 0xff80_0000, 0x7fc0_0000, 0xffc0_1234, 0x7f7f_ffff, 0x0080_0000];
    KINDS[r.u(KINDS.len() as u32) as usize]
}

/// A screen texture of whole groups: `f` a pixel, or once a group where the group is flat; with
/// a share `edges` of the texels given a planted float in one channel.
fn pixels(fmt: Fmt, tw: u32, th: u32, gxn: u32, flat: &[bool], edges: f32, r: &mut Rng, mut f: impl FnMut(&mut Rng) -> [u32; 4]) -> Tex {
    let n = fmt.channels();
    let mut cache: Vec<Option<[u32; 4]>> = vec![None; flat.len()];
    let mut words = Vec::with_capacity((tw * th) as usize * n);
    for y in 0..th {
        for x in 0..tw {
            let g = ((y / 8) * gxn + x / 8) as usize;
            let mut t = if flat[g] {
                match cache[g] {
                    Some(t) => t,
                    None => {
                        let t = f(&mut *r);
                        cache[g] = Some(t);
                        t
                    }
                }
            } else {
                f(&mut *r)
            };
            if edges > 0.0 && r.chance(edges) {
                let c = r.u(n as u32) as usize;
                t[c] = edge(r);
            }
            words.extend_from_slice(&t[..n]);
        }
    }
    Tex { fmt, w: tw, h: th, layers: 1, array: false, mips: 1, words: vec![words] }
}

/// Constants of `bytes` bytes: floats between `lo` and `hi`, a share `edges` of them planted.
fn floats(r: &mut Rng, bytes: u32, lo: f32, hi: f32, edges: f32) -> Words {
    let mut w = Words::random(r, bytes, lo, hi);
    if edges > 0.0 {
        for word in &mut w.0 {
            if r.chance(edges) {
                *word = edge(r);
            }
        }
    }
    w
}

/// The scene: every view the program can reach, each big enough for every index the scene's
/// numbers can make (the notes have the interface and the reasons for each size).
fn make(o: Opts) -> Made {
    assert!((1..=64).contains(&o.lights), "1 to 64 lights");
    assert!(o.w >= 1 && o.h >= 1 && o.dispatches >= 1);
    let mut r = Rng(o.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x888a_f37a_584a_cf98);
    let r = &mut r;
    let (gxn, gyn) = (o.w.div_ceil(8), o.h.div_ceil(8));
    let groups = (gxn * gyn) as usize;
    // Textures cover whole groups; the flags a tile of 16 pixels.
    let (tw, th) = (gxn * 8, gyn * 8);
    let (fw, fh) = (gxn.div_ceil(2), gyn.div_ceil(2));
    let edges = if o.edge { 0.01 } else { 0.0 };

    // The tile flags (table 1 + 0xa0, R32_UINT): bit 6 = hair, the other bits anything.
    let mut flags = vec![0u32; (fw * fh) as usize];
    let lucky = r.u(fw * fh) as usize;
    for (i, f) in flags.iter_mut().enumerate() {
        let (tx, ty) = (i as u32 % fw, i as u32 / fw);
        let other = r.next() as u32 & !0x40;
        let sparse = r.chance(0.06);
        let hair = match o.kind {
            Kind::Full => true,
            Kind::Checker => (tx + ty) % 2 == 0,
            Kind::Sparse => sparse || i == lucky,
            Kind::None => false,
        };
        *f = other | u32::from(hair) << 6;
    }
    let uncleared = flags.clone();
    if let Some((tx, ty)) = o.clear {
        assert_eq!(flags[(ty * fw + tx) as usize] >> 6 & 1, 1, "the control clears a hair tile");
        flags[(ty * fw + tx) as usize] &= !0x40;
    }
    let hair_of_group = |gx: u32, gy: u32| flags[((gy / 2) * fw + gx / 2) as usize] >> 6 & 1 == 1;
    let hair_as_made = |gx: u32, gy: u32| uncleared[((gy / 2) * fw + gx / 2) as usize] >> 6 & 1 == 1;

    // The lights (table 0 + 0x360, 512 bytes each; the mask bit is the record's number).
    // Read from the listing: +0 a place; +16 bits 9..17 the shadow record (0x1ff none);
    // +20 two halves; +24 a half, bit 16 the screen-space march, bit 27, bits 30..31 the kind;
    // +44 two halves; +60 a half and, in the top byte, the planes at +0x90 (32 bytes each);
    // +84 bits 0..8 the light's place in the tile map (0x1ff: skipped); +0x8c bit 2.
    let rec511 = !o.timing && r.chance(0.5);
    let mut lights = vec![0u32; LIGHTS * LIGHT_WORDS];
    let mut place_of = vec![0x1ffu32; LIGHTS];
    for i in 0..LIGHTS {
        let l = &mut lights[i * LIGHT_WORDS..(i + 1) * LIGHT_WORDS];
        if i as u32 >= o.lights {
            // No tile names it; were a stale mask to, it is skipped at 0x1264.
            l[21] = 0x1ff;
            continue;
        }
        for w in l.iter_mut() {
            *w = r.f(-2.0, 2.0).to_bits();
        }
        let skipped = !o.timing && o.lights > 1 && r.chance(0.1);
        place_of[i] = if skipped { 0x1ff } else { i as u32 };
        let shadow = if !o.timing && r.chance(0.3) { 0x1ff } else { r.u(511) };
        let march = o.timing || r.chance(0.6);
        let planes = r.u(4);
        l[0] = r.f(-2.0, 2.0).to_bits();
        l[1] = r.f(-2.0, 2.0).to_bits();
        l[2] = r.f(0.5, 6.0).to_bits();
        l[4] = r.u(512) | shadow << 9;
        l[5] = half(r.f(-1.0, 1.0)) | half(r.f(-1.0, 1.0)) << 16;
        l[6] = half(r.f(-1.0, 1.0)) | u32::from(march) << 16 | r.u(2) << 27 | r.u(4) << 30;
        l[11] = half(r.f(0.5, 8.0)) | half(r.f(0.0, 1.0)) << 16;
        l[15] = half(r.f(0.1, 4.0)) | planes << 24;
        l[21] = place_of[i] | r.u(1 << 15) << 17;
        l[24] = r.next() as u32;
        l[35] = r.u(2) << 2;
    }
    // The shadow records (table 0 + 0, 136 bytes each, 512 so that every 9-bit number is one):
    // zeros. Bit 3 of a record's first word sends a light to the shadow-map paths, which this
    // rig does not feed; only record 0x1ff may have it (then "no record" lights take the
    // second screen-space march at 0x42a8, else the first at 0x2b30).
    let mut shadows = vec![0u32; 512 * SHADOW_WORDS];
    if rec511 {
        shadows[511 * SHADOW_WORDS] = 8;
    }
    // A light's place in the tile map (table 1 + 0x60, two dwords a place: x and y in pixels,
    // divided by 8 toward zero): light i's plane of the map, with a remainder that must drop.
    let mut places = vec![0u32; 512 * 2];
    for p in 0..512u32 {
        places[2 * p as usize] = (p % o.lights) * gxn * 8 + r.u(8);
        places[2 * p as usize + 1] = r.u(8);
    }

    // The light masks (table 1 + 0xc0, R32_UINT volume of groups x 13): slice 0 = last word
    // << 16 | first word, or -1; slice w + 1 = mask word w.
    let words_used = o.lights.div_ceil(32);
    let mut masks = vec![0u32; groups * 13];
    let mut flat = vec![false; groups];
    let mut expected = HashSet::new();
    let mut working = 0u32;
    // The (group, light) pairs that write a tile texel, without the control's cleared flag.
    let mut reserving = 0u32;
    let tiles = (o.lights * gxn, gyn);
    for gy in 0..gyn {
        for gx in 0..gxn {
            let g = (gy * gxn + gx) as usize;
            flat[g] = r.chance(0.3);
            let nothing = !o.timing && r.chance(0.08);
            let empty_range = !o.timing && r.chance(0.05);
            let first = if words_used == 2 && r.chance(0.2) { 1 } else { 0 };
            let last = if r.chance(0.2) { first } else { words_used - 1 };
            let range = if nothing {
                u32::MAX
            } else if empty_range {
                1
            } else {
                last << 16 | first
            };
            masks[g] = range;
            for w in 0..words_used {
                let in_word = (o.lights - w * 32).min(32);
                let mut bits = 0u32;
                for b in 0..in_word {
                    if o.timing || r.chance(0.6) {
                        bits |= 1 << b;
                    }
                }
                // An all-hair scene's groups all have a light to work on.
                if o.kind == Kind::Full && bits == 0 {
                    bits = 1 << r.u(in_word);
                }
                masks[((w + 1) as usize * gyn as usize + gy as usize) * gxn as usize + gx as usize] = bits;
            }
            if hair_as_made(gx, gy) && !nothing && !empty_range {
                let works = hair_of_group(gx, gy);
                working += u32::from(works);
                for w in first..=last {
                    let bits = masks[((w + 1) as usize * gyn as usize + gy as usize) * gxn as usize + gx as usize];
                    for b in 0..32 {
                        let light = (w * 32 + b) as usize;
                        if bits >> b & 1 == 1 && place_of[light] != 0x1ff {
                            reserving += 1;
                            let p = place_of[light] as usize;
                            let (x, y) = (places[2 * p] / 8 + gx, places[2 * p + 1] / 8 + gy);
                            if works {
                                expected.insert((y * tiles.0 + x) as usize);
                            }
                        }
                    }
                }
            }
        }
    }
    let mask_volume = RawTex::volume(42, 4, gxn, gyn, 13, 1, |_, x, y, z, texel| {
        texel.copy_from_slice(&masks[((z * gyn + y) * gxn + x) as usize].to_le_bytes());
    });

    // The screen's textures. The game's are 8-bit (and a depth and a stencil plane); here
    // 32-bit floats holding n/255, which load as the same floats and can hold planted values.
    let depth_a = pixels(Fmt::R32F, tw, th, gxn, &flat, edges, r, |r| [r.f(0.0, 1.0).to_bits(); 4]);
    let depth_b = pixels(Fmt::R32F, tw, th, gxn, &flat, edges, r, |r| [r.f(0.0, 1.0).to_bits(); 4]);
    let depth = pixels(Fmt::R32F, tw, th, gxn, &flat, edges, r, |r| {
        let d = r.f(0.05, 0.95);
        let d = if r.chance(0.1) { -d } else { d };
        [d.to_bits(); 4]
    });
    let stencil = pixels(Fmt::Rgba32U, tw, th, gxn, &flat, 0.0, r, |r| [r.u(256); 4]);
    let sparse = o.kind == Kind::Sparse;
    // Alpha: the shading model in bits 0..4 (6 gives the flag 0x80 the pass treats as hair at
    // 0x7e8), bit 7 another flag.
    let mut model = pixels(Fmt::Rgba32F, tw, th, gxn, &flat, 0.0, r, |r| {
        let id = if sparse {
            [0, 1, 2, 3, 4, 5, 7, 9, 13, 20, 24, 27, 31][r.u(13) as usize]
        } else if r.chance(0.6) {
            6
        } else {
            r.u(32)
        };
        [byte(r.u(256)), byte(r.u(256)), byte(r.u(256)), byte(id | r.u(2) << 7)]
    });
    if sparse {
        // One hair pixel in each hair tile.
        for ty in 0..fh {
            for tx in 0..fw {
                if flags[(ty * fw + tx) as usize] >> 6 & 1 == 1 {
                    let (x, y) = ((tx * 16 + r.u(16)).min(tw - 1), (ty * 16 + r.u(16)).min(th - 1));
                    model.words[0][(y * tw + x) as usize * 4 + 3] = byte(6);
                }
            }
        }
    }
    let gbuffer = |r: &mut Rng| pixels(Fmt::Rgba32F, tw, th, gxn, &flat, edges, r, |r| [byte(r.u(256)), byte(r.u(256)), byte(r.u(256)), byte(r.u(256))]);
    let (g_bc0, g_da0, g_fa0, g_1240, g_13c0) = (gbuffer(&mut *r), gbuffer(&mut *r), gbuffer(&mut *r), gbuffer(&mut *r), gbuffer(&mut *r));
    // A two-channel table the material code samples (the game's is 1024 x 1024 BC5 with 9 levels;
    // level 0 alone is sampled).
    let table = Tex::make(Fmt::Rg32F, 64, 64, 1, |_, _, _, _| r.f(0.0, 1.0).to_bits());
    // The noise the march takes its start from (64 x 64 x 32 layers, R16_UNORM, as the game's).
    let noise = RawTex::array(56, 2, 64, 64, 32, |_, _, _, texel| {
        texel.copy_from_slice(&(r.u(65536) as u16).to_le_bytes());
    });

    // The buffers the pixels index (every index the code can make lies inside):
    // table 0 + 0x540, 48 bytes a record, a 16-bit number from the G-buffer; its dword 3's top
    // half indexes table 0 + 0xe0, 32 bytes a record; table 0 + 0x3e0, 32 bytes, 11 bits;
    // table 0 + 0x1a0, a typed buffer (the game's: 51,360 elements).
    let mut materials: Vec<u32> = (0..65536 * 12).map(|_| r.f(0.0, 1.0).to_bits()).collect();
    for record in materials.chunks_mut(12) {
        record[3] = r.next() as u32;
    }
    let mut surfaces: Vec<u32> = (0..65536 * 8).map(|_| r.f(0.0, 1.0).to_bits()).collect();
    for record in surfaces.chunks_mut(8) {
        record[6] = r.next() as u32;
    }
    let decals: Vec<u32> = (0..2048 * 8).map(|_| r.f(-1.0, 1.0).to_bits()).collect();
    let per_group: Vec<u32> = (0..51_360).map(|_| r.f(0.0, 1.0).to_bits()).collect();

    // The blocks: each working group and light can reserve one a dispatch.
    // (sized by the scene without the control's cleared flag, so that both have the same views)
    let needed = o.start + reserving * o.dispatches;
    let drawn: u32 = if o.timing { 512 } else { [1, 3, 7, 16][r.u(4) as usize] };
    let per_row = drawn.max(needed.div_ceil(2000));
    assert!(per_row <= 2048, "{needed} blocks: an atlas of more than 16,384 texels across");
    let rows = (needed + 1).div_ceil(per_row);
    let atlas = (per_row * 8, rows * 8);
    let overflow = o.overflow && reserving >= 2;
    let capacity = if overflow { o.start + reserving / 2 } else { per_row * rows };
    let rec_start = if o.start > 0 { r.u(5) } else { 0 };

    // The constants. View constants (table 1 + 0x80, 288 bytes, a raw view): + 0x08 and + 0x0c
    // make the distance from the depth, + 0x10..0x34 three rows that make the place from the
    // pixel, + 0x44 the screen's size (the third early-out), + 0x4c its inverse.
    let mut view = floats(r, 288, 0.05, 1.5, edges);
    for (at, v) in [(0x10, 1.0), (0x14, 0.0), (0x18, 0.0), (0x1c, 0.0), (0x20, 1.0), (0x24, 0.0), (0x28, 0.0), (0x2c, 0.0), (0x30, 1.0)] {
        let jitter = r.f(-0.2, 0.2);
        view.f(at, v + jitter);
    }
    let (near, far) = (r.f(0.5, 2.0), r.f(0.01, 0.2));
    view.f(0x08, near).f(0x0c, far);
    view.f(0x44, o.w as f32).f(0x48, o.h as f32).f(0x4c, 1.0 / o.w as f32).f(0x50, 1.0 / o.h as f32);
    // Pass constants (table 0 + 0x1640): + 0x50 blocks a row of the atlas, + 0x54 the blocks
    // there are, + 0x58 the lanes that make a record, + 0x88 flags (bit 0: two pixels a byte),
    // + 0x90.. the sun's shadow record (none here), + 0x218 and + 0x21c the two depth views.
    let mut pass = floats(r, 1024, -1.0, 1.0, edges);
    // (On the paths this rig takes no lane counts toward a record, v44 stays 0: a record is
    // stored only where this constant is 0.)
    let record_lanes: u32 = if o.timing { 0 } else { [0, 0, 1, 65][r.u(4) as usize] };
    pass.u(0x50, per_row).u(0x54, capacity).u(0x58, record_lanes).u(0x88, u32::from(o.packed) | r.u(2) << 3);
    for at in (0x90..0xb0).step_by(4) {
        pass.u(at, 0x3ff);
    }
    pass.u(0x218, SLOT_DEPTH_A).u(0x21c, SLOT_DEPTH_B);
    let material_constants = floats(r, 1024, -1.0, 1.0, edges);
    let sun_constants = floats(r, 1024, -1.0, 1.0, edges);
    let march_constants = floats(r, 1024, -1.0, 1.0, edges);
    let mut frame = floats(r, 2048, 0.0, 1.0, edges);
    frame.u(0x5f0, r.next() as u32);
    let more = floats(r, 2048, -1.0, 1.0, edges);

    // The outputs before the pass. The counters: blocks reserved, the highest block, a spare,
    // the variance below which a tile keeps its mean (read as a float), records, spares.
    let threshold = if o.timing { 0.001 } else { [0.0, 0.001, 0.02, -1.0, 1.0e9][r.u(5) as usize] };
    let mut counter = vec![SPARE; COUNTER_WORDS];
    counter[0] = o.start;
    counter[1] = o.start.saturating_sub(1);
    counter[3] = f32::to_bits(threshold);
    counter[4] = rec_start;
    let records = vec![UNTOUCHED; (rec_start + reserving * o.dispatches + 8) as usize * 3];
    let shift = if !o.timing && r.chance(0.3) { 4 * (1 + r.u(3)) } else { 0 };

    let entries = vec![
        // (no table entry of the program's: views the march picks by heap slot, 16 and 17)
        ((1, 0x300), View::Tex(depth_a)),
        ((1, 0x320), View::Tex(depth_b)),
        ((0, 0x000), View::Raw(shadows)),
        ((0, 0x0e0), View::Raw(surfaces)),
        ((0, 0x1a0), View::Typed(per_group)),
        ((0, 0x2c0), View::Raw(more.0)),
        ((0, 0x300), View::Raw(frame.0)),
        ((0, 0x360), View::Raw(lights)),
        ((0, 0x3e0), View::Raw(decals)),
        ((0, 0x540), View::Raw(materials)),
        ((0, 0x5c0), View::Tex(table)),
        ((0, 0x6c0), View::Tex(stencil)),
        ((0, 0x920), View::Tex(model)),
        ((0, 0xbc0), View::Tex(g_bc0)),
        ((0, 0xda0), View::Tex(g_da0)),
        ((0, 0xf80), View::Tex(depth)),
        ((0, 0xfa0), View::Tex(g_fa0)),
        ((0, 0x1120), View::Volume(noise)),
        ((0, 0x1240), View::Tex(g_1240)),
        ((0, 0x13c0), View::Tex(g_13c0)),
        ((0, 0x15c0), View::Raw(material_constants.0)),
        ((0, 0x1640), View::Raw(pass.0)),
        ((1, 0x060), View::Raw(places)),
        ((1, 0x080), if shift > 0 { View::Shifted(view.0, shift) } else { View::Raw(view.0) }),
        ((1, 0x0a0), View::Tex(Tex { fmt: Fmt::R32U, w: fw, h: fh, layers: 1, array: false, mips: 1, words: vec![flags.clone()] })),
        ((1, 0x0c0), View::Volume(mask_volume)),
        // The five outputs, in the order of COUNTER..TILES.
        ((1, 0x0e0), View::RwTyped(counter)),
        ((1, 0x100), View::RwTyped(records)),
        ((1, 0x180), View::RwTex(Tex::filled(Fmt::R32U, atlas.0, atlas.1, UNTOUCHED))),
        ((1, 0x1a0), View::RwTex(Tex::filled(Fmt::R32U, atlas.0, atlas.1, UNTOUCHED))),
        ((1, 0x1c0), View::RwTex(Tex::filled(Fmt::R32U, tiles.0, tiles.1, UNTOUCHED))),
        ((1, 0x200), View::Raw(sun_constants.0)),
        ((1, 0x220), View::Raw(march_constants.0)),
    ];
    let find = |key: (u8, u32)| entries.iter().position(|(k, _)| *k == key).expect("the entry");
    let (counter, records) = (find((1, 0x0e0)), find((1, 0x100)));
    assert_eq!(entries[0].0, (1, 0x300));
    let what = format!(
        "{:?} {}x{} ({}x{} groups), {} lights{}{}{}{}, {} blocks a row of {}, starts {} / {}, variance {threshold:e}, record at {record_lanes} lanes",
        o.kind,
        o.w,
        o.h,
        gxn,
        gyn,
        o.lights,
        if o.edge { ", planted" } else { "" },
        if overflow { ", OVERFLOW" } else { "" },
        if o.packed { ", packed" } else { "" },
        if rec511 { ", record 0x1ff flagged" } else { "" },
        per_row,
        capacity,
        o.start,
        rec_start,
    );
    Made {
        scene: Scene { entries, groups: [gxn, gyn, 1], root_constants: Vec::new() },
        what,
        counter,
        records,
        gxn,
        gyn,
        working,
        expected,
        per_row,
        cell: if o.packed { 4 } else { 8 },
        atlas,
        tiles,
        start: o.start,
        rec_start,
        overflow,
        all_hair: o.kind == Kind::Full && o.clear.is_none(),
    }
}

/// The scene on the card. The harness makes every buffer the program writes a typed float view.
/// The records are stored through a raw one (the game's view is raw). The counters are loaded
/// through a typed handle (element 3, a float) AND added to through a raw one; the game's view
/// of them is typed R32_UINT, so that is the default here (`LARP_HAIR_COUNTER`).
fn place_made(gpu: &mut Gpu, made: &Made) -> Placed {
    let placed = place(gpu, &made.scene);
    assert_eq!(placed.outputs.len(), 5, "five outputs");
    assert_eq!(placed.outputs[COUNTER].0, (1, 0x0e0));
    assert_eq!(placed.outputs[RECORDS].0, (1, 0x100));
    assert_eq!(placed.outputs[TILES].0, (1, 0x1c0));
    let buffer_view = |format: DXGI_FORMAT, elements: u32, flags: D3D12_BUFFER_UAV_FLAGS| D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: elements, Flags: flags, ..Default::default() } },
    };
    let View::RwTyped(record_words) = &made.scene.entries[made.records].1 else { panic!("the records' entry") };
    let records = buffer_view(DXGI_FORMAT_R32_TYPELESS, record_words.len() as u32, D3D12_BUFFER_UAV_FLAG_RAW);
    let counter = match std::env::var("LARP_HAIR_COUNTER").unwrap_or_else(|_| "uint".to_owned()).as_str() {
        "uint" => Some(buffer_view(DXGI_FORMAT_R32_UINT, COUNTER_WORDS as u32, D3D12_BUFFER_UAV_FLAG_NONE)),
        // (the harness's buffers are at least 256 bytes)
        "raw" => Some(buffer_view(DXGI_FORMAT_R32_TYPELESS, 64, D3D12_BUFFER_UAV_FLAG_RAW)),
        "float" => None,
        other => panic!("LARP_HAIR_COUNTER={other}: uint, raw or float"),
    };
    // SAFETY: live buffers made for unordered access, and their own slots of the heap (`place`
    // gives entry i slot 16 + i).
    unsafe {
        gpu.device.CreateUnorderedAccessView(&placed.outputs[RECORDS].1, None, Some(&records), gpu.slot(16 + made.records as u32));
        if let Some(d) = counter {
            gpu.device.CreateUnorderedAccessView(&placed.outputs[COUNTER].1, None, Some(&d), gpu.slot(16 + made.counter as u32));
        }
    }
    placed
}

/// The counters as they are before the pass, for the next list (the textures need no reset for a
/// time: every dispatch writes the same texels).
fn reset_counter(gpu: &mut Gpu, made: &Made, p: &Placed) {
    let View::RwTyped(words) = &made.scene.entries[made.counter].1 else { panic!("the counters' entry") };
    let mut keep = Vec::new();
    gpu.begin();
    gpu.fill(&p.outputs[COUNTER].1, words, &mut keep);
    gpu.submit();
    drop(keep);
}

/// What a form's outputs show the scene reached.
#[derive(Default, Clone, Copy, Debug)]
struct Reached {
    /// Tile map texels written, and of them: blocks named, means kept.
    texels: usize,
    blocks: usize,
    means: usize,
    /// Groups with a texel written in some light's plane.
    groups: usize,
    /// Records the counter says were stored.
    records: u32,
    /// Atlas texels written (both atlases).
    pixels: usize,
    /// Texels the scene expected and the form left, and texels it wrote unexpected.
    missing: usize,
    surprising: usize,
}

fn reached(m: &Made, out: &[Vec<u32>]) -> Reached {
    let mut s = Reached::default();
    let mut groups = HashSet::new();
    for (i, &t) in out[TILES].iter().enumerate() {
        if t == UNTOUCHED {
            s.missing += usize::from(m.expected.contains(&i));
            continue;
        }
        s.texels += 1;
        if t >= 0x100 {
            s.blocks += 1;
        } else {
            s.means += 1;
        }
        s.surprising += usize::from(!m.expected.contains(&i));
        let (x, y) = (i as u32 % m.tiles.0, i as u32 / m.tiles.0);
        groups.insert((x % m.gxn, y));
    }
    s.groups = groups.len();
    s.records = out[COUNTER][4].wrapping_sub(m.rec_start);
    s.pixels = out[ATLAS_0].iter().chain(&out[ATLAS_1]).filter(|&&t| t != UNTOUCHED).count();
    s
}

/// A difference, the first few of a comparison printed.
fn differs(bad: &mut usize, what: &str, text: impl FnOnce() -> String) {
    if *bad < 12 {
        println!("  {what}: {}", text());
    }
    *bad += 1;
}

/// How many things differ between A's outputs and B's, compared as the head comment says; adds
/// the words compared to `compared`.
fn compare(what: &str, m: &Made, a: &[Vec<u32>], b: &[Vec<u32>], compared: &mut u64) -> usize {
    assert_eq!(a.len(), 5, "{what}: five outputs");
    assert_eq!(b.len(), 5, "{what}: five outputs");
    let mut bad = 0;

    // The counters.
    for i in 0..COUNTER_WORDS {
        if m.overflow && i == 4 {
            continue;
        }
        if a[COUNTER][i] != b[COUNTER][i] {
            differs(&mut bad, what, || format!("counter word {i}: exchange {:#x}, lane pairs {:#x}", a[COUNTER][i], b[COUNTER][i]));
        }
        *compared += 1;
    }

    // The tile map.
    let (ta, tb) = (&a[TILES], &b[TILES]);
    assert_eq!(ta.len(), tb.len(), "{what}: the tile map's size");
    let reserved = m.start..a[COUNTER][0];
    let named = |t: u32| t >= 0x100 && t != UNTOUCHED;
    if m.overflow {
        // Which groups still got a block is open: the untouched texels and the blocks named.
        for (i, (&x, &y)) in ta.iter().zip(tb).enumerate() {
            if (x == UNTOUCHED) != (y == UNTOUCHED) {
                differs(&mut bad, what, || format!("tile texel {i}: exchange {x:#x}, lane pairs {y:#x}"));
            }
        }
        let (na, nb) = (ta.iter().filter(|&&t| named(t)).count(), tb.iter().filter(|&&t| named(t)).count());
        if na != nb {
            differs(&mut bad, what, || format!("blocks named in the tile map: exchange {na}, lane pairs {nb}"));
        }
        *compared += ta.len() as u64;
        return bad;
    }
    let mut pairs = Vec::new();
    let (mut seen_a, mut seen_b) = (HashSet::new(), HashSet::new());
    for (i, (&x, &y)) in ta.iter().zip(tb).enumerate() {
        if !named(x) && !named(y) {
            if x != y {
                differs(&mut bad, what, || format!("tile texel {i}: exchange {x:#x}, lane pairs {y:#x}"));
            }
            continue;
        }
        if !named(x) || !named(y) {
            differs(&mut bad, what, || format!("tile texel {i}: exchange {x:#x}, lane pairs {y:#x} (a block in one form only)"));
            continue;
        }
        let (ia, ib) = (x - 0x100, y - 0x100);
        if !reserved.contains(&ia) || !reserved.contains(&ib) {
            differs(&mut bad, what, || format!("tile texel {i}: blocks {ia} and {ib}, reserved {reserved:?}"));
            continue;
        }
        if !seen_a.insert(ia) || !seen_b.insert(ib) {
            differs(&mut bad, what, || format!("tile texel {i}: block {ia} (exchange) or {ib} (lane pairs) is named twice"));
            continue;
        }
        pairs.push((ia, ib));
    }
    *compared += ta.len() as u64;

    // The records: a multiset between the counter's start and end, the rest word for word.
    let (ra, rb) = (&a[RECORDS], &b[RECORDS]);
    assert_eq!(ra.len(), rb.len(), "{what}: the records' size");
    let total = ra.len() / 3;
    let end = |out: &[Vec<u32>]| (out[COUNTER][4] as usize).clamp(m.rec_start as usize, total);
    let (start, end_a, end_b) = (m.rec_start as usize, end(a), end(b));
    let sorted = |r: &[u32], end: usize| {
        let mut v: Vec<[u32; 3]> = r[3 * start..3 * end].chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
        v.sort_unstable();
        v
    };
    let (sa, sb) = (sorted(&ra[..], end_a), sorted(&rb[..], end_b));
    if sa.len() != sb.len() {
        differs(&mut bad, what, || format!("records: exchange {}, lane pairs {}", sa.len(), sb.len()));
    }
    for (x, y) in sa.iter().zip(&sb) {
        if x != y {
            differs(&mut bad, what, || format!("records as a multiset: exchange {x:x?}, lane pairs {y:x?}"));
        }
    }
    let outside = end_a.max(end_b);
    for i in (0..3 * start).chain(3 * outside..ra.len()) {
        if ra[i] != rb[i] {
            differs(&mut bad, what, || format!("record word {i} (outside the records): exchange {:#x}, lane pairs {:#x}", ra[i], rb[i]));
        }
    }
    *compared += ra.len() as u64;

    // The atlases: block against block, and nothing outside the blocks the map names.
    let (aw, ah) = m.atlas;
    let blocks = (m.per_row * (ah / 8)) as usize;
    let corner = |i: u32| ((i % m.per_row) * m.cell, (i / m.per_row) * 8);
    for which in [ATLAS_0, ATLAS_1] {
        let (xa, xb) = (&a[which], &b[which]);
        assert_eq!(xa.len(), (aw * ah) as usize, "{what}: the atlas's size");
        assert_eq!(xb.len(), xa.len(), "{what}: the atlas's size");
        let (mut used_a, mut used_b) = (vec![false; blocks], vec![false; blocks]);
        for &(ia, ib) in &pairs {
            let ((ax, ay), (bx, by)) = (corner(ia), corner(ib));
            if ay + 8 > ah || by + 8 > ah {
                differs(&mut bad, what, || format!("blocks {ia} and {ib}: outside an atlas of {aw} x {ah}"));
                continue;
            }
            used_a[ia as usize] = true;
            used_b[ib as usize] = true;
            for y in 0..8 {
                for x in 0..m.cell {
                    let (p, q) = (xa[((ay + y) * aw + ax + x) as usize], xb[((by + y) * aw + bx + x) as usize]);
                    if p != q {
                        differs(&mut bad, what, || {
                            format!("atlas {} pixel ({x}, {y}) of block {ia} / {ib}: exchange {p:#x}, lane pairs {q:#x}", which - ATLAS_0)
                        });
                    }
                }
            }
            *compared += u64::from(8 * m.cell);
        }
        for (form, atlas, used) in [("exchange", xa, &used_a), ("lane pairs", xb, &used_b)] {
            let mut stray = 0usize;
            for (i, &t) in atlas.iter().enumerate() {
                if t != UNTOUCHED {
                    let (x, y) = (i as u32 % aw, i as u32 / aw);
                    if x / m.cell >= m.per_row || !used[((y / 8) * m.per_row + x / m.cell) as usize] {
                        stray += 1;
                    }
                }
            }
            if stray > 0 {
                differs(&mut bad, what, || format!("atlas {}: {form} wrote {stray} texels outside the blocks its tile map names", which - ATLAS_0));
            }
        }
        *compared += xa.len() as u64;
    }
    bad
}

/// What a container's `PSV0` says: the threads of a group (runtime info 2 and later), the wave
/// sizes, and the registers bound (type, space, lower, upper), sorted.
struct Psv {
    threads: Option<[u32; 3]>,
    waves: Option<(u32, u32)>,
    bindings: Vec<[u32; 4]>,
}

fn psv(what: &str, dxil: &[u8]) -> Psv {
    let c = larp_shader::Container::parse(dxil).unwrap_or_else(|_| panic!("{what}: not a DXIL container"));
    let part: &[u8] = c.part(larp_shader::FourCC::PSV0).unwrap_or_else(|| panic!("{what}: no PSV0 part")).data;
    let word = |at: usize| {
        let b = part.get(at..at + 4).unwrap_or_else(|| panic!("{what}: its PSV0 ends before byte {at}"));
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    };
    // The info's size, the info (24 bytes, then 12 of version 1, then the threads of version 2),
    // the resource count, the record size, the records.
    let info = word(0) as usize;
    let waves = (info >= 24).then(|| (word(20), word(24)));
    let threads = (info >= 48).then(|| [word(40), word(44), word(48)]);
    let count = word(4 + info) as usize;
    let mut bindings = Vec::new();
    if count > 0 {
        let stride = word(8 + info) as usize;
        assert!(stride >= 16, "{what}: PSV0 resource records of {stride} bytes");
        for i in 0..count {
            let at = 12 + info + i * stride;
            bindings.push([word(at), word(at + 4), word(at + 8), word(at + 12)]);
        }
    }
    bindings.sort_unstable();
    Psv { threads, waves, bindings }
}

/// A (this process's translation of the console program) and B (the file), B on A's interface.
fn forms_ab(gpu: &Gpu) -> (Form, Form) {
    assert!(
        std::env::var_os("LARP_LANE_PAIRS_MORE").is_none(),
        "LARP_LANE_PAIRS_MORE is set: this process's translation would be the lane-pairs form itself. Unset it; B comes from LARP_HAIR_PAIRS_DXIL"
    );
    let console = console_program(HASH);
    let host = translate_as_card(gpu, &console);
    let path = std::path::PathBuf::from(
        std::env::var_os("LARP_HAIR_PAIRS_DXIL").expect("LARP_HAIR_PAIRS_DXIL: the lane-pairs translation of 888af37a584acf98 (the head comment says how to make it)"),
    );
    let pairs = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    println!("{HASH}: exchange form {} bytes, LDS meetings {:?}; lane pairs {} bytes ({})", host.dxil.len(), host.lds_meetings, pairs.len(), path.display());
    println!("  user data {:?}", host.user_data);
    println!("  root SRVs {:?}, CBVs {:?}, UAVs {:?}; samplers {}", host.root_srvs, host.root_cbvs, host.root_uavs, host.static_samplers.len());
    println!("  constants on root views {:?}", host.direct_constants);
    println!("  views taken by slot {:?}", host.slot_views);
    let (pa, pb) = (psv("the exchange form", &host.dxil), psv("LARP_HAIR_PAIRS_DXIL", &pairs));
    println!("  threads and wave sizes: exchange {:?} {:?}, lane pairs {:?} {:?}", pa.threads, pa.waves, pb.threads, pb.waves);
    assert!(
        pa.bindings == pb.bindings,
        "{} does not bind what this process's translation binds, so it cannot run on its root signature.\n  exchange  (type, space, first, last): {:?}\n  lane pairs: {:?}\nMake it with the same switches as this run (LARP_ROOT_CONSTANTS=0 and the card's translation: the head comment's LARP_HAIR_WRITE line)",
        path.display(),
        pa.bindings,
        pb.bindings
    );
    assert!(host.dxil != pairs, "{} is the exchange form itself, byte for byte: nothing to compare", path.display());
    if let (Some(ta), Some(tb)) = (pa.threads, pb.threads) {
        let (na, nb) = (ta.iter().product::<u32>(), tb.iter().product::<u32>());
        assert!(
            na == 2 * nb,
            "the exchange form has {na} threads a group and {} has {nb}: lane pairs has half (64 and 32). Either file is not what its name says",
            path.display()
        );
    } else {
        println!("  (no thread counts in a PSV0 of this size: that B is the lane-pairs form is NOT checked)");
    }
    (form(gpu, "exchange", &host, &host.dxil, false), form(gpu, "lane pairs", &host, &pairs, false))
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

/// The scene of a seed: its kind by turns, the rest drawn.
fn opts(seed: u64) -> Opts {
    const SIZES: [(u32, u32); 8] = [(64, 64), (128, 72), (52, 37), (200, 120), (17, 9), (256, 144), (96, 100), (33, 80)];
    let mut r = Rng(seed ^ 0x0bad_5eed_0000_0888);
    let kind = [Kind::Full, Kind::Checker, Kind::Sparse, Kind::None][(seed % 4) as usize];
    let (w, h) = SIZES[r.u(SIZES.len() as u32) as usize];
    Opts {
        seed,
        kind,
        w,
        h,
        lights: [1, 3, 8, 33][r.u(4) as usize],
        edge: r.chance(0.25),
        overflow: kind != Kind::None && r.chance(0.15),
        packed: r.chance(0.5),
        start: [0, 0, 5, 300][r.u(4) as usize],
        dispatches: 1,
        timing: false,
        clear: None,
    }
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6, the title's console container (LARP_REPL_CORPUS) and the lane-pairs translation (LARP_HAIR_PAIRS_DXIL)"]
fn lane_pairs_writes_what_the_exchange_form_writes_on_hair_tiles() {
    let _card = CARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if std::env::var_os("LARP_HAIR_WRITE").is_some() {
        println!("LARP_HAIR_WRITE is set: this run writes a translation and compares nothing");
        return;
    }
    let mut gpu = Gpu::new();
    let (a, b) = forms_ab(&gpu);
    let scenes = number("LARP_HAIR_SCENES", 24);
    let first = number("LARP_HAIR_FIRST", 1);
    let (mut bad_scenes, mut compared) = (0usize, 0u64);
    let mut sum = Reached::default();
    let mut all_hair_scenes = 0;
    for seed in first..first + scenes {
        let made = make(opts(seed));
        let placed = place_made(&mut gpu, &made);
        let want = run_form(&mut gpu, &a, &made.scene, &placed);
        let got = run_form(&mut gpu, &b, &made.scene, &placed);
        let (ra, rb) = (reached(&made, &want), reached(&made, &got));
        let n = compare(&format!("seed {seed}"), &made, &want, &got, &mut compared);
        println!(
            "seed {seed}: {}\n  {} of {} groups at work as made, {} texels expected; exchange wrote {} texels in {} groups ({} blocks, {} means), {} records, {} atlas pixels; lane pairs {} texels ({} blocks, {} means), {} records, {} atlas pixels; {n} differences",
            made.what,
            made.working,
            made.gxn * made.gyn,
            made.expected.len(),
            ra.texels,
            ra.groups,
            ra.blocks,
            ra.means,
            ra.records,
            ra.pixels,
            rb.texels,
            rb.blocks,
            rb.means,
            rb.records,
            rb.pixels,
        );
        if ra.missing + ra.surprising > 0 {
            // Not a difference between the forms: the rig's own reading of the light list.
            println!("  NOTE: the exchange form left {} texels the scene expected and wrote {} it did not expect (the rig's reading of the masks or places is off)", ra.missing, ra.surprising);
        }
        if made.all_hair {
            all_hair_scenes += 1;
            // The scene took the body: most groups wrote their tile.
            assert!(
                2 * ra.groups > (made.gxn * made.gyn) as usize,
                "seed {seed}, every tile hair: the exchange form wrote the tile map in {} of {} groups; the scene did not take the body ({})",
                ra.groups,
                made.gxn * made.gyn,
                made.what
            );
        }
        sum.texels += ra.texels;
        sum.blocks += ra.blocks;
        sum.means += ra.means;
        sum.groups += ra.groups;
        sum.records += ra.records;
        sum.pixels += ra.pixels;
        bad_scenes += usize::from(n > 0);
    }
    println!(
        "{scenes} scenes ({all_hair_scenes} with every tile hair): {compared} words compared; the exchange form wrote {} tile texels in {} groups: {} blocks, {} means, {} records, {} atlas pixels",
        sum.texels, sum.groups, sum.blocks, sum.means, sum.records, sum.pixels
    );
    // A run that compared nothing, or never reached a path, is no pass.
    if scenes >= 8 {
        assert!(compared > 0, "nothing was compared");
        assert!(all_hair_scenes > 0, "no scene with every tile hair among the seeds");
        assert!(sum.means > 0, "no tile kept its mean in {scenes} scenes: the uniform path was not taken (flat groups, the variance in counter word 3)");
        assert!(sum.blocks > 0, "no tile reserved a block in {scenes} scenes: the atomics were not reached (noisy groups, the variance in counter word 3)");
        assert!(sum.pixels > 0, "no atlas pixel was written in {scenes} scenes: the per-pixel stores were not reached");
        assert!(sum.records > 0, "no record was stored in {scenes} scenes: the second reservation was not reached (pass constants + 0x58 must be 0 for one on these paths)");
    }
    assert_eq!(bad_scenes, 0, "{bad_scenes} of {scenes} scenes differ");

    // The control, which must fail: lane pairs on the scene with one hair flag cleared, against
    // the exchange form on the scene itself.
    let control = Opts {
        seed: 0xc0_4712,
        kind: Kind::Full,
        w: 96,
        h: 64,
        lights: 3,
        edge: false,
        overflow: false,
        packed: false,
        start: 0,
        dispatches: 1,
        timing: false,
        clear: None,
    };
    let made = make(control);
    let placed = place_made(&mut gpu, &made);
    let want = run_form(&mut gpu, &a, &made.scene, &placed);
    let same = run_form(&mut gpu, &b, &made.scene, &placed);
    let mut control_words = 0;
    let agree = compare("the control's scene", &made, &want, &same, &mut control_words);
    assert_eq!(agree, 0, "the control's scene itself differs between the forms");
    let cleared = make(Opts { clear: Some((1, 1)), ..control });
    let cleared_placed = place_made(&mut gpu, &cleared);
    let got = run_form(&mut gpu, &b, &cleared.scene, &cleared_placed);
    let n = compare("control (must differ)", &made, &want, &got, &mut control_words);
    println!("control: lane pairs with the hair flag of tile (1, 1) cleared against the exchange form with it: {n} differences (must not be 0)");
    assert!(n > 0, "the control: one hair tile less and nothing differs; the comparison sees nothing");
}

#[test]
#[ignore = "timing; needs LARP_HAIR_TIME=1, a D3D12 card, LARP_REPL_CORPUS and LARP_HAIR_PAIRS_DXIL"]
fn lane_pairs_and_the_exchange_form_are_timed_on_hair_tiles() {
    let _card = CARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if std::env::var_os("LARP_HAIR_TIME").is_none() || std::env::var_os("LARP_HAIR_WRITE").is_some() {
        println!("LARP_HAIR_TIME is not set: nothing timed");
        return;
    }
    let mut gpu = Gpu::new();
    let (a, b) = forms_ab(&gpu);
    let size = std::env::var("LARP_HAIR_SIZE").unwrap_or_else(|_| "1712x960".to_owned());
    let (w, h) = size.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))).expect("LARP_HAIR_SIZE: <width>x<height>");
    let lights = number("LARP_HAIR_LIGHTS", 4) as u32;
    assert!((1..=16).contains(&lights), "LARP_HAIR_LIGHTS: 1 to 16 (the atlas for two dispatches grows with it)");
    let rounds = number("LARP_HAIR_ROUNDS", 15).max(1) as usize;
    let kinds = std::env::var("LARP_HAIR_KINDS").unwrap_or_else(|_| "full,checker,sparse,none".to_owned());
    // The dispatches of a timed list: the blocks hold exactly these, so that no dispatch of it
    // takes the overflow's cheaper path.
    const DISPATCHES: u32 = 2;
    println!("{w} x {h} pixels, {} groups, {lights} lights a tile (all with the screen-space march), lists of {DISPATCHES} dispatches, {rounds} rounds, the forms in turns", w.div_ceil(8) * h.div_ceil(8));
    let mut lines = Vec::new();
    for name in kinds.split(',') {
        let kind = match name.trim() {
            "full" => Kind::Full,
            "checker" => Kind::Checker,
            "sparse" => Kind::Sparse,
            "none" => Kind::None,
            other => panic!("LARP_HAIR_KINDS: {other} (full, checker, sparse, none)"),
        };
        let made = make(Opts { seed: 0x71_3e, kind, w, h, lights, edge: false, overflow: false, packed: false, start: 0, dispatches: DISPATCHES, timing: true, clear: None });
        let placed = place_made(&mut gpu, &made);
        // Once each for what the scene reaches, and whether the forms agree on it (printed, not
        // asserted: the times are the point here).
        let want = run_form(&mut gpu, &a, &made.scene, &placed);
        let got = run_form(&mut gpu, &b, &made.scene, &placed);
        let ra = reached(&made, &want);
        let mut words = 0;
        let n = compare(name.trim(), &made, &want, &got, &mut words);
        println!(
            "{}: {}\n  {} of {} groups at work; exchange wrote {} tile texels ({} blocks, {} means), {} records, {} atlas pixels; lane pairs against it: {n} differences in {words} words{}",
            name.trim(),
            made.what,
            made.working,
            made.gxn * made.gyn,
            ra.texels,
            ra.blocks,
            ra.means,
            ra.records,
            ra.pixels,
            if n > 0 { "  <-- THE FORMS DIFFER ON THIS SCENE" } else { "" }
        );
        let forms = [&a, &b];
        // The card's clock up (an idle card measures a short list several times too slow).
        for f in forms {
            for _ in 0..3 {
                let _ = time_form(&mut gpu, f, &made.scene, &placed, 30);
            }
        }
        let mut ms = [Vec::new(), Vec::new()];
        for round in 0..rounds {
            for k in 0..2 {
                let i = (k + round) % 2;
                // A busy list (it runs into the overflow: not timed), the counters back, the list timed.
                let _ = time_form(&mut gpu, forms[i], &made.scene, &placed, 20);
                reset_counter(&mut gpu, &made, &placed);
                ms[i].push(time_form(&mut gpu, forms[i], &made.scene, &placed, DISPATCHES));
            }
        }
        for m in &mut ms {
            m.sort_by(f64::total_cmp);
        }
        fn median(m: &[f64]) -> f64 {
            m[m.len() / 2]
        }
        let line = format!(
            "{:8} ({} of {} groups at work): exchange {:.4} ms a dispatch ({:.4} to {:.4}); lane pairs {:.4} ({:.4} to {:.4}); lane pairs / exchange {:.3}",
            name.trim(),
            made.working,
            made.gxn * made.gyn,
            median(&ms[0]),
            ms[0][0],
            ms[0][ms[0].len() - 1],
            median(&ms[1]),
            ms[1][0],
            ms[1][ms[1].len() - 1],
            median(&ms[1]) / median(&ms[0]),
        );
        println!("  {line}");
        lines.push(line);
    }
    println!("ms a dispatch, median (lowest to highest) of {rounds} lists of {DISPATCHES} dispatches:");
    for line in &lines {
        println!("  {line}");
    }
}

/// Writes this process's translation of the program to `LARP_HAIR_WRITE`: with
/// `LARP_LANE_PAIRS_MORE=888af37a584acf98` that is B, made with this run's switches and the
/// card's wave size, vendor and heap, as A is in the comparison.
#[test]
#[ignore = "writes a file; needs LARP_HAIR_WRITE, a D3D12 card and LARP_REPL_CORPUS"]
fn the_translation_of_this_process_is_written() {
    let _card = CARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(path) = std::env::var_os("LARP_HAIR_WRITE") else {
        println!("LARP_HAIR_WRITE is not set: nothing written");
        return;
    };
    let path = std::path::PathBuf::from(path);
    let gpu = Gpu::new();
    let host = translate_as_card(&gpu, &console_program(HASH));
    let p = psv("this process's translation", &host.dxil);
    let asked = std::env::var("LARP_LANE_PAIRS_MORE").unwrap_or_default();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    }
    std::fs::write(&path, &host.dxil).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    println!(
        "{HASH} with LARP_LANE_PAIRS_MORE={asked:?}: {} bytes, threads {:?}, wave sizes {:?}, LDS meetings {:?}, root SRVs {:?}, written to {}",
        host.dxil.len(),
        p.threads,
        p.waves,
        host.lds_meetings,
        host.root_srvs,
        path.display()
    );
    println!("  ({})", if asked.contains(HASH) || asked.trim() == "1" { "asked for as lane pairs: 32 threads expected" } else { "the switch does not name the program: this is the exchange form" });
}
