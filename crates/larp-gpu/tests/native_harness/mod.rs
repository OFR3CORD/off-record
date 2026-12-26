//! What the tests of hand-written replacements share: the card, the translation's binding as
//! the host builds it, scenes of views by (table, byte offset), runs and timings. Taken from
//! `tiled_cascades_replacement.rs` (the card and binding code), with textures of more formats,
//! outputs of any size, dispatches in three dimensions and the replacements compiled by the
//! test itself with the build's dxc flags (`apps/larp/build.rs`).
//!
//! A test that uses it: `mod native_harness;` and `use native_harness::*;`.
#![allow(
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::missing_panics_doc,
    dead_code
)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use larp_shader::RootType;
use larp_shader::emit::{self, HostShader};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
use windows::core::Interface;

/// A captured pass of the game placed on the card (the replay capture's folders).
pub mod capture;
/// The checker's records (`tests/ncheck/mod.rs`): every run through [`run_form`], [`run`] and
/// [`time_forms`] is counted there, whatever the test asserts itself.
#[path = "../ncheck/mod.rs"]
pub mod ncheck;

/// The view heap: as the host's, 1,000,000 views ending in the null slot.
pub const HEAP: u32 = 1_000_000;
pub const NULL_SLOT: u32 = HEAP - 1;
/// Byte offsets of the two tables' lists in the lists' buffer (`t252`).
pub const LIST_0: u32 = 0;
pub const LIST_1: u32 = 4096;

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn u(&mut self, n: u32) -> u32 {
        (self.next() % u64::from(n.max(1))) as u32
    }
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn f(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fmt {
    Rgba32F,
    Rg32F,
    R32F,
    Rgba32U,
    R32U,
    /// Four half floats a texel: two words a texel in `Tex::words`.
    Rgba16F,
}

impl Fmt {
    pub fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Fmt::Rgba32F => DXGI_FORMAT_R32G32B32A32_FLOAT,
            Fmt::Rg32F => DXGI_FORMAT_R32G32_FLOAT,
            Fmt::R32F => DXGI_FORMAT_R32_FLOAT,
            Fmt::Rgba32U => DXGI_FORMAT_R32G32B32A32_UINT,
            Fmt::R32U => DXGI_FORMAT_R32_UINT,
            Fmt::Rgba16F => DXGI_FORMAT_R16G16B16A16_FLOAT,
        }
    }
    /// The words of a texel in `Tex::words`.
    pub fn channels(self) -> usize {
        match self {
            Fmt::Rgba32F | Fmt::Rgba32U => 4,
            Fmt::Rg32F | Fmt::Rgba16F => 2,
            Fmt::R32F | Fmt::R32U => 1,
        }
    }
}

/// The half float nearest to `v` (ties to even), as bits.
pub fn half(v: f32) -> u32 {
    let b = v.to_bits();
    let sign = (b >> 16) & 0x8000;
    let e = ((b >> 23) & 0xff) as i32;
    let m = b & 0x007f_ffff;
    if e == 255 {
        return sign | 0x7c00 | u32::from(m != 0) << 9;
    }
    let e = e - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = m | 0x0080_0000;
        let shift = (14 - e) as u32;
        let h = m >> shift;
        let rest = m & ((1 << shift) - 1);
        let half = 1 << (shift - 1);
        return sign | (h + u32::from(rest > half || (rest == half && h & 1 == 1)));
    }
    let h = (e as u32) << 10 | m >> 13;
    let rest = m & 0x1fff;
    sign | (h + u32::from(rest > 0x1000 || (rest == 0x1000 && h & 1 == 1)))
}

/// A texture: `words` per subresource (mip-major within each layer).
pub struct Tex {
    pub fmt: Fmt,
    pub w: u32,
    pub h: u32,
    pub layers: u32,
    pub array: bool,
    pub mips: u32,
    pub words: Vec<Vec<u32>>,
}

impl Tex {
    /// A texture whose texel (x, y) of mip m, word c is `f(m, x, y, c)`.
    pub fn make(fmt: Fmt, w: u32, h: u32, mips: u32, mut f: impl FnMut(u32, u32, u32, usize) -> u32) -> Tex {
        let mut words = Vec::new();
        for m in 0..mips {
            let (mw, mh) = ((w >> m).max(1), (h >> m).max(1));
            let mut v = Vec::with_capacity((mw * mh) as usize * fmt.channels());
            for y in 0..mh {
                for x in 0..mw {
                    for c in 0..fmt.channels() {
                        v.push(f(m, x, y, c));
                    }
                }
            }
            words.push(v);
        }
        Tex { fmt, w, h, layers: 1, array: false, mips, words }
    }
    /// A one-level texture of colours `f(x, y)` (the float bits of four channels), as `fmt`:
    /// `Rgba32F` keeps the bits, `Rgba16F` takes the nearest halves.
    pub fn colours(fmt: Fmt, w: u32, h: u32, mut f: impl FnMut(u32, u32) -> [u32; 4]) -> Tex {
        let mut v = Vec::with_capacity((w * h) as usize * fmt.channels());
        for y in 0..h {
            for x in 0..w {
                let c = f(x, y);
                match fmt {
                    Fmt::Rgba32F => v.extend_from_slice(&c),
                    Fmt::Rgba16F => {
                        let h = c.map(|b| half(f32::from_bits(b)));
                        v.push(h[0] | h[1] << 16);
                        v.push(h[2] | h[3] << 16);
                    }
                    other => panic!("colours as {other:?}"),
                }
            }
        }
        Tex { fmt, w, h, layers: 1, array: false, mips: 1, words: vec![v] }
    }
    /// A one-level texture of `fmt` with every word `word`.
    pub fn filled(fmt: Fmt, w: u32, h: u32, word: u32) -> Tex {
        Tex::make(fmt, w, h, 1, |_, _, _, _| word)
    }
}

