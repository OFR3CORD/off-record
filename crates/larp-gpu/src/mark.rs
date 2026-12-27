//! "Mark a picture fault": a key that keeps the next frames of the game, so
//! that a fault nobody could make happen in a test can be looked at.
//!
//! The press is always too late for a flash of one frame, so the frames
//! AFTER it are kept ([`FRAMES`], about a second): while a fault is there it
//! comes back with the next shot. Three pictures of each frame, at half size
//! (every second texel of every second row, nothing averaged):
//!
//! - `in`: the colour the upscaler is given (with Ray Reconstruction on, the
//!   colour going into it): the title's lighting and our programs, nothing of
//!   the upscaler. HDR, as R11G11B10_FLOAT.
//! - `out`: the colour the upscaler made. HDR, the same format.
//! - `shown`: the picture handed to the present, without the interface's own
//!   planes and the layer's panels. As R10G10B10A2_UNORM (an HDR10 picture
//!   keeps its PQ values).
//!
//! A blotch in `in` is the lighting's; one in `out` alone the upscaler's; one
//! in `shown` alone comes from the picture steps after it. If it is in none
//! of them, it was in a generated frame: only the title's own are kept.
//!
//! Of the first frame the other inputs of Ray Reconstruction are kept too
//! (`guide-<name>`, [`Guide`]): half size, RGBA16F as they are, a texel that
//! is no number with them; the depth as R32_FLOAT.
//!
//! Beside them `state.txt`: what the upscaler was told for each frame, what
//! changes with the hours (the card's memory, the textures moved), and the
//! texels that are no numbers in what the upscaler read. Its summary goes
//! into the log too. No name, path or setting stands in it. The pictures stay in
//! their folder and go nowhere.
//!
//! **Not pressed it costs no frame anything.** One small shader is made on a
//! thread of its own when the title makes its upscaler ([`begin`]): made at the
//! first press, the driver took 9 s for it, and the frames wanted had gone by.
//! No buffer and no descriptor are made until the first press. The frame's hooks (`crate::dlss`
//! `dispatch`, `Host::present`) read one flag ([`on`]) and go on.
//!
//! **Pressed.** A thread of its own makes the buffers, sets the flag, waits
//! until the frames are recorded and have run on the card, and writes the
//! files. The frame's threads only record: a small dispatch that packs the
//! picture into a buffer on the card, and that buffer's copy into the PC's
//! memory. Nothing waits for them.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use crate::barriers::{ACCESS_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS};
use crate::host::HostList;
use crate::hostmem::Pool;

/// Frames kept by a press, with less free memory in the PC, and with little
/// (30 frames take 270 MB, 5 take 45, the guides of the first 40).
const FRAMES: usize = 30;
const FEWER: usize = 10;
const FEW: usize = 5;
/// The PC's free memory from which all are kept, and from which [`FEWER`].
const ENOUGH: u64 = 3 << 29;
const LITTLE: u64 = 500 << 20;
/// Presses a run keeps frames for.
const MOST: u32 = 10;
/// Free space the disk must have beside what a press writes.
const DISK_SPARE: u64 = 2 << 30;
/// How long the frames are waited for (a title that stands presents none),
/// and the card.
const RECORD_FOR: Duration = Duration::from_secs(6);
const CARD_FOR: Duration = Duration::from_secs(5);

/// The pictures of a frame.
const IN: usize = 0;
const OUT: usize = 1;
const SHOWN: usize = 2;
const NAMES: [&str; 3] = ["in", "out", "shown"];

/// Bytes the shader says of a picture ahead of it: [`Head`].
const HEAD: u64 = 32;
/// Views of a picture: itself, the motion vectors, the exposure.
const VIEWS: usize = 3;
const GROUP: u32 = 8;

/// The flag bits of the constants: packed as 10-bit UNORM; the motion
/// vectors are counted too; the exposure is said; four halves a texel as they
/// are; the first component's own 32 bits.
const UNORM: u32 = 1;
const MOTION: u32 = 2;
const EXPOSURE: u32 = 4;
const WIDE: u32 = 8;
const BITS: u32 = 16;

/// An input of Ray Reconstruction beside the colour: its name in the files.
pub(crate) type Guide<'a> = (&'static str, &'a ID3D12Resource);
/// The most of them kept.
const GUIDES: usize = 15;

/// Whether frames are being kept: all the frame's hooks read.
static ON: AtomicBool = AtomicBool::new(false);
/// A press is being served, from the key to the last file.
static BUSY: AtomicBool = AtomicBool::new(false);
static MARKS: AtomicU32 = AtomicU32::new(0);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// Textures the compaction has moved since the start (`crate::mips`).
static MOVED: AtomicU64 = AtomicU64::new(0);
/// The upscaler's dispatch at which its history last started anew.
static RESET_AT: AtomicU64 = AtomicU64::new(0);

/// Whether frames are being kept now. The callers' hooks do nothing else
/// while it is false.
#[inline]
pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}

/// `n` textures were moved out of sparse heaps.
pub(crate) fn moved(n: u64) {
    MOVED.fetch_add(n, Relaxed);
}

/// The upscaler's history started anew at `dispatch`.
pub(crate) fn reset(dispatch: u64) {
    RESET_AT.store(dispatch, Relaxed);
}

/// What the upscaler was told for a frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Told {
    pub(crate) dispatch: u64,
    /// Ray Reconstruction (else Super Resolution).
    pub(crate) reconstruction: bool,
    pub(crate) reset: bool,
    pub(crate) pre_exposure: f32,
    pub(crate) frame_ms: f32,
    pub(crate) jitter: [f32; 2],
    pub(crate) render: [u32; 2],
    pub(crate) output: [u32; 2],
}

/// A frame's row of `state.txt`: what was told, when, and how many
/// dispatches the history was old.
#[derive(Clone, Copy, Debug, Default)]
struct Row {
    frame: u64,
    at_ms: f64,
    told: Told,
    history: u64,
}

/// Where a picture lies in its buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Place {
    /// The texels read, and those kept.
    area: [u32; 2],
    kept: [u32; 2],
}

impl Place {
    fn of(area: [u32; 2]) -> Place {
        Place { area, kept: area.map(|n| n.div_ceil(2)) }
    }

    fn bytes(&self) -> u64 {
        u64::from(self.kept[0]) * u64::from(self.kept[1]) * 4
    }

    /// The bytes of a guide's picture: four halves a texel.
    fn wide(&self) -> u64 {
        self.bytes() * 2
    }
}

