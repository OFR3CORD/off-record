//! Textures of any format from bytes: volumes, arrays, levels, block-compressed formats. For the
//! inputs a made-up scene needs beyond `Tex` (a 3-D texture a program samples) and for
//! captured ones, which come as the bytes the title's textures held (`captured.rs`).

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{Gpu, buffer_desc};

/// One subresource's bytes: `rows` rows of `row_pitch` bytes a slice, the slices one after
/// another (the last row may end with its last texel).
pub struct RawSub {
    pub row_pitch: usize,
    pub rows: usize,
    pub bytes: Vec<u8>,
}

/// A texture of DXGI format `dxgi`: a volume of `depth` slices, or an array of `depth`
/// layers. Subresources in D3D12's order (level + layer * levels).
pub struct RawTex {
    pub dxgi: u32,
    pub volume: bool,
    pub w: u32,
    pub h: u32,
    pub depth: u32,
    pub mips: u32,
    pub subs: Vec<RawSub>,
}

impl RawTex {
    /// A volume of `bytes_per_texel` bytes a texel (an uncompressed format), level `m`'s
    /// texel (x, y, z) written by `f(m, x, y, z, texel bytes)`.
    pub fn volume(dxgi: u32, bytes_per_texel: usize, w: u32, h: u32, depth: u32, mips: u32, mut f: impl FnMut(u32, u32, u32, u32, &mut [u8])) -> RawTex {
        let mut subs = Vec::new();
        for m in 0..mips {
            let (mw, mh, md) = ((w >> m).max(1), (h >> m).max(1), (depth >> m).max(1));
            let mut bytes = vec![0u8; (mw * mh * md) as usize * bytes_per_texel];
            let mut texels = bytes.chunks_mut(bytes_per_texel);
            for z in 0..md {
                for y in 0..mh {
                    for x in 0..mw {
                        f(m, x, y, z, texels.next().unwrap());
                    }
                }
            }
            subs.push(RawSub { row_pitch: mw as usize * bytes_per_texel, rows: mh as usize, bytes });
        }
        RawTex { dxgi, volume: true, w, h, depth, mips, subs }
    }

    /// An array of one level, `bytes_per_texel` bytes a texel.
    pub fn array(dxgi: u32, bytes_per_texel: usize, w: u32, h: u32, layers: u32, mut f: impl FnMut(u32, u32, u32, &mut [u8])) -> RawTex {
        let subs = (0..layers)
            .map(|layer| {
                let mut bytes = vec![0u8; (w * h) as usize * bytes_per_texel];
                let mut texels = bytes.chunks_mut(bytes_per_texel);
                for y in 0..h {
                    for x in 0..w {
                        f(layer, x, y, texels.next().unwrap());
                    }
                }
                RawSub { row_pitch: w as usize * bytes_per_texel, rows: h as usize, bytes }
            })
            .collect();
        RawTex { dxgi, volume: false, w, h, depth: layers, mips: 1, subs }
    }
}

fn desc(t: &RawTex, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: if t.volume { D3D12_RESOURCE_DIMENSION_TEXTURE3D } else { D3D12_RESOURCE_DIMENSION_TEXTURE2D },
        Width: u64::from(t.w),
        Height: t.h,
        DepthOrArraySize: t.depth as u16,
        MipLevels: t.mips as u16,
        Format: DXGI_FORMAT(t.dxgi as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
        ..Default::default()
    }
}

/// The texture on the card, filled on the open list (`keep` holds the upload).
pub fn texture(gpu: &Gpu, t: &RawTex, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
    let tex = gpu.resource(D3D12_HEAP_TYPE_DEFAULT, &desc(t, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON);
    fill(gpu, &tex, t, keep);
    tex
}

/// A volume a program writes (`View::RwVolume`): one level, holding `t`'s bytes. Made for
/// simultaneous access, as the 2-D outputs are (`Gpu::texture`): the copies in and out and the
/// program's writes each find it in the common state.
pub fn rw_volume(gpu: &Gpu, t: &RawTex, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
    assert!(t.volume && t.mips == 1, "an output volume has one level");
    let flags = D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let tex = gpu.resource(D3D12_HEAP_TYPE_DEFAULT, &desc(t, flags), D3D12_RESOURCE_STATE_COMMON);
    fill(gpu, &tex, t, keep);
    tex
}

/// The whole output volume's view at `slot` of the heap (`RWTexture3D` in the program).
pub fn uav(gpu: &Gpu, r: &ID3D12Resource, t: &RawTex, slot: u32) {
    let d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(t.dxgi as i32),
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture3D: D3D12_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: t.depth } },
    };
    // SAFETY: a live resource and a slot of the heap.
    unsafe { gpu.device.CreateUnorderedAccessView(r, None, Some(&d), gpu.slot(slot)) };
}