pub enum View {
    Tex(Tex),
    /// A typed buffer read through a float view (`Buffer<float4>`), as the translation does.
    Typed(Vec<u32>),
    /// Bytes: a raw view, or a constant view's constants (a raw view too: the dword in
    /// the list has no top bit).
    Raw(Vec<u32>),
    /// A typed buffer read and written through a float view.
    RwTyped(Vec<u32>),
    /// A typed buffer of another format (its DXGI number, and its dwords an element).
    TypedOf(u32, u32, Vec<u32>),
    /// The same read and written.
    RwTypedOf(u32, u32, Vec<u32>),
    /// Bytes read and written through a raw view (`RWByteAddressBuffer` in the program).
    RwRaw(Vec<u32>),
    /// An output target, as it is before each run.
    RwTex(Tex),
    /// A 3-D output target (`RWTexture3D` in the program), as it is before each run: a volume of
    /// one level from bytes (`volumes.rs`), of a format of whole words a texel. Read back as its
    /// slices one after another, each its rows packed.
    RwVolume(volumes::RawTex),
    /// A texture of any format, a volume or an array, from bytes (`volumes.rs`).
    Volume(volumes::RawTex),
    /// Six layers seen as a cube (`TextureCube` in the program).
    Cube(volumes::RawTex),
    /// A 1-D texture (`Texture1D` in the program), from bytes (`volumes.rs`).
    Line(volumes::Line),
    /// A table's constant view placed in the title's heap, as the title's are: the list's
    /// dword has the top bit and the constants' place in the heap view, 16 bytes a unit.
    InHeap(Vec<u32>),
    /// Bytes whose raw view begins `.1` bytes (0, 4, 8 or 12) before them, as the host's view of
    /// a console view that does not begin on 16 bytes: the slot's dword in `t253` says so.
    Shifted(Vec<u32>, u32),
}

impl View {
    /// Whether the program writes the view (and a run reads it back).
    pub fn is_output(&self) -> bool {
        matches!(self, View::RwTyped(_) | View::RwTypedOf(..) | View::RwRaw(_) | View::RwTex(_) | View::RwVolume(_))
    }
}

pub mod captured;
pub mod volumes;

pub struct Scene {
    /// (table, byte offset of the descriptor in the table), view.
    pub entries: Vec<((u8, u32), View)>,
    /// The dispatch's groups.
    pub groups: [u32; 3],
    /// The title's root constants, by dword.
    pub root_constants: Vec<u32>,
}

/// Little-endian constants by byte offset.
pub struct Words(pub Vec<u32>);

impl Words {
    pub fn random(r: &mut Rng, bytes: u32, lo: f32, hi: f32) -> Words {
        Words((0..bytes / 4).map(|_| r.f(lo, hi).to_bits()).collect())
    }
    pub fn f(&mut self, at: u32, v: f32) -> &mut Self {
        self.0[(at / 4) as usize] = v.to_bits();
        self
    }
    pub fn u(&mut self, at: u32, v: u32) -> &mut Self {
        self.0[(at / 4) as usize] = v;
        self
    }
}

// -------------------------------------------------------------------------------------------
// The card.

pub struct Gpu {
    pub device: ID3D12Device,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    done: u64,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    view_size: u32,
    /// A copy lies on the open list with no barrier behind it ([`Gpu::copied`]): no dispatch may
    /// follow in that list ([`record_with`] refuses). On the 4080 a copy into an output could
    /// land after a fast program's stores (the checker's race of 12-23).
    open_copy: Cell<bool>,
}

pub fn heap_props(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }
}

pub fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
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

/// Whether the tests run on the software device (`LARP_TEST_WARP=1`), not on the card.
pub fn on_warp() -> bool {
    std::env::var("LARP_TEST_WARP").is_ok_and(|v| v == "1")
}

