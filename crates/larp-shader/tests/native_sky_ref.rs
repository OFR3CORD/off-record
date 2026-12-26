//! CS_AmbientMapSkyRef (78c04f8d197a2904), the sky's light a texel of the ambient map as
//! spherical-harmonic weights: the replacement against the translation on the card, to the bit,
//! and both against the sums done on the processor where the sky is one colour. Needs the folders
//! [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_sky_ref -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};

const HASH: &str = "78c04f8d197a2904";
/// Heap slots.
const SCALES: u32 = 20;
const THIRD: u32 = 21;
const SKY: u32 = 22;
const SKY_CONSTANTS: u32 = 23;
const LISTED: u32 = 24;
const AMBIENT: u32 = 25;
const SQUARE: u32 = 26;
const MAP: u32 = 27;
/// Where table 1's list begins (the table's dword is this times 32).
const TABLE_1: usize = 128;
const LAYERS: u32 = 7;
const DIRECTIONS: u32 = 32;
const HALF_MAX: f32 = 65504.0;

/// An ambient map of `side` x `side` texels over a square of probes, and the texels to fill.
struct Scene {
    probes: u32,
    probe_side: u32,
    /// Half the width of the probes' square, and its centre.
    reach: f32,
    centre: [f32; 2],
    side: u32,
    /// The map's corners in the world: x0, y0, x1, y1.
    corners: [f32; 4],
    scales: [f32; 3],
    /// The sky's texels; with `one_colour` all of them are that colour.
    sky: Vec<[f32; 4]>,
    one_colour: Option<[f32; 3]>,
    /// The first texel (x, y) of each listed block of 2 x 2.
    blocks: Vec<[u32; 2]>,
    /// The dispatch's first group is this one of the list's.
    group_base: u32,
}

/// What a check counted.
#[derive(Default)]
struct Counted {
    inside: u32,
    outside: u32,
    unlisted: u32,
    /// Texels too near the square's edge for the processor to say which side they are on.
    on_the_edge: u32,
    /// Weights held against the processor's sums, and those that are not zero.
    held: u32,
    not_zero: u32,
    at_the_most: u32,
}

impl Scene {
    /// `listed`: one block in so many is listed. `huge`: light that passes the halves' range.
    fn new(probes: u32, probe_side: u32, side: u32, listed: u32, one_colour: bool, huge: bool, seed: u64) -> Scene {
        let mut r = Xorshift(seed);
        let mut one = move || (r.next() >> 8) as f32 / 2f32.powi(24);
        let reach = 40.0 + 200.0 * one();
        // The map reaches past the square on every side, so some texels are outside; the centre
        // is off the middle, so that places among the probes go below zero.
        let centre = [0.3 * reach * one(), -0.2 * reach * one()];
        let corners = [-1.45 * reach, -1.3 * reach, 1.4 * reach, 1.5 * reach];
        let colour = one_colour.then(|| [0.2 + one(), 0.2 + 2.0 * one(), 0.2 + 0.5 * one()]);
        let across = (probes * probe_side) as usize;
        let sky = (0..across * across)
            .map(|_| match colour {
                // (Alpha is not read: a NaN there must change nothing.)
                Some([r, g, b]) => [r, g, b, f32::NAN],
                None => [4.0 * one(), 4.0 * one(), 4.0 * one(), f32::NAN],
            })
            .collect();
        let scale = if huge { 300.0 } else { 1.0 };
        let scales = [scale * (0.5 + one()), 0.5 + one(), scale * (0.5 + one())];
        let mut blocks = Vec::new();
        for y in (0..side).step_by(2) {
            for x in (0..side).step_by(2) {
                if (one() * listed as f32) < 1.0 {
                    blocks.push([x, y]);
                }
            }
        }
        // (Not in the map's order: a block's place in the list says nothing about its texels.)
        blocks.reverse();
        let group_base = if seed % 2 == 1 { 6 } else { 0 };
        Scene { probes, probe_side, reach, centre, side, corners, scales, sky, one_colour: colour, blocks, group_base }
    }

