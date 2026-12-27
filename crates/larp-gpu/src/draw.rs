//! Draws on the host GPU (decision 0007, step 3). A list keeps the state
//! the title sets for its draws (pipeline, descriptor heaps, root
//! arguments, vertex and index buffers, targets); each draw then brings the
//! host list up to date: the host pipeline and our root signature, the
//! user data the translated shaders read, the host copies of the buffers
//! and descriptors they read, and the states of the textures involved.
//! State the host keeps across draws (viewports, scissors, blend factor,
//! stencil reference, topology, targets) is set on the host list as the
//! title sets it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static CURRENT_REFLECTION_RESOLVE: AtomicBool = AtomicBool::new(false);
pub(crate) static DIRECT_REFLECTION_OWNERS: AtomicBool = AtomicBool::new(false);

/// Selects the opaque color and hit-distance paths for the patched title (`LARP_RR=1`).
pub fn set_reflection_routes(current_color: bool, direct_owners: bool) {
    CURRENT_REFLECTION_RESOLVE.store(current_color, Ordering::Relaxed);
    DIRECT_REFLECTION_OWNERS.store(direct_owners, Ordering::Relaxed);
}

/// Whether the title is patched for Ray Reconstruction ([`set_reflection_routes`]): its own filter of
/// the reflections is out until the next start.
pub fn reflections_unfiltered() -> bool {
    CURRENT_REFLECTION_RESOLVE.load(Ordering::Relaxed)
}

use larp_shader::{ResourceType, RootType, UsedResource};

use crate::askwhy::{Ask, Who};
use crate::descriptor::View;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::pipeline::host::HostPipeline;
use crate::tablefill::Described;

/// A root argument as the title set it.
#[derive(Debug, Clone, Default)]
enum Root {
    #[default]
    None,
    /// A descriptor table's first descriptor (an address in a heap).
    Table(u64),
    Constants(Vec<u32>),
    /// A root view's GPU address, and the size the engine's setter stored
    /// for it right before the bind (`crate::rootsize`; 0: none).
    View(u64, u64),
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct VertexView {
    address: u64,
    size: u32,
    stride: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct IndexView {
    address: u64,
    size: u32,
    format: u32,
}

/// What a depth view does with its texture ([`depth_state`]): writes it
/// or only tests it, as the legacy state of each
/// (`crate::host::HostList::uses`).
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;

thread_local! {
    /// While a stage's tables are walked (`State::bind`): whether that
    /// stage's shader can store to buffers (`Translated::stores`).
    static STORES: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// The grid of pixels last read after a draw on this thread
    /// (`State::cells_after`): the host list, the target and the grid's
    /// first slot. The next draw there takes it as its "before".
    #[cfg(feature = "diagnostics")]
    static CELLS_READ: std::cell::Cell<(usize, usize, u64)> = const { std::cell::Cell::new((0, 0, 0)) };
    /// While a draw or dispatch is prepared (`State::bind`): the title
    /// textures its views move to unordered access, and those it reads
    /// through a view in another format that is a view of the texture
    /// itself (`crate::formatviews`).
    static CAST_USE: std::cell::RefCell<CastUse> = const {
        std::cell::RefCell::new(CastUse {
            written: Vec::new(),
            #[cfg(feature = "diagnostics")]
            read: Vec::new(),
            #[cfg(feature = "diagnostics")]
            both: false,
        })
    };
}

/// The title's one-time lookup-table passes (env BRDF, area light, hair phase; e4d137db,
/// #335), by the first 16 hex digits of their pixel shaders' hash as the frame listings
/// print it. Dropped once, their targets stay zeroed (black skin, crushed interiors).
pub(crate) const TABLE_PIXEL_SHADERS: [&str; 6] = [
    "a467d848ace5810d",
    "8992ac65c3b6b5eb",
    "f9b6e2728e0628b0",
    "1b86ffadd1d70850",
    "8919e24c5ce2816a",
    "2a0d503ba0532798",
];

/// The title's decoration passes, by the start of their pixel programs' names: makeup,
/// tattoos and dirt drawn once into a character's own textures while it loads. Dropped once,
/// the character keeps a bare or half-made skin. By name, not by hash: the two passes have 31
/// and 16 forms, and the title ships up to 16 builds of a form, 338 programs in all, of which
/// six were named here by hash before. (Darner c979c189, trustno1-coder, names 42 more by hash.)
const DECORATION_PASSES: [&[u8]; 2] = [b"\0PS_BakeDecorations_", b"\0PS_DecorationBlend_"];

/// Whether a pixel shader's container is one of [`DECORATION_PASSES`] (its name is a
/// zero-ended text of its `PSV0` part).
pub(crate) fn is_decoration_pass(container: &[u8]) -> bool {
    DECORATION_PASSES.iter().any(|name| container.windows(name.len()).any(|at| at == *name))
}

// A buffer range a shader names through an unordered access view is given
// to shaders as written (snapshot before the submission, compare and write
// back after) only if that shader's code can store to buffers. The title
// binds buffers its shaders only read through such views, and every range
// declared costs a snapshot and a compare of its bytes: 3.97 GB a frame in
// 31 submissions, 0.49 s of snapshots and 0.28 s of comparing.

/// What the quad sample mask does to a draw ([`State::quad_class`]).
#[derive(Clone, Copy)]
enum Quad {
    /// Every pixel of the quad as the pipeline's own sample mask has it: drawn
    /// with the pipeline.
    Whole,
    /// Bit `(x & 1) | (y & 1) << 1` set: the pixel at window position (x, y)
    /// has a sample enabled; and whether a pixel has some of its samples but
    /// not all (drawn as if all were: the variant kills whole pixels).
    Pixels(u32, bool),
}

/// Outcome of [`State::prepare_for`] and [`State::execute_indirect`]: ready to
/// record, skipped because its quad sample mask enables no pixel (`MaskedOut`
/// returns without counting a drop or notifying occlusion queries), or dropped.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prepare {
    Ready,
    MaskedOut,
    Dropped,
}

/// Diagnostics: the quad sample mask's counts ([`quad_report`]).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
enum QuadN {
    /// Per frame: masks set, of them not all enabled, of those put back by a
    /// pipeline set before a draw used them, and of those a draw used (of
    /// several set before one draw, the last).
    Set,
    SetOther,
    ResetUnused,
    UsedSets,
    /// Per frame: draws with a mask other than their pipeline's, by the
    /// pixels of the quad it enables (none: drawn for what their first stage
    /// stores), then 1 to 4.
    Pixels0,
    Pixels1,
    Pixels2,
    Pixels3,
    Pixels4,
    /// Per frame: of those, drawn with the variant, drawn whole, and with a
    /// pixel of only some of its samples; draws not recorded (no pixel).
    Variant,
    Whole,
    Partial,
    Skipped,
    /// Since the start: pixel programs' variants translated, of programs the
    /// console depth-tests before they run, of those storing through views;
    /// variant pipelines made, of them given a pixel stage.
    Translated,
    TranslatedFirst,
    TranslatedFirstStores,
    Made,
    MadeStage,
}

#[cfg(feature = "diagnostics")]
static QUAD: [AtomicU64; 18] = [const { AtomicU64::new(0) }; 18];

#[cfg(feature = "diagnostics")]
fn quad_count(n: impl Into<usize>, by: u64) {
    QUAD[n.into()].fetch_add(by, Ordering::Relaxed);
}

#[cfg(feature = "diagnostics")]
impl From<QuadN> for usize {
    fn from(n: QuadN) -> usize {
        n as usize
    }
}

/// Diagnostics: a pixel program's quad mask variant was translated; whether the
/// console depth-tests the program before it runs, and whether it stores.
#[cfg(feature = "diagnostics")]
pub(crate) fn quad_variant_translated(first: bool, stores: bool) {
    quad_count(QuadN::Translated, 1);
    if first {
        quad_count(QuadN::TranslatedFirst, 1);
        if stores {
            quad_count(QuadN::TranslatedFirstStores, 1);
        }
    }
}

/// Diagnostics: a quad mask variant pipeline was made; whether it was given a
/// pixel stage.
#[cfg(feature = "diagnostics")]
pub(crate) fn quad_variant_made(stage: bool) {
    quad_count(QuadN::Made, 1);
    if stage {
        quad_count(QuadN::MadeStage, 1);
    }
}

/// Diagnostics: each distinct quad sample mask value, the first time it is set
/// (at most 1,024 of them).
#[cfg(feature = "diagnostics")]
fn quad_value_seen(mask: u64) {
    static SEEN: std::sync::Mutex<Option<crate::host::FastSet<u64>>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(Default::default);
    if seen.len() < 1024 && seen.insert(mask) {
        let fields = [0, 1, 2, 3].map(|i| format!("{:#06x}", (mask >> (16 * i)) & 0xffff));
        tracing::debug!(
            frame = crate::frame::current(),
            "quad sample mask: first set: {mask:#018x} (by pixel of the quad, x even y even, x odd y even, x even y \
             odd, x odd y odd: {})",
            fields.join(" ")
        );
    }
}

/// The quad sample mask lines (diagnostics), per frame and since the start.
#[cfg(feature = "diagnostics")]
fn quad_report(frames: f64) {
    use QuadN::*;
    let take = |n: QuadN| QUAD[n as usize].swap(0, Ordering::Relaxed) as f64 / frames;
    let [set, other, reset, used] = [Set, SetOther, ResetUnused, UsedSets].map(take);
    let [p0, p1, p2, p3, p4] = [Pixels0, Pixels1, Pixels2, Pixels3, Pixels4].map(take);
    let [variant, whole, partial, skipped] = [Variant, Whole, Partial, Skipped].map(take);
    let total = |n: QuadN| QUAD[n as usize].load(Ordering::Relaxed);
    tracing::debug!(
        "  quad sample mask, per frame: {set:.1} set ({other:.1} not all enabled, {used:.1} of those used by a draw, \
         {reset:.1} put back by a pipeline set before any draw used them); draws with a mask other than their \
         pipeline's: {:.1} by the pixels of the quad enabled: 1 {p1:.1}, 2 {p2:.1}, 3 {p3:.1}, 4 (fewer samples) \
         {p4:.1}, none {p0:.1} (drawn for their stores); {variant:.1} drawn with the variant, {whole:.1} drawn whole \
         (its variant not made yet, or none), {partial:.1} with a pixel of only some of its samples enabled (drawn as \
         all of them); {skipped:.1} draws not recorded (no pixel enabled); since the start: {} pixel programs' \
         variants translated ({} of programs the console depth-tests before they run, {} of those storing through \
         views, which the variant runs for pixels the depth test rejects), {} variant pipelines made ({} given a pixel \
         stage)",
        p0 + p1 + p2 + p3 + p4,
        total(Translated),
        total(TranslatedFirst),
        total(TranslatedFirstStores),
        total(Made),
        total(MadeStage),
    );
}

/// The indirect lines (diagnostics): root views inside list blocks, per
/// frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn window_report(frames: f64) {
    split_report(frames);
    quad_report(frames);
    let views = UPLOAD_VIEWS[0].swap(0, Ordering::Relaxed);
    let bytes = UPLOAD_VIEWS[1].swap(0, Ordering::Relaxed);
    if views > 0 {
        tracing::debug!(
            "  root views inside a block their list handed out (the list's allocation method): {:.1} a frame, {:.3} MB \
             a frame of blocks shown from the list's upload memory, no copy of title memory",
            views as f64 / frames,
            bytes as f64 / 1e6 / frames,
        );
    }
}

#[cfg(feature = "diagnostics")]
use crate::unordered::ViewKey;

/// Diagnostics: a view bound in a host list: the title's barrier calls
/// ordering execute-indirect recorded into the list before its last bind,
/// and the barrier calls of any kind before its last bind by a command
/// that may store, if one did (`crate::barriers::epochs`).
#[cfg(feature = "diagnostics")]
struct Bound {
    key: ViewKey,
    ordering: u64,
    stored: Option<u64>,
}

/// Diagnostics: the unordered access views bound in one host list (its
/// number, [`HostList::id`]), whether an indirect execution of the title's
/// record was recorded into it, and the keys of the command in hand.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
struct Views {
    list: u64,
    bound: Vec<Bound>,
    indirect: bool,
    keys: Vec<ViewKey>,
    /// The buffers and textures the command in hand reads otherwise.
    uses: Vec<(ViewKey, crate::unordered::Use)>,
}

#[cfg(feature = "diagnostics")]
impl crate::host::Reuse for Views {
    fn reuse(&mut self) {
        self.list = 0;
        self.bound.reuse();
        self.indirect = false;
        self.keys.reuse();
        self.uses.reuse();
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires D3D12; two real shader-visible heaps, no title"]
fn every_rebound_stride_table_lives_until_the_list_is_released() {
    let list = crate::host::host().unwrap().new_list().unwrap();
    let heaps = [crate::descriptor::test_view_heap(), crate::descriptor::test_view_heap()];
    let mut state = Box::<State>::default();
    for heap in &heaps {
        state.set_heaps(&[std::ptr::from_ref(heap.as_ref()).cast()]);
        let host = heap.host().unwrap();
        assert_eq!(state.heap_buffers(&list), host.strides_gpu());
    }
    for heap in &heaps {
        assert!(list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    list.close();
    list.release();
    for heap in &heaps {
        assert!(!list.kept_for_test(heap.host().unwrap().strides_buffer().unwrap()));
    }
    let host_pointers: Vec<usize> = heaps
        .iter()
        .map(|heap| std::ptr::from_ref(heap.host().unwrap()) as usize)
        .collect();
    {
        let mut guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = guard.get_or_insert_with(Default::default);
        for &at in &host_pointers {
            picks.entry(at).or_insert_with(Picks::default);
        }
    }
    drop(heaps);
    let guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
    for &at in &host_pointers {
        assert!(
            !guard.as_ref().is_some_and(|picks| picks.contains_key(&at)),
            "a destroyed heap's picks must go"
        );
    }
}

/// What one title list has set, and what its host list was last given.
#[derive(Default)]
pub(crate) struct State {
    hud_radar_group: u8,
    pipeline: usize,
    /// View heap, sampler heap.
    heaps: [usize; 2],
    graphics: Vec<Root>,
    compute: Vec<Root>,
    vertex: [VertexView; 32],
    index: IndexView,
    /// Bound render target and depth resources, for their host states.
    targets: Vec<usize>,
    depth: usize,
    /// The bound targets as one number, for the zones of the card's time
    /// (`crate::cardzones::mark`): another set, another zone.
    targets_key: u64,
    /// What the bound depth view needs of its texture ([`depth_state`]):
    /// `DEPTH_WRITE` or `DEPTH_READ`.
    depth_state: u32,
    /// The host list's last uses of its textures (`HostList::uses_key`)
    /// and the depth view's use when the targets were last noted as used:
    /// while both are the same they are not noted again
    /// ([`State::targets_used`]). Dropped whenever the targets are set.
    targets_noted: Option<((u64, u64), u32)>,
    /// The title's primitive topology (the host's may differ).
    topology: u32,
    /// What the title set that goes straight onto the host list, kept for
    /// the host list that continues this one after a cut ([`State::replay`]):
    /// whether a topology was set, the render target and depth handles, the
    /// viewports, the scissors, the blend factor and the stencil reference.
    topology_set: bool,
    target_handles: Vec<u64>,
    depth_handle: u64,
    targets_set: bool,
    /// The views those handles named when the title set the targets: what
    /// the host list is given when the targets are set on it again
    /// ([`State::set_again`]), whatever the title wrote into the
    /// descriptors since.
    target_views: Vec<crate::descriptor::RtvRecord>,
    depth_view: Option<crate::descriptor::RtvRecord>,
    viewports: Vec<D3D12_VIEWPORT>,
    scissors: Vec<RECT>,
    /// Reused output for the HUD's projected scissors; avoids one Vec allocation per draw.
    hud_scissors: Vec<RECT>,
    blend: Option<[f32; 4]>,
    stencil: Option<u32>,
    depth_bounds: Option<[f32; 2]>,
    /// The quad sample mask the title set since it last set a pipeline
    /// ([`State::set_quad_mask`]); none: the pipeline's own sample mask on all
    /// four pixels of the quad. A host list that continues this one after a
    /// cut needs nothing of it: every draw picks its pipeline and sets the
    /// mask's dword ([`State::quad_pipeline`]).
    quad_mask: Option<u64>,
    /// What the mask does to a draw with the host pipeline at this address
    /// ([`State::quad_class`]), until the title sets a mask or a pipeline.
    quad_classed: Option<(usize, Quad)>,
    /// The pixels of the quad the draw being bound enables, for its pixel
    /// stage's dword (`larp_shader::emit::USER_QUAD_MASK`).
    quad_bits: u32,
    /// Diagnostics: a quad sample mask not all enabled was set and no draw has
    /// used it yet.
    #[cfg(feature = "diagnostics")]
    quad_unused: bool,
    /// Diagnostics: the unordered access views bound in the host list
    /// ([`State::note_views`]).
    #[cfg(feature = "diagnostics")]
    views: Views,
    /// What the host list has: pipeline, root signature, heaps.
    host_pipeline: usize,
    /// Graphics, compute.
    host_roots: [usize; 2],
    /// The root arguments the host list has under those root signatures.
    sent: Sent,
    host_heaps: [usize; 2],
    /// The host list ([`HostList::id`]) and the view heap's table (its GPU
    /// address) that [`State::heap_buffers`] and [`State::view_shifts`] last
    /// asked the list about: a bind of the same takes no lock of the list's.
    /// Cached `(list_id, heaps, gpu)` for `heap_buffers` ([0]) and `view_shifts` ([1]).
    heap_tables: [(u64, [usize; 2], u64); 2],
    /// The dynamic slots the list holds: title heap, first, count; given
    /// back when the list has run, is reset or released.
    dynamic: Vec<(usize, u32, u32)>,
    /// The host resources of the views made at single slots of the list's
    /// own that its tables' lists name (views not staged, unsigned twins):
    /// held until the list has run.
    held: Vec<HeldResource>,
    /// The state's place in the order of lists
    /// (`crate::descriptor::stage::Live`): live from its first bind of
    /// tables through lists until the list has run or is reset, so the
    /// staged slots its lists name stay what they show meanwhile, with
    /// nothing held for them.
    live: crate::descriptor::stage::Live,
    /// The staged slots the host list's tables named and made readable
    /// ([`Seen`]).
    seen: Seen,
    /// Root UAVs bound as one-view tables in this list: (title heap, title
    /// address; 0 for none, 0) → dynamic slot, and the host copy the slot
    /// shows: later draws of the list bring that one up to date, whatever
    /// copy the address would find by then (`shadow.rs` `tails`).
    root_uav_slots: crate::host::FastMap<(usize, u64, u64), RootSlot>,
    /// Graphics, compute: by root parameter, the view table the title bound
    /// there last, what describes it, and the list of a transient one
    /// ([`SlotTable`]).
    table_slots: [Vec<SlotTable>; 2],
    /// The lists of the title's persistent tables, by the table's index in
    /// its array (`crate::tablefill`): a persistent table is bound again
    /// at whatever slot with no fill, and its list stands while nothing
    /// wrote into it.
    persistent: crate::host::FastMap<u32, Box<Built>>,
    /// Recycled [`Built`] allocations for [`State::persistent`], capped so
    /// idle lists do not retain per-table scratch buffers indefinitely.
    built_pool: Vec<Box<Built>>,
    /// What stands in a list's place while [`State::stand`] has it: a list
    /// is taken out and put back by its pointer, at every bind of a table.
    lent: Option<Box<Built>>,
    /// Single dynamic slots the list took and has not used yet, and the
    /// title heap they are of.
    singles: (usize, Vec<u32>),
    /// The raw view of each scratch chunk that holds lists, by the title
    /// heap and the chunk's buffer: its dynamic slot; under chunk 0, the
    /// slot that reads zeros for null constant views
    /// ([`State::null_constants`]).
    list_views: crate::host::FastMap<(usize, usize), u32>,
    /// The views of the fed heap's bytes the list made at single slots of
    /// its own, by the record each was made from ([`ByteViews`],
    /// `LARP_BYTE_VIEWS_KEPT=1`).
    byte_views: ByteViews,
    /// The root views the binds before resolved, by root parameter
    /// ([`RootSame`], `LARP_ROOT_SAME=1`).
    root_same: RootSame,
    /// The list ran and its dynamic slots were given back.
    tables_gone: bool,
    /// The blocks the list handed out to the title (`list.rs`,
    /// `allocate_upload`) since its reset.
    upload_blocks: Vec<UploadBlock>,
    /// The host lists the recording was continued on (cuts at waits).
    part: u64,
    /// Vectors a bind fills and empties again ([`Scratch`]).
    scratch: Scratch,
    /// Host copies the list's draws found by address ([`Memo`]).
    memo: Memo,
    /// Where the host list's root SRVs of table constant views read ([`DirectMemo`]).
    direct: DirectMemo,
    /// What the host list's vertex buffers and its index buffer were recorded
    /// from ([`InputKey`]); none: the next draw that reads them records them.
    input_vertex: Option<InputKey>,
    input_index: Option<InputKey>,
    /// The host copies those recordings named (whether the index buffer's,
    /// the copy, the address and bytes asked): a draw that records nothing
    /// again still notes its use of each ([`crate::shadow::Shadow::used_by`]).
    input_copies: Vec<(bool, std::sync::Arc<crate::shadow::Shadow>, u64, u64)>,
    /// True only right after [`State::clear_for_recycle`], so [`State::reset`]
    /// on an untouched spare state can skip a redundant [`State::clear`].
    recycled_clean: bool,
}

/// What a recording of the vertex buffers or the index buffer on a host list
/// rests on, beside the title's own set calls (which empty the note): the
/// list and its refreshes ([`HostList::refresh_key`]: another host list has
/// nothing set, and after the list's refreshes were emptied each copy is
/// asked again), the count of changes and the frame the host copies were
/// found at (as [`Memo`] keeps its answers), and the pipeline's vertex slots
/// (0 for the index buffer).
type InputKey = ((u64, u64), u64, u64, u32);

/// The host resource of a view made at a single slot of a list's own
/// ([`State::held`]).
struct HeldResource(#[allow(dead_code)] ID3D12Resource);
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for HeldResource {}

/// The repeat check found a skipped push of `what` (at `at`, under the
/// note `note`) missing: counted, the first 16 said.
#[cfg(feature = "diagnostics")]
fn repeat_differs(what: &str, at: u64, note: u64) {
    use crate::descriptor::host::drawstat;
    drawstat::add(drawstat::REPEAT_DIFFERENT, 1);
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
        tracing::warn!(
            at = format_args!("{at:#x}"),
            note,
            "bind path check: {what} was skipped as a repeat but its list does not have it (the first 16 are said)"
        );
    }
}

/// Who asks the bind path for a host copy by address, for the counts
/// (`drawstat::FINDS` + this, but for the last).
#[derive(Clone, Copy)]
enum Asker {
    Vertex,
    Index,
    RootCbv,
    ViewBias,
    Constants,
    Indirect,
    /// A buffer view of a table, resolved by `buffer_copy` (one or two
    /// finds).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    TableView,
    /// Counted apart (`drawstat::FIND_ROOT_SRV`).
    RootSrv,
}

impl Asker {
    #[cfg(feature = "diagnostics")]
    fn words(self) -> &'static str {
        match self {
            Asker::Vertex => "a vertex buffer",
            Asker::Index => "an index buffer",
            Asker::RootCbv => "a root constant view",
            Asker::RootSrv => "a root shader resource view",
            Asker::ViewBias => "a root view's bias",
            Asker::Constants => "a table's constant view",
            Asker::Indirect => "indirect arguments or count",
            Asker::TableView => "a table's buffer view",
        }
    }
}

/// Slots of a [`Memo`].
const MEMO_SLOTS: usize = 64;

/// The host copies `crate::shadow::find` gave a list's draws, by (address,
/// length), one per slot by a hash of the two (a later answer takes the
/// slot); bytes of the fed heap are answered ahead of it ([`Memo::find`]). An answer stands while no change was told
/// (`crate::descriptor::stage::seq`: every change of what `find` answers
/// for an address is told, `crate::shadow`), in the frame it was given in.
/// Emptied when the count moves or the frame changes (at the next ask), and
/// when the list's tables are done or its state cleared: it holds copies no
/// longer than the list's own refreshes do, and never keeps a window of
/// memory outside buffers from being let go once its list has run
/// (`crate::shadow::let_go_idle` lets one go only when nothing else holds
/// it).
///
/// `C`: the copy (another only in the tests of the slots, which make no host
/// buffer).
struct Memo<C = crate::shadow::Shadow> {
    slots: Vec<Option<(u64, u64, std::sync::Arc<C>)>>,
    /// Slots that hold an answer.
    filled: usize,
    /// The count of changes and the frame the answers were given at.
    seq: u64,
    frame: u64,
}

impl<C> Default for Memo<C> {
    fn default() -> Self {
        Memo { slots: Vec::new(), filled: 0, seq: 0, frame: 0 }
    }
}

/// A copy [`Memo::find`] gives. Lent (`LARP_MEMO_LEND=1`,
/// `crate::perf_flags::memo_lend`): the memo's own hold of it, or the feed's
/// of the fed heap's one copy, with no count taken on the copy: the fed
/// heap's copy answers every constant view and root view in the heap on
/// every recording thread, and a count taken and given back at each ask is
/// one line of memory all of them write (as `crate::shadow::Found` says of
/// the table's answers). Counted: the copy counted on itself, as every
/// answer was before. What outlives the ask takes its own count
/// ([`Lent::shared`]).
enum Lent<'a, C = crate::shadow::Shadow> {
    Kept(&'a std::sync::Arc<C>),
    Counted(std::sync::Arc<C>),
}

impl<C> std::ops::Deref for Lent<'_, C> {
    type Target = std::sync::Arc<C>;

    fn deref(&self) -> &std::sync::Arc<C> {
        match self {
            Lent::Kept(copy) => copy,
            Lent::Counted(copy) => copy,
        }
    }
}

impl<C> Lent<'_, C> {
    /// The copy, counted on itself.
    fn shared(self) -> std::sync::Arc<C> {
        match self {
            Lent::Kept(copy) => std::sync::Arc::clone(copy),
            Lent::Counted(copy) => copy,
        }
    }
}

impl<C> Memo<C> {
    fn clear(&mut self) {
        if self.filled > 0 {
            self.slots.iter_mut().for_each(|s| *s = None);
            self.filled = 0;
        }
    }

    /// The slot of (`address`, `len`) under the count of changes `seq` in
    /// frame `frame`, and whether it holds that ask's answer. A count or a
    /// frame other than the answers were given at empties every slot first:
    /// no answer is given past a change told or into another frame.
    fn slot(&mut self, address: u64, len: u64, seq: u64, frame: u64) -> (usize, bool) {
        if seq != self.seq || frame != self.frame {
            self.clear();
            self.seq = seq;
            self.frame = frame;
        }
        if self.slots.is_empty() {
            self.slots.resize_with(MEMO_SLOTS, || None);
        }
        let h = (address ^ address >> 17 ^ len.rotate_left(29)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let i = (h >> 58) as usize % MEMO_SLOTS;
        let holds = matches!(&self.slots[i], Some((a, l, _)) if *a == address && *l == len);
        (i, holds)
    }

    /// Slot `i` takes the answer `copy` of (`address`, `len`).
    fn keep(&mut self, i: usize, address: u64, len: u64, copy: std::sync::Arc<C>) {
        if self.slots[i].is_none() {
            self.filled += 1;
        }
        self.slots[i] = Some((address, len, copy));
    }

    /// The answer slot `i` holds: lent (`lend`), or counted on itself.
    fn given(&self, i: usize, lend: bool) -> Option<Lent<'_, C>> {
        let (_, _, copy) = self.slots.get(i)?.as_ref()?;
        Some(if lend { Lent::Kept(copy) } else { Lent::Counted(copy.clone()) })
    }
}

impl Memo {
    /// The copy `crate::shadow::find(address, len)` gives now: kept, or
    /// found and kept ([`Lent`]).
    #[track_caller]
    fn find(&mut self, address: u64, len: u64, asker: Asker) -> Option<Lent<'_>> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        #[cfg(not(feature = "diagnostics"))]
        let _ = asker;
        let lend = crate::perf_flags::memo_lend();
        // Bytes of the fed heap: its one copy, which every title buffer in
        // the heap answers with and no change replaces
        // (`crate::descriptor::host::fed_bytes`): no lookup, nothing kept.
        if let Some(fed) = crate::heapfeed::copy_holding(address, len) {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_FED, 1);
                let stamp = crate::descriptor::stage::seq();
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the fed heap",
                    address,
                    len,
                    stamp,
                    None,
                    Some((fed, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            // (The feed holds it for the run: `crate::heapfeed::copy_holding`.)
            return Some(if lend { Lent::Kept(fed) } else { Lent::Counted(fed.clone()) });
        }
        // Before the find: a change it does not see moves the count after.
        let seq = crate::descriptor::stage::seq();
        let frame = crate::frame::current();
        let (i, holds) = self.slot(address, len, seq, frame);
        if holds {
            #[cfg(feature = "diagnostics")]
            if let Some((_, _, shadow)) = &self.slots[i] {
                drawstat::add(drawstat::RESOLVED_MEMO, 1);
                let fresh = crate::shadow::find(address, len);
                resolved_check::compare(
                    asker.words(),
                    "the draw state's memo",
                    address,
                    len,
                    self.seq,
                    None,
                    Some((shadow, address, len)),
                    fresh.as_ref().map(|f| (f, address, len)),
                );
            }
            let given = self.given(i, lend)?;
            given.used_again();
            return Some(given);
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(
            match asker {
                Asker::RootSrv => drawstat::FIND_ROOT_SRV,
                asker => drawstat::FINDS + asker as usize,
            },
            1,
        );
        let found = crate::shadow::find(address, len)?;
        if !lend {
            // (As before the switch: the slot's count and the answer's.)
            self.keep(i, address, len, found.clone());
            return Some(Lent::Counted(found));
        }
        self.keep(i, address, len, found);
        self.given(i, true)
    }
}

#[cfg(test)]
mod memo_tests {
    use super::{Lent, MEMO_SLOTS, Memo, counted_together};
    use std::sync::Arc;

    /// A changed buffer (a change told: the count moves) or another frame
    /// empties the memo: no answer given before is given again.
    #[test]
    fn a_change_told_or_another_frame_leaves_no_answer() {
        let mut memo: Memo<u32> = Memo::default();
        let (i, holds) = memo.slot(0x1000, 64, 7, 3);
        assert!(!holds);
        memo.keep(i, 0x1000, 64, Arc::new(1));
        assert_eq!(memo.slot(0x1000, 64, 7, 3), (i, true));
        // Control: the same key under the same counts is answered.
        assert_eq!(memo.given(i, true).map(|c| **c), Some(1));
        // A change told.
        let (i, holds) = memo.slot(0x1000, 64, 8, 3);
        assert!(!holds, "an answer from before a change told was given");
        assert!(memo.given(i, true).is_none());
        memo.keep(i, 0x1000, 64, Arc::new(2));
        assert_eq!(memo.given(i, true).map(|c| **c), Some(2));
        // Another frame.
        let (i, holds) = memo.slot(0x1000, 64, 8, 4);
        assert!(!holds, "an answer of the frame before was given");
        assert!(memo.given(i, false).is_none());
        assert_eq!(memo.filled, 0);
    }

    /// An answer is its own key's alone: another address or length in the
    /// same slot is not answered with it, and takes the slot.
    #[test]
    fn a_slot_answers_only_its_own_address_and_length() {
        let mut memo: Memo<u32> = Memo::default();
        let (i, _) = memo.slot(0x2000, 16, 1, 1);
        memo.keep(i, 0x2000, 16, Arc::new(5));
        let mut same_slot = 0;
        for k in 1..4096u64 {
            for (address, len) in [(0x2000 + k * 16, 16), (0x2000, 16 + k)] {
                let (j, holds) = memo.slot(address, len, 1, 1);
                assert!(j < MEMO_SLOTS);
                assert!(!holds, "{address:#x}+{len} was answered with another key's copy");
                same_slot += u32::from(j == i);
            }
        }
        // (The test met the case it is for.)
        assert!(same_slot > 0, "no other key fell into the slot");
        let (j, _) = memo.slot(0x9000, 8, 1, 1);
        memo.keep(j, 0x9000, 8, Arc::new(6));
        assert_eq!(memo.slot(0x9000, 8, 1, 1), (j, true));
        assert_eq!(memo.filled, if j == i { 1 } else { 2 });
    }

    /// Lent, an answer takes no count on the copy; counted, one, given back
    /// when the answer goes; what outlives the ask counts for itself.
    #[test]
    fn a_lent_answer_takes_no_count_and_a_counted_one_does() {
        let mut memo: Memo<u32> = Memo::default();
        let copy = Arc::new(9);
        let (i, _) = memo.slot(0x3000, 4, 1, 1);
        memo.keep(i, 0x3000, 4, copy.clone());
        assert_eq!(Arc::strong_count(&copy), 2);
        {
            let lent = memo.given(i, true).expect("kept");
            assert!(matches!(lent, Lent::Kept(_)));
            assert!(Arc::ptr_eq(&*lent, &copy));
            assert_eq!(Arc::strong_count(&copy), 2, "a lent answer took a count");
            let own = lent.shared();
            assert_eq!(Arc::strong_count(&copy), 3);
            drop(own);
        }
        {
            let counted = memo.given(i, false).expect("kept");
            assert!(matches!(counted, Lent::Counted(_)));
            assert!(Arc::ptr_eq(&*counted, &copy));
            assert_eq!(Arc::strong_count(&copy), 3);
            let own = counted.shared();
            assert_eq!(Arc::strong_count(&copy), 3, "a counted answer was counted twice");
            drop(own);
        }
        assert_eq!(Arc::strong_count(&copy), 2);
        memo.clear();
        assert_eq!(Arc::strong_count(&copy), 1, "an emptied memo held its copy");
    }

    /// The threads' counts reach the total whole: every `together` calls add
    /// `together`, none in between.
    #[test]
    fn counts_added_together_lose_none() {
        let (mut held, mut total) = (0u64, 0u64);
        for call in 1..=1000u64 {
            match counted_together(held, 256) {
                Some(n) => {
                    assert_eq!(n, 256);
                    total += n;
                    held = 0;
                }
                None => held += 1,
            }
            assert_eq!(total + held, call);
        }
        assert_eq!(total, 768);
        // Control: one at a time adds each call.
        assert_eq!(counted_together(0, 1), Some(1));
    }
}

/// Diagnostics builds: every kept answer
/// used is compared with the one found now; differences counted, the first
/// few said.
#[cfg(feature = "diagnostics")]
mod resolved_check {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use crate::descriptor::host::drawstat;
    use crate::shadow::Shadow;

    /// A kept answer (`kept`: copy, address, bytes) against the one found
    /// now (`fresh`), for `asker`, kept by `cache` with the count of
    /// changes at `stamp`: a memo's (`range` none: any change since empties
    /// it), or a staged view's, the count up to which no change told met
    /// its `range`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compare(
        asker: &str,
        cache: &str,
        address: u64,
        len: u64,
        stamp: u64,
        range: Option<(u64, u64)>,
        kept: Option<(&Arc<Shadow>, u64, u64)>,
        fresh: Option<(&Arc<Shadow>, u64, u64)>,
    ) {
        drawstat::add(drawstat::CHECK_COMPARED, 1);
        let same = match (kept, fresh) {
            (Some(k), Some(f)) => Arc::ptr_eq(k.0, f.0) && k.1 == f.1 && k.2 == f.2,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        // A change told since the stamp that could account for it: the
        // kept answer may be one a change on another thread replaced
        // meanwhile. None: a change of the answer was not told (the
        // premise of the kept answers).
        let now = crate::descriptor::stage::seq();
        let told = match range {
            Some(range) => crate::descriptor::stage::met_since(stamp, range),
            None => now != stamp,
        };
        drawstat::add(if told { drawstat::CHECK_DIFFERENT_TOLD } else { drawstat::CHECK_DIFFERENT }, 1);
        static SAID: AtomicU64 = AtomicU64::new(0);
        if SAID.fetch_add(1, Relaxed) < 16 {
            let copy = |c: Option<(&Arc<Shadow>, u64, u64)>| match c {
                Some((s, a, l)) => {
                    let (start, bytes) = s.span();
                    format!("copy {} of {start:#x}+{bytes:#x} ({}), read {a:#x}+{l:#x}", s.id(), s.placement())
                }
                None => "none".into(),
            };
            tracing::warn!(
                address = format_args!("{address:#x}"),
                len,
                stamp,
                now,
                told,
                "bind path check: {cache} kept for {asker} another host copy than a find gives now: kept {}, found {} \
                 (the first 16 are said)",
                copy(kept),
                copy(fresh),
            );
        }
    }
}

/// The temporaries of a bind, kept with the list's state so that a bind
/// allocates none (a run's profile: heap allocation 6% of the recording
/// threads' samples). Each is emptied where it is filled; what one holds
/// between binds is never read.
#[derive(Default)]
struct Scratch {
    /// A stage's user-data dwords ([`State::bind`]).
    values: Vec<u32>,
    /// The tables' user-data dwords of a stage that reads its tables
    /// through lists, by root parameter ([`State::table_lists`]).
    made: Vec<(u8, u32)>,
    /// [`State::memory_ready`]: the root views' addresses and the root
    /// constants.
    addresses: Vec<u64>,
    constants: Vec<u32>,
    /// [`State::set_targets`]: the host's render target views.
    rtvs: Vec<D3D12_CPU_DESCRIPTOR_HANDLE>,
    /// [`State::table_lists`]: the words of the stage's own lists, where
    /// the stage reads each table's list, and the entries one table
    /// selects.
    words: Vec<u32>,
    starts: Vec<Placed>,
    selected: Vec<u32>,
    /// [`State::direct_bound`]: where the stage being bound reads its tables' constant
    /// views through root constant buffers below them, by root slot.
    direct: Vec<(u8, Option<u64>)>,
}

impl Scratch {
    fn clear(&mut self) {
        use crate::host::Reuse;
        let Scratch { values, made, addresses, constants, rtvs, words, starts, selected, direct } = self;
        direct.reuse();
        values.reuse();
        made.reuse();
        addresses.reuse();
        constants.reuse();
        rtvs.reuse();
        words.reuse();
        starts.reuse();
        selected.reuse();
    }
}

/// Memory the list handed out for the CPU to write and the GPU to read at
/// the same address, the list's until its reset: ours, from our heap, not
/// title memory. A root view bound inside it shows the block's bytes as
/// they are when the list is submitted, in the host list's upload memory;
/// no copy of title memory is made for it.
struct UploadBlock {
    start: u64,
    len: u64,
    /// The block's bytes in the host list's upload memory: the buffer, the
    /// offset there and the host GPU address. Made at the first bind, and
    /// again after a cut (the part before keeps its own memory).
    copy: Option<(ID3D12Resource, u64, u64)>,
}

/// Root views bound inside a list's upload block, and their bytes, since
/// the last report.
#[cfg(feature = "diagnostics")]
static UPLOAD_VIEWS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

impl Drop for State {
    fn drop(&mut self) {
        for &(heap, first, n) in &self.dynamic {
            crate::descriptor::release_dynamic(heap, first, n);
        }
    }
}

thread_local! {
    /// Why the last indirect execution on this thread was dropped after its
    /// pipeline was found (release builds; diagnostics count them instead).
    /// Taken by the drop warning in `crate::list`.
    pub(crate) static INDIRECT_WHY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

impl State {
    /// The title pipeline set on this list, for log lines about it.
    pub(crate) fn pipeline_this(&self) -> This {
        self.pipeline as This
    }

    /// The list's submission has run (submissions are waited for): the
    /// dynamic slots its lists and root views took, and what those slots
    /// show, are given back, not kept until the title resets the list.
    /// shortcut: a list the title runs a second time without a reset then
    /// reads slots others may have taken (logged once).
    pub(crate) fn tables_done(&mut self) {
        self.mark_used();
        self.memo.clear();
        self.input_vertex = None;
        self.input_index = None;
        self.input_copies.clear();
        // The staged slots its lists named may be given back.
        self.live.end();
        if self.tables_gone && self.dynamic.is_empty() {
            return;
        }
        if self.tables_gone {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                tracing::warn!("descriptor tables: a list ran again after they were given back")
            });
        }
        for (heap, first, n) in self.dynamic.drain(..) {
            crate::descriptor::release_dynamic(heap, first, n);
        }
        self.held.clear();
        self.root_uav_slots.clear();
        // The lists name the slots given back: built again at their next
        // bind (the tables stay described).
        self.table_slots.iter_mut().flatten().for_each(|s| s.built.reuse());
        for (_, mut b) in self.persistent.drain() {
            b.reuse();
            if self.built_pool.len() < BUILT_POOL_MOST {
                self.built_pool.push(b);
            }
        }
        crate::host::Reuse::reuse(&mut self.persistent);
        self.singles.1.clear();
        self.list_views.clear();
        // (Their slots were given back above.)
        self.byte_views.clear();
        self.root_same.clear();
        self.tables_gone = true;
    }
}

/// A table slot index. `tablefill::INDEX` is the complete index field in
/// an entry, so the byte-slot lists need no wider integer.
type TableSlot = u16;
const _: () = assert!(crate::tablefill::INDEX <= TableSlot::MAX as u32);

/// A view table's list of host view slots ([`State::table_lists`]): a word
/// per slot of the table, the slot its entry's record names
/// ([`State::list_entry`]) for an entry its layout names and the null slot
/// for one it does not (the title does not write such a slot: it holds the
/// page's earlier bytes). Built once at the first draw or dispatch
/// that reads the table, from its description (`crate::tablefill`): a
/// transient table is not written after its fill, so a later bind finds
/// the list where it lies and reads nothing of the table.
///
/// The list stands in the part of the title's list it was built in
/// ([`State::replay`]), in the host list it was built for (its words lie in
/// that list's scratch memory and name the slots it holds), while the state
/// is live as it was then ([`State::live`]: the staged slots it names stay
/// what they show), for the view heap it names slots
/// of, and for a persistent table while nothing wrote into the table
/// (`crate::tablefill::writes`); otherwise it is built again.
///
/// The list's words are the table's: every stage that reads the table reads
/// them (or its own copy of them with some entries replaced,
/// [`State::stage_lists`]). Making an entry's memory readable is the
/// reading stage's work, done for the entries that stage names or selects
/// and no others (a table holds views its stages do not all read, and a
/// view with no steady answer is made readable at every use); an entry
/// named by its bytes' place has the list's read of the fed heap noted at
/// the build, whoever reads it ([`bytes_word`]). So each entry keeps whether that work is
/// owed ([`OWED`]): not done yet, or done with no steady answer (`readable`:
/// unordered access through a copy whose writes do not stay, a view the
/// title placed, a depth texture, unordered access to a texture), and how
/// long the work done stands ([`Lasts`], at [`LASTS_SHIFT`]). A bind does
/// it for the owed entries its stage reads, through the entry's view with
/// nothing taken ([`State::read_entry`]), and reads nothing else; with no
/// entry owed (`owed`), it reads no entry at all. Which those are it finds
/// without a look at the table's other entries: the owed entries are bits
/// by slot (`owing`), and so are the entries a stage names
/// (`TablePlan::named_bits`).
///
/// What undoes that work is an event of the host list, told by the counts
/// the state keeps: the list's bits of buffer views or of texture views
/// emptied ([`Seen`]), after which the work of the entries that lasts
/// until then ([`Lasts::Counts`]) is owed again; a write lock on a buffer
/// object opened, after which the work of the entries of buffer objects'
/// copies is ([`Lasts::Opening`]); and a staged view's slot that may have
/// moved (`stage::moved`), after which the entries are taken again by the
/// function that built them. An entry whose copy's card buffer is the
/// layer's ([`Lasts::List`]) owes nothing more while the list stands: the
/// host list holds the copy, which is all it needs of it.
///
/// A transient table is filled anew for nearly every draw, and most of a
/// fill's records are those of the fill before at the same root slot (the
/// title's flush fills a table whole when one of its slots was bound). So
/// where the list of the fill before would stand but for the new fill, the
/// new list is built from it ([`State::stand`]): an entry whose record's
/// 32 bytes are the ones its word was found from keeps its word, its owed
/// work and how long that lasts, exactly as in a list that stands. The
/// others are found as a build finds them; so is a constant view whose
/// place holds bytes taken when it was made (a copy on the card, scratch
/// memory): only constants the card reads in place are carried, since a
/// fill is at another point of the list than the fill before. A single
/// slot of the list's own is taken again for the same record, as at a walk
/// again. A list no word of which changed keeps its place too.
#[derive(Default)]
struct Built {
    /// It holds a list.
    made: bool,
    /// Where it stands: the part of the title's list, the host list
    /// ([`HostList::id`]), the state's serial in the order of lists
    /// ([`State::live`]), the view heap (`heap_key`), the persistent
    /// table's writes (else 0).
    part: u64,
    list: u64,
    live: u64,
    heap: usize,
    writes: u64,
    /// The counts its entries' words and work stand under.
    counts: Counts,
    /// The table's size in slots.
    count: u32,
    /// The entries its layout names, each its index in the table, its class
    /// (`crate::tablefill::CLASS_SHIFT`), how long its work done stands
    /// ([`Lasts`], at [`LASTS_SHIFT`]), whether its work is owed again at
    /// its next use ([`OWED`]) and what its word is ([`Own`], at
    /// [`OWN_SHIFT`]).
    entries: Vec<u32>,
    /// How many of `entries` are [`OWED`], and which, a bit by the entry's
    /// slot of the table.
    owed: u32,
    owing: Vec<u64>,
    /// By slot of the table, its entry's place in `entries` plus one (0: the
    /// layout names none there).
    at: Vec<u16>,
    /// The list: a word per slot, at least one.
    words: Vec<u32>,
    /// What stands before it in scratch memory ([`list_lead`]): how early each view its words
    /// name begins ([`Lead`]), kept with the words.
    lead: Lead,
    /// The slots whose word names bytes of the fed heap by their place
    /// ([`bytes_word`]): a stage whose program takes one as a slot alone
    /// reads a view of them at it, in a list of its own
    /// ([`State::stage_lists`]).
    bytes: Vec<TableSlot>,
    /// Where its words lie: the scratch chunk (its buffer, as a number) and
    /// the byte offset there.
    chunk: usize,
    offset: u64,
    /// A transient table's, for a build from the list of the fill before
    /// at this root slot ([`State::stand`]): whether a list stood here when
    /// the fill now bound was bound ([`State::set_table`]), the layout the
    /// list was built from, and by entry the 32 bytes of the record its
    /// word was found from (none past the heap's end).
    prior: bool,
    layout: u64,
    records: Vec<Option<[u64; 4]>>,
    /// The entries and the bytes' slots of the list before, while a build
    /// reads them (kept for their room).
    before: Vec<u32>,
    before_bytes: Vec<TableSlot>,
    /// During the bind that built the list from the list before: the
    /// entries the build found anew, a bit by the entry's slot of the table
    /// (their work was done by the build; the carried ones' is owed work).
    found: Vec<u64>,
}

/// The dwords before each table's list in scratch memory (`larp_shader::emit::LIST_LEAD`), or 0
/// where no program reads a list through a root constant buffer
/// (`larp_shader::emit::rooted_lists`): lists then lie as they did.
fn list_lead() -> usize {
    static LEAD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *LEAD.get_or_init(|| if larp_shader::emit::rooted_lists() { larp_shader::emit::LIST_LEAD as usize } else { 0 })
}

/// How early the raw views a list names begin, as its program reads it from what stands before
/// the list (`larp_shader::emit::LIST_LEAD`): two bits an entry, in steps of 4 bytes, for the
/// first entries. (The rest read the view heap's table of them.)
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Lead([u32; larp_shader::emit::LIST_LEAD as usize]);

impl Lead {
    /// Entry `k` names a view that begins `shift` bytes early (0, 4, 8 or 12).
    fn set(&mut self, k: usize, shift: u32) {
        if let Some(word) = self.0.get_mut(k / 16) {
            let at = 2 * (k % 16);
            *word = *word & !(3 << at) | (shift / 4 & 3) << at;
        }
    }
}

/// Every entry's shift stands where the translated programs read it
/// (`emit::lower`'s `rooted_shift`), is another's nowhere, and can be set again; past the lead's
/// entries nothing is written.
#[test]
fn a_lists_lead_holds_each_entrys_shift() {
    let entries = larp_shader::emit::LIST_LEAD as usize * 16;
    let shift = |lead: &Lead, k: usize| {
        let (all, bit) = (lead.0[k / 16], 2 * (k as u32 % 16));
        (if bit < 2 { all << (2 - bit) } else { all >> (bit - 2) }) & 12
    };
    let of = |k: usize| (k as u32 * 7 % 4) * 4;
    let mut lead = Lead::default();
    (0..entries).for_each(|k| lead.set(k, of(k)));
    lead.set(entries, 12);
    assert!((0..entries).all(|k| shift(&lead, k) == of(k)), "{lead:?}");
    // One entry's view made anew.
    lead.set(17, 12);
    lead.set(17, 4);
    assert!((0..entries).all(|k| shift(&lead, k) == if k == 17 { 4 } else { of(k) }), "{lead:?}");
}

/// The counts a list's entries were walked under ([`Built`]):
/// `stage::moved`, and [`Seen`]'s of the bits of buffer views, of texture
/// views and of buffer objects' views emptied.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    moved: u64,
    buffers: u64,
    textures: u64,
    objects: u64,
}

/// The entries of a table a stage reads: those it names (`TablePlan::named`,
/// by entry, and as bits) and those a bind selects beside them (by a root
/// constant, or moved halves through), in order.
#[derive(Clone, Copy)]
struct Reads<'a> {
    named: &'a [Option<ResourceType>],
    bits: &'a [u64],
    picks: &'a [u32],
}

impl Reads<'_> {
    fn names(&self, k: u32) -> bool {
        self.named.get(k as usize).is_some_and(Option::is_some)
    }

    fn has(&self, k: u32) -> bool {
        self.names(k) || self.picks.binary_search(&k).is_ok()
    }
}

/// The view table a root parameter has, as the title last bound it there:
/// its address, what describes it, and its list if it is a transient table
/// (a persistent table's is the state's, [`State::persistent`]).
#[derive(Default)]
struct SlotTable {
    table: u64,
    described: Described,
    built: Box<Built>,
}

/// Max capacity kept per vector inside a [`Built`] across list resets.
const BUILT_KEEP_BYTES: usize = 4 << 10;
/// Max recycled [`Built`] boxes kept per idle [`State`].
const BUILT_POOL_MOST: usize = 8;

fn reuse_built_vec<T>(v: &mut Vec<T>) {
    if v.capacity().saturating_mul(std::mem::size_of::<T>()) > BUILT_KEEP_BYTES {
        *v = Vec::new();
    } else {
        v.clear();
    }
}

impl Built {
    /// Empties the built list and drops oversized per-vector capacities so
    /// idle command lists do not retain megabytes of descriptor-table scratch.
    fn reuse(&mut self) {
        self.made = false;
        self.prior = false;
        self.owed = 0;
        reuse_built_vec(&mut self.entries);
        reuse_built_vec(&mut self.owing);
        reuse_built_vec(&mut self.at);
        reuse_built_vec(&mut self.words);
        reuse_built_vec(&mut self.bytes);
        reuse_built_vec(&mut self.records);
        reuse_built_vec(&mut self.before);
        reuse_built_vec(&mut self.before_bytes);
        reuse_built_vec(&mut self.found);
    }
}

impl SlotTable {
    fn forget(&mut self) {
        self.table = 0;
        self.described = Described::None;
        self.built.reuse();
    }
}

/// What an entry's word in a list is, for a walk again of the list
/// ([`State::list_entry`]): a staged view's slot or the null slot, found
/// again at every walk; or the list's own, which stands: a single slot
/// with a view of the entry's record made in it, a single slot with the
/// null view made for a view staging refused, the place of a constant
/// view's constants or of a view's bytes ([`bytes_word`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Own {
    None = 0,
    View = 1,
    Refused = 2,
    Place = 3,
}

const OWN_SHIFT: u32 = 30;
/// In an entry of [`Built::entries`]: making its memory readable is owed at
/// its next read by a stage ([`Built`]).
const OWED: u32 = 1 << 29;
/// In an entry of [`Built::entries`]: where its [`Lasts`] is (two bits).
const LASTS_SHIFT: u32 = 27;

/// How long the work of making an entry's memory readable stands in its
/// list ([`Built`], [`Seen`]): until the list's bits of the view's kind are
/// emptied (a mirrored copy, a texture); until a write
/// lock on a buffer object opens (a buffer object's copy, whose read under
/// an open lock the list must note, `crate::bufobj::opened`); while the
/// list stands (a copy whose card buffer is the layer's, held by the list;
/// a constant view's place; the null slot).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Lasts {
    Counts = 0,
    Opening = 1,
    List = 2,
}

impl Lasts {
    fn of(entry: u32) -> Lasts {
        match entry >> LASTS_SHIFT & 3 {
            1 => Lasts::Opening,
            2 => Lasts::List,
            _ => Lasts::Counts,
        }
    }
}

impl Own {
    fn of(entry: u32) -> Own {
        match entry >> OWN_SHIFT {
            1 => Own::View,
            2 => Own::Refused,
            3 => Own::Place,
            _ => Own::None,
        }
    }
}

/// An entry of a list ([`State::list_entry`]): its word, whether its
/// memory's work is owed again at its next use, how long the work done
/// stands, and what the word is.
struct Entry {
    word: u32,
    owed: bool,
    lasts: Lasts,
    own: Own,
}

/// Where a table's list is, for [`State::built_mut`]: in the root slot,
/// or the state's for a persistent table.
#[derive(Clone, Copy)]
enum At {
    Slot(u8),
    Persistent(u32),
}

/// Where a stage's bind reads a table's list ([`State::table_lists`]): the
/// root parameter, the list's words (the table's, or the stage's own: the
/// table's with unsigned twins in place, or longer than the table), and
/// where they lie.
struct Placed {
    slot: u8,
    source: Source,
    len: usize,
    chunk: usize,
    offset: u64,
}

#[derive(Clone, Copy)]
enum Source {
    Table(At),
    /// From this word of `Scratch::words` on.
    Own(usize),
}

/// The staged slots (`crate::descriptor::stage::numbered`) a draw state's
/// tables named in its host list, a bit each: named (the state's lists
/// named the slot since it was made live, [`State::live`]), and made
/// readable with nothing left to do at a later use in the list
/// ([`Steady`]). A slot named is the same view, of the same copy, while the
/// state stays live, so the bits are emptied when it is made live again (a
/// new serial); the made-readable bits also at another host list (a
/// reset, a cut). Within the list: the bits of a copy whose card buffer is
/// the layer's (`owned_read`, `owned_write`) stand, as the list holds the
/// copy; those of a buffer object's copy (`object_read`) are emptied when
/// a write lock on an object has opened since (`crate::bufobj::opened`,
/// looked at before a bind's first entry); those of the other buffer
/// views when the list's refreshes are emptied (a title copy,
/// `HostList::refresh_key`); the textures' when a texture of the list goes
/// from another use to one that writes it (`HostList::texture_writes`).
#[derive(Default)]
struct Seen {
    /// The state's serial in the order of lists the bits stand under.
    live: u64,
    list: u64,
    refresh: u64,
    textures: u64,
    /// `crate::bufobj::opened` as last looked at.
    opened: u64,
    named: Bits,
    /// Buffer views ready for a read, for unordered access; texture views
    /// ready for a read.
    read: Bits,
    write: Bits,
    texture: Bits,
    /// Buffer views of a copy whose card buffer is the layer's, held by the
    /// list: ready for a read, for any use (the fed heap's, whose shader
    /// writes stay in it).
    owned_read: Bits,
    owned_write: Bits,
    /// Buffer views of a buffer object's copy ready for a read.
    object_read: Bits,
    /// How often the buffer views' bits (`read`, `write`), the texture
    /// views' (`texture`) and the buffer objects' (`object_read`) were
    /// emptied, each with `named` too: while one stands, every bit of its
    /// kind set since stays set ([`Counts`]).
    buffers_emptied: u64,
    textures_emptied: u64,
    objects_emptied: u64,
}

/// What a later use of a view made readable needs in the same list
/// (`readable`'s answer): nothing until the list's refreshes are emptied, for
/// a read ([`Steady::Read`]) or any use ([`Steady::Any`]: a view of
/// nothing); nothing while the
/// list stands, for a read or (`writes`: the fed heap's) any use
/// ([`Steady::Held`]: a copy whose card buffer is the layer's, which the
/// list holds); nothing until a write lock on a buffer object opens, for a
/// read ([`Steady::Object`]); nothing until a texture of the list is
/// written, for a read ([`Steady::Texture`]).
#[derive(Clone, Copy)]
enum Steady {
    Read,
    Any,
    Held { writes: bool },
    Object,
    Texture,
}

impl Steady {
    fn lasts(self) -> Lasts {
        match self {
            Steady::Read | Steady::Any | Steady::Texture => Lasts::Counts,
            Steady::Held { .. } => Lasts::List,
            Steady::Object => Lasts::Opening,
        }
    }
}

impl Seen {
    fn clear(&mut self) {
        (self.live, self.list, self.refresh, self.textures) = (0, 0, 0, 0);
        self.named.clear();
        self.empty_list_bits();
    }

    /// Every made-readable bit, at another host list or serial.
    fn empty_list_bits(&mut self) {
        self.read.clear();
        self.write.clear();
        self.texture.clear();
        self.owned_read.clear();
        self.owned_write.clear();
        self.object_read.clear();
        self.buffers_emptied += 1;
        self.textures_emptied += 1;
        self.objects_emptied += 1;
    }

    /// Before a bind of `list`'s tables, the state live with serial `live`.
    fn begin(&mut self, list: &HostList, live: u64) {
        if self.live != live {
            self.clear();
            self.live = live;
        }
        let id = list.id();
        if self.list != id {
            self.list = id;
            self.empty_list_bits();
            self.refresh = list.refresh_key().1;
            self.textures = list.texture_writes();
        }
    }

    /// Whether slot `n`'s view was made readable for a use of `kind` in
    /// `list`, with nothing left to do now, and how long that stands;
    /// `texture`: it views a texture.
    fn ready(&mut self, list: &HostList, n: usize, kind: ResourceType, texture: bool) -> Option<Lasts> {
        if texture {
            (kind == ResourceType::Srv && {
                self.textures_now(list);
                self.texture.test(n)
            })
            .then_some(Lasts::Counts)
        } else if kind == ResourceType::Uav {
            if self.owned_write.test(n) {
                return Some(Lasts::List);
            }
            self.refreshes_now(list);
            self.write.test(n).then_some(Lasts::Counts)
        } else {
            if self.owned_read.test(n) {
                return Some(Lasts::List);
            }
            if self.object_read.test(n) {
                return Some(Lasts::Opening);
            }
            self.refreshes_now(list);
            self.read.test(n).then_some(Lasts::Counts)
        }
    }

    /// Slot `n`'s view was made readable in `list`, `steady` so.
    fn made_ready(&mut self, list: &HostList, n: usize, steady: Steady) {
        match steady {
            Steady::Held { writes } => {
                self.owned_read.set(n);
                if writes {
                    self.owned_write.set(n);
                }
            }
            Steady::Object => self.object_read.set(n),
            Steady::Read | Steady::Any => {
                self.refreshes_now(list);
                self.read.set(n);
                if matches!(steady, Steady::Any) {
                    // (A view of nothing is a texture view to `quick` too.)
                    self.textures_now(list);
                    self.write.set(n);
                    self.texture.set(n);
                }
            }
            Steady::Texture => {
                self.textures_now(list);
                self.texture.set(n);
            }
        }
    }

    fn refreshes_now(&mut self, list: &HostList) {
        let epoch = list.refresh_key().1;
        if epoch != self.refresh {
            self.refresh = epoch;
            self.read.clear();
            self.write.clear();
            self.buffers_emptied += 1;
        }
    }

    fn textures_now(&mut self, list: &HostList) {
        let writes = list.texture_writes();
        if writes != self.textures {
            self.textures = writes;
            self.texture.clear();
            self.textures_emptied += 1;
        }
    }

    /// Before a bind's first entry (and only then: an ask of a buffer
    /// object's copy at that bind saw every lock this count includes).
    fn objects_now(&mut self) {
        let opened = crate::bufobj::opened();
        if opened != self.opened {
            self.opened = opened;
            self.object_read.clear();
            self.objects_emptied += 1;
        }
    }
}

/// A staged entry of a list, for the report's counts (diagnostics builds):
/// its slot answered by the kept views' table, by the slot its record
/// carried, by the fallback (the binding thread's views of per-frame
/// memory, the views of placed memory kept by address), made now; the
/// list's first sight of the slot, a later one.
#[derive(Clone, Copy)]
enum Sight {
    Table,
    Carried,
    Fallback,
    Made,
    First,
    Repeat,
}

#[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
fn count_view(sight: Sight) {
    #[cfg(feature = "diagnostics")]
    crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::SIGHTS + sight as usize, 1);
}

/// Bits by number, grown as set; emptied by the words set since.
#[derive(Default)]
struct Bits {
    words: Vec<u64>,
    set: Vec<u32>,
}

impl Bits {
    fn test(&self, n: usize) -> bool {
        self.words.get(n / 64).is_some_and(|w| w & 1 << (n % 64) != 0)
    }

    fn set(&mut self, n: usize) {
        let at = n / 64;
        if at >= self.words.len() {
            self.words.resize(at + 1, 0);
        }
        if self.words[at] == 0 {
            self.set.push(at as u32);
        }
        self.words[at] |= 1 << (n % 64);
    }

    fn clear(&mut self) {
        for at in self.set.drain(..) {
            self.words[at as usize] = 0;
        }
    }
}

/// Where a list's views of records' bytes stand ([`ByteViews`]): the view
/// heap their slots are of, the host list ([`HostList::id`]: another after
/// a reset), the state's serial in the order of lists ([`State::live`]) and
/// the part of the title's list ([`State::replay`]), as a table's list
/// stands ([`Built`]).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct ByteViewsUnder {
    heap: usize,
    list: u64,
    live: u64,
    part: u64,
}

/// The views a list made at single slots of its own of bytes of the fed
/// heap a record carries ([`State::view_entry`]: an entry named by its
/// bytes' place, for a stage whose program takes the entry as a slot
/// alone), by the record they were made from: its two words, the view's
/// number and its generation (`crate::descriptor::Record`). A bind of such
/// a stage made every such view anew, at a new slot, though the list had
/// made the same view of the same record at a slot it still holds (2,300 to
/// 2,800 makings a frame in heavy windows).
///
/// Why a slot made before shows what a making now would: a record's two
/// words name one view for good (a view recorded anew has another
/// generation; one that ended gives no view, asked before this); the bytes
/// are the fed heap's, whose one copy no change replaces
/// (`crate::heapfeed::copy_holding`), so the host view is a view of the
/// same bytes of the same buffer; and the slot is the list's own, written
/// by nothing else until its slots are given back (`State::tables_done`,
/// which empties this), while the list holds what it shows (`State::held`).
/// An answer is given only where it was put ([`ByteViewsUnder`]): anything
/// else empties them all first.
#[derive(Default)]
struct ByteViews {
    under: ByteViewsUnder,
    made: crate::host::FastMap<u64, u32>,
}

impl ByteViews {
    /// The key of record `r`, if it carries bytes of the fed heap
    /// (`crate::descriptor::stage::carried_bytes`); none for any other
    /// record: its view is made as before. `r` must be the record the view
    /// to keep was read from, from the same read of the slot
    /// (`crate::descriptor::view_with_record`): never the slot read again.
    fn key(r: &crate::descriptor::Record) -> Option<u64> {
        crate::descriptor::stage::carried_bytes(r)?;
        Some(Self::key_of(r.i, r.generation))
    }

    /// A record's two words as one: its generation above its view's number
    /// (as `crate::descriptor::host::HostHeap::make_from` keys a slot's making).
    fn key_of(i: u32, generation: u32) -> u64 {
        u64::from(generation) << 32 | u64::from(i)
    }

    /// The slot made of record `key` where the answers stand `under`.
    fn get(&mut self, under: ByteViewsUnder, key: u64) -> Option<u32> {
        if self.under != under {
            self.made.clear();
            self.under = under;
            return None;
        }
        self.made.get(&key).copied()
    }

    /// Slot `index` was made of record `key`, `under`.
    fn put(&mut self, under: ByteViewsUnder, key: u64, index: u32) {
        if self.under != under {
            self.made.clear();
            self.under = under;
        }
        self.made.insert(key, index);
    }

    fn clear(&mut self) {
        self.made.clear();
        self.under = ByteViewsUnder::default();
    }

    fn reuse(&mut self) {
        use crate::host::Reuse;
        self.made.reuse();
        self.under = ByteViewsUnder::default();
    }
}

#[cfg(test)]
mod byte_views_tests {
    use super::{ByteViews, ByteViewsUnder};

    const UNDER: ByteViewsUnder = ByteViewsUnder { heap: 0x1000, list: 7, live: 3, part: 1 };

    /// The key of view `i` at `generation`.
    fn k(i: u32, generation: u32) -> u64 {
        ByteViews::key_of(i, generation)
    }

    /// A record the list made a view of is answered with that slot; another
    /// record, or the same view's number recorded anew (another
    /// generation), is not.
    #[test]
    fn only_the_record_a_view_was_made_from_is_answered() {
        let mut views = ByteViews::default();
        assert_eq!(views.get(UNDER, k(5, 1)), None);
        views.put(UNDER, k(5, 1), 900);
        // Control: the answer is given at all.
        assert_eq!(views.get(UNDER, k(5, 1)), Some(900));
        assert_eq!(views.get(UNDER, k(5, 2)), None, "a record written anew was answered with the old view's slot");
        assert_eq!(views.get(UNDER, k(6, 1)), None);
        views.put(UNDER, k(5, 2), 901);
        assert_eq!(views.get(UNDER, k(5, 2)), Some(901));
        assert_eq!(views.get(UNDER, k(5, 1)), Some(900));
    }

    /// Another view heap, a list reset (its new number), a state made live
    /// again or another part of the title's list: no slot from before is
    /// answered, there or back where it was put.
    #[test]
    fn nothing_is_answered_where_it_was_not_put() {
        let others = [
            ByteViewsUnder { heap: 0x2000, ..UNDER },
            ByteViewsUnder { list: 8, ..UNDER },
            ByteViewsUnder { live: 4, ..UNDER },
            ByteViewsUnder { part: 2, ..UNDER },
        ];
        for other in others {
            let mut views = ByteViews::default();
            views.put(UNDER, k(5, 1), 900);
            assert_eq!(views.get(UNDER, k(5, 1)), Some(900));
            assert_eq!(views.get(other, k(5, 1)), None, "{other:?}");
            // (And not after going back: the slots may have been given back between.)
            assert_eq!(views.get(UNDER, k(5, 1)), None, "{other:?}");
        }
        // A put elsewhere empties what was put before.
        let mut views = ByteViews::default();
        views.put(UNDER, k(5, 1), 900);
        views.put(others[1], k(6, 1), 10);
        assert_eq!(views.get(others[1], k(5, 1)), None);
        assert_eq!(views.get(others[1], k(6, 1)), Some(10));
    }

    /// The title writes the slot again between the making of a view and a
    /// later look at the slot: the view is kept under the record it was
    /// read from, never under what the slot holds afterwards, so the record
    /// written since is not answered with the old view's slot.
    #[test]
    fn a_record_changed_after_the_view_was_read_is_not_kept_under_the_new_record() {
        use crate::descriptor::stage::bytes_record_for_test;
        // What one read of the slot gave: the view's record.
        let read = bytes_record_for_test(5, 1, 0x4000_0000, 64);
        // What the slot holds a moment later: the title wrote it again.
        let rewritten = bytes_record_for_test(5, 2, 0x4000_0400, 64);
        let (key, later) = (ByteViews::key(&read).expect("carries bytes"), ByteViews::key(&rewritten).expect("carries bytes"));
        assert_ne!(key, later);
        let mut views = ByteViews::default();
        // The slot made from the view of `read` is kept by `read`'s key.
        views.put(UNDER, key, 900);
        // Control: the record it was made from is answered.
        assert_eq!(views.get(UNDER, key), Some(900));
        assert_eq!(views.get(UNDER, later), None, "the record written since was answered with the old view's slot");
        // A record that carries no bytes of the heap (its words are not the
        // carried form) has no key: its view is never kept.
        let plain = crate::descriptor::Record { i: 5, generation: 1, carried: [0; 5] };
        assert_eq!(ByteViews::key(&plain), None);
        let broken = crate::descriptor::Record { carried: [read.carried[0], read.carried[1], read.carried[2], read.carried[3], read.carried[4] ^ 2], ..read };
        assert_eq!(ByteViews::key(&broken), None, "a record whose carried words do not check has a key");
    }

    /// The list's slots given back (`State::tables_done`) or its state
    /// cleared: nothing is answered, even for a list not live with number 0.
    #[test]
    fn slots_given_back_leave_no_answer() {
        let mut views = ByteViews::default();
        views.put(UNDER, k(5, 1), 900);
        views.clear();
        assert_eq!(views.get(UNDER, k(5, 1)), None);
        views.put(UNDER, k(5, 1), 901);
        views.reuse();
        assert_eq!(views.get(UNDER, k(5, 1)), None);
        // What an emptied one stands under holds nothing either.
        assert_eq!(views.get(ByteViewsUnder::default(), k(5, 1)), None);
    }
}

/// What a root view's resolved address rests on beside its word
/// ([`RootSame`]). A bind may take the answer of the bind before only while
/// all of it is as it was when that answer was resolved (read before the
/// resolving, as [`Memo`] reads its count: a change the resolving did not
/// see moves it after):
/// - `list`, the host list's number and its count of refreshes emptied
///   (`HostList::refresh_key`): in another list, after a reset or a cut, or
///   after a title copy emptied the refreshes, the copy must be asked of
///   the list again (held, its refresh queued);
/// - `seq`, the count of changes of what `crate::shadow::find` answers
///   (`stage::seq`): a copy let go or replaced has another address;
/// - `frame`: the memo's answers are a frame's, and a window's use is noted
///   by the frame;
/// - `opened`, the count of write locks opened on buffer objects
///   (`crate::bufobj::opened`): a list's read of an object's copy under a
///   lock opened since must be noted again (`Shadow::owned_use`);
/// - `part`, the part of the title's list (`State::replay`): an upload
///   block's bytes are placed anew for each part;
/// - `blocks`, the upload blocks the list handed out: a new one may hold
///   the address.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct RootUnder {
    list: (u64, u64),
    seq: u64,
    frame: u64,
    opened: u64,
    part: u64,
    blocks: usize,
}

/// A root view as a stage reads it: the title's word (address and the
/// engine's size) at root slot `slot`, as a shader resource view (`srv`,
/// `biased`: bound from the 16 bytes below) or a constant buffer view.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct RootWord {
    srv: bool,
    biased: bool,
    slot: u8,
    address: u64,
    size: u64,
}

/// The host address each root parameter's view was resolved to at the bind
/// before, by bind point (graphics, compute) and host root parameter, with
/// the word it was resolved from and what it rests on (`LARP_ROOT_SAME=1`).
/// The title binds its root views anew at every draw, most of them with the
/// word of the draw before: 30,199 of 55,421 a frame were resolved (the
/// memo, the copy's refresh asked of the list) only to be found equal to
/// what the list had. An equal word under an equal [`RootUnder`]
/// resolves to the same address, and what its resolving asks of the list
/// the list has already: the refresh of the same range since its refreshes
/// were last emptied, the hold of the same copy, the use under the same
/// locks. Only an address in the copy itself or in an upload block is kept
/// (`root_view`'s flag): zeros, a copy on the card and scratch memory are
/// each bind's own. The argument is still given to [`Sent`], which sends it
/// unless the list has it.
#[derive(Default)]
struct RootSame {
    kept: [Vec<Option<(RootUnder, RootWord, u64)>>; 2],
}

impl RootSame {
    /// The address `word` at `param` was resolved to, if the bind before
    /// resolved that very word there under `under`.
    fn get(&self, compute: bool, param: u32, under: RootUnder, word: RootWord) -> Option<u64> {
        match self.kept[usize::from(compute)].get(param as usize)? {
            Some((u, w, gpu)) if *u == under && *w == word => Some(*gpu),
            _ => None,
        }
    }

    /// `word` at `param` was resolved to `gpu` under `under`.
    fn put(&mut self, compute: bool, param: u32, under: RootUnder, word: RootWord, gpu: u64) {
        let kept = &mut self.kept[usize::from(compute)];
        if kept.len() <= param as usize {
            kept.resize(param as usize + 1, None);
        }
        kept[param as usize] = Some((under, word, gpu));
    }

    fn clear(&mut self) {
        self.kept.iter_mut().for_each(Vec::clear);
    }
}

#[cfg(test)]
mod root_same_tests {
    use super::{RootSame, RootUnder, RootWord};

    const UNDER: RootUnder = RootUnder { list: (7, 2), seq: 100, frame: 50, opened: 9, part: 1, blocks: 0 };
    const WORD: RootWord = RootWord { srv: false, biased: false, slot: 3, address: 0x4000_1000, size: 256 };

    fn kept() -> RootSame {
        let mut same = RootSame::default();
        same.put(false, 5, UNDER, WORD, 0xAB00);
        same
    }

    /// Control: the same word under the same counts is answered.
    #[test]
    fn the_word_of_the_bind_before_is_answered() {
        assert_eq!(kept().get(false, 5, UNDER, WORD), Some(0xAB00));
    }

    /// The unsafe cases: an equal word whose answer rests on something that
    /// changed is resolved again. Each field alone.
    #[test]
    fn an_equal_word_is_resolved_again_when_what_it_rests_on_changed() {
        let changed = [
            ("another host list or a reset", RootUnder { list: (8, 2), ..UNDER }),
            ("the list's refreshes emptied (a title copy)", RootUnder { list: (7, 3), ..UNDER }),
            ("a host copy let go or replaced", RootUnder { seq: 101, ..UNDER }),
            ("another frame", RootUnder { frame: 51, ..UNDER }),
            ("a write lock opened on a buffer object", RootUnder { opened: 10, ..UNDER }),
            ("another part of the title's list", RootUnder { part: 2, ..UNDER }),
            ("an upload block handed out", RootUnder { blocks: 1, ..UNDER }),
        ];
        for (what, under) in changed {
            assert_ne!(under, UNDER);
            assert_eq!(kept().get(false, 5, under, WORD), None, "answered from the bind before after: {what}");
        }
    }

    /// Another word (a changed buffer address, size, slot or kind of view)
    /// is never answered with the word before's address, nor another
    /// parameter or bind point.
    #[test]
    fn another_word_parameter_or_bind_point_is_not_answered() {
        let words = [
            RootWord { address: 0x4000_1100, ..WORD },
            RootWord { size: 512, ..WORD },
            RootWord { slot: 4, ..WORD },
            RootWord { srv: true, ..WORD },
            RootWord { srv: true, biased: true, ..WORD },
        ];
        for word in words {
            assert_eq!(kept().get(false, 5, UNDER, word), None, "{word:?}");
        }
        assert_eq!(kept().get(false, 4, UNDER, WORD), None);
        assert_eq!(kept().get(false, 6, UNDER, WORD), None);
        assert_eq!(kept().get(true, 5, UNDER, WORD), None);
    }

    /// A later resolution takes the parameter's place; emptied, nothing is
    /// answered.
    #[test]
    fn the_last_resolution_stands_and_clearing_leaves_none() {
        let mut same = kept();
        let moved = RootUnder { seq: 101, ..UNDER };
        same.put(false, 5, moved, WORD, 0xCD00);
        assert_eq!(same.get(false, 5, moved, WORD), Some(0xCD00));
        assert_eq!(same.get(false, 5, UNDER, WORD), None, "an answer from before a change came back");
        same.clear();
        assert_eq!(same.get(false, 5, moved, WORD), None);
    }
}

/// Single dynamic slots a list takes at a time (`State::single`).
const SINGLES_AT_ONCE: u32 = 16;

/// The most entries a table's list has: a selected entry past it (an index
/// from a root constant) is not written.
const LIST_MOST: u32 = 1 << 14;

/// How many of the entries of `table`, a handle that lies in `heap`
/// ([`crate::descriptor::Heap::index`]), lie in the heap: the first so
/// many. Entry k, at `table` + 32·k, is at or past the heap's start as
/// `table` is, so it lies in the heap exactly when it is below the heap's
/// end ([`crate::descriptor::Heap::end`]): when k < ceil((end − table) / 32).
/// Found once for a table, so that no entry's test divides; past these, an
/// entry has no record (`State::list_entry` names the null slot).
fn entries_in(heap: &crate::descriptor::Heap, table: u64) -> u32 {
    u32::try_from(heap.end().saturating_sub(table).div_ceil(32)).unwrap_or(u32::MAX)
}

/// A table's constant view of `size` bytes at `address` inside a piece
/// (`crate::pieces`), not on 256 bytes of its buffer: where no program was
/// declared to write the piece, its bytes are its system copy's, read into
/// the list's scratch memory now, and the view reads them there. A piece's
/// system copy is final while the piece lives (a placed buffer's from its
/// place to its release; a vertex copy is not filled again after a bind).
/// None where a program was declared to write it (the card's bytes are not
/// the system copy's) or with no scratch memory: the copy on the card is
/// kept.
fn piece_constants(list: &HostList, address: u64, size: u32) -> Option<Constants> {
    let Some(from) = crate::pieces::readable_unwritten(address, u64::from(size), crate::pieces::Reader::Constants) else {
        crate::host::CARD_CONSTANTS[10].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    let Some((buffer, offset, _, to)) = list.scratch_view(u64::from(size)) else {
        crate::host::CARD_CONSTANTS[11].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    // SAFETY: `size` bytes of the list's scratch memory, which it holds
    // until its reset.
    let into = unsafe { std::slice::from_raw_parts_mut(to, size as usize) };
    if !crate::host::read_title(from as *const u8, into) {
        return None;
    }
    Some(Constants::Copied(buffer.to_owned(), offset))
}

/// Where a draw reads the constants of a table's constant view
/// ([`table_constants`]).
enum Constants {
    /// In the heap view (`HostHeap::heap_view`), at this offset in units of
    /// 16 bytes: the card reads the fed heap's bytes where they are.
    InHeap(u32),
    /// At this byte of a buffer of the host's, on 256 bytes with room for
    /// the view: a raw view is made of them at a slot of the list's own.
    /// `true`: the bytes are on the card (a host copy), which title memory
    /// may not have yet; `false`: filled on the CPU.
    At(ID3D12Resource, u64, bool),
    /// A point-in-list snapshot (`HostList::card_constants_at` or
    /// [`piece_constants`]): a later point of the list may write the memory
    /// and read other bytes, so [`DirectMemo`] never caches it.
    Copied(ID3D12Resource, u64),
}

/// Counts a table's constant view read where it is in the heap view
/// (`crate::host::CONSTANTS_IN_PLACE`, the frame-rate line's). With
/// `LARP_MEMO_LEND=1` each thread counts for itself and adds to the total
/// [`IN_PLACE_TOGETHER`] at a time (the line is short of what the threads
/// still hold, under that many each): the count is taken at every such view
/// of every bind on every recording thread, one line of memory all of them
/// wrote.
fn constants_in_place() {
    if !crate::perf_flags::memo_lend() {
        crate::host::CONSTANTS_IN_PLACE.fetch_add(1, Ordering::Relaxed);
        return;
    }
    thread_local! {
        static MINE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    MINE.with(|mine| {
        if let Some(total) = counted_together(mine.get(), IN_PLACE_TOGETHER) {
            mine.set(0);
            crate::host::CONSTANTS_IN_PLACE.fetch_add(total, Ordering::Relaxed);
        } else {
            mine.set(mine.get() + 1);
        }
    });
}

/// Counts a thread adds to a shared total at a time ([`constants_in_place`]).
const IN_PLACE_TOGETHER: u64 = 256;

/// One more count on a thread that holds `held` of them: the counts to add
/// to the shared total now (`together` of them, the thread then holding
/// none), or none while it holds fewer. No count is lost: every `together`
/// calls add `together`.
fn counted_together(held: u64, together: u64) -> Option<u64> {
    (held + 1 >= together).then_some(held + 1)
}

/// Where a table's constant view of `size` bytes at `address` reads its
/// constants for a draw of `list`: in the heap view of `host`, the title's
/// graphics heap fed in the card's memory; the copy on the card where
/// flights write them; the host copy of memory the GPU owns (inside a
/// piece, off 256 bytes: the list's scratch memory, filled now from the
/// piece's system copy); else the list's scratch memory, filled
/// when it is submitted (none without scratch memory).
fn table_constants(
    list: &HostList,
    host: &crate::descriptor::host::HostHeap,
    memo: &mut Memo,
    address: u64,
    size: u32,
) -> Option<Constants> {
    #[cfg(feature = "diagnostics")]
    use crate::descriptor::host::drawstat;
    // Fed in the card's memory (`crate::heapfeed`): read where it is, at its
    // offset in the heap view. Its bytes are complete before the list is
    // closed (announced before, and the list's submission goes behind their
    // copies). The ask for its refresh moves no bytes: the submission reads
    // it as the list's read of that memory.
    if crate::heapfeed::holds(address, u64::from(size))
        && let Some(shadow) = memo.find(address, u64::from(size), Asker::Constants)
        && shadow.fed()
    {
        if let Some(units) = host.heap_view(address, size) {
            shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
            constants_in_place();
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_OFF_256, u64::from(!address.is_multiple_of(256)));
            return Some(Constants::InHeap(units));
        }
        // No heap view: on 256 bytes with the view's room, bound in the card
        // buffer where it is, as a root view is; else filled from title
        // memory below.
        if shadow.room(address) >= u64::from(size).next_multiple_of(256)
            && let Some(offset) = shadow.offset_in(address).filter(|at| at.is_multiple_of(256))
        {
            shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
            return Some(Constants::At(shadow.buffer.clone(), offset, true));
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::CONSTANTS_NOT_VIEWED, 1);
    }
    // Memory whose bytes are in a buffer on the card (what flights' shaders
    // write, or memory the GPU owns): read there. On 256 bytes with the
    // view's room they are read where they are, as the console reads them
    // and as a root view is (`root_view`): the title's barriers order the
    // read behind the write. Elsewhere the bytes are copied on the card
    // into the list's constants buffer, a copy between two transitions
    // behind a wait for every earlier store; or, inside a piece no program
    // writes, read on the CPU from its system copy.
    let on_card = |shadow: &std::sync::Arc<crate::shadow::Shadow>, which: usize| {
        shadow.refresh(list, address, u64::from(size), Ask::sized(Who::TableCbv, u64::from(size)));
        let gpu = shadow.gpu(address);
        let reason = if !gpu.is_multiple_of(256) {
            if address.is_multiple_of(256) {
                crate::host::CARD_CONSTANTS[7].fetch_add(1, Ordering::Relaxed);
            }
            // Inside a piece: its system copy's bytes, read on the CPU with
            // no copy on the card where no program writes the piece
            // ([`piece_constants`]).
            if shadow.pieces_buffer() {
                crate::host::CARD_CONSTANTS[8].fetch_add(1, Ordering::Relaxed);
                if let Some(at) = piece_constants(list, address, size) {
                    crate::host::CARD_CONSTANTS[9].fetch_add(1, Ordering::Relaxed);
                    return Some(at);
                }
            }
            crate::host::CARD_CONSTANTS[which + 1].fetch_add(1, Ordering::Relaxed);
            "not on 256 bytes of the host buffer"
        } else if shadow.room(address) < u64::from(size).next_multiple_of(256) {
            crate::host::CARD_CONSTANTS[which + 2].fetch_add(1, Ordering::Relaxed);
            "no room for the view in the host buffer"
        } else if let Some(offset) = shadow.offset_in(address).filter(|at| at.is_multiple_of(256)) {
            crate::host::CARD_CONSTANTS[which].fetch_add(1, Ordering::Relaxed);
            return Some(Constants::At(shadow.buffer.clone(), offset, true));
        } else {
            "not on 256 bytes of the host buffer's own bytes"
        };
        // The first copies in each 64 KiB of title memory, named: what the
        // title keeps there says what would let the view be bound.
        static NAMED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        let (start, len) = shadow.span();
        let mut named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        if named.len() < 32 && !named.contains(&(address >> 16)) {
            named.push(address >> 16);
            tracing::debug!(
                "constant view: copied on the card ({reason}): title {address:#x}, {size} bytes, {:#x} bytes into \
                 the copy of {start:#x}+{len:#x}",
                address - start,
            );
        }
        drop(named);
        list.card_constants_at(shadow, address, u64::from(size)).map(|(buffer, at)| Constants::Copied(buffer, at))
    };
    if crate::host::constants_late()
        && crate::host::flights_write(address as usize, address as usize + size as usize)
        && let Some(shadow) = memo.find(address, u64::from(size), Asker::Constants)
        && !shadow.writes_stay()
        && crate::host::flights_write_only(&shadow, address as usize, address as usize + size as usize)
        && let Some(at) = on_card(&*shadow, 0)
    {
        return Some(at);
    }
    if (crate::regions::owned(address as usize, size as usize) || crate::pieces::holds(address, u64::from(size)))
        && let Some(shadow) = memo.find(address, u64::from(size), Asker::Constants)
        && shadow.owned()
        && let Some(at) = on_card(&*shadow, 3)
    {
        return Some(at);
    }
    if crate::regions::touches_owned(address as usize, size as usize) {
        crate::regions::refused(crate::regions::Refused::Constants, address as usize, size as usize);
    }
    let (buffer, offset, _, to) = list.scratch_view(u64::from(size))?;
    list.defer_fill(to, address as *const u8, size as usize, crate::host::StepFrom::FillTable);
    #[cfg(feature = "diagnostics")]
    drawstat::add(drawstat::CONSTANTS_FILLED, 1);
    Some(Constants::At(buffer.to_owned(), offset, false))
}

/// Diagnostics: the hash of the program of `pipeline` translated as `t`.
#[cfg(feature = "diagnostics")]
fn program_of(pipeline: usize, t: &crate::pipeline::Translated) -> String {
    crate::pipeline::host_pipeline(pipeline as This)
        .and_then(|p| p.stages.iter().find(|s| std::ptr::eq(s.translated(), t)))
        .map_or_else(|| "?".to_owned(), |s| s.shader.hash.to_string())
}

/// Draws recorded on the host GPU so far, from the lists closed so far
/// ([`ListDrawCounts`]).
static DRAWN: AtomicU64 = AtomicU64::new(0);

/// Draws run on the host so far.
pub(crate) fn drawn() -> u64 {
    DRAWN.load(Ordering::Relaxed)
}

/// One list's draws, dispatches and drops since its last close, added into
/// the totals ([`drawn`], [`dispatched`], [`take_dropped`]) when it closes.
/// Totals bumped on every draw would be one cache line that every recording
/// thread pulls back and forth; a list's own counts sit on a line of their
/// own that only its recording thread writes.
///
/// A D3D12 list is not free-threaded: one thread records it at a time, and
/// whatever hands it to another thread orders the two. So a bump is a load
/// and a store, not a locked add: no two bumps of one list overlap.
///
/// What a reader of the totals sees: a list's counts at its first reading
/// after the list's close, none before. A list is closed before it is
/// submitted, so at a present the totals hold every list submitted for that
/// frame. A reader on a timer (the frame line, the profiler's plots) can
/// read while a list is still being recorded and then counts it one reading
/// later. No count is lost or counted twice: sums over readings are exact.
#[repr(align(64))]
pub(crate) struct ListDrawCounts {
    drawn: AtomicU64,
    dispatched: AtomicU64,
    dropped: AtomicU64,
}

impl ListDrawCounts {
    pub(crate) const fn new() -> Self {
        Self { drawn: AtomicU64::new(0), dispatched: AtomicU64::new(0), dropped: AtomicU64::new(0) }
    }

    /// Bumps a counter only the list's recording thread writes.
    #[inline]
    fn bump(counter: &AtomicU64) {
        counter.store(counter.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    }

    /// A draw (or mesh dispatch) run on the host.
    #[inline]
    pub(crate) fn drew(&self) {
        Self::bump(&self.drawn);
    }

    /// A dispatch run on the host.
    #[inline]
    pub(crate) fn dispatched(&self) {
        Self::bump(&self.dispatched);
    }

    /// A draw, mesh dispatch or dispatch recorded but not run on the host.
    #[inline]
    pub(crate) fn dropped(&self) {
        Self::bump(&self.dropped);
    }

    /// The counts since the last take (drawn, dispatched, dropped), zeroed.
    fn take(&self) -> [u64; 3] {
        [&self.drawn, &self.dispatched, &self.dropped].map(|c| c.swap(0, Ordering::Relaxed))
    }

    /// Adds the counts into `totals` (drawn, dispatched, dropped) and zeroes them.
    fn flush_into(&self, totals: [&AtomicU64; 3]) {
        for (total, n) in totals.into_iter().zip(self.take()) {
            if n != 0 {
                total.fetch_add(n, Ordering::Relaxed);
            }
        }
    }

    /// Adds the counts into the totals and zeroes them: at the list's close,
    /// on the thread that closes it, and when the list is dropped.
    pub(crate) fn flush(&self) {
        self.flush_into([&DRAWN, &DISPATCHED, &DROPPED]);
    }
}

impl Drop for ListDrawCounts {
    /// A list dropped with counts not yet flushed (never closed since its
    /// last draws) still has them in the totals.
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod list_draw_counts_tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::ListDrawCounts;

    fn totals() -> [AtomicU64; 3] {
        [const { AtomicU64::new(0) }; 3]
    }

    fn read(t: &[AtomicU64; 3]) -> [u64; 3] {
        t.each_ref().map(|c| c.load(Ordering::Relaxed))
    }

    #[test]
    fn list_draws_reach_the_total_at_close() {
        let t = totals();
        let list = ListDrawCounts::new();
        for _ in 0..5 {
            list.drew();
        }
        for _ in 0..3 {
            list.dispatched();
        }
        list.dropped();
        list.dropped();
        // Nothing reaches the totals before the close.
        assert_eq!(read(&t), [0, 0, 0]);
        list.flush_into(t.each_ref());
        assert_eq!(read(&t), [5, 3, 2], "drawn, dispatched, dropped after the first close");
        // A second close with nothing new adds nothing; a reused list adds
        // only what it recorded since.
        list.flush_into(t.each_ref());
        assert_eq!(read(&t), [5, 3, 2], "a close with no new draws adds nothing");
        list.drew();
        list.flush_into(t.each_ref());
        assert_eq!(read(&t), [6, 3, 2], "only the draws since the last close are added");
    }

    #[test]
    fn lists_closed_on_many_threads_sum_to_every_draw() {
        const THREADS: u64 = 8;
        const DRAWS: u64 = 10_000;
        let t = totals();
        std::thread::scope(|s| {
            for _ in 0..THREADS {
                s.spawn(|| {
                    let list = ListDrawCounts::new();
                    for i in 0..DRAWS {
                        list.drew();
                        if i % 10 == 0 {
                            list.dropped();
                        }
                    }
                    list.flush_into(t.each_ref());
                });
            }
        });
        assert_eq!(read(&t), [THREADS * DRAWS, 0, THREADS * DRAWS / 10]);
    }

    /// Shared total bumped by every thread per draw against a per-list count
    /// flushed once at close. Run:
    /// `cargo test --release -p larp-gpu list_draw_counts_throughput -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run with --release --ignored --nocapture"]
    fn list_draw_counts_throughput() {
        use std::hint::black_box;
        use std::time::Instant;
        const THREADS: usize = 8;
        const DRAWS: u64 = 20_000_000;
        let shared = AtomicU64::new(0);
        let start = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..THREADS {
                s.spawn(|| {
                    for _ in 0..DRAWS {
                        black_box(&shared).fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
        let shared_ms = start.elapsed().as_secs_f64() * 1e3;
        assert_eq!(shared.load(Ordering::Relaxed), THREADS as u64 * DRAWS);

        let t = totals();
        let start = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..THREADS {
                s.spawn(|| {
                    let list = ListDrawCounts::new();
                    for _ in 0..DRAWS {
                        black_box(&list).drew();
                    }
                    list.flush_into(t.each_ref());
                });
            }
        });
        let list_ms = start.elapsed().as_secs_f64() * 1e3;
        assert_eq!(read(&t)[0], THREADS as u64 * DRAWS);
        let per = |ms: f64| ms * 1e6 / (THREADS as f64 * DRAWS as f64);
        println!(
            "{THREADS} threads x {DRAWS} draws: shared atomic {shared_ms:.1} ms ({:.2} ns/draw), \
             per-list counts {list_ms:.1} ms ({:.2} ns/draw), {:.1}x",
            per(shared_ms),
            per(list_ms),
            shared_ms / list_ms
        );
    }
}

/// The draws traced since the last present (diagnostics builds, with
/// debug logging for this module): logged when the frame comes out black.
#[cfg(feature = "diagnostics")]
static FRAME: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The draws traced since the last call.
#[cfg(feature = "diagnostics")]
pub(crate) fn take_frame() -> Vec<String> {
    std::mem::take(&mut *FRAME.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Draws, mesh dispatches and dispatches recorded but not run on the host
/// (no host pipeline) since the last call.
pub(crate) fn take_dropped() -> u64 {
    DROPPED.swap(0, Ordering::Relaxed)
}

/// Draws and dispatches dropped since the last [`take_dropped`].
pub(crate) fn dropped_now() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}
/// A root SRV's dynamic slot in a list, and the host copy it shows.
type RootSlot = (u32, Option<std::sync::Arc<crate::shadow::Shadow>>);

/// Buffer views of the heap whose slot showed another host buffer than
/// the copy the pass brought up to date for them, since the start
/// (diagnostics; for the memory line). It stays 0 while the pass and the
/// slots agree.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_VIEWS_ELSEWHERE: AtomicU64 = AtomicU64::new(0);
/// Draws that recorded their vertex buffers or index buffer on the host
/// list, and draws that found both as recorded ([`State::input_buffers`]).
#[cfg(feature = "diagnostics")]
static INPUT_SETS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The diagnostics report's line of [`INPUT_SETS`].
#[cfg(feature = "diagnostics")]
pub(crate) fn input_report(frames: f64) {
    let n = |k: usize| INPUT_SETS[k].swap(0, Ordering::Relaxed) as f64 / frames;
    tracing::debug!(
        "vertex and index buffers per frame: draws that recorded them on their host list {:.0}, draws that found them as \
         recorded {:.0}",
        n(0),
        n(1)
    );
    tracing::debug!(
        "draws and dispatches with a count of 0, not recorded (LARP_SKIP_EMPTY) per frame: {:.1}",
        EMPTY_SKIPPED.swap(0, Ordering::Relaxed) as f64 / frames
    );
}
/// Passes over the view heap's buffer views for shaders that pick them by
/// index ([`State::heap_buffers`]), and the microseconds they took.
pub(crate) static HEAP_BUFFER_PASSES: AtomicU64 = AtomicU64::new(0);
/// Passes over every slot said at info in a run ([`State::heap_buffers`]).
const WHOLE_PASSES_SAID: u64 = 200;
/// A pass this long says where its time went ([`State::heap_buffers`]).
const LONG_PASS: std::time::Duration = std::time::Duration::from_millis(15);

/// The calling thread's own time at a moment, for a long pass's line
/// ([`State::heap_buffers`]): its user and kernel time (the system counts
/// them in steps of its tick, 15.6 ms or less), its cycles
/// (`QueryThreadCycleTime`: exact) and the clock's (`rdtsc`). A pass whose
/// thread ran all of its time did the work itself (kernel time: pages
/// touched first, copies made); one that ran a small share of it waited,
/// at a lock or for a processor.
#[derive(Clone, Copy, Default)]
pub(crate) struct PassClock {
    user_us: u64,
    kernel_us: u64,
    cycles: u64,
    clock: u64,
}

impl PassClock {
    pub(crate) fn now() -> PassClock {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryThreadCycleTime(thread: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
        }
        // (As `crate::copystat`'s, which only diagnostics builds have.)
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let mut cycles = 0u64;
        // SAFETY: our own thread and valid out pointers.
        unsafe {
            GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user);
            // (The calling thread's pseudo handle, -2.)
            QueryThreadCycleTime(-2isize as *mut core::ffi::c_void, &mut cycles);
        }
        let micros = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) / 10;
        let (user_us, kernel_us) = (micros(user), micros(kernel));
        // SAFETY: reads the time-stamp counter.
        let clock = unsafe { core::arch::x86_64::_rdtsc() };
        PassClock { user_us, kernel_us, cycles, clock }
    }

    /// What passed since `self`.
    pub(crate) fn since(self) -> PassClock {
        Self::now().less(self)
    }

    fn less(self, before: PassClock) -> PassClock {
        PassClock {
            user_us: self.user_us.saturating_sub(before.user_us),
            kernel_us: self.kernel_us.saturating_sub(before.kernel_us),
            cycles: self.cycles.saturating_sub(before.cycles),
            clock: self.clock.saturating_sub(before.clock),
        }
    }

    /// Of a difference: the share of the clock's time the thread ran, 0 to
    /// 1 (0 with no time passed).
    pub(crate) fn share(self) -> f64 {
        if self.clock == 0 { 0.0 } else { (self.cycles as f64 / self.clock as f64).min(1.0) }
    }
}

#[cfg(test)]
mod pass_clock_tests {
    use super::PassClock;

    #[test]
    fn a_difference_is_what_passed_and_its_share_stays_within_one() {
        let before = PassClock { user_us: 10, kernel_us: 5, cycles: 1_000, clock: 10_000 };
        let after = PassClock { user_us: 40, kernel_us: 5, cycles: 3_000, clock: 18_000 };
        let d = after.less(before);
        assert_eq!((d.user_us, d.kernel_us, d.cycles, d.clock), (30, 0, 2_000, 8_000));
        assert!((d.share() - 0.25).abs() < 1e-9);
        // A thread that waited the whole time ran none of it; no time, no share.
        assert_eq!(PassClock { clock: 500, ..PassClock::default() }.share(), 0.0);
        assert_eq!(PassClock::default().share(), 0.0);
        // Cycles counted past the clock's (another core's counter) are not over one.
        assert_eq!(PassClock { cycles: 9, clock: 3, ..PassClock::default() }.share(), 1.0);
    }

    /// The clocks read on this thread go forward, and a busy stretch is
    /// mostly run.
    #[test]
    fn a_busy_thread_ran_its_time() {
        let before = PassClock::now();
        let mut x = 1u64;
        for i in 0..20_000_000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
        let d = before.since();
        assert!(d.clock > 0 && d.cycles > 0, "{x}");
        assert!(d.share() > 0.2, "a busy loop ran {:.2} of its time", d.share());
    }
}
pub(crate) static HEAP_BUFFER_MICROS: AtomicU64 = AtomicU64::new(0);
/// Buffer views the pass looked at, and the host copies it refreshed.
pub(crate) static HEAP_PASS_VIEWS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Slots those passes looked at since the start: what of it a long frame had ([`crate::jumps`]).
pub(crate) static HEAP_LOOKS: AtomicU64 = AtomicU64::new(0);
/// Of the views looked at, by what named them: the slot was written; a
/// release ended its view; the host copies of its memory changed; a pass
/// over every slot (a heap's first, or after more releases or changes than
/// their logs keep); in a diagnostics build, the sweep's share
/// (`SWEEP_PASSES`).
pub(crate) static HEAP_PASS_WHY: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// What the sweep's looks found that none of the events had named
/// ([`Picks::unheard`]): a view that had ended; a view whose memory has no
/// copy any more; a copy where there was none; another copy; another range
/// of the same copy. While these stay 0 the events name every slot whose
/// answer changes, and the sweep finds nothing.
#[cfg(feature = "diagnostics")]
pub(crate) static HEAP_SWEEP_FOUND: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
/// Passes in which the sweep comes round to every buffer view of the heap
/// once.
#[cfg(feature = "diagnostics")]
const SWEEP_PASSES: usize = 16;

/// What the pass over the buffer views shaders pick by index
/// ([`State::heap_buffers`]) keeps of a title slot from pass to pass.
struct Picked<T = crate::shadow::Shadow> {
    /// The host copy the slot's view reads and the range `[from, to)` it
    /// reads there; none while its memory has no copy.
    copy: Option<(std::sync::Arc<T>, u64, u64)>,
    /// The title memory whose host copies decide `copy`
    /// (`descriptor::host::buffer_copy_watched`).
    watch: (u64, u64),
    /// The view table's entry the slot's record names, if it names one.
    entry: Option<u32>,
}

impl<T> Picked<T> {
    fn same(&self, other: &Self) -> bool {
        self.entry == other.entry
            && self.watch == other.watch
            && match (&self.copy, &other.copy) {
                (None, None) => true,
                (Some(a), Some(b)) => std::sync::Arc::ptr_eq(&a.0, &b.0) && a.1 == b.1 && a.2 == b.2,
                _ => false,
            }
    }
}

/// The pass's slots of one host heap, with what names the ones to look at
/// again: a release by the entry of the view it ends, a change of host
/// copies by the memory it is told for.
struct Picks<T = crate::shadow::Shadow> {
    passes: u64,
    /// The counts of copy changes (`descriptor::stage::seq`) and of ended
    /// views (`descriptor::ended_count`) the last pass began at.
    seq: u64,
    ended: u64,
    /// Where the sweep's next share begins.
    #[cfg(feature = "diagnostics")]
    cursor: u32,
    slots: crate::host::FastMap<u32, Picked<T>>,
    /// (entry, slot) of the slots whose record names a table entry.
    by_entry: std::collections::BTreeSet<(u32, u32)>,
    /// The slots of each watched range.
    by_watch: crate::host::FastMap<(u64, u64), std::collections::BTreeSet<u32>>,
    /// Per host copy that slots' views read (by the copy's address): what
    /// they read of it ([`Span`]). Kept as slots are taken and put: a pass
    /// refreshes each copy over the span its views cover, and working the
    /// spans out from every slot at every pass was most of the pass (some
    /// 80,000 slots for 6,400 copies, each hashed into a map made anew).
    spans: crate::host::FastMap<usize, Span<T>>,
    /// The slots whose view reads a copy.
    views: u32,
    /// Cached snapshot of `(shadow, min_from, max_to)` for every entry in
    /// `spans`. Adding/removing a copy or moving an outer endpoint clears
    /// the cache immediately. A pass already using the old slice owns its own reference.
    published: Option<std::sync::Arc<[(std::sync::Arc<T>, u64, u64)]>>,
}

impl<T> Default for Picks<T> {
    fn default() -> Self {
        Self {
            passes: 0,
            seq: 0,
            ended: 0,
            #[cfg(feature = "diagnostics")]
            cursor: 0,
            slots: Default::default(),
            by_entry: Default::default(),
            by_watch: Default::default(),
            spans: Default::default(),
            views: 0,
            published: None,
        }
    }
}

/// The views of [`Picks`]' slots that read one host copy: where they begin
/// and end in title memory, each with the number of views there. The span
/// they cover is from the lowest beginning to the highest end.
struct Span<T = crate::shadow::Shadow> {
    shadow: std::sync::Arc<T>,
    from: std::collections::BTreeMap<u64, u32>,
    to: std::collections::BTreeMap<u64, u32>,
    min_from: u64,
    max_to: u64,
}

/// Monotonic per-frame gate for [`State::heap_buffers`]: `0` means no pass has
/// been claimed yet and `frame + 1` stamps `frame`, so out-of-order recorder
/// arrivals (`11, 10, 11`) cannot regress the gate and re-admit a frame.
/// `saturating_add(1)` gives both `u64::MAX - 1` and `u64::MAX` the stamp
/// `u64::MAX`, which is admitted once.
///
/// The winning recorder claims `frame` atomically before acquiring
/// `WHOLE_PASS`, so same-frame sibling recording threads return immediately
/// instead of stalling on `WHOLE_PASS` while the pass sweeps descriptors and
/// queues refreshes on the winning list. `WHOLE_PASS` still serializes
/// overlapping passes from different frames, and `completed` lets a delayed
/// earlier frame skip if a newer frame already finished while it waited.
struct HeapPass<'a> {
    completed: &'a AtomicU64,
    stamp: u64,
    _lock: std::sync::MutexGuard<'a, ()>,
}

impl<'a> HeapPass<'a> {
    fn begin(
        claimed: &AtomicU64,
        completed: &'a AtomicU64,
        lock: &'a Mutex<()>,
        frame: u64,
    ) -> Option<Self> {
        let stamp = frame.saturating_add(1);
        if claimed.load(Ordering::Acquire) >= stamp {
            return None;
        }
        if claimed.fetch_max(stamp, Ordering::AcqRel) >= stamp {
            return None;
        }
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        // A strictly newer frame may have claimed and finished while we waited
        // for `lock`; skip the obsolete earlier frame rather than running it
        // after a newer pass.
        (completed.load(Ordering::Relaxed) < stamp).then_some(Self {
            completed,
            stamp,
            _lock: guard,
        })
    }

    fn finish(self) {
        self.completed.fetch_max(self.stamp, Ordering::Release);
    }
}

/// Per host view heap: what each slot's buffer view reads, kept from pass to
/// pass ([`Picks`]). A heap's entry is dropped with the heap
/// ([`forget_heap`]). Without that, entries for destroyed heaps outlive them
/// for the run, and a recycled `HostHeap` address would reuse stale passes,
/// slots, spans and copies — the stale state is the worse half of the bug.
static HEAP_PICKS: std::sync::Mutex<Option<std::collections::HashMap<usize, Picks>>> =
    std::sync::Mutex::new(None);

/// Drops the per-heap buffer-view cache when a title descriptor heap's
/// `HostHeap` is destroyed (`crate::descriptor::Heap::drop`).
pub(crate) fn forget_heap(host: &crate::descriptor::host::HostHeap) {
    forget_heap_at(std::ptr::from_ref(host) as usize);
}

/// [`forget_heap`] by the address `heap_buffers` keys `Picks` by.
fn forget_heap_at(host_ptr: usize) {
    // Take the entry out under the lock and drop it after: a large view
    // heap's `Picks` holds tens of thousands of entries and `Arc<Shadow>`s,
    // and every recording thread passes through this mutex.
    let gone = HEAP_PICKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|kept| kept.remove(&host_ptr));
    drop(gone);
}

impl<T> Picks<T> {
    fn take(&mut self, slot: u32) -> Option<Picked<T>> {
        let was = self.slots.remove(&slot)?;
        if let Some(entry) = was.entry {
            self.by_entry.remove(&(entry, slot));
        }
        if let Some((shadow, from, to)) = &was.copy {
            let key = std::sync::Arc::as_ptr(shadow) as usize;
            if let Some(span) = self.spans.get_mut(&key) {
                let mut from_removed = false;
                if let Some(n) = span.from.get_mut(from) {
                    *n -= 1;
                    if *n == 0 {
                        span.from.remove(from);
                        from_removed = true;
                    }
                }
                let mut to_removed = false;
                if let Some(n) = span.to.get_mut(to) {
                    *n -= 1;
                    if *n == 0 {
                        span.to.remove(to);
                        to_removed = true;
                    }
                }
                if span.from.is_empty() {
                    self.spans.remove(&key);
                    self.published = None;
                } else {
                    if from_removed && *from == span.min_from {
                        span.min_from = *span.from.keys().next().unwrap();
                        self.published = None;
                    }
                    if to_removed && *to == span.max_to {
                        span.max_to = *span.to.keys().next_back().unwrap();
                        self.published = None;
                    }
                }
                self.views -= 1;
            }
        }
        if let Some(at) = self.by_watch.get_mut(&was.watch) {
            at.remove(&slot);
            if at.is_empty() {
                self.by_watch.remove(&was.watch);
            }
        }
        Some(was)
    }

    fn put(&mut self, slot: u32, picked: Picked<T>) {
        if let Some(entry) = picked.entry {
            self.by_entry.insert((entry, slot));
        }
        if let Some((shadow, from, to)) = &picked.copy {
            let key = std::sync::Arc::as_ptr(shadow) as usize;
            if let Some(span) = self.spans.get_mut(&key) {
                *span.from.entry(*from).or_default() += 1;
                *span.to.entry(*to).or_default() += 1;
                if *from < span.min_from {
                    span.min_from = *from;
                    self.published = None;
                }
                if *to > span.max_to {
                    span.max_to = *to;
                    self.published = None;
                }
            } else {
                let mut from_map = std::collections::BTreeMap::new();
                from_map.insert(*from, 1);
                let mut to_map = std::collections::BTreeMap::new();
                to_map.insert(*to, 1);
                self.spans.insert(
                    key,
                    Span { shadow: shadow.clone(), from: from_map, to: to_map, min_from: *from, max_to: *to },
                );
                self.published = None;
            }
            self.views += 1;
        }
        self.by_watch.entry(picked.watch).or_default().insert(slot);
        self.slots.insert(slot, picked);
    }

    /// Updates `slot` to `now`, skipping all index/span mutations when nothing
    /// changed.
    fn update(&mut self, slot: u32, now: Option<Picked<T>>) {
        match (self.slots.get(&slot), now.as_ref()) {
            (None, None) => return,
            (Some(was), Some(next)) if was.same(next) => return,
            _ => {}
        }
        self.take(slot);
        if let Some(now) = now {
            self.put(slot, now);
        }
    }

    /// Returns the cached snapshot of `(shadow, min_from, max_to)` for every
    /// copy in `spans`, rebuilding only when a span was added, removed, or
    /// changed its outer endpoints.
    fn published_spans(&mut self) -> std::sync::Arc<[(std::sync::Arc<T>, u64, u64)]> {
        let snapshot = self.published.get_or_insert_with(|| {
            let built: Vec<_> =
                self.spans.values().map(|span| (span.shadow.clone(), span.min_from, span.max_to)).collect();
            std::sync::Arc::from(built)
        });
        snapshot.clone()
    }

    /// What a look at a slot no event named found changed, as an index of
    /// [`HEAP_SWEEP_FOUND`]: `before` and `now` what was kept of the slot
    /// and what is, `alive` whether its record names a view now.
    #[cfg(feature = "diagnostics")]
    fn unheard(before: Option<&Picked<T>>, alive: bool, now: Option<&Picked<T>>) -> Option<usize> {
        let had = before.and_then(|p| p.copy.as_ref());
        let has = now.and_then(|p| p.copy.as_ref());
        match (had, has) {
            (_, None) if before.is_some() && !alive => Some(0),
            (Some(_), None) => Some(1),
            (None, Some(_)) => Some(2),
            (Some(a), Some(b)) if !std::sync::Arc::ptr_eq(&a.0, &b.0) => Some(3),
            (Some(a), Some(b)) if (a.1, a.2) != (b.1, b.2) => Some(4),
            _ => None,
        }
    }
}

/// `ranges` in order, those that meet joined.
fn joined(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.sort_unstable();
    let mut write = 0;
    for read in 0..ranges.len() {
        let (start, end) = ranges[read];
        if write > 0 && start <= ranges[write - 1].1 {
            ranges[write - 1].1 = ranges[write - 1].1.max(end);
        } else {
            ranges[write] = (start, end);
            write += 1;
        }
    }
    ranges.truncate(write);
    ranges
}

#[cfg(test)]
mod joined_in_place_tests {
    use super::joined;

    #[test]
    fn joins_overlapping_adjacent_and_nested_ranges_in_place() {
        let mut ranges = Vec::with_capacity(16);
        ranges.extend([
            (20, 30),
            (10, 20),
            (12, 15),
            (35, 40),
            (35, 38),
            (50, 60),
        ]);
        let capacity = ranges.capacity();

        let joined = joined(ranges);

        assert_eq!(joined, [(10, 30), (35, 40), (50, 60)]);
        assert_eq!(joined.capacity(), capacity);
    }

    #[test]
    fn joins_empty_ranges_without_allocating() {
        let ranges = Vec::new();
        let joined = joined(ranges);
        assert!(joined.is_empty());
    }
}

/// Whether one of the ranges of [`joined`] meets `[start, end)`.
fn meets(joined: &[(u64, u64)], (start, end): (u64, u64)) -> bool {
    // The first that ends past `start`: they are apart, so in order by
    // their ends too.
    let k = joined.partition_point(|r| r.1 <= start);
    joined.get(k).is_some_and(|r| r.0 < end)
}
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Marks the last traced draw as not run on the host.
#[cfg(feature = "diagnostics")]
fn dropped(pipeline: usize) {
    crate::pipeline::note_drop(pipeline as This);
    if let Some(last) = FRAME.lock().unwrap_or_else(|e| e.into_inner()).last_mut() {
        last.push_str(" DROPPED");
    }
}

/// Dispatches run on the host so far, from the lists closed so far
/// ([`ListDrawCounts`]).
static DISPATCHED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn dispatched() -> u64 {
    DISPATCHED.load(Ordering::Relaxed)
}

/// `LARP_SKIP_EMPTY` (on unless `0` or `off`): a direct draw, mesh dispatch
/// or dispatch with nothing to run ([`nothing_to_draw`],
/// [`nothing_to_dispatch`]) records nothing on the host list: no binding
/// (pipeline, roots, tables, the card-time mark) and no empty command. Its
/// pipeline is still looked up as a recorded one's is (which starts the
/// making of one not made); a draw inside an open occlusion query is
/// recorded as before. Indirect executions, whose counts the card reads,
/// are left alone.
/// `LARP_SAMPLER_TABLE_ONCE` (on unless `0` or `off`): the immediate samplers' table
/// (`pipeline::table`) goes through the list's sent root arguments ([`Sent::set`]) as
/// every other root argument does, so a draw whose table the list already has at that
/// parameter sends nothing. Before, each stage of each draw set it again (two calls a
/// draw, 6,000 to 8,000 draws a frame), all with the one value.
fn sampler_table_once() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = on_unless_off(std::env::var_os("LARP_SAMPLER_TABLE_ONCE").as_deref());
        tracing::info!(
            on,
            "the immediate samplers' table sent once per root signature set (LARP_SAMPLER_TABLE_ONCE; =0 sends it with every draw)"
        );
        on
    })
}

fn skip_empty() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = on_unless_off(std::env::var_os("LARP_SKIP_EMPTY").as_deref());
        tracing::info!(
            on,
            "draws and dispatches with a count of 0 not recorded (LARP_SKIP_EMPTY; =0 turns it off)"
        );
        on
    })
}

/// Whether a switch that is on by default stays on: unset, or anything but
/// `0` or `off` (any case), spaces around ignored (as `crate::host`'s).
fn on_unless_off(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// A direct draw of `count` vertices or indices, `instances` times, draws
/// nothing when either is 0.
fn nothing_to_draw(count: u32, instances: u32) -> bool {
    count == 0 || instances == 0
}

/// A dispatch runs nothing when any of its dimensions is 0 (counted in
/// groups or threads alike: 0 threads are 0 groups).
fn nothing_to_dispatch([x, y, z]: [u32; 3]) -> bool {
    x == 0 || y == 0 || z == 0
}

/// Draws, mesh dispatches and dispatches not recorded for a count of 0
/// ([`skip_empty`]), since the last report (diagnostics builds).
#[cfg(feature = "diagnostics")]
static EMPTY_SKIPPED: AtomicU64 = AtomicU64::new(0);

/// The host address of a root constant buffer view: its buffer's host
/// copy, or for a constant buffer not 256-byte aligned there (the console
/// needs 16) a copy in upload memory.
/// shortcut: a root view has no size; constant buffers are taken as 64 KiB
/// (cut at their buffer's end).
///
/// `size`: what the engine's setter stored for the view (0: nothing).
///
/// With the address, whether it stands for a later bind of the same word
/// ([`RootSame`]): the address in the copy itself. Not the buffer of zeros
/// (cheap to find), a copy on the card or scratch memory (each bind's own).
fn root_view(list: &HostList, memo: &mut Memo, address: u64, size: u64) -> Option<(u64, bool)> {
    // A root view at a null address: a buffer of zeros, what a null view
    // reads, and no copy of the memory from 0 on.
    if crate::shadow::in_null_page(address) {
        return crate::shadow::zeros().map(|zeros| (zeros, false));
    }
    let shadow = memo.find(address, 1, Asker::RootCbv)?;
    let len = shadow.left(address).min(1 << 16);
    let gpu = shadow.gpu(address);
    // Who asks: with the engine's size, it is what the reader may read.
    let ask = if size != 0 { Ask::sized(Who::RootCbv, size) } else { Ask::sizeless(Who::RootCbv) };
    if gpu % 256 == 0 {
        shadow.refresh(list, address, len, ask);
        return Some((gpu, true));
    }
    // Memory the GPU owns: from its host copy, on the card where the list
    // stands.
    if shadow.owned() {
        shadow.refresh(list, address, len, ask);
        if let Some(gpu) = list.card_constants(&shadow, address, len) {
            crate::host::CARD_CONSTANTS[6].fetch_add(1, Ordering::Relaxed);
            return Some((gpu, false));
        }
        crate::regions::refused(crate::regions::Refused::Constants, address as usize, len as usize);
    }
    let (gpu, to) = list.scratch(len)?;
    list.defer_fill(to, address as *const u8, len as usize, crate::host::StepFrom::FillRoot);
    Some((gpu, false))
}

/// The user-data dword `USER_VIEW_BIAS` of the root view at `slot` of
/// `roots`: the bytes it begins past 16 in the host copy `find` gives for
/// its address (`State::root_uav`, `State::root_srv`), or in a block
/// of `blocks` the list handed out (on 16 bytes in title memory and in the
/// list's upload memory alike).
/// shortcut: found again here, not taken from the list's slot.
fn view_bias(
    roots: &[Root],
    blocks: &[UploadBlock],
    slot: u8,
    find: impl FnOnce(u64) -> Option<std::sync::Arc<crate::shadow::Shadow>>,
) -> u32 {
    let Some(&Root::View(address, _)) = roots.get(usize::from(slot)) else {
        return 0;
    };
    if blocks.iter().any(|b| b.start <= address && address - b.start < b.len) {
        return (address & 15) as u32;
    }
    find(address).map_or(0, |s| {
        // SAFETY: a live buffer.
        let base = unsafe { s.buffer.GetGPUVirtualAddress() };
        ((s.gpu(address) - base) & 15) as u32
    })
}

/// Brings a root shader resource view at `address` in `shadow` up to date
/// for a draw: with a `size` from the engine's setter (`crate::rootsize`)
/// that many bytes, copied whole at submission with nothing asked of the
/// guards (`Shadow::refresh_exact`); without one `len` bytes from there,
/// as root views always were. Counted either way (diagnostics).
fn refresh_root_srv(list: &HostList, shadow: &std::sync::Arc<crate::shadow::Shadow>, address: u64, size: u64, len: u64) {
    let left = shadow.left(address);
    if size != 0 {
        let len = size.min(left);
        #[cfg(feature = "diagnostics")]
        {
            crate::rootsize::used(false, address, size, len, left);
            crate::finals::view_bound(address as usize, len as usize);
        }
        shadow.refresh_exact(list, address, len, Ask::sized(Who::RootSrvSized, size));
        return;
    }
    #[cfg(feature = "diagnostics")]
    crate::rootsize::used(false, address, size, len, left);
    shadow.refresh(list, address, len, Ask::sizeless(Who::RootSrv));
}

/// The address a root view reads: `resolved`, where the title's view came to in a host copy,
/// or with none a buffer of zeros (`zeros` makes it, so it is asked only then), what a null
/// view reads. A root view left unset is undefined.
fn root_source(resolved: Option<u64>, zeros: impl FnOnce() -> Option<u64>) -> Option<u64> {
    resolved.or_else(zeros)
}

/// Binds host address `gpu` as the root view of `kind` (`Arg::Srv` or
/// `Arg::Cbv`) at `param`, or with none the buffer of zeros
/// (`crate::shadow::zeros`, 64 KiB: the most a constant buffer view reads).
/// False if there is nothing to bind.
fn root_at(
    sent: &mut Sent,
    list: &HostList,
    kind: Arg,
    gpu: Option<u64>,
    param: u32,
    compute: bool,
) -> bool {
    let Some(gpu) = root_source(gpu, crate::shadow::zeros) else {
        return false;
    };
    // SAFETY: an open list; the address is in a buffer the list holds, or
    // in the buffer of zeros, which lives as long as the process.
    unsafe { sent.set(list, compute, param, kind, gpu) };
    true
}

/// The bytes of a vertex or index buffer view of `size` bytes that the host
/// copy ending `left` bytes past the view's address can back: the whole
/// view unless the copy ends first (a streamed piece's copy answers its
/// address whatever length was asked, `crate::shadow::found`), as a view
/// longer than its buffer is invalid on the host. 0: nothing to read.
fn backed_view_size(size: u32, left: u64) -> u32 {
    u32::try_from(left).map_or(size, |left| size.min(left))
}

/// The size an index buffer view of `size` bytes is bound with ([`backed_view_size`]), or
/// `None`: the copy has no bytes at its address (whatever size the title set: the address may
/// lie past the copy's end), which no indexed draw can read. A view the title set to no bytes
/// at an address inside the copy stays one.
fn index_view_size(size: u32, left: u64) -> Option<u32> {
    if left == 0 {
        return None;
    }
    Some(backed_view_size(size, left))
}

/// A kind of root argument a bind sends a host list ([`Sent`]).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Arg {
    Srv = 1,
    Cbv,
    Uav,
    Table,
    Constants,
}

/// One root parameter's argument as the host list has it.
#[derive(Default)]
struct Had {
    /// 0 while not known, else the [`Arg`].
    kind: u8,
    /// A view's address or a table's handle.
    value: u64,
    /// A block of constants.
    words: Vec<u32>,
}

/// The root arguments the host list has, by bind point (graphics, compute)
/// and root parameter, as the binds sent them under the root signature set
/// there ([`State::host_roots`]): a bind sends an argument only if it is
/// another than the list has. A list keeps its root arguments from draw to
/// draw while the root signature stays, and vkd3d-proton does not compare
/// them: every set marks its parameter dirty, and the next draw sends the
/// driver what is dirty (the constants, the tables' offsets, the root
/// descriptors), equal or not.
///
/// Known from the root signature's set on ([`Sent::begin`]). Whatever else
/// sets root arguments on the list, a pass of the layer's, sets its own
/// root signature for them, after which the next bind sets the pipeline's
/// again (`State::host_compute_lost`, `State::set_again`). A dword written
/// alone into a block of constants leaves the block not known
/// ([`Sent::forget`]).
#[derive(Default)]
struct Sent {
    had: [Vec<Had>; 2],
}

impl Sent {
    /// A root signature was set at the bind point: none of its arguments is
    /// known.
    fn begin(&mut self, compute: bool) {
        self.had[usize::from(compute)].iter_mut().for_each(|h| h.kind = 0);
    }

    fn forget(&mut self, compute: bool, param: u32) {
        if let Some(h) = self.had[usize::from(compute)].get_mut(param as usize) {
            h.kind = 0;
        }
    }

    fn at(&mut self, compute: bool, param: u32) -> &mut Had {
        let had = &mut self.had[usize::from(compute)];
        if had.len() <= param as usize {
            had.resize_with(param as usize + 1, Had::default);
        }
        &mut had[param as usize]
    }

    /// Sets the view at address `value`, or the table at handle `value`, at
    /// root parameter `param`, unless the list has it there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; the address is
    /// in memory that lives until the list has run, the handle in the bound
    /// heap.
    unsafe fn set(&mut self, list: &HostList, compute: bool, param: u32, kind: Arg, value: u64) {
        use crate::tablefill::{N, add};
        let table = kind == Arg::Table;
        if !self.note(compute, param, kind, value) {
            add(if table { N::RootTablesSame } else { N::RootViewsSame }, 1);
            return;
        }
        add(if table { N::RootTables } else { N::RootViews }, 1);
        let l = &list.list;
        // SAFETY: the caller's.
        unsafe {
            match (kind, compute) {
                (Arg::Srv, false) => l.SetGraphicsRootShaderResourceView(param, value),
                (Arg::Srv, true) => l.SetComputeRootShaderResourceView(param, value),
                (Arg::Cbv, false) => l.SetGraphicsRootConstantBufferView(param, value),
                (Arg::Cbv, true) => l.SetComputeRootConstantBufferView(param, value),
                (Arg::Uav, false) => l.SetGraphicsRootUnorderedAccessView(param, value),
                (Arg::Uav, true) => l.SetComputeRootUnorderedAccessView(param, value),
                (Arg::Table, false) => l.SetGraphicsRootDescriptorTable(param, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value }),
                (Arg::Table, true) => l.SetComputeRootDescriptorTable(param, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: value }),
                (Arg::Constants, _) => unreachable!("constants use Sent::constants"),
            }
        }
    }

    /// Notes the view or table `value` at root parameter `param`; whether the list has
    /// to be sent it (it had another argument there, or none since the root signature
    /// was set).
    fn note(&mut self, compute: bool, param: u32, kind: Arg, value: u64) -> bool {
        let had = self.at(compute, param);
        if (had.kind, had.value) == (kind as u8, value) {
            return false;
        }
        (had.kind, had.value) = (kind as u8, value);
        true
    }

    /// Update the same per-list state used by begin and forget, returning
    /// the word range the caller must write at this bind point.
    fn update_constants(&mut self, compute: bool, param: u32, values: &[u32]) -> std::ops::Range<usize> {
        let had = self.at(compute, param);
        let previous = (had.kind == Arg::Constants as u8).then_some(had.words.as_slice());
        let range = constant_span(previous, values);
        if range.is_empty() {
            return range;
        }
        had.kind = Arg::Constants as u8;
        let changed = &values[range.clone()];
        if had.words.len() == values.len() {
            had.words[range.clone()].copy_from_slice(changed);
        } else {
            had.words.clear();
            had.words.extend_from_slice(values);
        }
        range
    }

    /// Sets the constants `values`, the whole of root parameter `param`,
    /// unless the list has them there.
    ///
    /// # Safety
    /// An open list with the root signature of `param` set; `values` covers
    /// the parameter.
    unsafe fn constants(&mut self, list: &HostList, compute: bool, param: u32, values: &[u32]) {
        use crate::tablefill::{N, add};
        let range = self.update_constants(compute, param, values);
        if range.is_empty() {
            add(N::RootConstantsSame, 1);
            return;
        }
        let changed = &values[range.clone()];
        add(N::RootConstants, 1);
        let (l, count, offset) = (&list.list, changed.len() as u32, range.start as u32);
        // SAFETY: the caller covers the parameter. Words outside the span are
        // already set on this list for this signature and bind point.
        unsafe {
            if compute {
                l.SetComputeRoot32BitConstants(param, count, changed.as_ptr().cast(), offset);
            } else {
                l.SetGraphicsRoot32BitConstants(param, count, changed.as_ptr().cast(), offset);
            }
        }
    }
}

// D3D12 preserves untouched root constants. Keep one call even when
// unchanged words separate the first and last changed word.
fn constant_span(old: Option<&[u32]>, new: &[u32]) -> std::ops::Range<usize> {
    let Some(old) = old.filter(|v| v.len() == new.len()) else {
        return 0..new.len();
    };
    if old == new {
        return 0..0;
    }
    let first = old.iter().zip(new).position(|(a, b)| a != b).unwrap();
    let tail = old[first + 1..]
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    first..new.len() - tail
}
use larp_shader::emit::{DirectPlan, DirectSource, direct_plan};

/// The title bytes (address, size) a root SRV of a table's constant entry reads
/// that holds `view`, for a shader reading `end` bytes: a constant view's, or a
/// buffer view's from its first element, as a list's raw read of its slot read
/// them (`list_entry`), no more than `end`. None for a view of another kind.
fn direct_bytes(view: &View, end: u32) -> Option<(u64, u32)> {
    match *view {
        View::Constant(address, size) => Some((address, size)),
        _ => crate::descriptor::host::buffer_range(view).map(|(address, len)| (address, len.min(u64::from(end)) as u32)),
    }
}

/// The kind of root view that reads a table's constant view's bytes
/// ([`State::direct_constants`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectAs {
    /// A root SRV (a raw buffer): it reads from any address on 16 bytes.
    Srv,
    /// A root constant buffer (`larp_shader::emit::rooted_constants`): it begins on 256 bytes.
    Cbv,
    /// A root constant buffer of a program that adds the rows its buffer begins before the
    /// view (`larp_shader::emit::rooted_in_place`, `USER_DIRECT_ROWS`): bound at the 256
    /// bytes below a view on 16 bytes, which it reads where it lies.
    Rows,
}

impl DirectAs {
    /// `end` (at most 65,536) with the kind, for [`DirectMemo`]'s key: a place found for a
    /// root SRV may lie off 256 bytes, where no root constant buffer reads.
    fn keyed(self, end: u32) -> u32 {
        end | (self as u32) << 28
    }
}

/// How the bytes [`direct_plan`] planned (`planned`, for `size` bytes of view read to `end`
/// from `source`) are read by a root view of kind `bound` at host address `at`, and which of
/// `crate::host::ROOTED` counts it (none for a root SRV).
///
/// A root SRV reads them as planned: in place wherever they lie. Only a root constant
/// buffer needs its first byte on 256 bytes, and only for it are bytes that lie elsewhere
/// read from a copy, as those read past what a list read are: made on the card of a host
/// copy's bytes (it has the copy to read), filled from title memory for the fed heap's.
/// (Before, every root view of a table's constant view took that copy once root constant
/// buffers were on, the root SRVs of replacements' direct forms too: a copy a frame for
/// each of their views off 256 bytes, and a snapshot of title memory at the submission in
/// place of the fed heap's bytes when the card runs the draw.)
fn direct_for(
    bound: DirectAs,
    source: DirectSource,
    planned: DirectPlan,
    at: u64,
    size: u32,
    end: u32,
) -> (DirectPlan, Option<usize>) {
    match bound {
        DirectAs::Srv => (planned, None),
        _ if planned != DirectPlan::InPlace => (planned, Some(2)),
        _ if at.is_multiple_of(256) => (planned, Some(0)),
        // Off 256 bytes, read where it lies from the 256 bytes below: the same bytes at the
        // same moment as a root SRV's, the card's own read when it runs the draw.
        DirectAs::Rows if larp_shader::emit::direct_rows(at, end).is_some() => (planned, Some(3)),
        _ => {
            let on_card = matches!(source, DirectSource::Card | DirectSource::Copied);
            (DirectPlan::Padded { copy: u64::from(size.min(end)), on_card }, Some(1))
        }
    }
}

/// The four bits of a stage's `larp_shader::emit::USER_DIRECT_ROWS` dword `dword` for its
/// root constant buffer at `root_slot`, bound for a view found at host address `gpu` (None:
/// the buffer of zeros): the rows the buffer, bound at `gpu & !0xFF`, begins before the
/// view; 0 for a place on 256 bytes (the view's, a copy's, the zeros') and for a view of
/// another dword.
fn direct_rows_bits(root_slot: u8, dword: u32, gpu: Option<u64>) -> u32 {
    let k = u32::from(root_slot - larp_shader::emit::SLOT_DIRECT_BASE);
    match gpu {
        Some(gpu) if k / 8 == dword => ((gpu & 0xFF) as u32 >> 4) << (4 * (k % 8)),
        _ => 0,
    }
}

/// A root SRV reads a table's constant view where it lies, on or off 256 bytes; a root
/// constant buffer off 256 bytes takes the copy, filled from title memory for the fed
/// heap's bytes and made on the card for a host copy's; a read past what a list read is a
/// copy for both. And the two kinds never share an answer.
#[test]
fn only_a_root_constant_buffer_takes_the_copy_off_256_bytes() {
    use DirectPlan::{InPlace, Padded};
    use DirectSource::*;
    let fed = 0x7_0000_0000u64;
    for at in [fed, fed + 16, fed + 240, fed + 256, fed + 4080] {
        let aligned = at.is_multiple_of(256);
        // The root SRV: where the bytes lie, and nothing counted.
        assert_eq!(direct_for(DirectAs::Srv, Heap, InPlace, at, 64, 48), (InPlace, None), "{at:#x}");
        // The root constant buffer: in place only on 256 bytes.
        let cbv = direct_for(DirectAs::Cbv, Heap, InPlace, at, 64, 48);
        if aligned {
            assert_eq!(cbv, (InPlace, Some(0)), "{at:#x}");
        } else {
            assert_eq!(cbv, (Padded { copy: 48, on_card: false }, Some(1)), "{at:#x}");
            assert_eq!(direct_for(DirectAs::Cbv, Card, InPlace, at, 64, 48).0, Padded { copy: 48, on_card: true });
            // A view shorter than what is read: its bytes, then zeros.
            assert_eq!(direct_for(DirectAs::Cbv, Heap, InPlace, at, 32, 48).0, Padded { copy: 32, on_card: false });
        }
        // A read past what a list read stays the copy `direct_plan` planned, for both.
        let past = Padded { copy: 16, on_card: true };
        assert_eq!(direct_for(DirectAs::Srv, Heap, past, at, 16, 512), (past, None));
        assert_eq!(direct_for(DirectAs::Cbv, Heap, past, at, 16, 512), (past, Some(2)));
    }
    // The control: were the kinds one, a root SRV off 256 bytes would take the copy.
    assert_ne!(direct_for(DirectAs::Cbv, Heap, InPlace, fed + 16, 64, 48).0, InPlace);
    // One view bound both ways in a list: two answers.
    let mut memo = DirectMemo::default();
    let (srv, cbv) = ((0x2010, 64, DirectAs::Srv.keyed(48)), (0x2010, 64, DirectAs::Cbv.keyed(48)));
    assert_ne!(srv, cbv);
    assert_eq!(DirectAs::Srv.keyed(1 << 16) & 0xFFF_FFFF, 1 << 16);
    assert_eq!(memo.get((7, 0), srv), None);
    memo.put(srv, Some(fed + 16));
    assert_eq!(memo.get((7, 0), srv), Some(Some(fed + 16)));
    assert_eq!(memo.get((7, 0), cbv), None, "the root SRV's place given to a root constant buffer");
}

/// A root constant buffer of a program that adds its rows is read where the view lies, on
/// 16 bytes anywhere in its 256, as a root SRV is; it takes the copy only where no row
/// count says the place (off 16 bytes, or a read past the 64 KiB a constant buffer view
/// shows), and the rows told are those between the address bound and the view.
#[test]
fn a_root_constant_buffer_that_adds_its_rows_is_read_where_it_lies() {
    use DirectPlan::{InPlace, Padded};
    use DirectSource::Heap;
    use larp_shader::emit::SLOT_DIRECT_BASE;
    let fed = 0x7_0000_0000u64;
    for rows in 0..16u64 {
        let at = fed + 0x4300 + 16 * rows;
        let (plan, counted) = direct_for(DirectAs::Rows, Heap, InPlace, at, 64, 48);
        assert_eq!((plan, counted), (InPlace, Some(if rows == 0 { 0 } else { 3 })), "{rows} rows");
        // The buffer is bound at the 256 bytes below; view 5's bits of dword 0, view 9's of dword 1.
        assert_eq!((at & !0xFF) + 16 * rows, at);
        assert_eq!(direct_rows_bits(SLOT_DIRECT_BASE + 5, 0, Some(at)), (rows as u32) << 20);
        assert_eq!(direct_rows_bits(SLOT_DIRECT_BASE + 9, 1, Some(at)), (rows as u32) << 4);
        assert_eq!(direct_rows_bits(SLOT_DIRECT_BASE + 9, 0, Some(at)), 0, "another dword's view");
    }
    // The buffer of zeros and a copy (on 256 bytes): no rows.
    assert_eq!(direct_rows_bits(SLOT_DIRECT_BASE, 0, None), 0);
    assert_eq!(direct_rows_bits(SLOT_DIRECT_BASE, 0, Some(fed + 0x4300)), 0);
    // Off 16 bytes, or reading past 64 KiB from the 256 bytes below: the copy, as before.
    let copy = |at, size, end| direct_for(DirectAs::Rows, Heap, InPlace, at, size, end);
    assert_eq!(copy(fed + 0x4304, 64, 48), (Padded { copy: 48, on_card: false }, Some(1)));
    assert_eq!(copy(fed + 0x43F0, 1 << 16, 1 << 16), (Padded { copy: 1 << 16, on_card: false }, Some(1)));
    assert_eq!(copy(fed + 0x43F0, 1 << 16, (1 << 16) - 240), (InPlace, Some(3)));
    // A read past what a list read stays `direct_plan`'s copy.
    let past = Padded { copy: 16, on_card: true };
    assert_eq!(direct_for(DirectAs::Rows, Heap, past, fed + 0x4310, 16, 512), (past, Some(2)));
    // The control: without the rows the same view is the copy.
    assert_ne!(direct_for(DirectAs::Cbv, Heap, InPlace, fed + 0x4310, 64, 48).0, InPlace);
    // And its answer is its own kind's.
    assert_ne!(DirectAs::Rows.keyed(48), DirectAs::Cbv.keyed(48));
    assert_ne!(DirectAs::Rows.keyed(48), DirectAs::Srv.keyed(48));
}

/// The fault the copy was open to, and what reading in place does with it: the title
/// writes a view's memory again between the bind and the list's submission, without an
/// announcement (the bytes are a later frame's). The card buffer still holds what was
/// announced, which is what the console's card would have read for this draw.
/// The draw through a root constant buffer below its view reads those bytes, row by row;
/// the copy for a root constant buffer on 256 bytes, filled from title memory at the
/// submission, reads the later ones (the control: the model can tell them apart).
#[test]
fn a_view_written_again_before_the_submission_is_drawn_with_the_bytes_announced() {
    use DirectPlan::{InPlace, Padded};
    use DirectSource::Heap;
    use larp_shader::emit::SLOT_DIRECT_BASE;
    // The fed heap: title memory, and its card buffer as the announcements left it.
    let mut title: Vec<u8> = (0..1024u32).flat_map(|i| (0x1000_0000 + i).to_le_bytes()).collect();
    let card = title.clone();
    let dword = |bytes: &[u8], at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let card_gpu = 0x7_0000_0000u64;
    // A view of 64 bytes, read to 48, at byte 0x130 of the heap: off 256 bytes, on 16.
    let (view, size, end) = (0x130usize, 64u32, 48u32);
    let at = card_gpu + view as u64;
    let announced: Vec<u32> = (0..end as usize / 4).map(|i| dword(&card, view + 4 * i)).collect();

    // The bind, with the program adding its rows: in place, bound at the 256 bytes below.
    assert_eq!(direct_for(DirectAs::Rows, Heap, InPlace, at, size, end), (InPlace, Some(3)));
    let bound = at & !0xFF;
    let rows = (direct_rows_bits(SLOT_DIRECT_BASE + 1, 0, Some(at)) >> 4 & 15) as usize;
    assert_eq!(rows, 3);
    // The bind, without: a copy of `copy` bytes, filled from title memory at the submission.
    let (copied, _) = direct_for(DirectAs::Cbv, Heap, InPlace, at, size, end);
    let Padded { copy, on_card: false } = copied else {
        panic!("{copied:?}");
    };

    // Between the bind and the submission the title writes the view again; nothing is
    // announced, so the card buffer keeps its bytes.
    for (i, b) in title[view..view + size as usize].iter_mut().enumerate() {
        *b = 0xE0 | (i as u8 & 0xF);
    }

    // The submission's fill (`Step::Fill`), then the draws.
    let filled = title[view..view + copy as usize].to_vec();
    assert_eq!(announced.len(), 12);
    for (i, &want) in announced.iter().enumerate() {
        let (row, lane) = (i / 4, i % 4);
        // `cbufferLoadLegacy(buffer, row + rows)` of the buffer bound below the view.
        let in_place = dword(&card, (bound - card_gpu) as usize + 16 * (row + rows) + 4 * lane);
        assert_eq!(in_place, want, "dword {i}: read in place");
        // `cbufferLoadLegacy(copy, row)`.
        let from_copy = dword(&filled, 16 * row + 4 * lane);
        assert_ne!(from_copy, want, "dword {i}: the copy shows the later write");
        assert_eq!(from_copy & 0xE0E0_E0E0, 0xE0E0_E0E0);
    }
}

/// Where a host list's root SRVs of table constant views read
/// ([`State::direct_constants`]), by (address, size, end): resolved once per
/// list refresh epoch (`HostList::refresh_key`, as `Seen` is); forgotten at
/// another list, the list's reset (its fresh id) or its refreshes emptied (a
/// title copy, deferred work). A copy on the card is never kept
/// ([`Constants::Copied`]).
///
/// A two-way set-associative cache of [`DIRECT_SLOTS`] answers, each tagged with
/// the generation it was found in: its memory is fixed (no growth with the views a
/// long list names, none kept past one), a lookup is one hash and two compares, and
/// forgetting them all is one increment. An answer found again since it was put is
/// hot: a new key takes a cold way of its set, and with both hot it clears them
/// (a second chance, as CLOCK gives) and is not kept, so views read once per object
/// do not push out those every draw reads. An answer pushed out is found again, as a
/// miss is.
#[derive(Default)]
struct DirectMemo {
    list: (u64, u64),
    /// Bumped at every forgetting; 0 is never an answer's.
    generation: u64,
    slots: Vec<DirectSlot>,
}

/// One answer of [`DirectMemo`]: its generation, whether it was found again since it
/// was put and its kind (`generation << 2 | hot << 1 | table`: a one-view table's
/// handle, or a root SRV's address), key and answer ([`DirectSlot::NONE`] for none).
#[derive(Clone, Copy, Default)]
struct DirectSlot {
    tag: u64,
    key: (u64, u32, u32),
    answer: u64,
}

impl DirectSlot {
    /// No answer (the buffer of zeros): no GPU address or handle is this.
    const NONE: u64 = u64::MAX;
}

/// [`DirectMemo`]'s answers: 1024 of 32 bytes, 32 KiB a draw state.
const DIRECT_SLOTS: usize = 1024;

impl DirectMemo {
    /// What `list` (its refresh key) resolved `key` to, if it did.
    fn get(&mut self, list: (u64, u64), key: (u64, u32, u32)) -> Option<Option<u64>> {
        self.lookup(list, key, false)
    }

    fn put(&mut self, key: (u64, u32, u32), gpu: Option<u64>) {
        self.store(key, false, gpu);
    }

    /// [`Self::get`] of `key`'s answer of this kind.
    fn lookup(&mut self, list: (u64, u64), key: (u64, u32, u32), table: bool) -> Option<Option<u64>> {
        if self.list != list || self.generation == 0 {
            self.list = list;
            self.forget();
        }
        let set = Self::set(key, table);
        let want = self.generation << 2 | u64::from(table);
        let ways = self.slots.get_mut(set..set + 2)?;
        let s = ways.iter_mut().find(|s| s.tag & !2 == want && s.key == key)?;
        s.tag |= 2;
        Some((s.answer != DirectSlot::NONE).then_some(s.answer))
    }

    /// [`Self::put`] of an answer of this kind: in a way of its set that is not this
    /// generation's or is cold; with both hot, neither is (and it is not kept).
    fn store(&mut self, key: (u64, u32, u32), table: bool, answer: Option<u64>) {
        if self.slots.is_empty() {
            self.slots.resize(DIRECT_SLOTS, DirectSlot::default());
        }
        if self.generation == 0 {
            self.forget();
        }
        let set = Self::set(key, table);
        let generation = self.generation;
        let ways = &mut self.slots[set..set + 2];
        let stale = |s: &DirectSlot| s.tag >> 2 != generation;
        let cold = |s: &DirectSlot| stale(s) || s.tag & 2 == 0;
        // Newest in way 0: a cold way 0 is kept by moving it into way 1 when that is
        // cold too, so of two cold answers the older goes first.
        if cold(&ways[1]) {
            ways[1] = ways[0];
        } else if !cold(&ways[0]) {
            // Both hot: neither is pushed out by a key seen once; both lose their mark.
            ways.iter_mut().for_each(|s| s.tag &= !2);
            return;
        }
        ways[0] = DirectSlot { tag: generation << 2 | u64::from(table), key, answer: answer.unwrap_or(DirectSlot::NONE) };
    }

    /// Forgets every answer.
    fn forget(&mut self) {
        self.generation += 1;
    }

    /// The first slot of `key`'s set of two: its words mixed (splitmix64's finalizer),
    /// the top bits, so keys at a stride (views 256 bytes apart) spread as random ones do.
    fn set((address, size, end): (u64, u32, u32), table: bool) -> usize {
        let mut h = address.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (u64::from(size) << 32 | u64::from(end)).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
            ^ u64::from(table);
        h ^= h >> 30;
        h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
        h ^= h >> 31;
        ((h >> (64 - (DIRECT_SLOTS / 2).trailing_zeros())) as usize) * 2
    }
}

const _: () = assert!(DIRECT_SLOTS.is_power_of_two() && std::mem::size_of::<DirectSlot>() == 32);

/// A root SRV of a table's constant view reads in place what the view's raw
/// view in a list read (`raw_at`): its size rounded up to 256 bytes, within
/// the buffer; past those, zeros.
#[test]
fn direct_constants_read_in_place_what_a_list_read() {
    use DirectPlan::{InPlace, Padded};
    use DirectSource::*;
    // 16 bytes of view, a shader reading 256: within the list's 256-byte rounding.
    for source in [Card, Copied, Cpu] {
        assert_eq!(direct_plan(source, 1 << 20, 16, 256), InPlace, "{source:?}");
    }
    // Reading 512: past 256 the list read zeros, so the view is copied with zeros after
    // its 16 bytes; on the card for bytes on the card (the PR's first head read on).
    assert_eq!(direct_plan(Copied, 1 << 20, 16, 512), Padded { copy: 16, on_card: true });
    assert_eq!(direct_plan(Card, 1 << 20, 16, 512), Padded { copy: 16, on_card: true });
    assert_eq!(direct_plan(Cpu, 1 << 20, 16, 512), Padded { copy: 16, on_card: false });
    // The heap view reads on to the buffer's end; past it, a copy.
    assert_eq!(direct_plan(Heap, 4096, 16, 4096), InPlace);
    assert_eq!(direct_plan(Heap, 100, 16, 512), Padded { copy: 16, on_card: true });
}

/// [`direct_plan`] against what a list read, byte by byte: for every view size and
/// every end a shader reads (1..=64 KiB each), each source and the buffer room around
/// them, every byte read holds what the list's raw view read there (the view's bytes,
/// fresh; past its 256-byte rounding zeros; never past the buffer), and the view is
/// copied only where reading in place would not. Planted bugs show the check fails.
#[cfg(test)]
mod direct_plan_tests {
    use super::{DirectPlan, DirectSource, direct_plan};
    use DirectSource::{Card, Copied, Cpu, Heap};

    /// What byte `x` of a root SRV's read holds.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Val {
        /// The view's own byte, as fresh as the list's.
        Src,
        /// The buffer's byte past the view's size.
        Buf,
        Zero,
        /// The view's byte from title memory where the card holds it (or the reverse).
        Stale,
        /// Past the buffer: a root SRV has no bounds there.
        Oob,
    }

    type Planner = fn(DirectSource, u64, u32, u32) -> DirectPlan;

    const SOURCES: [DirectSource; 4] = [Heap, Card, Copied, Cpu];

    fn read(source: DirectSource, room: u64, size: u64, plan: DirectPlan, x: u64) -> Val {
        match plan {
            DirectPlan::InPlace if x >= room => Val::Oob,
            DirectPlan::InPlace if x < size => Val::Src,
            DirectPlan::InPlace => Val::Buf,
            DirectPlan::Padded { copy, on_card } if x < copy => {
                if on_card != (source == Cpu) {
                    if x < size { Val::Src } else { Val::Buf }
                } else {
                    Val::Stale
                }
            }
            DirectPlan::Padded { .. } => Val::Zero,
        }
    }

    /// What the list's raw view (or the heap view) read at `x`: the view's bytes, then
    /// what lies after them up to the view's reach (or zeros, which a copy writes), then zeros.
    fn allowed(source: DirectSource, room: u64, size: u64, x: u64, v: Val) -> bool {
        let reach = if source == Heap { room } else { size.next_multiple_of(256) };
        if x < size {
            v == Val::Src
        } else if x < reach {
            matches!(v, Val::Buf | Val::Zero)
        } else {
            v == Val::Zero
        }
    }

    /// The rooms (buffer bytes from the view's first) worth trying for `size` and `end`:
    /// each side of every place the reads can change at. A view in a list's buffer has
    /// at least its 256-byte rounding there (`table_constants`, `card_constants_at`).
    fn rooms(source: DirectSource, size: u64, end: u64) -> impl Iterator<Item = u64> {
        let least = if source == Heap { size } else { size.next_multiple_of(256) };
        [least, least + 1, least + 256, end - 1, end, end + 1, 1 << 20].into_iter().filter(move |&r| r >= least)
    }

    /// Whether `planner` is right at (`source`, `room`, `size`, `end`), with no text for a
    /// counterexample ([`check`] says it): billions of them for a planted bug.
    fn holds(planner: Planner, source: DirectSource, room: u64, size: u32, end: u32) -> bool {
        check_with(planner, source, room, size, end, false).is_none()
    }

    /// A counterexample to `planner` at (`source`, `room`, `size`, `end`), if any.
    fn check(planner: Planner, source: DirectSource, room: u64, size: u32, end: u32) -> Option<String> {
        check_with(planner, source, room, size, end, true)
    }

    /// [`check`], saying why only with `say` (else an empty text). The reads hold one
    /// kind of value between the places checked, so those are all of them.
    fn check_with(planner: Planner, source: DirectSource, room: u64, size: u32, end: u32, say: bool) -> Option<String> {
        let plan = planner(source, room, size, end);
        let (s, e) = (u64::from(size), u64::from(end));
        let copy = match plan {
            DirectPlan::Padded { copy, .. } => {
                if e - copy.min(e) > 1 << 16 {
                    return Some(if say { format!("{plan:?}: {} bytes of zeros, past the zero buffer", e - copy) } else { String::new() });
                }
                copy
            }
            DirectPlan::InPlace => 0,
        };
        let rs = s.next_multiple_of(256);
        let places = [0, s - 1, s, rs - 1, rs, room.saturating_sub(1), room, copy.saturating_sub(1), copy, e - 1];
        let wrong = |p: DirectPlan| places.iter().copied().filter(|&x| x < e).find(|&x| !allowed(source, room, s, x, read(source, room, s, p, x)));
        if let Some(x) = wrong(plan) {
            if !say {
                return Some(String::new());
            }
            return Some(format!(
                "{source:?} room {room} size {size} end {end}: {plan:?} reads {:?} at byte {x}",
                read(source, room, s, plan, x)
            ));
        }
        if plan != DirectPlan::InPlace && wrong(DirectPlan::InPlace).is_none() {
            if !say {
                return Some(String::new());
            }
            return Some(format!("{source:?} room {room} size {size} end {end}: {plan:?} where in place reads what a list read"));
        }
        None
    }

    /// Checks `planner` for every size in `sizes` against every end in `ends` (all
    /// sources, the rooms of [`rooms`]) on every core: the cases checked, the
    /// counterexamples and the first one.
    fn sweep(planner: Planner, sizes: &[u32], ends: &[u32]) -> (u64, u64, Option<String>) {
        let threads = std::thread::available_parallelism().map_or(8, |n| n.get());
        let chunk = sizes.len().div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let runs: Vec<_> = sizes
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        let (mut cases, mut wrong, mut first) = (0u64, 0u64, None);
                        for &size in part {
                            for &end in ends {
                                for source in SOURCES {
                                    for room in rooms(source, u64::from(size), u64::from(end)) {
                                        cases += 1;
                                        if !holds(planner, source, room, size, end) {
                                            wrong += 1;
                                            if first.is_none() {
                                                first = check(planner, source, room, size, end);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        (cases, wrong, first)
                    })
                })
                .collect();
            runs.into_iter().map(|r| r.join().expect("sweep thread")).fold((0, 0, None), |(c, w, f), (c2, w2, f2)| (c + c2, w + w2, f.or(f2)))
        })
    }

    /// The bugs a check must catch, each a planner one change away from [`direct_plan`].
    fn planted() -> [(&'static str, Planner); 6] {
        fn reach(source: DirectSource, room: u64, size: u64) -> u64 {
            if source == Heap { room } else { room.min(size.next_multiple_of(256)) }
        }
        fn padded(source: DirectSource, size: u32, end: u32) -> DirectPlan {
            DirectPlan::Padded { copy: u64::from(size.min(end)), on_card: source != Cpu }
        }
        [
            // #3458's head (d8cef2c): bytes on the card read on to the buffer's end,
            // and read past it, filled from title memory.
            ("pr head", |source, room, size, end| {
                let reach = if source == Cpu { room.min(u64::from(size).next_multiple_of(256)) } else { room };
                if u64::from(end) <= reach {
                    DirectPlan::InPlace
                } else {
                    DirectPlan::Padded { copy: u64::from(size.min(end)), on_card: false }
                }
            }),
            ("strict <", |source, room, size, end| {
                if u64::from(end) < reach(source, room, u64::from(size)) { DirectPlan::InPlace } else { padded(source, size, end) }
            }),
            ("no 256 rounding", |source, room, size, end| {
                let reach = if source == Heap { room } else { room.min(u64::from(size)) };
                if u64::from(end) <= reach { DirectPlan::InPlace } else { padded(source, size, end) }
            }),
            ("copies to the end", |source, room, size, end| {
                if u64::from(end) <= reach(source, room, u64::from(size)) {
                    DirectPlan::InPlace
                } else {
                    DirectPlan::Padded { copy: u64::from(end), on_card: source != Cpu }
                }
            }),
            ("heap past its buffer", |source, room, size, end| {
                if source == Heap || u64::from(end) <= reach(source, room, u64::from(size)) {
                    DirectPlan::InPlace
                } else {
                    padded(source, size, end)
                }
            }),
            ("cpu bytes copied on the card", |source, room, size, end| match direct_plan(source, room, size, end) {
                DirectPlan::Padded { copy, .. } => DirectPlan::Padded { copy, on_card: true },
                p => p,
            }),
        ]
    }

    /// Sizes and ends around every place the reads change at: 1..=1024, each side of
    /// every 256 bytes, and the top of the 64 KiB a shader reads.
    fn edges() -> Vec<u32> {
        let mut v: Vec<u32> = (1..=1024).collect();
        v.extend((1..=256).flat_map(|k| [256 * k - 1, 256 * k, 256 * k + 1]));
        v.retain(|&x| (1..=1 << 16).contains(&x));
        v.sort_unstable();
        v.dedup();
        v
    }

    #[test]
    fn direct_plan_reads_what_a_list_read_at_the_edges() {
        let edges = edges();
        let (cases, wrong, first) = sweep(direct_plan, &edges, &edges);
        assert_eq!(wrong, 0, "{wrong} of {cases}: {first:?}");
        for (name, planner) in planted() {
            let (_, wrong, _) = sweep(planner, &edges, &edges);
            assert!(wrong > 0, "planted bug not caught: {name}");
        }
    }

    /// Every size and every end, 1..=64 KiB each (2^32 pairs, all sources and rooms):
    /// `cargo test --release -p larp-gpu direct_plan_reads_what_a_list_read_everywhere -- --ignored --nocapture`.
    #[test]
    #[ignore = "exhaustive: minutes in release"]
    fn direct_plan_reads_what_a_list_read_everywhere() {
        let all: Vec<u32> = (1..=1 << 16).collect();
        let t = std::time::Instant::now();
        let (cases, wrong, first) = sweep(direct_plan, &all, &all);
        println!("direct_plan: {cases} cases, {wrong} wrong, {:.0?}", t.elapsed());
        assert_eq!(wrong, 0, "{first:?}");
        for (name, planner) in planted() {
            let (cases, wrong, first) = sweep(planner, &all, &all);
            println!("planted {name:>28}: {wrong} of {cases} wrong, first {first:?}");
            assert!(wrong > 0, "planted bug not caught: {name}");
        }
    }
}

/// A root SRV of a table's constant entry reads a constant view's bytes, or a
/// buffer view's from its first element as a list's raw read of its slot did,
/// no more than the shader reads; nothing for a view of another kind.
#[test]
fn direct_constants_read_a_buffer_view_at_a_constant_entry_raw() {
    assert_eq!(direct_bytes(&View::Constant(0x2000, 512), 48), Some((0x2000, 512)));
    // A raw view of title memory at 0x10000, from element 4 (16 bytes in), 64 elements.
    let mut desc = [0u32; 16];
    desc[1] = D3D12_SRV_DIMENSION_BUFFER.0 as u32;
    (desc[4], desc[6], desc[8]) = (4, 64, D3D12_BUFFER_SRV_FLAG_RAW.0 as u32);
    desc[10] = 0x10000;
    let mut resource = [0u32; 14];
    resource[0] = 1;
    let view = View::Placed(false, resource, desc);
    assert_eq!(direct_bytes(&view, 48), Some((0x10010, 48)));
    assert_eq!(direct_bytes(&view, 1024), Some((0x10010, 256)));
    assert_eq!(direct_bytes(&View::Sampler([0; 13]), 48), None);
}

/// A root SRV of a table's constant view is resolved once per host list
/// refresh epoch (`HostList::refresh_key`), and again for another list, after
/// the list's reset (a fresh id), or once its refreshes were emptied (a title
/// copy, deferred work: bytes it read may have moved).
#[test]
fn direct_constants_resolve_once_per_host_list() {
    let mut memo = DirectMemo::default();
    let key = (0x2000, 512, 48);
    assert_eq!(memo.get((7, 0), key), None);
    memo.put(key, Some(0xA000));
    assert_eq!(memo.get((7, 0), key), Some(Some(0xA000)));
    assert_eq!(memo.get((7, 0), (0x2000, 512, 64)), None);
    memo.put((0x3000, 16, 16), None);
    assert_eq!(memo.get((7, 0), (0x3000, 16, 16)), Some(None));
    assert_eq!(memo.get((8, 0), key), None);
    assert_eq!(memo.get((7, 0), key), None);
    // The same list at a new refresh epoch resolves again.
    memo.put(key, Some(0xA000));
    assert_eq!(memo.get((7, 1), key), None);
    memo.put(key, Some(0xB000));
    assert_eq!(memo.get((7, 1), key), Some(Some(0xB000)));
    // Forgotten at a draw state's clear.
    memo.forget();
    assert_eq!(memo.get((7, 1), key), None);
}

/// [`DirectMemo`] keeps its memory however many views a list names (a long list of a
/// million distinct views here); an answer it gives is always the one put for its key
/// in this generation, never another key's (a later key may push it out); and its sets
/// spread keys at a stride as random ones (two-way, oldest out: about 1 - 2/e² of the last N kept).
#[test]
fn direct_memo_memory_is_fixed_and_answers_only_its_own_keys() {
    let view = |k: u64| (0x1_0000 + 256 * k, 16 + (k % 7) as u32 * 16, 48);
    let list = (9, 0);
    let mut memo = DirectMemo::default();
    for k in 0..1_000_000u64 {
        assert_eq!(memo.get(list, view(k)), None, "{k}: a key never put");
        memo.put(view(k), Some(k));
        if let Some(answer) = memo.get(list, view(k)) {
            assert_eq!(answer, Some(k), "{k}: another key's answer");
        }
        assert_eq!((memo.slots.len(), memo.slots.capacity()), (DIRECT_SLOTS, DIRECT_SLOTS));
    }
    // Put only (none found again, so none hot): the last N keys in N slots.
    let mut memo = DirectMemo::default();
    let _ = memo.get(list, view(0));
    for k in 0..1_000_000u64 {
        memo.put(view(k), Some(k));
    }
    let n = DIRECT_SLOTS as u64;
    let kept = (1_000_000 - n..1_000_000).filter(|&k| memo.get(list, view(k)) == Some(Some(k))).count();
    assert!(kept * 100 >= DIRECT_SLOTS * 70, "{kept} of {DIRECT_SLOTS} kept: the sets do not spread strided keys");
    assert_eq!(std::mem::size_of::<DirectSlot>() * DIRECT_SLOTS, 32 << 10);
}

/// Lookup cost, hits and memory of [`DirectMemo`] against the `FastMap` it replaced, in
/// two patterns: every view of a long list in turn 16 times (the worst for a cache of
/// fixed size); and draws of a scene, each reading 4 views every draw shares (64 of
/// them) and 12 of its object's own, which the next draw (its other stage) reads again:
/// `cargo test --release -p larp-gpu direct_memo_against_a_map -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn direct_memo_against_a_map() {
    fn run(name: &str, keys: &[(u64, u32, u32)], shared: impl Fn(usize) -> bool) {
        let t = std::time::Instant::now();
        let mut memo = DirectMemo::default();
        let (mut hits, mut shared_hits, mut shared_n) = (0u64, 0u64, 0u64);
        for (i, &key) in keys.iter().enumerate() {
            let hit = memo.get((1, 0), key).is_some();
            if !hit {
                memo.put(key, Some(key.0));
            }
            hits += u64::from(hit);
            if shared(i) {
                shared_n += 1;
                shared_hits += u64::from(hit);
            }
        }
        let direct = t.elapsed();
        let t = std::time::Instant::now();
        let mut map: crate::host::FastMap<(u64, u32, u32), Option<u64>> = Default::default();
        let mut map_hits = 0u64;
        for &key in keys {
            match map.get(&key) {
                Some(_) => map_hits += 1,
                None => {
                    map.insert(key, Some(key.0));
                }
            }
        }
        let mapped = t.elapsed();
        let n = keys.len() as f64;
        println!(
            "{name:<34} cache {:>4.1} ns, {:>5.1}% hits ({:>5.1}% of shared), {} KiB | map {:>4.1} ns, {:>5.1}% hits, {:>6} KiB kept",
            direct.as_nanos() as f64 / n,
            100.0 * hits as f64 / n,
            if shared_n > 0 { 100.0 * shared_hits as f64 / shared_n as f64 } else { 0.0 },
            memo.slots.capacity() * std::mem::size_of::<DirectSlot>() >> 10,
            mapped.as_nanos() as f64 / n,
            100.0 * map_hits as f64 / n,
            map.capacity() * (std::mem::size_of::<((u64, u32, u32), Option<u64>)>() + 1) >> 10,
        );
    }
    let view = |k: u64| (0x1_0000 + 256 * k, 64, 48);
    for views in [256u64, 4096, 65_536, 1 << 20] {
        let keys: Vec<_> = (0..16).flat_map(|_| (0..views).map(view)).collect();
        run(&format!("{views} views in turn x16"), &keys, |_| false);
    }
    for draws in [1_000u64, 10_000, 100_000] {
        let mut keys = Vec::new();
        for d in 0..draws {
            for j in 0..4 {
                keys.push(view((d * 7 + j * 13) % 64));
            }
            // The object's own 12, read by this draw and the next.
            let object = d / 2;
            for j in 0..12 {
                keys.push(view(1_000 + object * 12 + j));
            }
        }
        run(&format!("{draws} draws, 4 shared + 12 own"), &keys, |i| i % 16 < 4);
    }
}

#[cfg(test)]
mod names_the_same_tests {
    use super::{OWED, names_the_same, sized_for};
    use crate::tablefill::{CBV, CLASS_SHIFT, SRV, UAV};

    fn entry(k: u32, class: u32) -> u32 {
        k | class << CLASS_SHIFT
    }

    #[test]
    fn the_same_entries_with_a_record_each_carry() {
        let now = [entry(0, SRV), entry(1, SRV), entry(4, UAV), entry(7, CBV)];
        // (The list before keeps its entries' other bits: they are not the shape.)
        let before =
            [entry(0, SRV) | OWED, entry(1, SRV), entry(4, UAV) | 1 << 30, entry(7, CBV)];
        assert!(names_the_same(&now, &before, 4));
        assert!(names_the_same(&[], &[], 0));
    }

    #[test]
    fn another_index_class_or_length_does_not_carry() {
        let now = [entry(0, SRV), entry(1, SRV)];
        assert!(!names_the_same(&now, &[entry(0, SRV), entry(2, SRV)], 2));
        assert!(!names_the_same(&now, &[entry(0, SRV), entry(1, UAV)], 2));
        assert!(!names_the_same(&now, &[entry(0, SRV)], 2));
    }

    /// Issue 3844: seven entries and seven before them, with six records,
    /// was built from the list before and wrote a seventh record.
    #[test]
    fn a_list_before_short_of_records_does_not_carry() {
        let now: Vec<u32> = (0..7).map(|k| entry(k, SRV)).collect();
        assert!(!names_the_same(&now, &now, 6));
        assert!(!names_the_same(&now, &now, 8));
        assert!(names_the_same(&now, &now, 7));
    }

    /// The words and the places are read and written by an entry's index
    /// in the same build: a list before whose sizes are not a whole build's
    /// for the table does not carry either.
    #[test]
    fn words_or_places_of_another_size_do_not_carry() {
        assert!(sized_for(7, 7, 7));
        assert!(sized_for(0, 1, 1));
        assert!(!sized_for(7, 6, 6));
        assert!(!sized_for(7, 8, 8));
        assert!(!sized_for(7, 7, 6));
        assert!(!sized_for(0, 0, 0));
    }
}

#[cfg(test)]
mod sampler_table_once_tests {
    use super::{Arg, State};

    /// The immediate samplers' table is one value for every draw of a root signature:
    /// sent with the first, not again; again after the root signature is set again
    /// (which a change of the descriptor heaps forces), for another table, and apart
    /// for graphics and compute.
    #[test]
    fn a_table_the_list_has_is_not_sent_again() {
        let mut state = State::default();
        state.bind_root_if_changed(false, 1, || {});
        assert!(state.sent.note(false, 3, Arg::Table, 0x1000));
        for _ in 0..3 {
            assert!(!state.sent.note(false, 3, Arg::Table, 0x1000));
        }
        // Another parameter (the second stage's table) is its own argument.
        assert!(state.sent.note(false, 7, Arg::Table, 0x1000));
        assert!(!state.sent.note(false, 7, Arg::Table, 0x1000));
        // Another heap's table at the same parameter.
        assert!(state.sent.note(false, 3, Arg::Table, 0x2000));
        // A view's address of the same number is not the table.
        assert!(state.sent.note(false, 3, Arg::Srv, 0x2000));
        assert!(state.sent.note(false, 3, Arg::Table, 0x2000));
        // The compute bind point has its own arguments.
        state.bind_root_if_changed(true, 1, || {});
        assert!(state.sent.note(true, 3, Arg::Table, 0x2000));
        assert!(!state.sent.note(false, 3, Arg::Table, 0x2000));
        // The root signature set again: the list has no argument.
        state.bind_root_if_changed(false, 2, || {});
        assert!(state.sent.note(false, 3, Arg::Table, 0x2000));
        assert!(!state.sent.note(true, 3, Arg::Table, 0x2000));
    }
}

#[cfg(test)]
mod constant_span_tests {
    use super::{State, constant_span};

    #[test]
    fn root_changes_and_list_reset_invalidate_cached_words() {
        let mut state = State::default();
        let a = [1, 2, 3, 4];
        let b = [1, 9, 3, 4];
        // Stand in only for the D3D12 call. Use the real signature cache,
        // invalidation operations and range selection on both bind points.
        state.bind_root_if_changed(false, 1, || {});
        state.bind_root_if_changed(true, 1, || {});
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
        assert_eq!(state.sent.update_constants(false, 1, &a), 0..4);
        assert_eq!(state.sent.update_constants(true, 0, &a), 0..4);
        state.bind_root_if_changed(false, 1, || panic!("same signature rebound"));
        assert_eq!(state.sent.update_constants(false, 0, &b), 1..2);
        assert_eq!(state.sent.update_constants(false, 0, &b), 0..0);

        // An isolated word write invalidates just its parameter.
        state.sent.forget(false, 0);
        assert_eq!(state.sent.update_constants(false, 0, &b), 0..4);
        assert_eq!(state.sent.update_constants(false, 1, &a), 0..0);

        // A graphics signature change leaves the compute arguments intact.
        state.bind_root_if_changed(false, 2, || {});
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
        assert_eq!(state.sent.update_constants(false, 1, &a), 0..4);
        assert_eq!(state.sent.update_constants(true, 0, &b), 1..2);
        state.host_compute_lost();
        state.bind_root_if_changed(true, 1, || {});
        assert_eq!(state.sent.update_constants(true, 0, &b), 0..4);
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..0);

        // Reset and reuse the same list, signatures and values.
        state.reset(std::ptr::null());
        state.bind_root_if_changed(false, 2, || {});
        state.bind_root_if_changed(true, 1, || {});
        assert_eq!(state.sent.update_constants(false, 0, &a), 0..4);
        assert_eq!(state.sent.update_constants(true, 0, &b), 0..4);
    }

    #[test]
    fn root_invalidation_and_constant_span() {
        let a = [1, 2, 3, 4, 5, 6];
        let b = [1, 7, 3, 8, 5, 6];
        assert_eq!(constant_span(None, &a), 0..6);
        assert_eq!(constant_span(Some(&a[..3]), &a), 0..6);
        assert_eq!(constant_span(Some(&a), &a), 0..0);
        assert_eq!(constant_span(Some(&a), &b), 1..4);
    }
    #[test]
    fn changing_constants_reconstruct_every_word() {
        let mut seed = 23u64;
        for len in 1..=64 {
            let mut old = vec![0; len];
            for i in 0..500 {
                let mut new = old.clone();
                for _ in 0..i % 9 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    new[(seed >> 32) as usize % len] = seed as u32;
                }
                let r = constant_span((i % 13 != 0).then_some(old.as_slice()), &new);
                if i % 13 == 0 {
                    assert_eq!(r, 0..len);
                }
                old[r.clone()].copy_from_slice(&new[r]);
                assert_eq!(old, new);
            }
        }
    }
}

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

/// A root shader resource view with fewer than `tail` bytes behind `address` in the buffer it
/// would be bound in ([`State::root_srv`], `larp_shader::emit::ROOT_VIEW_TAIL`): the `left`
/// bytes there are, then zeros up to `tail`, in memory of the list's, as [`root_view`] copies
/// a constant buffer that is not on 256 bytes: on the card for memory the card owns (title
/// memory may not have its bytes yet), filled from title memory otherwise and for a block the
/// list handed out (`shadow`: none). For a shader that adds the `bias` bytes its view begins
/// early by (`biased`), the copy begins that early, as the view in place does; None, for
/// zeros, for one that adds nothing to a view not on 16 bytes.
fn root_srv_padded(
    list: &HostList,
    shadow: Option<&std::sync::Arc<crate::shadow::Shadow>>,
    address: u64,
    left: u64,
    tail: u64,
    biased: bool,
    bias: u64,
) -> Option<u64> {
    if bias != 0 && !biased {
        once!(address = format_args!("{address:#x}"), "root SRV: not on 16 bytes, it reads zeros");
        return None;
    }
    once!("root SRV: fewer bytes behind it than a translation may read above its loop, it is bound as a copy with zeros after");
    // (The `bias` bytes before the address are the host copy's, as in place.)
    if let Some(s) = shadow
        && s.owned()
        && let Some(gpu) = list.card_constants_padded(s, address - bias, left + bias, tail + bias)
    {
        return Some(gpu);
    }
    let (gpu, to) = list.scratch(tail + bias)?;
    // SAFETY: `tail + bias` bytes of the list's scratch memory, which it holds until its
    // reset; `left` is less than `tail`.
    unsafe {
        std::ptr::write_bytes(to, 0, (tail + bias) as usize);
        list.defer_fill(to.add(bias as usize), address as *const u8, left as usize, crate::host::StepFrom::FillRoot);
    }
    Some(gpu)
}

/// The scratch (or vertex-range) size `rects * factor * stride`, refusing
/// overflow instead of wrapping: a wrapped size would hand the GPU a tiny
/// buffer for a huge draw.
fn rects_scratch_len(rects: u64, factor: u64, stride: u64) -> Option<u64> {
    rects.checked_mul(factor)?.checked_mul(stride)
}

/// Whether a list can be built from the list before it ([`State::stand`]):
/// the layout, read now, names the same entries in the same order (each
/// its index and class), and the list before holds a record for each. The
/// last is the list's own invariant, and a list that breaks it is built
/// whole: a build from it would read and write records it does not have.
fn names_the_same(entries: &[u32], before: &[u32], records: usize) -> bool {
    const SHAPE: u32 = crate::tablefill::INDEX | 3 << crate::tablefill::CLASS_SHIFT;
    entries.len() == before.len()
        && records == entries.len()
        && entries.iter().zip(before).all(|(e, old)| (e ^ old) & SHAPE == 0)
}

/// Whether the words of the list before, and the places of their entries,
/// are sized as a whole build sizes them for a table of `count` slots (a
/// word and a place for each slot, one of each for an empty table). A build
/// from the list before reads and writes both by an entry's index, so a
/// list whose sizes are others is built whole, as one short of records is.
fn sized_for(count: u32, words: usize, at: usize) -> bool {
    words == count.max(1) as usize && at == words
}

/// Whether the vertex range `[first, first + count)` fits a buffer of `size`
/// bytes at `stride` bytes per vertex. The sum is taken in u64: added in u32,
/// `first + count` wraps, and a wrapped range would hand the GPU a tiny
/// vertex span for a huge draw.
fn vertices_fit(first: u32, count: u32, stride: u64, size: u64) -> bool {
    let last = u64::from(first) + u64::from(count);
    match last.checked_mul(stride) {
        Some(len) => len <= size,
        None => false,
    }
}

fn set(roots: &mut Vec<Root>, slot: u32, root: Root) {
    let slot = slot as usize;
    if roots.len() <= slot {
        roots.resize(slot + 1, Root::None);
    }
    roots[slot] = root;
}

impl State {
    fn bind_root_if_changed(&mut self, compute: bool, root: usize, set: impl FnOnce()) {
        if self.host_roots[usize::from(compute)] != root {
            set();
            self.host_roots[usize::from(compute)] = root;
            self.sent.begin(compute);
        }
    }

    pub(crate) fn reset(&mut self, pipeline: This) {
        if !std::mem::take(&mut self.recycled_clean) {
            self.clear();
        }
        self.pipeline = pipeline as usize;
    }

    /// Marks this draw state dirty so the next [`Self::reset`] runs a full
    /// [`Self::clear`] instead of skipping it.
    #[inline]
    pub(crate) fn mark_used(&mut self) {
        self.recycled_clean = false;
    }

    /// Clears this state for `SPARE_STATES` reuse and marks it clean so an
    /// untouched [`Self::reset`] avoids a duplicate [`Self::clear`].
    pub(crate) fn clear_for_recycle(&mut self) {
        self.clear();
        self.recycled_clean = true;
    }

    /// What dropping it and taking `State::default()` did, keeping the
    /// containers' capacity (`crate::host::Reuse`): the dynamic slots given
    /// back first, as [`Drop`] does, then each field in the order of its
    /// declaration, the order they were dropped in (what the slots showed,
    /// `held`, the state's place in the order of lists and the root slots'
    /// copies, goes after the slots).
    pub(crate) fn clear(&mut self) {
        use crate::host::Reuse;
        let State {
            hud_radar_group,
            pipeline,
            heaps,
            graphics,
            compute,
            vertex,
            index,
            targets,
            depth,
            targets_key,
            depth_state,
            targets_noted,
            topology,
            topology_set,
            target_handles,
            depth_handle,
            targets_set,
            target_views,
            depth_view,
            viewports,
            scissors,
            hud_scissors,
            blend,
            stencil,
            depth_bounds,
            quad_mask,
            quad_classed,
            quad_bits,
            #[cfg(feature = "diagnostics")]
            quad_unused,
            #[cfg(feature = "diagnostics")]
            views,
            host_pipeline,
            host_roots,
            sent: _,
            host_heaps,
            heap_tables,
            dynamic,
            held,
            live,
            seen,
            root_uav_slots,
            table_slots,
            persistent,
            built_pool,
            lent,
            singles,
            list_views,
            byte_views,
            root_same,
            tables_gone,
            upload_blocks,
            part,
            scratch,
            memo,
            direct,
            input_vertex,
            input_index,
            input_copies,
            recycled_clean,
        } = self;
        for &(heap, first, n) in dynamic.iter() {
            crate::descriptor::release_dynamic(heap, first, n);
        }
        *hud_radar_group = 0;
        *pipeline = 0;
        *heaps = [0; 2];
        graphics.reuse();
        compute.reuse();
        *vertex = [VertexView::default(); 32];
        *index = IndexView::default();
        targets.reuse();
        *depth = 0;
        *targets_key = 0;
        *depth_state = 0;
        *targets_noted = None;
        *topology = 0;
        *topology_set = false;
        target_handles.reuse();
        *depth_handle = 0;
        *targets_set = false;
        target_views.reuse();
        *depth_view = None;
        viewports.reuse();
        scissors.reuse();
        hud_scissors.reuse();
        *blend = None;
        *stencil = None;
        *depth_bounds = None;
        *quad_mask = None;
        *quad_classed = None;
        *quad_bits = 0;
        #[cfg(feature = "diagnostics")]
        {
            *quad_unused = false;
        }
        #[cfg(feature = "diagnostics")]
        views.reuse();
        *host_pipeline = 0;
        *host_roots = [0; 2];
        *host_heaps = [0; 2];
        *heap_tables = [(0, [0; 2], 0); 2];
        dynamic.reuse();
        held.reuse();
        live.end();
        seen.clear();
        root_uav_slots.reuse();
        // (Kept with bounded vectors' room: a list reset forgets them.)
        table_slots.iter_mut().flatten().for_each(SlotTable::forget);
        for (_, mut b) in persistent.drain() {
            b.reuse();
            if built_pool.len() < BUILT_POOL_MOST {
                built_pool.push(b);
            }
        }
        persistent.reuse();
        if let Some(b) = lent.as_mut() {
            b.reuse();
        }
        singles.0 = 0;
        singles.1.reuse();
        list_views.reuse();
        byte_views.reuse();
        root_same.clear();
        *tables_gone = false;
        upload_blocks.reuse();
        *part = 0;
        scratch.clear();
        memo.clear();
        direct.forget();
        *input_vertex = None;
        *input_index = None;
        input_copies.reuse();
        *recycled_clean = false;
    }

    /// The list handed `[at, at + len)` out to the title (`list.rs`,
    /// `allocate_upload`).
    pub(crate) fn upload_block(&mut self, at: u64, len: u64) {
        if len > 0 {
            self.upload_blocks.push(UploadBlock { start: at, len, copy: None });
        }
    }

    /// Whether `address` lies in a block the list handed out.
    fn in_upload_block(&self, address: u64) -> bool {
        self.upload_blocks.iter().any(|b| b.start <= address && address - b.start < b.len)
    }

    /// For a root view at `address` inside a block the list handed out:
    /// the buffer of `list`'s upload memory that holds the block's bytes,
    /// the offset of `address` there, its host GPU address and the bytes
    /// of the block from there on. The bytes are filled when the list is
    /// submitted, once per block and host list.
    fn upload_view(&mut self, list: &HostList, address: u64) -> Option<(ID3D12Resource, u64, u64, u64)> {
        let block = self.upload_blocks.iter_mut().find(|b| b.start <= address && address - b.start < b.len)?;
        if block.copy.is_none() {
            let (buffer, offset, gpu, to) = list.scratch_view(block.len)?;
            list.defer_fill(to, block.start as *const u8, block.len as usize, crate::host::StepFrom::FillUpload);
            block.copy = Some((buffer.to_owned(), offset, gpu));
        }
        let (buffer, offset, gpu) = block.copy.as_ref()?;
        let into = address - block.start;
        #[cfg(feature = "diagnostics")]
        {
            UPLOAD_VIEWS[0].fetch_add(1, Ordering::Relaxed);
            UPLOAD_VIEWS[1].fetch_add(block.len - into, Ordering::Relaxed);
        }
        Some((buffer.clone(), offset + into, gpu + into, block.len - into))
    }

    /// The title's topology; console-only ones become host lists (see
    /// [`crate::primitive`]).
    fn cache_topology(&mut self, topology: u32) -> bool {
        if self.topology_set && self.topology == topology {
            return false;
        }
        self.topology = topology;
        self.topology_set = true;
        true
    }

    pub(crate) fn set_topology(&mut self, list: &HostList, topology: u32) {
        if self.cache_topology(topology) {
            emit_topology(list, topology);
        }
    }

    pub(crate) fn set_pipeline(&mut self, pipeline: This) {
        self.pipeline = pipeline as usize;
        // A pipeline set puts its own sample mask back on the four pixels of
        // the quad.
        #[cfg(feature = "diagnostics")]
        if std::mem::take(&mut self.quad_unused) {
            quad_count(QuadN::ResetUnused, 1);
        }
        self.quad_mask = None;
        self.quad_classed = None;
    }

    /// The title's quad sample mask (slot 142, vt+0x470): sixteen bits of
    /// sample enables for each pixel of a 2 x 2 quad, from the low bits up the
    /// pixels at (x even, y even), (x odd, y even), (x even, y odd) and (x odd,
    /// y odd) of the window. In place of the pipeline's sample mask until the
    /// next pipeline set. (The order of the four is inferred from the
    /// hardware's layout of these masks, not read in code.)
    pub(crate) fn set_quad_mask(&mut self, mask: u64) {
        self.quad_mask = Some(mask);
        self.quad_classed = None;
        #[cfg(feature = "diagnostics")]
        {
            quad_count(QuadN::Set, 1);
            if mask != u64::MAX {
                quad_count(QuadN::SetOther, 1);
                self.quad_unused = true;
            }
            quad_value_seen(mask);
        }
    }

    /// What the quad sample mask does to a draw with `p`.
    fn quad_class(&mut self, p: &HostPipeline) -> Quad {
        let Some(mask) = self.quad_mask else {
            return Quad::Whole;
        };
        // The mask and the pipeline's samples and sample mask say it all: kept
        // until the title sets either.
        let key = std::ptr::from_ref(p) as usize;
        if let Some((k, class)) = self.quad_classed
            && k == key
        {
            return class;
        }
        let class = Self::quad_class_of(mask, p);
        self.quad_classed = Some((key, class));
        class
    }

    fn quad_class_of(mask: u64, p: &HostPipeline) -> Quad {
        // Only the target's samples count: bit 0 alone for one sample.
        let all = if p.samples >= 16 { 0xffff } else { (1u32 << p.samples) - 1 };
        let fields = [0, 1, 2, 3].map(|i| (mask >> (16 * i)) as u32 & all);
        if fields.iter().all(|&f| f == p.sample_mask & all) {
            return Quad::Whole;
        }
        let pixels = fields.iter().enumerate().fold(0, |b, (i, &f)| b | u32::from(f != 0) << i);
        Quad::Pixels(pixels, fields.iter().any(|&f| f != 0 && f != all))
    }

    /// Whether a draw with resolved pipeline `p` has a quad sample mask that
    /// enables no pixel and a first stage that stores nothing (skipped without
    /// recording, dropping, or notifying occlusion queries).
    fn is_masked_out(&mut self, p: &HostPipeline) -> bool {
        if self.quad_mask.is_none() {
            return false;
        }
        let out = matches!(self.quad_class(p), Quad::Pixels(0, _))
            && !p.stages.first().is_some_and(|s| s.translated().stores || s.translated().stores_images);
        #[cfg(feature = "diagnostics")]
        if out {
            quad_count(QuadN::Skipped, 1);
            self.quad_used();
        }
        out
    }

    /// Warm fast-path check for [`State::is_masked_out`] without blocking or
    /// queuing a cold pipeline. When `self.pipeline` is still cold, `prepare_for`
    /// and `execute_indirect` re-check `is_masked_out(p)` right after
    /// `host_pipeline` resolves it so masked-out draws never leak into
    /// `quad_pipeline` or draw whole pixels.
    fn masked_out(&mut self) -> bool {
        if self.quad_mask.is_none() {
            return false;
        }
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return false;
        };
        self.is_masked_out(p)
    }

    /// The host pipeline a draw with `p`, the bound pipeline's, runs with:
    /// its quad mask variant (`crate::pipeline::quad_pipeline`) when the quad
    /// sample mask leaves out pixels of the quad, with their bits for its
    /// pixel stage; `p` itself otherwise, and while the variant is being made
    /// or when it cannot be (drawn whole, as without the mask).
    fn quad_pipeline<'p>(&mut self, p: &'p HostPipeline) -> &'p HostPipeline {
        #[cfg(feature = "diagnostics")]
        if self.quad_mask.is_some() {
            self.quad_used();
        }
        let Quad::Pixels(pixels, _partial) = self.quad_class(p) else {
            return p;
        };
        #[cfg(feature = "diagnostics")]
        {
            quad_count(QuadN::Pixels0 as usize + pixels.count_ones() as usize, 1);
            if _partial {
                quad_count(QuadN::Partial, 1);
            }
        }
        match crate::pipeline::quad_pipeline(self.pipeline as This) {
            // (the same geometry stage, or none, as the draw was checked for)
            Some(v) if v.rects == p.rects && v.mesh == p.mesh => {
                #[cfg(feature = "diagnostics")]
                quad_count(QuadN::Variant, 1);
                self.quad_bits = pixels;
                v
            }
            _ => {
                #[cfg(feature = "diagnostics")]
                quad_count(QuadN::Whole, 1);
                p
            }
        }
    }

    /// Diagnostics: a draw used the quad sample mask set last.
    #[cfg(feature = "diagnostics")]
    fn quad_used(&mut self) {
        if std::mem::take(&mut self.quad_unused) {
            quad_count(QuadN::UsedSets, 1);
        }
    }

    pub(crate) fn set_heaps(&mut self, heaps: &[This]) {
        self.heaps = [0; 2];
        self.heap_tables = Default::default();
        for &h in heaps {
            if !h.is_null() {
                let samplers = crate::descriptor::heap(h).samplers();
                self.heaps[usize::from(samplers)] = h as usize;
            }
        }
    }

    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute {
            &mut self.compute
        } else {
            &mut self.graphics
        }
    }

    /// The title binds the view table at `handle` at root parameter `slot`:
    /// the slot takes what describes it (`crate::tablefill`). A table the
    /// thread has just filled is a new table with that fill's layout,
    /// whatever the slot had. With no fill before it, the address the slot
    /// had last is the table it had (the title binds a table again with no
    /// fill only within the list it filled it in) and nothing changes;
    /// another address is a persistent table's or nothing described it,
    /// and a slot nothing described asks again at its next bind (the
    /// persistent tables are read once the title has made them).
    pub(crate) fn set_table(&mut self, compute: bool, slot: u32, handle: u64) {
        self.set_table_noted(compute, slot, handle, crate::tablefill::noted(handle));
    }

    /// [`Self::set_table`] with the fill noted taken already
    /// (`crate::tablefill::noted`, on the thread that filled it: a list
    /// written down is translated on another, `crate::list::thin`).
    pub(crate) fn set_table_noted(&mut self, compute: bool, slot: u32, handle: u64, noted: Option<u64>) {
        let slots = &mut self.table_slots[usize::from(compute)];
        let s = slot as usize;
        if slots.len() <= s {
            slots.resize_with(s + 1, SlotTable::default);
        }
        let at = &mut slots[s];
        if let Some(layout) = noted {
            // (Whether the list of the fill before stands: a build from it.)
            at.built.prior = at.built.made;
            (at.table, at.described, at.built.made) = (handle, Described::Transient(layout), false);
        } else if at.table != handle || at.described == Described::None {
            (at.table, at.described, at.built.made) = (handle, crate::tablefill::unfilled(handle), false);
        }
        set(self.roots(compute), slot, Root::Table(handle));
    }

    pub(crate) fn set_view(&mut self, compute: bool, slot: u32, address: u64, size: u64) {
        let address = crate::heapsplit::title_address(address, crate::heapsplit::By::Root);
        set(self.roots(compute), slot, Root::View(address, size));
    }

    pub(crate) fn set_constants(&mut self, compute: bool, slot: u32, values: &[u32], offset: u32) {
        let roots = self.roots(compute);
        let s = slot as usize;
        if !matches!(roots.get(s), Some(Root::Constants(_))) {
            set(roots, slot, Root::Constants(Vec::new()));
        }
        if let Root::Constants(c) = &mut roots[s] {
            let end = offset as usize + values.len();
            if c.len() < end {
                c.resize(end, 0);
            }
            c[offset as usize..end].copy_from_slice(values);
        }
    }

    pub(crate) fn set_vertex_buffers(&mut self, start: u32, views: &[VertexView]) {
        self.input_vertex = None;
        for (i, v) in views.iter().enumerate() {
            if let Some(slot) = self.vertex.get_mut(start as usize + i) {
                *slot = *v;
                slot.address = crate::heapsplit::title_address(v.address, crate::heapsplit::By::Vertices);
            }
        }
    }

    pub(crate) fn clear_vertex_buffers(&mut self, start: u32, count: u32) {
        self.input_vertex = None;
        for slot in self.vertex.iter_mut().skip(start as usize).take(count as usize) {
            *slot = VertexView::default();
        }
    }

    pub(crate) fn set_index_buffer(&mut self, view: Option<&IndexView>) {
        self.input_index = None;
        self.index = view.copied().unwrap_or_default();
        self.index.address = crate::heapsplit::title_address(self.index.address, crate::heapsplit::By::Indices);
    }

    /// Render targets and depth, set on the host list at once.
    pub(crate) fn set_targets(&mut self, list: &HostList, handles: &[u64], depth: u64) {
        if crate::host::host().is_none() {
            return;
        }
        if crate::dlss::rr::asked() {
            crate::dlss::rr::gbuffer::bound(handles, depth);
        }
        self.target_handles.clear();
        self.target_handles.extend_from_slice(handles);
        self.depth_handle = depth;
        self.targets_set = true;
        self.target_views.clear();
        for &h in handles {
            match crate::descriptor::rtv_record(h) {
                Some(record) => self.target_views.push(record),
                None => once!(
                    handle = format_args!("{h:#x}"),
                    "render target: no recorded view"
                ),
            }
        }
        self.depth_view = crate::descriptor::dsv_record(depth);
        if self.depth_view.is_some_and(|record| crate::resource::depth_and_unordered(record.resource)) {
            crate::resource::DEPTH_UNORDERED[1].fetch_add(1, Ordering::Relaxed);
        }
        self.targets_viewed(list);
    }

    /// The targets the title set last, set on `list`: host views of the
    /// views its handles named then.
    fn targets_viewed(&mut self, list: &HostList) {
        let Some(host) = crate::host::host() else {
            return;
        };
        #[cfg(feature = "diagnostics")]
        CELLS_READ.with(|c| c.set((0, 0, 0)));
        self.targets_noted = None;
        self.targets.clear();
        let mut rtvs = std::mem::take(&mut self.scratch.rtvs);
        rtvs.clear();
        for record in &self.target_views {
            let Some(texture) = crate::resource::host_resource(record.resource) else {
                // A typed null view (or a target without a host copy) still
                // takes its slot: left out, the next live target would move
                // into it and the pixel shader's outputs reach the wrong
                // targets.
                // shortcut: a view without a description or a format has no
                // null view to stand for it and is left out, as before.
                let null = record
                    .desc()
                    .filter(|d| d.Format.0 != 0 && d.ViewDimension.0 != 0);
                if let Some(desc) = null {
                    rtvs.push(host.rtv(rtvs.len() as u32, None, Some(&desc)));
                }
                continue;
            };
            self.targets.push(record.resource as usize);
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            rtvs.push(host.rtv(rtvs.len() as u32, Some(texture), record.desc().as_ref()));
        }
        self.depth = 0;
        self.depth_state = DEPTH_WRITE;
        let dsv = self.depth_view.and_then(|record| {
            let texture = crate::resource::host_resource(record.resource)?;
            self.depth = record.resource as usize;
            self.depth_state = depth_state(texture, record.depth_desc().as_ref());
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(record.resource);
            Some(host.dsv(texture, record.depth_desc().as_ref()))
        });
        self.targets_key = self.targets.iter().fold(self.depth as u64, |key, &t| key.rotate_left(17) ^ t as u64) << 2 | 2;
        // SAFETY: an open list; the views were just made.
        unsafe {
            list.list.OMSetRenderTargets(
                rtvs.len() as u32,
                (!rtvs.is_empty()).then_some(rtvs.as_ptr()),
                false,
                dsv.as_ref().map(std::ptr::from_ref),
            )
        };
        self.scratch.rtvs = rtvs;
    }

    /// The bound targets for a zone's name (`crate::cardzones`): the size
    /// of the first one's texture (the depth texture's with none), and how
    /// many there are.
    fn targets_name(&self) -> std::borrow::Cow<'static, str> {
        let first = self.targets.first().copied().or((self.depth != 0).then_some(self.depth));
        let Some(texture) = first.and_then(|t| crate::resource::host_resource(t as crate::object::This)) else {
            return "draws, no target".into();
        };
        // SAFETY: a live host texture.
        let desc = unsafe { texture.GetDesc() };
        let depth = if self.depth != 0 { " and depth" } else { "" };
        match self.targets.len() {
            0 => format!("draws {}x{}, depth only", desc.Width, desc.Height).into(),
            1 => format!("draws {}x{}, 1 target{depth}", desc.Width, desc.Height).into(),
            n => format!("draws {}x{}, {n} targets{depth}", desc.Width, desc.Height).into(),
        }
    }

    /// Viewports, scissors, the blend factor and the stencil reference: set
    /// on the host list at once, and kept for [`State::replay`].
    fn cache_viewports(&mut self, viewports: &[D3D12_VIEWPORT]) -> bool {
        if !self.viewports.is_empty() && viewports_eq(&self.viewports, viewports) {
            return false;
        }
        self.viewports.clear();
        self.viewports.extend_from_slice(viewports);
        true
    }

    pub(crate) fn set_viewports(&mut self, list: &HostList, viewports: &[D3D12_VIEWPORT]) {
        if self.cache_viewports(viewports) {
            crate::draw::viewports(list, viewports);
        }
    }

    fn cache_scissors(&mut self, rects: &[RECT]) -> bool {
        if !self.scissors.is_empty() && rects_eq(&self.scissors, rects) {
            return false;
        }
        self.scissors.clear();
        self.scissors.extend_from_slice(rects);
        true
    }

    pub(crate) fn set_scissors(&mut self, list: &HostList, rects: &[RECT]) {
        if self.cache_scissors(rects) {
            crate::draw::scissors(list, rects);
        }
    }

    fn cache_blend_factor(&mut self, factor: Option<&[f32; 4]>) -> bool {
        if let (Some(prev), Some(next)) = (self.blend, factor)
            && f32_array_eq(&prev, next)
        {
            return false;
        }
        self.blend = factor.copied();
        true
    }

    pub(crate) fn set_blend_factor(&mut self, list: &HostList, factor: Option<&[f32; 4]>) {
        if self.cache_blend_factor(factor) {
            crate::draw::blend_factor(list, factor);
        }
    }

    fn cache_stencil_ref(&mut self, reference: u32) -> bool {
        if self.stencil == Some(reference) {
            return false;
        }
        self.stencil = Some(reference);
        true
    }

    pub(crate) fn set_stencil_ref(&mut self, list: &HostList, reference: u32) {
        if self.cache_stencil_ref(reference) {
            crate::draw::stencil_ref(list, reference);
        }
    }

    fn cache_depth_bounds(&mut self, min: f32, max: f32) -> bool {
        if let Some(prev) = self.depth_bounds
            && f32_array_eq(&prev, &[min, max])
        {
            return false;
        }
        self.depth_bounds = Some([min, max]);
        true
    }

    pub(crate) fn set_depth_bounds(&mut self, list: &HostList, min: f32, max: f32) {
        if self.cache_depth_bounds(min, max) {
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// Work of the layer's recorded on the host list set its own compute root signature and
    /// pipeline (`crate::rt`): the next dispatch sets the title's again.
    pub(crate) fn host_compute_lost(&mut self) {
        self.host_pipeline = 0;
        self.host_roots[1] = 0;
    }

    /// `list` is a new host list that continues the title's list (it was
    /// cut at a wait for a memory value, `crate::list::cut`): a new host
    /// list has nothing set, so what the title set so far is set again.
    /// The pipeline, the root signatures and the heaps are set by the next
    /// draw or dispatch (`bind`, which is told here that the host list has
    /// none); root arguments, vertex and index buffers are set by every
    /// draw anyway. The dynamic descriptor slots and the lists that name
    /// them stay: the parts before the cut have not run yet, and they are
    /// given back when the title's list has run or is reset.
    pub(crate) fn replay(&mut self, list: &HostList) {
        self.mark_used();
        crate::cardzones::own(list, crate::cardzones::START);
        self.part += 1;
        for block in &mut self.upload_blocks {
            block.copy = None;
        }
        self.set_again(list);
    }

    /// Something not of ours recorded into `list` and left it in a state of
    /// its own (NGX, `crate::dlss`): as for a new list ([`Self::replay`]),
    /// the next draw or dispatch sets the heaps, root signatures and
    /// pipeline, and the fixed-function state the title set is set again.
    pub(crate) fn after_foreign(&mut self, list: &HostList) {
        self.set_again(list);
    }

    fn set_again(&mut self, list: &HostList) {
        self.host_pipeline = 0;
        self.host_roots = [0; 2];
        self.host_heaps = [0; 2];
        self.input_vertex = None;
        self.input_index = None;
        // A compute list (`crate::queues::async_compute`) takes no state of
        // the graphics stages, and the title set none on it.
        if list.kind == crate::allocators::COMPUTE {
            return;
        }
        if self.targets_set {
            self.targets_viewed(list);
        } else {
            // The title set none: none of ours stays set (the depth target
            // of the pass that draws a twin into its depth plane).
            // SAFETY: an open list.
            unsafe { list.list.OMSetRenderTargets(0, None, false, None) };
        }
        if self.topology_set {
            emit_topology(list, self.topology);
        }
        if !self.viewports.is_empty() {
            crate::draw::viewports(list, &self.viewports);
        }
        if !self.scissors.is_empty() {
            crate::draw::scissors(list, &self.scissors);
        }
        if let Some(factor) = self.blend {
            crate::draw::blend_factor(list, Some(&factor));
        }
        if let Some(reference) = self.stencil {
            crate::draw::stencil_ref(list, reference);
        }
        if let Some([min, max]) = self.depth_bounds {
            crate::draw::depth_bounds(list, min, max);
        }
    }

    /// The user-data value of a root argument, as translated shaders read
    /// it: a table's byte offset in its heap, a constant's value.
    fn user_value(&self, compute: bool, slot: u8, root: RootType, dword: u32) -> u32 {
        match (self.roots_ref(compute).get(usize::from(slot)), root) {
            (Some(Root::Table(handle)), RootType::Table) => match self.heap_of(*handle) {
                Some(heap) => (handle - heap.start) as u32,
                None => {
                    once!(
                        handle = format_args!("{handle:#x}"),
                        "descriptor table: outside the bound heaps, read as 0"
                    );
                    0
                }
            },
            (Some(Root::Constants(c)), RootType::Constants) => {
                c.get(dword as usize).copied().unwrap_or(0)
            }
            // The host's own ([`Self::host_word`]): no root argument.
            (_, RootType::Other(_)) => 0,
            _ => {
                once!(
                    slot,
                    ?root,
                    "root argument: a shader reads one the title did not set, it reads 0"
                );
                0
            }
        }
    }

    /// The title address of the ray-tracing structure the view at dword `dword` of the
    /// descriptor table of root parameter `slot` names (`crate::bvh::structure_view`).
    fn structure_view_address(&self, compute: bool, slot: u8, dword: u32) -> Option<u64> {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
            return None;
        };
        crate::descriptor::view(table + u64::from(dword) * 4).as_ref().and_then(crate::bvh::structure_view)
    }

    /// A user-data dword the host computes for a translated shader
    /// (`larp_shader::emit::USER_MEMORY_BASE`, `USER_VIEW_ADDRESS`).
    fn host_word(
        &self,
        compute: bool,
        kind: u32,
        slot: u8,
        dword: u32,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        use larp_shader::emit::{
            REFLECTION_KEEP_MASK, USER_GLASS_SMUDGE_UAV, USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK,
            USER_REFLECTION_FRAME, USER_REFLECTION_RESOLVE, USER_VIEW_ADDRESS, USER_VIEW_BIAS, USER_ZERO,
            WATER_RESOLVE_EXTENT,
        };
        // Set between the parts of a large dispatch (`group_base`).
        if kind == USER_GROUP_BASE {
            return 0;
        }
        // Added to the row of every other user-data read (`USER_ZERO`).
        if kind == USER_ZERO {
            return 0;
        }
        // The pixels of the quad the draw enables ([`State::quad_pipeline`]).
        if kind == USER_QUAD_MASK {
            return self.quad_bits;
        }
        if kind == USER_REFLECTION_FRAME {
            if dword == REFLECTION_KEEP_MASK {
                return crate::dlss::rr::reflection_keep_mask();
            }
            return crate::dlss::rr::reflection_sample_frame();
        }
        if kind == USER_REFLECTION_RESOLVE {
            if dword == WATER_RESOLVE_EXTENT {
                return self.water_resolve_extent().unwrap_or_default();
            }
            return self.reflection_resolve_extent().unwrap_or_default();
        }
        if kind == USER_GLASS_SMUDGE_UAV {
            return crate::dlss::rr::glass_smudge::uav_word(&self.targets, self.depth, self.heaps[0]);
        }
        if kind == USER_MEMORY_BASE {
            return memory.map_or(0, |m| m.base);
        }
        if kind == USER_VIEW_BIAS {
            // ([`view_bias`]; a bind takes it with the list's memo,
            // `State::bind`.)
            return view_bias(self.roots_ref(compute), &self.upload_blocks, slot, |a| {
                crate::descriptor::host::find_in_list(a, 1)
            });
        }
        if kind.wrapping_sub(larp_shader::emit::sites::USER_RTAS) < u32::from(larp_shader::emit::sites::RTAS_VIEWS) {
            // The host structure view a ray query traces (`bind` binds it); the shader
            // does not read the dword.
            return 0;
        }
        if kind != USER_VIEW_ADDRESS && kind != USER_VIEW_ADDRESS + 1 {
            once!(kind, "host value: a shader reads one this build does not know, it reads 0");
            return 0;
        }
        // The title address of the buffer view at that dword of the table,
        // or of the ray-tracing structure a view names (the passes that walk
        // structures read the view's address dwords as numbers).
        let view = match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        let address = view
            .as_ref()
            .and_then(|view| {
                crate::descriptor::host::buffer_range(view)
                    .map(|range| range.0)
                    .or_else(|| crate::bvh::structure_view(view))
            })
            .unwrap_or(0);
        if address == 0 {
            once!(slot, dword, view = ?view, "buffer view address: a shader takes it of a view that is not there, it reads 0");
        }
        if kind == USER_VIEW_ADDRESS {
            address as u32
        } else {
            (address >> 32) as u32
        }
    }

    /// For a shader that reads title memory by address
    /// ([`crate::memory`]): its directory, fault notes and view slots,
    /// with the pages of the root views the list has set made ready.
    fn memory_ready(
        &mut self,
        list: &HostList,
        compute: bool,
        writes: bool,
    ) -> Option<crate::memory::Ready> {
        let heap = match self.heaps[0] {
            0 => None,
            h => crate::descriptor::heap(h as This).host(),
        }?;
        let mut addresses = std::mem::take(&mut self.scratch.addresses);
        let mut constants = std::mem::take(&mut self.scratch.constants);
        addresses.clear();
        constants.clear();
        for root in self.roots_ref(compute) {
            match root {
                Root::View(address, _) => addresses.push(*address),
                Root::Constants(values) => constants.extend_from_slice(values),
                _ => {}
            }
        }
        let ready = crate::memory::ready(list, heap, &addresses, &constants, writes);
        self.scratch.addresses = addresses;
        self.scratch.constants = constants;
        ready
    }

    /// Where `p` is the title's hair resolve, the tables of the hair's colours it is about to
    /// read (`crate::hairtables`; ported from Vertex 5523844 by proneon, larpcity/larp#3450,
    /// VODKA #1881, GPL-3.0-or-later).
    fn note_hair_tables(&self, p: &HostPipeline) {
        if !p.stages.first().is_some_and(|s| crate::hairtables::resolves(&s.shader.hash)) {
            return;
        }
        if let Some(&Root::Table(first)) = self.compute.first() {
            crate::hairtables::note(
                crate::hairtables::VIEWS_AT
                    .map(|at| self.heap_of(first + at).and_then(|_| crate::descriptor::view(first + at))),
            );
        }
    }

    /// The bound heap holding `handle`.
    fn heap_of(&self, handle: u64) -> Option<&'static crate::descriptor::Heap> {
        self.heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| h.index(handle).is_some())
    }

    /// A direct draw (`mesh` false) or mesh dispatch with nothing to draw:
    /// true if it is not recorded ([`skip_empty`]). Its pipeline, and the
    /// quad mask variant, are looked up as [`State::prepare_for`] looks them
    /// up (a look-up starts the making of one not made, or waits for it); one
    /// the host has none for counts as dropped, as it would have. Inside an
    /// open occlusion query it is recorded as before (the query counts
    /// recorded draws, `crate::query::drawn`).
    fn skips_empty(&mut self, list: &HostList, mesh: bool) -> bool {
        if !skip_empty() || list.queries().open() {
            return false;
        }
        let mut made = false;
        if !crate::pipeline::is_skipped(self.pipeline as This)
            && let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This)
            && !p.compute
            && p.mesh == mesh
        {
            self.quad_pipeline(p);
            made = true;
        }
        if !made {
            list.draw_counts.dropped();
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
        #[cfg(feature = "diagnostics")]
        EMPTY_SKIPPED.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Brings the host list up to date for a draw.
    fn prepare(&mut self, list: &HostList, indexed: bool) -> Prepare {
        self.prepare_for(list, indexed, false)
    }

    /// As [`State::prepare`], for draws (`mesh` false) or mesh dispatches.
    fn prepare_for(&mut self, list: &HostList, indexed: bool, mesh: bool) -> Prepare {
        if crate::pipeline::is_skipped(self.pipeline as This) {
            return Prepare::Dropped;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return Prepare::Dropped;
        };
        // Re-check quad mask immediately after cold resolution to preserve exact
        // warm/cold parity with the pre-check in `draw`/`draw_indexed`/`dispatch_mesh`
        // (mesh pipelines normally carry no quad mask).
        if self.is_masked_out(p) {
            return Prepare::MaskedOut;
        }
        if p.compute || p.mesh != mesh {
            once!(mesh, "draw: a draw or mesh dispatch with another kind of pipeline is dropped");
            return Prepare::Dropped;
        }
        if indexed && !mesh && self.topology == RECTANGLES && !p.rects {
            // Indexed rectangles are drawn by the rectangle geometry stage
            // alone (nothing expands them on the CPU); reject before binding
            // or marking targets written.
            once!("rectangles: indexed ones not drawn");
            return Prepare::Dropped;
        }
        if p.rects && self.topology != RECTANGLES {
            // Its geometry stage would turn each triangle into a rectangle.
            once!("rectangle pipeline: drawn with another topology");
        }
        let p = self.quad_pipeline(p);
        if !self.bind(list, p, false) {
            return Prepare::Dropped;
        }
        if !self.input_buffers(list, p.slots, indexed) {
            return Prepare::Dropped;
        }
        self.targets_used(list);
        #[cfg(feature = "diagnostics")]
        {
            use std::hash::{Hash, Hasher};
            let mut key = std::collections::hash_map::DefaultHasher::new();
            (&self.target_handles, self.depth_handle).hash(&mut key);
            crate::barriers::drawn(list, key.finish());
        }
        Prepare::Ready
    }

    /// The vertex buffers the pipeline's input layout reads (`slots`) and,
    /// for an indexed draw, the index buffer, on the host list, each brought
    /// up to date when the list is submitted. Recorded where the title set
    /// them anew or what a recording rests on moved ([`InputKey`]); a draw
    /// that finds both as recorded notes its use of the copies and records
    /// nothing. False if the index buffer has no host copy (the draw is
    /// dropped).
    fn input_buffers(&mut self, list: &HostList, slots: u32, indexed: bool) -> bool {
        let l = &list.list;
        // Before the finds: a change they do not see moves the count after.
        let at = (list.refresh_key(), crate::descriptor::stage::seq(), crate::frame::current());
        let vertex_key = (at.0, at.1, at.2, slots);
        let index_key = (at.0, at.1, at.2, 0);
        let vertex_stands = self.input_vertex == Some(vertex_key);
        let index_stands = !indexed || self.input_index == Some(index_key);
        // What stands: its copies' use noted.
        for (index, shadow, address, len) in &self.input_copies {
            let (stands, who) = if *index { (indexed && index_stands, Who::Index) } else { (vertex_stands, Who::Vertex) };
            if stands {
                shadow.used_by(list, *address, *len, Ask::sized(who, *len));
            }
        }
        #[cfg(feature = "diagnostics")]
        INPUT_SETS[usize::from(vertex_stands && index_stands)].fetch_add(1, Ordering::Relaxed);
        if !vertex_stands {
            self.input_vertex = None;
            self.input_copies.retain(|c| c.0);
            // Whether every slot the layout reads got its host copy (one
            // without is asked again by the next draw).
            let mut whole = true;
            let mut views = [D3D12_VERTEX_BUFFER_VIEW::default(); 32];
            let mut count = 0;
            for (slot, (view, &v)) in views.iter_mut().zip(&self.vertex).enumerate() {
                if slots & 1 << slot == 0 {
                    continue;
                }
                count = slot + 1;
                if v.address == 0 || v.size == 0 {
                    continue;
                }
                let Some(shadow) = self.memo.find(v.address, u64::from(v.size), Asker::Vertex) else {
                    whole = false;
                    continue;
                };
                let size = backed_view_size(v.size, shadow.left(v.address));
                if size == 0 {
                    // No bytes of the copy at the address: left unbound, asked again by the next
                    // draw.
                    once!(
                        "vertex buffer view: left unbound, its host copy has no bytes at the view's address"
                    );
                    whole = false;
                    continue;
                }
                if size < v.size {
                    once!("vertex buffer view: cut to the bytes its host copy has");
                }
                shadow.refresh(
                    list,
                    v.address,
                    u64::from(size),
                    Ask::sized(Who::Vertex, u64::from(size)),
                );
                *view = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: shadow.gpu(v.address),
                    SizeInBytes: size,
                    StrideInBytes: v.stride,
                };
                self.input_copies
                    .push((false, shadow.shared(), v.address, u64::from(size)));
            }
            // SAFETY: an open list; the views name live host buffers.
            unsafe {
                if count > 0 {
                    l.IASetVertexBuffers(0, Some(&views[..count]));
                }
            }
            if whole {
                self.input_vertex = Some(vertex_key);
            }
        }
        if !index_stands {
            self.input_index = None;
            self.input_copies.retain(|c| !c.0);
            let v = self.index;
            let Some(shadow) = self.memo.find(v.address, u64::from(v.size), Asker::Index) else {
                return false;
            };
            // An indexed draw needs its index buffer, so a copy with no bytes there drops the draw
            // (a vertex slot, above, is left unbound).
            let Some(size) = index_view_size(v.size, shadow.left(v.address)) else {
                once!(
                    "index buffer view: dropped the draw, its host copy has no bytes at the view's address"
                );
                return false;
            };
            if size < v.size {
                once!("index buffer view: cut to the bytes its host copy has");
            }
            shadow.refresh(
                list,
                v.address,
                u64::from(size),
                Ask::sized(Who::Index, u64::from(size)),
            );
            let view = D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: shadow.gpu(v.address),
                SizeInBytes: size,
                Format: DXGI_FORMAT(v.format as i32),
            };
            // SAFETY: an open list; the view names a live host buffer.
            unsafe { l.IASetIndexBuffer(Some(&view)) };
            self.input_copies
                .push((true, shadow.shared(), v.address, u64::from(size)));
            self.input_index = Some(index_key);
        }
        true
    }

    /// The render targets and the depth texture noted as the draw uses
    /// them (`HostList::uses`: the title's barriers have them in the
    /// layouts it needs), unless the list's last uses are as the last note
    /// of these targets left them.
    fn targets_used(&mut self, list: &HostList) {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        const RENDER_TARGET: u32 = 0x4;
        let depth_state = if self.depth == 0 { 0 } else { self.depth_state };
        if self.targets_noted == Some((list.uses_key(), depth_state)) {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::TARGETS_SKIPPED, 1);
                self.check_targets(list, RENDER_TARGET, depth_state);
            }
            return;
        }
        for &t in &self.targets {
            crate::list::uses(list, t as This, RENDER_TARGET);
        }
        if self.depth != 0 {
            crate::list::uses(list, self.depth as This, depth_state);
        }
        self.targets_noted = Some((list.uses_key(), depth_state));
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::TARGETS_NOTED, 1);
    }

    /// Diagnostics builds, at skipped notes: each target and the
    /// depth texture looked up in the list's last uses; one whose last use
    /// is another than the draw's counted, the first 16 said.
    #[cfg(feature = "diagnostics")]
    fn check_targets(&self, list: &HostList, target_state: u32, depth_state: u32) {
        use crate::descriptor::host::drawstat;
        let wanted = self
            .targets
            .iter()
            .map(|&t| (t, target_state))
            .chain((self.depth != 0).then_some((self.depth, depth_state)));
        for (t, state) in wanted {
            let Some(copy) = crate::resource::host_copy_made(t as This) else {
                continue;
            };
            drawstat::add(drawstat::TARGETS_COMPARED, 1);
            let want = crate::host::use_class(crate::host::legal_for(copy.flags(), state));
            let found = list.last_use(&copy);
            if found == Some(want) {
                continue;
            }
            drawstat::add(drawstat::TARGETS_DIFFERENT, 1);
            static SAID: AtomicU64 = AtomicU64::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
                tracing::warn!(
                    texture = format_args!("{t:#x}"),
                    wanted = format_args!("{want:#x}"),
                    found = ?found,
                    key = ?list.uses_key(),
                    "bind path check: a draw skipped the note of its targets with a target last used otherwise (the \
                     first 16 are said)"
                );
            }
        }
    }

    /// The host heap of the sampler heap the title set, if any.
    fn sampler_heap(&self) -> Option<ID3D12DescriptorHeap> {
        (self.heaps[1] != 0)
            .then(|| crate::descriptor::heap(self.heaps[1] as This).host())
            .flatten()
            .map(|h| h.heap.clone())
    }

    /// A descriptor a shader reads through a table: its host slot made if
    /// it changed, constant data copied, textures made readable.
    /// What draws and dispatches share: heaps, our root signature, the
    /// pipeline, and per stage the user data, root views and the
    /// descriptors its tables hold.
    /// False if the draw or dispatch must not run: a root SRV it reads
    /// could not be given a view.
    pub(crate) fn bind(&mut self, list: &HostList, p: &HostPipeline, compute: bool) -> bool {
        let _zone = larp_tracy::zone_fine!("draw: bind (pipeline, roots, tables)");
        // Scope thread-local weak shadow lookups (`descriptor::host::find_in_list`)
        // to this list while binding this draw/dispatch (zero TLS traffic when off).
        let _memo = crate::descriptor::host::copy_memo()
            .then(|| crate::descriptor::host::memo_scope(std::ptr::from_ref(list) as usize));
        // The pass that gave a depth plane what shaders wrote to its twin
        // (`HostList::twin_out`) left the list with state of its own.
        if list.pass_state_left() {
            self.set_again(list);
        }
        if compute || crate::cardzones::draws_by_pipeline() {
            crate::cardzones::mark_command(list, p.pso.as_raw() as u64, || {
                crate::cardzones::pipeline(p)
            });
        } else {
            crate::cardzones::mark(list, self.targets_key | 2, || self.targets_name());
        }
        let l = &list.list;
        CAST_USE.with_borrow_mut(CastUse::clear);
        #[cfg(feature = "diagnostics")]
        self.watch_picks(p, compute);
        // Heaps first: a root signature with directly indexed heaps must be
        // set after them.
        if self.host_heaps != self.heaps {
            let mut heaps: [Option<ID3D12DescriptorHeap>; 2] = [None, None];
            let mut n = 0usize;
            for &h in &self.heaps {
                if h != 0
                    && let Some(host_heap) = crate::descriptor::heap(h as This).host()
                {
                    list.keep(&host_heap.heap);
                    if n < heaps.len() {
                        heaps[n] = Some(host_heap.heap.clone());
                        n += 1;
                    }
                }
            }
            // No sampler heap of the title's: ours, which holds the
            // immediate samplers' table (`pipeline::table`).
            if crate::pipeline::table::on()
                && self.sampler_heap().is_none()
                && n < heaps.len()
                && let Some(h) = crate::pipeline::table::fallback_heap()
            {
                list.keep(h);
                heaps[n] = Some(h.clone());
                n += 1;
            }
            // SAFETY: an open list and shader-visible heaps.
            unsafe { l.SetDescriptorHeaps(&heaps[..n]) };
            self.host_heaps = self.heaps;
            self.host_roots = [0; 2];
        }
        let root = p.root.as_raw() as usize;
        self.bind_root_if_changed(compute, root, || {
            // SAFETY: an open list and a live root signature.
            unsafe {
                if compute {
                    l.SetComputeRootSignature(&p.root);
                } else {
                    l.SetGraphicsRootSignature(&p.root);
                }
            }
        });
        // By host object: a title pipeline released and another made at its
        // address is another host pipeline (the list keeps the old one).
        if self.host_pipeline != p.pso.as_raw() as usize {
            // SAFETY: an open list and a live pipeline.
            unsafe { l.SetPipelineState(&p.pso) };
            self.host_pipeline = p.pso.as_raw() as usize;
            list.used_pipeline(&p.name);
            // The title may release the pipeline before it submits the list.
            if crate::perf_flags::hot_keep() {
                list.keep_pipeline(&p.pso, &p.root);
            } else {
                list.keep(&p.pso);
                list.keep(&p.root);
            }
        }
        for stage in &p.stages {
            // Its immediate samplers: the table's start in the bound sampler
            // heap (`pipeline::table`), the title's or ours.
            if let Some(param) = stage.sampler_table {
                let heap = self
                    .sampler_heap()
                    .or_else(|| crate::pipeline::table::fallback_heap().cloned());
                let Some(heap) = heap else {
                    once!(
                        "draw: dropped, its immediate samplers' table has no sampler heap to point into"
                    );
                    return false;
                };
                let table = crate::pipeline::table::start(&heap);
                // SAFETY: an open list; the table lies in the bound sampler
                // heap, which the list holds.
                unsafe {
                    if sampler_table_once() {
                        // The table's start is the same for every pipeline while the
                        // sampler heap stays: sent once per root signature set.
                        self.sent.set(list, compute, param, Arg::Table, table.ptr);
                    } else if compute {
                        l.SetComputeRootDescriptorTable(param, table);
                    } else {
                        l.SetGraphicsRootDescriptorTable(param, table);
                    }
                }
            }
            let t = stage.translated();
            let plan = &stage.plan;
            // Diagnostics, with the fed heap's check: what the stage's roots
            // and tables ask of the fed heap is this program's.
            #[cfg(feature = "diagnostics")]
            let _fed = crate::heapfeed::Binding::stage(stage.shader.stage, &stage.shader.hash);
            #[cfg(feature = "diagnostics")]
            if plan.memory || plan.structures {
                crate::bvh::walker_bound(&stage.shader.hash);
            }
            if stage.walks_listed {
                crate::rt::walks_bound(&stage.shader.hash);
            }
            // Structures it picks from the view heap: kept for the list, or the dispatch is
            // dropped before the host side is ready.
            if stage.heap_structures && !crate::rt::heap_structures(list, &stage.shader.hash) {
                return false;
            }
            // A program that reads title memory by address and traces no host structure walks
            // the console's structures, which nothing builds.
            if plan.memory && !plan.structures {
                crate::rt::walks_unbuilt(&stage.shader.hash);
                if crate::rt::drop_unbuilt_walks() {
                    return false;
                }
            }
            STORES.set(t.stores);
            #[cfg(feature = "diagnostics")]
            crate::nullviews::begin();
            // A stage that reads a view descriptor through a table reads
            // its view tables through lists (`t<SLOT_TABLES>`).
            let mut made = std::mem::take(&mut self.scratch.made);
            made.clear();
            let list_view = if plan.lists {
                match self.table_lists(list, t, plan, compute, &mut made) {
                    Some(view) => Some(view),
                    None => {
                        made.clear();
                        made.push((0, u32::MAX));
                        None
                    }
                }
            } else {
                #[cfg(feature = "diagnostics")]
                if !plan.table_used.is_empty() {
                    crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::LIST_NONE, 1);
                }
                self.sampler_tables(list, &plan.table_used, compute);
                None
            };
            #[cfg(feature = "diagnostics")]
            crate::nullviews::end(stage.shader.stage, &stage.shader.hash);
            STORES.set(true);
            if made.iter().any(|m| m.1 == u32::MAX) {
                once!(
                    "draw: dropped, its tables' lists could not be made (a table nothing described, no scratch memory or \
                     no free slot)"
                );
                return false;
            }
            // What the shader stores through root views and raw addresses is
            // copied back into title memory afterwards.
            let writes = t.stores;
            // Title memory by address: what the shader finds it by.
            let memory = if plan.memory {
                // A shader that stores only through its views declares no copy of title memory
                // by address written (every one was, each list: GBs a frame compared on the
                // CPU).
                let writes = writes && t.stores_by_address;
                let Some(ready) = self.memory_ready(list, compute, writes) else {
                    once!("draw: dropped, its shader reads title memory by address and no view heap holds its views");
                    return false;
                };
                Some(ready)
            } else {
                None
            };
            // Whether the stage's root constant buffers of table constant views are bound
            // below their views, with the rows in its user data
            // (`larp_shader::emit::USER_DIRECT_ROWS`).
            let mut rows_form = false;
            self.scratch.direct.clear();
            if let Some((param, dwords)) = stage.user_data {
                let mut values = std::mem::take(&mut self.scratch.values);
                values.clear();
                values.resize(dwords as usize, 0);
                for u in &t.host.user_data {
                    if u.root == RootType::Other(larp_shader::emit::USER_DIRECT_ROWS) {
                        rows_form = true;
                        values[u.index as usize] = self.direct_rows_word(list, compute, &plan.direct, u.dword);
                        continue;
                    }
                    if u.root == RootType::Other(larp_shader::emit::USER_VIEW_BIAS) {
                        let roots = if compute { &self.compute } else { &self.graphics };
                        values[u.index as usize] = view_bias(roots, &self.upload_blocks, u.slot, |a| {
                            self.memo.find(a, 1, Asker::ViewBias).map(|copy| copy.shared())
                        });
                        continue;
                    }
                    if let RootType::Other(kind) = u.root {
                        values[u.index as usize] =
                            self.host_word(compute, kind, u.slot, u.dword, memory.as_ref());
                        continue;
                    }
                    let listed = made
                        .iter()
                        .find(|m| m.0 == u.slot && u.root == RootType::Table);
                    values[u.index as usize] = match listed {
                        Some(&(_, offset)) => offset,
                        None => self.user_value(compute, u.slot, u.root, u.dword),
                    };
                }
                // (the raw sun shadow for Ray Reconstruction: two dwords its programs read nowhere else)
                if compute
                    && (crate::dlss::rr::asked() || crate::dlss::rr::sun::own_asked())
                    && let Some(words) = crate::dlss::rr::sun::words(&stage.shader.hash, |dword| {
                        t.host.user_data.iter().any(|u| u.index == dword)
                    })
                {
                    for (dword, word) in words {
                        if let Some(value) = values.get_mut(dword) {
                            *value = word;
                        }
                    }
                }
                // SAFETY: an open list; `values` covers the parameter.
                unsafe { self.sent.constants(list, compute, param, &values) };
                self.scratch.values = values;
            }
            self.scratch.made = made;
            // The instance arrays of the top levels bound to the structure views (`crate::rt`).
            let mut arrays = [None; larp_shader::emit::sites::RTAS_VIEWS as usize];
            for (views, srv) in [(&stage.root_cbvs, false), (&stage.root_srvs, true)] {
                for &(slot, param) in views {
                    if srv && slot == larp_shader::emit::SLOT_MEMORY {
                        // Ours: the directory of title memory by address.
                        if let Some(m) = &memory {
                            // SAFETY: an open list; the directory lives as
                            // long as the process and the list holds it.
                            unsafe { self.sent.set(list, compute, param, Arg::Srv, m.directory) };
                        }
                        continue;
                    }
                    if srv && larp_shader::emit::sites::is_rtas_slot(slot) {
                        // Ours: the host top level of the structure view the shader's
                        // query traces (`crate::rt`).
                        let k = u32::from(slot - larp_shader::emit::sites::SLOT_RTAS);
                        let title = plan.structure_user[k as usize].and_then(|(slot, dword)| {
                            self.structure_view_address(compute, slot, dword)
                        });
                        let Some((gpu, array)) =
                            crate::rt::structure(list, title, &stage.shader.hash, k)
                        else {
                            return false;
                        };
                        // (its instance array, from the same look-up, for `u<SLOT_INSTANCES + k>`)
                        arrays[k as usize] = Some(array);
                        // SAFETY: an open list; the structure lives while the list holds it.
                        unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) };
                        // (Ray Reconstruction follows the instances of the top level its reflection rays trace.)
                        if k == 1
                            && stage.shader.hash == "6d7fe7745ab9c6d8"
                            && crate::dlss::rr::object_motion::on()
                            && let [_, Root::Table(reflections), ..] = self.roots_ref(true).as_slice()
                            && let Some(View::Unordered(owners, _, _)) = crate::descriptor::view(reflections + 160 * 4)
                            && let Some(words) = crate::descriptor::view(reflections + 128 * 4)
                        {
                            crate::dlss::rr::object_motion::traced(gpu, owners, &words);
                        }
                        continue;
                    }
                    if srv && slot == larp_shader::emit::SLOT_TABLES {
                        // Ours: the stage's table lists, a one-view table of
                        // the scratch chunk that holds them.
                        if let Some(handle) = list_view {
                            // SAFETY: an open list; the slot is in the bound
                            // view heap and the list holds the chunk.
                            unsafe { self.sent.set(list, compute, param, Arg::Table, handle.ptr) };
                        }
                        continue;
                    }
                    if !srv && let Some(table) = larp_shader::emit::list_table(slot) {
                        // Ours: a table's list, with what stands before it.
                        let gpu = self.rooted_list(table);
                        if !root_at(&mut self.sent, list, Arg::Cbv, gpu, param, compute) {
                            return false;
                        }
                        continue;
                    }
                    if larp_shader::emit::is_direct_constant_slot(slot) {
                        // Ours: the constants of a table's constant view the shader reads at
                        // fixed offsets (`larp_shader::emit::DirectConstant`); none, the buffer
                        // of zeros, for the null view or no view. A root SRV, which reads the
                        // bytes where they lie, or a root constant buffer
                        // (`larp_shader::emit::rooted_constants`), which begins on 256 bytes
                        // ([`direct_for`]).
                        let found = plan.direct.iter().find(|d| d.root_slot == slot).copied();
                        let gpu = if srv {
                            found.and_then(|d| self.direct_constants(list, compute, d, DirectAs::Srv))
                        } else if rows_form {
                            // Bound at the 256 bytes below the view: the program adds the rows
                            // its user data names ([`State::direct_rows_word`], which found
                            // the same place).
                            found.and_then(|d| self.direct_bound(list, compute, d)).map(|gpu| gpu & !0xFF)
                        } else {
                            found.and_then(|d| self.direct_constants(list, compute, d, DirectAs::Cbv))
                        };
                        let kind = if srv { Arg::Srv } else { Arg::Cbv };
                        if !root_at(&mut self.sent, list, kind, gpu, param, compute) {
                            return false;
                        }
                        continue;
                    }
                    if srv && slot == larp_shader::emit::SLOT_STRIDES {
                        // Ours, not the title's: the shader picks buffers
                        // from the view heap by an index it computes.
                        match self.heap_buffers(list) {
                            // SAFETY: an open list; the table lives as long
                            // as the heap the list holds.
                            Some(gpu) => unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) },
                            None => {
                                once!("view heap: a shader picks buffers from one that is not set");
                                // A root view left unset is undefined: zeros.
                                if !self.bind_heap_table_zeros(list, param, compute) {
                                    return false;
                                }
                            }
                        }
                        continue;
                    }
                    if srv && slot == larp_shader::emit::SLOT_SHIFTS {
                        // Ours, not the title's: the bytes each raw buffer
                        // view of the bound view heap begins before the
                        // title's view, which the shader adds to its offsets.
                        match self.view_shifts(list) {
                            // SAFETY: an open list; the list holds the table.
                            Some(gpu) => unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) },
                            None => {
                                once!(
                                    "view heap: a shader reads buffers through one that is not set"
                                );
                                // A root view left unset is undefined: zeros.
                                if !self.bind_heap_table_zeros(list, param, compute) {
                                    return false;
                                }
                            }
                        }
                        continue;
                    }
                    let Some(&Root::View(address, size)) = self.roots_ref(compute).get(usize::from(slot))
                    else {
                        once!(slot, "root view: a shader reads one the title did not set");
                        // A root view left unset is undefined: zeros.
                        let kind = if srv { Arg::Srv } else { Arg::Cbv };
                        if !root_at(&mut self.sent, list, kind, None, param, compute) {
                            return false;
                        }
                        continue;
                    };
                    if srv {
                        #[cfg(feature = "diagnostics")]
                        crate::nullviews::clear();
                        // The shader adds the bytes a raw view begins early by.
                        let biased = plan.biased(slot);
                        // The same word as at the bind before, with nothing
                        // changed that its answer rests on ([`RootSame`]):
                        // not resolved again.
                        let word = RootWord { srv: true, biased, slot, address, size };
                        let under = self.root_under(list);
                        let gpu = match under.and_then(|under| self.root_same.get(compute, param, under, word)) {
                            Some(gpu) => {
                                crate::tablefill::add(crate::tablefill::N::RootViewsKept, 1);
                                Some(gpu)
                            }
                            None => {
                                let gpu = self.root_srv(list, address, size, biased);
                                if let (Some(under), Some(gpu)) = (under, gpu) {
                                    self.root_same.put(compute, param, under, word, gpu);
                                }
                                gpu
                            }
                        };
                        if !root_at(&mut self.sent, list, Arg::Srv, gpu, param, compute) {
                            return false;
                        }
                        #[cfg(feature = "diagnostics")]
                        crate::nullviews::root_made(stage.shader.stage, &stage.shader.hash);
                        continue;
                    }
                    // A constant buffer view inside a block the list handed
                    // out: the block's bytes (on 256 bytes of it only).
                    let word = RootWord { srv: false, biased: false, slot, address, size };
                    let under = self.root_under(list);
                    let gpu = match under.and_then(|under| self.root_same.get(compute, param, under, word)) {
                        Some(gpu) => {
                            crate::tablefill::add(crate::tablefill::N::RootViewsKept, 1);
                            Some(gpu)
                        }
                        None => {
                            let block = self
                                .upload_view(list, address)
                                .map(|(_, _, gpu, _)| gpu)
                                .filter(|gpu| gpu % 256 == 0);
                            let (gpu, stands) = match block {
                                Some(gpu) => (Some(gpu), true),
                                None => match root_view(list, &mut self.memo, address, size) {
                                    Some((gpu, stands)) => (Some(gpu), stands),
                                    None => (None, false),
                                },
                            };
                            if let (Some(under), Some(gpu), true) = (under, gpu, stands) {
                                self.root_same.put(compute, param, under, word, gpu);
                            }
                            gpu
                        }
                    };
                    if gpu.is_none() {
                        // No host copy of the address, or no scratch memory for its bytes.
                        once!(
                            slot,
                            "root view: a constant buffer view reads memory with no host copy"
                        );
                    }
                    if !root_at(&mut self.sent, list, Arg::Cbv, gpu, param, compute) {
                        return false;
                    }
                }
            }
            for &(slot, param) in &stage.root_uavs {
                if crate::rt::is_positions_slot(slot) {
                    // Ours: the positions' pool, or the instance array of the top level bound
                    // to structure view k (`crate::rt`; a replacement that declares positions).
                    let gpu = match crate::rt::instances_view(slot) {
                        Some(k) => arrays[k],
                        None => crate::rt::pool(),
                    };
                    let Some(gpu) = gpu else {
                        once!(slot, "dispatch: dropped, its shader reads positions the host side does not have (or its structure view is not bound)");
                        return false;
                    };
                    // SAFETY: an open list; the pool lives as long as the process, the array
                    // while the list holds it.
                    unsafe { self.sent.set(list, compute, param, Arg::Uav, gpu) };
                    continue;
                }
                if slot == larp_shader::emit::sites::SLOT_RT_COUNTS {
                    // Ours: comparison mode's counters (`crate::rt`).
                    let Some(gpu) = crate::rt::counters() else {
                        return false;
                    };
                    // SAFETY: an open list; the buffer lives as long as the process.
                    unsafe { self.sent.set(list, compute, param, Arg::Uav, gpu) };
                    continue;
                }
                if slot == larp_shader::emit::SLOT_FAULTS {
                    // Ours: where shaders note the pages they found empty.
                    if let Some(m) = &memory {
                        // SAFETY: an open list; the buffer lives as long as
                        // the process and the list holds it.
                        unsafe { self.sent.set(list, compute, param, Arg::Uav, m.faults) };
                    }
                    continue;
                }
                let address = match self.roots_ref(compute).get(usize::from(slot)) {
                    Some(&Root::View(address, _)) => Some(address),
                    _ => {
                        once!(slot, "root view: a shader writes through one the title did not set");
                        None
                    }
                };
                #[cfg(feature = "diagnostics")]
                crate::nullviews::clear();
                if !self.root_uav(list, address, param, compute, writes) {
                    return false;
                }
                #[cfg(feature = "diagnostics")]
                crate::nullviews::root_made(stage.shader.stage, &stage.shader.hash);
            }
        }
        #[cfg(feature = "diagnostics")]
        if CAST_USE.with_borrow(|c| c.both) {
            crate::formatviews::both_ways(&p.name);
        }
        true
    }

    /// Binds a root UAV: a raw unordered access view of the title buffer's
    /// host copy from `address` on, as a one-view table (a null view
    /// without an address, without a host copy shaders can write, or at an
    /// address not on 16 bytes). With `writes`, what the shader stored is copied
    /// back into title memory when the list has run. False if the draw
    /// must be dropped.
    /// shortcut: a root view has no size: the view, the refresh and the
    /// copy back cover all that is left of the title's buffer.
    fn root_uav(&mut self, list: &HostList, address: Option<u64>, param: u32, compute: bool, writes: bool) -> bool {
        const UNORDERED: i32 = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        let find = |a: u64| {
            let s = crate::descriptor::host::find_in_list(a, 1)?;
            let flags = s.host_shape().1;
            if flags.0 & UNORDERED == 0 {
                once!("root UAV: of a buffer whose host copy shaders cannot write");
                return None;
            }
            Some(s)
        };
        let ready = |a: u64, s: &std::sync::Arc<crate::shadow::Shadow>| {
            let len = s.left(a);
            #[cfg(feature = "diagnostics")]
            crate::rootsize::used(true, a, 0, len, s.left(a));
            s.refresh(list, a, len, Ask::sizeless(Who::RootUav));
            if writes {
                s.gpu_writes(list, a, len);
            }
        };
        let heap = match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        };
        let Some((heap, host)) = heap.and_then(|h| Some((h, h.host()?))) else {
            once!("draw: dropped, a root UAV without a bound view heap");
            return false;
        };
        let key = (std::ptr::from_ref(heap) as usize, address.unwrap_or(0), 0);
        let (index, shadow) = match self.root_uav_slots.get(&key) {
            Some((index, shadow)) => (*index, address.zip(shadow.clone())),
            None => {
                let shadow = address.and_then(|a| find(a).map(|s| (a, s)));
                let Some(index) = host.dynamic(1) else {
                    return false;
                };
                #[cfg(feature = "diagnostics")]
                crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::SLOTS_ROOT_UAVS, 1);
                self.dynamic.push((key.0, index, 1));
                if let Some((a, s)) = &shadow {
                    // SAFETY: a live buffer.
                    let base = unsafe { s.buffer.GetGPUVirtualAddress() };
                    let offset = s.gpu(*a) - base;
                    // Raw views start on 16 bytes: from the 16 bytes
                    // below, and the shader adds the rest to its offsets
                    // (`larp_shader::emit::USER_VIEW_BIAS`).
                    let bias = offset & 15;
                    let len = s.left(*a);
                    host.raw_uav_at(index, &s.buffer, offset - bias, len + bias);
                }
                if shadow.is_none() {
                    host.null_raw_uav_at(index);
                    #[cfg(feature = "diagnostics")]
                    if let Some(a) = address {
                        use crate::descriptor::host::buffer_null as w;
                        crate::nullviews::path(crate::nullviews::PATH_ROOT);
                        crate::nullviews::made_null(if crate::shadow::find(a, 1).is_some() { w::NOT_WRITABLE } else { w::NO_COPY });
                    }
                }
                self.root_uav_slots
                    .insert(key, (index, shadow.as_ref().map(|(_, s)| s.clone())));
                (index, shadow)
            }
        };
        if let Some((a, s)) = &shadow {
            ready(*a, s);
        }
        let handle = host.gpu_handle(index);
        // SAFETY: an open list; the slot is in the bound view heap.
        unsafe { self.sent.set(list, compute, param, Arg::Table, handle.ptr) };
        true
    }

    /// Where root SRV `d` of a stage reads its table's constant entry
    /// (`larp_shader::emit::DirectConstant`): the bytes a table's list would
    /// read there ([`direct_bytes`], [`table_constants`]), `d.end` bytes
    /// readable, found once per host list refresh epoch ([`DirectMemo`]); none (the buffer of
    /// zeros) for no view, the null view, a view of no buffer, or no memory for
    /// the bytes (said once). `bound`: the kind of root view that reads them, which
    /// says whether they must begin on 256 bytes ([`direct_for`]); an answer is kept
    /// for its kind alone.
    fn direct_constants(
        &mut self,
        list: &HostList,
        compute: bool,
        d: larp_shader::emit::DirectConstant,
        bound: DirectAs,
    ) -> Option<u64> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(d.table_param)) else {
            return None;
        };
        // The entry as a table's list finds it (`stage_lists`, `list_entry`): in the bound
        // view heap, before its end.
        let heap = match self.heaps[0] {
            0 => return None,
            h => crate::descriptor::heap(h as This),
        };
        let host = heap.host()?;
        heap.index(table)?;
        if d.entry >= entries_in(heap, table) {
            return None;
        }
        let view = crate::descriptor::view(table + u64::from(d.entry) * 32)?;
        // Diagnostics: another view's record at an entry read as constants (`list_entry`).
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::CONSTANTS_OTHER_RECORD, u64::from(!matches!(view, View::Constant(..))));
        let Some((address, size)) = direct_bytes(&view, d.end) else {
            once!("table constant view: its root SRV's entry holds a view of no buffer, it reads zeros");
            return None;
        };
        if address == 0 || size == 0 {
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_NULL, 1);
            return None;
        }
        let key = (address, size, bound.keyed(d.end));
        if let Some(gpu) = self.direct.get(list.refresh_key(), key) {
            return gpu;
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::DIRECT_BOUND, 1);
        let at = table_constants(list, host, &mut self.memo, address, size);
        // A point-in-list snapshot (card copy or piece system copy, or a copy on the card
        // `direct_place` made) is of the bytes where the list stands: the list's shaders or
        // copies may write them before another bind.
        let mut keep = !matches!(at, Some(Constants::Copied(..)));
        let gpu = at.and_then(|at| self.direct_place(list, d, bound, at, address, size)).map(|(gpu, snapshot)| {
            keep &= !snapshot;
            gpu
        });
        if gpu.is_none() {
            once!("table constant view: no memory for its root SRV's bytes, it reads zeros");
        }
        if keep {
            self.direct.put(key, gpu);
        }
        gpu
    }

    /// [`Self::direct_constants`] for a root constant buffer bound below its view
    /// ([`DirectAs::Rows`]), found once for the stage being bound (`Scratch::direct`): its
    /// user data's rows and its root view are of the same place, also where the answer is
    /// not kept for the list (a copy on the card is made anew at every ask).
    fn direct_bound(&mut self, list: &HostList, compute: bool, d: larp_shader::emit::DirectConstant) -> Option<u64> {
        if let Some(&(_, gpu)) = self.scratch.direct.iter().find(|found| found.0 == d.root_slot) {
            return gpu;
        }
        let gpu = self.direct_constants(list, compute, d, DirectAs::Rows);
        self.scratch.direct.push((d.root_slot, gpu));
        gpu
    }

    /// The stage's `larp_shader::emit::USER_DIRECT_ROWS` dword `dword`: for each of its
    /// tables' constant views `direct`, the rows its root constant buffer begins before
    /// the view ([`direct_rows_bits`]).
    fn direct_rows_word(
        &mut self,
        list: &HostList,
        compute: bool,
        direct: &[larp_shader::emit::DirectConstant],
        dword: u32,
    ) -> u32 {
        let mut word = 0;
        for &d in direct {
            if u32::from(d.root_slot - larp_shader::emit::SLOT_DIRECT_BASE) / 8 == dword {
                let gpu = self.direct_bound(list, compute, d);
                word |= direct_rows_bits(d.root_slot, dword, gpu);
            }
        }
        word
    }

    /// [`Self::direct_constants`]'s place of `size` bytes at `address`, read at `at`
    /// ([`direct_plan`]), and whether it is a copy on the card of the bytes where the
    /// list stands (not to be kept for another bind).
    fn direct_place(
        &mut self,
        list: &HostList,
        d: larp_shader::emit::DirectConstant,
        bound: DirectAs,
        at: Constants,
        address: u64,
        size: u32,
    ) -> Option<(u64, bool)> {
        let (buffer, offset, source) = match at {
            Constants::InHeap(units) => {
                #[cfg(feature = "diagnostics")]
                {
                    list.heap_constants(address, size, self.pipeline);
                    // As a list's heap view entry is (`crate::constcheck::read_past`).
                    let pipeline = self.pipeline;
                    crate::constcheck::read_past((pipeline, d.table_param, d.entry * 8), address, size, d.end, 0, || {
                        crate::pipeline::host_pipeline(pipeline as This)
                            .and_then(|p| p.stages.iter().find(|s| s.plan.direct.contains(&d)).map(|s| s.shader.hash.to_string()))
                            .unwrap_or_else(|| "?".to_owned())
                    });
                }
                // (The heap view is a raw view of the card buffer from its start.)
                (crate::heapfeed::card_buffer()?.0, u64::from(units) * 16, DirectSource::Heap)
            }
            Constants::At(buffer, offset, true) => (buffer, offset, DirectSource::Card),
            Constants::At(buffer, offset, false) => (buffer, offset, DirectSource::Cpu),
            Constants::Copied(buffer, offset) => (buffer, offset, DirectSource::Copied),
        };
        let end = u64::from(d.end);
        // SAFETY: a live buffer.
        let (width, gpu) = unsafe { (buffer.GetDesc().Width, buffer.GetGPUVirtualAddress()) };
        let planned = direct_plan(source, width.saturating_sub(offset), size, d.end);
        // A root constant buffer begins on 256 bytes; a root SRV (a replacement's direct form,
        // a program that keeps its root SRVs) reads the bytes where they lie ([`direct_for`]).
        let (planned, counted) = direct_for(bound, source, planned, gpu + offset, size, d.end);
        if let Some(n) = counted {
            crate::host::ROOTED[n].fetch_add(1, Ordering::Relaxed);
        }
        match planned {
            DirectPlan::InPlace => Some((gpu + offset, false)),
            // Read past what a list read: the view's bytes, then zeros up to `end`.
            DirectPlan::Padded { copy, on_card: false } => {
                once!("table constant view: its root SRV is read past what a list read, it is filled with zeros after");
                #[cfg(feature = "diagnostics")]
                crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::DIRECT_PADDED_FILLED, 1);
                let (gpu, to) = list.scratch(end)?;
                // SAFETY: `end` bytes of the list's scratch memory, which it holds until its reset.
                unsafe { std::ptr::write_bytes(to, 0, end as usize) };
                list.defer_fill(to, address as *const u8, copy as usize, crate::host::StepFrom::FillTable);
                // `LARP_COPY_CHECK`: the fed heap's bytes copied because they lie off 256
                // bytes, against the card buffer the card read them in before.
                if counted == Some(1) && source == DirectSource::Heap {
                    let pipeline = self.pipeline;
                    list.copy_checked(address, size, d.end, copy as usize, to, (d.table_param, d.entry), || {
                        crate::pipeline::host_pipeline(pipeline as This)
                            .and_then(|p| p.stages.iter().find(|s| s.plan.direct.contains(&d)).map(|s| s.shader.hash.to_string()))
                            .and_then(|hash| u64::from_str_radix(&hash, 16).ok())
                            .unwrap_or(0)
                    });
                }
                Some((gpu, false))
            }
            // Bytes on the card, which title memory may not have yet: copied on the card.
            DirectPlan::Padded { copy, on_card: true } => {
                once!("table constant view: its root SRV is read past what a list read, it is copied on the card");
                #[cfg(feature = "diagnostics")]
                crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::DIRECT_PADDED_CARD, 1);
                let shadow = self.memo.find(address, u64::from(size), Asker::Constants)?;
                list.card_constants_padded(&shadow, address, copy, end).map(|gpu| (gpu, true))
            }
        }
    }

    /// The host address a root SRV at `address` is bound at
    /// ([`root_at`]): of its bytes in a block the list handed out
    /// (`UploadBlock`: the block's bytes in this host list's upload memory,
    /// no copy of title memory, nothing to bring up to date), or in the
    /// title buffer's host copy, brought up to date and held by the list
    /// ([`refresh_root_srv`]); from the 16 bytes below for a shader that
    /// adds the rest (`larp_shader::emit::USER_VIEW_BIAS`). None, for
    /// zeros: a null address, no host copy, or an address not on 16 bytes
    /// of a shader that adds nothing (its every read would be shifted).
    ///
    /// A root descriptor, not a view: the title binds a root SRV at every
    /// draw by its address alone, and a descriptor is that address in the
    /// host copy, with no slot taken and no view made for a bind. Nothing
    /// bounds the shader's reads; the copy reaches to its buffer's end.
    /// shortcut: a root view has no size; without the engine's
    /// (`crate::rootsize`) all that is left of its buffer is brought up to
    /// date. (Root views were taken as 1 MiB: 1,452 of the 2,021 mesh vertex
    /// streams of a cutscene frame reach further, and what lay past the
    /// first megabyte was never brought up to date - meshes without bodies,
    /// exploded triangles.)
    fn root_srv(&mut self, list: &HostList, address: u64, size: u64, biased: bool) -> Option<u64> {
        #[cfg(feature = "diagnostics")]
        let null = |why: u8| {
            crate::nullviews::path(crate::nullviews::PATH_ROOT);
            crate::nullviews::made_null(why);
        };
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::buffer_null;
        if crate::shadow::in_null_page(address) {
            return None;
        }
        // The bytes kept inside the bound buffer behind the view's address, for translations
        // that read it at a fixed offset on a path their program does not take
        // (`larp_shader::emit::ROOT_VIEW_TAIL`; 0 unless `LARP_MESH_CARRY=safe`).
        let tail = larp_shader::emit::root_view_tail();
        let (gpu, offset) = if self.in_upload_block(address) {
            let Some((buffer, offset, gpu, left)) = self.upload_view(list, address) else {
                #[cfg(feature = "diagnostics")]
                null(buffer_null::NO_COPY);
                return None;
            };
            // (The block's bytes, or what the list's upload buffer has behind them.)
            // SAFETY: a live buffer.
            if left < tail && unsafe { buffer.GetDesc().Width }.saturating_sub(offset) < tail {
                return root_srv_padded(list, None, address, left, tail, biased, offset & 15);
            }
            (gpu, offset)
        } else {
            let Some(s) = self.memo.find(address, 1, Asker::RootSrv) else {
                #[cfg(feature = "diagnostics")]
                null(buffer_null::NO_COPY);
                return None;
            };
            let left = s.left(address);
            refresh_root_srv(list, &s, address, size, left);
            // SAFETY: a live buffer.
            let base = unsafe { s.buffer.GetGPUVirtualAddress() };
            let offset = s.gpu(address) - base;
            if left < tail {
                return root_srv_padded(list, Some(&s), address, left, tail, biased, offset & 15);
            }
            (s.gpu(address), offset)
        };
        match (biased, offset & 15) {
            (true, bias) => Some(gpu - bias),
            (false, 0) => Some(gpu),
            (false, _) => {
                once!(address = format_args!("{address:#x}"), "root SRV: not on 16 bytes, it reads zeros");
                #[cfg(feature = "diagnostics")]
                null(buffer_null::ROOT_OFF_16);
                None
            }
        }
    }

    /// What a root view's kept answer stands under now ([`RootUnder`]);
    /// none with the switch off, and in a diagnostics build, whose counts
    /// and checks follow every resolution.
    fn root_under(&self, list: &HostList) -> Option<RootUnder> {
        (!cfg!(feature = "diagnostics") && crate::perf_flags::root_same()).then(|| RootUnder {
            list: list.refresh_key(),
            seq: crate::descriptor::stage::seq(),
            frame: crate::frame::current(),
            opened: crate::bufobj::opened(),
            part: self.part,
            blocks: self.upload_blocks.len(),
        })
    }

    /// `LARP_FAST_HEAP_TABLES=0` disables the early `(list.id(), heaps)` cache
    /// check in `heap_buffers` and `view_shifts` (default: on).
    #[inline]
    fn fast_heap_tables() -> bool {
        crate::perf_flags::fast_heap_tables()
    }

    /// For a shader that reads buffers through descriptors from tables or
    /// the view heap: the GPU address of the bound view heap's table of raw
    /// view shifts by host slot (`larp_shader::emit::SLOT_SHIFTS`), held
    /// by `list`.
    fn view_shifts(&mut self, list: &HostList) -> Option<u64> {
        let id = list.id();
        if Self::fast_heap_tables()
            && self.heap_tables[1].0 == id
            && self.heap_tables[1].1 == self.heaps
            && self.heap_tables[1].2 != 0
        {
            return Some(self.heap_tables[1].2);
        }
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.shifts_gpu()?;
        let asked = (id, self.heaps, gpu);
        if self.heap_tables[1] == asked {
            return Some(gpu);
        }
        self.heap_tables[1] = asked;
        // The list may outlive the title's heap object, which owns the table.
        if let Some(buffer) = host.shifts_buffer()
            && list.first_use(buffer.as_raw() as usize)
        {
            list.keep(buffer);
        }
        Some(gpu)
    }

    /// Binds the buffer of zeros of a view heap's tables
    /// (`crate::shadow::heap_table_zeros`) as the root SRV at `param`, for a
    /// shader that reads buffers through a view heap when none is set: every
    /// stride and shift reads 0 (no buffer). False if there is nothing to
    /// bind.
    fn bind_heap_table_zeros(&mut self, list: &HostList, param: u32, compute: bool) -> bool {
        let Some(gpu) = crate::shadow::heap_table_zeros() else {
            return false;
        };
        // SAFETY: an open list; the buffer of zeros lives as long as the process.
        unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) };
        true
    }

    /// For a shader that picks buffers from the view heap by an index it
    /// computes (SM 6.6 dynamic resources): the GPU address of the heap's
    /// table of element strides, with every buffer view of the heap given
    /// its host slot and its memory brought up to date when `list` is
    /// submitted. Tables tell us which views a draw reads; nothing tells
    /// us which of the heap's a computed index names, so all of them are
    /// made ready, once per list.
    /// shortcut: the buffers are read, not written: what such a shader
    /// writes through a picked unordered access view stays in the host
    /// copy. A list refreshes them where it first runs such a shader;
    /// title writes recorded later in the same list are not seen.
    fn heap_buffers(&mut self, list: &HostList) -> Option<u64> {
        let _zone = larp_tracy::zone_fine!("draw: heap buffer views pass");
        let id = list.id();
        if Self::fast_heap_tables()
            && self.heap_tables[0].0 == id
            && self.heap_tables[0].1 == self.heaps
            && self.heap_tables[0].2 != 0
        {
            return Some(self.heap_tables[0].2);
        }
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        let host = heap.host()?;
        let gpu = host.strides_gpu()?;
        let asked = (id, self.heaps, gpu);
        if self.heap_tables[0] == asked {
            return Some(gpu);
        }
        self.heap_tables[0] = asked;
        // The sweep is once per list, but every bound table must live until
        // execution, including a second heap bound after the first sweep.
        if let Some(buffer) = host.strides_buffer() {
            list.keep(buffer);
        }
        // One key per list, as textures have: no title resource is there.
        const ONCE: usize = usize::MAX - 0x5e;
        if !list.first_use(ONCE) {
            return Some(gpu);
        }
        // The pass itself once per frame: per list it ran up to 51 times a
        // frame over 81,000 views and 4,100 host copies, 18 s of every
        // frame.
        // shortcut: what the title writes into such buffers between lists
        // of one frame is seen a frame late.
        static CLAIMED: AtomicU64 = AtomicU64::new(0);
        static COMPLETED: AtomicU64 = AtomicU64::new(0);
        static WHOLE_PASS: Mutex<()> = Mutex::new(());
        let frame = crate::frame::current();
        let Some(pass) = HeapPass::begin(&CLAIMED, &COMPLETED, &WHOLE_PASS, frame) else {
            crate::latewrites::list();
            return Some(gpu);
        };
        crate::latewrites::pass_begins();
        let started = std::time::Instant::now();
        // Diagnostics: the pass is a phase of its own (`crate::vmcalls`).
        let _phase = crate::vmcalls::enter(crate::vmcalls::Phase::HeapPass);
        // Per host heap: what each slot's buffer view reads, kept from pass
        // to pass ([`Picks`]; to look at all 83,000 slots takes 0.1 s at
        // best). A pass looks again at the slots something named since the
        // last one: the title wrote the slot (`HostHeap::buffer_changes`),
        // a release ended its view (`descriptor::ended_in`), or the host
        // copies of its memory changed (`descriptor::stage::changes_in`).
        // At a heap's first pass, and after more releases or changes than
        // their logs keep, it looks at all of them.
        let mut kept = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = kept
            .get_or_insert_with(Default::default)
            .entry(std::ptr::from_ref(host) as usize)
            .or_default();
        // The counts before anything is resolved: what this pass finds
        // shows every change and release up to them, and a later one names
        // its slots at the next pass.
        let seq = crate::descriptor::stage::seq();
        let ended = crate::descriptor::ended_count();
        let changes = crate::descriptor::stage::changes_in(picks.seq, seq);
        let entries = crate::descriptor::ended_in(picks.ended, ended);
        let mut slots = host.buffer_changes();
        let mut why = [0u64; 5];
        // Why this pass looks at every slot, if it does (said below).
        let whole = match (picks.passes, &changes, &entries) {
            (0, ..) => Some("the heap's first pass"),
            (_, None, _) => Some("more changes of host copies since the last pass than their log keeps"),
            (_, _, None) => Some("more views ended since the last pass than their log keeps"),
            _ => None,
        };
        let all = match (picks.passes, changes, entries) {
            (1.., Some(changes), Some(entries)) => {
                let written = slots.len();
                for entry in entries {
                    slots.extend(picks.by_entry.range((entry, 0)..=(entry, u32::MAX)).map(|&(_, slot)| slot));
                }
                let released = slots.len();
                if !changes.is_empty() {
                    let changes = joined(changes);
                    for (watch, at) in &picks.by_watch {
                        if meets(&changes, *watch) {
                            slots.extend(at.iter().copied());
                        }
                    }
                }
                why[0] = written as u64;
                why[1] = (released - written) as u64;
                why[2] = (slots.len() - released) as u64;
                false
            }
            _ => {
                slots.extend(host.buffer_slots());
                slots.extend(picks.slots.keys().copied());
                true
            }
        };
        slots.sort_unstable();
        slots.dedup();
        if all {
            why[3] = slots.len() as u64;
        }
        picks.seq = seq;
        picks.ended = ended;
        picks.passes += 1;
        // In a diagnostics build, the sweep: a share of the heap's buffer
        // slots at every pass, named or not, so that each is looked at once
        // in `SWEEP_PASSES` passes. It checks the events above: a slot it
        // finds changed that none of them named is counted and said
        // (`HEAP_SWEEP_FOUND`), and brought up to date as a named one is.
        // (One run: none found in 45 reports, 16,000 slots swept a frame.)
        // Without it a slot is looked at when an event names it, and at no
        // other time.
        #[cfg(feature = "diagnostics")]
        let named = slots.len();
        #[cfg(feature = "diagnostics")]
        if !all {
            let share = host.buffer_slot_count().div_ceil(SWEEP_PASSES);
            let swept = host.buffer_slots_from(picks.cursor, share);
            picks.cursor = match swept.last() {
                Some(&last) if swept.len() == share => last.saturating_add(1),
                _ => 0,
            };
            for slot in swept {
                if slots[..named].binary_search(&slot).is_err() {
                    slots.push(slot);
                }
            }
            why[4] = (slots.len() - named) as u64;
        }
        for (count, n) in HEAP_PASS_WHY.iter().zip(why) {
            count.fetch_add(n, Ordering::Relaxed);
        }
        // Whether the device was there before the pass: a view that removes
        // it is named below.
        static GONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let mut alive = !GONE.load(Ordering::Relaxed) && crate::descriptor::host::device_removed().is_none();
        // For the line of a long pass: when the looks began, and the
        // committed buffers made so far (by any thread).
        let (looks_began, buffers_before) = (std::time::Instant::now(), crate::hitch::new_buffers());
        let objects_before = crate::shadow::uploaded_made();
        // For the same line: this thread's own time over the looks (user,
        // kernel, and its cycles against the clock's: the share of the
        // looks' time it ran), and the longest single look with its slot.
        let ran_before = PassClock::now();
        let mut longest = (std::time::Duration::ZERO, 0);
        for (n, &index) in slots.iter().enumerate() {
            let look_began = std::time::Instant::now();
            // For a slot of the sweep's share: whether the title wrote it
            // since the pass began, and the counts now. Taken before the
            // look, which may make a copy itself.
            #[cfg(feature = "diagnostics")]
            let swept = (n >= named).then(|| {
                (
                    host.buffer_changed(index),
                    crate::descriptor::stage::seq(),
                    crate::descriptor::ended_count(),
                )
            });
            let handle = heap.handle(index);
            let view = handle.and_then(|handle| host.mirror(index, handle, true));
            let now = match (&view, handle) {
                (Some(view), Some(handle)) => {
                    // Every 64 views while the device lives (a cheap query).
                    if alive
                        && n % 64 == 63
                        && let Some(why) = crate::descriptor::host::device_removed()
                    {
                        alive = false;
                        GONE.store(true, Ordering::Relaxed);
                        let last: Vec<String> = slots[n - 63..=n]
                            .iter()
                            .filter_map(|&i| {
                                crate::descriptor::view(heap.handle(i)?)
                                    .map(|v| format!("{i}: {v:?}"))
                            })
                            .map(|s| s.chars().take(200).collect())
                            .collect();
                        tracing::error!(why, slot = index, "host device: removed while buffer views of the heap were made; one of: {last:#?}");
                        crate::host::log_removal_context();
                    }
                    // The copy the slot shows (`buffer_copy`), not the one
                    // the view's range alone would find.
                    crate::descriptor::host::buffer_copy_watched(view).map(|(found, watch)| {
                        let copy = found.map(|((shadow, address, len), _)| {
                            #[cfg(feature = "diagnostics")]
                            if host.shows(index, &shadow.buffer) == Some(false) {
                                HEAP_VIEWS_ELSEWHERE.fetch_add(1, Ordering::Relaxed);
                            }
                            (shadow.shared(), address, address + len)
                        });
                        Picked { copy, watch, entry: crate::descriptor::entry_at(handle) }
                    })
                }
                _ => None,
            };
            #[cfg(feature = "diagnostics")]
            if let Some((written, seq_then, ended_then)) = swept
                && let before = picks.slots.get(&index)
                && let Some(what) = Picks::unheard(before, view.is_some(), now.as_ref())
                && !written
            {
                // Named since the pass began, for the next pass: by a
                // change of the copies of its memory, or by a release that
                // ended its view. (A log that lost some counts as naming.)
                let watches = [before.map(|p| p.watch), now.as_ref().map(|p| p.watch)];
                let changed = crate::descriptor::stage::changes_in(seq, seq_then).is_none_or(|told| {
                    let told = joined(told);
                    watches.iter().flatten().any(|watch| meets(&told, *watch))
                });
                let released = crate::descriptor::ended_in(ended, ended_then)
                    .is_none_or(|gone| before.and_then(|p| p.entry).is_some_and(|entry| gone.contains(&entry)));
                if !changed && !released {
                    HEAP_SWEEP_FOUND[what].fetch_add(1, Ordering::Relaxed);
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 32 {
                        const WHAT: [&str; 5] = [
                            "its view had ended",
                            "its memory has no copy any more",
                            "its memory has a copy where it had none",
                            "its memory has another copy",
                            "its view reads another range of the same copy",
                        ];
                        let text: String =
                            view.as_ref().map(|v| format!("{v:?}")).unwrap_or_default().chars().take(200).collect();
                        tracing::warn!(
                            slot = index,
                            found = WHAT[what],
                            watched = ?before.map(|p| format!("{:#x}..{:#x}", p.watch.0, p.watch.1)),
                            entry = ?before.and_then(|p| p.entry),
                            view = %text,
                            "buffer views picked by index: the sweep found a slot changed that no event had named (the \
                             first 32 are said)"
                        );
                    }
                }
            }
            picks.update(index, now);
            let took = look_began.elapsed();
            if took > longest.0 {
                longest = (took, index);
            }
        }
        let ran = ran_before.since();
        // Per host copy, the span its picked views cover ([`Picks`]' own).
        let views = picks.views;
        let spans = picks.published_spans();
        let (looks, buffers_after, refresh_began) =
            (looks_began.elapsed(), crate::hitch::new_buffers(), std::time::Instant::now());
        let objects_after = crate::shadow::uploaded_made();
        // Refresh can defer work on the list. Let heap destruction acquire
        // HEAP_PICKS independently of that work.
        drop(kept);
        // Memory that is not write-watched is copied whole by every refresh
        // (and must be refreshed every frame so streamed geometry is never
        // drawn from stale buffers). Each copy tracks its own monotonic
        // last-refreshed frame stamp (`Shadow::whole_due`) so an unwatched
        // copy is refreshed at most once per strictly newer frame without
        // keeping a map of past copy IDs.
        for (shadow, from, to) in spans.iter() {
            if shadow.unwatched() && !shadow.whole_due(frame) {
                continue;
            }
            shadow.refresh(list, *from, to - from, Ask::sized(Who::HeapViews, to - from));
        }
        pass.finish();
        crate::latewrites::pass_ended(frame);
        HEAP_PASS_VIEWS[0].fetch_add(slots.len() as u64, Ordering::Relaxed);
        HEAP_LOOKS.fetch_add(slots.len() as u64, Ordering::Relaxed);
        HEAP_PASS_VIEWS[1].fetch_add(spans.len() as u64, Ordering::Relaxed);
        HEAP_BUFFER_PASSES.fetch_add(1, Ordering::Relaxed);
        HEAP_BUFFER_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        crate::hitch::cost(crate::hitch::Cost::HeapPass, started.elapsed().as_micros() as u64);
        // A long pass says where its time went: the first of a run.
        if started.elapsed() >= LONG_PASS {
            static SAID: AtomicU64 = AtomicU64::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < WHOLE_PASSES_SAID {
                tracing::info!(
                    "buffer views picked by index: a long pass, {:.1} ms: {} slots looked at ({} written, {} whose view \
                     ended, {} whose copies changed, {} as every slot) in {:.1} ms, while {} committed host buffers \
                     were made in {:.1} ms (any thread; buffer objects' copies made meanwhile: {} placed in shared \
                     heaps, {} committed); {} host copies refreshed in {:.1} ms; over the looks this thread had {:.1} ms \
                     of user and {:.1} ms of kernel time (in steps of the system's tick) and ran {:.0} % of their time \
                     by its cycles; the longest look {:.2} ms, slot {}",
                    started.elapsed().as_secs_f64() * 1e3,
                    slots.len(),
                    why[0],
                    why[1],
                    why[2],
                    why[3],
                    looks.as_secs_f64() * 1e3,
                    buffers_after.0 - buffers_before.0,
                    (buffers_after.1 - buffers_before.1) as f64 / 1e3,
                    objects_after[0] - objects_before[0],
                    objects_after[1] - objects_before[1],
                    spans.len(),
                    refresh_began.elapsed().as_secs_f64() * 1e3,
                    ran.user_us as f64 / 1e3,
                    ran.kernel_us as f64 / 1e3,
                    ran.share() * 100.0,
                    longest.0.as_secs_f64() * 1e3,
                    longest.1,
                );
            }
        }
        // A pass over every slot is the slow one (tens of milliseconds on
        // the thread that records the list): each of the first of a run is
        // said with its cause and time, the rest counted in the last line.
        if let Some(whole) = whole {
            static SAID: AtomicU64 = AtomicU64::new(0);
            let said = SAID.fetch_add(1, Ordering::Relaxed) + 1;
            if said <= WHOLE_PASSES_SAID {
                tracing::info!(
                    "buffer views picked by index: a pass over every slot ({whole}): {} slots, {} host copies \
                     refreshed, {:.1} ms (pass {said} of this kind; the first {WHOLE_PASSES_SAID} are said)",
                    slots.len(),
                    spans.len(),
                    started.elapsed().as_secs_f64() * 1e3,
                );
            }
        }
        static LOGGED: AtomicU64 = AtomicU64::new(0);
        // The first pass and every growth of the set by half.
        let seen = LOGGED.load(Ordering::Relaxed);
        if u64::from(views) > seen + seen / 2 {
            LOGGED.store(u64::from(views), Ordering::Relaxed);
            tracing::debug!(
                slots = slots.len(),
                views,
                copies = spans.len(),
                mb = spans.iter().map(|s| s.2 - s.1).sum::<u64>() >> 20,
                ms = started.elapsed().as_millis(),
                "buffer views picked by index: those of the heap made ready"
            );
        }
        Some(gpu)
    }

    /// For the frame listing, after a dropped dispatch's line: its group
    /// counts and the compute root arguments it was recorded with (root
    /// constants as hex dwords, root views with the title buffer they
    /// point into). A program that does not translate has no bindings to
    /// list; these say which memory it would have read and written.
    #[cfg(feature = "diagnostics")]
    fn list_dropped_roots(&self, groups: [u32; 3]) {
        crate::capture::op(0, || {
            use std::fmt::Write;
            let [x, y, z] = groups;
            let mut text = format!("  its roots ({x}x{y}x{z}):");
            for (slot, root) in self.compute.iter().enumerate() {
                match root {
                    Root::None => {}
                    Root::Table(a) => {
                        let _ = write!(text, " {slot}=table {a:#x}");
                    }
                    Root::Constants(v) => {
                        let _ = write!(text, " {slot}=constants {:x?}", &v[..v.len().min(48)]);
                    }
                    Root::View(a, size) => {
                        let _ = write!(text, " {slot}=view {a:#x}");
                        if *size != 0 {
                            let _ = write!(text, " of {size} bytes");
                        }
                        match crate::shadow::extent(*a) {
                            Some((start, len)) => {
                                let _ = write!(text, " in buffer {start:#x}+{len:#x}");
                            }
                            None => text.push_str(" in no buffer"),
                        }
                    }
                }
            }
            text
        });
    }

    /// Diagnostics: a draw, dispatch or indirect execution was recorded
    /// into `list` (`compute`: with the compute roots). Its unordered access
    /// views ([`State::view_keys`]) are compared with those bound earlier in
    /// the host list (`crate::barriers` counts):
    /// - `indirect`, an indirect execution of the title's record: `None`
    ///   when clamped, else the record's range. As
    ///   [`crate::barriers::Execution`] has it: the record in a view bound
    ///   earlier in the list, and
    ///   whether a title barrier ordering execute-indirect stands after the
    ///   last such bind; or bound nowhere earlier in it.
    /// - Whether a command that may store bound one of the views earlier in
    ///   the list with no barrier call since: on the host nothing orders the
    ///   two (texture transitions the layer records at binds are not
    ///   counted as barrier calls: an upper bound).
    #[cfg(feature = "diagnostics")]
    fn note_views(&mut self, list: &HostList, compute: bool, indirect: Option<Option<(u64, u64)>>) {
        let (calls, ordering) = crate::barriers::epochs(list);
        let id = list.id();
        let mut views = std::mem::take(&mut self.views);
        if views.list != id {
            views.bound.clear();
            views.indirect = false;
            views.list = id;
        }
        views.keys.clear();
        views.uses.clear();
        let stores = self.view_keys(compute, &mut views.keys);
        self.read_keys(compute, &mut views.uses);
        if let Some(Some((at, len))) = indirect {
            views.uses.push((ViewKey::Range(at, at.saturating_add(len.max(1))), crate::unordered::Use::Record));
        }
        let command = crate::unordered::Command { program: self.pipeline, dispatch: compute, stores };
        let pairs = crate::barriers::stores(list, |s| s.command(command, &views.keys, &views.uses));
        crate::unordered::count(&pairs, |p| {
            crate::pipeline::peek_host_pipeline(p as This).map_or_else(|| format!("pipeline {p:#x}"), |p| p.name.clone())
        });
        if let Some(record) = indirect {
            use crate::barriers::Execution;
            let first = !std::mem::replace(&mut views.indirect, true);
            let e = match record {
                None => Execution::Clamped,
                Some((at, len)) => {
                    let r = ViewKey::Range(at, at.saturating_add(len.max(1)));
                    match views.bound.iter().filter(|b| b.key.meets(&r)).map(|b| b.ordering).max() {
                        Some(last) => Execution::Bound(last < ordering),
                        None => Execution::Elsewhere,
                    }
                }
            };
            crate::barriers::execution(e, first);
        }
        if views.keys.iter().any(|k| {
            views
                .bound
                .iter()
                .any(|b| b.stored == Some(calls) && b.key.meets(k))
        }) {
            crate::barriers::unordered(indirect.is_some());
        }
        let Views { bound, keys, .. } = &mut views;
        for k in keys.iter() {
            match bound.iter_mut().find(|b| b.key == *k) {
                Some(b) => {
                    b.ordering = ordering;
                    if stores {
                        b.stored = Some(calls);
                    }
                }
                None => bound.push(Bound { key: *k, ordering, stored: stores.then_some(calls) }),
            }
        }
        self.views = views;
    }

    /// Diagnostics: what the bound pipeline's stages read through shader
    /// resource and constant views, into `uses`, seen as far as
    /// [`State::view_keys`] sees the unordered ones. (A constant view of a
    /// table is a copy in the list's own memory for most programs.)
    #[cfg(feature = "diagnostics")]
    fn read_keys(&self, compute: bool, uses: &mut Vec<(ViewKey, crate::unordered::Use)>) {
        use crate::unordered::Use;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return;
        };
        let roots = self.roots_ref(compute);
        for stage in &p.stages {
            for &(slot, _) in stage.root_srvs.iter().chain(&stage.root_cbvs) {
                if slot >= larp_shader::emit::sites::SLOT_RTAS {
                    continue;
                }
                if let Some(&Root::View(address, size)) = roots.get(usize::from(slot)) {
                    uses.push((ViewKey::Range(address, address.saturating_add(size.max(4))), Use::Buffer));
                }
            }
            let t = stage.translated();
            for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind == ResourceType::Srv) {
                let Some(&Root::Table(table)) = roots.get(usize::from(u.slot)) else {
                    continue;
                };
                let Some(view) = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) else {
                    continue;
                };
                uses.push(match (crate::descriptor::host::buffer_range(&view), &view) {
                    (Some((at, len)), _) => (ViewKey::Range(at, at.saturating_add(len.max(1))), Use::Buffer),
                    (None, View::Shader(r, _)) => (ViewKey::Texture(*r), Use::Texture),
                    (None, View::Placed(false, _, desc)) => {
                        (ViewKey::Texture((u64::from(desc[10]) | u64::from(desc[11]) << 32) as usize), Use::Texture)
                    }
                    _ => continue,
                });
            }
        }
    }

    /// Diagnostics: the unordered access views the bound pipeline's stages
    /// name, into `keys`: root views by the title's address and the size
    /// its setter stored (4 bytes when none), the first view of each table
    /// entry the program reads as unordered access (buffers by the range
    /// they view, textures by resource); the layer's own slots and the views
    /// a program picks from the heap by index are not seen. Whether a stage
    /// may store.
    #[cfg(feature = "diagnostics")]
    fn view_keys(&self, compute: bool, keys: &mut Vec<ViewKey>) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let roots = self.roots_ref(compute);
        let mut stores = false;
        for stage in &p.stages {
            let t = stage.translated();
            stores |= t.stores || t.stores_images;
            for &(slot, _) in &stage.root_uavs {
                if slot >= larp_shader::emit::sites::SLOT_RTAS {
                    continue;
                }
                if let Some(&Root::View(address, size)) = roots.get(usize::from(slot)) {
                    keys.push(ViewKey::Range(address, address.saturating_add(size.max(4))));
                }
            }
            for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind == ResourceType::Uav) {
                let Some(&Root::Table(table)) = roots.get(usize::from(u.slot)) else {
                    continue;
                };
                let Some(view) = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) else {
                    continue;
                };
                let key = match (crate::descriptor::host::buffer_range(&view), &view) {
                    (Some((at, len)), _) => ViewKey::Range(at, at.saturating_add(len.max(1))),
                    (None, View::Unordered(r, _, desc)) => {
                        match crate::resource::buffer_bytes(*r as This) {
                            Some((base, size)) if desc.is_none() => ViewKey::Range(
                                base as u64,
                                (base as u64).saturating_add(size.max(1)),
                            ),
                            _ => ViewKey::Texture(*r),
                        }
                    }
                    (None, View::Placed(true, _, desc)) => {
                        ViewKey::Texture((u64::from(desc[10]) | u64::from(desc[11]) << 32) as usize)
                    }
                    _ => continue,
                };
                keys.push(key);
            }
        }
        stores
    }

    /// Runs a dispatch on the host. `threads`: x, y and z count threads
    /// (`DispatchX` with the hardware's `USE_THREAD_DIMENSIONS`), else
    /// thread groups.
    pub(crate) fn dispatch(&mut self, list: &HostList, x: u32, y: u32, z: u32, threads: bool) {
        // (bottom-level builds held back on this list go before a dispatch: it may write
        // vertices a held build reads, or trace what one writes)
        crate::rt::between(list, crate::rt_tune::Between::Dispatch);
        if crate::pipeline::is_skipped(self.pipeline as This) {
            list.draw_counts.dropped();
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return;
        }
        // The console's structure builder never runs (`crate::bvh`): reached only with its
        // calls not hooked.
        if crate::pipeline::is_builder(self.pipeline as This) {
            list.draw_counts.dropped();
            once!("ray-tracing structure builder: a stage of the console's is dispatched (its calls are not hooked), not run");
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_why_of(
                self.pipeline as This,
                "a stage of the console's ray-tracing structure builder, which never runs".to_owned(),
            );
            return;
        }
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            once!(
                pipeline = format_args!("{:#x}", self.pipeline),
                "dispatch: dropped, no host pipeline"
            );
            list.draw_counts.dropped();
            #[cfg(feature = "diagnostics")]
            {
                crate::pipeline::note_drop(self.pipeline as This);
                self.list_dropped_roots([x, y, z]);
            }
            return;
        };
        if !p.compute {
            once!("dispatch: dropped, with a graphics pipeline");
            return;
        }
        self.nan_who(list, "dispatch", [x, y, z, 0], true);
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else { return };
        self.note_hair_tables(p);
        // Nothing to run (its pipeline looked up above, as for any).
        if skip_empty() && nothing_to_dispatch([x, y, z]) {
            #[cfg(feature = "diagnostics")]
            EMPTY_SKIPPED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if !self.bind(list, p, true) {
            list.draw_counts.dropped();
            return;
        }
        let asked = [x, y, z];
        let [x, y, z] = if threads { groups_of(p, asked) } else { asked };
        #[cfg(feature = "diagnostics")]
        if threads {
            let all = |n: [u32; 3]| n.iter().map(|n| u64::from(*n)).product();
            crate::list::note_dispatch_x(all(asked), all([x, y, z]));
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| self.op_text(format!("dispatch {x}x{y}x{z}"), true));
        #[cfg(not(feature = "diagnostics"))]
        list.note_program(|| self.program_text("dispatch"));
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, true, || format!("dispatch {x}x{y}x{z}"));
        match group_base(p) {
            Some((param, dword)) if x > crate::indirect::PART => {
                // More than the host runs in one dimension: in parts.
                // SAFETY: an open list with everything set; the parameter
                // and dword are the pipeline's.
                unsafe {
                    let mut base = 0;
                    while base < x {
                        list.list.SetComputeRoot32BitConstant(param, base, dword);
                        list.list.Dispatch((x - base).min(crate::indirect::PART), y, z);
                        base += crate::indirect::PART;
                    }
                    list.list.SetComputeRoot32BitConstant(param, 0, dword);
                }
                self.sent.forget(true, param);
            }
            // SAFETY: an open list with everything set.
            _ => unsafe { list.list.Dispatch(x, y, z) },
        }
        order_after(list, p);
        if ![x, y, z].contains(&0) && crate::dlss::rr::asked() {
            if p.stages.first().is_some_and(|stage| matches!(stage.shader.hash.as_str(), "7168dd781ca7efb9" | "fd8393c7f4e0e3da")) {
                self.record_reflection_camera();
                self.note_reflection_rays(p);
            }
            if crate::dlss::rr::water::requested()
                && p.stages.first().is_some_and(|stage| matches!(stage.shader.hash.as_str(), "11276d0c8bbe180a" | "049459e0c78e0d50"))
            {
                self.note_water();
            }
            if crate::dlss::rr::water::requested()
                && p.stages.first().is_some_and(|stage| stage.shader.hash == "441c0b3940ddfa2d")
            {
                self.note_water_owner();
            }
            if crate::dlss::rr::glass::requested()
                && p.stages.first().is_some_and(|stage| stage.shader.hash == "1069ceb574bc92ca")
            {
                self.note_glass();
            }
            self.reflection_energy_after(list, p);
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.note_views(list, true, None);
        list.draw_counts.dispatched();
    }

    /// The extent of the output of the water or alpha reflection resolve when its
    /// ray grid (current color at table dword 72, ray word at 40) is the output's size and both
    /// outputs (80, 88) are one R32_UINT texture; else none, and the resolve stores its own result.
    fn water_resolve_extent(&self) -> Option<u32> {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;
        let Root::Table(table) = self.roots_ref(true).get(1)? else { return None };
        let views = [72, 40, 80, 88].map(|slot| crate::descriptor::view(table + slot * 4));
        let described = |resource: usize| crate::resource::host_resource(resource as This)
            // SAFETY: a live host copy.
            .map(|r| unsafe { r.GetDesc() })
            .map(|d| (d.Format.0, d.Width, d.Height));
        match views {
            [Some(View::Shader(input, _)), Some(View::Shader(owner, _)), Some(View::Unordered(output, _, uav)),
             Some(View::Unordered(alias, _, alias_uav))] => {
                let formats = [uav, alias_uav].map(|words| words.map(|w| crate::descriptor::host::uav_desc(&w).Format));
                let shapes = [input, owner, output].map(described);
                let fits = output == alias
                    && formats.iter().all(|f| f.is_none_or(|f| f == DXGI_FORMAT_R32_UINT))
                    && shapes.iter().all(|s| s.is_some_and(|s| s.1 == shapes[2].map_or(0, |o| o.1) && s.2 == shapes[2].map_or(0, |o| o.2)))
                    && shapes[2].is_some_and(|s| s.0 == DXGI_FORMAT_R32_UINT.0 && s.1 <= u64::from(u16::MAX) && s.2 <= u32::from(u16::MAX));
                static LOGGED: std::sync::Once = std::sync::Once::new();
                LOGGED.call_once(|| {
                    if fits {
                        tracing::info!(?shapes, "RR water or alpha resolve: the raw store is on (color, ray word, output: format, width, height)");
                    } else {
                        tracing::warn!(?shapes, same = output == alias, "RR water or alpha resolve: unexpected ray grid or output, the resolve keeps its own store");
                    }
                });
                fits.then(|| shapes[2].map(|s| s.1 as u32 | s.2 << 16)).flatten()
            }
            _ => {
                static LOGGED: std::sync::Once = std::sync::Once::new();
                LOGGED.call_once(|| tracing::warn!(views = ?views.map(|v| v.map(|v| std::mem::discriminant(&v))), "RR water resolve: unexpected views"));
                None
            }
        }
    }

    /// The extent of the opaque reflection resolve (`4031c6c05fa7ec48`) when `LARP_RR=1`
    /// patches are active and its input (table dword 48) and aliased R32_UINT outputs (120, 136) match.
    fn reflection_resolve_extent(&self) -> Option<u32> {
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32_UINT};
        if !CURRENT_REFLECTION_RESOLVE.load(Ordering::Relaxed) {
            return None;
        }
        let Root::Table(table) = self.roots_ref(true).get(1)? else { return None };
        let [Some(View::Shader(input, srv)), Some(View::Unordered(output, 0, uav)), Some(View::Unordered(alias, 0, alias_uav))] =
            [48, 120, 136].map(|slot| crate::descriptor::view(table + slot * 4))
        else {
            return None;
        };
        if input == output || output != alias {
            return None;
        }
        if let Some(words) = &srv {
            let desc = crate::descriptor::host::srv_desc(words);
            if desc.Format != DXGI_FORMAT_R11G11B10_FLOAT || desc.ViewDimension != D3D12_SRV_DIMENSION_TEXTURE2D {
                return None;
            }
            // SAFETY: the dimension selects Texture2D.
            if unsafe { desc.Anonymous.Texture2D.MostDetailedMip != 0 || desc.Anonymous.Texture2D.PlaneSlice != 0 } {
                return None;
            }
        }
        for words in [uav, alias_uav].iter().flatten() {
            let desc = crate::descriptor::host::uav_desc(words);
            if desc.Format != DXGI_FORMAT_R32_UINT || desc.ViewDimension != D3D12_UAV_DIMENSION_TEXTURE2D {
                return None;
            }
            // SAFETY: the dimension selects Texture2D.
            if unsafe { desc.Anonymous.Texture2D.MipSlice != 0 || desc.Anonymous.Texture2D.PlaneSlice != 0 } {
                return None;
            }
        }
        let input = crate::resource::host_resource(input as This)?;
        let output = crate::resource::host_resource(output as This)?;
        if input.as_raw() == output.as_raw() {
            return None;
        }
        // SAFETY: both resources have live host copies.
        let [src, dst] = [input, output].map(|resource| unsafe { resource.GetDesc() });
        if src.Format != DXGI_FORMAT_R11G11B10_FLOAT
            || dst.Format != DXGI_FORMAT_R32_UINT
            || [src, dst].iter().any(|desc| {
                desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                    || desc.DepthOrArraySize != 1
                    || desc.SampleDesc.Count != 1
                    || desc.Width == 0
                    || desc.Height == 0
                    || desc.Width > u64::from(u16::MAX)
                    || desc.Height > u32::from(u16::MAX)
            })
            || (src.Width, src.Height) != (dst.Width, dst.Height)
        {
            return None;
        }
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| tracing::info!(width = src.Width, height = src.Height, "RR uses current opaque reflection color"));
        Some(src.Width as u32 | src.Height << 16)
    }

    /// Records the opaque ray words texture (`table + 136 * 4`) written by the opaque ray pre-pass
    /// (`fd8393c7f4e0e3da`) for [`crate::dlss::rr::energy`].
    fn note_reflection_rays(&self, p: &HostPipeline) {
        use crate::dlss::rr::energy;
        if !energy::on() || p.stages.first().is_none_or(|stage| stage.shader.hash != "fd8393c7f4e0e3da") {
            return;
        }
        let [_, Root::Table(table), ..] = self.roots_ref(true).as_slice() else { return };
        if let Some(View::Unordered(rays, _, _)) = crate::descriptor::view(table + 136 * 4) {
            energy::note_rays(rays);
        }
    }

    /// Runs [`crate::dlss::rr::energy::apply`] right after `4031c6c05fa7ec48` so the
    /// lighting reads per-pixel samples whose mean matches the title's two-stage weighted mean.
    fn reflection_energy_after(&mut self, list: &HostList, p: &HostPipeline) {
        use crate::dlss::rr::energy;
        if !energy::on()
            || !CURRENT_REFLECTION_RESOLVE.load(Ordering::Relaxed)
            || p.stages.first().is_none_or(|stage| stage.shader.hash != "4031c6c05fa7ec48")
        {
            return;
        }
        let [Root::Table(scene), Root::Table(table), ..] = self.roots_ref(true).as_slice() else { return };
        let (scene, table) = (*scene, *table);
        let [Some(View::Shader(samples, _)), Some(View::Shader(material, mat_words)),
             Some(View::Unordered(lit, 0, _)), Some(View::Unordered(alias, 0, _))] =
            [48, 96, 120, 136].map(|slot| crate::descriptor::view(table + slot * 4))
        else {
            return;
        };
        if samples == lit || lit != alias {
            return;
        }
        let Some(View::Shader(exposure, exp_words)) = crate::descriptor::view(scene + 688 * 4) else { return };
        let resolve_buffer = |view: &Option<View>, needed: u64| -> Option<(Option<crate::dlss::rr::BufferSlice>, u64, u64)> {
            let (address, size) = match view.as_ref()? {
                View::Constant(address, size) => (*address, u64::from(*size)),
                buffer => {
                    let (_, address, size) = crate::descriptor::host::buffer_copy(buffer)?;
                    (address, size)
                }
            };
            if size < needed {
                return None;
            }
            let gpu = crate::shadow::find(address, needed).and_then(|shadow| {
                let offset = shadow.offset_in(address)?;
                (offset.is_multiple_of(4) && shadow.left(address) >= needed).then(|| {
                    shadow.refresh(list, address, needed, Ask::sized(Who::TableCbv, needed));
                    crate::dlss::rr::BufferSlice {
                        buffer: shadow.buffer.clone(),
                        offset,
                        size: needed as u32,
                    }
                })
            });
            Some((gpu, address, size))
        };
        let read_cpu_f32 = |address: u64, size: u64, at: u64| -> Option<f32> {
            let mut bytes = [0u8; 4];
            (size >= at + 4 && crate::host::read_into((address + at) as *const u8, &mut bytes))
                .then(|| f32::from_le_bytes(bytes))
        };
        let frame = crate::descriptor::view(scene + 1032 * 4);
        let scales = crate::descriptor::view(scene + 176 * 4);
        let Some((scales_gpu, scales_addr, scales_size)) = resolve_buffer(&scales, 8) else { return };
        let Some((frame_gpu, frame_addr, frame_size)) = resolve_buffer(&frame, 0x194) else { return };
        let (in_scale, out_scale) = if scales_gpu.is_some() {
            (1.0, 1.0)
        } else {
            let (Some(a), Some(b)) = (
                read_cpu_f32(scales_addr, scales_size, 0),
                read_cpu_f32(scales_addr, scales_size, 4),
            ) else {
                return;
            };
            (a, b)
        };
        let (s1_const, s2_const, spatial_taps) = if frame_gpu.is_some() {
            (0.0, 0.0, 2.0)
        } else {
            let (Some(s1), Some(s2)) = (
                read_cpu_f32(frame_addr, frame_size, 0x190),
                read_cpu_f32(frame_addr, frame_size, 0x90),
            ) else {
                return;
            };
            (s1, s2, read_cpu_f32(frame_addr, frame_size, 0x74).unwrap_or(2.0))
        };
        let inputs = energy::Inputs {
            scales_gpu,
            frame_gpu,
            in_scale,
            out_scale,
            s1_const,
            s2_const,
            spatial_taps,
        };
        crate::cardzones::own(list, "layer: RR reflection energy");
        if energy::apply(list, samples, material, mat_words, exposure, exp_words, lit, inputs) {
            self.after_foreign(list);
        }
    }

    /// At the alpha resolve: the glass layer (scene table dword 936), the glass ray's distance
    /// (table dword 16), and the glass ray word (table dword 40) for [`crate::dlss::rr::glass`].
    fn note_glass(&self) {
        if let [Root::Table(scene), Root::Table(layer), ..] = self.roots_ref(true).as_slice()
            && let Some(View::Shader(glass, _)) = crate::descriptor::view(scene + 936 * 4)
            && let Some(View::Shader(distance, _)) = crate::descriptor::view(layer + 16 * 4)
        {
            let owner = match crate::descriptor::view(layer + 40 * 4) {
                Some(View::Shader(owner, _)) => Some(owner),
                _ => None,
            };
            crate::dlss::rr::glass::note(glass, distance, owner);
        }
    }

    /// At a water ray prepass: its water target (table dword 72), water depth (24), ray distance
    /// (120) and the frame constant 0x264 (scene table dword 1032) for [`crate::dlss::rr::water`].
    fn note_water(&self) {
        if let [Root::Table(scene), Root::Table(water), ..] = self.roots_ref(true).as_slice()
            && let Some(View::Shader(target, _)) = crate::descriptor::view(water + 72 * 4)
            && let Some(View::Shader(depth, _)) = crate::descriptor::view(water + 24 * 4)
            && let Some(View::Unordered(hit, _, _)) = crate::descriptor::view(water + 120 * 4)
        {
            let mut bias = 0.0f32;
            let mut frame_gpu = None;
            if let Some(View::Constant(address, size)) = crate::descriptor::view(scene + 1032 * 4)
                && size >= 0x268
            {
                let needed = 0x268u64;
                frame_gpu = crate::shadow::find(address, needed).and_then(|shadow| {
                    let offset = shadow.offset_in(address)?;
                    (offset.is_multiple_of(4) && shadow.left(address) >= needed).then(|| {
                        crate::dlss::rr::BufferSlice {
                            buffer: shadow.buffer.clone(),
                            offset,
                            size: needed as u32,
                        }
                    })
                });
                if frame_gpu.is_none() {
                    let mut raw = [0; 4];
                    if crate::host::read_into((address + 0x264) as *const u8, &mut raw) {
                        bias = f32::from_le_bytes(raw);
                    }
                }
            }
            crate::dlss::rr::water::note(target, depth, hit, bias, frame_gpu);
        }
    }

    /// At the water reflection resolve (`441c0b3940ddfa2d`): the ray word texture (table dword 40)
    /// so [`crate::dlss::rr::water`] ignores stale hit distances on budgeted (bit-29) texels.
    fn note_water_owner(&self) {
        if let [_, Root::Table(layer), ..] = self.roots_ref(true).as_slice()
            && let Some(View::Shader(owner, _)) = crate::descriptor::view(layer + 40 * 4)
        {
            crate::dlss::rr::water::note_owner(owner);
        }
    }

    fn record_reflection_camera(&self) {
        if let [Root::Table(scene), Root::Table(reflections), ..] = self.roots_ref(true).as_slice()
            && let Some(View::Shader(depth, _)) = crate::descriptor::view(scene + 752 * 4)
            && let Some(View::Constant(address, 480)) = crate::descriptor::view(reflections + 144 * 4)
        {
            let mut bytes = [0; 480];
            if crate::host::read_into(address as *const u8, &mut bytes) {
                crate::dlss::rr::note_view(&bytes, None, depth);
            }
        }
    }

    /// `LARP_NAN_WHO` (`crate::dlss::nanwho`), before a draw or dispatch is prepared: the
    /// count of the motion vectors' non-finite texels where one is due on this list. A count
    /// leaves the list in a state of its own, as NGX does.
    /// Off (the default), this is one load and one branch in the caller: nothing is called.
    #[inline(always)]
    fn nan_who(&mut self, list: &HostList, kind: &'static str, counts: [u32; 4], compute: bool) {
        if crate::dlss::nanwho::counting() {
            self.nan_who_count(list, kind, counts, compute);
        }
    }

    /// [`Self::nan_who`] while counts are taken inside the frame.
    #[cold]
    #[inline(never)]
    fn nan_who_count(&mut self, list: &HostList, kind: &'static str, counts: [u32; 4], compute: bool) {
        let writes = !compute && self.targets.iter().any(|&t| crate::dlss::nanwho::is_vectors(t));
        let taken = crate::dlss::nanwho::before(
            list,
            || crate::pipeline::host_pipeline(self.pipeline as This).map_or_else(String::new, |p| p.name.to_string()),
            kind,
            counts,
            writes,
            || self.nan_who_bound(kind, compute),
        );
        if taken {
            self.after_foreign(list);
        }
    }

    /// What a suspect's command has bound, for [`Self::nan_who`]: with diagnostics the
    /// command as the device-removed report has it and the first bytes of each constant view
    /// its tables name (the title's bytes now, 1,024 at most; the card may read a copy); without, its targets.
    #[cfg(feature = "diagnostics")]
    fn nan_who_bound(&self, kind: &str, compute: bool) -> String {
        use std::fmt::Write;
        let mut text = self.op_text(kind.to_owned(), compute);
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else { return text };
        for named in self.record_views(p, compute) {
            let View::Constant(address, size) = named.view else { continue };
            let mut bytes = vec![0u8; (size as usize).min(1024)];
            if !crate::host::read_into(address as *const u8, &mut bytes) {
                continue;
            }
            let words: Vec<String> =
                bytes.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes([w[0], w[1], w[2], w[3]]))).collect();
            let _ = write!(text, " | constants {} t{}+{} at {address:#x} of {size}: {}", named.stage, named.slot, named.entry, words.join(" "));
        }
        text.push_str(&self.nan_who_zeros(compute));
        text
    }

    #[cfg(not(feature = "diagnostics"))]
    fn nan_who_bound(&self, kind: &str, compute: bool) -> String {
        format!("{kind} targets {:x?} depth {:#x}{}", self.targets, self.depth, self.nan_who_zeros(compute))
    }

    /// For a command the watch names (`crate::dlss::nanwho`): each constant view its tables
    /// name (the entries the stages name and those picked by a root constant, as the pass
    /// recorder takes them), with its size and which of its rows of 16 bytes are all zeros in
    /// the title's memory now (1,024 bytes at most). Matrices of the frame before that are
    /// zeros make a draw's motion vector zero divided by zero. No byte is said, only where
    /// the zeros lie.
    fn nan_who_zeros(&self, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else { return String::new() };
        let roots = self.roots_ref(compute);
        let mut text = String::new();
        let mut said = 0;
        for stage in &p.stages {
            for table_plan in &stage.plan.tables {
                let Some(&Root::Table(table)) = roots.get(usize::from(table_plan.slot)) else { continue };
                let mut entries: Vec<u32> =
                    table_plan.named.iter().enumerate().filter(|(_, n)| n.is_some()).map(|(k, _)| k as u32).collect();
                for index in &table_plan.indexed {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    entries.push(index.byte_offset.wrapping_add(constant << index.shift) / 32);
                }
                entries.sort_unstable();
                entries.dedup();
                for k in entries.into_iter().filter(|&k| k < LIST_MOST) {
                    let Some(View::Constant(address, size)) = crate::descriptor::view(table + u64::from(k) * 32) else { continue };
                    if said >= 24 {
                        continue;
                    }
                    said += 1;
                    let mut bytes = vec![0u8; (size as usize).min(1024)];
                    let zeros = if crate::host::read_into(address as *const u8, &mut bytes) {
                        crate::dlss::nanwho::zero_rows(&bytes)
                    } else {
                        "not read".to_owned()
                    };
                    let _ = write!(text, " | {} t{}+{k} of {size}: {zeros}", stage.shader.stage, table_plan.slot);
                }
            }
        }
        text
    }

    fn record_velocity_camera(&self) {
        let Some(pipeline) = crate::pipeline::host_pipeline(self.pipeline as This) else { return };
        if !pipeline.stages.iter().any(|stage| stage.shader.hash == "4adcfeaa24ae6450")
            || !pipeline.stages.iter().any(|stage| stage.shader.hash == "9ab96b7a002d6ac8")
        {
            return;
        }
        let Some(Root::Table(table)) = self.roots_ref(false).get(1) else { return };
        let Some(handle) = table.checked_add(8 * 4) else { return };
        let Some(View::Constant(address, 480)) = crate::descriptor::view(handle) else { return };
        let Some(viewport) = self.viewports.first() else { return };
        let mut bytes = [0; 480];
        if crate::host::read_into(address as *const u8, &mut bytes) {
            crate::dlss::rr::note_view(&bytes, Some([viewport.Width, viewport.Height]), self.depth);
        }
    }

    /// With the pass recorder on (`crate::passrec`), before an execution of
    /// the bound pipeline (`what`: the command as recorded): what it reads
    /// is recorded, and what [`crate::passrec::after`] copies of what it
    /// writes.
    #[cfg(feature = "diagnostics")]
    fn record_before(&self, list: &HostList, compute: bool, what: impl FnOnce() -> String) -> Option<crate::passrec::Token> {
        if !crate::passrec::on() {
            return None;
        }
        let p = crate::pipeline::host_pipeline(self.pipeline as This)?;
        let (targets, depth): (&[usize], _) =
            if compute { (&[], None) } else { (&self.targets, Some((self.depth, self.depth_state != DEPTH_READ))) };
        crate::passrec::before(list, p, what, || self.record_views(p, compute), targets, depth)
    }

    /// The views the tables of `p`'s stages name, as the title's records
    /// have them now: each table's entries the stage names and those it
    /// picks by a root constant (a range of several views is named by its
    /// first; a view the program reaches by a heap index it computes is not
    /// here).
    #[cfg(feature = "diagnostics")]
    fn record_views(&self, p: &HostPipeline, compute: bool) -> Vec<crate::passrec::Named> {
        let roots = self.roots_ref(compute);
        let mut out = Vec::new();
        for stage in &p.stages {
            for table_plan in &stage.plan.tables {
                let Some(&Root::Table(table)) = roots.get(usize::from(table_plan.slot)) else {
                    continue;
                };
                let mut entries: Vec<u32> = table_plan
                    .named
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| n.is_some())
                    .map(|(k, _)| k as u32)
                    .collect();
                for index in &table_plan.indexed {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    entries.push(index.byte_offset.wrapping_add(constant << index.shift) / 32);
                }
                entries.sort_unstable();
                entries.dedup();
                for k in entries.into_iter().filter(|&k| k < LIST_MOST) {
                    if let Some(view) = crate::descriptor::view(table + u64::from(k) * 32) {
                        out.push(crate::passrec::Named { stage: stage.shader.stage, slot: table_plan.slot, entry: k, view });
                    }
                }
            }
        }
        out
    }

    /// Before a draw in a frame whose targets are dumped: the grid of
    /// pixels of its first target (`capture::probe_cells`), read now or as
    /// the draw before it on this list left it. With the draw's line in the
    /// frame's operations, for [`State::cells_after`].
    #[cfg(feature = "diagnostics")]
    fn cells_before(&self, list: &HostList) -> Option<(u64, usize, u64)> {
        let target = *self.targets.first()?;
        let texture = crate::resource::host_made(target as This)?;
        let (on, of, slot) = CELLS_READ.with(std::cell::Cell::get);
        let before = if on == std::ptr::from_ref(list) as usize && of == target {
            slot
        } else {
            crate::capture::probe_cells(&list.list, texture)?
        };
        Some((crate::capture::last_op(), target, before))
    }

    /// After the draw [`State::cells_before`] was called for: reads the
    /// grid again and notes the two for the frame's `frame-<n>-cells.txt`.
    #[cfg(feature = "diagnostics")]
    fn cells_after(&self, list: &HostList, before: Option<(u64, usize, u64)>) {
        CELLS_READ.with(|c| c.set((0, 0, 0)));
        let Some((op, target, before)) = before else {
            return;
        };
        let Some(texture) = crate::resource::host_made(target as This) else {
            return;
        };
        let Some(after) = crate::capture::probe_cells(&list.list, texture) else {
            return;
        };
        crate::capture::cells_of_draw(op, target, before, after);
        CELLS_READ.with(|c| c.set((std::ptr::from_ref(list) as usize, target, after)));
    }

    /// With `LARP_DUMP_DRAW_BYTES`, in a frame whose targets are dumped,
    /// after the draw's line in the frame's operations and before the draw:
    /// for each stage whose hash the switch names, the views its program
    /// reads, with where the host holds each one's bytes, to
    /// `capture::draw_bytes` (`frame-<n>-bytes.txt`).
    ///
    /// `arguments`: an indirect execution's record, read with the first
    /// named stage. Of a dispatch only that is read.
    #[cfg(feature = "diagnostics")]
    fn draw_bytes(&self, list: &HostList, arguments: Option<crate::capture::ByteView>) {
        let Some(wanted) = crate::capture::bytes_wanted() else {
            return;
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return;
        };
        let mut arguments = arguments;
        // (The draw's line: the dump's own wait adds one.)
        let op = crate::capture::last_op();
        for stage in &p.stages {
            let hash = stage.shader.hash.to_ascii_lowercase();
            let mut entries = wanted.iter().filter(|w| hash.starts_with(w.hash.as_str())).peekable();
            if entries.peek().is_none() {
                continue;
            }
            let follows: Vec<&crate::capture::Follow> = entries.flat_map(|w| &w.follows).collect();
            let (notes, mut views) = if p.compute {
                (vec!["a dispatch: only its arguments are read".to_owned()], Vec::new())
            } else {
                self.bytes_of(stage, &follows)
            };
            if let Some(arguments) = arguments.take() {
                views.insert(0, arguments);
            }
            crate::capture::draw_bytes(list, op, stage.shader.hash.clone(), notes, views);
        }
    }

    /// [`State::draw_bytes`] for one stage of a draw: lines for what is not
    /// read, and the views to read (each with its name in the op record,
    /// its title address, and the host buffer and offset holding its bytes
    /// as the bind found them, or why none is read). Then, per follow, the
    /// source's word and the target's bytes at the offset it gives, or the
    /// bytes of the view its heap pick names.
    #[cfg(feature = "diagnostics")]
    fn bytes_of(
        &self,
        stage: &crate::pipeline::host::Stage,
        follows: &[&crate::capture::Follow],
    ) -> (Vec<String>, Vec<crate::capture::ByteView>) {
        use crate::capture::ByteView;
        // The host buffer, the offset in it, what it is, and the bytes of
        // it from there that hold the view's memory; or why none is read.
        type Host = Result<(ID3D12Resource, u64, String, u64), String>;
        let t = stage.translated();
        let mut notes = Vec::new();
        if t.host.root_srvs.contains(&larp_shader::emit::SLOT_MEMORY) {
            notes.push("reads title memory by address too: those reads are not listed".to_owned());
        }
        if t.host.root_srvs.contains(&larp_shader::emit::SLOT_STRIDES) {
            notes.push("picks buffers from the view heap by index too: only those user data names are listed".to_owned());
        }
        // A host copy at a title address: its buffer and the address's
        // offset there.
        let copy_at = |s: &crate::shadow::Shadow, address: u64| -> (ID3D12Resource, u64, String, u64) {
            // SAFETY: a live buffer.
            let base = unsafe { s.buffer.GetGPUVirtualAddress() };
            let what = format!("copy {} {}", s.id(), s.placement());
            (s.buffer.clone(), s.gpu(address) - base, what, s.left(address))
        };
        // A buffer view's host bytes: the copy the slot's making finds.
        let buffer_view = |view: &View| -> Option<(u64, u64, Host)> {
            let (address, len) = crate::descriptor::host::buffer_range(view)?;
            let host = match crate::descriptor::host::buffer_copy(view) {
                Some((s, a, _)) => Ok(copy_at(&s, a)),
                None if len == 0 => Err("an empty view".to_owned()),
                None => Err("no host copy".to_owned()),
            };
            Some((address, len, host))
        };
        // (name, title address, view bytes if known, host)
        let mut base: Vec<(String, u64, Option<u64>, Host)> = Vec::new();
        for (views, what) in [(&stage.root_cbvs, "cbv"), (&stage.root_srvs, "srv"), (&stage.root_uavs, "uav")] {
            for &(slot, _) in views {
                if slot >= larp_shader::emit::SLOT_DIRECT_BASE {
                    continue;
                }
                let name = format!("root{slot} {what}");
                let Some(&Root::View(address, size)) = self.roots_ref(false).get(usize::from(slot)) else {
                    notes.push(format!("{name}: not set"));
                    continue;
                };
                if crate::shadow::in_null_page(address) {
                    notes.push(format!("{name} {address:#x}: a null address (a buffer of zeros)"));
                    continue;
                }
                let block = self
                    .upload_blocks
                    .iter()
                    .find(|b| b.start <= address && address - b.start < b.len);
                let host: Host = match block {
                    // A view inside a block the list handed out: the
                    // block's bytes in the list's upload memory.
                    Some(UploadBlock { start, len, copy: Some((buffer, offset, gpu)) })
                        if what != "uav" && (what == "srv" || (gpu + address - start) % 256 == 0) =>
                    {
                        let into = address - start;
                        Ok((buffer.clone(), offset + into, "list upload block".to_owned(), len - into))
                    }
                    Some(UploadBlock { copy: None, .. }) if what != "uav" => {
                        Err("in a list upload block not yet copied".to_owned())
                    }
                    _ => match crate::shadow::find(address, 1) {
                        None => Err("no host copy".to_owned()),
                        // A root constant view not on 256 bytes of a copy
                        // the GPU does not own: filled in scratch (`root_view`).
                        Some(s) if what == "cbv" && s.gpu(address) % 256 != 0 && !s.owned() => Err(
                            "constants not on 256 bytes of their copy: filled from title memory into list scratch at \
                             submission"
                                .to_owned(),
                        ),
                        Some(s) => Ok(copy_at(&s, address)),
                    },
                };
                base.push((name, address, (size != 0).then_some(size), host));
            }
        }
        for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
            let kind = format!("{:?}", u.kind).to_ascii_lowercase();
            let name = format!("s{}+{} {kind}", u.slot, u.table_offset_dwords);
            let Some(Root::Table(table)) = self.roots_ref(false).get(usize::from(u.slot)) else {
                notes.push(format!("{name}: table not set"));
                continue;
            };
            match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) {
                None => notes.push(format!("{name}: no view in the title's slot")),
                Some(View::Constant(address, size)) => {
                    let len = u64::from(size);
                    let on_card = crate::shadow::find(address, len).filter(|s| {
                        let (a, end) = (address as usize, (address + len) as usize);
                        (crate::host::constants_late()
                            && crate::host::flights_write(a, end)
                            && !s.writes_stay()
                            && crate::host::flights_write_only(s, a, end))
                            || ((crate::regions::owned(a, size as usize) || crate::pieces::holds(address, len))
                                && s.owned())
                    });
                    let host = match on_card {
                        // Copied on the card from its host copy, on the list.
                        Some(s) => Ok(copy_at(&s, address)),
                        None => Err("constants: filled from title memory into list scratch at submission".to_owned()),
                    };
                    base.push((name, address, Some(len), host));
                }
                Some(view) => {
                    if let Some((address, len, host)) = buffer_view(&view) {
                        base.push((name, address, Some(len), host));
                    }
                }
            }
        }
        // User data that names a slot of the view heap holding a buffer
        // view (as the op record reads them).
        let heap = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This));
        for u in &t.host.user_data {
            if let RootType::Other(_) = u.root {
                continue;
            }
            let v = self.user_value(false, u.slot, u.root, u.dword);
            let index = if u.root == RootType::Table { v / 32 } else { v };
            let Some(view) = heap.and_then(|h| h.handle(index)).and_then(crate::descriptor::view) else {
                continue;
            };
            if let Some((address, len, host)) = buffer_view(&view) {
                base.push((format!("u{} heap slot {index}", u.index), address, Some(len), host));
            }
        }
        // The host side of the bytes `by` past a view's first.
        let shift = |host: &Host, by: u64| -> Host {
            match host.clone()? {
                (_, _, what, left) if by >= left => Err(format!("{what}: {by:#x} is past the bytes it holds ({left:#x})")),
                (buffer, offset, what, left) => Ok((buffer, offset + by, what, left - by)),
            }
        };
        let mut views: Vec<ByteView> = base
            .iter()
            .map(|(name, address, len, host)| ByteView {
                label: name.clone(),
                address: *address,
                // A view of unknown length: its first 128 bytes.
                len: len.unwrap_or(128).min(crate::capture::BYTES_SLOT),
                note: len.map(|l| format!("view {l:#x}")).unwrap_or_default(),
                host: host.clone(),
            })
            .collect();
        let named = |n: &str| base.iter().find(|b| b.0.split(' ').next() == Some(n));
        // `len` bytes of a view from byte `by`, in pieces of what one read
        // holds.
        let pieces = |views: &mut Vec<ByteView>, label: &str, note: String, address: u64, host: &Host, by: u64, len: u64| {
            const PIECE: u64 = 128;
            for at in (0..len).step_by(PIECE as usize) {
                views.push(ByteView {
                    label: if at == 0 { label.to_owned() } else { format!("{label} +{at:#x}") },
                    address: address.wrapping_add(by + at),
                    len: (len - at).min(PIECE),
                    note: if at == 0 { note.clone() } else { String::new() },
                    host: shift(host, by + at),
                });
            }
        };
        for f in follows {
            if let Some(pick) = &f.pick {
                let spec = format!("heap@{}", f.source);
                let Some(u) = t
                    .host
                    .user_data
                    .iter()
                    .find(|u| u.index == pick.user && !matches!(u.root, RootType::Other(_)))
                else {
                    notes.push(format!("{spec}: the program has no such user data"));
                    continue;
                };
                let v = u64::from(self.user_value(false, u.slot, u.root, u.dword));
                let slot = v & pick.slot_mask;
                let picked = heap
                    .and_then(|h| h.handle(slot as u32))
                    .and_then(crate::descriptor::view)
                    .and_then(|view| buffer_view(&view));
                let Some((address, len, host)) = picked else {
                    notes.push(format!("{spec}: value {v:#x}, heap slot {slot} holds no buffer view"));
                    continue;
                };
                let by = ((v >> pick.shift) & pick.element_mask).wrapping_mul(f.scale);
                let note = format!(
                    "value {v:#x}: heap slot {slot}, view {address:#x} of {len:#x} bytes, from byte {by:#x}{}",
                    if by >= len { ", past its end" } else { "" }
                );
                pieces(&mut views, &spec, note, address, &host, by, f.len);
                continue;
            }
            let mut spec = format!("{}@{}.{}", f.target, f.source, f.word);
            if f.shift != 0 {
                spec.push_str(&format!(">>{}", f.shift));
            }
            if f.mask != u64::from(u32::MAX) {
                spec.push_str(&format!("&{}", f.mask));
            }
            spec.push_str(&format!("*{}", f.scale));
            if f.count != 1 {
                spec.push_str(&format!("^{}/{}", f.count, f.stride));
            }
            let Some(source) = named(&f.source) else {
                notes.push(format!("{spec}: the program reads no such view"));
                continue;
            };
            // `None`: the heap slot the value names (`slot@`).
            let target = if f.target == "slot" {
                None
            } else {
                let Some(target) = named(&f.target) else {
                    notes.push(format!("{spec}: the program reads no such view"));
                    continue;
                };
                Some(target)
            };
            // Per heap slot named, the elements that name it.
            let mut slots: std::collections::BTreeMap<u64, Vec<u64>> = std::collections::BTreeMap::new();
            let (mut spent, mut unreadable) = (0u64, 0u64);
            for e in 0..f.count {
                let at = e * f.stride + f.word * 4;
                let past = source.2.is_some_and(|l| at + 4 > l);
                if past && f.count > 1 {
                    notes.push(format!("{spec}: element {e} on is past the source view's end"));
                    break;
                }
                if f.count == 1 && target.is_some() {
                    views.push(ByteView {
                        label: format!("{} word {}", f.source, f.word),
                        address: source.1 + at,
                        len: 4,
                        note: if past { "past the view's end".to_owned() } else { String::new() },
                        host: shift(&source.3, at),
                    });
                }
                let mut word = [0u8; 4];
                if !crate::host::read_title((source.1 + at) as *const u8, &mut word) {
                    unreadable += 1;
                    continue;
                }
                let word = u64::from(u32::from_le_bytes(word));
                let by = ((word >> f.shift) & f.mask).wrapping_mul(f.scale);
                let Some(target) = target else {
                    slots.entry(by).or_default().push(e);
                    continue;
                };
                if spent + f.len > crate::capture::FOLLOW_MOST {
                    notes.push(format!("{spec}: elements from {e} on not read (more than the bytes one follow reads)"));
                    break;
                }
                spent += f.len;
                let note = format!(
                    "word {word:#x} -> {by:#x} into the view{}",
                    if target.2.is_some_and(|l| by >= l) { ", past its end" } else { "" }
                );
                let label = if f.count == 1 {
                    format!("{}@{}.{}", f.target, f.source, f.word)
                } else {
                    format!("{}@{}.{}[{e}]", f.target, f.source, f.word)
                };
                pieces(&mut views, &label, note, target.1, &target.3, by, f.len);
            }
            if unreadable > 0 {
                notes.push(format!("{spec}: the source's word is unreadable in {unreadable} element(s)"));
            }
            let view_heap = self
                .heaps
                .iter()
                .filter(|&&h| h != 0)
                .map(|&h| crate::descriptor::heap(h as This))
                .find(|h| !h.samplers());
            for (index, elements) in &slots {
                let mut named_by: Vec<String> = elements.iter().take(8).map(u64::to_string).collect();
                if elements.len() > 8 {
                    named_by.push(format!("and {} more", elements.len() - 8));
                }
                let what = match (u32::try_from(*index), view_heap) {
                    (Err(_), _) => "past any heap".to_owned(),
                    (_, None) => "no view heap set".to_owned(),
                    (Ok(index), Some(h)) => match h.host() {
                        Some(host) => host.describe_pick(index, h.handle(index)),
                        None => "the view heap has no host heap".to_owned(),
                    },
                };
                notes.push(format!(
                    "{spec}: heap slot {index} (named by {} element(s): {}): {what}",
                    elements.len(),
                    named_by.join(" ")
                ));
            }
        }
        (notes, views)
    }

    /// What a draw or dispatch runs, for the device-removed report of a
    /// build without diagnostics (`HostList::note_program`): its kind and
    /// the pipeline, whose name is its programs'.
    #[cfg(not(feature = "diagnostics"))]
    fn program_text(&self, kind: &str) -> String {
        match crate::pipeline::host_pipeline(self.pipeline as This) {
            Some(p) => format!("{kind} {}", p.name),
            None => kind.to_owned(),
        }
    }

    /// What a draw or dispatch runs, for the device-removed report
    /// (diagnostics): the pipeline, then per stage the user data it gets
    /// (with the view at that heap index, if one is), the host addresses
    /// of its root views and the views its tables name.
    #[cfg(feature = "diagnostics")]
    fn op_text(&self, kind: String, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return kind;
        };
        let mut text = format!("{kind} {}", p.name);
        // What it draws into (a dispatch writes through its views below).
        if !compute {
            let described = |t: usize| {
                crate::resource::host_made(t as This).map(|r| {
                    // SAFETY: a live resource.
                    let d = unsafe { r.GetDesc() };
                    format!("{t:#x} {}x{} f{}", d.Width, d.Height, d.Format.0)
                })
            };
            let targets: Vec<String> = self.targets.iter().filter_map(|&t| described(t)).collect();
            let _ = write!(text, " targets {targets:?} depth {:?} state [{}]", described(self.depth), p.state);
            // The title's scissor and viewport at this draw (the first of
            // each): the title draws what it sees through a
            // portal (a window, from inside a room) under the portal's
            // rectangle, and the listing did not say which draws those are.
            if let Some(r) = self.scissors.first() {
                let _ = write!(text, " scissor [{} {} {} {}]", r.left, r.top, r.right, r.bottom);
            }
            if let Some(v) = self.viewports.first() {
                let _ = write!(
                    text,
                    " viewport [{} {} {} {} depth {}..{}]",
                    v.TopLeftX, v.TopLeftY, v.Width, v.Height, v.MinDepth, v.MaxDepth
                );
            }
        }
        let views = (self.heaps[0] != 0)
            .then(|| crate::descriptor::heap(self.heaps[0] as This).host())
            .flatten();
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(text, " | {}:", stage.shader.hash);
            for u in &t.host.user_data {
                let v = match u.root {
                    RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                    _ => self.user_value(compute, u.slot, u.root, u.dword),
                };
                let _ = write!(text, " u{}={v:#x}", u.index);
                let index = if u.root == RootType::Table { v / 32 } else { v };
                if let Some(slot) = views.and_then(|h| h.describe_slot(index)) {
                    let _ = write!(text, " [heap {index}: {slot}]");
                }
            }
            for &(slot, _) in stage.root_cbvs.iter().chain(&stage.root_srvs).chain(&stage.root_uavs) {
                if let Some(Root::View(address, _)) = self.roots_ref(compute).get(usize::from(slot)) {
                    let host = crate::shadow::find(*address, 1)
                        .map(|s| (s.gpu(*address), s.left(*address)));
                    let _ = write!(text, " root{slot}={address:#x} host {host:#x?}");
                }
            }
        }
        let _ = write!(text, " tables {:?}", self.reads(compute));
        let _ = write!(text, " {{mem {}}}", self.placements(&kind, compute).join(","));
        // The timing run's slowest programs: everything they bind, said in
        // the report (`crate::copystat::where_wanted`).
        if crate::host::timing_run()
            && let Some(key) = crate::copystat::where_wanted(&text)
        {
            crate::copystat::where_note(key, self.where_text(&kind, compute));
        }
        text
    }

    /// `LARP_WATCH_PICKS` (`crate::pickwatch`): for a stage of `p` that
    /// is the watched program, the slots it picks by the indices in its
    /// table, each with what the host heap holds there now, and the four
    /// floats of its constants.
    #[cfg(feature = "diagnostics")]
    fn watch_picks(&self, p: &HostPipeline, compute: bool) {
        use crate::pickwatch;
        let Some(w) = pickwatch::wanted() else { return };
        if self.heaps[0] == 0 {
            return;
        }
        let heap = crate::descriptor::heap(self.heaps[0] as This);
        let Some(host) = heap.host() else { return };
        // The view the listing names `s<slot>+<dword>`.
        let named = |(slot, dword): pickwatch::Named| match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::Table(table)) => crate::descriptor::view(table + u64::from(dword) * 4),
            _ => None,
        };
        for stage in &p.stages {
            let program = stage.shader.hash.to_string();
            if !program.starts_with(&w.hash) {
                continue;
            }
            let t = stage.translated();
            let Some(u) = t.host.user_data.iter().find(|u| u.index == w.user) else {
                continue;
            };
            let offset = match u.root {
                RootType::Other(kind) => self.host_word(compute, kind, u.slot, u.dword, None),
                _ => self.user_value(compute, u.slot, u.root, u.dword),
            };
            let Some(View::Placed(_, _, desc)) = named(w.heap_view) else {
                continue;
            };
            let table = (u64::from(desc[10]) | u64::from(desc[11]) << 32) + u64::from(offset);
            for &at in &w.offsets {
                let Some(slot) = pickwatch::peek::<u32>(table + u64::from(at)) else {
                    continue;
                };
                let handle = heap.handle(slot);
                if pickwatch::pick_changed(table, at, slot, host.pick_key(slot, handle)) {
                    pickwatch::say_pick(&program, table, at, slot, &host.describe_pick(slot, handle));
                }
            }
            // The floats' view: constants, or a buffer view (the glass reads
            // them from the first record of a buffer view of its draw).
            let floats_at = w.constants.and_then(|(view, byte)| {
                let address = match named(view)? {
                    View::Constant(address, _) => address,
                    view => crate::descriptor::host::buffer_range(&view)?.0,
                };
                Some(address + u64::from(byte))
            });
            if let Some(at) = floats_at
                && let Some(values) = pickwatch::peek::<[f32; 4]>(at)
            {
                pickwatch::floats(&program, table, values);
            }
        }
    }

    /// The heap of the element stride table of the bound view heap
    /// ([`larp_shader::emit::SLOT_STRIDES`]; diagnostics).
    #[cfg(feature = "diagnostics")]
    fn strides_heap(&self) -> Option<String> {
        let heap = self
            .heaps
            .iter()
            .filter(|&&h| h != 0)
            .map(|&h| crate::descriptor::heap(h as This))
            .find(|h| !h.samplers())?;
        Some(crate::host::heap_kind(heap.host()?.strides_buffer()?))
    }

    /// Everything a command binds, for the timing run's report on the
    /// slowest programs (diagnostics): the command (group counts of a
    /// dispatch; an indirect one's arguments are the card's, written
    /// before it runs, and are not read here), then per stage its root
    /// views and the views its tables name, each with the title range, the
    /// host copy's range and placement ([`crate::shadow::Shadow::placement`])
    /// and the heap its buffer was made in, whether the program may write
    /// it, textures with their size and heap; our directory of title memory
    /// by address with what it numbers, our fault notes and stride table;
    /// a draw's vertex and index buffers.
    #[cfg(feature = "diagnostics")]
    fn where_text(&self, kind: &str, compute: bool) -> String {
        use std::fmt::Write;
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return format!("{kind}: no host pipeline");
        };
        let copy = |s: &crate::shadow::Shadow| {
            let (start, len) = s.span();
            format!(
                "copy {start:#x}+{len:#x} {} {}{}",
                s.placement(),
                crate::host::heap_kind(&s.buffer),
                if s.writes_pending() { " (shader writes pending)" } else { "" }
            )
        };
        let texture = |r: This| {
            crate::resource::host_made(r).map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!(
                    "texture dim {} {}x{}x{} mips {} f{} {}",
                    d.Dimension.0,
                    d.Width,
                    d.Height,
                    d.DepthOrArraySize,
                    d.MipLevels,
                    d.Format.0,
                    crate::host::heap_kind(t)
                )
            })
        };
        let mut text = format!("{kind} {}", p.name);
        for stage in &p.stages {
            let t = stage.translated();
            let _ = write!(text, " | {}: stores {} stores-by-address {}", stage.shader.hash, t.stores, t.stores_by_address);
            if t.host.root_srvs.contains(&larp_shader::emit::SLOT_MEMORY) {
                let _ = write!(text, "; reads title memory by address: {}", crate::memory::where_text());
            }
            if t.host.root_srvs.contains(&larp_shader::emit::SLOT_STRIDES) {
                let _ = write!(
                    text,
                    "; picks buffers from the view heap by index (any buffer view of the heap; not listed), stride table {}",
                    self.strides_heap().unwrap_or_else(|| "none".into())
                );
            }
            for (views, what) in [(&stage.root_cbvs, "cbv"), (&stage.root_srvs, "srv"), (&stage.root_uavs, "uav (written)")] {
                for &(slot, _) in views {
                    if slot >= larp_shader::emit::SLOT_DIRECT_BASE {
                        continue;
                    }
                    match self.roots_ref(compute).get(usize::from(slot)) {
                        Some(&Root::View(address, size)) => {
                            let host = crate::shadow::find(address, 1).map(|s| copy(&s)).unwrap_or_else(|| "no copy".into());
                            let _ = write!(text, "; root {slot} {what} {address:#x} size {size:#x}: {host}");
                        }
                        _ => {
                            let _ = write!(text, "; root {slot} {what} not set");
                        }
                    }
                }
            }
            for u in t.used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                    let _ = write!(text, "; table {}+{} {:?} not set", u.slot, u.table_offset_dwords, u.kind);
                    continue;
                };
                let view = crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4);
                let what = match &view {
                    None => "no view".to_owned(),
                    Some(View::Constant(address, size)) => {
                        format!("constants {address:#x} size {size:#x} (scratch: up)")
                    }
                    Some(v) => match crate::descriptor::host::buffer_copy(v) {
                        Some((s, address, len)) => {
                            format!("buffer {address:#x} size {len:#x}: {}", copy(&s))
                        }
                        None => match v {
                            View::Shader(r, _) | View::Unordered(r, ..) => {
                                texture(*r as This).unwrap_or_else(|| describe(Some(v)))
                            }
                            _ => describe(Some(v)),
                        },
                    },
                };
                let written = matches!(view, Some(View::Unordered(..)) | Some(View::Placed(true, ..)));
                let _ = write!(
                    text,
                    "; table {}+{} {:?}{}: {what}",
                    u.slot,
                    u.table_offset_dwords,
                    u.kind,
                    if written { " (written)" } else { "" }
                );
            }
        }
        if !compute {
            for (slot, v) in self.vertex.iter().enumerate() {
                if p.slots & 1 << slot != 0 && v.address != 0 {
                    let host = crate::shadow::find(v.address, u64::from(v.size.max(1)))
                        .map(|s| copy(&s))
                        .unwrap_or_else(|| "no copy".into());
                    let _ = write!(text, "; vertex {slot} {:#x} size {:#x}: {host}", v.address, v.size);
                }
            }
            if kind.starts_with("indexed") {
                let host = crate::shadow::find(self.index.address, u64::from(self.index.size.max(1)))
                    .map(|s| copy(&s))
                    .unwrap_or_else(|| "no copy".into());
                let _ = write!(text, "; index {:#x} size {:#x}: {host}", self.index.address, self.index.size);
            }
            for &t in &self.targets {
                if let Some(d) = texture(t as This) {
                    let _ = write!(text, "; target {d}");
                }
            }
            if let Some(d) = texture(self.depth as This) {
                let _ = write!(text, "; depth {d}");
            }
        }
        text
    }

    /// Where the buffer memory a command reads lives (diagnostics, for the
    /// timing run's sums by placement, `crate::copystat`): for its root
    /// views, vertex and index buffers and the buffer views of its tables,
    /// each host copy's [`crate::shadow::Shadow::placement`], and "up" for
    /// constant buffer views of tables (filled in scratch memory, or on the
    /// card behind flights). Views picked by index from the heap are not
    /// looked at.
    #[cfg(feature = "diagnostics")]
    fn placements(&self, kind: &str, compute: bool) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        let mut add = |what: &'static str| {
            if !out.contains(&what) {
                out.push(what);
            }
        };
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return Vec::new();
        };
        for stage in &p.stages {
            // Our own buffers of a program that reads title memory by
            // address or picks buffers from the heap by index.
            let host = &stage.translated().host;
            if host.root_srvs.contains(&larp_shader::emit::SLOT_MEMORY) {
                match crate::memory::directory_in_pc() {
                    Some(true) => add("dir-pc"),
                    Some(false) => add("dir-card"),
                    None => {}
                }
            }
            if host.root_uavs.contains(&larp_shader::emit::SLOT_FAULTS) {
                add("faults-pc");
            }
            if host.root_srvs.contains(&larp_shader::emit::SLOT_STRIDES)
                && self.strides_heap().is_some_and(|h| h.contains("PC memory"))
            {
                add("strides-pc");
            }
            for &(slot, _) in stage.root_cbvs.iter().chain(&stage.root_srvs).chain(&stage.root_uavs) {
                if let Some(Root::View(address, _)) = self.roots_ref(compute).get(usize::from(slot))
                    && let Some(s) = crate::shadow::find(*address, 1)
                {
                    add(s.placement());
                }
            }
            for u in stage.translated().used.iter().filter(|u| u.root == RootType::Table && u.kind != ResourceType::Sampler) {
                let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                    continue;
                };
                match crate::descriptor::view(table + u64::from(u.table_offset_dwords) * 4) {
                    Some(View::Constant(..)) => add("up"),
                    Some(view) => {
                        if let Some((s, _, _)) = crate::descriptor::host::buffer_copy(&view) {
                            add(s.placement());
                        }
                    }
                    None => {}
                }
            }
        }
        if !compute {
            for (slot, v) in self.vertex.iter().enumerate() {
                if p.slots & 1 << slot != 0
                    && v.address != 0
                    && let Some(s) = crate::shadow::find(v.address, u64::from(v.size.max(1)))
                {
                    add(s.placement());
                }
            }
            if kind.starts_with("indexed")
                && let Some(s) = crate::shadow::find(self.index.address, u64::from(self.index.size.max(1)))
            {
                add(s.placement());
            }
        }
        out
    }

    /// Runs a mesh dispatch of `x` groups on the host (the title's mesh
    /// programs are one-dimensional).
    pub(crate) fn dispatch_mesh(&mut self, list: &HostList, x: u32) {
        crate::rt::between(list, crate::rt_tune::Between::Draw);
        if self.masked_out() {
            return;
        }
        self.nan_who(list, "mesh", [x, 0, 0, 0], false);
        // More than 65,535 groups in a dimension is undefined on the host
        // (D3D12's limit); cut to that, said once.
        let x = if x > 65_535 {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(groups = x, "a mesh dispatch over 65,535 groups is cut to 65,535"));
            65_535
        } else {
            x
        };
        #[cfg(feature = "diagnostics")]
        self.trace("mesh", x, 0);
        if x == 0 && self.skips_empty(list, true) {
            return;
        }
        if crate::dlss::rr::color_guides::wanted() {
            self.before_rr_color_draw(list);
        }
        let prepared = self.prepare_for(list, false, true);
        if prepared == Prepare::MaskedOut {
            return;
        }
        let ran = prepared == Prepare::Ready
            && match list.list.cast::<ID3D12GraphicsCommandList6>() {
                Ok(l6) => {
                    #[cfg(feature = "diagnostics")]
                    list.note_op(|| self.op_text(format!("mesh {x}"), false));
                    #[cfg(not(feature = "diagnostics"))]
                    list.note_program(|| self.program_text("mesh"));
                    #[cfg(feature = "diagnostics")]
                    self.draw_bytes(list, None);
                    #[cfg(feature = "diagnostics")]
                    let cells = self.cells_before(list);
                    #[cfg(feature = "diagnostics")]
                    let recorded = self.record_before(list, false, || format!("mesh {x}"));
                    // SAFETY: an open list with everything set.
                    unsafe { l6.DispatchMesh(x, 1, 1) };
                    #[cfg(feature = "diagnostics")]
                    crate::passrec::after(list, recorded);
                    #[cfg(feature = "diagnostics")]
                    self.cells_after(list, cells);
                    #[cfg(feature = "diagnostics")]
                    self.note_views(list, false, None);
                    list.draw_counts.drew();
                    true
                }
                Err(_) => false,
            };
        self.queried(list, ran);
        if !ran {
            list.draw_counts.dropped();
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    fn roots_ref(&self, compute: bool) -> &Vec<Root> {
        if compute {
            &self.compute
        } else {
            &self.graphics
        }
    }

    /// The host slot of the title's slot that the table entry `u` names,
    /// made from the title's record, and the memory of its view made
    /// readable for the draw.
    fn table_entry(&self, list: &HostList, u: &UsedResource, compute: bool) {
        let Some(Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
            return;
        };
        let handle = table + u64::from(u.table_offset_dwords) * 4;
        let Some(heap) = self.heap_of(handle) else {
            return;
        };
        let (Some(host), Some(index)) = (heap.host(), heap.index(handle)) else {
            return;
        };
        #[cfg(feature = "diagnostics")]
        crate::nullviews::clear();
        if let Some(view) = host.mirror(index, handle, true) {
            // Why the slot reads nothing: as made now, or as made before.
            #[cfg(feature = "diagnostics")]
            {
                let now = crate::nullviews::last();
                let why = if now != 0 { now } else { host.null_why(index) };
                crate::nullviews::note(why, u.slot, u.table_offset_dwords, &view);
            }
            readable(list, u.kind, &view, None);
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::is_texture_view(&view) {
                crate::texlevels::bind(std::ptr::from_ref(list) as usize, handle);
            }
        }
    }

    /// Whether the table entry `u` names lies at or past the host heap's
    /// count: the title's slot there has no host slot of its own.
    fn past_host(&self, u: &UsedResource, compute: bool) -> bool {
        let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
            return false;
        };
        let end = table + u64::from(u.table_offset_dwords) * 4;
        let Some(heap) = self.heap_of(table) else {
            return false;
        };
        let (Some(host), Some(index)) = (heap.host(), heap.index(end)) else {
            return false;
        };
        index >= host.count()
    }

    /// For a stage that reads no table through lists: the host slots of
    /// the entries `used` names in sampler tables, made from the title's
    /// records. (The translator reads every view descriptor of a table
    /// through the stage's lists; such a stage reads samplers alone through
    /// its tables.)
    fn sampler_tables(&self, list: &HostList, used: &[UsedResource], compute: bool) {
        #[cfg(feature = "diagnostics")]
        let _whole = {
            use crate::descriptor::host::drawstat;
            drawstat::span(drawstat::TABLES, drawstat::TABLES_T)
        };
        // (The plan's entries read through tables.)
        for u in used {
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(u.slot)) else {
                continue;
            };
            if self.heap_of(table).is_some_and(|h| h.samplers()) && !self.past_host(u, compute) {
                self.table_entry(list, u, compute);
            }
        }
    }

    /// The view tables the stage of `t` reads, as lists of host view slots
    /// in the host list's scratch memory ([`Built`]). Returns the handle of
    /// the raw view of the scratch chunk that holds them (`t<SLOT_TABLES>`)
    /// and puts into `made`, by root parameter, each table's user-data
    /// dword: its list's byte offset in the chunk times 8. None if the stage
    /// cannot run (no view heap, a table nothing described, no scratch
    /// memory, no single slot); `made` is then as it was. `plan`: the
    /// stage's tables, as its host pipeline laid them out.
    fn table_lists(
        &mut self,
        list: &HostList,
        t: &crate::pipeline::Translated,
        plan: &crate::pipeline::host::Plan,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        #[cfg(feature = "diagnostics")]
        let _whole = (drawstat::span(drawstat::TABLES, drawstat::TABLES_T), drawstat::span(drawstat::LIST_BINDS, drawstat::LIST_T));
        // (whose views they are, for the count of those that meet a buffer the card owns)
        let _asking = crate::regions::asking(self.pipeline);
        let mut words = std::mem::take(&mut self.scratch.words);
        let mut starts = std::mem::take(&mut self.scratch.starts);
        let mut selected = std::mem::take(&mut self.scratch.selected);
        words.clear();
        starts.clear();
        let lists = (&mut words, &mut starts, &mut selected);
        let handle = self.stage_lists(list, t, plan, compute, made, lists);
        self.scratch.words = words;
        self.scratch.starts = starts;
        self.scratch.selected = selected;
        #[cfg(feature = "diagnostics")]
        if handle.is_none() {
            drawstat::add(drawstat::LIST_DROPPED, 1);
        }
        handle
    }

    /// [`State::table_lists`], with the bind's vectors: the words of the
    /// stage's own lists, where it reads each table's list, the entries a
    /// table selects.
    ///
    /// A table's list is built at the first bind that reads it and found at
    /// later ones ([`State::stand`]). The stage reads it as it is, unless it
    /// is shown the unsigned twin of a view at an entry (`crate::halves`),
    /// reads an entry named by its bytes' place that its program does not
    /// take so ([`bytes_word`]), or names or selects an entry at or past the
    /// table's size: then it reads a list of its own, made at this bind, the
    /// table's with the twins and those entries' views in place and the null
    /// slot past the table's end.
    ///
    /// The stage reads its lists through one raw view of a scratch chunk: a
    /// list that lies in another chunk than the bind's is copied into it,
    /// its words only, and lies there from then on.
    fn stage_lists(
        &mut self,
        list: &HostList,
        t: &crate::pipeline::Translated,
        plan: &crate::pipeline::host::Plan,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
        (words, starts, selected): (&mut Vec<u32>, &mut Vec<Placed>, &mut Vec<u32>),
    ) -> Option<D3D12_GPU_DESCRIPTOR_HANDLE> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        let Some(heap) = (match self.heaps[0] {
            0 => None,
            h => Some(crate::descriptor::heap(h as This)),
        }) else {
            once!("draw: dropped, a stage reads its tables through lists without a bound view heap");
            return None;
        };
        let host = heap.host()?;
        let heap_key = std::ptr::from_ref(heap) as usize;
        let staged_here = crate::descriptor::stage::region_in(&host.heap);
        // Live from here, before any look at a staged view
        // (`crate::descriptor::stage::Live`): what the lists name and made
        // readable stands while the state stays live.
        let live = self.live.begin();
        self.seen.begin(list, live);
        // The counts the lists stand under, before any record's slot is
        // loaded: a count that moves after this is found moved at the next
        // bind.
        let now = {
            let moved = crate::descriptor::stage::moved();
            self.seen.refreshes_now(list);
            self.seen.textures_now(list);
            self.seen.objects_now();
            Counts {
                moved,
                buffers: self.seen.buffers_emptied,
                textures: self.seen.textures_emptied,
                objects: self.seen.objects_emptied,
            }
        };
        if !t.host.half_views.is_empty() {
            crate::halves::add(crate::halves::N::Binds, 1);
        }
        for table_plan in &plan.tables {
            let slot = table_plan.slot;
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
                continue;
            };
            // A table of another heap (samplers): as without lists, its
            // entries' host slots made from the title's records. (The view
            // heap is the bound heap `heap_of` asks first, and the other
            // is a sampler heap: the table is of the view heap exactly
            // when it lies in it.)
            let Some(first) = heap.index(table) else {
                for u in &table_plan.used {
                    if !self.past_host(u, compute) {
                        self.table_entry(list, u, compute);
                    }
                }
                continue;
            };
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::LIST_TABLES, 1);
            let described = self.table_slots[usize::from(compute)]
                .get(usize::from(slot))
                .filter(|s| s.table == table)
                .map_or(Described::None, |s| s.described);
            // (Not while the title rewrites that table: `crate::list::thin`.)
            let _table = match described {
                Described::Persistent(i) => crate::list::table_reading(i),
                _ => None,
            };
            let at = match described {
                Described::None => {
                    once!(
                        slot,
                        table = format_args!("{table:#x}"),
                        "descriptor table: a draw or dispatch reads one nothing described (not the table of its \
                         thread's last fill, not a persistent table), it is dropped"
                    );
                    crate::tablefill::add(crate::tablefill::N::Dropped, 1);
                    return None;
                }
                Described::Transient(_) => At::Slot(slot),
                Described::Persistent(i) => At::Persistent(i),
            };
            // The entries the stage reads beside those it names: those it
            // selects by a root constant, those it moves halves through (a
            // range of several views names only its first).
            let picks: &[u32] = if table_plan.indexed.is_empty() && table_plan.halves.last().is_none_or(|&k| k < LIST_MOST) {
                &table_plan.halves
            } else {
                selected.clear();
                selected.extend(table_plan.indexed.iter().map(|index| {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    // The shader adds i32 byte offsets and shifts by 5.
                    index.byte_offset.wrapping_add(constant << index.shift) / 32
                }));
                selected.extend_from_slice(&table_plan.halves);
                selected.sort_unstable();
                selected.dedup();
                if selected.last().is_some_and(|&k| k >= LIST_MOST) {
                    once!(slot, "table entry: one selected past the most a list holds is not written");
                    selected.retain(|&k| k < LIST_MOST);
                }
                &selected[..]
            };
            let reads = Reads { named: &table_plan.named, bits: &table_plan.named_bits, picks };
            let lent = self.lent.take().unwrap_or_default();
            let mut built = std::mem::replace(self.built_mut(compute, at), lent);
            let stood = self.stand(list, host, heap, heap_key, staged_here, (table, first, described), now, reads, &mut built);
            self.lent = Some(std::mem::replace(self.built_mut(compute, at), built));
            stood?;
            let reach = (table_plan.named.len() as u32).max(picks.last().map_or(0, |&k| k + 1));
            // The entries at which the shader is shown the unsigned twin of
            // a 16-bit float or signed view (`crate::halves`).
            let twins = if table_plan.half_dwords.is_empty() {
                Vec::new()
            } else {
                half_twins(heap, &self.live, table, &table_plan.half_dwords)
            };
            let built = self.built_ref(compute, at);
            let len = built.words.len();
            // The entries named by their bytes' place that the stage reads
            // and whose word its program takes as a slot alone
            // (`slot_views`): each with the class the layout names it as.
            let viewed: Vec<(u32, ResourceType)> = built
                .bytes
                .iter()
                .filter(|&&k| {
                    let slot = table_plan.slot_bits.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0);
                    (table_plan.every_slot || slot) && reads.has(u32::from(k))
                })
                .filter_map(|&k| Some((u32::from(k), entry_kind(*built.entries.get(usize::from(*built.at.get(k as usize)?).checked_sub(1)?)?))))
                .collect();
            if twins.is_empty() && viewed.is_empty() && reach as usize <= len {
                starts.push(Placed { slot, source: Source::Table(at), len, chunk: built.chunk, offset: built.offset });
            } else {
                if reach > built.count {
                    once!(
                        slot,
                        reach,
                        count = built.count,
                        "table entry: a stage names or selects one at or past the table's size, it reads the null \
                         slot"
                    );
                }
                // (On 256 bytes with what stands before it, as a root constant buffer shows it.)
                let before = words.len();
                let start = if list_lead() == 0 { before } else { before.next_multiple_of(64) + list_lead() };
                words.resize(start, 0);
                let mut lead = built.lead;
                words.extend_from_slice(&built.words);
                words.resize(start + len.max(reach as usize), host.title_null());
                // Each twin made readable as the kind the layout names its
                // entry as. A place the layout does not name has no twin:
                // the title wrote no record there, and it reads the null
                // slot as in the table's list.
                let kinds: Vec<Option<ResourceType>> = twins
                    .iter()
                    .map(|(k, ..)| {
                        built
                            .entries
                            .iter()
                            .find(|&&e| e & crate::tablefill::INDEX == *k)
                            .map(|&e| entry_kind(e))
                    })
                    .collect();
                if !twins.is_empty() {
                    crate::halves::add(crate::halves::N::Fresh, 1);
                }
                for ((k, view, twin), kind) in twins.iter().zip(kinds) {
                    let Some(kind) = kind else {
                        continue;
                    };
                    let word = self.twin_entry(list, host, heap_key, view, twin, kind)?;
                    if let Some(w) = words.get_mut(start + *k as usize) {
                        *w = word;
                        lead.set(*k as usize, host.shift(word));
                    }
                }
                if table_plan.every_slot {
                    crate::tablefill::add(crate::tablefill::N::ByteViewsEvery, viewed.len() as u64);
                }
                for (k, kind) in viewed {
                    let word = self.view_entry(list, host, heap_key, table + u64::from(k) * 32, kind)?;
                    if let Some(w) = words.get_mut(start + k as usize) {
                        *w = word;
                        lead.set(k as usize, host.shift(word));
                    }
                }
                words[start - list_lead()..start].copy_from_slice(&lead.0[..list_lead()]);
                starts.push(Placed { slot, source: Source::Own(start), len: words.len() - start, chunk: 0, offset: 0 });
            }
            // Diagnostics: the constant views in the heap view this stage
            // reads past their size (`crate::constcheck::read_past`).
            #[cfg(feature = "diagnostics")]
            if let Some(placed) = starts.last() {
                for &(dword, end, computed) in &table_plan.constant_reads {
                    let k = (dword / 8) as usize;
                    let word = match placed.source {
                        Source::Table(at) => self.built_ref(compute, at).words.get(k).copied(),
                        Source::Own(start) => words[start..start + placed.len].get(k).copied(),
                    };
                    if word.is_some_and(|w| w & larp_shader::emit::CONSTANTS_IN_HEAP != 0)
                        && let Some(View::Constant(address, size)) = crate::descriptor::view(table + k as u64 * 32)
                    {
                        let place = (std::ptr::from_ref(t) as usize, slot, dword);
                        crate::constcheck::read_past(place, address, size, end, computed, || {
                            program_of(self.pipeline, t)
                        });
                    }
                }
            }
        }
        // A stage that reads no view table here still reads its view.
        let lone = starts.is_empty();
        if lone {
            words.resize(list_lead(), 0);
            words.push(host.title_null());
            starts.push(Placed { slot: 0, source: Source::Own(list_lead()), len: 1, chunk: 0, offset: 0 });
        }
        // The stage's own lists, together.
        if !words.is_empty() {
            let (chunk, offset) = self.put(list, heap_key, host, words)?;
            for p in starts.iter_mut() {
                if let Source::Own(start) = p.source {
                    (p.chunk, p.offset) = (chunk, offset + start as u64 * 4);
                }
            }
        }
        // One chunk: that of the stage's own lists, written just now, else
        // that of the first table's list. Lists elsewhere are copied into
        // room taken for them together; if that room is in another chunk
        // (the list's scratch memory has gone on to its next), that chunk
        // is the bind's and the rest follow: three rounds at most, the
        // lists in the first chunk, then those in the second.
        let mut target = starts.iter().find(|p| matches!(p.source, Source::Own(_))).unwrap_or(&starts[0]).chunk;
        // (Each on 256 bytes with what stands before it, where a root constant buffer may show it.)
        let room = |len: usize| if list_lead() == 0 { len } else { (list_lead() + len).next_multiple_of(64) };
        for _ in 0..3 {
            let away: usize = starts.iter().filter(|p| p.chunk != target).map(|p| room(p.len)).sum();
            if away == 0 {
                break;
            }
            let (chunk, offset, to) = self.place(list, heap_key, host, away)?;
            let mut next = 0;
            for p in starts.iter_mut().filter(|p| p.chunk != target) {
                let at = next + list_lead();
                {
                    let (lead, from): (&[u32], &[u32]) = match p.source {
                        Source::Table(table) => {
                            let built = self.built_ref(compute, table);
                            (&built.lead.0[..list_lead()], &built.words[..])
                        }
                        Source::Own(start) => (&words[start - list_lead()..start], &words[start..start + p.len]),
                    };
                    // SAFETY: room for `away` words at `to`, of the list's
                    // scratch memory, which nothing else writes; what stands
                    // before the list, `at` and the list's length are within it.
                    unsafe {
                        std::ptr::copy_nonoverlapping(lead.as_ptr(), to.add(next), lead.len());
                        std::ptr::copy_nonoverlapping(from.as_ptr(), to.add(at), p.len);
                    };
                }
                (p.chunk, p.offset) = (chunk, offset + at as u64 * 4);
                if let Source::Table(table) = p.source {
                    let built = self.built_mut(compute, table);
                    (built.chunk, built.offset) = (p.chunk, p.offset);
                    crate::tablefill::add(crate::tablefill::N::Copied, 1);
                }
                next += room(p.len);
            }
            target = chunk;
        }
        // Diagnostics: the lists' slots that show a destroyed object
        // (`crate::shows`).
        #[cfg(feature = "diagnostics")]
        if crate::shows::stale_any() {
            for p in starts.iter() {
                let list_words: &[u32] = match p.source {
                    Source::Table(table) => &self.built_ref(compute, table).words,
                    Source::Own(start) => &words[start..start + p.len],
                };
                crate::shows::listed(list_words, |slot| host.cpu(slot).ptr, || program_of(self.pipeline, t));
            }
        }
        let view = match self.list_views.get(&(heap_key, target)) {
            Some(&view) if starts.iter().all(|p| p.chunk == target) => view,
            _ => {
                once!("draw: dropped, a stage's table lists could not be put in one scratch chunk");
                return None;
            }
        };
        if !lone {
            made.extend(starts.iter().map(|p| (p.slot, (p.offset * 8) as u32)));
        }
        Some(host.gpu_handle(view))
    }

    /// Makes `built` the list of the view table at `table`, descriptor
    /// `first` of `heap`, as `described` lays it out, for a bind by a stage
    /// that reads the entries `reads`, under the counts `now` ([`Built`]).
    /// Where the list does not stand it is built: every entry's slot taken,
    /// the memory of those the stage reads made readable, but for the
    /// entries carried from the list of the fill before ([`Built`]), whose
    /// owed work is then done as a standing list's (and theirs alone: the
    /// build did the work of the entries it found). Where it
    /// stands, a staged slot that may have moved has every entry taken
    /// again, and a count moved leaves owed the work of the entries whose
    /// work lasted until it ([`Lasts`]); then, if any entry is owed, the
    /// work owed by the entries the stage reads is done, and nothing else
    /// is read. None (and the list not made) if the description gives no
    /// layout, an entry needs a single slot and none is free, or there is no
    /// scratch memory.
    #[allow(clippy::too_many_arguments)]
    fn stand(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap: &crate::descriptor::Heap,
        heap_key: usize,
        staged_here: bool,
        (table, first, described): (u64, u32, Described),
        now: Counts,
        reads: Reads<'_>,
        built: &mut Built,
    ) -> Option<()> {
        use crate::tablefill::{self, N};
        let writes = match described {
            Described::Persistent(i) => tablefill::writes(i),
            _ => 0,
        };
        let stands = built.made
            && built.part == self.part
            && built.list == list.id()
            && built.live == self.live.serial()
            && built.heap == heap_key
            && built.writes == writes;
        // The entries with a record: those in the heap ([`entries_in`]).
        let in_heap = entries_in(heap, table);
        let title = |k: u32| (k < in_heap).then_some(first + k);
        let handle = |k: u32| table + u64::from(k) * 32;
        if !stands {
            // Built from the list of the fill before at this root slot
            // ([`Built`]), where that list would stand now but for the new
            // fill: it stood when this fill was bound, in the same part of
            // the title's list, host list, live serial and view heap, with
            // no staged slot moved since its words were taken, and the
            // layout is the same one and, read now, names the same entries.
            let layout = match described {
                Described::Transient(layout) => layout,
                _ => 0,
            };
            let from_before = std::mem::take(&mut built.prior)
                && layout != 0
                && built.layout == layout
                && built.part == self.part
                && built.list == list.id()
                && built.live == self.live.serial()
                && built.heap == heap_key
                && built.counts.moved == now.moved;
            built.made = false;
            std::mem::swap(&mut built.entries, &mut built.before);
            std::mem::swap(&mut built.bytes, &mut built.before_bytes);
            built.entries.clear();
            built.bytes.clear();
            let count = tablefill::entries(described, &mut built.entries)?;
            if from_before
                && built.entries.len() == built.before.len()
                && (built.records.len() != built.entries.len()
                    || !sized_for(count, built.words.len(), built.at.len()))
            {
                // (Issue 3844: such a build wrote a record past the end.)
                once!(
                    entries = built.entries.len(),
                    records = built.records.len(),
                    words = built.words.len(),
                    at = built.at.len(),
                    count,
                    "descriptor tables: the list before is short of a record, a word or a place for some entry; built whole (said once)"
                );
            }
            let from_before = from_before
                && count == built.count
                && names_the_same(&built.entries, &built.before, built.records.len())
                && sized_for(count, built.words.len(), built.at.len());
            if !from_before {
                built.words.clear();
                built.words.resize(count.max(1) as usize, host.title_null());
                built.at.clear();
                built.at.resize(built.words.len(), 0);
                built.records.clear();
                built.records.resize(built.entries.len(), None);
                // (The null slot's view begins where it begins.)
                built.lead = Lead::default();
            }
            // What lasted until a count that moved is owed again by a
            // carried entry, as by a standing list's below.
            let emptied = (built.counts.buffers, built.counts.textures) != (now.buffers, now.textures);
            let opened = built.counts.objects != now.objects;
            // Whether a word is another than the list before had there (the
            // draws recorded before read that list where it lies).
            let mut changed = !from_before;
            let (mut carried, mut next_bytes) = (0u64, 0);
            built.found.clear();
            if from_before {
                built.found.resize(built.words.len().div_ceil(64), 0);
            }
            for i in 0..built.entries.len() {
                let e = built.entries[i];
                let k = e & tablefill::INDEX;
                let slot = k as TableSlot;
                // SAFETY: an entry of the table in the view heap, 32 bytes.
                let record = title(k).map(|_| unsafe { (handle(k) as *const [u64; 4]).read_unaligned() });
                // The entry of the list before, if its word was found from
                // this very record; and whether its word names bytes by
                // their place (the slots of those are in the entries' order).
                let before = (from_before && record.is_some() && built.records[i] == record).then(|| built.before[i]);
                let was_bytes = from_before && built.before_bytes.get(next_bytes) == Some(&slot);
                next_bytes += usize::from(was_bytes);
                // Carried: a staged view's slot or the null slot, bytes'
                // place, the place of constants the card reads in place.
                let carries = |old: u32| match Own::of(old) {
                    Own::None => true,
                    Own::Place => {
                        was_bytes
                            || built.words[k as usize] & larp_shader::emit::CONSTANTS_IN_HEAP != 0
                    }
                    Own::View | Own::Refused => false,
                };
                let kept = match before {
                    Some(old) if carries(old) => {
                        #[cfg(feature = "diagnostics")]
                        self.carry_checked(list, title(k), host, heap_key, staged_here, handle(k), old, built.words[k as usize], was_bytes);
                        built.entries[i] = match Lasts::of(old) {
                            Lasts::Counts if emptied => old | OWED,
                            Lasts::Opening if opened => old | OWED,
                            _ => old,
                        };
                        if was_bytes {
                            built.bytes.push(slot);
                        }
                        carried += 1;
                        continue;
                    }
                    // A single slot of the list's own with a view of the
                    // record: taken again for the same record, as at a walk
                    // again. (A constant view's bytes are taken anew.)
                    Some(old) if Own::of(old) != Own::Place => {
                        Some((Own::of(old), built.words[k as usize]))
                    }
                    _ => None,
                };
                if from_before {
                    built.found[k as usize / 64] |= 1 << (k % 64);
                }
                let entry = match title(k).and_then(|_| bytes_word(list, host, handle(k), entry_kind(e))) {
                    Some(word) => {
                        built.bytes.push(slot);
                        Entry { word, owed: false, lasts: Lasts::List, own: Own::Place }
                    }
                    None => {
                        self.list_entry(list, title(k), host, heap_key, staged_here, handle(k), entry_kind(e), reads.has(k), kept)?
                    }
                };
                if list_lead() != 0 && (!from_before || entry.word != built.words[k as usize]) {
                    built.lead.set(k as usize, host.shift(entry.word));
                }
                changed |= entry.word != built.words[k as usize];
                built.words[k as usize] = entry.word;
                built.at[k as usize] = i as u16 + 1;
                built.records[i] = record;
                built.entries[i] = walked(e, &entry);
            }
            built.owe();
            if changed {
                (built.chunk, built.offset) = self.put_list(list, heap_key, host, &built.lead, &built.words)?;
            }
            (built.part, built.list, built.live, built.heap, built.writes) =
                (self.part, list.id(), self.live.serial(), heap_key, writes);
            (built.counts, built.count, built.layout, built.made) = (now, count, layout, true);
            tablefill::add(if matches!(described, Described::Persistent(_)) { N::BuiltPersistent } else { N::BuiltTransient }, 1);
            tablefill::add(N::Entries, built.entries.len() as u64);
            tablefill::add(N::Bytes, built.bytes.len() as u64);
            if !from_before {
                return Some(());
            }
            tablefill::add(N::Carries, 1);
            tablefill::add(N::Carried, carried);
            tablefill::add(N::CarriesInPlace, u64::from(!changed));
            // (The work owed by the carried entries this stage reads: below,
            // as a standing list's; not that of the entries found anew,
            // whose work this build did.)
        }
        if built.counts.moved != now.moved {
            // Taken again by the function that built it: a word that changed
            // (a staged view's slot moved) is written with the rest anew, as
            // the draws recorded before read the list where it lies.
            tablefill::add(N::Retaken, 1);
            let mut changed = false;
            for e in &mut built.entries {
                let k = *e & tablefill::INDEX;
                // (Bytes named by their place lie there for the run.)
                if built.bytes.contains(&(k as TableSlot)) {
                    continue;
                }
                let word = &mut built.words[k as usize];
                let kept = match Own::of(*e) {
                    Own::None => None,
                    own => Some((own, *word)),
                };
                let entry =
                    self.list_entry(list, title(k), host, heap_key, staged_here, handle(k), entry_kind(*e), reads.has(k), kept);
                let Some(entry) = entry else {
                    built.made = false;
                    return None;
                };
                if list_lead() != 0 && entry.word != *word {
                    built.lead.set(k as usize, host.shift(entry.word));
                }
                changed |= entry.word != *word;
                *word = entry.word;
                *e = walked(*e, &entry);
            }
            built.owe();
            if changed {
                let Some(place) = self.put_list(list, heap_key, host, &built.lead, &built.words) else {
                    built.made = false;
                    return None;
                };
                (built.chunk, built.offset) = place;
            }
            built.counts = now;
            return Some(());
        }
        if built.counts != now {
            // What lasted until a count that moved is owed again: bits
            // emptied, a write lock on a buffer object opened.
            let emptied = (built.counts.buffers, built.counts.textures) != (now.buffers, now.textures);
            let opened = built.counts.objects != now.objects;
            if emptied {
                tablefill::add(N::Emptied, 1);
            }
            if opened {
                tablefill::add(N::Opened, 1);
            }
            for e in &mut built.entries {
                match Lasts::of(*e) {
                    Lasts::Counts if emptied => *e |= OWED,
                    Lasts::Opening if opened => *e |= OWED,
                    _ => {}
                }
            }
            built.owe();
            built.counts = now;
        }
        // Nothing owed by any entry: nothing to read.
        if built.owed == 0 {
            built.found.clear();
            if stands {
                tablefill::add(N::Found, 1);
                tablefill::add(N::Skipped, 1);
            }
            return Some(());
        }
        // The work owed by the entries this stage reads: those it names,
        // then those the bind selects beside them.
        let mut worked = 0;
        let mut work = |state: &mut Self, built: &mut Built, k: u32| {
            let i = usize::from(built.at[k as usize]) - 1;
            let e = built.entries[i];
            worked += 1;
            if let Some(lasts) = state.read_entry(list, title(k), built.words[k as usize], handle(k), entry_kind(e)) {
                built.entries[i] = e & !(OWED | 3 << LASTS_SHIFT) | (lasts as u32) << LASTS_SHIFT;
                built.owed -= 1;
                built.owing[k as usize / 64] &= !(1 << (k % 64));
            }
        };
        for at in 0..built.owing.len().min(reads.bits.len()) {
            let mut both = built.owing[at] & reads.bits[at] & !built.found.get(at).copied().unwrap_or(0);
            while both != 0 {
                work(self, built, at as u32 * 64 + both.trailing_zeros());
                both &= both - 1;
            }
        }
        for &k in reads.picks {
            if !reads.names(k) && built.owes(k) && !built.found.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0) {
                work(self, built, k);
            }
        }
        built.found.clear();
        if !stands {
            // (A list just built: not a bind of a standing list.)
        } else if worked == 0 {
            tablefill::add(N::Found, 1);
        } else {
            tablefill::add(N::Worked, 1);
            tablefill::add(N::WorkedEntries, worked);
        }
        Some(())
    }

    /// Diagnostics builds: the word a build finds
    /// for the record at `handle`, against `word`, which the list carries
    /// for it from the list before as entry `old`. Found as a build finds it
    /// for a stage that does not read the entry (a view not staged yet is
    /// made, nothing is made readable). The first differences are said.
    #[cfg(feature = "diagnostics")]
    #[allow(clippy::too_many_arguments)]
    fn carry_checked(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        old: u32,
        word: u32,
        was_bytes: bool,
    ) {
        use crate::tablefill::{self, N};
        let found = if was_bytes {
            bytes_word(list, host, handle, entry_kind(old))
        } else {
            self.list_entry(list, title, host, heap_key, staged_here, handle, entry_kind(old), false, None)
                .filter(|e| e.own == Own::of(old))
                .map(|e| e.word)
        };
        tablefill::add(N::CarryCompared, 1);
        if found == Some(word) {
            return;
        }
        // A slot of a set of views of per-frame memory that ended (a new
        // frame began, or the set was full): a build makes the view again
        // in the thread's new set, and the list's word shows the same view
        // until the list ends (`stage::moved`), as a standing list's does.
        let record = crate::descriptor::staged_record(handle);
        if !was_bytes && Own::of(old) == Own::None && crate::descriptor::stage::of_ended_set(word) {
            tablefill::add(N::CarrySetEnded, 1);
            return;
        }
        tablefill::add(N::CarryDifferent, 1);
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                handle = format_args!("{handle:#x}"),
                word = format_args!("{word:#x}"),
                found = ?found.map(|w| format!("{w:#x}")),
                was_bytes,
                own = Own::of(old) as u32,
                record = ?record.map(|r| format!("i {:#x} generation {:#x} carried {:x?}", r.i, r.generation, r.carried)),
                quick = ?record.as_ref().and_then(crate::descriptor::stage::quick).map(|q| format!("{:#x} carried {}", q.index, q.carried)),
                "table lists: a list carries for a record another word than a build finds (the first 8 are said)"
            );
        }
    }

    /// The memory of a list's entry made readable for a stage that reads
    /// it, at a bind after the one that took its slot: `word` is the list's
    /// word for the record at `handle`, an entry its layout names as `kind`,
    /// and stands ([`Built`]). Whether nothing is owed at its next read, and
    /// for how long: the list's bits say its staged slot is ready
    /// ([`Seen`]), or `readable` gave a steady answer. The view is the one
    /// the record names, found with nothing taken or made: a staged view at
    /// the slot the record gives with one load (`stage::quick`), else the
    /// record's own view. `title`: as for [`State::list_entry`].
    fn read_entry(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        word: u32,
        handle: u64,
        kind: ResourceType,
    ) -> Option<Lasts> {
        use crate::descriptor::stage;
        if title.is_none() {
            return Some(Lasts::List);
        }
        if let Some(r) = crate::descriptor::staged_record(handle)
            && let Some(q) = stage::quick(&r)
            && q.index == word
            && let Some(n) = stage::numbered(word)
        {
            if self.seen.named.test(n)
                && let Some(lasts) = self.seen.ready(list, n, kind, q.texture)
            {
                #[cfg(feature = "diagnostics")]
                self.repeat_checked(list, &r, !q.texture);
                count_view(Sight::Repeat);
                return Some(lasts);
            }
            if let Some(taken) = stage::find(&r, &self.live)
                && taken.index() == word
            {
                return match readable(list, kind, taken.view(), Some(&taken)) {
                    Some(steady) if self.seen.named.test(n) => {
                        self.seen.made_ready(list, n, steady);
                        Some(steady.lasts())
                    }
                    _ => None,
                };
            }
        }
        match crate::descriptor::view(handle) {
            Some(View::Constant(..)) | None => Some(Lasts::List),
            Some(view) => readable(list, kind, &view, None).map(Steady::lasts),
        }
    }

    /// The list at `at` (a root slot's of graphics or of compute, or a
    /// persistent table's), made empty where there is none yet.
    fn built_mut(&mut self, compute: bool, at: At) -> &mut Box<Built> {
        match at {
            At::Slot(slot) => &mut self.table_slots[usize::from(compute)][usize::from(slot)].built,
            At::Persistent(i) => {
                let pool = &mut self.built_pool;
                self.persistent.entry(i).or_insert_with(|| pool.pop().unwrap_or_default())
            }
        }
    }

    /// The list at `at`, which [`State::built_mut`] has made.
    fn built_ref(&self, compute: bool, at: At) -> &Built {
        match at {
            At::Slot(slot) => &self.table_slots[usize::from(compute)][usize::from(slot)].built,
            At::Persistent(i) => &self.persistent[&i],
        }
    }

    /// Room for `n` words of lists in `list`'s scratch memory: the chunk
    /// they lie in (its buffer, as a number), their byte offset there and
    /// their CPU address. The chunk's raw view, what a stage reads its
    /// lists through (`t<SLOT_TABLES>`), is made at a single slot of the
    /// list's own when a list first lies in the chunk. None without scratch
    /// memory or a free slot.
    fn place(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        n: usize,
    ) -> Option<(usize, u64, *mut u32)> {
        // (The chunk's buffer is lent for this call, not counted: the list
        // holds the chunk until its reset, `HostList::scratch_view`.)
        let Some((buffer, offset, _, to)) = list.scratch_view(n as u64 * 4) else {
            once!("draw: dropped, no scratch memory for a stage's table lists");
            return None;
        };
        let chunk = buffer.as_raw() as usize;
        if !self.list_views.contains_key(&(heap_key, chunk)) {
            let view = self.single(heap_key, host)?;
            // SAFETY: a live buffer.
            let width = unsafe { buffer.GetDesc() }.Width;
            host.raw_at(view, &buffer, 0, width);
            self.list_views.insert((heap_key, chunk), view);
        }
        Some((chunk, offset, to.cast()))
    }

    /// A table's list `words` written into `list`'s scratch memory ([`State::place`]), behind
    /// `lead` where lists have one ([`list_lead`]): its chunk and byte offset. (Room there begins
    /// on 256 bytes, so what stands before the list does.)
    fn put_list(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        lead: &Lead,
        words: &[u32],
    ) -> Option<(usize, u64)> {
        let before = list_lead();
        let (chunk, offset, to) = self.place(list, heap_key, host, before + words.len())?;
        // SAFETY: room for both in the list's scratch memory, which nothing else writes.
        unsafe {
            std::ptr::copy_nonoverlapping(lead.0.as_ptr(), to, before);
            std::ptr::copy_nonoverlapping(words.as_ptr(), to.add(before), words.len());
        }
        Some((chunk, offset + before as u64 * 4))
    }

    /// The host GPU address of a root constant buffer over the list of the view table of root
    /// parameter `table` (`larp_shader::emit::SLOT_LIST_BASE`), as the bind's lists were placed
    /// just now ([`State::stage_lists`]): of what stands before the list. For a table the title
    /// did not set, of the bind's first list: such a program read another list's words before,
    /// too, and those are slots of views. None if the bind placed no list.
    fn rooted_list(&self, table: u8) -> Option<u64> {
        let starts = &self.scratch.starts;
        let p = starts.iter().find(|p| p.slot == table).or_else(|| {
            once!(table, "table list: a shader reads one of a table the title did not set");
            starts.first()
        })?;
        let chunk = p.chunk as *mut std::ffi::c_void;
        // SAFETY: the buffer of a scratch chunk, which the host list holds until its reset.
        let chunk = unsafe { ID3D12Resource::from_raw_borrowed(&chunk) }?;
        // SAFETY: a live buffer.
        Some(unsafe { chunk.GetGPUVirtualAddress() } + p.offset - list_lead() as u64 * 4)
    }

    /// `words` written into `list`'s scratch memory ([`State::place`]):
    /// their chunk and byte offset.
    fn put(
        &mut self,
        list: &HostList,
        heap_key: usize,
        host: &crate::descriptor::host::HostHeap,
        words: &[u32],
    ) -> Option<(usize, u64)> {
        let (chunk, offset, to) = self.place(list, heap_key, host, words.len())?;
        // SAFETY: room for these words of the list's scratch memory, which
        // nothing else writes.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), to, words.len()) };
        Some((chunk, offset))
    }

    /// The word a table's list holds for the record at `handle`, an entry
    /// its layout names as `kind`: the host view slot of its staged view; a
    /// single slot of the list's own for a view not staged here; the null
    /// slot for no view. For a constant view, where its constants lie: their
    /// offset in the heap view, or a single slot of the list's own made a
    /// raw view of them ([`table_constants`]). `read`: the binding stage
    /// reads the entry, and the view's memory is made readable for `kind`.
    /// The entry says whether that work is owed at its next read by a
    /// stage: unless the list's bits say its staged slot is ready
    /// ([`Seen`]), or `readable` gave a steady answer for a view at a slot
    /// of the list's own; and how long the work done stands ([`Lasts`]). A
    /// constant view's place owes nothing while the list stands: its bytes
    /// were asked for when it was made. None if a single slot is needed and
    /// none is free. `title`: the index of the record's descriptor in its
    /// heap, none past the heap's end (the caller's [`entries_in`]).
    ///
    /// `kept`: at a walk again of a list, the entry's word as built when it
    /// is the list's own ([`Own`]): taken again where the record still asks
    /// for that kind of word, with its view's memory made readable again and
    /// nothing made.
    ///
    /// A staged slot the list named already whose view the list made
    /// readable with nothing left to do ([`Seen`]) is named with no more
    /// work: its record's slot is found with one load
    /// (`crate::descriptor::stage::quick`). Otherwise the view is taken
    /// (found, or made now; nothing is held for it, [`State::live`]) and
    /// made readable.
    #[allow(clippy::too_many_arguments)]
    fn list_entry(
        &mut self,
        list: &HostList,
        title: Option<u32>,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        staged_here: bool,
        handle: u64,
        kind: ResourceType,
        read: bool,
        kept: Option<(Own, u32)>,
    ) -> Option<Entry> {
        #[cfg(feature = "diagnostics")]
        use crate::descriptor::host::drawstat;
        use crate::descriptor::stage::{self, Found, Got};
        let count = |_what: usize| {
            #[cfg(feature = "diagnostics")]
            drawstat::add(_what, 1);
        };
        #[cfg(feature = "diagnostics")]
        let (staged_kind, constant_kind, single_kind, null_kind, elsewhere_kind) =
            (drawstat::LIST_STAGED, drawstat::LIST_CONSTANT, drawstat::LIST_SINGLE, drawstat::LIST_NULL, drawstat::LIST_ELSEWHERE);
        #[cfg(feature = "diagnostics")]
        let constant_made_kind = drawstat::CONSTANTS_MADE;
        #[cfg(not(feature = "diagnostics"))]
        let (staged_kind, constant_kind, single_kind, null_kind, elsewhere_kind, constant_made_kind) = (0, 0, 0, 0, 0, 0);
        // The word kept for the entry, if it was of this kind.
        let kept_as = |own: Own| kept.and_then(|(was, word)| (was == own).then_some(word));
        // Diagnostics: an entry the layout names as constants whose record
        // is another view's (the stage reads that view's slot as a raw view
        // of constants).
        let as_constants = || {
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::CONSTANTS_OTHER_RECORD, u64::from(kind == ResourceType::Cbv));
        };
        if title.is_none() {
            count(null_kind);
            return Some(Entry { word: host.title_null(), owed: false, lasts: Lasts::List, own: Own::None });
        }
        let record = crate::descriptor::staged_record(handle);
        // Named by the list already, with nothing left to make readable (or
        // nothing to make readable now: the stage does not read it).
        if staged_here
            && let Some(r) = &record
            && let Some(q) = stage::quick(r)
            && let Some(n) = stage::numbered(q.index)
            && self.seen.named.test(n)
        {
            let ready = self.seen.ready(list, n, kind, q.texture);
            if ready.is_some() || !read {
                #[cfg(feature = "diagnostics")]
                self.repeat_checked(list, r, read && !q.texture);
                count_view(if q.carried { Sight::Carried } else { Sight::Table });
                count_view(Sight::Repeat);
                count(staged_kind);
                as_constants();
                let lasts = ready.unwrap_or(Lasts::Counts);
                return Some(Entry { word: q.index, owed: ready.is_none(), lasts, own: Own::None });
            }
        }
        // What follows a view's slot: its memory made readable if the stage
        // reads the entry.
        let after = |view: &View, staged: Option<&stage::Taken>| {
            if read { readable(list, kind, view, staged) } else { None }
        };
        // A buffer view the stage reads left null: counted by why for the
        // stage's program (`crate::nullviews`).
        #[cfg(feature = "diagnostics")]
        crate::nullviews::clear();
        let null_read = |_view: &View| {
            #[cfg(feature = "diagnostics")]
            if read {
                crate::nullviews::note(crate::nullviews::buffer_why(crate::nullviews::last()), 0, 0, _view);
            }
        };
        let view = match record {
            Some(r) if staged_here => match stage::take(&r, &self.live) {
                Got::Staged(taken) => {
                    // What its making noted (a structured view read raw).
                    #[cfg(feature = "diagnostics")]
                    let why = taken.why();
                    #[cfg(not(feature = "diagnostics"))]
                    let why = 0;
                    #[cfg(feature = "diagnostics")]
                    if read {
                        crate::nullviews::note(crate::nullviews::buffer_why(why), 0, 0, taken.view());
                    }
                    let index = taken.index();
                    let n = stage::numbered(index);
                    count_view(match (taken.made, taken.found) {
                        (true, _) => Sight::Made,
                        (false, Found::Table) => Sight::Table,
                        (false, Found::Carried) => Sight::Carried,
                        (false, Found::Fallback) => Sight::Fallback,
                    });
                    match n {
                        Some(n) if self.seen.named.test(n) => count_view(Sight::Repeat),
                        _ => {
                            count_view(Sight::First);
                            if let Some(n) = n {
                                self.seen.named.set(n);
                            }
                        }
                    }
                    let texture = crate::descriptor::host::is_texture_view(taken.view());
                    // (A view whose making noted something is made
                    // readable at every use: the note is counted so.)
                    if !n.is_some_and(|n| self.seen.ready(list, n, kind, texture).is_some())
                        && let Some(steady) = after(taken.view(), Some(&taken))
                        && let Some(n) = n
                        && why == 0
                    {
                        self.seen.made_ready(list, n, steady);
                    }
                    // Owed at its next read unless the list's bits say the
                    // slot is ready for the kind.
                    let ready = n.and_then(|n| self.seen.ready(list, n, kind, texture));
                    count(staged_kind);
                    as_constants();
                    let lasts = ready.unwrap_or(Lasts::Counts);
                    return Some(Entry { word: index, owed: ready.is_none(), lasts, own: Own::None });
                }
                Got::Direct(view) | Got::Other(view) => Some(view),
                Got::Refused(view) => {
                    null_read(&view);
                    let index = match kept_as(Own::Refused) {
                        Some(index) => index,
                        None => {
                            let index = self.single(heap_key, host)?;
                            host.make_null_for(index, &view);
                            index
                        }
                    };
                    let steady = after(&view, None);
                    count(single_kind);
                    as_constants();
                    return Some(Entry { word: index, owed: steady.is_none(), lasts: lasts_of(steady), own: Own::Refused });
                }
                Got::Gone => None,
            },
            _ => {
                let view = crate::descriptor::view(handle);
                if record.is_some() && view.as_ref().is_some_and(|v| !matches!(v, View::Constant(..))) {
                    count(elsewhere_kind);
                }
                view
            }
        };
        let constants = |word: u32| {
            Some(Entry {
                word,
                owed: false,
                lasts: Lasts::List,
                own: Own::Place,
            })
        };
        // A constant view's place, kept: its bytes were asked for when it was
        // made.
        if matches!(view, Some(View::Constant(..)))
            && let Some(word) = kept_as(Own::Place)
        {
            count(constant_kind);
            return constants(word);
        }
        match view {
            // The null constant view (no address, or no bytes): the
            // console's view of no bytes reads zeros, so does the raw view
            // the shader reads it through. (A raw view of its scratch would
            // hold no fewer than four bytes, which no fill writes.)
            Some(View::Constant(address, size)) if address == 0 || size == 0 => {
                let index = self.null_constants(heap_key, host)?;
                count(constant_kind);
                #[cfg(feature = "diagnostics")]
                drawstat::add(drawstat::CONSTANTS_NULL, 1);
                constants(index)
            }
            // A constant view: where its constants lie, for the shader's
            // raw loads (`larp_shader::emit::SLOT_TABLES`).
            Some(View::Constant(address, size)) => {
                match table_constants(list, host, &mut self.memo, address, size) {
                    Some(Constants::InHeap(units)) => {
                        count(constant_kind);
                        // Diagnostics: the bytes kept for the compare once the
                        // list has run (`crate::constcheck`); and an entry the
                        // layout names as another kind of view, which reads the
                        // null slot for this dword.
                        #[cfg(feature = "diagnostics")]
                        {
                            list.heap_constants(address, size, self.pipeline);
                            drawstat::add(
                                drawstat::CONSTANTS_OTHER_KIND,
                                u64::from(kind != ResourceType::Cbv),
                            );
                        }
                        constants(larp_shader::emit::CONSTANTS_IN_HEAP | units)
                    }
                    Some(Constants::At(buffer, offset, _) | Constants::Copied(buffer, offset)) => {
                        let index = self.single(heap_key, host)?;
                        // (With the room a constant buffer view of them had:
                        // each source holds them on 256 bytes.)
                        host.raw_at(
                            index,
                            &buffer,
                            offset,
                            u64::from(size).next_multiple_of(256),
                        );
                        count(constant_kind);
                        count(constant_made_kind);
                        constants(index)
                    }
                    None => {
                        count(null_kind);
                        Some(Entry {
                            word: host.title_null(),
                            owed: false,
                            lasts: Lasts::List,
                            own: Own::None,
                        })
                    }
                }
            }
            Some(view) => {
                let index = match kept_as(Own::View) {
                    Some(index) => index,
                    None => {
                        let index = self.single(heap_key, host)?;
                        if let Some(resource) = host.make_held(index, &view) {
                            self.held.push(HeldResource(resource));
                        }
                        index
                    }
                };
                null_read(&view);
                let steady = after(&view, None);
                count(single_kind);
                as_constants();
                Some(Entry { word: index, owed: steady.is_none(), lasts: lasts_of(steady), own: Own::View })
            }
            None => {
                once!("table entry: one its layout names holds no view, it is given the null slot");
                count(null_kind);
                Some(Entry { word: host.title_null(), owed: false, lasts: Lasts::List, own: Own::None })
            }
        }
    }

    /// A list's entry for the view whose record is at `handle`, made in a
    /// single slot of the stage's own list, for a stage whose program takes
    /// as a slot alone an entry named by its bytes' place ([`bytes_word`],
    /// `slot_views`); the view's
    /// memory made readable as `kind`, the layout's class of the entry. The
    /// null slot where the record names no view; None if no single slot is
    /// free.
    fn view_entry(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        handle: u64,
        kind: ResourceType,
    ) -> Option<u32> {
        // The view, and with the switch the record it was read from, by ONE
        // read of the title's slot: the title may write the slot again at
        // any time, and a key taken from a second read could be another
        // record's than the view the slot is made from (review 12-23).
        let on = crate::perf_flags::byte_views_kept();
        let read = if on {
            crate::descriptor::view_with_record(handle)
        } else {
            crate::descriptor::view(handle).map(|view| (view, None))
        };
        let Some((view, record)) = read else {
            return Some(host.title_null());
        };
        // The view the list made of this very record at a slot of its own
        // ([`ByteViews`]): named again. What the read needs of the list is
        // asked as at a making (`readable`).
        let kept = on.then(|| {
            let under = ByteViewsUnder { heap: heap_key, list: list.id(), live: self.live.serial(), part: self.part };
            (under, record.as_ref().and_then(ByteViews::key))
        });
        if let Some((under, Some(key))) = kept
            && let Some(index) = self.byte_views.get(under, key)
        {
            readable(list, kind, &view, None);
            crate::tablefill::add(crate::tablefill::N::ByteViewsKept, 1);
            return Some(index);
        }
        let index = self.single(heap_key, host)?;
        if let Some(resource) = host.make_held(index, &view) {
            self.held.push(HeldResource(resource));
        }
        readable(list, kind, &view, None);
        crate::tablefill::add(crate::tablefill::N::ByteViews, 1);
        if let Some((under, Some(key))) = kept {
            self.byte_views.put(under, key, index);
        }
        Some(index)
    }

    /// A list's entry for `view`, at a place the shader moves halves
    /// through, shown as `twin`, its unsigned twin (`crate::halves`): a
    /// single slot of the stage's own list; the view's memory made readable
    /// as `kind`, the layout's class of the entry. None if no single slot is
    /// free.
    fn twin_entry(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        view: &View,
        twin: &View,
        kind: ResourceType,
    ) -> Option<u32> {
        let index = self.single(heap_key, host)?;
        if let Some(resource) = host.make_held(index, twin) {
            self.held.push(HeldResource(resource));
        }
        readable(list, kind, view, None);
        crate::halves::add(crate::halves::N::Twins, 1);
        Some(index)
    }

    /// Diagnostics builds, at an entry of
    /// record `r` named with no more work as a staged slot: (`refreshed`: a
    /// buffer view made readable) the list has its refresh, or holds its
    /// copy whose card buffer is the layer's; of a buffer object's copy, if
    /// no write lock on an object opened since the bind's count ([`Seen`])
    /// and one on this object is open, the list noted its use under the open
    /// lock (the lock was open at the ask the slot's bit stands on).
    #[cfg(feature = "diagnostics")]
    fn repeat_checked(&self, list: &HostList, r: &crate::descriptor::Record, refreshed: bool) {
        use crate::descriptor::host::drawstat;
        drawstat::add(drawstat::REPEAT_COMPARED, 1);
        let Some(taken) = crate::descriptor::stage::find(r, &self.live) else {
            return;
        };
        let Some(((shadow, address, len), _, _)) = taken.answer().filter(|_| refreshed) else {
            return;
        };
        if !shadow.refresh_asked(list, address, len) {
            repeat_differs("a staged buffer view's refresh or its copy's hold", address, list.refresh_key().1);
        }
        if let Some(object) = shadow.object()
            && object.in_class()
            && self.seen.opened == crate::bufobj::opened()
            && object.lock_open()
            && !list.noted_open_use(object)
        {
            repeat_differs("a buffer object's use under an open write lock", address, self.seen.opened);
        }
    }

    /// The slot of the list's own, in the view heap `heap_key`, that reads
    /// zeros as a raw view: what a table's null constant view is read
    /// through. Made at the list's first such entry, held with its other
    /// dynamic slots; kept in `list_views` under no chunk.
    fn null_constants(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap) -> Option<u32> {
        if let Some(&index) = self.list_views.get(&(heap_key, 0)) {
            return Some(index);
        }
        let index = self.single(heap_key, host)?;
        host.null_raw_at(index);
        self.list_views.insert((heap_key, 0), index);
        Some(index)
    }

    /// A single dynamic slot of the view heap `heap_key`
    /// for this list, taken [`SINGLES_AT_ONCE`] at a time and held with the
    /// list's other dynamic slots until its submission has run.
    fn single(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap) -> Option<u32> {
        if self.singles.0 != heap_key {
            self.singles = (heap_key, Vec::new());
        }
        if let Some(index) = self.singles.1.pop() {
            return Some(index);
        }
        let (first, n) = match host.dynamic(SINGLES_AT_ONCE) {
            Some(first) => (first, SINGLES_AT_ONCE),
            None => (host.dynamic(1)?, 1),
        };
        self.dynamic.push((heap_key, first, n));
        #[cfg(feature = "diagnostics")]
        crate::descriptor::host::drawstat::add(crate::descriptor::host::drawstat::LIST_SINGLES, u64::from(n));
        self.singles.1.extend((first + 1..first + n).rev());
        Some(first)
    }

    /// The first draws, at debug level: what they bind and read
    /// (diagnostics builds).
    #[cfg(feature = "diagnostics")]
    fn trace(&self, kind: &str, count: u32, first: u32) {
        static TRACED: AtomicU64 = AtomicU64::new(0);
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let listed = crate::capture::listed(crate::queue::presented() + 1);
        let logged = listed || TRACED.fetch_add(1, Ordering::Relaxed) < 64;
        let targets: Vec<String> = self
            .targets
            .iter()
            .filter_map(|&t| crate::resource::host_made(t as This))
            .map(|t| {
                // SAFETY: a live resource.
                let d = unsafe { t.GetDesc() };
                format!("{}x{} f{}", d.Width, d.Height, d.Format.0)
            })
            .collect();
        let v = self.vertex[0];
        let line = format!(
            "{kind} {count} from {first} topology {} pipeline {:#x} targets {targets:?} vb {:#x}+{} stride {} reads {:?}",
            self.topology,
            self.pipeline,
            v.address,
            v.size,
            v.stride,
            self.reads(false)
        );
        if logged {
            tracing::debug!("draw {line}");
        }
        let mut frame = FRAME.lock().unwrap_or_else(|e| e.into_inner());
        if frame.len() < 256 {
            frame.push(line);
        }
    }

    /// What a draw's shaders read, one line per used resource (diagnostics
    /// builds).
    #[cfg(feature = "diagnostics")]
    fn reads(&self, compute: bool) -> Vec<String> {
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return vec!["no host pipeline".into()];
        };
        let mut out = Vec::new();
        for stage in &p.stages {
            let t = stage.translated();
            for u in &t.used {
                let what = match (u.root, self.roots_ref(compute).get(usize::from(u.slot))) {
                    (RootType::Table, Some(Root::Table(table))) => {
                        let handle = table + u64::from(u.table_offset_dwords) * 4;
                        describe(crate::descriptor::view(handle).as_ref())
                    }
                    (root, _) => format!("{root:?}"),
                };
                out.push(format!(
                    "{} {:?} s{}+{}: {what}",
                    stage.shader.hash, u.kind, u.slot, u.table_offset_dwords
                ));
            }
        }
        out
    }

    /// With frame generation (`crate::hudless`), before a draw into one
    /// colour target without depth: if the target is one the title
    /// presents, the draw is told there, where the colour without the
    /// interface is copied in front of the title's interface composite.
    /// `triangle`: one triangle, one instance (the composite's shape).
    /// Only copies and bracketing barriers are recorded; invoked after
    /// `prepare` succeeds so cold pipelines are resolved and dropped draws
    /// never trigger a copy.
    fn before_shown_target(&self, list: &HostList, triangle: bool) {
        if self.depth != 0 {
            return;
        }
        let &[target] = self.targets.as_slice() else {
            return;
        };
        let Some(p) = crate::pipeline::peek_host_pipeline(self.pipeline as This) else {
            return;
        };
        if p.compute || p.mesh {
            return;
        }
        crate::hudless::before_target_draw(list, target as This, p, triangle);
    }

    /// Ray Reconstruction HDR colour-buffer snapshot hook (`ColorBeforeTransparency`,
    /// pre-DoF, pre/post-SSS). Returns `true` when an `after_dof` copy is needed after the draw.
    fn before_rr_color_draw(&mut self, list: &HostList) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let res = crate::dlss::rr::color_guides::before_draw(list, &self.targets, self.depth, p);
        if res.clobbered_compute {
            self.host_heaps = [0; 2];
            self.host_roots = [0; 2];
            self.host_pipeline = 0;
        }
        res.after_dof
    }

    pub(crate) fn draw(
        &mut self,
        list: &HostList,
        vertices: u32,
        instances: u32,
        first: u32,
        first_instance: u32,
    ) {
        crate::rt::between(list, crate::rt_tune::Between::Draw);
        if self.masked_out() {
            return;
        }
        #[cfg(feature = "diagnostics")]
        self.trace("draw", vertices, first);
        self.nan_who(list, "draw", [vertices, instances, first, first_instance], false);
        if nothing_to_draw(vertices, instances) && self.skips_empty(list, false) {
            return;
        }
        let after_dof = crate::dlss::rr::color_guides::wanted() && self.before_rr_color_draw(list);
        let prepared = self.prepare(list, false);
        if prepared == Prepare::MaskedOut {
            return;
        }
        let ready = prepared == Prepare::Ready;
        // A pipeline with the rectangle geometry stage draws the title's
        // vertices as they are; any other gets its rectangles expanded.
        // Guard behind `ready` so a cold pipeline skips the probe and does not
        // spuriously invalidate `self.input_vertex`.
        let rects = ready && self.topology == RECTANGLES && !self.completes_rects();
        let ran = ready && (!rects || self.rectangles(list, vertices, first));
        if rects {
            // (the expansion set vertex buffers of its own on the host list)
            self.input_vertex = None;
        }
        if ran {
            if crate::hudless::wanted() {
                self.before_shown_target(list, vertices == 3 && instances == 1);
            }
            // Rectangles were expanded into their own vertex buffers.
            let (count, from) = if rects {
                (vertices / 3 * 6, 0)
            } else {
                (vertices, first)
            };
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("draw {count}x{instances}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("draw"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded =
                self.record_before(list, false, || format!("draw {count}x{instances} from {from} instance {first_instance}"));
            let hud = self.hud_viewport();
            let frontend = hud.or_else(|| if count == 3 && instances == 1 { self.native_frontend_viewport() } else { None });
            if let Some(viewport) = hud { self.set_hud_scissors(list, viewport); }
            if let Some(viewport) = frontend {
                viewports(list, &[viewport]);
            }
            // SAFETY: an open list with everything set.
            unsafe {
                list.list
                    .DrawInstanced(count, instances, from, first_instance)
            };
            if after_dof {
                crate::dlss::rr::color_guides::after_dof_draw(list, &self.targets);
            }
            if hud.is_some() { scissors(list, &self.scissors); }
            if frontend.is_some() {
                viewports(list, &self.viewports);
            }
            if count == 3 && instances == 1 && crate::dlss::rr::asked() {
                self.record_velocity_camera();
                if crate::dlss::rr::hit::requested()
                    && let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This)
                    && p.stages.iter().any(|s| s.shader.hash == "66d484832187660b")
                    && p.stages.iter().any(|s| matches!(s.shader.hash.as_str(), "b0b1393933688a5a" | "791a92afb55bdaf6"))
                    && let Some(Root::Table(inputs)) = self.roots_ref(false).first()
                    && let Some(View::Shader(depth, _)) = crate::descriptor::view(inputs + 752 * 4)
                    && let Some(Root::Table(table)) = self.roots_ref(false).get(1)
                    && let Some(View::Shader(hit, _)) = crate::descriptor::view(table + 8 * 4)
                    && let Some(View::Shader(owners, _)) = crate::descriptor::view(table + 32 * 4)
                    && let Some(View::Constant(address, 480)) = crate::descriptor::view(table + 96 * 4)
                    && let Some(viewport) = self.viewports.first()
                {
                    let mut bytes = [0; 480];
                    if crate::host::read_into(address as *const u8, &mut bytes) {
                        crate::dlss::rr::hit::note(list, hit, owners, depth, Some([viewport.Width, viewport.Height]), &bytes);
                    }
                }
            }
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            list.draw_counts.drew();
        }
        self.queried(list, ran);
        if !ran {
            list.draw_counts.dropped();
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }

    /// A title draw on `list`, recorded on the host if `ran`: the title's
    /// occlusion queries open there note it (`crate::query::drawn`), with
    /// the host pipeline's depth, stencil and blend state and the targets
    /// it drew into (diagnostics).
    pub(crate) fn queried(&self, list: &HostList, ran: bool) {
        if !list.queries().open() {
            return;
        }
        crate::query::drawn(list, ran, || {
            match crate::pipeline::peek_host_pipeline(self.pipeline as This) {
                Some(p) if ran => format!(
                    "{}; {} colour targets, depth target {}",
                    if p.state.is_empty() {
                        "no state"
                    } else {
                        &p.state
                    },
                    self.targets.len(),
                    self.depth != 0
                ),
                _ => "not drawn".to_owned(),
            }
        });
    }

    /// Whether the bound pipeline completes rectangles itself, in the
    /// geometry stage rectangle pipelines get (`HostPipeline::rects`).
    fn completes_rects(&self) -> bool {
        crate::pipeline::peek_host_pipeline(self.pipeline as This).is_some_and(|p| p.rects)
    }

    /// Draw the legacy frontend projection on its authored canvas (Darner / DexNom).
    fn set_hud_scissors(&mut self, list: &HostList, viewport: D3D12_VIEWPORT) {
        map_hud_scissors_into(&mut self.hud_scissors, &self.scissors, viewport);
        scissors(list, &self.hud_scissors);
    }

    fn hud_viewport(&mut self) -> Option<D3D12_VIEWPORT> {
        if !crate::hud_layout::active() {
            return None;
        }
        let &[target] = self.targets.as_slice() else { return None };
        let resource = crate::resource::host_copy_made(target as This)?;
        // SAFETY: the shared host copy remains live for this query.
        let desc = unsafe { resource.texture.GetDesc() };
        let [viewport] = self.viewports.as_slice() else { return None };
        if (desc.Width, desc.Height, desc.Format.0) != (3840, 2160, 28)
            || (viewport.TopLeftX, viewport.TopLeftY, viewport.Width, viewport.Height) != (0.0, 0.0, 3840.0, 2160.0)
        {
            return None;
        }
        let pipeline = crate::pipeline::host_pipeline(self.pipeline as This)?;
        // A stencil quad begins the radar background group. Identify its
        // geometry as well as its shader, since menus use the same shader.
        if pipeline.stages.iter().any(|s| s.shader.hash == "2372f66e8b65736f") {
            self.hud_radar_group = (|| {
                let Root::Table(table) = self.roots_ref(false).first()? else { return None };
                let View::Constant(address, 768) = crate::descriptor::view(*table)? else { return None };
                let mut bytes = [0u8; 16];
                if !crate::host::read_into(address as *const u8, &mut bytes) { return None; }
                let x = f32::from_le_bytes(bytes[..4].try_into().ok()?);
                let translation = f32::from_le_bytes(bytes[12..].try_into().ok()?);
                Some((x - 0.3229167).abs() < 0.0001 && (translation + 0.97083336).abs() < 0.0001)
            })().is_some_and(|matched| matched) as u8;
        }
        let minimap = (|| {
            if !pipeline.stages.iter().any(|s| s.shader.hash == "67e814f3c3be6dac")
                || !pipeline.stages.iter().any(|s| s.shader.hash == "46447d58f4954cd1")
            {
                return None;
            }
            let Root::Table(table) = self.roots_ref(false).first()? else { return None };
            let View::Shader(source, _) = crate::descriptor::view(*table)? else { return None };
            let source = crate::resource::host_copy_made(source as This)?;
            // SAFETY: the shared host copy remains live for this query.
            let source = unsafe { source.texture.GetDesc() };
            // The isolated radar surface observed in the retail Series X capture.
            Some((source.Width, source.Height, source.Format.0) == (994, 624, 87))
        })().unwrap_or(false);
        let radar_group = self.hud_radar_group != 0;
        if minimap {
            // The adjacent clock and mouse glyph are submitted after the
            // radar texture, until the next stencil group starts.
            self.hud_radar_group = 2;
        }
        crate::hud_layout::viewport(*viewport, minimap || radar_group)
    }

    fn native_frontend_viewport(&self) -> Option<D3D12_VIEWPORT> {
        let &(width, height) = larp_core::NATIVE_OUTPUT.get()?;
        if self.depth != 0 {
            return None;
        }
        let [viewport] = self.viewports.as_slice() else {
            return None;
        };
        if (viewport.TopLeftX, viewport.TopLeftY, viewport.Width, viewport.Height) != (0.0, 0.0, width as f32, height as f32) {
            return None;
        }
        let pipeline = crate::pipeline::host_pipeline(self.pipeline as This)?;
        if !pipeline.stages.iter().any(|stage| stage.shader.hash == "0602c2384acbb3b2")
            || !pipeline.stages.iter().any(|stage| stage.shader.hash == "a78d088fa55aa495")
        {
            return None;
        }
        let Root::Table(table) = self.roots_ref(false).first()? else {
            return None;
        };
        let View::Constant(address, 480) = crate::descriptor::view(table.checked_add(64)?)? else {
            return None;
        };
        let mut matrix = [0u8; 64];
        if !crate::host::read_into(address.checked_add(64)? as *const u8, &mut matrix) {
            return None;
        }
        #[rustfmt::skip]
        let legacy_projection: [f32; 16] = [
            2.0 / 3840.0, 0.0, 0.0, 0.0,
            0.0, -2.0 / 2160.0, 0.0, 0.0,
            0.0, 0.0, -1.0, 0.0,
            -1.0, 1.0, 0.0, 1.0,
        ];
        if !matrix.as_chunks::<4>().0.iter().zip(legacy_projection).all(|(word, expected)| f32::from_le_bytes(*word) == expected)
        {
            return None;
        }
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::info!("the frontend's legacy 4K projection drawn on the 1440p target"));
        Some(D3D12_VIEWPORT { Width: 3840.0, Height: 2160.0, ..*viewport })
    }

    /// Binds vertex buffers holding the rectangles of vertices `first..first
    /// + count` as triangles, made when the list is submitted.
    fn rectangles(&self, list: &HostList, count: u32, first: u32) -> bool {
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            return false;
        };
        let rects = u64::from(count / 3);
        for slot in 0..32 {
            let elements: Vec<(u32, u32)> = p
                .inputs
                .iter()
                .filter(|e| e.slot == slot && !e.per_instance)
                .map(|e| (e.offset, e.format))
                .collect();
            if elements.is_empty() {
                continue;
            }
            let v = self.vertex[slot as usize];
            let stride = u64::from(v.stride);
            let from = v.address + u64::from(first) * stride;
            // A product that overflows u64 is refused, not wrapped: a
            // wrapped size would hand the GPU a tiny buffer for a huge
            // draw.
            let (Some(vertex_len), Some(scratch_len)) = (
                rects_scratch_len(rects, 3, stride),
                rects_scratch_len(rects, 6, stride),
            ) else {
                once!(slot, "rectangles: scratch size overflows, not drawn");
                return false;
            };
            // The view's `SizeInBytes` is u32: a scratch that does not fit
            // in u32 would truncate there, so the view would not describe
            // the bytes the CPU filled. Refused before any allocation.
            if scratch_len > u64::from(u32::MAX) {
                once!(slot, "rectangles: scratch size exceeds u32, not drawn");
                return false;
            }
            if v.address == 0
                || stride == 0
                || !vertices_fit(first, count, stride, u64::from(v.size))
                || crate::shadow::find(from, vertex_len).is_none()
            {
                once!(slot, "rectangles: vertices outside their buffer, not drawn");
                return false;
            }
            // Vertices in memory the GPU owns: title memory there holds
            // nothing (said once, counted).
            if crate::regions::touches_owned(from as usize, vertex_len as usize) {
                crate::regions::refused(crate::regions::Refused::Rects, from as usize, vertex_len as usize);
                return false;
            }
            let Some((gpu, to)) = list.scratch(scratch_len) else {
                return false;
            };
            // A piece's address is not memory: its system copy is read
            // (`crate::pieces`).
            let address = from;
            let from = crate::pieces::readable(from, vertex_len, crate::pieces::Reader::Rects);
            // No live piece behind a piece's address: nothing to read.
            if crate::pieces::holds(from, 1) {
                once!(slot, "rectangles: vertices at a piece's address with no piece, not drawn");
                return false;
            }
            // A piece's system copy lies in the streaming allocator's arena,
            // whose blocks' pages are decommitted at their release
            // (`crate::pager`), which nothing orders with the submission
            // that reads them.
            // (So are vertices the title wrote into the card's memory itself:
            // title memory does not have them.)
            let system_copy = from != address || crate::heapsplit::holds(from, vertex_len);
            let (from, to, stride) = (from as usize, to as usize, stride as usize);
            let n = rects as usize;
            list.defer_host_read(from as *const u8, n * 3 * stride, move || {
                // The vertices are read in place, at submission: no change
                // of mapping under the read (see
                // `crate::watch::title_memory_reading`).
                let _mapped = crate::watch::title_memory_reading(from, n * 3 * stride);
                // SAFETY: the scratch memory is the list's.
                let dst = unsafe { std::slice::from_raw_parts_mut(to as *mut u8, n * 6 * stride) };
                if system_copy {
                    // A piece's system copy may be gone by now: copied with
                    // a read that fails instead of faulting. Gone, the
                    // vertices are zeros: every vertex the same, triangles
                    // of no area, nothing drawn (but by a vertex shader
                    // that places vertices by `SV_VertexID`).
                    let mut src = vec![0u8; n * 3 * stride];
                    if crate::safecopy::copy_known(from as *const u8, src.as_mut_ptr(), src.len()) {
                        crate::primitive::expand_rects(&src, dst, stride, &elements);
                    } else {
                        dst.fill(0);
                        crate::pieces::rects_gone();
                    }
                    return;
                }
                // SAFETY: the vertices lie in a title buffer (checked when
                // recorded).
                let src = unsafe { std::slice::from_raw_parts(from as *const u8, n * 3 * stride) };
                crate::primitive::expand_rects(src, dst, stride, &elements);
            });
            let view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: gpu,
                SizeInBytes: scratch_len as u32,
                StrideInBytes: v.stride,
            };
            // SAFETY: an open list; the view names live scratch memory.
            unsafe { list.list.IASetVertexBuffers(slot, Some(&[view])) };
        }
        true
    }

    pub(crate) fn draw_indexed(
        &mut self,
        list: &HostList,
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    ) {
        crate::rt::between(list, crate::rt_tune::Between::Draw);
        if self.masked_out() {
            return;
        }
        #[cfg(feature = "diagnostics")]
        self.trace("indexed", indices, first);
        self.nan_who(list, "indexed", [indices, instances, first, first_instance], false);
        // Indexed rectangles are drawn by the rectangle geometry stage
        // alone (nothing expands them on the CPU; `prepare_for` drops them).
        let lost = self.topology == RECTANGLES && !self.completes_rects();
        if !lost && nothing_to_draw(indices, instances) && self.skips_empty(list, false) {
            return;
        }
        let after_dof = !lost && crate::dlss::rr::color_guides::wanted() && self.before_rr_color_draw(list);
        let prepared = self.prepare(list, true);
        if prepared == Prepare::MaskedOut {
            return;
        }
        let ran = prepared == Prepare::Ready;
        if ran {
            if crate::hudless::wanted() {
                self.before_shown_target(list, false);
            }
            #[cfg(feature = "diagnostics")]
            list.note_op(|| self.op_text(format!("indexed {indices}x{instances}"), false));
            #[cfg(not(feature = "diagnostics"))]
            list.note_program(|| self.program_text("indexed"));
            #[cfg(feature = "diagnostics")]
            self.draw_bytes(list, None);
            #[cfg(feature = "diagnostics")]
            let cells = self.cells_before(list);
            #[cfg(feature = "diagnostics")]
            let recorded = self.record_before(list, false, || {
                format!("indexed {indices}x{instances} from {first} base {base} instance {first_instance}")
            });
            let hud = self.hud_viewport();
            if let Some(viewport) = hud {
                self.set_hud_scissors(list, viewport);
                viewports(list, &[viewport]);
            }
            // SAFETY: an open list with everything set.
            unsafe {
                list.list
                    .DrawIndexedInstanced(indices, instances, first, base, first_instance)
            };
            if after_dof {
                crate::dlss::rr::color_guides::after_dof_draw(list, &self.targets);
            }
            if hud.is_some() {
                scissors(list, &self.scissors);
                viewports(list, &self.viewports);
            }
            #[cfg(feature = "diagnostics")]
            crate::passrec::after(list, recorded);
            #[cfg(feature = "diagnostics")]
            self.cells_after(list, cells);
            #[cfg(feature = "diagnostics")]
            self.note_views(list, false, None);
            list.draw_counts.drew();
        }
        self.queried(list, ran);
        if !ran {
            list.draw_counts.dropped();
            #[cfg(feature = "diagnostics")]
            dropped(self.pipeline);
        }
    }
}

impl State {
    /// Indirect execution of a one-argument signature of `kind` (PC
    /// numbering: 0 draw, 1 indexed draw, 2 dispatch, 10 mesh dispatch) with
    /// records `stride` bytes apart at title address `arguments`, and the
    /// record count at `count` if the title gives one: the GPU reads them
    /// from the buffer's host copy, where earlier dispatches may have
    /// written them. Returns [`Prepare::Ready`] when recorded,
    /// [`Prepare::MaskedOut`] when skipped by a zero-pixel quad mask (no drop
    /// and no occlusion-query update), or [`Prepare::Dropped`] if it cannot
    /// run on the host.
    pub(crate) fn execute_indirect(
        &mut self,
        list: &HostList,
        (kind, stride, max): (u32, u32, u32),
        arguments: u64,
        count: Option<u64>,
    ) -> Prepare {
        crate::rt::between(list, crate::rt_tune::Between::Draw);
        // Skip before the argument clamp can mutate the indirect buffer.
        if crate::pipeline::is_skipped(self.pipeline as This) {
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return Prepare::Dropped;
        }
        if crate::pipeline::is_builder(self.pipeline as This) {
            return Prepare::Dropped;
        }
        const DRAW: u32 = 0;
        const INDEXED: u32 = 1;
        const DISPATCH: u32 = 2;
        const MESH: u32 = 10;
        // (done: nothing of it exists)
        if kind != DISPATCH && self.masked_out() {
            return Prepare::MaskedOut;
        }
        self.nan_who(list, "indirect", [kind, stride, max, arguments as u32], kind == DISPATCH);
        #[cfg(feature = "diagnostics")]
        let why = |what: &str| crate::pipeline::note_why(format!("indirect kind {kind}: {what}"));
        #[cfg(not(feature = "diagnostics"))]
        let why = |what: &str| INDIRECT_WHY.with(|w| *w.borrow_mut() = format!("indirect kind {kind}: {what}"));
        let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else {
            #[cfg(feature = "diagnostics")]
            crate::pipeline::note_drop(self.pipeline as This);
            return Prepare::Dropped;
        };
        // Re-check quad mask once a cold pipeline resolves synchronously,
        // matching the warm fast-path above without a second `host_pipeline` call.
        if kind != DISPATCH && self.is_masked_out(p) {
            return Prepare::MaskedOut;
        }
        // Indirect rectangles (the title's tiled lighting, 256
        // indirect draws a frame, makes their corners from the vertex
        // number) are completed by the pipeline's geometry stage: the
        // arguments stay the title's, three vertices a rectangle. They
        // cannot be expanded on the CPU, which does not know their count.
        // shortcut: in a pipeline without that stage, a rectangle with no
        // per-vertex inputs is drawn as its first triangle (three vertices,
        // half of it), and one with vertex buffers is not drawn.
        let made_rects = !p.rects
            && kind == DRAW
            && self.topology == RECTANGLES
            && !p.inputs.iter().any(|e| !e.per_instance);
        if made_rects {
            once!("rectangles: indirect ones without vertex inputs drawn as their first triangle");
        }
        let matches_kind = match kind {
            DRAW | INDEXED => {
                (self.topology != RECTANGLES || made_rects || p.rects) && !p.compute && !p.mesh
            }
            MESH => !p.compute && p.mesh,
            DISPATCH => p.compute,
            _ => false,
        };
        if !matches_kind {
            why(&format!(
                "pipeline mismatch (compute {}, mesh {}, topology {})",
                p.compute, p.mesh, self.topology
            ));
            return Prepare::Dropped;
        }
        if kind == DISPATCH {
            self.note_hair_tables(p);
        }
        let len = u64::from(stride) * u64::from(max.max(1));
        // (Two answers at a time: each counted on itself, not lent.)
        let Some(args) = self.memo.find(arguments, len, Asker::Indirect).map(|copy| copy.shared()) else {
            why("arguments outside title buffers");
            return Prepare::Dropped;
        };
        let counter = match count {
            Some(at) => match self.memo.find(at, 4, Asker::Indirect).map(|copy| copy.shared()) {
                Some(s) => Some((s, at)),
                None => {
                    why("count outside title buffers");
                    return Prepare::Dropped;
                }
            },
            None => None,
        };
        let Some(signature) = matches!(kind, DRAW | INDEXED | DISPATCH | MESH)
            .then(|| host_signature(kind, stride))
            .flatten()
        else {
            why("no host signature");
            return Prepare::Dropped;
        };
        let offset = args.offset(arguments);
        // A dispatch by a program that takes the number of its first group,
        // which may have more groups than the host runs in one dimension:
        // in parts if its program's record can pass that
        // (`crate::indirect::bounded` says no), else as the title made it.
        let based = if kind == DISPATCH && max == 1 && count.is_none() {
            group_base(p)
        } else {
            None
        };
        let exempt = based
            .and(p.stages.first())
            .and_then(|stage| crate::indirect::bounded(stage.shader.hash.as_str()));
        // A program whose record's bound nothing read is executed in parts
        // too: at a render size of 2560x1440 (DLAA) some record passes what
        // the host runs in one dimension and its tiles stay black (issue
        // 666). If its record cannot be clamped it runs as the title made it.
        // Darner 8d561758 (untried844, port of Darner PR #704; GPL-3.0-or-later).
        // Only with `LARP_INDIRECT_UNREAD_PARTS=1` (off by default: `indirect::unread_parts`).
        let unread = matches!(exempt, Some(crate::indirect::Bound::Unread)) && crate::indirect::unread_parts();
        let exempt = exempt.filter(|_| !unread);
        let mut parts = based
            .filter(|_| exempt.is_none())
            .zip(host_signature(DISPATCH, crate::indirect::PART_BYTES as u32));
        let (bounded, at) = {
            args.refresh(list, arguments, len, Ask::sized(Who::Indirect, len));
            if let Some((s, at)) = &counter {
                s.refresh(list, *at, 4, Ask::sized(Who::Indirect, 4));
            }
            // The title's own record is executed where it is, in its host
            // copy: an indirect execution as the title made it. By the
            // title's ordering a record holds what its writer put there when
            // it is executed (its barrier to execute-indirect after the
            // write, passed through, or its wait for the writer's value: a
            // barrier at the start of the host list after it, `crate::list`
            // `cut`), and the title bounds nothing itself;
            // a clamp pass per such
            // record changed the counts of none. The list's budget does not
            // apply to it. Records executed in parts are clamped: a clamp
            // binds a compute pipeline of its own and copies clamped active
            // records into a place of a scratch buffer. So are mesh records
            // with `LARP_MESH_ONE_DIM` (off by default): (n, 0, 0), the
            // console's one-dimensional record, runs as (n, 1, 1)
            // (`crate::indirect::mesh_one_dim`); if the clamp cannot be
            // had, they are executed as made.
            let tried = parts.is_some();
            let split = if tried { crate::indirect::bound_split(list, (&args.buffer, offset)) } else { None };
            if split.is_none() && unread {
                parts = None;
            }
            let one_dim_tried = kind == MESH && crate::indirect::mesh_one_dim();
            let one_dim = if one_dim_tried {
                let count = counter.as_ref().map(|(s, at)| (&s.buffer, s.offset(*at)));
                let rewritten = crate::indirect::mesh_one_dim_into(list, (&args.buffer, offset), count, stride, max);
                if rewritten.is_none() && max != 0 {
                    once!(stride, max, "indirect mesh records: not rewritten one-dimensional (no clamp or scratch); executed as made");
                }
                rewritten
            } else {
                None
            };
            let unclamped = parts.is_none();
            let bounded = match (split, one_dim) {
                (Some(split), _) => Some(split),
                (None, Some(rewritten)) if unclamped => Some(rewritten),
                (None, _) if unclamped => Some((args.buffer.clone(), offset)),
                (None, _) => None,
            };
            let Some((bounded, at)) = bounded else {
                why("not bounded (no clamp, or arguments not 4-byte aligned)");
                return Prepare::Dropped;
            };
            #[cfg(feature = "diagnostics")]
            note_based(exempt, parts.is_some().then_some(p));
            // Diagnostics: whether a record executed as made by its count's
            // bound asks more than the host runs.
            #[cfg(feature = "diagnostics")]
            let checked = exempt.is_some() && {
                let tag = p.stages.first().and_then(|s| u32::from_str_radix(s.shader.hash.get(..8)?, 16).ok());
                crate::indirect::record_check(list, (&bounded, at), tag.unwrap_or(u32::MAX))
            };
            #[cfg(not(feature = "diagnostics"))]
            let checked = false;
            // (A clamp or a check bound its own compute pipeline and root.)
            if tried || one_dim_tried || checked {
                self.host_pipeline = 0;
                self.host_roots[1] = 0;
            }
            // Where the record is in what the execution reads: in the
            // scratch buffer, or in the host copy itself.
            (bounded, at)
        };
        let after_dof = if kind != DISPATCH && crate::dlss::rr::color_guides::wanted() {
            let res = crate::dlss::rr::color_guides::before_draw(list, &self.targets, self.depth, p);
            if res.clobbered_compute {
                self.host_heaps = [0; 2];
                self.host_roots = [0; 2];
                self.host_pipeline = 0;
            }
            res.after_dof
        } else {
            false
        };
        let prepared = match kind {
            DRAW | INDEXED => self.prepare(list, kind == INDEXED),
            MESH => self.prepare_for(list, false, true),
            DISPATCH => {
                if self.bind(list, p, true) {
                    Prepare::Ready
                } else {
                    Prepare::Dropped
                }
            }
            _ => Prepare::Dropped,
        };
        match prepared {
            Prepare::Ready => {}
            Prepare::MaskedOut => return Prepare::MaskedOut,
            Prepare::Dropped => {
                why("prepare failed");
                return Prepare::Dropped;
            }
        }
        #[cfg(feature = "diagnostics")]
        list.note_op(|| {
            self.op_text(format!("indirect kind {kind} max {max} at {arguments:#x}"), kind == DISPATCH)
        });
        #[cfg(not(feature = "diagnostics"))]
        list.note_program(|| self.program_text("indirect"));
        #[cfg(feature = "diagnostics")]
        self.draw_bytes(
            list,
            Some(crate::capture::ByteView {
                label: "indirect arguments".to_owned(),
                address: arguments,
                len,
                note: format!("kind {kind}, {max} record(s) of {stride} bytes, as the execution reads them"),
                host: if parts.is_some() {
                    Err("clamped into the scratch buffer in parts: not read".to_owned())
                } else {
                    Ok((bounded.clone(), at, format!("copy {} {}", args.id(), args.placement()), len))
                },
            }),
        );
        #[cfg(feature = "diagnostics")]
        let cells = if kind == DISPATCH { None } else { self.cells_before(list) };
        #[cfg(feature = "diagnostics")]
        let recorded = self.record_before(list, kind == DISPATCH, || {
            format!("indirect kind {kind} max {max} stride {stride} at {arguments:#x}{}", if parts.is_some() { " in parts" } else { "" })
        });
        // SAFETY: an open list with everything set; the scratch buffer and
        // host copies are kept alive by the list, and the signature is cached.
        unsafe {
            if let Some(((param, dword), signature)) = &parts {
                for part in 0..crate::indirect::split() {
                    list.list.SetComputeRoot32BitConstant(*param, part * crate::indirect::PART, *dword);
                    let at = at + u64::from(part) * crate::indirect::PART_BYTES;
                    list.list.ExecuteIndirect(signature, 1, &bounded, at, None, 0);
                }
                list.list.SetComputeRoot32BitConstant(*param, 0, *dword);
                self.sent.forget(true, *param);
            } else {
                list.list.ExecuteIndirect(
                    &signature,
                    max,
                    &bounded,
                    at,
                    counter.as_ref().map(|(s, _)| &s.buffer),
                    counter.as_ref().map_or(0, |(s, at)| s.offset(*at)),
                )
            }
        };
        if after_dof {
            crate::dlss::rr::color_guides::after_dof_draw(list, &self.targets);
        }
        if kind == DISPATCH {
            order_after(list, p);
        }
        #[cfg(feature = "diagnostics")]
        crate::passrec::after(list, recorded);
        #[cfg(feature = "diagnostics")]
        self.cells_after(list, cells);
        #[cfg(feature = "diagnostics")]
        self.note_views(list, kind == DISPATCH, Some(if parts.is_some() { None } else { Some((arguments, len)) }));
        if kind == DISPATCH {
            if max != 0 && crate::dlss::rr::asked() {
                if max == 1
                    && count.is_none()
                    && p.stages.first().is_some_and(|stage| matches!(stage.shader.hash.as_str(), "7168dd781ca7efb9" | "fd8393c7f4e0e3da"))
                {
                    self.record_reflection_camera();
                    self.note_reflection_rays(p);
                }
                if crate::dlss::rr::water::requested()
                    && p.stages.first().is_some_and(|stage| matches!(stage.shader.hash.as_str(), "11276d0c8bbe180a" | "049459e0c78e0d50"))
                {
                    self.note_water();
                }
                if crate::dlss::rr::water::requested()
                    && p.stages.first().is_some_and(|stage| stage.shader.hash == "441c0b3940ddfa2d")
                {
                    self.note_water_owner();
                }
                if crate::dlss::rr::glass::requested()
                    && p.stages.first().is_some_and(|stage| stage.shader.hash == "1069ceb574bc92ca")
                {
                    self.note_glass();
                }
                if max == 1
                    && count.is_none()
                    && crate::dlss::rr::hit::requested()
                    && p.stages.first().is_some_and(|stage| stage.shader.hash == "63381c3250b287fa")
                    && let [Root::Table(scene), Root::Table(reflections), ..] = self.roots_ref(true).as_slice()
                    && let Some(View::Shader(depth, _)) = crate::descriptor::view(scene + 752 * 4)
                    && let Some(View::Shader(hit, _)) = crate::descriptor::view(reflections + 16 * 4)
                    && let Some(View::Shader(owners, _)) = crate::descriptor::view(reflections + 32 * 4)
                    && let Some(View::Constant(address, 480)) = crate::descriptor::view(reflections + 88 * 4)
                {
                    let mut bytes = [0; 480];
                    if crate::host::read_into(address as *const u8, &mut bytes) {
                        crate::dlss::rr::hit::note(list, hit, owners, depth, None, &bytes);
                    }
                }
                self.reflection_energy_after(list, p);
            }
            list.draw_counts.dispatched();
        } else {
            list.draw_counts.drew();
        }
        Prepare::Ready
    }
}

/// After a dispatch of `p`: the wait of the layer's own its program has, if
/// any ([`crate::barriers::Wait::after_dispatch`]: the window cull's).
fn order_after(list: &HostList, p: &crate::pipeline::host::HostPipeline) {
    let Some(stage) = p.stages.first() else { return };
    if let Some(wait) = crate::barriers::Wait::after_dispatch(&stage.shader.hash) {
        crate::barriers::wait(list, wait);
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(|| tracing::info!("window cull: dispatched; its writes ordered before later work"));
    }
}

/// The thread groups that hold `threads` threads in each dimension of a
/// compute pipeline's program: each count divided by the console program's
/// group size, rounded up. The host starts every lane of the last group.
fn groups_of(p: &HostPipeline, threads: [u32; 3]) -> [u32; 3] {
    let Some(stage) = p.stages.first() else {
        return threads;
    };
    let Some(group) = stage.translated().threads.filter(|g| !g.contains(&0)) else {
        once!(
            pipeline = %p.name,
            "dispatch: counted in threads, of a program without a thread-group size; the counts are dispatched as \
             groups"
        );
        return threads;
    };
    std::array::from_fn(|d| threads[d].div_ceil(group[d]))
}

/// Diagnostics: indirect dispatches of programs with a group base executed
/// as made, by [`crate::indirect::Bound`], and those split, by program.
#[cfg(feature = "diagnostics")]
static BASED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
#[cfg(feature = "diagnostics")]
static SPLIT_BY: std::sync::Mutex<Option<std::collections::HashMap<String, u64>>> = std::sync::Mutex::new(None);

/// Diagnostics: an indirect dispatch of a program with a group base,
/// executed as made by its count's bound (`exempt`), or split (`split`,
/// its pipeline).
#[cfg(feature = "diagnostics")]
fn note_based(exempt: Option<crate::indirect::Bound>, split: Option<&crate::pipeline::host::HostPipeline>) {
    if let Some(b) = exempt {
        BASED[b as usize].fetch_add(1, Ordering::Relaxed);
    }
    if let Some(p) = split {
        let hash = p.stages.first().map_or("?", |s| s.shader.hash.as_str());
        let mut by = SPLIT_BY.lock().unwrap_or_else(|e| e.into_inner());
        let by = by.get_or_insert_with(Default::default);
        match by.get_mut(hash) {
            Some(n) => *n += 1,
            None => {
                by.insert(hash.to_owned(), 1);
            }
        }
    }
}

/// The split lines (diagnostics): indirect dispatches of programs with a
/// group base, executed as made or in parts, and the check of those
/// executed as made, per frame.
#[cfg(feature = "diagnostics")]
fn split_report(frames: f64) {
    let [cpu, writer, screen, unread] = [0, 1, 2, 3].map(|i| BASED[i].swap(0, Ordering::Relaxed) as f64 / frames);
    let mut by: Vec<(String, u64)> =
        SPLIT_BY.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default().into_iter().collect();
    by.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let split = by.iter().map(|(_, n)| *n).sum::<u64>() as f64 / frames;
    let most: Vec<String> = by.iter().take(16).map(|(h, n)| format!("{h} {:.1}", *n as f64 / frames)).collect();
    tracing::debug!(
        "  indirect dispatches of programs that take their first group's number, per frame: {:.1} executed as the \
         title made them ({cpu:.1} bounded by the CPU's caps, {writer:.1} by their writer's groups, {screen:.1} by \
         the screen's tiles, {unread:.1} with no bound read and nothing read that passes the limit); {split:.1} \
         executed in two parts through our clamp pass ({} programs), by program, most first: {}",
        cpu + writer + screen + unread,
        by.len(),
        most.join(", "),
    );
    let asked = &crate::indirect::EXEMPT_ASKED;
    let [over, largest, tag] = [0, 1, 2].map(|i| asked[i].swap(0, Ordering::Relaxed));
    tracing::debug!(
        "  indirect records executed as made that asked more than 65,535 groups in a dimension (must be 0; a \
         program that does belongs in indirect.rs OVER): {:.1} per frame; the most groups in x one asked: \
         {largest}; a program one of them was of: {}",
        over as f64 / frames,
        if over == 0 { "none".to_owned() } else { format!("{tag:08x}") },
    );
}

/// Where a compute pipeline's program takes the number of its first thread
/// group (`larp_shader::emit::USER_GROUP_BASE`): the root parameter of
/// its user data and the dword in it.
fn group_base(p: &crate::pipeline::host::HostPipeline) -> Option<(u32, u32)> {
    let stage = p.stages.first().filter(|_| p.compute)?;
    let (param, _) = stage.user_data?;
    let base = RootType::Other(larp_shader::emit::USER_GROUP_BASE);
    let word = stage.translated().host.user_data.iter().find(|u| u.root == base)?;
    Some((param, word.index))
}

/// The host command signature for one argument of `kind` with records
/// `stride` bytes apart (no root arguments, so no root signature), made
/// once.
fn host_signature(kind: u32, stride: u32) -> Option<ID3D12CommandSignature> {
    type Made = Vec<((u32, u32), ID3D12CommandSignature)>;
    // Each thread keeps the ones it asked for: the lock is taken at a
    // thread's first ask of a kind only.
    thread_local! {
        static MINE: std::cell::RefCell<Made> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mine = MINE.with_borrow(|m| {
        m.iter()
            .find(|(k, _)| *k == (kind, stride))
            .map(|(_, s)| s.clone())
    });
    if mine.is_some() {
        return mine;
    }
    let signature = host_signature_made(kind, stride)?;
    MINE.with_borrow_mut(|m| m.push(((kind, stride), signature.clone())));
    Some(signature)
}

/// [`host_signature`], from the signatures every thread shares.
fn host_signature_made(kind: u32, stride: u32) -> Option<ID3D12CommandSignature> {
    static MADE: std::sync::Mutex<Vec<((u32, u32), ID3D12CommandSignature)>> =
        std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, s)) = made.iter().find(|(k, _)| *k == (kind, stride)) {
        return Some(s.clone());
    }
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind as i32),
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: a description of one argument; no root arguments.
    let result = unsafe {
        crate::host::host()?.device.CreateCommandSignature(
            &desc,
            None::<&ID3D12RootSignature>,
            &mut signature,
        )
    };
    if let Err(e) = result {
        once!(error = %e, kind, stride, "host command signature: refused");
        return None;
    }
    let signature = signature?;
    #[cfg(feature = "diagnostics")]
    crate::passes::signature(&signature, kind);
    made.push(((kind, stride), signature.clone()));
    Some(signature)
}

/// For the table at `table`, the entries among the shader's half places
/// there (`halves`, their dwords, `HostShader::half_views`) whose view has
/// an unsigned twin (`crate::halves::twin`): (entry, view, twin). Each half
/// place's view is counted by its format (`crate::halves::looked`).
fn half_twins(
    heap: &crate::descriptor::Heap,
    live: &crate::descriptor::stage::Live,
    table: u64,
    halves: &[u32],
) -> Vec<(u32, View, View)> {
    let mut twins = Vec::new();
    for &dword in halves {
        let k = dword / 8;
        let handle = table + u64::from(k) * 32;
        // (An entry past the heap's end has no record: the list names the null slot.)
        let view = if heap.index(handle).is_none() {
            None
        } else if let Some(r) = crate::descriptor::staged_record(handle)
            && let Some(taken) = crate::descriptor::stage::find(&r, live)
        {
            Some(taken.view().clone())
        } else {
            crate::descriptor::view(handle)
        };
        if let Some(twin) = crate::halves::looked(view.as_ref())
            && let Some(view) = view
            && !twins.iter().any(|w: &(u32, View, View)| w.0 == k)
        {
            twins.push((k, view, twin));
        }
    }
    twins
}

/// The kind a list's entry is made readable as: its class in the table's
/// layout ([`Built::entries`]).
fn entry_kind(entry: u32) -> ResourceType {
    match entry >> crate::tablefill::CLASS_SHIFT & 3 {
        crate::tablefill::SRV => ResourceType::Srv,
        crate::tablefill::UAV => ResourceType::Uav,
        _ => ResourceType::Cbv,
    }
}

/// The word of the table entry at `handle`, made readable as `kind`, if its
/// record carries bytes of the fed heap
/// (`crate::descriptor::stage::carried_bytes`): their place in the heap view
/// (`larp_shader::emit::BYTES_IN_HEAP`), and the list's read of them noted,
/// as for a table's constants ([`table_constants`]): they are complete
/// before the list is closed, and its submission goes behind their copies.
/// No view is made and nothing is held; the word stands while the list does.
/// None for any other record, and for bytes the heap view does not show on
/// 16 bytes, or on 4 at an SRV entry (or with no heap view): that entry is a
/// view like any other.
fn bytes_word(
    list: &HostList,
    host: &crate::descriptor::host::HostHeap,
    handle: u64,
    kind: ResourceType,
) -> Option<u32> {
    let r = crate::descriptor::staged_record(handle)?;
    let (at, len) = crate::descriptor::stage::carried_bytes(&r)?;
    // Translated shaders read the place of a heap word's bytes at raw SRVs only.
    let named = if kind == ResourceType::Srv { host.heap_bytes(at, len)? } else { host.heap_view(at, len)? };
    let copy = crate::heapfeed::copy_holding(at, u64::from(len))?;
    copy.refresh(list, at, u64::from(len), Ask::sized(Who::TableSrv, u64::from(len)));
    Some(larp_shader::emit::BYTES_IN_HEAP | named)
}

/// A list's entry (its index and class) with what a walk found: what its
/// word is ([`Own`]), whether its work is owed again ([`OWED`]) and how long
/// the work done stands ([`Lasts`]).
fn walked(entry: u32, found: &Entry) -> u32 {
    entry & !(3 << OWN_SHIFT | OWED | 3 << LASTS_SHIFT)
        | (found.own as u32) << OWN_SHIFT
        | if found.owed { OWED } else { 0 }
        | (found.lasts as u32) << LASTS_SHIFT
}

impl Built {
    /// Sets `owed` and `owing` by the entries that are [`OWED`].
    fn owe(&mut self) {
        self.owing.clear();
        self.owing.resize(self.words.len().div_ceil(64), 0);
        self.owed = 0;
        for &e in &self.entries {
            if e & OWED != 0 {
                let k = (e & crate::tablefill::INDEX) as usize;
                self.owing[k / 64] |= 1 << (k % 64);
                self.owed += 1;
            }
        }
    }

    /// Whether the entry at slot `k` of the table is owed.
    fn owes(&self, k: u32) -> bool {
        self.owing.get(k as usize / 64).is_some_and(|w| w & 1 << (k % 64) != 0)
    }
}

/// How long the work of `readable`'s answer stands; with none, it is owed
/// at every read.
fn lasts_of(steady: Option<Steady>) -> Lasts {
    steady.map_or(Lasts::Counts, Steady::lasts)
}

/// What a depth view does with its texture: `DEPTH_READ` if the view
/// writes no plane the format has (the title's read-only flags, with
/// which the host view is made), else `DEPTH_WRITE`
/// (`State::targets_used` notes each).
fn depth_state(texture: &ID3D12Resource, desc: Option<&D3D12_DEPTH_STENCIL_VIEW_DESC>) -> u32 {
    // D16_UNORM and D32_FLOAT: depth formats without a stencil plane.
    const ONE_PLANE: [i32; 2] = [55, 40];
    let Some(desc) = desc else {
        return DEPTH_WRITE;
    };
    let format = if desc.Format.0 == 0 {
        // SAFETY: a live texture; a view without a format has its own.
        unsafe { texture.GetDesc() }.Format.0
    } else {
        desc.Format.0
    };
    let mut needed = D3D12_DSV_FLAG_READ_ONLY_DEPTH.0;
    if !ONE_PLANE.contains(&format) {
        needed |= D3D12_DSV_FLAG_READ_ONLY_STENCIL.0;
    }
    if desc.Flags.0 & needed == needed {
        DEPTH_READ
    } else {
        DEPTH_WRITE
    }
}

/// `staged`: the staged view the list took for `view`. What its making
/// resolved is used in place of resolving the view again: a buffer view's
/// copy (`crate::descriptor::stage`'s `Answer`), and what a use of a texture
/// view finds it to be (`crate::descriptor::host::TextureUse`: the view a
/// placed one stands for, the host copy, a cast, an alias). What is left
/// here is the list's and the command's: the note of the use, an alias's
/// copy, the cast's read or write, the twin's hold. Returns what a later use
/// of the view in the same list needs ([`Steady`]); none: all of this again.
///
/// A buffer view's copy whose card buffer is the layer's
/// (`Shadow::only_held`: the fed heap, pieces, memory the GPU owns, a
/// buffer object's copy) needs of the list only that it hold the copy
/// (`Shadow::owned_use`), so the answer stands while the list does; of a
/// buffer object's copy, until a write lock on an object opens (the use
/// under an open lock is noted, `crate::bufobj::opened`). Any other copy
/// gets its refresh step, which stands until the list's refreshes are
/// emptied. Shaders' writes through a copy whose writes do not stay are
/// declared at every use.
fn readable(
    list: &HostList,
    kind: ResourceType,
    view: &View,
    staged: Option<&crate::descriptor::stage::Taken>,
) -> Option<Steady> {
    #[cfg(feature = "diagnostics")]
    use crate::descriptor::host::drawstat;
    #[cfg(feature = "diagnostics")]
    let _timed = drawstat::span(drawstat::READABLE, drawstat::READABLE_T);
    #[cfg(feature = "diagnostics")]
    crate::texevents::picked(view);
    #[cfg(feature = "diagnostics")]
    if let View::Shader(resource, _) = view
        && crate::descriptor::host::is_texture_view(view)
    {
        crate::texevents::drawn_object(*resource as crate::object::This);
    }
    // Diagnostics: what the ask found.
    #[cfg(feature = "diagnostics")]
    let mut found = drawstat::OTHER;
    const UNORDERED_ACCESS: u32 = 0x8;
    // A view of nothing: nothing to make readable, now or later.
    if crate::descriptor::stage::of_nothing(view) {
        #[cfg(feature = "diagnostics")]
        drawstat::add(found, 1);
        return Some(Steady::Any);
    }
    let mut steady = None;
    // A texture view's resolution, kept by its staged view.
    let kept = staged.and_then(crate::descriptor::stage::Taken::texture);
    #[cfg(feature = "diagnostics")]
    if let Some(kept) = kept {
        use crate::descriptor::host::texture_check;
        drawstat::add(drawstat::TEXTURE_KEPT, 1);
        texture_check::compare(view, kept);
    }
    let fresh_placed;
    let placed = match kept {
        Some(kept) => kept.placed.as_ref(),
        None => {
            fresh_placed = crate::descriptor::host::placed_texture(view);
            fresh_placed.as_ref()
        }
    };
    let view = placed.unwrap_or(view);
    // Buffer views read title memory: their range is copied at submission;
    // what shaders write through unordered access goes back to it after.
    let fresh;
    let answer = staged.and_then(crate::descriptor::stage::Taken::answer);
    let of_buffer = answer.is_some();
    let copy = match answer {
        Some((resolved, _stamp, _range)) => {
            #[cfg(feature = "diagnostics")]
            {
                drawstat::add(drawstat::RESOLVED_STAGED, 1);
                let (shadow, address, len) = resolved;
                let now = crate::descriptor::host::buffer_copy(view);
                resolved_check::compare(
                    Asker::TableView.words(),
                    "the staged view",
                    address,
                    len,
                    _stamp,
                    Some(_range),
                    Some((shadow, address, len)),
                    now.as_ref().map(|(s, a, l)| (&**s, *a, *l)),
                );
            }
            resolved.0.used_again();
            Some(resolved)
        }
        // A view of a texture has no buffer copy.
        None if kept.is_some() => None,
        None => {
            #[cfg(feature = "diagnostics")]
            if crate::descriptor::host::buffer_range(view).is_some_and(|r| r.1 > 0) {
                drawstat::add(drawstat::FINDS + Asker::TableView as usize, 1);
            }
            fresh = crate::descriptor::host::buffer_copy(view);
            fresh.as_ref().map(|(copy, address, len)| (&**copy, *address, *len))
        }
    };
    if let Some((shadow, address, len)) = copy {
        let who = match kind {
            ResourceType::Srv => Who::TableSrv,
            ResourceType::Uav => Who::TableUav,
            ResourceType::Cbv => Who::TableCbv,
            _ => Who::TableOther,
        };
        // Shaders' writes through it stay in the buffer, with nothing to
        // declare: the fed heap. Through any other copy they are declared at
        // every use.
        let declared = kind == ResourceType::Uav && !shadow.writes_stay();
        if shadow.only_held() {
            let _first = shadow.owned_use(list, address, len, Ask::sized(who, len));
            steady = match (shadow.uploaded(), declared) {
                (_, true) => None,
                (true, false) => Some(Steady::Object),
                (false, false) => Some(Steady::Held { writes: shadow.writes_stay() }),
            };
            #[cfg(feature = "diagnostics")]
            {
                found = drawstat::BUFFER_OWNED;
                drawstat::add(if _first { drawstat::OWNED_FIRST } else { drawstat::OWNED_AGAIN }, 1);
                drawstat::add(drawstat::OWNED_OBJECT, u64::from(matches!(steady, Some(Steady::Object))));
            }
        } else {
            shadow.refresh(list, address, len, Ask::sized(who, len));
            if !declared {
                steady = Some(Steady::Read);
            }
            #[cfg(feature = "diagnostics")]
            {
                found = drawstat::BUFFER_REFRESH;
                drawstat::add(drawstat::REFRESHES, 1);
            }
        }
        #[cfg(feature = "diagnostics")]
        drawstat::add(drawstat::UNORDERED_DECLARED, u64::from(declared));
        if kind == ResourceType::Uav {
            // A shader that cannot store to buffers leaves the range as
            // the title has it: nothing to find afterwards.
            if STORES.get() {
                shadow.gpu_writes(list, address, len);
            } else {
                #[cfg(feature = "diagnostics")]
                {
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOut, 1);
                    crate::copystat::add(crate::copystat::C::GpuWritesLeftOutBytes, len);
                }
            }
        }
    }
    // A staged view with a buffer's copy is a view of no texture: no texture side to look its
    // resource up for, which the uses below begin with.
    // Ported from larp-more-better PR #516 (8f4dde80) by xueyinsama, GPL-3.0-or-later.
    if of_buffer {
        #[cfg(feature = "diagnostics")]
        {
            debug_assert!(kept.is_none(), "a staged view of a buffer and of a texture");
            drawstat::add(found, 1);
        }
        return steady;
    }
    #[cfg(feature = "diagnostics")]
    if found == drawstat::OTHER && view.is_buffer() {
        found = drawstat::BUFFER_NONE;
    }
    // A texture view's host side, asked by the uses below that read it
    // (`crate::descriptor::host::TextureSide`) unless it was kept.
    let mut asked = None;
    match (view, kind) {
        (View::Shader(resource, _), ResourceType::Srv) => {
            #[cfg(feature = "diagnostics")]
            if found == drawstat::OTHER {
                found = drawstat::TEXTURE;
            }
            let this = *resource as This;
            // Its host side: whether it is a view the title placed in
            // another format that is a view of the texture the host writes
            // there (`crate::formatviews`), its host copy, and an alias.
            let side = match kept {
                Some(kept) => &kept.side,
                None => &*asked.insert(crate::descriptor::host::TextureSide::of(view, placed.is_some())),
            };
            #[cfg(feature = "diagnostics")]
            drawstat::add(drawstat::TEXTURE_RESOLVED, u64::from(side.copy.is_some()));
            // A view the title placed, in another format, in the memory of
            // a texture the host writes: that texture's texels, copied on
            // the host (title memory does not have them).
            let alias = side.alias.map(|source| source as This);
            let aliased = alias.is_some_and(|source| crate::texture::alias(list, this, source));
            // Diagnostics: a use of a texture the title fills.
            #[cfg(feature = "diagnostics")]
            if !aliased
                && let Some(copy) = &side.copy
                && copy.title_written()
            {
                crate::texture::used(this);
            }
            #[cfg(not(feature = "diagnostics"))]
            let _ = aliased;
            if let Some(copy) = &side.copy {
                // Read through a view in another format by a command that
                // also writes it (`CS_ScreenProbes_PrefilterRadianceMips`):
                // the command's use of it is the write, as the console
                // reads the memory as it is.
                let written_here = side.cast && CAST_USE.with_borrow_mut(|c| c.read(*resource));
                if !written_here {
                    const SHADER_READ: u32 = 0x40 | 0x80;
                    list.uses(this, copy, SHADER_READ);
                }
                // Read again in the list, the note stands until a texture
                // of the list is written: but a view placed by the title,
                // an alias's copy, and a depth texture (a draw between may
                // write it) are asked at every use.
                const DEPTH_STENCIL: u32 = 0x2;
                if placed.is_none() && alias.is_none() && copy.flags() & DEPTH_STENCIL == 0 {
                    steady = Some(Steady::Texture);
                }
            }
            #[cfg(feature = "diagnostics")]
            if let Some(copy) = &side.copy {
                // SAFETY: a live resource.
                let d = unsafe { copy.texture.GetDesc() };
                crate::skinstat::read(*resource as usize, &d);
                if d.Flags.0 & 7 == 0 {
                    tracing::trace!(
                        resource = format_args!("{resource:#x}"),
                        ?d,
                        "texture read: a shader reads a texture the title fills"
                    );
                }
            }
        }
        (View::Unordered(resource, _, _), ResourceType::Uav) => {
            #[cfg(feature = "diagnostics")]
            if found == drawstat::OTHER {
                found = drawstat::TEXTURE_UNORDERED;
            }
            #[cfg(feature = "diagnostics")]
            crate::capture::note_target(*resource as This);
            // Its host side: its host copy and a depth texture's twin.
            let side = match kept {
                Some(kept) => &kept.side,
                None => &*asked.insert(crate::descriptor::host::TextureSide::of(view, placed.is_some())),
            };
            #[cfg(feature = "diagnostics")]
            if let Some(copy) = &side.copy {
                drawstat::add(drawstat::TEXTURE_RESOLVED, 1);
                // SAFETY: a live resource.
                let d = unsafe { copy.texture.GetDesc() };
                crate::skinstat::written(*resource as usize, &d);
            }
            if let Some(copy) = &side.copy {
                list.uses(*resource as This, copy, UNORDERED_ACCESS);
                match &side.twin {
                    // Unordered access to a depth texture is its colour
                    // twin's, which holds what the texture does from the
                    // title's barrier into that layout on
                    // (`HostList::twin_in`).
                    Some(twin) => list.holds_twin(twin),
                    None => CAST_USE.with_borrow_mut(|c| c.wrote(*resource)),
                }
            }
        }
        _ => {}
    }
    #[cfg(feature = "diagnostics")]
    drawstat::add(found, 1);
    steady
}

/// A view in a few words (diagnostics builds).
#[cfg(feature = "diagnostics")]
fn describe(view: Option<&View>) -> String {
    let texture = |r: This| {
        crate::resource::host_made(r).map(|t| {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            format!("{}x{} f{} flags {:#x} of {r:?}", d.Width, d.Height, d.Format.0, d.Flags.0)
        })
    };
    match view {
        None => "no view".into(),
        // A ray-tracing structure (dimension 11): its location.
        Some(View::Shader(0, Some(d))) if d[1] == 11 => {
            format!("structure at {:#x}", u64::from(d[4]) | u64::from(d[5]) << 32)
        }
        Some(v @ View::Shader(r, _)) => texture(*r as This)
            .unwrap_or_else(|| format!("buffer {:?}", crate::descriptor::host::buffer_range(v))),
        Some(v @ View::Unordered(r, ..)) => match texture(*r as This) {
            Some(t) => format!("uav texture {t}"),
            None => format!(
                "uav resource {r:#x} buffer {:?}",
                crate::descriptor::host::buffer_range(v)
            ),
        },
        Some(View::Placed(u, r, d)) => format!(
            "placed uav={u} dim {} {}x{} f{} layout {:#x} at {:#x}",
            r[0],
            u64::from(r[4]) | u64::from(r[5]) << 32,
            r[6],
            r[8],
            r[11],
            u64::from(d[10]) | u64::from(d[11]) << 32
        ),
        // The first four values, as a colour rectangle's constants are. (Not
        // out of the card's memory: some 5,000 texts a frame ask.)
        Some(View::Constant(address, size))
            if *size >= 16
                && !crate::heapsplit::holds(*address, 16)
                && crate::texture::committed(*address as *const u8, 16) =>
        {
            // Read through the kernel, not in place.
            let mut bytes = [0u8; 16];
            crate::host::read_into(*address as *const u8, &mut bytes);
            let v: [f32; 4] = std::array::from_fn(|i| {
                f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap_or_default())
            });
            format!("Constant({address:#x}, {size}) {v:?}")
        }
        Some(v) => format!("{v:?}").chars().take(60).collect(),
    }
}

/// The console's own primitive topologies.
const TRIANGLE_FAN: u32 = 6;
const RECTANGLES: u32 = 17;
const LINE_LOOP: u32 = 18;
const QUADS: u32 = 19;
const QUAD_STRIP: u32 = 20;

/// What one draw or dispatch does with textures it may also read through
/// a view in another format ([`CAST_USE`]).
struct CastUse {
    written: Vec<usize>,
    /// Diagnostics: those read through such a view, and whether one is
    /// both (counted, `crate::formatviews::both_ways`).
    #[cfg(feature = "diagnostics")]
    read: Vec<usize>,
    #[cfg(feature = "diagnostics")]
    both: bool,
}

impl CastUse {
    fn clear(&mut self) {
        self.written.clear();
        #[cfg(feature = "diagnostics")]
        {
            self.read.clear();
            self.both = false;
        }
    }

    /// The command reads `texture` through a view in another format:
    /// whether it moved it to unordered access already.
    fn read(&mut self, texture: usize) -> bool {
        let written = self.written.contains(&texture);
        #[cfg(feature = "diagnostics")]
        {
            self.read.push(texture);
            self.both |= written;
        }
        written
    }

    /// The command moves `texture` to unordered access.
    fn wrote(&mut self, texture: usize) {
        self.written.push(texture);
        #[cfg(feature = "diagnostics")]
        if !self.read.is_empty() && self.read.contains(&texture) {
            self.both = true;
        }
    }
}

/// Fixed-function state, straight onto the host list.
pub(crate) fn viewports(list: &HostList, viewports: &[D3D12_VIEWPORT]) {
    // SAFETY: an open list.
    unsafe { list.list.RSSetViewports(viewports) };
}

pub(crate) fn scissors(list: &HostList, rects: &[RECT]) {
    // SAFETY: an open list.
    unsafe { list.list.RSSetScissorRects(rects) };
}

pub(crate) fn blend_factor(list: &HostList, factor: Option<&[f32; 4]>) {
    // SAFETY: an open list.
    unsafe { list.list.OMSetBlendFactor(factor) };
}

pub(crate) fn stencil_ref(list: &HostList, reference: u32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("STENCIL REF {reference:#x}")
    });
    // SAFETY: an open list.
    unsafe { list.list.OMSetStencilRef(reference) };
}

pub(crate) fn depth_bounds(list: &HostList, min: f32, max: f32) {
    #[cfg(feature = "diagnostics")]
    crate::capture::op(std::ptr::from_ref(list) as usize, || {
        format!("DEPTH BOUNDS {min}..{max}")
    });
    if crate::host::host().is_some_and(|h| h.depth_bounds()) {
        // SAFETY: an open list7 (inherits ID3D12GraphicsCommandList1) on a device that supports depth bounds.
        unsafe { list.list7.OMSetDepthBounds(min, max) };
    }
}

fn emit_topology(list: &HostList, topology: u32) {
    let host = match topology {
        RECTANGLES => 4,
        TRIANGLE_FAN | LINE_LOOP | QUADS | QUAD_STRIP => {
            once!(topology, "topology: a console topology is drawn as a triangle list");
            4
        }
        t => t,
    };
    // SAFETY: an open list.
    unsafe {
        list.list
            .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(host as i32))
    };
}

fn f32_array_eq<const N: usize>(a: &[f32; N], b: &[f32; N]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn viewports_eq(a: &[D3D12_VIEWPORT], b: &[D3D12_VIEWPORT]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.TopLeftX.to_bits() == y.TopLeftX.to_bits()
                && x.TopLeftY.to_bits() == y.TopLeftY.to_bits()
                && x.Width.to_bits() == y.Width.to_bits()
                && x.Height.to_bits() == y.Height.to_bits()
                && x.MinDepth.to_bits() == y.MinDepth.to_bits()
                && x.MaxDepth.to_bits() == y.MaxDepth.to_bits()
        })
}

fn rects_eq(a: &[RECT], b: &[RECT]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.left == y.left && x.top == y.top && x.right == y.right && x.bottom == y.bottom)
}

#[cfg(test)]
mod fixed_state_tests {
    use super::*;

    #[test]
    fn f32_array_eq_is_bitwise_exact() {
        assert!(f32_array_eq(&[0.0, 1.0, -0.0, 2.5], &[0.0, 1.0, -0.0, 2.5]));
        assert!(!f32_array_eq(&[0.0, 1.0], &[-0.0, 1.0]));
        assert!(f32_array_eq(&[f32::NAN], &[f32::NAN]));
    }

    #[test]
    fn viewports_eq_checks_length_and_all_fields() {
        let vp = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 3840.0,
            Height: 2160.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        assert!(viewports_eq(&[vp], &[vp]));
        assert!(!viewports_eq(&[vp], &[vp, vp]));
        let mut neg_zero = vp;
        neg_zero.TopLeftX = -0.0;
        assert!(!viewports_eq(&[vp], &[neg_zero]));
        let mut diff_depth = vp;
        diff_depth.MaxDepth = 0.5;
        assert!(!viewports_eq(&[vp], &[diff_depth]));
    }

    #[test]
    fn empty_viewport_and_scissor_updates_are_never_suppressed() {
        let mut state = State::default();
        let vp = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 1920.0,
            Height: 1080.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let rect = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };

        // Empty cache + empty update must always emit (not suppressed).
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_scissors(&[]));
        assert!(state.cache_scissors(&[]));

        // Non-empty update emits once, then deduplicates.
        assert!(state.cache_viewports(&[vp]));
        assert!(!state.cache_viewports(&[vp]));
        assert!(state.cache_scissors(&[rect]));
        assert!(!state.cache_scissors(&[rect]));

        // Bitwise difference (-0.0 vs +0.0) must emit.
        let mut neg_vp = vp;
        neg_vp.TopLeftX = -0.0;
        assert!(state.cache_viewports(&[neg_vp]));
        assert!(!state.cache_viewports(&[neg_vp]));

        // Explicit empty update after non-empty must emit, clear cache, and let next non-empty emit.
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_viewports(&[]));
        assert!(state.cache_viewports(&[vp]));

        assert!(state.cache_scissors(&[]));
        assert!(state.cache_scissors(&[]));
        assert!(state.cache_scissors(&[rect]));
    }

    #[test]
    fn pipeline_switch_and_clear_preserve_and_reset_cached_fixed_state() {
        let mut state = State::default();
        let vp = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 2560.0,
            Height: 1440.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let rect = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let blend = [1.0, 0.5, 0.25, 1.0];

        assert!(state.cache_topology(4));
        assert!(state.cache_viewports(&[vp]));
        assert!(state.cache_scissors(&[rect]));
        assert!(state.cache_blend_factor(Some(&blend)));
        assert!(state.cache_stencil_ref(0x7F));
        assert!(state.cache_depth_bounds(0.1, 0.9));

        // Pipeline switch keeps fixed-function cache intact for subsequent deduplication.
        state.set_pipeline(0xDEAD_BEEF as crate::object::This);
        assert!(!state.cache_topology(4));
        assert!(!state.cache_viewports(&[vp]));
        assert!(!state.cache_scissors(&[rect]));
        assert!(!state.cache_blend_factor(Some(&blend)));
        assert!(!state.cache_stencil_ref(0x7F));
        assert!(!state.cache_depth_bounds(0.1, 0.9));

        // State::clear() (on list reset) invalidates every fixed-function cache entry.
        state.clear();
        assert!(state.cache_topology(4));
        assert!(state.cache_viewports(&[vp]));
        assert!(state.cache_scissors(&[rect]));
        assert!(state.cache_blend_factor(Some(&blend)));
        assert!(state.cache_stencil_ref(0x7F));
        assert!(state.cache_depth_bounds(0.1, 0.9));
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_fixed_state_cache_and_qi() {
        use std::hint::black_box;
        use std::time::Instant;

        const CALLS: usize = 12_000;
        let mut state = State::default();
        let vp_a = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 2560.0,
            Height: 1440.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let vp_b = D3D12_VIEWPORT { Width: 1280.0, Height: 720.0, ..vp_a };
        let rect_a = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let rect_b = RECT { left: 0, top: 0, right: 1280, bottom: 720 };

        let t0 = Instant::now();
        let mut emitted = 0usize;
        for i in 0..CALLS {
            // ~22% unique changes (every ~9th call), ~78% duplicates matching observed frame traffic.
            let changed = i % 9 == 0;
            let vp = if changed && (i / 9) % 2 == 1 { vp_b } else { vp_a };
            let rect = if changed && (i / 9) % 2 == 1 { rect_b } else { rect_a };
            emitted += usize::from(state.cache_topology(if changed && (i / 9) % 2 == 1 { 3 } else { 4 }));
            emitted += usize::from(state.cache_viewports(black_box(&[vp])));
            emitted += usize::from(state.cache_scissors(black_box(&[rect])));
            emitted += usize::from(state.cache_stencil_ref(if changed && (i / 9) % 2 == 1 { 1 } else { 0 }));
            emitted += usize::from(state.cache_depth_bounds(0.0, if changed && (i / 9) % 2 == 1 { 0.5 } else { 1.0 }));
        }
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        println!(
            "fixed_state_cache ({} setter checks across 5 states = {} total): {us:.1} us ({:.2} ns/check), emitted={emitted}",
            CALLS,
            CALLS * 5,
            (us * 1000.0) / (CALLS * 5) as f64
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view the copy backs whole keeps its size; one the copy ends inside
    /// is cut to the copy's end; one at the end reads nothing. The sizes
    /// are the title's, the room is the copy's: `left` above `u32::MAX`
    /// must not wrap to a small one.
    #[test]
    fn a_vertex_or_index_view_is_cut_to_its_host_copy() {
        // (size the title set, bytes the copy has from the address, the view's size)
        for (size, left, expected) in [
            (64, 4096, 64),
            (64, 65, 64),
            (64, 64, 64),
            (64, 63, 63),
            (64, 1, 1),
            (64, 0, 0),
            (0, 4096, 0),
            (u32::MAX, u64::from(u32::MAX), u32::MAX),
            (u32::MAX, u64::from(u32::MAX) - 1, u32::MAX - 1),
            (u32::MAX, u64::from(u32::MAX) + 1, u32::MAX),
            (64, 1 << 40, 64),
            (64, u64::MAX, 64),
        ] {
            assert_eq!(
                backed_view_size(size, left),
                expected,
                "size {size}, left {left}"
            );
        }
    }

    /// An index view the copy backs is bound cut to it; one at the copy's
    /// end drops the draw; one the title set to no bytes is kept as it is.
    #[test]
    fn an_index_view_with_no_bytes_behind_it_drops_the_draw() {
        assert_eq!(index_view_size(64, 4096), Some(64));
        assert_eq!(index_view_size(64, 10), Some(10));
        assert_eq!(index_view_size(64, 0), None);
        // No bytes of the copy at the address, whatever size the title set: an address past
        // the copy's end makes `Shadow::owned_use` compute `start + len - address` below zero.
        assert_eq!(index_view_size(0, 0), None);
        assert_eq!(index_view_size(u32::MAX, 0), None);
        assert_eq!(index_view_size(0, 4096), Some(0));
        assert_eq!(index_view_size(0, 1), Some(0));
    }

    /// What `root_at` and `bind_heap_table_zeros` send the host list: an unresolved view of
    /// either kind the buffer of zeros (the heap tables bind their own,
    /// `heap_table_zeros`), a resolved one its address.
    #[test]
    #[ignore = "requires D3D12; a real list, no title"]
    fn unresolved_root_views_and_heap_tables_bind_their_buffers_of_zeros() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipped: no D3D12 device");
            return;
        };
        let list = host.new_list().expect("a host list");
        // Root parameters 0 to 4: a constant buffer view or a shader resource view each.
        let kinds = [
            D3D12_ROOT_PARAMETER_TYPE_CBV,
            D3D12_ROOT_PARAMETER_TYPE_CBV,
            D3D12_ROOT_PARAMETER_TYPE_SRV,
            D3D12_ROOT_PARAMETER_TYPE_CBV,
            D3D12_ROOT_PARAMETER_TYPE_SRV,
        ];
        let mut register = 0;
        let params = kinds.map(|kind| D3D12_ROOT_PARAMETER {
            ParameterType: kind,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    // One register each: declarations of a kind may not overlap.
                    ShaderRegister: {
                        register += 1;
                        register
                    },
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        });
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            ..Default::default()
        };
        // SAFETY: the description points at the live parameters; the blob's bytes are used
        // before it is dropped; the list is open and keeps the signature it is set.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
                .unwrap();
            let blob = blob.unwrap();
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, bytes).unwrap();
            list.list.SetGraphicsRootSignature(&root);
            list.keep(&root);
        }
        let zeros = crate::shadow::zeros().expect("a buffer of zeros");
        let tables = crate::shadow::heap_table_zeros().expect("a buffer of table zeros");
        assert_ne!(zeros, tables);
        let mut state = Box::<State>::default();
        let bound = |state: &State, param: usize| {
            let had = &state.sent.had[0][param];
            (had.kind, had.value)
        };
        assert!(root_at(&mut state.sent, &list, Arg::Cbv, None, 1, false));
        assert_eq!(bound(&state, 1), (Arg::Cbv as u8, zeros));
        assert!(root_at(&mut state.sent, &list, Arg::Srv, None, 2, false));
        assert_eq!(bound(&state, 2), (Arg::Srv as u8, zeros));
        // A resolved view: an address in a live buffer, on 256 bytes (inside the buffer of zeros).
        let resolved = zeros + 256;
        assert!(root_at(
            &mut state.sent,
            &list,
            Arg::Cbv,
            Some(resolved),
            3,
            false
        ));
        assert_eq!(bound(&state, 3), (Arg::Cbv as u8, resolved));
        assert!(state.bind_heap_table_zeros(&list, 4, false));
        assert_eq!(bound(&state, 4), (Arg::Srv as u8, tables));
    }

    /// A root view the title's address does not resolve reads the buffer of
    /// zeros; one it resolves keeps its address and never makes the buffer
    /// of zeros.
    #[test]
    fn an_unresolved_root_view_reads_zeros_and_a_resolved_one_does_not() {
        const ZEROS: u64 = 0xDEAD_0000;
        const RESOLVED: u64 = 0x1_2345_6700;
        assert_eq!(root_source(None, || Some(ZEROS)), Some(ZEROS));
        assert_eq!(root_source(Some(RESOLVED), || Some(ZEROS)), Some(RESOLVED));
        // No buffer of zeros to be had: nothing to bind.
        assert_eq!(root_source(None, || None), None);
        // A resolved view does not ask for the buffer of zeros.
        assert_eq!(
            root_source(Some(RESOLVED), || unreachable!(
                "a resolved view needs no zeros"
            )),
            Some(RESOLVED)
        );
    }

    /// Valid draws keep the exact products the unchecked code computed:
    /// `rects * 3 * stride` (vertices) and `rects * 6 * stride` (scratch).
    #[test]
    fn rects_scratch_len_keeps_valid_products() {
        for &(rects, stride) in &[
            (0u64, 16u64),
            (1, 16),
            (1, u64::MAX / 6),
            (1_431_655_765, 16),
            (u64::from(u32::MAX) / 3, 2),
            (1_000_000, 1024),
        ] {
            let vertex = rects.checked_mul(3).unwrap().checked_mul(stride).unwrap();
            let scratch = rects.checked_mul(6).unwrap().checked_mul(stride).unwrap();
            assert_eq!(rects_scratch_len(rects, 3, stride), Some(vertex));
            assert_eq!(rects_scratch_len(rects, 6, stride), Some(scratch));
        }
    }

    /// The evidence's inputs: `rects = u32::MAX / 3`, `stride = u32::MAX`.
    /// Pre-fix, `rects * 6 * stride` wrapped to a wrong small u64; the
    /// helper must refuse instead.
    #[test]
    fn rects_scratch_len_refuses_overflow() {
        let rects = u64::from(u32::MAX) / 3;
        let stride = u64::from(u32::MAX);
        assert_eq!(
            rects.checked_mul(6).and_then(|v| v.checked_mul(stride)),
            None,
            "the pre-fix unchecked product must overflow"
        );
        // The pre-fix unchecked `rects * 6 * stride` wraps to this wrong
        // small value: a tiny scratch buffer for a huge draw.
        assert_eq!(rects.wrapping_mul(6).wrapping_mul(stride), 18446744056529682434);
        assert_eq!(rects_scratch_len(rects, 6, stride), None);
        // The vertex product `rects * 3 * stride` does not overflow here
        // (it wraps only past u64::MAX at the scratch factor 6); the
        // helper keeps it exact.
        assert_eq!(
            rects_scratch_len(rects, 3, stride),
            Some(rects.wrapping_mul(3).wrapping_mul(stride))
        );
    }

    /// A scratch product that fits u64 but not u32 (the reviewer's case:
    /// `rects = 699_050`, `stride = 2_048`) must be refused by the u32 cap
    /// before `list.scratch`: `SizeInBytes` is u32, so an unchecked
    /// `scratch_len as u32` would truncate the view.
    #[test]
    fn rects_scratch_len_refuses_u32_narrowing() {
        let rects = 699_050u64;
        let stride = 2_048u64;
        let vertex = rects_scratch_len(rects, 3, stride).unwrap();
        let scratch = rects_scratch_len(rects, 6, stride).unwrap();
        // The vertex span fits u32 (the source limit), so only the scratch
        // cap catches this shape.
        assert!(vertex <= u64::from(u32::MAX));
        assert_eq!(vertex, 4_294_963_200);
        // The scratch product fits u64 but not u32: the pre-cap code would
        // truncate `scratch as u32` in `SizeInBytes`.
        assert!(scratch > u64::from(u32::MAX));
        assert_eq!(scratch, 8_589_926_400);
        assert_ne!(u64::from(scratch as u32), scratch, "the truncation is lossy");
        // The guard's condition refuses this draw.
        assert!(scratch > u64::from(u32::MAX));
    }

    /// The range guard's `first + count` is added in u32: a near-max `first`
    /// plus a small `count` wraps to a small range, so the guard passes and
    /// the GPU is handed a tiny vertex span for a draw whose vertices are at
    /// the end of the buffer. The helper must add in u64 and refuse.
    #[test]
    fn rectangles_vertices_fit_refuses_wrapping_range() {
        // Pre-fix, `first + count` wraps to 0x10, `0x10 * 4 = 64 <= 4096`,
        // so the u32 sum passed the guard.
        let (first, count, stride, size) = (0xFFFF_FFF0u32, 0x20u32, 4u64, 4096u64);
        assert_eq!(
            u64::from(first.wrapping_add(count)) * stride,
            64,
            "the pre-fix wrapped product must fit the buffer"
        );
        assert!(
            !vertices_fit(first, count, stride, size),
            "a range that wraps in u32 must be refused, not drawn"
        );
        // A well-formed draw keeps passing: no behavior change in range.
        assert!(vertices_fit(100, 300, 16, 6400));
    }

    #[test]
    fn forgetting_a_heap_drops_only_that_heaps_picks() {
        let (gone, kept) = (usize::MAX - 1, usize::MAX - 2);
        {
            let mut guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
            let picks = guard.get_or_insert_with(Default::default);
            picks.insert(gone, Picks::default());
            picks.insert(kept, Picks::default());
        }

        forget_heap_at(gone);

        let guard = HEAP_PICKS.lock().unwrap_or_else(|e| e.into_inner());
        let picks = guard.as_ref().expect("the cache is made");
        assert!(!picks.contains_key(&gone), "the destroyed heap's picks must go");
        assert!(picks.contains_key(&kept), "another heap's picks must stay");
        drop(guard);
        forget_heap_at(kept);
    }

    #[test]
    fn recycled_clean_skips_redundant_clear_only_when_untouched() {
        use super::State;

        let mut state = Box::<State>::default();
        state.set_pipeline(0x1234 as crate::object::This);
        state.upload_block(0x1000, 64);
        state.clear_for_recycle();
        assert!(state.recycled_clean);
        assert!(state.upload_blocks.is_empty());

        // Inject a test-only probe into `upload_blocks` without calling `mark_used`
        // to prove an untouched `reset()` genuinely skips the duplicate `clear()`.
        state.upload_block(0x2000, 128);
        state.reset(0x5678 as crate::object::This);
        assert!(!state.recycled_clean);
        assert_eq!(state.pipeline, 0x5678);
        assert_eq!(state.upload_blocks.len(), 1);

        // `mark_used()` must force a full `clear()` on the following `reset()`.
        state.clear_for_recycle();
        state.upload_block(0x3000, 64);
        state.mark_used();
        assert!(!state.recycled_clean);
        state.reset(std::ptr::null());
        assert!(!state.recycled_clean);
        assert!(state.upload_blocks.is_empty());

        // `tables_done()` must also clear `recycled_clean` so `tables_gone` is reset.
        state.clear_for_recycle();
        state.tables_done();
        assert!(!state.recycled_clean);
        assert!(state.tables_gone);
        state.reset(std::ptr::null());
        assert!(!state.tables_gone);
    }

    #[test]
    #[ignore = "microbenchmark: compares State::clear + reset vs clear_for_recycle + reset in release"]
    fn bench_recycled_clean_reset() {
        use std::hint::black_box;
        use std::time::Instant;
        use super::{Built, State};

        const ITERS: usize = 50_000;
        let pipe = 0x1234_usize as crate::object::This;

        let make_warm_state = || {
            let mut s = Box::<State>::default();
            for slot in 0..8u32 {
                s.set_table(true, slot, 0x1000 + u64::from(slot) * 0x100);
                s.set_constants(true, slot, &[slot, slot + 1, slot + 2, slot + 3], 0);
            }
            for _ in 0..4 {
                s.built_pool.push(Box::new(Built::default()));
            }
            s.clear();
            s
        };

        let mut s_base = make_warm_state();
        let t0 = Instant::now();
        for _ in 0..ITERS {
            s_base.clear();
            s_base.reset(pipe);
        }
        let base_dt = t0.elapsed();
        black_box(&s_base);

        let mut s_opt = make_warm_state();
        let t1 = Instant::now();
        for _ in 0..ITERS {
            s_opt.clear_for_recycle();
            s_opt.reset(pipe);
        }
        let opt_dt = t1.elapsed();
        black_box(&s_opt);

        eprintln!(
            "recycled_clean benchmark ({ITERS} cycles): baseline (2x clear)={:.2} us ({:.1} ns/cycle) | recycled_clean (1x clear)={:.2} us ({:.1} ns/cycle)",
            base_dt.as_secs_f64() * 1e6,
            base_dt.as_secs_f64() * 1e9 / ITERS as f64,
            opt_dt.as_secs_f64() * 1e6,
            opt_dt.as_secs_f64() * 1e9 / ITERS as f64,
        );
    }
}

fn map_hud_scissors_into(
    output: &mut Vec<RECT>,
    source: &[RECT],
    viewport: D3D12_VIEWPORT,
) {
    output.clear();
    output.extend(source.iter().map(|r| RECT {
        left: (viewport.TopLeftX + r.left as f32 * viewport.Width / 3840.0).floor() as i32,
        right: (viewport.TopLeftX + r.right as f32 * viewport.Width / 3840.0).ceil() as i32,
        top: (viewport.TopLeftY + r.top as f32 * viewport.Height / 2160.0).floor() as i32,
        bottom: (viewport.TopLeftY + r.bottom as f32 * viewport.Height / 2160.0).ceil() as i32,
    }));
}

#[cfg(test)]
mod hud_scissors_reuse_tests {
    use super::{map_hud_scissors_into, RECT};
    use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

    #[test]
    fn reuses_capacity_and_clears_previous_scissors() {
        let source = [RECT { left: 10, top: 20, right: 30, bottom: 40 }];
        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: 1920.0,
            Height: 1080.0,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let mut output = Vec::new();

        map_hud_scissors_into(&mut output, &source, viewport);
        let capacity = output.capacity();
        assert_eq!(output.len(), 1);
        assert_eq!(
            (output[0].left, output[0].top, output[0].right, output[0].bottom),
            (5, 10, 15, 20)
        );

        map_hud_scissors_into(&mut output, &source, viewport);
        assert_eq!(output.capacity(), capacity);
        map_hud_scissors_into(&mut output, &[], viewport);
        assert!(output.is_empty());
        assert_eq!(output.capacity(), capacity);
    }
}

#[cfg(test)]
mod skip_empty_tests {
    use super::{nothing_to_dispatch, nothing_to_draw, on_unless_off};
    use std::ffi::OsStr;

    /// Only a count of 0 is nothing; any other count, however small, runs.
    #[test]
    fn only_zero_counts_are_empty() {
        assert!(nothing_to_draw(0, 1));
        assert!(nothing_to_draw(3, 0));
        assert!(nothing_to_draw(0, 0));
        assert!(!nothing_to_draw(1, 1));
        assert!(!nothing_to_draw(u32::MAX, 1));
        for empty in [[0, 1, 1], [1, 0, 1], [1, 1, 0], [0, 0, 0]] {
            assert!(nothing_to_dispatch(empty));
        }
        assert!(!nothing_to_dispatch([1, 1, 1]));
        assert!(!nothing_to_dispatch([65_536, 2, 1]));
    }

    /// `LARP_SKIP_EMPTY`: on unless `0` or `off`.
    #[test]
    fn switch_is_on_unless_turned_off() {
        assert!(on_unless_off(None));
        assert!(on_unless_off(Some(OsStr::new("1"))));
        assert!(on_unless_off(Some(OsStr::new(""))));
        assert!(!on_unless_off(Some(OsStr::new("0"))));
        assert!(!on_unless_off(Some(OsStr::new("0 "))));
        assert!(!on_unless_off(Some(OsStr::new("OFF"))));
    }
}

#[cfg(test)]
mod picks_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{HeapPass, Mutex, Picked, Picks};

    fn snap_sorted(picks: &mut Picks<u32>) -> Vec<(u32, u64, u64)> {
        let mut out: Vec<(u32, u64, u64)> =
            picks.published_spans().iter().map(|(s, from, to)| (**s, *from, *to)).collect();
        out.sort_unstable();
        out
    }

    fn expected_from_slots(picks: &Picks<u32>) -> Vec<(u32, u64, u64)> {
        let mut by_id: std::collections::BTreeMap<u32, (u64, u64)> = Default::default();
        for picked in picks.slots.values() {
            if let Some((shadow, from, to)) = &picked.copy {
                by_id
                    .entry(**shadow)
                    .and_modify(|(min_f, max_t)| {
                        *min_f = (*min_f).min(*from);
                        *max_t = (*max_t).max(*to);
                    })
                    .or_insert((*from, *to));
            }
        }
        by_id.into_iter().map(|(id, (f, t))| (id, f, t)).collect()
    }

    #[test]
    fn picks_cached_spans_skip_rebuild_on_unchanged_and_interior_updates() {
        let mut picks = Picks::<u32>::default();
        let a = Arc::new(1u32);
        let b = Arc::new(2u32);

        picks.update(0, Some(Picked { copy: Some((a.clone(), 100, 500)), watch: (100, 500), entry: Some(10) }));
        picks.update(1, Some(Picked { copy: Some((a.clone(), 200, 400)), watch: (200, 400), entry: Some(11) }));
        picks.update(2, Some(Picked { copy: Some((b.clone(), 0, 64)), watch: (0, 64), entry: None }));

        let first = picks.published_spans();
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 100, 500), (2, 0, 64)]);

        // Identical update is a complete no-op and keeps the exact same Arc.
        picks.update(0, Some(Picked { copy: Some((a.clone(), 100, 500)), watch: (100, 500), entry: Some(10) }));
        picks.update(99, None);
        let second = picks.published_spans();
        assert!(Arc::ptr_eq(&first, &second));

        // Interior range change inside [100, 500) does not invalidate the cached snapshot.
        picks.update(1, Some(Picked { copy: Some((a.clone(), 250, 350)), watch: (250, 350), entry: Some(11) }));
        let third = picks.published_spans();
        assert!(Arc::ptr_eq(&first, &third));
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));

        // Expanding the outer bound invalidates and updates the snapshot.
        picks.update(1, Some(Picked { copy: Some((a.clone(), 50, 600)), watch: (50, 600), entry: Some(11) }));
        let fourth = picks.published_spans();
        assert!(!Arc::ptr_eq(&first, &fourth));
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 50, 600), (2, 0, 64)]);

        // Removing the outer-bound slot shrinks the span back to slot 0's [100, 500).
        picks.update(1, None);
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 100, 500), (2, 0, 64)]);

        // Removing the last slot of copy `b` removes `b` from the snapshot.
        picks.update(2, None);
        assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        assert_eq!(snap_sorted(&mut picks), vec![(1, 100, 500)]);
        assert_eq!(picks.views, 1);

        // Removing the last remaining slot yields an empty snapshot.
        picks.update(0, None);
        assert_eq!(snap_sorted(&mut picks), Vec::<(u32, u64, u64)>::new());
        assert_eq!(picks.views, 0);
        assert!(picks.by_entry.is_empty());
        assert!(picks.by_watch.is_empty());
    }

    #[test]
    fn picks_cached_spans_match_recomputation_across_churn() {
        let mut picks = Picks::<u32>::default();
        let copies: Vec<Arc<u32>> = (0..8u32).map(Arc::new).collect();
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            state >> 32
        };

        for _ in 0..2_000 {
            let slot = (next() % 64) as u32;
            let op = next() % 5;
            let now = if op == 0 {
                None
            } else if op == 1 {
                Some(Picked { copy: None, watch: (0x1000, 0x2000), entry: Some(slot % 16) })
            } else {
                let c = &copies[(next() % copies.len() as u64) as usize];
                let from = (next() % 16) * 64;
                let len = ((next() % 16) + 1) * 64;
                Some(Picked {
                    copy: Some((c.clone(), from, from + len)),
                    watch: (from, from + len),
                    entry: (next() % 2 == 0).then_some(slot % 16),
                })
            };
            picks.update(slot, now);
            assert_eq!(snap_sorted(&mut picks), expected_from_slots(&picks));
        }
    }

    #[test]
    fn invalidating_spans_releases_the_cache_reference_but_preserves_active_readers() {
        let mut picks = Picks::<u32>::default();
        let copy = Arc::new(1);
        let weak = Arc::downgrade(&copy);
        picks.update(0, Some(Picked { copy: Some((copy, 10, 20)), watch: (10, 20), entry: None }));

        let reader = picks.published_spans();
        picks.update(0, None);
        assert_eq!(*reader[0].0, 1);
        drop(reader);
        assert_eq!(weak.strong_count(), 0, "the invalidated cache still owns the removed copy");
    }

    #[test]
    fn heap_pass_eight_thread_burst_admits_exactly_one_without_blocking_siblings() {
        use std::sync::Barrier;
        use std::sync::atomic::AtomicUsize;

        const THREADS: usize = 8;
        let claimed = Arc::new(AtomicU64::new(0));
        let completed = Arc::new(AtomicU64::new(0));
        let lock = Arc::new(Mutex::new(()));
        let start = Arc::new(Barrier::new(THREADS));
        let winners = Arc::new(AtomicUsize::new(0));
        let skipped = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::with_capacity(THREADS);
        for _ in 0..THREADS {
            let claimed = Arc::clone(&claimed);
            let completed = Arc::clone(&completed);
            let lock = Arc::clone(&lock);
            let start = Arc::clone(&start);
            let winners = Arc::clone(&winners);
            let skipped = Arc::clone(&skipped);
            handles.push(std::thread::spawn(move || {
                start.wait();
                if let Some(pass) = HeapPass::begin(&claimed, &completed, &lock, 42) {
                    winners.fetch_add(1, Ordering::Relaxed);
                    // Hold `WHOLE_PASS` until every same-frame sibling has already
                    // returned `None`; if any sibling blocked on `lock`, this
                    // loop would never terminate.
                    while skipped.load(Ordering::Acquire) < THREADS - 1 {
                        std::thread::yield_now();
                    }
                    assert_eq!(claimed.load(Ordering::Acquire), 43);
                    assert_eq!(completed.load(Ordering::Acquire), 0);
                    pass.finish();
                } else {
                    skipped.fetch_add(1, Ordering::Release);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(winners.load(Ordering::Relaxed), 1);
        assert_eq!(skipped.load(Ordering::Relaxed), THREADS - 1);
        assert_eq!(claimed.load(Ordering::Acquire), 43);
        assert_eq!(completed.load(Ordering::Acquire), 43);
    }

    #[test]
    fn heap_pass_serializes_overlapping_different_frames_and_skips_stale() {
        use std::sync::atomic::AtomicBool;

        let claimed = Arc::new(AtomicU64::new(0));
        let completed = Arc::new(AtomicU64::new(0));
        let lock = Arc::new(Mutex::new(()));

        let pass10 = HeapPass::begin(&claimed, &completed, &lock, 10).unwrap();
        assert_eq!(claimed.load(Ordering::Acquire), 11);
        assert_eq!(completed.load(Ordering::Acquire), 0);

        // Next frame's first recorder claims frame 11 and serializes behind
        // frame 10 on `WHOLE_PASS`.
        let t2_entered = Arc::new(AtomicBool::new(false));
        let t2 = {
            let claimed = Arc::clone(&claimed);
            let completed = Arc::clone(&completed);
            let lock = Arc::clone(&lock);
            let t2_entered = Arc::clone(&t2_entered);
            std::thread::spawn(move || {
                let pass11 = HeapPass::begin(&claimed, &completed, &lock, 11).unwrap();
                assert_eq!(completed.load(Ordering::Acquire), 11);
                t2_entered.store(true, Ordering::Release);
                pass11.finish();
            })
        };

        while claimed.load(Ordering::Acquire) < 12 {
            std::thread::yield_now();
        }
        // While frame 10 still holds `WHOLE_PASS` and frame 11's winner waits
        // on it, sibling recorders for both frames return immediately.
        assert!(HeapPass::begin(&claimed, &completed, &lock, 10).is_none());
        assert!(HeapPass::begin(&claimed, &completed, &lock, 11).is_none());
        assert!(!t2_entered.load(Ordering::Acquire));

        pass10.finish();
        t2.join().unwrap();
        assert!(t2_entered.load(Ordering::Acquire));
        assert_eq!(completed.load(Ordering::Acquire), 12);

        // If a delayed earlier frame reaches `lock` after a strictly newer
        // frame already completed, it is skipped without regressing `completed`.
        let stale_claimed = AtomicU64::new(10);
        let stale_completed = AtomicU64::new(12);
        let stale_lock = Mutex::new(());
        assert!(HeapPass::begin(&stale_claimed, &stale_completed, &stale_lock, 10).is_none());
        assert_eq!(stale_completed.load(Ordering::Acquire), 12);
    }

    fn run_heap_pass(claimed: &AtomicU64, completed: &AtomicU64, lock: &Mutex<()>, frame: u64) -> bool {
        let Some(pass) = HeapPass::begin(claimed, completed, lock, frame) else { return false };
        pass.finish();
        true
    }

    #[test]
    fn heap_pass_frame_gate_rejects_out_of_order_and_duplicate_frames() {
        let claimed = AtomicU64::new(0);
        let completed = AtomicU64::new(0);
        let lock = Mutex::new(());
        let frames = [0u64, 0, 11, 10, 11, 12];
        let admitted: Vec<bool> =
            frames.iter().map(|&f| run_heap_pass(&claimed, &completed, &lock, f)).collect();
        assert_eq!(admitted, vec![true, false, true, false, false, true]);
        assert_eq!(claimed.load(Ordering::Relaxed), 13);
        assert_eq!(completed.load(Ordering::Relaxed), 13);

        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX - 2));
        assert_eq!(claimed.load(Ordering::Acquire), u64::MAX - 1);
        assert_eq!(completed.load(Ordering::Acquire), u64::MAX - 1);
        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX - 1));
        assert_eq!(claimed.load(Ordering::Acquire), u64::MAX);
        assert_eq!(completed.load(Ordering::Acquire), u64::MAX);
        assert!(!run_heap_pass(&claimed, &completed, &lock, u64::MAX));
        assert!(!run_heap_pass(&claimed, &completed, &lock, 0));
    }

    #[test]
    fn heap_pass_fast_path_and_gate_agree_at_saturation() {
        let claimed = AtomicU64::new(0);
        let completed = AtomicU64::new(0);
        let lock = Mutex::new(());
        let fast_path = |frame: u64| claimed.load(Ordering::Acquire) >= frame.saturating_add(1);

        assert!(!fast_path(u64::MAX - 2));
        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX - 2));
        assert!(fast_path(u64::MAX - 2));

        // Both recorders miss the fast path. By the time the earlier frame
        // tries to claim, the later frame has already claimed and finished.
        assert!(!fast_path(u64::MAX - 1));
        assert!(!fast_path(u64::MAX));
        assert!(run_heap_pass(&claimed, &completed, &lock, u64::MAX));
        assert!(!run_heap_pass(&claimed, &completed, &lock, u64::MAX - 1));

        assert!(fast_path(u64::MAX - 2));
        assert!(fast_path(u64::MAX - 1));
        assert!(fast_path(u64::MAX));
    }

    #[test]
    fn picked_same_and_unheard_check_slot_fields() {
        let a1 = Arc::new(1u32);
        let a2 = Arc::new(1u32);
        let base = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x2000), entry: Some(7) };
        let identical = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x2000), entry: Some(7) };
        let diff_entry = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x2000), entry: Some(8) };
        let diff_watch = Picked { copy: Some((a1.clone(), 100, 200)), watch: (0x1000, 0x3000), entry: Some(7) };
        let diff_arc = Picked { copy: Some((a2, 100, 200)), watch: (0x1000, 0x2000), entry: Some(7) };
        let diff_range = Picked { copy: Some((a1.clone(), 100, 256)), watch: (0x1000, 0x2000), entry: Some(7) };
        let no_copy = Picked { copy: None, watch: (0x1000, 0x2000), entry: Some(7) };

        assert!(base.same(&identical));
        assert!(!base.same(&diff_entry));
        assert!(!base.same(&diff_watch));
        assert!(!base.same(&diff_arc));
        assert!(!base.same(&diff_range));
        assert!(!base.same(&no_copy));

        let mut picks = Picks::<u32>::default();
        picks.update(3, Some(base));

        #[cfg(feature = "diagnostics")]
        {
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&identical)), None);
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&diff_arc)), Some(3));
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&diff_range)), Some(4));
            assert_eq!(Picks::unheard(picks.slots.get(&3), true, Some(&no_copy)), Some(1));
            assert_eq!(Picks::unheard(picks.slots.get(&3), false, None), Some(0));
            assert_eq!(Picks::unheard(None, true, Some(&identical)), Some(2));
        }

        let snap = picks.published_spans();
        picks.update(3, Some(identical));
        assert!(Arc::ptr_eq(&snap, &picks.published_spans()));
        picks.update(3, Some(diff_entry));
        assert!(!picks.by_entry.contains(&(7, 3)));
        assert!(picks.by_entry.contains(&(8, 3)));
        let snap = picks.published_spans();
        picks.update(3, Some(diff_range));
        assert!(!Arc::ptr_eq(&snap, &picks.published_spans()));
    }

    #[ignore = "microbenchmark"]
    #[test]
    fn bench_published_spans_vs_rebuild() {
        const SLOTS: u32 = 80_000;
        const COPIES: usize = 6_400;
        const PASSES: usize = 100;
        const UNCHANGED_UPDATES: usize = 1_000;

        let copies: Vec<Arc<u32>> = (0..COPIES as u32).map(Arc::new).collect();
        let mut picks = Picks::<u32>::default();
        for slot in 0..SLOTS {
            let copy_idx = (slot as usize) % COPIES;
            let slot_in_copy = u64::from(slot / COPIES as u32);
            let from = slot_in_copy * 256;
            let to = from + 1024;
            let watch_base = (copy_idx as u64) * 0x1_0000;
            picks.update(
                slot,
                Some(Picked {
                    copy: Some((copies[copy_idx].clone(), from, to)),
                    watch: (watch_base, watch_base + 0x1_0000),
                    entry: Some(slot),
                }),
            );
        }
        let _ = picks.published_spans();

        let start_naive = std::time::Instant::now();
        for _ in 0..PASSES {
            let rebuilt: Vec<(Arc<u32>, u64, u64)> = picks
                .spans
                .values()
                .filter_map(|span| Some((span.shadow.clone(), *span.from.keys().next()?, *span.to.keys().next_back()?)))
                .collect();
            std::hint::black_box(&rebuilt);
        }
        let naive_spans_us = start_naive.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

        let start_cached = std::time::Instant::now();
        for _ in 0..PASSES {
            let cached = picks.published_spans();
            std::hint::black_box(&cached);
        }
        let cached_spans_us = start_cached.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

        let start_take_put = std::time::Instant::now();
        for _ in 0..PASSES {
            for slot in 0..UNCHANGED_UPDATES as u32 {
                let copy_idx = (slot as usize) % COPIES;
                let slot_in_copy = u64::from(slot / COPIES as u32);
                let from = slot_in_copy * 256;
                let to = from + 1024;
                let watch_base = (copy_idx as u64) * 0x1_0000;
                let took = picks.take(slot);
                std::hint::black_box(&took);
                picks.put(
                    slot,
                    Picked {
                        copy: Some((copies[copy_idx].clone(), from, to)),
                        watch: (watch_base, watch_base + 0x1_0000),
                        entry: Some(slot),
                    },
                );
            }
        }
        let take_put_us = start_take_put.elapsed().as_secs_f64() * 1e6 / PASSES as f64;

        let before_snap = picks.published_spans();
        let start_update_noop = std::time::Instant::now();
        for _ in 0..PASSES {
            for slot in 0..UNCHANGED_UPDATES as u32 {
                let copy_idx = (slot as usize) % COPIES;
                let slot_in_copy = u64::from(slot / COPIES as u32);
                let from = slot_in_copy * 256;
                let to = from + 1024;
                let watch_base = (copy_idx as u64) * 0x1_0000;
                picks.update(
                    slot,
                    Some(Picked {
                        copy: Some((copies[copy_idx].clone(), from, to)),
                        watch: (watch_base, watch_base + 0x1_0000),
                        entry: Some(slot),
                    }),
                );
            }
        }
        let update_noop_us = start_update_noop.elapsed().as_secs_f64() * 1e6 / PASSES as f64;
        assert!(Arc::ptr_eq(&before_snap, &picks.published_spans()));

        println!(
            "bench_published_spans_vs_rebuild (80k slots, 6.4k copies, {PASSES} passes): naive_spans={naive_spans_us:.2} us/pass, cached_spans={cached_spans_us:.2} us/pass, take_put_1k={take_put_us:.2} us/pass, update_noop_1k={update_noop_us:.2} us/pass"
        );
    }
}