impl Gpu {
    /// The default adapter, or the software device with `LARP_TEST_WARP=1`.
    pub fn new() -> Gpu {
        // SAFETY: plain object creation on the adapter.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            if on_warp() {
                let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
                let warp: windows::Win32::Graphics::Dxgi::IDXGIAdapter = factory.EnumWarpAdapter().expect("the software device");
                D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12CreateDevice on the software device");
                println!("on the software device");
            } else {
                D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12CreateDevice");
            }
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
            Gpu { device, queue, alloc, list, fence, done: 0, views, samplers, view_size, open_copy: Cell::new(false) }
        }
    }

    pub fn begin(&self) {
        // SAFETY: the allocator's lists have run (`submit` waits).
        unsafe {
            self.alloc.Reset().unwrap();
            self.list.Reset(&self.alloc, None).unwrap();
        }
    }

    pub fn submit(&mut self) {
        // SAFETY: a recorded list; waits for it before returning.
        unsafe {
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast::<ID3D12CommandList>().unwrap())]);
            // (waited for below: whatever the list copied is there before the next list runs)
            self.open_copy.set(false);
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

    /// A copy was recorded on the open list: say so after every `Copy*` into a resource a
    /// program reads or writes, then [`Gpu::settle`] it or call [`Gpu::settled`] behind a
    /// barrier of the caller's own.
    pub fn copied(&self) {
        self.open_copy.set(true);
    }

    /// The copy into `r` (a buffer or a texture made for simultaneous access, in the common
    /// state before the copy) is closed with a transition barrier back to the common state, so
    /// that nothing later in the list runs beside it.
    pub fn settle(&self, r: &ID3D12Resource) {
        // SAFETY: a live resource on an open list; the borrowed pointer is not released.
        unsafe {
            let barrier = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(r),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COPY_DEST,
                        StateAfter: D3D12_RESOURCE_STATE_COMMON,
                    }),
                },
            };
            self.list.ResourceBarrier(&[barrier]);
        }
        self.open_copy.set(false);
    }

    /// The caller put a transition barrier of its own behind its copies.
    pub fn settled(&self) {
        self.open_copy.set(false);
    }

    pub fn slot(&self, i: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: a live heap.
        let start = unsafe { self.views.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + i as usize * self.view_size as usize }
    }

    pub fn resource(&self, kind: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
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
    pub fn buffer(&self, words: &[u32], uav: bool, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        // A buffer that is only read may be a table's constant view bound as a root constant
        // buffer (`LARP_ROOT_CONSTANTS=1`): the card may then read whole 256-byte rows up to the
        // 65536 bytes a constant view can have, so it gets that room (zeros, as the host's copy
        // has past the view). Views of it keep the words' own size.
        let bytes = if uav { (words.len() as u64 * 4).max(256) } else { (words.len() as u64 * 4).max(1 << 16).next_multiple_of(256) };
        let flags = if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE };
        let b = self.resource(D3D12_HEAP_TYPE_DEFAULT, &buffer_desc(bytes, flags), D3D12_RESOURCE_STATE_COMMON);
        self.fill(&b, words, keep);
        b
    }

    pub fn fill(&self, b: &ID3D12Resource, words: &[u32], keep: &mut Vec<ID3D12Resource>) {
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
        self.copied();
        self.settle(b);
        keep.push(up);
    }

    pub fn texture(&self, t: &Tex, uav: bool, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
        let mut flags = D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;
        if uav {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(t.w),
            Height: t.h,
            DepthOrArraySize: t.layers as u16,
            MipLevels: t.mips as u16,
            Format: t.fmt.dxgi(),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
            ..Default::default()
        };
        let tex = self.resource(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON);
        self.fill_texture(&tex, t, keep);
        tex
    }

    pub fn fill_texture(&self, tex: &ID3D12Resource, t: &Tex, keep: &mut Vec<ID3D12Resource>) {
        let n = t.words.len() as u32;
        let mut prints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n as usize];
        let mut rows = vec![0u32; n as usize];
        let mut total = 0u64;
        // SAFETY: a live texture; outputs sized for its subresources; an open list.
        unsafe {
            let desc = tex.GetDesc();
            self.device.GetCopyableFootprints(&desc, 0, n, 0, Some(prints.as_mut_ptr()), Some(rows.as_mut_ptr()), None, Some(&mut total));
            let up = self.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            up.Map(0, None, Some(&mut p)).unwrap();
            let p = p.cast::<u8>();
            for (s, words) in t.words.iter().enumerate() {
                let f = prints[s];
                let row = (f.Footprint.Width as usize) * t.fmt.channels() * 4;
                for y in 0..rows[s] as usize {
                    std::ptr::copy_nonoverlapping(
                        words.as_ptr().cast::<u8>().add(y * row),
                        p.add(f.Offset as usize + y * f.Footprint.RowPitch as usize),
                        row,
                    );
                }
            }
            up.Unmap(0, None);
            for s in 0..n {
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(tex),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&up),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: prints[s as usize] },
                };
                self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
            self.copied();
            self.settle(tex);
            keep.push(up);
        }
    }

    /// Copies a buffer or one-level texture back (a volume with all its slices); returns the
    /// readback buffer and, for a texture, its footprint.
    pub fn read_back(&self, r: &ID3D12Resource) -> (ID3D12Resource, Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>) {
        // SAFETY: a live resource; an open list.
        unsafe {
            let desc = r.GetDesc();
            if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
                let rb = self.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(desc.Width, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
                self.list.CopyBufferRegion(&rb, 0, r, 0, desc.Width);
                return (rb, None);
            }
            let mut f = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut total = 0;
            self.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut f), None, None, Some(&mut total));
            let rb = self.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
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
            self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            (rb, Some(f))
        }
    }
}

/// The words read back: a buffer's, or a texture's rows packed (a volume's, slice after slice).
pub fn words_of(rb: &ID3D12Resource, f: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, row_words: usize) -> Vec<u32> {
    // SAFETY: a readback buffer the GPU finished writing.
    unsafe {
        let mut p = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut p)).unwrap();
        let p = p.cast::<u8>();
        let out = match f {
            None => {
                let n = rb.GetDesc().Width as usize / 4;
                std::slice::from_raw_parts(p.cast::<u32>(), n).to_vec()
            }
            Some(f) => {
                // (A volume's slices follow one another, each of the footprint's rows; a 2-D
                // texture is one slice.)
                let mut v = Vec::new();
                for z in 0..f.Footprint.Depth as usize {
                    for y in 0..f.Footprint.Height as usize {
                        let row = p.add(f.Offset as usize + (z * f.Footprint.Height as usize + y) * f.Footprint.RowPitch as usize).cast::<u32>();
                        v.extend_from_slice(std::slice::from_raw_parts(row, row_words));
                    }
                }
                v
            }
        };
        rb.Unmap(0, None);
        out
    }
}

// -------------------------------------------------------------------------------------------
// The program's binding: the translation's interface, as the host builds it.
pub fn root_signature(gpu: &Gpu, t: &HostShader) -> ID3D12RootSignature {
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

pub fn pipeline(gpu: &Gpu, root: &ID3D12RootSignature, code: &[u8]) -> ID3D12PipelineState {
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


pub struct Placed {
    pub lists: ID3D12Resource,
    /// The lists without the entries of the constant views a direct form reads through root
    /// SRVs of its own (`place_hiding`): what such a form is given, so that a read of one of
    /// them through the lists finds no view.
    pub lists_direct: ID3D12Resource,
    pub shifts: ID3D12Resource,
    /// (table, byte offset) to the raw buffer of a constant view, for the root SRVs of
    /// constants (`HostShader::direct_constants`).
    pub raw: Vec<((u8, u32), ID3D12Resource)>,
    /// The views the program writes, in the scene's order.
    pub outputs: Vec<((u8, u32), ID3D12Resource)>,
    pub _inputs: Vec<ID3D12Resource>,
}

pub fn srv_tex(gpu: &Gpu, r: &ID3D12Resource, t: &Tex, slot: u32) {
    let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: t.fmt.dxgi(),
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    };
    if t.array {
        d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
        d.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MipLevels: t.mips, ArraySize: t.layers, ..Default::default() };
    } else {
        d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
        d.Anonymous.Texture2D = D3D12_TEX2D_SRV { MipLevels: t.mips, ..Default::default() };
    }
    // SAFETY: a live resource and a slot of the heap.
    unsafe { gpu.device.CreateShaderResourceView(r, Some(&d), gpu.slot(slot)) };
}

