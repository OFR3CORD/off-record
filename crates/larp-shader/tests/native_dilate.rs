//! CS_DilateDenoiseInfo (03546d9c50d82518): the translation and the replacement on the card,
//! each against what the pass is to do, worked out here. Needs the folders [`pair_rig`] names.
//!
//! The flags and counts are the same to the bit. Which texel gets which place in the list and in
//! the history is open between groups on the console too: there every place is to be taken once.
//!
//! `cargo test --release -p larp-shader --features host --test native_dilate -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};

const HASH: &str = "03546d9c50d82518";
const IN_USE: u32 = 1;
const NEW: u32 = 4;
const CLOSED: u32 = 8;
const UNWRITTEN: u32 = 0xaaaa_5555;

struct Atlas {
    size: [u32; 2],
    flags: Vec<u32>,
    counts: Vec<u32>,
    probes: Vec<u32>,
    /// Eight times each probe's place, two numbers.
    places: Vec<u32>,
    history: Vec<u32>,
    /// New in the history, the last of them, three unused, texels listed.
    counters: Vec<u32>,
    /// The history's places.
    room: u32,
}

impl Atlas {
    fn new(size: [u32; 2], room: u32, seed: u64, flag: impl Fn(u32) -> u32, count: impl Fn(u32) -> u32) -> Self {
        let mut r = Xorshift(seed);
        let texels = size[0] * size[1];
        let mut some = |f: &dyn Fn(u32) -> u32| (0..texels).map(|_| f(r.next())).collect::<Vec<u32>>();
        let flags = some(&flag);
        let counts = some(&count);
        let probes = some(&|n| n % 50);
        let history = some(&|n| if n % 3 == 0 { 256 + n % 1000 } else { n % 256 });
        let places = (0..100).map(|_| r.next() % 400).collect();
        Self { size, flags, counts, probes, places, history, counters: vec![5, 2, 77, 78, 9, 79], room }
    }

    /// What texel (`x`, `y`) holds; right of and below the atlas nothing, else the nearest.
    fn at(&self, of: &[u32], x: i32, y: i32) -> u32 {
        let [w, h] = self.size.map(|n| n as i32);
        let (x, y) = (x.clamp(0, w), y.clamp(0, h));
        if x < w && y < h { of[(y * w + x) as usize] } else { 0 }
    }

    /// The list's three dwords of a texel.
    fn entry(&self, x: u32, y: u32, count: u32, probe: u32) -> [u32; 3] {
        let probe = probe as usize;
        let inside = [x.wrapping_sub(self.places[2 * probe] >> 3), y.wrapping_sub(self.places[2 * probe + 1] >> 3)];
        [x | y << 14 | count << 24, inside[0] | inside[1] << 16, 0]
    }

    fn case(&self) -> Case {
        let texels = self.size[0] * self.size[1];
        let mut lists = vec![0u32; 192 + 10];
        lists[178] = 30;
        for (entry, slot) in (10..20).enumerate() {
            lists[192 + entry] = slot;
        }
        let mut constants = vec![0x7fff_ffffu32; 22];
        constants[0x54 / 4] = self.room;
        let direct = vec![words(&constants)];
        Case {
            views: vec![
                (30, View::Constants(constants)),
                (10, View::RawRead(self.places.clone())),
                (11, View::Whole(1, self.size, self.flags.clone())),
                (12, View::Whole(1, self.size, self.counts.clone())),
                (13, View::Raw(self.counters.clone())),
                (14, View::Raw(vec![UNWRITTEN; 3 * (texels + 100) as usize])),
                (15, View::WholeOut(2, self.size, self.probes.clone())),
                (16, View::WholeOut(1, self.size, vec![0x55; texels as usize])),
                (17, View::WholeOut(4, self.size, vec![UNWRITTEN; texels as usize])),
                (18, View::WholeOut(4, self.size, self.history.clone())),
                (19, View::WholeOut(1, self.size, vec![0x55; texels as usize])),
            ],
            lists,
            constants: direct,
            tables: vec![0, 192 * 32],
            root_constants: Vec::new(),
            group_base: 0,
            groups: self.size[0].div_ceil(8),
            groups_y: self.size[1].div_ceil(8),
            groups_z: 1,
        }
    }

