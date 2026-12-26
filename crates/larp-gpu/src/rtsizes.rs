//! The host's sizes of acceleration structures, remembered by the shape of their inputs.
//!
//! `GetRaytracingAccelerationStructurePrebuildInfo` answers from the build's type and flags and,
//! for each geometry, its flags, formats, counts, stride and which of its addresses are null: it
//! reads no address. A structure updated every frame asks the same thing every frame, and each ask
//! was a copy of its geometry descriptions (the addresses the build sets later standing in) and a
//! driver call. Here the shape is the key of a table, made without the copy; the copy and the call
//! are for a shape not seen before. `LARP_PREBUILD_MEMO=0` turns the table off.
//!
//! Ported from larp-more-better (GPL-3.0-or-later): the table from its `rt/opt.rs`, the key
//! without the copy from PR #517 (d8710bc6) by xueyinsama.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;

type Inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS;
type Info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO;

/// An address of a geometry the build sets later, null in its description until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Later {
    Vertices = 1,
    Indices = 2,
    Transform = 4,
}

/// Geometries of an input the table takes at most: past some forty, making and comparing the
/// key costs more than the driver call (measured on an RTX 4080 SUPER, [`tests`]
/// `what_an_ask_costs`: 0.35 us asked and 0.09 known with 4, 0.54 and 0.30 with 16, 1.02 and
/// 1.24 with 64).
const GEOMETRIES: usize = 16;

/// The words of the key before the geometries' and those of a geometry.
const HEAD: usize = 2;
const EACH: usize = 4;

/// The shape of `inputs` over `geometries`, with the addresses `later` taken as present, into
/// `key`. False for inputs the table does not take (they are asked every time).
fn shape(
    key: &mut Vec<u64>,
    inputs: &Inputs,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    later: impl Iterator<Item = (usize, Later)>,
) -> bool {
    key.clear();
    if inputs.DescsLayout != D3D12_ELEMENTS_LAYOUT_ARRAY {
        return false;
    }
    let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    key.push(pair(inputs.Type.0 as u32, inputs.Flags.0 as u32));
    if inputs.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
        // SAFETY: a top level's inputs name its instances.
        let there = unsafe { inputs.Anonymous.InstanceDescs } != 0;
        key.push(pair(inputs.NumDescs, u32::from(there)));
        return true;
    }
    if geometries.len() != inputs.NumDescs as usize || geometries.len() > GEOMETRIES {
        return false;
    }
    key.push(pair(inputs.NumDescs, 0));
    key.reserve(EACH * geometries.len());
    for g in geometries {
        if g.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
            return false;
        }
        // SAFETY: a geometry of triangles.
        let t = unsafe { g.Anonymous.Triangles };
        let there = u32::from(t.VertexBuffer.StartAddress != 0) * Later::Vertices as u32
            | u32::from(t.IndexBuffer != 0) * Later::Indices as u32
            | u32::from(t.Transform3x4 != 0) * Later::Transform as u32;
        key.extend([
            pair(g.Flags.0 as u32, there),
            pair(t.IndexFormat.0 as u32, t.VertexFormat.0 as u32),
            pair(t.IndexCount, t.VertexCount),
            t.VertexBuffer.StrideInBytes,
        ]);
    }
    for (g, what) in later {
        key[HEAD + EACH * g] |= what as u64;
    }
    true
}

#[derive(Default)]
struct Words(u64);

