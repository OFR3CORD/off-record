//! A captured pass on the card: the folder the replay capture writes for one dispatch
//! (`pass.txt` and `data.bin`; `LARP_REPLAY`), read here
//! by its lines so that a replacement's test runs on what the game bound: the resources
//! with their bytes before the dispatch, the views at the game's own view-heap slots, the
//! tables' lists word for word, the heap view, and the constant views the translation reads
//! through root views. What the game wrote is kept for comparison.
//!
//! The lines used (numbers decimal, list words and descriptions hex):
//! `groups x y z`, `root <n> constants <dwords>`, `list <table> <id> <words>`,
//! `entry <table> <k> direct <at>+<len>`, `slot <n> srv|uav tex <res> <description>`,
//! `slot <n> srv|uav buf <res> <first byte> <bytes> <format> <stride> <raw>`,
//! `res <n> buf <bytes> <flags>`, `res <n> tex <dimension> <w> <h> <depth> <mips> <format>
//! <samples> <quality> <flags>`, `sub <res> <index> <format> <w> <h> <d> <row pitch> <rows>
//! <before> <after or ->`, `range <res> <first byte> <bytes> <before> <after or ->`, with
//! `<at>+<len>` naming bytes of `data.bin`; and `indirect <at>+12`, the groups of a dispatch
//! whose `groups` are zeros. Buffer views may be typed, and textures may have a depth and a
//! stencil plane (each a `sub` in its own format).

use std::path::Path;

use super::*;

/// Bytes of `data.bin`.
#[derive(Clone, Copy, Debug)]
pub struct Blob {
    pub at: usize,
    pub len: usize,
}

#[derive(Clone, Debug)]
pub struct Sub {
    pub index: u32,
    pub format: u32,
    pub w: u32,
    pub h: u32,
    pub d: u32,
    pub pitch: u32,
    pub rows: u32,
    pub before: Blob,
    pub after: Option<Blob>,
}

#[derive(Clone, Debug)]
pub struct Range {
    pub first: u64,
    pub before: Blob,
}

#[derive(Clone, Debug)]
pub enum Res {
    Buffer { bytes: u64, ranges: Vec<Range> },
    Texture { dimension: u32, w: u64, h: u32, depth: u32, mips: u32, format: u32, flags: u32, subs: Vec<Sub> },
}

#[derive(Clone, Debug)]
pub enum SlotView {
    Texture { unordered: bool, res: usize, desc: Vec<u8> },
    /// `typed`: the format of a typed view; `None`: a raw one.
    Buffer { res: usize, first: u64, bytes: u64, typed: Option<u32> },
}

/// A captured pass. `data` may be changed before the pass is placed (made-up variants of
/// the capture).
#[derive(Clone)]
pub struct Pass {
    /// The frame the dispatch was captured in.
    pub frame: u64,
    pub groups: [u32; 3],
    pub root_constants: Vec<u32>,
    /// The words of the two tables' lists.
    pub lists: [Vec<u32>; 2],
    /// (table, entry, bytes): constant views read through root views.
    pub direct: Vec<(u8, u32, Blob)>,
    pub slots: Vec<(u32, SlotView)>,
    pub res: Vec<Res>,
    pub data: Vec<u8>,
}

fn blob(word: &str) -> Blob {
    let (at, len) = word.split_once('+').unwrap_or_else(|| panic!("bytes {word}"));
    Blob { at: at.parse().unwrap(), len: len.parse().unwrap() }
}

fn hex_bytes(word: &str) -> Vec<u8> {
    (0..word.len() / 2).map(|i| u8::from_str_radix(&word[2 * i..2 * i + 2], 16).unwrap()).collect()
}

