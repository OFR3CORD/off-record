//! CS_MinMaxDilate5x5 (10efcf59eb60cca7) and 3x3 (3a56bc8c4389a473): the replacements against the
//! translations on the card, to the bit. Needs the folders [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_min_max -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};

/// A map of `size` texels of which the rows `rows` (first, last) are the picture's; `few`: how
/// rarely a texel stands out from the rest.
fn case(size: [u32; 2], rows: [u32; 2], few: u32, seed: u64) -> Case {
    let mut r = Xorshift(seed);
    let map = (0..size[0] * size[1])
        .map(|_| {
            let far = if r.next() % few == 0 { 1000.0 } else { 1.0 };
            let one = |n: u32| (n >> 8) as f32 / 2f32.powi(24) * far;
            // (Any two values, some below zero: the pass must not take the one for the other.)
            [one(r.next()) - 0.3, one(r.next()) - 0.3, f32::NAN, f32::NAN]
        })
        .collect();
    let first_and_last: Vec<u32> = rows.iter().map(|r| 8 * r + 5).collect();
    let mut picture = vec![f32::NAN.to_bits(); 85];
    picture[0x150 / 4] = (8.0 * size[0] as f32 + 3.0).to_bits();
    let direct = vec![words(&first_and_last), words(&picture)];
    let mut views = vec![(10, View::Texture(size, map)), (18, View::Constants(first_and_last)), (19, View::Constants(picture))];
    // The table's entries 1 to 7: the disc's values, their third halving, the map's second and
    // first, its third, and the disc's second and first.
    for (entry, level) in [(1, 0), (2, 3), (3, 2), (4, 1), (5, 3), (6, 2), (7, 1)] {
        views.push((10 + entry, View::TextureOut(size.map(|n| (n >> level).max(1) + 1))));
    }
    Case {
        views,
        lists: (0..32).chain(10..20).collect(),
        constants: direct,
        tables: vec![0, 32 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: size[0].div_ceil(8),
        groups_y: (rows[1] + 1 - rows[0]).div_ceil(8),
        groups_z: 1,
    }
}

#[test]
fn a_disc_around_each_texel_is_searched() {
    for hash in ["10efcf59eb60cca7", "3a56bc8c4389a473"] {
        compare(hash);
    }
}

fn compare(hash: &str) {
    let Some((translation, native)) = pair(hash) else { return };
    let mut rig = Rig::new();
    let sizes = [([8, 8], [0, 7]), ([64, 48], [0, 47]), ([37, 29], [0, 28]), ([64, 64], [16, 47]), ([214, 120], [0, 119])];
    for (k, (size, rows)) in sizes.into_iter().enumerate() {
        for few in [1, 40, 900] {
            rig.displaced = k % 2 == 1;
            let case = case(size, rows, few, 301 + k as u64);
            let theirs = rig.run(&translation, &translation.dxil, &case).written;
            assert!(theirs.iter().all(|level| level.iter().any(|&w| w != 0)), "{hash}, {size:?}: nothing written");
            for (form, native) in native.forms() {
                let ours = rig.run(&translation, native, &case).written;
                for (output, (theirs, ours)) in theirs.iter().zip(&ours).enumerate() {
                    let apart = theirs.iter().zip(ours).position(|(a, b)| a != b);
                    assert_eq!(apart, None, "{hash} {form}: {size:?}, one in {few}: output {output}");
                }
            }
        }
    }
    rig.displaced = false;
    // The map of a picture of 1712 x 960.
    timed(&mut rig, hash, &translation, &native, &case([214, 120], [0, 119], 40, 1));
}
