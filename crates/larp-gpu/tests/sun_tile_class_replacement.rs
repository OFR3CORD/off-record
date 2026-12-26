//! The replacements of the ray-traced sun shadow's two tile sorting programs against their
//! translations, on the card: `CS_CalcRTClassificationListCounts` (67353810417f6c19, the
//! count of each class's tiles per group of 1,024) and `CS_WriteRTClassificationResults`
//! (4e9b58cc637d9272, each tile into the lists of its classes). Both programs run on the
//! same made-up screens and must leave the same words: the counts, and the whole tile list
//! (the lists in the console's order, and every word no program should touch).
//!
//! A screen is a count of tiles, a row length, the two edges in pixels (which cut rows and
//! columns off), dword 0 of the pass's constants and a packed word per tile, from a seeded
//! generator, with the words and constants that take each branch of the classes planted.
//! (No screen has a group whose first tile is cut off beside one that is not: `screen`.)
//! A screen of more than one group is also run from its second group on (the first group in
//! the user data, as the layer gives a part of a split dispatch).
//! The lists' places are made as the title's pass between the two makes them: per class the
//! first element, per group and class the group's first.
//!
//! The full-rate form (`-DSUN_FULL_RATE`, every tile to trace in class 22) is compared with
//! the translation run on the same screen with the level's bits of the constants cleared
//! (bits 7, 22 and 23 of dword 0: the title's own level 0, the same classes).
//!
//! Needs the title's console containers, which stay out of the repository:
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with 67353810417f6c19.compute.cdxil and 4e9b58cc637d9272.compute.cdxil>
//! cargo test --release -p larp-gpu --test sun_tile_class_replacement -- --ignored --nocapture
//! ```
//!
//! Optional: `LARP_REPL_DIR` (the replacements' folder; default `target\shader-replace`, the
//! full-rate ones in its `sun-full-rate`), `LARP_REPL_SCENES` (64), `LARP_REPL_FIRST` (1),
//! `LARP_REPL_TIME=1` to time both forms of both programs on screens of 107 x 60 and 160 x 90
//! tiles (1707 x 960 and 2560 x 1440 pixels).
//!
//! The card and binding code is `tiled_cascades_replacement.rs`'s.
#![cfg(windows)]
#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    dead_code
)]

use std::path::PathBuf;

use larp_shader::RootType;
use larp_shader::emit::{self, HostShader};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
use windows::core::Interface;

