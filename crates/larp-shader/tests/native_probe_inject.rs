//! CS_ScreenProbes_Inject (6bb493a39685ddcc): the replacement, where one lane of a wave looks up
//! the far field under the probe for all of the wave's rays, against the translation, where every
//! ray's lane does, on the card. Needs the folders [`pair_rig`] names.
//!
//! What the pass leaves of the light it gathers is 16 bits a probe (5 for the sun, 6 for the
//! deepest drop, 5 for the sky) and a count: an error there shows only where it crosses a step.
//! The texels (radiance and reach of the probe's map) are whole floats.
//!
//! `cargo test --release -p larp-shader --features host --test native_probe_inject -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed, words};
use std::collections::BTreeSet;

const HASH: &str = "6bb493a39685ddcc";
/// Table 1's first list entry (table 0's entries go up to +0xf60).
const T1: usize = 128;
/// The outputs' texels a row: 256 probes of 8.
const WIDE: u32 = 2048;
const UNWRITTEN: u32 = 0xdead_beef;
const RAYS: u32 = 128;
/// The far field: cells along x and y, along z, tiles of the atlas across and down, a tile's texels.
const GRID: [u32; 2] = [8, 4];
const TILES: [u32; 2] = [16, 8];
const TILE: u32 = 6;
const MATERIALS: u32 = 64;
const INSTANCES: u32 = 16;

/// Heap slots, by table and place.
const TABLE_0: [(usize, u32); 13] = [
    (0xe0, 10),
    (0x260, 11),
    (0x2a0, 12),
    (0x2e0, 13),
    (0x380, 14),
    (0x3e0, 15),
    (0x640, 16),
    (0x720, 17),
    (0x780, 18),
    (0xa00, 19),
    (0xb20, 20),
    (0xba0, 21),
    (0xf60, 22),
];
const TABLE_1: [(usize, u32); 19] = [
    (0x00, 30),
    (0x20, 31),
    (0x40, 32),
    (0x60, 33),
    (0x80, 34),
    (0xa0, 35),
    (0xc0, 36),
    (0xe0, 37),
    (0x100, 38),
    (0x120, 39),
    (0x140, 40),
    (0x160, 41),
    (0x180, 42),
    (0x1a0, 43),
    (0x1c0, 44),
    (0x1e0, 45),
    (0x200, 46),
    (0x220, 47),
    (0x240, 48),
];

fn slot_0(place: usize) -> u32 {
    TABLE_0.iter().find(|e| e.0 == place).expect("a view of table 0").1
}

fn slot_1(place: usize) -> u32 {
    TABLE_1.iter().find(|e| e.0 == place).expect("a view of table 1").1
}

fn put(w: &mut [u32], byte: usize, floats: &[f32]) {
    for (k, x) in floats.iter().enumerate() {
        w[byte / 4 + k] = x.to_bits();
    }
}

/// The bits of a half float that holds `x` exactly.
fn half(x: f32) -> u32 {
    if x == 0.0 {
        return 0;
    }
    let b = x.to_bits();
    let e = (b >> 23 & 255) as i32 - 127;
    assert!((-14..=15).contains(&e) && b & 0x1fff == 0, "{x} is no half");
    (b >> 16 & 0x8000) | ((e + 15) as u32) << 10 | (b >> 13 & 0x3ff)
}

fn unit(r: &mut Xorshift) -> f32 {
    (r.next() % 4096) as f32 / 4096.0
}

/// A coordinate of the octahedral square, -1 .. 1, as the 13 bits of a ray's word.
fn square(o: f32) -> u32 {
    (((o + 1.0) * 4095.5).round() as u32).min(8191)
}

#[derive(Clone, Copy, PartialEq)]
enum Rays {
    Up,
    Down,
    Mixed,
}

#[derive(Clone, Copy, PartialEq)]
enum Hits {
    None,
    All,
    Mixed,
}

#[derive(Clone)]
struct World {
    seed: u64,
    probes: u32,
    group_base: u32,
    cascades: u32,
    /// The radiance goes out packed (+0x1e0), not as floats (+0x1c0).
    packed: bool,
    /// The sun's shadow map is asked.
    shadows: bool,
    /// The probes lie on one line through the cascades' edges, every ray down and none hitting.
    line: bool,
    /// NaN, infinities, zeros and negative reaches among the inputs.
    wild: bool,
    /// The far field's heights: of this seed, or all the same and far above every probe.
    heights: Option<u64>,
    shadow_seed: u64,
}

