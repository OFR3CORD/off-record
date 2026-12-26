//! On the host card: that a structure's build preference changes no hit, and what each
//! preference costs to build, to update and to trace (printed; `--nocapture` shows it).
//!
//! The scene is ours: a ball of [`TRIANGLES`] triangles as a bottom level, instances of it
//! spread in a box, rays from a hash of their index. Each ray's closest hit (instance,
//! triangle, t) is read back and compared between the preferences. Needs `DXC` (the path of
//! dxc.exe, with dxil.dll beside it) for the ray program; skipped without it, without a host
//! card, or without ray tracing on it.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

/// The ball's triangles.
const TRIANGLES: u32 = 3000;

const RAYS: &str = r"
cbuffer C : register(b0) { uint rays; uint seed; float reach; uint flags; };
RaytracingAccelerationStructure scene : register(t0);
RWByteAddressBuffer outb : register(u0);
uint hash(uint x) { x ^= x >> 16; x *= 0x7feb352dU; x ^= x >> 15; x *= 0x846ca68bU; x ^= x >> 16; return x; }
float unit(uint x) { return float(x >> 8) * (1.0 / 16777216.0); }
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    if (i >= rays) return;
    uint h = hash(i * 7u + seed);
    float3 o = (float3(unit(hash(h + 1u)), unit(hash(h + 2u)), unit(hash(h + 3u))) * 2.0 - 1.0) * reach;
    float3 d = normalize(float3(unit(hash(h + 4u)), unit(hash(h + 5u)), unit(hash(h + 6u))) * 2.0 - 0.999);
    RayDesc r;
    r.Origin = o;
    r.Direction = d;
    r.TMin = 0.0;
    r.TMax = 1.0e6;
    RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> q;
    q.TraceRayInline(scene, flags, 0xFF, r);
#ifdef CANDIDATES
    // (every candidate commits: the least a program that looks at its candidates can do)
    while (q.Proceed()) {
        if (q.CandidateType() == CANDIDATE_NON_OPAQUE_TRIANGLE) q.CommitNonOpaqueTriangleHit();
    }
#else
    while (q.Proceed()) {}
#endif
    uint3 v = uint3(0xFFFFFFFFu, 0xFFFFFFFFu, 0xFFFFFFFFu);
    if (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
        v = uint3(q.CommittedInstanceIndex(), q.CommittedPrimitiveIndex(), asuint(q.CommittedRayT()));
    }
    outb.Store3(12u * i, v);
}
";

struct Gpu {
    device: ID3D12Device5,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList4,
    fence: ID3D12Fence,
    value: u64,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// The ray program whose loop commits every candidate.
    pso_candidates: ID3D12PipelineState,
    stamps: ID3D12QueryHeap,
    stamps_back: ID3D12Resource,
    stamp: u32,
}

const STAMPS: u32 = 4096;

fn buffer(
    device: &ID3D12Device5,
    heap: D3D12_HEAP_TYPE,
    size: u64,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: valid buffer creation parameters.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out).unwrap() };
    out.unwrap()
}

/// The ray program, compiled by dxc.exe (`candidates`: with the loop that commits every
/// candidate); `None` without `DXC`.
fn ray_program(candidates: bool) -> Option<Vec<u8>> {
    let dxc = std::env::var("DXC").ok()?;
    let dir = std::env::temp_dir();
    // (A name of its own for every call: the tests run on several threads, and two dxc
    // processes writing one file end in "used by another process".)
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("larp-rt-tune-rays-{}-{}-{call}", std::process::id(), u8::from(candidates));
    let (source, out) = (dir.join(format!("{name}.hlsl")), dir.join(format!("{name}.dxil")));
    std::fs::write(&source, RAYS).ok()?;
    let status = std::process::Command::new(dxc)
        .args(["-T", "cs_6_5", "-E", "main", "-D", if candidates { "CANDIDATES=1" } else { "PLAIN=1" }, "-Fo"])
        .arg(&out)
        .arg(&source)
        .output()
        .ok()?;
    assert!(status.status.success(), "dxc: {}", String::from_utf8_lossy(&status.stderr));
    std::fs::read(&out).ok()
}

