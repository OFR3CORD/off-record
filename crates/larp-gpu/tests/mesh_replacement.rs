//! A native mesh shader against the translation of the console mesh program it replaces, on
//! the card: both run in real mesh pipelines with the translation's root signature on the same
//! scene, and every pixel they cover must carry the same triangle.
//!
//! A mesh shader's outputs cannot be read back, so the triangles are taken where the
//! rasterizer hands them on. A capture pixel shader, written here from the translation's output
//! signature, gets every attribute of the pixel's triangle at its three vertices
//! (`GetAttributeAtVertex`) and writes per pixel: a 64-bit hash of each vertex's attributes,
//! the barycentrics, depth and 1/w as bits, and the facing. So for every covered pixel of a
//! scene the two programs are compared on
//!   - the attributes of the three vertices, bit for bit (through the hashes; on a difference
//!     the attributes themselves are read at that pixel and printed);
//!   - the position, through what the rasterizer derives from it: coverage, depth, 1/w and the
//!     barycentrics at every pixel, bit for bit. Not the clip-space position itself: a scene
//!     is drawn from several cameras so that every triangle is seen large;
//!   - the set of triangles seen (three vertex hashes in winding order), and the rasterizer's
//!     own counts (primitives into and out of the clipper, pixel shader invocations).
//! A triangle no camera of the scene covers a pixel of is not compared.
//!
//! A scene is a folder written by a generator outside this file (`scene.txt` and the buffers'
//! bytes), so one build of this test serves every program:
//!
//! ```text
//! groups <n>                               DispatchMesh(n, 1, 1)
//! const <root parameter> <dword> <value>   a root constant of the title
//! raw <root parameter> <byte> <file>       the buffer or constant view at that byte of a table
//! typed <root parameter> <byte> <file> <r16_uint|r32_uint|r32_float|rgba8_unorm> [first element] [elements]
//! heap <slot> <file> <raw|format as above> a view the program picks from the heap by number
//! root <t slot> <file>                     a root view of the title (its raw bytes)
//! stride <heap slot> <dword>               the stride word of a heap slot (t255)
//! rawn <root parameter> <byte> <file>      as raw, the view ending with the file (a program that reads its size)
//! tex <root parameter> <byte> <file> <1d|2d|3d> <format> <width> <height> <depth> <mips>
//!                                          a texture at that byte of a table: the file holds every mip,
//!                                          rows tight, largest first (r8_unorm, rgba8_unorm, r32_float,
//!                                          rgba16_float, rgba32_float)
//! heaptex <slot> <file> <1d|2d|3d> <format> <width> <height> <depth> <mips>
//!                                          a texture the program picks from the heap by number
//! sampler <index> <filter> <u> <v> <w>     a sampler of the title's sampler heap (D3D12 filter and
//!                                          address mode numbers; every mip)
//! user <index> <value>                     a user-data dword the translation does not read (a table's
//!                                          list for a native program's plain form: slot * 8192)
//! ```
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with <hash>.mesh.cdxil>
//! set LARP_MESH_HASH=<hash>
//! set LARP_MESH_NATIVE=<label>=<file.dxil>[;<label>=<file.dxil>...]
//! set LARP_MESH_SCENES=<scene folder>[;<scene folder>...]
//! cargo test --release -p larp-gpu --test mesh_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_MESH_SIDE` (the square target's side, 2048), `LARP_MESH_OUT=<folder>` (an ID
//! and a depth picture of each program and scene, PPM/PGM, and the translation's DXIL),
//! `LARP_MESH_TIME=<draws a list>` (times every program, interleaved: all pixels, and a
//! one-pixel scissor that leaves the mesh stage and triangle setup), `LARP_MESH_ROUNDS` (15),
//! `LARP_MESH_SIZES=1` (where a program differs: per attribute, how many of the pixels both
//! programs cover with the same triangle differ and by how much at most),
//! `LARP_MESH_REPEAT=<n>` (draws every program n times more: each draw must equal its first),
//! `DXC` (dxc.exe, for the capture pixel shaders).
//!
//! The card and binding code follows `tiled_cascades_replacement.rs`.
#![cfg(windows)]
#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::type_complexity,
    dead_code
)]

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use larp_shader::RootType;
use larp_shader::emit::{self, HostShader};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter3, IDXGIFactory4};
use windows::core::Interface;

/// The view heap: as the host's, 1,000,000 views ending in the null slot.
const HEAP: u32 = 1_000_000;
const NULL_SLOT: u32 = HEAP - 1;
/// The end of the title's slots, as `descriptor::host::title_end` leaves room past it
/// (`shaders/replace/view_heap_layout.hlsli`).
const TITLE_LIMIT: u32 = NULL_SLOT - 1 - (1 << 17) - (1 << 18);
/// Bytes of the lists' buffer (`t252`) each table's list gets: 256 entries.
const LIST_BYTES: u32 = 1024;
/// The first heap slot of the tables' views (below it: the slots a program picks by number).
const FIRST_SLOT: u32 = 4096;
const TARGETS: usize = 3;
/// The sampler heap: the title's samplers by their number.
const SAMPLERS: u32 = 256;

// -------------------------------------------------------------------------------------------
// The card.

struct Gpu {
    device: ID3D12Device2,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList6,
    fence: ID3D12Fence,
    done: u64,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    rtvs: ID3D12DescriptorHeap,
    dsvs: ID3D12DescriptorHeap,
    view_size: u32,
    rtv_size: u32,
}

fn heap_props(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }
}

fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

fn target_desc(side: u32, format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(side),
        Height: side,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    }
}

fn transition(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: borrowed for the call that takes the barrier; the resource outlives it.
                pResource: unsafe { std::mem::transmute_copy(r) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    }
}