/// What a press keeps while it is served.
struct Session {
    pass: &'static Pass,
    frames: usize,
    began: Instant,
    views: ID3D12DescriptorHeap,
    places: [Place; 3],
    /// A picture on the card: the heads of all frames, then the texels.
    scratch: [Option<ID3D12Resource>; 3],
    /// In the PC's memory: of each frame its head, then its texels.
    back: [Option<ID3D12Resource>; 3],
    /// The first frame's guides: a picture on the card, all of them in the
    /// PC's memory, and the names of those recorded.
    guides: Option<[ID3D12Resource; 2]>,
    guided: Vec<(&'static str, bool)>,
    /// Frames the upscaler was given, and those presented.
    given: Vec<Row>,
    shown: Vec<Row>,
    /// Pictures not kept, and why (said once each).
    without: Vec<String>,
}

// SAFETY: D3D12 objects are free-threaded; the rest is plain data under
// `SESSION`'s lock.
unsafe impl Send for Session {}

impl Session {
    fn done(&self) -> bool {
        self.shown.len() >= self.frames && (self.scratch[IN].is_none() || self.given.len() >= self.frames)
    }

    fn without(&mut self, why: String) {
        if !self.without.contains(&why) {
            self.without.push(why);
        }
    }
}

const ROOT: &str = "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=3)), UAV(u0)";

/// Non-finite is tested on the bits, as in `crate::dlss::sanitize`.
const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    uint2 area;
    uint2 kept;
    uint head;
    uint pixels;
    uint flags;
    uint number;
};
Texture2D<float4> picture : register(t0);
Texture2D<float4> motion : register(t1);
Texture2D<float4> exposure : register(t2);
RWByteAddressBuffer o : register(u0);

bool non_finite(float3 v)
{
    return any((asuint(v) & 0x7F800000u) == 0x7F800000u);
}

uint packed_float(float3 v)
{
    uint3 h = f32tof16(min(max(v, 0.0), 65000.0));
    return (h.x >> 4) | (h.y >> 4) << 11 | (h.z >> 5) << 22;
}

// A half's bits as the value has them, no numbers and infinities too.
uint halves(float2 v)
{
    uint2 h = f32tof16(v);
    return h.x | h.y << 16;
}

uint packed_unorm(float3 v)
{
    uint3 n = uint3(saturate(v) * 1023.0 + 0.5);
    return n.x | n.y << 10 | n.z << 20 | 3u << 30;
}

[RootSignature(LARP_MARK_ROOT)]
[numthreads(8, 8, 1)]
void larp_mark(uint3 id : SV_DispatchThreadID)
{
    if (any(id.xy >= kept))
        return;
    if (all(id.xy == 0u))
    {
        o.Store(head, number);
        o.Store(head + 4u, (flags & 4u) != 0u ? asuint(exposure.Load(int3(0, 0, 0)).x) : 0u);
    }
    uint3 bad = 0u;
    for (uint k = 0u; k < 4u; k++)
    {
        uint2 at = id.xy * 2u + uint2(k & 1u, k >> 1);
        if (any(at >= area))
            continue;
        float4 whole = picture.Load(int3(at, 0));
        float3 v = whole.rgb;
        if ((flags & 24u) != 0u && k == 0u)
        {
            uint texel = id.y * kept.x + id.x;
            if ((flags & 8u) != 0u)
                o.Store2(pixels + 8u * texel, uint2(halves(whole.xy), halves(whole.zw)));
            else
                o.Store(pixels + 4u * texel, asuint(whole.x));
        }
        bool no_number = non_finite(v);
        bad.x += no_number ? 1u : 0u;
        bad.y += !no_number && any(v < 0.0) ? 1u : 0u;
        if ((flags & 2u) != 0u)
            bad.z += non_finite(float3(motion.Load(int3(at, 0)).xy, 0.0)) ? 1u : 0u;
        if (k == 0u && (flags & 24u) == 0u)
        {
            // (a texel that is no number is kept as 0 and counted)
            float3 seen = no_number ? 0.0 : v;
            o.Store(pixels + 4u * (id.y * kept.x + id.x), (flags & 1u) != 0u ? packed_unorm(seen) : packed_float(seen));
        }
    }
    if (bad.x != 0u)
        o.InterlockedAdd(head + 8u, bad.x);
    if (bad.y != 0u)
        o.InterlockedAdd(head + 12u, bad.y);
    if (bad.z != 0u)
        o.InterlockedAdd(head + 16u, bad.z);
}
"#;

fn source() -> String {
    format!("#define LARP_MARK_ROOT \"{ROOT}\"\n{SOURCE}")
}

/// What the shader says of a picture: its number (the frame's place plus
/// one, 0: it never ran), the exposure texture's value, and the texels of
/// the whole picture that are no numbers, that are negative, and the motion
/// vectors that are no numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Head {
    number: u32,
    exposure: f32,
    no_number: u32,
    negative: u32,
    motion_no_number: u32,
}

impl Head {
    fn read(bytes: &[u8]) -> Head {
        let word = |i: usize| bytes.get(i * 4..i * 4 + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        Head {
            number: word(0),
            exposure: f32::from_bits(word(1)),
            no_number: word(2),
            negative: word(3),
            motion_no_number: word(4),
        }
    }
}

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// Made beside the picture ([`begin`]).
static PASS: crate::beside::Beside<Pass> = crate::beside::Beside::new();
/// How long a press waits for it where it is not there yet.
const PASS_FOR: Duration = Duration::from_secs(20);

/// Has the pass made, once, on a thread of its own.
pub(crate) fn begin() {
    PASS.begin("picture mark: its pass", || {
        let device = &crate::host::host()?.device;
        make_pass(device).map_err(|e| tracing::warn!(error = %e, "picture mark: its pass was not made")).ok()
    });
}

/// The pass, waited for on the mark's own thread.
fn pass() -> Option<&'static Pass> {
    begin();
    let until = Instant::now() + PASS_FOR;
    while PASS.get().is_none() && !PASS.failed() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    PASS.get()
}

fn make_pass(device: &ID3D12Device) -> windows::core::Result<Pass> {
    let code = crate::host::compile(&source(), s!("larp_mark"), s!("cs_5_1"))?;
    // SAFETY: bytecode with its root signature in it, alive through the calls.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code)?;
        let pipeline = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })?;
        Ok(Pass { root, pipeline })
    }
}

