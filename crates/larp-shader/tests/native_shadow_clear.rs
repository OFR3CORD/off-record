//! CS_ShadowUnifiedClearRT (eab96ed5d1684967) and CS_ShadowUnifiedClearRaster (0c028454b58543f0),
//! the replacements against the translations on the card: the shadows' targets cleared, each
//! pixel's depth to start from and a word a tile. The tiles' words are held against what the pixels say, not against the translation: that
//! one loses some of them with `LARP_EVEN_MEETINGS=0` (below). Needs the folders [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_shadow_clear -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};

/// What says which word a tile gets: the first and the second depths, and the bits of the pixels
/// to trace, if they count.
struct Tiles {
    depth: Vec<u32>,
    behind: Vec<u32>,
    list: Option<Vec<u32>>,
}

/// The words of the tiles from the depths the pixels start from: bit 16 with a pixel to trace, bit
/// 17 with one that starts from the second depth, and the greatest of those depths below.
fn words_of(tiles: &Tiles, starts: &[u32], [width, height]: [u32; 2]) -> Vec<u32> {
    let per_row = width.div_ceil(16);
    let mut found = vec![(0u32, 0f32); (per_row * height.div_ceil(16)) as usize];
    for (y, x) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
        let i = (y * width + x) as usize;
        let tile = &mut found[(y / 16 * per_row + x / 16) as usize];
        if tiles.list.as_ref().is_some_and(|l| l[i / 32] >> (i % 32) & 1 != 0) {
            tile.0 |= 1;
        }
        if starts[4 * i] == tiles.behind[i] && tiles.behind[i] != tiles.depth[i] {
            tile.0 |= 2;
            tile.1 = tile.1.max(f32::from_bits(tiles.behind[i]));
        }
    }
    found.iter().map(|&(flags, depth)| flags << 16 | ((depth * 65535.0).ceil() as u32 & 0xffff)).collect()
}

