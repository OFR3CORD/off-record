//! Title reflection brightness for Ray Reconstruction's own samples (`LARP_RR_REFLECTION_ENERGY`).
//!
//! The title's opaque reflection chain (its spatial filter and temporal resolve)
//! compresses samples with `x / (1 + s * Y(x))`,
//! averages them, and expands the mean with `/(1 - s * Y)`. That equals the weighted mean
//! `sum(w * x) / sum(w)` with `w(x) = 1 / (1 + s * Y(x))`: a bright sample counts less, while a
//! uniform bright surface keeps its level because all weights match.
//!
//! Under Ray Reconstruction the title filters are off and the plain opaque reflection resolve
//! (`4031c6c05fa7ec48`) stores each pixel's raw traced sample. Without weighting, Ray Reconstruction
//! converges to the plain mean, which is about twice as bright as stock DLSS Super Resolution on
//! floors that reflect a bright exterior source.
//!
//! This pass runs right after `4031c6c05fa7ec48` and applies the two-stage weight normalisation
//! directly to each pixel's own sample of the current frame, with no temporal history:
//!
//! 1. Stage 1 (spatial kernel, `s1 = cb[0x190] * exposure * in_scale`): over a small hashed group `G`
//!    of `K` nearby ray pixels with matching normal and roughness, form the weighted luma mean `A`
//!    and mean weight `mean_G(w1)`.
//! 2. Stage 2 (temporal resolve, `s2 = cb[0x90] * exposure * in_scale`): evaluate `w2(A)` and its
//!    mean `mean_W(w2(A))` over a 9x9 window `W` of matching pixels.
//! 3. Scale the pixel's own sample by `(w1(x) / mean_G(w1)) * (w2(A) / mean_W(w2(A)))`.
//!
//! By symmetry across `G`, the mean of the scaled samples matches the two-stage weighted mean
//! `E[A * w2(A)] / E[w2(A)]` while keeping each pixel's own sample independent of its neighbours.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R32_UINT};

use crate::host::HostList;
use crate::object::This;

/// Views per dispatch: samples, ray words, material (normal + roughness), exposure, scales, frame, lit target.
const RUN: u32 = 7;
const RUNS: u32 = 256;

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=9, b0), DescriptorTable(SRV(t0, numDescriptors=6), UAV(u0))"
cbuffer Set : register(b0) {
    uint flags;
    float cpu_in_scale;
    float cpu_out_scale;
    float cpu_s1_const;
    float cpu_s2_const;
    float cpu_spatial_taps;
    uint win_radius;
    float max_rough_diff;
    float inv_rate;
};
Texture2D<float4> samples : register(t0);
Texture2D<uint> rays : register(t1);
Texture2D<float4> material : register(t2);
Texture2D<float4> exposure : register(t3);
ByteAddressBuffer scales_buf : register(t4);
ByteAddressBuffer frame_buf : register(t5);
RWTexture2D<uint> lit : register(u0);

static const float3 LUMA = float3(0.2125, 0.7154, 0.0721);

groupshared float2 tile_yr[32][32];
groupshared uint tile_n[32][32];
groupshared float w2_tile[24][24];
groupshared float w1m_tile[16][16];
groupshared uint tile_has_traced;

