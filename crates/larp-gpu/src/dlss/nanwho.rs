//! Diagnostics (`LARP_NAN_WHO`: `watch` watches, unset or `0` is off, `<K>` counts all the
//! time): which draw or dispatch writes the non-finite texels of the motion vectors DLSS reads.
//!
//! [`super::sanitize`] counts them once a frame, at the upscaler's dispatch: it says that some
//! are there, not who wrote them. This counts the same texels inside the frame: on every list
//! that uses the motion vector texture, before the first draw or dispatch after that use, then
//! before every `K`th (default 32), at the list's close and at the upscaler's dispatch. Each
//! count goes into a slot of a buffer of the frame's; the slots are read back some frames
//! later. Two counts that follow each other on one list enclose a segment of that list's
//! commands, and a list runs on the card as one piece, so the difference of the two is what
//! the segment's commands (and the title's clears and copies between them) wrote.
//!
//! A segment with a difference names its programs, and they become suspects: from then on a
//! count is taken before and after every command of a suspect, so the next time it writes one
//! the command stands alone and is named with what it had bound (`heavy`).
//!
//! What it cannot enclose: the first command of a list that is also the list's first use of
//! the texture (there is no layout to read it in before it; the title's full-screen velocity
//! passes are such). Its program is counted as `uncovered`, and the list's first count, taken
//! right after it, is kept with it: where that count is not zero the command is said with it
//! (the texels may be its own or what the lists before it left). A list that is open across
//! the upscaler's dispatch is cut there.
//!
//! `LARP_NAN_WHO_PLANT=1` is the control: the counts take every texel whose first component
//! is not zero for a bad one, so every program that writes a motion vector must be named. A
//! run where it names nothing has proven nothing.
//!
//! The cost is the frame rate: a count is a pass over the whole texture, some hundred a
//! frame (30 fps where play has 40), and one per command once the common programs are
//! suspects (7 fps). `LARP_NAN_WHO=<K>` is not for play.
//!
//! `LARP_NAN_WHO=watch` is for play. Asleep it does nothing of its own: no pass, and a draw
//! pays one relaxed load and a branch (`ARMED`). What wakes it is the count the build makes
//! anyway, [`super::sanitize`]'s at the upscaler's dispatch, read back three to five seconds
//! late: a rise of [`WAKE`] texels or more between two of its read-backs ([`counted`]).
//! Awake it does not count around every command (that is 50 to 100 ms a frame): it searches
//! ([`search`]), with at most eight counts in one frame out of thirteen, for the one command
//! that writes them, and says it with what it had bound; then it sleeps again, for [`REST`]
//! frames at the least. At most [`search::SEARCHES`] searches at a waking and [`ARMS`] wakings
//! a session.
//!
//! `LARP_NAN_WHO_PLANT=<from>-<to>[,<from>-<to>..]` (seconds since the first upscaler
//! dispatch) plants the control inside a run: in those windows the sanitize count and the
//! counts here take every non-zero vector for a bad one. `1` plants all the time.
//! `LARP_NAN_WHO_PLANT_CMD=1` is the search's own control: while a window is on, one command
//! of one list adds a thousand to every count after it. In the first window it stays where
//! it is and the search must end at that command; in the later ones it moves from frame to
//! frame among three commands of its program and the search must end at one of that program.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

use crate::host::HostList;
use crate::object::This;

mod search;

const GROUP: u32 = 8;
/// Counts in a frame's buffer.
const SLOTS: u32 = 16384;
/// Buffers and their readbacks: one a frame, used again after this many.
const RING: u64 = 16;
/// Frames between a frame's end and the read of its counts: its copy was recorded one frame
/// after it, so it is `DELAY - 1` frames old then.
const DELAY: u64 = 12;
/// Suspect programs at most: past this a frame is all counts.
const SUSPECTS: usize = 256;
/// Lines of each kind said in full.
const LINES: u32 = 60;
/// `watch`: the rise of the sanitize pass's count between two of its read-backs that wakes it.
const WAKE: u32 = 50;
/// `watch`: lines of each kind said each time it wakes.
const WAKE_LINES: u32 = 12;
/// `watch`: how often a session wakes at most.
const ARMS: u32 = 10;
/// `watch`: frames it rests after a waking before the count can wake it again.
const REST: u64 = 600;
/// `watch`: frames a waking lasts at the most, whatever its searches do.
const AWAKE_MOST: u64 = 2000;

const ROOT: &str = "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0, numDescriptors=1)), UAV(u1)";

const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    uint width;
    uint height;
    uint slot;
    uint plant;
};
Texture2D<float4> source_in : register(t0);
RWByteAddressBuffer counts : register(u1);

[RootSignature(LARP_NAN_WHO_ROOT)]
[numthreads(8, 8, 1)]
void larp_nan_who(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height)
        return;
    uint4 bits = asuint(source_in.Load(int3(id.xy, 0)));
    bool bad = plant != 0u ? (bits.x & 0x7FFFFFFFu) != 0u : any((bits & 0x7F800000u) == 0x7F800000u);
    if (bad)
        counts.InterlockedAdd(slot * 4u, 1u);
}
"#;

fn source() -> String {
    format!("#define LARP_NAN_WHO_ROOT \"{ROOT}\"\n{SOURCE}")
}

#[derive(Clone, Copy)]
struct Config {
    every: u32,
    /// Counts inside the frame only after the sanitize pass's count rose.
    watch: bool,
}

/// The windows of `LARP_NAN_WHO_PLANT`, in seconds since the first upscaler dispatch: none
/// for unset, one without end for `1`. A bad entry plants nothing.
fn parse_plant(v: Option<&str>) -> Vec<(f32, f32)> {
    let Some(v) = v.map(str::trim).filter(|v| !v.is_empty() && *v != "0") else { return Vec::new() };
    if v == "1" {
        return vec![(0.0, f32::INFINITY)];
    }
    v.split(',')
        .map(|w| {
            let (from, to) = w.trim().split_once('-')?;
            let (from, to) = (from.trim().parse::<f32>().ok()?, to.trim().parse::<f32>().ok()?);
            (from >= 0.0 && to > from).then_some((from, to))
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

fn plant_windows() -> &'static [(f32, f32)] {
    static WINDOWS: OnceLock<Vec<(f32, f32)>> = OnceLock::new();
    WINDOWS.get_or_init(|| parse_plant(std::env::var("LARP_NAN_WHO_PLANT").ok().as_deref()))
}

fn in_window(windows: &[(f32, f32)], at: f32) -> bool {
    windows.iter().any(|&(from, to)| at >= from && at < to)
}

/// Whether the control is planted now (`LARP_NAN_WHO_PLANT`): for the counts here and for
/// the sanitize pass's count of the motion vectors. False with the switch off.
pub(super) fn planted() -> bool {
    planted_window().is_some()
}

/// Which of the control's windows is on now, from 0.
fn planted_window() -> Option<usize> {
    static FIRST: OnceLock<std::time::Instant> = OnceLock::new();
    if !on() {
        return None;
    }
    let windows = plant_windows();
    if windows.is_empty() {
        return None;
    }
    let at = FIRST.get_or_init(std::time::Instant::now).elapsed().as_secs_f32();
    windows.iter().position(|window| in_window(std::slice::from_ref(window), at))
}

/// The commands between two counts, and whether only to watch until texels are seen.
fn parse(v: Option<&str>) -> Option<(u32, bool)> {
    match v.map(str::trim) {
        // (unset is off: the watch is turned on for a build by the commit after this one)
        None | Some("0" | "off") => None,
        Some("" | "watch") => Some((32, true)),
        Some("1" | "on") => Some((32, false)),
        Some(n) => n.parse().ok().filter(|&n| n > 0).map(|n| (n, false)),
    }
}

fn config() -> Option<Config> {
    static CONFIG: OnceLock<Option<Config>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        let (every, watch) = parse(std::env::var("LARP_NAN_WHO").ok().as_deref())?;
        if watch {
            tracing::info!(
                "NaN writers (LARP_NAN_WHO=watch): asleep until the DLSS input count of non-finite motion vector \
                 texels rises; then the counts inside the frame name their writer"
            );
        } else {
            ARMED.store(true, Relaxed);
            tracing::warn!(
                every,
                plant = ?plant_windows(),
                "NaN writers (LARP_NAN_WHO): the motion vectors' non-finite texels are counted inside the frame, a \
                 count every so many commands of a list; a diagnostic that costs most of the frame rate"
            );
        }
        Some(Config { every, watch })
    })
}

