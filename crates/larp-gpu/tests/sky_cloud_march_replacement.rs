//! The sky cube's cloud march (cf7a9d328289d2a8) as native code against its translation, on the
//! card, on what the game bound: three captured dispatches (`LARP_REPLAY` captures, read by
//! `native_harness::capture`) and made-up variants of them. Each form of the source
//! (`shaders/replace/cf7a9d328289d2a8.compute.hlsl`: the direct form with the constant views on
//! root views, and the plain form that reads them through the lists) must leave the
//! translation's bytes in every texel of both targets. What the game wrote is compared too and
//! reported, not required: see below.
//!
//! The captures hold zeros for the three constant views the translation reads through
//! root views, in every pass; the game's own output shows that they were not zero (it has air).
//! The shadow map's matrix and the camera's constants are taken from the frame's heap where
//! another pass of the same frame captured all of it; the atmosphere's bytes are in no capture,
//! so an Earth-like one is made up. Per captured moment the test runs: the capture as recorded
//! (no air: the legacy products with the amount of air are zeros), the capture "with air"
//! (the timings are taken on it), and variants.
//!
//! A variant keeps the capture's textures and changes what picks the program's paths: the
//! dispatch's groups (also a face past the cube's six), the face's size, origin and texel
//! step (so that 16 x 16 threads cover a face), the packed or plain target, the second sky
//! sample, the shadow's flag, the atmosphere and the shadow matrix (as recorded, the frame's,
//! or made up), deeper shadows, a dozen constants scaled a little, and planted zeros, negative
//! zeros, infinities, NaNs, denormals, tiny and huge values among the constants and in the
//! half-float maps (the ambient maps, the shadow map's level 1).
//!
//! Needs the title's console container, captures and dxc, which stay out of the repository:
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with cf7a9d328289d2a8.compute.cdxil>
//! set LARP_REPL_CAPTURES=<folder with m1, m2, m3, each with cf7a9d328289d2a8\pass.txt and data.bin>
//! set DXC=<dxc.exe>
//! cargo test --release -p larp-gpu --test sky_cloud_march_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_SCENES` (variants a capture, 40), `LARP_REPL_FIRST` (the first seed, 1),
//! `LARP_REPL_MOMENTS` (`m1,m2,m3`), `LARP_REPL_TIME=1` to time the forms in turns on the
//! captures (`LARP_REPL_ROUNDS`, 21), `LARP_REPL_FORMS` (extra forms as `name=DEFINE,DEFINE/...`; a
//! form named `probe...` is only timed, not compared: the source's timing probes).
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation, clippy::cast_precision_loss)]

mod native_harness;
use native_harness::capture::*;
use native_harness::*;

const HASH: &str = "cf7a9d328289d2a8";
const SOURCE: &str = "cf7a9d328289d2a8.compute.hlsl";

/// A planted float.
fn special(r: &mut Rng) -> u32 {
    match r.u(10) {
        0 | 1 => 0,
        2 => 0x8000_0000,
        3 => 0x7f80_0000,
        4 => 0xff80_0000,
        5 => 0x7fc0_0000 | r.u(0x003f_ffff),
        6 => 0x7fa0_0001,
        7 => 1 + r.u(0x007f_fffe),
        8 => r.f(1.0e-30, 1.0e-20).to_bits(),
        _ => r.f(1.0e18, 3.0e38).to_bits(),
    }
}

/// A planted half float.
fn special_half(r: &mut Rng) -> u16 {
    match r.u(8) {
        0 | 1 => 0,
        2 => 0x8000,
        3 => 0x7c00,
        4 => 0xfc00,
        5 => 0x7e00 | r.u(0x1ff) as u16,
        6 => 1 + r.u(0x3fe) as u16,
        _ => 0x7bff,
    }
}