impl Gpu {
    fn new() -> Gpu {
        // SAFETY: plain object creation on the default adapter.
        unsafe {
            // `LARP_MESH_DEBUG=1`: the debug layer, whose messages `messages` prints.
            if std::env::var_os("LARP_MESH_DEBUG").is_some() {
                let mut debug: Option<ID3D12Debug> = None;
                if D3D12GetDebugInterface(&mut debug).is_ok() {
                    debug.unwrap().EnableDebugLayer();
                }
            }
            let mut device: Option<ID3D12Device2> = None;
            // `LARP_MESH_WARP=1`: Windows' software device, where the card is not to be used. Its
            // arithmetic is its own, so a run on it says how far programs lie apart, not that they
            // are the same on a card, and its times say nothing.
            let warp = std::env::var_os("LARP_MESH_WARP").is_some().then(|| {
                let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
                factory.EnumWarpAdapter::<windows::core::IUnknown>().expect("the software adapter")
            });
            D3D12CreateDevice(warp.as_ref(), D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12CreateDevice");
            let device = device.unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList6 =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let heap = |kind, n, flags| -> ID3D12DescriptorHeap {
                device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: n, Flags: flags, NodeMask: 0 })
                    .expect("a descriptor heap")
            };
            let views = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, HEAP, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let samplers = heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, SAMPLERS, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let rtvs = heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 8, D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
            let dsvs = heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1, D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
            let view_size = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let rtv_size = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
            Gpu { device, queue, alloc, list, fence, done: 0, views, samplers, rtvs, dsvs, view_size, rtv_size }
        }
    }

    /// The debug layer's stored messages (with `LARP_MESH_DEBUG=1`), emptied.
    fn messages(&self) -> String {
        let Ok(queue) = self.device.cast::<ID3D12InfoQueue>() else { return String::new() };
        let mut out = String::new();
        // SAFETY: each message is read into a buffer of the length the queue gives for it.
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut len = 0usize;
                let _ = queue.GetMessage(i, None, &mut len);
                let mut buffer = vec![0u64; len.div_ceil(8) + 1];
                let message = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if queue.GetMessage(i, Some(message), &mut len).is_ok() {
                    let text = std::slice::from_raw_parts((*message).pDescription, (*message).DescriptionByteLength);
                    out.push_str(&String::from_utf8_lossy(text));
                    out.push('\n');
                }
            }
            queue.ClearStoredMessages();
        }
        out
    }

    fn begin(&self) {
        // SAFETY: the allocator's lists have run (`submit` waits).
        unsafe {
            self.alloc.Reset().unwrap();
            self.list.Reset(&self.alloc, None).unwrap();
        }
    }

    fn submit(&mut self) {
        // SAFETY: a recorded list; waits for it before returning.
        unsafe {
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast::<ID3D12CommandList>().unwrap())]);
            self.done += 1;
            self.queue.Signal(&self.fence, self.done).unwrap();
            while self.fence.GetCompletedValue() < self.done {
                std::thread::sleep(std::time::Duration::from_micros(200));
                if let Err(e) = self.device.GetDeviceRemovedReason() {
                    panic!("device removed: {e}");
                }
            }
        }
    }

    fn slot(&self, i: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a live heap.
        let start = unsafe { self.views.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + i as usize * self.view_size as usize }
    }

    fn rtv(&self, i: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a live heap.
        let start = unsafe { self.rtvs.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + i * self.rtv_size as usize }
    }

    fn dsv(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a live heap.
        unsafe { self.dsvs.GetCPUDescriptorHandleForHeapStart() }
    }

    fn resource(
        &self,
        kind: D3D12_HEAP_TYPE,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
        clear: Option<&D3D12_CLEAR_VALUE>,
    ) -> ID3D12Resource {
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        unsafe {
            self.device
                .CreateCommittedResource(&heap_props(kind), D3D12_HEAP_FLAG_NONE, desc, state, clear.map(std::ptr::from_ref), &mut r)
                .expect("CreateCommittedResource");
        }
        r.unwrap()
    }

    /// A buffer on the card holding `bytes` (copied in on the open list; `keep` holds the upload).
    fn buffer(&self, bytes: &[u8], keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        // Whole dwords, and room past the end for the 16 bytes a wide load takes.
        let size = (bytes.len() as u64 + 64).next_multiple_of(256);
        let b = self.resource(D3D12_HEAP_TYPE_DEFAULT, &buffer_desc(size, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON, None);
        let up = self.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(size, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ, None);
        // SAFETY: a mapped upload buffer of at least the bytes' size; an open list.
        unsafe {
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            std::ptr::write_bytes(p.cast::<u8>(), 0, size as usize);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
            up.Unmap(0, None);
            self.list.CopyBufferRegion(&b, 0, &up, 0, size);
        }
        keep.push(up);
        b
    }

    fn raw_view(&self, r: &ID3D12Resource, slot: u32) {
        // SAFETY: a live buffer.
        let dwords = unsafe { (r.GetDesc().Width / 4) as u32 };
        self.raw_view_of(r, slot, dwords);
    }

    /// A raw view of the first `dwords` dwords of `r`.
    fn raw_view_of(&self, r: &ID3D12Resource, slot: u32, dwords: u32) {
        // SAFETY: a live buffer and a slot of the heap.
        unsafe {
            let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        NumElements: dwords,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            self.device.CreateShaderResourceView(r, Some(&d), self.slot(slot));
        }
    }

    fn typed_view(&self, r: &ID3D12Resource, slot: u32, format: DXGI_FORMAT, bytes: u32, first: u64, elements: Option<u32>) {
        // SAFETY: a live buffer and a slot of the heap.
        unsafe {
            let all = (r.GetDesc().Width / u64::from(bytes)) as u32;
            let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first,
                        NumElements: elements.unwrap_or(all - first as u32),
                        ..Default::default()
                    },
                },
            };
            self.device.CreateShaderResourceView(r, Some(&d), self.slot(slot));
        }
    }

    /// A texture on the card holding `t`'s mips (copied in on the open list; `keep` holds the upload),
    /// left readable by shaders.
    fn texture(&self, t: &Texture, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: match t.dims {
                1 => D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                2 => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                _ => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            },
            Width: u64::from(t.size[0]),
            Height: t.size[1],
            DepthOrArraySize: t.size[2] as u16,
            MipLevels: t.mips as u16,
            Format: t.format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let r = self.resource(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None);
        let n = t.mips as usize;
        let mut places = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n];
        let mut rows = vec![0u32; n];
        let mut row_bytes = vec![0u64; n];
        let mut total = 0;
        // SAFETY: arrays of one entry a mip; a mapped upload buffer of the size asked; an open list.
        unsafe {
            self.device.GetCopyableFootprints(
                &desc,
                0,
                t.mips,
                0,
                Some(places.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                Some(row_bytes.as_mut_ptr()),
                Some(&mut total),
            );
            let up = self.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ, None);
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            let p = p.cast::<u8>();
            let mut from = 0usize;
            for m in 0..n {
                let f = &places[m];
                let (lines, bytes) = (rows[m] as usize, row_bytes[m] as usize);
                for z in 0..f.Footprint.Depth as usize {
                    for y in 0..lines {
                        let line = t.bytes.get(from..from + bytes).unwrap_or_else(|| panic!("texture file too short for mip {m}"));
                        let to = f.Offset as usize + (z * lines + y) * f.Footprint.RowPitch as usize;
                        std::ptr::copy_nonoverlapping(line.as_ptr(), p.add(to), bytes);
                        from += bytes;
                    }
                }
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&r),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: m as u32 },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&up),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *f },
                };
                self.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            }
            assert_eq!(from, t.bytes.len(), "texture file longer than its mips");
            up.Unmap(0, None);
            self.list.ResourceBarrier(&[transition(&r, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE)]);
            keep.push(up);
        }
        r
    }

    /// The whole texture `r` at a slot of the view heap.
    fn texture_view(&self, r: &ID3D12Resource, slot: u32) {
        // SAFETY: a live texture and a slot of the heap.
        unsafe { self.device.CreateShaderResourceView(r, None, self.slot(slot)) };
    }

    /// A sampler of the title's heap: `[filter, u, v, w]`, every mip.
    fn sampler(&self, index: u32, s: [u32; 4]) {
        assert!(index < SAMPLERS, "sampler {index} past this test's sampler heap");
        // SAFETY: a live heap and a slot of it.
        unsafe {
            let size = self.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER);
            let start = self.samplers.GetCPUDescriptorHandleForHeapStart();
            let d = D3D12_SAMPLER_DESC {
                Filter: D3D12_FILTER(s[0] as i32),
                AddressU: D3D12_TEXTURE_ADDRESS_MODE(s[1] as i32),
                AddressV: D3D12_TEXTURE_ADDRESS_MODE(s[2] as i32),
                AddressW: D3D12_TEXTURE_ADDRESS_MODE(s[3] as i32),
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            };
            self.device.CreateSampler(&d, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + (index * size) as usize });
        }
    }

    /// The bytes of `r` (a texture: of the box `[x, y, x + w, y + h)`), `row` bytes a row.
    fn read(&mut self, r: &ID3D12Resource, state: D3D12_RESOURCE_STATES, at: Option<[u32; 4]>, row: usize) -> Vec<u8> {
        self.begin();
        // SAFETY: live resources on an open list; the readback is mapped after the card finished.
        unsafe {
            let desc = r.GetDesc();
            let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let [x, y, w, h] = at.unwrap_or([0, 0, desc.Width as u32, desc.Height]);
            let part = D3D12_RESOURCE_DESC { Width: u64::from(w), Height: h, ..desc };
            let mut total = 0;
            self.device.GetCopyableFootprints(&part, 0, 1, 0, Some(&mut f), None, None, Some(&mut total));
            let rb = self.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST, None);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&rb),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            self.list.ResourceBarrier(&[transition(r, state, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let src = D3D12_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
            self.list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&src));
            self.list.ResourceBarrier(&[transition(r, D3D12_RESOURCE_STATE_COPY_SOURCE, state)]);
            self.submit();
            let mut p = std::ptr::null_mut();
            rb.Map(0, None, Some(&mut p)).unwrap();
            let p = p.cast::<u8>();
            let mut out = Vec::with_capacity(row * h as usize);
            for line in 0..h as usize {
                let at = p.add(f.Offset as usize + line * f.Footprint.RowPitch as usize);
                out.extend_from_slice(std::slice::from_raw_parts(at, row));
            }
            rb.Unmap(0, None);
            out
        }
    }
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

// -------------------------------------------------------------------------------------------
// Signatures: a container's `OSG1` or `ISG1` part.

#[derive(Debug, Clone, PartialEq, Eq)]
struct Element {
    name: String,
    index: u32,
    system: u32,
    /// 1 unsigned, 2 signed, 3 float.
    kind: u32,
    register: u32,
    mask: u8,
    /// Only holds its registers in a pixel shader of this test, which does not read it at the
    /// vertices: declared as interpolated, so that no flat input is packed beside it.
    holds_place: bool,
}

