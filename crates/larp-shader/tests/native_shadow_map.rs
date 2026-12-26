//! The density shadow map's mips, CS_DensityShadowMapMips (5b2ce592c3a5dd09): the replacement
//! against the translation on the card, to the bit. Needs the folders [`pair_rig`] names.
//!
//! The console's samples take their mip from the neighbouring lanes, the replacements' from the
//! step between pixels: the map here has mips of its own, no two alike, and is read at its size
//! and at a half and a fourth of it.
//!
//! `cargo test --release -p larp-shader --features host --test native_shadow_map -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};

/// A square map of this size with all its mips, unrelated noise in each.
fn map(size: u32, seed: u64) -> View {
    let mut r = Xorshift(seed);
    let levels = (0..=size.ilog2())
        .map(|level| (0..(size >> level).pow(2)).map(|_| std::array::from_fn(|_| (r.next() >> 8) as f32 / 2f32.powi(21))).collect())
        .collect();
    View::Mips([size; 2], levels)
}

/// A pass over `size` texels from the map, its results at the table entries `places` (of 32
/// bytes), each half as large as the one before. `constants`: (byte, value).
fn case(map: View, size: u32, places: &[usize], constants: &[(usize, f32)]) -> Case {
    let mut fog = vec![f32::NAN.to_bits(); 2960 / 4];
    for &(at, value) in constants {
        fog[at / 4] = value.to_bits();
    }
    let mut lists = vec![0u32; 128 + 8];
    lists[101] = 20;
    lists[128] = 10;
    let direct = vec![words(&fog)];
    let mut views = vec![(10, map), (20, View::Constants(fog))];
    for (level, &place) in places.iter().enumerate() {
        views.push((11 + level as u32, View::TextureOut([size >> level; 2])));
        lists[128 + place] = 11 + level as u32;
    }
    Case {
        views,
        lists,
        constants: direct,
        tables: vec![0, 128 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: size / 8,
        groups_y: size / 8,
        groups_z: 1,
    }
}

fn compare(hash: &str, places: &[usize], constants: impl Fn(u32) -> Vec<(usize, f32)>) {
    let Some((translation, native)) = pair(hash) else { return };
    let mut rig = Rig::new();
    for (k, (map_size, size)) in [(64, 64), (128, 64), (256, 64), (64, 32)].into_iter().enumerate() {
        rig.displaced = k % 2 == 1;
        let case = case(map(map_size, 61 + k as u64), size, places, &constants(size));
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        assert!(theirs[0].iter().any(|&w| w != 0), "nothing written");
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            for (level, (theirs, ours)) in theirs.iter().zip(&ours).enumerate() {
                let apart = theirs.iter().zip(ours).position(|(a, b)| a != b);
                assert_eq!(apart, None, "{hash} {form}: map of {map_size} at {size}: level {level}, {:?} and {:?}",
                    apart.map(|i| f32::from_bits(theirs[i])), apart.map(|i| f32::from_bits(ours[i])));
            }
        }
    }
    rig.displaced = false;
    let case = case(map(1024, 9), 1024, places, &constants(1024));
    timed(&mut rig, hash, &translation, &native, &case);
}

#[test]
fn the_shadow_map_gets_its_mips() {
    compare("5b2ce592c3a5dd09", &[1, 4, 2, 3], |size| vec![(0x53c, 0.5 / size as f32)]);
}