/// The format a shader reads a picture of `format` in, and whether it holds
/// UNORM values; none for one that is no colour.
fn view_format(format: DXGI_FORMAT) -> Option<(DXGI_FORMAT, bool)> {
    Some(match format {
        DXGI_FORMAT_R11G11B10_FLOAT => (format, false),
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => (DXGI_FORMAT_R16G16B16A16_FLOAT, false),
        DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT => (DXGI_FORMAT_R32G32B32A32_FLOAT, false),
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => (DXGI_FORMAT_R16G16_FLOAT, false),
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => (DXGI_FORMAT_R32G32_FLOAT, false),
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => (DXGI_FORMAT_R32_FLOAT, false),
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_FLOAT => (DXGI_FORMAT_R16_FLOAT, false),
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => (DXGI_FORMAT_R10G10B10A2_UNORM, true),
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => {
            (DXGI_FORMAT_R8G8B8A8_UNORM, true)
        }
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => {
            (DXGI_FORMAT_B8G8R8A8_UNORM, true)
        }
        _ => return None,
    })
}

/// The format a shader reads a guide of `format` in, and whether its first
/// component's own bits are kept (the depth).
pub(crate) fn guide_format(format: DXGI_FORMAT) -> Option<(DXGI_FORMAT, bool)> {
    Some(match format {
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => (DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, true),
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => (DXGI_FORMAT_R24_UNORM_X8_TYPELESS, true),
        DXGI_FORMAT_D32_FLOAT => (DXGI_FORMAT_R32_FLOAT, true),
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_R8G8_UNORM => (format, false),
        _ => (view_format(format)?.0, false),
    })
}

/// How many frames a press keeps with `free` bytes of the PC's memory
/// available (not known: as with little).
fn frames_for(free: Option<u64>) -> usize {
    match free {
        Some(free) if free >= ENOUGH => FRAMES,
        Some(free) if free >= LITTLE => FEWER,
        _ => FEW,
    }
}

/// What a press does with `marks` kept before it in this run: its number,
/// or none once they are used up.
fn next_mark(marks: u32) -> Option<u32> {
    (marks < MOST).then_some(marks + 1)
}

/// The key was pressed: the next frames are kept in a new folder in
/// `folder`. Does nothing but start a thread; a press while one is served
/// is not another: it leaves that one as it is, and a line says so.
pub fn press(folder: PathBuf) {
    if !taken() {
        return say("mark.busy");
    }
    let started = std::thread::Builder::new().name("larp-mark".into()).spawn(move || {
        serve(&folder);
        BUSY.store(false, Relaxed);
    });
    if started.is_err() {
        BUSY.store(false, Relaxed);
    }
}

/// Whether this press is the one served from now on (no other is).
fn taken() -> bool {
    !BUSY.swap(true, Relaxed)
}

fn say(key: &str) {
    crate::overlay::toast(larp_core::i18n::text(key));
}

/// One press, on the mark's own thread.
fn serve(folder: &Path) {
    let Some(number) = next_mark(MARKS.load(Relaxed)) else {
        tracing::info!(most = MOST, "picture mark: not kept, this run's marks are used up");
        return say("mark.none_left");
    };
    let pressed = Instant::now();
    let free = crate::host::available_physical_ram();
    let frames = frames_for(free);
    let free_mb = free.unwrap_or(0) >> 20;
    let session = match prepare(frames, folder) {
        Ok(session) => session,
        Err(why) => {
            tracing::warn!(why, "picture mark: not kept");
            return say("mark.failed");
        }
    };
    MARKS.store(number, Relaxed);
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let folder = folder.join(format!("mark-{seconds}-{number}"));
    let before = summary(free_mb);
    say("mark.recording");
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
    let began = Instant::now();
    ON.store(true, Relaxed);
    tracing::info!(ready_ms = pressed.elapsed().as_secs_f64() * 1000.0, frames, free_mb, "picture mark: recording");
    while ON.load(Relaxed) && began.elapsed() < RECORD_FOR {
        std::thread::sleep(Duration::from_millis(10));
    }
    ON.store(false, Relaxed);
    let Some(session) = SESSION.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    // (a list recorded into last is sent a frame or two later; its picture's number tells whether it ran)
    std::thread::sleep(Duration::from_millis(250));
    let (last, since) = (crate::host::started(), Instant::now());
    while crate::host::finished() < last && since.elapsed() < CARD_FOR {
        std::thread::sleep(Duration::from_millis(5));
    }
    let written = write(&session, &folder, &before);
    // (what the lists named is held by them until they are reset; this lets go of ours once all has run)
    crate::host::retire(session);
    match written {
        Ok((files, bytes)) => {
            tracing::info!(folder = %folder.display(), files, mb = bytes >> 20, "picture mark {number}: saved. {before}");
            crate::overlay::toast(&larp_core::i18n::format("mark.saved", &[&number, &MOST]));
        }
        Err(e) => {
            tracing::warn!(folder = %folder.display(), error = %e, "picture mark {number}: not saved");
            say("mark.failed");
        }
    }
}

/// The session's buffers, made on the mark's thread.
fn prepare(frames: usize, folder: &Path) -> Result<Session, String> {
    let mut steps = Steps::new();
    let host = crate::host::host().ok_or("no host device")?;
    let device = &host.device;
    let pass = pass().ok_or("its pass was not made")?;
    steps.done("the pass");
    let (render, output) = crate::dlss::sizes();
    let shown = crate::host::output_size().ok_or("no picture has been presented yet")?;
    let given = render.iter().chain(&output).all(|&n| n != 0);
    let places = [Place::of(render), Place::of(output), Place::of(shown)];
    let kept = [given, given, true];
    let bytes: u64 = (0..3).filter(|&k| kept[k]).map(|k| (HEAD + places[k].bytes()) * frames as u64).sum();
    std::fs::create_dir_all(folder).map_err(|e| format!("the folder {}: {e}", folder.display()))?;
    if free_disk(folder).is_some_and(|free| free < bytes + DISK_SPARE) {
        return Err(format!("the disk has too little free space for {} MB", bytes >> 20));
    }
    steps.done("the folder");
    let made = |e: windows::core::Error| format!("a buffer: {e}");
    let mut scratch = [None, None, None];
    let mut back = [None, None, None];
    for k in (0..3).filter(|&k| kept[k]) {
        scratch[k] = Some(buffer(device, heads(frames) + places[k].bytes(), D3D12_HEAP_TYPE_DEFAULT).map_err(made)?);
        steps.done("a buffer on the card");
        back[k] = Some(buffer(device, (HEAD + places[k].bytes()) * frames as u64, D3D12_HEAP_TYPE_READBACK).map_err(made)?);
        steps.done("a buffer in the PC's memory");
    }
    let guides = if given && crate::dlss::rr::ready() {
        let one = HEAD + places[IN].wide();
        let on_card = buffer(device, one, D3D12_HEAP_TYPE_DEFAULT).map_err(made)?;
        let in_pc = buffer(device, one * GUIDES as u64, D3D12_HEAP_TYPE_READBACK).map_err(made)?;
        steps.done("the guides' buffers");
        Some([on_card, in_pc])
    } else {
        None
    };
    let views = views(device, frames).map_err(|e| format!("a descriptor heap: {e}"))?;
    steps.done("the descriptor heap");
    steps.say();
    let mut without = Vec::new();
    if !given {
        without.push("in, out: no DLSS upscaling has run in this session of the game".to_owned());
    }
    Ok(Session {
        pass,
        frames,
        began: Instant::now(),
        views,
        places,
        scratch,
        back,
        guides,
        guided: Vec::new(),
        given: Vec::with_capacity(frames),
        shown: Vec::with_capacity(frames),
        without,
    })
}