/// What is known of a probe from how it was made.
#[derive(Clone, Copy)]
struct Told {
    /// It may have a ray that asks the far field (no hit, pointing down).
    may_ask: bool,
    /// Its first 32 rays all ask, and it is followed by the far field's answer alone.
    asks: bool,
}

impl World {
    fn new(seed: u64) -> World {
        World {
            seed,
            probes: 256,
            group_base: 0,
            cascades: 3,
            packed: false,
            shadows: true,
            line: false,
            wild: false,
            heights: Some(seed ^ 0x1234),
            shadow_seed: seed ^ 0x77,
        }
    }

    fn rows(&self) -> u32 {
        8 * self.probes.div_ceil(256)
    }

    fn case(&self) -> (Case, Vec<Told>) {
        let mut r = Xorshift(self.seed);
        let probes = self.probes as usize;
        let rays = probes * RAYS as usize;

        // The probes and their rays.
        let mut records = vec![0u32; 3 * probes + 4];
        let mut directions = vec![0u32; rays];
        let mut radiance = vec![0u32; rays];
        let mut reach = vec![0u32; rays];
        let mut hits = vec![0u32; 3 * rays];
        let mut told = Vec::with_capacity(probes);
        // Depths at, just inside, just outside and far outside the edges of cascades of 16, 64 and 256.
        let line = [16.0f32, 15.999999, 16.000002, 4.0, 64.0, 63.999996, 64.00001, 256.0, 255.99998, 256.00003, 300.0, 1.0e9, 0.0, 40.0];
        for p in 0..probes {
            let pick = r.next();
            let (mut of, mut hit) = match pick % 16 {
                0..=2 => (Rays::Up, Hits::None),
                3..=6 => (Rays::Down, Hits::None),
                7 => (Rays::Down, Hits::All),
                8 => (Rays::Up, Hits::All),
                9 => (Rays::Up, Hits::Mixed),
                10 | 11 => (Rays::Mixed, Hits::None),
                _ => (Rays::Mixed, Hits::Mixed),
            };
            let sky_rays = (pick >> 4) % 5 == 0;
            let mut followed = (pick >> 8) % 7 == 0;
            let mut live = if sky_rays { RAYS } else { [128, 128, 64, 37, 1, 0][(pick >> 12) as usize % 6] };
            let mut depth = 4.0 + 36.0 * unit(&mut r);
            if (pick >> 16) % 17 == 0 {
                depth = -1.0;
            }
            if self.line {
                (of, hit, followed, live) = (Rays::Down, Hits::None, false, RAYS);
                depth = line[p % line.len()];
            }
            if self.wild && (pick >> 20) % 9 == 0 {
                depth = [f32::INFINITY, f32::NAN, 0.0, -0.0][(pick >> 24) as usize % 4];
            }
            let kind = r.next() % 8;
            let place = (p as u32 % 64) | (p as u32 / 64 % 32) << 13 | u32::from(sky_rays) << 26 | u32::from(followed) << 27 | (r.next() & 0xf000_0000);
            records[3 * p] = place;
            records[3 * p + 1] = depth.to_bits();
            records[3 * p + 2] = (r.next() & 0xf8ff_ffff) | kind << 24;
            told.push(Told {
                may_ask: !followed && live > 0 && of != Rays::Up && hit != Hits::All,
                asks: !followed && live >= 32 && of == Rays::Down && hit == Hits::None && depth > 0.0 && depth.is_finite() && !self.wild,
            });
            for n in 0..RAYS as usize {
                let ray = p * RAYS as usize + n;
                if n as u32 >= live {
                    directions[ray] = 0x8000_0000 | r.next();
                    continue;
                }
                let (a, b) = match of {
                    // Well inside the diamond |a| + |b| = 1 (up), well outside (down).
                    Rays::Up => (0.9 * (unit(&mut r) - 0.5), 0.9 * (unit(&mut r) - 0.5)),
                    Rays::Down => {
                        let side = |r: &mut Xorshift| -> f32 { if r.next() & 1 == 0 { 1.0 } else { -1.0 } };
                        (side(&mut r) * (0.55 + 0.4 * unit(&mut r)), side(&mut r) * (0.55 + 0.4 * unit(&mut r)))
                    }
                    Rays::Mixed => (2.0 * unit(&mut r) - 1.0, 2.0 * unit(&mut r) - 1.0),
                };
                directions[ray] = square(a) | square(b) << 13 | (r.next() & 0x7c00_0000);
                radiance[ray] = r.next() << 16 | r.next() & 0xffff;
                let is_hit = match hit {
                    Hits::None => false,
                    Hits::All => true,
                    Hits::Mixed => r.next() % 3 == 0,
                };
                let mut far = if is_hit { 0.05 + 2.5 * unit(&mut r) } else { 0.05 + 60.0 * unit(&mut r) };
                if self.wild && r.next() % 13 == 0 {
                    far = [f32::NAN, f32::INFINITY, 0.0, -1.0, 1.0e-5][r.next() as usize % 5];
                }
                reach[ray] = far.to_bits();
                // A hit has a material and the sign; no hit lacks one of them, or both.
                let lacks = if is_hit { 0 } else { 1 + r.next() % 3 };
                let material = if lacks & 1 == 1 { 1023 } else { r.next() % 32 };
                let level = if r.next() % 5 == 0 { 31 } else { r.next() % 31 };
                hits[3 * ray] = level << 27 | (r.next() & 0x07ff_ffff);
                hits[3 * ray + 1] = (r.next() % INSTANCES) << 17 | (r.next() & 0x1_fc00) | material;
                hits[3 * ray + 2] = u32::from(lacks & 2 == 0) << 31 | (r.next() & 0x3fff_ffff);
            }
        }
        let counts: Vec<u32> = (0..probes + 4).map(|_| r.next() % 500).collect();

        // Near hits: instances, materials, heights by index.
        let instances = |r: &mut Xorshift| -> Vec<u32> {
            (0..16 * INSTANCES).map(|w| if w % 16 == 13 { r.next() % 32 } else { r.next() }).collect()
        };
        let (instances_a, instances_b) = (instances(&mut r), instances(&mut r));
        let mut materials: Vec<u32> = (0..29 * MATERIALS).map(|_| r.next() << 16 | r.next() & 0xffff).collect();
        for m in 0..MATERIALS as usize {
            let kind = [1, 5, 2, 2, 0, 3, 6, 1][r.next() as usize % 8];
            materials[29 * m] = (materials[29 * m] & !7) | kind;
            materials[29 * m + 22] = (materials[29 * m + 22] & 0x07ff_ffff) | (18 + r.next() % 9) << 27;
        }
        let levels: Vec<u32> = (0..32)
            .map(|k| {
                let height = if k % 11 == 5 { -1000.0 } else { (r.next() % 240) as f32 * 0.25 - 20.0 };
                half(height) | (r.next() & 0xffff) << 16
            })
            .collect();

        // The far field.
        let mut field = vec![0x7fc0_0000u32; 512];
        put(&mut field, 236, &[0.25, 0.5, 0.8125]);
        put(&mut field, 580, &[1.5, 0.0625]);
        field[1032 / 4] = GRID[0];
        field[1036 / 4] = GRID[1];
        for n in 0..5 {
            // A cascade: 16, 64, 256 .. to each side in x and y, 64, 128, 256 .. in z.
            let (across, down) = (16.0 * 4f32.powi(n as i32), 64.0 * 2f32.powi(n as i32));
            let middle = if self.line { [0.0, 0.0, 0.0] } else { [0.015625, -0.03125, -0.25] };
            put(&mut field, 1200 + 16 * n, &[middle[0], middle[1], middle[2], 1.0 / across]);
            put(&mut field, 1292 + 16 * n, &[1.0 / down]);
            put(&mut field, 1040 + 16 * n, &[-middle[0] * across, -middle[1] * across, -middle[2] * down, across]);
            put(&mut field, 1132 + 16 * n, &[down]);
        }
        put(&mut field, 1360, &[1.0 / ((TILE + 2) * TILES[0]) as f32, 1.0 / ((TILE + 2) * TILES[1]) as f32]);
        field[1416 / 4] = TILE;
        field[1420 / 4] = GRID[0];
        field[1424 / 4] = GRID[1];
        field[1836 / 4] = self.cascades;
        let cells: Vec<u32> = (0..5 * GRID[0] * GRID[0] * GRID[1])
            .map(|_| {
                let tile = r.next() % TILES[0] | (r.next() % TILES[1]) << 7;
                match r.next() % 10 {
                    0 => 0xffff_ffff,
                    1 => 1 << 29 | tile | (r.next() & 0xdffe_0000),
                    2 | 3 => (1 + r.next() % 4000) << 17 | tile | (r.next() & 0x4000_0000),
                    4 | 5 => 1 << 31 | (r.next() % 4096) << 17 | tile,
                    _ => tile | (r.next() & 0x4000_0000),
                }
            })
            .collect();
        let atlas_size = [(TILE + 2) * TILES[0], (TILE + 2) * TILES[1]];
        let atlas: Vec<[f32; 4]> = (0..atlas_size[0] * atlas_size[1])
            .map(|_| {
                let depth = match r.next() % 23 {
                    0 if self.wild => f32::NAN,
                    1 if self.wild => f32::INFINITY,
                    2 => -3.0,
                    3 => 0.0,
                    _ => 120.0 * unit(&mut r),
                };
                [depth, 9.0, 9.0, 9.0]
            })
            .collect();
        let mut h = Xorshift(self.heights.unwrap_or(1));
        let heights: Vec<u32> = (0..128 * TILES[1])
            .map(|_| {
                let height = match self.heights {
                    Some(_) => (h.next() % 240) as f32 * 0.25 - 20.0,
                    None => 16384.0,
                };
                half(height) | (h.next() & 0xffff) << 16
            })
            .collect();

        // The light.
        let mut map = vec![0x7fc0_0000u32; 512];
        put(&mut map, 836, &[-64.0, -64.0, 64.0]);
        put(&mut map, 1324, &[if self.seed % 2 == 0 { 1.0 } else { 0.5 }]);
        let mut camera = vec![0x7fc0_0000u32; 96];
        put(&mut camera, 280, &[-0.5]);
        let mut view = vec![0x7fc0_0000u32; 96];
        if self.line {
            // The probe's place is its depth times (1, 0.5, 0.25).
            put(&mut view, 16, &[0.0, 0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.25]);
        } else {
            put(&mut view, 16, &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.03125, -0.015625, 1.0]);
        }
        put(&mut view, 72, &[0.05, 1.0 / 64.0, 1.0 / 32.0]);
        let mut sun = vec![0x7fc0_0000u32; 256];
        put(&mut sun, 0, &[1.0 / 128.0, 0.0, 0.0, 9.0, 0.0, 1.0 / 128.0, 0.0, 9.0, 0.001, 0.002, 1.0 / 256.0, 9.0]);
        sun[60 / 4] = u32::from(self.shadows) * 0x8000_0000;
        put(&mut sun, 72, &[1.0 / 64.0]);
        for (n, scale) in [2.0f32, 1.0, 0.5, 0.25].into_iter().enumerate() {
            put(&mut sun, 144 + 16 * n, &[scale, scale, 1.0, 9.0]);
            put(&mut sun, 208 + 16 * n, &[0.01, -0.02, 0.1 + 0.05 * n as f32, 9.0]);
        }
        put(&mut sun, 272, &[0.0, 0.01, 0.02, 0.03]);
        put(&mut sun, 288, &[0.5, 0.25, 0.125, 0.0625]);
        put(&mut sun, 304, &[0.05, 0.04, 0.03, 0.02]);
        put(&mut sun, 336, &[2.0]);
        put(&mut sun, 528, &[1.0 / 128.0, 0.0, 0.0, 0.5, 0.0, 1.0 / 128.0, 0.0, 0.5, 0.0, 0.0, 1.0 / 64.0, 0.1]);
        let mut frame = vec![0x7fc0_0000u32; 1024];
        put(&mut frame, 1888, &[0.9]);
        put(&mut frame, 2764, &[64.0]);
        let mut pass = vec![0x7fc0_0000u32; 64];
        put(&mut pass, 84, &[3.0]);
        put(&mut pass, 192, &[0.5, -0.25, 0.125]);
        let mut probe_k = vec![0x7fc0_0000u32; 128];
        probe_k[44 / 4] = u32::from(self.packed);
        put(&mut probe_k, 476, &[0.5]);
        let picture = |r: &mut Xorshift, n: u32, k: [f32; 3]| -> Vec<[f32; 4]> {
            (0..n * n).map(|_| [k[0] * unit(r), k[1] * unit(r), k[2] * unit(r), 9.0]).collect()
        };
        let sky = picture(&mut r, 64, [1.0, 1.0, 1.0]);
        let clouds = vec![picture(&mut r, 64, [0.5, 2.0, 3.0]), picture(&mut r, 32, [0.5, 2.0, 3.0]), picture(&mut r, 16, [0.5, 2.0, 3.0])];
        let mut s = Xorshift(self.shadow_seed);
        let shadow: Vec<f32> = (0..64 * 64).map(|_| 0.6 * unit(&mut s)).collect();