/// Places the scene's views in the heap from slot 16 on, and the tables' lists.
pub fn place(gpu: &mut Gpu, s: &Scene) -> Placed {
    place_hiding(gpu, s, &[])
}

/// [`place`], with the views at `hidden` ((table, byte offset): [`hidden_views`]) left out of the
/// lists the direct forms get.
pub fn place_hiding(gpu: &mut Gpu, s: &Scene, hidden: &[(u8, u32)]) -> Placed {
    let mut keep = Vec::new();
    let mut inputs = Vec::new();
    let mut raw = Vec::new();
    let mut outputs = Vec::new();
    let mut lists = vec![NULL_SLOT; 4096];
    let mut heap_view = vec![0x7fc0_beefu32; 1024];
    let mut shifts = vec![0u32; 1 << 21];
    gpu.begin();
    // Null views at slot 0 and the null slot.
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
    for (i, ((table, at), view)) in s.entries.iter().enumerate() {
        let slot = 16 + i as u32;
        let list = if *table == 0 { LIST_0 } else { LIST_1 };
        lists[((list + at / 32 * 4) / 4) as usize] = slot;
        match view {
            View::Tex(t) => {
                let r = gpu.texture(t, false, &mut keep);
                srv_tex(gpu, &r, t, slot);
                inputs.push(r);
            }
            View::Typed(words) => {
                let r = gpu.buffer(words, false, &mut keep);
                let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_FLOAT,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: words.len() as u32, ..Default::default() },
                    },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(slot)) };
                inputs.push(r);
            }
            View::Raw(words) => {
                let r = gpu.buffer(words, false, &mut keep);
                let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: words.len() as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
                    },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(slot)) };
                raw.push(((*table, *at), r));
            }
            View::Volume(t) => {
                let r = volumes::texture(gpu, t, &mut keep);
                volumes::srv(gpu, &r, t, slot);
                inputs.push(r);
            }
            View::Cube(t) => {
                let r = volumes::texture(gpu, t, &mut keep);
                volumes::cube_srv(gpu, &r, t, slot);
                inputs.push(r);
            }
            View::Line(t) => {
                let r = volumes::line_texture(gpu, t, &mut keep);
                volumes::line_srv(gpu, &r, t, slot);
                inputs.push(r);
            }
            View::RwVolume(t) => {
                let r = volumes::rw_volume(gpu, t, &mut keep);
                volumes::uav(gpu, &r, t, slot);
                outputs.push(((*table, *at), r));
            }
            View::InHeap(words) => {
                // In the heap view from byte 4096 on, each on 16 bytes; and a buffer of its
                // own for a root SRV of constants.
                let first = heap_view.len() as u32 * 4;
                lists[((list + at / 32 * 4) / 4) as usize] = 0x8000_0000 | first >> 4;
                heap_view.extend_from_slice(words);
                heap_view.resize(heap_view.len().next_multiple_of(4) + 16, 0x7fc0_beef);
                raw.push(((*table, *at), gpu.buffer(words, false, &mut keep)));
            }
            View::Shifted(words, shift) => {
                let mut early = vec![0x7fc0_beefu32; (*shift / 4) as usize];
                early.extend_from_slice(words);
                let r = gpu.buffer(&early, false, &mut keep);
                let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: early.len() as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
                    },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(slot)) };
                shifts[slot as usize] = *shift;
                inputs.push(r);
            }
            View::TypedOf(format, dwords, words) => {
                let r = gpu.buffer(words, false, &mut keep);
                let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT(*format as i32),
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: words.len() as u32 / dwords, ..Default::default() },
                    },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(slot)) };
                inputs.push(r);
            }
            View::RwTyped(words) | View::RwTypedOf(_, _, words) | View::RwRaw(words) => {
                let r = gpu.buffer(words, true, &mut keep);
                let (format, elements, flags) = match view {
                    View::RwTypedOf(format, dwords, _) => (DXGI_FORMAT(*format as i32), words.len() as u32 / dwords, D3D12_BUFFER_UAV_FLAG_NONE),
                    View::RwRaw(_) => (DXGI_FORMAT_R32_TYPELESS, words.len() as u32, D3D12_BUFFER_UAV_FLAG_RAW),
                    _ => (DXGI_FORMAT_R32_FLOAT, words.len() as u32, D3D12_BUFFER_UAV_FLAG_NONE),
                };
                let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: elements, Flags: flags, ..Default::default() } },
                };
                // SAFETY: a live buffer and a slot.
                unsafe { gpu.device.CreateUnorderedAccessView(&r, None, Some(&d), gpu.slot(slot)) };
                outputs.push(((*table, *at), r));
            }
            View::RwTex(t) => {
                let r = gpu.texture(t, true, &mut keep);
                let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: t.fmt.dxgi(),
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                // SAFETY: a live texture and a slot.
                unsafe { gpu.device.CreateUnorderedAccessView(&r, None, Some(&d), gpu.slot(slot)) };
                outputs.push(((*table, *at), r));
            }
        }
    }
    let mut without = lists.clone();
    for (table, at) in hidden {
        let list = if *table == 0 { LIST_0 } else { LIST_1 };
        without[((list + at / 32 * 4) / 4) as usize] = NULL_SLOT;
    }
    let lists_direct = gpu.buffer(&without, false, &mut keep);
    if heap_view.len() > 1024 {
        let r = gpu.buffer(&heap_view, false, &mut keep);
        let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { NumElements: heap_view.len() as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
            },
        };
        // SAFETY: a live buffer and the heap view's slot (the translation was made for this heap).
        unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(emit::heap_view_slot())) };
        inputs.push(r);
    }
    let lists = gpu.buffer(&lists, false, &mut keep);
    let shifts = gpu.buffer(&shifts, false, &mut keep);
    gpu.submit();
    drop(keep);
    Placed { lists, lists_direct, shifts, raw, outputs, _inputs: inputs }
}

