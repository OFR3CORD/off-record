//! DXIL emission (decision 0003, step 3): a console vertex, pixel, compute
//! or mesh shader as a PC DXIL container (SM 6.6) that host D3D12 accepts.
//! Compute shaders keep the console's thread-group size; one that depends
//! on the lane layout (cross-lane operations) declares the console's wave
//! size (`WaveSize`), so the host device must support it.
//!
//! What the host binds for a translated shader ([`HostShader`]):
//!
//! * **User data** at `b0, space 0` (32-bit root constants or a constant
//!   buffer, per stage): dword `index` holds a root parameter's value, as
//!   [`UserData`] lists. A root-constant dword is the constant. A view
//!   table (CBV/SRV/UAV) is the byte offset of its list in
//!   `t<`[`SLOT_TABLES`]`>` times 8 (below); a sampler table is the byte
//!   offset of its first descriptor in its heap, the descriptor index times
//!   16 (the console's descriptor size). The code adds offsets in the
//!   console's units (32 bytes a view descriptor, 16 a sampler). The heap
//!   bases of dynamic resources are 0 and not listed.
//! * **Descriptors** through SM 6.6 `ResourceDescriptorHeap[]` and
//!   `SamplerDescriptorHeap[]`. The root signature needs
//!   `CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED` and `SAMPLER_HEAP_DIRECTLY_INDEXED`.
//!   - A view descriptor loaded through a root parameter of type `Table` is
//!     the view at the heap slot the host wrote in dword (address / 32) of
//!     the raw buffer `t<`[`SLOT_TABLES`]`>` in [`ROOT_CBV_SPACE`] (listed
//!     in [`HostShader::root_srvs`]): the stage's lists of host view slots,
//!     one per view table.
//!   - A table's constant view is no descriptor of its own: the dword of
//!     its list says where its constants lie, in the raw view of the title
//!     memory the card reads in place ([`heap_view_slot`], by offset:
//!     [`CONSTANTS_IN_HEAP`]) or at the start of a raw view the host made
//!     for them, and the scalar loads of the console code read raw bytes
//!     there.
//!   - A sampler descriptor through a table, and any descriptor through the
//!     heap itself (root types `ResourceHeap`, `SamplerHeap`: an index the
//!     program computes), is at the index the console address gives: the
//!     host heaps keep the title's order for the title's own slots. A
//!     computed view index is clamped to [`view_title_limit`], the null
//!     slot that ends the title's slots in the host heap.
//! * **Immediate samplers** as static samplers `s<n>, space 0`, `n` the
//!   position in [`HostShader::samplers`] (the console sampler words) and
//!   [`HostShader::static_samplers`] (the same decoded into a D3D12 static
//!   sampler description). Comparison sampling: an
//!   immediate sampler it uses has a comparison filter there (reduction
//!   type comparison, 0x80, in place of the sampler's own reduction);
//!   a heap sampler it uses must be a comparison sampler on the host.
//! * **Root CBVs and root SRVs** (raw buffers) as root descriptors
//!   `b<i>` / `t<i>` in [`ROOT_CBV_SPACE`], `i` the title's root parameter
//!   index ([`HostShader::root_cbvs`], [`HostShader::root_srvs`]); the
//!   address the title sets is the buffer's.
//! * **Vertex fetch**. The title's mesh and
//!   vertex programs fetch vertices themselves with typed-format loads
//!   (`tbuffer_load_format_*`): the format (8_8_8_8 unorm, 16_16 snorm,
//!   2_10_10_10 unorm, 8_8_8_8 and 16_16_16_16 uint...) is in the
//!   instruction, so the translation reads raw bytes and converts them
//!   itself. Their descriptors are built around a root SRV (stride 1, no
//!   record limit): the host binds the root SRV `t<slot>` above with the
//!   address the title sets, nothing more. The vertex index, the stride
//!   and the attribute offset are the shader's own arithmetic on data in
//!   that buffer (per-stream headers), not descriptor fields.
//! * **Buffer views in the heap** are declared by how the shader reads
//!   them: raw (ByteAddressBuffer) for dword loads and stores, atomics and
//!   typed-format loads without an index; structured with the used-resource
//!   entry's stride when indexed; typed with four 32-bit float channels for
//!   `buffer_load_format_*` and `buffer_store_format_*`. The host's view at
//!   that index must be of that kind and start at the console descriptor's
//!   base address (raw: `R32_TYPELESS` with the raw flag), whatever kind the
//!   title's view description says. Typed-format loads from heap
//!   descriptors (1,024 world compute programs, ray-tracing material
//!   resolves) read raw views this way.
//!
//! * **Texture atomics** use a scalar integer UAV. The host binds R32_UINT
//!   for 32-bit operations and R32G32_UINT for 64-bit operations. The latter
//!   require SM 6.6 atomic support on typed and descriptor-heap resources.
//!
//! Entry points: [`translate`] (container bytes as the title passes them
//! at pipeline creation → [`HostShader`]), [`emit`] (the same with the
//! earlier stages already run). The root constants of each stage must
//! cover [`HostShader::user_data_dwords`]. Stability: these types and the
//! binding scheme are what pipeline creation builds on; changes are
//! announced.
//! * **Signatures** as the console container has them (same semantics,
//!   registers and masks), so the input layout and stage linking are the
//!   title's; pixel outputs are plain 32-bit values.
//! * **Mesh shaders** ([`HwStage::Ms`], `ms_6_6`): user data and
//!   descriptors as above (the root constants visible to the mesh stage);
//!   the pipeline is a mesh pipeline (pipeline-state stream, no input
//!   layout) with the title's pixel shader. The thread group is the
//!   console's in lanes (`[numthreads]` in the DXIL), the vertex and
//!   primitive maxima its own, triangles only, no wave size required. The
//!   console numbers groups in x only: the draw path passes the title's
//!   count as `DispatchMesh(x, 1, 1)`. Per-primitive outputs (`PSG1`) are
//!   the console's, without `SV_PrimitiveID` and `SV_CullPrimitive` (the
//!   console never exports them).
//! * **Rectangle lists** ([`rect_list_gs`], `gs_6_6`): the console draws a
//!   rectangle from three vertices; the host has no such topology. A
//!   pipeline the title makes for rectangles (topology type 19) gets a
//!   geometry shader of ours between the translated vertex and pixel
//!   shaders and draws triangle lists with the title's own vertex counts.
//!   It binds nothing.

mod alike;
mod bitcode;
/// Typed buffer accesses run on the host GPU (normalized codes, d16 data).
#[cfg(test)]
mod buffer_tests;
/// `ds_swizzle_b32` and `ds_bpermute_b32` from a lane the console has off, translated and run on
/// the card (Windows).
#[cfg(test)]
mod absent_lane_tests;
/// Wave64 programs on a 64-lane host where not every lane runs: translated; the 16-bit sum
/// also run on a 64-lane GPU (Windows).
#[cfg(test)]
mod partial_wave_tests;
/// A console wave's decision, count and first-lane read as two host waves of 32: the rules of
/// `LARP_WAVE_EXACT` against the console's 64 lanes, translated and run on the card (Windows).
#[cfg(test)]
mod wave_exact_tests;
/// Root constant buffers in the pixel stage of a mesh pipeline, drawn on the card: which rows
/// NVIDIA's driver gives of another draw (`LARP_ROOT_CONSTANTS`).
#[cfg(test)]
mod stale_rows_tests;
pub(crate) mod by_hash;
pub mod census;
pub use by_hash::{code_key, rules_for};
pub mod sites;
mod container;
mod counted;
#[cfg(any(feature = "host", all(test, windows)))]
pub mod host;
mod lower;
mod made;
mod own_bits;
/// The screen effects a launcher's switches leave out (`LARP_NO_VIGNETTE` and the others):
/// a scoped source, keyed only in the programs it changes.
mod postfx;
mod rect;
/// DLSS Ray Reconstruction's reflection programs (`LARP_RR=1`).
mod rr;
mod sampler;
mod shader;
mod threading;
pub(crate) mod tile_balance;
pub mod validator;
mod wave;
pub mod wave_rows;

use crate::dxbc::{Container, FourCC};
use crate::native::{HwStage, NativeProgram, RootType};
use crate::{ShaderError, io, ir, resource, structure};

pub use postfx::{Strips, postfx_asked, postfx_key, postfx_strips_for, with_postfx_strips};
pub use sampler::StaticSampler;
pub use lower::{host_float_bits, host_nvidia, host_uses_wave32, set_host_max_wave, set_host_nvidia};
pub use lower::reflection_color::raw_reflection_for;
pub use rr::{REFLECTION_KEEP_MASK, WATER_RESOLVE_EXTENT, rr_enabled};
pub use rect::rect_list_gs;
pub use shader::{
    BYTES_IN_HEAP, BYTES_PLACE, CONSTANTS_IN_HEAP, CONSTANTS_REACH, MEMORY_FAULTS, MEMORY_PAGES, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_FAULTS, SLOT_MEMORY, SHIFT_STRUCTURE, SLOT_SHIFTS, SLOT_STRIDES,
    SLOT_STRIDES_COUNT, SLOT_TABLES, ROOT_VIEW_TAIL, SLOT_DIRECT_BASE, MAX_DIRECT_SLOTS, is_direct_constant_slot, DirectPlan, DirectSource, direct_plan, USER_DATA_SPACE, USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK, USER_ZERO,
    USER_REFLECTION_FRAME, USER_REFLECTION_RESOLVE, USER_GLASS_SMUDGE_UAV, GLASS_SMUDGE_FULL_BIT, GLASS_SMUDGE_SLOT_MASK,
    USER_DIRECT_ROWS, direct_rows, LIST_ENTRIES, LIST_LEAD, SLOT_LIST_BASE, list_table,
    USER_VIEW_ADDRESS, USER_VIEW_BIAS, VIEW_INTEGER, VIEW_SIGNED, VIEW_STRIDE_BITS, heap_view_slot, set_view_heap_limit, set_view_title_limit, view_heap_limit, view_title_limit,
};
pub use shader::{LOOP_REPORT_ENTRIES, ROW_REPORT, loop_report_read, loop_report_slot};

/// The loop limit without an override: 2^20.
pub const DEFAULT_LOOP_LIMIT: u32 = lower::LOOP_LIMIT;

/// The iteration count after which a translated loop is left, per lane and
/// per entry into the loop: [`DEFAULT_LOOP_LIMIT`].
///
/// With the `diagnostics` feature, `LARP_SHADER_LOOP_LIMIT` (decimal or
/// `0x` hex, at least 1) sets it instead. A loop that hits the limit in
/// every lane of a full-screen pass still runs for seconds (2^20 times a
/// 4K screen is about 10^13 iterations); a much lower limit shows whether
/// such loops are what makes a frame slow. The value is part of the
/// translation, so the shader cache must key on it (`larp-gpu`'s does).
pub fn loop_limit() -> u32 {
    static LIMIT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        if cfg!(feature = "diagnostics") {
            parse_loop_limit(std::env::var("LARP_SHADER_LOOP_LIMIT").ok().as_deref())
        } else {
            lower::LOOP_LIMIT
        }
    })
}

/// Whether a lane stopped by the iteration limit ([`loop_limit`]) says so:
/// with the `diagnostics` feature and `LARP_LOOP_REPORT` set (not `0`),
/// the back edge that stops it stores the program's hash and the loop
/// header's console offset into the host's report buffer
/// ([`loop_report_slot`], `shader::Shader::report_loop`), and the host says
/// each loop once (`larp-gpu`'s `loopreport`). So one run names every
/// program whose loop ends at the limit and not by its own test: a
/// translation that does not end (a value two host waves do not share), or
/// a count read from data the host has not got. The store changes the
/// translation, so the switch is part of the shader cache's key
/// ([`crate::SWITCHES`]); a pixel program with it writes a view, which the
/// card may run without early depth tests.
pub fn loop_report() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(feature = "diagnostics") && std::env::var_os("LARP_LOOP_REPORT").is_some_and(|v| v != "0")
    })
}

/// `LARP_ONE_WAVE_LDS`'s value: `1`/`on`/`true`/`yes` turn it on (case and surrounding
/// spaces ignored); unset or anything else leaves it off.
fn one_wave_lds_requested(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_ONE_WAVE_LDS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests: [`rooted_constants`] as asked on this thread.
    pub(crate) static TEST_ROOTED_CONSTANTS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `LARP_ROOT_CONSTANTS` (`1` on; `nvidia` on with an NVIDIA card; off otherwise. On 2026-12-23,
/// with rows the code names, lights and number plates were seen to flash with it:
/// [`rooted_in_place`]): the tables' constant views a
/// program reads through root views of its own ([`DirectConstant`]) are root constant buffers
/// of the host's (`b<`[`SLOT_DIRECT_BASE`]` + k>` in [`ROOT_CBV_SPACE`], read with constant
/// buffer loads) instead of root SRVs read as raw bytes. Which views, their ends and what the
/// host binds stay as they are. The card then has them as constants, not as memory read
/// through a buffer view. After Darner 075bf172 by trustno1-coder (GPL-3.0-or-later; the idea
/// from Vodka 0.7.2's promoted bindings, with the Whiskey fork). Part of the translation:
/// in [`crate::SWITCHES`], so the shader cache and the warm manifest key on it.
pub fn rooted_constants() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ROOTED_CONSTANTS.get() {
        return on;
    }
    static ASKED: std::sync::OnceLock<Rooted> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| rooted_asked(std::env::var("LARP_ROOT_CONSTANTS").ok().as_deref())).on(host_nvidia())
}

/// What `LARP_ROOT_CONSTANTS`, or `LARP_ROOT_LISTS`, asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rooted {
    Off,
    On,
    /// `nvidia`: with an NVIDIA card. The card is known once the host is made, so this is not
    /// answered before a translation asks.
    Nvidia,
}

impl Rooted {
    fn on(self, nvidia: bool) -> bool {
        self == Rooted::On || self == Rooted::Nvidia && nvidia
    }
}

/// [`rooted_constants`], or [`rooted_lists`], as `value` asks for it. (Off unless asked, on any card: what a start of
/// the program asks for by itself is not said here, so that a change of it is no change of the
/// translator.)
fn rooted_asked(value: Option<&str>) -> Rooted {
    match value.map(str::trim) {
        Some("1") => Rooted::On,
        Some("nvidia") => Rooted::Nvidia,
        _ => Rooted::Off,
    }
}

#[test]
fn root_constants_are_off_unless_asked_and_nvidia_means_that_card_alone() {
    for (value, other, nvidia) in [
        (None, false, false),
        (Some(""), false, false),
        (Some("0"), false, false),
        (Some("yes"), false, false),
        (Some(" nvidia "), false, true),
        (Some("1"), true, true),
    ] {
        let asked = rooted_asked(value);
        assert_eq!((asked.on(false), asked.on(true)), (other, nvidia), "{value:?}");
    }
}

/// `LARP_EVEN_MEETINGS` (on; `0` turns it off): in a thread group of several console waves, each
/// run as two host waves that meet at group barriers, every wave passes as many of those whichever
/// way it goes (`bitcode/meetings.rs`). Without it the ways of a branch one console wave takes and
/// another does not have a different number, and the group's barriers no longer line up. Part of
/// the translation: in [`crate::SWITCHES`].
fn even_meetings() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_EVEN_MEETINGS").ok().as_deref().map(str::trim) != Some("0"))
}

#[cfg(test)]
thread_local! {
    /// Tests: [`rooted_in_place`] as asked on this thread.
    pub(crate) static TEST_ROOTED_IN_PLACE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `LARP_ROOT_CONSTANTS_IN_PLACE` (on; `graphics`: in the stages of a graphics pipeline alone;
/// `0`: in none): with [`rooted_constants`], a root constant buffer of a table's constant view
/// is read where the view lies whatever its first byte, by a `compute` program or a graphics
/// stage. A root constant buffer begins on 256 bytes and the
/// title's views on 16, so the host binds the 256 bytes below the view and tells the program
/// by how many rows the view begins after them ([`USER_DIRECT_ROWS`], four bits a view); the
/// program adds them to the row of each load. Without it a view off 256 bytes is copied on
/// the CPU, from title memory at the list's close or submission: other bytes than the card
/// read in place when the title wrote them again in between, zeros past the view's size
/// where the card read on, and a copy for each such view (about 3,300 a frame of 5,400).
/// The form is FUNK 2's 7ec1724 (a row shift in user data below `va & !0xFF`), with the
/// rows kept within the 64 KiB a constant buffer view shows. Part of the translation: in
/// [`crate::SWITCHES`].
///
/// So no row of such a buffer is one the driver knows when it compiles the program, in any
/// stage and on any card. That is what NVIDIA's driver needs to give a draw its own constants:
/// at a row the code names, a pixel program of a mesh-shader pipeline now and then gets those
/// of a draw before ([`USER_ZERO`]; lights that flash and another car's number plate, seen on
/// 2026-12-23 with this buffer read at such rows). Where the rows are not added so (`0`), a
/// graphics stage on NVIDIA adds the host's zero to them (`lower.rs` `rows_before`): there is no
/// form left with a row the code names in a stage that was seen to read it wrong. `graphics`
/// leaves such rows in compute programs, which read their user data so in every build: for
/// comparing what the card makes of the two.
pub fn rooted_in_place(compute: bool) -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ROOTED_IN_PLACE.get() {
        return on;
    }
    static ASKED: std::sync::OnceLock<[bool; 2]> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| in_place_asked(std::env::var("LARP_ROOT_CONSTANTS_IN_PLACE").ok().as_deref()))[usize::from(compute)]
}

/// [`rooted_in_place`] as `value` asks for it: for a graphics stage, for a compute program.
fn in_place_asked(value: Option<&str>) -> [bool; 2] {
    match value.map(str::trim) {
        Some("0") => [false; 2],
        Some("graphics") => [true, false],
        _ => [true; 2],
    }
}

