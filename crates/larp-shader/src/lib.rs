//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;

pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}

/// Subsystem sources included per-program via [`emit::rules_for`] rather than
/// hashing them into every shader's global key (`emit/rayquery.rs` and
/// `emit/sites/plan.rs` for inline ray-query sites, `emit/alike.rs` for
/// `by_hash::ALIKE`, `emit/own_bits.rs` for wave64 CS > 32 threads on wave32
/// hosts, `emit/bitcode/pairs.rs` for `Rule::LanePairs` and for a one-wave
/// wave64 CS with a loop on wave32 hosts, `emit/intersect.rs`
/// for BVH ray-intersection opcodes, `emit/lower/perm.rs` for `v_perm_b32` /
/// `v_movrel*`, and `emit/counted.rs` for shaders with backward branches).
pub(crate) const SCOPED_ALIKE: &str = include_str!("emit/alike.rs");
pub(crate) const SCOPED_OWN_BITS: &str = include_str!("emit/own_bits.rs");
pub(crate) const SCOPED_RAYQUERY: &str = include_str!("emit/rayquery.rs");
pub(crate) const SCOPED_SITES_PLAN: &str = include_str!("emit/sites/plan.rs");
pub(crate) const SCOPED_PAIRS: &str = include_str!("emit/bitcode/pairs.rs");
pub(crate) const SCOPED_INTERSECT: &str = include_str!("emit/intersect.rs");
pub(crate) const SCOPED_PERM: &str = include_str!("emit/lower/perm.rs");
pub(crate) const SCOPED_COUNTED: &str = include_str!("emit/counted.rs");
/// The screen effects a launcher's switches leave out (`emit/postfx.rs`, Darner's): keyed
/// only in the programs they change (`emit::postfx_key`).
pub(crate) const SCOPED_POSTFX: &str = include_str!("emit/postfx.rs");

/// The translator's core sources, by which translations kept on disk tell
/// whether this translator made them (`larp-gpu` `shader_cache`): a
/// rebuild that changed no file here keeps them (the fork larp-amd,
/// 4436f8f1).
///
/// Excluded here (all verified in `tests/sources.rs`):
/// - Data files of rules by hash (`emit/by_hash/*.rs`, `emit/sites/table.rs`):
///   keyed per program via [`emit::rules_for`].
/// - Scoped subsystem implementations ([`scoped_sources`]): keyed per matching
///   program inside [`emit::rules_for`].
/// - Auxiliary/test/non-translator sources ([`aux_sources`]): never executed
///   by [`emit::translate`] or [`emit::translate_quad_masked`].
pub fn sources() -> &'static [&'static str] {
    &[
        include_str!("bvh.rs"),
        include_str!("dxbc.rs"),
        include_str!("dxil.rs"),
        include_str!("emit/bitcode.rs"),
        include_str!("emit/bitcode/carry.rs"),
        include_str!("emit/bitcode/meetings.rs"),
        include_str!("emit/bitcode/opt.rs"),
        include_str!("emit/bitcode/opt/classes.rs"),
        include_str!("emit/bitcode/opt/guarded_facts.rs"),
        include_str!("emit/bitcode/opt/half_cut.rs"),
        include_str!("emit/bitcode/opt/masks.rs"),
        include_str!("emit/by_hash.rs"),
        include_str!("emit/census.rs"),
        include_str!("emit/container.rs"),
        include_str!("emit/halves.rs"),
        include_str!("emit/lower.rs"),
        include_str!("emit/lower/one_wave.rs"),
        include_str!("emit/made.rs"),
        include_str!("emit/mod.rs"),
        include_str!("emit/sampler.rs"),
        include_str!("emit/shader.rs"),
        include_str!("emit/sites.rs"),
        include_str!("emit/threading.rs"),
        include_str!("emit/tile_balance.rs"),
        include_str!("emit/wave.rs"),
        include_str!("emit/wave_rows.rs"),
        include_str!("gfx10/fields.rs"),
        include_str!("gfx10/mod.rs"),
        include_str!("gfx10/opcodes.rs"),
        include_str!("gfx10/sp3.rs"),
        include_str!("io.rs"),
        include_str!("ir.rs"),
        include_str!("lib.rs"),
        include_str!("native.rs"),
        include_str!("resource.rs"),
        include_str!("spill.rs"),
        include_str!("structure.rs"),
    ]
}

/// Optional translation subsystems hashed per-program in [`emit::rules_for`]
/// rather than globally in [`sources`].
pub fn scoped_sources() -> &'static [&'static str] {
    &[
        SCOPED_ALIKE,
        SCOPED_OWN_BITS,
        SCOPED_RAYQUERY,
        SCOPED_SITES_PLAN,
        SCOPED_PAIRS,
        SCOPED_INTERSECT,
        SCOPED_PERM,
        SCOPED_COUNTED,
        SCOPED_POSTFX,
    ]
}

/// DLSS Ray Reconstruction's translator sources (`emit/rr.rs`, `emit/lower/rr.rs`,
/// `emit/lower/reflection_color.rs`, `emit/lower/glass_smudge.rs`; Darner's, Paul
/// Hachmang). Not among [`sources`]: without `LARP_RR=1` none of them changes a
/// translation, so the translator's key leaves them out; with it (`emit::rr_enabled`) the
/// shader cache (`larp-gpu`'s `shader_cache`) keys every translation on them too.
pub fn rr_sources() -> &'static [&'static str] {
    &[
        include_str!("emit/rr.rs"),
        include_str!("emit/lower/rr.rs"),
        include_str!("emit/lower/reflection_color.rs"),
        include_str!("emit/lower/glass_smudge.rs"),
    ]
}