        let out = [WIDE, self.rows()];
        let views = vec![
            (slot_0(0xe0), View::Read(directions)),
            (slot_0(0x260), View::RawRead(materials)),
            (slot_0(0x2a0), View::RawRead(levels)),
            (slot_0(0x2e0), View::RawRead(vec![0.75f32.to_bits(), 0x7fc0_0000, 0x7fc0_0000, 0x7fc0_0000])),
            (slot_0(0x380), View::RawRead(field)),
            (slot_0(0x3e0), View::RawRead(map)),
            (slot_0(0x640), View::Read(cells)),
            (slot_0(0x720), View::Texture(atlas_size, atlas)),
            (slot_0(0x780), View::Depth([64, 64], shadow)),
            (slot_0(0xa00), View::Texture([1, 1], vec![[1.5, 9.0, 9.0, 9.0]])),
            (slot_0(0xb20), View::Mips([64, 64], clouds)),
            (slot_0(0xba0), View::Texture([64, 64], sky)),
            (slot_0(0xf60), View::Constants(frame.clone())),
            (slot_1(0x00), View::RawRead(camera)),
            (slot_1(0x20), View::RawRead(instances_b)),
            (slot_1(0x40), View::Read(heights)),
            (slot_1(0x60), View::Read(hits)),
            (slot_1(0x80), View::Read(radiance)),
            (slot_1(0xa0), View::Read(reach)),
            (slot_1(0xc0), View::Read(counts)),
            (slot_1(0xe0), View::RawRead(instances_a)),
            (slot_1(0x100), View::RawRead(view)),
            (slot_1(0x120), View::RawRead(records)),
            // The outputs, in this order: the sums, the lit hits, the sky's mean; reach, radiance, packed radiance.
            (slot_1(0x140), View::Write(self.probes + 8, UNWRITTEN)),
            (slot_1(0x160), View::Write(self.probes + 8, UNWRITTEN)),
            (slot_1(0x180), View::Write(self.probes + 8, UNWRITTEN)),
            (slot_1(0x1a0), View::TextureOut(out)),
            (slot_1(0x1c0), View::TextureOut(out)),
            (slot_1(0x1e0), View::TextureOut(out)),
            (slot_1(0x200), View::Constants(sun.clone())),
            (slot_1(0x220), View::Constants(pass.clone())),
            (slot_1(0x240), View::Constants(probe_k.clone())),
        ];
        let mut lists = vec![0u32; T1 + 32];
        for (place, slot) in TABLE_0 {
            lists[place / 32] = slot;
        }
        for (place, slot) in TABLE_1 {
            lists[T1 + place / 32] = slot;
        }
        let case = Case {
            views,
            lists,
            // t128 .. t131 as the translation numbers them: table 1 +0x200, table 0 +0xf60, table 1 +0x220, +0x240.
            constants: vec![words(&sun), words(&frame), words(&pass), words(&probe_k)],
            tables: vec![0, (T1 * 32) as u32],
            root_constants: Vec::new(),
            group_base: self.group_base,
            groups: self.probes - self.group_base,
            groups_y: 1,
            groups_z: 1,
        };
        (case, told)
    }

    /// Everything the pass left of probe `p`: its three words, and its 8 x 8 texels of the three textures.
    fn of_probe(&self, written: &[Vec<u32>], p: u32) -> Vec<u32> {
        let mut all = vec![written[0][p as usize], written[1][p as usize], written[2][p as usize]];
        let (x0, y0) = ((p << 3) & 2040, (p >> 5) & !7);
        for texture in &written[3..6] {
            for (x, y) in (0..8).flat_map(|y| (0..8).map(move |x| (x, y))) {
                let at = 4 * ((y0 + y) * WIDE + x0 + x) as usize;
                all.extend(&texture[at..at + 4]);
            }
        }
        all
    }
}