    /// Panics unless `written` is what the pass makes of the atlas. How many texels it lists.
    fn check(&self, who: &str, written: &[Vec<u32>]) -> usize {
        let [counters, list, probes, counts_out, history_copy, history, flags_out] = written else { panic!("{who}: seven outputs") };
        assert_eq!(probes, &self.probes, "{who}: the probes are only read");
        // (The groups reach past an atlas that is no multiple of 8 texels: those texels hold
        // nothing, but take places like any other.)
        let [w, h] = self.size;
        let mut unseen = 0;
        let mut listed = std::collections::BTreeMap::new();
        let mut asking = 0;
        let mut placed = Vec::new();
        for (x, y) in (0..h.next_multiple_of(8)).flat_map(|y| (0..w.next_multiple_of(8)).map(move |x| (x, y))) {
            let inside_atlas = x < w && y < h;
            let i = (y * w + x) as usize;
            let own = self.at(&self.flags, x as i32, y as i32);
            let (mut flags, mut count) = (CLOSED, 0);
            let mut new = false;
            if own & CLOSED == 0 {
                let (mut all, mut sum) = (own, 0);
                for (dx, dy) in (-1i32..=1).flat_map(|dy| (-1i32..=1).map(move |dx| (dx, dy))) {
                    let near = self.at(&self.flags, x as i32 + dx, y as i32 + dy);
                    all |= if near & CLOSED == 0 { near } else { 0 };
                    let weight = (2 - dx.abs()) * (2 - dy.abs());
                    sum += weight as u32 * self.at(&self.counts, x as i32 + dx, y as i32 + dy);
                }
                let most = (self.at(&self.counts, x as i32, y as i32).min(8) as f32).max(sum as f32 / 16.0);
                flags = if most < 1.5 { all & !IN_USE } else { all };
                count = (most + 0.5) as u32;
                new = flags & IN_USE != 0 && own & IN_USE == 0;
            }
            if !inside_atlas {
                if new {
                    listed.insert(self.entry(x, y, count, 0), 0);
                    asking += 1;
                    unseen += 1;
                }
                continue;
            }
            assert_eq!(counts_out[i], count, "{who}: the count of texel {x}, {y}");
            let mut place = self.history[i];
            if new {
                listed.insert(self.entry(x, y, count, self.probes[i]), 0);
                if place < 256 {
                    asking += 1;
                    if flags_out[i] & NEW != flags & NEW || history[i] != place {
                        place = history[i];
                        flags |= NEW;
                        placed.push(place.checked_sub(256).unwrap_or_else(|| panic!("{who}: texel {x}, {y} at place {place}")));
                        assert_eq!(history_copy[i], place, "{who}: the copy of texel {x}, {y}'s place");
                    }
                }
            }
            if place == self.history[i] {
                assert_eq!(history_copy[i], UNWRITTEN, "{who}: texel {x}, {y} got no place");
            }
            assert_eq!(history[i], place, "{who}: the place of texel {x}, {y}");
            assert_eq!(flags_out[i], flags & 0xff, "{who}: the flags of texel {x}, {y}");
        }
        placed.sort_unstable();
        let had = self.counters[0];
        let places: Vec<u32> = (had..self.room.min(had + asking).max(had)).collect();
        assert!(placed.windows(2).all(|p| p[0] < p[1]), "{who}: a place of the history twice");
        assert!(placed.iter().all(|p| places.contains(p)), "{who}: a place the history has not");
        assert!(places.len() - placed.len() <= unseen, "{who}: {} places of {} taken", placed.len(), places.len());
        let from = 3 * self.counters[4] as usize;
        let mut entries: Vec<[u32; 3]> = list[from..][..3 * listed.len()].chunks(3).map(|e| [e[0], e[1], e[2]]).collect();
        entries.sort_unstable();
        assert_eq!(entries, listed.keys().copied().collect::<Vec<_>>(), "{who}: the list");
        assert!(list[..from].iter().chain(&list[from + 3 * listed.len()..]).all(|&w| w == UNWRITTEN), "{who}: around the list");
        let mut want = self.counters.clone();
        want[0] += asking;
        want[1] = places.last().map_or(want[1], |&p| p.max(want[1]));
        want[4] += listed.len() as u32;
        assert_eq!(counters, &want, "{who}: the counters");
        listed.len()
    }
}

#[test]
fn flags_and_counts_reach_their_neighbours() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    let (mut listed, mut cases) = (0, 0);
    for (k, size) in [[8, 8], [40, 24], [64, 64], [37, 21], [136, 16]].into_iter().enumerate() {
        for (room, open) in [(1 << 20, 2), (40, 6), (3, 20)] {
            // Any flags, one in `open` closed; counts about the one that decides.
            let flag = |n: u32| (n >> 8 & 0xf6) | u32::from(n % 7 == 0) | if n % open == 0 { CLOSED } else { 0 };
            let atlas = Atlas::new(size, room, 201 + cases + k as u64, flag, |n| if n % 4 == 0 { n >> 8 & 0xff } else { n >> 8 & 3 });
            rig.displaced = cases % 2 == 1;
            let case = atlas.case();
            listed += atlas.check(&format!("translation, {size:?}"), &rig.run(&translation, &translation.dxil, &case).written);
            for (form, native) in native.forms() {
                atlas.check(&format!("{form}, {size:?}"), &rig.run(&translation, native, &case).written);
            }
            cases += 1;
        }
    }
    eprintln!("{HASH}: {cases} atlases alike, {listed} texels listed");
    assert!(listed > 500, "too few to say anything");
    rig.displaced = false;
    // The game's atlas as captured (all open, nothing in use), and a busy one.
    let quiet = Atlas::new([10272, 120], 4096, 1, |_| 2, |_| 0).case();
    timed(&mut rig, &format!("{HASH}, quiet"), &translation, &native, &quiet);
    let busy = Atlas::new([10272, 120], 4096, 2, |n| (n >> 8 & 3) | if n % 9 == 0 { CLOSED } else { 0 }, |n| n >> 8 & 3).case();
    timed(&mut rig, &format!("{HASH}, busy"), &translation, &native, &busy);
}
