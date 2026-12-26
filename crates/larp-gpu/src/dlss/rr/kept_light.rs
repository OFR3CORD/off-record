//! Ray Reconstruction is told where it keeps an old light (`LARP_RR_KEPT_LIGHT=0`: it is not).
//!
//! Where a light fades and comes back within some twenty frames while the picture stands, Ray
//! Reconstruction can keep the dimmer light of a place for hundreds of frames: a dark patch with
//! soft edges on a floor or a wall, there until the camera moves or the game starts again. The
//! colour it is given is right, and so is all it is told; what it makes of it is not. (Measured
//! 2026-12-25 with the floor's light swung on purpose: 24 % too dark 100 frames after, the same
//! with each guide left out. Super Resolution follows the same swing.)
//!
//! Its responsivity mask (NVIDIA's DLSS-RR guide 3.4.14: positive values make the output more
//! responsive to changes in the input; preset F, the default) cures it, and is raised only where
//! it is needed: after every second evaluation ([`EVERY`]; a look) the colour given and the
//! picture made are averaged in cells of [`CELL`] texels, and the logarithm of their ratio is
//! followed ([`followed`]). Where the two agreed for [`AGREED`] looks and then part, the mask
//! rises ([`raised`]). Everywhere else it is 0, which is no effect. A patch that is there already does
//! not go with the end of the mask's nominal range (1): where a place stays marked it steps up
//! to [`STEPPED`] ([`stepped`]). One that does not follow even so for [`GIVE_UP`] looks is left
//! alone until it has agreed again.
//!
//! Having agreed first is what tells a kept light from a picture that is still being gathered.
//! After a cut, a jump of the camera or where something comes into view Ray Reconstruction starts
//! below the light of sparse rays and climbs for hundreds of frames, and the mask would take away
//! what it has gathered (seen in a run: a window's blinds held at half their light).
//! So a place begins anew with a new history, where its depth or normal is another than at the look
//! before ([`FARTHER`], [`TURNED`]), where it moves on the screen, and all of them where most
//! changed at once. A light that comes on sooner than [`AGREED`] looks after that is not seen.
//!
//! What it costs: a look is one small group of threads a cell (a quarter of the reads of every
//! texel in it), one pass over the cells, and the mask written only in the cells that are raised
//! or just were; with none of them the mask is not touched, and a frame without a look does
//! nothing.
//!
//! Mirrors, glass and still water are left out ([`MATTE`]): what is seen there is sparse rays, and
//! that is what Ray Reconstruction is there for. Polished wood and wet asphalt are looked at: in a
//! plaza by night and an apartment by day the two differ there no more than on rough ground (over
//! 0.08 in 1 to 2 % of the time at every roughness). A light that
//! flickers fast has no steady ratio.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::convert;
use crate::barriers::{ACCESS_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS};
use crate::beside::Beside;
use crate::host::HostList;

/// Texels of the render picture a cell has on a side.
const CELL: u32 = 16;
/// Frames from one look to the next.
const EVERY: u32 = 2;
/// The part of a new look's ratio in the one followed (a sixth a frame).
const FOLLOW: f32 = 11.0 / 36.0;
/// The most one look counts as: a single flash alone hardly marks a place.
const FARTHEST: f32 = 0.5;
/// The logarithm of the ratio from which the mask rises, and at which it is whole.
const FROM: f32 = 0.08;
const WHOLE: f32 = 0.25;
/// Light added to both sides: a place with next to none says nothing.
const FLOOR: f32 = 1e-3;
/// The least roughness of a texel that is looked at, and the least part of them in a cell that counts.
const MATTE: f32 = 0.1;
const MOSTLY: f32 = 0.75;
/// The mask at its highest: the end of its nominal range.
const STRENGTH: f32 = 1.0;
/// How many times [`STRENGTH`] the mask steps up to.
const STEPPED: f32 = 4.0;
/// A cell is marked from this logarithm on. After so many looks of it the mask steps up over as
/// many again; after [`GIVE_UP`] it is taken away (95 of 100 places are healed within 12); for the log a cell was healed if it was marked for [`LASTING`].
const MARKED: f32 = 0.15;
const LASTING: f32 = 4.0;
const GIVE_UP: f32 = 24.0;
/// Only a cell whose followed ratio stayed under [`FROM`] for so many looks on end, in this
/// history and at this place, is marked at all.
const AGREED: f32 = 28.0;
/// A cell shows another place if its mean depth changed by this part of itself or its mean normal
/// by this length from one look to the next (standing pictures: 0.3 % of the cells a frame, by
/// noise and what moves in them; jumps of the camera: 89 to 100 %).
const FARTHER: f32 = 0.2;
const TURNED: f32 = 0.2;
/// It moves if fewer than [`MOSTLY`] of its texels moved less than so many texels since the frame before.
const STILL: f32 = 1.0;

/// The ratio followed, a look on: from the mean light made and given (the shader's own rule).
#[cfg(test)]
fn followed(before: f32, made: f32, given: f32, fresh: bool) -> f32 {
    let now = ((made + FLOOR) / (given + FLOOR)).ln().clamp(-FARTHEST, FARTHEST);
    if fresh { 0.0 } else { before + (now - before) * FOLLOW }
}

