//! A console wave of 64 lanes that decides for its tile, run as two host waves of 32: the
//! rules of `LARP_WAVE_EXACT` ([`super::wave_exact`]) against the console's 64 lanes.
//!
//! The fixture is the shape of the title's tiled programs: behind a per-lane test (the lanes of
//! a partly filled tile), the wave counts the lanes that hold a flag, reads the first lane's
//! datum and takes the lanes' ballot as a number, and every lane goes by those. Each half of
//! the wave on its own ([`lower::with_local_waves_any`], the form the ladder ended in before)
//! counts its own lanes and reads its own first lane, which is what drew half-tile blocks.
//!
//! - Translated, any host: the census ([`super::census`]) calls the old form approximate and
//!   the forms of the rule exact, and the rule's ladder does not end in an approximate form.
//! - On the card (Windows; hardware and WARP, 32-lane waves): each form's dword per lane
//!   against the console's, for full, partly filled and empty tiles. The old form must differ
//!   (the control); lane pairs (a host wave that is the console's 64 lanes) and the halves
//!   that exchange must both equal it.
#![cfg(windows)]

use super::census::{Form, Report, Verdict};
use super::partial_wave_tests::{
    lanes_here, s_and_saveexec_vcc64, s_cbranch_execz, s_or_exec64, translated_by, vop1, vop2, vopc,
};
use super::{HostShader, lower};
use crate::ShaderError;

const VCC: u32 = 106;

/// SOP1 `s_bcnt1_i32_b64 s<sdst>, s[src:src+1]`.
const fn s_bcnt1_i32_b64(sdst: u32, src: u32) -> u32 {
    0xBE80_0000 | sdst << 16 | 0x10 << 8 | src
}

/// SOP1 `s_mov_b32 s<sdst>, s<src>`.
const fn s_mov_b32(sdst: u32, src: u32) -> u32 {
    0xBE80_0000 | sdst << 16 | 0x03 << 8 | src
}

/// The tile's decision. Root constants: lane `l` is in the tile where `l ^ s3 < s0`
/// ([`lanes_here`]); its datum is `d(l) = (h ^ h >> 3) & 7`, `h = l * s1`; lane `s2` alone
/// stores. Behind the test, as the whole wave: the count of the lanes with `d == 0`, the first
/// lane's datum, and (`ballot`) the low word of those lanes' mask; every lane of the tile
/// takes `count | first << 8 | ballot << 16`, a lane outside it 0.
fn tile_decision(ballot: bool) -> Vec<u32> {
    let mut region = vec![
        vopc(0xC2, 128, 8),          // v_cmp_eq_u32 vcc, 0, v8
        s_bcnt1_i32_b64(7, VCC),     // s_bcnt1_i32_b64 s7, vcc
        vop1(0x02, 6, 256 + 8),      // v_readfirstlane_b32 s6, v8
        vop1(0x01, 1, 7),            // v_mov_b32 v1, s7
        vop1(0x01, 11, 6),           // v_mov_b32 v11, s6
        vop2(0x1A, 11, 11, 128 + 8), // v_lshlrev_b32 v11, 8, v11
        vop2(0x1C, 1, 1, 256 + 11),  // v_or_b32 v1, v11, v1
    ];
    if ballot {
        region.extend([
            s_mov_b32(14, VCC),           // s_mov_b32 s14, vcc_lo
            vop1(0x01, 11, 14),           // v_mov_b32 v11, s14
            vop2(0x1A, 11, 11, 128 + 16), // v_lshlrev_b32 v11, 16, v11
            vop2(0x1C, 1, 1, 256 + 11),   // v_or_b32 v1, v11, v1
        ]);
    }
    let mut body = vec![
        vop2(0x0B, 8, 0, 1),        // v_mul_u32_u24 v8, s1, v0
        vop2(0x16, 9, 8, 128 + 3),  // v_lshrrev_b32 v9, 3, v8
        vop2(0x1D, 8, 8, 256 + 9),  // v_xor_b32 v8, v9, v8
        vop2(0x1B, 8, 8, 128 + 7),  // v_and_b32 v8, 7, v8
        vop1(0x01, 1, 128),         // v_mov_b32 v1, 0
        vop2(0x1D, 10, 0, 3),       // v_xor_b32 v10, s3, v0
        vopc(0xC4, 0, 10),          // v_cmp_gt_u32 vcc, s0, v10
        s_and_saveexec_vcc64(12),   // s_and_saveexec_b64 s[12:13], vcc
        s_cbranch_execz(region.len() as u32),
    ];
    body.extend(region);
    body.extend([
        s_or_exec64(12),   // s_or_b64 exec, exec, s[12:13]
        vopc(0xD2, 2, 0),  // v_cmpx_eq_u32 s2, v0
    ]);
    body
}