#[test]
fn constants_are_read_in_place_unless_asked_otherwise() {
    for (value, asked) in [
        (None, [true; 2]),
        (Some("1"), [true; 2]),
        (Some(" graphics "), [true, false]),
        (Some("0"), [false; 2]),
        (Some(""), [true; 2]),
    ] {
        assert_eq!(in_place_asked(value), asked, "{value:?}");
    }
}

/// With the `diagnostics` feature and `LARP_ROOT_ROWS_PROBE=1`, and [`rooted_constants`]: the
/// proof of the driver's fault in the title's own draws. Root constant buffers are read as they
/// were on 2026-12-23, at the rows the code names, and a pixel program on NVIDIA reads each of
/// its first such rows a second time, at that row plus the host's zero ([`USER_ZERO`]): both
/// loads are of one buffer in one draw, so any difference is the driver's. A pixel that finds
/// one says which program, view and row in the host's report buffer
/// (`shader::Shader::report_row`), and `larp-gpu`'s `loopreport` says each once. Never for play:
/// the draws are wrong as they were then. Part of the translation: in [`crate::SWITCHES`].
pub fn root_rows_probe() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ROOT_ROWS_PROBE.get() {
        return on;
    }
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // (`rooted_constants` is asked each time: its answer may wait for the card.)
    *ASKED.get_or_init(|| cfg!(feature = "diagnostics") && std::env::var("LARP_ROOT_ROWS_PROBE").is_ok_and(|v| v.trim() == "1"))
        && rooted_constants()
}

/// `LARP_ROOT_LISTS` (`1` on; `nvidia` on with an NVIDIA card; off until it is measured): the lists that name the views of the
/// tables a program reads at two places fixed in its code or more ([`SLOT_TABLES`]), up to three,
/// are root constant buffers of the host's too ([`SLOT_LIST_BASE`]). A view's heap slot, and the
/// bytes a raw view begins early by ([`SLOT_SHIFTS`]), are then constants, where the card reads
/// one and then the other from memory before every access. After Darner 72c9f222 by
/// trustno1-coder (GPL-3.0-or-later; `DARNER_ROOT_LISTS`: card time 36.3 to 35.4 ms a frame,
/// compute programs 19.5 to 18.7, RTX 5070, native 1440p), with the driver's fault kept out from
/// the start: a graphics stage on NVIDIA reads them at no row the driver knows ([`USER_ZERO`]).
/// With or without [`rooted_constants`]. Part of the translation: in [`crate::SWITCHES`].
pub fn rooted_lists() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_ROOTED_LISTS.get() {
        return on;
    }
    static ASKED: std::sync::OnceLock<Rooted> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| rooted_asked(std::env::var("LARP_ROOT_LISTS").ok().as_deref())).on(host_nvidia())
}

#[cfg(test)]
thread_local! {
    /// Tests: [`rooted_lists`] as asked on this thread.
    pub(crate) static TEST_ROOTED_LISTS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests: [`root_rows_probe`] as asked on this thread.
    pub(crate) static TEST_ROOT_ROWS_PROBE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `LARP_ONE_WAVE_LDS` (off by default): LDS in a compute group that is one host wave of 32
/// lanes, ported from larp-more-better 862f596 (`v0.7.0-experimental`, GPL-3.0-or-later;
/// `lower::one_wave`):
/// - the group meets (a group barrier) where a lane region that wrote LDS rejoins flow every
///   lane runs that reads it later, and after an LDS write only some lanes make before the
///   next access: the host's lanes of one wave need not run in step as the console's do;
/// - a dword the first thread sets to a constant and lanes OR into, read back in the same
///   block, is read as the constant or-ed with a wave OR (`WaveActiveBitOr`);
/// - LDS the lowest lane stores in a branch of its own and the lanes read back after it is
///   read as that lane's register (`WaveReadLaneAt`).
///
/// Only where the host's own widest waves are 32 lanes (NVIDIA): off on a 64-lane host (AMD)
/// and for its 32-lane retries. Part of the translation: in [`crate::SWITCHES`], so the shader
/// cache and the warm manifest key on it.
pub fn one_wave_lds() -> bool {
    if !lower::host_max_wave_is_32() {
        return false;
    }
    #[cfg(test)]
    if let Some(on) = TEST_ONE_WAVE_LDS.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| one_wave_lds_requested(std::env::var_os("LARP_ONE_WAVE_LDS").as_deref()))
}

/// Whether this program's loops closed by a jump are tested against the
/// iteration limit at a way out of their own (`lower`'s `fold_limits`)
/// instead of at the jump, which otherwise adds a second way out to the
/// program's end: `LARP_SHADER_OPT` bit 2048 ([`bitcode::opt::LOOP_FOLD`]),
/// for the light gather's programs only ([`FOLDED_PROGRAMS`]), where the
/// second way out kept the whole program's values live in each loop (192
/// VGPRs where 144 do on AMD). Ported from jaxe (GPL-3.0-or-later) 251ce4f
/// by MrEikka, where it is `JAXE_LOOP_FOLD`.
pub(crate) fn loop_fold() -> bool {
    shader_opt() & bitcode::opt::LOOP_FOLD != 0 && FOLDED_PROGRAMS.binary_search(&by_hash::current_hash()).is_ok()
}

/// The light gather's programs (`Gather_Classified_*`, by their hash as the logs name it): with the iteration
/// limit at the jump back, the host's compiler kept the whole program's values live in each loop (192 VGPRs where
/// 144 do on AMD), the slow 20 ms passes. Sorted, for [`loop_fold`].
const FOLDED_PROGRAMS: &[u64] = &[
    0x0184869d6e47e5fa,
    0x037ba4fa5aecbf89,
    0x0a4eca09cad151c0,
    0x26cf79a814c4a7c8,
    0x2862e80ae0bfbd1f,
    0x481d8caa494c661c,
    0x5d31643ffcd84085,
    0x756fa3f4e4b4e935,
    0x776d835da5ffa646,
    0x7c1419b5888b6d38,
    0x84eafa50504bc9ef,
    0x85f8e9aba7fde2a6,
    0x87df99711607dd60,
    0x8a7b68076089f7a8,
    0x8bbcbda6008eaa37,
    0x90f66a7ce8cd6085,
    0x915ed81ea580a276,
    0x919bafe017d59512,
    0x9c6637ef8c1f1d96,
    0xa76402b7158613cf,
    0xb3077d23eaff71b8,
    0xb4939788e50c1ed7,
    0xbba90b2f0ff2eada,
    0xbc6ca78d5425c179,
    0xc33149466b5352ed,
    0xc7feccae4e01e454,
    0xce30cb330ef34306,
    0xdb18772fff8e2c62,
    0xdd1a1a8167ae636e,
    0xdf3aef23e6df0b24,
    0xe5008781a83e9e6d,
    0xede59e0c382bd4d9,
];

/// The clean-up passes that run over a translated program before it is
/// written (`bitcode::opt`): a set of that module's pass bits. Every pass
/// is exact, so the switch is for telling a translator fault from a
/// clean-up fault, and for measuring what the clean-up is worth.
/// `LARP_SHADER_OPT`:
/// - unset: every pass but the opt-in 65536.
/// - `0`: none (the module as the lowering made it).
/// - a number (decimal or `0x` hex): those passes; 1 dead code, 2 constants
///   and identities, 4 one instruction for one value, 8 what a branch taken
///   says about its condition, 16 one read for one place within a block,
///   32 a first-lane read of two host waves without the round that asks
///   which half has a lane (where every lane has one).
///   64 one read for one place of a buffer the program cannot change,
///   over the blocks above it.
///   128 merges contiguous provably non-wrapping scalar `rawBufferLoad.f32`
///   calls into wide loads.
///   256 eliminates or narrows provably redundant `v_mul_legacy_f32`
///   zero-guards.
///   512 a heap handle of a uniform index, and what its index is made
///   from, made once in a block above the loops and branches that use it
///   (upstream #5949's HOIST, which upstream numbers 128).
///   1024 backward guarded-demand simplification: values a dominating
///   branch, select or conjunction proves are simplified at their guarded
///   uses (upstream #5974's GUARDED, which upstream numbers 512).
///   2048 the light gather's loops closed by a jump take the iteration
///   limit's test at their own way out ([`loop_fold`]; jaxe's LOOP_FOLD).
///   4096 redundant unsigned address clamps and masks removed by integer
///   bounds, and integer cast chains made one cast (VODKA's INT_RANGE).
///   8192 native bitfield extracts for shift-and-mask pairs, and bit counts
///   of low-bit masks made the count or a `UMin` (VODKA's IDIOMS).
///   16384 what 128 leaves of adjacent raw reads joined: `i32` reads, reads
///   already 2-3 dwords wide, any alignment of 4 or more, and `or` offsets
///   (VODKA's raw widening).
///   32768 one more dominator walk for reads and handles when the passes'
///   rounds run out with the module still changing (VODKA's post-retype
///   dominator reuse).
///   65536 (opt-in: not in the unset default) a float product read once by
///   a float add in its block made one `FMad` (VODKA's FAST_FP contraction;
///   not exact, and it gave VODKA black spots on skin).
///   131072 with 256: a one-sided legacy-multiply guard whose other factor
///   is finite, of normal magnitude and one sign made `(x + 0.0) * k` or
///   `(0.0 - x) * -k` (exact; an add for a compare and a select).
/// - with the passes, a bit that is not a pass: [`OPT_F16_OPS`] (1 << 20).
///   When unset, on only where the host is AMD's ([`set_host_amd`]): NVIDIA's
///   Ampere/Ada run a lone `half` at half the f32 rate (FP16 matches FP32
///   only packed in pairs, which scalar DXIL does not promise), so there and
///   on others it is asked for by giving the bit. Either way only where the
///   host device runs native 16-bit operations ([`set_host_native_16bit`]);
///   else it is dropped here.
///
/// Part of the translation: the shader cache keys on it (`larp-gpu`'s
/// does), and on the host's vendor and capability beside it, so
/// translations with and without native 16-bit operations never share an
/// entry.
pub fn shader_opt() -> u32 {
    #[cfg(test)]
    if let Some(p) = TEST_SHADER_OPT.with(std::cell::Cell::get) {
        return p;
    }
    static PASSES: std::sync::OnceLock<(u32, bool, Option<bool>)> = std::sync::OnceLock::new();
    let (asked, given, licm) = *PASSES.get_or_init(|| {
        let (asked, given) = parse_shader_opt_all(std::env::var("LARP_SHADER_OPT").ok().as_deref());
        let licm = match std::env::var("LARP_LICM").ok().as_deref().map(str::trim) {
            Some("0") => Some(false),
            Some("1") => Some(true),
            _ => None,
        };
        (asked, given, licm)
    });
    // `LARP_LICM` (`1` on, `0` off; on with an NVIDIA card, where it was measured, unless
    // `LARP_SHADER_OPT` gives the passes itself): loop-invariant code motion beside the passes
    // asked (`bitcode::opt::LICM`, not among `ALL`).
    let asked = with_licm(asked, given, licm, host_nvidia());
    // host-scoped {
    // (`LARP_AMD_HELD_PASSES`: a program AMD's compiler faults on, held to fewer passes)
    let asked = amd_held_passes(by_hash::current_hash(), asked);
    // host-scoped }
    host_passes(asked, given, host_amd(), host_native_16bit() && !F16_OFF_HERE.with(std::cell::Cell::get)) | rule_passes()
}

#[cfg(test)]
thread_local! {
    /// Tests: [`class_tests`] as asked on this thread.
    pub(crate) static TEST_CLASS_TESTS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `LARP_CLASS_TESTS` (`1` on; off by default): `v_cmp_class_f32` with a mask of classes
/// known at translation lowers as the interval tests of the float's bits that the mask asks
/// for (`bitcode/opt/classes.rs`: "an infinity" is one `and` and one compare), not as the
/// class's number and the mask's bit of it. Exact. Part of the translation: in
/// [`crate::SWITCHES`], so the shader cache and the warm manifest key on it.
pub(crate) fn class_tests() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_CLASS_TESTS.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_CLASS_TESTS").is_ok_and(|v| v.trim() == "1"))
}

/// The translator rules that are passes over the finished module (`bitcode::opt::RULES`),
/// each asked for by a switch of its own (`1` on; unset or anything else off) and so not
/// among `LARP_SHADER_OPT`'s bits. Part of the translation: the switches are in
/// [`crate::SWITCHES`], so the shader cache and the warm manifest key on them.
/// - `LARP_MASK_ALGEBRA`: [`bitcode::opt::MASKS`], the lane masks' select chains as boolean
///   functions (`bitcode/opt/masks.rs`).
/// - `LARP_HALF_CUT`: [`bitcode::opt::HALF_CUT`], a half interpolant that is only widened
///   again cut on the float's bits (`bitcode/opt/half_cut.rs`; the lowering names its
///   narrowings for it only with the switch on).
fn rule_passes() -> u32 {
    static ASKED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let on = |name: &str| std::env::var(name).is_ok_and(|v| v.trim() == "1");
        let mut passes = 0;
        if on("LARP_MASK_ALGEBRA") {
            passes |= bitcode::opt::MASKS;
        }
        if on("LARP_HALF_CUT") {
            passes |= bitcode::opt::HALF_CUT;
        }
        passes
    })
}

/// `asked` with loop-invariant code motion as `LARP_LICM` says (`licm`: `1`, `0` or unset):
/// unset, it is on with an NVIDIA card unless `LARP_SHADER_OPT` gave the passes itself.
fn with_licm(asked: u32, given: bool, licm: Option<bool>, nvidia: bool) -> u32 {
    if licm.unwrap_or(!given && nvidia) { asked | bitcode::opt::LICM } else { asked }
}

#[cfg(test)]
mod licm_switch_tests {
    use super::bitcode::opt::{ALL, LICM};
    use super::with_licm;

    #[test]
    fn larp_licm_decides_the_pass_and_unset_follows_the_card() {
        assert_eq!(with_licm(ALL, false, Some(true), false), ALL | LICM);
        assert_eq!(with_licm(ALL, false, Some(false), true), ALL);
        assert_eq!(with_licm(ALL, false, None, true), ALL | LICM, "unset: on with NVIDIA");
        assert_eq!(with_licm(ALL, false, None, false), ALL);
        assert_eq!(with_licm(ALL, true, None, true), ALL, "LARP_SHADER_OPT given: only what it names");
        assert_eq!(with_licm(ALL | LICM, true, None, false), ALL | LICM);
        assert_eq!(with_licm(ALL | LICM, true, Some(false), false), ALL | LICM, "a bit LARP_SHADER_OPT names stays");
    }
}

/// [`shader_opt`] from `LARP_SHADER_OPT`'s bits (`asked`, a number `given` or
/// not), whether the host is AMD's and whether native 16-bit operations may be
/// used here.
fn host_passes(asked: u32, given: bool, amd: bool, native16: bool) -> u32 {
    if native16 && (given || amd) { asked } else { asked & !OPT_F16_OPS }
}

thread_local! {
    /// The translation on this thread is the ray-query form of a program
    /// ([`without_f16_ops`]).
    static F16_OFF_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `f` with [`OPT_F16_OPS`] off on this thread: the ray-query form of a program
/// ([`sites`]) never gets 16-bit types (NVIDIA's drivers have failed on 16-bit
/// types in ray tracing). Its passes are as the cache keys them otherwise; the
/// form is only taken where the program is listed, the same for every run.
fn without_f16_ops<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            F16_OFF_HERE.with(|c| c.set(self.0));
        }
    }
    let _guard = Reset(F16_OFF_HERE.with(|c| c.replace(true)));
    f()
}

/// `LARP_MESH_CARRY`: how the passes of a folded mesh shader share the reads that depend on
/// neither the thread nor the pass ([`bitcode::carry`]). `1`: each is done by the first pass
/// that reaches it and kept for the later ones; `flags`: the same with a flag for every block
/// (for comparison); `hoist`: NOT exact, for timing only; `safe`: the plain move kept to what
/// is harmless above the loop, with [`ROOT_VIEW_TAIL`] bytes kept readable behind the title's
/// root views by the layer ([`root_view_tail`]). Anything else: every pass reads.
pub(crate) fn mesh_carry() -> bitcode::carry::Carry {
    #[cfg(test)]
    if let Some(c) = TEST_MESH_CARRY.get() {
        return c;
    }
    static MODE: std::sync::OnceLock<bitcode::carry::Carry> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| mesh_carry_value(std::env::var("LARP_MESH_CARRY").ok().as_deref()))
}

fn mesh_carry_value(value: Option<&str>) -> bitcode::carry::Carry {
    use bitcode::carry::Carry;
    match value.map(str::trim) {
        Some("1") => Carry::Guard,
        Some("carry") => Carry::Auto,
        Some("flags") => Carry::Flags,
        Some("hoist") => Carry::Hoist,
        Some("safe") => Carry::Safe,
        _ => Carry::Off,
    }
}

/// The bytes the layer keeps readable from the address of every root shader resource view
/// of the title's it binds, for translations that read such a view at a fixed offset before
/// they know that a pass gets to the read (`LARP_MESH_CARRY=safe`, `bitcode::carry`):
/// [`ROOT_VIEW_TAIL`] with that switch, 0 without it (the layer then binds as it always did).
pub fn root_view_tail() -> u64 {
    if mesh_carry() == bitcode::carry::Carry::Safe { u64::from(ROOT_VIEW_TAIL) } else { 0 }
}

#[cfg(test)]
thread_local! {
    /// A test's own [`mesh_carry`].
    pub(crate) static TEST_MESH_CARRY: std::cell::Cell<Option<bitcode::carry::Carry>> = const { std::cell::Cell::new(None) };
}

thread_local! {
    /// What [`bitcode::carry`] did to the last mesh shader folded on this thread.
    static MESH_CARRIED: std::cell::Cell<bitcode::carry::Carried> = const { std::cell::Cell::new(bitcode::carry::Carried {
        reads: 0, kept: 0, values: 0, blocks: 0, flags: 0, phis: 0, in_loops: 0, other: 0,
    }) };
}