uint hash_u32(uint x) {
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

float3 decode_normal(uint p) {
    float2 o = float2(p & 0xfffu, (p >> 12) & 0xfffu) * (2.0 / 4095.0) - 1.0;
    float z = 1.0 - abs(o.x) - abs(o.y);
    float t = saturate(-z);
    o.x += (o.x >= 0.0) ? -t : t;
    o.y += (o.y >= 0.0) ? -t : t;
    return normalize(float3(o.x, o.y, z));
}

// Pack unit normal as 3x10-bit signed [-511..511] in one uint so inner loops compare via integer dot.
uint pack_n10(float3 n) {
    int3 q = int3(round(clamp(n, -1.0, 1.0) * 511.0));
    return (uint(q.x) & 1023u) | ((uint(q.y) & 1023u) << 10) | ((uint(q.z) & 1023u) << 20);
}

int3 unpack_n10(uint p) {
    return int3(int(p << 22) >> 22, int(p << 12) >> 22, int(p << 2) >> 22);
}

// 0.9 * 511 * 511 = 235008.9
static const int NORMAL_DOT_MIN = 235009;

// R9G9B9E5.
uint packed(float3 colour) {
    colour = clamp(colour, 0.0, 65408.0);
    float top = max(colour.r, max(colour.g, colour.b));
    int exponent = max(-16, int(floor(log2(max(top, 1e-30))))) + 16;
    float unit = exp2(float(exponent) - 24.0);
    if (floor(top / unit + 0.5) >= 512.0) {
        exponent += 1;
        unit *= 2.0;
    }
    uint3 mantissa = uint3(floor(colour / unit + 0.5));
    return mantissa.r | (mantissa.g << 9) | (mantissa.b << 18) | (uint(exponent) << 27);
}

// Only hardware-RT pixels (bit 31 set) are sub-sampled and bit-29 culled by the ray budget
// culler (`03e3e26783a5799b`). A pixel answered on screen or by the fallback (bit 31 clear), and
// every pixel on a tier that culls none (`ultra`), keeps its light even when bit 29 is set.
// (Darner d7950894 by Paul Hachmang and 5dd36bb7 by luoshengjin, GPL-3.0-or-later.)
bool is_culled_rt(uint word, bool is_sparse) {
    return is_sparse && word != 0xffffffffu && (word & 0xa0000000u) == 0xa0000000u;
}

[RootSignature(RS)]
[numthreads(16, 16, 1)]
void weight_norm(uint3 gid : SV_GroupID, uint3 gtid : SV_GroupThreadID, uint3 dtid : SV_DispatchThreadID) {
    uint width, height;
    lit.GetDimensions(width, height);
    uint rays_w, rays_h;
    rays.GetDimensions(rays_w, rays_h);
    bool half_rays = (rays_w != width || rays_h != height);
    int2 dims = int2(width, height);
    int2 base = int2(gid.xy) * 16 - 8;

    float in_scale = (flags & 1u) != 0u ? asfloat(scales_buf.Load(0u)) : cpu_in_scale;
    float out_scale = (flags & 1u) != 0u ? asfloat(scales_buf.Load(4u)) : cpu_out_scale;
    float s1_const = (flags & 2u) != 0u ? asfloat(frame_buf.Load(0x190u)) : cpu_s1_const;
    float s2_const = (flags & 2u) != 0u ? asfloat(frame_buf.Load(0x90u)) : cpu_s2_const;
    float spatial_taps = (flags & 2u) != 0u ? asfloat(frame_buf.Load(0x74u)) : cpu_spatial_taps;

    float exp_v = exposure[uint2(0, 0)].r;
    bool valid_params = isfinite(exp_v) && exp_v > 0.0
        && isfinite(in_scale) && in_scale > 0.0
        && isfinite(out_scale) && out_scale > 0.0
        && isfinite(s1_const) && s1_const >= 0.0
        && isfinite(s2_const) && s2_const > 0.0
        // (Each may be a number and their product none, and every pixel would then be none.
        // Darner 2b62ac91 by trustno1-coder, GPL-3.0-or-later.)
        && isfinite(in_scale * out_scale) && isfinite(s1_const * in_scale * exp_v) && isfinite(s2_const * in_scale * exp_v);
    float s1 = valid_params ? max(s1_const * in_scale * exp_v, 0.0) : 0.0;
    float s2 = valid_params ? max(s2_const * in_scale * exp_v, 0.0) : 0.0;
    float out_mul = valid_params ? (in_scale * out_scale) : 1.0;
    uint group_size = (isfinite(spatial_taps) && spatial_taps >= 1.0)
        ? (1u + min(uint(round(spatial_taps)), 24u))
        : 3u;
    bool is_sparse = (flags & 12u) != 0u || inv_rate > 1.0;

    uint tid = gtid.y * 16u + gtid.x;
    if (tid == 0u) {
        tile_has_traced = 0u;
    }
    GroupMemoryBarrierWithGroupSync();

    // Step 1: load 32x32 halo of (luma, roughness) and pre-decoded 10-bit unit normal into group
    // memory. Shifting by (8, 8) mod 32 makes (ox=0, oy=0) land on this thread's own output pixel
    // `dtid.xy`, keeping `own_word` and `own_rgb` in registers for Step 3.
    uint own_word = 0xffffffffu;
    float3 own_rgb = 0.0;
    [unroll]
    for (uint oy = 0; oy < 32; oy += 16) {
        [unroll]
        for (uint ox = 0; ox < 32; ox += 16) {
            uint lx = (gtid.x + 8u + ox) & 31u;
            uint ly = (gtid.y + 8u + oy) & 31u;
            int2 coord = base + int2(lx, ly);
            bool inside = coord.x >= 0 && coord.y >= 0 && coord.x < dims.x && coord.y < dims.y;
            float2 yr = float2(0.0, -1.0);
            uint npack = 0u;
            if (inside) {
                uint word = rays[half_rays ? (uint2(coord) >> 1) : uint2(coord)];
                if (ox == 0u && oy == 0u) {
                    own_word = word;
                }
                if (word != 0xffffffffu && !is_culled_rt(word, is_sparse)) {
                    float3 c = samples[uint2(coord)].rgb;
                    c = isfinite(c) ? max(c, 0.0) : 0.0;
                    if (ox == 0u && oy == 0u) {
                        own_rgb = c;
                        tile_has_traced = 1u;
                    }
                    float4 mat = material[uint2(coord)];
                    uint3 b = uint3(saturate(mat.rgb) * 255.0 + 0.5);
                    yr = float2(dot(c, LUMA), mat.a);
                    npack = pack_n10(decode_normal(b.r | (b.g << 8) | (b.b << 16)));
                }
            }
            tile_yr[ly][lx] = yr;
            tile_n[ly][lx] = npack;
        }
    }
    GroupMemoryBarrierWithGroupSync();

    // Early out when the 16x16 output tile has no traced reflection pixels (sky/matte tiles).
    if (tile_has_traced == 0u) {
        if (dtid.x < width && dtid.y < height && is_culled_rt(own_word, is_sparse)) {
            lit[dtid.xy] = 0u;
        }
        return;
    }

    // Step 2: compute w2(A) for the 24x24 inner region and mean_G(w1) for the 16x16 output tile.
    for (uint idx = tid; idx < 576u; idx += 256u) {
        uint wy = idx / 24u;
        uint wx = idx - wy * 24u;
        uint lx = wx + 4u;
        uint ly = wy + 4u;
        float2 yr0 = tile_yr[ly][lx];
        if (yr0.y < 0.0) {
            w2_tile[wy][wx] = -1.0;
            continue;
        }
        float y0 = yr0.x;
        float r0 = yr0.y;
        int3 n0 = unpack_n10(tile_n[ly][lx]);
        float w1_0 = 1.0 / (1.0 + s1 * y0);
        float sum_wy = w1_0 * y0;
        float sum_w1 = w1_0;
        uint cnt = 1u;

        int2 gpos = base + int2(lx, ly);
        uint h0 = hash_u32(uint(gpos.x) * 1973u ^ uint(gpos.y) * 9277u ^ 17u);
        uint start = h0 % 81u;
        uint stride = 11u + 3u * ((h0 >> 8) & 15u);

        for (uint step = 0u; step < 81u && cnt < group_size; ++step) {
            uint k = (start + step * stride) % 81u;
            if (k == 40u)
                continue;
            int dy = int(k / 9u) - 4;
            int dx = int(k % 9u) - 4;
            uint nx = uint(int(lx) + dx);
            uint ny = uint(int(ly) + dy);
            float2 yrn = tile_yr[ny][nx];
            if (yrn.y < 0.0 || abs(yrn.y - r0) > max_rough_diff)
                continue;
            if (dot(unpack_n10(tile_n[ny][nx]), n0) < NORMAL_DOT_MIN)
                continue;
            float w1n = 1.0 / (1.0 + s1 * yrn.x);
            sum_wy += w1n * yrn.x;
            sum_w1 += w1n;
            cnt += 1u;
        }
        float a = sum_wy / sum_w1;
        w2_tile[wy][wx] = 1.0 / (1.0 + s2 * a);
        if (wx >= 4u && wx < 20u && wy >= 4u && wy < 20u) {
            w1m_tile[wy - 4u][wx - 4u] = sum_w1 / float(cnt);
        }
    }
    GroupMemoryBarrierWithGroupSync();

    // Step 3: average w2 over the matching window and scale this pixel's own sample.
    // Under fixed-rate sparse sub-sampling, untraced pixels (bit 29) write raw zero with no
    // neighbour copying, and traced pixels scale by `inv_rate = 4 / count` for unbiased energy.
    if (dtid.x >= width || dtid.y >= height)
        return;
    uint lx = gtid.x + 8u;
    uint ly = gtid.y + 8u;
    uint wx = gtid.x + 4u;
    uint wy = gtid.y + 4u;
    float2 yr0 = tile_yr[ly][lx];
    if (yr0.y < 0.0) {
        if (is_culled_rt(own_word, is_sparse)) {
            lit[dtid.xy] = 0u;
        }
        return;
    }
    // Adaptive tiers pass the 2-bit per-pixel rate tag in `own_word` bits 24..25:
    // - flags bit 2 (`adapt_sub`, codes 5..=6): tag 0..3 -> 16x, 8x, 4x, 2x
    // - flags bit 3 (`adapt_hi`, code 7): tag 0..3 -> 4x, 2x, 4/3x, 1x
    // - a pixel that is not a hardware ray's was never sub-sampled: 1x
    uint tag = (own_word >> 24u) & 3u;
    float rt_scale = (flags & 4u) != 0u
        ? exp2(float(4u - tag))
        : ((flags & 8u) != 0u ? (4.0 / float(tag + 1u)) : inv_rate);
    float rate_scale = (own_word & 0x80000000u) != 0u ? rt_scale : 1.0;
    if (!valid_params) {
        if (rate_scale != 1.0) {
            lit[dtid.xy] = packed(own_rgb * rate_scale);
        }
        return;
    }

    float y0 = yr0.x;
    float r0 = yr0.y;
    int3 n0 = unpack_n10(tile_n[ly][lx]);
    int wr = int(min(win_radius, 4u));
    float sum_w2 = 0.0;
    float cnt_w2 = 0.0;
    for (int dy = -wr; dy <= wr; ++dy) {
        for (int dx = -wr; dx <= wr; ++dx) {
            float w2n = w2_tile[uint(int(wy) + dy)][uint(int(wx) + dx)];
            if (w2n <= 0.0)
                continue;
            uint nx = uint(int(lx) + dx);
            uint ny = uint(int(ly) + dy);
            if (abs(tile_yr[ny][nx].y - r0) > max_rough_diff)
                continue;
            if (dot(unpack_n10(tile_n[ny][nx]), n0) < NORMAL_DOT_MIN)
                continue;
            sum_w2 += w2n;
            cnt_w2 += 1.0;
        }
    }
    float w1_0 = 1.0 / (1.0 + s1 * y0);
    float w1_m = w1m_tile[gtid.y][gtid.x];
    float w2_0 = w2_tile[wy][wx];
    float w2_m = cnt_w2 > 0.0 ? (sum_w2 / cnt_w2) : w2_0;
    float factor = (w1_0 / w1_m) * (w2_0 / w2_m) * out_mul * rate_scale;
    lit[dtid.xy] = packed(own_rgb * factor);
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    stage: ID3D12PipelineState,
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
}

// SAFETY: immutable, free-threaded D3D12 objects; lists record their uses in the card's order.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = crate::host::host()?;
        let code = super::compile_cs(SOURCE, "weight_norm")
            .inspect_err(|error| tracing::warn!(%error, "Ray Reconstruction: reflection weight pass failed to compile"))
            .ok()?;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the bytecode outlives both calls; plain creations and queries.
        unsafe {
            let root = crate::dlss::rr::root_signature(&host.device, SOURCE, &code).ok()?;
            let stage = host.device.CreateComputePipelineState::<ID3D12PipelineState>(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            }).ok()?;
            let views: ID3D12DescriptorHeap = host.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: RUN * RUNS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            }).ok()?;
            Some(Pass {
                root,
                stage,
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: host.device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
            })
        }
    }).as_ref()
}