/// 1 off, 2 counting always, 3 watching.
#[inline(always)]
fn mode() -> u32 {
    static KNOWN: AtomicU32 = AtomicU32::new(0);
    match KNOWN.load(Relaxed) {
        0 => {
            let mode = match config() {
                None => 1,
                Some(Config { watch: false, .. }) => 2,
                Some(_) => 3,
            };
            KNOWN.store(mode, Relaxed);
            mode
        }
        mode => mode,
    }
}

/// Whether the switch is set at all: one load once the answer is known.
#[inline]
pub(crate) fn on() -> bool {
    mode() != 1
}

/// The frame being recorded, and the frame up to which a watch counts inside the frame.
static FRAME_NOW: AtomicU64 = AtomicU64::new(0);
static ARMED_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Lists hold segments still to be closed.
static OPEN: AtomicBool = AtomicBool::new(false);
/// Counts are taken inside the frame: always with `LARP_NAN_WHO=<K>`, for a watch while it
/// is awake. False until the switch is read (at the first upscaler dispatch) and with it off.
static ARMED: AtomicBool = AtomicBool::new(false);

/// Whether counts are taken inside the frame now: for each draw, one load.
#[inline(always)]
pub(crate) fn counting() -> bool {
    ARMED.load(Relaxed)
}

/// A command of a list: its program (a number of [`NAMES`]), its kind and its counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Op {
    program: u32,
    kind: &'static str,
    counts: [u32; 4],
}

type Slot = (u64, u32);

#[derive(Debug)]
struct Segment {
    list: u64,
    before: Slot,
    after: Slot,
    ops: Vec<Op>,
    /// What the command had bound, for a suspect's command that stands alone.
    heavy: Option<String>,
}

#[derive(Default)]
struct Open {
    last: Option<Slot>,
    ops: Vec<Op>,
    heavy: Option<String>,
    /// The command before was a suspect's: the next count closes it alone.
    alone: bool,
    /// The list's first command, where it was the list's first use of the texture.
    first: Option<Op>,
}

#[derive(Default)]
struct Frame {
    segments: Vec<Segment>,
    end: Option<u32>,
    /// First commands that are their list's first use of the texture, by program.
    uncovered: Vec<u32>,
    /// Such a command with the list's first count, taken after it.
    firsts: Vec<(u64, Slot, Op)>,
}

#[derive(Default)]
struct Names {
    by_name: HashMap<String, u32>,
    names: Vec<String>,
}

#[derive(Default, Clone, Copy)]
struct Tally {
    /// Texels in segments the program was in with others, and those segments.
    shared: i64,
    segments: u64,
    /// Texels of commands of its own, and those commands.
    alone: i64,
    commands: u64,
    /// Texels found right after it where it was its list's first use, and how often.
    after_first: u64,
    firsts: u64,
}

#[derive(Default)]
struct Book {
    frame: u64,
    next: u32,
    full: u64,
    open: HashMap<u64, Open>,
    frames: VecDeque<(u64, Frame)>,
    names: Names,
    suspects: HashSet<u32>,
    tallies: HashMap<u32, Tally>,
    uncovered: HashMap<u32, u64>,
    // Totals of the frames read.
    read: u64,
    with_some: u64,
    at_end: u64,
    in_segments: i64,
    spanned: u64,
    said: [u32; 3],
    /// `watch`: lines of each kind said since it last woke.
    since_wake: [u32; 3],
    counts: u64,
    /// The buffers (by ring place) written since they were last made zeros.
    dirty: [bool; RING as usize],
    /// `watch`: how often the counts inside the frame were turned on.
    arms: u32,
    /// The totals the last line said.
    lined: (u64, u64),
    /// `watch`, awake: the search for the writer.
    search: Option<search::Search>,
    /// `watch`, awake: the frame, the counts so far and the moment it woke.
    woke: Option<(u64, u64, std::time::Instant)>,
    timing: Timing,
    /// `watch`: no waking before this frame (a stretch that goes on is not searched again at once).
    rest_until: u64,
}

/// `watch`: the title's frame times (from one upscaler dispatch to the next) while awake,
/// by what the frame held, and of as many frames after it slept, to compare.
#[derive(Default)]
struct Timing {
    last: Option<std::time::Instant>,
    /// The frame that just ended read counts back at its start.
    read: bool,
    awake: Vec<f32>,
    /// Frames counts were placed in, and frames that read counts back.
    probe: Vec<f32>,
    reads: Vec<f32>,
    calm: Vec<f32>,
}

/// Calm frames still to be timed after a waking.
static CALM: AtomicU32 = AtomicU32::new(0);

/// The median and the largest of `ms`.
fn median_most(ms: &[f32]) -> (f32, f32) {
    if ms.is_empty() {
        return (0.0, 0.0);
    }
    let mut sorted = ms.to_vec();
    sorted.sort_by(f32::total_cmp);
    (sorted[sorted.len() / 2], sorted[sorted.len() - 1])
}

/// At each upscaler dispatch while a watch is awake or its calm frames are timed.
fn time_frame(book: &mut Book, probe: bool, awake: bool) {
    let now = std::time::Instant::now();
    let ms = book.timing.last.replace(now).map(|last| now.duration_since(last).as_secs_f32() * 1000.0);
    let read = std::mem::take(&mut book.timing.read);
    let Some(ms) = ms.filter(|ms| *ms < 1000.0) else { return };
    if awake {
        book.timing.awake.push(ms);
        if probe {
            book.timing.probe.push(ms);
        }
        if read {
            book.timing.reads.push(ms);
        }
    } else if CALM.load(Relaxed) > 0 {
        book.timing.calm.push(ms);
        if CALM.fetch_sub(1, Relaxed) == 1 {
            let t = std::mem::take(&mut book.timing);
            let ((awake, awake_most), (calm, calm_most)) = (median_most(&t.awake), median_most(&t.calm));
            let ((probe, probe_most), (reads, reads_most)) = (median_most(&t.probe), median_most(&t.reads));
            tracing::info!(
                awake_frames = t.awake.len(),
                awake_median_ms = awake,
                awake_most_ms = awake_most,
                calm_frames = t.calm.len(),
                calm_median_ms = calm,
                calm_most_ms = calm_most,
                probe_frames = t.probe.len(),
                probe_median_ms = probe,
                probe_most_ms = probe_most,
                read_frames = t.reads.len(),
                read_median_ms = reads,
                read_most_ms = reads_most,
                "NaN writers (LARP_NAN_WHO=watch): the title's frame times while it was awake against as many \
                 frames after it (probe: frames with counts in them; read: frames that read counts back)"
            );
        }
    }
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);