pub(crate) fn note_mesh_carry(c: &bitcode::carry::Carried) {
    MESH_CARRIED.set(*c);
    if std::env::var_os("LARP_MESH_CARRY_REPORT").is_some() {
        eprintln!("mesh carry {}: {c:?}", format_args!("{:016x}", by_hash::current_hash()));
    }
}

/// A bit of `LARP_SHADER_OPT` ([`shader_opt`]), not a pass: the console's
/// f16 add, subtract and multiply (`v_add_f16`, `v_sub_f16`, `v_subrev_f16`,
/// `v_mul_f16`, and each half of `v_pk_add_f16` and `v_pk_mul_f16`) as native
/// `half` operations (shader model 6.2 16-bit types) where MODE rounds 16-bit
/// results to nearest even and the instruction has no output modifier or
/// clamp. Exact: an f32 has more than twice an f16's precision plus two bits,
/// so the f32 operation on two halves rounded once to f16 (the translation
/// without this bit) is the f16 operation rounded once to nearest even, as
/// the console's is; f16 denormals are kept by both (the title's MODE keeps
/// them, native 16-bit types never flush them), and no f32 result of two
/// halves is an f32 denormal. abs/neg source modifiers act on the sign bit,
/// as the console's do. Only a NaN's payload may differ (a NaN either way).
/// Only where the host device runs native 16-bit operations
/// ([`set_host_native_16bit`]), by default only on AMD's ([`shader_opt`]), and
/// never in the ray-query form of a program ([`without_f16_ops`]). Ported from jaxe (GPL-3.0-or-later) 4da2e64,
/// where it is `OPT_F16_OPS` with `OPT_NATIVE_F16`.
pub const OPT_F16_OPS: u32 = 1 << 20;

/// Whether f16 add, subtract and multiply are native `half` operations
/// ([`OPT_F16_OPS`]).
pub(crate) fn f16_ops() -> bool {
    shader_opt() & OPT_F16_OPS != 0
}

/// Whether the host GPU is AMD's (`VendorId` 0x1002): [`OPT_F16_OPS`] is in the
/// default passes there only ([`shader_opt`]).
static HOST_AMD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tells the translator whether the host GPU is AMD's, before the first
/// translation and before the shader cache's identity is taken.
pub fn set_host_amd(amd: bool) {
    HOST_AMD.store(amd, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the host GPU is AMD's ([`set_host_amd`]).
pub fn host_amd() -> bool {
    HOST_AMD.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the host device runs native 16-bit operations: 0 not told (a
/// translation without a host: taken as no), 1 yes, 2 no.
static HOST_NATIVE_16BIT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Tells the translator whether the host device runs native 16-bit
/// operations (`D3D12_OPTIONS4` `Native16BitShaderOpsSupported`, at shader
/// model 6.2 or later), before the first translation and before the shader
/// cache's identity is taken ([`OPT_F16_OPS`]).
pub fn set_host_native_16bit(on: bool) {
    HOST_NATIVE_16BIT.store(if on { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the host device runs native 16-bit operations
/// ([`set_host_native_16bit`]; no where it was not told).
pub fn host_native_16bit() -> bool {
    HOST_NATIVE_16BIT.load(std::sync::atomic::Ordering::Relaxed) == 1
}

#[cfg(test)]
thread_local! {
    static TEST_SHADER_OPT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn with_shader_opt<R>(passes: u32, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<u32>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_SHADER_OPT.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_SHADER_OPT.with(|c| c.replace(Some(passes)));
    let _guard = Reset(prev);
    f()
}

/// `LARP_SHADER_OPT`'s value; every pass when it is unset or
/// unreadable.
fn parse_shader_opt(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    parsed.map_or(bitcode::opt::ALL, |n| n & bitcode::opt::KNOWN)
}

/// `LARP_SHADER_OPT`'s value with its bits that are not passes
/// ([`OPT_F16_OPS`]: on when unset or unreadable, else as given), and
/// whether a number was given (else [`shader_opt`] leaves `OPT_F16_OPS` to
/// the host's vendor).
fn parse_shader_opt_all(value: Option<&str>) -> (u32, bool) {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    (parse_shader_opt(value) | parsed.map_or(OPT_F16_OPS, |n: u32| n & OPT_F16_OPS), parsed.is_some())
}

/// `LARP_SHADER_LOOP_LIMIT`'s value; the default when it is unset,
/// unreadable or 0.
fn parse_loop_limit(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    match parsed {
        Some(n) if n > 0 => n,
        _ => lower::LOOP_LIMIT,
    }
}

/// The digest D3D12 checks in a DXBC container's header (bytes 4..20): the
/// hash of the container's bytes from 20 on, as translations carry it
/// (`container::hash`). For containers made elsewhere (shader replacement).
pub fn container_digest(container: &[u8]) -> [u8; 16] {
    container::hash(container.get(20..).unwrap_or_default())
}

/// A translated shader and what the host binds for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostShader {
    pub stage: HwStage,
    /// The DXIL container, hashed as D3D12 expects.
    pub dxil: Vec<u8>,
    /// The user-data dwords the shader reads.
    pub user_data: Vec<UserData>,
    /// Immediate samplers: the four sampler words of `s<n>`.
    pub samplers: Vec<[u32; 4]>,
    /// The same samplers decoded, `s<n>` at position n: the static sampler
    /// descriptions the host's root signature declares.
    pub static_samplers: Vec<StaticSampler>,
    /// Root CBVs the shader reads: root parameter indices, each bound as
    /// `b<index>` in [`ROOT_CBV_SPACE`].
    pub root_cbvs: Vec<u8>,
    /// Root SRVs (raw buffers) the shader reads: `t<index>` in
    /// [`ROOT_CBV_SPACE`].
    pub root_srvs: Vec<u8>,
    /// Root UAVs (raw buffers) the shader reads or writes: `u<index>` in
    /// [`ROOT_CBV_SPACE`].
    pub root_uavs: Vec<u8>,
    /// Heap descriptors that can be selected from root state at bind time.
    pub root_indexed_views: Vec<crate::resource::RootIndexedView>,
    /// Table descriptors (root parameter, dword in the table), in order,
    /// whose buffer the shader moves sixteen bits a channel through as
    /// unsigned integers, through an unsigned handle: every access through
    /// the place is a d16
    /// typed access (`buffer_load_format_d16_*`, `buffer_store_format_d16_*`)
    /// or a format load whose result the code reads only as halves, and the
    /// program picks nothing from that table at run time. On the console
    /// those 16 bits move as they are through a 16-bit integer view (the
    /// title's `R16G16B16A16_UINT` and `R16_UINT` buffers) and a 16-bit
    /// float one alike; an unsigned view carries them unchanged, and the
    /// host shows a 16-bit float or signed buffer view at these places as
    /// the unsigned format of the same layout.
    pub half_views: Vec<(u8, u32)>,
    /// The accesses lowered so, for the log.
    pub half_accesses: u32,
    /// A console wave64 compute program run as two host waves of 32 that meet at a group
    /// barrier around its LDS accesses (`lower::Lower::split_lds`): the meetings made, and
    /// those left out where no LDS write can lie since the halves last met
    /// (`lower::lds_left_out`). Zero for every other program.
    pub lds_meetings: [u32; 2],
    /// A console wave64 compute program run as two host waves of 32: the form it was taken
    /// in and its cross-lane operations whose result can differ from the console's 64 lanes
    /// ([`census::Report::unpack`]). Zero for every other program.
    pub waves: [u32; 2],
    /// The tables' constant views the program reads, each one it loads from
    /// a fixed place in a table ([`SLOT_TABLES`]): root parameter, dword of
    /// the view in its table, the end of the bytes it reads there at
    /// offsets fixed in its code, and the number of its reads at offsets
    /// the code computes. For the host's diagnostics: the reads past a
    /// view's size.
    pub constant_reads: Vec<(u8, u32, u32, u32)>,
    /// The table entries (root parameter, entry) whose dword the program
    /// takes as a view's heap slot alone: it reads the view's descriptor as
    /// numbers (its size), reads or writes the view through a handle that
    /// is no raw shader view's, or (for the programs
    /// `by_hash::BOUNDED_SCALAR_READS` names) needs its bounds for a scalar
    /// buffer read at an offset the code computes. With
    /// [`EVERY_ENTRY`] for the entry: any entry of the table (it reaches
    /// the table for such a use at a place its code does not fix). At
    /// every other entry the host may name a buffer view's bytes where they
    /// lie in place of a view ([`BYTES_IN_HEAP`]): the program makes only
    /// raw handles of it, which take the dword either way, or none.
    pub slot_views: Vec<(u8, u32)>,
    /// The tables' constant views the program reads through a root SRV of
    /// their own ([`SLOT_DIRECT_BASE`]), not through the lists.
    pub direct_constants: Vec<DirectConstant>,
}

/// A table's constant view the shader reads only at offsets fixed in its
/// code, from one fixed place in its table: as root SRV `t<root_slot>` in
/// [`ROOT_CBV_SPACE`] (no bounds), which the host binds at the view's
/// constants with at least `end` bytes readable there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectConstant {
    /// [`SLOT_DIRECT_BASE`] + k.
    pub root_slot: u8,
    /// The table's root parameter.
    pub table_param: u8,
    /// The view's entry in the table (its byte offset over 32).
    pub entry: u32,
    /// The end of the bytes the shader reads (1..=65536).
    pub end: u32,
}

/// The entry of [`HostShader::slot_views`] that stands for every entry of
/// its table.
pub const EVERY_ENTRY: u32 = u32::MAX;

impl HostShader {
    /// Size of the user-data buffer the shader declares, in dwords (a
    /// multiple of 4; 0 when it reads none). Root constants must cover it.
    pub fn user_data_dwords(&self) -> u32 {
        let n = self
            .user_data
            .iter()
            .map(|u| u.index + 1)
            .max()
            .unwrap_or(0);
        n.next_multiple_of(4)
    }

    /// The most root signature dwords `larp-gpu`'s host pipeline spends on this
    /// shader's bindings ([`root_dwords_bound`]).
    pub fn root_dwords_bound(&self) -> u32 {
        root_dwords_bound(&self.user_data, &self.root_srvs, self.root_cbvs.len(), self.root_uavs.len())
    }
}

/// The dwords D3D12 allows a root signature.
pub const ROOT_DWORDS: u32 = 64;
/// The most a graphics stage's bindings may reach ([`HostShader::root_dwords_bound`])
/// with views read through root SRVs of their own ([`DirectConstant`]): a pipeline's two
/// stages share [`ROOT_DWORDS`], with room for the quad mask stage's dwords.
pub const DIRECT_BUDGET_GRAPHICS: u32 = 30;
/// [`DIRECT_BUDGET_GRAPHICS`] for a compute stage, which has the root signature alone.
pub const DIRECT_BUDGET_COMPUTE: u32 = 56;
const _: () = assert!(2 * DIRECT_BUDGET_GRAPHICS + 4 <= ROOT_DWORDS && DIRECT_BUDGET_COMPUTE <= ROOT_DWORDS);

/// The root signature dwords `larp-gpu`'s host pipeline spends at most on bindings of
/// these: the user data (a multiple of 4), two a root view, one the lists' table
/// ([`SLOT_TABLES`]), two a root UAV (some are one-view tables, one). One rule for the
/// translator's budget and the tests, which `larp-gpu` checks its layout against.
pub fn root_dwords_bound(user_data: &[UserData], root_srvs: &[u8], root_cbvs: usize, root_uavs: usize) -> u32 {
    let user = user_data.iter().map(|u| u.index + 1).max().unwrap_or(0).next_multiple_of(4);
    let srvs: u32 = root_srvs.iter().map(|&s| if s == SLOT_TABLES { 1 } else { 2 }).sum();
    user + srvs + 2 * (root_cbvs + root_uavs) as u32
}

/// One dword of user data and the root parameter that fills it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserData {
    /// Dword in the user-data buffer (the console's user-data index).
    pub index: u32,
    /// Root parameter index in the title's root signature.
    pub slot: u8,
    /// `Constants` or `Table` (see the module notes for the value).
    pub root: RootType,
    /// Dword within the parameter.
    pub dword: u32,
}

/// Translates the vertex, pixel, compute or mesh program of a console
/// shader container.
pub fn translate(container: &[u8]) -> Result<HostShader, ShaderError> {
    // host-scoped {
    // (`LARP_AMD_WAVE_RETRY`: refused on a 64-lane host, once more with the 32-lane forms)
    if let Some(retried) = wave32_retry(container) {
        return retried;
    }
    // host-scoped }
    let _zone = larp_tracy::zone!("shader: translate");
    let c = Container::parse(container)?;
    let native = first_program(&c)?;
    translate_native(&c, native)
}

/// [`translate`] of one of the programs of `c`, as [`crate::native_programs`] reads it: everything the
/// game's translation does with it. (`off-record translate` takes its shader from here too, so that
/// what it lists, validates and compares is what is played.)
pub fn translate_native(c: &Container, mut native: NativeProgram) -> Result<HostShader, ShaderError> {
    // (`CS_ShadowTileBalanceRTCost`'s tile loop bounded as the console's array bounds it)
    tile_balance::apply(c.raw, &mut native);
    // The screen effects left out, as this thread is asked ([`with_postfx_strips`]; none
    // unless a `LARP_NO_...` switch is set: the code as it was).
    postfx::apply(&mut native);
    let p = crate::spill::build(&native)?;
    // Host ray queries in place of listed structure walks ([`sites`]); as before if that
    // form does not translate.
    if let Some(q) = sites::substituted(c, &native, &p) {
        match without_f16_ops(|| translate_built(c, &native, &q)) {
            Ok(shader) => return Ok(shader),
            Err(e) => sites::note(by_hash::hash(c), &format!("translated with its walks: {e}")),
        }
    }
    translate_built(c, &native, &p)
}

/// [`translate`] of a pixel program's container, as the variant that takes the
/// quad sample mask: the program begins by killing every pixel whose bit of the
/// [`USER_QUAD_MASK`] dword is clear, and is depth-tested after it runs
/// (`lower::with_quad_mask`). Programs of other stages translate as by [`translate`].
pub fn translate_quad_masked(container: &[u8]) -> Result<HostShader, ShaderError> {
    lower::with_quad_mask(|| translate(container))
}

/// An input or output by its semantic, as D3D12 links stages.
pub type Semantic = (String, u32);

/// What a shader's signature leaves out ([`translate_without_unread`], [`translate_for_inputs`]).
/// It is left out when the shader is written ([`shader::Shader::finish`]), never before the
/// program is lowered: where a packed 16-bit value lies is worked out from the whole signature.
enum Link {
    /// A pixel program's inputs that it never reads.
    Unread,
    /// Every output of a mesh program a pixel program of these inputs does not ask for (never a
    /// system value).
    For(Vec<Semantic>),
}

thread_local! {
    static LINK: std::cell::RefCell<Option<Link>> = const { std::cell::RefCell::new(None) };
}

fn with_link<R>(link: Link, f: impl FnOnce() -> R) -> R {
    let was = LINK.replace(Some(link));
    let r = f();
    LINK.replace(was);
    r
}

/// Which of a finished pixel program's inputs, or a mesh program's per-vertex outputs, [`LINK`]
/// leaves out; `None` where it leaves out none.
pub(super) fn left_out(pixel: bool, elements: &[container::SigElement]) -> Option<Vec<bool>> {
    let out: Vec<bool> = LINK.with_borrow(|link| match link {
        Some(Link::Unread) if pixel => elements.iter().map(|e| e.kind == 0 && e.usage == 0).collect(),
        // (D3D12 does not mind the case of a semantic)
        Some(Link::For(asked)) if !pixel => elements
            .iter()
            .map(|e| e.kind == 0 && !asked.iter().any(|(name, index)| *index == e.index && name.eq_ignore_ascii_case(&e.name)))
            .collect(),
        _ => Vec::new(),
    });
    out.contains(&true).then_some(out)
}

/// The inputs a translated pixel program declares, with whether it reads each (system values are
/// not among them).
pub fn declared_inputs(dxil: &[u8]) -> Result<Vec<(Semantic, bool)>, ShaderError> {
    let c = Container::parse(dxil)?;
    let Some(part) = c.part(FourCC::ISG1) else { return Ok(Vec::new()) };
    let elements = signature(part.data)?;
    let rows = part.data.get(8..).unwrap_or_default().chunks_exact(32);
    Ok(elements
        .into_iter()
        .zip(rows)
        .filter(|(e, _)| e.kind == 0)
        .map(|(e, row)| ((e.name, e.index), row[25] != 0))
        .collect())
}

/// Whether a translated mesh program's outputs take more than D3D12 allows
/// ([`container::MESH_OUTPUT_LIMIT`]), as the validator measures them.
pub fn mesh_output_over(dxil: &[u8]) -> bool {
    let over = || -> Result<bool, ShaderError> {
        let c = Container::parse(dxil)?;
        let of = |part: FourCC| c.part(part).map_or(Ok(Vec::new()), |p| signature(p.data));
        let psv = c.part(FourCC::PSV0).ok_or(ShaderError::Malformed("no PSV0"))?.data;
        // (behind the size of the runtime info: the mesh stage's part of it, its last two halves
        // the most vertices and primitives)
        let most = crate::dxbc::u32_at(psv, 16)?;
        let bytes = container::mesh_output_bytes(&of(FourCC::OSG1)?, &of(FourCC::PSG1)?, most & 0xffff, most >> 16);
        Ok(bytes > container::MESH_OUTPUT_LIMIT)
    };
    over().unwrap_or(false)
}

/// Whether a translated mesh program and a translated pixel program belong together, element by
/// element ([`container::pair_fits`]): what holds for the two of [`translate_for_inputs`] and
/// [`translate_without_unread`], and not for a short program beside another's.
pub fn pair_fits(mesh: &[u8], pixel: &[u8]) -> Result<(), String> {
    let elements = |dxil: &[u8], part: FourCC| -> Result<Vec<container::SigElement>, ShaderError> {
        Container::parse(dxil)?.part(part).map_or(Ok(Vec::new()), |p| signature(p.data))
    };
    let of = |dxil: &[u8], part: FourCC| elements(dxil, part).map_err(|e| e.to_string());
    container::pair_fits(&of(mesh, FourCC::OSG1)?, &of(mesh, FourCC::PSG1)?, &of(pixel, FourCC::ISG1)?)
}

/// [`translate`] (or, with `quad_masked`, [`translate_quad_masked`]) of a pixel program without
/// the inputs it never reads. The code is the same but for the inputs' numbers: only its
/// signature is shorter, so that the stage before need not write them.
pub fn translate_without_unread(container: &[u8], quad_masked: bool) -> Result<HostShader, ShaderError> {
    with_link(Link::Unread, || if quad_masked { translate_quad_masked(container) } else { translate(container) })
}

/// [`translate`] of a mesh program that writes, beside its system values, only the outputs named
/// in `inputs` (a pixel program's, [`declared_inputs`]). For the programs whose outputs take more
/// than D3D12 allows ([`mesh_output_over`]): what the pixel stage does not ask for reaches nothing.
pub fn translate_for_inputs(container: &[u8], inputs: &[Semantic]) -> Result<HostShader, ShaderError> {
    with_link(Link::For(inputs.to_vec()), || translate(container))
}

/// [`translate`] with every table's constant view read through the lists
/// ([`SLOT_TABLES`]), none through a root SRV of its own: no
/// [`HostShader::direct_constants`]. The interface a replacement written for
/// the translation's (`larp-gpu`'s `shader_replace`) reads its views by.
pub fn translate_with_lists(container: &[u8]) -> Result<HostShader, ShaderError> {
    lower::with_lists(|| translate(container))
}

/// The pixel stage of the quad mask variant of a pipeline that has none (depth or
/// stencil only): it reads the position the first stage writes (`first`, its
/// translation's container, at the same row of its signature), kills the pixels
/// whose bit of the [`USER_QUAD_MASK`] dword is clear and writes no target.
pub fn quad_mask_ps(first: &[u8]) -> Result<HostShader, ShaderError> {
    let c = Container::parse(first)?;
    let outputs = match c.part(FourCC::OSG1) {
        Some(part) => signature(part.data)?,
        None => Vec::new(),
    };
    let mut position = outputs
        .into_iter()
        .find(|e| e.kind == 3)
        .ok_or(ShaderError::Malformed("a first stage that writes no position"))?;
    position.interp = 4;
    position.usage = 0;
    let mut s = shader::Shader::new(true);
    s.inputs = vec![position];
    let b = s.entry;
    let h = s.user_data_handle();
    s.user_data = 1;
    let row = s.m.i32(0);
    let r = s.op(b, "cbufferLoadLegacy.i32", bitcode::Attr::ReadOnly, s.t.cbuf_ret, 59, &[h, row]);
    let mask = s.m.extract(b, r, 0);
    s.kill_by_quad_mask(b, 0, mask);
    s.m.terminate(b, bitcode::Term::Ret);
    Ok(HostShader {
        stage: HwStage::Ps,
        dxil: s.finish(),
        user_data: vec![UserData { index: 0, slot: 0, root: RootType::Other(USER_QUAD_MASK), dword: 0 }],
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        direct_constants: Vec::new(),
        lds_meetings: [0; 2],
        waves: [0; 2],
    })
}

/// The program of `c` that [`translate`] translates: its vertex, pixel, compute or mesh
/// program.
fn translated_program(c: &Container) -> Result<NativeProgram, ShaderError> {
    let mut native = first_program(c)?;
    // (`CS_ShadowTileBalanceRTCost`'s tile loop bounded as the console's array bounds it)
    tile_balance::apply(c.raw, &mut native);
    Ok(native)
}

/// [`translated_program`] as the container has it.
fn first_program(c: &Container) -> Result<NativeProgram, ShaderError> {
    let dxil = c
        .part(FourCC::DXIL)
        .ok_or(ShaderError::Malformed("no DXIL part"))?;
    crate::native_programs(dxil.data)?
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms
            )
        })
        .ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "a container without a vertex, pixel, compute or mesh program",
        })
}

