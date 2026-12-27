//! Reads of a lane the console has off. `ds_swizzle_b32` and `ds_bpermute_b32` give 0, whatever its
//! register holds (`Lower::exec_lane`); DPP and `v_permlane16_b32` go by their bits (`Lower::named_lane`):
//! 0, the register, or no write at all. Each rule is as an RDNA 2 card answers
//! (`tests/lanes_off`).
//!
//! The fixture is the shape of the title's (CS_GenerateShadowMasksCheckerboard's hair program
//! 47608b6c13152cd1 at 0x59cc: `v_cmpx_ne_u32`, `s_cbranch_execz`, `ds_bpermute_b32`): every
//! lane holds a number that names it, a lane test narrows EXEC, and the lanes that go on read
//! another lane's number. The source lane goes on too (its number), or does not: behind a
//! branch that leads it past the read, or at the read with its EXEC bit clear. A host that is
//! asked for a lane that is not there may answer with the lane's register: that is its number
//! here, so the fault shows.
//!
//! - Translated, any host: a read asks which lanes are there only where it needs the answer.
//! - On the card (Windows; hardware and WARP): each lane's result against the console's.

use super::HostShader;
use super::partial_wave_tests::{
    ops, s_and_saveexec_vcc64, s_cbranch_execz, s_or_exec64, translated_wave, vop1, vop2, vopc,
};

const VCC_LO: u32 = 106;
const EXEC_LO: u32 = 126;
/// What a lane that does not read keeps.
const KEPT: u32 = 0xDEAD_0000;

/// Which lanes are at the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Here {
    /// Every lane, all in EXEC.
    Every,
    /// Every lane, some with their EXEC bit clear (no branch).
    Guard,
    /// Those in EXEC: a branch leads past the read when none is, and the host takes it lane by
    /// lane.
    Branch,
    /// As `Branch`, the whole behind a scalar branch, which every lane takes or none.
    Scalar,
    /// As `Branch`, the whole on the side of a branch on a lane mask that the console's wave takes
    /// when no lane has its bit (`s_cbranch_vccz`): every lane comes along, which EXEC does not
    /// say (47608b6c13152cd1 at 0x5888).
    NoneSet,
    /// In a loop of two rounds that lanes leave on EXEC: the second round has only those in EXEC.
    /// (In the first every lane reads.)
    Loop,
}

/// How a lane names the one it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// `ds_swizzle_b32` within each quad: lanes 3, 2, 1, 0.
    Quad,
    /// `ds_swizzle_b32` with xor 16.
    Xor16,
    /// `ds_bpermute_b32` of lane `(7 l + 3) & 31` of the same 32.
    Permute,
    /// `v_mov_b32` with DPP16 within each quad, `bound_ctrl` and `fi`: lanes 3, 2, 1, 0.
    Dpp { bound: bool, fetch: bool },
    /// `v_mov_b32` with DPP8, `fi`: lanes 1, 0, 3, 2, 5, 4, 7, 6 of each eight.
    Dpp8 { fetch: bool },
    /// `v_permlane16_b32` of the first lane of each 16, `op_sel` 0 and 1.
    Permlane { fetch: bool, zero: bool },
}

const HERE: [Here; 6] = [Here::Every, Here::Guard, Here::Branch, Here::Scalar, Here::NoneSet, Here::Loop];
const READS: [Read; 13] = [
    Read::Quad,
    Read::Xor16,
    Read::Permute,
    Read::Dpp { bound: false, fetch: false },
    Read::Dpp { bound: true, fetch: false },
    Read::Dpp { bound: false, fetch: true },
    Read::Dpp { bound: true, fetch: true },
    Read::Dpp8 { fetch: false },
    Read::Dpp8 { fetch: true },
    Read::Permlane { fetch: false, zero: false },
    Read::Permlane { fetch: false, zero: true },
    Read::Permlane { fetch: true, zero: false },
    Read::Permlane { fetch: true, zero: true },
];

/// DS `op v<dst>, v<addr>, v<data> offset`.
const fn ds(op: u32, offset: u32, dst: u32, addr: u32, data: u32) -> [u32; 2] {
    [0x36 << 26 | op << 18 | offset, dst << 24 | data << 8 | addr]
}

impl Here {
    /// Whether a branch leads lanes past the read.
    fn branches(self) -> bool {
        !matches!(self, Here::Every | Here::Guard)
    }
}