/// The mask for the mean of the ratios around, as a part of its highest (the shader's own rule).
#[cfg(test)]
fn raised(ratio: f32) -> f32 {
    let t = ((ratio.abs() - FROM) / (WHOLE - FROM)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How many times its strength the mask has after `lasted` marked looks (the shader's own rule).
#[cfg(test)]
fn stepped(lasted: f32) -> f32 {
    1.0 + (STEPPED - 1.0) * ((lasted - LASTING) / LASTING).clamp(0.0, 1.0)
}

/// A cell's ratio, how long it has been marked and how long it had agreed, a look on (the shader's own rule).
#[cfg(test)]
fn watched([ratio, lasted, agreed]: [f32; 3], made: f32, given: f32, anew: bool) -> [f32; 3] {
    let ratio = followed(ratio, made, given, anew);
    if anew {
        return [0.0; 3];
    }
    let agreed = if agreed >= AGREED { AGREED } else if ratio.abs() < FROM { agreed + 1.0 } else { 0.0 };
    match agreed >= AGREED && ratio.abs() >= MARKED {
        false => [ratio, 0.0, agreed],
        true if lasted + 1.0 > GIVE_UP => [ratio, 0.0, 0.0],
        true => [ratio, lasted + 1.0, agreed],
    }
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=20, b0), DescriptorTable(SRV(t0, numDescriptors=7), UAV(u0, numDescriptors=3)), UAV(u3), UAV(u4), StaticSampler(s0, filter=FILTER_MIN_MAG_LINEAR_MIP_POINT, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
cbuffer Constants : register(b0) {
    uint2 render;
    uint2 output;
    uint2 grid;
    uint fresh;
    uint has_layer;
    float follow;
    float from;
    float whole;
    float strength;
    float least_light;
    float matte;
    float mostly;
    float marked;
    float2 motion_scale;
    float still;
    uint nothing;
};
Texture2D<float4> color_in : register(t0);
Texture2D<float4> made_in : register(t1);
Texture2D<float4> layer_in : register(t2);
Texture2D<float4> normals_in : register(t3);
Texture2D<float2> level_in : register(t4);
Texture2D<float> depth_in : register(t5);
Texture2D<float2> motion_in : register(t6);
SamplerState between : register(s0);
// A cell: the ratio followed (a float's bits), for how many looks it has been marked | had agreed << 16, its mean depth
// (bits) and normal (packed) at the look before.
RWTexture2D<uint4> cells : register(u0);
RWTexture2D<float> mask_out : register(u1);
// A cell's mask, and whether the mask is written there.
RWTexture2D<float2> level_out : register(u2);
// Looks, cells marked (over all looks), cells healed, the most at once, this look's, cells stepped up, given up;
// cells that show another place at this look, and at the one before; nothing; the groups that write the mask (x, y, z).
RWByteAddressBuffer counts : register(u3);
// The cells the mask is written in.
RWByteAddressBuffer listed : register(u4);

float light(float3 c) {
    float l = dot(c, float3(0.25, 0.5, 0.25));
    return isfinite(l) ? clamp(l, 0.0, 65504.0) : 0.0;
}
float light_at(Texture2D<float4> t, float2 texel) {
    uint2 size;
    t.GetDimensions(size.x, size.y);
    return light(t.SampleLevel(between, texel / float2(size), 0.0).rgb);
}
uint packed(float3 n) {
    uint3 u = uint3(round(saturate(n * 0.5 + 0.5) * 1023.0));
    return u.x | u.y << 10 | u.z << 20;
}
float3 unpacked(uint u) { return float3(u & 1023, u >> 10 & 1023, u >> 20 & 1023) / 1023.0 * 2.0 - 1.0; }

groupshared float4 taken_light[64];
groupshared float4 taken_place[64];

// A group a cell: 64 samples, each the mean of four texels of the colour (all of them in a cell of 16) and of the picture made.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void look(uint3 group : SV_GroupID, uint3 id : SV_GroupThreadID, uint at : SV_GroupIndex) {
    uint2 cell = group.xy;
    float2 part = (float2(id.xy) + 0.5) / 8.0;
    float2 a = float2(cell * render / grid), b = float2((cell + 1) * render / grid);
    float2 texel = lerp(a, b, part);
    float given = light_at(color_in, texel);
    if (has_layer != 0) { given += light_at(layer_in, texel); }
    float2 oa = float2(cell * output / grid), ob = float2((cell + 1) * output / grid);
    // (between texels, so that each sample is four of them)
    float made = light_at(made_in, floor(lerp(oa, ob, part) + 0.5));
    int3 one = int3(int2(texel), 0);
    float4 normal = normals_in.Load(one);
    float depth = depth_in.Load(one);
    float2 moved = motion_in.Load(one) * motion_scale;
    taken_light[at] = float4(given, made, normal.w >= matte ? 1.0 : 0.0, dot(moved, moved) < still * still ? 1.0 : 0.0);
    taken_place[at] = float4(all(isfinite(normal.xyz)) ? normal.xyz : 0.0, isfinite(depth) ? depth : 0.0);
    GroupMemoryBarrierWithGroupSync();
    if (at != 0) { return; }
    if (all(cell == 0)) { counts.Store3(40, uint3(0, 1, 1)); }
    float4 sum = 0.0, place = 0.0;
    for (uint i = 0; i < 64; i++) { sum += taken_light[i]; place += taken_place[i]; }
    sum /= 64.0;
    place /= 64.0;
    float now = clamp(log((sum.y + least_light) / (sum.x + least_light)), -FARTHEST, FARTHEST);
    if (sum.z < mostly) { now = 0.0; }
    uint was;
    // Another place than at the look before, or one that moves: it begins anew; and so do all where most changed (a cut nobody told of).
    uint4 old = cells[cell];
    float before = asfloat(old.x), old_depth = asfloat(old.z);
    bool other = !(abs(place.w - old_depth) <= FARTHER * max(abs(place.w), abs(old_depth)) && distance(place.xyz, unpacked(old.w)) <= TURNED);
    if (other) { counts.InterlockedAdd(28, 1, was); }
    uint2 there = uint2(asuint(place.w), packed(place.xyz));
    bool anew = fresh != 0 || other || sum.w < mostly || counts.Load(32) * 2 > grid.x * grid.y;
    if (anew || !isfinite(before)) {
        cells[cell] = uint4(0, 0, there);
        return;
    }
    float ratio = lerp(before, now, follow), had = float(old.y & 0xffff), lasted = 0.0, agreed = float(old.y >> 16);
    agreed = agreed >= AGREED ? AGREED : abs(ratio) < from ? agreed + 1.0 : 0.0;
    if (agreed >= AGREED && abs(ratio) >= marked) {
        lasted = had + 1.0;
        counts.InterlockedAdd(16, 1, was);
        if (lasted == LASTING + 1.0) { counts.InterlockedAdd(20, 1, was); }
        if (lasted > GIVE_UP) {
            counts.InterlockedAdd(24, 1, was);
            lasted = 0.0;
            agreed = 0.0;
        }
    } else if (had >= LASTING) {
        counts.InterlockedAdd(8, 1, was);
    }
    cells[cell] = uint4(asuint(ratio), uint(lasted) | uint(agreed) << 16, there);
}

// A thread a cell: its mask from the cells around, and the list of those the mask is written in.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void level(uint3 id : SV_DispatchThreadID) {
    uint was;
    if (all(id.xy == 0)) {
        uint at_once = counts.Load(16);
        counts.InterlockedAdd(0, 1, was);
        counts.InterlockedAdd(4, at_once, was);
        counts.InterlockedMax(12, at_once, was);
        counts.Store(16, 0);
        counts.Store(32, counts.Load(28));
        counts.Store(28, 0);
    }
    if (any(id.xy >= grid)) { return; }
    float sum = 0.0, lasted = 0.0, near = 0.0;
    [unroll] for (int y = -2; y <= 2; y++) [unroll] for (int x = -2; x <= 2; x++) {
        uint2 c = cells[uint2(clamp(int2(id.xy) + int2(x, y), 0, int2(grid) - 1))].xy;
        float ratio = float(c.y >> 16) >= AGREED ? asfloat(c.x) : 0.0;
        near = max(near, abs(ratio));
        if (abs(x) <= 1 && abs(y) <= 1) {
            sum += ratio;
            lasted = max(lasted, float(c.y & 0xffff));
        }
    }
    float times = 1.0 + (STEPPED - 1.0) * saturate((lasted - LASTING) / LASTING);
    // (the mask is drawn between the cells' values, so a cell is written where any around it may be raised, and once more after)
    bool raised = near > from;
    if (raised || level_out[id.xy].y != 0.0 || fresh != 0) {
        counts.InterlockedAdd(40, 1, was);
        listed.Store(was * 4, id.x | id.y << 16);
    }
    level_out[id.xy] = float2(strength * times * smoothstep(from, whole, abs(sum) / 9.0), raised ? 1.0 : 0.0);
}

[RootSignature(RS)]
[numthreads(16, 16, 1)]
void write_mask(uint3 group : SV_GroupID, uint3 id : SV_GroupThreadID) {
    uint one = listed.Load(group.x * 4);
    uint2 cell = uint2(one & 0xffff, one >> 16), texel = cell * render / grid + id.xy;
    if (any(texel >= (cell + 1) * render / grid)) { return; }
    // (none on what is smooth itself, whatever is around it)
    mask_out[texel] = normals_in[texel].w >= matte ? level_in.SampleLevel(between, (float2(texel) + 0.5) / float2(render), 0.0).x : 0.0;
}
"#;

fn source() -> String {
    format!(
        "#define LASTING {LASTING:?}\n#define GIVE_UP {GIVE_UP:?}\n#define STEPPED {STEPPED:?}\n#define AGREED {AGREED:?}\n#define FARTHEST {FARTHEST:?}\n\
         #define FARTHER {FARTHER:?}\n#define TURNED {TURNED:?}\n{SOURCE}"
    )
}

/// The mask at its highest; 0: off.
fn strength() -> f32 {
    static ASKED: OnceLock<f32> = OnceLock::new();
    *ASKED.get_or_init(|| parse(std::env::var("LARP_RR_KEPT_LIGHT").ok().as_deref()))
}

fn parse(value: Option<&str>) -> f32 {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => 0.0,
        Some(v) => v.parse::<f32>().ok().filter(|v| v.is_finite()).map_or(STRENGTH, |v| v.clamp(0.0, 4.0)),
        None => STRENGTH,
    }
}

struct Made {
    root: ID3D12RootSignature,
    /// `look`, `level`, `write_mask`.
    passes: [ID3D12PipelineState; 3],
    /// The groups of a dispatch, from a buffer.
    groups: ID3D12CommandSignature,
}
// SAFETY: immutable once made.
unsafe impl Send for Made {}
// SAFETY: as above.
unsafe impl Sync for Made {}

static MADE: Beside<Made> = Beside::new();

/// Has the passes made beside the picture, long before the first that wants them.
pub(in crate::dlss) fn begin() {
    if strength() > 0.0 && super::asked() {
        MADE.begin("Ray Reconstruction: the mask against kept light", || {
            let device = &crate::host::host()?.device;
            make(device).map_err(|why| tracing::warn!("Ray Reconstruction: {why}; the mask against kept light is off")).ok()
        });
    }
}

fn make(device: &ID3D12Device) -> Result<Made, String> {
    let source = source();
    let pass = |entry: &str| super::compile_cs(&source, entry).map_err(|e| format!("kept light, {entry}: {e}"));
    let code = [pass("look")?, pass("level")?, pass("write_mask")?];
    // SAFETY: compiled shaders, alive through the creations.
    unsafe {
        let root: ID3D12RootSignature = super::root_signature(device, SOURCE, &code[0]).map_err(|e| format!("kept light: {e}"))?;
        let state = |bytes: &[u8]| -> Result<ID3D12PipelineState, String> {
            device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                    ..Default::default()
                })
                .map_err(|e| format!("kept light: {e}"))
        };
        let passes = [state(&code[0])?, state(&code[1])?, state(&code[2])?];
        let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
        let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
        let mut groups: Option<ID3D12CommandSignature> = None;
        device
            .CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut groups)
            .map_err(|e| format!("kept light: {e}"))?;
        Ok(Made { root, passes, groups: groups.ok_or("kept light: no command signature")? })
    }
}

