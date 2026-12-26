//! Non-finite texels in the colour and motion vectors DLSS reads: counted, and with
//! `LARP_DLSS_SANITIZE=1` cleaned into copies DLSS reads in their place.
//!
//! A NaN or infinity in either input is spread by DLSS over its block and kept in its
//! temporal history: it shows as small black squares or blooms that fade over a few frames
//! (near the sun, on car paint, on glass). Whether our inputs carry any is the question this
//! answers first: one pass a frame reads both inputs and counts their non-finite texels (and
//! the colour's negative ones) into a buffer of ours, read back every so many passes ([`Pace`])
//! and logged when the counts change (`DLSS: non-finite input texels`).
//!
//! `LARP_DLSS_SANITIZE`:
//! - unset or `count`: count only; DLSS reads the title's own inputs.
//! - `1` / `on` / `clean`: the same pass also writes copies with non-finite texels made 0 (and
//!   the colour's negative ones 0) and DLSS reads those. A guard, not a fix: what writes the
//!   non-finite texels is the root cause, so it stays opt-in.
//! - `0` / `off`: no pass.
//!
//! Ported from Vertex Engine by proneon (911761c,
//! `dlss/sanitize.rs`), adapted from tequila by recompdev (bb52363, `LARP_DLSS_SANITIZE`),
//! GPL-3.0-or-later. The counters and the count-only mode are ours.
//! - Each kind keeps a ring of [`RING`] copies, so frames in flight (FG 3x/4x) never clean
//!   into a copy DLSS still reads.
//! - Colour and motion vectors go through one pass: one barrier batch, one heap bind, one
//!   pipeline bind, one `after_foreign`.
//! - Only float formats are read; UNORM inputs cannot hold NaN and pass through untouched.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

const GROUP: u32 = 8;
/// Copies per kind: more than the frames in flight (FG 3x/4x), so no frame cleans into a copy
/// DLSS still reads.
const RING: usize = 4;
const HEAPS: usize = 16;
/// Colour SRV + UAV, then motion vectors SRV + UAV.
const VIEWS: u32 = 4;
const PASS_VIEWS: usize = 2;
const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
/// Constant flag bits: the colour (negative texels counted, and made 0 when cleaning), and
/// the copy written.
const COLOR: u32 = 1;
const WRITE: u32 = 2;
/// `LARP_NAN_WHO_PLANT`'s control: non-zero motion vectors counted as bad ones.
const PLANT: u32 = 4;
/// The counts buffer's dwords: colour texels non-finite, colour texels negative, motion vector
/// texels non-finite.
const COUNTS: usize = 3;
/// The passes between two readbacks of the counts, and between two lines of the log at the
/// least. The readback read is the one [`READBACKS`] readbacks old (more than the frames in
/// flight, so finished on the card).
struct Pace {
    read: u64,
    say: u64,
}
/// Without a watch: a line where a readback shows other counts than the one before.
const CALM: Pace = Pace { read: 240, say: 240 };
/// With the watch of their writer on (`LARP_NAN_WHO`, `super::nanwho::counted`): the counts are
/// known here about 120 to 150 passes after their pass, three to five seconds, so that a burst
/// of some seconds still wakes it.
const WATCHED: Pace = Pace { read: 30, say: 600 };
const READBACKS: usize = 4;

/// The pace of this run.
fn pace() -> &'static Pace {
    if super::nanwho::on() { &WATCHED } else { &CALM }
}

const ROOT: &str = "RootConstants(num32BitConstants=3, b0), DescriptorTable(SRV(t0, numDescriptors=1), \
                    UAV(u0, numDescriptors=1)), UAV(u1)";

/// Non-finite is tested on the bits (exponent all ones), which no float optimisation of the
/// compiler can fold away.
const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    uint width;
    uint height;
    uint flags;
};
Texture2D<float4> source_in : register(t0);
RWTexture2D<float4> clean_out : register(u0);
RWByteAddressBuffer counts : register(u1);

bool4 non_finite(float4 v)
{
    return (asuint(v) & 0x7F800000u) == 0x7F800000u;
}

