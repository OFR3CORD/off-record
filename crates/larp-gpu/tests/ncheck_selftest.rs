//! The checker checks itself before it judges a native program: the counting with no card, and
//! on the card three forms of one small program through the whole path a comparison takes
//! (the scene placed, the outputs put back by a copy, the dispatch, the read-back, the
//! count, the checker's line). The form that leaves one word unwritten and the form with a
//! wrong last word must each differ in exactly that word, in every scene; the same code
//! compiled again must differ in none; and the reference must hold the words worked out here.
//! A checker that cannot fail these two says nothing about any other program (12-23: a reset
//! copy landed after a fast program's stores, and a FAIL was reported that was the rig's).
//!
//! ```text
//! set DXC=<dxc.exe>
//! cargo test -p larp-gpu --test ncheck_selftest -- --include-ignored --nocapture --test-threads=1
//! ```
#![cfg(windows)]
#![allow(clippy::too_many_lines, clippy::cast_possible_truncation)]

use std::path::Path;

use larp_shader::RootType;
use larp_shader::emit::{self, HostShader, UserData};

mod native_harness;
use native_harness::*;

/// What the checker's command calls the self-test's program in its lines.
const NAME: &str = "ncheck-selftest";
/// What the target holds before a run.
const BEFORE: u32 = 0x7fc0_dead;

/// The self-test program's interface, made by hand as a translation's is: one user-data dword
/// (table 0's list) and the lists' root view.
fn interface(code: &[u8]) -> HostShader {
    HostShader {
        stage: larp_shader::HwStage::Cs,
        dxil: code.to_vec(),
        user_data: vec![UserData { index: 0, slot: 0, root: RootType::Table, dword: 0 }],
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: vec![emit::SLOT_TABLES],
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

fn word(x: u32, y: u32) -> u32 {
    y.wrapping_mul(0x9e37_79b9) ^ x.wrapping_mul(0x85eb_ca6b) ^ 0x0123_4567
}

#[test]
fn the_counting_sees_one_word() {
    ncheck::count_selftest();
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6 and dxc (DXC)"]
fn a_word_left_unwritten_and_a_wrong_last_word_fail_on_the_card() {
    let mut gpu = Gpu::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ncheck");
    let good = compile_at(&dir, "selftest.compute.hlsl", &[]);
    let host = interface(&good);
    name_program(NAME, &host, false);
    let translation = form(&gpu, "translation", &host, &good, false);
    let again = form(&gpu, "good", &host, &compile_at(&dir, "selftest.compute.hlsl", &["NCHECK_AGAIN=1"]), false);
    let unwritten = form(&gpu, "unwritten", &host, &compile_at(&dir, "selftest.compute.hlsl", &["NCHECK_UNWRITTEN=1"]), false);
    let wrong_last = form(&gpu, "wrong-last", &host, &compile_at(&dir, "selftest.compute.hlsl", &["NCHECK_WRONG_LAST=1"]), false);

    let mut scenes = 0;
    for (w, h) in [(8u32, 8u32), (37, 21), (64, 64), (255, 257), (1280, 720)] {
        let s = Scene {
            entries: vec![((0, 0), View::RwTex(Tex::filled(Fmt::R32U, w, h, BEFORE)))],
            groups: [w.div_ceil(8), h.div_ceil(8), 1],
            root_constants: Vec::new(),
        };
        let placed = place(&mut gpu, &s);
        let expected: Vec<u32> = (0..h).flat_map(|y| (0..w).map(move |x| word(x, y))).collect();
        let hole = (2 * w + 3) as usize;
        // Several times, the wrong forms between the right ones: each run must find the target
        // as the scene made it (the copy that puts it back lands before the dispatch, and no
        // earlier run's words are left), and write it whole before it is read.
        for round in 0..4 {
            let want = run_form(&mut gpu, &translation, &s, &placed);
            assert_eq!(want.len(), 1, "one output");
            assert!(want[0] == expected, "{w} x {h} round {round}: the reference does not hold the words worked out here");

            let got = run_form(&mut gpu, &unwritten, &s, &placed);
            let apart: Vec<usize> = (0..expected.len()).filter(|&i| got[0][i] != want[0][i]).collect();
            assert_eq!(apart, [hole], "{w} x {h} round {round}: the unwritten word is not the one difference seen");
            assert_eq!(got[0][hole], BEFORE, "{w} x {h} round {round}: the unwritten word is not what the target held before");

            let got = run_form(&mut gpu, &again, &s, &placed);
            assert_eq!(differences(&format!("{w} x {h} round {round}, the same code again"), &want[0], &got[0]), 0);

            let got = run_form(&mut gpu, &wrong_last, &s, &placed);
            let apart: Vec<usize> = (0..expected.len()).filter(|&i| got[0][i] != want[0][i]).collect();
            assert_eq!(apart, [expected.len() - 1], "{w} x {h} round {round}: the wrong last word is not the one difference seen");
            scenes += 1;
        }
    }
    ncheck::note(NAME, &format!("PASS: {scenes} scenes, each wrong form seen in exactly its one word"));
}
