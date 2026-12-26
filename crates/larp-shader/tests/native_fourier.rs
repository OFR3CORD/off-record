//! The ocean's inverse Fourier transform along x, CS_InverseFFT_X (ddff4833d895caf0, with the
//! waves' spectrum at the present time), and along y, CS_InverseFFT_Y (811d22a5c9d794db): the
//! translations and the replacements on the card against the transform in double precision.
//! Needs the folders [`pair_rig`] names.
//!
//! The two add the same 256 products in another order, so they are not the same to the bit:
//! what is asked is that the replacement is no further from the true sum than the
//! translation.
//!
//! `cargo test --release -p larp-shader --features host --test native_fourier -- --nocapture`
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use pair_rig::{Case, Rig, View, Xorshift, pair, timed};

const ROWS: &str = "ddff4833d895caf0";
const COLUMNS: &str = "811d22a5c9d794db";
const N: usize = 256;

type Texels = Vec<[f32; 4]>;

/// Two textures of the spectrum: (re, re, im, im) of two numbers, (re, im) of the third.
fn spectrum(seed: u64, texel: impl Fn(&mut dyn FnMut() -> f32, usize, usize) -> f32) -> [Texels; 2] {
    let mut r = Xorshift(seed);
    let mut unit = move || r.next() as f32 / 2f32.powi(31) - 1.0;
    let mut one = || (0..N * N).map(|i| std::array::from_fn(|_| texel(&mut unit, i % N, i / N))).collect();
    [one(), one()]
}

fn case([first_two, third]: &[Texels; 2]) -> Case {
    let size = [N as u32; 2];
    Case {
        views: vec![
            (10, View::Texture(size, third.clone())),
            (11, View::Texture(size, first_two.clone())),
            (12, View::TextureOut(size)),
            (13, View::TextureOut(size)),
        ],
        lists: vec![10, 11, 12, 13],
        constants: Vec::new(),
        tables: vec![0],
        root_constants: Vec::new(),
        group_base: 0,
        groups: N as u32,
        groups_y: 1,
        groups_z: 1,
    }
}

/// The three real sums of texel (`column`, `row`), in double precision.
fn truth([first_two, third]: &[Texels; 2], turns: &[(f64, f64)], column: usize, row: usize) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for n in 0..N {
        let (cos, sin) = turns[n * row % N];
        let (a, b) = (first_two[n * N + column], third[n * N + column]);
        for (k, (re, im)) in [(a[0], a[2]), (a[1], a[3]), (b[0], b[1])].into_iter().enumerate() {
            sum[k] += f64::from(re) * cos - f64::from(im) * sin;
        }
    }
    if (column + row) % 2 == 1 { sum.map(|s| -s) } else { sum }
}

/// The largest and the root mean square distance from the truth of the two textures written,
/// over the root mean square of the truth; and that their channels repeat as they should.
fn distance(who: &str, written: &[Vec<u32>], right: &[[f64; 3]]) -> (f64, f64) {
    let (mut most, mut squares, mut size) = (0f64, 0.0, 0.0);
    for (i, right) in right.iter().enumerate() {
        let third: [f32; 4] = std::array::from_fn(|c| f32::from_bits(written[0][4 * i + c]));
        let two: [f32; 4] = std::array::from_fn(|c| f32::from_bits(written[1][4 * i + c]));
        assert!(third.iter().all(|x| x.to_bits() == third[0].to_bits()), "{who}: texel {i}: {third:?}");
        assert!([two[2], two[3]].iter().all(|x| x.to_bits() == two[0].to_bits()), "{who}: texel {i}: {two:?}");
        for (got, right) in [two[0], two[1], third[0]].into_iter().zip(right) {
            let d = (f64::from(got) - right).abs();
            most = most.max(d);
            squares += d * d;
            size += right * right;
        }
    }
    (most / (size / right.len() as f64 / 3.0).sqrt(), (squares / size).sqrt())
}