/// Whether [`translate`] of `container` can differ between builds with and without the
/// `diagnostics` feature: in a diagnostics build, for a program with a site with a candidate body
/// in [`sites`]' table, which such a build counts ([`sites::counted`], for no other program).
/// The translation reads the feature nowhere else but in [`loop_limit`], whose value is a setting
/// of its own. The shader cache keys on it.
pub fn differs_by_diagnostics(container: &[u8]) -> bool {
    sites::counted() && Container::parse(container).is_ok_and(|c| sites::has_bodies(by_hash::hash(&c)))
}

// host-scoped {

// The lines between `host-scoped` marks are part of the translator's identity only on a host
// where a host-scoped switch takes programs (`larp-gpu`'s `shader_cache`, which leaves them out
// of the sources it hashes elsewhere): they change no translation on any other host, so its
// kept translations stay valid.

/// What `LARP_NO_LIVE_QUADS` says of the pixel programs whose killed lanes go on with their
/// quad ([`structure::live_quad_sources`]): which of them are translated with those lanes
/// leaving at the kill instead ([`structure::without_live_quads`]).
///
/// On AMD cards under Windows (RX 6800 XT, RX 6950 XT, RX 6600 and RX 9070 XT in upstream's
/// reports) a pixel program in the first form removed the device seconds into the world
/// (0x887A0006, a page fault at an address inside no allocation): its kill reads the live bit
/// of the four lanes of the quad (`isHelperLane`, four `QuadReadLaneAt`), and the lanes of a
/// quad without a live lane leave there (`discard`, `ret`). With every such program in the
/// other form the world ran on. Why the driver faults on it is not known.
///
/// The other form is the one a program falls back to when the first does not translate: a
/// killed lane is no quad partner past the kill, so derivatives at the edge of an alpha-tested
/// surface can differ.
///
/// Ported from larpcity/larp (GPL-3.0-or-later) a27760fe by gamingwithhomie (Dyll-Dot's
/// patch, #353, #430) and 7fa542a2 (Windows only, not Wine).
#[derive(Debug, Clone, PartialEq, Eq)]
enum NoLiveQuads {
    /// Not set, or not readable: every such program on an AMD host under Windows, none on
    /// another (nor under Wine) ([`no_live_quads_host_for`]).
    ByHost,
    /// `0`, `off`, `none`.
    None,
    /// `1`, `on`, `all`.
    All,
    /// A list of program hashes (16 hex digits each, by commas), sorted.
    Named(Vec<u64>),
}

fn parse_no_live_quads(value: Option<&str>) -> NoLiveQuads {
    let v = value.map(str::trim).unwrap_or_default().to_ascii_lowercase();
    match v.as_str() {
        "" => NoLiveQuads::ByHost,
        "0" | "off" | "none" => NoLiveQuads::None,
        "1" | "on" | "all" => NoLiveQuads::All,
        list => {
            let hash = |h: &str| (h.len() == 16).then(|| u64::from_str_radix(h, 16).ok()).flatten();
            let named: Option<Vec<u64>> = list.split(',').map(str::trim).filter(|h| !h.is_empty()).map(hash).collect();
            match named {
                Some(mut named) if !named.is_empty() => {
                    named.sort_unstable();
                    named.dedup();
                    NoLiveQuads::Named(named)
                }
                // One name that is no hash: as not set, so an AMD host keeps its default.
                _ => NoLiveQuads::ByHost,
            }
        }
    }
}

impl NoLiveQuads {
    /// Whether the pixel program `hash` is translated with its killed lanes leaving at the
    /// kill, on a host [`no_live_quads_host_for`] says yes or no for.
    fn takes(&self, host: bool, hash: u64) -> bool {
        match self {
            NoLiveQuads::ByHost => host,
            NoLiveQuads::None => false,
            NoLiveQuads::All => true,
            NoLiveQuads::Named(named) => named.binary_search(&hash).is_ok(),
        }
    }

    /// What the translation cache keys: nothing when no program is taken, so the keys of
    /// the hosts and runs it changes nothing for stay as they were.
    fn key(&self, host: bool) -> Option<String> {
        match self {
            NoLiveQuads::ByHost => host.then(|| "all".to_owned()),
            NoLiveQuads::None => None,
            NoLiveQuads::All => Some("all".to_owned()),
            NoLiveQuads::Named(named) => {
                Some(named.iter().map(|h| format!("{h:016x}")).collect::<Vec<_>>().join(","))
            }
        }
    }
}

fn no_live_quads() -> &'static NoLiveQuads {
    static ASKED: std::sync::OnceLock<NoLiveQuads> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| parse_no_live_quads(std::env::var("LARP_NO_LIVE_QUADS").ok().as_deref()))
}

/// Whether [`NoLiveQuads::ByHost`] takes programs on a host whose adapter's PCI vendor is
/// `vendor`: AMD's (0x1002) under Windows only. The device losses it avoids were AMD's Windows
/// driver's (`amdxc64`); under Wine the programs go to vkd3d-proton and RADV/ACO, which run the
/// first form, and the other form there gave rainbow glass and lamps (upstream 7fa542a2).
pub fn no_live_quads_host_for(vendor: u32, wine: bool) -> bool {
    vendor == 0x1002 && !wine
}

/// Whether this host is one [`NoLiveQuads::ByHost`] takes programs on ([`set_no_live_quads_host`]).
static NO_LIVE_QUADS_HOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tells the translator [`no_live_quads_host_for`] of the host's adapter, before the first
/// translation and before the shader cache's identity is taken.
pub fn set_no_live_quads_host(on: bool) {
    NO_LIVE_QUADS_HOST.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn no_live_quads_host() -> bool {
    NO_LIVE_QUADS_HOST.load(std::sync::atomic::Ordering::Relaxed)
}

/// `LARP_NO_LIVE_QUADS` as it comes out on this host ([`NoLiveQuads`]), for the translation
/// cache's key and the log: `all`, a list of hashes, or nothing where it takes no program.
pub fn no_live_quads_key() -> Option<String> {
    no_live_quads().key(no_live_quads_host())
}

/// [`translate`] with every pixel program's killed lanes leaving at the kill, whatever
/// `LARP_NO_LIVE_QUADS` says: the form [`NoLiveQuads`] picks, for tools and tests.
pub fn translate_leaving_at_kills(container: &[u8]) -> Result<HostShader, ShaderError> {
    let c = Container::parse(container)?;
    let native = translated_program(&c)?;
    let p = crate::spill::build(&native)?;
    FELL_BACK.with(|f| f.set(None));
    structure::without_live_quads(|| translate_structured(&c, &native, &p))
}

// The AMD switches: forms for AMD's Windows shader compiler (`amdxc64`), each exact on every
// host, on by default where the host is AMD's under Windows ([`amd_windows`]) and off elsewhere.
// `1` (`on`, `true`, `yes`) turns one on for any host, `0` (`off`, `false`, `no`) off. Where one
// is on it is part of the translation's identity ([`amd_switches_key`]); where none is, a
// translation is the one made without them (NVIDIA hosts keep their kept translations).
// Ported from RicerBoy/DropItLikeItsHot (dilih-stable, GPL-3.0-or-later), `emit/mod.rs`
// `amd_switch`, `amd_default`; each switch names its own origin.

/// Whether the host is AMD's under Windows: what [`NoLiveQuads::ByHost`] takes programs on
/// ([`no_live_quads_host_for`], told by [`set_no_live_quads_host`]).
fn amd_windows() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_AMD_WINDOWS.get() {
        return on;
    }
    no_live_quads_host()
}

#[cfg(test)]
thread_local! {
    /// [`amd_windows`] as a test on this thread asks it to be ([`with_amd_windows`]).
    static TEST_AMD_WINDOWS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with [`amd_windows`] `on` on this thread (and no switch asked of the
/// environment that a test sets).
#[cfg(test)]
pub(crate) fn with_amd_windows<R>(on: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_AMD_WINDOWS.set(self.0);
        }
    }
    let _restore = Restore(TEST_AMD_WINDOWS.replace(Some(on)));
    f()
}

/// What `value` of an AMD switch asks: on, off, or nothing (unset or another word).
fn asked_amd_switch(value: Option<&str>) -> Option<bool> {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => Some(true),
        Some("0" | "off" | "false" | "no") => Some(false),
        _ => None,
    }
}

/// An AMD switch: what is asked, else on where the host is AMD's under Windows.
fn amd_default(asked: Option<bool>, amd_windows: bool) -> bool {
    asked.unwrap_or(amd_windows)
}

/// The AMD switch `name`, `asked` keeping what the environment says of it.
fn amd_switch(asked: &std::sync::OnceLock<Option<bool>>, name: &str) -> bool {
    let asked = *asked.get_or_init(|| asked_amd_switch(std::env::var(name).ok().as_deref()));
    #[cfg(test)]
    if TEST_AMD_WINDOWS.get().is_some() {
        return amd_windows();
    }
    amd_default(asked, amd_windows())
}

/// `LARP_HEAP_FIRST_LANE`: in a pixel program, a descriptor heap index that is neither a
/// constant nor `NonUniformResourceIndex` is taken from the first lane (`waveReadLaneFirst`)
/// before the heap clamp ([`shader::Shader::heap_handle`]). A table's descriptor is read with
/// `rawBufferLoad`, so its index is a per-lane register even where the console held it in a
/// scalar one; AMD's Windows compiler (RDNA 2/3/4) could turn such an index, given to
/// `createHandleFromHeap` as uniform in a pixel program with live-quad or divergent control
/// flow, into a view-heap address out of bounds and remove the device (0x887A0006; an RX 9070
/// XT about five minutes into the world, DropItLikeItsHot #345; larpcity/larp #151, #636).
/// The index is the same in every lane that runs (the console's descriptor is scalar), so only
/// the register changes. Other stages keep their per-lane indices, and so do programs in lane
/// pairs. Ported from larpcity/larp e63f5f13 (weidana678 / dana, after iceboerg00/larp-amd
/// 5d7f95f), as simo292a ported it to DropItLikeItsHot (#345, release fc49d61).
pub fn heap_first_lane() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_HEAP_FIRST_LANE")
}

/// `LARP_I64_COMPARE_DWORDS`: `v_cmp_*_u64` / `_i64` compared dword by dword (the high dwords
/// decide, signed for i64; equal ones leave it to the low dwords, unsigned), not as one 64-bit
/// compare, which AMD's D3D12 compiler orders as if the dwords were swapped when the operands
/// share a dword (an RX 9070, a gfx1036 iGPU and an R9700; WARP and NVIDIA are right). Ported
/// from tomasoft/larp 1c7f13e89 (Tom Stefanou, after Victory-Nvidia-optimized), as
/// DropItLikeItsHot carries it.
pub fn i64_compare_dwords() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_I64_COMPARE_DWORDS")
}

/// `LARP_MAD64_CARRY_DWORDS`: the carry out of `v_mad_u64_u32` (`r < c` unsigned, `r` the low
/// 64 bits of `a * b + c`) compared dword by dword, high first. As one 64-bit compare AMD's
/// D3D12 compiler answered wrong where the addend shares a register with the second factor
/// (124 of 324 cases on an RX 7900 XT; WARP is right either way). Ported from
/// DropItLikeItsHot 79c0c93f9 (`DILIH_MAD64_CARRY_DWORDS`).
pub fn mad64_carry_dwords() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_MAD64_CARRY_DWORDS")
}

/// `LARP_BVH_FENCES`: in the console's ray-tracing structure builder (the compute programs
/// that read a spilled user-data table, `crate::spill::is_spilled`), a device memory fence
/// before each buffer or global atomic, so the node writes before it are seen by other groups
/// first. Ported from homie's amd-test 63a8adf4b (gamingwithhomie), after Belobug's AMD fork
/// 72e748ea and Darner's `builder_fences`, as DropItLikeItsHot carries it.
pub fn bvh_fences() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_BVH_FENCES")
}

/// `LARP_AMD_WAVE_RETRY`: on a host whose widest waves are 64 lanes (AMD RDNA), a console
/// wave64 compute program refused where not every lane runs (a 16-bit wave sum under a per-lane
/// branch, a lane mask holding lanes elsewhere read as data) is tried again without its
/// early-outs, then without its skips ([`wave64_every_lane_forms`]); a program that still does
/// not translate for 64 lanes is translated with the forms for 32-lane waves, the ones run on
/// NVIDIA ([`wave32_retry`]), and declares its wave size where its code needs one. Every
/// program that translated before stays as it was; without this such programs were dropped on
/// AMD (CS b22a16a178976e1b and a26a38d61f256901, and the programs of replacements
/// 6871d6e4b3ac9a10 and 926c46bab3b86bd6, in our RX 9070 XT player's log). Ported from
/// DropItLikeItsHot 14adc5e (larp-amd-fix, from iceboerg00/larp-amd 750aabb).
pub fn amd_wave_retry() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_AMD_WAVE_RETRY")
}

thread_local! {
    /// [`translate`] runs inside [`wave32_retry`] on this thread.
    static RETRYING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`translate`] of `container` as [`amd_wave_retry`] does it, on a host it takes: the
/// translation for the host's waves, else (refused, on a host of 64-lane waves) the one with
/// the 32-lane forms if that translates; `None` where the switch is off or the host's waves
/// are 32 lanes (or this is the retry's own translation).
fn wave32_retry(container: &[u8]) -> Option<Result<HostShader, ShaderError>> {
    if RETRYING.get() || !amd_wave_retry() || !lower::host_runs_wave64() || host_uses_wave32() {
        return None;
    }
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            RETRYING.set(self.0);
        }
    }
    let _restore = Restore(RETRYING.replace(true));
    let first = translate(container);
    if matches!(first, Err(ShaderError::Unsupported { .. }))
        && let Ok(shader) = lower::with_forced_wave32(|| translate(container))
    {
        return Some(Ok(shader));
    }
    Some(first)
}

