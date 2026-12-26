//! CS_ProjDecalResolve_Scalarized (e4a9f58e3acfcf7b), whose console program does not translate for
//! waves of 32 lanes: the replacement against the console's own code, run lane by lane from its
//! listing by `tools/console-wave/` on the same made-up decals.
//!
//! `LARP_DECAL_CASES`: folders `tools/console-wave/decal_scene.py` wrote, `;`-joined.
//! `LARP_DECAL_NATIVE`: the compiled replacement, or `label=file;label=file`.
//! `LARP_DECAL_SAVE=1`: writes each target the replacement leaves into the case's folder.
//!
//! Every target is compared texel by texel with what the console leaves: with 0 for a quad
//! neighbour that is not in EXEC (`ds_swizzle_b32` as the ISA has it) and with its register as it
//! stands. The reciprocals, roots, logarithms and exponentials are not the console's to the bit in
//! either, so a texel counts where it lies further than `LARP_DECAL_FAR` (2e-4) off.
#![cfg(all(windows, feature = "host"))]

mod pair_rig;
use larp_shader::RootType;
use larp_shader::emit::{self, HostShader, StaticSampler, UserData};
use pair_rig::{Case, Rig, View};
use std::path::Path;

fn words(path: &Path) -> Vec<u32> {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
}

fn texels(path: &Path) -> Vec<[f32; 4]> {
    words(path).chunks_exact(4).map(|c| [0, 1, 2, 3].map(|i| f32::from_bits(c[i]))).collect()
}

/// The interface the layer gives the replacement (its `.interface` file and the console layout).
fn interface() -> HostShader {
    let sampler = [0x92, 0x00c0_0000, 0x1450_0000, 0];
    let table = |index, slot| UserData { index, slot, root: RootType::Table, dword: 0 };
    HostShader {
        stage: larp_shader::HwStage::Cs,
        dxil: Vec::new(),
        user_data: vec![table(4, 0), table(5, 1), UserData { index: 8, slot: 0, root: RootType::Other(emit::USER_GROUP_BASE), dword: 0 }],
        samplers: vec![sampler],
        static_samplers: vec![StaticSampler::from_words_for(sampler, false)],
        root_cbvs: Vec::new(),
        root_srvs: vec![emit::SLOT_TABLES, emit::SLOT_SHIFTS, emit::SLOT_STRIDES],
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0; 2],
        waves: [0; 2],
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        direct_constants: Vec::new(),
    }
}

/// The case in `dir`, and the byte in table 1 of each target, in the order they are read back.
fn case(dir: &Path) -> (Case, Vec<(u32, u32)>) {
    let text = std::fs::read_to_string(dir.join("scene.txt")).expect("a case's scene.txt");
    let mut c = Case {
        views: Vec::new(),
        lists: Vec::new(),
        constants: Vec::new(),
        tables: vec![0, 1024 * 32],
        root_constants: Vec::new(),
        group_base: 0,
        groups: 1,
        groups_y: 1,
        groups_z: 1,
    };
    let mut targets = Vec::new();
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        let n = |i: usize| w[i].parse::<u32>().unwrap();
        let view = match w[0] {
            "groups" => {
                c.groups = n(1);
                continue;
            }
            "lists" => {
                c.lists = (1..w.len()).map(n).collect();
                continue;
            }
            "raw" => View::RawRead(words(&dir.join(w[2]))),
            "raw_rw" => View::Raw(words(&dir.join(w[2]))),
            "tex" => View::Texture([n(3), n(4)], texels(&dir.join(w[2]))),
            "tex_rw" => {
                targets.push((w[5][3..].parse().unwrap(), n(3)));
                View::TextureFilled([n(3), n(4)], texels(&dir.join(w[2])))
            }
            other => panic!("{other}?"),
        };
        if w[0] == "raw_rw" {
            targets.push((0, 0));
        }
        c.views.push((n(1), view));
    }
    (c, targets)
}

#[test]
fn the_replacement_leaves_what_the_console_leaves() {
    let (Ok(cases), Ok(native)) = (std::env::var("LARP_DECAL_CASES"), std::env::var("LARP_DECAL_NATIVE")) else {
        eprintln!("native_decal_resolve: LARP_DECAL_CASES and LARP_DECAL_NATIVE are not set, nothing compared");
        return;
    };
    let far: f32 = std::env::var("LARP_DECAL_FAR").ok().and_then(|v| v.parse().ok()).unwrap_or(2e-4);
    let shader = interface();
    let mut rig = Rig::new();
    let mut apart = Vec::new();
    for program in native.split(';').filter(|p| !p.is_empty()) {
        let (label, file) = program.split_once('=').unwrap_or(("native", program));
        let dxil = std::fs::read(file).expect("the compiled replacement");
        for dir in cases.split(';').filter(|d| !d.is_empty()) {
            let (c, targets) = case(Path::new(dir));
            let ran = rig.run(&shader, &dxil, &c);
            let mut line = format!("{label} {dir}:");
            let mut changed = 0;
            for (&(at, width), got) in targets.iter().zip(&ran.written).filter(|t| t.0.0 != 0) {
                let before = c.views.iter().find_map(|v| match &v.1 {
                    View::TextureFilled(_, t) if targets.iter().filter(|x| x.0 != 0).position(|x| x.0 == at) == c.views.iter().filter(|w| matches!(w.1, View::TextureFilled(..))).position(|w| w.0 == v.0) => Some(t),
                    _ => None,
                });
                let before = before.expect("the target's texels before");
                if std::env::var_os("LARP_DECAL_SAVE").is_some() {
                    std::fs::write(Path::new(dir).join(format!("replacement-{label}-{at}.bin")), pair_rig::words(got)).unwrap();
                }
                let mut say = format!(" [{at:#x}");
                for swizzle in ["zero", "stale"] {
                    let want = words(&Path::new(dir).join(format!("{swizzle}{at}.bin")));
                    let mut worst = (0.0f32, 0usize);
                    let mut count = 0;
                    for (i, (a, b)) in want.chunks_exact(4).zip(got.chunks_exact(4)).enumerate() {
                        let off = (0..4)
                            .map(|k| (f32::from_bits(a[k]) - f32::from_bits(b[k])).abs())
                            .map(|d| if d.is_nan() { f32::MAX } else { d })
                            .fold(0.0, f32::max);
                        count += usize::from(off > far);
                        if off > worst.0 {
                            worst = (off, i);
                        }
                    }
                    if swizzle == "zero" && count > 0 {
                        apart.push(format!("{label} {dir} {at:#x}"));
                    }
                    say += &format!(" {swizzle}: {count} texels off, at most {:.1e} at {},{};", worst.0, worst.1 as u32 % width, worst.1 as u32 / width);
                }
                changed += got.chunks_exact(4).zip(before).filter(|(a, b)| (0..4).any(|k| a[k] != b[k].to_bits())).count();
                line += &format!("{say}]");
            }
            println!("{line} texels written with another value: {changed}");
            assert!(changed > 0, "{dir}: the replacement changed nothing, so nothing is compared");
        }
    }
    println!("further off than {far} from the console with 0 for idle neighbours: {apart:?}");
}