impl Gpu {
    fn new() -> Option<Gpu> {
        let (Some(code), Some(code_candidates)) = (ray_program(false), ray_program(true)) else {
            eprintln!("skipped: no DXC here");
            return None;
        };
        let Some(host) = crate::host::host() else {
            eprintln!("skipped: no host GPU here");
            return None;
        };
        let Ok(device) = host.device.cast::<ID3D12Device5>() else {
            eprintln!("skipped: no ray tracing on the host device");
            return None;
        };
        let params = [
            crate::host::root_param_constants(0, 4),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ];
        let root = crate::host::root_signature_from_params(&host.device, &params).expect("root signature");
        // SAFETY: standalone D3D12 objects on the live host device, for this test alone.
        unsafe {
            let pso: ID3D12PipelineState = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .ok()
                .or_else(|| {
                    eprintln!("skipped: the ray program has no pipeline here (no inline ray tracing)");
                    None
                })?;
            let pso_candidates: ID3D12PipelineState = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code_candidates.as_ptr().cast(),
                        BytecodeLength: code_candidates.len(),
                    },
                    ..Default::default()
                })
                .ok()?;
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList4 =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, &pso).unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let mut stamps: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: STAMPS, NodeMask: 0 },
                    &mut stamps,
                )
                .unwrap();
            let stamps_back =
                buffer(&device, D3D12_HEAP_TYPE_READBACK, u64::from(STAMPS) * 8, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            Some(Gpu { device, queue, alloc, list, fence, value: 0, root, pso, pso_candidates, stamps: stamps.unwrap(), stamps_back, stamp: 0 })
        }
    }

    fn buffer(&self, heap: D3D12_HEAP_TYPE, size: u64, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        buffer(&self.device, heap, size, flags, state)
    }

    /// A buffer the card reads, holding `bytes`.
    fn upload(&self, bytes: &[u8]) -> ID3D12Resource {
        let b = self.buffer(D3D12_HEAP_TYPE_UPLOAD, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
        // SAFETY: the mapping is at least `bytes` long.
        unsafe {
            let mut p = std::ptr::null_mut();
            b.Map(0, None, Some(&mut p)).unwrap();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
            b.Unmap(0, None);
        }
        b
    }

    /// A buffer structures are built into, or their scratch.
    fn structures(&self, size: u64, scratch: bool) -> ID3D12Resource {
        let state = if scratch { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE };
        self.buffer(D3D12_HEAP_TYPE_DEFAULT, size, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, state)
    }

    fn begin(&mut self) {
        // SAFETY: the list is closed and its last run is over ([`Gpu::run`] waits).
        unsafe {
            self.alloc.Reset().unwrap();
            self.list.Reset(&self.alloc, &self.pso).unwrap();
            self.list.SetComputeRootSignature(&self.root);
        }
        self.stamp = 0;
    }

    /// A timestamp here; its number.
    fn mark(&mut self) -> usize {
        assert!(self.stamp < STAMPS);
        // SAFETY: an open list and its heap.
        unsafe { self.list.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, self.stamp) };
        self.stamp += 1;
        self.stamp as usize - 1
    }

    fn barrier(&self) {
        let b = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        // SAFETY: an open list.
        unsafe { self.list.ResourceBarrier(&[b]) };
    }

    /// Runs the list; the timestamps marked on it, in milliseconds from the first.
    fn run(&mut self) -> Vec<f64> {
        // SAFETY: an open list; waited for before anything it uses is dropped.
        let ticks: Vec<u64> = unsafe {
            if self.stamp > 0 {
                self.list.ResolveQueryData(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0, self.stamp, &self.stamps_back, 0);
            }
            self.list.Close().unwrap();
            let cmd: ID3D12CommandList = self.list.cast().unwrap();
            self.queue.ExecuteCommandLists(&[Some(cmd)]);
            self.value += 1;
            self.queue.Signal(&self.fence, self.value).unwrap();
            while self.fence.GetCompletedValue() < self.value {
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            self.stamps_back.Map(0, None, Some(&mut p)).unwrap();
            let t = std::slice::from_raw_parts(p.cast::<u64>(), self.stamp as usize).to_vec();
            self.stamps_back.Unmap(0, None);
            t
        };
        // SAFETY: a live queue.
        let per_ms = unsafe { self.queue.GetTimestampFrequency().unwrap() } as f64 / 1000.0;
        ticks.iter().map(|&t| t.wrapping_sub(ticks[0]) as f64 / per_ms).collect()
    }

    fn sizes(&self, inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: inputs whose descriptions live through the call.
        unsafe { self.device.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut info) };
        info
    }

    fn build(&self, inputs: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS, dest: u64, source: u64, scratch: u64) {
        let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
            DestAccelerationStructureData: dest,
            Inputs: inputs,
            SourceAccelerationStructureData: source,
            ScratchAccelerationStructureData: scratch,
        };
        // SAFETY: an open list; the buffers live until the list has run.
        unsafe { self.list.BuildRaytracingAccelerationStructure(&desc, None) };
    }

    /// `rays` rays into the top level at `top`, their hits into `out` (12 bytes a ray).
    fn trace(&self, top: u64, out: &ID3D12Resource, rays: u32, reach: f32) {
        self.trace_as(top, out, rays, reach, false, 0);
    }

    /// [`Gpu::trace`] with the ray flags `flags`, and (`candidates`) by the program whose loop
    /// commits every candidate.
    fn trace_as(&self, top: u64, out: &ID3D12Resource, rays: u32, reach: f32, candidates: bool, flags: u32) {
        let constants = [rays, 12345, reach.to_bits(), flags];
        // SAFETY: an open list with the ray program's root signature and pipeline; live buffers.
        unsafe {
            self.list.SetPipelineState(if candidates { &self.pso_candidates } else { &self.pso });
            self.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            self.list.SetComputeRootShaderResourceView(1, top);
            self.list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
            self.list.Dispatch(rays.div_ceil(64), 1, 1);
        }
    }

    /// The first `len` bytes of `from` (in unordered access), read back.
    fn read(&mut self, from: &ID3D12Resource, len: usize) -> Vec<u8> {
        let back = self.buffer(D3D12_HEAP_TYPE_READBACK, len as u64, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        self.begin();
        // SAFETY: an open list, live buffers of at least `len` bytes.
        unsafe {
            self.list.ResourceBarrier(&[crate::host::transition(from, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            self.list.CopyBufferRegion(&back, 0, from, 0, len as u64);
            self.list.ResourceBarrier(&[crate::host::transition(from, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        }
        self.run();
        // SAFETY: the mapping is at least `len` long.
        unsafe {
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).unwrap();
            let v = std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec();
            back.Unmap(0, None);
            v
        }
    }
}

/// The ball: [`TRIANGLES`] triangles of a sphere of radius 1 whose surface is pushed in and
/// out by `phase` (the second pose is the first one moved, as a skinned mesh's), 36 bytes a
/// triangle.
fn ball(phase: f32) -> Vec<u8> {
    let (rows, cols) = (30u32, TRIANGLES / 2 / 30);
    let point = |r: u32, c: u32| -> [f32; 3] {
        let (v, u) = (r as f32 / rows as f32 * std::f32::consts::PI, c as f32 / cols as f32 * std::f32::consts::TAU);
        let radius = 1.0 + 0.15 * (5.0 * u + phase).sin() * (4.0 * v + phase).cos();
        [radius * v.sin() * u.cos(), radius * v.cos(), radius * v.sin() * u.sin()]
    };
    let mut out = Vec::with_capacity(TRIANGLES as usize * 36);
    for r in 0..rows {
        for c in 0..cols {
            let quad = [point(r, c), point(r + 1, c), point(r + 1, c + 1), point(r, c + 1)];
            for corner in [0, 1, 2, 0, 2, 3] {
                for x in quad[corner] {
                    out.extend_from_slice(&x.to_le_bytes());
                }
            }
        }
    }
    assert_eq!(out.len(), TRIANGLES as usize * 36);
    out
}

fn ball_geometry(vertices: u64) -> D3D12_RAYTRACING_GEOMETRY_DESC {
    ball_geometry_as(vertices, true)
}

fn ball_geometry_as(vertices: u64, opaque: bool) -> D3D12_RAYTRACING_GEOMETRY_DESC {
    D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: if opaque { D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE } else { D3D12_RAYTRACING_GEOMETRY_FLAG_NONE },
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: DXGI_FORMAT_UNKNOWN,
                VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                IndexCount: 0,
                VertexCount: TRIANGLES * 3,
                IndexBuffer: 0,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: vertices, StrideInBytes: 12 },
            },
        },
    }
}

fn bottom_inputs(flags: u32, geometry: &D3D12_RAYTRACING_GEOMETRY_DESC) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags as i32),
        NumDescs: 1,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: geometry },
    }
}