/// A picture of `size`. `second`: there is a second depth; `list`: the pixels to trace come as a
/// list; `cascades` as the program's options (0 none, 1 all four, 2 without the last), `deep`:
/// they end in depth too. `raster`: for the second of the two programs.
fn case(raster: bool, size: [u32; 2], second: bool, list: bool, cascades: u32, deep: bool, seed: u64) -> (Case, Tiles) {
    let mut r = Xorshift(seed);
    let mut between = |a: f32, b: f32| a + (b - a) * (r.next() >> 8) as f32 / (1 << 24) as f32;
    let pixels = (size[0] * size[1]) as usize;
    let tiles = size.map(|n| n.div_ceil(16));
    let depth: Vec<[f32; 4]> = (0..pixels).map(|_| [between(0.0, 0.6), 7.0, 7.0, 7.0]).collect();
    // (Nothing behind, less than the first depth, or more: a third each.)
    let behind: Vec<[f32; 4]> = depth
        .iter()
        .map(|d| [[0.0, d[0] * 0.5, d[0] + 0.3][(between(0.0, 2.999)) as usize], 7.0, 7.0, 7.0])
        .collect();
    let mut view: Vec<f32> = (0..72).map(|_| between(-1.0, 1.0)).collect();
    view[2] = 1.0; // the lens: distance = x / (y + 1 - depth)
    view[3] = 0.25;
    view[17] = size[0] as f32;
    view[19] = 1.0 / size[0] as f32;
    view[20] = 1.0 / size[1] as f32;
    let mut sun: Vec<f32> = (0..114).map(|_| f32::NAN).collect();
    for row in 0..3 {
        for k in 0..3 {
            sun[row * 4 + k] = between(-0.4, 0.4);
        }
    }
    for cascade in 0..4 {
        for k in 0..3 {
            sun[36 + cascade * 4 + k] = between(0.2, 0.7);
            sun[52 + cascade * 4 + k] = between(-0.2, 0.2) + if k == 2 { 0.5 } else { 0.0 };
        }
    }
    sun[34] = f32::from_bits(u32::from(cascades != 0));
    sun[35] = if cascades == 2 { 3.0 } else { 4.0 };
    sun[113] = f32::from_bits(u32::from(deep));
    let camera: Vec<f32> = (0..48).map(|_| between(-0.3, 0.3)).collect();
    let mut frame = vec![f32::NAN.to_bits(); 512];
    let strips = [size[0], size[1].div_ceil(16)];
    frame[225..227].copy_from_slice(&strips);
    frame[331] = if list { 0 } else { 0x3f80_0000 };
    frame[380] = r.next() % 9;
    (frame[383], frame[384]) = (r.next() % 3, r.next() % 3);
    let mut options = vec![0xffff_fffe; 58];
    options[57] = 0xabcd_0000 | u32::from(second);
    let traced: Vec<u32> = (0..pixels.div_ceil(32) + 64).map(|_| if r.next() % 3 == 0 { r.next() } else { 0 }).collect();
    let first = |v: &[[f32; 4]]| v.iter().map(|t| t[0].to_bits()).collect::<Vec<u32>>();
    let says = Tiles { depth: first(&depth), behind: first(&behind), list: list.then(|| traced.clone()) };
    // (bit 16 of the first: what the second program fills its mask with)
    let big = vec![(r.next() & 1) << 16 | 0xabcd, 3000, tiles[0], 0]; // (more counters than one clears: 3 of 100 bytes)
    let mut lists = vec![0; 144];
    for (entry, slot) in [
        (10, 20), (17, 21), (37, 22), (44, 23), (45, 24), (60, 25), (61, 26), (63, 27), (70, 28),
        (128, 11), (129, 12), (130, 13),
    ] {
        lists[entry] = slot;
    }
    let own: &[usize] = if raster { &[14, 18, 29, 30, 31] } else { &[14, 15, 16, 17, 18, 29, 30, 31] };
    for (k, &slot) in own.iter().enumerate() {
        lists[131 + k] = slot as u32;
    }
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<u32>>();
    let junk = |r: &mut Xorshift| (0..pixels).map(|_| r.next() | 1).collect::<Vec<u32>>();
    let (sun, camera) = (bits(&sun), bits(&camera));
    let targets = if raster {
        vec![(14, View::WholeOut(1, size, junk(&mut r).iter().map(|x| x & 0xff).collect()))]
    } else {
        vec![
            (14, View::WholeOut(4, size, junk(&mut r))),
            (15, View::WholeOut(1, size, junk(&mut r).iter().map(|x| x & 0xff).collect())),
            (16, View::WholeOut(4, size, junk(&mut r))),
            (17, View::WholeOut(4, size, junk(&mut r))),
        ]
    };
    let mut case = Case {
        views: vec![
            (20, View::RawRead(frame)),
            (21, View::RawRead(traced)),
            (22, View::Texture(size, depth)),
            (23, View::Whole(4, strips, (0..strips[0] * strips[1]).map(|_| r.next() & r.next()).collect())),
            (24, View::Texture(size, behind)),
            (25, View::Write(tiles[0] * tiles[1] + 6000, 0xdead)),
            (26, View::Raw(vec![0xdead; 26 * 8])),
            (27, View::WholeOut(4, size, junk(&mut r))),
            (28, View::Constants(options.clone())),
            (11, View::RawRead(bits(&view))),
            (12, View::Raw(vec![0xdead; 26 * 2])),
            (13, View::Raw(vec![0xdead; 4 * 25])),
            (29, View::Constants(sun.clone())),
            (30, View::Constants(camera.clone())),
            (31, View::Constants(big.clone())),
        ],
        lists,
        // (as the translation numbers them: the cascades, the options, the camera, the tiles)
        constants: vec![words(&sun), words(&options), words(&camera), words(&big)],
        tables: vec![0, 128 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: tiles[0],
        groups_y: tiles[1],
        groups_z: 1,
    };
    case.views.extend(targets);
    // (the last of what is read back)
    case.views.push((18, View::TextureOut(size)));
    (case, says)
}

#[test]
fn the_ray_traced_shadows_targets() {
    compare("eab96ed5d1684967", false, [(1, 8), (0, 70), (1, 9), (1, 10)]);
}

#[test]
fn the_other_shadows_targets() {
    compare("0c028454b58543f0", true, [(1, 5), (0, 70), (1, 6), (1, 7)]);
}

/// `at`: table and entry of the constant views, in the order the cases give them.
fn compare(hash: &str, raster: bool, at: [(u8, u32); 4]) {
    let Some((translation, native)) = pair(hash) else { return };
    let places: Vec<(u8, u32)> = translation.direct_constants.iter().map(|d| (d.table_param, d.entry)).collect();
    assert_eq!(places, at, "the order the cases give the constants in");
    let mut rig = Rig::new();
    let (mut seen, mut lost, mut tiles_of) = ([0usize; 4], 0, 0);
    for k in 0..24u32 {
        let size = [[32, 32], [101, 77], [256, 144]][(k % 3) as usize];
        rig.displaced = k % 2 == 1;
        let (case, says) = case(raster, size, k % 5 != 0, k % 4 != 0, (k / 3) % 3, k % 7 < 4, 900 + u64::from(k));
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        // A tile is four of the console's waves and the translation runs each as two. Those of the
        // four with a pixel that starts from the second depth pass more group barriers than the
        // others there. Without `emit::even_meetings` the group's barriers then no longer line up,
        // and a tile that has both kinds can lose what one of them found.
        let right = words_of(&says, theirs.last().expect("the depths"), size);
        let from = 2 * size[0].div_ceil(16).max(3000) as usize;
        let given = &theirs[0][from..from + right.len()];
        lost += given.iter().zip(&right).filter(|(a, b)| a != b).count();
        tiles_of += right.len();
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            assert_eq!(ours.len(), theirs.len());
            assert_eq!(&ours[0][from..from + right.len()], &right[..], "{form}, case {k} {size:?}: the tiles' words");
            assert!(ours[0].iter().filter(|&&w| w == 0xdead).count() == 6000, "{form}, case {k}: words of no tile");
            for (n, (a, b)) in ours.iter().zip(&theirs).enumerate().skip(1) {
                let differ: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
                assert!(
                    differ.is_empty(),
                    "{form}, case {k} {size:?}, output {n}: {} of {} differ, the first at {}: {:#x}, not {:#x}",
                    differ.len(),
                    a.len(),
                    differ[0],
                    a[differ[0]],
                    b[differ[0]]
                );
            }
        }
        for &word in &right {
            seen[(word >> 16 & 3) as usize] += 1;
        }
    }
    println!("{hash}: tiles with no flag, traced, second depth, both: {seen:?}");
    println!("{hash}: the translation gives {lost} of {tiles_of} tiles another word than their pixels say");
    // (with `LARP_EVEN_MEETINGS=0` it does lose some)
    let even = std::env::var("LARP_EVEN_MEETINGS").map_or(true, |v| v.trim() != "0");
    assert!(!even || lost == 0, "the translation loses tiles");
    assert!(seen.iter().all(|&n| n > 0), "a kind of tile no case has");
    rig.displaced = false;
    timed(&mut rig, hash, &translation, &native, &case(raster, [1712, 960], true, true, 1, true, 5).0);
}