/// How long each step of a mark's making took: said in one line, so that a
/// recording that starts late names what it waited for.
struct Steps {
    last: Instant,
    all: Vec<(&'static str, f64)>,
}

impl Steps {
    fn new() -> Steps {
        Steps { last: Instant::now(), all: Vec::new() }
    }

    fn done(&mut self, step: &'static str) {
        let now = Instant::now();
        self.all.push((step, (now - self.last).as_secs_f64() * 1000.0));
        self.last = now;
    }

    fn say(&self) {
        let line: Vec<String> = self.all.iter().map(|(step, ms)| format!("{step} {ms:.1}")).collect();
        tracing::info!("picture mark: made ready, ms: {}", line.join(", "));
    }
}

fn heads(frames: usize) -> u64 {
    HEAD * frames as u64
}

fn views(device: &ID3D12Device, frames: usize) -> windows::core::Result<ID3D12DescriptorHeap> {
    // SAFETY: plain creation of a shader-visible heap.
    unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: ((frames * 3 + GUIDES) * VIEWS) as u32,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })
    }
}

/// A buffer of ours: on the card, written by shaders, or in the PC's memory
/// for the CPU to read. Its bytes are 0 at first.
fn buffer(device: &ID3D12Device, bytes: u64, kind: D3D12_HEAP_TYPE) -> windows::core::Result<ID3D12Resource> {
    let on_card = kind == D3D12_HEAP_TYPE_DEFAULT;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if on_card { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let state = if on_card { D3D12_RESOURCE_STATE_COMMON } else { D3D12_RESOURCE_STATE_COPY_DEST };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a committed buffer.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }?;
    let made = made.ok_or_else(windows::core::Error::empty)?;
    #[cfg(not(test))]
    crate::hostmem::committed(Pool::Diagnostics, &heap, &made);
    #[cfg(test)]
    let _ = Pool::Diagnostics;
    Ok(made)
}

/// The bytes free to us on the disk of `folder`.
fn free_disk(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt as _;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(folder: *const u16, ours: *mut u64, all: *mut u64, free: *mut u64) -> i32;
    }
    let name: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: a name ending in 0 and one out pointer; the others may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// A picture to be packed: the texture, in a layout shaders read, its place
/// and what is read beside it.
struct Source<'a> {
    texture: &'a ID3D12Resource,
    motion: Option<&'a ID3D12Resource>,
    exposure: Option<&'a ID3D12Resource>,
}

/// Where a packed picture goes: the buffer on the card, the head's and the
/// texels' places in it and the texels' bytes, the buffer in the PC's memory
/// and the picture's place in that, the descriptors' slot, and the number.
struct Way<'a> {
    scratch: &'a ID3D12Resource,
    head: u64,
    pixels: u64,
    bytes: u64,
    back: &'a ID3D12Resource,
    at: u64,
    slot: usize,
    number: u32,
}

/// Records picture `kind` of frame `at` into `list`: packed into its scratch
/// buffer, and that copied into the frame's place in the PC's memory. The
/// list is left with our heap, root signature and pipeline. Err: why it is
/// not kept.
fn record(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    s: &Session,
    kind: usize,
    at: usize,
    source: &Source,
) -> Result<(), String> {
    let (Some(scratch), Some(back)) = (&s.scratch[kind], &s.back[kind]) else {
        return Err("no buffer".to_owned());
    };
    let place = s.places[kind];
    let way = Way {
        scratch,
        head: heads(at),
        pixels: heads(s.frames),
        bytes: place.bytes(),
        back,
        at: (HEAD + place.bytes()) * at as u64,
        slot: at * 3 + kind,
        number: at as u32 + 1,
    };
    let described = |texture: &ID3D12Resource| {
        // SAFETY: a live resource.
        let d = unsafe { texture.GetDesc() };
        let plain = d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.SampleDesc.Count == 1;
        (d, plain.then(|| view_format(d.Format)).flatten())
    };
    let (desc, Some((format, unorm))) = described(source.texture) else {
        return Err("no plain colour texture".to_owned());
    };
    if desc.Width < u64::from(place.area[0]) || desc.Height < place.area[1] {
        return Err(format!("the texture is {}x{}, smaller than the picture", desc.Width, desc.Height));
    }
    // The motion vectors are counted where they have the picture's size.
    let motion = source.motion.and_then(|m| {
        let (d, f) = described(m);
        (d.Width >= u64::from(place.area[0]) && d.Height >= place.area[1]).then_some(())?;
        Some((m, f?.0))
    });
    let exposure = source.exposure.and_then(|e| Some((e, described(e).1?.0)));
    let flags = (if unorm { UNORM } else { 0 })
        | (if motion.is_some() { MOTION } else { 0 })
        | (if exposure.is_some() { EXPOSURE } else { 0 });
    pack(device, list, s, place, &way, [Some((source.texture, format)), motion, exposure], flags);
    Ok(())
}

/// The first frame's guide `n` into `list`, as [`record`] does a picture (the
/// buffer on the card is the same for all: the counts in its head are not
/// read, only the number). Ok: whether its first component's bits are kept.
fn record_guide(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    s: &Session,
    n: usize,
    texture: &ID3D12Resource,
) -> Result<bool, String> {
    let Some([scratch, back]) = s.guides.as_ref().filter(|_| n < GUIDES) else { return Err("no buffer".to_owned()) };
    let place = s.places[IN];
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && desc.SampleDesc.Count == 1;
    let Some((format, bits)) = plain.then(|| guide_format(desc.Format)).flatten() else {
        return Err(format!("format {} is none it reads", desc.Format.0));
    };
    if desc.Width < u64::from(place.area[0]) || desc.Height < place.area[1] {
        return Err(format!("the texture is {}x{}, smaller than the picture", desc.Width, desc.Height));
    }
    let bytes = if bits { place.bytes() } else { place.wide() };
    let at = (HEAD + place.wide()) * n as u64;
    let way = Way { scratch, head: 0, pixels: HEAD, bytes, back, at, slot: s.frames * 3 + n, number: n as u32 + 1 };
    pack(device, list, s, place, &way, [Some((texture, format)), None, None], if bits { BITS } else { WIDE });
    Ok(bits)
}