#[test]
fn the_oceans_columns_are_transformed() {
    let Some((translation, native)) = pair(COLUMNS) else { return };
    let mut rig = Rig::new();
    let turns: Vec<(f64, f64)> = (0..N).map(|n| (std::f64::consts::TAU * n as f64 / N as f64).sin_cos()).map(|(s, c)| (c, s)).collect();
    let mut last = None;
    // Noise in every frequency; an ocean's (large in the middle, falling off steeply); one frequency alone.
    let ocean = |x: usize, y: usize| 1.0 / (1.0 + ((x as f32 - 128.0).powi(2) + (y as f32 - 128.0).powi(2)) / 16.0).powi(2);
    let cases = [
        ("noise", spectrum(11, |u, _, _| u())),
        ("an ocean", spectrum(12, |u, x, y| 50.0 * u() * ocean(x, y))),
        ("one frequency", spectrum(13, |_, _, y| if y == 77 { 1.0 } else { 0.0 })),
    ];
    for (name, spectrum) in cases {
        let case = case(&spectrum);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        let right: Vec<[f64; 3]> = (0..N * N).map(|i| truth(&spectrum, &turns, i % N, i / N)).collect();
        let (their_most, their_mean) = distance("translation", &theirs, &right);
        assert!(their_mean < 1e-4, "{name}: the translation is not this transform");
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            let (our_most, our_mean) = distance(form, &ours, &right);
            eprintln!("{name}: from the truth: translation {their_mean:.2e} (most {their_most:.2e}), {form} {our_mean:.2e} (most {our_most:.2e})");
            assert!(our_mean <= their_mean && our_most <= their_most, "{name}: {form}: further from the truth");
        }
        last = Some(case);
    }
    timed(&mut rig, COLUMNS, &translation, &native, &last.expect("a case"));
}

/// The constants of the row pass: time, cascade, and per cascade the step of the wave number,
/// the height and the choppiness.
struct Waves {
    milliseconds: f32,
    cascade: u32,
    steps: [f32; 3],
    heights: [f32; 3],
    chop: [f32; 3],
}

impl Waves {
    fn case(&self, spectrum: &Texels) -> Case {
        let size = [N as u32; 2];
        let mut k = [f32::NAN.to_bits(); 32];
        k[0] = self.milliseconds.to_bits();
        k[1] = self.cascade;
        for c in 0..3 {
            k[4 + c] = self.steps[c].to_bits();
            k[8 + c] = self.heights[c].to_bits();
            k[12 + c] = self.chop[c].to_bits();
        }
        Case {
            views: vec![
                (10, View::Texture(size, spectrum.clone())),
                (11, View::TextureOut(size)),
                (12, View::TextureOut(size)),
                (13, View::Constants(k.to_vec())),
            ],
            lists: vec![10, 11, 12, 13],
            constants: vec![pair_rig::words(&k)],
            tables: vec![0],
            root_constants: Vec::new(),
            group_base: 0,
            groups: 1,
            groups_y: N as u32,
            groups_z: 1,
        }
    }

    /// The three numbers (re, im) of a texel before the transform, in the console's own order of
    /// single-precision steps: what is asked of the card is the transform, not a better sine.
    fn numbers(&self, spectrum: &Texels, x: usize, y: usize) -> [(f32, f32); 3] {
        let c = self.cascade as usize;
        let at = |x: usize, y: usize| if x < N && y < N { spectrum[y * N + x] } else { [0.0; 4] };
        let (a, b) = (at(x, y), at(N - x, N - y));
        let k = [x, y].map(|v| (v as f32 - 128.0) * self.steps[c]);
        let wave_number = k[0].mul_add(k[0], k[1] * k[1]).sqrt().max(1e-6);
        let phase = self.milliseconds * 0.001 * (9.81 * wave_number).sqrt();
        let turns = phase.mul_add(0.159_154_94, -(phase * 0.159_154_94).trunc());
        let (sin, cos) = (turns * std::f32::consts::TAU).sin_cos();
        let re = ((a[0] + b[0]) * cos - (a[1] + b[1]) * sin) * self.heights[c];
        let im = ((a[0] - b[0]) * sin + (a[1] - b[1]) * cos) * self.heights[c];
        let push = k.map(|k| k * self.chop[c] / wave_number);
        [(-im * push[0], re * push[0]), (-im * push[1], re * push[1]), (re, im)]
    }
}