impl Read {
    /// `v1` of `v7`, by the address in `v9` for the permute.
    fn code(self) -> [u32; 2] {
        match self {
            Read::Quad => ds(0x35, 0x8000 | 0x1B, 1, 7, 0),
            Read::Xor16 => ds(0x35, 16 << 10 | 0x1F, 1, 7, 0),
            Read::Permute => ds(0xB3, 0, 1, 9, 7),
            Read::Dpp { bound, fetch } => {
                [vop1(0x01, 1, 0xFA), 0xFF << 24 | u32::from(bound) << 19 | u32::from(fetch) << 18 | 0x1B << 8 | 7]
            }
            Read::Dpp8 { fetch } => [vop1(0x01, 1, 0xE9 + u32::from(fetch)), 0xDE_54C1 << 8 | 7],
            // v_permlane16_b32 v1, v7, 0, 0
            Read::Permlane { fetch, zero } => {
                [0xD400_0000 | 0x377 << 16 | u32::from(zero) << 12 | u32::from(fetch) << 11 | 1, 128 << 18 | 128 << 9 | 256 + 7]
            }
        }
    }

    /// The lane that lane `l` reads.
    fn source(self, l: u32) -> u32 {
        match self {
            Read::Quad | Read::Dpp { .. } => l & !3 | 3 - (l & 3),
            Read::Xor16 => l ^ 16,
            Read::Permute => l & !31 | (7 * l + 3) & 31,
            Read::Dpp8 { .. } => l ^ 1,
            Read::Permlane { .. } => l & !15,
        }
    }

    /// Whether it takes the register of a lane that is off.
    fn fetches(self) -> bool {
        matches!(self, Read::Dpp { fetch: true, .. } | Read::Dpp8 { fetch: true } | Read::Permlane { fetch: true, .. })
    }

    /// Whether a lane whose source is off does not write.
    fn keeps(self) -> bool {
        matches!(self, Read::Dpp { bound: false, fetch: false } | Read::Permlane { fetch: false, zero: false })
    }
}

/// Root constants: lane `l` is in EXEC at the read where bit `(l ^ l >> 2) & 31` of `s0` is set (so
/// the halves of a wave of 64 differ); lane `s2` alone stores. `s1` and `s3` are 0.
fn program(here: Here, read: Read, wave64: bool) -> Vec<u32> {
    let mut body = vec![
        vop2(0x1C, 7, 0, 255), // v_or_b32 v7, 0x100, v0
        0x100,
        vop2(0x0B, 9, 0, 128 + 7), // v_mul_u32_u24 v9, 7, v0
        vop2(0x25, 9, 9, 128 + 3), // v_add_nc_u32 v9, 3, v9
        vop2(0x1A, 9, 9, 128 + 2), // v_lshlrev_b32 v9, 2, v9
        vop1(0x01, 1, 255),        // v_mov_b32 v1, KEPT
        KEPT,
        vop2(0x16, 11, 0, 128 + 2),    // v_lshrrev_b32 v11, 2, v0
        vop2(0x1D, 10, 0, 256 + 11),   // v_xor_b32 v10, v11, v0
        vop1(0x01, 11, 0),             // v_mov_b32 v11, s0
        vop2(0x16, 10, 11, 256 + 10),  // v_lshrrev_b32 v10, v10, v11
        vop2(0x1B, 10, 10, 128 + 1),   // v_and_b32 v10, 1, v10
        vopc(0xC5, 128, 10),           // v_cmp_ne_u32 vcc, 0, v10
    ];
    if here == Here::Loop {
        body.extend(round_twice(&read.code(), wave64));
        body.push(vopc(0xD2, 2, 0)); // v_cmpx_eq_u32 s2, v0
        return body;
    }
    let start = body.len();
    if here != Here::Every {
        body.push(if wave64 {
            s_and_saveexec_vcc64(12)
        } else {
            0xBE80_0000 | 12 << 16 | 0x3C << 8 | VCC_LO // s_and_saveexec_b32 s12, vcc_lo
        });
    }
    let code = read.code();
    if here.branches() {
        body.push(s_cbranch_execz(code.len() as u32));
    }
    body.extend(code);
    if here != Here::Every {
        body.push(if wave64 {
            s_or_exec64(12)
        } else {
            0x8000_0000 | 0x10 << 23 | EXEC_LO << 16 | 12 << 8 | EXEC_LO // s_or_b32 exec_lo, exec_lo, s12
        });
    }
    if here == Here::Scalar {
        // s_cmp_eq_u32 s1, 0; s_cbranch_scc0 past all of it
        let skip = (body.len() - start) as u32;
        body.splice(start..start, [0xBF06_0000 | 128 << 8 | 1, 0xBF84_0000 | skip]);
    }
    if here == Here::NoneSet {
        // s_mov_b32 s14, s1; s_mov_b32 s15, s3; s_and vcc, exec, s14 (of the wave's width);
        // s_cbranch_vccz +1; s_branch past all of it; the lane test once more, VCC being used up
        let skip = (body.len() - start) as u32;
        body.splice(
            start..start,
            [
                0xBE80_0000 | 14 << 16 | 3 << 8 | 1,
                0xBE80_0000 | 15 << 16 | 3 << 8 | 3,
                0x8000_0000 | (0x0E + u32::from(wave64)) << 23 | VCC_LO << 16 | 14 << 8 | EXEC_LO,
                0xBF86_0000 | 1,
                0xBF82_0000 | (skip + 1),
                vopc(0xC5, 128, 10),
            ],
        );
    }
    body.push(vopc(0xD2, 2, 0)); // v_cmpx_eq_u32 s2, v0
    body
}