/// Crate source files outside shader translation (`emit::translate` /
/// `emit::translate_quad_masked`): offline tests, host D3D12 test runner,
/// DXIL validator wrapper, the synthetic geometry shader `rect_list_gs`, the
/// translations of `emit/partial_wave_tests.rs` and `emit/absent_lane_tests.rs`, and
/// `ir.rs`'s tests (`ir/tests.rs`, compiled by tests only).
pub fn aux_sources() -> &'static [&'static str] {
    &[
        include_str!("emit/absent_lane_tests.rs"),
        include_str!("emit/bitcode/opt/model.rs"),
        include_str!("emit/buffer_tests.rs"),
        include_str!("emit/host.rs"),
        include_str!("emit/partial_wave_tests.rs"),
        include_str!("emit/rect.rs"),
        include_str!("emit/stale_rows_tests.rs"),
        include_str!("emit/validator.rs"),
        include_str!("emit/wave_exact_tests.rs"),
        include_str!("ir/tests.rs"),
    ]
}

/// The switches the translation of a shader reads (`LARP_...`): part of
/// what a kept translation was made with.
pub const SWITCHES: &[&str] = &[
    // `1`: a float class test with a mask known at translation as the tests the mask asks for
    // (`emit::class_tests`). Off unless asked.
    "LARP_CLASS_TESTS",
    // `0`: the streetlamp programs' cube-array sample read as a 2D array (`emit::by_hash::CUBE_ARRAYS`).
    "LARP_CUBE_ARRAYS",
    // `1`: the listed wave64 programs of one console wave a group as lane pairs; or the programs to take so, by hash (`emit::by_hash::LANE_PAIRS_MORE`).
    "LARP_LANE_PAIRS_MORE",
    // LDS accesses bounded to the title's shared memory (`emit::lower::lds_bounds`).
    // `0`: a group's waves may pass a different number of the translator's group barriers
    // (`emit::even_meetings`).
    "LARP_EVEN_MEETINGS",
    // `1`: a half interpolant narrowed toward zero and only widened again is cut on the float's
    // own bits (`emit::bitcode::opt::HALF_CUT`). Off unless asked.
    "LARP_HALF_CUT",
    "LARP_LDS_BOUNDS",
    // `1`: loop-invariant code motion (`emit::bitcode::opt::LICM`, Darner ce6bd9ca); and which
    // reads it moves out of conditional blocks.
    "LARP_LICM",
    "LARP_LICM_CBUF",
    "LARP_LOOP_REPORT",
    // `1`: the lane masks' chains of `i1` selects as boolean functions, with what the branches
    // above say (`emit::bitcode::opt::MASKS`). Off unless asked.
    "LARP_MASK_ALGEBRA",
    // How a folded mesh shader's passes share their reads (`emit::bitcode::carry`).
    "LARP_MESH_CARRY",
    "LARP_MESH_EDGE_FLAGS",
    // `0`: waterfall loops over an M0 register index stay as they stand (`resource::track`,
    // Darner 969bdf54).
    "LARP_MOVREL_WATERFALL",
    // `0`: normalized buffer codes by integers, not in three float operations (`emit::lower`'s
    // `norm_fused`).
    "LARP_NORM_FUSED",
    // LDS in a group of one host wave of 32 (`emit::one_wave_lds`, larp-more-better 862f596).
    "LARP_ONE_WAVE_LDS",
    // `off`: a pixel program's branches around implicit-derivative samples stay per lane
    // (`emit::quads_together`, Fidelity 4495467).
    "LARP_QUAD_BRANCHES",
    // `1`: the tables' constant views read through root views of their own are root constant
    // buffers (`emit::rooted_constants`, after Darner 075bf172).
    "LARP_ROOT_CONSTANTS",
    // `0`, `graphics`: those root constant buffers are not read where their views lie, from the
    // 256 bytes below with a row count the host sets, or in graphics stages alone
    // (`emit::rooted_in_place`).
    "LARP_ROOT_CONSTANTS_IN_PLACE",
    // `1`: the lists of the tables read at fixed places are root constant buffers
    // (`emit::rooted_lists`, after Darner 72c9f222).
    "LARP_ROOT_LISTS",
    // `1`, diagnostics builds: the rows NVIDIA's driver reads wrong, found in the title's own
    // draws (`emit::root_rows_probe`).
    "LARP_ROOT_ROWS_PROBE",
    // DLSS Ray Reconstruction (`emit::rr_enabled`): every translation is keyed on it.
    "LARP_RR",
    "LARP_SHADER_LOOP_LIMIT",
    "LARP_SHADER_OPT",
    // `0`: `CS_ShadowTileBalanceRTCost`'s tile loop as the console has it (`emit::tile_balance`).
    "LARP_TILE_BALANCE_CLAMP",
    // Which rules keep a console wave run as two host waves the console's 64 lanes
    // (`emit::wave_exact`); `0`: none, the forms and lists by hash as they were.
    "LARP_WAVE_EXACT",
    // `0`: first-lane reads behind a lane branch are each half-wave's own in every program
    // (`emit::by_hash::WAVE_FIRSTS`).
    "LARP_WAVE_FIRSTS",
    // `1`: on a card found to lay one-row compute groups out as rows of 32-lane waves, a console
    // wave64 program numbers its two host waves by the group index, without a barrier
    // (`emit::wave_rows`). Off unless asked, and without effect until the host has asked the card.
    "LARP_WAVE_ROWS",
];