/// Counts read back: every so many looks, the slot written so many readings before.
const READ_EVERY: u32 = 16;
const SLOTS: u32 = 4;
const COUNTS: u64 = 64;
/// Where the groups that write the mask stand in the counts.
const GROUPS: u64 = 40;
const SAY_EVERY: Duration = Duration::from_secs(60);

struct Kept {
    render: [u32; 2],
    /// The cells' state and their mask; both stay in the unordered access state between looks.
    cells: ID3D12Resource,
    level: ID3D12Resource,
    mask: ID3D12Resource,
    counts: ID3D12Resource,
    listed: ID3D12Resource,
    back: ID3D12Resource,
    mapped: usize,
    frames: u32,
    looks: u32,
    /// The mask holds what a frame made since the last new history.
    whole: bool,
    said: Instant,
    last: [u32; 7],
}
// SAFETY: free-threaded objects and a mapping that lives as long as its buffer, under the lock.
unsafe impl Send for Kept {}
static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn grid(render: [u32; 2]) -> [u32; 2] {
    render.map(|n| n.div_ceil(CELL).max(1))
}

impl Kept {
    fn new(device: &ID3D12Device, render: [u32; 2]) -> Option<Kept> {
        let g = grid(render);
        let cells = convert::texture(device, g, DXGI_FORMAT_R32G32B32A32_UINT).ok()?;
        let level = convert::texture(device, g, DXGI_FORMAT_R16G16_FLOAT).ok()?;
        let mask = convert::texture(device, render, DXGI_FORMAT_R16_FLOAT).ok()?;
        let counts = super::uav_buffer(device, COUNTS)?;
        let listed = super::uav_buffer(device, u64::from(g[0] * g[1]) * 4)?;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: COUNTS * u64::from(SLOTS),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let (mut back, mut data): (Option<ID3D12Resource>, _) = (None, std::ptr::null_mut());
        // SAFETY: a plain read-back buffer, mapped for as long as it lives.
        unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back).ok()?;
            back.as_ref()?.Map(0, None, Some(&mut data)).ok()?;
        }
        Some(Kept {
            render,
            cells,
            level,
            mask,
            counts,
            listed,
            back: back?,
            mapped: data as usize,
            frames: 0,
            looks: 0,
            whole: false,
            said: Instant::now(),
            last: [0; 7],
        })
    }

    /// Reads the counts of some frames ago and says once a minute what was marked since.
    fn say(&mut self, slot: u32) {
        if self.said.elapsed() < SAY_EVERY {
            return;
        }
        // SAFETY: a slot's words in the buffer mapped for its life.
        let now = unsafe { ((self.mapped + (u64::from(slot) * COUNTS) as usize) as *const [u32; 7]).read_volatile() };
        self.said = Instant::now();
        if let Some(line) = told(self.last, now, grid(self.render)) {
            tracing::info!("Ray Reconstruction: {line}");
        }
        self.last = now;
    }
}

