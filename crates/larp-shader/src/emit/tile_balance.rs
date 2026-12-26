//! `CS_ShadowTileBalanceRTCost` (`7b2c3c1db2298f44`, the supported build) with
//! its tile loop bounded as the console's array bounds it
//! (`LARP_TILE_BALANCE_CLAMP`, on unless `=0`).
//!
//! Ported from Darner 4aa5ce6d by Lucid (GPL-3.0-or-later).
//!
//! The program (wave64, 8 x 6 threads, no LDS) first fills a 12-entry
//! register array, `v11..v22`, with slices 1 to 12 of a 3D texture (entry i
//! is the OR of four texels of slice i + 1, `v_movreld_b32` at 0xcb8 and
//! after), then reads a range from slice 0 (four texels, each a packed
//! hi16/lo16: `lo` the least low half, `hi` the greatest high half of those
//! not all ones) and goes round `for i in lo..=hi` reading entry i
//! (`v_movrels_b32 v56, v11` at 0x14e4) and walking its bits. The loop
//! counter is the array index itself, so on data the console's array can
//! hold the loop runs at most 12 rounds, i = 0..=11. On the PC some lanes
//! read ranges far past that (up to 65,535) and went round until the
//! compute stage's loop cap: 0.4-0.9 ms of card time a frame with about
//! 8 warps looping (Darner's figure), and a lane the cap stops leaves without
//! writing (16 x 16 tile "staircases" in the sun's shadow that grew over a
//! run).
//!
//! The rule makes the range's end `min(hi, 11)` before the loop's entry test:
//!
//! ```text
//! 0x114c  v_cmp_gt_u32 vcc, v28, v29   ->  v_min_u32 v29, 11, v29
//! 0x116c  v_mov_b32 v42, v32           ->  v_cmp_gt_u32 vcc, v28, v29
//! ```
//!
//! The compare moves down 8 instructions into the place of a move that
//! changes nothing (v42 was set to v32's 0 at 0x112c and is not written
//! between); VCC is not written between the two places and is read first by
//! the `s_or_b64` at 0x1170, v29 is not read between. The all-ones test of
//! the packed range (0x1134-0x113c) still sees `hi` as read. So for every
//! range with `hi <= 11` the program is the console's to the bit; for any
//! other, the lanes go round at most 12 times (none if `lo > 11`) and leave
//! the loop by its own test, writing their results as every lane does.
//!
//! The console code is patched before translation, as `postfx` does, and
//! only where the program is exactly this one: the words in both places and
//! the BLAKE3 hash the log names it by.

use crate::native::{HwStage, NativeProgram};

/// The hash a run's log names the program by (the start of the BLAKE3 hash of its container).
const PROGRAM: &str = "7b2c3c1db2298f44";
/// Its code's size.
const CODE_BYTES: usize = 11_648;
/// The loop's entry test, `v_cmp_gt_u32 vcc, v28, v29` (`lo > hi`: no round).
const ENTRY_TEST: usize = 0x114c;
const ENTRY_TEST_WORD: u32 = 0x7d88_3b1c;
/// `v_mov_b32 v42, v32`, which writes the 0 v42 already holds.
const SPARE: usize = 0x116c;
const SPARE_WORD: u32 = 0x7e54_0320;
/// `v_min_u32 v29, 11, v29` (VOP2 0x13, the inline constant 11 as source 0).
const CLAMP_WORD: u32 = 0x263a_3a8b;
/// The last index of the console's array.
pub(crate) const LAST_INDEX: u32 = 11;
// (the bound's source 0 is the inline constant of that index: 128 + n)
const _: () = assert!(CLAMP_WORD & 0x1ff == 128 + LAST_INDEX);