impl Pass {
    pub fn load(dir: &Path) -> Pass {
        let text = std::fs::read_to_string(dir.join("pass.txt")).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let data = std::fs::read(dir.join("data.bin")).unwrap();
        let mut pass = Pass {
            frame: 0,
            groups: [1; 3],
            root_constants: Vec::new(),
            lists: [Vec::new(), Vec::new()],
            direct: Vec::new(),
            slots: Vec::new(),
            res: Vec::new(),
            data,
        };
        for line in text.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let n = |i: usize| -> u64 { w[i].parse().unwrap_or_else(|_| panic!("number in: {line}")) };
            match w.first().copied() {
                Some("groups") => pass.groups = [n(1) as u32, n(2) as u32, n(3) as u32],
                Some("indirect") if pass.groups == [0; 3] => {
                    let at = blob(w[1]).at;
                    pass.groups = [0, 4, 8].map(|k| pass.u(at + k));
                }
                Some("frame") => pass.frame = n(1),
                Some("root") if w[2] == "constants" => pass.root_constants = w[3..].iter().map(|x| x.parse().unwrap_or(0)).collect(),
                Some("list") => pass.lists[n(1) as usize] = w[3..].iter().map(|x| u32::from_str_radix(x, 16).unwrap()).collect(),
                Some("entry") if w[3] == "direct" => pass.direct.push((n(1) as u8, n(2) as u32, blob(w[4]))),
                Some("slot") => {
                    let unordered = w[2] == "uav";
                    let view = match w[3] {
                        "tex" => SlotView::Texture { unordered, res: n(4) as usize, desc: hex_bytes(w[5]) },
                        "buf" => {
                            assert!(!unordered, "only read-only buffer views are placed: {line}");
                            SlotView::Buffer { res: n(4) as usize, first: n(5), bytes: n(6), typed: (n(9) == 0).then(|| n(7) as u32) }
                        }
                        other => panic!("a view of {other}: {line}"),
                    };
                    pass.slots.push((n(1) as u32, view));
                }
                Some("res") => {
                    assert_eq!(n(1) as usize, pass.res.len(), "resources in order");
                    pass.res.push(match w[2] {
                        "buf" => Res::Buffer { bytes: n(3), ranges: Vec::new() },
                        _ => Res::Texture {
                            dimension: n(3) as u32,
                            w: n(4),
                            h: n(5) as u32,
                            depth: n(6) as u32,
                            mips: n(7) as u32,
                            format: n(8) as u32,
                            flags: n(11) as u32,
                            subs: Vec::new(),
                        },
                    });
                }
                Some("sub") => {
                    let sub = Sub {
                        index: n(2) as u32,
                        format: n(3) as u32,
                        w: n(4) as u32,
                        h: n(5) as u32,
                        d: n(6) as u32,
                        pitch: n(7) as u32,
                        rows: n(8) as u32,
                        before: blob(w[9]),
                        after: (w[10] != "-").then(|| blob(w[10])),
                    };
                    let Res::Texture { subs, .. } = &mut pass.res[n(1) as usize] else { panic!("{line}") };
                    subs.push(sub);
                }
                Some("range") => {
                    let Res::Buffer { ranges, .. } = &mut pass.res[n(1) as usize] else { panic!("{line}") };
                    ranges.push(Range { first: n(2), before: blob(w[4]) });
                }
                _ => {}
            }
        }
        pass
    }

    /// The bytes of `data` a table's entry shows: a constant view read through a root view, a
    /// raw view at a slot, or bytes of the heap view (a list word with the top bit).
    pub fn entry_bytes(&self, table: u8, entry: u32) -> Blob {
        if let Some((_, _, b)) = self.direct.iter().find(|d| d.0 == table && d.1 == entry) {
            return *b;
        }
        let word = self.lists[table as usize][entry as usize];
        let (res, first) = if word >> 31 != 0 {
            let heap = self.slots.iter().find(|(s, _)| *s == heap_view_slot()).expect("the heap view");
            let SlotView::Buffer { res, .. } = heap.1 else { panic!("the heap view is a buffer") };
            (res, u64::from(word << 4))
        } else {
            let slot = self.slots.iter().find(|(s, _)| *s == word).unwrap_or_else(|| panic!("no view at slot {word}"));
            let SlotView::Buffer { res, first, .. } = slot.1 else { panic!("entry {entry} of table {table} is no buffer") };
            (res, first)
        };
        let Res::Buffer { ranges, .. } = &self.res[res] else { panic!("a buffer") };
        let r = ranges.iter().find(|r| r.first <= first && first < r.first + r.before.len as u64).expect("captured bytes");
        let skip = (first - r.first) as usize;
        Blob { at: r.before.at + skip, len: r.before.len - skip }
    }

    /// Fills the constant views read through root views whose list words name bytes of the heap
    /// view from another pass of the same frame that holds the whole heap (`folder`: the
    /// moment's passes). The capture's own bytes for such views are not the game's (one capture holds
    /// zeros for every one of them, in every pass). The names of the passes used.
    pub fn root_constants_from_the_frames_heap(&mut self, folder: &Path) -> Vec<String> {
        let mut used = Vec::new();
        let Ok(passes) = std::fs::read_dir(folder) else { return used };
        let frame = format!("frame {} ", self.frame);
        for dir in passes.flatten() {
            let Ok(text) = std::fs::read_to_string(dir.path().join("pass.txt")) else { continue };
            let same_frame = text.lines().any(|l| l.starts_with(&frame));
            // A range from byte 0 of at least 64 MiB: the title's whole graphics heap.
            let whole = text.lines().find_map(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                (w.len() > 4 && w[0] == "range" && w[2] == "0" && w[3].parse::<u64>().is_ok_and(|n| n >= 64 << 20)).then(|| blob(w[4]))
            });
            let (true, Some(whole)) = (same_frame, whole) else { continue };
            let mut file = std::fs::File::open(dir.path().join("data.bin")).unwrap();
            let mut filled = false;
            for &(table, entry, b) in &self.direct.clone() {
                let word = self.lists[table as usize][entry as usize];
                if word >> 31 == 0 || self.data[b.at..b.at + b.len].iter().any(|x| *x != 0) {
                    continue;
                }
                let at = (word << 4) as usize;
                if at + b.len > whole.len {
                    continue;
                }
                use std::io::{Read, Seek, SeekFrom};
                file.seek(SeekFrom::Start((whole.at + at) as u64)).unwrap();
                file.read_exact(&mut self.data[b.at..b.at + b.len]).unwrap();
                filled = true;
            }
            if filled {
                used.push(dir.file_name().to_string_lossy().into_owned());
            }
        }
        used
    }

    /// The texture a table's entry shows: its resource's number.
    pub fn entry_texture(&self, table: u8, entry: u32) -> usize {
        let word = self.lists[table as usize][entry as usize];
        match self.slots.iter().find(|(s, _)| *s == word).map(|s| &s.1) {
            Some(SlotView::Texture { res, .. }) => *res,
            _ => panic!("entry {entry} of table {table} is no texture"),
        }
    }

    pub fn f(&self, at: usize) -> f32 {
        f32::from_le_bytes(self.data[at..at + 4].try_into().unwrap())
    }
    pub fn u(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.data[at..at + 4].try_into().unwrap())
    }
    pub fn set_u(&mut self, at: usize, v: u32) {
        self.data[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// What the game wrote: each written subresource's bytes, in the order `run_pass` gives.
    pub fn game_wrote(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for r in &self.res {
            if let Res::Texture { subs, .. } = r {
                for s in subs {
                    if let Some(a) = s.after {
                        out.push(self.data[a.at..a.at + a.len].to_vec());
                    }
                }
            }
        }
        out
    }
}

/// The bytes of an element of a typed buffer view of `format`: the formats the captures hold.
fn element_bytes(format: u32) -> u64 {
    match DXGI_FORMAT(format as i32) {
        DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_FLOAT => 4,
        DXGI_FORMAT_R8G8_UINT | DXGI_FORMAT_R16_UINT => 2,
        other => panic!("a typed buffer view of {other:?}: its element's bytes are not known here"),
    }
}

/// Whether a texture of `format` has a depth and a stencil plane, seen through one view each.
fn has_planes(format: u32) -> bool {
    matches!(DXGI_FORMAT(format as i32), DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_R24G8_TYPELESS)
}

/// The slot of the heap view: the first past the title's slots (`view_heap_layout.hlsli`).
pub fn heap_view_slot() -> u32 {
    NULL_SLOT - 1 - (1 << 17) - (1 << 18) + 1
}

/// A written texture of a placed pass.
pub struct Written {
    pub resource: ID3D12Resource,
    subs: Vec<Sub>,
    prints: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    /// The bytes before the dispatch, laid out for `prints`.
    upload: ID3D12Resource,
    total: u64,
}

pub struct PlacedPass {
    pub scene: Scene,
    pub placed: Placed,
    pub written: Vec<Written>,
}

fn transition(gpu: &Gpu, r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) {
    // SAFETY: a live resource on an open list; the borrowed pointer is not released.
    unsafe {
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(r),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: from,
                    StateAfter: to,
                }),
            },
        };
        gpu.list.ResourceBarrier(&[barrier]);
    }
}