/// The view heap: as the host's, 1,000,000 views ending in the null slot.
const HEAP: u32 = 1_000_000;
const NULL_SLOT: u32 = HEAP - 1;
/// Byte offsets of the two tables' lists in the lists' buffer (`t252`).
const LIST_0: u32 = 0;
const LIST_1: u32 = 4096;
/// What an element no program wrote holds.
const UNTOUCHED: u32 = 0xdead_0000;
const COUNT: &str = "67353810417f6c19";
const WRITE: &str = "4e9b58cc637d9272";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn u(&mut self, n: u32) -> u32 {
        (self.next() % u64::from(n.max(1))) as u32
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn f(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
    fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

// -------------------------------------------------------------------------------------------
// The card.

struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    done: u64,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    view_size: u32,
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

impl Gpu {
    fn new() -> Gpu {
        // SAFETY: plain object creation on the default adapter.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12CreateDevice");
            let device = device.unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: HEAP,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .expect("a view heap of 1,000,000");
            let samplers: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                    NumDescriptors: 16,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .unwrap();
            let view_size = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Gpu { device, queue, alloc, list, fence, done: 0, views, samplers, view_size }
        }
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
                std::thread::sleep(std::time::Duration::from_millis(1));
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

    fn resource(&self, kind: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        unsafe {
            self.device
                .CreateCommittedResource(&heap_props(kind), D3D12_HEAP_FLAG_NONE, desc, state, None, &mut r)
                .expect("CreateCommittedResource");
        }
        r.unwrap()
    }

    /// A buffer on the card holding `words` (copied in on the open list; `keep` holds the upload).
    fn buffer(&self, words: &[u32], uav: bool, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        let bytes = (words.len() as u64 * 4).max(256);
        let flags = if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE };
        let b = self.resource(D3D12_HEAP_TYPE_DEFAULT, &buffer_desc(bytes, flags), D3D12_RESOURCE_STATE_COMMON);
        self.fill(&b, words, keep);
        b
    }

    fn fill(&self, b: &ID3D12Resource, words: &[u32], keep: &mut Vec<ID3D12Resource>) {
        let bytes = (words.len() as u64 * 4).max(256);
        let up = self.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
        // SAFETY: a mapped upload buffer of at least the words' size; an open list.
        unsafe {
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            std::ptr::copy_nonoverlapping(words.as_ptr(), p.cast::<u32>(), words.len());
            up.Unmap(0, None);
            self.list.CopyBufferRegion(b, 0, &up, 0, words.len() as u64 * 4);
        }
        keep.push(up);
    }

    /// A readback copy of buffer `r`, made on the open list.
    fn read_back(&self, r: &ID3D12Resource) -> ID3D12Resource {
        // SAFETY: a live buffer; an open list.
        unsafe {
            let desc = r.GetDesc();
            let rb = self.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(desc.Width, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
            self.list.CopyBufferRegion(&rb, 0, r, 0, desc.Width);
            rb
        }
    }
}

// -------------------------------------------------------------------------------------------
// The program's binding: the translation's interface, as the host builds it.

fn root_signature(gpu: &Gpu, t: &HostShader) -> ID3D12RootSignature {
    let mut params = Vec::new();
    params.push(D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: emit::USER_DATA_SPACE, Num32BitValues: t.user_data_dwords() },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    });
    for (slots, kind) in [
        (&t.root_srvs, D3D12_ROOT_PARAMETER_TYPE_SRV),
        (&t.root_cbvs, D3D12_ROOT_PARAMETER_TYPE_CBV),
        (&t.root_uavs, D3D12_ROOT_PARAMETER_TYPE_UAV),
    ] {
        for &s in slots {
            params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: kind,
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
    }
    let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> = t
        .static_samplers
        .iter()
        .enumerate()
        .map(|(i, s)| D3D12_STATIC_SAMPLER_DESC {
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
            ShaderRegister: i as u32,
            RegisterSpace: emit::SAMPLER_SPACE,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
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

fn pipeline(gpu: &Gpu, root: &ID3D12RootSignature, code: &[u8]) -> ID3D12PipelineState {
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: borrowed for the call; the root signature outlives it.
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    // SAFETY: a valid description.
    let p = unsafe { gpu.device.CreateComputePipelineState(&desc) };
    p.expect("compute pipeline")
}

/// The words read back from a buffer.
fn words_of(rb: &ID3D12Resource, n: usize) -> Vec<u32> {
    // SAFETY: a readback buffer the GPU finished writing, of at least `n` words.
    unsafe {
        let mut p = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut p)).unwrap();
        let out = std::slice::from_raw_parts(p.cast::<u32>(), n).to_vec();
        rb.Unmap(0, None);
        out
    }
}

// -------------------------------------------------------------------------------------------
// Screens.

struct Screen {
    /// Dwords 0 to 2 of the constants: flags, the count of tiles, the tiles in a row.
    k: [u32; 3],
    edge: [f32; 2],
    /// A packed word per tile.
    words: Vec<u32>,
}

impl Screen {
    fn count(&self) -> u32 {
        self.k[1]
    }
    fn groups(&self) -> u32 {
        self.count().div_ceil(1024).max(1)
    }
    /// With the level's bits of the constants cleared: the title's level 0.
    fn level_0(&self) -> Screen {
        Screen { k: [self.k[0] & !(1 << 7 | 3 << 22), self.k[1], self.k[2]], edge: self.edge, words: self.words.clone() }
    }
}

/// The classes of a tile as the console code makes them (`sun_tile_classes.hlsli`), for the
/// lists' places and the coverage this test prints; the comparison does not use it.
fn classes(word: u32, k0: u32) -> u32 {
    if word & 1 == 0 {
        return 0;
    }
    let (b10, b11) = (word >> 10 & 1, word >> 11 & 1 == 1);
    let c0 = if word & 2 == 0 {
        if word & 0x8000 == 0 {
            match (b11, b10) {
                (true, 1) => 15,
                (true, _) => 10,
                (false, 1) => 6,
                (false, _) => 1,
            }
        } else if b11 {
            16 | b10
        } else {
            7 + b10
        }
    } else if b11 {
        b10 * 4 | 9
    } else {
        b10 * 4
    };
    let base = (k0 >> 22 & 3) as i32;
    let mut level = if word >> 6 & 1 == 1 && k0 >> 18 & 1 == 1 { (base - 1).max(0) } else { base };
    if k0 >> 7 & 1 == 1 {
        level = 2.min((word >> 5 & 1) as i32 + (word >> 4 & 1) as i32 + level);
    }
    1 << c0 | 1u32.wrapping_shl(22 + level as u32)
}

/// Whether tile `gid` is one the programs take: below the count and inside both edges.
fn live(s: &Screen, gid: u32) -> bool {
    let w = s.k[2].max(1);
    let (x, y) = (gid % w, gid / w);
    gid < s.count() && s.edge[0] > (x << 4) as f32 && s.edge[1] > (y << 4) as f32
}

fn screen(r: &mut Rng, seed: u64) -> Screen {
    // (a row length and a row count; now and then one row, one column, or a count that ends mid-row)
    let width = match seed % 7 {
        0 => 1,
        1 => 1 + r.u(4),
        _ => 2 + r.u(180),
    };
    let rows = match seed % 5 {
        0 => 1,
        _ => 1 + r.u(70),
    };
    let mut count = width * rows;
    if r.chance(0.3) {
        count = count.saturating_sub(r.u(width)).max(1);
    }
    // (a count on a group's edge now and then)
    if seed % 11 == 3 {
        count = 1024 * (1 + r.u(3)) + [0, 1, 1023][r.u(3) as usize];
    }
    let rows = count.div_ceil(width);
    // The edges: past the last tile, on a tile's corner, inside a tile, and cutting columns or rows off.
    let edge = |r: &mut Rng, tiles: u32| -> f32 {
        let full = (tiles * 16) as f32;
        match r.u(6) {
            0 => full,
            1 => full - 15.5,
            2 => full - 16.0,
            3 => (r.u(tiles) * 16) as f32 + r.f(0.0, 16.0),
            4 => full + 100.0,
            _ => full - r.f(0.0, 15.0),
        }
    };
    let edge = [edge(r, width), edge(r, rows)];
    // The constants' flags: the level (bits 22, 23), its two rules (bits 7, 18), noise elsewhere.
    let mut k0 = (r.next() as u32) & !(1 << 7 | 1 << 18 | 3 << 22);
    k0 |= r.u(4) << 22 | r.u(2) << 7 | r.u(2) << 18;
    let words = (0..count)
        .map(|_| {
            let mut w = r.next() as u32;
            // (most tiles are to trace; the class bits come as they fall)
            if r.chance(0.8) {
                w |= 1;
            }
            if r.chance(0.2) {
                w &= 0xffff;
            }
            w
        })
        .collect();
    let mut s = Screen { k: [k0, count, width], edge, words };
    // A group whose first tile is cut off while another of its tiles is not never clears or sums
    // its group memory (thread 0 does both, and only when its own tile is live): what such a
    // group writes is whatever the memory held, on the console as here, and the translation's two
    // runs differ. Only a column cut does that (a later tile's row wraps to x = 0), and the title's
    // edge is the screen's, past every column: no columns are cut on such a screen.
    let undefined = |s: &Screen| (0..s.groups()).any(|g| !live(s, g << 10) && (g << 10..(g + 1) << 10).any(|t| live(s, t)));
    if undefined(&s) {
        s.edge[0] = (width * 16) as f32;
        assert!(!undefined(&s));
    }
    s
}

/// A screen whose tiles take every branch of the classes: each pattern of the tile's bits 0, 1,
/// 4, 5, 6, 10, 11 and 15, under constants `k0`.
fn every_branch(k0: u32) -> Screen {
    let words: Vec<u32> = (0..256u32)
        .flat_map(|p| {
            let bits = [0, 1, 4, 5, 6, 10, 11, 15];
            let w = bits.iter().enumerate().fold(0, |w, (i, b)| w | (p >> i & 1) << b);
            [w, w | 0xffff_0000 & !0x8000, w | 0x0000_7000 & !0xc00]
        })
        .collect();
    let count = words.len() as u32;
    Screen { k: [k0, count, 37], edge: [37.0 * 16.0, 1.0e6], words }
}

// -------------------------------------------------------------------------------------------
// A screen on the card.

struct Placed {
    lists: ID3D12Resource,
    shifts: ID3D12Resource,
    constants: ID3D12Resource,
    /// The tile list (table 0 +0x780), the groups' firsts and counts (table 1 +0x40).
    tiles: ID3D12Resource,
    firsts: ID3D12Resource,
    tiles_words: Vec<u32>,
    firsts_words: Vec<u32>,
    _inputs: Vec<ID3D12Resource>,
}

fn raw_srv(gpu: &Gpu, r: &ID3D12Resource, words: usize, slot: u32) {
    let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV { NumElements: words as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
        },
    };
    // SAFETY: a live buffer and a slot of the heap.
    unsafe { gpu.device.CreateShaderResourceView(r, Some(&d), gpu.slot(slot)) };
}

fn uav(gpu: &Gpu, r: &ID3D12Resource, words: usize, raw: bool, slot: u32) {
    let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT_R32_UINT },
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                NumElements: words as u32,
                Flags: if raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAG_NONE },
                ..Default::default()
            },
        },
    };
    // SAFETY: a live buffer and a slot of the heap.
    unsafe { gpu.device.CreateUnorderedAccessView(r, None, Some(&d), gpu.slot(slot)) };
}