/// Active whenever Ray Reconstruction is enabled.
pub(crate) fn on() -> bool {
    super::asked()
}

/// Ray words texture (`DXGI_FORMAT_R32_UINT`) written by the opaque ray pre-pass (`fd8393c7f4e0e3da`).
static RAYS: AtomicUsize = AtomicUsize::new(0);
static RAN: AtomicU32 = AtomicU32::new(0);

/// Records the ray words texture from the opaque reflection prepass.
pub(crate) fn note_rays(rays: usize) {
    RAYS.store(rays, Relaxed);
}

/// Source of the title's reflection scale and frame constant buffers at `4031c6c05fa7ec48`.
pub(crate) struct Inputs {
    pub scales_gpu: Option<super::BufferSlice>,
    pub frame_gpu: Option<super::BufferSlice>,
    pub in_scale: f32,
    pub out_scale: f32,
    pub s1_const: f32,
    pub s2_const: f32,
    pub spatial_taps: f32,
}

/// Runs the two-stage weight normalisation after `4031c6c05fa7ec48`, updating `lit` in place.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply(
    list: &HostList,
    samples: usize,
    material: usize,
    material_words: Option<[u32; 10]>,
    exposure: usize,
    exposure_words: Option<[u32; 10]>,
    lit: usize,
    c: Inputs,
) -> bool {
    let rays = RAYS.load(Relaxed);
    if rays == 0 {
        return false;
    }
    if c.scales_gpu.is_none()
        && (!c.in_scale.is_finite() || !c.out_scale.is_finite() || c.in_scale <= 0.0 || c.out_scale <= 0.0)
    {
        return false;
    }
    if c.frame_gpu.is_none() && (!c.s1_const.is_finite() || !c.s2_const.is_finite() || c.s2_const <= 0.0) {
        return false;
    }
    let [samples, rays, material, exposure, target] = [samples, rays, material, exposure, lit].map(|t| t as This);
    let (Some(pass), Some(host)) = (pass(), crate::host::host()) else { return false };
    let [Some(to), Some(from), Some(words), Some(mat), Some(light)] =
        [target, samples, rays, material, exposure].map(crate::resource::host_resource) else { return false };
    // SAFETY: live host resources.
    let [to_desc, from_desc, words_desc, mat_desc] = unsafe { [to.GetDesc(), from.GetDesc(), words.GetDesc(), mat.GetDesc()] };
    let rays_ok = (words_desc.Width, words_desc.Height) == (to_desc.Width, to_desc.Height)
        || (words_desc.Width, words_desc.Height) == (to_desc.Width.div_ceil(2), to_desc.Height.div_ceil(2));
    if to_desc.Format != DXGI_FORMAT_R32_UINT
        || from_desc.Format != DXGI_FORMAT_R11G11B10_FLOAT
        || words_desc.Format != DXGI_FORMAT_R32_UINT
        || !rays_ok
        || [from_desc, mat_desc].iter().any(|d| (d.Width, d.Height) != (to_desc.Width, to_desc.Height))
    {
        super::once!(
            warn,
            target = ?(to_desc.Width, to_desc.Height, to_desc.Format.0),
            samples = ?(from_desc.Width, from_desc.Height, from_desc.Format.0),
            rays = ?(words_desc.Width, words_desc.Height, words_desc.Format.0),
            material = ?(mat_desc.Width, mat_desc.Height, mat_desc.Format.0),
            "Ray Reconstruction: reflection weight pass skipped due to mismatched texture size or format"
        );
        return false;
    }

    let win_radius: u32 = 4;

    const READ: u32 = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 as u32;
    for this in [samples, rays, material, exposure] {
        crate::list::uses(list, this, READ);
    }
    crate::list::uses(list, target, D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0 as u32);

    let first = pass.next.fetch_add(1, Relaxed) % RUNS * RUN;
    let cpu = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((first + k) * pass.step) as usize };
    let mat_srv = material_words.map(|w| crate::descriptor::host::srv_desc(&w));
    let exp_srv = exposure_words.map(|w| crate::descriptor::host::srv_desc(&w));
    let opaque_code = super::reflection_keep_mask() & 7;
    let adapt_sub = matches!(opaque_code, 5 | 6);
    let adapt_hi = opaque_code == 7;
    let flags = u32::from(c.scales_gpu.is_some())
        | (u32::from(c.frame_gpu.is_some()) << 1)
        | (u32::from(adapt_sub) << 2)
        | (u32::from(adapt_hi) << 3);
    let inv_rate = super::reflection_opaque_inv_rate();
    let root_constants: [u32; 9] = [
        flags,
        c.in_scale.to_bits(),
        c.out_scale.to_bits(),
        c.s1_const.to_bits(),
        c.s2_const.to_bits(),
        c.spatial_taps.to_bits(),
        win_radius,
        0.1f32.to_bits(),
        inv_rate.to_bits(),
    ];
    let l = &list.list;
    // SAFETY: an open list; slots of our heap; live resources in the states set above.
    unsafe {
        host.device.CreateShaderResourceView(from, None, cpu(0));
        host.device.CreateShaderResourceView(words, None, cpu(1));
        host.device.CreateShaderResourceView(mat, mat_srv.as_ref().map(|d| d as *const _), cpu(2));
        host.device.CreateShaderResourceView(light, exp_srv.as_ref().map(|d| d as *const _), cpu(3));
        super::write_raw_buffer_srv(&host.device, c.scales_gpu.as_ref(), cpu(4));
        super::write_raw_buffer_srv(&host.device, c.frame_gpu.as_ref(), cpu(5));
        host.device.CreateUnorderedAccessView(to, None, None, cpu(6));
        l.ResourceBarrier(&[super::uav_barrier(to)]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(&pass.stage);
        l.SetComputeRoot32BitConstants(0, root_constants.len() as u32, root_constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(first * pass.step) });
        l.Dispatch((to_desc.Width as u32).div_ceil(16), to_desc.Height.div_ceil(16), 1);
        l.ResourceBarrier(&[super::uav_barrier(to)]);
    }
    if let Some(slice) = &c.scales_gpu {
        list.keep(&slice.buffer);
    }
    if let Some(slice) = &c.frame_gpu {
        list.keep(&slice.buffer);
    }
    if RAN.fetch_add(1, Relaxed) == 0 {
        tracing::info!(
            size = ?(to_desc.Width, to_desc.Height),
            gpu_scales = c.scales_gpu.is_some(),
            gpu_frame = c.frame_gpu.is_some(),
            win_radius,
            "Ray Reconstruction: two-stage reflection weight normalisation active"
        );
    }
    true
}