/// `inside`, in a loop of two rounds that a lane leaves after the first if its bit of VCC is clear. (`s12`:
/// EXEC before it, `s16`: the round.)
fn round_twice(inside: &[u32], wave64: bool) -> Vec<u32> {
    let wide = u32::from(wave64);
    let mov = |dst: u32, src: u32| 0xBE80_0000 | dst << 16 | (3 + wide) << 8 | src; // s_mov of the wave's width
    let mut v = vec![mov(12, EXEC_LO), 0xBE80_0000 | 16 << 16 | 3 << 8 | 128];
    let head = v.len();
    v.extend(inside);
    v.extend([
        0x8000_0000 | (0x0E + wide) << 23 | EXEC_LO << 16 | VCC_LO << 8 | EXEC_LO, // s_and exec, exec, vcc
        s_cbranch_execz(3),
        0x8000_0000 | 16 << 16 | (128 + 1) << 8 | 16,  // s_add_u32 s16, s16, 1
        0xBF00_0000 | 0x0A << 16 | (128 + 2) << 8 | 16, // s_cmp_lt_u32 s16, 2
    ]);
    let back = head as i32 - (v.len() as i32 + 1);
    v.push(0xBF85_0000 | u32::from(back as i16 as u16)); // s_cbranch_scc1 to the head
    v.push(mov(EXEC_LO, 12));
    v
}

fn translated(here: Here, read: Read, wave64: bool, host_wave32: bool) -> HostShader {
    translated_wave(&program(here, read, wave64), wave64, host_wave32, super::emit)
        .unwrap_or_else(|e| panic!("{here:?} {read:?} wave64={wave64} host_wave32={host_wave32}: {e}"))
}

/// Whether lane `l` is in EXEC at the read, with root constants `c`.
fn on(here: Here, c: [u32; 4], l: u32) -> bool {
    here == Here::Every || c[0] >> ((l ^ l >> 2) & 31) & 1 != 0
}

/// The console's dword for [`program`].
#[cfg(windows)]
fn console(here: Here, read: Read, c: [u32; 4]) -> u32 {
    let source = read.source(c[2]);
    // (what the lane has before the read that counts: in the loop, the first round's)
    let kept = if here == Here::Loop { 0x100 | source } else { KEPT };
    match (on(here, c, c[2]), on(here, c, source)) {
        (false, _) => kept,
        (true, there) if there || read.fetches() => 0x100 | source,
        _ if read.keeps() => kept,
        _ => 0,
    }
}

/// Lane sets of a wave of `lanes`, each read at every lane: all, none, all but one, one alone,
/// and sets that cut quads and rows apart.
fn cases(lanes: u32) -> Vec<[u32; 4]> {
    [u32::MAX, 0, 0xFFFE_FFFF, 1, 0x8000_0000, 0xFFFF, 0x5555_5555, 0x1234_5678, 0xF0F0_3C96, 0x0FF7_BEEF]
        .into_iter()
        .flat_map(|mask| (0..lanes).map(move |at| [mask, 0, at, 0]))
        .collect()
}

#[test]
fn the_cases_have_source_lanes_on_and_off() {
    for lanes in [32, 64] {
        for read in READS {
            let of = |want: bool| {
                cases(lanes)
                    .into_iter()
                    .filter(|&c| on(Here::Branch, c, c[2]) && on(Here::Branch, c, read.source(c[2])) == want)
                    .count()
            };
            assert!(of(true) >= 16 && of(false) >= 16, "{read:?} of {lanes}: {} on, {} off", of(true), of(false));
        }
    }
}

#[test]
fn a_read_asks_which_lanes_are_there_only_where_it_needs_to() {
    for (wave64, host_wave32) in [(false, true), (true, true), (true, false)] {
        for read in READS {
            for here in HERE {
                let names = ops(&translated(here, read, wave64, host_wave32).dxil);
                let has = |op: &str| names.iter().any(|n| n.starts_with(op));
                let what = format!("{here:?} {read:?} wave64={wave64} host_wave32={host_wave32}: {names:?}");
                assert!(has("dx.op.waveReadLaneAt"), "{what}");
                // (with every lane at the read a lane that is off brings 0 itself; whether its reader is
                // to write is another question)
                let asks = !read.fetches() && (here.branches() || here == Here::Guard && read.keeps());
                assert_eq!(has("dx.op.waveActiveBallot"), asks, "{what}");
            }
        }
    }
}