fn top_inputs(flags: u32, count: u32, instances: u64) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags as i32),
        NumDescs: count,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: instances },
    }
}

/// `count` instance descriptions (64 bytes each): instance i of the bottom level `bottom(i)`,
/// at a place in a box of half side `reach` and with a size both from a hash of i.
fn instances(count: u32, reach: f32, bottom: impl Fn(u32) -> u64) -> Vec<u8> {
    let mut state = 0x2545_F491u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 8) as f32 / 16_777_216.0
    };
    let mut out = Vec::with_capacity(count as usize * 64);
    for i in 0..count {
        let scale = 0.5 + 2.5 * next();
        let at = [next(), next(), next()].map(|x| (2.0 * x - 1.0) * reach);
        let rows = [[scale, 0.0, 0.0, at[0]], [0.0, scale, 0.0, at[1]], [0.0, 0.0, scale, at[2]]];
        for x in rows.iter().flatten() {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.extend_from_slice(&(i | 0xFF00_0000).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&bottom(i).to_le_bytes());
    }
    out
}

/// The rays' hits that differ between `a` and `b`: (in instance or triangle, in t's bits
/// alone, the largest relative difference of t), and the rays that hit in `a`.
fn differing(a: &[u8], b: &[u8]) -> (usize, usize, f32, usize) {
    let words = |x: &[u8]| -> Vec<[u32; 3]> {
        x.chunks_exact(12)
            .map(|c| [0, 4, 8].map(|o| u32::from_le_bytes(c[o..o + 4].try_into().unwrap())))
            .collect()
    };
    let (a, b) = (words(a), words(b));
    let (mut which, mut bits, mut worst, mut hits) = (0, 0, 0f32, 0);
    for (x, y) in a.iter().zip(&b) {
        hits += usize::from(x[0] != u32::MAX);
        if x[0] != y[0] || x[1] != y[1] {
            which += 1;
        } else if x[2] != y[2] {
            bits += 1;
            let (tx, ty) = (f32::from_bits(x[2]), f32::from_bits(y[2]));
            worst = worst.max(((tx - ty) / tx).abs());
        }
    }
    (which, bits, worst, hits)
}