    fn case(&self) -> Case {
        let mut r = Xorshift(0x5c1 + u64::from(self.side));
        let mut junk = |n: usize| (0..n).map(|_| r.next()).collect::<Vec<u32>>();
        let mut scales = junk(4);
        scales[2] = self.scales[0].to_bits();
        scales[3] = self.scales[2].to_bits();
        let mut third = junk(1832 / 4 + 1);
        third[1832 / 4] = self.scales[1].to_bits();
        let mut sky_constants = junk(2832 / 4 + 4);
        sky_constants[2780 / 4] = self.probes;
        sky_constants[2784 / 4] = self.reach.to_bits();
        sky_constants[2832 / 4] = self.probe_side;
        let mut square = junk(0xc0 / 4 + 4);
        square[0xc0 / 4] = self.centre[0].to_bits();
        square[0xc0 / 4 + 1] = self.centre[1].to_bits();
        let mut map = junk(0x100 / 4 + 4);
        map[3] = self.side;
        for (k, c) in self.corners.iter().enumerate() {
            map[0x100 / 4 + k] = c.to_bits();
        }
        // A word of the list is two groups; the groups before the dispatch's first are not its.
        let mut listed = junk((self.group_base / 2) as usize);
        listed.extend(self.blocks.iter().map(|b| b[0] << 16 | b[1]));
        let across = self.probes * self.probe_side;
        let mut lists = vec![0; TABLE_1 + 16];
        for (entry, slot) in [
            (0xc0 / 32, SCALES),
            (0x100 / 32, THIRD),
            (0x820 / 32, SKY),
            (0xca0 / 32, SKY_CONSTANTS),
            (TABLE_1, LISTED),
            (TABLE_1 + 1, AMBIENT),
            (TABLE_1 + 2, SQUARE),
            (TABLE_1 + 3, MAP),
        ] {
            lists[entry] = slot;
        }
        Case {
            // (The direct views by register: t128 the sky's constants, t129 the map's, t130 the square's.)
            constants: vec![words(&sky_constants), words(&map), words(&square)],
            views: vec![
                (SCALES, View::RawRead(scales)),
                (THIRD, View::RawRead(third)),
                (SKY, View::Texture([across, across], self.sky.clone())),
                (SKY_CONSTANTS, View::Constants(sky_constants)),
                (LISTED, View::Read(listed)),
                (AMBIENT, View::LayersOut([self.side, self.side, LAYERS])),
                (SQUARE, View::Constants(square)),
                (MAP, View::Constants(map)),
            ],
            lists,
            tables: vec![0, 32 * TABLE_1 as u32],
            root_constants: Vec::new(),
            group_base: self.group_base,
            groups: 2 * self.blocks.len() as u32,
            groups_y: 1,
            groups_z: 1,
        }
    }

    /// Whether texel (x, y) lies in the probes' square; `None` when too near its edge to say here.
    fn inside(&self, x: u32, y: u32) -> Option<bool> {
        let furthest = f64::from(self.reach) * (1.0 + 0.5 / f64::from(self.probes));
        let c = self.corners.map(f64::from);
        let along = |t: u32| (0.5 + f64::from(t)) / f64::from(self.side);
        let at = [c[0] + (c[2] - c[0]) * along(x), c[1] + (c[3] - c[1]) * along(y)];
        let over = at.map(|p| p.abs() - furthest);
        if over.iter().any(|o| o.abs() < 1e-3 * furthest) {
            return None;
        }
        Some(over.iter().all(|&o| o < 0.0))
    }

    /// The 28 sums of a texel under a sky of one colour, layer by layer, and with each the sum of
    /// its 32 terms' sizes (what the rounding of the partial sums to halves is measured by).
    fn sums(&self, colour: [f32; 3]) -> [[(f64, f64); 4]; LAYERS as usize] {
        let light = colour.map(|c| self.scales.iter().fold(f64::from(c), |l, s| l * f64::from(*s)));
        let mut sums = [[(0.0, 0.0); 4]; LAYERS as usize];
        for thread in 0..DIRECTIONS {
            let nth = 0.5 + f64::from(thread);
            let up = 1.0 - nth / 32.0;
            let level = (1.0 - up * up).sqrt();
            let turn = f64::from(thread.reverse_bits()) / 2f64.powi(32) * std::f64::consts::TAU;
            let (east, north) = (turn.cos() * level, turn.sin() * level);
            let shone = light.map(|l| l * std::f64::consts::PI / 16.0);
            let squares = 0.546274 * (east * east - north * north);
            let by = |h: f64, spare: f64| [shone[0] * h, shone[1] * h, shone[2] * h, spare];
            let band_0 = 0.282095 * std::f64::consts::PI / 16.0;
            let layers = [
                [light[0] * band_0, light[1] * band_0, light[2] * band_0, shone[0] * 0.488603 * east],
                by(0.488603 * north, shone[1] * 0.488603 * east),
                by(0.488603 * up, shone[2] * 0.488603 * east),
                by(1.092548 * up * east, shone[0] * squares),
                by(1.092548 * up * north, shone[1] * squares),
                by(1.092548 * east * north, shone[2] * squares),
                by(0.946176 * up * up - 0.315392, 0.0),
            ];
            for (sum, layer) in sums.iter_mut().zip(layers) {
                for (s, term) in sum.iter_mut().zip(layer) {
                    *s = (s.0 + term, s.1 + term.abs());
                }
            }
        }
        sums
    }

