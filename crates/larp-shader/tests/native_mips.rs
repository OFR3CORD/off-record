//! CS_Texture2DMipmap4 (13dfdd3b1136e407) and CS_GeneratePowerOfTwoMips (647443e8b7b68415,
//! 7c4002c5baa28f33): the replacements against the translations on the card. Needs the folders
//! [`pair_rig`] names.
//!
//! Of a texel of the two levels between, the console keeps the value of any of the lanes that
//! write it, each of which adds in its own order. So each side is held to the sums the lanes
//! make of the sampled level, to the bit: the console's value is one of them, the replacement's
//! is the top left lane's. The sampled level and the smallest are the same in both.
//!
//! `cargo test --release -p larp-shader --features host --test native_mips -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed};

/// `places`: the table entries (of 32 bytes) of the levels; the constants' is past the last.
fn case(places: &[usize], source: [u32; 2], first: [u32; 2], seed: u64) -> Case {
    let mut r = Xorshift(seed);
    let texels = (0..source[0] * source[1])
        .map(|_| std::array::from_fn(|_| (r.next() >> 8) as f32 / 2f32.powi(20) * if r.next() % 9 == 0 { -1.0 } else { 1.0 }))
        .collect();
    let mut views = vec![(10, View::Texture(source, texels))];
    let mut lists = vec![0u32; 8];
    lists[0] = 10;
    for (level, &place) in places.iter().enumerate() {
        views.push((11 + level as u32, View::TextureOut(first.map(|n| (n >> level).max(1)))));
        lists[place] = 11 + level as u32;
    }
    let constants = [1.0 / first[0] as f32, 1.0 / first[1] as f32, 0.0, f32::NAN].map(f32::to_bits);
    views.push((20, View::Constants(constants.to_vec())));
    lists[places.len() + 1] = 20;
    Case {
        views,
        lists,
        constants: vec![pair_rig::words(&constants)],
        tables: vec![0],
        root_constants: Vec::new(),
        group_base: 0,
        groups: first[0].div_ceil(8),
        groups_y: first[1].div_ceil(8),
        groups_z: 1,
    }
}

/// What the console's lanes, one a texel of the sampled level, hold after each halving.
struct Lanes {
    row: usize,
    /// By level, then texel and channel.
    held: [Vec<f32>; 3],
}

impl Lanes {
    fn new(sampled: &[u32], row: usize) -> Self {
        let sampled: Vec<f32> = sampled.iter().map(|&w| f32::from_bits(w)).collect();
        // A lane adds its neighbour's to the right (or left), its own, the one's below (or above)
        // and the one's across, `step` texels away.
        let halved = |from: &[f32], step: usize| -> Vec<f32> {
            let at = |x: usize, y: usize, c: usize| from.get(4 * (y * row + x) + c).copied().unwrap_or(0.0);
            (0..from.len())
                .map(|i| {
                    let (x, y, c) = (i / 4 % row, i / 4 / row, i % 4);
                    (((at(x ^ step, y, c) + at(x, y, c)) + at(x, y ^ step, c)) + at(x ^ step, y ^ step, c)) * 0.25
                })
                .collect()
        };
        let half = halved(&sampled, 1);
        let fourth = halved(&half, 2);
        Self { row, held: [sampled, half, fourth] }
    }

    /// The values (bits) of the lanes that write texel (`x`, `y`) of `level`, the top left one's first.
    fn sums(&self, level: usize, x: usize, y: usize, channel: usize) -> Vec<u32> {
        let side = 1 << level;
        (0..side * side)
            .map(|k| self.held[level][4 * ((y * side + k / side) * self.row + x * side + k % side) + channel].to_bits())
            .collect()
    }
}