/// The console's dword for [`tile_decision`] with root constants `c`.
fn console(c: [u32; 4], ballot: bool) -> u32 {
    let here = lanes_here(c);
    let d = |l: u32| {
        let h = l.wrapping_mul(c[1] & 0xFF_FFFF);
        (h ^ h >> 3) & 7
    };
    if c[2] >= 64 || here >> c[2] & 1 == 0 {
        return 0;
    }
    let flagged: u64 = (0..64u32).filter(|&l| here >> l & 1 != 0 && d(l) == 0).fold(0, |m, l| m | 1 << l);
    let first = d(here.trailing_zeros());
    let mut want = flagged.count_ones() | first << 8;
    if ballot {
        want |= (flagged as u32) << 16;
    }
    want
}

/// The fixture through the ladder under `LARP_WAVE_EXACT` = `bits`, on a host of 32-lane waves.
fn by_ladder(bits: u32, ballot: bool) -> Result<HostShader, ShaderError> {
    let was = super::TEST_WAVE_EXACT.replace(Some(bits));
    let r = translated_by(&tile_decision(ballot), true, super::emit);
    super::TEST_WAVE_EXACT.set(was);
    r
}

/// The fixture in one form alone, on a host of 32-lane waves: each half on its own (the old
/// last form), two console lanes to a thread, or the branch taken by the whole wave.
fn by_form(form: Form, ballot: bool) -> Result<HostShader, ShaderError> {
    translated_by(&tile_decision(ballot), true, |c, native, p, st, io, res| {
        super::census::attempt(form, false, || match form {
            Form::LocalAny => lower::with_local_waves_any(|| super::emit_program(c, native, p, st, io, res)),
            Form::LanePairs => super::lane_pairs(c, native, p),
            Form::WidenLast => super::widen(c, native, p, false, Some((st, io, res))),
            _ => unreachable!("not a form of this test"),
        })
        .map(|(shader, _)| shader)
    })
}

fn report(shader: &HostShader) -> Report {
    Report::unpack(shader.waves)
}

#[test]
fn the_census_calls_each_half_for_itself_approximate_and_the_rules_forms_exact() {
    for ballot in [false, true] {
        let old = by_form(Form::LocalAny, ballot).expect("each half on its own");
        assert_eq!(report(&old).verdict(), Verdict::Approximate, "{}", report(&old).text());
        for form in [Form::LanePairs, Form::WidenLast] {
            let exact = by_form(form, ballot).unwrap_or_else(|e| panic!("{form:?}: {e}"));
            assert_eq!(report(&exact).form, form);
            assert_eq!(report(&exact).verdict(), Verdict::Exact, "{form:?}: {}", report(&exact).text());
        }
    }
}

#[test]
fn the_rule_ends_in_no_approximate_form() {
    for ballot in [false, true] {
        for bits in [0, super::WAVE_EXACT_DEFAULT, 15] {
            let shader = by_ladder(bits, ballot).unwrap_or_else(|e| panic!("LARP_WAVE_EXACT={bits}: {e}"));
            let r = report(&shader);
            eprintln!("LARP_WAVE_EXACT={bits} ballot={ballot}: {}", r.text());
            assert_ne!(r.form, Form::None, "a console wave in two host waves");
            if bits != 0 {
                assert!(r.verdict() <= Verdict::Idle, "LARP_WAVE_EXACT={bits}: {}", r.text());
            }
        }
    }
}

