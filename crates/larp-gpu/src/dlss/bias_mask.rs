//! The title's reactive (`0xD8`) and transparency-and-composition (`0x108`) masks given to DLSS
//! Super Resolution as `DLSS.Input.Bias.Current.Color.Mask`.
//!
//! The title hands its upscaler both masks with every dispatch, written by its own mask pass
//! (`gctx_ffx_dispatch_pass_q`): reactive for brake lights, taillights, emissives and particles,
//! transparency for vehicle glass, rain and alpha overlays. FSR (the console's upscaler, and ours
//! on an FSR context, `crate::fsr`) reads them; DLSS SR was given neither, so its history kept
//! what those pixels showed before: taillights ghost, translucent and perforated glass flickers.
//! DLSS takes a binary mask (DLSS programming guide 3.15: 1 where the current colour is to be
//! trusted over the history), so one pass of ours combines the two into an `R8_UNORM` mask:
//! `reactive >= LARP_DLSS_REACTIVE_THRESHOLD (0.25) || transparency >= 0.5`. The FidelityFX
//! weights the title writes for taillights and brake-light halos are about 0.20-0.45, under
//! FSR's own 0.5.
//!
//! `LARP_DLSS_BIAS_MASK=0` (or `off`) gives DLSS no mask, as before. Ray Reconstruction keeps its
//! own use of the masks (`rr::responsivity`).
//!
//! Ported from Vertex Engine by proneon (911761c,
//! `dlss/bias_mask.rs` and `dlss/mask_combine.rs`), from tequila v0.5.0 by recompdev, LarpCity
//! #1558 and larp-more-better v0.7.0 (531b151b), GPL-3.0-or-later. Our masks are moved to a readable state
//! and back as the FSR path moves them ([`crate::barriers::title_transition`]).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

use crate::object::This;

const GROUP: u32 = 8;
/// Masks a ring holds: more than the frames in flight.
const RING: usize = 4;
const HEAPS: usize = 8;
const VIEWS: u32 = 3;
const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const TRANSPARENCY_ALPHA: u32 = 1;
const NO_REACTIVE: u32 = 2;
const NO_TRANSPARENCY: u32 = 4;
/// The legacy state the combine pass reads the title's masks in.
const READ: u32 = 0x40;
/// Where a named resource's state is in its `FfxApiResource` (the dispatch reads it at
/// 0xD8 + this and 0x108 + this).
const _: () = assert!(std::mem::offset_of!(crate::ffx::Resource, state) == 0x28);

const ROOT: &str =
    "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0, numDescriptors=1))";

/// Non-finite mask values count as 0 (tested on the bits, which no float optimisation folds).
const SOURCE: &str = r#"
cbuffer Constants : register(b0)
{
    uint width;
    uint height;
    uint r_max_x;
    uint r_max_y;
    uint t_max_x;
    uint t_max_y;
    uint flags;
    float r_thresh;
};
Texture2D<float4> reactive_in : register(t0);
Texture2D<float4> transparency_in : register(t1);
RWTexture2D<unorm float> mask_out : register(u0);

float clean_mask(float v)
{
    return (asuint(v) & 0x7F800000u) == 0x7F800000u ? 0.0 : saturate(v);
}

[RootSignature(LARP_MASK_ROOT)]
[numthreads(8, 8, 1)]
void larp_dlss_mask_combine(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= width || id.y >= height)
        return;
    uint2 rq = min(id.xy, uint2(r_max_x, r_max_y));
    uint2 tq = min(id.xy, uint2(t_max_x, t_max_y));
    float r = (flags & 2u) != 0u ? 0.0 : clean_mask(reactive_in.Load(int3(rq, 0)).x);
    float4 ts = transparency_in.Load(int3(tq, 0));
    float t = (flags & 4u) != 0u ? 0.0 : clean_mask(ts.x);
    if ((flags & 5u) == 1u)
        t = max(t, clean_mask(ts.w));
    mask_out[id.xy] = (r >= r_thresh || t >= 0.5) ? 1.0 : 0.0;
}
"#;

