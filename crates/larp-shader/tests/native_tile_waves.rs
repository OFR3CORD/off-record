//! Passes that look at a tile's pixels together, whose 64 lanes are two waves in the translation:
//! CS_CombineFacingCountWithConstantNearPlaneCount (b233a46eb9e0afed) and CS_ProjDecalClassify
//! (0e90505eff274aa4), the replacements against the translations on the card. Needs the folders
//! [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_tile_waves -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};
use std::collections::BTreeSet;

/// The bytes of a constant view with these dwords at these places.
fn constants(dwords: usize, at: &[(usize, u32)]) -> Vec<u32> {
    let mut k = vec![f32::NAN.to_bits(); dwords];
    for &(byte, value) in at {
        k[byte / 4] = value;
    }
    k
}

fn assert_alike(theirs: &[Vec<u32>], ours: &[Vec<u32>], what: &str) {
    for (output, (theirs, ours)) in theirs.iter().zip(ours).enumerate() {
        let apart = theirs.iter().zip(ours).position(|(a, b)| a != b);
        let shown = apart.map(|i| (i, f32::from_bits(theirs[i]), f32::from_bits(ours[i])));
        assert_eq!(shown, None, "{what}: output {output}");
    }
}

/// Two counts a pixel, alike in most.
fn facing_case(tiles: [u32; 2], first: [u32; 2], seed: u64) -> Case {
    let mut r = Xorshift(seed);
    let size = [0, 1].map(|i| 16 * (tiles[i] + first[i]) - 5);
    let counts = (0..size[0] * size[1])
        .map(|_| {
            let one = r.next() % 5;
            one << 16 | if r.next() % 3 == 0 { r.next() % 5 } else { one }
        })
        .collect();
    let k = constants(4, &[(0, first[0]), (4, first[1])]);
    let out = [16 * (tiles[0] + first[0]) + 3, tiles[1] + first[1] + 2];
    let before = vec![0xabcd_1234; (out[0] * out[1]) as usize];
    Case {
        views: vec![
            (11, View::Whole(4, size, counts)),
            (12, View::WholeOut(4, out, before.clone())),
            (13, View::WholeOut(4, out, before)),
            (14, View::Constants(k.clone())),
        ],
        lists: (10..18).collect(),
        constants: vec![words(&k)],
        tables: vec![0; 4],
        root_constants: Vec::new(),
        group_base: 0,
        groups: tiles[0],
        groups_y: tiles[1],
        groups_z: 1,
    }
}

#[test]
fn a_column_s_uneven_pixels_are_bits() {
    const HASH: &str = "b233a46eb9e0afed";
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    for (k, (tiles, first)) in [([1, 1], [0, 0]), ([5, 3], [2, 1]), ([107, 60], [0, 0])].into_iter().enumerate() {
        rig.displaced = k == 1;
        let case = facing_case(tiles, first, 5 + k as u64);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        assert!(theirs[1].iter().any(|&w| w != 0 && w != 0xabcd_1234), "{tiles:?}: nothing uneven");
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            assert_alike(&theirs, &ours, &format!("{form}, {tiles:?}"));
        }
    }
    rig.displaced = false;
    timed(&mut rig, HASH, &translation, &native, &facing_case([107, 60], [0, 0], 1));
}

const SHADERS: u32 = 12;
const MATERIALS: u32 = 40;
const DECALS: u32 = 30;
const SHADER_BITS: u32 = 0x3f << 5;
const KIND_BITS: u32 = 0x7 << 17;

/// What the tiles of a picture hold: the tiles whose drawn pixels all need the same, and the
/// others with any, each as the pass writes it; and the first where each half needs one thing
/// but not the same.
struct Tiles {
    alike: BTreeSet<u32>,
    mixed: BTreeSet<u32>,
    halves: BTreeSet<u32>,
}