/// Puts the outputs back as the scene made them.
pub fn reset_outputs(gpu: &mut Gpu, s: &Scene, p: &Placed) {
    let mut keep = Vec::new();
    gpu.begin();
    for ((_, view), (_, r)) in s.entries.iter().filter(|(_, v)| v.is_output()).zip(&p.outputs) {
        match view {
            View::RwTyped(words) | View::RwTypedOf(_, _, words) | View::RwRaw(words) => gpu.fill(r, words, &mut keep),
            View::RwTex(t) => gpu.fill_texture(r, t, &mut keep),
            View::RwVolume(t) => volumes::fill(gpu, r, t, &mut keep),
            _ => unreachable!(),
        }
    }
    gpu.submit();
}

/// The words a row of output `view` holds.
fn row_words(view: &View) -> usize {
    match view {
        View::RwTex(t) => t.w as usize * t.fmt.channels(),
        View::RwVolume(t) => t.subs[0].row_pitch / 4,
        _ => 0,
    }
}

/// Runs `pso` with the translation's binding on the placed scene; the outputs' words.
pub fn run(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed) -> Vec<Vec<u32>> {
    reset_outputs(gpu, s, p);
    gpu.begin();
    record(gpu, t, root, pso, s, p, 1);
    gpu.submit();
    gpu.begin();
    let backs: Vec<_> = p.outputs.iter().map(|(_, r)| gpu.read_back(r)).collect();
    gpu.submit();
    let views = s.entries.iter().filter(|(_, v)| v.is_output());
    let out: Vec<Vec<u32>> = backs.iter().zip(views).map(|((rb, f), (_, v))| words_of(rb, *f, row_words(v))).collect();
    // For the checker: a run on the translation's own interface is the reference, one on the
    // interface through the lists a native form (which one, this entry cannot tell).
    if let Some((hash, lists)) = program_of(t) {
        if lists {
            ncheck::candidate(&hash, "compute", "native", &out);
        } else {
            ncheck::reference(&hash, "compute", "translation", &case_name(s), Some(&before(s)), &out);
        }
    }
    out
}

/// What a scene's outputs hold before a run, in the outputs' order.
pub fn before(s: &Scene) -> Vec<Vec<u32>> {
    s.entries
        .iter()
        .filter_map(|(_, v)| match v {
            View::RwTyped(words) | View::RwTypedOf(_, _, words) | View::RwRaw(words) => Some(words.clone()),
            View::RwTex(t) => Some(t.words[0].clone()),
            View::RwVolume(t) => Some(t.subs[0].bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()),
            _ => None,
        })
        .collect()
}

/// A scene's name for the checker's lines: its dispatch and its outputs' sizes.
pub fn case_name(s: &Scene) -> String {
    let sizes: Vec<String> = s
        .entries
        .iter()
        .filter_map(|(_, v)| match v {
            View::RwTyped(words) | View::RwTypedOf(_, _, words) | View::RwRaw(words) => Some(format!("{}w", words.len())),
            View::RwTex(t) => Some(format!("{}x{}", t.w, t.h)),
            View::RwVolume(t) => Some(format!("volume {}b", t.subs[0].bytes.len())),
            _ => None,
        })
        .collect();
    format!("groups {}x{}x{} outputs {}", s.groups[0], s.groups[1], s.groups[2], sizes.join(","))
}

thread_local! {
    /// The translations made on this thread, by their code: the console program's hash, and
    /// whether it is the translation through the lists (the interface of a native form).
    static TRANSLATIONS: RefCell<HashMap<(usize, u64), (String, bool)>> = RefCell::new(HashMap::new());
    /// The translation's form of each program, as [`run_form`] ran it last (for the rig's own timing).
    static REFERENCES: RefCell<HashMap<String, Form>> = RefCell::new(HashMap::new());
    /// The largest dispatch (in groups) the rig timed by itself, by program and form, and how often.
    static AUTOTIMED: RefCell<HashMap<(String, String), (u64, u32)>> = RefCell::new(HashMap::new());
}

fn code_print(dxil: &[u8]) -> (usize, u64) {
    (dxil.len(), dxil.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)))
}

fn remember(console: &[u8], t: &HostShader, lists: bool) {
    let hash = blake3::hash(console).to_hex()[..16].to_owned();
    if !lists {
        ncheck::made(&hash, "compute", t.root_cbvs.len(), t.root_srvs.len(), t.direct_constants.len());
    }
    TRANSLATIONS.with_borrow_mut(|m| m.insert(code_print(&t.dxil), (hash, lists)));
}

/// The console program whose translation `t` is (or whose interface: a native form's host has
/// the code of the translation through the lists), and whether through the lists.
pub fn program_of(t: &HostShader) -> Option<(String, bool)> {
    TRANSLATIONS.with_borrow(|m| m.get(&code_print(&t.dxil)).cloned())
}

/// Names the program of an interface the harness did not translate itself (the self-test's
/// hand-made one; a test that translates on its own), so that its runs are counted.
pub fn name_program(hash: &str, t: &HostShader, lists: bool) {
    TRANSLATIONS.with_borrow_mut(|m| m.insert(code_print(&t.dxil), (hash.to_owned(), lists)));
}

/// The translation of `console` as the layer makes it on this card (`host.rs`): its wave size,
/// its vendor, and the heap's clamps (`descriptor::translate_as_host`).
pub fn translate_as_card(gpu: &Gpu, console: &[u8]) -> HostShader {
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
    let t = emit::translate(console).expect("the program translates");
    remember(console, &t, false);
    t
}