#[test]
fn the_oceans_rows_are_moved_in_time_and_transformed() {
    let Some((translation, native)) = pair(ROWS) else { return };
    let mut rig = Rig::new();
    let turns: Vec<(f64, f64)> = (0..N).map(|n| (std::f64::consts::TAU * n as f64 / N as f64).sin_cos()).map(|(s, c)| (c, s)).collect();
    let ocean = |x: usize, y: usize| 1.0 / (1.0 + ((x as f32 - 128.0).powi(2) + (y as f32 - 128.0).powi(2)) / 16.0).powi(2);
    let [spectrum, _] = spectrum(21, |u, x, y| u() * (0.05 + ocean(x, y)));
    let mut last = None;
    // (The constants placed in title memory in every other run.)
    for (cascade, milliseconds) in [(0, 0.0), (0, 12_345.0), (1, 98_765.0), (2, 3_600_000.0)] {
        rig.displaced = !rig.displaced;
        let waves = Waves { milliseconds, cascade, steps: [0.004, 0.03, 0.21], heights: [2.0, 0.7, 0.1], chop: [1.3, 0.9, 0.4] };
        let case = waves.case(&spectrum);
        let theirs = rig.run(&translation, &translation.dxil, &case).written;
        for (form, native) in native.forms() {
            let ours = rig.run(&translation, native, &case).written;
            // Root mean square distances from the truth, and of the two from each other, over its size.
            let (mut far, mut size) = ([0.0f64; 3], 0.0);
            for y in 0..N {
                let row: Vec<_> = (0..N).map(|x| waves.numbers(&spectrum, x, y)).collect();
                for x in 0..N {
                    let mut right = [(0.0f64, 0.0f64); 3];
                    for (n, numbers) in row.iter().enumerate() {
                        let (cos, sin) = turns[n * x % N];
                        for (sum, &(re, im)) in right.iter_mut().zip(numbers) {
                            sum.0 += f64::from(re) * cos - f64::from(im) * sin;
                            sum.1 += f64::from(re) * sin + f64::from(im) * cos;
                        }
                    }
                    let right = [right[0].0, right[1].0, right[0].1, right[1].1, right[2].0, right[2].1, right[2].0, right[2].0];
                    size += right.iter().map(|r| r * r).sum::<f64>();
                    for (who, written) in [&theirs, &ours].into_iter().enumerate() {
                        let i = 4 * (y * N + x);
                        let got = written[0][i..i + 4].iter().chain(&written[1][i..i + 4]).map(|&w| f64::from(f32::from_bits(w)));
                        far[who] += got.zip(right).map(|(g, r)| (g - r).powi(2)).sum::<f64>();
                    }
                    for v in 0..2 {
                        for i in 4 * (y * N + x)..4 * (y * N + x) + 4 {
                            far[2] += f64::from(f32::from_bits(theirs[v][i]) - f32::from_bits(ours[v][i])).powi(2);
                        }
                    }
                }
            }
            let [their, our, apart] = far.map(|f| (f / size).sqrt());
            eprintln!("cascade {cascade}, {milliseconds} ms: from the truth: translation {their:.2e}, {form} {our:.2e}; from each other {apart:.2e}");
            // The later the hour, the coarser a single-precision phase: the truth here and the card
            // round it apart (a wave of 20 radians a second has 7e4 of them in an hour, a float's
            // step there is 8e-3). The two programs must round it alike at any hour.
            if milliseconds < 1e5 {
                assert!(their < 1e-4, "the translation is not this pass");
            }
            assert!(apart < 1e-6, "{form}: apart from the translation");
        }
        last = Some(case);
    }
    rig.displaced = false;
    timed(&mut rig, ROWS, &translation, &native, &last.expect("a case"));
}