/// Gives a pass an atmosphere (the constant view at entry 99 of table 0: kilometres, ground 6360,
/// top 6420, Rayleigh, Mie and ozone as the Earth's, an amount of air of one near the ground),
/// and with `matrices` a cloud shadow map's matrix and a world offset (entries 6 and 7 of table 1),
/// each constant times `scale()`.
///
/// The captures hold zeros for these three views, in every pass: their bytes are not
/// the game's (the game's own output shows air: its transmittances differ by colour). The
/// atmosphere's bytes are nowhere in the captures; the other two views' are in the frame's
/// heap where another pass of the frame captured all of it
/// (`Pass::root_constants_from_the_frames_heap`).
fn give_atmosphere(pass: &mut Pass, mut scale: impl FnMut() -> f32, matrices: bool) {
    let (air, shadow, camera) = (pass.entry_bytes(0, 99), pass.entry_bytes(1, 6), pass.entry_bytes(1, 7));
    let rows: [(usize, [f32; 4]); 10] = [
        (0x00, [0.0, 1.0, 0.0, 0.3]),
        (0x10, [0.08, 0.0, 0.0, 0.0]),
        (0x30, [8.0, 5.802e-3, 13.558e-3, 33.1e-3]),
        (0x40, [1.2, 3.996e-3, 3.996e-3, 3.996e-3]),
        (0x60, [4.4e-4, 4.4e-4, 4.4e-4, 0.8]),
        (0x70, [25.0, -0.666_667, 0.066_667, 2.666_667]),
        (0x80, [-0.066_667, 0.65e-3, 1.881e-3, 0.085e-3]),
        (0xb0, [0.0, 1.5, 0.4, 0.5]),
        (0xc0, [1.0, 0.6, 0.0, 0.0]),
        (0xe0, [5.0e-5, 1.0e-5, -3.4, 0.0]),
    ];
    for (at, row) in rows {
        for (k, v) in row.iter().enumerate() {
            pass.set_u(air.at + at + 4 * k, (v * scale()).to_bits());
        }
    }
    pass.set_u(air.at + 0x20, 6360.0f32.to_bits());
    pass.set_u(air.at + 0x50, 6420.0f32.to_bits());
    if matrices {
        for (at, row) in [(0x210usize, [2.0e-4f32, 0.0, 0.0, 0.5]), (0x220, [0.0, 2.0e-4, 0.0, 0.5]), (0x230, [0.0, 0.0, 1.0e-3, 0.1])] {
            for (k, v) in row.iter().enumerate() {
                pass.set_u(shadow.at + at + 4 * k, (v * scale()).to_bits());
            }
        }
        for (k, v) in [120.0f32, -80.0, 5.0].iter().enumerate() {
            pass.set_u(camera.at + 0xc0 + 4 * k, (v * scale()).to_bits());
        }
    }
}

/// What a variant changed, for the log.
struct Variant {
    pass: Pass,
    what: String,
}