/// The console container `<hash>.compute.cdxil` of `LARP_REPL_CORPUS`, checked against its name.
pub fn console_program(hash: &str) -> Vec<u8> {
    let corpus = PathBuf::from(std::env::var_os("LARP_REPL_CORPUS").expect("LARP_REPL_CORPUS: the folder of console containers"));
    let console = std::fs::read(corpus.join(format!("{hash}.compute.cdxil"))).unwrap_or_else(|e| panic!("{hash}: {e}"));
    assert_eq!(&blake3::hash(&console).to_hex()[..16], hash);
    console
}

/// `shaders/replace/<file>` compiled as the build compiles a replacement for the heap of
/// 1,000,000 views (`apps/larp/build.rs`: cs_6_6, -HV 2021, -enable-16bit-types, -O3, stripped),
/// with `defines`, by the dxc `DXC` names (else `dxc` on the path).
pub fn compile(file: &str, defines: &[&str]) -> Vec<u8> {
    compile_at(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace"), file, defines)
}

/// [`compile`] of `dir/<file>`, with `shaders/replace` for its includes.
pub fn compile_at(dir: &Path, file: &str, defines: &[&str]) -> Vec<u8> {
    let out_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native-harness");
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join(format!("{}.{}.dxil", file, defines.join(".").replace('=', "-")));
    let mut command = std::process::Command::new(std::env::var_os("DXC").unwrap_or_else(|| "dxc".into()));
    command.args(["-nologo", "-T", "cs_6_6", "-E", "main", "-HV", "2021", "-enable-16bit-types", "-O3", "-Qstrip_reflect", "-Qstrip_debug"]);
    command.arg(format!("-DLARP_VIEW_HEAP_SIZE={HEAP}u"));
    command.arg("-I").arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace"));
    for d in defines {
        command.arg(format!("-D{d}"));
    }
    let run = command.arg(dir.join(file)).arg("-Fo").arg(&out).output().expect("dxc starts (name it in DXC)");
    assert!(run.status.success(), "{file} {defines:?}:\n{}", String::from_utf8_lossy(&run.stderr));
    std::fs::read(&out).unwrap()
}

/// How many words differ, the first few printed.
pub fn differences(what: &str, a: &[u32], b: &[u32]) -> usize {
    assert_eq!(a.len(), b.len(), "{what}: sizes");
    let mut n = 0;
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if x != y {
            if n < 8 {
                println!("  {what}: word {i}: translation {x:#010x} ({:e}), replacement {y:#010x} ({:e})", f32::from_bits(*x), f32::from_bits(*y));
            }
            n += 1;
        }
    }
    n
}

pub fn record(gpu: &Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, times: u32) {
    record_with(gpu, t, root, pso, s, p, times, &p.lists);
}

/// [`record`] with `lists` as the tables' lists.
pub fn record_with(
    gpu: &Gpu,
    t: &HostShader,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    s: &Scene,
    p: &Placed,
    times: u32,
    lists: &ID3D12Resource,
) {
    let mut user = vec![0u32; t.user_data_dwords() as usize];
    for u in &t.user_data {
        user[u.index as usize] = match u.root {
            RootType::Table if u.slot == 0 => LIST_0 * 8,
            RootType::Table if u.slot == 1 => LIST_1 * 8,
            RootType::Other(260) => 0,
            RootType::ResourceHeap => 0,
            RootType::Constants => s.root_constants[u.dword as usize],
            other => panic!("user data {u:?}: {other:?} not made by this test"),
        };
    }
    // SAFETY: live objects on an open list; the scene's resources outlive the submit.
    unsafe {
        let l = &gpu.list;
        l.SetDescriptorHeaps(&[Some(gpu.views.clone()), Some(gpu.samplers.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
        for (at, &slot) in (1..).zip(&t.root_srvs) {
            let va = if slot == emit::SLOT_TABLES {
                lists.GetGPUVirtualAddress()
            } else if slot == emit::SLOT_SHIFTS {
                p.shifts.GetGPUVirtualAddress()
            } else if let Some(d) = t.direct_constants.iter().find(|d| d.root_slot == slot) {
                let key = (d.table_param, d.entry * 32);
                p.raw.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("no constants at {key:?}")).1.GetGPUVirtualAddress()
            } else {
                panic!("root SRV t{slot} not made by this test")
            };
            l.SetComputeRootShaderResourceView(at, va);
        }
        // The tables' constant views the translation of the combined build reads as root constant
        // buffers (`LARP_ROOT_CONSTANTS=1`): the same bytes a root SRV of them gets, at `b<slot>`.
        // (`root_signature` declares the root CBVs behind the root SRVs.)
        for (at, &slot) in (1 + t.root_srvs.len() as u32..).zip(&t.root_cbvs) {
            let d = t
                .direct_constants
                .iter()
                .find(|d| d.root_slot == slot)
                .unwrap_or_else(|| panic!("root CBV b{slot} is no table constant view's: not made by this test"));
            let key = (d.table_param, d.entry * 32);
            let r = &p.raw.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("no constants at {key:?}")).1;
            assert!(r.GetDesc().Width >= u64::from(d.end).next_multiple_of(256), "the constants at {key:?} are shorter than the {} bytes read", d.end);
            l.SetComputeRootConstantBufferView(at, r.GetGPUVirtualAddress());
        }
        assert!(t.root_uavs.is_empty(), "root UAVs not made by this test");
        // No dispatch behind a copy that no barrier closed, and none beside whatever wrote before it.
        assert!(!gpu.open_copy.get(), "a copy with no barrier behind it before a dispatch in the same list");
        let all = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        l.ResourceBarrier(&[all]);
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
            l.Dispatch(s.groups[0], s.groups[1], s.groups[2]);
        }
    }
}