/// Copies `t`'s bytes into `tex`, a texture made for it, on the open list (`keep` holds the upload).
pub fn fill(gpu: &Gpu, tex: &ID3D12Resource, t: &RawTex, keep: &mut Vec<ID3D12Resource>) {
    let n = t.subs.len();
    let mut prints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n];
    let mut rows = vec![0u32; n];
    let mut row_bytes = vec![0u64; n];
    let mut total = 0u64;
    // SAFETY: a live texture; outputs sized for its subresources; a mapped upload buffer of
    // the footprints' total; an open list.
    unsafe {
        let desc = tex.GetDesc();
        gpu.device.GetCopyableFootprints(&desc, 0, n as u32, 0, Some(prints.as_mut_ptr()), Some(rows.as_mut_ptr()), Some(row_bytes.as_mut_ptr()), Some(&mut total));
        let up = gpu.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
        let mut p = std::ptr::null_mut();
        up.Map(0, None, Some(&mut p)).unwrap();
        let p = p.cast::<u8>();
        for (s, sub) in t.subs.iter().enumerate() {
            let f = prints[s];
            assert!(sub.rows >= rows[s] as usize && sub.row_pitch >= row_bytes[s] as usize, "subresource {s}: {} rows of {} bytes for {} of {}", sub.rows, sub.row_pitch, rows[s], row_bytes[s]);
            for z in 0..f.Footprint.Depth as usize {
                for y in 0..rows[s] as usize {
                    let from = (z * sub.rows + y) * sub.row_pitch;
                    let len = (row_bytes[s] as usize).min(sub.bytes.len().saturating_sub(from));
                    assert!(len == row_bytes[s] as usize, "subresource {s}: its bytes end in slice {z} row {y}");
                    std::ptr::copy_nonoverlapping(
                        sub.bytes.as_ptr().add(from),
                        p.add(f.Offset as usize + (z * rows[s] as usize + y) * f.Footprint.RowPitch as usize),
                        len,
                    );
                }
            }
        }
        up.Unmap(0, None);
        for s in 0..n {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(tex),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s as u32 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&up),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: prints[s] },
            };
            gpu.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        // (No dispatch may follow in this list: `record_with` refuses. The scene's list is
        // waited for before any program runs.)
        gpu.copied();
        keep.push(up);
    }
}

/// The whole texture's view at `slot` of the heap.
pub fn srv(gpu: &Gpu, r: &ID3D12Resource, t: &RawTex, slot: u32) {
    let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(t.dxgi as i32),
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    };
    if t.volume {
        d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE3D;
        d.Anonymous.Texture3D = D3D12_TEX3D_SRV { MipLevels: t.mips, ..Default::default() };
    } else {
        d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
        d.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MipLevels: t.mips, ArraySize: t.depth, ..Default::default() };
    }
    // SAFETY: a live resource and a slot of the heap.
    unsafe { gpu.device.CreateShaderResourceView(r, Some(&d), gpu.slot(slot)) };
}

/// An array of six layers as a cube (`TextureCube` in the program).
pub fn cube_srv(gpu: &Gpu, r: &ID3D12Resource, t: &RawTex, slot: u32) {
    assert!(!t.volume && t.depth == 6, "a cube has six faces");
    let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(t.dxgi as i32),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURECUBE,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    };
    d.Anonymous.TextureCube = D3D12_TEXCUBE_SRV { MipLevels: t.mips, ..Default::default() };
    // SAFETY: a live resource and a slot of the heap.
    unsafe { gpu.device.CreateShaderResourceView(r, Some(&d), gpu.slot(slot)) };
}

/// A 1-D texture of DXGI format `dxgi`, `w` texels wide: its levels' bytes, the widest first.
pub struct Line {
    pub dxgi: u32,
    pub w: u32,
    pub levels: Vec<Vec<u8>>,
}

impl Line {
    /// `mips` levels of `bytes_per_texel` bytes a texel (an uncompressed format), level `m`'s
    /// texel x written by `f(m, x, texel bytes)`.
    pub fn make(dxgi: u32, bytes_per_texel: usize, w: u32, mips: u32, mut f: impl FnMut(u32, u32, &mut [u8])) -> Line {
        let levels = (0..mips)
            .map(|m| {
                let mw = (w >> m).max(1);
                let mut bytes = vec![0u8; mw as usize * bytes_per_texel];
                for (x, texel) in bytes.chunks_mut(bytes_per_texel).enumerate() {
                    f(m, x as u32, texel);
                }
                bytes
            })
            .collect();
        Line { dxgi, w, levels }
    }
}

/// The 1-D texture on the card, filled on the open list (`keep` holds the upload).
pub fn line_texture(gpu: &Gpu, t: &Line, keep: &mut Vec<ID3D12Resource>) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE1D,
        Width: u64::from(t.w),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: t.levels.len() as u16,
        Format: DXGI_FORMAT(t.dxgi as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let tex = gpu.resource(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON);
    let n = t.levels.len();
    let mut prints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n];
    let mut row_bytes = vec![0u64; n];
    let mut total = 0u64;
    // SAFETY: a live texture; outputs sized for its levels; a mapped upload buffer of the
    // footprints' total; an open list.
    unsafe {
        gpu.device.GetCopyableFootprints(&desc, 0, n as u32, 0, Some(prints.as_mut_ptr()), None, Some(row_bytes.as_mut_ptr()), Some(&mut total));
        let up = gpu.resource(D3D12_HEAP_TYPE_UPLOAD, &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_GENERIC_READ);
        let mut p = std::ptr::null_mut();
        up.Map(0, None, Some(&mut p)).unwrap();
        let p = p.cast::<u8>();
        for (m, bytes) in t.levels.iter().enumerate() {
            assert!(bytes.len() >= row_bytes[m] as usize, "level {m}: {} bytes for a row of {}", bytes.len(), row_bytes[m]);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(prints[m].Offset as usize), row_bytes[m] as usize);
        }
        up.Unmap(0, None);
        for m in 0..n {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&tex),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: m as u32 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&up),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: prints[m] },
            };
            gpu.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        keep.push(up);
    }
    tex
}

/// The whole 1-D texture's view at `slot` of the heap (`Texture1D` in the program).
pub fn line_srv(gpu: &Gpu, r: &ID3D12Resource, t: &Line, slot: u32) {
    let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(t.dxgi as i32),
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE1D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    };
    d.Anonymous.Texture1D = D3D12_TEX1D_SRV { MipLevels: t.levels.len() as u32, ..Default::default() };
    // SAFETY: a live resource and a slot of the heap.
    unsafe { gpu.device.CreateShaderResourceView(r, Some(&d), gpu.slot(slot)) };
}