/// The minute's line from the counts then and now (looks, cells marked, cells healed, the most at once, one frame's,
/// cells stepped up and given up); none without frames.
fn told(last: [u32; 7], now: [u32; 7], grid: [u32; 2]) -> Option<String> {
    let since = |i: usize| now[i].wrapping_sub(last[i]);
    let looks = since(0);
    let cells = f64::from(grid[0] * grid[1]);
    (looks != 0).then(|| {
        format!(
            "kept light in the last {} frames: {:.2} % of the picture marked on average, {:.1} % the most at once in this \
             run; {} places of {CELL}x{CELL} texels came back to the light given, {} needed the stronger mask, {} were left \
             alone (they differ by nature)",
            looks * EVERY,
            100.0 * f64::from(since(1)) / f64::from(looks) / cells,
            100.0 * f64::from(now[3]) / cells,
            since(2),
            since(5),
            since(6),
        )
    })
}

/// The mask for this frame, made of the frames before (0 everywhere while nothing is raised); none when off, at first
/// and with a new history.
pub(in crate::dlss) fn mask(list: &HostList, render: [u32; 2], reset: bool) -> Option<ID3D12Resource> {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let k = kept.as_mut()?;
    if reset {
        k.whole = false;
    }
    let mask = (k.whole && k.render == render).then(|| k.mask.clone())?;
    list.keep(&mask);
    Some(mask)
}

/// What an evaluation was given (in a layout shaders read) and made (`out`, in the unordered access layout).
pub(in crate::dlss) struct Evaluated<'a> {
    pub color: &'a ID3D12Resource,
    pub layer: Option<&'a ID3D12Resource>,
    /// World normals, roughness in the fourth component.
    pub normals: &'a ID3D12Resource,
    pub depth: &'a ID3D12Resource,
    /// Texels from this frame to the one before, once multiplied by the scale.
    pub motion: &'a ID3D12Resource,
    pub motion_scale: [f32; 2],
    pub out: &'a ID3D12Resource,
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub reset: bool,
}

/// After an evaluation: at every second one the ratios are followed and the mask made from then on. The list's state is
/// the caller's to set again where this says so.
pub(in crate::dlss) fn follow(list: &HostList, e: &Evaluated) -> bool {
    if strength() <= 0.0 || e.render.contains(&0) || e.output.contains(&0) {
        return false;
    }
    begin();
    // (not there yet, or never: Ray Reconstruction goes on without the mask)
    let (Some(made), Some(device)) = (MADE.get(), crate::host::host().map(|h| &h.device)) else { return false };
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let new = kept.as_ref().is_none_or(|k| k.render != e.render);
    if new {
        *kept = Kept::new(device, e.render);
        super::once!(info, strength = strength(), "Ray Reconstruction: the mask against kept light is on (LARP_RR_KEPT_LIGHT=0 turns it off)");
    }
    let Some(k) = kept.as_mut() else {
        super::once!(warn, "Ray Reconstruction: no textures for the mask against kept light");
        return false;
    };
    // (a new history is looked at in its first frame; `whole` says that one is due)
    let fresh = new || e.reset || !k.whole;
    k.frames = k.frames.wrapping_add(1);
    if !fresh && !k.frames.is_multiple_of(EVERY) {
        return false;
    }
    let [read, unread] = crate::barriers::around(e.out, [0; 6], LAYOUT_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE);
    crate::barriers::record_on(list, &[read]);
    let done = record(device, &list.list, made, k, e, fresh);
    crate::barriers::record_on(list, &[unread]);
    if let Err(why) = done {
        super::once!(warn, why, "Ray Reconstruction: the mask against kept light is not made");
        return false;
    }
    for kept in [&k.cells, &k.level, &k.mask, &k.counts, &k.listed, &k.back] {
        list.keep(kept);
    }
    k.whole = true;
    true
}