fn book() -> std::sync::MutexGuard<'static, Option<Book>> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The motion vectors: the title's texture, and the part of it in use.
static VECTORS: AtomicUsize = AtomicUsize::new(0);
static AREA: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static BROKEN: AtomicBool = AtomicBool::new(false);
static TAKEN: AtomicU64 = AtomicU64::new(0);

struct Card {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    buffers: Vec<ID3D12Resource>,
    readbacks: Vec<ID3D12Resource>,
    zero: ID3D12Resource,
    /// The view of the texture counted, by the host texture.
    heaps: Mutex<HashMap<usize, ID3D12DescriptorHeap>>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Card {}
// SAFETY: as above.
unsafe impl Sync for Card {}

fn make_buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE) -> Option<ID3D12Resource> {
    let default = kind == D3D12_HEAP_TYPE_DEFAULT;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(SLOTS) * 4,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if default { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let state = if default { D3D12_RESOURCE_STATE_COMMON } else { D3D12_RESOURCE_STATE_COPY_DEST };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; a committed buffer is made of zeros.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.ok()?;
    made
}

fn make_card(device: &ID3D12Device) -> Option<Card> {
    let code = match crate::host::compile(&source(), s!("larp_nan_who"), s!("cs_5_1")) {
        Ok(code) => code,
        Err(e) => {
            tracing::error!(error = %e, "NaN writers: the count shader did not compile; nothing is counted");
            return None;
        }
    };
    // SAFETY: bytecode of ours with its root signature; plain creation.
    let made = unsafe {
        device.CreateRootSignature::<ID3D12RootSignature>(0, &code).and_then(|root| {
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            let pso = device.CreateComputePipelineState::<ID3D12PipelineState>(&desc)?;
            Ok((root, pso))
        })
    };
    let (root, pso) = match made {
        Ok(made) => made,
        Err(e) => {
            tracing::error!(error = %e, "NaN writers: the count pipeline was not made; nothing is counted");
            return None;
        }
    };
    let buffers = (0..RING).map(|_| make_buffer(device, D3D12_HEAP_TYPE_DEFAULT)).collect::<Option<Vec<_>>>()?;
    let readbacks = (0..RING).map(|_| make_buffer(device, D3D12_HEAP_TYPE_READBACK)).collect::<Option<Vec<_>>>()?;
    let zero = make_buffer(device, D3D12_HEAP_TYPE_DEFAULT)?;
    Some(Card { root, pso, buffers, readbacks, zero, heaps: Mutex::new(HashMap::new()) })
}

fn card() -> Option<&'static Card> {
    static CARD: OnceLock<Option<Card>> = OnceLock::new();
    CARD.get_or_init(|| crate::host::host().and_then(|h| make_card(&h.device))).as_ref()
}

fn heap_for(card: &Card, device: &ID3D12Device, texture: &ID3D12Resource) -> Option<ID3D12DescriptorHeap> {
    let key = texture.as_raw() as usize;
    let mut heaps = card.heaps.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(heap) = heaps.get(&key) {
        return Some(heap.clone());
    }
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.SampleDesc.Count != 1 {
        return None;
    }
    let format = super::sanitize::float_format(d.Format)?;
    // SAFETY: plain creation; the view is of a live texture, in a heap of ours.
    let heap = unsafe {
        let heap = device
            .CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .ok()?;
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
            },
        };
        device.CreateShaderResourceView(Some(texture), Some(&srv), heap.GetCPUDescriptorHandleForHeapStart());
        heap
    };
    // (a texture made again at the address of one let go: its view is made again)
    if heaps.len() > 8 {
        heaps.clear();
    }
    heaps.insert(key, heap.clone());
    Some(heap)
}

/// The title's motion vector texture, if the upscaler has named one and it has a host copy.
fn vectors() -> Option<Arc<crate::resource::HostTexture>> {
    let title = VECTORS.load(Relaxed);
    if title == 0 || BROKEN.load(Relaxed) {
        return None;
    }
    crate::resource::host_copy_made(title as This)
}

/// Records one count of `texture` on `list`, where the list's last use of it was `last` (a
/// legacy state), into the next slot of the frame. None where the texture cannot be read
/// there or the frame's slots are used up.
fn count(list: &HostList, texture: &Arc<crate::resource::HostTexture>, last: u32, plant: bool) -> Option<Slot> {
    let around = crate::barriers::shader_read(&texture.texture, last)?;
    let host = crate::host::host()?;
    let card = card().or_else(|| {
        BROKEN.store(true, Relaxed);
        None
    })?;
    let heap = heap_for(card, &host.device, &texture.texture)?;
    let (frame, slot) = {
        let mut book = book();
        let book = book.get_or_insert_with(Book::default);
        if book.next >= SLOTS {
            book.full += 1;
            return None;
        }
        book.next += 1;
        book.counts += 1;
        book.dirty[(book.frame % RING) as usize] = true;
        (book.frame, book.next - 1)
    };
    let buffer = &card.buffers[(frame % RING) as usize];
    let words = [AREA[0].load(Relaxed), AREA[1].load(Relaxed), slot, u32::from(plant)];
    // SAFETY: an open host list; the texture is taken from the layout the list's last use
    // left it in to a shader's read and back; the counts buffer is promoted from common to
    // unordered access by its use in the list.
    unsafe {
        if let Some([to, _]) = &around {
            crate::barriers::record_on(list, std::slice::from_ref(to));
        }
        let raw = &list.list;
        raw.SetDescriptorHeaps(&[Some(heap.clone())]);
        raw.SetComputeRootSignature(&card.root);
        raw.SetPipelineState(&card.pso);
        raw.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        raw.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        raw.SetComputeRootUnorderedAccessView(2, buffer.GetGPUVirtualAddress());
        raw.Dispatch(words[0].div_ceil(GROUP), words[1].div_ceil(GROUP), 1);
        if let Some([_, back]) = &around {
            crate::barriers::record_on(list, std::slice::from_ref(back));
        }
    }
    list.keep(&heap);
    list.keep(buffer);
    TAKEN.fetch_add(1, Relaxed);
    Some((frame, slot))
}

fn name_of(names: &mut Names, text: String) -> u32 {
    match names.by_name.get(&text) {
        Some(&n) => n,
        None => {
            names.names.push(text.clone());
            names.by_name.insert(text, names.names.len() as u32 - 1);
            names.names.len() as u32 - 1
        }
    }
}

/// Whether `title` is the texture the upscaler named as its motion vectors.
pub(crate) fn is_vectors(title: usize) -> bool {
    title != 0 && title == VECTORS.load(Relaxed)
}