/// An upload buffer holding `bytes`.
fn upload(gpu: &Gpu, bytes: &[u8], size: u64) -> ID3D12Resource {
    let up = gpu.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(size.max(256), D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
    // SAFETY: a mapped upload buffer of at least the bytes' size.
    unsafe {
        let mut p = std::ptr::null_mut();
        up.Map(0, None, Some(&mut p)).unwrap();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
        up.Unmap(0, None);
    }
    up
}

fn copy_from_upload(gpu: &Gpu, tex: &ID3D12Resource, up: &ID3D12Resource, sub: u32, print: D3D12_PLACED_SUBRESOURCE_FOOTPRINT) {
    // SAFETY: live resources on an open list; the borrowed pointers are not released.
    unsafe {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(tex),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(up),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: print },
        };
        gpu.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
    }
    // (Closed by the caller's transition, or by the wait for the list: `Gpu::copied`.)
    gpu.copied();
}

/// The pass's resources, views, lists and constants on the card, bound as `t` (the
/// translation's interface) reads them.
pub fn place_pass(gpu: &mut Gpu, pass: &Pass, t: &HostShader) -> PlacedPass {
    let mut keep = Vec::new();
    let mut inputs = Vec::new();
    let mut written = Vec::new();
    let mut resources: Vec<ID3D12Resource> = Vec::new();
    gpu.begin();

    // The constant views read through root views lie, for a program that reads them through
    // the lists (a replacement's plain form), where their list words say: in the heap view.
    let heap_res = pass.slots.iter().find_map(|(s, v)| match v {
        SlotView::Buffer { res, .. } if *s == heap_view_slot() => Some(*res),
        _ => None,
    });
    let mut extra: Vec<(usize, u64, Blob)> = Vec::new();
    // (Or at a slot of their own, whose view the capture does not hold: a raw view of the bytes.)
    let mut own: Vec<(u32, Blob)> = Vec::new();
    for &(table, entry, b) in &pass.direct {
        let word = pass.lists[table as usize][entry as usize];
        if word >> 31 != 0 {
            extra.push((heap_res.expect("the heap view"), u64::from(word << 4), b));
        } else {
            assert!(pass.slots.iter().all(|(s, _)| *s != word), "entry {entry} of table {table}: slot {word} holds another view");
            own.push((word, b));
        }
    }

    for (i, r) in pass.res.iter().enumerate() {
        match r {
            Res::Buffer { bytes, ranges } => {
                let b = gpu.resource(D3D12_HEAP_TYPE_DEFAULT, &buffer_desc((*bytes).max(256), D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON);
                let fills = ranges.iter().map(|r| (r.first, r.before)).chain(extra.iter().filter(|e| e.0 == i).map(|e| (e.1, e.2)));
                for (first, blob) in fills {
                    let up = upload(gpu, &pass.data[blob.at..blob.at + blob.len], blob.len as u64);
                    // SAFETY: live buffers on an open list.
                    unsafe { gpu.list.CopyBufferRegion(&b, first, &up, 0, blob.len as u64) };
                    gpu.copied();
                    keep.push(up);
                }
                resources.push(b);
            }
            Res::Texture { dimension, w, h, depth, mips, format, flags, subs } => {
                // A resource the pass only reads, through views of one other format of the same
                // texel size (the layer's relaxed casts), is made in that format.
                let views: Vec<(bool, u32)> = pass
                    .slots
                    .iter()
                    .filter_map(|(_, v)| match v {
                        SlotView::Texture { unordered, res, desc } if *res == i => Some((*unordered, u32::from_le_bytes(desc[..4].try_into().unwrap()))),
                        _ => None,
                    })
                    .collect();
                let is_written = views.iter().any(|v| v.0);
                let planes = has_planes(*format);
                let made_as = if is_written || planes { *format } else { views.first().map_or(*format, |v| v.1) };
                let allow = if is_written {
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                } else if planes {
                    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
                } else {
                    D3D12_RESOURCE_FLAG_NONE
                };
                let _ = flags;
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION(*dimension as i32),
                    Width: *w,
                    Height: *h,
                    DepthOrArraySize: *depth as u16,
                    MipLevels: *mips as u16,
                    Format: DXGI_FORMAT(made_as as i32),
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    Flags: allow,
                    ..Default::default()
                };
                let tex = gpu.resource(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COPY_DEST);
                // One upload buffer, each subresource as the capture laid it out (its own row
                // pitch), at an offset of 512 bytes' alignment.
                let mut prints = Vec::new();
                let mut bytes: Vec<u8> = Vec::new();
                for s in subs {
                    let at = bytes.len().next_multiple_of(512);
                    bytes.resize(at, 0);
                    bytes.extend_from_slice(&pass.data[s.before.at..s.before.at + s.before.len]);
                    bytes.resize(at + (s.pitch * s.rows * s.d) as usize, 0);
                    prints.push(D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: at as u64,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT((if planes { s.format } else { made_as }) as i32),
                            Width: s.w,
                            Height: s.h,
                            Depth: s.d,
                            RowPitch: s.pitch,
                        },
                    });
                }
                let total = bytes.len() as u64;
                let up = upload(gpu, &bytes, total);
                for (s, p) in subs.iter().zip(&prints) {
                    copy_from_upload(gpu, &tex, &up, s.index, *p);
                }
                let state = if is_written { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE };
                transition(gpu, &tex, D3D12_RESOURCE_STATE_COPY_DEST, state);
                if is_written {
                    written.push(Written { resource: tex.clone(), subs: subs.clone(), prints, upload: up, total });
                } else {
                    keep.push(up);
                }
                resources.push(tex);
            }
        }
    }

    // The views, at the game's slots.
    // SAFETY: live resources, slots of the heap, descriptions of the size D3D12 reads.
    unsafe {
        let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        gpu.device.CreateShaderResourceView(None, Some(&null), gpu.slot(0));
        gpu.device.CreateShaderResourceView(None, Some(&null), gpu.slot(NULL_SLOT));
        for (slot, view) in &pass.slots {
            match view {
                SlotView::Texture { unordered: false, res, desc } => {
                    assert!(desc.len() >= size_of::<D3D12_SHADER_RESOURCE_VIEW_DESC>());
                    let d: D3D12_SHADER_RESOURCE_VIEW_DESC = std::ptr::read_unaligned(desc.as_ptr().cast());
                    gpu.device.CreateShaderResourceView(&resources[*res], Some(&d), gpu.slot(*slot));
                }
                SlotView::Texture { unordered: true, res, desc } => {
                    assert!(desc.len() >= size_of::<D3D12_UNORDERED_ACCESS_VIEW_DESC>());
                    let d: D3D12_UNORDERED_ACCESS_VIEW_DESC = std::ptr::read_unaligned(desc.as_ptr().cast());
                    gpu.device.CreateUnorderedAccessView(&resources[*res], None, Some(&d), gpu.slot(*slot));
                }
                SlotView::Buffer { res, first, bytes, typed } => {
                    let each = typed.map_or(4, element_bytes);
                    let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: typed.map_or(DXGI_FORMAT_R32_TYPELESS, |f| DXGI_FORMAT(f as i32)),
                        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_SRV {
                                FirstElement: first / each,
                                NumElements: (bytes / each) as u32,
                                StructureByteStride: 0,
                                Flags: if typed.is_some() { D3D12_BUFFER_SRV_FLAG_NONE } else { D3D12_BUFFER_SRV_FLAG_RAW },
                            },
                        },
                    };
                    gpu.device.CreateShaderResourceView(&resources[*res], Some(&d), gpu.slot(*slot));
                }
            }
        }
    }

    for (slot, b) in &own {
        let mut words: Vec<u32> = pass.data[b.at..b.at + b.len].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        words.resize(words.len().max(64), 0);
        let r = gpu.buffer(&words, false, &mut keep);
        let d = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: words.len() as u32, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAG_RAW },
            },
        };
        // SAFETY: a live buffer and a slot of the heap.
        unsafe { gpu.device.CreateShaderResourceView(&r, Some(&d), gpu.slot(*slot)) };
        inputs.push(r);
    }

    // The lists (table 0's at LIST_0, table 1's at LIST_1), no shifts (the capture has none
    // for these passes), and the root views' constants.
    let mut lists = vec![NULL_SLOT; 4096];
    for (table, at) in [(0usize, LIST_0), (1, LIST_1)] {
        for (k, word) in pass.lists[table].iter().enumerate() {
            lists[(at / 4) as usize + k] = *word;
        }
    }
    // (the lists a direct form is given: without the entries of the constant views it reads through
    // root views of its own, as `place_hiding` leaves them out)
    let mut without = lists.clone();
    for d in &t.direct_constants {
        let list = if d.table_param == 0 { LIST_0 } else { LIST_1 };
        without[((list + d.entry * 4) / 4) as usize] = NULL_SLOT;
    }
    let lists_direct = gpu.buffer(&without, false, &mut keep);
    let lists = gpu.buffer(&lists, false, &mut keep);
    let shifts = gpu.buffer(&vec![0u32; 1 << 21], false, &mut keep);
    let mut raw = Vec::new();
    for d in &t.direct_constants {
        let (_, _, b) = pass.direct.iter().find(|x| x.0 == d.table_param && x.1 == d.entry).unwrap_or_else(|| panic!("no captured constants for {d:?}"));
        assert!(b.len >= d.end as usize, "{d:?}: {} bytes captured", b.len);
        let mut words: Vec<u32> = pass.data[b.at..b.at + b.len].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        words.resize(words.len().max(64), 0);
        raw.push(((d.table_param, d.entry * 32), gpu.buffer(&words, false, &mut keep)));
    }
    gpu.submit();
    drop(keep);
    inputs.extend(resources);
    let scene = Scene { entries: Vec::new(), groups: pass.groups, root_constants: pass.root_constants.clone() };
    PlacedPass { scene, placed: Placed { lists, lists_direct, shifts, raw, outputs: Vec::new(), _inputs: inputs }, written }
}

