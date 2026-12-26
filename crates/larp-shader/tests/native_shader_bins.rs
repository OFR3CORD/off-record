//! CS_GenerateShaderBinOffsets (8dd8d739047fe557): the replacement against the translation on
//! the card. Needs the folders [`pair_rig`] names.
//!
//! `cargo test --release -p larp-shader --features host --test native_shader_bins -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed};

const HASH: &str = "8dd8d739047fe557";
const UNWRITTEN: u32 = 0xdead_beef;
const RECORD_DWORDS: usize = 116 / 4;
/// Heap slots.
const RECORDS: u32 = 10;
const RAYS: [u32; 2] = [11, 12];
const TOTALS: u32 = 13;
const FIRSTS: [u32; 2] = [14, 15];
const ARGS: [u32; 2] = [16, 17];
const LISTS: [u32; 2] = [18, 19];

struct Bins {
    rays: [Vec<u32>; 2],
    class: Vec<u32>,
    classes: u32,
    group_rays: u32,
    two_sets: bool,
    /// The totals before the pass, and the first group it runs.
    before: [u32; 2],
    group_base: u32,
}

impl Bins {
    fn new(bins: u32, classes: u32, two_sets: bool, group_base: u32, seed: u64) -> Bins {
        let mut r = Xorshift(seed);
        let mut some = |empty: u32| -> Vec<u32> {
            (0..bins).map(|_| if r.next() % 100 < empty { 0 } else { 1 + r.next() % 5000 }).collect()
        };
        let rays = [some(60), some(85)];
        let class = (0..bins)
            .map(|b| match bins - b {
                1 => classes - 1,
                2 => classes - 2,
                _ => r.next() % classes,
            })
            .collect();
        let before = [r.next() % 1000, r.next() % 1000];
        Bins { rays, class, classes, group_rays: 1 + r.next() % 64, two_sets, before, group_base }
    }

    fn bins(&self) -> u32 {
        self.class.len() as u32
    }

    fn case(&self) -> Case {
        let bins = self.bins();
        let mut r = Xorshift(0x5eed);
        // (The last two bins' records name another class than theirs: the pass must not read it.)
        let mut records: Vec<u32> = (0..bins as usize * RECORD_DWORDS).map(|_| r.next()).collect();
        for (b, &class) in self.class.iter().enumerate() {
            let said = if bins - b as u32 <= 2 { 0 } else { class };
            records[b * RECORD_DWORDS] = said << 22 | r.next() & 0x3f_ffff;
        }
        let args = vec![0; 8 * self.classes as usize + 16];
        let list = self.classes * bins + 64;
        let mut lists = vec![0; 80];
        lists[0x480 / 32] = RECORDS;
        lists[64..73].copy_from_slice(&[
            RAYS[1], RAYS[0], TOTALS, LISTS[1], ARGS[0], FIRSTS[1], ARGS[1], FIRSTS[0], LISTS[0],
        ]);
        Case {
            views: vec![
                (RECORDS, View::RawRead(records)),
                (RAYS[0], View::Read(self.rays[0].clone())),
                (RAYS[1], View::Read(self.rays[1].clone())),
                (TOTALS, View::Raw([&self.before[..], &[UNWRITTEN; 2]].concat())),
                (FIRSTS[0], View::Write(bins + 8, UNWRITTEN)),
                (FIRSTS[1], View::Write(bins + 8, UNWRITTEN)),
                (ARGS[0], View::Raw(args.clone())),
                (ARGS[1], View::Raw(args)),
                (LISTS[0], View::Write(list, UNWRITTEN)),
                (LISTS[1], View::Write(list, UNWRITTEN)),
            ],
            lists,
            constants: Vec::new(),
            tables: vec![0, 64 * 32],
            root_constants: vec![
                (2, 0, self.classes),
                (2, 1, self.group_rays),
                (2, 2, u32::from(self.two_sets)),
                (2, 3, bins),
            ],
            group_base: self.group_base,
            groups: bins.div_ceil(64) - self.group_base,
            groups_y: 1,
            groups_z: 1,
        }
    }

