//! The batch cull of the far trees and plants (CS_Slod_BatchCull and its five siblings), by its
//! rules in `code.rs`: on a host of 32-lane waves the two halves of a group meet before the
//! group is taken off its batch's count, and again before that count is read, so that no batch is
//! counted up while a half still adds its trees.
//!
//! Here, not in `src/emit/by_hash.rs`: that file is among the translator's sources
//! (`larp_shader::sources`), and a test added to it would change the key of every kept
//! translation. The table is a data file, read as `by_hash.rs` reads it (`include!`).

#[allow(dead_code)]
struct Code {
    len: usize,
    fnv: u64,
    from: usize,
    to: usize,
    words: &'static [u32],
    every_host: bool,
}

const DEFRAG_SCAN: &[u32] = include!("../src/emit/by_hash/defrag_scan.rs");
const CODE: &[Code] = include!("../src/emit/by_hash/code.rs");

const S_BARRIER: u32 = 0xbf8a_0000;

/// The length and the key of each program's code, where its first lane's branch begins
/// (`s_and_saveexec_b64`), and the `s_waitcnt_vscnt` in front of the read of the count.
const PROGRAMS: [(&str, usize, u64, usize, usize); 6] = [
    ("1c4b3c0547e3e6fa", 21376, 0x0d55_91d8_3a5a_8bcb, 0x4ee8, 0x4f30),
    ("651c3e09492461e5", 11136, 0x0454_e1ad_b35e_9aac, 0x26c8, 0x2710),
    ("038bdace6570bb21", 8832, 0x3038_4946_b5c4_c819, 0x1e74, 0x1eb0),
    ("508bd37c5156bbe2", 8832, 0x9b23_a084_7bc3_2624, 0x1e74, 0x1eb0),
    ("a80875c42562d595", 19584, 0x3f88_2082_9385_7e16, 0x4808, 0x4850),
    ("67988243e32ad516", 19584, 0xf37f_3f88_02d6_64ce, 0x4800, 0x4848),
];

/// `words` in SP3 syntax, a branch left out (its target lies outside them).
fn text(words: &[u32]) -> Vec<String> {
    let plain = words.iter().map(|&w| if w >> 16 == 0xbf88 { 0xbf80_0000 } else { w });
    let mut bytes: Vec<u8> = plain.flat_map(u32::to_le_bytes).collect();
    bytes.extend(0xbf81_0000u32.to_le_bytes()); // s_endpgm, so the decoder ends there
    let insts = larp_shader::gfx10::decode(&bytes).unwrap();
    insts[..insts.len() - 1].iter().map(|i| i.text(true)).filter(|t| !t.starts_with("s_nop")).collect()
}

#[test]
fn both_halves_of_a_group_meet_before_it_leaves_its_batch() {
    for (program, len, fnv, branch, wait) in PROGRAMS {
        let rules: Vec<&Code> = CODE.iter().filter(|r| r.len == len && r.fnv == fnv).collect();
        let [count, read] = rules[..] else { panic!("{program}: {} rules", rules.len()) };
        assert_eq!((count.from, read.from, read.to), (branch, wait, wait + 4), "{program}");
        // A host with the console's waves runs the title's code.
        assert!(!count.every_host && !read.every_host, "{program}");

        // Every lane waits, then the first lane alone takes the group off, as in the title's code.
        let insts = text(count.words);
        assert_eq!(count.words[0], S_BARRIER, "{program}");
        assert!(insts[0].starts_with("s_barrier"), "{program}: {}", insts[0]);
        assert!(insts[1].starts_with("s_and_saveexec_b64"), "{program}: {}", insts[1]);
        let last = insts.last().unwrap();
        assert!(last.starts_with("buffer_atomic_add v1, v0") && last.contains("glc"), "{program}: {last}");
        assert_eq!(insts.iter().filter(|t| t.contains("atomic")).count(), 1, "{program}");
        // Its code moved by one word, into the room of the wait in front of the `ds_write_b32`.
        assert_eq!(count.to, branch + 4 * count.words.len(), "{program}");

        // The other lanes pass the count, not the meeting in front of its read.
        assert_eq!(count.words[2] >> 16, 0xbf88, "{program}: s_cbranch_execz");
        let target = branch + 12 + 4 * (count.words[2] & 0xffff) as usize;
        assert!((count.to..=wait).contains(&target), "{program}: to {target:#x}");
        assert_eq!(read.words, [S_BARRIER], "{program}");
    }
}