#[cfg(test)]
thread_local! {
    /// The tests' way to translate with the rule on or off whatever the switch says.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with the rule on or off, for the tests.
#[cfg(test)]
pub(crate) fn with_clamp<R>(on: bool, f: impl FnOnce() -> R) -> R {
    let before = FORCED.replace(Some(on));
    let r = f();
    FORCED.set(before);
    r
}

/// `LARP_TILE_BALANCE_CLAMP`: on unless set to `0`.
fn clamp_on() -> bool {
    #[cfg(test)]
    if let Some(on) = FORCED.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_TILE_BALANCE_CLAMP").is_none_or(|v| v != "0"))
}

fn word(code: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(code[at..at + 4].try_into().unwrap())
}

/// Bounds the tile loop of `native` if the rule is on and `container` is the program; whether
/// it did.
pub(super) fn apply(container: &[u8], native: &mut NativeProgram) -> bool {
    let found = clamp_on()
        && native.stage == HwStage::Cs
        && native.wave64
        && native.code.len() == CODE_BYTES
        && word(&native.code, ENTRY_TEST) == ENTRY_TEST_WORD
        && word(&native.code, SPARE) == SPARE_WORD
        && blake3::hash(container).to_hex()[..16] == *PROGRAM;
    if found {
        clamp(&mut native.code);
    }
    found
}

/// The two words of the rule, on code already checked to be the program's.
pub(crate) fn clamp(code: &mut [u8]) {
    code[ENTRY_TEST..ENTRY_TEST + 4].copy_from_slice(&CLAMP_WORD.to_le_bytes());
    code[SPARE..SPARE + 4].copy_from_slice(&ENTRY_TEST_WORD.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx10;
    use crate::native::{ComputeIo, StageIo};

    const HASH: &str = "7b2c3c1db2298f44";

    /// The two places the rule writes, as instructions.
    fn names_at(code: &[u8]) -> (Option<&'static str>, Option<&'static str>) {
        let insts = gfx10::decode(code).unwrap();
        let at = |offset| insts.iter().find(|i| i.offset == offset).and_then(gfx10::Instruction::name);
        (at(ENTRY_TEST), at(SPARE))
    }

    /// The program's container, if `LARP_CORPUS` (a run's `LARP_SHADER_SAVE` folder) has it.
    fn container() -> Option<Vec<u8>> {
        let dir = std::env::var_os("LARP_CORPUS")?;
        std::fs::read(std::path::Path::new(&dir).join(format!("{HASH}.compute.cdxil"))).ok()
    }

    #[test]
    fn only_the_program_is_bounded() {
        // a compute program of the size with the words in place, but another container
        let mut code: Vec<u8> = (0..CODE_BYTES / 4)
            .flat_map(|i| if i == CODE_BYTES / 4 - 1 { 0xbf81_0000u32 } else { 0xbf80_0000 }.to_le_bytes())
            .collect();
        code[ENTRY_TEST..ENTRY_TEST + 4].copy_from_slice(&ENTRY_TEST_WORD.to_le_bytes());
        code[SPARE..SPARE + 4].copy_from_slice(&SPARE_WORD.to_le_bytes());
        let mut native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 80,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Cs(ComputeIo { rsrc2: 0, threads: [8, 6, 1] }),
            code: code.clone(),
        };
        assert_eq!(names_at(&code), (Some("v_cmp_gt_u32"), Some("v_mov_b32")));
        assert!(!with_clamp(true, || apply(b"another container", &mut native)));
        assert_eq!(native.code, code);
        // the words it writes: the bound, then the entry test in the spare place
        clamp(&mut native.code);
        assert_eq!(names_at(&native.code), (Some("v_min_u32"), Some("v_cmp_gt_u32")));
        assert_eq!(native.code[SPARE..SPARE + 4], code[ENTRY_TEST..ENTRY_TEST + 4]);
        // v_min_u32 v29, 11, v29: destination and second source v29, first source the constant 11
        assert_eq!((CLAMP_WORD >> 17 & 0xff, CLAMP_WORD >> 9 & 0xff, CLAMP_WORD & 0x1ff), (29, 29, 128 + LAST_INDEX));
    }

    /// The saved program: bounded only with the rule on, in its two words and nowhere else,
    /// and its translation changes with the rule and validates both ways.
    #[test]
    fn the_saved_program_is_bounded_in_two_words() {
        let Some(bytes) = container() else { return };
        let c = crate::dxbc::Container::parse(&bytes).unwrap();
        let program = |on: bool| with_clamp(on, || super::super::translated_program(&c)).unwrap();
        let (before, after) = (program(false), program(true));
        assert_eq!(names_at(&before.code), (Some("v_cmp_gt_u32"), Some("v_mov_b32")));
        assert_eq!(names_at(&after.code), (Some("v_min_u32"), Some("v_cmp_gt_u32")));
        let changed: Vec<usize> =
            (0..before.code.len()).step_by(4).filter(|&i| before.code[i..i + 4] != after.code[i..i + 4]).collect();
        assert_eq!(changed, [ENTRY_TEST, SPARE]);
        let on = with_clamp(true, || super::super::translate(&bytes)).expect("translates bounded");
        let off = with_clamp(false, || super::super::translate(&bytes)).expect("translates as it was");
        assert_ne!(on.dxil, off.dxil);
        if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref())
        {
            for (name, shader) in [("on", &on), ("off", &off)] {
                let mut dxil = shader.dxil.clone();
                v.validate(&mut dxil).unwrap_or_else(|e| panic!("{name}: {e}"));
            }
        }
    }

    /// Every other compute program of the folder translates to the same bytes with the rule
    /// on and off (the first 64 by name).
    #[test]
    fn other_saved_programs_translate_the_same() {
        let Some(dir) = std::env::var_os("LARP_CORPUS") else { return };
        let Ok(entries) = std::fs::read_dir(&dir) else { return };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with(".compute.cdxil") && !p.to_string_lossy().contains(HASH))
            .collect();
        paths.sort();
        for path in paths.iter().take(64) {
            let bytes = std::fs::read(path).unwrap();
            let on = with_clamp(true, || super::super::translate(&bytes)).map(|s| s.dxil);
            let off = with_clamp(false, || super::super::translate(&bytes)).map(|s| s.dxil);
            match (on, off) {
                (Ok(a), Ok(b)) => assert!(a == b, "{}: translations differ", path.display()),
                (a, b) => assert_eq!(a.is_ok(), b.is_ok(), "{}", path.display()),
            }
        }
    }
}