[RootSignature(LARP_SANITIZE_ROOT)]
[numthreads(8, 8, 1)]
void larp_dlss_sanitize(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height)
        return;
    bool color = (flags & 1u) != 0u;
    float4 v = source_in.Load(int3(id.xy, 0));
    bool4 bad = non_finite(v);
    bool4 negative = color && !bad && v < 0.0;
    if (any(bad))
        counts.InterlockedAdd(color ? 0u : 8u, 1u);
    if (any(negative))
        counts.InterlockedAdd(4u, 1u);
    // (LARP_NAN_WHO_PLANT, the control of crate::dlss::nanwho: a motion vector that is not
    // zero is counted as a bad one; it is never cleaned)
    if ((flags & 4u) != 0u && !color && !any(bad) && (asuint(v.x) & 0x7FFFFFFFu) != 0u)
        counts.InterlockedAdd(8u, 1u);
    if ((flags & 2u) != 0u)
        clean_out[id.xy] = (bad || negative) ? 0.0 : v;
}
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Color,
    Vectors,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    Count,
    Clean,
}

fn parse_mode(v: Option<&str>) -> Mode {
    match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("1" | "on" | "true" | "yes" | "clean") => Mode::Clean,
        _ => Mode::Count,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(std::env::var("LARP_DLSS_SANITIZE").ok().as_deref());
        tracing::info!(
            mode = ?mode,
            "DLSS: non-finite colour and motion vector texels are counted (LARP_DLSS_SANITIZE=1 also cleans them \
             before DLSS, 0 turns the pass off)"
        );
        mode
    })
}

fn source() -> String {
    format!("#define LARP_SANITIZE_ROOT \"{ROOT}\"\n{SOURCE}")
}

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

static MADE: OnceLock<Option<Pass>> = OnceLock::new();

fn make_for_device(device: &ID3D12Device) -> Option<Pass> {
    let code = match crate::host::compile(&source(), s!("larp_dlss_sanitize"), s!("cs_5_1")) {
        Ok(code) => code,
        Err(e) => {
            tracing::warn!(error = %e, "DLSS: the input count/clean shader did not compile; inputs bound as they are");
            return None;
        }
    };
    // SAFETY: bytecode with its root signature in it.
    let made = unsafe {
        device.CreateRootSignature::<ID3D12RootSignature>(0, &code).and_then(|root| {
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            let pso = device.CreateComputePipelineState::<ID3D12PipelineState>(&desc)?;
            Ok(Pass { root, pso })
        })
    };
    match made {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "DLSS: the input count/clean pipeline was not made; inputs bound as they are");
            None
        }
    }
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    MADE.get_or_init(|| make_for_device(device)).as_ref()
}

/// Float view format of a texture that can carry NaN/Inf, or `None` for UNORM/other.
pub(super) fn float_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R11G11B10_FLOAT => DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_FLOAT => DXGI_FORMAT_R16_FLOAT,
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    kind: Kind,
    format: DXGI_FORMAT,
    size: [u32; 2],
}

struct Slot {
    key: Key,
    next: usize,
    textures: Vec<ID3D12Resource>,
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Slot {}

static POOL: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
struct Heaps(Vec<ID3D12DescriptorHeap>);
// SAFETY: D3D12 descriptor heaps are free-threaded; slots are handed out round-robin.
unsafe impl Send for Heaps {}
static HEAP_LIST: Mutex<Heaps> = Mutex::new(Heaps(Vec::new()));
static NEXT_HEAP: AtomicUsize = AtomicUsize::new(0);

fn make_texture(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain committed resource creation in REST state.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, REST, None, &mut made) }.ok()?;
    let made = made?;
    crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
    Some(made)
}

fn make_buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 256,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if kind == D3D12_HEAP_TYPE_DEFAULT {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain committed buffer creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.ok()?;
    made
}

fn pixels(size: [u32; 2]) -> u64 {
    u64::from(size[0]) * u64::from(size[1])
}

/// Reuse a pooled copy when it covers `source` and is at most 2x its texels.
fn reusable(have: [u32; 2], source: [u32; 2]) -> bool {
    have[0] >= source[0] && have[1] >= source[1] && pixels(have) <= 2 * pixels(source)
}

fn acquire_output(list: &crate::host::HostList, device: &ID3D12Device, key: Key) -> Option<ID3D12Resource> {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) =
        pool.iter_mut().find(|s| s.key.kind == key.kind && s.key.format == key.format && reusable(s.key.size, key.size))
    {
        let tex = slot.textures[slot.next % slot.textures.len()].clone();
        slot.next = slot.next.wrapping_add(1);
        return Some(tex);
    }
    let (old, kept): (Vec<Slot>, Vec<Slot>) = std::mem::take(&mut *pool).into_iter().partition(|s| s.key.kind == key.kind);
    *pool = kept;
    if !old.is_empty() {
        // Retired copies live until this list has run on the card.
        list.hold(Box::new(old));
    }
    let textures = (0..RING).map(|_| make_texture(device, key.size, key.format)).collect::<Option<Vec<_>>>()?;
    let first = textures[0].clone();
    pool.push(Slot { key, next: 1, textures });
    Some(first)
}