/// Places `s`: the constants, the edges, the tile list (the tiles' words from element 2 count,
/// as the title has them; [`UNTOUCHED`] before and after), the classes' firsts, and the
/// groups' buffer holding `firsts` (the count program writes it; the write program reads it).
/// Its five views take the heap's slots from `slot`.
fn place(gpu: &mut Gpu, s: &Screen, firsts: &[u32], class_firsts: &[u32], slot: u32) -> Placed {
    let mut keep = Vec::new();
    let mut inputs = Vec::new();
    let mut lists = vec![NULL_SLOT; 2048];
    let mut put = |table: u32, at: u32, slot: u32| lists[((table + at / 32 * 4) / 4) as usize] = slot;
    gpu.begin();
    // SAFETY: null views at slots of the heap.
    unsafe {
        let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        gpu.device.CreateShaderResourceView(None, Some(&d), gpu.slot(0));
        gpu.device.CreateShaderResourceView(None, Some(&d), gpu.slot(NULL_SLOT));
    }
    // Table 1 +0x60: the constants (16 dwords; the programs read the first three).
    let mut k = vec![0x5a5a_5a5au32; 64];
    k[..3].copy_from_slice(&s.k);
    let constants = gpu.buffer(&k, false, &mut keep);
    raw_srv(gpu, &constants, k.len(), slot + 0);
    put(LIST_1, 0x60, slot + 0);
    // Table 1 +0x0: the edges, floats at bytes 68 and 72 (stride 288).
    let mut e = vec![0x5a5a_5a5au32; 72];
    e[17] = s.edge[0].to_bits();
    e[18] = s.edge[1].to_bits();
    let edges = gpu.buffer(&e, false, &mut keep);
    raw_srv(gpu, &edges, e.len(), slot + 1);
    put(LIST_1, 0x0, slot + 1);
    // Table 1 +0x20: the classes' firsts, dword 2 c (stride 8).
    let mut f = vec![0x5a5a_5a5au32; 64];
    for (c, &first) in class_firsts.iter().enumerate() {
        f[2 * c] = first;
    }
    let class_buf = gpu.buffer(&f, true, &mut keep);
    uav(gpu, &class_buf, f.len(), true, slot + 2);
    put(LIST_1, 0x20, slot + 2);
    // Table 1 +0x40: per group 25 dwords (stride 100).
    let firsts_words = firsts.to_vec();
    let firsts_buf = gpu.buffer(&firsts_words, true, &mut keep);
    uav(gpu, &firsts_buf, firsts_words.len(), true, slot + 3);
    put(LIST_1, 0x40, slot + 3);
    // Table 0 +0x780: the tile list, R32_UINT.
    let count = s.count() as usize;
    let mut tiles_words = vec![UNTOUCHED; 3 * count + 64];
    tiles_words[2 * count..3 * count].copy_from_slice(&s.words);
    let tiles = gpu.buffer(&tiles_words, true, &mut keep);
    uav(gpu, &tiles, tiles_words.len(), false, slot + 4);
    put(LIST_0, 0x780, slot + 4);
    let lists = gpu.buffer(&lists, false, &mut keep);
    let shifts = gpu.buffer(&vec![0u32; 1 << 21], false, &mut keep);
    gpu.submit();
    drop(keep);
    inputs.push(edges);
    inputs.push(class_buf);
    Placed { lists, shifts, constants, tiles, firsts: firsts_buf, tiles_words, firsts_words, _inputs: inputs }
}

