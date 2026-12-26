//! Tests: runs one of Ray Reconstruction's compute passes on the default adapter over textures
//! given texel by texel, and reads back what it wrote.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

/// A picture: its format, and the bytes of all texels row by row.
pub(super) struct Picture {
    pub format: DXGI_FORMAT,
    pub texels: Vec<u8>,
}

impl Picture {
    /// `texel(x, y)` gives a texel's bytes.
    pub fn of<const N: usize>(format: DXGI_FORMAT, [width, height]: [u32; 2], texel: impl Fn(u32, u32) -> [u8; N]) -> Picture {
        Picture { format, texels: (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| texel(x, y)).collect() }
    }
}

pub(super) enum Input {
    Texture(Picture),
    /// A texture or a raw buffer the title did not give: a null view.
    NoTexture,
    NoBuffer,
}

/// Runs `entry` of `source` (its constants at root parameter 0, inputs and then outputs in one table
/// at 1) over `size` in groups of `group` x `group`; the bytes each output holds after. `None` without a
/// device.
pub(super) fn run(source: &str, entry: &str, group: u32, size: [u32; 2], constants: &[u32], inputs: &[Input], outputs: &[Picture]) -> Option<Vec<Vec<u8>>> {
    let texels = (size[0] * size[1]) as usize;
    // SAFETY: plain creations and one list; everything lives until the fence says the device is done.
    unsafe {
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).ok()?;
        let device = device?;
        let code = super::compile_cs(source, entry).expect("compiled");
        let root = super::root_signature(&device, source, &code).expect("a root signature");
        let stage: ID3D12PipelineState = device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
            .expect("a pipeline");
        let one = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
        let make = |kind, desc: D3D12_RESOURCE_DESC, state| -> ID3D12Resource {
            let mut made = None;
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a resource");
            made.expect("a resource")
        };
        let row = (size[0] * 16).next_multiple_of(256) as usize;
        let each = (row * size[1] as usize).next_multiple_of(512);
        let buffer = |kind, state, count: usize| {
            make(kind, D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: (each * count.max(1)) as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: one,
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            }, state)
        };
        let pictures: Vec<&Picture> =
            inputs.iter().filter_map(|i| if let Input::Texture(p) = i { Some(p) } else { None }).chain(outputs).collect();
        let first_output = pictures.len() - outputs.len();
        let up = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, pictures.len());
        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, outputs.len());
        let mut to = std::ptr::null_mut();
        up.Map(0, None, Some(&mut to)).expect("mapped");
        let textures: Vec<ID3D12Resource> = pictures
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let wide = p.texels.len() / size[1] as usize;
                for (y, line) in p.texels.chunks_exact(wide).enumerate() {
                    std::ptr::copy_nonoverlapping(line.as_ptr(), to.cast::<u8>().add(i * each + y * row), wide);
                }
                make(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(size[0]),
                    Height: size[1],
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: p.format,
                    SampleDesc: one,
                    Flags: if i >= first_output { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                    ..Default::default()
                }, D3D12_RESOURCE_STATE_COPY_DEST)
            })
            .collect();
        up.Unmap(0, None);

        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let views: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: (inputs.len() + outputs.len()) as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .expect("a heap");
        let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: views.GetCPUDescriptorHandleForHeapStart().ptr + k * step };
        let mut next = textures.iter();
        for (k, input) in inputs.iter().enumerate() {
            match input {
                Input::Texture(_) => device.CreateShaderResourceView(next.next(), None, at(k)),
                Input::NoBuffer => super::write_raw_buffer_srv(&device, None, at(k)),
                Input::NoTexture => {
                    let none = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_UINT,
                        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
                    };
                    device.CreateShaderResourceView(None, Some(&none), at(k));
                }
            }
        }
        for (k, texture) in textures[first_output..].iter().enumerate() {
            device.CreateUnorderedAccessView(texture, None, None, at(inputs.len() + k));
        }

        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
        let whole = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            // (a borrowed pointer, alive through the copy)
            pResource: std::mem::transmute_copy(r),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let rows = |r: &ID3D12Resource, k: usize, format| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(r),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: (k * each) as u64,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: size[0], Height: size[1], Depth: 1, RowPitch: row as u32 },
                },
            },
        };
        for (k, (texture, picture)) in textures.iter().zip(&pictures).enumerate() {
            list.CopyTextureRegion(&whole(texture), 0, 0, 0, &rows(&up, k, picture.format), None);
            let after = if k >= first_output { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE };
            list.ResourceBarrier(&[crate::host::transition(texture, D3D12_RESOURCE_STATE_COPY_DEST, after)]);
        }
        list.SetDescriptorHeaps(&[Some(views.clone())]);
        list.SetComputeRootSignature(&root);
        list.SetPipelineState(&stage);
        list.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, views.GetGPUDescriptorHandleForHeapStart());
        list.Dispatch(size[0].div_ceil(group), size[1].div_ceil(group), 1);
        for (k, (texture, picture)) in textures[first_output..].iter().zip(outputs).enumerate() {
            list.ResourceBarrier(&[crate::host::transition(texture, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&rows(&back, k, picture.format), 0, 0, 0, &whole(texture), None);
        }
        list.Close().expect("closed");
        queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        queue.Signal(&fence, 1).expect("signalled");
        fence.SetEventOnCompletion(1, Default::default()).expect("waited");
        let mut from = std::ptr::null_mut();
        back.Map(0, None, Some(&mut from)).expect("mapped");
        let read = outputs.iter().enumerate().map(|(k, p)| {
            let wide = p.texels.len() / size[1] as usize;
            (0..size[1] as usize)
                .flat_map(|y| std::slice::from_raw_parts(from.cast::<u8>().add(k * each + y * row), wide).to_vec())
                .collect::<Vec<u8>>()
        });
        let read: Vec<_> = read.collect();
        debug_assert!(read.iter().zip(outputs).all(|(r, p)| r.len() == p.texels.len() && p.texels.len() % texels == 0));
        Some(read)
    }
}

/// The numbers a half-float picture holds at a texel.
pub(super) fn halves(bytes: &[u8], width: u32, [x, y]: [u32; 2], components: usize) -> Vec<f32> {
    let at = (y * width + x) as usize * components * 2;
    bytes[at..at + components * 2].chunks_exact(2).map(|b| half(u16::from_le_bytes([b[0], b[1]]))).collect()
}

fn half(bits: u16) -> f32 {
    let (sign, exponent, mantissa) = (if bits >> 15 == 1 { -1.0 } else { 1.0 }, i32::from(bits >> 10 & 31), f32::from(bits & 1023));
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}