/// Before a draw or dispatch of `list` is prepared: `name` is its pipeline,
/// `kind` and `counts` the command, `writes` whether the motion vectors are among its
/// targets, `heavy` everything it has bound (asked for a suspect only). True where a count
/// was recorded: the list's state is then to be set again (`State::after_foreign`).
pub(crate) fn before(
    list: &HostList,
    name: impl FnOnce() -> String,
    kind: &'static str,
    counts: [u32; 4],
    writes: bool,
    heavy: impl FnOnce() -> String,
) -> bool {
    let Some(config) = config() else { return false };
    if !counting() {
        return false;
    }
    let Some(texture) = vectors() else { return false };
    OPEN.store(true, Relaxed);
    if config.watch {
        return search_before(list, &texture, name, kind, counts, writes, heavy);
    }
    let id = list.id();
    let (program, suspect) = {
        let text = name();
        let mut book = book();
        let book = book.get_or_insert_with(Book::default);
        let program = name_of(&mut book.names, text);
        (program, book.suspects.contains(&program))
    };
    let Some(last) = list.last_use(&texture) else {
        if writes {
            let mut book = book();
            let book = book.get_or_insert_with(Book::default);
            let frame = book.frame;
            frame_of(&mut book.frames, frame).uncovered.push(program);
            book.open.entry(id).or_default().first = Some(Op { program, kind, counts });
        }
        return false;
    };
    let wanted = {
        let mut book = book();
        let book = book.get_or_insert_with(Book::default);
        let open = book.open.entry(id).or_default();
        open.last.is_none() || open.alone || (suspect && !open.ops.is_empty()) || open.ops.len() as u32 >= config.every
    };
    let taken = if wanted { count(list, &texture, last, planted()) } else { None };
    let op = Op { program, kind, counts };
    let heavy = suspect.then(heavy);
    let mut book = book();
    let book = book.get_or_insert_with(Book::default);
    let open = book.open.entry(id).or_default();
    let mut closed = None;
    if let Some(slot) = taken {
        if let Some(before) = open.last {
            closed = Some(Segment {
                list: id,
                before,
                after: slot,
                ops: std::mem::take(&mut open.ops),
                heavy: open.heavy.take(),
            });
        }
        open.ops.clear();
        open.last = Some(slot);
    }
    let first = taken.and_then(|slot| open.first.take().map(|op| (id, slot, op)));
    if let Some(first) = first {
        frame_of(&mut book.frames, first.1.0).firsts.push(first);
    }
    let open = book.open.entry(id).or_default();
    if open.last.is_some() {
        open.ops.push(op);
        open.heavy = heavy;
        open.alone = suspect;
    }
    if let Some(segment) = closed.filter(|s| !s.ops.is_empty()) {
        let frame = segment.after.0;
        frame_of(&mut book.frames, frame).segments.push(segment);
    }
    taken.is_some()
}

/// [`before`] for a watch that is awake: the count the search asks for before this command
/// in its probe frame, if any. Outside a probe frame this is one lock and a compare.
fn search_before(
    list: &HostList,
    texture: &Arc<crate::resource::HostTexture>,
    name: impl FnOnce() -> String,
    kind: &'static str,
    counts: [u32; 4],
    writes: bool,
    heavy: impl FnOnce() -> String,
) -> bool {
    let id = list.id();
    let last = list.last_use(texture);
    let (pending, program) = {
        let mut book = book();
        let Some(book) = book.as_mut() else { return false };
        let frame = book.frame;
        if !book.search.as_ref().is_some_and(|s| s.probing(frame)) {
            return false;
        }
        let program = name_of(&mut book.names, name());
        let Some(search) = book.search.as_mut() else { return false };
        if last.is_none() {
            // (the list has not used the texture: nothing can be read here)
            if writes {
                search.uncovered.insert(program);
            }
            return false;
        }
        let Some(pending) = search.at_command_planted(frame, id, program, planted()) else { return false };
        (pending, program)
    };
    let slot = last.and_then(|last| count(list, texture, last, planted())).map(|(_, slot)| slot);
    let heavy = pending.single.then(heavy);
    let mut book = book();
    if let Some(search) = book.as_mut().and_then(|b| b.search.as_mut()) {
        search.placed(pending, slot, Op { program, kind, counts }, heavy);
    }
    slot.is_some()
}

/// [`close`] for a watch that is awake: the count at the list's close, where the search has
/// one due.
fn search_close(list: &HostList) {
    let id = list.id();
    let due = {
        let mut book = book();
        let Some(book) = book.as_mut() else { return };
        let frame = book.frame;
        match book.search.as_mut().filter(|s| s.probing(frame)) {
            Some(search) if search.at_close(id) => true,
            Some(search) => {
                search.forget(id);
                false
            }
            None => false,
        }
    };
    if !due {
        return;
    }
    let slot = vectors()
        .and_then(|texture| list.last_use(&texture).and_then(|last| count(list, &texture, last, planted())))
        .map(|(_, slot)| slot);
    let mut book = book();
    if let Some(search) = book.as_mut().and_then(|b| b.search.as_mut()) {
        search.closed(id, slot);
    }
}

/// `LARP_NAN_WHO_PLANT_CMD=1`: the search's control, a planted command, and whether it moves:
/// it stays in the first of `LARP_NAN_WHO_PLANT`'s windows and moves in the later ones.
fn planted_command() -> Option<bool> {
    static ON: OnceLock<bool> = OnceLock::new();
    (*ON.get_or_init(|| std::env::var("LARP_NAN_WHO_PLANT_CMD").is_ok_and(|v| v.trim() == "1")))
        .then(|| planted_window().is_some_and(|w| w >= 1))
}

/// What the bytes of a constant view say about zeros, for a command the search names: the
/// rows of 16 bytes that are all zeros, as ranges of offsets, and whether the view ends in
/// them. A draw whose matrices of the frame before are zeros divides zero by zero.
pub(crate) fn zero_rows(bytes: &[u8]) -> String {
    let rows: Vec<bool> = bytes.chunks(16).map(|row| row.iter().all(|b| *b == 0)).collect();
    if !rows.contains(&true) {
        return "no zero row".to_owned();
    }
    let mut ranges = Vec::new();
    let mut at = 0;
    while at < rows.len() {
        if rows[at] {
            let from = at;
            while at < rows.len() && rows[at] {
                at += 1;
            }
            ranges.push(format!("{:#x}..{:#x}", from * 16, (at * 16).min(bytes.len())));
        } else {
            at += 1;
        }
    }
    let zeros = rows.iter().filter(|z| **z).count();
    let tail = if rows.last() == Some(&true) { ", a zero tail" } else { "" };
    format!("zero rows {zeros} of {} at {}{tail}", rows.len(), ranges.join(" "))
}

fn frame_of(frames: &mut VecDeque<(u64, Frame)>, frame: u64) -> &mut Frame {
    let at = match frames.iter().position(|(f, _)| *f == frame) {
        Some(at) => at,
        None => {
            frames.push_back((frame, Frame::default()));
            frames.len() - 1
        }
    };
    &mut frames[at].1
}