/// Puts the written textures back as they were before the dispatch.
pub fn reset_pass(gpu: &mut Gpu, p: &PlacedPass) {
    gpu.begin();
    for w in &p.written {
        transition(gpu, &w.resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
        for (s, print) in w.subs.iter().zip(&w.prints) {
            copy_from_upload(gpu, &w.resource, &w.upload, s.index, *print);
        }
        transition(gpu, &w.resource, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        gpu.settled();
    }
    gpu.submit();
}

/// Runs `pso` once on the placed pass; each written subresource's bytes afterwards, as
/// `Pass::game_wrote` lays them out.
pub fn run_pass(gpu: &mut Gpu, t: &HostShader, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, p: &PlacedPass) -> Vec<Vec<u8>> {
    reset_pass(gpu, p);
    gpu.begin();
    record(gpu, t, root, pso, &p.scene, &p.placed, 1);
    let mut backs = Vec::new();
    for w in &p.written {
        let rb = gpu.resource(D3D12_HEAP_TYPE_READBACK, &buffer_desc(w.total.max(256), D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COPY_DEST);
        transition(gpu, &w.resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
        for (s, print) in w.subs.iter().zip(&w.prints) {
            // SAFETY: live resources on an open list; the borrowed pointers are not released.
            unsafe {
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&rb),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *print },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&w.resource),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s.index },
                };
                gpu.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
        }
        transition(gpu, &w.resource, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        backs.push(rb);
    }
    gpu.submit();
    let mut out = Vec::new();
    for (w, rb) in p.written.iter().zip(&backs) {
        // SAFETY: a readback buffer the card finished writing.
        unsafe {
            let mut q = std::ptr::null_mut();
            rb.Map(0, None, Some(&mut q)).unwrap();
            let q = q.cast::<u8>();
            for (s, print) in w.subs.iter().zip(&w.prints) {
                if s.after.is_some() {
                    out.push(std::slice::from_raw_parts(q.add(print.Offset as usize), s.before.len).to_vec());
                }
            }
            rb.Unmap(0, None);
        }
    }
    // For the checker: on the translation's own interface the reference, on the interface
    // through the lists a native form, both on what the game bound.
    if let Some((hash, lists)) = program_of(t) {
        let words: Vec<Vec<u32>> = out.iter().map(|b| b.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()).collect();
        if lists {
            ncheck::candidate(&hash, "compute", "native", &words);
        } else {
            let case = format!("captured, groups {}x{}x{}", p.scene.groups[0], p.scene.groups[1], p.scene.groups[2]);
            ncheck::reference(&hash, "compute", "translation", &case, None, &words);
        }
    }
    out
}

/// How many bytes differ between two runs' outputs, the first few printed.
pub fn byte_differences(what: &str, a: &[Vec<u8>], b: &[Vec<u8>]) -> usize {
    assert_eq!(a.len(), b.len(), "{what}: outputs");
    let mut n = 0;
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert_eq!(x.len(), y.len(), "{what}: output {i}");
        for (k, (p, q)) in x.chunks_exact(4).zip(y.chunks_exact(4)).enumerate() {
            if p != q {
                if n < 6 {
                    println!("  {what}: output {i} texel {k}: {:02x?} against {:02x?}", p, q);
                }
                n += 1;
            }
        }
    }
    n
}
