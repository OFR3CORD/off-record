//! CS_WorldSpaceFogVolumeClusters (7ddd1b511732d145), which volumes of fog touch the cells of a
//! grid: the replacement against the translation on the card, to the bit. Needs the folders
//! [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_fog_volumes -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed};

const HASH: &str = "7ddd1b511732d145";
/// The grid's elements of 16 bytes among the frame's constants, and the first volume's.
const GRID: usize = 1442;
const VOLUMES: usize = 1443;
const LENGTH: f32 = 200.0;

/// `groups` of 4 x 4 x 4 cells and `count` volumes, one in `boxes` of them no box.
fn case(groups: [u32; 3], count: u32, boxes: u32, seed: u64) -> Case {
    let mut r = Xorshift(seed);
    let mut one = move || (r.next() >> 8) as f32 / 2f32.powi(24);
    let mut between = |a: f32, b: f32| a + (b - a) * one();
    let cells = 4 * groups[0];
    let mut frame = vec![f32::NAN; 4 * (VOLUMES + 9 * 80 + 9)];
    frame[4 * GRID..4 * GRID + 3].copy_from_slice(&[cells as f32, LENGTH, count as f32]);
    let mut shapes = vec![f32::NAN; 34 * 80];
    for v in 0..count as usize {
        let at = 4 * (VOLUMES + 9 * v);
        let center = [0; 3].map(|_| between(-0.5, 0.5) * LENGTH);
        // Three axes at right angles, turned at random.
        let (a, b) = (between(0.0, 6.28), between(-1.5, 1.5));
        let axes = [[a.cos() * b.cos(), a.sin() * b.cos(), b.sin()], [-a.sin(), a.cos(), 0.0], [-a.cos() * b.sin(), -a.sin() * b.sin(), b.cos()]];
        let half = [0; 3].map(|_| between(2.0, 60.0));
        frame[at..at + 3].copy_from_slice(&center);
        let is_box = v as u32 % boxes != boxes - 1;
        frame[at + 7] = f32::from_bits(if is_box { 0xabcd_0004 } else { 0xabcd_0003 });
        if is_box {
            let shape = &mut shapes[34 * v..34 * v + 34];
            shape[..3].copy_from_slice(&center);
            for i in 0..3 {
                // (The two axes are of any length, and one volume's of none.)
                let long = between(0.5, 3.0);
                shape[4 + i] = if v == 5 { 0.0 } else { axes[0][i] * long };
                shape[8 + i] = axes[1][i] * long;
                for k in 0..3 {
                    shape[12 + 4 * i + k] = [axes[0][k] * half[0], axes[1][k] * half[1], axes[2][k] * half[2]][i];
                }
                shape[12 + 4 * i + 3] = center[i];
                shape[24 + i] = between(-0.2, 0.2);
            }
            shape[27] = between(-0.3, 0.3);
        } else {
            for i in 0..3 {
                let row = 4 * (VOLUMES + 9 * v + 5 + i);
                for k in 0..3 {
                    frame[row + k] = axes[k][i] / half[k];
                }
                frame[row + 3] = between(1.0, 9.0);
            }
            let shape = 4 * (VOLUMES + 9 * v + 8);
            let bend = if v % 3 == 0 { 0.0 } else { between(-0.4, 0.4) };
            frame[shape..shape + 4].copy_from_slice(&[between(-0.3, 0.3), between(-0.3, 0.3), bend, between(-0.3, 0.3)]);
        }
    }
    let bits = |v: Vec<f32>| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
    let size = [4 * groups[0], 4 * groups[1], 8 * groups[2] + 2];
    let mut lists = vec![0; 136];
    (lists[100], lists[128], lists[129]) = (10, 11, 12);
    Case {
        views: vec![
            (10, View::Constants(bits(frame))),
            (11, View::RawRead(bits(shapes))),
            (12, View::VolumeOut(4, size, vec![0xabcd_1234; (size[0] * size[1] * size[2]) as usize])),
        ],
        lists,
        constants: Vec::new(),
        tables: vec![0, 128 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: groups[0],
        groups_y: groups[1],
        groups_z: groups[2],
    }
}

#[test]
fn each_cell_has_the_volumes_that_touch_it() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    for (k, (groups, count, boxes)) in
        [([4, 4, 2], 0, 2), ([4, 4, 4], 1, 2), ([8, 8, 4], 9, 3), ([8, 8, 8], 64, 2), ([6, 5, 3], 70, 4), ([8, 8, 4], 40, 1000)].into_iter().enumerate()
    {
        rig.displaced = k % 2 == 1;
        let case = case(groups, count, boxes, 71 + k as u64);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        let touched = theirs[0].iter().filter(|&&w| w != 0 && w != 0xabcd_1234).count();
        assert!(count < 9 || touched > 0, "{count} volumes: none touched");
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            let apart = theirs[0].iter().zip(&ours[0]).position(|(a, b)| a != b);
            let shown = apart.map(|i| (i, format!("{:x} and {:x}", theirs[0][i], ours[0][i])));
            assert_eq!(shown, None, "{form}: {groups:?}, {count} volumes");
        }
        println!("{HASH}: {groups:?} groups, {count} volumes: alike, {touched} of {} words touched", theirs[0].len());
    }
    rig.displaced = false;
    for count in [2, 12, 40] {
        timed(&mut rig, &format!("{HASH}, {count} volumes"), &translation, &native, &case([16, 16, 8], count, 4, 1));
    }
}