/// The list's last segment, at its close (or at the upscaler's dispatch, with the count
/// `end` taken there).
fn close(list: &HostList, end: Option<Slot>) {
    let Some(config) = config() else { return };
    if config.watch {
        search_close(list);
        return;
    }
    let id = list.id();
    let pending = {
        let mut book = book();
        let Some(book) = book.as_mut() else { return };
        match book.open.get(&id) {
            Some(open) if open.last.is_some() && !open.ops.is_empty() => true,
            Some(_) => {
                book.open.remove(&id);
                false
            }
            None => false,
        }
    };
    if !pending {
        return;
    }
    let slot = end.or_else(|| {
        let texture = vectors()?;
        let last = list.last_use(&texture)?;
        count(list, &texture, last, planted())
    });
    let mut book = book();
    let Some(book) = book.as_mut() else { return };
    let Some(mut open) = book.open.remove(&id) else { return };
    if let (Some(before), Some(after)) = (open.last, slot) {
        let segment = Segment { list: id, before, after, ops: std::mem::take(&mut open.ops), heavy: open.heavy.take() };
        frame_of(&mut book.frames, after.0).segments.push(segment);
    }
}

/// At the list's close (`HostList::close`), before anything else the close records.
pub(crate) fn closing(list: &HostList) {
    if on() && (counting() || OPEN.load(Relaxed)) {
        close(list, None);
    }
}

/// What a segment wrote, by the two counts around it: None where they are of two frames (a
/// list open across the upscaler's dispatch) or a slot is past the buffer.
fn written(counts: &[u32], frame: u64, segment: &Segment) -> Option<i64> {
    if segment.before.0 != frame || segment.after.0 != frame {
        return None;
    }
    let before = *counts.get(segment.before.1 as usize)?;
    let after = *counts.get(segment.after.1 as usize)?;
    Some(i64::from(after) - i64::from(before))
}

/// A frame's segments against its counts: per segment that wrote something, its place in
/// `segments`, the texels, and whether one command stands alone in it.
fn judge(counts: &[u32], frame: u64, segments: &[Segment]) -> (Vec<(usize, i64, bool)>, u64) {
    let mut hits = Vec::new();
    let mut spanned = 0;
    for (i, segment) in segments.iter().enumerate() {
        match written(counts, frame, segment) {
            Some(0) => {}
            Some(texels) => hits.push((i, texels, segment.ops.len() == 1)),
            None => spanned += 1,
        }
    }
    (hits, spanned)
}

fn read_counts(readback: &ID3D12Resource) -> Option<Vec<u32>> {
    let len = SLOTS as usize * 4;
    let range = D3D12_RANGE { Begin: 0, End: len };
    let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer of `len` bytes, mapped for reading all of it.
    unsafe {
        readback.Map(0, Some(&range), Some(&mut data)).ok()?;
        let mut counts = vec![0u32; SLOTS as usize];
        std::ptr::copy_nonoverlapping(data.cast::<u8>(), counts.as_mut_ptr().cast::<u8>(), len);
        readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Some(counts)
    }
}

fn op_text(names: &Names, op: &Op) -> String {
    let name = names.names.get(op.program as usize).map_or("?", String::as_str);
    format!("{} {:?} [{name}]", op.kind, op.counts)
}

/// The frame `frame`'s counts are on this side: its segments are judged and said. True
/// where the frame's last count saw texels (a watch then counts inside the frames to come).
fn read(book: &mut Book, frame: u64, counts: &[u32]) -> bool {
    let Some(at) = book.frames.iter().position(|(f, _)| *f == frame) else { return false };
    let Some((_, record)) = book.frames.remove(at) else { return false };
    book.read += 1;
    for program in &record.uncovered {
        *book.uncovered.entry(*program).or_default() += 1;
    }
    let end = record.end.and_then(|slot| counts.get(slot as usize).copied()).unwrap_or(0);
    if end != 0 {
        book.with_some += 1;
        book.at_end += u64::from(end);
    }
    for (list, slot, op) in &record.firsts {
        let texels = if slot.0 == frame { counts.get(slot.1 as usize).copied().unwrap_or(0) } else { 0 };
        if texels == 0 {
            continue;
        }
        let tally = book.tallies.entry(op.program).or_default();
        tally.after_first += u64::from(texels);
        tally.firsts += 1;
        if says(book, 2) {
            tracing::warn!(
                frame,
                list,
                texels,
                at_the_frame_end = end,
                command = %op_text(&book.names, op),
                "NaN writers: non-finite texels right after a list's first command, which is its first use of the motion \
                 vectors (its own, or left by the lists before it)"
            );
        }
    }
    let (hits, spanned) = judge(counts, frame, &record.segments);
    book.spanned += spanned;
    for (i, texels, alone) in hits {
        let segment = &record.segments[i];
        book.in_segments += texels;
        if alone {
            let op = &segment.ops[0];
            let tally = book.tallies.entry(op.program).or_default();
            tally.alone += texels;
            tally.commands += 1;
            if says(book, 0) {
                tracing::warn!(
                    frame,
                    list = segment.list,
                    texels,
                    at_the_frame_end = end,
                    command = %op_text(&book.names, op),
                    bound = segment.heavy.as_deref().unwrap_or("-"),
                    "NaN writers: ONE command changed the motion vectors' non-finite texels"
                );
            }
        } else {
            let mut programs: Vec<u32> = segment.ops.iter().map(|op| op.program).collect();
            programs.sort_unstable();
            programs.dedup();
            for program in &programs {
                let tally = book.tallies.entry(*program).or_default();
                tally.shared += texels;
                tally.segments += 1;
                if book.suspects.len() < SUSPECTS {
                    book.suspects.insert(*program);
                }
            }
            if says(book, 1) {
                let commands: Vec<String> = segment.ops.iter().map(|op| op_text(&book.names, op)).collect();
                tracing::warn!(
                    frame,
                    list = segment.list,
                    texels,
                    at_the_frame_end = end,
                    commands = %commands.join("; "),
                    "NaN writers: a segment changed the motion vectors' non-finite texels; its programs are suspects \
                     from now on (a count around each of their commands)"
                );
            }
        }
    }
    end != 0
}

/// Whether one more line of kind `k` is said: [`LINES`] of each kind in a session, and for
/// a watch no more than [`WAKE_LINES`] of each kind each time it wakes.
fn says(book: &mut Book, k: usize) -> bool {
    if book.said[k] >= LINES || (mode() == 3 && book.since_wake[k] >= WAKE_LINES) {
        return false;
    }
    book.said[k] += 1;
    book.since_wake[k] += 1;
    true
}

/// `watch`: whether a rise of `rise` texels of the sanitize pass's count wakes it now. Not
/// below [`WAKE`], not while it is awake, not after [`ARMS`] times or [`LINES`] single
/// commands named.
fn wakes(book: &mut Book, rise: u32, awake: bool) -> bool {
    if rise < WAKE || awake || book.arms >= ARMS || book.frame < book.rest_until {
        return false;
    }
    book.arms += 1;
    book.since_wake = [0; 3];
    true
}