#[cfg(all(test, windows))]
mod tests {
    use super::SOURCE;

    #[test]
    fn compiles_reflection_energy_shader() {
        let bytecode = super::super::compile_cs(SOURCE, "weight_norm")
            .expect("weight_norm HLSL must compile");
        assert!(!bytecode.is_empty());
    }

    const SIDE: usize = 16;
    const KEPT: u32 = 0x1234_5678;

    /// Runs the pass on the default adapter (WARP faults on it) over one tile whose samples are
    /// all 1.0 and whose ray words are `words`, with no exposure (so that only the ray rates
    /// scale a pixel), and gives what the lit image holds after, which held [`KEPT`]. `None`
    /// without a device.
    fn run(flags: u32, inv_rate: f32, words: &[u32; SIDE * SIDE]) -> Option<Vec<u32>> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::core::Interface;
        const ROW: usize = 256;
        const TEXELS: u64 = (ROW * SIDE) as u64;
        // SAFETY: plain creations; everything lives until the fence says the device is done.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
            let device = device.expect("a device");
            let code = super::super::compile_cs(SOURCE, "weight_norm").expect("compiled");
            let root = crate::dlss::rr::root_signature(&device, SOURCE, &code).expect("a root signature");
            let stage: ID3D12PipelineState = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .expect("a pipeline");
            let make = |kind, desc: D3D12_RESOURCE_DESC, state| -> ID3D12Resource {
                let mut made = None;
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a resource");
                made.expect("a resource")
            };
            let one = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
            let buffer = |kind, state| {
                make(kind, D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 3 * TEXELS,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: one,
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                }, state)
            };
            let image = |format, flags| {
                make(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: SIDE as u64,
                    Height: SIDE as u32,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: one,
                    Flags: flags,
                    ..Default::default()
                }, D3D12_RESOURCE_STATE_COPY_DEST)
            };
            let up = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let samples = image(DXGI_FORMAT_R11G11B10_FLOAT, D3D12_RESOURCE_FLAG_NONE);
            let rays = image(DXGI_FORMAT_R32_UINT, D3D12_RESOURCE_FLAG_NONE);
            let lit = image(DXGI_FORMAT_R32_UINT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            let mut to = std::ptr::null_mut();
            up.Map(0, None, Some(&mut to)).expect("mapped");
            // 1.0 in each channel of R11G11B10_FLOAT: exponent 15, no mantissa.
            let grey = 15u32 << 6 | 15 << (11 + 6) | 15 << (22 + 5);
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let at = y * ROW / 4 + x;
                    let to = to.cast::<u32>();
                    to.add(at).write(grey);
                    to.add(TEXELS as usize / 4 + at).write(words[y * SIDE + x]);
                    to.add(2 * TEXELS as usize / 4 + at).write(KEPT);
                }
            }
            up.Unmap(0, None);

            let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: super::RUN,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .expect("a heap");
            let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
            let cpu = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: views.GetCPUDescriptorHandleForHeapStart().ptr + k * step };
            device.CreateShaderResourceView(&samples, None, cpu(0));
            device.CreateShaderResourceView(&rays, None, cpu(1));
            // No material (a mirror facing one way everywhere) and no exposure.
            let none = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                },
            };
            device.CreateShaderResourceView(None, Some(&none), cpu(2));
            device.CreateShaderResourceView(None, Some(&none), cpu(3));
            super::super::write_raw_buffer_srv(&device, None, cpu(4));
            super::super::write_raw_buffer_srv(&device, None, cpu(5));
            device.CreateUnorderedAccessView(&lit, None, None, cpu(6));

            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            let texture = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(r.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let texels = |r: &ID3D12Resource, k: u64, format| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(r.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: k * TEXELS,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: SIDE as u32,
                            Height: SIDE as u32,
                            Depth: 1,
                            RowPitch: ROW as u32,
                        },
                    },
                },
            };
            let copy = |mut to: D3D12_TEXTURE_COPY_LOCATION, mut from: D3D12_TEXTURE_COPY_LOCATION| {
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                std::mem::ManuallyDrop::drop(&mut to.pResource);
                std::mem::ManuallyDrop::drop(&mut from.pResource);
            };
            let turn = |r: &ID3D12Resource, before, after| {
                let mut barrier = D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: std::mem::ManuallyDrop::new(Some(r.clone())),
                            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                            StateBefore: before,
                            StateAfter: after,
                        }),
                    },
                    ..Default::default()
                };
                list.ResourceBarrier(std::slice::from_ref(&barrier));
                std::mem::ManuallyDrop::drop(&mut (*barrier.Anonymous.Transition).pResource);
            };
            for (k, (r, format)) in [(&samples, DXGI_FORMAT_R11G11B10_FLOAT), (&rays, DXGI_FORMAT_R32_UINT), (&lit, DXGI_FORMAT_R32_UINT)]
                .into_iter()
                .enumerate()
            {
                copy(texture(r), texels(&up, k as u64, format));
            }
            turn(&samples, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            turn(&rays, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            turn(&lit, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let ones = 1f32.to_bits();
            let words: [u32; 9] = [flags, ones, ones, ones, ones, ones, 4, 0.1f32.to_bits(), inv_rate.to_bits()];
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&stage);
            list.SetComputeRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, views.GetGPUDescriptorHandleForHeapStart());
            list.Dispatch(1, 1, 1);
            turn(&lit, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            copy(texels(&back, 0, DXGI_FORMAT_R32_UINT), texture(&lit));
            list.Close().expect("closed");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            queue.Signal(&fence, 1).expect("signalled");
            fence.SetEventOnCompletion(1, Default::default()).expect("waited");
            let mut from = std::ptr::null_mut();
            back.Map(0, None, Some(&mut from)).expect("mapped");
            let from = from.cast::<u32>();
            Some((0..SIDE * SIDE).map(|i| from.add(i / SIDE * ROW / 4 + i % SIDE).read()).collect())
        }
    }

    /// A grey of `level` as the pass stores it (R9G9B9E5).
    fn grey(level: f32) -> u32 {
        let exponent = level.log2().floor() as i32 + 16;
        let mantissa = (level / 2f32.powi(exponent - 24) + 0.5) as u32;
        mantissa | mantissa << 9 | mantissa << 18 | (exponent as u32) << 27
    }

    /// The ray budget culls and tags hardware rays alone. A pixel answered on screen (ray word
    /// bits 31 and 30 clear) or by the fallback (bit 30) keeps its light, whatever its tag and
    /// bit 29 hold; a traced one is raised by its rate, a culled one is zeroed for the denoiser.
    #[test]
    fn only_hardware_rays_are_raised_by_their_rate_or_zeroed() {
        const RAY: u32 = 0x8000_0000;
        const CULLED: u32 = 0x2000_0000;
        let mut words = [u32::MAX; SIDE * SIDE];
        let cases = [
            (RAY, 16.0),
            (RAY | 1 << 24, 8.0),
            (RAY | 2 << 24, 4.0),
            (RAY | 3 << 24, 2.0),
            (RAY | CULLED, 0.0),
            // Never sub-sampled: as they are.
            (0x0000_0001, 1.0),
            (0x4000_0001, 1.0),
            (2 << 24, 1.0),
            (CULLED, 1.0),
            (0x4000_0000 | CULLED, 1.0),
            (u32::MAX, 1.0),
        ];
        for (at, (word, _)) in cases.iter().enumerate() {
            words[at * 17] = *word;
        }
        let expected = |scale: f32| match scale {
            1.0 => KEPT,
            0.0 => 0,
            s => grey(s),
        };
        // Bit 2: the tag is the rate (16, 8, 4 or 2 times).
        let Some(lit) = run(4, 1.0, &words) else {
            eprintln!("no D3D12 device: skipped");
            return;
        };
        for (at, (word, scale)) in cases.iter().enumerate() {
            assert_eq!(lit[at * 17], expected(*scale), "ray word {word:#010x}: {:#010x}", lit[at * 17]);
        }
        // One rate for all rays (a quarter traced), then no sub-sampling at all: nothing zeroed.
        let lit = run(0, 4.0, &words).expect("the device");
        for (at, (word, scale)) in cases.iter().enumerate() {
            let scale = if *scale > 1.0 { 4.0 } else { *scale };
            assert_eq!(lit[at * 17], expected(scale), "ray word {word:#010x} at a quarter: {:#010x}", lit[at * 17]);
        }
        assert!(run(0, 1.0, &words).expect("the device").iter().all(|&l| l == KEPT), "a tier that culls no ray changes nothing here");
    }

    /// Scales that are numbers and whose product is none leave the title's own light; ordinary ones do not.
    #[test]
    fn scales_whose_product_is_no_number_change_nothing() {
        use super::super::passrig::{Input, Picture, run};
        use windows::Win32::Graphics::Dxgi::Common::*;
        const TILE: [u32; 2] = [SIDE as u32; 2];
        let lit = |[scale_in, scale_out, first, second]: [f32; 4]| -> Option<Vec<u32>> {
            let grey = 15u32 << 6 | 15 << (11 + 6) | 15 << (22 + 5);
            let inputs = [
                Input::Texture(Picture::of(DXGI_FORMAT_R11G11B10_FLOAT, TILE, |_, _| grey.to_le_bytes())),
                Input::Texture(Picture::of(DXGI_FORMAT_R32_UINT, TILE, |_, _| 0x8000_0001u32.to_le_bytes())),
                Input::NoTexture,
                Input::Texture(Picture::of(DXGI_FORMAT_R32_FLOAT, TILE, |_, _| 1f32.to_le_bytes())),
                Input::NoBuffer,
                Input::NoBuffer,
            ];
            let words = [0, scale_in.to_bits(), scale_out.to_bits(), first.to_bits(), second.to_bits(), 4f32.to_bits(), 4, 0.1f32.to_bits(), 1f32.to_bits()];
            let kept = [Picture::of(DXGI_FORMAT_R32_UINT, TILE, |_, _| KEPT.to_le_bytes())];
            let out = run(SOURCE, "weight_norm", 16, TILE, &words, &inputs, &kept)?;
            Some(out[0].chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
        };
        let Some(plain) = lit([1.0, 2.0, 1.0, 1.0]) else {
            eprintln!("no D3D12 device: skipped");
            return;
        };
        assert!(plain.iter().all(|&l| l == grey(2.0)), "{:#010x}", plain[0]);
        for broken in [[1e30, 1e30, 1.0, 1.0], [1e30, 1.0, 1e30, 1.0], [1e30, 1.0, 1.0, 1e30]] {
            assert!(lit(broken).expect("the device").iter().all(|&l| l == KEPT), "{broken:?}");
        }
    }
}