/// The format a shader reads the depth or the motion vectors in.
fn place_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_FLOAT => DXGI_FORMAT_R16_FLOAT,
        DXGI_FORMAT_R16_UNORM => format,
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => DXGI_FORMAT_R16G16B16A16_FLOAT,
        _ => return None,
    })
}

/// One look, recorded: the cells' ratios, their mask, and the mask itself where it is raised or just was. All that `e`
/// names is in a layout shaders read.
fn record(device: &ID3D12Device, l: &ID3D12GraphicsCommandList, made: &Made, k: &mut Kept, e: &Evaluated, fresh: bool) -> Result<(), String> {
    // SAFETY: live textures.
    let formats = unsafe { [readable(e.color.GetDesc().Format), readable(e.out.GetDesc().Format)] };
    let [Some(color_format), Some(out_format)] = formats else {
        return Err("a colour format it does not read".into());
    };
    // SAFETY: live textures.
    let places = unsafe { [e.depth.GetDesc().Format, e.motion.GetDesc().Format] }.map(place_format);
    let [Some(depth_format), Some(motion_format)] = places else {
        return Err("a depth or motion format it does not read".into());
    };
    let slice = super::alloc_descriptors(device, 20)?;
    let g = grid(e.render);
    let words = [
        e.render[0],
        e.render[1],
        e.output[0],
        e.output[1],
        g[0],
        g[1],
        u32::from(fresh),
        u32::from(e.layer.is_some()),
        FOLLOW.to_bits(),
        FROM.to_bits(),
        WHOLE.to_bits(),
        strength().to_bits(),
        FLOOR.to_bits(),
        MATTE.to_bits(),
        MOSTLY.to_bits(),
        MARKED.to_bits(),
        e.motion_scale[0].to_bits(),
        e.motion_scale[1].to_bits(),
        STILL.to_bits(),
        0,
    ];
    let (rest, write) = (D3D12_RESOURCE_STATES(convert::STATE as i32), D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    let (common, groups) = (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
    // SAFETY: an open list; descriptors of this call alone; the mask at rest in `convert::STATE`, the cells and
    // their level in the unordered access state from their first look on; the buffers in the common state at a list's
    // start, moved explicitly from there and back.
    unsafe {
        let srv = |t: Option<&ID3D12Resource>, format, at| {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(t, Some(&desc), slice.at(at));
        };
        let uav = |t: Option<&ID3D12Resource>, format, at| {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
            };
            device.CreateUnorderedAccessView(t, None, Some(&desc), slice.at(at));
        };
        // Two tables of ten: the cells' level is written in the first and read in the second.
        for table in 0..2 {
            srv(Some(e.color), color_format, table * 10);
            srv(Some(e.out), out_format, table * 10 + 1);
            srv(e.layer, DXGI_FORMAT_R16G16B16A16_FLOAT, table * 10 + 2);
            srv(Some(e.normals), convert::NORMALS_FORMAT, table * 10 + 3);
            srv((table == 1).then_some(&k.level), DXGI_FORMAT_R16G16_FLOAT, table * 10 + 4);
            srv(Some(e.depth), depth_format, table * 10 + 5);
            srv(Some(e.motion), motion_format, table * 10 + 6);
            uav((table == 0).then_some(&k.cells), DXGI_FORMAT_R32G32B32A32_UINT, table * 10 + 7);
            uav((table == 1).then_some(&k.mask), DXGI_FORMAT_R16_FLOAT, table * 10 + 8);
            uav((table == 0).then_some(&k.level), DXGI_FORMAT_R16G16_FLOAT, table * 10 + 9);
        }
        let step = u64::from(device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV));
        let turn = crate::host::transition;
        if k.looks == 0 {
            l.ResourceBarrier(&[turn(&k.cells, rest, write), turn(&k.level, rest, write)]);
        } else {
            l.ResourceBarrier(&[super::uav_barrier(&k.cells), super::uav_barrier(&k.level)]);
        }
        l.SetDescriptorHeaps(&[Some(slice.heap.clone())]);
        l.SetComputeRootSignature(&made.root);
        l.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
        l.SetComputeRootUnorderedAccessView(2, k.counts.GetGPUVirtualAddress());
        l.SetComputeRootUnorderedAccessView(3, k.listed.GetGPUVirtualAddress());
        l.SetPipelineState(&made.passes[0]);
        l.SetComputeRootDescriptorTable(1, slice.gpu_handle());
        l.Dispatch(g[0], g[1], 1);
        l.ResourceBarrier(&[super::uav_barrier(&k.cells), super::uav_barrier(&k.counts)]);
        l.SetPipelineState(&made.passes[1]);
        l.Dispatch(g[0].div_ceil(8), g[1].div_ceil(8), 1);
        l.ResourceBarrier(&[
            turn(&k.level, write, rest),
            turn(&k.mask, rest, write),
            turn(&k.counts, write, groups),
            super::uav_barrier(&k.listed),
        ]);
        l.SetPipelineState(&made.passes[2]);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: slice.gpu_handle().ptr + 10 * step });
        l.ExecuteIndirect(&made.groups, 1, &k.counts, GROUPS, None, 0);
        l.ResourceBarrier(&[
            turn(&k.level, rest, write),
            turn(&k.mask, write, rest),
            turn(&k.counts, groups, common),
        ]);
        if k.looks.is_multiple_of(READ_EVERY) {
            let slot = k.looks / READ_EVERY % SLOTS;
            // (the slot after this one was written three readings ago: the card is done with it)
            if k.looks >= READ_EVERY * SLOTS {
                k.say((slot + 1) % SLOTS);
            }
            let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
            l.ResourceBarrier(&[turn(&k.counts, common, source)]);
            l.CopyBufferRegion(&k.back, u64::from(slot) * COUNTS, &k.counts, 0, COUNTS);
            l.ResourceBarrier(&[turn(&k.counts, source, common)]);
        }
    }
    k.looks = k.looks.wrapping_add(1);
    Ok(())
}