/// [`emit_forms`]' retry of [`amd_wave_retry`] for a console wave64 compute program on a host
/// that runs the console's waves (64 lanes) refused where not every lane runs (`original`):
/// once more without its early-outs, then without its skips, as the 32-lane forms do. Both
/// forms are the program as it is (EXEC still masks every vector instruction and effect, and a
/// wave with no lane left walks the region inert), so the cross-lane code then sits where
/// every lane runs. `None` for every other program (its translation stays as it was) and
/// where no form translates.
fn wave64_every_lane_forms(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    original: &Result<(HostShader, Option<u32>), ShaderError>,
) -> Option<Result<HostShader, ShaderError>> {
    if !amd_wave_retry()
        || host_uses_wave32()
        || native.stage != HwStage::Cs
        || !native.wave64
        || !matches!(original, Err(ShaderError::Unsupported { what, .. }) if lower::needs_every_lane(what))
    {
        return None;
    }
    for form in [ir::without_early_outs(p), ir::without_skips(p, false), ir::without_skips(p, true)] {
        let Some(p) = form else { continue };
        let Ok(st) = structure::structure(&p) else { continue };
        let Ok(io) = io::raise(&p, native) else { continue };
        let Ok(res) = resource::track(&p, &native.layout, native.stage, Some(&st)) else { continue };
        if let Ok((shader, _)) = emit_program(c, native, &p, &st, &io, &res) {
            return Some(Ok(shader));
        }
    }
    None
}

/// `LARP_AMD_HELD_PASSES`: the programs AMD's shader compiler faulted on while making their
/// pipelines (`amdxc64.dll+0x861b9f`, a read at 0x8; RX 9070 XT, driver 32.0.32029.2010) are
/// held to the clean-up passes of [`AMD_HELD_PASSES`]: without the merges (4, 16, 64, and the
/// passes after them) that can make one view-heap index of a buffer's size query and its
/// loads (LarpCity #1723). Exact either way (every pass is). Ported from DropItLikeItsHot's
/// `by_hash/opt_passes.rs` entry for c1eee35dbc50a9ef (`LARP_SHADER_OPT=43` for that one
/// program), here on AMD only.
pub fn amd_held_passes_on() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_AMD_HELD_PASSES")
}

/// The programs [`amd_held_passes_on`] holds, by hash, with the passes they keep: dead code,
/// constants, branch facts and the first-lane read of two host waves (1 + 2 + 8 + 32), and
/// [`OPT_F16_OPS`] as the host has it. CS_UpdateSkinnedAttachMeshTreeParticles.
const AMD_HELD_PASSES: [(u64, u32); 1] = [(0xc1ee_e35d_bc50_a9ef, 43 | OPT_F16_OPS)];

/// `passes` for the program `hash` ([`amd_held_passes_on`]).
fn amd_held_passes(hash: u64, passes: u32) -> u32 {
    if hash == 0 || !amd_held_passes_on() {
        return passes;
    }
    AMD_HELD_PASSES.iter().find(|e| e.0 == hash).map_or(passes, |e| passes & e.1)
}

/// `LARP_AMD_REPLACE_WAVE32`: the compute replacements that declare no wave size of their own
/// are taken in their form pinned to waves of 32 lanes (`[WaveSize(32)]`, the build's `wave32/`
/// folder): they were made and tested in NVIDIA's 32-lane waves, and an AMD card may run them
/// in waves of 64. Ported from DropItLikeItsHot f6d3562 (c0ldpiston, `pin_wave32`), for the
/// `WaveSize(32)` edits of iceboerg00/larp-amd 750aabb.
pub fn amd_replace_wave32() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    amd_switch(&ASKED, "LARP_AMD_REPLACE_WAVE32")
}

/// The AMD switches by name, each with whether it is on on this host.
fn amd_switches() -> [(&'static str, bool); 7] {
    [
        ("LARP_HEAP_FIRST_LANE", heap_first_lane()),
        ("LARP_I64_COMPARE_DWORDS", i64_compare_dwords()),
        ("LARP_MAD64_CARRY_DWORDS", mad64_carry_dwords()),
        ("LARP_BVH_FENCES", bvh_fences()),
        ("LARP_AMD_WAVE_RETRY", amd_wave_retry()),
        ("LARP_AMD_HELD_PASSES", amd_held_passes_on()),
        ("LARP_AMD_REPLACE_WAVE32", amd_replace_wave32()),
    ]
}

/// The AMD switches on on this host (an AMD card's defaults included), for the translation
/// cache's key and the log: their names by commas, or nothing where none is on, so the keys of
/// the hosts they change nothing for stay as they were.
pub fn amd_switches_key() -> Option<String> {
    let on: Vec<&str> = amd_switches().into_iter().filter(|s| s.1).map(|s| s.0).collect();
    (!on.is_empty()).then(|| on.join(","))
}

// host-scoped }
/// [`translate`] of the program built. A pixel program whose killed lanes go on with their
/// quad ([`structure::live_quad_sources`]) and does not translate so is translated with them
/// leaving at the kill ([`structure::without_live_quads`]), as before they went on.
fn translate_built(c: &Container, native: &NativeProgram, p: &ir::Program) -> Result<HostShader, ShaderError> {
    FELL_BACK.with(|f| f.set(None));
    if native.stage != HwStage::Ps {
        // Whole-quad mode is a pixel program's: no other stage has a kill that goes on.
        return structure::without_live_quads(|| translate_structured(c, native, p));
    }
    // host-scoped {
    // One `LARP_NO_LIVE_QUADS` takes ([`NoLiveQuads`]) leaves at the kill without the first
    // form being tried.
    if no_live_quads().takes(no_live_quads_host(), by_hash::hash(c)) && !structure::live_quad_sources(p).is_empty() {
        return structure::without_live_quads(|| translate_structured(c, native, p));
    }
    // host-scoped }
    match translate_structured(c, native, p) {
        Err(e) if !structure::live_quad_sources(p).is_empty() => {
            FELL_BACK.with(|f| f.set(Some(e)));
            structure::without_live_quads(|| translate_structured(c, native, p))
        }
        r => r,
    }
}

thread_local! {
    /// Why the last [`translate_built`] on this thread left its killed lanes leaving at the
    /// kill, if it did ([`live_quads_fell_back`]).
    static FELL_BACK: std::cell::Cell<Option<ShaderError>> = const { std::cell::Cell::new(None) };
}

/// Whether the last translation on this thread fell back to killed lanes leaving at the kill,
/// with the error of the attempt that had them go on; taken once.
pub fn live_quads_fell_back() -> Option<ShaderError> {
    FELL_BACK.take()
}

/// The kills of the last emission on this thread ([`emit`]) whose branch a lane takes by its
/// quad ([`structure::live_quad_sources`]): those where a quad with no live lane leaves, and
/// those where every lane goes on (the kill sits where a quad's lanes may be apart).
pub fn live_quads_lowered() -> [u32; 2] {
    lower::take_live_quads()
}

/// The kills of `container`'s pixel program whose killed lanes go on with their quad
/// ([`structure::live_quad_sources`]): mask operations whose result an `s_wqm` reads and whose
/// SCC a branch reads. Zero for any other program, and for one that does not build.
pub fn live_quad_kills(container: &[u8]) -> usize {
    let Ok(c) = Container::parse(container) else { return 0 };
    let Ok(native) = translated_program(&c) else { return 0 };
    if native.stage != HwStage::Ps {
        return 0;
    }
    let Ok(p) = crate::spill::build(&native) else { return 0 };
    let sources = structure::live_quad_sources(&p);
    let read: std::collections::HashSet<_> = p
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter(|i| i.name().starts_with("s_cbranch_scc"))
        .filter_map(|i| i.read(ir::Reg::Scc))
        .collect();
    p.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter(|i| i.write(ir::Reg::Scc).is_some_and(|s| read.contains(&s)))
        .filter(|i| i.writes.iter().any(|&(r, v)| matches!(r, ir::Reg::S(_)) && sources.contains(&v)))
        .count()
}

/// The instructions of `container`'s program that read other lanes as the console's lanes:
/// [pixel reads within a quad, compute samples with implicit derivatives, `ds_bpermute_b32` in a
/// compute wave of 64] ([`lower::lane_reads`]). Zeros for a program that does not build.
pub fn lane_reads(container: &[u8]) -> [usize; 3] {
    let Ok(c) = Container::parse(container) else { return [0; 3] };
    let Ok(native) = translated_program(&c) else { return [0; 3] };
    let Ok(p) = crate::spill::build(&native) else { return [0; 3] };
    lower::lane_reads(&p, native.stage, native.wave64)
}

/// A place of a program where a lane the console reads, or a sample's derivatives take, may not be as it
/// is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LanesLeft {
    /// Byte offset in the console's code: of the branch that keeps a quad's lanes apart, or of the
    /// read.
    pub offset: usize,
    pub what: &'static str,
}

thread_local! {
    /// [`lanes_left`].
    static LANES_LEFT: std::cell::RefCell<Vec<LanesLeft>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The reads among them, of the lowering under way: a program is lowered in several tries, and
    /// what an earlier one left the last may not ([`forget_reads_left`]).
    static READS_LEFT: std::cell::RefCell<Vec<LanesLeft>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What the last translation on this thread could not make as the console has it, of the lanes that
/// other lanes read: the branches of a pixel program around a sample with implicit derivatives or a
/// read within the quad that no quad could take together, each with the reason, and the reads
/// of another lane in a compute program that stay as the host gives them. By offset; taken once.
///
/// From 6f31b20a4 (quad-fallback-1225), which named the samples.
pub fn lanes_left() -> Vec<LanesLeft> {
    let mut left = LANES_LEFT.take();
    left.append(&mut READS_LEFT.take());
    left.sort_unstable();
    left
}

/// Begins a lowering: no read left yet.
fn forget_reads_left() {
    drop(READS_LEFT.take());
}

/// Adds a read to [`lanes_left`].
fn note_read_left(offset: usize, what: &'static str) {
    READS_LEFT.with_borrow_mut(|left| left.push(LanesLeft { offset, what }));
}

/// Adds a branch to [`lanes_left`] (once: a program is made in several forms).
fn note_left(offset: usize, what: &'static str) {
    LANES_LEFT.with_borrow_mut(|left| {
        if !left.iter().any(|l| l.offset == offset) {
            left.push(LanesLeft { offset, what });
        }
    });
}

/// [`translate_built`] of one structurisation.
fn translate_structured(c: &Container, native: &NativeProgram, p: &ir::Program) -> Result<HostShader, ShaderError> {
    drop(lanes_left());
    // Structurisation first: tracing per-lane descriptors needs it (its
    // failure is reported after the earlier stages').
    let st = structure::structure(p);
    let res = resource::track(p, &native.layout, native.stage, st.as_ref().ok())?;
    let io = io::raise(p, native)?;
    let st = st?;
    // A pixel program whose samples with implicit derivatives, or reads within a quad, sit behind
    // per-lane branches: those branches taken by each quad together, as whole-quad mode brings
    // the quad to the console's sampler. (The resources stay tracked on the per-lane form, as
    // [`widen`]'s can be: the code is the same, and a lane outside EXEC in such a branch is
    // masked off there.) A branch no quad can take stays per-lane. Ported from Fidelity
    // 4495467 by 808squigg, GPL-3.0-or-later.
    if native.stage == HwStage::Ps
        && quad_branches_on()
        && let Some(shader) = emit_by_quad(p, &st, &|st| emit(c, native, p, st, &io, &res))
    {
        return Ok(shader);
    }
    emit(c, native, p, &st, &io, &res)
}

/// The pixel program `p` (per-lane: `st`), as `emit` makes it, with the branches around its samples and
/// its reads within the quad taken by each quad together: all of them, or those that can be. None
/// when there is none, or none can.
///
/// All at once first, which nearly every program takes. If that form cannot be made, the samples'
/// branches alone, as before the reads came: no program loses what it had. Then branch by
/// branch, the outer ones first (an inner one's quads are only whole where the outer one's are);
/// one that cannot be taken stays per-lane, alone, and is named ([`lanes_left`]).
fn emit_by_quad<S>(
    p: &ir::Program,
    st: &structure::Structured,
    emit: &dyn Fn(&structure::Structured) -> Result<S, ShaderError>,
) -> Option<S> {
    /// The most branches tried one by one: each try translates the program.
    const TRIES: usize = 64;
    let attempt = |st: &structure::Structured| {
        lower::take_quad_wide();
        let made = emit(st);
        let taken = lower::take_quad_wide();
        made.map(|shader| (shader, taken))
    };
    let whole = quads_by(p, st, true);
    if matches!(whole, Ok(None)) {
        note_apart(p, st);
        return None;
    }
    let mut best: Option<((S, u32), structure::Structured)> = None;
    let mut wide = std::collections::HashSet::new();
    if let Ok(Some((_, together))) = whole
        && let Ok(shader) = attempt(&together)
    {
        best = Some((shader, together));
    } else {
        if let Ok(Some((samples, together))) = quads_by(p, st, false)
            && let Ok(shader) = attempt(&together)
        {
            (wide, best) = (samples, Some((shader, together)));
        }
        let mut refused = std::collections::HashSet::new();
        for tried in 0.. {
            let at = best.as_ref().map_or(st, |(_, at)| at);
            let next = lower::branches_apart_quads(p, at, true)
                .and_then(|all| all.into_iter().filter(|b| !wide.contains(b) && !refused.contains(b)).min());
            let Some(next) = next else { break };
            let offset = p.blocks[next].insts.last().map_or(p.blocks[next].offset, |i| i.machine.offset);
            if tried == TRIES {
                note_left(offset, "a quad kept together at more branches than are tried one by one");
                break;
            }
            let mut more = wide.clone();
            more.insert(next);
            match structure::structure_wide(p, &more).and_then(|at| Ok((attempt(&at)?, at))) {
                Ok(made) => (wide, best) = (more, Some(made)),
                Err(e) => {
                    refused.insert(next);
                    note_left(
                        offset,
                        match e {
                            ShaderError::Unsupported { what, .. } => what,
                            ShaderError::Isa { reason, .. } | ShaderError::Malformed(reason) => reason,
                            ShaderError::NotDxbc => "not a DXBC container",
                        },
                    );
                }
            }
        }
    }
    note_apart(p, best.as_ref().map_or(st, |(_, at)| at));
    let ((shader, taken), _) = best?;
    QUADS_TOGETHER.with(|n| n.set(n.get() + taken));
    Some(shader)
}

/// Names the branches that keep a quad's lanes apart in `st` and that no quad can take.
fn note_apart(p: &ir::Program, st: &structure::Structured) {
    if lower::branches_apart_quads(p, st, true).is_none() {
        note_left(0, "a program with an indirect exit, whose branches are not followed for its quads");
    }
    for offset in lower::quads_apart_for_good(p, st) {
        note_left(offset, "a quad kept together at a branch on no lane mask of the wave");
    }
}

/// `LARP_QUAD_BRANCHES=off`: a pixel program's branches around its samples with implicit
/// derivatives stay per-lane ([`emit_by_quad`] not asked), as before.
fn quad_branches_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !std::env::var("LARP_QUAD_BRANCHES").is_ok_and(|v| {
            let v = v.trim();
            v == "0" || v.eq_ignore_ascii_case("off")
        })
    })
}