const PREFERENCES: [(&str, u32); 3] = [("none", 0), ("fast trace", 0x4), ("fast build", 0x8)];

/// A top level over the same instances built with each preference gives every ray the same
/// closest hit; printed: what each costs to build and to trace.
#[test]
fn a_top_levels_preference_changes_no_hit() {
    let Some(mut gpu) = Gpu::new() else { return };
    const INSTANCES: u32 = 4096;
    const RAYS: u32 = 1 << 20;
    const REACH: f32 = 120.0;
    const ROUNDS: usize = 12;
    let vertices = gpu.upload(&ball(0.0));
    // SAFETY: live buffers.
    let geometry = ball_geometry(unsafe { vertices.GetGPUVirtualAddress() });
    let bottom_in = bottom_inputs(0x4, &geometry);
    let bottom_size = gpu.sizes(&bottom_in);
    if bottom_size.ResultDataMaxSizeInBytes == 0 {
        eprintln!("skipped: no ray tracing on the host device");
        return;
    }
    let bottom = gpu.structures(bottom_size.ResultDataMaxSizeInBytes, false);
    // SAFETY: a live buffer.
    let bottom_at = unsafe { bottom.GetGPUVirtualAddress() };
    let descs = gpu.upload(&instances(INSTANCES, REACH, |_| bottom_at));
    // SAFETY: a live buffer.
    let descs_at = unsafe { descs.GetGPUVirtualAddress() };
    let sizes: Vec<_> = PREFERENCES.iter().map(|&(_, f)| gpu.sizes(&top_inputs(f, INSTANCES, descs_at))).collect();
    let scratch_len = sizes.iter().map(|s| s.ScratchDataSizeInBytes).max().unwrap().max(bottom_size.ScratchDataSizeInBytes);
    let scratch = gpu.structures(scratch_len, true);
    // SAFETY: a live buffer.
    let scratch_at = unsafe { scratch.GetGPUVirtualAddress() };
    let tops: Vec<_> = sizes.iter().map(|s| gpu.structures(s.ResultDataMaxSizeInBytes, false)).collect();
    let outs: Vec<_> = PREFERENCES
        .iter()
        .map(|_| gpu.buffer(D3D12_HEAP_TYPE_DEFAULT, u64::from(RAYS) * 12, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS))
        .collect();
    // SAFETY: live buffers.
    let top_at: Vec<u64> = tops.iter().map(|t| unsafe { t.GetGPUVirtualAddress() }).collect();

    gpu.begin();
    gpu.build(bottom_in, bottom_at, 0, scratch_at);
    gpu.barrier();
    // Each preference's build and trace by turns, timed; the first round is not counted.
    let mut marks = Vec::new();
    for _ in 0..=ROUNDS {
        for (k, &(_, flags)) in PREFERENCES.iter().enumerate() {
            let a = gpu.mark();
            gpu.build(top_inputs(flags, INSTANCES, descs_at), top_at[k], 0, scratch_at);
            gpu.barrier();
            let b = gpu.mark();
            gpu.trace(top_at[k], &outs[k], RAYS, REACH);
            gpu.barrier();
            let c = gpu.mark();
            marks.push((k, a, b, c));
        }
    }
    let ms = gpu.run();
    let hits: Vec<Vec<u8>> = outs.iter().map(|o| gpu.read(o, RAYS as usize * 12)).collect();
    for (k, &(name, _)) in PREFERENCES.iter().enumerate() {
        let mine: Vec<_> = marks.iter().filter(|m| m.0 == k).skip(1).collect();
        let build = mine.iter().map(|m| ms[m.2] - ms[m.1]).sum::<f64>() / mine.len() as f64;
        let trace = mine.iter().map(|m| ms[m.3] - ms[m.2]).sum::<f64>() / mine.len() as f64;
        let (which, bits, worst, hit) = differing(&hits[0], &hits[k]);
        eprintln!(
            "top level, {INSTANCES} instances, preference {name}: {} bytes, build {build:.4} ms, {RAYS} rays {trace:.4} ms; \
             against no preference: {which} rays with another instance or triangle, {bits} with another t alone (at most \
             {worst:e} relative); {hit} rays hit",
            sizes[k].ResultDataMaxSizeInBytes,
        );
        assert!(hit > RAYS as usize / 20 && hit < RAYS as usize, "the scene is hit by some rays and missed by some: {hit}");
        assert_eq!(which, 0, "preference {name}: a ray's closest hit is another triangle");
        assert!(worst < 1e-5, "preference {name}: a ray's closest hit is at another t ({worst:e} relative)");
    }
}