/// Packs `views`' first texture by the pass and copies it where `way` says.
fn pack(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    s: &Session,
    place: Place,
    way: &Way,
    views: [Option<(&ID3D12Resource, DXGI_FORMAT)>; VIEWS],
    flags: u32,
) {
    let &Way { scratch, head, pixels, bytes, back, at, slot, number } = way;
    let words: [u32; 8] =
        [place.area[0], place.area[1], place.kept[0], place.kept[1], head as u32, pixels as u32, flags, number];
    let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let from = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list; descriptors of this picture alone in our heap; live resources the
    // caller keeps until the list has run; a buffer that is in the common state at the list's
    // start, is promoted by its first use and moved explicitly from there (as
    // `crate::dlss::sanitize`'s counts).
    unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let slot = slot * VIEWS;
        let cpu = s.views.GetCPUDescriptorHandleForHeapStart().ptr;
        for (i, view) in views.iter().enumerate() {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: view.map_or(DXGI_FORMAT_R32_FLOAT, |(_, format)| format),
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            let to = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (slot + i) * step };
            device.CreateShaderResourceView(view.map(|(texture, _)| texture), Some(&desc), to);
        }
        list.SetDescriptorHeaps(&[Some(s.views.clone())]);
        list.SetComputeRootSignature(&s.pass.root);
        list.SetPipelineState(&s.pass.pipeline);
        list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        let table = s.views.GetGPUDescriptorHandleForHeapStart().ptr + (slot * step) as u64;
        list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table });
        list.SetComputeRootUnorderedAccessView(2, scratch.GetGPUVirtualAddress());
        list.Dispatch(place.kept[0].div_ceil(GROUP), place.kept[1].div_ceil(GROUP), 1);
        list.ResourceBarrier(&[crate::host::transition(scratch, ua, from)]);
        list.CopyBufferRegion(back, at, scratch, head, HEAD);
        list.CopyBufferRegion(back, at + HEAD, scratch, pixels, bytes);
        list.ResourceBarrier(&[crate::host::transition(scratch, from, ua)]);
    }
}

fn keep(list: &HostList, s: &Session, kind: usize) {
    list.keep(&s.views);
    list.keep(&s.pass.root);
    list.keep(&s.pass.pipeline);
    if let (Some(scratch), Some(back)) = (&s.scratch[kind], &s.back[kind]) {
        list.keep(scratch);
        list.keep(back);
    }
}

/// The other inputs of Ray Reconstruction for the frame [`before`] gave
/// place `at`, in a layout shaders read: kept of a mark's first frame.
pub(crate) fn guides(at: usize, list: &HostList, state: &mut crate::draw::State, given: &[Guide]) {
    let Some(host) = crate::host::host().filter(|_| at == 0) else { return };
    let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = session.as_mut().filter(|s| s.guides.is_some() && s.guided.is_empty()) else { return };
    crate::cardzones::own(list, "layer: a marked picture");
    for &(name, texture) in given {
        match record_guide(&host.device, &list.list, s, s.guided.len(), texture) {
            Ok(bits) => s.guided.push((name, bits)),
            Err(why) => s.without(format!("guide-{name}: {why}")),
        }
    }
    list.keep(&s.views);
    list.keep(&s.pass.root);
    list.keep(&s.pass.pipeline);
    for buffer in s.guides.iter().flatten() {
        list.keep(buffer);
    }
    state.after_foreign(list);
}

/// The upscaler is about to read `color`, `motion` and `exposure` (host
/// textures in a layout shaders read): the frame's `in` is recorded into its
/// list, and the frame's place given for [`after`]. The title's state is set
/// again by its next draw.
pub(crate) fn before(
    list: &HostList,
    state: &mut crate::draw::State,
    color: &ID3D12Resource,
    motion: &ID3D12Resource,
    exposure: Option<&ID3D12Resource>,
    told: Told,
) -> Option<usize> {
    let host = crate::host::host()?;
    let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let s = session.as_mut()?;
    let at = s.given.len();
    if at >= s.frames || s.scratch[IN].is_none() {
        return None;
    }
    if [told.render, told.output] != [s.places[IN].area, s.places[OUT].area] {
        s.without("in, out: a frame with another render or output size than at the press".to_owned());
        return None;
    }
    crate::cardzones::own(list, "layer: a marked picture");
    let source = Source { texture: color, motion: Some(motion), exposure };
    if let Err(why) = record(&host.device, &list.list, s, IN, at, &source) {
        s.without(format!("in: {why}"));
    }
    keep(list, s, IN);
    state.after_foreign(list);
    let history = told.dispatch.saturating_sub(RESET_AT.load(Relaxed));
    s.given.push(Row { frame: crate::frame::current(), at_ms: since(s.began), told, history });
    Some(at)
}

/// The upscaler has written `out` (in the unordered access layout) for the
/// frame [`before`] gave the place of.
pub(crate) fn after(at: usize, list: &HostList, state: &mut crate::draw::State, out: &ID3D12Resource, reset: bool) {
    let Some(host) = crate::host::host() else { return };
    let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = session.as_mut() else { return };
    let Some(row) = s.given.get_mut(at) else { return };
    row.told.reset = reset;
    if reset {
        row.history = 0;
    }
    crate::cardzones::own(list, "layer: a marked picture");
    let [read, unread] = crate::barriers::around(out, [0; 6], LAYOUT_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE);
    crate::barriers::record_on(list, &[read]);
    let recorded = record(&host.device, &list.list, s, OUT, at, &Source { texture: out, motion: None, exposure: None });
    crate::barriers::record_on(list, &[unread]);
    if let Err(why) = recorded {
        s.without(format!("out: {why}"));
    }
    keep(list, s, OUT);
    state.after_foreign(list);
    finish(s);
}