fn signature(container: &[u8], part: &[u8; 4]) -> Vec<Element> {
    let u = |at: usize| u32::from_le_bytes(container[at..at + 4].try_into().unwrap()) as usize;
    let parts = u(28);
    for p in 0..parts {
        let at = u(32 + 4 * p);
        if &container[at..at + 4] != part {
            continue;
        }
        let body = at + 8;
        let count = u(body);
        let first = u(body + 4);
        return (0..count)
            .map(|i| {
                let e = body + first + 32 * i;
                let name = body + u(e + 4);
                let end = container[name..].iter().position(|&b| b == 0).unwrap();
                Element {
                    name: String::from_utf8_lossy(&container[name..name + end]).into_owned(),
                    index: u(e + 8) as u32,
                    system: u(e + 12) as u32,
                    kind: u(e + 16) as u32,
                    register: u(e + 20) as u32,
                    mask: container[e + 24],
                    holds_place: false,
                }
            })
            .collect();
    }
    Vec::new()
}

/// The elements a pixel shader takes from the mesh stage, in register order: all but the
/// position.
fn attributes(outputs: &[Element]) -> Vec<Element> {
    let mut a: Vec<Element> = outputs.iter().filter(|e| e.system == 0).cloned().collect();
    a.sort_by_key(|e| (e.register, e.mask.trailing_zeros()));
    a
}

fn hlsl_type(e: &Element) -> String {
    let base = match e.kind {
        1 => "uint",
        2 => "int",
        _ => "float",
    };
    let n = e.mask.count_ones();
    if n == 1 { base.to_owned() } else { format!("{base}{n}") }
}

/// What the pixel shader does with the triangle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pixel {
    /// The three vertices' hashes, barycentrics, depth, 1/w, facing.
    Capture,
    /// Attribute `n` of the three vertices, as bits.
    Attribute(usize),
    /// Every attribute interpolated and summed: the cost of a pixel shader that reads them all.
    Sum,
}

/// `front`: the attribute the facing is declared before (the compiler packs it into the first
/// free column of the registers before it, which keeps later attributes out of that register).
fn pixel_source(attrs: &[Element], what: Pixel, front: usize) -> String {
    let mut s = String::from("struct In {\n    float4 pos : SV_Position;\n");
    for (i, e) in attrs.iter().enumerate() {
        if i == front {
            s.push_str("    bool front : SV_IsFrontFace;\n");
        }
        let flat = if e.holds_place || what == Pixel::Sum && e.kind == 3 { "" } else { "nointerpolation " };
        let _ = writeln!(s, "    {flat}{} a{i} : {}{};", hlsl_type(e), e.name, e.index);
    }
    if front >= attrs.len() {
        s.push_str("    bool front : SV_IsFrontFace;\n");
    }
    if what != Pixel::Sum {
        s.push_str("    float3 bary : SV_Barycentrics;\n");
    }
    s.push_str("};\n");
    s.push_str("struct Out { uint4 t0 : SV_Target0; uint4 t1 : SV_Target1; uint4 t2 : SV_Target2; };\n");
    s.push_str(
        "void word(inout uint2 h, uint v) {\n    h.x = (h.x ^ v) * 16777619u;\n    h.y = (h.y + v) * 0x9E3779B1u;\n    h.y ^= h.y >> 15;\n}\n",
    );
    let comps = |e: &Element| -> Vec<&'static str> {
        let all = [".x", ".y", ".z", ".w"];
        let n = e.mask.count_ones() as usize;
        if n == 1 { vec![""] } else { all[..n].to_vec() }
    };
    s.push_str("Out main(In i) {\n    Out o;\n");
    match what {
        Pixel::Capture => {
            s.push_str("    uint2 h[3];\n    uint2 x;\n");
            for k in 0..3 {
                s.push_str("    x = uint2(2166136261u, 0x7F4A7C15u);\n");
                for (i, e) in attrs.iter().enumerate().filter(|(_, e)| !e.holds_place) {
                    for c in comps(e) {
                        let _ = writeln!(s, "    word(x, asuint(GetAttributeAtVertex(i.a{i}, {k}){c}));");
                    }
                }
                let _ = writeln!(s, "    h[{k}] = x;");
            }
            s.push_str("    o.t0 = uint4(h[0], h[1]);\n    o.t1 = uint4(h[2], asuint(i.bary.x), asuint(i.bary.y));\n");
            s.push_str("    o.t2 = uint4(asuint(i.pos.z), asuint(i.pos.w), i.front ? 1u : 0u, 1u);\n");
        }
        Pixel::Attribute(n) => {
            let e = &attrs[n];
            for k in 0..3 {
                let mut parts: Vec<String> =
                    comps(e).iter().map(|c| format!("asuint(GetAttributeAtVertex(i.a{n}, {k}){c})")).collect();
                parts.resize(4, "0u".to_owned());
                let _ = writeln!(s, "    o.t{k} = uint4({});", parts.join(", "));
            }
            // (every input stays in the signature whether read or not)
            s.push_str("    if (i.bary.x < -1.0 && i.front) o.t0.x = 0u;\n");
        }
        Pixel::Sum => {
            s.push_str("    float f = 0.0;\n    uint u = 0u;\n");
            for (i, e) in attrs.iter().enumerate() {
                for c in comps(e) {
                    if e.kind == 3 {
                        let _ = writeln!(s, "    f += i.a{i}{c};");
                    } else {
                        let _ = writeln!(s, "    u += uint(i.a{i}{c});");
                    }
                }
            }
            s.push_str("    o.t0 = uint4(asuint(f), u, asuint(i.pos.z), 1u);\n    o.t1 = o.t0;\n    o.t2 = uint4(i.front ? 1u : 0u, 0u, 0u, 1u);\n");
        }
    }
    s.push_str("    return o;\n}\n");
    s
}

fn dxc() -> PathBuf {
    std::env::var_os("DXC").map(PathBuf::from).expect("DXC=<dxc.exe>: the capture pixel shaders are compiled here")
}

/// Compiles a pixel shader; the attributes it does not take where the mesh stage puts them.
fn compile_pixel(attrs: &[Element], what: Pixel, front: usize, work: &Path, name: &str) -> (Vec<u8>, Vec<Element>) {
    let src = work.join(format!("{name}.hlsl"));
    let out = work.join(format!("{name}.dxil"));
    std::fs::write(&src, pixel_source(attrs, what, front)).unwrap();
    let run = std::process::Command::new(dxc())
        .args(["-T", "ps_6_6", "-E", "main", "-O3", "-Fo"])
        .arg(&out)
        .arg(&src)
        .output()
        .expect("dxc runs");
    assert!(run.status.success(), "dxc {}: {}", src.display(), String::from_utf8_lossy(&run.stderr));
    let code = std::fs::read(&out).unwrap();
    let inputs = signature(&code, b"ISG1");
    let misplaced = attrs
        .iter()
        .filter(|e| {
            let got = inputs.iter().find(|i| i.name == e.name && i.index == e.index);
            !got.is_some_and(|g| g.register == e.register && g.mask == e.mask && g.kind == e.kind)
        })
        .cloned()
        .collect();
    (code, misplaced)
}

/// The attributes a pixel shader of this test can take, and where it declares the facing: all
/// of them, less those the compiler packs into another register than the mesh stage's (it
/// fills free columns of earlier registers, and a signature cannot name a register). The
/// facing's place is the one that leaves the fewest out. Those left out are not compared.
fn placeable(attrs: &[Element], what: Pixel, work: &Path) -> (Vec<Element>, usize) {
    let mut best: Option<(Vec<Element>, usize)> = None;
    for front in (0..=attrs.len()).rev() {
        let mut kept = attrs.to_vec();
        loop {
            let at = attrs[..front].iter().filter(|e| kept.contains(e)).count();
            let (_, misplaced) = compile_pixel(&kept, what, at, work, "place");
            if misplaced.is_empty() {
                break;
            }
            kept.retain(|e| !misplaced.contains(e));
        }
        if best.as_ref().is_none_or(|(b, _)| kept.len() > b.len()) {
            // (the place counts in the kept attributes)
            let at = attrs[..front].iter().filter(|e| kept.contains(e)).count();
            best = Some((kept, at));
        }
        if best.as_ref().is_some_and(|(b, _)| b.len() == attrs.len()) {
            break;
        }
    }
    best.unwrap()
}

/// Compiles a pixel shader that takes each attribute where the mesh stage puts it.
fn pixel_shader(attrs: &[Element], what: Pixel, front: usize, work: &Path, name: &str) -> Vec<u8> {
    let (code, misplaced) = compile_pixel(attrs, what, front, work, name);
    assert!(misplaced.is_empty(), "the pixel shader {name} takes {misplaced:?} elsewhere than the mesh stage writes them");
    code
}

// -------------------------------------------------------------------------------------------
// The program's binding: the translation's interface, as the host builds it.