/// Bottom levels that take updates, built and then updated to a moved pose with each
/// preference, give every ray the same closest hit; printed: what a batch of them costs to
/// build, to update (with and without a barrier between the updates) and to trace.
#[test]
fn an_updated_bottom_levels_preference_changes_no_hit() {
    let Some(mut gpu) = Gpu::new() else { return };
    const BOTTOMS: u32 = 200;
    const RAYS: u32 = 1 << 20;
    const REACH: f32 = 14.0;
    const ROUNDS: usize = 8;
    let poses = [gpu.upload(&ball(0.0)), gpu.upload(&ball(1.3))];
    // SAFETY: live buffers.
    let geometries = poses.each_ref().map(|p| ball_geometry(unsafe { p.GetGPUVirtualAddress() }));
    const ALLOW_UPDATE: u32 = 0x1;
    const PERFORM_UPDATE: u32 = 0x20;
    let mut results = Vec::new();
    for &(name, prefer) in &PREFERENCES {
        let flags = prefer | ALLOW_UPDATE;
        let size = gpu.sizes(&bottom_inputs(flags, &geometries[0]));
        if size.ResultDataMaxSizeInBytes == 0 {
            eprintln!("skipped: no ray tracing on the host device");
            return;
        }
        let each = size.ResultDataMaxSizeInBytes.next_multiple_of(256);
        let each_scratch = size.ScratchDataSizeInBytes.max(size.UpdateScratchDataSizeInBytes).next_multiple_of(256);
        let store = gpu.structures(each * u64::from(BOTTOMS), false);
        let scratch = gpu.structures(each_scratch * u64::from(BOTTOMS), true);
        // SAFETY: live buffers.
        let (store_at, scratch_at) = unsafe { (store.GetGPUVirtualAddress(), scratch.GetGPUVirtualAddress()) };
        let descs = gpu.upload(&instances(BOTTOMS, REACH, |i| store_at + each * u64::from(i)));
        // SAFETY: a live buffer.
        let descs_at = unsafe { descs.GetGPUVirtualAddress() };
        let top_in = top_inputs(0x4, BOTTOMS, descs_at);
        let top_size = gpu.sizes(&top_in);
        let top = gpu.structures(top_size.ResultDataMaxSizeInBytes, false);
        let top_scratch = gpu.structures(top_size.ScratchDataSizeInBytes, true);
        // SAFETY: live buffers.
        let (top_at, top_scratch_at) = unsafe { (top.GetGPUVirtualAddress(), top_scratch.GetGPUVirtualAddress()) };
        let out = gpu.buffer(D3D12_HEAP_TYPE_DEFAULT, u64::from(RAYS) * 12, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        let all = |gpu: &Gpu, pose: usize, update: bool, barriers: bool| {
            for i in 0..u64::from(BOTTOMS) {
                let at = store_at + each * i;
                let flags = if update { flags | PERFORM_UPDATE } else { flags };
                gpu.build(bottom_inputs(flags, &geometries[pose]), at, if update { at } else { 0 }, scratch_at + each_scratch * i);
                if barriers {
                    gpu.barrier();
                }
            }
            gpu.barrier();
        };
        gpu.begin();
        let mut marks = Vec::new();
        for round in 0..=ROUNDS {
            let a = gpu.mark();
            all(&gpu, 0, false, false);
            let b = gpu.mark();
            all(&gpu, 1, true, false);
            let c = gpu.mark();
            // (back to the first pose and on to the second again, a barrier behind each update)
            all(&gpu, 0, true, true);
            let d = gpu.mark();
            all(&gpu, 1, true, true);
            let e = gpu.mark();
            gpu.build(top_in, top_at, 0, top_scratch_at);
            gpu.barrier();
            let f = gpu.mark();
            gpu.trace(top_at, &out, RAYS, REACH);
            gpu.barrier();
            let g = gpu.mark();
            if round > 0 {
                marks.push([a, b, c, d, e, f, g]);
            }
        }
        let ms = gpu.run();
        let mean = |from: usize, to: usize| marks.iter().map(|m| ms[m[to]] - ms[m[from]]).sum::<f64>() / marks.len() as f64;
        eprintln!(
            "{BOTTOMS} bottom levels of {TRIANGLES} triangles that take updates, preference {name}: {} bytes each; all built \
             {:.4} ms, all updated {:.4} ms, all updated with a barrier behind each {:.4} ms (the mean of two); {RAYS} rays \
             after the updates {:.4} ms",
            size.ResultDataMaxSizeInBytes,
            mean(0, 1),
            mean(1, 2),
            (mean(2, 3) + mean(3, 4)) / 2.0,
            mean(5, 6),
        );
        results.push((name, gpu.read(&out, RAYS as usize * 12)));
    }
    for (name, hits) in &results {
        let (which, bits, worst, hit) = differing(&results[0].1, hits);
        eprintln!(
            "updated bottom levels, preference {name} against no preference: {which} rays with another instance or triangle, \
             {bits} with another t alone (at most {worst:e} relative); {hit} rays hit"
        );
        assert!(hit > RAYS as usize / 20 && hit < RAYS as usize, "the scene is hit by some rays and missed by some: {hit}");
        assert_eq!(which, 0, "preference {name}: a ray's closest hit is another triangle");
        assert!(worst < 1e-5, "preference {name}: a ray's closest hit is at another t ({worst:e} relative)");
    }
}

/// Printed: what a top level costs to build by its instances, and what several cost built
/// behind one barrier against a barrier behind each.
#[test]
fn what_top_levels_cost_to_build() {
    let Some(mut gpu) = Gpu::new() else { return };
    const MOST: u32 = 16384;
    const SEVERAL: u64 = 32;
    const ROUNDS: usize = 10;
    let vertices = gpu.upload(&ball(0.0));
    // SAFETY: live buffers.
    let geometry = ball_geometry(unsafe { vertices.GetGPUVirtualAddress() });
    let bottom_in = bottom_inputs(0x4, &geometry);
    let bottom_size = gpu.sizes(&bottom_in);
    if bottom_size.ResultDataMaxSizeInBytes == 0 {
        eprintln!("skipped: no ray tracing on the host device");
        return;
    }
    let bottom = gpu.structures(bottom_size.ResultDataMaxSizeInBytes, false);
    let bottom_scratch = gpu.structures(bottom_size.ScratchDataSizeInBytes, true);
    // SAFETY: live buffers.
    let (bottom_at, bottom_scratch_at) = unsafe { (bottom.GetGPUVirtualAddress(), bottom_scratch.GetGPUVirtualAddress()) };
    let descs = gpu.upload(&instances(MOST, 400.0, |_| bottom_at));
    // SAFETY: a live buffer.
    let descs_at = unsafe { descs.GetGPUVirtualAddress() };
    let most = gpu.sizes(&top_inputs(0x4, MOST, descs_at));
    let each = most.ResultDataMaxSizeInBytes.next_multiple_of(256);
    let each_scratch = most.ScratchDataSizeInBytes.next_multiple_of(256);
    let store = gpu.structures(each * SEVERAL, false);
    let scratch = gpu.structures(each_scratch * SEVERAL, true);
    // SAFETY: live buffers.
    let (store_at, scratch_at) = unsafe { (store.GetGPUVirtualAddress(), scratch.GetGPUVirtualAddress()) };
    let counts = [1u32, 16, 256, 1024, 4096, MOST];
    gpu.begin();
    gpu.build(bottom_in, bottom_at, 0, bottom_scratch_at);
    gpu.barrier();
    let mut marks = Vec::new();
    for round in 0..=ROUNDS {
        for (k, &count) in counts.iter().enumerate() {
            for (f, flags) in [0u32, 0x8].into_iter().enumerate() {
                let a = gpu.mark();
                gpu.build(top_inputs(flags, count, descs_at), store_at, 0, scratch_at);
                gpu.barrier();
                let b = gpu.mark();
                if round > 0 {
                    marks.push((k, f, a, b));
                }
            }
        }
        // Several of 256 instances: behind one barrier, then a barrier behind each.
        for (f, barriers) in [false, true].into_iter().enumerate() {
            let a = gpu.mark();
            for i in 0..SEVERAL {
                gpu.build(top_inputs(0, 256, descs_at), store_at + each * i, 0, scratch_at + each_scratch * i);
                if barriers {
                    gpu.barrier();
                }
            }
            gpu.barrier();
            let b = gpu.mark();
            if round > 0 {
                marks.push((counts.len(), f, a, b));
            }
        }
    }
    let ms = gpu.run();
    let mean = |k: usize, f: usize| {
        let mine: Vec<_> = marks.iter().filter(|m| m.0 == k && m.1 == f).collect();
        mine.iter().map(|m| ms[m.3] - ms[m.2]).sum::<f64>() / mine.len() as f64
    };
    for (k, count) in counts.iter().enumerate() {
        eprintln!("a top level of {count} instances: built {:.4} ms with no preference, {:.4} ms for fast build", mean(k, 0), mean(k, 1));
    }
    eprintln!(
        "{SEVERAL} top levels of 256 instances: {:.4} ms behind one barrier, {:.4} ms with a barrier behind each",
        mean(counts.len(), 0),
        mean(counts.len(), 1)
    );
}

/// Printed: what rays cost where the structure decides every hit (opaque geometry) against
/// where the program is handed every candidate and commits it (geometry not opaque): the
/// most an opacity micromap could save a program whose candidate test costs nothing. The
/// closest hits are the same either way.
#[test]
fn what_candidates_cost() {
    let Some(mut gpu) = Gpu::new() else { return };
    const INSTANCES: u32 = 4096;
    const RAYS: u32 = 1 << 20;
    const REACH: f32 = 120.0;
    const ROUNDS: usize = 10;
    const FIRST_HIT: u32 = 0x4;
    let vertices = gpu.upload(&ball(0.0));
    // SAFETY: a live buffer.
    let vertices_at = unsafe { vertices.GetGPUVirtualAddress() };
    let geometries = [ball_geometry_as(vertices_at, true), ball_geometry_as(vertices_at, false)];
    let size = gpu.sizes(&bottom_inputs(0x4, &geometries[0]));
    if size.ResultDataMaxSizeInBytes == 0 {
        eprintln!("skipped: no ray tracing on the host device");
        return;
    }
    let each = size.ResultDataMaxSizeInBytes.next_multiple_of(256);
    let each_scratch = size.ScratchDataSizeInBytes.next_multiple_of(256);
    let bottoms = gpu.structures(each * 2, false);
    let bottom_scratch = gpu.structures(each_scratch * 2, true);
    // SAFETY: live buffers.
    let (bottoms_at, bottom_scratch_at) = unsafe { (bottoms.GetGPUVirtualAddress(), bottom_scratch.GetGPUVirtualAddress()) };
    let descs = [0u64, 1].map(|k| gpu.upload(&instances(INSTANCES, REACH, |_| bottoms_at + each * k)));
    // SAFETY: live buffers.
    let descs_at = descs.each_ref().map(|d| unsafe { d.GetGPUVirtualAddress() });
    let top_size = gpu.sizes(&top_inputs(0x4, INSTANCES, descs_at[0]));
    let top_each = top_size.ResultDataMaxSizeInBytes.next_multiple_of(256);
    let tops = gpu.structures(top_each * 2, false);
    let top_scratch = gpu.structures(top_size.ScratchDataSizeInBytes, true);
    // SAFETY: live buffers.
    let (tops_at, top_scratch_at) = unsafe { (tops.GetGPUVirtualAddress(), top_scratch.GetGPUVirtualAddress()) };
    let outs = [0, 1, 2, 3].map(|_| {
        gpu.buffer(D3D12_HEAP_TYPE_DEFAULT, u64::from(RAYS) * 12, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)
    });
    gpu.begin();
    for k in 0..2u64 {
        gpu.build(bottom_inputs(0x4, &geometries[k as usize]), bottoms_at + each * k, 0, bottom_scratch_at + each_scratch * k);
    }
    gpu.barrier();
    for k in 0..2u64 {
        gpu.build(top_inputs(0x4, INSTANCES, descs_at[k as usize]), tops_at + top_each * k, 0, top_scratch_at);
        gpu.barrier();
    }
    // (opaque geometry and the plain loop, or geometry not opaque and the committing loop) x
    // (closest hit, first hit).
    let cases = [(0u64, false, 0u32), (1, true, 0), (0, false, FIRST_HIT), (1, true, FIRST_HIT)];
    let mut marks = Vec::new();
    for round in 0..=ROUNDS {
        for (c, &(k, candidates, flags)) in cases.iter().enumerate() {
            let a = gpu.mark();
            gpu.trace_as(tops_at + top_each * k, &outs[c], RAYS, REACH, candidates, flags);
            gpu.barrier();
            let b = gpu.mark();
            if round > 0 {
                marks.push((c, a, b));
            }
        }
    }
    let ms = gpu.run();
    let mean = |c: usize| {
        let mine: Vec<_> = marks.iter().filter(|m| m.0 == c).collect();
        mine.iter().map(|m| ms[m.2] - ms[m.1]).sum::<f64>() / mine.len() as f64
    };
    let hits = outs.each_ref().map(|o| gpu.read(o, RAYS as usize * 12));
    let (which, bits, worst, hit) = differing(&hits[0], &hits[1]);
    let first_hits = |x: &[u8]| x.chunks_exact(12).filter(|c| c[..4] != [0xFF; 4]).count();
    eprintln!(
        "{RAYS} rays, {hit} hit; closest hit: opaque {:.4} ms, every candidate handed to the program {:.4} ms; first hit: \
         opaque {:.4} ms, every candidate handed to the program {:.4} ms; closest hits that differ: {which} in instance or \
         triangle, {bits} in t alone ({worst:e})",
        mean(0),
        mean(1),
        mean(2),
        mean(3),
    );
    assert_eq!(which, 0, "a ray's closest hit is another triangle where the program commits every candidate");
    assert!(worst < 1e-5);
    // A first-hit ray hits something exactly where a closest-hit ray does.
    assert_eq!(first_hits(&hits[2]), hit);
    assert_eq!(first_hits(&hits[3]), hit);
}