/// From [`super::sanitize`], when its read-back of the count of non-finite motion vector
/// texels (a total since the start) has changed to `total`: a watch wakes on a rise of
/// [`WAKE`] or more and searches for the command that writes them.
pub(super) fn counted(total: u32) {
    static LAST: AtomicU32 = AtomicU32::new(0);
    let rise = total.wrapping_sub(LAST.swap(total, Relaxed));
    if mode() != 3 {
        return;
    }
    let mut book = book();
    let book = book.get_or_insert_with(Book::default);
    if wakes(book, rise, ARMED.load(Relaxed)) {
        // (the search's first probe frame is the next whole one)
        book.search = Some(search::Search::new(book.frame + 1, planted_command()));
        book.woke = Some((book.frame, book.counts, std::time::Instant::now()));
        ARMED_UNTIL.store(book.frame + AWAKE_MOST, Relaxed);
        ARMED.store(true, Relaxed);
        tracing::warn!(
            time = book.arms,
            of = ARMS,
            rise,
            "NaN writers (LARP_NAN_WHO=watch): the count of non-finite motion vector texels rose; searching for \
             the command that writes them, eight counts in one frame of thirteen"
        );
    }
}

fn line(book: &Book) {
    let mut rows: Vec<(&u32, &Tally)> = book.tallies.iter().collect();
    rows.sort_by_key(|(_, t)| std::cmp::Reverse((t.alone.abs(), t.shared.abs(), t.after_first)));
    let name = |p: &u32| book.names.names.get(*p as usize).map_or("?", String::as_str);
    let top: Vec<String> = rows
        .iter()
        .take(12)
        .map(|(p, t)| {
            format!(
                "{}: alone {} in {} commands, with others {} in {} segments, after it as a first command {} in {}",
                name(p),
                t.alone,
                t.commands,
                t.shared,
                t.segments,
                t.after_first,
                t.firsts
            )
        })
        .collect();
    let mut uncovered: Vec<(&u32, &u64)> = book.uncovered.iter().collect();
    uncovered.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    let uncovered: Vec<String> = uncovered.iter().take(6).map(|(p, n)| format!("{} x{n}", name(p))).collect();
    tracing::info!(
        frames = book.read,
        counts = book.counts,
        frames_with_some_at_the_end = book.with_some,
        texels_at_the_ends = book.at_end,
        texels_in_segments = book.in_segments,
        suspects = book.suspects.len(),
        segments_across_two_frames = book.spanned,
        counts_refused_for_room = book.full,
        programs = %top.join(" | "),
        first_commands_not_covered = %uncovered.join(" | "),
        "NaN writers (LARP_NAN_WHO): totals"
    );
}

/// At the upscaler's dispatch on `list`, with the title's motion vector texture and the part
/// of it in use: the frame's last count, the frame's turn, the copy of the frame before's
/// counts and the read of an old frame's. True where something was recorded.
pub(crate) fn boundary(list: &HostList, title_vectors: This, area: [u32; 2]) -> bool {
    let Some(config) = config() else { return false };
    VECTORS.store(title_vectors as usize, Relaxed);
    AREA[0].store(area[0], Relaxed);
    AREA[1].store(area[1], Relaxed);
    let Some(texture) = vectors() else { return false };
    let Some(card) = card() else { return false };
    // (a watch asleep counts nothing here either: the sanitize pass's count wakes it)
    let awake = counting();
    let end = if awake && !config.watch {
        list.last_use(&texture).and_then(|last| count(list, &texture, last, planted()))
    } else {
        None
    };
    if awake {
        close(list, end);
    }
    let (frame, ripe, copy, zero) = {
        let mut book = book();
        let book = book.get_or_insert_with(Book::default);
        let frame = book.frame;
        if let Some((_, slot)) = end {
            frame_of(&mut book.frames, frame).end = Some(slot);
        }
        book.frame += 1;
        book.next = 0;
        FRAME_NOW.store(book.frame, Relaxed);
        let probe = book.search.as_ref().is_some_and(|s| s.probing(frame));
        if let Some(search) = book.search.as_mut().filter(|_| probe) {
            search.waiting = true;
        }
        if config.watch && (awake || CALM.load(Relaxed) > 0) {
            time_frame(book, probe, awake);
        }
        if config.watch && ARMED.load(Relaxed) && book.frame >= ARMED_UNTIL.load(Relaxed) {
            asleep(book, "its time was up");
        }
        // (a list never closed, or closed with nothing: its entry goes with its frame)
        book.open.retain(|_, open| open.last.is_none_or(|(f, _)| f + DELAY > frame));
        if book.open.is_empty() && !counting() {
            OPEN.store(false, Relaxed);
        }
        // The frame's buffer is copied out one frame on, if the frame wrote it; the buffer of
        // the frame after next is made zeros, if its last use wrote it.
        let copy = frame.checked_sub(1).filter(|before| book.dirty[(before % RING) as usize]);
        let ahead = ((frame + 2) % RING) as usize;
        let zero = std::mem::take(&mut book.dirty[ahead]).then_some(ahead);
        let ripe = frame.checked_sub(DELAY).filter(|ripe| {
            book.frames.iter().any(|(f, _)| f == ripe) || book.search.as_ref().is_some_and(|s| s.waiting && s.probe_frame == *ripe)
        });
        (frame, ripe, copy, zero)
    };
    let _ = frame;
    // SAFETY: an open host list; buffers of ours, none of them used for unordered access on
    // this list (that is the frame's own), so each is promoted from common to the copy's
    // state: the frame before's counts go to its readback, and the buffer of the frame after
    // next, last used `RING - 2` frames ago, is made zeros.
    unsafe {
        if let Some(before) = copy {
            let i = (before % RING) as usize;
            list.list.CopyBufferRegion(&card.readbacks[i], 0, &card.buffers[i], 0, u64::from(SLOTS) * 4);
            list.keep(&card.readbacks[i]);
            list.keep(&card.buffers[i]);
        }
        if let Some(ahead) = zero {
            list.list.CopyBufferRegion(&card.buffers[ahead], 0, &card.zero, 0, u64::from(SLOTS) * 4);
            list.keep(&card.buffers[ahead]);
            list.keep(&card.zero);
        }
    }
    if let Some(ripe) = ripe
        && let Some(counts) = read_counts(&card.readbacks[(ripe % RING) as usize])
    {
        let mut book = book();
        let book = book.get_or_insert_with(Book::default);
        read(book, ripe, &counts);
        book.timing.read = true;
        searched(book, ripe, &counts);
        while book.frames.front().is_some_and(|(f, _)| *f < ripe) {
            book.frames.pop_front();
        }
        let totals = (book.at_end, book.in_segments.unsigned_abs());
        let every = if config.watch { 40 } else { 300 };
        if book.read.is_multiple_of(every) && (!config.watch || totals != book.lined) {
            book.lined = totals;
            line(book);
        }
    }
    awake || copy.is_some() || zero.is_some()
}

/// `watch`: asleep again.
fn asleep(book: &mut Book, why: &'static str) {
    let reached = book.search.take().and_then(|s| s.reached).map(|r| {
        let name = |p: u32| book.names.names.get(p as usize).map_or("?", String::as_str).to_owned();
        let end = |c: Option<search::Cmd>, none: &str| c.map_or_else(|| none.to_owned(), |(p, k)| format!("command {k} of {}", name(p)));
        format!(
            "in the list that begins with {}: {} texels in {} commands from {} to {}",
            name(r.list_first),
            r.texels,
            r.commands,
            end(r.from, "its first"),
            end(r.to, "its close")
        )
    });
    ARMED.store(false, Relaxed);
    OPEN.store(false, Relaxed);
    book.rest_until = book.frame + REST;
    // (the frame times of as many calm frames after it, for the line that compares them)
    CALM.store(book.timing.awake.len().min(600) as u32, Relaxed);
    let (frames, counts, ms) = book.woke.take().map_or((0, 0, 0.0), |(frame, counts, at)| {
        (book.frame - frame, book.counts - counts, at.elapsed().as_secs_f64() * 1000.0)
    });
    tracing::info!(
        why,
        frames,
        counts,
        how_far = reached.as_deref().unwrap_or("-"),
        ms_a_frame = if frames > 0 { ms / frames as f64 } else { 0.0 },
        "NaN writers (LARP_NAN_WHO=watch): asleep again (the frames it was awake for, the counts it took in them, \
         and the frame time while awake)"
    );
}