fn compare(hash: &str, places: &[usize]) {
    let Some((translation, native)) = pair(hash) else { return };
    let mut rig = Rig::new();
    let mut last = None;
    for (k, (source, first)) in [([8, 8], [8, 8]), ([64, 32], [64, 32]), ([128, 96], [64, 48]), ([100, 60], [50, 30]), ([512, 512], [256, 256])]
        .into_iter()
        .enumerate()
    {
        rig.displaced = k % 2 == 1;
        let case = case(places, source, first, 41 + k as u64);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        let lanes = Lanes::new(&theirs[0], first[0] as usize);
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            assert_eq!(theirs[0], ours[0], "{hash} {form}, {first:?}: the sampled level");
            assert!(ours[0].iter().any(|&w| w != 0), "nothing written");
            assert_eq!(theirs.get(3), ours.get(3), "{hash} {form}, {first:?}: the smallest level");
            for level in 1..places.len().min(3) {
                let row = (first[0] >> level) as usize;
                for (i, (theirs, ours)) in theirs[level].iter().zip(&ours[level]).enumerate() {
                    let (x, y, channel) = (i / 4 % row, i / 4 / row, i % 4);
                    let sums = lanes.sums(level, x, y, channel);
                    let at = format!("{hash} {form}, {first:?}: level {level}, texel {x}, {y}");
                    assert!(sums.contains(theirs), "{at}: the console's is none of its lanes'");
                    assert_eq!(*ours, sums[0], "{at}");
                }
            }
        }
        last = Some(case);
    }
    rig.displaced = false;
    // At the last case's 256 x 256, and at the size of the picture's half.
    timed(&mut rig, hash, &translation, &native, &last.expect("a case"));
    let large = case(places, [1712, 960], [856, 480], 7);
    timed(&mut rig, &format!("{hash}, 856 x 480"), &translation, &native, &large);
}

/// CS_GeneratePowerOfTwoMips: `count` levels from one of `first` texels.
fn filtered(source: [u32; 2], first: [u32; 2], count: u32, seed: u64) -> Case {
    let mut r = Xorshift(seed);
    let texels = (0..source[0] * source[1]).map(|_| std::array::from_fn(|_| (r.next() >> 8) as f32 / 2f32.powi(22))).collect();
    let k = vec![(1.0 / source[0] as f32).to_bits(), (1.0 / source[1] as f32).to_bits(), first[0], first[1], count];
    let mut lists = vec![0u32; 72];
    lists[64] = 10;
    lists[64 + 5] = 20;
    let constants = vec![pair_rig::words(&k)];
    let mut views = vec![(10, View::Texture(source, texels)), (20, View::Constants(k))];
    for (level, place) in [4, 3, 1, 2].into_iter().enumerate() {
        // (A texel more than the level has: nothing is to be written there.)
        views.push((11 + level as u32, View::TextureOut(first.map(|n| (n >> level).max(1) + 1))));
        lists[64 + place] = 11 + level as u32;
    }
    Case {
        views,
        lists,
        constants,
        tables: vec![0, 64 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: first[0].div_ceil(8),
        groups_y: first[1].div_ceil(8),
        groups_z: 1,
    }
}

// (Only the top left lane of a texel of a lower level writes it here: the same to the bit.)
#[test]
fn a_texture_of_any_size_gets_levels_of_powers_of_two() {
    for hash in ["647443e8b7b68415", "7c4002c5baa28f33"] {
        filtered_alike(hash);
    }
}

fn filtered_alike(hash: &str) {
    let Some((translation, native)) = pair(hash) else { return };
    let mut rig = Rig::new();
    let cases = [([16, 16], [8, 8], 4), ([100, 75], [64, 64], 4), ([100, 75], [64, 32], 3), ([33, 47], [32, 32], 2), ([64, 64], [32, 32], 1)];
    for (k, (source, first, count)) in cases.into_iter().enumerate() {
        rig.displaced = k % 2 == 1;
        let case = filtered(source, first, count, 81 + k as u64);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        assert!(theirs[count as usize - 1].iter().any(|&w| w != 0), "nothing written");
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            for (level, (theirs, ours)) in theirs.iter().zip(&ours).enumerate() {
                let apart = theirs.iter().zip(ours).position(|(a, b)| a != b);
                assert_eq!(apart, None, "{hash} {form}: {source:?} to {first:?}, {count} levels: level {level}");
            }
        }
    }
    rig.displaced = false;
    timed(&mut rig, hash, &translation, &native, &filtered([300, 300], [256, 256], 4, 9));
}

#[test]
fn four_channels_are_halved_three_times() {
    compare("13dfdd3b1136e407", &[4, 3, 2, 1]);
}
