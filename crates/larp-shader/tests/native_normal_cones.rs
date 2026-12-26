//! CS_GenerateNormalConesFirstPass (78002af174ef11fc), the replacement against the translation on
//! the card: the cone of a tile's normals, over pictures with every material number and tiles of
//! one surface, of several and of none. Needs the folders [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_normal_cones -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed};

const HASH: &str = "78002af174ef11fc";

/// A picture of `size`: of its tiles' materials each pixel's differs with one in `mixed`.
fn case(size: [u32; 2], mixed: u32, seed: u64) -> Case {
    let mut r = Xorshift(seed);
    let tiles = size.map(|n| n.div_ceil(8));
    let pixels = (size[0] * size[1]) as usize;
    let byte = |x: u32| (x & 0xff) as f32 / 255.0;
    let of_tiles: Vec<[u32; 4]> = (0..tiles[0] * tiles[1]).map(|_| [r.next(), r.next(), r.next(), r.next()]).collect();
    let mut pictures: [Vec<[f32; 4]>; 5] = std::array::from_fn(|_| Vec::with_capacity(pixels));
    let mut kinds = Vec::with_capacity(pixels);
    for (y, x) in (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (y, x))) {
        let [normal, second, material, tile] = of_tiles[(y / 8 * tiles[0] + x / 8) as usize];
        let one = |r: &mut Xorshift, of_tile: u32, spread: u32| {
            if tile % 3 == 0 { r.next() } else { of_tile ^ (r.next() % spread) }
        };
        let n = one(&mut r, normal, 1 << 5);
        pictures[0].push([0.5, byte(n), byte(n >> 8), byte(n >> 16)]);
        let n = one(&mut r, second, 1 << 4);
        // (how much the first normal counts: all of it for half the pixels)
        let share = if r.next() % 2 == 0 { 1.0 } else { byte(r.next()) };
        pictures[1].push([byte(n), byte(n >> 8), byte(n >> 16), share]);
        let m = if r.next() % mixed == 0 { r.next() } else { material };
        pictures[2].push([0.25, 0.25, 0.25, byte(m % 32 | r.next() << 5)]);
        // (no strength, some in the lower half of the byte, or more)
        for k in [3, 4] {
            let strength = [0, r.next() % 16, r.next()][(r.next() % 3) as usize];
            pictures[k].push([0.75, 0.75, 0.75, byte(strength)]);
        }
        let nowhere = tile >> 8 & 7 == 0 || r.next() % 9 == 0;
        kinds.push(r.next() << 3 & 0xf8 | if nowhere { 7 } else { r.next() % 7 });
    }
    let mut lists = vec![0; 162];
    for (entry, slot) in [(146, 11), (109, 12), (73, 13), (94, 14), (158, 15), (54, 16), (161, 17)] {
        lists[entry] = slot;
    }
    let [a, b, c, d, e] = pictures;
    Case {
        views: vec![
            (11, View::Texture(size, a)),
            (12, View::Texture(size, b)),
            (13, View::Texture(size, c)),
            (14, View::Texture(size, d)),
            (15, View::Texture(size, e)),
            (16, View::Whole(1, size, kinds)),
            (17, View::TextureOut(tiles)),
        ],
        lists,
        constants: Vec::new(),
        // (table 1 begins at the 160th entry)
        tables: vec![0, 160 * 32],
        root_constants: vec![(2, 0, 0), (2, 1, 0), (2, 2, 0)],
        group_base: 0,
        groups: tiles[0],
        groups_y: tiles[1],
        groups_z: 1,
    }
}

#[test]
fn the_cones_are_the_same() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    let mut seen = [0usize; 3];
    for (k, (size, mixed)) in [([64, 64], 1), ([256, 256], 1000), ([101, 77], 40), ([512, 256], 200)].into_iter().enumerate() {
        let case = case(size, mixed, 70 + k as u64);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            for (i, (a, b)) in ours[0].chunks(4).zip(theirs[0].chunks(4)).enumerate() {
                assert_eq!(a, b, "{form}, {size:?}: tile {i} of {}", size[0].div_ceil(8));
            }
        }
        for tile in theirs[0].chunks(4) {
            let nothing = tile[..3].iter().all(|&x| x == 0);
            seen[if nothing { 0 } else if tile[3] == 1f32.to_bits() { 1 } else { 2 }] += 1;
        }
    }
    println!("{HASH}: tiles with no surface, of several, of one: {seen:?}");
    assert!(seen.iter().all(|&n| n > 0), "a kind of tile no case has");
    timed(&mut rig, HASH, &translation, &native, &case([1712, 960], 500, 9));
}