/// Variant `seed` of a captured pass: of the capture as recorded (no air), or of `airy`, the
/// capture with the frame's shadow matrix and a made-up atmosphere.
fn variant(recorded: &Pass, airy: &Pass, seed: u64) -> Variant {
    let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut pass = if seed % 3 == 1 { airy.clone() } else { recorded.clone() };
    let sky = pass.entry_bytes(0, 101);
    let atmosphere = pass.entry_bytes(0, 99);
    let shadow = pass.entry_bytes(1, 6);
    let camera = pass.entry_bytes(1, 7);
    let view = pass.entry_bytes(0, 8);
    let mut what = String::new();

    // The face: 16 x 16 threads over it at every fourth texel, or a corner at every texel (the
    // 50 m step), sometimes an odd size; sometimes a seventh face and odd group counts.
    let every = r.chance(0.3);
    let size = if r.chance(0.25) { 33 + r.u(60) } else { 64 };
    pass.set_u(sky.at + 0xaf0, size);
    pass.set_u(sky.at + 0xaf4, if every { 1 } else { 4 });
    pass.set_u(sky.at + 0xaf8, if every { r.u(48) } else { r.u(4) });
    pass.set_u(sky.at + 0xafc, if every { r.u(48) } else { r.u(4) });
    pass.groups = match r.u(6) {
        0 => [3, 1, 7],
        1 => [1, 3, 6],
        _ => [2, 2, 6],
    };
    what += &format!("size {size} step {} groups {:?}", if every { 1 } else { 4 }, pass.groups);

    // The paths' switches.
    if r.chance(0.5) {
        let flags = pass.u(sky.at + 0x96c) ^ 32;
        pass.set_u(sky.at + 0x96c, flags);
        what += if flags & 32 == 0 { ", plain target" } else { ", packed target" };
    }
    if r.chance(0.4) {
        let w = pass.u(sky.at + 0x45c) ^ 0x8000_0000;
        pass.set_u(sky.at + 0x45c, w);
        what += ", second sky sample flipped";
    }
    if r.chance(0.4) {
        let flag = u32::from(pass.u(shadow.at + 0x3c) == 0);
        pass.set_u(shadow.at + 0x3c, flag);
        what += ", shadow flag flipped";
    }
    pass.set_u(sky.at + 0xb0c, r.next() as u32);

    // One variant in three keeps the capture as recorded (no air); one is of `airy`; one gets an
    // atmosphere, a shadow matrix and a world offset of its own, each constant scaled a little. Some
    // get an amount of air that is a denormal (is it zero or not: the host's compare decides, for
    // the native program's test as for the translation's products).
    if seed % 3 == 1 {
        what += ", air made up, the frame's shadow matrix";
    }
    if seed % 3 == 2 {
        give_atmosphere(&mut pass, || r.f(0.8, 1.25), true);
        what += ", air and shadow matrix made up";
    }
    if seed % 3 != 0 {
        if seed % 8 == 5 {
            pass.set_u(atmosphere.at + 0xc0, 1 + r.u(0x007f_fffe));
            pass.set_u(atmosphere.at + 0xc4, 1 + r.u(0x007f_fffe));
            what += " (a denormal amount of air)";
        }
        // Deeper shadows: more steps where the shadow map says no sun at all (the steps whose air
        // light and march toward the sun the native program leaves out).
        if r.chance(0.35) {
            for k in 0..4 {
                let v = pass.f(shadow.at + 0x230 + 4 * k) * 20.0;
                pass.set_u(shadow.at + 0x230 + 4 * k, v.to_bits());
            }
            what += ", shadows 20 times deeper";
        }
    }
    // A NaN in the cloud's extinction: what is left of the sun toward it is a NaN before its clamp,
    // also at steps whose march toward the sun the native program leaves out.
    if seed % 8 == 3 {
        pass.set_u(sky.at + 0x3b0, 0x7fc0_0000);
        what += ", NaN cloud extinction in red";
    }

    // A dozen of the sky's constants scaled a little: other step counts, heights, densities.
    for _ in 0..12 {
        let at = sky.at + 0x350 + 4 * r.u((0xd60 - 0x350) / 4) as usize;
        if (0xaf0..0xb00).contains(&(at - sky.at)) || at - sky.at == 0x96c || at - sky.at == 0xb0c {
            continue;
        }
        let v = pass.f(at);
        if v.is_normal() && v.abs() > 1.0e-6 && v.abs() < 1.0e9 {
            pass.set_u(at, (v * r.f(0.7, 1.4)).to_bits());
        }
    }

    // Planted values among the constants the program reads as floats.
    if r.chance(0.6) {
        let n = 1 + r.u(3);
        for _ in 0..n {
            let (name, at) = match r.u(8) {
                0..=3 => ("sky", sky.at + 0x350 + 4 * r.u((0xd60 - 0x350) / 4) as usize),
                4 | 5 => ("atmosphere", atmosphere.at + 4 * r.u(60) as usize),
                6 => ("shadow", shadow.at + 0x210 + 4 * r.u(12) as usize),
                _ => {
                    if r.chance(0.5) {
                        ("camera", camera.at + 0xc0 + 4 * r.u(3) as usize)
                    } else {
                        ("view", view.at + [600usize, 604, 1996, 2000, 2004][r.u(5) as usize])
                    }
                }
            };
            let skip = name == "sky" && ((0xaf0..0xb00).contains(&(at - sky.at)) || at - sky.at == 0x96c || at - sky.at == 0xb0c);
            if !skip {
                let v = special(&mut r);
                pass.set_u(at, v);
                what += &format!(", {name}+{:#x} = {v:#010x}", at - [sky.at, atmosphere.at, shadow.at, camera.at, view.at][["sky", "atmosphere", "shadow", "camera", "view"].iter().position(|n| *n == name).unwrap()]);
            }
        }
    }

    // Planted halves in the half-float maps: the two ambient maps' first slices and the shadow
    // map's level 1 (the level the program samples).
    if r.chance(0.4) {
        for (entry, sub) in [(36u32, 0usize), (31, 0), (64, 1)] {
            let res = pass.entry_texture(0, entry);
            let Res::Texture { subs, format, .. } = &pass.res[res] else { unreachable!() };
            assert_eq!(*format, 10, "the map at entry {entry} holds half floats");
            let s = subs[sub].clone();
            let texels = (s.w * s.h) as usize;
            for _ in 0..(texels / 16).max(4) {
                let (x, y, c) = (r.u(s.w) as usize, r.u(s.h) as usize, r.u(4) as usize);
                let at = s.before.at + y * s.pitch as usize + x * 8 + c * 2;
                let h = special_half(&mut r);
                pass.data[at..at + 2].copy_from_slice(&h.to_le_bytes());
            }
        }
        what += ", planted halves in the maps";
    }
    Variant { pass, what }
}