fn root_signature(gpu: &Gpu, t: &HostShader) -> ID3D12RootSignature {
    let mut params = Vec::new();
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: emit::USER_DATA_SPACE, Num32BitValues: t.user_data_dwords().max(4) },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    for &s in &t.root_srvs {
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: u32::from(s),
                    RegisterSpace: emit::ROOT_CBV_SPACE,
                    Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        });
    }
    assert!(t.root_cbvs.is_empty() && t.root_uavs.is_empty(), "root CBVs or UAVs: not made by this test");
    // The program's immediate samplers, as the host declares them (`pipeline::host`).
    let statics: Vec<D3D12_STATIC_SAMPLER_DESC> = t
        .static_samplers
        .iter()
        .enumerate()
        .map(|(n, s)| D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER(s.filter as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
            MipLODBias: s.mip_lod_bias,
            MaxAnisotropy: s.max_anisotropy,
            ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
            BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
            MinLOD: s.min_lod,
            MaxLOD: s.max_lod,
            ShaderRegister: n as u32,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: statics.len() as u32,
                pStaticSamplers: statics.as_ptr(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
            },
        },
    };
    // SAFETY: the description points at live arrays.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)).is_err() {
            let e = error.unwrap();
            panic!(
                "root signature: {}",
                String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()))
            );
        }
        let blob = blob.unwrap();
        gpu.device
            .CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()))
            .unwrap()
    }
}

/// One subobject of a pipeline state stream.
#[repr(C, align(8))]
struct Sub<T> {
    kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE,
    value: T,
}

#[repr(C)]
struct MeshStream {
    root: Sub<*mut core::ffi::c_void>,
    ms: Sub<D3D12_SHADER_BYTECODE>,
    ps: Sub<D3D12_SHADER_BYTECODE>,
    blend: Sub<D3D12_BLEND_DESC>,
    mask: Sub<u32>,
    raster: Sub<D3D12_RASTERIZER_DESC>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
    depth_format: Sub<DXGI_FORMAT>,
    targets: Sub<D3D12_RT_FORMAT_ARRAY>,
    samples: Sub<DXGI_SAMPLE_DESC>,
}

fn pipeline(gpu: &Gpu, root: &ID3D12RootSignature, ms: &[u8], ps: &[u8]) -> Result<ID3D12PipelineState, windows::core::Error> {
    let code = |c: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
    let mut blend = D3D12_BLEND_DESC::default();
    for t in &mut blend.RenderTarget {
        *t = D3D12_RENDER_TARGET_BLEND_DESC {
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: 15,
            ..Default::default()
        };
    }
    let keep = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
    };
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    for f in &mut formats[..TARGETS] {
        *f = DXGI_FORMAT_R32G32B32A32_UINT;
    }
    let mut stream = MeshStream {
        root: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, value: root.as_raw() },
        ms: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, value: code(ms) },
        ps: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, value: code(ps) },
        blend: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, value: blend },
        mask: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, value: u32::MAX },
        raster: Sub {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            value: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
        },
        depth: Sub {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            value: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_GREATER,
                FrontFace: keep,
                BackFace: keep,
                ..Default::default()
            },
        },
        depth_format: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, value: DXGI_FORMAT_D32_FLOAT },
        targets: Sub {
            kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            value: D3D12_RT_FORMAT_ARRAY { RTFormats: formats, NumRenderTargets: TARGETS as u32 },
        },
        samples: Sub { kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, value: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 } },
    };
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: std::mem::size_of::<MeshStream>(),
        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
    };
    // SAFETY: a stream of whole subobjects that lives through the call.
    unsafe { gpu.device.CreatePipelineState(&desc) }
}

// -------------------------------------------------------------------------------------------
// A scene.

enum Kind {
    Raw,
    /// A raw view that ends where the file does (whole dwords).
    RawExact(u32),
    Typed(DXGI_FORMAT, u32, u64, Option<u32>),
}

/// A texture of a scene: its mips' bytes, rows tight, largest mip first.
struct Texture {
    bytes: Vec<u8>,
    /// 1, 2 or 3.
    dims: u32,
    format: DXGI_FORMAT,
    size: [u32; 3],
    mips: u32,
}

fn texture_format(name: &str) -> DXGI_FORMAT {
    match name {
        "r8_unorm" => DXGI_FORMAT_R8_UNORM,
        "rgba8_unorm" => DXGI_FORMAT_R8G8B8A8_UNORM,
        "r32_float" => DXGI_FORMAT_R32_FLOAT,
        "rgba16_float" => DXGI_FORMAT_R16G16B16A16_FLOAT,
        "rgba32_float" => DXGI_FORMAT_R32G32B32A32_FLOAT,
        other => panic!("scene: no texture format {other}"),
    }
}

fn format_of(name: &str) -> (DXGI_FORMAT, u32) {
    match name {
        "r16_uint" => (DXGI_FORMAT_R16_UINT, 2),
        "r32_uint" => (DXGI_FORMAT_R32_UINT, 4),
        "r32_float" => (DXGI_FORMAT_R32_FLOAT, 4),
        "rgba8_unorm" => (DXGI_FORMAT_R8G8B8A8_UNORM, 4),
        other => panic!("scene: no format {other}"),
    }
}

struct Scene {
    name: String,
    groups: u32,
    /// (root parameter, dword) -> value.
    constants: HashMap<(u8, u32), u32>,
    /// Table views: (root parameter, byte in the table), file, kind.
    entries: Vec<((u8, u32), Vec<u8>, Kind)>,
    /// Views at heap slots of their own.
    picked: Vec<(u32, Vec<u8>, Kind)>,
    /// Root views by `t` slot.
    roots: Vec<(u8, Vec<u8>)>,
    strides: Vec<(u32, u32)>,
    /// Textures at a byte of a table.
    textures: Vec<((u8, u32), Texture)>,
    /// Textures at heap slots of their own.
    picked_textures: Vec<(u32, Texture)>,
    /// Samplers of the sampler heap: index, `[filter, u, v, w]`.
    samplers: Vec<(u32, [u32; 4])>,
    /// User-data dwords set as they are.
    user: Vec<(u32, u32)>,
}

fn scene(dir: &Path) -> Scene {
    let text = std::fs::read_to_string(dir.join("scene.txt")).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut s = Scene {
        name: dir.file_name().unwrap().to_string_lossy().into_owned(),
        groups: 1,
        constants: HashMap::new(),
        entries: Vec::new(),
        picked: Vec::new(),
        roots: Vec::new(),
        strides: Vec::new(),
        textures: Vec::new(),
        picked_textures: Vec::new(),
        samplers: Vec::new(),
        user: Vec::new(),
    };
    let n = |w: &str| -> u32 {
        let r = if let Some(h) = w.strip_prefix("0x") { u32::from_str_radix(h, 16) } else { w.parse() };
        r.unwrap_or_else(|_| panic!("scene {}: not a number: {w}", dir.display()))
    };
    let file = |w: &str| std::fs::read(dir.join(w)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(w).display()));
    let kind = |w: &[&str]| -> Kind {
        if w[0] == "raw" {
            return Kind::Raw;
        }
        let (f, bytes) = format_of(w[0]);
        Kind::Typed(f, bytes, w.get(1).map_or(0, |x| u64::from(n(x))), w.get(2).map(|x| n(x)))
    };
    let texture = |bytes: Vec<u8>, w: &[&str]| -> Texture {
        let [dims, format, x, y, z, mips] = w else { panic!("scene {}: a texture is <1d|2d|3d> <format> <w> <h> <d> <mips>", dir.display()) };
        Texture {
            bytes,
            dims: match *dims {
                "1d" => 1,
                "2d" => 2,
                "3d" => 3,
                other => panic!("scene {}: no texture kind {other}", dir.display()),
            },
            format: texture_format(format),
            size: [n(x), n(y), n(z)],
            mips: n(mips),
        }
    };
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.as_slice() {
            [] => {}
            [c, ..] if c.starts_with('#') => {}
            ["groups", g] => s.groups = n(g),
            ["const", p, d, v] => {
                s.constants.insert((n(p) as u8, n(d)), n(v));
            }
            ["raw", p, at, f] => s.entries.push(((n(p) as u8, n(at)), file(f), Kind::Raw)),
            ["typed", p, at, f, rest @ ..] => s.entries.push(((n(p) as u8, n(at)), file(f), kind(rest))),
            ["heap", slot, f, rest @ ..] => s.picked.push((n(slot), file(f), kind(rest))),
            ["root", t, f] => s.roots.push((n(t) as u8, file(f))),
            ["stride", slot, v] => s.strides.push((n(slot), n(v))),
            ["rawn", p, at, f] => {
                let bytes = file(f);
                let len = bytes.len() as u32;
                s.entries.push(((n(p) as u8, n(at)), bytes, Kind::RawExact(len)));
            }
            ["tex", p, at, f, rest @ ..] => s.textures.push(((n(p) as u8, n(at)), texture(file(f), rest))),
            ["heaptex", slot, f, rest @ ..] => s.picked_textures.push((n(slot), texture(file(f), rest))),
            ["sampler", i, f, u, v, w] => s.samplers.push((n(i), [n(f), n(u), n(v), n(w)])),
            ["user", i, v] => s.user.push((n(i), n(v))),
            other => panic!("scene {}: line not understood: {other:?}", dir.display()),
        }
    }
    s
}