/// The card's time for one dispatch of the placed scene: the median of `rounds` lists of `times`
/// dispatches each, in milliseconds.
pub fn time(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, s: &Scene, p: &Placed, times: u32, rounds: u32) -> f64 {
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
            record(gpu, t, root, pso, s, p, times);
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

// -------------------------------------------------------------------------------------------
// A program's forms: its translation as the game runs a program that has no replacement, and
// its replacement's plain and direct forms as the game binds them.

/// [`translate_as_card`] with every table constant view read through the lists: the interface a
/// replacement's plain form is given (`pipeline.rs`, `lists_translated`).
pub fn translate_lists_as_card(gpu: &Gpu, console: &[u8]) -> HostShader {
    // (sets the card's wave size and vendor)
    let _ = translate_as_card(gpu, console);
    let t = emit::translate_with_lists(console).expect("the program translates through the lists");
    remember(console, &t, true);
    t
}

/// The views `shaders/replace/<file>` names with `LARP_DIRECT_VIEW(register, root parameter,
/// entry, end)`, read from its text as the build reads them (`apps/larp/build.rs`,
/// `direct_views`): literals in the main file, not in comments or directives.
pub fn direct_views(file: &str) -> Vec<emit::DirectConstant> {
    const MACRO: &str = "LARP_DIRECT_VIEW(";
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace").join(file);
    let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut out = Vec::new();
    for line in source.lines() {
        let code = line.split("//").next().unwrap_or_default();
        if code.trim_start().starts_with('#') {
            continue;
        }
        let mut rest = code;
        while let Some(at) = rest.find(MACRO) {
            let args = &rest[at + MACRO.len()..];
            let end = args.find(')').unwrap_or_else(|| panic!("LARP_DIRECT_VIEW without `)`: {line}"));
            let n: Vec<u32> = args[..end]
                .split(',')
                .map(|w| {
                    let w = w.trim().trim_end_matches('u');
                    match w.strip_prefix("0x") {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => w.parse(),
                    }
                    .unwrap_or_else(|_| panic!("LARP_DIRECT_VIEW takes four numbers: {line}"))
                })
                .collect();
            let &[slot, table, entry, end_bytes] = &n[..] else { panic!("LARP_DIRECT_VIEW takes four numbers: {line}") };
            let root_slot = u8::try_from(slot).ok().filter(|&s| emit::is_direct_constant_slot(s)).expect("a register of 128 to 143");
            assert!((1..=1 << 16).contains(&end_bytes), "an end of 1 to 65536: {line}");
            out.push(emit::DirectConstant { root_slot, table_param: u8::try_from(table).unwrap(), entry, end: end_bytes });
            rest = &args[end..];
        }
    }
    out.sort_by_key(|d| d.root_slot);
    out
}

/// One runnable form of a program: its code with the interface the host binds for it.
#[derive(Clone)]
pub struct Form {
    pub name: String,
    pub host: HostShader,
    pub root: ID3D12RootSignature,
    pub pso: ID3D12PipelineState,
    /// A replacement's direct form: it is given the lists without its views ([`Placed::lists_direct`]).
    pub direct: bool,
}

/// `code` as a form with `host`'s interface.
pub fn form(gpu: &Gpu, name: &str, host: &HostShader, code: &[u8], direct: bool) -> Form {
    let root = root_signature(gpu, host);
    let pso = pipeline(gpu, &root, code);
    Form { name: name.to_owned(), host: host.clone(), root, pso, direct }
}

/// The interface of a replacement's direct form: the lists' interface with `views` on root
/// SRVs of their own, as the host makes it (`shader_replace.rs`, `with_direct`); panics where
/// the host would refuse it.
pub fn direct_interface(lists: &HostShader, views: &[emit::DirectConstant]) -> HostShader {
    let mut with = lists.clone();
    for d in views {
        assert!(
            lists.user_data.iter().any(|u| u.root == RootType::Table && u.slot == d.table_param),
            "LARP_DIRECT_VIEW names root parameter {}, which is no table of the program's",
            d.table_param
        );
        if !with.root_srvs.contains(&d.root_slot) {
            with.root_srvs.push(d.root_slot);
        }
    }
    with.direct_constants = views.to_vec();
    let dwords = with.root_dwords_bound();
    assert!(dwords <= emit::DIRECT_BUDGET_COMPUTE, "the direct form's bindings take {dwords} root signature dwords");
    with
}

/// The forms of console program `hash` with the replacement `shaders/replace/<file>` (its main
/// file, compiled with `defines`): the translation as the game runs the program when it has no
/// replacement (constant views on its own root SRVs); the replacement's plain form on the
/// interface of the translation through the lists; and, where the file names views with
/// `LARP_DIRECT_VIEW`, its direct form (`LARP_DIRECT_CONSTANTS=1`) on that interface with those
/// views on root SRVs. Prints the interfaces.
pub fn forms(gpu: &Gpu, hash: &str, file: &str, defines: &[&str]) -> Vec<Form> {
    let console = console_program(hash);
    let translation = translate_as_card(gpu, &console);
    let lists = translate_lists_as_card(gpu, &console);
    println!("{hash}: translation {} bytes, through the lists {} bytes", translation.dxil.len(), lists.dxil.len());
    println!("  user data {:?}", translation.user_data);
    println!("  root SRVs {:?} (lists: {:?}); the translation's direct constants {:?}", translation.root_srvs, lists.root_srvs, translation.direct_constants);
    let mut out = vec![form(gpu, "translation", &translation, &translation.dxil, false)];
    out.push(form(gpu, "plain", &lists, &compile(file, defines), false));
    let views = direct_views(file);
    if !views.is_empty() {
        println!("  {file}: direct views {views:?}");
        let with = direct_interface(&lists, &views);
        let direct = [defines, &["LARP_DIRECT_CONSTANTS=1"]].concat();
        out.push(form(gpu, "direct", &with, &compile(file, &direct), true));
    }
    out
}

/// The (table, byte offset) of the views the direct forms among `forms` read through root SRVs:
/// what [`place_hiding`] leaves out of their lists.
pub fn hidden_views(forms: &[Form]) -> Vec<(u8, u32)> {
    let mut out: Vec<(u8, u32)> = forms.iter().filter(|f| f.direct).flat_map(|f| f.host.direct_constants.iter().map(|d| (d.table_param, d.entry * 32))).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn lists_of<'a>(f: &Form, p: &'a Placed) -> &'a ID3D12Resource {
    if f.direct { &p.lists_direct } else { &p.lists }
}

