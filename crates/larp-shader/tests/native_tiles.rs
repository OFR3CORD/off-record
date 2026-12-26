//! CS_AlphaTransmissionDepthTileGenerationMip1 (5c6224a6bc3a4066), the largest depth of each
//! tile of 16 x 16 texels: the replacement against the translation on the card, to the bit.
//! Needs the folders [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_tiles -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed};

const HASH: &str = "5c6224a6bc3a4066";

/// `blind`: whether every fifth tile holds no number at all.
fn case([width, height]: [u32; 2], seed: u64, blind: bool) -> (Case, Vec<f32>) {
    let mut r = Xorshift(seed);
    let depth: Vec<f32> = (0..width * height)
        .map(|i| match r.next() % 64 {
            _ if blind && (i % width / 16 + i / width / 16) % 5 == 0 => f32::NAN,
            0 => f32::NAN,
            1 => f32::NEG_INFINITY,
            2 => -0.0,
            3 => -((r.next() >> 8) as f32),
            _ => (r.next() >> 8) as f32 / 2f32.powi(24),
        })
        .collect();
    let tiles = [width.div_ceil(16), height.div_ceil(16)];
    let case = Case {
        views: vec![
            (10, View::Texture([width, height], depth.iter().map(|&d| [d, 7.0, 8.0, 9.0]).collect())),
            // (A row and a column more than the pass writes.)
            (11, View::TextureOut([tiles[0] + 1, tiles[1] + 1])),
        ],
        lists: vec![10, 11, 0, 0],
        constants: Vec::new(),
        tables: vec![0; 4],
        root_constants: Vec::new(),
        group_base: 0,
        groups: tiles[0],
        groups_y: tiles[1],
        groups_z: 1,
    };
    // The largest of each tile's texels inside the texture, and of the zeros a load outside it
    // gives; not a number is no depth.
    let at = |x: u32, y: u32| if x < width && y < height { depth[(y * width + x) as usize] } else { 0.0 };
    let largest = (0..tiles[1])
        .flat_map(|ty| (0..tiles[0]).map(move |tx| (tx, ty)))
        .map(|(tx, ty)| (0..256).map(|i| at(16 * tx + i % 16, 16 * ty + i / 16)).fold(f32::NAN, f32::max))
        .collect();
    (case, largest)
}

#[test]
fn a_tile_holds_its_largest_depth() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    for (k, size) in [[16, 16], [1, 1], [33, 47], [640, 360], [1707, 960]].into_iter().enumerate() {
        let (case, right) = case(size, 31 + k as u64, k % 2 == 1);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            assert_eq!(theirs, ours, "{form}, {size:?}");
            let row = case.groups as usize + 1;
            for (i, right) in right.iter().enumerate() {
                let at = 4 * (i / (row - 1) * row + i % (row - 1));
                let got = f32::from_bits(ours[0][at]);
                assert!(got == *right || got.is_nan() && right.is_nan(), "{size:?}: tile {i}: {got} and {right}");
            }
        }
        if k == 4 {
            timed(&mut rig, HASH, &translation, &native, &case);
        }
    }
}