/// A scene on the card.
struct Placed {
    lists: ID3D12Resource,
    shifts: ID3D12Resource,
    strides: ID3D12Resource,
    tables: Vec<((u8, u32), ID3D12Resource)>,
    roots: Vec<(u8, ID3D12Resource)>,
    _held: Vec<ID3D12Resource>,
}

fn place(gpu: &mut Gpu, s: &Scene) -> Placed {
    let mut keep = Vec::new();
    let mut held = Vec::new();
    let mut tables = Vec::new();
    let mut lists = vec![NULL_SLOT; (LIST_BYTES / 4 * 64) as usize];
    let mut strides = vec![0u32; 1 << 21];
    gpu.begin();
    // SAFETY: null views at slots of the heap.
    unsafe {
        let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { NumElements: 1, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
            },
        };
        for slot in [0, 1, TITLE_LIMIT, TITLE_LIMIT + 1, NULL_SLOT] {
            gpu.device.CreateShaderResourceView(None, Some(&d), gpu.slot(slot));
        }
    }
    let view = |gpu: &Gpu, r: &ID3D12Resource, slot: u32, kind: &Kind| match kind {
        Kind::Raw => gpu.raw_view(r, slot),
        Kind::RawExact(bytes) => gpu.raw_view_of(r, slot, bytes.div_ceil(4)),
        Kind::Typed(f, bytes, first, count) => gpu.typed_view(r, slot, *f, *bytes, *first, *count),
    };
    for (i, ((table, at), bytes, kind)) in s.entries.iter().enumerate() {
        let slot = FIRST_SLOT + i as u32;
        assert!(at / 32 < LIST_BYTES / 4, "scene {}: table byte {at} past this test's lists", s.name);
        lists[(u32::from(*table) * LIST_BYTES / 4 + at / 32) as usize] = slot;
        let r = gpu.buffer(bytes, &mut keep);
        view(gpu, &r, slot, kind);
        tables.push(((*table, *at), r));
    }
    for (slot, bytes, kind) in &s.picked {
        assert!(*slot > 1 && *slot < FIRST_SLOT, "scene {}: heap slot {slot} is not free", s.name);
        let r = gpu.buffer(bytes, &mut keep);
        view(gpu, &r, *slot, kind);
        held.push(r);
    }
    for (i, ((table, at), t)) in s.textures.iter().enumerate() {
        let slot = FIRST_SLOT + (s.entries.len() + i) as u32;
        assert!(at / 32 < LIST_BYTES / 4, "scene {}: table byte {at} past this test's lists", s.name);
        lists[(u32::from(*table) * LIST_BYTES / 4 + at / 32) as usize] = slot;
        let r = gpu.texture(t, &mut keep);
        gpu.texture_view(&r, slot);
        held.push(r);
    }
    for (slot, t) in &s.picked_textures {
        assert!(*slot > 1 && *slot < FIRST_SLOT, "scene {}: heap slot {slot} is not free", s.name);
        let r = gpu.texture(t, &mut keep);
        gpu.texture_view(&r, *slot);
        held.push(r);
    }
    for &(index, words) in &s.samplers {
        gpu.sampler(index, words);
    }
    for &(slot, v) in &s.strides {
        strides[slot as usize] = v;
    }
    let roots = s.roots.iter().map(|(t, bytes)| (*t, gpu.buffer(bytes, &mut keep))).collect();
    let as_bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|x| x.to_le_bytes()).collect() };
    let lists = gpu.buffer(&as_bytes(&lists), &mut keep);
    let shifts = gpu.buffer(&vec![0u8; 4 << 21], &mut keep);
    let strides = gpu.buffer(&as_bytes(&strides), &mut keep);
    gpu.submit();
    drop(keep);
    Placed { lists, shifts, strides, tables, roots, _held: held }
}

/// The targets of a draw.
struct Targets {
    side: u32,
    color: Vec<ID3D12Resource>,
    depth: ID3D12Resource,
}

fn targets(gpu: &Gpu, side: u32) -> Targets {
    let zero = D3D12_CLEAR_VALUE { Format: DXGI_FORMAT_R32G32B32A32_UINT, Anonymous: D3D12_CLEAR_VALUE_0 { Color: [0.0; 4] } };
    let far = D3D12_CLEAR_VALUE {
        Format: DXGI_FORMAT_D32_FLOAT,
        Anonymous: D3D12_CLEAR_VALUE_0 { DepthStencil: D3D12_DEPTH_STENCIL_VALUE { Depth: 0.0, Stencil: 0 } },
    };
    let color: Vec<ID3D12Resource> = (0..TARGETS)
        .map(|i| {
            let r = gpu.resource(
                D3D12_HEAP_TYPE_DEFAULT,
                &target_desc(side, DXGI_FORMAT_R32G32B32A32_UINT, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET),
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                Some(&zero),
            );
            // SAFETY: a live texture and a slot of the heap.
            unsafe { gpu.device.CreateRenderTargetView(&r, None, gpu.rtv(i)) };
            r
        })
        .collect();
    let depth = gpu.resource(
        D3D12_HEAP_TYPE_DEFAULT,
        &target_desc(side, DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL),
        D3D12_RESOURCE_STATE_DEPTH_WRITE,
        Some(&far),
    );
    // SAFETY: a live texture and the heap's slot.
    unsafe { gpu.device.CreateDepthStencilView(&depth, None, gpu.dsv()) };
    Targets { side, color, depth }
}

/// Records `draws` draws of the scene with `pso` into the cleared targets; pixels outside
/// `scissor` (x, y, w, h) are not drawn.
fn record(gpu: &Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, to: &Targets, scissor: [u32; 4], draws: u32) {
    let mut user = vec![0u32; t.user_data_dwords().max(4) as usize];
    for u in &t.user_data {
        user[u.index as usize] = match u.root {
            RootType::Table => u32::from(u.slot) * LIST_BYTES * 8,
            RootType::Constants => *s
                .constants
                .get(&(u.slot, u.dword))
                .unwrap_or_else(|| panic!("scene {}: no `const {} {}` for user data {}", s.name, u.slot, u.dword, u.index)),
            RootType::Other(emit::USER_ZERO) | RootType::ResourceHeap | RootType::SamplerHeap => 0,
            other => panic!("user data {u:?}: {other:?} not made by this test"),
        };
    }
    for &(index, value) in &s.user {
        if let Some(slot) = user.get_mut(index as usize) {
            *slot = value;
        }
    }
    // SAFETY: live objects on an open list; the scene's resources outlive the submit.
    unsafe {
        let l = &gpu.list;
        l.SetDescriptorHeaps(&[Some(gpu.views.clone()), Some(gpu.samplers.clone())]);
        l.SetGraphicsRootSignature(root);
        l.SetPipelineState(pso);
        l.SetGraphicsRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
        for (at, &slot) in (1..).zip(&t.root_srvs) {
            let va = if slot == emit::SLOT_TABLES {
                p.lists.GetGPUVirtualAddress()
            } else if slot == emit::SLOT_SHIFTS {
                p.shifts.GetGPUVirtualAddress()
            } else if slot == emit::SLOT_STRIDES {
                p.strides.GetGPUVirtualAddress()
            } else if let Some(d) = t.direct_constants.iter().find(|d| d.root_slot == slot) {
                let key = (d.table_param, d.entry * 32);
                let r = &p.tables.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("scene {}: no view at table {key:?} (t{slot})", s.name)).1;
                assert!(r.GetDesc().Width >= u64::from(d.end), "scene {}: the constants at {key:?} are shorter than the {} bytes read", s.name, d.end);
                r.GetGPUVirtualAddress()
            } else if let Some((_, r)) = p.roots.iter().find(|(t, _)| *t == slot) {
                r.GetGPUVirtualAddress()
            } else {
                panic!("scene {}: no `root {slot}` for root SRV t{slot}", s.name)
            };
            l.SetGraphicsRootShaderResourceView(at, va);
        }
        let rtvs: Vec<_> = (0..TARGETS).map(|i| gpu.rtv(i)).collect();
        let dsv = gpu.dsv();
        l.OMSetRenderTargets(TARGETS as u32, Some(rtvs.as_ptr()), false, Some(&dsv));
        for r in &rtvs {
            l.ClearRenderTargetView(*r, &[0.0; 4], None);
        }
        l.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 0.0, 0, None);
        let side = to.side as f32;
        l.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: side, Height: side, MinDepth: 0.0, MaxDepth: 1.0 }]);
        let [x, y, w, h] = scissor;
        l.RSSetScissorRects(&[RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 }]);
        for _ in 0..draws {
            l.DispatchMesh(s.groups, 1, 1);
        }
    }
}

