//! The water reflections' second temporal resolve (9a33a94e28209a2f) when the reflections
//! are traced at the screen's resolution (`global_illumination_quality` ultra), by its rules
//! in `code.rs`: which texels a group resolves, where it looks for a reflection's history and
//! which pixels it stores. The console runs the program at half resolution only.
//!
//! The rules' instructions are run here on numbers, beside what the title's code gives. Here,
//! not in `src/`, and read from the text of the data file (`support/code_table.rs`), as
//! `reflection_cache.rs` does and for the reason it gives.

#[path = "support/code_table.rs"]
mod code_table;

use std::collections::HashMap;

const WATER: &str = "0x50dd_1599_dd20_8467"; // 9a33a94e28209a2f

/// The words of the rule that starts at `from`.
fn rule(from: usize) -> Vec<u32> {
    let mut found = code_table::rules(WATER).into_iter().filter(|r| r.0 == from);
    let words = found.next().unwrap_or_else(|| panic!("no rule at {from:#x}")).1;
    assert!(found.next().is_none(), "two rules at {from:#x}");
    words
}

/// `words` in SP3 syntax (the program is of 64-lane waves), without their branches, whose
/// targets lie outside the words ([`target`]).
fn text(words: &[u32]) -> Vec<String> {
    const S_NOP: u32 = 0xBF80_0000;
    let plain = words.iter().map(|&w| if matches!(w >> 16, 0xBF82 | 0xBF85 | 0xBF87) { S_NOP } else { w });
    let mut bytes: Vec<u8> = plain.flat_map(u32::to_le_bytes).collect();
    bytes.extend(0xBF81_0000u32.to_le_bytes()); // s_endpgm, so the decoder ends there
    let insts = larp_shader::gfx10::decode(&bytes).unwrap();
    insts[..insts.len() - 1].iter().map(|i| i.text(true)).filter(|t| !t.starts_with("s_nop")).collect()
}

/// Where the branch in the last word of a rule that starts at `from` goes: its word holds the
/// distance in words from the instruction after it.
fn target(from: usize, at: usize, words: &[u32]) -> usize {
    let distance = isize::from(words[at] as u16 as i16);
    (from + 4 * at + 4).wrapping_add_signed(4 * distance)
}

/// Runs whole-number instructions on `regs`.
fn run(insts: &[String], regs: &mut HashMap<String, u32>) {
    for inst in insts {
        let (name, ops) = inst.split_once(' ').unwrap();
        let ops: Vec<&str> = ops.split(", ").collect();
        let value = |op: &str| -> u32 {
            op.parse::<i32>().map(|n| n as u32).unwrap_or_else(|_| *regs.get(op).unwrap_or_else(|| panic!("{op} in {inst}")))
        };
        let (a, b) = (value(ops[1]), value(ops[2]));
        let result = match name {
            "s_lshr_b32" => a >> b,
            "s_lshl_b32" => a << b,
            "s_and_b32" => a & b,
            "s_add_i32" => a.wrapping_add(b),
            "s_sub_i32" => a.wrapping_sub(b),
            "v_lshlrev_b32" => b << a,
            "v_lshrrev_b32" => b >> a,
            _ => panic!("instruction {inst}"),
        };
        regs.insert(ops[0].to_owned(), result);
    }
}

/// `s75` at half resolution and at full: `(reflection width < screen width) ? 1 : 2`.
const RESOLUTIONS: [u32; 2] = [1, 2];

/// The registers after the first rule for group `group`.
fn setup(s75: u32, group: u32) -> HashMap<String, u32> {
    let mut regs: HashMap<String, u32> =
        [("s75", s75), ("s16", s75 * s75), ("s10", group)].map(|(r, v)| (r.to_owned(), v)).into();
    run(&text(&rule(0x88)), &mut regs);
    regs
}

#[test]
fn a_group_keeps_its_tile_and_its_place_in_it() {
    for s75 in RESOLUTIONS {
        for group in 0..4096 {
            let regs = setup(s75, group);
            // What the division it replaces gives.
            assert_eq!(regs["s6"], group / (s75 * s75), "tile of group {group}, s75 {s75}");
            assert_eq!(regs["s17"], group % (s75 * s75), "place of group {group}, s75 {s75}");
        }
    }
}

#[test]
fn a_texel_is_two_pixels_wide_at_half_resolution_and_one_at_full() {
    for s75 in RESOLUTIONS {
        let mut regs = setup(s75, 5);
        regs.insert("v10".into(), 123);
        regs.insert("v11".into(), 77);
        run(&text(&rule(0x1d0)), &mut regs);
        let wide = 2 / s75;
        assert_eq!((regs["v0"], regs["v1"]), (123 * wide, 77 * wide), "s75 {s75}");
    }
}

#[test]
fn a_history_place_is_halved_only_where_it_is_made_a_pixel_again() {
    let words = rule(0x11e8c);
    let insts = text(&words);
    assert_eq!(
        insts,
        [
            "s_and_b64 vcc, exec, s[6:7]", // the two widths are the same
            "v_cvt_u32_f32 v14, v14",
            "v_cvt_u32_f32 v15, v15",
            "v_lshrrev_b32 v14, 1, v14",
            "v_lshrrev_b32 v15, 1, v15",
        ]
    );
    // The branch over the halving goes past the pixel's making too, to where the place is used.
    assert_eq!(words[3] >> 16, 0xBF87, "s_cbranch_vccnz");
    assert_eq!(target(0x11e8c, 3, &words), 0x11f48);
    // Halved as the title's `uint(0.5 * place)`.
    for place in 0..=16384u32 {
        let mut regs: HashMap<String, u32> = [("v14".to_owned(), place), ("v15".to_owned(), place + 1)].into();
        run(&insts[3..], &mut regs);
        assert_eq!(regs["v14"], (0.5 * place as f32) as u32);
        assert_eq!(regs["v15"], (0.5 * (place + 1) as f32) as u32);
    }
}

#[test]
fn at_full_resolution_a_lane_stores_its_own_pixel_and_ends() {
    let words = rule(0x12f8c);
    let insts = text(&words);
    assert_eq!(insts[..3], ["v_add_nc_u32 v6, 1, v0", "s_and_b64 vcc, exec, s[8:9]", "s_cmp_eq_u32 s96, 0"]);
    assert!(insts[3].starts_with("image_store v[13:16], v[0:1], s[0:7]"), "{}", insts[3]);
    assert_eq!(insts.len(), 4);
    // After the store: to the program's end when `s96` is 0, which it is at full resolution only.
    let last = words.len() - 1;
    assert_eq!(words[last] >> 16, 0xBF85, "s_cbranch_scc1");
    assert_eq!(target(0x12f8c, last, &words), 0x131d4);
    assert_eq!(RESOLUTIONS.map(|s75| setup(s75, 0)["s96"]), [1, 0]);
    // The other way to this store (the packed colour) joins at the rule's start.
    let packed = rule(0x12f7c);
    assert_eq!(packed.len(), 1);
    assert_eq!(packed[0] >> 16, 0xBF82, "s_branch");
    assert_eq!(target(0x12f7c, 0, &packed), 0x12f8c);
}