    /// Whether `w` (the ambient map's floats, layer by layer) is what the pass leaves: nothing in
    /// the texels the list does not name, zeros outside the probes' square, and under a sky of one
    /// colour the processor's sums.
    fn check(&self, w: &[u32]) -> Result<Counted, String> {
        let mut counted = Counted::default();
        let sums = self.one_colour.map(|c| self.sums(c));
        let at = |x: u32, y: u32, layer: u32, channel: u32| w[(((layer * self.side + y) * self.side + x) * 4 + channel) as usize];
        for (y, x) in (0..self.side).flat_map(|y| (0..self.side).map(move |x| (y, x))) {
            let listed = self.blocks.iter().any(|b| b[0] == x & !1 && b[1] == y & !1);
            let inside = self.inside(x, y);
            let all = (0..LAYERS).flat_map(|l| (0..4).map(move |c| (l, c)));
            if !listed || inside == Some(false) {
                if let Some((l, c)) = all.clone().find(|&(l, c)| at(x, y, l, c) != 0) {
                    let why = if listed { "outside the square" } else { "not listed" };
                    return Err(format!("texel {x}, {y} ({why}): layer {l} channel {c} is {:#x}", at(x, y, l, c)));
                }
                counted.unlisted += u32::from(!listed);
                counted.outside += u32::from(listed);
                continue;
            }
            let Some(true) = inside else {
                counted.on_the_edge += 1;
                continue;
            };
            counted.inside += 1;
            for (l, c) in all {
                let got = f32::from_bits(at(x, y, l, c));
                counted.not_zero += u32::from(got != 0.0);
                counted.at_the_most += u32::from(got.abs() == HALF_MAX);
                if got.is_nan() || got.abs() > HALF_MAX {
                    return Err(format!("texel {x}, {y}: layer {l} channel {c} is {got}, no half"));
                }
                if let Some(sums) = &sums {
                    // Six roundings to a half (one part in 2048 each, of what is there by then),
                    // and the card's own sines.
                    let (sum, sizes) = sums[l as usize][c as usize];
                    if (f64::from(got) - sum).abs() > 0.004 * sizes + 2e-6 {
                        return Err(format!("texel {x}, {y}: layer {l} channel {c} is {got}, by the sums {sum}"));
                    }
                    counted.held += 1;
                }
            }
        }
        Ok(counted)
    }
}

fn first_difference(ours: &[u32], theirs: &[u32], side: u32) -> Option<String> {
    let i = (0..theirs.len().max(ours.len())).find(|&i| ours.get(i) != theirs.get(i))?;
    let (texel, channel) = (i as u32 / 4, i % 4);
    let (layer, y, x) = (texel / (side * side), texel / side % side, texel % side);
    Some(format!("texel {x}, {y}, layer {layer}, channel {channel}: {:x?} for {:x?}", ours.get(i), theirs.get(i)))
}