/// What one program drew of one scene.
struct Drawn {
    /// Per target, 4 words a pixel.
    color: Vec<Vec<u32>>,
    depth: Vec<u32>,
    /// Primitives into the clipper, out of it, pixel shader invocations.
    counts: [u64; 3],
}

fn draw(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, to: &Targets) -> Drawn {
    let side = to.side;
    // SAFETY: plain creation and queries; the readback is mapped after the card finished.
    let counts = unsafe {
        let mut heap: Option<ID3D12QueryHeap> = None;
        gpu.device
            .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, Count: 1, NodeMask: 0 }, &mut heap)
            .unwrap();
        let heap = heap.unwrap();
        let rb = gpu.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(256, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST, None);
        gpu.begin();
        gpu.list.BeginQuery(&heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS, 0);
        record(gpu, t, root, pso, s, p, to, [0, 0, side, side], 1);
        gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS, 0);
        gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS, 0, 1, &rb, 0);
        gpu.submit();
        let mut q = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut q)).unwrap();
        let st = q.cast::<D3D12_QUERY_DATA_PIPELINE_STATISTICS>().read_unaligned();
        rb.Unmap(0, None);
        [st.CInvocations, st.CPrimitives, st.PSInvocations]
    };
    let row = side as usize * 16;
    let color = to.color.iter().map(|r| words(&gpu.read(r, D3D12_RESOURCE_STATE_RENDER_TARGET, None, row))).collect();
    let depth = words(&gpu.read(&to.depth, D3D12_RESOURCE_STATE_DEPTH_WRITE, None, side as usize * 4));
    Drawn { color, depth, counts }
}

/// The triangles seen: three vertex hashes, turned so that the least comes first (the winding
/// stays).
fn triangles(d: &Drawn) -> HashSet<[u64; 3]> {
    let mut set = HashSet::new();
    let (t0, t1, t2) = (&d.color[0], &d.color[1], &d.color[2]);
    for px in 0..t2.len() / 4 {
        if t2[px * 4 + 3] == 0 {
            continue;
        }
        let h = |lo: u32, hi: u32| u64::from(lo) | u64::from(hi) << 32;
        let v = [h(t0[px * 4], t0[px * 4 + 1]), h(t0[px * 4 + 2], t0[px * 4 + 3]), h(t1[px * 4], t1[px * 4 + 1])];
        let least = (0..3).min_by_key(|&k| v[k]).unwrap();
        set.insert([v[least], v[(least + 1) % 3], v[(least + 2) % 3]]);
    }
    set
}

fn pictures(out: &Path, name: &str, d: &Drawn, side: u32) {
    let mut id = format!("P6\n{side} {side}\n255\n").into_bytes();
    let mut depth = format!("P5\n{side} {side}\n65535\n").into_bytes();
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for px in 0..(side * side) as usize {
        if d.color[2][px * 4 + 3] != 0 {
            let z = f32::from_bits(d.depth[px]);
            lo = lo.min(z);
            hi = hi.max(z);
        }
    }
    for px in 0..(side * side) as usize {
        if d.color[2][px * 4 + 3] == 0 {
            id.extend_from_slice(&[0, 0, 0]);
            depth.extend_from_slice(&[0, 0]);
            continue;
        }
        // The triangle's colour: its three vertices' hashes together, whatever their order.
        let h = d.color[0][px * 4] ^ d.color[0][px * 4 + 2] ^ d.color[1][px * 4];
        let h = h.wrapping_mul(0x9E37_79B1);
        id.extend_from_slice(&[(h >> 24) as u8 | 0x40, (h >> 16) as u8 | 0x40, (h >> 8) as u8 | 0x40]);
        let z = f32::from_bits(d.depth[px]);
        let v = if hi > lo { 1024.0 + (z - lo) / (hi - lo) * 64000.0 } else { 32768.0 };
        depth.extend_from_slice(&(v as u16).to_be_bytes());
    }
    std::fs::write(out.join(format!("{name}-id.ppm")), id).unwrap();
    std::fs::write(out.join(format!("{name}-depth.pgm")), depth).unwrap();
}

/// The card's time for one draw of the scene by each pipeline, interleaved: per pipeline the
/// median, the least and the greatest of `rounds` lists of `draws` draws, in milliseconds a draw.
fn time(
    gpu: &mut Gpu,
    t: &HostShader,
    root: &ID3D12RootSignature,
    psos: &[&ID3D12PipelineState],
    s: &Scene,
    p: &Placed,
    to: &Targets,
    scissor: [u32; 4],
    draws: u32,
    rounds: u32,
) -> Vec<[f64; 3]> {
    // SAFETY: plain creation and queries; the readback is mapped after the card finished.
    unsafe {
        let mut heap: Option<ID3D12QueryHeap> = None;
        gpu.device
            .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
            .unwrap();
        let heap = heap.unwrap();
        let rb = gpu.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(256, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST, None);
        let freq = gpu.queue.GetTimestampFrequency().unwrap() as f64;
        let mut ms = vec![Vec::new(); psos.len()];
        // One round before the clock, for each pipeline's first use.
        for round in 0..=rounds {
            for (k, pso) in psos.iter().enumerate() {
                gpu.begin();
                record(gpu, t, root, pso, s, p, to, scissor, 1);
                gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                record(gpu, t, root, pso, s, p, to, scissor, draws);
                gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &rb, 0);
                gpu.submit();
                let mut q = std::ptr::null_mut();
                rb.Map(0, None, Some(&mut q)).unwrap();
                let q = std::slice::from_raw_parts(q.cast::<u64>(), 2);
                if round > 0 {
                    ms[k].push((q[1] - q[0]) as f64 / freq * 1000.0 / f64::from(draws));
                }
                rb.Unmap(0, None);
            }
        }
        ms.iter_mut()
            .map(|m| {
                m.sort_by(f64::total_cmp);
                [m[m.len() / 2], m[0], m[m.len() - 1]]
            })
            .collect()
    }
}

/// How far two programs' values of one attribute lie apart over the pixels where both drew
/// the same triangle (the first attribute within 0.001 at all three vertices, so its values
/// should be a vertex's own: texture coordinates are): prints one line where any do.
fn sizes(e: &Element, a: &[Vec<u32>], b: &[Vec<u32>], same: &[bool], side: u32, label: &str) {
    let n = e.mask.count_ones() as usize;
    let (mut pixels, mut nans, mut far, mut steps) = (0usize, 0usize, (0.0f32, 0usize, 0.0f32, 0.0f32), 0u32);
    let mut each = Vec::new();
    let compared = same.iter().filter(|&&x| x).count();
    for px in (0..same.len()).filter(|&px| same[px]) {
        let mut any = false;
        let mut most = 0.0f32;
        for v in 0..3 {
            for c in px * 4..px * 4 + n {
                let (x, y) = (a[v][c], b[v][c]);
                if x == y {
                    continue;
                }
                any = true;
                if e.kind != 3 {
                    continue;
                }
                let (fx, fy) = (f32::from_bits(x), f32::from_bits(y));
                if !fx.is_finite() || !fy.is_finite() {
                    nans += 1;
                    continue;
                }
                let line = |w: u32| if w >> 31 != 0 { -i64::from(w & 0x7fff_ffff) } else { i64::from(w) };
                steps = steps.max((line(x) - line(y)).unsigned_abs().min(u64::from(u32::MAX)) as u32);
                most = most.max((fx - fy).abs());
                if (fx - fy).abs() > far.0 {
                    far = ((fx - fy).abs(), px, fx, fy);
                }
            }
        }
        pixels += usize::from(any);
        each.push(most);
    }
    each.sort_by(f32::total_cmp);
    let at = |part: f64| each.get((each.len() as f64 * part) as usize).copied().unwrap_or(0.0);
    if pixels != 0 {
        let (x, y) = (far.1 as u32 % side, far.1 as u32 / side);
        println!(
            "    size {}{}: {pixels} of {compared} pixels differ; half of all by {:.1e} or less, 99 % {:.1e}, 99.9 % {:.1e}, at most {:e} (translation {:e}, {label} {:e} at ({x}, {y})), {steps} floats apart, \
             not finite in one or both: {nans}",
            e.name, e.index, at(0.5), at(0.99), at(0.999), far.0, far.2, far.3
        );
    }
}