impl Hasher for Words {
    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

type Known = HashMap<Box<[u64]>, [u64; 3], BuildHasherDefault<Words>>;

/// Shapes known at most: a full table is emptied, and the shapes of a frame are back in it a
/// frame later.
const MOST: usize = 1 << 15;
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

thread_local! {
    static KEY: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The sizes of `inputs` built over `geometries`, with `stand_in` for the addresses `later`:
/// known by their shape, or `ask`ed with the descriptions so completed.
fn sizes_by(
    inputs: &Inputs,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    stand_in: u64,
    later: impl Iterator<Item = (usize, Later)> + Clone,
    ask: impl FnOnce(&Inputs) -> Info,
) -> Info {
    let on = crate::perf_flags::prebuild_memo();
    KEY.with_borrow_mut(|key| {
        // (A null stand-in stays null in the descriptions too.)
        let there = later.clone().filter(|_| stand_in != 0);
        let keyed = on && shape(key, inputs, geometries, there);
        if keyed
            && let Some(&[result, scratch, update]) =
                KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|k| k.get(key.as_slice()))
        {
            return Info {
                ResultDataMaxSizeInBytes: result,
                ScratchDataSizeInBytes: scratch,
                UpdateScratchDataSizeInBytes: update,
            };
        }
        let mut whole = geometries.to_vec();
        for (g, what) in later {
            let g = &mut whole[g].Anonymous;
            match what {
                Later::Vertices => g.Triangles.VertexBuffer.StartAddress = stand_in,
                Later::Indices => g.Triangles.IndexBuffer = stand_in,
                Later::Transform => g.Triangles.Transform3x4 = stand_in,
            }
        }
        let mut inputs = *inputs;
        if inputs.Type != D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
            inputs.Anonymous.pGeometryDescs = whole.as_ptr();
        }
        let info = ask(&inputs);
        // (No sizes: the driver refused them; asked again next time.)
        if keyed && info.ResultDataMaxSizeInBytes != 0 {
            let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
            let known = known.get_or_insert_with(Known::default);
            if known.len() >= MOST {
                known.clear();
            }
            known.insert(
                key.as_slice().into(),
                [info.ResultDataMaxSizeInBytes, info.ScratchDataSizeInBytes, info.UpdateScratchDataSizeInBytes],
            );
        }
        info
    })
}