thread_local! {
    /// [`quad_branches_taken`].
    static QUADS_TOGETHER: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The branches the translations on this thread since the last call had each quad take
/// together ([`emit_by_quad`]); taken once.
pub fn quad_branches_taken() -> u32 {
    QUADS_TOGETHER.take()
}

/// The structure of the pixel program `p` (per-lane: `st`) with its per-lane branches around
/// samples with implicit derivatives taken by each quad together ([`lower::branches_apart_quads`],
/// [`structure::structure_wide`]), widened round by round as the outer ones bring the inner
/// ones together. None when there is no such branch, or it cannot be made.
#[cfg(test)]
fn quads_together(p: &ir::Program, st: &structure::Structured) -> Option<structure::Structured> {
    quads_by(p, st, true).ok().flatten().map(|(_, together)| together)
}

/// The branches so taken, and that structure. With `reads` those around the reads within the quad
/// too. None when there is no such branch.
fn quads_by(
    p: &ir::Program,
    st: &structure::Structured,
    reads: bool,
) -> Result<Option<(std::collections::HashSet<usize>, structure::Structured)>, ShaderError> {
    let mut wide = std::collections::HashSet::new();
    let mut made: Option<structure::Structured> = None;
    for _ in 0..32 {
        let at = made.as_ref().unwrap_or(st);
        let Some(more) = lower::branches_apart_quads(p, at, reads) else {
            let what = "a quad kept together past an indirect exit";
            return Err(ShaderError::Unsupported { offset: 0, what });
        };
        let more: Vec<usize> = more.into_iter().filter(|b| !wide.contains(b)).collect();
        if more.is_empty() {
            break;
        }
        wide.extend(more);
        made = Some(structure::structure_wide(p, &wide)?);
    }
    Ok(made.map(|made| (wide, made)))
}

/// Emits a program whose earlier stages already ran.
pub fn emit(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    let _zone = larp_tracy::zone!("shader: emit");
    let with_marks = |marks: bool| {
        ir::with_gone(marks, || {
            match emit_forms(c, native, p, st, io, res) {
                // A descriptor only measured: once more with eight-dword loads taken for 2D
                // images ([`lower::with_measured_descriptors`]).
                Err(ShaderError::Unsupported { what, .. }) if what == lower::ONLY_DATA => {
                    lower::with_measured_descriptors(|| emit_forms(c, native, p, st, io, res))
                }
                r => r,
            }
        })
    };
    let listed = by_hash::stripped_gone(c);
    // The marks as a rule (`LARP_WAVE_EXACT`, [`WAVE_EXACT_GONE`]): for a console wave cut
    // in two, whatever its hash. A program the marks leave without a form for 32 lanes
    // (fewer branches can be left out with them, `ir::strip`; five of the corpus) is
    // translated as before, without them: the host refuses a program left at 64 lanes, and
    // a half that walks what the console skips is better than a pass that never runs.
    let split = native.stage == HwStage::Cs && native.wave64 && host_uses_wave32();
    if !listed && split && wave_exact() & WAVE_EXACT_GONE != 0 {
        let marked = with_marks(true);
        if matches!(&marked, Ok(shader) if census::Report::unpack(shader.waves).form != census::Form::None) {
            return marked;
        }
    }
    with_marks(listed)
}

/// [`emit`]: the forms tried.
fn emit_forms(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    // (what an earlier program's lowering on this thread left behind)
    lower::take_needs();
    lower::take_live_quads();
    lower::take_loop_barriers();
    // the rules of this one program, for every form of it tried below
    let _rules = by_hash::enter(by_hash::rules(c));
    let _hash = by_hash::enter_hash(by_hash::hash(c));
    // and its lowering details by its own hash ([`by_hash::Lowering`])
    let _lowering = by_hash::enter_lowering(by_hash::lowering(c));
    let mark = LOOP_BARRIER_FORMS.with_borrow(Vec::len);
    let hash = by_hash::hash(c);
    let chosen = forms(c, native, p, st, io, res);
    // A group of one console wave runs as the console runs it, with two console lanes to a host
    // thread ([`lane_pairs`]), when the form chosen kept group barriers in a loop each lane
    // leaves on its own ([`LOOP_BARRIER_FORMS`]). The group is then one host wave, and no
    // barrier waits for another wave; on a host of 32-lane waves, a program whose lane pairs
    // are refused is refused ([`paired_or_refused`]). A form that was tried and dropped does
    // not count.
    // CS_Tiling_Generate_Opaque (2cc4c197ee29e291) has such a form, and the form it keeps has
    // no such loop.
    let kept = matches!(&chosen, Ok(shader)
        if LOOP_BARRIER_FORMS.with_borrow(|forms| forms[mark..].contains(&shader.dxil)));
    let paired = (kept && one_console_wave(native))
        .then(|| census::attempt(census::Form::LanePairs, false, || lane_pairs(c, native, p)));
    LOOP_BARRIER_FORMS.with_borrow_mut(|forms| forms.truncate(mark));
    paired_or_refused(chosen, paired, hash, lower::host_max_wave_is_32())
}

/// What [`emit_forms`] returns for the form it chose (`chosen`), given `paired`: the program as lane
/// pairs ([`lane_pairs`]), tried only when the chosen form runs a group of one console wave as
/// two host waves of 32 lanes with group barriers in a loop each lane leaves on its own. Without
/// it, the chosen form. With it, the paired form, or, where the pairing is refused, an
/// [`ShaderError::Unsupported`] naming the program (`hash`, [`by_hash::hash`]) and both
/// causes: the chosen form's two host waves pass those barriers a different number of times,
/// and can wait for each other for good. A paired form that asks for 64-lane waves counts as a
/// refusal: it is no single 32-lane host wave. Where the host itself runs waves of 32
/// (`host_wave32`, [`lower::host_max_wave_is_32`]) that is the whole rule. On a host of 64-lane
/// waves, which retries a program that fails at 64 lanes with the forms for 32, a pairing that
/// succeeds still gives the paired form, and a refusal falls back to the chosen form rather
/// than failing the retry.
fn paired_or_refused(
    chosen: Result<HostShader, ShaderError>,
    paired: Option<Result<(HostShader, Option<u32>), ShaderError>>,
    hash: u64,
    host_wave32: bool,
) -> Result<HostShader, ShaderError> {
    // emit_hashed retries ONLY_DATA with measured descriptors. Preserve the lane-pair
    // refusal and its original offset instead of wrapping it in the generic barrier refusal.
    let data_refusal = paired.as_ref().and_then(lane_pair_data_refusal);
    let why = match paired {
        None => return chosen,
        Some(Ok((shader, wave))) if wave != Some(64) => return Ok(shader),
        // A 64-lane host falls back to the original 32-lane form when pairing is refused.
        Some(_) if !host_wave32 => return chosen,
        Some(Ok(_)) => "the paired form asks for 64-lane waves".to_owned(),
        Some(Err(ShaderError::Unsupported { what, .. })) => what.to_owned(),
        Some(Err(e)) => e.to_string(),
    };
    settled(
        Err(ShaderError::Unsupported {
            offset: 0,
            what: kept_text(format!(
                "program {hash:016x}: a group barrier in a loop each lane leaves on its own, in a group of one \
                 console wave run as two 32-lane host waves; lane pairs refused: {why}"
            )),
        }),
        data_refusal,
    )
}

/// `text` as the `&'static str` a [`ShaderError`] holds: each distinct text is allocated once
/// and kept for the life of the process (one per program [`paired_or_refused`] refuses).
fn kept_text(text: String) -> &'static str {
    static KEPT: std::sync::Mutex<std::collections::BTreeSet<&'static str>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut kept = KEPT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&known) = kept.get(text.as_str()) {
        return known;
    }
    let new: &'static str = Box::leak(text.into_boxed_str());
    kept.insert(new);
    new
}

/// [`wave_exact`]: no approximate form before the exact ones (lane pairs, wide branches).
pub(super) const WAVE_EXACT_FORMS: u32 = 1;
/// [`wave_exact`]: every program's stripped forms keep their marks (`by_hash::STRIPPED_GONE`
/// as a rule).
pub(super) const WAVE_EXACT_GONE: u32 = 2;
/// [`wave_exact`]: every program's LDS reads of lanes outside EXEC stay in the group's memory
/// (`by_hash::IDLE_LDS_READS` as a rule).
pub(super) const WAVE_EXACT_IDLE: u32 = 4;
/// [`wave_exact`]: a first-lane read of a value not shown alike, where not every lane runs,
/// is the whole wave's in every program (`by_hash::WAVE_FIRSTS` as a rule).
pub(super) const WAVE_EXACT_FIRSTS: u32 = 8;
/// What `LARP_WAVE_EXACT` is when it is not set: the two rules that add no group barrier.
/// The marks as a rule ([`WAVE_EXACT_GONE`]) change no result (the census' "idle" programs:
/// a half with no lane left walks what the console skips, its stores masked) and add group
/// barriers where a skipped region holds a meeting: 6,340 to 8,491 over the corpus, 143 to
/// 310 in 888af37a584acf98, which runs every frame. Off until that is timed in the game.
pub(super) const WAVE_EXACT_DEFAULT: u32 = WAVE_EXACT_FORMS | WAVE_EXACT_IDLE;