/// In the same loop, the read under every lane's EXEC (`s_mov exec, -1` around it): the console
/// reads the register of a lane that left, which no ballot of those still here knows. Such a read
/// stays as the host gives it, never 0 by the wrong rule.
#[test]
fn a_read_under_every_lane_in_a_loop_that_lanes_leave_stays_plain() {
    for (wave64, host_wave32) in [(false, true), (true, true), (true, false)] {
        for read in READS.into_iter().filter(|r| !r.fetches()) {
            let mov = |dst: u32, src: u32| 0xBE80_0000 | dst << 16 | (3 + u32::from(wave64)) << 8 | src;
            let mut inside = vec![mov(18, EXEC_LO), mov(EXEC_LO, 193)];
            inside.extend(read.code());
            inside.push(mov(EXEC_LO, 18));
            let mut body = program(Here::Every, read, wave64);
            let end = body.len() - 1 - read.code().len(); // (its own read, and the lane that stores)
            body.splice(end..end + read.code().len(), round_twice(&inside, wave64));
            let what = format!("{read:?} wave64={wave64} host_wave32={host_wave32}");
            let shader = translated_wave(&body, wave64, host_wave32, super::emit).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(!ops(&shader.dxil).iter().any(|n| n.starts_with("dx.op.waveActiveBallot")), "{what}: asks who is here");
        }
    }
}

/// On each SM 6.6 device, for each wave width it can run: every lane's result is the console's.
#[cfg(windows)]
#[test]
fn a_lane_the_console_has_off_reads_as_on_the_console_on_the_card() {
    use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE_D3D12_OPTIONS1, D3D12_FEATURE_DATA_D3D12_OPTIONS1};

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
        let widths = unsafe {
            host.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut o1).cast(), size_of_val(&o1) as u32)
        }
        .map(|()| (o1.WaveLaneCountMin, o1.WaveLaneCountMax));
        for (wave64, host_wave32) in [(false, true), (true, true), (true, false)] {
            let width = if host_wave32 { 32 } else { 64 };
            if !matches!(widths, Ok((min, max)) if min <= width && width <= max) {
                eprintln!("{label}: no {width}-lane waves ({widths:?}); skipped");
                continue;
            }
            let cases = cases(if wave64 { 64 } else { 32 });
            for read in READS {
                // (the register of a lane a branch led past: no host promises it, and only the quad
                // permutation reads it where it was made)
                let sure = !read.fetches() || matches!(read, Read::Dpp { .. });
                for here in HERE.into_iter().filter(|&here| !here.branches() || sure) {
                    let shader = translated(here, read, wave64, host_wave32);
                    let what = format!("{label} {here:?} {read:?} wave64={wave64}, {width} lanes");
                    let got = super::buffer_tests::gpu::run(&host, &shader, &cases, None)
                        .unwrap_or_else(|e| panic!("{what}: {e}"));
                    let wrong: Vec<String> = cases
                        .iter()
                        .zip(got)
                        .filter(|&(&c, got)| got != console(here, read, c))
                        .map(|(&c, got)| {
                            format!("{c:?}: lane {} reads lane {}: {got:#x}, the console {:#x}", c[2], read.source(c[2]), console(here, read, c))
                        })
                        .collect();
                    assert!(wrong.is_empty(), "{what}: {} of {} differ, e.g. {}", wrong.len(), cases.len(), wrong[0]);
                    ran += 1;
                }
            }
        }
    }
    eprintln!("{ran} programs give the console's lanes");
}

/// The same for a pixel program's reads within its quads, drawn: a triangle over a target of
/// 4 x 4 pixels, so that every lane is a pixel of the picture and none a helper.
#[cfg(windows)]
mod pixel {
    use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::Interface;

    use super::super::buffer_tests::gpu;
    use super::super::container::{SigElement, signature};
    use super::super::host::Host;
    use super::super::partial_wave_tests::{s_cbranch_execz, vop1, vop2, vopc};
    use super::super::{HostShader, SLOT_STRIDES, translate_native};
    use super::{EXEC_LO, VCC_LO, ds};
    use crate::native::{HwStage, NativeProgram, RootParam, RootType, StageIo};