/// [`sizes_by`] of `device`.
pub(crate) fn sizes(
    device: &ID3D12Device5,
    inputs: &Inputs,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    stand_in: u64,
    later: impl Iterator<Item = (usize, Later)> + Clone,
) -> Info {
    sizes_by(inputs, geometries, stand_in, later, |inputs| {
        let mut info = Info::default();
        // SAFETY: inputs whose descriptions live through the call; D3D12 reads no address.
        unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut info) };
        info
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Dxgi::Common::*;

    const STAND_IN: u64 = 0x1000_0000;

    fn triangles(vertices: u64, indices: u64, count: u32) -> D3D12_RAYTRACING_GEOMETRY_DESC {
        D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: 0,
                    IndexFormat: DXGI_FORMAT_R16_UINT,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: count * 3,
                    VertexCount: count,
                    IndexBuffer: indices,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: vertices, StrideInBytes: 12 },
                },
            },
        }
    }

    fn bottom(geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC], flags: i32) -> Inputs {
        Inputs {
            Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags),
            NumDescs: geometries.len() as u32,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: geometries.as_ptr() },
        }
    }

    fn key(g: &[D3D12_RAYTRACING_GEOMETRY_DESC], flags: i32, later: &[(usize, Later)]) -> Vec<u64> {
        let mut key = Vec::new();
        assert!(shape(&mut key, &bottom(g, flags), g, later.iter().copied()));
        key
    }

    #[test]
    fn the_key_is_that_of_the_completed_descriptions() {
        let g = [triangles(0, 0x3000, 30), triangles(0x2000, 0, 12), triangles(0, 0, 18)];
        let later = [(0, Later::Vertices), (1, Later::Indices), (2, Later::Transform), (2, Later::Vertices)];
        let mut whole = g;
        whole[0].Anonymous.Triangles.VertexBuffer.StartAddress = STAND_IN;
        whole[1].Anonymous.Triangles.IndexBuffer = STAND_IN;
        whole[2].Anonymous.Triangles.Transform3x4 = STAND_IN;
        whole[2].Anonymous.Triangles.VertexBuffer.StartAddress = STAND_IN;
        assert_eq!(key(&g, 4, &later), key(&whole, 4, &[]));
        // Where an address points is not the shape; that it is there, and all else, is.
        let mut moved = whole;
        moved[0].Anonymous.Triangles.VertexBuffer.StartAddress = 0x77_0000;
        assert_eq!(key(&moved, 4, &[]), key(&whole, 4, &[]));
        assert_ne!(key(&g, 4, &[]), key(&whole, 4, &[]));
        assert_ne!(key(&whole, 8, &[]), key(&whole, 4, &[]));
        assert_ne!(key(&whole[..2], 4, &[]), key(&whole, 4, &[]));
        let mut other = whole;
        other[1] = triangles(0x2000, STAND_IN, 13);
        assert_ne!(key(&other, 4, &[]), key(&whole, 4, &[]));
        other = whole;
        other[1].Flags = D3D12_RAYTRACING_GEOMETRY_FLAG_NONE;
        assert_ne!(key(&other, 4, &[]), key(&whole, 4, &[]));
    }

    #[test]
    fn a_shape_is_asked_once_with_its_descriptions_completed() {
        let g = [triangles(0, 0x3000, 9173)];
        let mut asked = 0;
        for _ in 0..3 {
            let info = sizes_by(&bottom(&g, 4), &g, STAND_IN, [(0, Later::Vertices)].into_iter(), |inputs| {
                asked += 1;
                // SAFETY: the descriptions given with the inputs.
                let t = unsafe { (*inputs.Anonymous.pGeometryDescs).Anonymous.Triangles };
                assert_eq!(t.VertexBuffer.StartAddress, STAND_IN);
                Info { ResultDataMaxSizeInBytes: 7, ScratchDataSizeInBytes: 8, UpdateScratchDataSizeInBytes: 9 }
            });
            assert_eq!(
                (info.ResultDataMaxSizeInBytes, info.ScratchDataSizeInBytes, info.UpdateScratchDataSizeInBytes),
                (7, 8, 9)
            );
        }
        assert_eq!(asked, 1);
    }

    fn device() -> Option<ID3D12Device5> {
        let mut device: Option<ID3D12Device5> = None;
        // SAFETY: plain creation.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.ok()?;
        device
    }

    #[test]
    fn a_long_list_is_asked_every_time() {
        let g: Vec<_> = (0..=GEOMETRIES as u32).map(|i| triangles(STAND_IN, 0x4000, 7000 + i)).collect();
        let mut asked = 0;
        for _ in 0..2 {
            sizes_by(&bottom(&g, 4), &g, STAND_IN, std::iter::empty(), |_| {
                asked += 1;
                Info { ResultDataMaxSizeInBytes: 7, ..Info::default() }
            });
        }
        assert_eq!(asked, 2);
    }

    /// What the table rests on: the card's driver gives the sizes by the shape alone.
    #[test]
    fn the_driver_reads_no_address() {
        let Some(device) = device() else { return };
        for flags in [1, 2, 4, 5, 6] {
            for n in [1usize, 5, 40] {
                let ask = |vertices: u64, indices: u64| {
                    let g: Vec<_> =
                        (0..n).map(|i| triangles(vertices + 0x1_0000 * i as u64, indices, 50 + 7 * i as u32)).collect();
                    let mut info = Info::default();
                    // SAFETY: descriptions that live through the call.
                    unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&bottom(&g, flags), &mut info) };
                    (info.ResultDataMaxSizeInBytes, info.ScratchDataSizeInBytes, info.UpdateScratchDataSizeInBytes)
                };
                let sizes = ask(STAND_IN, 0x4000_0000);
                assert_ne!(sizes.0, 0);
                assert_eq!(sizes, ask(0x9_8765_0000, 0x1_2340_0000), "flags {flags}, {n} geometries");
            }
        }
    }

    /// `cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_an_ask_costs`
    #[test]
    #[ignore = "a measurement"]
    fn what_an_ask_costs() {
        let Some(device) = device() else { return };
        const TIMES: u32 = 20_000;
        // (The driver's first call sets it up.)
        let g = [triangles(STAND_IN, 0x4000_0000, 3)];
        let mut info = Info::default();
        // SAFETY: descriptions that live through the call.
        unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&bottom(&g, 6), &mut info) };
        for n in [1usize, 4, 16] {
            let g: Vec<_> = (0..n).map(|i| triangles(0, 0x4000_0000, 90 + i as u32)).collect();
            let later = (0..n).map(|i| (i, Later::Vertices));
            let began = std::time::Instant::now();
            for _ in 0..TIMES {
                let mut whole = g.clone();
                for (i, _) in later.clone() {
                    whole[i].Anonymous.Triangles.VertexBuffer.StartAddress = STAND_IN;
                }
                let mut info = Info::default();
                // SAFETY: descriptions that live through the call.
                unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&bottom(&whole, 6), &mut info) };
                std::hint::black_box(info);
            }
            let before = began.elapsed();
            let began = std::time::Instant::now();
            for _ in 0..TIMES {
                std::hint::black_box(sizes(&device, &bottom(&g, 6), &g, STAND_IN, later.clone()));
            }
            let after = began.elapsed();
            eprintln!("{n} geometries: {:.0} ns asked, {:.0} ns known", before.as_nanos() as f64 / f64::from(TIMES), after.as_nanos() as f64 / f64::from(TIMES));
        }
    }
}