/// Full, partly filled and empty tiles, each read at a lane of the lower and of the upper
/// half: `[lanes, multiplier, the lane that stores, xor]`.
fn cases() -> Vec<[u32; 4]> {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u32
    };
    let mut cases = Vec::new();
    // full tiles; empty tiles; the lower half alone, the upper half alone; one lane; a tile cut
    // across both halves
    for (lanes, xor) in [(64, 0), (0, 0), (32, 0), (32, 32), (1, 0), (1, 63), (1, 32), (40, 0), (40, 63), (10, 32), (50, 21)] {
        for mul in [5, 13, 0x0A57] {
            for at in [0, 7, 31, 32, 40, 63] {
                cases.push([lanes, mul, at, xor]);
            }
        }
    }
    for _ in 0..160 {
        cases.push([next() % 65, 1 + next() % 0xFFFF, next() % 64, next() % 64]);
    }
    cases
}

/// On each SM 6.6 device with 32-lane waves: the fixture's forms against the console's lanes.
#[test]
fn the_halves_of_a_tile_decide_as_the_console_wave_on_the_card() {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE_D3D12_OPTIONS1, D3D12_FEATURE_DATA_D3D12_OPTIONS1};

    let cases = cases();
    let _one = super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ran = 0;
    for (label, warp) in [("hardware", false), ("warp", true)] {
        let host = match super::buffer_tests::gpu::device(warp) {
            Ok(host) => host,
            Err(e) => {
                eprintln!("no SM 6.6 {label} device ({e}); skipped");
                continue;
            }
        };
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        // SAFETY: the structure is the feature's, and lives through the call.
        let lanes = unsafe {
            host.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut o1).cast(), size_of_val(&o1) as u32)
        }
        .map(|()| (o1.WaveLaneCountMin, o1.WaveLaneCountMax));
        if !matches!(lanes, Ok((min, max)) if min <= 32 && 32 <= max) {
            eprintln!("{label}: no 32-lane waves ({lanes:?}); skipped");
            continue;
        }
        for ballot in [false, true] {
            let differ = |shader: &HostShader, what: &str| -> Vec<String> {
                let got = super::buffer_tests::gpu::run(&host, shader, &cases, None)
                    .unwrap_or_else(|e| panic!("{label} {what}: {e}"));
                cases
                    .iter()
                    .zip(got)
                    .filter(|&(&c, got)| got != console(c, ballot))
                    .map(|(&c, got)| {
                        format!("lanes {:#018x} at lane {}: {got:#x}, the console {:#x}", lanes_here(c), c[2], console(c, ballot))
                    })
                    .collect()
            };
            // the control: each half for itself must NOT be the console's wave
            let old = by_form(Form::LocalAny, ballot).expect("each half on its own");
            let wrong = differ(&old, "each half on its own");
            assert!(!wrong.is_empty(), "{label}: the control (each half on its own) equals the console's wave: the test tells nothing");
            // every case it gets wrong is a tile cut across the halves or read from the other half
            eprintln!("{label} ballot={ballot}: each half on its own differs in {} of {} cases, e.g. {}", wrong.len(), cases.len(), wrong[0]);
            for (what, shader) in [
                ("lane pairs", by_form(Form::LanePairs, ballot)),
                ("wide branches", by_form(Form::WidenLast, ballot)),
                ("the ladder under the rule", by_ladder(super::WAVE_EXACT_DEFAULT, ballot)),
                ("the ladder without it", by_ladder(0, ballot)),
            ] {
                let shader = shader.unwrap_or_else(|e| panic!("{what}: {e}"));
                let wrong = differ(&shader, what);
                assert!(
                    wrong.is_empty(),
                    "{label} ballot={ballot} {what} ({}): {} of {} cases differ, e.g. {}",
                    report(&shader).text(),
                    wrong.len(),
                    cases.len(),
                    wrong[0]
                );
                eprintln!("{label} ballot={ballot}: {what} ({}) equals the console's wave in {} cases", report(&shader).text(), cases.len());
            }
            ran += 1;
        }
    }
    if ran == 0 {
        eprintln!("no SM 6.6 device with 32-lane waves; not run");
    }
}