    const SIDE: u32 = 4;
    const PIXELS: usize = (SIDE * SIDE) as usize;
    /// What a pixel that does not read keeps.
    const KEPT: u32 = 0x77;
    /// A pixel's own number: this and its place, x + 4 y.
    const NUMBER: u32 = 0x100;

    /// Which lanes of a quad are at the read, by a bit of `s0` a pixel.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Here {
        /// Every lane, all in EXEC.
        Every,
        /// Every lane, some with their EXEC bit clear (`s_and_saveexec_b32`, no branch).
        Guard,
        /// `s_cbranch_execz` past the read behind that.
        Branch,
        /// A second such branch inside the first, on `s1`.
        Inner,
        /// `s_wqm_b32` of EXEC, then the branch: the quads with a lane on, whole, so that no lane is off
        /// beside one that reads. What was read counts in the lanes that were on, as an export
        /// or a sample's coordinates do (in a quad with none on the translation may walk the
        /// section too: `Atom::Quad` is taken as true).
        Quads,
    }

    /// The other lane of the quad: 1 across x, 2 across y, 3 the corner.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Read {
        /// `ds_swizzle_b32`: 0 from a lane that is off.
        Swizzle(u32),
        /// `v_mov_b32` with DPP, `bound_ctrl` and `fi`: the lane's register, on or off.
        Dpp(u32),
    }

    impl Read {
        fn across(self) -> u32 {
            let (Read::Swizzle(other) | Read::Dpp(other)) = self;
            other
        }

        /// `v<to>` of `v7`.
        fn code(self, to: u32) -> [u32; 2] {
            // lane l reads lane l ^ other: two bits a lane
            let pick = (0..4).fold(0, |p, l| p | (l ^ self.across()) << (2 * l));
            match self {
                Read::Swizzle(_) => ds(0x35, 0x8000 | pick, to, 7, 0),
                Read::Dpp(_) => [vop1(0x01, to, 0xFA), 0xFF << 24 | 3 << 18 | pick << 8 | 7],
            }
        }
    }

    fn native(stage: HwStage, constants: bool, io: StageIo, words: &[u32]) -> NativeProgram {
        let layout = RootParam {
            root: RootType::Constants,
            table_offset_dwords: 0,
            sgprs: 4,
            base_register: 0,
            user_data: 0,
            slot: 0,
        };
        NativeProgram {
            stage,
            wave64: false,
            vgprs: 16,
            layout: if constants { vec![layout] } else { Vec::new() },
            used: Vec::new(),
            io,
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    /// One element of a signature, from register 0: `kind` as DXIL numbers the semantics.
    fn element(name: &str, kind: u8, comp: u8, interp: u8, cols: u8) -> SigElement {
        SigElement {
            name: name.into(),
            index: 0,
            kind,
            comp,
            interp,
            row: Some(0),
            col: 0,
            cols,
            usage: (1 << cols) - 1,
            half: false,
        }
    }

    /// `native`, in a container that says what goes in and out.
    fn translated(native: NativeProgram, inputs: &[SigElement], outputs: &[SigElement], what: &str) -> HostShader {
        let (isg, osg) = (signature(inputs, true), signature(outputs, false));
        let parts = vec![
            crate::Part { fourcc: crate::FourCC::ISG1, offset: 0, data: &isg },
            crate::Part { fourcc: crate::FourCC::OSG1, offset: 0, data: &osg },
        ];
        let c = crate::Container { digest: [0; 16], version: (0, 0), size: 0, parts, raw: &[] };
        translate_native(&c, native).unwrap_or_else(|e| panic!("{what}: {e}"))
    }

    /// Vertices 0, 1, 2 at (-1, -1), (3, -1), (-1, 3).
    fn over_all() -> HostShader {
        let words = [
            vop2(0x1B, 1, 0, 128 + 1), // v_and_b32 v1, 1, v0
            vop2(0x1A, 1, 1, 128 + 2), // v_lshlrev_b32 v1, 2, v1
            vop2(0x1B, 2, 0, 128 + 2), // v_and_b32 v2, 2, v0
            vop2(0x1A, 2, 2, 128 + 1), // v_lshlrev_b32 v2, 1, v2
            vop1(0x06, 1, 256 + 1),    // v_cvt_f32_u32 v1, v1
            vop1(0x06, 2, 256 + 2),    // v_cvt_f32_u32 v2, v2
            vop2(0x03, 1, 1, 243),     // v_add_f32 v1, -1.0, v1
            vop2(0x03, 2, 2, 243),     // v_add_f32 v2, -1.0, v2
            vop1(0x01, 3, 128),        // v_mov_b32 v3, 0
            vop1(0x01, 4, 242),        // v_mov_b32 v4, 1.0
            0xF800_08CF,               // exp pos0 v1, v2, v3, v4 done
            0x0403_0201,
            0xBF81_0000,
        ];
        let io = StageIo::Vs { inputs: Vec::new(), outputs: Vec::new() };
        let (id, position) = (element("SV_VertexID", 1, 5, 0, 1), element("SV_Position", 3, 9, 4, 4));
        translated(native(HwStage::Vs, false, io, &words), &[id], &[position], "the vertex program")
    }

    /// Every pixel puts out what it read, or [`KEPT`].
    fn reads(here: Here, read: Read) -> NativeProgram {
        let narrow = |save: u32| 0xBE80_0000 | save << 16 | 0x3C << 8 | VCC_LO; // s_and_saveexec_b32 save, vcc_lo
        let widen = |save: u32| 0x8000_0000 | 0x10 << 23 | EXEC_LO << 16 | save << 8 | EXEC_LO; // s_or_b32
        // vcc: the pixel's bit of s<mask>
        let on = |mask: u32| {
            [
                vop1(0x01, 11, mask),         // v_mov_b32 v11, s<mask>
                vop2(0x16, 10, 11, 256 + 4),  // v_lshrrev_b32 v10, v4, v11
                vop2(0x1B, 10, 10, 128 + 1),  // v_and_b32 v10, 1, v10
                vopc(0xC5, 128, 10),          // v_cmp_ne_u32 vcc, 0, v10
            ]
        };
        let mut w = vec![
            vop1(0x07, 2, 256),        // v_cvt_u32_f32 v2, v0 (x)
            vop1(0x07, 3, 256 + 1),    // v_cvt_u32_f32 v3, v1 (y)
            vop2(0x1A, 4, 3, 128 + 2), // v_lshlrev_b32 v4, 2, v3
            vop2(0x25, 4, 4, 256 + 2), // v_add_nc_u32 v4, v2, v4
            vop2(0x1C, 7, 4, 255),     // v_or_b32 v7, NUMBER, v4
            NUMBER,
            vop1(0x01, 8, 255), // v_mov_b32 v8, KEPT
            KEPT,
        ];
        let code = read.code(8);
        let past = code.len() as u32;
        match here {
            Here::Every => w.extend(code),
            Here::Guard | Here::Branch => {
                w.extend(on(0));
                w.push(narrow(12));
                if here != Here::Guard {
                    w.push(s_cbranch_execz(past));
                }
                w.extend(code);
                w.push(widen(12));
            }
            Here::Quads => {
                let mov = |to: u32, from: u32| 0xBE80_0000 | to << 16 | 3 << 8 | from; // s_mov_b32
                w.extend(on(0));
                w.extend([narrow(12), mov(14, EXEC_LO)]);
                w.push(0xBE80_0000 | EXEC_LO << 16 | 0x09 << 8 | EXEC_LO); // s_wqm_b32 exec_lo, exec_lo
                w.push(s_cbranch_execz(past));
                w.extend(read.code(9));
                w.extend([mov(EXEC_LO, 14), vop1(0x01, 8, 256 + 9), widen(12)]); // v_mov_b32 v8, v9
            }
            Here::Inner => {
                let inner = on(1);
                w.extend(on(0));
                w.extend([narrow(12), s_cbranch_execz(inner.len() as u32 + 2 + past + 1)]);
                w.extend(inner);
                w.extend([narrow(13), s_cbranch_execz(past)]);
                w.extend(code);
                w.extend([widen(13), widen(12)]);
            }
        }
        // v_cvt_f32_u32 v8, v8; exp mrt0 v8, v8, v8, v8 done vm; s_endpgm
        w.extend([vop1(0x06, 8, 256 + 8), 0xF800_180F, 0x0808_0808, 0xBF81_0000]);
        let io = StageIo::Ps {
            inputs: Vec::new(),
            input_addr: 1 << 8 | 1 << 9, // the position's x in v0, y in v1
            db_shader_control: 0,
            patches: Vec::new(),
            cb_shader_mask: 0xF,
        };
        native(HwStage::Ps, true, io, &w)
    }

    /// The console's picture (`tests/lanes_off`: 0, or the register), for the masks `s0`, `s1`.
    fn console(here: Here, read: Read, s: [u32; 2]) -> [u32; PIXELS] {
        let bit = |m: u32, x: u32, y: u32| m >> (x + SIDE * y) & 1 != 0;
        let on = |x: u32, y: u32| match here {
            Here::Every => true,
            Here::Guard | Here::Branch | Here::Quads => bit(s[0], x, y),
            Here::Inner => bit(s[0], x, y) && bit(s[1], x, y),
        };
        std::array::from_fn(|n| {
            let (x, y) = (n as u32 % SIDE, n as u32 / SIDE);
            let (ox, oy) = (x ^ read.across() & 1, y ^ read.across() >> 1);
            match (on(x, y), read) {
                (false, _) => KEPT,
                (true, Read::Swizzle(_)) if here != Here::Quads && !on(ox, oy) => 0,
                _ => NUMBER + ox + SIDE * oy,
            }
        })
    }

    /// `ps` drawn once a case, its root constants `s0`, `s1`: each picture's first channel.
    fn drawn(host: &Host, vs: &HostShader, ps: &HostShader, cases: &[[u32; 2]]) -> Result<Vec<[u32; PIXELS]>, String> {
        let say = |e: windows::core::Error| {
            // SAFETY: a call on a live device.
            let gone = unsafe { host.device.GetDeviceRemovedReason() };
            format!("{} (the device: {gone:?})", host.explained(e))
        };
        let (root, pso) = host.pipeline(vs, ps).map_err(|e| {
            // (which of the two, or how they meet)
            let alone = |r: Result<_, String>| r.map_or_else(|e: String| e, |_: (ID3D12RootSignature, ID3D12PipelineState)| "made".into());
            let with_stub = super::super::host::stub_vs(ps).and_then(|stub| host.pipeline(&stub, ps));
            let of = |dxil: &[u8], part| {
                let c = crate::Container::parse(dxil).map_err(|e| e.to_string())?;
                let sig = c.part(part).ok_or("no such part")?;
                super::super::signature(sig.data).map_err(|e| e.to_string()).map(|s| {
                    s.iter().map(|e| format!("{} kind {} row {:?} cols {} interp {}", e.name, e.kind, e.row, e.cols, e.interp)).collect::<Vec<_>>()
                })
            };
            format!(
                "the pipeline: {e}; vertex program with a stub: {}; pixel program with a stub: {}; vertex out {:?}, pixel in {:?}, pixel out {:?}",
                alone(host.pipeline(vs, &super::super::host::stub_ps())),
                alone(with_stub),
                of(&vs.dxil, crate::FourCC::OSG1),
                of(&ps.dxil, crate::FourCC::ISG1),
                of(&ps.dxil, crate::FourCC::OSG1),
            )
        })?;
        let device = &host.device;
        // SAFETY: D3D12 calls on live objects with valid descriptions; the list's resources
        // outlive its execution (waited for below).
        unsafe {
            let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: direct, ..Default::default() })
                .map_err(say)?;
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(direct).map_err(say)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, direct, &alloc, None).map_err(say)?;
            let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut target: Option<ID3D12Resource> = None;
            let drawing = D3D12_RESOURCE_STATE_RENDER_TARGET;
            let clear = D3D12_CLEAR_VALUE { Format: format, Anonymous: D3D12_CLEAR_VALUE_0 { Color: [-1.0; 4] } };
            device
                .CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, drawing, Some(&clear), &mut target)
                .map_err(say)?;
            let target = target.ok_or("a target")?;
            device.GetDeviceRemovedReason().map_err(|e| format!("the target: {}", say(e)))?;
            let heap = |kind: D3D12_DESCRIPTOR_HEAP_TYPE, flags: D3D12_DESCRIPTOR_HEAP_FLAGS| {
                let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: 16, Flags: flags, NodeMask: 0 };
                device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc).map_err(say)
            };
            let rtvs = heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_HEAP_FLAG_NONE)?;
            let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&target, None, rtv);
            let views = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)?;
            let zeros = gpu::buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let pitch = (16 * SIDE).next_multiple_of(256);
            let size = u64::from(pitch * SIDE);
            let back =
                gpu::buffer(device, size * cases.len() as u64, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            // (the root signature reads both heaps by index, so both are bound)
            let samplers = heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)?;
            let heaps = [Some(views), Some(samplers)]; // (kept until the list has run)
            list.SetDescriptorHeaps(&heaps);
            list.SetGraphicsRootSignature(&root);
            list.SetPipelineState(&pso);
            // (the root views after both stages' user data, by slot then kind, as
            // `Host::root_signature_for` declares them; all on zeros)
            let mut roots: Vec<(u8, u8)> = [vs, ps]
                .iter()
                .flat_map(|s| {
                    let (c, r) = (s.root_cbvs.iter().map(|&r| (r, 0)), s.root_srvs.iter().map(|&r| (r, 1)));
                    c.chain(r).chain(s.root_uavs.iter().map(|&r| (r, 2)))
                })
                .collect();
            roots.sort_unstable();
            roots.dedup();
            for (k, &(slot, kind)) in roots.iter().enumerate() {
                let (at, zero) = (2 + k as u32, zeros.GetGPUVirtualAddress());
                match kind {
                    0 => list.SetGraphicsRootConstantBufferView(at, zero),
                    1 => list.SetGraphicsRootShaderResourceView(at, zero),
                    _ => return Err(format!("a root UAV at {slot} (strides at {SLOT_STRIDES})")),
                }
            }
            let side = SIDE as f32;
            let view = D3D12_VIEWPORT { Width: side, Height: side, MaxDepth: 1.0, ..Default::default() };
            let all = windows::Win32::Foundation::RECT { left: 0, top: 0, right: SIDE as i32, bottom: SIDE as i32 };
            list.RSSetViewports(&[view]);
            list.RSSetScissorRects(&[all]);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            let reading = D3D12_RESOURCE_STATE_COPY_SOURCE;
            for (n, case) in cases.iter().enumerate() {
                for (at, shader) in [vs, ps].into_iter().enumerate() {
                    let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
                    for u in shader.user_data.iter().filter(|u| u.root == RootType::Constants && u.dword < 2) {
                        ud[u.index as usize] = case[u.dword as usize];
                    }
                    list.SetGraphicsRoot32BitConstants(at as u32, ud.len() as u32, ud.as_ptr().cast(), 0);
                }
                list.OMSetRenderTargets(1, Some(&rtv), false, None);
                list.ClearRenderTargetView(rtv, &[-1.0; 4], None);
                list.DrawInstanced(3, 1, 0, 0);
                list.ResourceBarrier(&[gpu::transition(&target, drawing, reading)]);
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: borrowed pointers the copy never releases.
                    pResource: std::mem::transmute_copy(&target),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&back),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: size * n as u64,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: format,
                                Width: SIDE,
                                Height: SIDE,
                                Depth: 1,
                                RowPitch: pitch,
                            },
                        },
                    },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                list.ResourceBarrier(&[gpu::transition(&target, reading, drawing)]);
            }
            list.Close().map_err(|e| format!("the list: {}", say(e)))?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(say)?)]);
            let fence: ID3D12Fence =
                device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| format!("after the list was given: {}", say(e)))?;
            queue.Signal(&fence, 1).map_err(say)?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if let Err(e) = device.GetDeviceRemovedReason() {
                    return Err(format!("device removed: {}", say(e)));
                }
                if start.elapsed().as_secs() > 60 {
                    return Err("the draws did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).map_err(|e| format!("the read back: {}", say(e)))?;
            let texel = |n: usize, at: usize| {
                let (x, y) = (at % SIDE as usize, at / SIDE as usize);
                let byte = size as usize * n + pitch as usize * y + 16 * x;
                p.cast::<u8>().add(byte).cast::<f32>().read() as u32
            };
            let out = (0..cases.len()).map(|n| std::array::from_fn(|at| texel(n, at))).collect();
            back.Unmap(0, None);
            Ok(out)
        }
    }

    #[test]
    fn a_pixels_read_of_its_quad_gives_what_the_console_gives_on_the_card() {
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Masks of the 16 pixels (bit x + 4 y): all, none, one alone, all but one, and quads cut across x,
        // y and the corner; for the inner branch another one beside each.
        let cases: Vec<[u32; 2]> = [0xFFFF, 0, 0x0001, 0xFFFE, 0x5A3C, 0x1248, 0x7BDE, 0x8421, 0x0FF0, 0x3333]
            .into_iter()
            .flat_map(|m| [[m, 0xE7BD], [m, 0x5F6A]])
            .collect();
        let vs = over_all();
        let mut ran = 0;
        // (`LARP_TEST_WARP=1`: the software device alone, no card)
        let software = std::env::var("LARP_TEST_WARP").is_ok_and(|v| v == "1");
        for (label, warp) in [("hardware", false), ("warp", true)].into_iter().filter(|d| d.1 || !software) {
            let host = match gpu::device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            for here in [Here::Every, Here::Guard, Here::Branch, Here::Inner, Here::Quads] {
                for read in [1, 2, 3].into_iter().flat_map(|l| [Read::Swizzle(l), Read::Dpp(l)]) {
                    let what = format!("{label} {here:?} {read:?}");
                    let (position, target) = (element("SV_Position", 3, 9, 4, 4), element("SV_Target", 16, 9, 0, 4));
                    let ps = translated(reads(here, read), &[position], &[target], &what);
                    let got = drawn(&host, &vs, &ps, &cases).unwrap_or_else(|e| panic!("{what}: {e}"));
                    for (&case, got) in cases.iter().zip(got) {
                        assert_eq!(got, console(here, read, case), "{what}, s0 {:#x}, s1 {:#x}", case[0], case[1]);
                    }
                    ran += 1;
                }
            }
        }
        eprintln!("{ran} pixel programs give the console's picture");
    }
}