#[test]
fn a_texels_sums_are_the_translations_to_the_bit() {
    let Some((translation, native)) = pair(HASH) else { return };
    // The replacement names its constants' views by hand: they must be the ones the translation reads so.
    let mut direct: Vec<_> = translation.direct_constants.iter().map(|d| (d.root_slot, d.table_param, d.entry)).collect();
    direct.sort_unstable();
    assert_eq!(direct, [(128, 0, 101), (129, 1, 3), (130, 1, 2)], "{HASH}: the translation's direct views are not the source's LARP_DIRECT_VIEW lines");
    let mut rig = Rig::new();
    let mut seen = Counted::default();
    let (mut compared, mut forms_seen) = (0, 0);
    // probes, a probe's side, the map's side, one block in so many listed, one colour, huge
    let scenes = [
        (3, 8, 16, 2, true, false),
        (4, 16, 24, 3, false, false),
        (1, 8, 12, 1, false, false),
        (5, 6, 20, 2, true, false),
        (2, 32, 16, 1, false, true),
        (7, 4, 32, 4, false, false),
        (4, 8, 16, 1, true, true),
    ];
    for (k, (probes, probe_side, side, listed, one_colour, huge)) in scenes.into_iter().enumerate() {
        let scene = Scene::new(probes, probe_side, side, listed, one_colour, huge, 0x51c + 13 * k as u64);
        let case = scene.case();
        rig.displaced = k % 2 == 1;
        let name = format!("{probes} probes of {probe_side}, a map of {side}");
        let theirs = rig.run(&translation, &translation.dxil, &case).written.into_iter().next().expect("the ambient map");
        // (A huge light passes the halves' range: the sums stop at the largest half, which the
        // processor's sums here do not do. There only the bits are compared.)
        let model = Scene { one_colour: scene.one_colour.filter(|_| !huge), sky: Vec::new(), blocks: scene.blocks.clone(), ..scene };
        let counted = model.check(&theirs).unwrap_or_else(|e| panic!("the translation, {name}: {e}"));
        for (form, dxil) in native.forms() {
            let ours = rig.run(&translation, dxil, &case).written.into_iter().next().expect("the ambient map");
            if let Some(what) = first_difference(&ours, &theirs, side) {
                panic!("{form}, {name}: {what}");
            }
            forms_seen += 1;
        }
        let (form, plain) = native.forms().next().expect("a replacement");
        // The first control: the layers in another order must not pass for the processor's sums.
        if model.one_colour.is_some() && counted.inside > 0 {
            let layer = (4 * side * side) as usize;
            let mut swapped = theirs.clone();
            let (low, high) = swapped.split_at_mut(2 * layer);
            low[layer..].swap_with_slice(&mut high[..layer]);
            assert!(model.check(&swapped).is_err(), "{name}: layers 1 and 2 changed places and passed");
        }
        // The second: with another scale the replacement must not give the same bits.
        if counted.inside > 0 && !huge {
            let mut other = scene.case();
            let Some((_, View::RawRead(third))) = other.views.iter_mut().find(|v| v.0 == THIRD) else { panic!("the third scale's view") };
            *third.last_mut().expect("the scale") = (1.5 * scene.scales[1]).to_bits();
            let control = rig.run(&translation, plain, &other).written.into_iter().next().expect("the ambient map");
            assert!(first_difference(&control, &theirs, side).is_some(), "{form}, {name}: half as much light again passed for the same");
        }
        compared += 1;
        seen.inside += counted.inside;
        seen.outside += counted.outside;
        seen.unlisted += counted.unlisted;
        seen.on_the_edge += counted.on_the_edge;
        seen.held += counted.held;
        seen.not_zero += counted.not_zero;
        seen.at_the_most += counted.at_the_most;
    }
    // That it compared what it is for: texels inside and outside the square and texels left
    // alone, weights that are not zero, weights held against sums made here, sums that stopped
    // at the largest half, and at least the two forms of the replacement in every scene.
    assert!(seen.inside > 300, "{} texels inside the square", seen.inside);
    assert!(seen.outside > 50, "{} listed texels outside the square", seen.outside);
    assert!(seen.unlisted > 300, "{} texels not listed", seen.unlisted);
    assert!(seen.on_the_edge * 20 < seen.inside, "{} texels on the edge", seen.on_the_edge);
    assert!(seen.not_zero > 15 * seen.inside, "{} weights that are not zero in {} texels", seen.not_zero, seen.inside);
    assert!(seen.held > 2000, "{} weights held against the processor's sums", seen.held);
    assert!(seen.at_the_most > 100, "{} sums at the largest half", seen.at_the_most);
    assert!(forms_seen >= 2 * compared, "{forms_seen} runs of the replacement in {compared} scenes");
    eprintln!(
        "{HASH}: {compared} scenes alike in {} forms; {} texels inside, {} outside, {} not listed, {} on the edge; {} weights held against the sums, {} at the largest half",
        forms_seen / compared,
        seen.inside,
        seen.outside,
        seen.unlisted,
        seen.on_the_edge,
        seen.held,
        seen.at_the_most
    );
    rig.displaced = false;
    for (side, listed) in [(8, 1), (64, 1)] {
        let scene = Scene::new(4, 16, side, listed, false, false, 3);
        let name = format!("{HASH}, {} texels of a map of {side} x {side}", 4 * scene.blocks.len());
        timed(&mut rig, &name, &translation, &native, &scene.case());
    }
}