fn acquire_heap(device: &ID3D12Device) -> Option<ID3D12DescriptorHeap> {
    let mut heaps = HEAP_LIST.lock().unwrap_or_else(|e| e.into_inner());
    while heaps.0.len() < HEAPS {
        // SAFETY: plain shader-visible CBV/SRV/UAV descriptor heap creation.
        let made = unsafe {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .ok()?;
        heaps.0.push(made);
    }
    Some(heaps.0[NEXT_HEAP.fetch_add(1, Relaxed) % HEAPS].clone())
}

fn area(render: [u32; 2], source: [u32; 2]) -> [u32; 2] {
    [render[0].min(source[0]), render[1].min(source[1])]
}

/// The counts on the card (a buffer of ours, never cleared: totals since the start) and the
/// readbacks they are copied into.
struct Counter {
    buffer: ID3D12Resource,
    readbacks: Vec<ID3D12Resource>,
    passes: u64,
    copies: u64,
    /// The counts last read back, and those the log's line last said.
    seen: [u32; COUNTS],
    said: [u32; COUNTS],
}
// SAFETY: D3D12 resources are free-threaded; the counter is used under its lock.
unsafe impl Send for Counter {}

static COUNTER: Mutex<Option<Option<Counter>>> = Mutex::new(None);

fn make_counter(device: &ID3D12Device) -> Option<Counter> {
    // (a buffer is made in the common state; its first use in a list promotes it to unordered
    // access, and it decays back to common after each list)
    let buffer = make_buffer(device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON)?;
    let readbacks = (0..READBACKS)
        .map(|_| make_buffer(device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST))
        .collect::<Option<Vec<_>>>()?;
    Some(Counter { buffer, readbacks, passes: 0, copies: 0, seen: [0; COUNTS], said: [0; COUNTS] })
}

/// The counts in readback `r` (written [`READBACKS`] readbacks ago, so finished on the card).
fn read_counts(r: &ID3D12Resource) -> Option<[u32; COUNTS]> {
    let range = D3D12_RANGE { Begin: 0, End: COUNTS * 4 };
    let mut data: *mut c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer of 256 bytes, mapped for reading the first COUNTS dwords.
    unsafe {
        r.Map(0, Some(&range), Some(&mut data)).ok()?;
        let counts = std::ptr::read_unaligned(data.cast::<[u32; COUNTS]>());
        r.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Some(counts)
    }
}

impl Pace {
    /// Whether this pass says the counts in the log: every so many passes, if they are not the
    /// ones last said.
    fn says(&self, passes: u64, seen: [u32; COUNTS], said: [u32; COUNTS]) -> bool {
        passes.is_multiple_of(self.say) && seen != said
    }

    /// Whether this pass copies the counts out.
    fn reads_back(&self, passes: u64) -> bool {
        passes.is_multiple_of(self.read)
    }
}

struct Job<'a> {
    source: &'a ID3D12Resource,
    out: Option<ID3D12Resource>,
    format: DXGI_FORMAT,
    words: [u32; 3],
}

fn plan<'a>(
    list: &crate::host::HostList,
    device: &ID3D12Device,
    input: &'a *mut c_void,
    kind: Kind,
    render: [u32; 2],
    clean: bool,
) -> Option<Job<'a>> {
    if input.is_null() || render[0] == 0 || render[1] == 0 {
        return None;
    }
    // SAFETY: a live host resource borrowed from the caller, not released.
    let source = unsafe { ID3D12Resource::from_raw_borrowed(input) }?;
    // SAFETY: a live D3D12 resource.
    let desc = unsafe { source.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.SampleDesc.Count != 1
        || desc.Width == 0
        || desc.Width > u64::from(u32::MAX)
        || desc.Height == 0
        || (desc.Flags & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE) != D3D12_RESOURCE_FLAG_NONE
    {
        return None;
    }
    let format = float_format(desc.Format)?;
    let size = [desc.Width as u32, desc.Height];
    let out = if clean { Some(acquire_output(list, device, Key { kind, format, size })?) } else { None };
    let [width, height] = area(render, size);
    let planted = kind == Kind::Vectors && super::nanwho::planted();
    let flags = (if kind == Kind::Color { COLOR } else { 0 }) | (if clean { WRITE } else { 0 }) | (if planted { PLANT } else { 0 });
    Some(Job { source, out, format, words: [width, height, flags] })
}

