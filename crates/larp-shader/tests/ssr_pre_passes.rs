//! The rules by hash of the screen-space reflections' ray pre-passes, read from their data
//! files as `emit::by_hash` reads them (`include!`).
//!
//! Here, not in `src/emit/by_hash.rs`: that file is among the translator's sources
//! (`larp_shader::sources`), and a test added to it would change the key of every kept
//! translation. The data files are not.

/// The names the entries of `WHOLE` give their rule by (`by_hash::Rule`, which is the
/// crate's own).
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    WaveWide,
    LanePairs,
    ConsoleBranches,
    WaveWideMade,
    LocalWaves,
}

const WHOLE: &[(u64, Rule)] = include!("../src/emit/by_hash/whole.rs");
const STRIPPED_GONE: &[u64] = include!("../src/emit/by_hash/stripped_gone.rs");
const IDLE_LDS_READS: &[u64] = include!("../src/emit/by_hash/idle_lds_reads.rs");

/// The two ray pre-passes of the screen-space reflections (one console wave an 8 x 8-pixel
/// tile) run as the console runs them on a host of 32-lane waves: in their stripped forms
/// their ray masks come out in 4 x 4 stair-steps, small square blocks in the reflections on
/// car paint and glass. Both keep their `STRIPPED_GONE` and `IDLE_LDS_READS` entries: the
/// stripped forms keep their marks should the whole-wave form ever refuse one, and the
/// idle-LDS-read rule holds in every form.
#[test]
fn ssr_ray_pre_passes_run_whole_console_waves() {
    let programs: [(u64, &str); 2] = [
        (0x7168dd781ca7efb9, "CS_RayPrePass_Opaque_SSR"),
        (0xd2b169b82f67ec5b, "CS_RayPrePass_Alpha"),
    ];
    for (hash, name) in programs {
        let rule = WHOLE.iter().find(|e| e.0 == hash).map(|e| e.1);
        assert_eq!(rule, Some(Rule::WaveWide), "{name} ({hash:016x})");
        assert_eq!(WHOLE.iter().filter(|e| e.0 == hash).count(), 1, "{name} ({hash:016x}): one rule");
        assert!(STRIPPED_GONE.contains(&hash), "{name} ({hash:016x}): its stripped form would lose its marks");
        assert!(IDLE_LDS_READS.contains(&hash), "{name} ({hash:016x}): its idle LDS reads would leave the group's memory");
    }
}

/// The ray budgeting pass that bins the pre-passes' rays into the lists the ray-traced
/// reflections and their resolve walk runs as the console runs it, as the pre-passes do: in its
/// stripped form the global-illumination-ultra resolve drew specks on every reflective surface.
/// It keeps its `STRIPPED_GONE` and `IDLE_LDS_READS` entries for the same reasons.
#[test]
fn ray_binning_cull_runs_whole_console_waves() {
    let (hash, name) = (0x03e3e26783a5799b, "CS_RayBudgeting_Cull_RayBinning");
    let rules: Vec<Rule> = WHOLE.iter().filter(|e| e.0 == hash).map(|e| e.1).collect();
    assert_eq!(rules, [Rule::WaveWide], "{name} ({hash:016x}): one rule, the whole console wave");
    assert!(STRIPPED_GONE.contains(&hash), "{name} ({hash:016x}): its stripped form would lose its marks");
    assert!(IDLE_LDS_READS.contains(&hash), "{name} ({hash:016x}): its idle LDS reads would leave the group's memory");
}