/// Puts the two buffers the programs write back as the screen made them.
fn reset(gpu: &mut Gpu, p: &Placed) {
    let mut keep = Vec::new();
    gpu.begin();
    gpu.fill(&p.tiles, &p.tiles_words, &mut keep);
    gpu.fill(&p.firsts, &p.firsts_words, &mut keep);
    gpu.submit();
}

/// Records the program's binding and `times` dispatches of `groups` groups from group `first` (the
/// part of a dispatch the layer gives a program in its user data).
fn record(gpu: &Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, p: &Placed, first: u32, groups: u32, times: u32) {
    let mut user = vec![0u32; t.user_data_dwords() as usize];
    for u in &t.user_data {
        user[u.index as usize] = match u.root {
            RootType::Table if u.slot == 0 => LIST_0 * 8,
            RootType::Table if u.slot == 1 => LIST_1 * 8,
            // (the first group of this part of the dispatch)
            RootType::Other(260) => first,
            other => panic!("user data {u:?}: {other:?} not made by this test"),
        };
    }
    // SAFETY: live objects on an open list; the screen's resources outlive the submit.
    unsafe {
        let l = &gpu.list;
        l.SetDescriptorHeaps(&[Some(gpu.views.clone()), Some(gpu.samplers.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
        for (at, &slot) in (1..).zip(&t.root_srvs) {
            let va = if slot == emit::SLOT_TABLES {
                p.lists.GetGPUVirtualAddress()
            } else if slot == emit::SLOT_SHIFTS {
                p.shifts.GetGPUVirtualAddress()
            } else if let Some(d) = t.direct_constants.iter().find(|d| d.root_slot == slot) {
                assert_eq!((d.table_param, d.entry * 32), (1, 0x60), "constants not made by this test");
                p.constants.GetGPUVirtualAddress()
            } else {
                panic!("root SRV t{slot} not made by this test")
            };
            l.SetComputeRootShaderResourceView(at, va);
        }
        assert!(t.root_cbvs.is_empty() && t.root_uavs.is_empty(), "root CBVs or UAVs not made by this test");
        for i in 0..times {
            if i > 0 {
                let barrier = D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
                    },
                };
                l.ResourceBarrier(&[barrier]);
            }
            l.Dispatch(groups - first, 1, 1);
        }
    }
}

/// Runs the program on the placed screen; the tile list's and the groups' buffer's words.
fn run(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, p: &Placed, first: u32, groups: u32) -> [Vec<u32>; 2] {
    reset(gpu, p);
    gpu.begin();
    record(gpu, t, root, pso, p, first, groups, 1);
    gpu.submit();
    gpu.begin();
    let a = gpu.read_back(&p.tiles);
    let b = gpu.read_back(&p.firsts);
    gpu.submit();
    [words_of(&a, p.tiles_words.len()), words_of(&b, p.firsts_words.len())]
}

/// The card's time for one dispatch: the median of `rounds` lists of `times` dispatches each, in
/// milliseconds.
fn time(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, p: &Placed, groups: u32, times: u32, rounds: u32) -> f64 {
    // SAFETY: plain creation and queries; the readback is mapped after the GPU finished.
    unsafe {
        let mut heap: Option<ID3D12QueryHeap> = None;
        gpu.device
            .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
            .unwrap();
        let heap = heap.unwrap();
        let rb = gpu.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(256, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
        let freq = gpu.queue.GetTimestampFrequency().unwrap() as f64;
        let mut ms = Vec::new();
        for _ in 0..rounds {
            gpu.begin();
            gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            record(gpu, t, root, pso, p, 0, groups, times);
            gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &rb, 0);
            gpu.submit();
            let mut q = std::ptr::null_mut();
            rb.Map(0, None, Some(&mut q)).unwrap();
            let q = std::slice::from_raw_parts(q.cast::<u64>(), 2);
            ms.push((q[1] - q[0]) as f64 / freq * 1000.0 / f64::from(times));
            rb.Unmap(0, None);
        }
        ms.sort_by(f64::total_cmp);
        ms[ms.len() / 2]
    }
}

/// The lists' places for `s` as the title's pass between the two programs makes them from the
/// counts: per class its first element (the classes one after another), per group and class
/// the group's first within the class (25 dwords a group).
fn places(s: &Screen) -> (Vec<u32>, Vec<u32>) {
    let groups = s.groups() as usize;
    let mut counts = vec![[0u32; 25]; groups];
    for gid in 0..s.count() {
        if live(s, gid) {
            let m = classes(s.words[gid as usize], s.k[0]);
            for c in 0..25 {
                counts[(gid >> 10) as usize][c] += m >> c & 1;
            }
        }
    }
    let mut class_firsts = vec![0u32; 25];
    let mut firsts = vec![UNTOUCHED; groups * 25 + 64];
    let mut at = 0;
    for c in 0..25 {
        class_firsts[c] = at;
        let mut in_class = 0;
        for g in 0..groups {
            firsts[g * 25 + c] = in_class;
            in_class += counts[g][c];
        }
        at += in_class;
    }
    (firsts, class_firsts)
}

struct Program {
    name: &'static str,
    t: HostShader,
    root: ID3D12RootSignature,
    translated: ID3D12PipelineState,
    ours: ID3D12PipelineState,
    full_rate: ID3D12PipelineState,
}

fn differences(what: &str, a: &[u32], b: &[u32]) -> usize {
    let mut n = 0;
    for i in 0..a.len() {
        if a[i] != b[i] {
            n += 1;
            if n <= 6 {
                println!("  {what}: word {i}: translation {:#010x}, replacement {:#010x}", a[i], b[i]);
            }
        }
    }
    n
}

#[test]
#[ignore = "needs a D3D12 card with shader model 6.6 and the title's console containers (LARP_REPL_CORPUS)"]
fn sun_tile_class_replacements_write_what_the_translations_write() {
    let corpus = PathBuf::from(std::env::var_os("LARP_REPL_CORPUS").expect("LARP_REPL_CORPUS: the folder of console containers"));
    let dir = std::env::var_os("LARP_REPL_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace"), PathBuf::from);
    let mut gpu = Gpu::new();
    // Translate as the layer does on this card (`host.rs`): its wave size, its vendor,
    // and the heap's clamps (`descriptor::translate_as_host`).
    // SAFETY: plain queries.
    unsafe {
        let mut o1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        if gpu.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS1, (&raw mut o1).cast(), size_of_val(&o1) as u32).is_ok() {
            emit::set_host_max_wave(o1.WaveLaneCountMax);
        }
        let mut o4 = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        let native16 = gpu.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, (&raw mut o4).cast(), size_of_val(&o4) as u32).is_ok()
            && o4.Native16BitShaderOpsSupported.as_bool();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let vendor = factory
            .EnumAdapterByLuid::<windows::Win32::Graphics::Dxgi::IDXGIAdapter1>(gpu.device.GetAdapterLuid())
            .ok()
            .and_then(|a| a.GetDesc1().ok())
            .map_or(0, |d| d.VendorId);
        emit::set_host_nvidia(vendor == 0x10de);
        emit::set_host_amd(vendor == 0x1002);
        emit::set_host_native_16bit(native16);
    }
    larp_gpu::descriptor::translate_as_host(NULL_SLOT);
    let programs: Vec<Program> = [COUNT, WRITE]
        .into_iter()
        .map(|name| {
            let console = std::fs::read(corpus.join(format!("{name}.compute.cdxil"))).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(&blake3::hash(&console).to_hex()[..16], name);
            let t = emit::translate(&console).expect("the program translates");
            let read = |p: PathBuf| std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let ours = read(dir.join(format!("{name}.compute.dxil")));
            let full = read(dir.join("sun-full-rate").join(format!("{name}.compute.dxil")));
            println!("{name}: translation {} bytes, replacement {} bytes, full rate {} bytes", t.dxil.len(), ours.len(), full.len());
            println!("  user data {:?}; root SRVs {:?}; direct constants {:?}", t.user_data, t.root_srvs, t.direct_constants);
            let root = root_signature(&gpu, &t);
            let translated = pipeline(&gpu, &root, &t.dxil);
            let ours = pipeline(&gpu, &root, &ours);
            let full_rate = pipeline(&gpu, &root, &full);
            Program { name, t, root, translated, ours, full_rate }
        })
        .collect();

    let scenes: u64 = std::env::var("LARP_REPL_SCENES").ok().and_then(|s| s.parse().ok()).unwrap_or(64);
    let first: u64 = std::env::var("LARP_REPL_FIRST").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let mut screens: Vec<(String, Screen)> = Vec::new();
    // Every branch of the classes under each level and both of its rules.
    for level in 0..4u32 {
        for rules in 0..4u32 {
            let k0 = level << 22 | (rules & 1) << 7 | (rules >> 1) << 18;
            screens.push((format!("every branch, level {level}, rules {rules}"), every_branch(k0)));
        }
    }
    for seed in first..first + scenes {
        screens.push((format!("seed {seed}"), screen(&mut Rng(seed), seed)));
    }
    let mut bad = 0;
    let mut seen = [0u64; 32];
    let (mut tiles, mut cut, mut parts) = (0u64, 0u64, 0u64);
    for (label, s) in &screens {
        let mut diffs = 0;
        // (form, the screen the translation runs on)
        for (form, reference) in [("title's classes", None), ("full rate", Some(s.level_0()))] {
            let on = reference.as_ref().unwrap_or(s);
            let (firsts, class_firsts) = places(on);
            // The translation on `on`, the replacement on `s`: placed apart only for the constants.
            let placed_ref = place(&mut gpu, on, &firsts, &class_firsts, 16);
            let placed = place(&mut gpu, s, &firsts, &class_firsts, 32);
            for p in &programs {
                let ours = if reference.is_some() { &p.full_rate } else { &p.ours };
                let a = run(&mut gpu, &p.t, &p.root, &p.translated, &placed_ref, 0, on.groups());
                let b = run(&mut gpu, &p.t, &p.root, ours, &placed, 0, s.groups());
                let a2 = run(&mut gpu, &p.t, &p.root, &p.translated, &placed_ref, 0, on.groups());
                // The same from the second group on, as a part of a split dispatch runs.
                if s.groups() > 1 {
                    let c = run(&mut gpu, &p.t, &p.root, &p.translated, &placed_ref, 1, on.groups());
                    let d = run(&mut gpu, &p.t, &p.root, ours, &placed, 1, s.groups());
                    let n = differences("tile list, from group 1", &c[0], &d[0]) + differences("groups' buffer, from group 1", &c[1], &d[1]);
                    if n > 0 {
                        println!("{label}, {form}, {}: {n} words differ from group 1 on", p.name);
                    }
                    diffs += n;
                    parts += 1;
                }
                if a != a2 {
                    println!("{label}, {form}, {}: the translation's two runs differ", p.name);
                    diffs += 1;
                }
                let d = differences("tile list", &a[0], &b[0]) + differences("groups' buffer", &a[1], &b[1]);
                if d > 0 {
                    println!("{label}, {form}, {}: {d} words differ (count {}, row {}, edges {:?}, k0 {:#010x})", p.name, s.count(), s.k[2], s.edge, s.k[0]);
                }
                diffs += d;
                // What the program wrote at all (a program that writes nothing would pass).
                let wrote = if p.name == COUNT { a[1] != placed_ref.firsts_words } else { a[0] != placed_ref.tiles_words };
                if !wrote && (0..on.count()).any(|g| live(on, g) && on.words[g as usize] & 1 == 1) && p.name == WRITE {
                    println!("{label}, {form}, {}: the translation wrote nothing", p.name);
                    diffs += 1;
                }
            }
        }
        for gid in 0..s.count() {
            tiles += 1;
            if live(s, gid) {
                let m = classes(s.words[gid as usize], s.k[0]);
                for (c, n) in seen.iter_mut().enumerate() {
                    *n += u64::from(m >> c & 1);
                }
            } else {
                cut += 1;
            }
        }
        if diffs > 0 {
            bad += 1;
        }
    }
    println!("{} screens, {tiles} tiles ({cut} cut off by an edge), {parts} runs from the second group on; tiles per class: {seen:?}", screens.len());
    assert_eq!(bad, 0, "{bad} of {} screens differ", screens.len());

    if std::env::var_os("LARP_REPL_TIME").is_some() {
        for (w, h) in [(107u32, 60u32), (160, 90)] {
            let mut r = Rng(first);
            let mut s = screen(&mut r, 2);
            let count = w * h;
            s.k = [2 << 22 | 1 << 7 | 1 << 18, count, w];
            s.edge = [(w * 16) as f32, (h * 16) as f32];
            s.words = (0..count).map(|_| r.next() as u32 | 1).collect();
            let (firsts, class_firsts) = places(&s);
            let placed = place(&mut gpu, &s, &firsts, &class_firsts, 16);
            let mut total = [0.0f64; 3];
            for p in &programs {
                let mut ms = [0.0f64; 3];
                for (k, pso) in [&p.translated, &p.ours, &p.full_rate].into_iter().enumerate() {
                    reset(&mut gpu, &placed);
                    let _ = time(&mut gpu, &p.t, &p.root, pso, &placed, s.groups(), 8, 2);
                    ms[k] = time(&mut gpu, &p.t, &p.root, pso, &placed, s.groups(), 50, 9);
                    total[k] += ms[k];
                }
                println!("{w} x {h} tiles, {}: translation {:.4} ms, replacement {:.4} ms, full rate {:.4} ms a dispatch", p.name, ms[0], ms[1], ms[2]);
            }
            println!("{w} x {h} tiles, both: translation {:.4} ms, replacement {:.4} ms, full rate {:.4} ms", total[0], total[1], total[2]);
        }
    }
}