/// Counts the non-finite texels of the colour and motion vectors DLSS is about to read (and the
/// colour's negative ones) in one pass, and with `LARP_DLSS_SANITIZE=1` cleans them into pooled
/// copies: the copies to bind in their place, `None` for an input left as it is.
pub(super) fn record_pair(
    list: &crate::host::HostList,
    state: &mut crate::draw::State,
    color: *mut c_void,
    color_render: [u32; 2],
    vectors: *mut c_void,
    vector_render: [u32; 2],
) -> (Option<*mut c_void>, Option<*mut c_void>) {
    let mode = mode();
    if mode == Mode::Off || (color.is_null() && vectors.is_null()) {
        return (None, None);
    }
    let clean = mode == Mode::Clean;
    let Some(host) = crate::host::host() else {
        return (None, None);
    };
    let device = &host.device;
    let Some(pass) = pass(device) else {
        return (None, None);
    };
    let mut counter = COUNTER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(counter) = counter.get_or_insert_with(|| make_counter(device)).as_mut() else {
        return (None, None);
    };
    let jobs = [
        plan(list, device, &color, Kind::Color, color_render, clean),
        plan(list, device, &vectors, Kind::Vectors, vector_render, clean),
    ];
    if jobs.iter().all(Option::is_none) {
        return (None, None);
    }
    let Some(heap) = acquire_heap(device) else {
        return (None, None);
    };
    counter.passes += 1;
    let copy = pace().reads_back(counter.passes).then(|| {
        let slot = (counter.copies % READBACKS as u64) as usize;
        counter.copies += 1;
        slot
    });
    // The readback about to be written again holds the counts of READBACKS readbacks ago.
    if let Some(slot) = copy
        && counter.copies > READBACKS as u64
        && let Some(counts) = read_counts(&counter.readbacks[slot])
        && counts != counter.seen
    {
        counter.seen = counts;
        // (a watch for their writer wakes on a rise: `LARP_NAN_WHO=watch`)
        super::nanwho::counted(counts[2]);
    }
    if pace().says(counter.passes, counter.seen, counter.said) {
        let counts = counter.seen;
        counter.said = counts;
        tracing::info!(
            colour_non_finite = counts[0],
            colour_negative = counts[1],
            motion_vectors_non_finite = counts[2],
            passes = counter.passes,
            cleaned = clean,
            "DLSS: non-finite input texels (totals since the start, read back a few seconds late)"
        );
    }
    // SAFETY: an open host list; the sources are in NON_PIXEL_SHADER_RESOURCE (`input_resource`);
    // the pooled copies rest in REST and go to unordered access and back; the counts buffer is
    // promoted from common to unordered access by its first use in the list and is moved to
    // copy source and back explicitly.
    unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let cpu = heap.GetCPUDescriptorHandleForHeapStart();
        let gpu = heap.GetGPUDescriptorHandleForHeapStart();
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + i * step };
        let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let mut to_ua = Vec::with_capacity(2);
        let mut to_rest = Vec::with_capacity(2);
        for (i, job) in jobs.iter().enumerate() {
            let Some(job) = job else { continue };
            let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: job.format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(Some(job.source), Some(&srv), at(i * PASS_VIEWS));
            let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: job.format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 },
                },
            };
            // (count only: a null view, which the shader does not write)
            device.CreateUnorderedAccessView(job.out.as_ref(), None::<&ID3D12Resource>, Some(&uav), at(i * PASS_VIEWS + 1));
            if let Some(out) = &job.out {
                to_ua.push(crate::host::transition(out, REST, ua));
                to_rest.push(crate::host::transition(out, ua, REST));
            }
        }
        let raw_list = &list.list;
        if !to_ua.is_empty() {
            raw_list.ResourceBarrier(&to_ua);
        }
        raw_list.SetDescriptorHeaps(&[Some(heap.clone())]);
        raw_list.SetComputeRootSignature(&pass.root);
        raw_list.SetPipelineState(&pass.pso);
        raw_list.SetComputeRootUnorderedAccessView(2, counter.buffer.GetGPUVirtualAddress());
        for (i, job) in jobs.iter().enumerate() {
            let Some(job) = job else { continue };
            let words = job.words;
            raw_list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            let table = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + (i * PASS_VIEWS * step) as u64 };
            raw_list.SetComputeRootDescriptorTable(1, table);
            raw_list.Dispatch(words[0].div_ceil(GROUP), words[1].div_ceil(GROUP), 1);
        }
        if !to_rest.is_empty() {
            raw_list.ResourceBarrier(&to_rest);
        }
        if let Some(slot) = copy {
            let readback = &counter.readbacks[slot];
            raw_list.ResourceBarrier(&[crate::host::transition(&counter.buffer, ua, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            raw_list.CopyBufferRegion(readback, 0, &counter.buffer, 0, (COUNTS * 4) as u64);
            raw_list.ResourceBarrier(&[crate::host::transition(&counter.buffer, D3D12_RESOURCE_STATE_COPY_SOURCE, ua)]);
            list.keep(readback);
        }
    }
    state.after_foreign(list);
    list.keep(&heap);
    list.keep(&counter.buffer);
    let [color_job, vector_job] = jobs;
    let done = |job: Option<Job>| {
        job.and_then(|job| job.out).map(|out| {
            list.keep(&out);
            out.as_raw()
        })
    };
    (done(color_job), done(vector_job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_compiles() {
        if let Err(e) = crate::host::compile(&source(), s!("larp_dlss_sanitize"), s!("cs_5_1")) {
            panic!("the count/clean shader did not compile: {e}");
        }
    }

    #[test]
    fn counting_is_the_default_and_cleaning_is_asked_for() {
        assert_eq!(parse_mode(None), Mode::Count);
        assert_eq!(parse_mode(Some("count")), Mode::Count);
        assert_eq!(parse_mode(Some(" 1 ")), Mode::Clean);
        assert_eq!(parse_mode(Some("CLEAN")), Mode::Clean);
        assert_eq!(parse_mode(Some("0")), Mode::Off);
        assert_eq!(parse_mode(Some("off")), Mode::Off);
    }

    #[test]
    fn only_float_formats_are_read() {
        assert_eq!(float_format(DXGI_FORMAT_R11G11B10_FLOAT), Some(DXGI_FORMAT_R11G11B10_FLOAT));
        assert_eq!(float_format(DXGI_FORMAT_R16G16B16A16_TYPELESS), Some(DXGI_FORMAT_R16G16B16A16_FLOAT));
        assert_eq!(float_format(DXGI_FORMAT_R16G16_FLOAT), Some(DXGI_FORMAT_R16G16_FLOAT));
        assert_eq!(float_format(DXGI_FORMAT_R8G8B8A8_UNORM), None);
        assert_eq!(float_format(DXGI_FORMAT_R10G10B10A2_UNORM), None);
    }

    #[test]
    fn the_ring_outlasts_three_frames_in_flight_and_readbacks_come_late() {
        const { assert!(RING > 3) };
        assert_eq!(VIEWS as usize, 2 * PASS_VIEWS);
        for pace in [&CALM, &WATCHED] {
            assert!(!pace.reads_back(1));
            assert!(pace.reads_back(pace.read));
            assert!(pace.read * READBACKS as u64 >= 100, "a readback is read after the frames in flight have run");
            assert!(pace.say.is_multiple_of(pace.read));
            // A line only when the counts changed, with the total as last read back; the control:
            // a changed count between two lines' passes says nothing yet.
            assert!(pace.says(pace.say, [0, 0, 7], [0, 0, 0]));
            assert!(!pace.says(pace.say, [0, 0, 7], [0, 0, 7]));
            assert!(!pace.says(pace.say - 1, [0, 0, 7], [0, 0, 0]));
        }
        // Without the watch: read back as before it was there.
        assert_eq!((CALM.read, CALM.say), (240, 240));
        assert!(WATCHED.say >= 600, "the watch's readbacks make no more lines");
    }

    #[test]
    fn a_smaller_input_reuses_copies_within_2x() {
        assert!(reusable([3840, 2160], [3840, 2160]));
        assert!(reusable([3840, 2160], [3440, 1440]));
        assert!(!reusable([2560, 1440], [3840, 2160]));
        assert!(!reusable([3840, 1440], [3440, 1600]));
        assert!(!reusable([3840, 2160], [1920, 1080]));
    }

    #[test]
    fn the_area_stays_inside_the_source() {
        assert_eq!(area([2288, 960], [3440, 1440]), [2288, 960]);
        assert_eq!(area([4000, 2000], [3440, 1440]), [3440, 1440]);
    }
}