    /// Whether `w` (totals, firsts, arguments, lists) is what the console program leaves, up to
    /// the orders it leaves open: which wave takes its range of the total first, and in which
    /// order a class's bins are filed.
    fn check(&self, who: &str, w: &[Vec<u32>]) {
        let from = self.group_base * 64;
        assert_eq!(w[0][2..], [UNWRITTEN; 2], "{who}: past the totals");
        for set in 0..2 {
            let ran = set == 0 || self.two_sets;
            let (firsts, args, list) = (&w[1 + set], &w[3 + set], &w[5 + set]);
            let rays = &self.rays[set];
            let mut ranges = Vec::new();
            let mut args_right = vec![0u32; args.len()];
            let mut filed = vec![Vec::new(); self.classes as usize];
            for b in 0..firsts.len() as u32 {
                if !ran || b < from || b >= self.bins() {
                    assert_eq!(firsts[b as usize], UNWRITTEN, "{who}: set {set}, the first ray of bin {b}, not of the pass");
                    continue;
                }
                let n = rays[b as usize];
                ranges.push((firsts[b as usize], n));
                if n > 0 {
                    let class = self.class[b as usize];
                    let a = 8 * class as usize;
                    args_right[a] = args_right[a].max(n.div_ceil(self.group_rays));
                    args_right[a + 1] += 1;
                    filed[class as usize].push(b);
                }
            }
            // The bins with rays lie one after another from the total before to the total after.
            ranges.sort_unstable();
            let mut at = self.before[set];
            for &(first, n) in ranges.iter().filter(|r| r.1 > 0) {
                assert_eq!(first, at, "{who}: set {set}, a gap or an overlap");
                at += n;
            }
            assert_eq!(w[0][set], at, "{who}: the total of set {set}");
            assert!(ranges.iter().all(|r| (self.before[set]..=at).contains(&r.0)), "{who}: set {set}, an empty bin's place");
            assert_eq!(*args, args_right, "{who}: the arguments of set {set}");
            for (class, right) in filed.iter().enumerate() {
                let start = class * self.bins() as usize;
                let (mine, rest) = list[start..start + self.bins() as usize].split_at(right.len());
                let mut mine = mine.to_vec();
                mine.sort_unstable();
                assert_eq!(mine, *right, "{who}: set {set}, the bins of class {class}");
                assert!(rest.iter().all(|&x| x == UNWRITTEN), "{who}: set {set}, past class {class}'s bins");
            }
        }
    }
}

#[test]
fn shader_bins_get_their_places_and_classes() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    let mut compared = 0;
    for (k, bins) in [2, 3, 31, 32, 33, 63, 64, 65, 97, 128, 500, 1000, 2047].into_iter().enumerate() {
        for two_sets in [false, true] {
            for seed in 1..=3u64 {
                let base = if bins > 128 && seed == 3 { 1 } else { 0 };
                let b = Bins::new(bins, 2 + 7 * k as u32 % 30, two_sets, base, seed * 7919 + u64::from(bins));
                let case = b.case();
                rig.displaced = seed % 2 == 0;
                let theirs = rig.run(&translation, &translation.dxil, &case).written;
                b.check(&format!("translation, {bins} bins, seed {seed}"), &theirs);
                for (form, native) in native.forms() {
                    let ours = rig.run(&translation, native, &case).written;
                    b.check(&format!("{form}, {bins} bins, seed {seed}"), &ours);
                    // One wave: no order is open but the filing's.
                    if bins <= 32 {
                        assert_eq!(ours[..5], theirs[..5], "{form}, {bins} bins, seed {seed}");
                    }
                }
                compared += 1;
            }
        }
    }
    eprintln!("{HASH}: {compared} cases alike");
    rig.displaced = false;
    for bins in [64, 512, 2048] {
        let case = Bins::new(bins, 24, true, 0, 5).case();
        timed(&mut rig, &format!("{HASH}, {bins} bins"), &translation, &native, &case);
    }
}