fn parse_on(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "off" | "false" | "no"))
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_on(std::env::var("LARP_DLSS_BIAS_MASK").ok().as_deref());
        tracing::info!(
            on,
            threshold = reactive_threshold(),
            "DLSS: the title's reactive and transparency masks are given to Super Resolution as its bias mask \
             (LARP_DLSS_BIAS_MASK=0 gives none)"
        );
        on
    })
}

fn parse_threshold(value: Option<&str>) -> f32 {
    value
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(0.25, |v| v.clamp(0.05, 0.95))
}

/// The reactive weight from which a pixel is marked (`LARP_DLSS_REACTIVE_THRESHOLD`, 0.25).
fn reactive_threshold() -> f32 {
    static THRESHOLD: OnceLock<f32> = OnceLock::new();
    *THRESHOLD.get_or_init(|| parse_threshold(std::env::var("LARP_DLSS_REACTIVE_THRESHOLD").ok().as_deref()))
}

fn source() -> String {
    format!("#define LARP_MASK_ROOT \"{ROOT}\"\n{SOURCE}")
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
    let code = match crate::host::compile(&source(), s!("larp_dlss_mask_combine"), s!("cs_5_1")) {
        Ok(code) => code,
        Err(e) => {
            tracing::warn!(error = %e, "DLSS: the bias mask shader did not compile; no bias mask");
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
            tracing::warn!(error = %e, "DLSS: the bias mask pipeline was not made; no bias mask");
            None
        }
    }
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    MADE.get_or_init(|| make_for_device(device)).as_ref()
}

/// A mask texture's view format and whether it has an alpha channel (read as transparency too).
fn view_format(format: DXGI_FORMAT) -> Option<(DXGI_FORMAT, bool)> {
    Some(match format {
        DXGI_FORMAT_R8_TYPELESS | DXGI_FORMAT_R8_UNORM => (DXGI_FORMAT_R8_UNORM, false),
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_FLOAT => (DXGI_FORMAT_R16_FLOAT, false),
        DXGI_FORMAT_R16_UNORM => (DXGI_FORMAT_R16_UNORM, false),
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => (DXGI_FORMAT_R32_FLOAT, false),
        DXGI_FORMAT_R8G8_TYPELESS | DXGI_FORMAT_R8G8_UNORM => (DXGI_FORMAT_R8G8_UNORM, false),
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => (DXGI_FORMAT_R16G16_FLOAT, false),
        DXGI_FORMAT_R16G16_UNORM => (DXGI_FORMAT_R16G16_UNORM, false),
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => (DXGI_FORMAT_R32G32_FLOAT, false),
        DXGI_FORMAT_R11G11B10_FLOAT => (DXGI_FORMAT_R11G11B10_FLOAT, false),
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => {
            (DXGI_FORMAT_R8G8B8A8_UNORM, true)
        }
        DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => {
            (DXGI_FORMAT_B8G8R8A8_UNORM, true)
        }
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => (DXGI_FORMAT_R10G10B10A2_UNORM, true),
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => (DXGI_FORMAT_R16G16B16A16_FLOAT, true),
        DXGI_FORMAT_R16G16B16A16_UNORM => (DXGI_FORMAT_R16G16B16A16_UNORM, true),
        DXGI_FORMAT_R32G32B32A32_TYPELESS | DXGI_FORMAT_R32G32B32A32_FLOAT => (DXGI_FORMAT_R32G32B32A32_FLOAT, true),
        _ => return None,
    })
}

/// A readable 2D mask texture's view format, alpha, and size.
fn readable(desc: &D3D12_RESOURCE_DESC) -> Option<(DXGI_FORMAT, bool, [u32; 2])> {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.SampleDesc.Count != 1
        || (desc.Flags & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE) != D3D12_RESOURCE_FLAG_NONE
        || desc.Width == 0
        || desc.Width > u64::from(u32::MAX)
        || desc.Height == 0
    {
        return None;
    }
    let (format, alpha) = view_format(desc.Format)?;
    Some((format, alpha, [desc.Width as u32, desc.Height]))
}

/// The pass's flags for the masks there are.
fn flags(reactive: bool, transparency: bool, transparency_alpha: bool) -> u32 {
    (if transparency_alpha { TRANSPARENCY_ALPHA } else { 0 })
        | (if reactive { 0 } else { NO_REACTIVE })
        | (if transparency { 0 } else { NO_TRANSPARENCY })
}