fn assert_alike(theirs: &[Vec<u32>], ours: &[Vec<u32>], what: &str) {
    assert_eq!(theirs.len(), ours.len(), "{what}: the outputs");
    for (output, (theirs, ours)) in theirs.iter().zip(ours).enumerate() {
        let apart = theirs.iter().zip(ours).position(|(a, b)| a != b);
        let shown = apart.map(|i| (i, theirs[i], ours[i], f32::from_bits(theirs[i]), f32::from_bits(ours[i])));
        assert_eq!(shown, None, "{what}: output {output} (0 sums, 1 lit, 2 sky, 3 reach, 4 radiance, 5 packed)");
    }
}

/// What a run shows of the pass's parts: the values each field of the sums takes, and how many
/// texels of reach and radiance are not 0.
#[derive(Default)]
struct Seen {
    sun: BTreeSet<u32>,
    drop: BTreeSet<u32>,
    sky: BTreeSet<u32>,
    lit: BTreeSet<u32>,
    sky_mean: BTreeSet<u32>,
    reach: usize,
    radiance: usize,
    packed: usize,
    probes: usize,
}

impl Seen {
    fn add(&mut self, written: &[Vec<u32>]) {
        for ((&sums, &lit), &sky) in written[0].iter().zip(&written[1]).zip(&written[2]) {
            if sums == UNWRITTEN {
                continue;
            }
            self.probes += 1;
            self.sun.insert(sums >> 6 & 31);
            self.drop.insert(sums & 63);
            self.sky.insert(sums >> 11 & 31);
            self.lit.insert(lit);
            self.sky_mean.insert(sky);
        }
        let lit_texels = |w: &[u32]| w.chunks(4).filter(|t| t[0] & 0x7fff_ffff != 0).count();
        self.reach += lit_texels(&written[3]);
        self.radiance += lit_texels(&written[4]);
        self.packed += lit_texels(&written[5]);
    }
}