/// A picture with decals on every `rare`th tile, most of one kind a tile or half a tile.
fn decal_case(size: [u32; 2], rare: u32, seed: u64) -> (Case, Tiles) {
    let mut r = Xorshift(seed);
    let tiles = size.map(|n| n.div_ceil(8));
    let mut things = vec![0u32; (2 * size[0] * size[1]) as usize];
    let flags: Vec<u32> = (0..MATERIALS * 3).map(|_| r.next() & !SHADER_BITS | (r.next() % (SHADERS + 60) % 64) << 5).collect();
    let decals: Vec<u32> = (0..DECALS * 12).map(|_| r.next() & 0xffff_0000 | r.next() % SHADERS).collect();
    let places: Vec<u32> = (0..SHADERS * 2).map(|_| if r.next() % 6 == 0 { u32::MAX } else { r.next() % 0x8000 }).collect();
    let need = |thing: u32| {
        let decal = decals[((thing >> 16) * 12 + 8) as usize] & 0xffff;
        let flag = flags[(((thing & 0xffff) - 1) * 3 + 2) as usize];
        let place = places[(decal * 2) as usize];
        let shader = (flag & SHADER_BITS) >> 5;
        (decal != 0 && place != u32::MAX && shader < 64).then_some(shader << 16 | place | ((flag & KIND_BITS) >> 17) << 24)
    };
    let mut found = Tiles { alike: BTreeSet::new(), mixed: BTreeSet::new(), halves: BTreeSet::new() };
    for (ty, tx) in (0..tiles[1]).flat_map(|ty| (0..tiles[0]).map(move |tx| (ty, tx))) {
        let kind = if r.next() % rare == 0 { r.next() % 5 } else { 9 };
        let thing = |r: &mut Xorshift| (r.next() % DECALS) << 16 | (1 + r.next() % MATERIALS);
        let (upper, lower) = (thing(&mut r), thing(&mut r));
        let mut halves = [BTreeSet::new(), BTreeSet::new()];
        for (y, x) in (0..8).flat_map(|y| (0..8).map(move |x| (y, x))) {
            let (px, py) = (8 * tx + x, 8 * ty + y);
            let this = match kind {
                0 => upper,
                1 => [upper, lower][(y / 4) as usize],
                2 if r.next() % 2 == 0 => upper,
                3 => thing(&mut r),
                4 => [upper, lower][(x / 4) as usize],
                _ => 0,
            };
            if px >= size[0] || py >= size[1] {
                continue;
            }
            things[(2 * (py * size[0] + px) + 1) as usize] = this;
            things[(2 * (py * size[0] + px)) as usize] = r.next();
            if this != 0
                && let Some(need) = need(this)
            {
                halves[(y / 4) as usize].insert(need);
            }
        }
        let all = &halves[0] | &halves[1];
        let tile = tx | ty << 16;
        match all.len() {
            0 => {}
            1 => _ = found.alike.insert(tile),
            _ => _ = found.mixed.insert(tile),
        }
        if all.len() == 2 && halves.iter().all(|h| h.len() == 1) {
            found.halves.insert(tile);
        }
    }
    let k = constants(6, &[(0, size[0]), (4, size[1]), (8, tiles[0]), (12, tiles[1]), (16, SHADER_BITS), (20, KIND_BITS)]);
    let mut lists = vec![0; 144];
    for (entry, slot) in [(30, 20), (43, 21), (108, 22), (129, 11), (130, 12), (131, 13), (132, 14), (133, 15)] {
        lists[entry] = slot;
    }
    let case = Case {
        views: vec![
            (20, View::RawRead(places)),
            (21, View::RawRead(decals)),
            (22, View::Raw(flags)),
            (11, View::Whole(8, size, things)),
            (12, View::Raw(vec![u32::MAX; (tiles[0] * tiles[1]) as usize])),
            (13, View::Raw(vec![0; 16])),
            (14, View::Raw(vec![0; 16])),
            (15, View::Constants(k.clone())),
        ],
        lists,
        constants: vec![words(&k)],
        tables: vec![0, 128 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: tiles[0],
        groups_y: tiles[1],
        groups_z: 1,
    };
    (case, found)
}

/// The tiles listed from the front and from the end, by the counts beside them.
fn listed(written: &[Vec<u32>]) -> [BTreeSet<u32>; 2] {
    let (list, count) = (&written[1], &written[2]);
    assert_eq!(count, &written[3], "the two counts");
    let (front, back) = (count[0] as usize, count[8] as usize);
    let sets = [&list[..front], &list[list.len() - back..]].map(|l| l.iter().copied().collect::<BTreeSet<u32>>());
    assert_eq!([sets[0].len(), sets[1].len()], [front, back], "a tile listed twice");
    assert!(list[front..list.len() - back].iter().all(|&w| w == u32::MAX), "written between the lists");
    sets
}

#[test]
fn a_tile_of_one_decal_shader_is_told_from_others() {
    const HASH: &str = "0e90505eff274aa4";
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    let mut halves = 0;
    for (k, (size, rare)) in [([8, 8], 1), ([64, 48], 1), ([101, 77], 2), ([1712, 960], 5)].into_iter().enumerate() {
        rig.displaced = k % 2 == 1;
        let (case, right) = decal_case(size, rare, 60 + k as u64);
        for (form, native) in native.forms() {
            let ours = listed(&rig.run(&translation, native, &case).written);
            assert!(ours[0] == right.alike, "{form}, {size:?}: tiles of one shader");
            assert!(ours[1] == right.mixed, "{form}, {size:?}: tiles of several");
        }
        // The translation: with `LARP_WAVE_FIRSTS=0` each half of a tile goes by its own first
        // pixel, and a tile whose halves need one thing each passes for one of a single shader.
        let theirs = listed(&rig.run(&translation, &translation.dxil, &case).written);
        let halves_apart = std::env::var("LARP_WAVE_FIRSTS").is_ok_and(|v| v.trim() == "0");
        let expected = if halves_apart {
            [&right.alike | &right.halves, &right.mixed - &right.halves]
        } else {
            [right.alike.clone(), right.mixed.clone()]
        };
        assert!(theirs[0] == expected[0] && theirs[1] == expected[1], "{size:?}: the translation");
        halves += right.halves.len();
    }
    assert!(halves > 0, "no tile of two shaders, one a half");
    println!("{HASH}: {halves} tiles of two shaders, one a half");
    rig.displaced = false;
    timed(&mut rig, HASH, &translation, &native, &decal_case([1712, 960], 20, 1).0);
}

/// CS_EntityFireClassify, the same sort for burning objects, has no replacement and no case here:
/// its translation is made, runs in waves of 32 lanes, holds the DXIL rules, and is another one
/// than with `LARP_WAVE_FIRSTS=0` (the halves meet at its first-lane reads).
/// `LARP_PAIR_SAVE` names a folder to keep it in.
#[test]
fn the_fire_sort_translates_too() {
    use larp_shader::emit;
    let Some(console) = std::env::var_os("LARP_PAIR_CONSOLE") else { return };
    let path = std::path::Path::new(&console).join("41aa4d3d51094531.compute.cdxil");
    let Ok(container) = std::fs::read(&path) else {
        eprintln!("{}: not there, not checked", path.display());
        return;
    };
    emit::set_host_max_wave(32);
    emit::set_host_nvidia(true);
    let mut made = emit::translate(&container).expect("the program translates").dxil;
    let mut validator = emit::validator::Validator::load(emit::validator::Validator::default_path().as_deref()).expect("dxil.dll");
    validator.validate(&mut made).expect("valid DXIL");
    println!("41aa4d3d51094531: {} bytes", made.len());
    if let Some(to) = std::env::var_os("LARP_PAIR_SAVE") {
        let switch = std::env::var("LARP_WAVE_FIRSTS").unwrap_or_default();
        std::fs::write(std::path::Path::new(&to).join(format!("41aa4d3d51094531-{switch}.dxil")), &made).expect("saved");
    }
}