/// `watch`: the counts of the search's probe frame `ripe` are here: its next step, or its end.
fn searched(book: &mut Book, ripe: u64, counts: &[u32]) {
    let next = book.frame;
    let Some(search) = book.search.as_mut().filter(|s| s.waiting && s.probe_frame == ripe) else { return };
    let outcome = search.evaluate(next, |slot| counts.get(slot as usize).copied());
    let (steps, searches) = (search.steps, search.searches);
    let name = |names: &Names, p: u32| names.names.get(p as usize).cloned().unwrap_or_else(|| "?".to_owned());
    match outcome {
        search::Outcome::Next => {}
        search::Outcome::Found { op, texels, heavy, .. } => {
            let planted = search.planted.as_ref().and_then(|p| p.target).map(|t| name(&book.names, t.1));
            tracing::warn!(
                texels,
                steps,
                searches,
                command = %op.map_or_else(|| "?".to_owned(), |op| op_text(&book.names, &op)),
                bound = heavy.as_deref().unwrap_or("-"),
                planted_program = planted.as_deref().unwrap_or("-"),
                "NaN writers (LARP_NAN_WHO=watch): THE command that changes the motion vectors' non-finite texels"
            );
            asleep(book, "the writer is named");
        }
        search::Outcome::GivenUp => {
            let mut uncovered: Vec<String> = search.uncovered.iter().map(|p| name(&book.names, *p)).collect();
            uncovered.sort();
            uncovered.truncate(8);
            tracing::info!(
                steps,
                searches,
                first_commands_not_covered = %uncovered.join(" | "),
                "NaN writers (LARP_NAN_WHO=watch): no command found whose counts differ (the burst was over, the \
                 order changed, or the writer is a list's first command)"
            );
            asleep(book, "its searches found nothing");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(program: u32) -> Op {
        Op { program, kind: "draw", counts: [3, 1, 0, 0] }
    }

    fn segment(before: u32, after: u32, programs: &[u32]) -> Segment {
        Segment { list: 7, before: (5, before), after: (5, after), ops: programs.iter().map(|&p| op(p)).collect(), heavy: None }
    }

    #[test]
    fn the_shader_compiles() {
        if let Err(e) = crate::host::compile(&source(), s!("larp_nan_who"), s!("cs_5_1")) {
            panic!("the count shader did not compile: {e}");
        }
    }

    #[test]
    fn it_watches_unless_told_otherwise() {
        assert_eq!(parse(None), None);
        assert_eq!(parse(Some("0")), None);
        assert_eq!(parse(Some("off")), None);
        assert_eq!(parse(Some("1")), Some((32, false)));
        assert_eq!(parse(Some(" 8 ")), Some((8, false)));
        assert_eq!(parse(Some(" watch ")), Some((32, true)));
        assert_eq!(parse(Some("x")), None);
    }

    #[test]
    fn the_segment_between_two_counts_that_differ_is_named() {
        // Counts along one list: 0 before, 0 after two programs, 40 after the third alone.
        let counts = [0, 0, 40, 40];
        let segments = [segment(0, 1, &[10, 11]), segment(1, 2, &[12]), segment(2, 3, &[10, 13])];
        let (hits, spanned) = judge(&counts, 5, &segments);
        assert_eq!(hits, vec![(1, 40, true)]);
        assert_eq!(spanned, 0);
        // The control: the same commands with the texels there from the start name nobody.
        let (hits, _) = judge(&[40, 40, 40, 40], 5, &segments);
        assert!(hits.is_empty());
    }

    #[test]
    fn a_segment_of_several_commands_is_not_one_command() {
        let (hits, _) = judge(&[0, 9], 5, &[segment(0, 1, &[10, 11, 12])]);
        assert_eq!(hits, vec![(0, 9, false)]);
    }

    #[test]
    fn a_write_over_bad_texels_counts_down() {
        let (hits, _) = judge(&[9, 2], 5, &[segment(0, 1, &[10])]);
        assert_eq!(hits, vec![(0, -7, true)]);
    }

    #[test]
    fn a_first_command_is_said_only_with_texels_after_it() {
        let mut book = Book::default();
        book.names.names.push("fill".to_owned());
        frame_of(&mut book.frames, 5).firsts.push((7, (5, 1), op(0)));
        read(&mut book, 5, &[0, 12]);
        assert_eq!(book.tallies[&0].after_first, 12);
        // The control: the same command with a clean count after it is not in the tallies.
        let mut clean = Book::default();
        clean.names.names.push("fill".to_owned());
        frame_of(&mut clean.frames, 5).firsts.push((7, (5, 1), op(0)));
        read(&mut clean, 5, &[0, 0]);
        assert!(clean.tallies.is_empty());
    }

    #[test]
    fn a_watch_wakes_on_a_rise_of_the_count_and_not_below_it() {
        let mut book = Book::default();
        // The control: a rise under the mark, as play has all the time, wakes nothing.
        assert!(!wakes(&mut book, WAKE - 1, false));
        assert_eq!(book.arms, 0);
        assert!(wakes(&mut book, WAKE, false));
        assert_eq!(book.arms, 1);
        assert!(!wakes(&mut book, 100_000, true), "awake already");
        // After a waking it rests: a stretch that goes on does not wake it again at once.
        book.rest_until = REST;
        assert!(!wakes(&mut book, 100_000, false));
        book.frame = REST;
        // Asleep again, a second burst wakes it again, with lines of its own to say.
        book.since_wake = [WAKE_LINES; 3];
        assert!(wakes(&mut book, 100_000, false));
        assert_eq!(book.since_wake, [0; 3]);
        book.arms = ARMS;
        assert!(!wakes(&mut book, 100_000, false), "no more than ARMS times a session");
    }

    #[test]
    fn the_median_and_the_largest_frame_time() {
        assert_eq!(median_most(&[]), (0.0, 0.0));
        assert_eq!(median_most(&[22.0, 21.0, 90.0, 23.0, 22.5]), (22.5, 90.0));
    }

    #[test]
    fn zero_rows_of_a_constant_view_are_said() {
        let mut bytes = vec![1u8; 480];
        assert_eq!(zero_rows(&bytes), "no zero row");
        bytes[0x40..0x80].fill(0);
        assert_eq!(zero_rows(&bytes), "zero rows 4 of 30 at 0x40..0x80");
        bytes[0x1a0..].fill(0);
        assert_eq!(zero_rows(&bytes), "zero rows 8 of 30 at 0x40..0x80 0x1a0..0x1e0, a zero tail");
        // The control: one byte in a row keeps it from being a zero row.
        bytes[0x1a3] = 7;
        assert_eq!(zero_rows(&bytes), "zero rows 7 of 30 at 0x40..0x80 0x1b0..0x1e0, a zero tail");
    }

    #[test]
    fn the_control_is_planted_inside_its_windows_only() {
        assert!(parse_plant(None).is_empty());
        assert!(parse_plant(Some("0")).is_empty());
        assert_eq!(parse_plant(Some("1")), vec![(0.0, f32::INFINITY)]);
        let windows = parse_plant(Some(" 20-80, 130-190 "));
        assert_eq!(windows, vec![(20.0, 80.0), (130.0, 190.0)]);
        assert!(!in_window(&windows, 19.9) && in_window(&windows, 20.0) && in_window(&windows, 79.9));
        assert!(!in_window(&windows, 80.0) && !in_window(&windows, 100.0) && in_window(&windows, 150.0));
        assert!(parse_plant(Some("20-10")).is_empty() && parse_plant(Some("x")).is_empty());
    }

    #[test]
    fn a_texture_last_read_is_counted_where_it_lies() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        const NON_PIXEL_SHADER_RESOURCE: u32 = 0x40;
        assert_eq!(crate::host::use_class(NON_PIXEL_SHADER_RESOURCE), crate::host::TEXTURE_READ);
        // SAFETY: plain creation of a device and a small texture, which nothing is recorded on.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            if D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).is_err() {
                return;
            }
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 8,
                Height: 8,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R16G16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut texture: Option<ID3D12Resource> = None;
            device
                .unwrap()
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut texture)
                .unwrap();
            let texture = texture.unwrap();
            let read = crate::barriers::shader_read(&texture, crate::host::use_class(NON_PIXEL_SHADER_RESOURCE));
            assert!(matches!(read, Some(None)), "read with no barrier");
            assert!(matches!(crate::barriers::shader_read(&texture, 0x4), Some(Some(_))), "a target: two barriers");
            assert!(crate::barriers::shader_read(&texture, 0x400).is_none(), "a copy's destination is not read");
        }
    }

    #[test]
    fn counts_of_two_frames_are_not_compared() {
        let mut across = segment(0, 1, &[10]);
        across.before.0 = 4;
        let (hits, spanned) = judge(&[0, 9], 5, &[across]);
        assert!(hits.is_empty());
        assert_eq!(spanned, 1);
    }

    #[test]
    fn a_frame_read_makes_the_programs_of_its_segment_suspects() {
        let mut book = Book::default();
        for name in ["a", "b", "c"] {
            book.names.names.push(name.to_owned());
        }
        frame_of(&mut book.frames, 5).segments.push(segment(0, 1, &[0, 1]));
        frame_of(&mut book.frames, 5).segments.push(segment(1, 2, &[2]));
        frame_of(&mut book.frames, 5).end = Some(2);
        assert!(read(&mut book, 5, &[0, 6, 6]), "texels at the frame's end: a watch arms");
        assert!(book.suspects.contains(&0) && book.suspects.contains(&1));
        assert!(!book.suspects.contains(&2), "a segment that wrote nothing names nobody");
        assert_eq!((book.with_some, book.at_end, book.in_segments), (1, 6, 6));
        assert!(book.frames.is_empty());
    }

    /// On the card: the count pass over a 64 x 48 texture of halves with 7 texels that hold a
    /// NaN or an infinity (in either component) and 100 more whose first component is not
    /// zero. The count goes to the slot asked for and to no other; the control is the planted
    /// form, which must count the 100 as well (and of the bad ones those with a first component).
    #[test]
    #[ignore = "needs a D3D12 card: run through with-gpu.sh"]
    fn hardware_the_count_finds_the_bad_texels_and_only_them() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        const W: u32 = 64;
        const H: u32 = 48;
        const NAN: u16 = 0x7E00;
        const INF: u16 = 0x7C00;
        const NEG_INF: u16 = 0xFC00;
        const ONE: u16 = 0x3C00;
        let mut texels = vec![[0u16; 2]; (W * H) as usize];
        for i in 0..100usize {
            texels[i * 7 + 3] = [ONE, 0];
        }
        // The bad ones: three with a bad first component, four with a bad second one (first 0).
        let bad: [(usize, [u16; 2]); 7] = [
            (1, [NAN, 0]),
            (2, [INF, ONE]),
            (5, [NEG_INF, NAN]),
            (W as usize * 10 + 9, [0, NAN]),
            (W as usize * 20 + 63, [0, INF]),
            (W as usize * 47, [0, NEG_INF]),
            (W as usize * 47 + 63, [0, NAN]),
        ];
        for (at, v) in bad {
            assert_eq!(texels[at], [0, 0], "a bad texel on one of the hundred");
            texels[at] = v;
        }
        let planted = texels.iter().filter(|t| t[0] & 0x7FFF != 0).count() as u32;
        assert_eq!(planted, 103);
        // SAFETY: plain device creation, command recording and readback on a local device.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.unwrap();
            let card = make_card(&device).expect("the count pass");
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(W),
                Height: H,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R16G16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let default = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut texture: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&default, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut texture)
                .unwrap();
            let texture = texture.unwrap();
            let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0u64;
            device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut fp), None, None, Some(&mut total));
            let upload_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: total,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let upload_heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
            let mut upload: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(&upload_heap, D3D12_HEAP_FLAG_NONE, &upload_desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut upload)
                .unwrap();
            let upload = upload.unwrap();
            let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut data)).unwrap();
            for y in 0..H as usize {
                let row = data.cast::<u8>().add(fp.Offset as usize + y * fp.Footprint.RowPitch as usize).cast::<[u16; 2]>();
                std::ptr::copy_nonoverlapping(texels[y * W as usize..].as_ptr(), row, W as usize);
            }
            upload.Unmap(0, None);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.ResourceBarrier(&[crate::host::transition(
                &texture,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
            let heap = heap_for(&card, &device, &texture).expect("a view of the texture");
            let buffer = &card.buffers[0];
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&card.root);
            list.SetPipelineState(&card.pso);
            list.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
            list.SetComputeRootUnorderedAccessView(2, buffer.GetGPUVirtualAddress());
            // Slot 3: the count. Slot 5: the planted control. Slot 9: the first 20 rows only
            // (the part in use is smaller than the texture).
            for (slot, plant, height) in [(3u32, 0u32, H), (5, 1, H), (9, 0, 20)] {
                let words = [W, height, slot, plant];
                list.SetComputeRoot32BitConstants(0, 4, words.as_ptr().cast(), 0);
                list.Dispatch(W.div_ceil(GROUP), height.div_ceil(GROUP), 1);
            }
            list.ResourceBarrier(&[crate::host::transition(
                buffer,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            list.CopyBufferRegion(&card.readbacks[0], 0, buffer, 0, u64::from(SLOTS) * 4);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.Signal(&fence, 1).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);
            let counts = read_counts(&card.readbacks[0]).expect("the counts read back");
            assert_eq!(counts[3], 7, "the bad texels");
            assert_eq!(counts[5], planted, "the control: every texel with a first component");
            assert_eq!(counts[9], 4, "the bad texels of the first 20 rows");
            let others: u64 = counts.iter().enumerate().filter(|(i, _)| ![3, 5, 9].contains(i)).map(|(_, c)| u64::from(*c)).sum();
            assert_eq!(others, 0, "no other slot is written");
        }
    }
}