struct Ring {
    size: [u32; 2],
    next: usize,
    textures: Vec<ID3D12Resource>,
}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Ring {}

static RINGS: Mutex<Option<Ring>> = Mutex::new(None);
struct Heaps(Vec<ID3D12DescriptorHeap>);
// SAFETY: D3D12 descriptor heaps are free-threaded; slots are handed out round-robin.
unsafe impl Send for Heaps {}
static HEAP_LIST: Mutex<Heaps> = Mutex::new(Heaps(Vec::new()));
static NEXT_HEAP: AtomicUsize = AtomicUsize::new(0);

fn make_mask(device: &ID3D12Device, size: [u32; 2]) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain committed resource creation in REST.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, REST, None, &mut made) }.ok()?;
    let made = made?;
    crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
    Some(made)
}

/// The next mask of the ring, made (again) when the ring is smaller than `size`; a ring
/// replaced lives until `list` has run.
fn next_mask(list: &crate::host::HostList, device: &ID3D12Device, size: [u32; 2]) -> Option<ID3D12Resource> {
    let mut ring = RINGS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = ring.as_mut()
        && r.size[0] >= size[0]
        && r.size[1] >= size[1]
    {
        let tex = r.textures[r.next % RING].clone();
        r.next = r.next.wrapping_add(1);
        return Some(tex);
    }
    let textures = (0..RING).map(|_| make_mask(device, size)).collect::<Option<Vec<_>>>()?;
    let first = textures[0].clone();
    if let Some(old) = ring.replace(Ring { size, next: 1, textures }) {
        list.hold(Box::new(old));
    }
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

/// One of the title's masks with a host copy: the title's object, the state it states it in
/// (`FfxApiResourceState`), and its host texture.
pub(super) struct TitleMask {
    pub(super) title: This,
    pub(super) state: u32,
}

/// The bias mask for this dispatch, combined from the title's `reactive` and `transparency`
/// masks on `list` (each moved to a readable state for the pass and back when the title states
/// another), or `None`: switched off, neither mask there, or the pass could not be made.
pub(super) fn record(
    list: &crate::host::HostList,
    state: &mut crate::draw::State,
    reactive: Option<TitleMask>,
    transparency: Option<TitleMask>,
    render: [u32; 2],
    most_render: [u32; 2],
) -> Option<*mut c_void> {
    static SAID: AtomicBool = AtomicBool::new(false);
    let present = |m: &Option<TitleMask>| {
        m.as_ref()
            .and_then(|m| crate::resource::host_resource(m.title))
            // SAFETY: a live host texture.
            .map(|t| unsafe { t.GetDesc() })
            .map(|d| format!("{:?} {}x{}", d.Format, d.Width, d.Height))
    };
    if !SAID.swap(true, Relaxed) {
        tracing::info!(
            reactive = present(&reactive).as_deref().unwrap_or("none"),
            transparency = present(&transparency).as_deref().unwrap_or("none"),
            "DLSS: the title's masks at its first dispatch (said once)"
        );
    }
    if !on() || render[0] == 0 || render[1] == 0 {
        return None;
    }
    // The same texture named twice is read once, as reactive.
    let transparency = transparency.filter(|t| reactive.as_ref().is_none_or(|r| r.title != t.title));
    let masks: Vec<&TitleMask> = reactive.iter().chain(transparency.iter()).collect();
    if masks.is_empty() {
        return None;
    }
    let host = crate::host::host()?;
    let device = &host.device;
    let pass = pass(device)?;
    // Moved to the read state where the title states none it reads in (module comment).
    let moved: Vec<(This, u32)> = masks
        .iter()
        .filter(|m| m.state & crate::ffx::STATE_COMPUTE_READ == 0)
        .map(|m| (m.title, crate::fsr::legacy_state(m.state)))
        .collect();
    for &(title, from) in &moved {
        crate::barriers::title_transition(list, title as usize, u32::MAX, from, READ);
    }
    let reactive_tex = reactive.as_ref().and_then(|m| super::input_resource(list, m.title));
    let transparency_tex = transparency.as_ref().and_then(|m| super::input_resource(list, m.title));
    let made = (|| {
        let present = reactive_tex.or(transparency_tex)?;
        let (r_in, t_in) = (reactive_tex.unwrap_or(present), transparency_tex.unwrap_or(present));
        // SAFETY: live host textures.
        let (r_desc, t_desc) = unsafe { (r_in.GetDesc(), t_in.GetDesc()) };
        let (r_format, _, r_size) = readable(&r_desc)?;
        let (t_format, t_alpha, t_size) = readable(&t_desc)?;
        let size = [most_render[0].max(render[0]), most_render[1].max(render[1])];
        let out = next_mask(list, device, size)?;
        let heap = acquire_heap(device)?;
        let words: [u32; 8] = [
            render[0],
            render[1],
            r_size[0] - 1,
            r_size[1] - 1,
            t_size[0] - 1,
            t_size[1] - 1,
            flags(reactive_tex.is_some(), transparency_tex.is_some(), t_alpha),
            reactive_threshold().to_bits(),
        ];
        // SAFETY: an open list; views written into a round-robin heap of ours; the title's masks
        // readable (moved above or stated so); the mask rests in REST and goes to unordered
        // access and back.
        unsafe {
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + i * step };
            let srv = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(Some(r_in), Some(&srv(r_format)), at(0));
            device.CreateShaderResourceView(Some(t_in), Some(&srv(t_format)), at(1));
            let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UNORM,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 },
                },
            };
            device.CreateUnorderedAccessView(Some(&out), None::<&ID3D12Resource>, Some(&uav), at(2));
            let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let l = &list.list;
            l.ResourceBarrier(&[crate::host::transition(&out, REST, ua)]);
            l.SetDescriptorHeaps(&[Some(heap.clone())]);
            l.SetComputeRootSignature(&pass.root);
            l.SetPipelineState(&pass.pso);
            l.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
            l.Dispatch(render[0].div_ceil(GROUP), render[1].div_ceil(GROUP), 1);
            l.ResourceBarrier(&[crate::host::transition(&out, ua, REST)]);
        }
        list.keep(&out);
        list.keep(&heap);
        Some(out.as_raw())
    })();
    if made.is_some() {
        state.after_foreign(list);
    }
    for &(title, from) in &moved {
        crate::barriers::title_transition(list, title as usize, u32::MAX, READ, from);
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_compiles() {
        if let Err(e) = crate::host::compile(&source(), s!("larp_dlss_mask_combine"), s!("cs_5_1")) {
            panic!("the bias mask shader did not compile: {e}");
        }
    }

    #[test]
    fn on_unless_switched_off_and_the_threshold_is_bounded() {
        for v in [None, Some(""), Some("1"), Some("on")] {
            assert!(parse_on(v), "{v:?}");
        }
        for v in ["0", " OFF ", "false", "no"] {
            assert!(!parse_on(Some(v)), "{v}");
        }
        assert_eq!(parse_threshold(None), 0.25);
        assert_eq!(parse_threshold(Some("0.4")), 0.4);
        assert_eq!(parse_threshold(Some("2")), 0.95);
        assert_eq!(parse_threshold(Some("nan")), 0.25);
    }

    #[test]
    fn masks_map_to_views_and_flags() {
        assert_eq!(view_format(DXGI_FORMAT_R8_TYPELESS), Some((DXGI_FORMAT_R8_UNORM, false)));
        assert_eq!(view_format(DXGI_FORMAT_R16_FLOAT), Some((DXGI_FORMAT_R16_FLOAT, false)));
        assert_eq!(view_format(DXGI_FORMAT_R8G8B8A8_TYPELESS), Some((DXGI_FORMAT_R8G8B8A8_UNORM, true)));
        assert_eq!(view_format(DXGI_FORMAT_UNKNOWN), None);
        assert_eq!(flags(true, true, false), 0);
        assert_eq!(flags(true, false, false), NO_TRANSPARENCY);
        assert_eq!(flags(false, true, true), NO_REACTIVE | TRANSPARENCY_ALPHA);
    }
}