fn worlds() -> Vec<World> {
    let mut all = Vec::new();
    // Mixed probes: no ray down, all down, some; hits, no hits; 1 to 5 cascades.
    for (n, cascades) in [3, 1, 5, 2].into_iter().enumerate() {
        let mut w = World::new(0x6bb4 + 97 * n as u64);
        w.cascades = cascades;
        w.packed = n % 2 == 1;
        w.shadows = n != 3;
        w.group_base = if n == 2 { 3 } else { 0 };
        all.push(w);
    }
    // On the cascades' edges and outside all of them.
    for cascades in [3, 2, 1] {
        let mut w = World::new(0x11e + cascades as u64);
        w.cascades = cascades;
        w.line = true;
        w.probes = 64;
        all.push(w);
    }
    // NaN, infinities and zeros.
    for n in 0..2 {
        let mut w = World::new(0xbad + n);
        w.wild = true;
        w.packed = n == 1;
        all.push(w);
    }
    all
}

#[test]
fn one_lookup_a_wave_gives_every_ray_its_answer() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    let mut seen = Seen::default();
    let (mut forms, mut controls, mut moved_probes) = (0, 0, 0);
    for (n, world) in worlds().into_iter().enumerate() {
        rig.displaced = n % 2 == 1;
        let what = format!("world {n} (seed {:#x}, {} cascades, line {}, wild {})", world.seed, world.cascades, world.line, world.wild);
        let (case, told) = world.case();
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        assert_eq!(theirs.len(), 6, "{what}: six outputs");
        seen.add(&theirs);
        // The control: other heights in the far field. Probes none of whose rays can ask must stay as they
        // were to the bit; of those whose first 32 rays all ask, some must change.
        let mut other = world.clone();
        other.heights = None;
        let (other_case, _) = other.case();
        let theirs_other = rig.run(&translation, &translation.dxil, &other_case).written;
        for (form, dxil) in native.forms() {
            let ours = rig.run(&translation, dxil, &case).written;
            assert_alike(&theirs, &ours, &format!("{form}, {what}"));
            forms += 1;
            let ours_other = rig.run(&translation, dxil, &other_case).written;
            assert_alike(&theirs_other, &ours_other, &format!("{form}, other heights, {what}"));
            let mut moved = 0;
            for p in world.group_base..world.probes {
                let changed = world.of_probe(&ours, p) != world.of_probe(&ours_other, p);
                let t = told[p as usize];
                assert!(!changed || t.may_ask, "{form}, {what}: probe {p} has no ray that asks, and the far field's heights changed it");
                moved += usize::from(changed && t.asks);
            }
            let asking = told.iter().filter(|t| t.asks).count();
            if !world.wild && !world.line {
                assert!(moved * 10 >= asking && moved > 0, "{form}, {what}: {moved} of {asking} asking probes saw other heights");
                controls += 1;
            }
            moved_probes += moved;
        }
    }
    println!(
        "{HASH}: {forms} runs alike, {controls} controls, {moved_probes} probes moved by the heights; {} probes written: sun {:?}, drop {} values, \
         sky {:?}, lit {} values, sky means {}; texels not 0: reach {}, radiance {}, packed {}",
        seen.probes,
        seen.sun,
        seen.drop.len(),
        seen.sky,
        seen.lit.len(),
        seen.sky_mean.len(),
        seen.reach,
        seen.radiance,
        seen.packed
    );
    assert!(forms >= 9 && controls >= 4, "no form of the replacement was run");
    assert!(seen.probes > 1000 && seen.reach > 10_000 && seen.radiance > 10_000 && seen.packed > 10_000, "too little was written to say anything");
    assert!(seen.drop.len() >= 8 && seen.sky.len() >= 4 && seen.lit.len() >= 8 && seen.sky_mean.len() >= 8, "the light is not seen");
    rig.displaced = false;
    let mut large = World::new(0x71e);
    large.probes = 4096;
    timed(&mut rig, HASH, &translation, &native, &large.case().0);
}