#[cfg(test)]
thread_local! {
    /// [`wave_exact`] for this thread's tests.
    pub(super) static TEST_WAVE_EXACT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// `LARP_WAVE_EXACT`: the rules that keep a console wave of 64 lanes, run as two host waves of
/// 32, the console's wave, as a sum of [`WAVE_EXACT_FORMS`] (1), [`WAVE_EXACT_GONE`] (2),
/// [`WAVE_EXACT_IDLE`] (4) and [`WAVE_EXACT_FIRSTS`] (8). Not set: [`WAVE_EXACT_DEFAULT`].
/// `0`: none, the forms and the lists by hash as they were.
pub(super) fn wave_exact() -> u32 {
    #[cfg(test)]
    if let Some(bits) = TEST_WAVE_EXACT.get() {
        return bits;
    }
    static BITS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BITS.get_or_init(|| wave_exact_from(std::env::var("LARP_WAVE_EXACT").ok().as_deref()))
}

/// [`wave_exact`] of the variable's text: a number; anything else is the default.
fn wave_exact_from(text: Option<&str>) -> u32 {
    text.and_then(|t| t.trim().parse().ok()).unwrap_or(WAVE_EXACT_DEFAULT)
}

/// Whether `native` is a compute program whose thread group is one console wave of 64 lanes:
/// what [`emit_forms`] may take as lane pairs once it has lowered the program. Its translation
/// then depends on `bitcode/pairs.rs` too, which [`by_hash::rules_for`] keys for such a program
/// with a loop.
pub(super) fn one_console_wave(native: &NativeProgram) -> bool {
    native.wave64
        && matches!(native.io,
            crate::native::StageIo::Cs(cs) if cs.threads.iter().product::<u32>() == 64)
}

thread_local! {
    /// The DXIL of each form that [`emit_program`] lowered on this thread with group barriers
    /// kept in a loop each lane leaves on its own ([`lower::take_loop_barriers`]). [`emit_forms`]
    /// looks for the form it chose here.
    static LOOP_BARRIER_FORMS: std::cell::RefCell<Vec<Vec<u8>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// [`emit_forms`] under the program's rules: each form in its turn.
fn forms(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    // A program named in [`by_hash`]: each host wave as a wave of its own, where its wave-wide
    // values are the allocation idiom's ([`lower::wave_local`]), before the form that has the
    // two host waves exchange them.
    if by_hash::rule(c) == Some(by_hash::Rule::LocalWaves)
        && native.stage == HwStage::Cs
        && native.wave64
        && host_uses_wave32()
        && lower::wave_local(p, st).is_ok()
    {
        let local = census::attempt(census::Form::LocalRule, false, || {
            lower::with_local_waves(|| emit_program(c, native, p, st, io, res))
        });
        if matches!(&local, Ok((_, wave)) if *wave != Some(64)) {
            return local.map(|(shader, _)| shader);
        }
    }
    let original = census::attempt(census::Form::Whole, false, || emit_program(c, native, p, st, io, res));
    // host-scoped {
    // (`LARP_AMD_WAVE_RETRY`: refused on a 64-lane host where not every lane runs)
    if let Some(again) =
        census::attempt(census::Form::EveryLane, true, || wave64_every_lane_forms(c, native, p, &original))
    {
        return again;
    }
    // host-scoped }
    // A console wave64 compute program on a host of 32-lane waves that
    // still needs 64 lanes, or whose cross-lane code sits where not every
    // lane runs: once more with its early-outs left out
    // ([`ir::without_early_outs`]), which is what usually keeps the whole
    // body from being a block every lane runs.
    let stuck = match &original {
        Ok((_, wave)) => *wave == Some(64),
        Err(ShaderError::Unsupported { what, .. }) => lower::needs_every_lane(what),
        Err(_) => false,
    };
    // (a mask with lanes elsewhere is only helped by the exact forms: not by each half-wave
    // on its own)
    let exact_only = matches!(&original, Err(ShaderError::Unsupported { what, .. }) if *what == lower::MASK_ELSEWHERE);
    // A lane-pair refusal that names a descriptor only measured (`lower::ONLY_DATA`): [`emit_hashed`]
    // retries on that refusal alone, so it must reach the program's final result rather than be
    // dropped here when the paired form does not take the program at 32 lanes.
    let mut paired_err: Option<(usize, &'static str)> = None;
    if stuck && native.stage == HwStage::Cs && native.wave64 && host_uses_wave32() {
        let done = |r: &Result<(HostShader, Option<u32>), ShaderError>| matches!(r, Ok((_, wave)) if *wave != Some(64));
        // A program named in [`by_hash`]: as the console runs it, two console lanes to a
        // host thread ([`lane_pairs`]).
        if by_hash::rule(c) == Some(by_hash::Rule::LanePairs) {
            let paired = census::attempt(census::Form::LanePairs, false, || lane_pairs(c, native, p));
            if done(&paired) {
                return paired.map(|(shader, _)| shader);
            }
            paired_err = lane_pair_data_refusal(&paired);
        }
        // Each host wave as a wave of its own (`lower::with_local_waves`),
        // for programs still stopped where not every lane runs. Where the
        // wave operations are the allocation idiom ([`lower::wave_local`])
        // that is exact. Other programs are taken the same way last of all,
        // each half-wave giving its own results (approximate: a tile-wide
        // result becomes two half-tile ones).
        let idiom = |p: &ir::Program, st: &structure::Structured| match lower::wave_local(p, st) {
            Ok(()) => true,
            Err(_) => false,
        };
        // The program in two other forms: without its early-outs, and
        // without any branch that only skips code no lane is left for.
        let form = |p: Option<ir::Program>| {
            p.and_then(|p| {
                let st = structure::structure(&p).ok()?;
                let io = io::raise(&p, native).ok()?;
                let res = resource::track(&p, &native.layout, native.stage, Some(&st)).ok()?;
                Some((p, st, io, res))
            })
        };
        // A program named in [`by_hash`]: as the console runs it. No skip is left out (a
        // lane the console keeps out of a region stays out of it), the per-lane branches
        // around its cross-lane code are the whole wave's ([`widen`]), and the two host
        // waves exchange there.
        if by_hash::rule(c) == Some(by_hash::Rule::WaveWide) {
            let again =
                census::attempt(census::Form::WaveWide, false, || widen(c, native, p, false, Some((st, io, res))));
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        // A program named in [`by_hash`]: as the console runs it. No skip is left out (a
        // lane the console keeps out of a region stays out of it), the per-lane branches
        // around its cross-lane code are the whole wave's ([`widen`]), the two host waves
        // exchange there, and first-lane reads of values made of scalars need no exchange
        // ([`lower::with_made`]).
        if by_hash::rule(c) == Some(by_hash::Rule::WaveWideMade) {
            let again = census::attempt(census::Form::WaveWideMade, false, || {
                lower::with_made(|| widen(c, native, p, false, Some((st, io, res))))
            });
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        let forms = [form(ir::without_early_outs(p)), form(ir::without_skips(p, false))];
        // (the census' names of the two, and of each host wave on its own)
        let stripped = [census::Form::NoEarlyOuts, census::Form::NoSkips];
        // The rule (`LARP_WAVE_EXACT`), asked where the ladder is about to end in a form in
        // which each half of the console wave decides, counts or reads lanes for itself: no
        // program takes such a form while a form that is the console's 64 lanes takes it.
        // First two console lanes to a host thread ([`lane_pairs`]: one host wave is the
        // console wave, so nothing is exchanged and no group barrier is added), then, in a
        // group of one console wave, the branches around the places still stopped taken by
        // the whole wave ([`widen`], two group barriers a branch), which was the last form
        // before and came after the approximate ones. Only there: a program that an exact
        // form took before keeps it. What neither takes keeps the approximate form, and the
        // census says so ([`census::Verdict::Approximate`], a warning in the host's log).
        let exact_instead = || -> Option<Result<HostShader, ShaderError>> {
            if wave_exact() & WAVE_EXACT_FORMS == 0 {
                return None;
            }
            // (a program with the rule by hash was tried as lane pairs above)
            if by_hash::rule(c) != Some(by_hash::Rule::LanePairs) {
                let paired = census::attempt(census::Form::LanePairs, false, || lane_pairs(c, native, p));
                if done(&paired) {
                    return Some(paired.map(|(shader, _)| shader));
                }
            }
            if one_console_wave(native) {
                let again = census::attempt(census::Form::WidenLast, false, || {
                    widen(c, native, p, false, Some((st, io, res)))
                });
                if done(&again) {
                    return Some(again.map(|(shader, _)| shader));
                }
            }
            None
        };
        let local_form = |exact: bool| if exact { census::Form::LocalIdiom } else { census::Form::LocalHalves };
        for (f, name) in forms.iter().zip(stripped) {
            if let Some((p, st, io, res)) = f {
                let again = census::attempt(name, true, || emit_program(c, native, p, st, io, res));
                if done(&again) {
                    return again.map(|(shader, _)| shader);
                }
            }
        }
        // The form with every skip left out that the code after it cannot see
        // ([`ir::without_skips`]): made where it is first tried (below), taken again last.
        let mut deep = None;
        // exact first: each host wave on its own where that is exact (the idiom, every
        // form; no barriers), then the other exact forms; then approximate
        for exact in [true, false] {
            if !exact {
                // Before anything approximate, the exact forms that cost group barriers.
                // Every skip left out that the code after it cannot see
                // ([`ir::without_skips`], `deep`): most of the body is then code every
                // lane runs, where the two host waves can exchange.
                let deep = deep.get_or_insert_with(|| form(ir::without_skips(p, true)));
                if let Some((p, st, io, res)) = &*deep {
                    let again = census::attempt(census::Form::DeepNoSkips, true, || {
                        emit_program(c, native, p, st, io, res)
                    });
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
                // A program named in [`by_hash`]: as the console runs it. The branches around
                // its wave-wide values are taken by the whole console wave ([`widen`], on the
                // program as it is: no skip is left out, so a wave with no lane left for a
                // region stays out of it as on the console), and the two host waves exchange
                // those values there.
                if by_hash::rule(c) == Some(by_hash::Rule::ConsoleBranches) {
                    let again = census::attempt(census::Form::ConsoleBranches, false, || {
                        lower::with_console_branches(|| widen(c, native, p, true, None))
                    });
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
            }
            if exact_only {
                continue;
            }
            // The program as it is before its other forms: a host wave on
            // its own may leave at an early-out as the console's wave does,
            // so nothing is gained by leaving the early-outs out, and
            // without them the lanes and groups the console drops after a
            // few loads walk every loop on whatever their records hold
            // (CS_Prop_BatchCull and CS_Tree_BatchCull: counts and offsets
            // read from the heap, in loops nested three deep).
            if idiom(p, st) == exact {
                let local = census::attempt(local_form(exact), false, || {
                    lower::with_local_waves(|| emit_program(c, native, p, st, io, res))
                });
                if done(&local) {
                    if !exact && let Some(r) = exact_instead() {
                        return r;
                    }
                    return local.map(|(shader, _)| shader);
                }
            }
            for f in &forms {
                if let Some((p, st, io, res)) = f
                    && idiom(p, st) == exact
                {
                    let local = census::attempt(local_form(exact), true, || {
                        lower::with_local_waves(|| emit_program(c, native, p, st, io, res))
                    });
                    if done(&local) {
                        if !exact && let Some(r) = exact_instead() {
                            return r;
                        }
                        return local.map(|(shader, _)| shader);
                    }
                }
            }
        }
        if !exact_only {
            // Last: every mask and lane read per host wave.
            for f in &forms {
                if let Some((p, st, io, res)) = f {
                    let local = census::attempt(census::Form::LocalAny, true, || {
                        lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res))
                    });
                    if done(&local) {
                        if let Some(r) = exact_instead() {
                            return r;
                        }
                        return local.map(|(shader, _)| shader);
                    }
                }
            }
            let local = census::attempt(census::Form::LocalAny, false, || {
                lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res))
            });
            if done(&local) {
                if let Some(r) = exact_instead() {
                    return r;
                }
                return local.map(|(shader, _)| shader);
            }
        }
        // Last of all: the per-lane branches around the places still stopped taken as the
        // console takes them, by the whole wave at once ([`widen`]), at two group barriers per
        // such branch, for a program every other form left at 64 lanes. It comes after every
        // other form because it puts group barriers inside branches and loops, and four runs
        // lost the card in a submission of two programs that had just moved to it
        // (`ptfx_CS_lightAtlas_Sprite` and `_Trail`); those programs are taken by an earlier
        // form and never get here. A program left at 64 lanes is refused by a host of 32-lane
        // waves (its pipeline fails, E_INVALIDARG on an RTX 5070), so it never runs either
        // way. On an RTX 5070 this brings `CS_Tiling_Generate_Opaque` and `CS_Visibility` to
        // 32 lanes.
        let deep = deep.get_or_insert_with(|| form(ir::without_skips(p, true)));
        let bases = [
            deep.as_ref().map(|f| &f.0),
            forms[1].as_ref().map(|f| &f.0),
            forms[0].as_ref().map(|f| &f.0),
            Some(p),
        ];
        if let Some(base) = bases.into_iter().flatten().next() {
            let first = std::ptr::eq(base, p).then_some((st, io, res));
            let again = census::attempt(census::Form::WidenLast, first.is_none(), || {
                widen(c, native, base, false, first)
            });
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        // Still at 64 lanes: the host refuses the pipeline (E_INVALIDARG) and the program
        // never runs. Once more without the cautious half of the stall guard of
        // `ir::without_skips` (a skip kept in front of any region that reads lanes and has a
        // loop; one in front of a loop that provably never ends for an empty wave stays): with
        // it CS_CalcRasterClassificationListCounts (eae3498e6553afa8) and its two variants
        // (67353810417f6c19, 4e9b58cc637d9272) keep the skip in front of the thread-0 prefix sum
        // over the group's waves (0xfb8 in eae3...), whose two loops are bounded by scalar
        // counters and end on any wave, and an RTX 4070 refused all three.
        if matches!(&original, Ok((_, Some(64)))) {
            if ir::stall_guard_off() {
                ir::note_still_wide();
            } else {
                let (again, wide) =
                    ir::without_stall_guard(|| emit_forms(c, native, p, st, io, res));
                if again.is_ok() && !wide {
                    return again;
                }
            }
        }
    }
    // SCC of a mask operation joined with a scalar test behind a per-lane skip (the 32-lane
    // trace programs), or a scalar descriptor joined there (`lower::Lower::split_join`): right
    // once the wave takes that skip together ([`widen`]; the lowering has named the skipped
    // blocks).
    let original = match original {
        Err(ShaderError::Unsupported { what, .. })
            if native.stage == HwStage::Cs && what == lower::LANE_MASK =>
        {
            let initial_needs = lower::take_needs();
            let initial_wide = if initial_needs.is_empty() {
                Vec::new()
            } else {
                lower::branches_around_of(p, st, res, &initial_needs).unwrap_or_default()
            };
            census::attempt(census::Form::Retry, false, || {
                let again = widen_with(c, native, p, false, initial_wide, Some((st, io, res)));
                match again {
                    Ok(_) => again,
                    // (a descriptor joined after a per-lane skip: each lane's own, non-uniform,
                    // rather than no translation)
                    Err(_) => lower::with_split_joins(|| emit_program(c, native, p, st, io, res)),
                }
            })
        }
        other => other,
    };
    let original = original.map(|(shader, _)| shader);
    // Retry unsupported programs only. Threading can separate an unknown
    // register value from its apparent use on a mutually exclusive path.
    if !matches!(original, Err(ShaderError::Unsupported { .. })) {
        return settled(original, paired_err);
    }
    let edges = threading::constant_edges(p, st);
    if edges.is_empty() {
        return settled(original, paired_err);
    }
    let threaded = census::attempt(census::Form::Retry, false, || -> Result<HostShader, ShaderError> {
        let p = ir::thread_edges(p, &edges)?;
        let st = structure::structure(&p)?;
        let io = io::raise(&p, native)?;
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
        match emit_program(c, native, &p, &st, &io, &res) {
            // (a descriptor joined after a per-lane skip, as above: each lane's own rather than
            // no translation)
            Err(ShaderError::Unsupported { what, .. }) if what == lower::LANE_MASK => {
                lower::with_split_joins(|| emit_program(c, native, &p, &st, &io, &res))
            }
            r => r,
        }
        .map(|(shader, _)| shader)
    });
    settled(threaded, paired_err)
}

#[cfg(test)]
thread_local! {
    /// How many branches the last [`widen`] on this thread took wave-wide, for tests.
    pub(super) static WIDENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `p` (a console wave64 compute program on a host of 32-lane waves) with the per-lane
/// branches around its cross-lane code taken wave-wide ([`structure::structure_wide`]): the
/// lowering names the blocks where the two host waves must meet and could not
/// (`lower::take_needs`), the branches whose regions hold them are widened, and so on until
/// it translates or a branch cannot be widened. Only where a thread group is one console
/// wave: with several, the waves of a group would decide differently and a barrier inside
/// such a branch would wait for threads that never come.
///
/// `per_lane_resources`: the resources are tracked on the per-lane form of the program
/// instead of the widened one. A waterfall loop is proven on what a lane knows where it
/// enters the loop ([`resource::track`]); inside a widened branch a lane knows nothing of
/// its own EXEC bit, the proof fails, and the loop's first-lane read would be exchanged
/// between the host waves inside a loop each lane leaves on its own. The loop is the same
/// console code either way: a lane in EXEC is served on the pass that reads its own value,
/// and a lane outside EXEC (which the per-lane form does not bring there) has every
/// instruction of the loop masked off and leaves after one pass.
fn widen(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    per_lane_resources: bool,
    first: Option<(&structure::Structured, &io::Io, &resource::Resources)>,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    widen_with(c, native, p, per_lane_resources, Vec::new(), first)
}

/// [`widen`], with the branches of `initial_wide` wide from the first round on. `first`: the
/// caller's structure, IO and resources of `p` (`structure(p)`, no branch wide), taken for the
/// first round when it has none wide rather than made again.
fn widen_with(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    per_lane_resources: bool,
    initial_wide: Vec<usize>,
    first: Option<(&structure::Structured, &io::Io, &resource::Resources)>,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    const NOT: ShaderError = ShaderError::Unsupported {
        offset: 0,
        what: "wave-wide branches in a thread group of several console waves",
    };
    match native.io {
        // (a program whose waves are the host's meets no one: no barrier, any group)
        crate::native::StageIo::Cs(_) if !(native.wave64 && host_uses_wave32()) => {}
        crate::native::StageIo::Cs(cs) if cs.threads.iter().product::<u32>() == 64 => {}
        _ => return Err(NOT),
    }
    let mut wide: std::collections::HashSet<usize> = initial_wide.into_iter().collect();
    let per_lane = if per_lane_resources {
        let st = structure::structure(p)?;
        Some(resource::track(p, &native.layout, native.stage, Some(&st))?)
    } else {
        None
    };
    // (a first round with no branch wide is `structure(p)`: the caller's, when it has it)
    let mut first = first.filter(|_| !per_lane_resources && wide.is_empty());
    loop {
        let (made_st, made_io, tracked);
        let (st, io, res) = match first.take() {
            Some(f) => f,
            None => {
                made_st = structure::structure_wide(p, &wide)?;
                made_io = io::raise(p, native)?;
                let res = match &per_lane {
                    Some(res) => res,
                    None => {
                        tracked = resource::track(p, &native.layout, native.stage, Some(&made_st))?;
                        &tracked
                    }
                };
                (&made_st, &made_io, res)
            }
        };
        lower::take_needs();
        let r = emit_program(c, native, p, st, io, res);
        let needs = lower::take_needs();
        // (or translated for 64-lane waves still: shared memory read and written where not
        // every lane runs, whose blocks the lowering names too)
        let stuck = matches!(&r, Err(ShaderError::Unsupported { what, .. })
                if lower::needs_every_lane(what) || *what == lower::LANE_MASK && !needs.is_empty())
            || matches!(&r, Ok((_, Some(64)))) && !needs.is_empty();
        if !stuck {
            // The console-wave form ([`lower::with_made`]) gives every thread the console
            // wave's scalars only if none written where some lanes run is read where the
            // others run too (a thread that skipped the writer would hold another value):
            // refused otherwise.
            if lower::made_on() && r.is_ok() {
                let escapes = lower::scalar_escapes(p, st);
                if escapes.is_none_or(|e| !e.is_empty()) {
                    return Err(ShaderError::Unsupported {
                        offset: 0,
                        what: "a scalar written where some lanes run, read where the others run",
                    });
                }
            }
            #[cfg(test)]
            WIDENED.set(wide.len());
            return r;
        }
        let more: Vec<usize> = lower::branches_around_of(p, st, res, &needs)
            .unwrap_or_default()
            .into_iter()
            .filter(|b| !wide.contains(b))
            .collect();
        if more.is_empty() {
            #[cfg(test)]
            WIDENED.set(wide.len());
            return r;
        }
        wide.extend(more);
    }
}

/// The bits of a corner's vertex index in a mesh primitive export. The hardware's export
/// gives each corner ten bits: a 9-bit index and above it the corner's edge flag (bits 9,
/// 19 and 29), which is no part of the index. `LARP_MESH_EDGE_FLAGS=1` reads it so;
/// without it all ten bits are taken as the index, and a primitive with an edge flag set
/// names a vertex past the declared count and is culled.
fn corner_index_mask() -> u32 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("LARP_MESH_EDGE_FLAGS").is_some_and(|v| v == "1")) {
        0x1FF
    } else {
        0x3FF
    }
}

/// A console wave64 compute program for a host of 32-lane waves, exact and without a group
/// barrier in its body: the program as the console runs it, each host thread running two
/// console lanes.
///
/// Every branch on a lane mask is taken by the whole wave ([`structure::structure_wide`]
/// with all of them), so the lanes of a wave stay together from the first instruction to the
/// last as on the console, EXEC is a guard on each vector instruction, and a scalar register
/// holds the wave's one value. Lowered as for a host of 64-lane waves, that is the console's
/// program lane for lane. [`lower::with_lane_pairs`] then gives each host thread lanes `n` and
/// `n + 32` of a console wave: a host wave of 32 holds all 64, and a ballot, a reduction, a
/// first-lane read is the console wave's without anything crossing between host waves.
///
/// For a thread group of whole console waves that uses no group memory (the console waves of
/// a group then share nothing; each is a host wave of the group's `threads / 2` host
/// threads), or a group of one console wave that does: it is the one host wave, so each
/// lane of a pair reads and writes its own addresses of the group memory in the console's
/// order, and a group barrier, which all its threads reach together, is kept.
fn lane_pairs(c: &Container, native: &NativeProgram, p: &ir::Program) -> Result<(HostShader, Option<u32>), ShaderError> {
    let per_lane = structure::structure(p)?;
    let wide: std::collections::HashSet<usize> =
        (0..p.blocks.len()).filter(|&b| per_lane.wave_any.get(b).copied().flatten().is_some()).collect();
    let st = structure::structure_wide(p, &wide)?;
    let io = io::raise(p, native)?;
    let res = resource::track(p, &native.layout, native.stage, Some(&st))?;
    lower::take_needs();
    let r = lower::with_lane_pairs(|| emit_program(c, native, p, &st, &io, &res));
    lower::take_needs();
    r
}

/// The refusal [`lane_pairs`] gives when it is the one [`emit_hashed`] retries: a descriptor read
/// only as data ([`lower::ONLY_DATA`]), with the place it was refused at. Every other refusal names
/// nothing the retry acts on, and a success refuses nothing, so both give none and the later forms
/// keep their own refusals.
fn lane_pair_data_refusal(
    paired: &Result<(HostShader, Option<u32>), ShaderError>,
) -> Option<(usize, &'static str)> {
    match paired {
        Err(ShaderError::Unsupported { offset, what }) if *what == lower::ONLY_DATA => {
            Some((*offset, *what))
        }
        _ => None,
    }
}

/// The program's final result with a lane-pair [`lower::ONLY_DATA`] refusal preferred over any
/// other refusal, at the place that refusal was given: [`emit_hashed`] retries that refusal alone
/// with [`lower::with_measured_descriptors`], and `MEASURED` is set only there, so dropping it here
/// would leave the retry never taken. A success and a refusal with no such lane-pair refusal pass
/// through as they are.
fn settled(
    r: Result<HostShader, ShaderError>,
    paired_err: Option<(usize, &'static str)>,
) -> Result<HostShader, ShaderError> {
    match (r, paired_err) {
        (Err(ShaderError::Unsupported { .. }), Some((offset, what))) => {
            Err(ShaderError::Unsupported { offset, what })
        }
        (r, _) => r,
    }
}

/// The translated program, and the wave size it requires of the host.
fn emit_program(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    let sig = |fourcc| -> Result<Vec<container::SigElement>, ShaderError> {
        match c.part(fourcc) {
            Some(part) => signature(part.data),
            None => Ok(Vec::new()),
        }
    };
    let pixel = native.stage == HwStage::Ps;
    let mut inputs = sig(FourCC::ISG1)?;
    let mut outputs = sig(FourCC::OSG1)?;
    // Interpolation as the console container's PSV0 declares it, falling back
    // to DXC's defaults when no PSV0 is present; pixel inputs that are read
    // also get the mode their barycentrics say.
    let psv_modes = c
        .part(FourCC::PSV0)
        .and_then(|p| psv_interps(p.data, pixel));
    let interpolated = if pixel { &mut inputs } else { &mut outputs };
    for e in interpolated {
        let from_psv = psv_modes.as_ref().and_then(|m| {
            let key = match e.row {
                Some(r) => (true, r, e.col, 0),
                None => (false, 0, 0, e.kind),
            };
            m.get(&key).copied().filter(|&mode| mode != 0)
        });
        e.interp = from_psv.unwrap_or(match (e.kind, e.comp) {
            (3, _) => 4,
            // Constant, as DXC declares it (the AMD compiler crashed on a
            // front face without a mode).
            (13, _) => 1,
            // Until a read says which mode (`lower`).
            (28, _) => 2,
            (0 | 6 | 7, 9) => 2,
            (0, _) => 1,
            _ => 0,
        });
    }
    // With a conservative depth output (SV_DepthLessEqual, GreaterEqual) DXIL
    // wants the position centroid (or per sample), as DXC declares it then.
    if pixel && outputs.iter().any(|e| matches!(e.kind, 18 | 19)) {
        for e in inputs.iter_mut().filter(|e| e.kind == 3) {
            if !matches!(e.interp, 5 | 7) {
                e.interp = 5;
            }
        }
    }
    // Per-primitive outputs are constant. The console never exports a
    // primitive id or cull flag a mesh shader writes (it culls with the
    // primitive export), so those rows are left out.
    let mut prims = sig(FourCC::PSG1)?;
    prims.retain(|e| !matches!(e.kind, 10 | 30));
    for e in &mut prims {
        e.interp = 1;
    }
    // A mesh group's id arrives multiplied by max(threads, vertices,
    // primitives) (the code divides by that); the thread count is in PSV0
    // from runtime info version 2 on.
    // shortcut: older containers fall back to the group's lane count, right
    // when the HLSL group fills its waves (the title's do).
    let mesh_stride = match &native.io {
        crate::native::StageIo::Ms(ms) => {
            let psv = c.part(FourCC::PSV0).map(|p| p.data);
            let threads = psv
                .filter(|d| crate::dxbc::u32_at(d, 0).is_ok_and(|n| n >= 48))
                .and_then(|d| crate::dxbc::u32_at(d, 4 + 36).ok());
            threads.map_or(ms.threads, |t| {
                t.max(ms.max_vertices).max(ms.max_primitives)
            })
        }
        _ => 0,
    };
    let parts = lower::Parts {
        native,
        p,
        st,
        io,
        res,
        inputs,
        outputs,
        prims,
        mesh_stride,
    };
    census::begin();
    let idle_lds = by_hash::idle_lds_reads(c) || wave_exact() & WAVE_EXACT_IDLE != 0;
    let lowered = lower::with_idle_lds_reads(idle_lds, || lower::rr::lower_container(&parts, c.digest));
    // Taken before the `?`, so a lowering that fails does not leave it set for the next one.
    let loop_barriers = lower::take_loop_barriers();
    let l = lowered?;
    if loop_barriers {
        LOOP_BARRIER_FORMS.with_borrow_mut(|forms| forms.push(l.dxil.clone()));
    }
    let wave_size = l.wave_size;
    // (the census: a console wave cut in two that came out for the host's 32 lanes)
    // (lane pairs are lowered as for 64-lane waves and paired after: `lower::with_lane_pairs`)
    let waves = census::take(
        native.stage == HwStage::Cs
            && native.wave64
            && (census::form() == census::Form::LanePairs || host_uses_wave32() && wave_size != Some(64)),
        ir::gone_on(),
    );
    let shader = HostShader {
        stage: native.stage,
        dxil: l.dxil,
        user_data: l.user_data,
        static_samplers: l
            .samplers
            .iter()
            .enumerate()
            .map(|(n, &w)| StaticSampler::from_words_for(w, l.cmp_samplers >> n & 1 != 0))
            .collect(),
        samplers: l.samplers,
        root_cbvs: l.root_cbvs,
        root_srvs: l.root_srvs,
        root_uavs: l.root_uavs,
        root_indexed_views: res.root_indexed_views.clone(),
        half_views: l.half_views,
        half_accesses: l.half_accesses,
        lds_meetings: l.lds_meetings,
        waves,
        constant_reads: l.constant_reads,
        slot_views: l.slot_views,
        direct_constants: l.direct_constants,
    };
    Ok((shader, wave_size))
}

/// Per-element interpolation modes from a console container's `PSV0` part,
/// keyed by `(allocated, row, col, unallocated_kind)`.
fn psv_interps(
    d: &[u8],
    inputs: bool,
) -> Option<std::collections::HashMap<(bool, u32, u8, u8), u8>> {
    use crate::dxbc::u32_at;
    let info_sz = u32_at(d, 0).ok()? as usize;
    if info_sz < 36 || 4 + info_sz > d.len() {
        return None;
    }
    let in_el = usize::from(*d.get(4 + 28)?);
    let out_el = usize::from(*d.get(4 + 29)?);
    let mut pos = 4 + info_sz;
    let res_cnt = u32_at(d, pos).ok()? as usize;
    pos += 4;
    if res_cnt > 0 {
        let res_sz = u32_at(d, pos).ok()? as usize;
        pos = pos.checked_add(4)?.checked_add(res_cnt.checked_mul(res_sz)?)?;
    }
    let str_len = u32_at(d, pos).ok()? as usize;
    pos = pos.checked_add(4)?.checked_add(str_len)?;
    let idx_cnt = u32_at(d, pos).ok()? as usize;
    pos = pos.checked_add(4)?.checked_add(idx_cnt.checked_mul(4)?)?;
    if pos >= d.len() {
        return Some(std::collections::HashMap::new());
    }
    let el_sz = u32_at(d, pos).ok()? as usize;
    pos += 4;
    if el_sz < 14 {
        return None;
    }
    let (start, count) = if inputs { (0, in_el) } else { (in_el, out_el) };
    let end = start.checked_add(count)?;
    if pos.checked_add(end.checked_mul(el_sz)?)? > d.len() {
        return None;
    }
    let mut out = std::collections::HashMap::with_capacity(count);
    for k in start..end {
        let e = &d[pos + k * el_sz..pos + (k + 1) * el_sz];
        let alloc = e[10] >> 6 & 1 != 0;
        let key = if alloc {
            (true, u32::from(e[9]), (e[10] >> 4) & 3, 0)
        } else {
            (false, 0, 0, e[11])
        };
        out.insert(key, e[13]);
    }
    Some(out)
}

/// The rows of an `ISG1`/`OSG1` part.
fn signature(part: &[u8]) -> Result<Vec<container::SigElement>, ShaderError> {
    use crate::dxbc::u32_at;
    let count = u32_at(part, 0)? as usize;
    let base = u32_at(part, 4)? as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = base + 32 * i;
        let name_at = u32_at(part, at + 4)? as usize;
        let name = part
            .get(name_at..)
            .and_then(|s| s.split(|&b| b == 0).next())
            .ok_or(ShaderError::Malformed("signature name out of bounds"))?;
        let mask = *part
            .get(at + 24)
            .ok_or(ShaderError::Malformed("truncated"))?;
        if u32_at(part, at + 28)? != 0 {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "a minimum-precision signature element",
            });
        }
        if u32_at(part, at)? != 0 {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "a signature element of another stream",
            });
        }
        let kind = match u32_at(part, at + 12)? {
            0 => 0,
            1 => 3,
            2 => 6,
            3 => 7,
            4 => 4,
            5 => 5,
            6 => 1,
            7 => 10,
            8 => 2,
            9 => 13,
            10 => 12,
            64 => 16,
            65 => 17,
            66 => 14,
            67 => 19,
            68 => 18,
            69 => 20,
            70 => 15,
            23 => 28, // barycentrics
            25 => 30, // cull primitive
            _ => {
                return Err(ShaderError::Unsupported {
                    offset: 0,
                    what: "a system value in the signature",
                });
            }
        };
        // 16-bit elements are declared 32-bit; reading or writing one
        // converts (16-bit values travel packed on the console).
        let raw = u32_at(part, at + 16)?;
        let comp = match (kind, raw) {
            // DXIL declares the front face a uint (the validator insists).
            (13, _) => 5,
            (_, 1 | 4) => 5,
            (_, 2 | 5) => 4,
            (_, 3 | 6) => 9,
            (_, c) => {
                return Err(ShaderError::Unsupported {
                    offset: 0,
                    what: match c {
                        0 => "a signature element of unknown type",
                        _ => "a 64-bit signature element",
                    },
                });
            }
        };
        let register = u32_at(part, at + 20)?;
        out.push(container::SigElement {
            name: String::from_utf8_lossy(name).into_owned(),
            index: u32_at(part, at + 8)?,
            kind,
            comp,
            interp: 0,
            row: (register != u32::MAX).then_some(register),
            col: mask.trailing_zeros().min(3) as u8,
            cols: mask.count_ones().max(1) as u8,
            usage: 0,
            half: (4..=6).contains(&raw),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod f16_switch_tests {
    use super::{OPT_F16_OPS, bitcode, parse_shader_opt_all};

    #[test]
    fn native_f16_ops_bit_is_on_unset_and_as_given_otherwise() {
        assert_eq!(parse_shader_opt_all(None), (bitcode::opt::ALL | OPT_F16_OPS, false));
        assert_eq!(parse_shader_opt_all(Some("junk")), (bitcode::opt::ALL | OPT_F16_OPS, false));
        assert_eq!(parse_shader_opt_all(Some("0")), (0, true));
        assert_eq!(parse_shader_opt_all(Some("0x100000")), (OPT_F16_OPS, true));
        assert_eq!(parse_shader_opt_all(Some("1048577")), (OPT_F16_OPS | 1, true));
        assert_eq!(parse_shader_opt_all(Some("511")), (bitcode::opt::ALL & 511, true));
    }

    #[test]
    fn native_f16_ops_default_on_amd_only_and_given_elsewhere() {
        use super::host_passes;
        let all = bitcode::opt::ALL | OPT_F16_OPS;
        // Unset: AMD with native 16-bit operations only.
        assert_eq!(host_passes(all, false, true, true), all);
        assert_eq!(host_passes(all, false, false, true), bitcode::opt::ALL);
        assert_eq!(host_passes(all, false, true, false), bitcode::opt::ALL);
        // Given: any vendor, still only with native 16-bit operations.
        assert_eq!(host_passes(all, true, false, true), all);
        assert_eq!(host_passes(all, true, true, false), bitcode::opt::ALL);
        assert_eq!(host_passes(bitcode::opt::ALL, true, true, true), bitcode::opt::ALL);
    }
}
// host-scoped {

#[cfg(test)]
mod no_live_quads_tests {
    use super::{NoLiveQuads, no_live_quads_host_for, parse_no_live_quads};

    const A: u64 = 0xc10e_7d95_d826_6d2a;
    const B: u64 = 0x43fc_2af1_f709_20f1;
    const AMD: u32 = 0x1002;
    const NVIDIA: u32 = 0x10de;

    /// Unset, the form whose killed lanes leave at the kill is AMD's under Windows only: an
    /// NVIDIA (or Intel) host, or AMD under Wine, translates as before and keys as before.
    #[test]
    fn unset_the_amd_form_is_chosen_for_vendor_0x1002_and_not_for_0x10de() {
        let unset = parse_no_live_quads(None);
        assert!(no_live_quads_host_for(AMD, false));
        assert!(unset.takes(no_live_quads_host_for(AMD, false), A));
        assert_eq!(unset.key(no_live_quads_host_for(AMD, false)).as_deref(), Some("all"));
        for (vendor, wine) in [(NVIDIA, false), (NVIDIA, true), (0x8086, false), (AMD, true)] {
            let host = no_live_quads_host_for(vendor, wine);
            assert!(!host, "{vendor:#06x} wine={wine}");
            assert!(!unset.takes(host, A) && !unset.takes(host, B), "{vendor:#06x} wine={wine}");
            assert_eq!(unset.key(host), None, "{vendor:#06x} wine={wine}");
        }
    }

    #[test]
    fn unset_takes_every_program_on_an_amd_host_and_none_on_another() {
        for unset in [None, Some(""), Some("  ")] {
            let asked = parse_no_live_quads(unset);
            assert_eq!(asked, NoLiveQuads::ByHost);
            assert!(asked.takes(true, A));
            assert!(!asked.takes(false, A));
        }
    }

    #[test]
    fn off_takes_none_and_all_takes_every_program_whatever_the_host() {
        for off in ["0", "off", "none", " OFF "] {
            let asked = parse_no_live_quads(Some(off));
            assert_eq!(asked, NoLiveQuads::None, "{off:?}");
            assert!(!asked.takes(true, A) && !asked.takes(false, A));
        }
        for all in ["1", "on", "all", "All"] {
            let asked = parse_no_live_quads(Some(all));
            assert_eq!(asked, NoLiveQuads::All, "{all:?}");
            assert!(asked.takes(true, A) && asked.takes(false, A));
        }
    }

    #[test]
    fn a_list_takes_the_programs_it_names_only_on_any_host() {
        let asked = parse_no_live_quads(Some(" C10E7D95D8266D2A , 43fc2af1f70920f1,c10e7d95d8266d2a,"));
        assert_eq!(asked, NoLiveQuads::Named(vec![B, A]));
        for host in [false, true] {
            assert!(asked.takes(host, A) && asked.takes(host, B));
            assert!(!asked.takes(host, A + 1));
        }
    }

    #[test]
    fn a_value_that_is_no_list_of_hashes_is_as_unset() {
        for bad in ["yes", "c10e7d95", "c10e7d95d8266d2a,xyz", "c10e7d95d8266d2a;43fc2af1f70920f1", ","] {
            assert_eq!(parse_no_live_quads(Some(bad)), NoLiveQuads::ByHost, "{bad:?}");
        }
    }

    /// The cache's key holds the switch only where it takes a program, and one spelling of
    /// each choice: a host or run it changes nothing for keeps the translations it has, and
    /// one it changes something for is never served the other form's.
    #[test]
    fn the_cache_key_differs_exactly_where_the_translations_do() {
        let key = |value: Option<&str>, host: bool| parse_no_live_quads(value).key(host);
        assert_eq!(key(None, false), None);
        assert_eq!(key(Some("0"), false), None);
        assert_eq!(key(Some("0"), true), None);
        assert_eq!(key(None, true).as_deref(), Some("all"));
        assert_eq!(key(Some("ALL"), false), key(None, true));
        assert_eq!(key(Some("1"), true), key(None, true));
        let list = key(Some("c10e7d95d8266d2a,43fc2af1f70920f1"), true);
        assert_eq!(list.as_deref(), Some("43fc2af1f70920f1,c10e7d95d8266d2a"));
        assert_eq!(key(Some(" 43FC2AF1F70920F1 ,c10e7d95d8266d2a, 43fc2af1f70920f1"), false), list);
        assert_ne!(list, key(Some("all"), true));
        assert_ne!(key(Some("c10e7d95d8266d2a"), true), list);
        for value in [None, Some("0"), Some("all"), Some("c10e7d95d8266d2a"), Some("junk")] {
            for host in [false, true] {
                let asked = parse_no_live_quads(value);
                let takes_some = asked.takes(host, A) || asked.takes(host, B);
                assert_eq!(asked.key(host).is_some(), takes_some, "{value:?} host={host}");
            }
        }
    }
}

#[cfg(test)]
mod amd_switch_tests {
    use super::{amd_default, amd_held_passes, amd_switches_key, asked_amd_switch, with_amd_windows};
    use super::{OPT_F16_OPS, bitcode::opt, host_uses_wave32, lower, wave32_retry};

    #[test]
    fn amd_switches_default_on_amd_windows_only() {
        assert!(amd_default(None, true));
        assert!(!amd_default(None, false));
        assert!(amd_default(Some(true), false));
        assert!(!amd_default(Some(false), true));
        for on in ["1", " on ", "TRUE", "yes"] {
            assert_eq!(asked_amd_switch(Some(on)), Some(true), "{on}");
        }
        for off in ["0", "off", "False", " no"] {
            assert_eq!(asked_amd_switch(Some(off)), Some(false), "{off}");
        }
        for neither in [None, Some(""), Some("2"), Some("auto")] {
            assert_eq!(asked_amd_switch(neither), None, "{neither:?}");
        }
    }

    /// Where the host is not AMD's under Windows no AMD switch is keyed (so the shader cache's
    /// sources are hashed without the host-scoped spans, as before the switches came); on an
    /// AMD host all four are.
    #[test]
    fn the_cache_keys_the_amd_switches_only_on_amd_hosts() {
        assert_eq!(with_amd_windows(false, amd_switches_key), None);
        assert_eq!(
            with_amd_windows(true, amd_switches_key).as_deref(),
            Some(
                "LARP_HEAP_FIRST_LANE,LARP_I64_COMPARE_DWORDS,LARP_MAD64_CARRY_DWORDS,LARP_BVH_FENCES,\
                 LARP_AMD_WAVE_RETRY,LARP_AMD_HELD_PASSES,LARP_AMD_REPLACE_WAVE32"
            )
        );
    }

    /// CS_UpdateSkinnedAttachMeshTreeParticles (c1eee35dbc50a9ef) is held, on AMD hosts only,
    /// to the passes without the merges (DropItLikeItsHot's `LARP_SHADER_OPT=43` for it);
    /// every other program, and every program elsewhere, keeps what it had.
    #[test]
    fn the_faulting_particle_program_runs_without_the_merges_on_amd_only() {
        const PARTICLES: u64 = 0xc1ee_e35d_bc50_a9ef;
        let all = opt::ALL | OPT_F16_OPS;
        let held = with_amd_windows(true, || amd_held_passes(PARTICLES, all));
        assert_eq!(held, opt::DEAD | opt::FOLD | opt::FACTS | opt::FIRST | OPT_F16_OPS);
        assert_eq!(held & (opt::REUSE | opt::LOADS | opt::FIXED | opt::DOM_LOADS | opt::HOIST), 0);
        assert_eq!(with_amd_windows(true, || amd_held_passes(PARTICLES, opt::ALL)) & OPT_F16_OPS, 0);
        assert_eq!(with_amd_windows(false, || amd_held_passes(PARTICLES, all)), all);
        assert_eq!(with_amd_windows(true, || amd_held_passes(0x0123_4567_89ab_cdef, all)), all);
        // (outside a program's translation: the shader cache's key and the manifest)
        assert_eq!(with_amd_windows(true, || amd_held_passes(0, all)), all);
    }

    /// The retry with the 32-lane forms is only for hosts of 64-lane waves with the switch on;
    /// the forced forms are the 32-lane host's while they last, and gone after.
    #[test]
    fn the_wave32_retry_is_for_amd_hosts_of_64_lane_waves_only() {
        let was = lower::TEST_HOST_WAVE32.replace(Some(true));
        assert!(with_amd_windows(true, || wave32_retry(b"not a container")).is_none(), "a 32-lane host");
        lower::TEST_HOST_WAVE32.set(Some(false));
        assert!(with_amd_windows(false, || wave32_retry(b"not a container")).is_none(), "not an AMD host");
        // (a container that does not parse is no refusal: no retry, the first error)
        let first = with_amd_windows(true, || wave32_retry(b"not a container"));
        assert!(matches!(first, Some(Err(_))), "{:?}", first.map(|r| r.map(|_| ())));
        assert!(!host_uses_wave32());
        assert!(lower::with_forced_wave32(host_uses_wave32));
        assert!(!host_uses_wave32());
        lower::TEST_HOST_WAVE32.set(was);
    }
}

// host-scoped }

/// From upstream cea2c613 (#6509, Yahiake): the lane-pair `ONLY_DATA` refusal reaches the
/// measured-descriptor retry.
#[cfg(test)]
mod lane_pair_refusal_tests {
    use super::*;

    /// A minimal translated program: what these decisions weigh is which result the program
    /// carries, not what it holds.
    fn host_shader() -> HostShader {
        HostShader {
            stage: HwStage::Cs,
            dxil: Vec::new(),
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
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

    #[test]
    fn lane_pair_capture_keeps_only_data_at_its_place() {
        let data_refused = Err(ShaderError::Unsupported { offset: 0x2F, what: lower::ONLY_DATA });
        assert_eq!(lane_pair_data_refusal(&data_refused), Some((0x2F, lower::ONLY_DATA)));
        let other_refused = Err(ShaderError::Unsupported { offset: 0x18, what: lower::MASK_ELSEWHERE });
        assert_eq!(lane_pair_data_refusal(&other_refused), None);
        let done = Ok((host_shader(), Some(32)));
        assert_eq!(lane_pair_data_refusal(&done), None);
    }

    fn own_refusal() -> Result<HostShader, ShaderError> {
        Err(ShaderError::Unsupported { offset: 0x18, what: lower::MASK_ELSEWHERE })
    }

    #[test]
    fn settled_prefers_the_lane_pair_data_refusal() {
        let paired = Some((0x2F, lower::ONLY_DATA));
        assert_eq!(
            settled(own_refusal(), paired),
            Err(ShaderError::Unsupported { offset: 0x2F, what: lower::ONLY_DATA })
        );
        assert_eq!(settled(own_refusal(), None), own_refusal());
        assert_eq!(settled(Ok(host_shader()), paired), Ok(host_shader()));
        assert_eq!(
            settled(Err(ShaderError::Isa { offset: 0x4, reason: "bad isa" }), paired),
            Err(ShaderError::Isa { offset: 0x4, reason: "bad isa" })
        );
    }

    #[test]
    fn emit_forms_preserves_only_data_refusal_for_measured_retry() {
        let paired = Some(Err(ShaderError::Unsupported { offset: 0x2F, what: lower::ONLY_DATA }));
        assert_eq!(
            paired_or_refused(Ok(host_shader()), paired, 0x1234, true),
            Err(ShaderError::Unsupported { offset: 0x2F, what: lower::ONLY_DATA })
        );
    }

    #[test]
    fn emit_forms_keeps_wave64_fallback_when_lane_pair_data_is_refused() {
        let paired = Some(Err(ShaderError::Unsupported { offset: 0x2F, what: lower::ONLY_DATA }));
        let result = paired_or_refused(Ok(host_shader()), paired, 0x1234, false);
        assert!(matches!(result, Ok(shader) if shader.stage == HwStage::Cs));
    }
}