/// How many texels of a run's outputs are not zero (to see that a scene does something).
fn lit(out: &[Vec<u8>]) -> usize {
    out.iter().map(|o| o.chunks_exact(4).filter(|c| c.iter().any(|b| *b != 0)).count()).sum()
}

/// The texels a dispatch of `groups` writes in the two targets of 64 x 64 x 6 (the rest of a run's
/// outputs is what the targets held before, the same for every form).
fn written(groups: [u32; 3]) -> usize {
    (groups[0] * 8).min(64) as usize * (groups[1] * 8).min(64) as usize * groups[2].min(6) as usize * 2
}

fn texels(out: &[Vec<u8>]) -> usize {
    out.iter().map(|o| o.len() / 4).sum()
}

#[test]
#[ignore = "needs the card, the console container, the captures and dxc"]
fn the_native_cloud_march_leaves_the_translations_bytes() {
    let captures = std::path::PathBuf::from(std::env::var_os("LARP_REPL_CAPTURES").expect("LARP_REPL_CAPTURES: the folder of captured moments"));
    let number = |name: &str, default: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let scenes = number("LARP_REPL_SCENES", 40);
    let first = number("LARP_REPL_FIRST", 1);
    let moments = std::env::var("LARP_REPL_MOMENTS").unwrap_or_else(|_| "m1,m2,m3".into());

    let mut gpu = Gpu::new();
    let t = translate_as_card(&gpu, &console_program(HASH));
    println!("{HASH}: translation {} bytes", t.dxil.len());
    println!("  user data {:?}; root SRVs {:?}; direct constants {:?}", t.user_data, t.root_srvs, t.direct_constants);
    println!("  static samplers {:?}", t.static_samplers);
    let root = root_signature(&gpu, &t);
    let mut forms = vec![
        ("translation".to_string(), pipeline(&gpu, &root, &t.dxil)),
        ("native, direct".to_string(), pipeline(&gpu, &root, &compile(SOURCE, &["LARP_DIRECT_CONSTANTS=1"]))),
        ("native, lists".to_string(), pipeline(&gpu, &root, &compile(SOURCE, &[]))),
    ];
    if let Ok(extra) = std::env::var("LARP_REPL_FORMS") {
        for form in extra.split('/').filter(|f| !f.is_empty()) {
            let (name, defines) = form.split_once('=').unwrap_or((form, ""));
            let defines: Vec<&str> = defines.split(',').filter(|d| !d.is_empty()).collect();
            forms.push((name.to_string(), pipeline(&gpu, &root, &compile(SOURCE, &defines))));
        }
    }

    let mut failed = 0usize;
    let (mut runs, mut compared, mut lit_texels, mut covered) = (0usize, 0usize, 0usize, 0usize);
    for moment in moments.split(',') {
        let recorded = Pass::load(&captures.join(moment).join(HASH));
        // The capture as recorded (zeros in the three root-view constant views: no air).
        {
            let placed = place_pass(&mut gpu, &recorded, &t);
            let want = run_pass(&mut gpu, &t, &root, &forms[0].1, &placed);
            let off = byte_differences(&format!("{moment} as recorded: translation against the game"), &want, &recorded.game_wrote());
            println!("{moment} as recorded: groups {:?}, frame {}, {} texels in {} outputs, {} not zero; the translation against the game's own output: {off} texels differ (the capture's root-view constants are zeros, not the game's)", recorded.groups, recorded.frame, texels(&want), want.len(), lit(&want));
            for (name, pso) in forms[1..].iter().filter(|f| !f.0.starts_with("probe")) {
                let got = run_pass(&mut gpu, &t, &root, pso, &placed);
                let off = byte_differences(&format!("{moment} as recorded: {name}"), &want, &got);
                println!("{moment} as recorded: {name}: {off} texels differ from the translation");
                failed += off;
                runs += 1;
                compared += texels(&want);
                covered += written(recorded.groups);
            }
            lit_texels += lit(&want);
        }

        // The capture with the shadow map's matrix and the camera's constants from the frame's heap
        // (where a pass of the same frame holds it), and an atmosphere made up: the air's part runs.
        // The timings are taken here.
        let mut airy = recorded.clone();
        let from = airy.root_constants_from_the_frames_heap(&captures.join(moment));
        give_atmosphere(&mut airy, || 1.0, from.is_empty());
        {
            let placed = place_pass(&mut gpu, &airy, &t);
            let want = run_pass(&mut gpu, &t, &root, &forms[0].1, &placed);
            let off = byte_differences(&format!("{moment} with air: translation against the game"), &want, &airy.game_wrote());
            println!("{moment} with air: shadow matrix and camera constants from {from:?}, a made-up atmosphere; {} of {} texels not zero; the translation against the game's own output: {off} texels differ (the game's atmosphere is not in the capture)", lit(&want), texels(&want));
            for (name, pso) in forms[1..].iter().filter(|f| !f.0.starts_with("probe")) {
                let got = run_pass(&mut gpu, &t, &root, pso, &placed);
                let off = byte_differences(&format!("{moment} with air: {name}"), &want, &got);
                println!("{moment} with air: {name}: {off} texels differ from the translation");
                failed += off;
                runs += 1;
                compared += texels(&want);
                covered += written(airy.groups);
            }
            lit_texels += lit(&want);

            if std::env::var_os("LARP_REPL_TIME").is_some() {
                let rounds = number("LARP_REPL_ROUNDS", 21) as usize;
                // Keep the card busy first, then size a list to about 10 ms.
                let mut one = 0.0;
                for _ in 0..6 {
                    one = time(&mut gpu, &t, &root, &forms[0].1, &placed.scene, &placed.placed, 20, 1);
                }
                let times = ((10.0 / one) as u32).clamp(4, 400);
                let mut ms = vec![Vec::new(); forms.len()];
                for _ in 0..rounds {
                    for (i, (_, pso)) in forms.iter().enumerate() {
                        ms[i].push(time(&mut gpu, &t, &root, pso, &placed.scene, &placed.placed, times, 1));
                    }
                }
                println!("{moment} with air: card time a dispatch, {rounds} rounds in turns, {times} dispatches a list (ms: median, least .. most)");
                let mut base_median = 0.0;
                for (i, (name, _)) in forms.iter().enumerate() {
                    ms[i].sort_by(f64::total_cmp);
                    let median = ms[i][ms[i].len() / 2];
                    if i == 0 {
                        base_median = median;
                    }
                    println!("  {name:<18} {median:.4}  {:.4} .. {:.4}   x{:.3}", ms[i][0], ms[i][ms[i].len() - 1], median / base_median);
                }
            }
        }
        for seed in first..first + scenes {
            let v = variant(&recorded, &airy, seed);
            let placed = place_pass(&mut gpu, &v.pass, &t);
            let want = run_pass(&mut gpu, &t, &root, &forms[0].1, &placed);
            let mut line = format!("{moment} seed {seed}: writes {} texels;", written(v.pass.groups));
            for (name, pso) in forms[1..].iter().filter(|f| !f.0.starts_with("probe")) {
                let got = run_pass(&mut gpu, &t, &root, pso, &placed);
                let off = byte_differences(&format!("{moment} seed {seed}: {name}"), &want, &got);
                line += &format!(" {name}: {off} differ;");
                failed += off;
                runs += 1;
                compared += texels(&want);
                covered += written(v.pass.groups);
            }
            lit_texels += lit(&want);
            println!("{line} [{}]", v.what);
        }
    }
    println!("{runs} runs compared with the translation: {compared} texels read back, {covered} of them written by the dispatches; {lit_texels} texels of the translations' outputs not zero; {failed} differ");
    assert_eq!(failed, 0, "texels differ");
}