/// Tells the translator what the host tells it about this card (`larp-gpu` `host.rs`,
/// `descriptor/host.rs`), so that the translation is the one a run on it makes: the wave size,
/// NVIDIA's user-data rows, 16-bit operations, the view heap's null slot and the end of the
/// title's slots.
fn host_settings(gpu: &Gpu) {
    // SAFETY: feature queries on a live device.
    unsafe {
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        gpu.device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut o1).cast(), size_of_val(&o1) as u32)
            .expect("wave lanes");
        let mut o4 = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        let native16 = gpu
            .device
            .CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, (&raw mut o4).cast(), size_of_val(&o4) as u32)
            .is_ok()
            && o4.Native16BitShaderOpsSupported.as_bool();
        let vendor = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|f| f.EnumAdapterByLuid::<IDXGIAdapter3>(gpu.device.GetAdapterLuid()))
            .and_then(|a| a.GetDesc1())
            .map_or(0, |d| d.VendorId);
        // (The software device runs the translation an NVIDIA card gets.)
        let warp = std::env::var_os("LARP_MESH_WARP").is_some();
        emit::set_host_max_wave(if warp { 32 } else { o1.WaveLaneCountMax });
        emit::set_host_nvidia(vendor == 0x10de || warp);
        emit::set_host_amd(vendor == 0x1002);
        emit::set_host_native_16bit(native16);
        emit::set_view_heap_limit(NULL_SLOT);
        emit::set_view_title_limit(TITLE_LIMIT);
        println!(
            "host: vendor {vendor:#06x}, wave lanes {} to {}, native 16-bit operations {native16}, heap view slot {}",
            o1.WaveLaneCountMin,
            o1.WaveLaneCountMax,
            emit::heap_view_slot()
        );
    }
}

fn hash_of(console: &[u8]) -> String {
    // As the layer names programs (`pipeline::shader_hashed`).
    blake3::hash(console).to_hex()[..16].to_owned()
}