/// The picture `picture` of `size` texels is about to be presented by
/// `list`, a list of the layer's own that sets its state anew after this.
pub(crate) fn shown(list: &HostList, picture: &crate::resource::HostTexture, size: [u32; 2]) {
    let Some(host) = crate::host::host() else { return };
    let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = session.as_mut() else { return };
    let at = s.shown.len();
    if at >= s.frames {
        return;
    }
    if at == 0 && Place::of(size).bytes() <= s.places[SHOWN].bytes() {
        // (a first plane smaller than the swap chain, scaled up as it is shown)
        s.places[SHOWN] = Place::of(size);
    }
    if size != s.places[SHOWN].area {
        s.without("shown: a frame with another size than at the press".to_owned());
        return;
    }
    let (read, unread) = crate::barriers::bracket(picture, ACCESS_SHADER_RESOURCE);
    crate::barriers::record_on(list, &read);
    let source = Source { texture: &picture.texture, motion: None, exposure: None };
    let recorded = record(&host.device, &list.list, s, SHOWN, at, &source);
    crate::barriers::record_on(list, &unread);
    if let Err(why) = recorded {
        s.without(format!("shown: {why}"));
    }
    keep(list, s, SHOWN);
    let row = Row { frame: crate::queue::presented(), at_ms: since(s.began), ..Row::default() };
    s.shown.push(row);
    finish(s);
}

fn finish(s: &Session) {
    if s.done() {
        ON.store(false, Relaxed);
    }
}

fn since(then: Instant) -> f64 {
    then.elapsed().as_secs_f64() * 1000.0
}

/// What changes with the hours, in a line: for the log and `state.txt`.
fn summary(pc_free_mb: u64) -> String {
    let (used, budget) = crate::cardmem::figures().map_or((0, 0), |f| (f.used >> 20, f.budget >> 20));
    let [taken, fell_back] = crate::dlss::rr::counts();
    format!(
        "hours since the start {:.2}; PC memory free {pc_free_mb} MB; card memory {used} of {budget} MB; textures moved so far \
         {}; Ray Reconstruction asked {}, frames it took {taken}, frames it fell back {fell_back}; frame generation by \
         Streamline {}",
        up_seconds() / 3600.0,
        MOVED.load(Relaxed),
        crate::dlss::rr::asked(),
        crate::slfg::live(),
    )
}

/// Seconds since the process was made.
fn up_seconds() -> f64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: our own process and four out pointers.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user) }.is_err() {
        return 0.0;
    }
    let made = u64::from(made.dwHighDateTime) << 32 | u64::from(made.dwLowDateTime);
    // (100 ns since 1601; 11,644,473,600 s before 1970)
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    (now + 11_644_473_600.0 - made as f64 * 1e-7).max(0.0)
}

/// `bytes` from `at` on of a read-back buffer the card has written.
fn read(buffer: &ID3D12Resource, at: u64, bytes: u64) -> windows::core::Result<Vec<u8>> {
    let mut data = std::ptr::null_mut();
    let (at, bytes) = (at as usize, bytes as usize);
    // SAFETY: a read-back buffer of ours that holds them, mapped while they are copied out.
    unsafe {
        buffer.Map(0, Some(&D3D12_RANGE { Begin: at, End: at + bytes }), Some(&mut data))?;
        let copied = std::slice::from_raw_parts(data.cast::<u8>().add(at), bytes).to_vec();
        buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(copied)
    }
}