fn readable(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        DXGI_FORMAT_R11G11B10_FLOAT => Some(format),
        _ => None,
    }
}

/// The look on the card, on pictures of the size it has in play.
#[cfg(all(test, windows))]
pub(super) mod card {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::core::Interface;

    const RENDER: [u32; 2] = [1712, 960];
    const OUTPUT: [u32; 2] = [2560, 1440];
    /// Noisy values around `value`, those of `patch` in a rectangle of cells (of the whole's `cells`).
    const FILL: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(UAV(u0))"
cbuffer C : register(b0) { float4 value; float4 patch_value; float4 area; float noise; uint3 pad; };
RWTexture2D<float4> to : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void fill(uint3 id : SV_DispatchThreadID) {
    uint2 size;
    to.GetDimensions(size.x, size.y);
    if (any(id.xy >= size)) { return; }
    float2 at = (float2(id.xy) + 0.5) / float2(size);
    uint h = (id.x * 1973u + id.y * 9277u) * 26699u;
    h = (h ^ h >> 15) * 2246822519u;
    float n = 1.0 + noise * (float(h >> 16) / 32768.0 - 1.0);
    to[id.xy] = (all(at >= area.xy) && all(at < area.zw) ? patch_value : value) * float4(n, n, n, 1.0);
}
"#;

    pub(in crate::dlss::rr) struct Card {
        pub device: ID3D12Device,
        queue: ID3D12CommandQueue,
        fence: ID3D12Fence,
        done: u64,
        fill: (ID3D12RootSignature, ID3D12PipelineState),
        times: ID3D12QueryHeap,
        back: ID3D12Resource,
        /// Colour, layer, normals, depth, motion, the picture made.
        pub given: [ID3D12Resource; 6],
    }