/// [`run`] of a form.
pub fn run_form(gpu: &mut Gpu, f: &Form, s: &Scene, p: &Placed) -> Vec<Vec<u32>> {
    reset_outputs(gpu, s, p);
    gpu.begin();
    record_with(gpu, &f.host, &f.root, &f.pso, s, p, 1, lists_of(f, p));
    gpu.submit();
    gpu.begin();
    let backs: Vec<_> = p.outputs.iter().map(|(_, r)| gpu.read_back(r)).collect();
    gpu.submit();
    let views = s.entries.iter().filter(|(_, v)| v.is_output());
    let out: Vec<Vec<u32>> = backs.iter().zip(views).map(|((rb, f), (_, v))| words_of(rb, *f, row_words(v))).collect();
    // For the checker: the form named `translation` is the reference of its program, every
    // other form a candidate held against the reference's run of the same scene.
    let Some((hash, _)) = program_of(&f.host) else { return out };
    if f.name == "translation" {
        ncheck::reference(&hash, "compute", "translation", &case_name(s), Some(&before(s)), &out);
        REFERENCES.with_borrow_mut(|m| m.insert(hash, f.clone()));
        return out;
    }
    ncheck::candidate(&hash, "compute", &f.name, &out);
    // And where asked (`LARP_NCHECK_AUTOTIME=1`), the rig's own time of the pair on the largest
    // scenes the test compares, for a test that times nothing itself: at most three a form.
    if ncheck::autotime() {
        let work = u64::from(s.groups[0]) * u64::from(s.groups[1]) * u64::from(s.groups[2]);
        let key = (hash.clone(), f.name.clone());
        let due = AUTOTIMED.with_borrow_mut(|m| {
            let e = m.entry(key).or_insert((0, 0));
            let due = e.1 < 3 && work > e.0 + e.0 / 2;
            if due {
                *e = (work, e.1 + 1);
            }
            due
        });
        if let (true, Some(reference)) = (due, REFERENCES.with_borrow(|m| m.get(&hash).cloned())) {
            time_forms_as(gpu, &case_name(s), &[&reference, f], s, p, 9, "auto");
        }
    }
    out
}

/// The card's time of one list of `times` dispatches of a form, in milliseconds a dispatch.
pub fn time_form(gpu: &mut Gpu, f: &Form, s: &Scene, p: &Placed, times: u32) -> f64 {
    // SAFETY: plain creation and queries; the readback is mapped after the GPU finished.
    unsafe {
        let mut heap: Option<ID3D12QueryHeap> = None;
        gpu.device
            .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap)
            .unwrap();
        let heap = heap.unwrap();
        let rb = gpu.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(256, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
        let freq = gpu.queue.GetTimestampFrequency().unwrap() as f64;
        gpu.begin();
        gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
        record_with(gpu, &f.host, &f.root, &f.pso, s, p, times, lists_of(f, p));
        gpu.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
        gpu.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &rb, 0);
        gpu.submit();
        let mut q = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut q)).unwrap();
        let q = std::slice::from_raw_parts(q.cast::<u64>(), 2);
        let ms = (q[1] - q[0]) as f64 / freq * 1000.0 / f64::from(times);
        rb.Unmap(0, None);
        ms
    }
}

/// Times `forms` on the placed scene, interleaved: the card is kept busy first (an idle card's
/// clock measures a small pass several times too slow), a list holds as many dispatches as take
/// about 8 ms, and each form runs `rounds` lists in turn. A line with each form's median, its
/// lowest and highest, and its median over the first form's; the medians.
pub fn time_forms(gpu: &mut Gpu, what: &str, forms: &[&Form], s: &Scene, p: &Placed, rounds: u32) -> Vec<f64> {
    time_forms_as(gpu, what, forms, s, p, rounds, "test")
}

/// [`time_forms`]; `source` says in the checker's lines who asked (`test`, or `auto` for the rig).
pub fn time_forms_as(gpu: &mut Gpu, what: &str, forms: &[&Form], s: &Scene, p: &Placed, rounds: u32, source: &str) -> Vec<f64> {
    let mut first = 0.0;
    for _ in 0..4 {
        first = time_form(gpu, forms[0], s, p, 200);
    }
    let times = ((8.0 / first) as u32).clamp(20, 4000);
    let mut ms = vec![Vec::new(); forms.len()];
    for _ in 0..rounds {
        for (i, f) in forms.iter().enumerate() {
            ms[i].push(time_form(gpu, f, s, p, times));
        }
    }
    let mut medians = Vec::new();
    let mut line = Vec::new();
    for (f, m) in forms.iter().zip(&mut ms) {
        m.sort_by(f64::total_cmp);
        let median = m[m.len() / 2];
        medians.push(median);
        line.push(format!("{} {median:.4} ms ({:.4} to {:.4}, x{:.3})", f.name, m[0], m[m.len() - 1], median / medians[0]));
    }
    println!("{what}, {times} dispatches a list: {}", line.join("; "));
    // For the checker: each form after the first against the first, where the first is a
    // program's translation (median, least and most of the rounds, which ran in turns).
    if forms[0].name == "translation"
        && let Some((hash, _)) = program_of(&forms[0].host)
    {
        let work = u64::from(s.groups[0]) * u64::from(s.groups[1]) * u64::from(s.groups[2]);
        let of = |m: &Vec<f64>| [m[m.len() / 2], m[0], m[m.len() - 1]];
        for (f, m) in forms.iter().zip(&ms).skip(1) {
            ncheck::timed(&hash, "compute", &f.name, what, work, of(m), of(&ms[0]), source);
        }
    }
    medians
}