/// The header of a DDS file (with its DX10 part) for a picture of `texel`
/// bytes a texel.
fn dds(size: [u32; 2], format: DXGI_FORMAT, texel: u32) -> Vec<u8> {
    let mut words = vec![0x2053_4444u32, 124, 0x100F, size[1], size[0], size[0] * texel, 0, 1];
    words.extend([0; 11]);
    // The pixel format: 32 bytes, a four-character code, `DX10`.
    words.extend([32, 4, 0x3031_5844, 0, 0, 0, 0, 0]);
    words.extend([0x1000, 0, 0, 0, 0]);
    // The format, a 2D texture, no flags, one of it, no alpha said.
    words.extend([format.0 as u32, 3, 0, 1, 0]);
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Writes what the session kept into `folder`: the files, and their bytes.
fn write(s: &Session, folder: &Path, summary: &str) -> std::io::Result<(usize, u64)> {
    std::fs::create_dir_all(folder)?;
    let (mut files, mut bytes) = (0, 0u64);
    let mut heads: [Vec<Option<Head>>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for kind in [IN, OUT, SHOWN] {
        let format = if kind == SHOWN { DXGI_FORMAT_R10G10B10A2_UNORM } else { DXGI_FORMAT_R11G11B10_FLOAT };
        let count = if kind == SHOWN { s.shown.len() } else { s.given.len() };
        let one = HEAD + s.places[kind].bytes();
        for at in 0..count {
            let Some(back) = &s.back[kind] else { break };
            let data = read(back, one * at as u64, one).map_err(std::io::Error::other)?;
            let head = Head::read(&data);
            let ran = head.number == at as u32 + 1;
            heads[kind].push(ran.then_some(head));
            if !ran {
                continue;
            }
            let mut file = std::fs::File::create(folder.join(format!("{}-{at:02}.dds", NAMES[kind])))?;
            file.write_all(&dds(s.places[kind].kept, format, 4))?;
            file.write_all(&data[HEAD as usize..])?;
            files += 1;
            bytes += data.len() as u64;
        }
    }
    let mut said = String::new();
    for (n, &(name, bits)) in s.guided.iter().enumerate() {
        let Some([_, back]) = &s.guides else { break };
        let (place, one) = (s.places[IN], HEAD + s.places[IN].wide());
        let (format, texel, size) = if bits {
            (DXGI_FORMAT_R32_FLOAT, 4, place.bytes())
        } else {
            (DXGI_FORMAT_R16G16B16A16_FLOAT, 8, place.wide())
        };
        let data = read(back, one * n as u64, HEAD + size).map_err(std::io::Error::other)?;
        let number = Head::read(&data).number;
        said += &format!("guide-{name}: {}\n", if number == n as u32 + 1 { "kept" } else { "not run in time" });
        if number != n as u32 + 1 {
            continue;
        }
        let mut file = std::fs::File::create(folder.join(format!("guide-{name}.dds")))?;
        file.write_all(&dds(place.kept, format, texel))?;
        file.write_all(&data[HEAD as usize..])?;
        files += 1;
        bytes += data.len() as u64;
    }
    std::fs::write(folder.join("state.txt"), text(s, &heads, summary) + "\n" + &said)?;
    Ok((files + 1, bytes))
}

/// `state.txt`.
fn text(s: &Session, heads: &[Vec<Option<Head>>; 3], summary: &str) -> String {
    use std::fmt::Write as _;
    let mut t = String::new();
    let head = |kind: usize, at: usize| heads[kind].get(at).copied().flatten();
    let _ = writeln!(t, "Off Record picture mark, {} frames asked", s.frames);
    let _ = writeln!(t, "{summary}");
    let _ = writeln!(
        t,
        "in-NN: the colour given to the upscaler. out-NN: the colour it made. shown-NN: the picture presented, without the \
         interface. Half size, every second texel. in and out of one number belong together; shown is counted by itself and \
         is up to three frames apart (compare the frame numbers and the times)."
    );
    for why in &s.without {
        let _ = writeln!(t, "NOT KEPT: {why}");
    }
    let _ = writeln!(
        t,
        "\nNN frame at_ms upscaler dispatch reset frames_since_reset pre_exposure exposure told_ms measured_ms jitter_x jitter_y \
         in_no_number in_negative motion_no_number out_no_number"
    );
    let mut earlier: Option<f64> = None;
    for (at, row) in s.given.iter().enumerate() {
        let (i, o) = (head(IN, at), head(OUT, at));
        let count = |n: Option<u32>| n.map_or("-".to_owned(), |n| n.to_string());
        let _ = writeln!(
            t,
            "{at:02} {} {:.1} {} {} {} {} {} {} {:.2} {} {:.3} {:.3} {} {} {} {}",
            row.frame,
            row.at_ms,
            if row.told.reconstruction { "RR" } else { "SR" },
            row.told.dispatch,
            u8::from(row.told.reset),
            row.history,
            row.told.pre_exposure,
            i.map_or("-".to_owned(), |h| h.exposure.to_string()),
            row.told.frame_ms,
            earlier.map_or("-".to_owned(), |e| format!("{:.2}", row.at_ms - e)),
            row.told.jitter[0],
            row.told.jitter[1],
            count(i.map(|h| h.no_number)),
            count(i.map(|h| h.negative)),
            count(i.map(|h| h.motion_no_number)),
            count(o.map(|h| h.no_number)),
        );
        earlier = Some(row.at_ms);
    }
    let _ = writeln!(t, "\nshown: NN frame at_ms");
    for (at, row) in s.shown.iter().enumerate() {
        let ran = if head(SHOWN, at).is_some() { "" } else { " (not run in time)" };
        let _ = writeln!(t, "{at:02} {} {:.1}{ran}", row.frame, row.at_ms);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Before the first press: the flag every hook reads is down and nothing of ours exists.
    #[test]
    fn nothing_is_made_before_the_key() {
        assert!(!on());
        assert!(PASS.get().is_none());
        assert!(SESSION.lock().expect("no test holds it").is_none());
        assert_eq!(MARKS.load(Relaxed), 0);
    }

    /// Two quick presses: the second is told so and is not served; the first one's end frees the key.
    #[test]
    fn a_second_press_leaves_the_first_alone() {
        assert!(taken());
        assert!(!taken() && !taken());
        assert!(!on() && MARKS.load(Relaxed) == 0 && SESSION.lock().expect("no test holds it").is_none());
        BUSY.store(false, Relaxed);
        assert!(taken());
        BUSY.store(false, Relaxed);
    }

    /// Every hook of the frame's threads stands behind the flag, so that a frame without a
    /// press runs none of this module but the reading of it.
    #[test]
    fn every_hook_is_behind_the_flag() {
        for (file, hooks) in [(include_str!("dlss.rs"), ["mark::before(", "mark::after(", "mark::guides("]), (include_str!("host.rs"), ["mark::shown("; 3])]
        {
            for hook in hooks {
                let mut at = 0;
                let mut found = 0;
                while let Some(next) = file[at..].find(hook) {
                    let here = at + next;
                    let ahead = &file[here.saturating_sub(700)..here];
                    let behind = if hook != "mark::before(" && hook != "mark::shown(" { "if let Some(at) = marked" } else { "crate::mark::on()" };
                    assert!(ahead.contains(behind), "{hook} at byte {here} is not behind {behind}");
                    found += 1;
                    at = here + hook.len();
                }
                assert!(found > 0, "{hook}: no such hook");
            }
        }
    }

    #[test]
    fn little_memory_keeps_fewer_frames() {
        assert_eq!(frames_for(Some(8 << 30)), FRAMES);
        assert_eq!(frames_for(Some(3 << 29)), FRAMES);
        assert_eq!(frames_for(Some((3 << 29) - 1)), FEWER);
        // (what the first runs had: 642, 929 and 1012 MB)
        assert_eq!([642, 929, 1012].map(|mb| frames_for(Some(mb << 20))), [FEWER; 3]);
        assert_eq!(frames_for(Some(500 << 20)), FEWER);
        assert_eq!(frames_for(Some(499 << 20)), FEW);
        assert_eq!(frames_for(None), FEW);
    }

    #[test]
    fn a_run_has_ten_marks() {
        assert_eq!(next_mark(0), Some(1));
        assert_eq!(next_mark(9), Some(10));
        assert_eq!(next_mark(10), None);
    }

    #[test]
    fn a_picture_is_kept_at_half_size() {
        let p = Place::of([1712, 960]);
        assert_eq!((p.kept, p.bytes()), ([856, 480], 856 * 480 * 4));
        assert_eq!(Place::of([5, 1]).kept, [3, 1]);
    }

    #[test]
    fn a_dds_header_has_its_size_and_format() {
        let h = dds([856, 480], DXGI_FORMAT_R11G11B10_FLOAT, 4);
        assert_eq!(h.len(), 148);
        let word = |i: usize| u32::from_le_bytes(h[i * 4..i * 4 + 4].try_into().expect("four bytes"));
        assert_eq!((&h[..4], word(1), word(3), word(4)), (&b"DDS "[..], 124, 480, 856));
        assert_eq!((word(19), &h[84..88], word(32)), (32, &b"DX10"[..], 26));
    }

    #[test]
    fn the_shader_compiles() {
        if let Err(e) = crate::host::compile(&source(), s!("larp_mark"), s!("cs_5_1")) {
            panic!("the mark's shader did not compile: {e}");
        }
    }

    /// R11G11B10_FLOAT to its three values, as the reader of the files does it.
    fn unpacked(w: u32) -> [f32; 3] {
        let part = |bits: u32, mantissa: u32| {
            let (e, m) = (bits >> mantissa, (bits & ((1 << mantissa) - 1)) as f32 / (1 << mantissa) as f32);
            if e == 0 { m * 2f32.powi(-14) } else { (1.0 + m) * 2f32.powi(e as i32 - 15) }
        };
        [part(w & 0x7FF, 6), part(w >> 11 & 0x7FF, 6), part(w >> 22, 5)]
    }

    /// On the card: a 50 x 34 picture of halves with known values far above 1, three texels that
    /// are no numbers and two negative ones, through the pass and back, as a frame records it.
    /// The kept texels are those of every second column and row, HDR values with them; the
    /// counts are of the whole picture. A second frame's picture lies in its own buffer.
    #[test]
    #[ignore = "needs a D3D12 card: run through with-gpu.sh"]
    fn hardware_a_picture_comes_back_as_it_was() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        const W: u32 = 50;
        const H: u32 = 34;
        const ROW: usize = 512;
        // Half floats: 1.0 is 0x3C00; the value of a texel names it.
        let half = |v: f32| -> u16 {
            if v == 0.0 {
                return 0;
            }
            let bits = v.to_bits();
            ((bits >> 16 & 0x8000) | (((bits >> 23 & 0xFF) as i32 - 112) as u32) << 10 | (bits >> 13 & 0x3FF)) as u16
        };
        let value = |x: u32, y: u32| [1.0 + x as f32, 64.0 * (1.0 + y as f32), 0.25];
        // SAFETY: plain device creation, command recording and readback on a local device.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let texture = |format| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(W),
                    Height: H,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made)
                    .expect("a texture");
                made.expect("a texture")
            };
            let color = texture(DXGI_FORMAT_R16G16B16A16_FLOAT);
            let up = {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: (ROW * H as usize) as u64,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() };
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut made)
                    .expect("an upload buffer");
                made.expect("an upload buffer")
            };
            let mut to = std::ptr::null_mut();
            up.Map(0, None, Some(&mut to)).expect("mapped");
            for y in 0..H {
                for x in 0..W {
                    let mut v = value(x, y).map(half);
                    match (x, y) {
                        (1, 0) => v[0] = 0x7E00,
                        (3, 5) => v[1] = 0x7C00,
                        // (one of those kept: it comes back as 0)
                        (4, 4) => v[2] = 0xFC00,
                        (7, 7) | (48, 32) => v[0] = 0xBC00,
                        _ => {}
                    }
                    to.cast::<u8>().add(y as usize * ROW + x as usize * 8).cast::<[u16; 4]>().write([v[0], v[1], v[2], 0x3C00]);
                }
            }
            up.Unmap(0, None);
            let place = Place::of([W, H]);
            let frames = 2;
            let pass: &'static Pass = Box::leak(Box::new(make_pass(&device).expect("the pass")));
            let make = |bytes, kind| buffer(&device, bytes, kind).expect("a buffer");
            let session = Session {
                pass,
                frames,
                began: Instant::now(),
                views: views(&device, frames).expect("a heap"),
                places: [place; 3],
                scratch: [Some(make(heads(frames) + place.bytes(), D3D12_HEAP_TYPE_DEFAULT)), None, None],
                back: [Some(make((HEAD + place.bytes()) * frames as u64, D3D12_HEAP_TYPE_READBACK)), None, None],
                guides: Some([
                    make(HEAD + place.wide(), D3D12_HEAP_TYPE_DEFAULT),
                    make((HEAD + place.wide()) * GUIDES as u64, D3D12_HEAP_TYPE_READBACK),
                ]),
                guided: Vec::new(),
                given: Vec::new(),
                shown: Vec::new(),
                without: Vec::new(),
            };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            let into = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&color),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&up),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                            Width: W,
                            Height: H,
                            Depth: 1,
                            RowPitch: ROW as u32,
                        },
                    },
                },
            };
            list.CopyTextureRegion(&into, 0, 0, 0, &from, None);
            list.ResourceBarrier(&[crate::host::transition(
                &color,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
            // The picture stands in for the motion vectors and the exposure too.
            let whole = Source { texture: &color, motion: Some(&color), exposure: Some(&color) };
            record(&device, &list, &session, IN, 0, &whole).expect("recorded");
            record(&device, &list, &session, IN, 1, &Source { motion: None, exposure: None, ..whole }).expect("recorded");
            assert!(record(&device, &list, &session, OUT, 0, &whole).is_err(), "a picture with no buffer is not recorded");
            for n in 0..2 {
                assert_eq!(record_guide(&device, &list, &session, n, &color), Ok(false));
            }
            assert!(record_guide(&device, &list, &session, GUIDES, &color).is_err());
            list.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).expect("a list"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            queue.Signal(&fence, 1).expect("signalled");
            fence.SetEventOnCompletion(1, Default::default()).expect("waited");
            // A guide comes back with every bit it had, what is no number too, in its own place.
            for n in 0..2u64 {
                let one = HEAD + place.wide();
                let data = read(&session.guides.as_ref().expect("made")[1], one * n, one).expect("read back");
                assert_eq!(Head::read(&data).number, n as u32 + 1);
                for y in 0..place.kept[1] {
                    for x in 0..place.kept[0] {
                        let i = HEAD as usize + ((y * place.kept[0] + x) * 8) as usize;
                        let got: [u16; 4] = std::array::from_fn(|c| u16::from_le_bytes([data[i + c * 2], data[i + c * 2 + 1]]));
                        let mut want = value(x * 2, y * 2).map(half);
                        match (x * 2, y * 2) {
                            (4, 4) => want[2] = 0xFC00,
                            (48, 32) => want[0] = 0xBC00,
                            _ => {}
                        }
                        assert_eq!(got, [want[0], want[1], want[2], 0x3C00], "guide {n}, {x} {y}");
                    }
                }
            }
            let back = session.back[IN].as_ref().expect("made");
            for at in 0..frames {
                let data = read(back, (HEAD + place.bytes()) * at as u64, HEAD + place.bytes()).expect("read back");
                let head = Head::read(&data);
                assert_eq!(head.number, at as u32 + 1);
                assert_eq!((head.no_number, head.negative), (3, 2), "frame {at}");
                // (of the first two components: the infinity in the third is not one)
                assert_eq!((head.motion_no_number, head.exposure), if at == 0 { (2, 1.0) } else { (0, 0.0) });
                for y in 0..place.kept[1] {
                    for x in 0..place.kept[0] {
                        let i = HEAD as usize + ((y * place.kept[0] + x) * 4) as usize;
                        let got = unpacked(u32::from_le_bytes(data[i..i + 4].try_into().expect("four bytes")));
                        let mut want = value(x * 2, y * 2);
                        match (x * 2, y * 2) {
                            (4, 4) => want = [0.0; 3],
                            (48, 32) => want[0] = 0.0,
                            _ => {}
                        }
                        for c in 0..3 {
                            // Six bits of mantissa, cut: up to a 64th lower, never higher.
                            assert!(got[c] <= want[c] && got[c] >= want[c] * (1.0 - 1.0 / 32.0), "{x} {y}: {got:?} for {want:?}");
                        }
                    }
                }
            }
        }
    }
}