/// The sun's part (cloud shadow, shadow map, phase) reaches the outputs through 5 bits only, and only
/// where the shadow map's comparison gives something: this says whether the test above saw it at all.
#[test]
fn the_sun_is_seen() {
    let Some((translation, native)) = pair(HASH) else { return };
    let mut rig = Rig::new();
    let world = World::new(0x6bb4);
    let mut other = world.clone();
    other.shadow_seed ^= 0xffff;
    let mut dark = world.clone();
    dark.shadows = false;
    let theirs = rig.run(&translation, &translation.dxil, &world.case().0).written;
    let mut seen = Seen::default();
    seen.add(&theirs);
    println!("{HASH}: the sun's 5 bits take {:?}", seen.sun);
    assert!(seen.sun.len() >= 4, "the sun's sum takes too few values: {:?}", seen.sun);
    // (The translation runs the two controls' cases first: the checker then holds a form's run of them
    // against their own reference, not against the last case's.)
    let _ = rig.run(&translation, &translation.dxil, &other.case().0);
    let _ = rig.run(&translation, &translation.dxil, &dark.case().0);
    for (form, dxil) in native.forms() {
        let ours = rig.run(&translation, dxil, &world.case().0).written;
        assert_eq!(ours[0], theirs[0], "{form}: the sums");
        // The controls: another shadow map and no shadow map must show in the sums.
        let moved = rig.run(&translation, dxil, &other.case().0).written;
        assert_ne!(moved[0], ours[0], "{form}: another shadow map and the same sums");
        assert_eq!(moved[0], rig.run(&translation, &translation.dxil, &other.case().0).written[0], "{form}: another shadow map");
        let unlit = rig.run(&translation, dxil, &dark.case().0).written;
        assert_ne!(unlit[0], ours[0], "{form}: no shadow map and the same sums");
        assert_eq!(unlit[0], rig.run(&translation, &translation.dxil, &dark.case().0).written[0], "{form}: no shadow map");
    }
}