    impl Card {
        pub fn new() -> Card {
            // SAFETY: plain creations on a local device.
            unsafe {
                let mut device: Option<ID3D12Device> = None;
                D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
                let device = device.expect("a device");
                let code = super::super::compile_cs(FILL, "fill").expect("the fill");
                let root: ID3D12RootSignature = super::super::root_signature(&device, FILL, &code).expect("its root");
                let state = device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                        ..Default::default()
                    })
                    .expect("its state");
                let half = DXGI_FORMAT_R16G16B16A16_FLOAT;
                let texture = |size, format| convert::texture(&device, size, format).expect("a texture");
                let given = [
                    texture(RENDER, half),
                    texture(RENDER, half),
                    texture(RENDER, half),
                    texture(RENDER, DXGI_FORMAT_R32_FLOAT),
                    texture(RENDER, DXGI_FORMAT_R16G16_FLOAT),
                    texture(OUTPUT, half),
                ];
                let mut times: Option<ID3D12QueryHeap> = None;
                let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 };
                device.CreateQueryHeap(&desc, &mut times).expect("times");
                let back = read_back(&device, 16 + 4 * u64::from(RENDER[0]).next_multiple_of(128) * u64::from(RENDER[1]));
                let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
                let fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
                Card { queue, fence, done: 0, fill: (root, state), times: times.expect("times"), back, given, device }
            }
        }

        /// Runs what `f` records and says the card's milliseconds from its first to its last command.
        pub fn run(&mut self, f: impl FnOnce(&ID3D12Device, &ID3D12GraphicsCommandList, &[ID3D12Resource; 6])) -> f64 {
            // SAFETY: a list of this call alone, waited for before anything it names goes.
            unsafe {
                let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
                let alloc: ID3D12CommandAllocator = self.device.CreateCommandAllocator(kind).expect("an allocator");
                let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, kind, &alloc, None).expect("a list");
                list.EndQuery(&self.times, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                f(&self.device, &list, &self.given);
                list.EndQuery(&self.times, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                list.ResolveQueryData(&self.times, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.back, 0);
                list.Close().expect("closed");
                self.queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
                self.done += 1;
                self.queue.Signal(&self.fence, self.done).expect("signalled");
                self.fence.SetEventOnCompletion(self.done, Default::default()).expect("waited");
                let [from, to] = self.read::<[u64; 2]>(0);
                (to - from) as f64 * 1000.0 / self.queue.GetTimestampFrequency().expect("a clock") as f64
            }
        }

        fn read<T: Copy>(&self, at: u64) -> T {
            let mut data = std::ptr::null_mut();
            // SAFETY: a read-back buffer the card is done with.
            unsafe {
                self.back.Map(0, None, Some(&mut data)).expect("mapped");
                let value = data.cast::<u8>().add(at as usize).cast::<T>().read_unaligned();
                self.back.Unmap(0, None);
                value
            }
        }

        /// Fills a picture given: `value` with noise, `patch` in `area` (parts of the picture).
        pub fn fill(&mut self, which: usize, value: [f32; 4], patch: [f32; 4], area: [f32; 4], noise: f32) {
            let (root, state) = self.fill.clone();
            self.run(|device, l, given| {
                let words: Vec<u32> = [value, patch, area].concat().into_iter().chain([noise, 0.0, 0.0, 0.0]).map(f32::to_bits).collect();
                let slice = super::super::alloc_descriptors(device, 1).expect("a descriptor");
                let (rest, write) = (D3D12_RESOURCE_STATES(convert::STATE as i32), D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                // SAFETY: an open list and live textures.
                unsafe {
                    let size = given[which].GetDesc();
                    device.CreateUnorderedAccessView(&given[which], None, None, slice.at(0));
                    l.ResourceBarrier(&[crate::host::transition(&given[which], rest, write)]);
                    l.SetDescriptorHeaps(&[Some(slice.heap.clone())]);
                    l.SetComputeRootSignature(&root);
                    l.SetPipelineState(&state);
                    l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
                    l.SetComputeRootDescriptorTable(1, slice.gpu_handle());
                    l.Dispatch((size.Width as u32).div_ceil(8), size.Height.div_ceil(8), 1);
                    l.ResourceBarrier(&[crate::host::transition(&given[which], write, rest)]);
                }
            });
        }

        /// A plain scene: lit, rough, still, the picture made as given.
        pub fn scene(&mut self) {
            let none = [0.0; 4];
            self.fill(0, [0.5, 0.5, 0.5, 1.0], none, none, 0.5);
            self.fill(1, none, none, none, 0.0);
            self.fill(2, [0.0, 0.0, 1.0, 0.8], none, none, 0.0);
            self.fill(3, [0.01, 0.0, 0.0, 0.0], none, none, 0.01);
            self.fill(4, none, none, none, 0.0);
            self.patch(1.0, none);
        }

        /// The picture made: as given, times `kept` in `area`.
        pub fn patch(&mut self, kept: f32, area: [f32; 4]) {
            self.fill(5, [0.5, 0.5, 0.5, 1.0], [0.5 * kept, 0.5 * kept, 0.5 * kept, 1.0], area, 0.02);
        }
    }

    pub(in crate::dlss::rr) fn evaluated<'a>(given: &'a [ID3D12Resource; 6]) -> Evaluated<'a> {
        Evaluated {
            color: &given[0],
            layer: Some(&given[1]),
            normals: &given[2],
            depth: &given[3],
            motion: &given[4],
            motion_scale: [1.0; 2],
            out: &given[5],
            render: RENDER,
            output: OUTPUT,
            reset: false,
        }
    }

    fn read_back(device: &ID3D12Device, bytes: u64) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain buffer.
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made) }
            .expect("a buffer");
        made.expect("a buffer")
    }

    /// The mask at a texel, from the card.
    fn mask_at(card: &mut Card, mask: &ID3D12Resource, at: [u32; 2]) -> f32 {
        let back = card.back.clone();
        card.run(|_, l, _| {
            let (rest, source) = (D3D12_RESOURCE_STATES(convert::STATE as i32), D3D12_RESOURCE_STATE_COPY_SOURCE);
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer, alive through the copy.
                pResource: unsafe { std::mem::transmute_copy(mask) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let into = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(&back) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 512,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R16_FLOAT, Width: 1, Height: 1, Depth: 1, RowPitch: 256 },
                    },
                },
            };
            let one = D3D12_BOX { left: at[0], top: at[1], front: 0, right: at[0] + 1, bottom: at[1] + 1, back: 1 };
            // SAFETY: an open list and live resources.
            unsafe {
                l.ResourceBarrier(&[crate::host::transition(mask, rest, source)]);
                l.CopyTextureRegion(&into, 0, 0, 0, &from, Some(&one));
                l.ResourceBarrier(&[crate::host::transition(mask, source, rest)]);
            }
        });
        let half: u16 = card.read(512);
        if half == 0 { 0.0 } else { f32::from(half & 0x3FF | 0x400) * 2f32.powi(i32::from(half >> 10 & 0x1F) - 25) }
    }

    /// A patch that keeps an old light raises the mask there and nowhere else, up to the stronger one; healed, the mask is 0
    /// again; and what a look costs the card.
    #[test]
    #[ignore = "needs a D3D12 card: run through with-gpu.sh"]
    fn hardware_a_patch_raises_the_mask_and_a_healed_one_lets_go() {
        let mut card = Card::new();
        let made = make(&card.device).expect("the passes");
        let mut k = Kept::new(&card.device, RENDER).expect("the textures");
        let mut looks = |card: &mut Card, n: u32| {
            let ms = card.run(|device, l, given| {
                for _ in 0..n {
                    let first = k.looks == 0;
                    record(device, l, &made, &mut k, &evaluated(given), first).expect("recorded");
                    // SAFETY: an open list; the buffers of the next look start from the common state as in a list of its own.
                    unsafe { l.ResourceBarrier(&[crate::host::transition(&k.listed, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON)]) };
                }
            });
            (ms / f64::from(n), k.mask.clone())
        };
        let (inside, outside) = ([856, 480], [200, 200]);
        card.scene();
        let (_, mask) = looks(&mut card, 40);
        assert_eq!([mask_at(&mut card, &mask, inside), mask_at(&mut card, &mask, outside)], [0.0; 2]);
        let quiet = looks(&mut card, 100).0;
        // One part in a hundred of the picture, in its middle.
        card.patch(0.6, [0.45, 0.45, 0.55, 0.55]);
        looks(&mut card, 3);
        let soon = mask_at(&mut card, &mask, inside);
        assert!(soon > 0.5 && soon <= 1.01, "{soon}");
        looks(&mut card, 9);
        let stepped = mask_at(&mut card, &mask, inside);
        assert!(stepped > 3.9 && mask_at(&mut card, &mask, outside) == 0.0, "{stepped}");
        // (few enough that healing begins before the place is given up)
        let raised = looks(&mut card, 6).0;
        println!("a look on the card: {quiet:.4} ms with nothing raised, {raised:.4} ms with one part in a hundred raised");
        card.patch(1.0, [0.0; 4]);
        looks(&mut card, 14);
        assert_eq!(mask_at(&mut card, &mask, inside), 0.0);
        // Never healed: given up after GIVE_UP looks, and left alone.
        card.patch(0.6, [0.45, 0.45, 0.55, 0.55]);
        looks(&mut card, 3);
        assert!(mask_at(&mut card, &mask, inside) > 0.5);
        looks(&mut card, 40);
        assert_eq!(mask_at(&mut card, &mask, inside), 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ratio after `frames` frames of a place given `given` and shown `made`.
    fn after(frames: u32, made: impl Fn(u32) -> f32, given: impl Fn(u32) -> f32) -> f32 {
        (0..frames).fold(0.0, |r, f| followed(r, made(f), given(f), false))
    }

    #[test]
    fn on_unless_told_otherwise() {
        assert_eq!([Some("0"), Some("off"), Some(" NO ")].map(parse), [0.0; 3]);
        assert_eq!([None, Some("1"), Some("on"), Some("nan"), Some("0.5"), Some("99")].map(parse), [1.0, 1.0, 1.0, 1.0, 0.5, 4.0]);
    }

    /// The patch as it was measured (0.76 of its light, and the worst cells' 0.28) is marked soon and wholly.
    #[test]
    fn a_patch_that_stays_is_marked_within_some_frames() {
        let patch = |made: f32, frames| raised(after(frames, |_| 0.03 * made, |_| 0.03));
        assert!(patch(0.76, 3) > 0.3 && patch(0.76, 8) > 0.85, "{} {}", patch(0.76, 3), patch(0.76, 8));
        assert!(patch(0.28, 2) > 0.95);
        // One that is too bright is one too.
        assert!(patch(1.4, 6) > 0.9);
    }

    #[test]
    fn what_differs_a_little_or_briefly_is_not() {
        // 5 % for ever; twice the light for a single frame (a flash); a place with next to no light.
        assert_eq!(raised(after(500, |_| 0.95, |_| 1.0)), 0.0);
        assert!(raised(after(60, |_| 1.0, |f| if f == 40 { 2.0 } else { 1.0 })) == 0.0);
        assert_eq!(raised(after(500, |_| 0.0, |_| 0.00008)), 0.0);
    }

    /// A light that goes on and off every few frames, shown at its mean: the ratio has no steady side.
    #[test]
    fn a_fast_flicker_is_not_held_for_a_patch() {
        let given = |f: u32| if f % 2 == 0 { 1.15 } else { 0.85 };
        for frames in 60..70 {
            assert!(raised(after(frames, |_| 1.0, given)) < 0.05);
        }
    }

    #[test]
    fn a_cut_starts_the_count_anew() {
        let stuck = after(50, |_| 0.3, |_| 1.0);
        assert!(raised(stuck) == 1.0);
        assert_eq!(raised(followed(stuck, 0.3, 1.0, true)), 0.0);
    }

    /// At the nominal end first, up to four times that where the patch stays, and nothing where it stays even so.
    #[test]
    fn the_mask_steps_up_only_where_a_place_stays_marked() {
        assert_eq!([0.0, 4.0].map(stepped), [1.0; 2]);
        assert!(stepped(6.0) > 1.0 && stepped(6.0) < 4.0);
        assert_eq!([8.0, 24.0].map(stepped), [4.0; 2]);
    }

    /// A cell after `frames` looks at a place given 1 and shown `made`, from `state` on.
    fn on(state: [f32; 3], frames: u32, made: f32) -> [f32; 3] {
        (0..frames).fold(state, |s, _| watched(s, made, 1.0, false))
    }

    #[test]
    fn only_a_place_that_agreed_first_is_marked() {
        // The blinds after a jump of the camera: half their light at once, climbing for hundreds of frames.
        let blinds = (0..400).fold([0.0; 3], |s, f| watched(s, 0.5 + 0.3 * f as f32 / 400.0, 1.0, false));
        assert_eq!(blinds[1], 0.0);
        // A floor that agreed, then keeps an old light; and one whose light changed too soon after a cut.
        assert!(on(on([0.0; 3], 60, 1.0), 12, 0.76)[1] >= 1.0);
        assert_eq!(on(on([0.0; 3], 20, 1.0), 200, 0.76)[1], 0.0);
        // Something else comes into view there, or the picture is cut: it begins anew.
        let floor = on(on([0.0; 3], 60, 1.0), 12, 0.5);
        assert_eq!(on(watched(floor, 0.5, 1.0, true), 200, 0.5)[1], 0.0);
    }

    #[test]
    fn a_place_that_does_not_follow_is_left_alone_until_it_agreed_again() {
        let mut s = on([0.0; 3], 60, 1.0);
        let marked = (0..500).filter(|_| {
            s = watched(s, 0.5, 1.0, false);
            s[1] > 0.0
        });
        assert_eq!(marked.count(), GIVE_UP as usize);
        assert!(on(on(s, 80, 1.0), 12, 0.5)[1] > 0.0);
    }

    #[test]
    fn a_healed_patch_loses_its_mask() {
        let stuck = after(50, |_| 0.5, |_| 1.0);
        let healed = (0..20).fold(stuck, |r, _| followed(r, 1.0, 1.0, false));
        assert_eq!(raised(healed), 0.0);
    }

    #[test]
    fn the_minutes_line_says_the_share_and_the_healed() {
        assert_eq!(grid([1712, 960]), [107, 60]);
        assert_eq!(told([5; 7], [5; 7], [107, 60]), None);
        let line = told([100, 0, 0, 0, 9, 0, 0], [2800, 6420 * 27, 41, 642, 3, 7, 2], [107, 60]).expect("frames went by");
        assert!(line.contains("7 needed the stronger mask, 2 were left"), "{line}");
        assert!(line.contains("last 5400 frames: 1.00 %") && line.contains("10.0 % the most") && line.contains("41 places"), "{line}");
    }

    #[cfg(windows)]
    #[test]
    fn the_shaders_compile() {
        for entry in ["look", "level", "write_mask"] {
            assert!(!super::super::compile_cs(&source(), entry).expect(entry).is_empty());
        }
    }
}