fn list(var: &str) -> Vec<String> {
    std::env::var(var).unwrap_or_default().split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

#[test]
#[ignore = "needs the title's console containers (LARP_REPL_CORPUS), scenes and a D3D12 card with mesh shaders"]
fn native_mesh_shaders_draw_the_translations_triangles() {
    let corpus = PathBuf::from(std::env::var_os("LARP_REPL_CORPUS").expect("LARP_REPL_CORPUS=<folder with <hash>.mesh.cdxil>"));
    let hash = std::env::var("LARP_MESH_HASH").expect("LARP_MESH_HASH=<the program>");
    let side: u32 = std::env::var("LARP_MESH_SIDE").ok().and_then(|v| v.parse().ok()).unwrap_or(2048);
    let rounds: u32 = std::env::var("LARP_MESH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(15);
    let timed: u32 = std::env::var("LARP_MESH_TIME").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let repeats: u32 = std::env::var("LARP_MESH_REPEAT").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let out = std::env::var_os("LARP_MESH_OUT").map(PathBuf::from);
    let work = out.clone().unwrap_or_else(|| std::env::temp_dir().join("larp-mesh-replacement"));
    std::fs::create_dir_all(&work).unwrap();

    let mut gpu = Gpu::new();
    host_settings(&gpu);
    let console = std::fs::read(corpus.join(format!("{hash}.mesh.cdxil"))).expect("the console container");
    assert_eq!(hash_of(&console), hash, "the container is not the program named");
    let t = emit::translate(&console).expect("the program translates");
    println!(
        "{hash}: user data {:?}; root SRVs {:?}; direct constants {:?}; slot views {:?}",
        t.user_data, t.root_srvs, t.direct_constants, t.slot_views
    );
    std::fs::write(work.join(format!("{hash}.translation.dxil")), &t.dxil).unwrap();
    let outputs = signature(&t.dxil, b"OSG1");
    let all = attributes(&outputs);
    let (attrs, front) = placeable(&all, Pixel::Capture, &work);
    let (sum_attrs, sum_front) = placeable(&all, Pixel::Sum, &work);
    let left: Vec<String> = all.iter().filter(|e| !attrs.contains(e)).map(|e| format!("{}{}", e.name, e.index)).collect();
    // Those are taken by a second pixel shader in which the others only hold their registers.
    let second: Vec<Element> = all.iter().map(|e| Element { holds_place: attrs.contains(e), ..e.clone() }).collect();
    let (second, second_front) = if left.is_empty() { (Vec::new(), 0) } else { placeable(&second, Pixel::Capture, &work) };
    let got: Vec<String> = second.iter().filter(|e| !e.holds_place).map(|e| format!("{}{}", e.name, e.index)).collect();
    let left: Vec<String> = left.into_iter().filter(|n| !got.contains(n)).collect();
    println!(
        "{hash}: {} attributes compared at once, by a second pixel shader {got:?}; NOT compared (this test's pixel shaders cannot take them at \
         their register): {left:?}",
        attrs.len()
    );

    // The programs: the translation first.
    let mut programs: Vec<(String, Vec<u8>)> = vec![("translation".to_owned(), t.dxil.clone())];
    for n in list("LARP_MESH_NATIVE") {
        let (label, file) = n.split_once('=').expect("LARP_MESH_NATIVE=<label>=<file>");
        let code = std::fs::read(file).unwrap_or_else(|e| panic!("{file}: {e}"));
        // Each output of the translation where the translation has it: the pixel stage finds
        // its inputs by register. A wider mask is the same to it.
        let theirs = signature(&code, b"OSG1");
        for e in &outputs {
            let got = theirs.iter().find(|o| o.name == e.name && o.index == e.index);
            assert!(
                got.is_some_and(|g| g.register == e.register && g.kind == e.kind && g.system == e.system && g.mask & e.mask == e.mask),
                "{label}: output {}{} is at {got:?}, the translation's at {e:?}",
                e.name,
                e.index
            );
        }
        programs.push((label.to_owned(), code));
    }

    let root = root_signature(&gpu, &t);
    let capture = pixel_shader(&attrs, Pixel::Capture, front, &work, "capture");
    let sum = pixel_shader(&sum_attrs, Pixel::Sum, sum_front, &work, "sum");
    let pipelines = |gpu: &Gpu, ps: &[u8]| -> Vec<ID3D12PipelineState> {
        programs.iter().map(|(label, ms)| pipeline(gpu, &root, ms, ps).unwrap_or_else(|e| panic!("{label}: no pipeline: {e}\n{}", gpu.messages()))).collect()
    };
    let captures = pipelines(&gpu, &capture);
    let captures2 = if got.is_empty() {
        Vec::new()
    } else {
        pipelines(&gpu, &pixel_shader(&second, Pixel::Capture, second_front, &work, "capture2"))
    };
    let to = targets(&gpu, side);
    let mut failed = Vec::new();

    for dir in list("LARP_MESH_SCENES") {
        let s = scene(Path::new(&dir));
        let p = place(&mut gpu, &s);
        let drawn: Vec<Drawn> = captures.iter().map(|pso| draw(&mut gpu, &t, &root, pso, &s, &p, &to)).collect();
        let drawn2: Vec<Drawn> = captures2.iter().map(|pso| draw(&mut gpu, &t, &root, pso, &s, &p, &to)).collect();
        let sets: Vec<HashSet<[u64; 3]>> = drawn.iter().map(triangles).collect();
        let covered = |d: &Drawn| d.color[2].chunks_exact(4).filter(|c| c[3] != 0).count();
        if let Some(out) = &out {
            for ((label, _), d) in programs.iter().zip(&drawn) {
                pictures(out, &format!("{hash}-{}-{label}", s.name), d, side);
            }
        }
        println!(
            "scene {}: {} groups; translation: {} pixels covered of {}, {} triangles seen, clipper in/out {} / {}, pixel shader runs {}",
            s.name,
            s.groups,
            covered(&drawn[0]),
            side * side,
            sets[0].len(),
            drawn[0].counts[0],
            drawn[0].counts[1],
            drawn[0].counts[2]
        );
        for k in 1..programs.len() {
            let label = &programs[k].0;
            let (a, b) = (&drawn[0], &drawn[k]);
            // The second capture: pixels where one of its attributes differs at a vertex.
            let differ2 = drawn2.first().map_or(0, |a2| {
                let b2 = &drawn2[k];
                (0..(side * side) as usize)
                    .filter(|px| (0..4).any(|c| a2.color[0][px * 4 + c] != b2.color[0][px * 4 + c]) || (0..2).any(|c| a2.color[1][px * 4 + c] != b2.color[1][px * 4 + c]))
                    .count()
            });
            // Per pixel: coverage, vertex hashes, barycentrics, depth and 1/w, facing.
            let mut differ = [0usize; 5];
            let mut first = None;
            for px in 0..(side * side) as usize {
                let w = |d: &Drawn, t: usize, c: usize| d.color[t][px * 4 + c];
                let d = [
                    w(a, 2, 3) != w(b, 2, 3),
                    (0..4).any(|c| w(a, 0, c) != w(b, 0, c)) || (0..2).any(|c| w(a, 1, c) != w(b, 1, c)),
                    (2..4).any(|c| w(a, 1, c) != w(b, 1, c)),
                    (0..2).any(|c| w(a, 2, c) != w(b, 2, c)) || a.depth[px] != b.depth[px],
                    w(a, 2, 2) != w(b, 2, 2),
                ];
                for (n, &x) in differ.iter_mut().zip(&d) {
                    *n += usize::from(x);
                }
                if first.is_none() && d.iter().any(|&x| x) {
                    first = Some(px);
                }
            }
            let only_a = sets[0].difference(&sets[k]).count();
            let only_b = sets[k].difference(&sets[0]).count();
            // (The clipper's counts are not compared: the translation hands over all 128
            // primitives of a meshlet, those it does not have without area.)
            let same = differ == [0; 5] && differ2 == 0 && only_a == 0 && only_b == 0 && a.counts[2] == b.counts[2];
            println!(
                "  {label}: {} | pixels differing in coverage {}, vertex attributes {} (second pixel shader {differ2}), barycentrics {}, depth or 1/w {}, facing {} | \
                 triangles seen {} (only the translation's {only_a}, only its own {only_b}) | clipper in/out {} / {}, pixel shader runs {}",
                if same { "SAME" } else { "DIFFERENT" },
                differ[0],
                differ[1],
                differ[2],
                differ[3],
                differ[4],
                sets[k].len(),
                b.counts[0],
                b.counts[1],
                b.counts[2]
            );
            if same {
                continue;
            }
            failed.push(format!("{label} on {}", s.name));
            if std::env::var_os("LARP_MESH_SIZES").is_some() {
                let mut same: Vec<bool> = Vec::new();
                let inputs = attrs.iter().enumerate().map(|(n, e)| (&attrs, front, n, e));
                let inputs2 = second.iter().enumerate().filter(|(_, e)| !e.holds_place).map(|(n, e)| (&second, second_front, n, e));
                for (list, front, n, e) in inputs.chain(inputs2) {
                    let ps = pixel_shader(list, Pixel::Attribute(n), front, &work, &format!("attribute{n}"));
                    let mut whole = |which: usize| -> Vec<Vec<u32>> {
                        let pso = pipeline(&gpu, &root, &programs[which].1, &ps).expect("an attribute pipeline");
                        gpu.begin();
                        record(&gpu, &t, &root, &pso, &s, &p, &to, [0, 0, side, side], 1);
                        gpu.submit();
                        to.color.iter().map(|r| words(&gpu.read(r, D3D12_RESOURCE_STATE_RENDER_TARGET, None, side as usize * 16))).collect()
                    };
                    let (va, vb) = (whole(0), whole(k));
                    if same.is_empty() {
                        same = (0..(side * side) as usize)
                            .map(|px| {
                                let near = |v: usize, c: usize| (f32::from_bits(va[v][px * 4 + c]) - f32::from_bits(vb[v][px * 4 + c])).abs() < 0.001;
                                a.color[2][px * 4 + 3] != 0 && b.color[2][px * 4 + 3] != 0 && (0..3).all(|v| near(v, 0) && near(v, 1))
                            })
                            .collect();
                        println!(
                            "    of {} pixels, {} show the same triangle",
                            covered(a),
                            same.iter().filter(|&&x| x).count()
                        );
                    }
                    sizes(e, &va, &vb, &same, side, label);
                }
            }
            // The attributes themselves at the first differing pixel.
            let Some(px) = first else { continue };
            let (x, y) = (px as u32 % side, px as u32 / side);
            println!(
                "    first at ({x}, {y}): depth {:08x} / {:08x}, 1/w {:08x} / {:08x}, barycentrics {:08x} {:08x} / {:08x} {:08x}",
                a.depth[px],
                b.depth[px],
                a.color[2][px * 4 + 1],
                b.color[2][px * 4 + 1],
                a.color[1][px * 4 + 2],
                a.color[1][px * 4 + 3],
                b.color[1][px * 4 + 2],
                b.color[1][px * 4 + 3]
            );
            let mut shown = 0;
            for (n, e) in attrs.iter().enumerate() {
                if shown >= 10 {
                    println!("    (more attributes differ)");
                    break;
                }
                let ps = pixel_shader(&attrs, Pixel::Attribute(n), front, &work, &format!("attribute{n}"));
                let mut got = Vec::new();
                for which in [0, k] {
                    let pso = pipeline(&gpu, &root, &programs[which].1, &ps).expect("an attribute pipeline");
                    gpu.begin();
                    record(&gpu, &t, &root, &pso, &s, &p, &to, [0, 0, side, side], 1);
                    gpu.submit();
                    let v: Vec<Vec<u32>> =
                        to.color.iter().map(|r| words(&gpu.read(r, D3D12_RESOURCE_STATE_RENDER_TARGET, Some([x, y, 1, 1]), 16))).collect();
                    got.push(v);
                }
                let n_comp = e.mask.count_ones() as usize;
                for v in 0..3 {
                    let (ta, tb) = (&got[0][v][..n_comp], &got[1][v][..n_comp]);
                    if ta != tb {
                        shown += 1;
                        let show = |w: &[u32]| -> String {
                            w.iter().map(|x| if e.kind == 3 { format!("{:08x}={:e}", x, f32::from_bits(*x)) } else { format!("{x:08x}") }).collect::<Vec<_>>().join(" ")
                        };
                        println!("    {}{} (register {}) vertex {v}: translation [{}] {label} [{}]", e.name, e.index, e.register, show(ta), show(tb));
                    }
                }
            }
        }

        // Drawn again and again: every program must draw what it drew the first time (a race
        // between a group's threads, or anything else that is not the scene's, would show).
        if repeats > 0 {
            let mut changed = vec![0u32; programs.len()];
            for _ in 0..repeats {
                for (k, pso) in captures.iter().enumerate() {
                    let again = draw(&mut gpu, &t, &root, pso, &s, &p, &to);
                    if again.color != drawn[k].color || again.depth != drawn[k].depth || again.counts != drawn[k].counts {
                        changed[k] += 1;
                    }
                }
            }
            let text: Vec<String> = programs.iter().zip(&changed).map(|((label, _), c)| format!("{label} {c}")).collect();
            println!("  drawn {repeats} times more, draws that differ from the first: {}", text.join(", "));
            for ((label, _), c) in programs.iter().zip(&changed) {
                if *c != 0 {
                    failed.push(format!("{}: {label} draws differently from draw to draw", s.name));
                }
            }
        }

        if timed > 0 {
            let sums = pipelines(&gpu, &sum);
            let refs: Vec<&ID3D12PipelineState> = sums.iter().collect();
            let all = time(&mut gpu, &t, &root, &refs, &s, &p, &to, [0, 0, side, side], timed, rounds);
            let geometry = time(&mut gpu, &t, &root, &refs, &s, &p, &to, [0, 0, 1, 1], timed, rounds);
            let caps: Vec<&ID3D12PipelineState> = captures.iter().collect();
            let flat = time(&mut gpu, &t, &root, &caps, &s, &p, &to, [0, 0, 1, 1], timed, rounds);
            for (k, (label, _)) in programs.iter().enumerate() {
                let per = |ms: f64| ms * 1.0e6 / f64::from(s.groups);
                println!(
                    "  time {label}: one-pixel scissor {:.4} ms a draw ({:.1} ns a meshlet; least {:.4}, most {:.4}); with the capture shader's \
                     flat inputs {:.4} ({:.1} ns); all pixels {:.4} ms (least {:.4}, most {:.4})",
                    geometry[k][0],
                    per(geometry[k][0]),
                    geometry[k][1],
                    geometry[k][2],
                    flat[k][0],
                    per(flat[k][0]),
                    all[k][0],
                    all[k][1],
                    all[k][2]
                );
            }
        }
    }
    assert!(failed.is_empty(), "programs that do not draw what the translation draws: {failed:?}");
}
