//! Root constant buffers in the pixel stage of a mesh pipeline: each draw reads its own constants.
//!
//! On NVIDIA a pixel program behind a mesh program now and then gets the constants of an earlier
//! draw, where the row it loads is one its code names (`super::shader::USER_ZERO` says what is known
//! of it). The tables' constants were bound so on 2026-12-23 (`LARP_ROOT_CONSTANTS`), and the title
//! showed lights that flash and a car with another car's number plate. The forms a program may have
//! now read no such row ([`no_row_of_a_root_constant_buffer_is_one_the_driver_knows`]).
//!
//! On the card ([`card`]), two tests on one rig, a grid of tiles whose draws differ in nothing but
//! their constants, whose value says which draw they are of:
//! - the forms of now give every tile its own constants (always run);
//! - the form of then does not on an NVIDIA card (ignored unless asked for: it shows the driver's
//!   fault, not one of ours, and a driver without it fails the test). Run it first: it says whether
//!   the rig can show the fault at all, without which the other test says nothing.
//!
//! What no rig can say, whether the title's own programs meet the fault, is
//! `LARP_ROOT_ROWS_PROBE=1`'s to say (`super::root_rows_probe`).

use super::container::{SigElement, signature};
use super::{HostShader, lower, validator};
use crate::native::{HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
use crate::{io, ir, resource, structure};

/// How a program reads the root constant buffers of its tables' constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// At the rows its code names, as on 2026-12-23.
    Named,
    /// At those plus the host's zero (`LARP_ROOT_CONSTANTS_IN_PLACE=0`, on NVIDIA).
    Zero,
    /// At those plus the rows the buffer begins before its view.
    InPlace,
}

/// `f` with the translations of this thread in `form`, for a host that is NVIDIA's or not.
fn in_form<R>(form: Form, nvidia: bool, f: impl FnOnce() -> R) -> R {
    super::TEST_ROOTED_CONSTANTS.set(Some(true));
    super::TEST_ROOTED_IN_PLACE.set(Some(form == Form::InPlace));
    lower::TEST_ROWS_NAMED.set(form == Form::Named);
    lower::TEST_HOST_NVIDIA.set(Some(nvidia));
    let out = f();
    lower::TEST_HOST_NVIDIA.set(None);
    lower::TEST_ROWS_NAMED.set(false);
    super::TEST_ROOTED_IN_PLACE.set(None);
    super::TEST_ROOTED_CONSTANTS.set(None);
    out
}

/// What the console's pixel program puts out in each of its four targets: a row of 16 bytes of a
/// constant view of its table, (entry, row).
type Reads = [(u32, u32); 4];
/// Four rows of one view.
const ONE_VIEW: Reads = [(0, 0), (0, 3), (0, 7), (0, 12)];
/// A row of each of four views.
const FOUR_VIEWS: Reads = [(0, 2), (1, 0), (2, 9), (3, 5)];

/// The console's program: a table in user data 0 (`s0`), whose entries of 32 bytes are constant
/// views.
fn pixel_program(reads: &Reads) -> NativeProgram {
    /// SMEM `op s[dst..], s[base..], offset` (soffset: none).
    const fn smem(op: u32, dst: u32, base: u32, offset: u32) -> [u32; 2] {
        [0x3D << 26 | op << 18 | dst << 6 | base >> 1, 125 << 25 | offset]
    }
    // s_mov_b32 s1, 0
    let mut words = vec![0xBE80_0000 | 1 << 16 | 0x03 << 8 | 128];
    for (k, &(entry, row)) in (0u32..).zip(reads) {
        words.extend(smem(0x02, 4 + 4 * k, 0, 32 * entry)); // s_load_dwordx4 s[4+4k:7+4k], s[0:1], 32 entry
        words.extend(smem(0x0A, 20 + 4 * k, 4 + 4 * k, 16 * row)); // s_buffer_load_dwordx4 s[20+4k:23+4k], ..
    }
    for v in 0..16 {
        words.push(0x3F << 25 | v << 17 | 0x01 << 9 | (20 + v)); // v_mov_b32 v<v>, s<20+v>
    }
    for k in 0..4u32 {
        let last = if k == 3 { 0x1800 } else { 0 }; // done vm
        words.push(0xF800_000F | k << 4 | last); // exp mrt<k> v<4k>, v<4k+1>, v<4k+2>, v<4k+3>
        words.push((0..4).fold(0, |all, c| all | (4 * k + c) << (8 * c)));
    }
    words.push(0xBF81_0000); // s_endpgm
    let mut entries: Vec<u32> = reads.iter().map(|r| r.0).collect();
    entries.sort_unstable();
    entries.dedup();
    let used = entries.into_iter().map(|entry| UsedResource {
        kind: ResourceType::Cbv,
        root: RootType::Table,
        table_offset_dwords: 8 * entry,
        lower_bound: entry,
        stride: 0,
        dwords: 4,
        user_data: 0,
        slot: 0,
    });
    NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 16,
        layout: vec![RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 0, slot: 0 }],
        used: used.collect(),
        io: StageIo::Ps { inputs: Vec::new(), input_addr: 0, db_shader_control: 0, cb_shader_mask: 0xFFFF, patches: Vec::new() },
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// The program's targets: four of four floats.
fn targets() -> Vec<SigElement> {
    (0..4)
        .map(|k| SigElement {
            name: "SV_Target".into(),
            index: k,
            kind: 16,
            comp: 9,
            interp: 0,
            row: Some(k),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        })
        .collect()
}

/// [`pixel_program`], translated as the title's are (`super::emit`).
fn translated(reads: &Reads) -> HostShader {
    let native = pixel_program(reads);
    let outputs = signature(&targets(), false);
    let parts = vec![crate::Part { fourcc: crate::FourCC::OSG1, offset: 0, data: &outputs }];
    let c = crate::Container { digest: [0; 16], version: (0, 0), size: 0, parts, raw: &[] };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, &native).expect("io::raise");
    let shader = super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        v.validate(&mut shader.dxil.clone()).expect("DXIL validation failed");
    }
    shader
}

/// Every load of a root constant buffer, in the lowered program before its clean-up (which cannot
/// take a number of the host's away): at a row plus a number the host sets at each draw, in the
/// forms of now, wherever the fault was seen (NVIDIA) and in place everywhere. The control: in the
/// form of 2026-12-23 the rows stand in the code.
#[test]
fn no_row_of_a_root_constant_buffer_is_one_the_driver_knows() {
    let rows = |form, nvidia, reads: &Reads| -> Vec<(i64, bool)> {
        let native = pixel_program(reads);
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        let parts = lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: targets(),
            prims: Vec::new(),
            mesh_stride: 0,
        };
        let lowered = in_form(form, nvidia, || lower::lower(&parts)).expect("lower");
        lowered.rooted_rows.iter().map(|&(row, added)| (row, added.is_some())).collect()
    };
    for reads in [ONE_VIEW, FOUR_VIEWS] {
        let mut named: Vec<i64> = reads.iter().map(|r| i64::from(r.1)).collect();
        named.sort_unstable();
        for (form, nvidia, hidden) in [
            (Form::InPlace, true, true),
            (Form::InPlace, false, true),
            (Form::Zero, true, true),
            // (Another card's driver reads the rows its programs name.)
            (Form::Zero, false, false),
            (Form::Named, true, false),
        ] {
            let mut got = rows(form, nvidia, &reads);
            got.sort_unstable();
            let want: Vec<(i64, bool)> = named.iter().map(|&row| (row, hidden)).collect();
            assert_eq!(got, want, "{form:?}, nvidia {nvidia}, {reads:?}");
        }
    }
}

/// `LARP_ROOT_ROWS_PROBE=1`: each row the code names is loaded a second time, at that row plus the
/// host's zero.
#[test]
fn the_probe_reads_every_row_named_and_unknown() {
    super::TEST_ROOT_ROWS_PROBE.set(Some(true));
    let shader = in_form(Form::Named, true, || translated(&ONE_VIEW));
    super::TEST_ROOT_ROWS_PROBE.set(None);
    let plain = in_form(Form::Named, true, || translated(&ONE_VIEW));
    assert_eq!(shader.root_cbvs, plain.root_cbvs);
    let zero = |s: &HostShader| s.user_data.iter().any(|u| u.root == RootType::Other(super::USER_ZERO));
    assert!(zero(&shader), "{:?}", shader.user_data);
    let stores = |s: &HostShader| {
        lower::int_image_load_tests::dxil_names(&s.dxil).iter().filter(|n| n.starts_with("dx.op.rawBufferStore")).count()
    };
    assert_eq!((stores(&shader), stores(&plain)), (1, 0), "the report's store");
}

/// The rig.
#[cfg(windows)]
mod card {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::Interface;

    use super::super::bitcode::{Attr, Cast, Term};
    use super::super::buffer_tests::gpu;
    use super::super::host::{GPU_TEST_LOCK, Host, stub_ps};
    use super::super::shader::{Mesh, Shader};
    use super::super::{HostShader, ROOT_CBV_SPACE, SLOT_DIRECT_BASE, USER_DATA_SPACE, USER_DIRECT_ROWS, USER_ZERO};
    use super::{FOUR_VIEWS, Form, ONE_VIEW, Reads, in_form, translated};
    use crate::native::{HwStage, RootType};

    /// The picture: a tile a draw.
    const TILE: u32 = 8;
    const ACROSS: u32 = 64;
    const DOWN: u32 = 32;
    const DRAWS: u32 = ACROSS * DOWN;
    /// Constant views a draw has, each in a piece of the buffer of its own.
    const VIEWS: u32 = 4;
    const PIECE: u32 = 512;
    /// Rows of a view.
    const ROWS: u32 = 13;
    /// Times the picture is drawn, in submissions of their own, on a card (WARP: once).
    const ROUNDS: usize = 8;
    /// What the buffer holds outside its views.
    const NOBODYS: f32 = -5.0;

    /// The number at component `c` of row `row` of view `entry` of draw `n`: it says whose it is.
    fn number(n: u32, entry: u32, row: u32, c: u32) -> f32 {
        ((n * VIEWS + entry) * 64 + row * 4 + c + 1) as f32
    }

    /// The rows by which view `entry` of draw `n` begins after 256 bytes: every number of them.
    fn early(form: Form, n: u32, entry: u32) -> u32 {
        if form == Form::InPlace { (n * 5 + entry * 3) % 16 } else { 0 }
    }

    /// How the draws are made.
    #[derive(Debug, Clone, Copy)]
    struct Way {
        /// The programs, one after the other, each for `each` draws.
        programs: &'static [Reads],
        each: u32,
        /// Each draw by `ExecuteIndirect` of one `DispatchMesh`, as most of the title's are.
        indirect: bool,
        /// What the root signature says of the constants (the layer: `DATA_VOLATILE`).
        flags: D3D12_ROOT_DESCRIPTOR_FLAGS,
    }

    fn ways() -> Vec<Way> {
        let mut ways = Vec::new();
        let programs: [(&'static [Reads], u32); 4] =
            [(&[ONE_VIEW], DRAWS), (&[FOUR_VIEWS], DRAWS), (&[ONE_VIEW, FOUR_VIEWS], 1), (&[ONE_VIEW, FOUR_VIEWS], 5)];
        for (programs, each) in programs {
            for indirect in [false, true] {
                for flags in [D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC_WHILE_SET_AT_EXECUTE] {
                    ways.push(Way { programs, each, indirect, flags });
                }
            }
        }
        ways
    }

    /// The numbers of the pictures that are not their draw's own.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    struct Wrong {
        /// Those of a draw before it, of one after it.
        before: u64,
        after: u64,
        /// Another row or view of its own draw, or no view's.
        other: u64,
        /// The draws with one.
        draws: u64,
    }

    impl Wrong {
        fn numbers(&self) -> u64 {
            self.before + self.after + self.other
        }
    }

    /// A mesh program of one thread that makes the rectangle its four root constants name
    /// (x0, y0, x1, y1).
    fn tile_mesh() -> HostShader {
        let mut s = Shader::new(false);
        s.threads = Some([1, 1, 1]);
        s.mesh = Some(Mesh { max_vertices: 4, max_primitives: 2, topology: 2 });
        s.outputs.push(super::SigElement {
            name: "SV_Position".into(),
            index: 0,
            kind: 3,
            comp: 9,
            interp: 4,
            row: Some(0),
            col: 0,
            cols: 4,
            usage: 15,
            half: false,
        });
        s.user_data = 4;
        let b = s.entry;
        let (void, f32t, ret) = (s.t.void, s.t.f32, s.t.cbuf_ret);
        let constants = s.user_data_handle();
        let zero = s.m.i32(0);
        let row = s.op(b, "cbufferLoadLegacy.i32", Attr::ReadOnly, ret, 59, &[constants, zero]);
        let sides: Vec<_> = (0..4)
            .map(|c| {
                let bits = s.m.extract(b, row, c);
                s.m.cast(b, Cast::Bitcast, bits, f32t)
            })
            .collect();
        let (four, two) = (s.m.i32(4), s.m.i32(2));
        s.op(b, "setMeshOutputCounts", Attr::NoUnwind, void, 168, &[four, two]);
        let (depth, w) = (s.m.f32(0.5f32.to_bits()), s.m.f32(1f32.to_bits()));
        for v in 0..4u32 {
            let at = s.m.i32(v);
            let place = [sides[if v & 1 == 0 { 0 } else { 2 }], sides[if v & 2 == 0 { 1 } else { 3 }], depth, w];
            for (c, value) in (0u8..).zip(place) {
                let c = s.m.i8(c);
                s.op(b, "storeVertexOutput.f32", Attr::NoUnwind, void, 171, &[zero, zero, c, value, at]);
            }
        }
        for (primitive, corners) in [(0, [0, 1, 2]), (1, [2, 1, 3])] {
            let args = [primitive, corners[0], corners[1], corners[2]].map(|x| s.m.i32(x));
            s.op(b, "emitIndices", Attr::NoUnwind, void, 169, &args);
        }
        s.m.terminate(b, Term::Ret);
        HostShader { stage: HwStage::Ms, dxil: s.finish(), ..stub_ps() }
    }

    /// The root signature of the rig: the mesh stage's four constants, the pixel stage's user data,
    /// and its root constant buffers `b128`.. with `flags`, as `larp-gpu`'s `pipeline::host`
    /// declares them (each stage's its own).
    fn root_signature(host: &Host, words: u32, flags: D3D12_ROOT_DESCRIPTOR_FLAGS) -> Result<ID3D12RootSignature, String> {
        let constants = |words, visibility| D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: USER_DATA_SPACE, Num32BitValues: words },
            },
            ShaderVisibility: visibility,
        };
        let mut params = vec![constants(4, D3D12_SHADER_VISIBILITY_MESH), constants(words, D3D12_SHADER_VISIBILITY_PIXEL)];
        params.extend((0..VIEWS).map(|k| D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: u32::from(SLOT_DIRECT_BASE) + k,
                    RegisterSpace: ROOT_CBV_SPACE,
                    Flags: flags,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        }));
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                    NumParameters: params.len() as u32,
                    pParameters: params.as_ptr(),
                    Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
                    ..Default::default()
                },
            },
        };
        let say = |e: windows::core::Error| format!("the root signature: {e}");
        // SAFETY: the description points at live arrays.
        unsafe {
            let (mut blob, mut error) = (None, None);
            D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)).map_err(say)?;
            let blob: ID3DBlob = blob.ok_or("no root signature")?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            host.device.CreateRootSignature(0, bytes).map_err(say)
        }
    }

    fn resource(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource, String> {
        let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: valid descriptions and out pointer.
        unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }.map_err(|e| e.to_string())?;
        made.ok_or_else(|| "a resource".to_owned())
    }

    fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64) -> Result<ID3D12Resource, String> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let state = if heap == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COPY_DEST };
        resource(device, heap, &desc, state)
    }

    fn uploaded<T: Copy>(device: &ID3D12Device, values: &[T]) -> Result<ID3D12Resource, String> {
        let b = buffer(device, D3D12_HEAP_TYPE_UPLOAD, size_of_val(values) as u64)?;
        let mut to = std::ptr::null_mut();
        // SAFETY: a mapped upload buffer of the values' size.
        unsafe {
            b.Map(0, None, Some(&mut to)).map_err(|e| e.to_string())?;
            std::ptr::copy_nonoverlapping(values.as_ptr(), to.cast::<T>(), values.len());
            b.Unmap(0, None);
        }
        Ok(b)
    }

    /// The picture drawn `rounds` times in `form`, `way`: the numbers in it that are not their
    /// draw's own.
    fn drawn(host: &Host, form: Form, way: &Way, rounds: usize) -> Result<Wrong, String> {
        let say = |e: windows::core::Error| {
            // SAFETY: a call on a live device.
            let gone = unsafe { host.device.GetDeviceRemovedReason() };
            format!("{e} (the device: {gone:?})")
        };
        let device = &host.device;
        let mesh = tile_mesh();
        let programs: Vec<HostShader> = way.programs.iter().map(|reads| in_form(form, true, || translated(reads))).collect();
        for (program, reads) in programs.iter().zip(way.programs) {
            // (the program is the one this test is about)
            let mut entries: Vec<u32> = reads.iter().map(|r| r.0).collect();
            entries.dedup();
            assert_eq!(program.root_cbvs.len(), entries.len(), "{:?}", program.root_cbvs);
            assert!(program.root_srvs.is_empty() && program.root_uavs.is_empty(), "{:?}", program.root_srvs);
            assert!(program.direct_constants.iter().all(|d| d.end <= 16 * ROWS), "{:?}", program.direct_constants);
        }
        let words = programs.iter().map(|p| p.user_data_dwords()).max().unwrap_or(0).max(4);
        let root = root_signature(host, words, way.flags)?;
        let pipelines = programs.iter().map(|p| host.mesh_pipeline_with(&root, &mesh.dxil, &p.dxil)).collect::<Result<Vec<_>, _>>()?;

        // Each draw's views, in pieces of the buffer that lie apart.
        let mut constants = vec![NOBODYS; (DRAWS * VIEWS * PIECE / 4) as usize];
        for n in 0..DRAWS {
            for entry in 0..VIEWS {
                let first = (n * VIEWS + entry) * PIECE / 4 + 4 * early(form, n, entry);
                for row in 0..ROWS {
                    for c in 0..4 {
                        constants[(first + 4 * row + c) as usize] = number(n, entry, row, c);
                    }
                }
            }
        }
        let constants = uploaded(device, &constants)?;
        let arguments = uploaded(device, &[1u32; 3])?;

        let (width, height) = (ACROSS * TILE, DOWN * TILE);
        let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let pitch = (16 * width).next_multiple_of(256);
        let picture = u64::from(pitch * height);
        let (drawing, reading) = (D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE);
        let texture = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let targets = (0..4).map(|_| resource(device, D3D12_HEAP_TYPE_DEFAULT, &texture, drawing)).collect::<Result<Vec<_>, _>>()?;
        let back = buffer(device, D3D12_HEAP_TYPE_READBACK, 4 * picture)?;

        let mut wrong = Wrong::default();
        // SAFETY: D3D12 calls on live objects with valid descriptions; everything the list names
        // outlives its execution (waited for in each round).
        unsafe {
            let direct = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: direct, ..Default::default() }).map_err(say)?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(say)?;
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 4,
                    ..Default::default()
                })
                .map_err(say)?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
            let first = heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let views: Vec<_> = (0..4).map(|k| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first + k * step }).collect();
            for (target, &view) in targets.iter().zip(&views) {
                device.CreateRenderTargetView(target, None, view);
            }
            let argument = [D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, ..Default::default() }];
            let command = D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: 12,
                NumArgumentDescs: 1,
                pArgumentDescs: argument.as_ptr(),
                NodeMask: 0,
            };
            let mut signature: Option<ID3D12CommandSignature> = None;
            device.CreateCommandSignature(&command, None::<&ID3D12RootSignature>, &mut signature).map_err(say)?;
            let signature = signature.ok_or("a command signature")?;

            for round in 0..rounds {
                let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(direct).map_err(say)?;
                let list: ID3D12GraphicsCommandList6 = device.CreateCommandList(0, direct, &alloc, None).map_err(say)?;
                if round != 0 {
                    let again: Vec<_> = targets.iter().map(|t| transition(t, reading, drawing)).collect();
                    list.ResourceBarrier(&again);
                }
                list.SetGraphicsRootSignature(&root);
                list.OMSetRenderTargets(4, Some(views.as_ptr()), false, None);
                for &view in &views {
                    list.ClearRenderTargetView(view, &[NOBODYS; 4], None);
                }
                list.RSSetViewports(&[D3D12_VIEWPORT { Width: width as f32, Height: height as f32, MaxDepth: 1.0, ..Default::default() }]);
                list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }]);
                let at = constants.GetGPUVirtualAddress();
                let mut set = usize::MAX;
                for n in 0..DRAWS {
                    let which = (n / way.each) as usize % programs.len();
                    let program = &programs[which];
                    if set != which {
                        list.SetPipelineState(&pipelines[which]);
                        set = which;
                    }
                    let (x, y) = (n % ACROSS, n / ACROSS);
                    let across = |x: u32| x as f32 * 2.0 / ACROSS as f32 - 1.0;
                    let down = |y: u32| 1.0 - y as f32 * 2.0 / DOWN as f32;
                    let sides = [across(x), down(y), across(x + 1), down(y + 1)];
                    list.SetGraphicsRoot32BitConstants(0, 4, sides.as_ptr().cast(), 0);
                    let mut user = vec![0u32; words as usize];
                    for u in &program.user_data {
                        user[u.index as usize] = match u.root {
                            RootType::Other(USER_ZERO) | RootType::Table => 0,
                            RootType::Other(USER_DIRECT_ROWS) if u.dword == 0 => program
                                .direct_constants
                                .iter()
                                .fold(0, |all, d| all | early(form, n, d.entry) << (4 * u32::from(d.root_slot - SLOT_DIRECT_BASE))),
                            other => return Err(format!("user data {other:?} not set by this rig")),
                        };
                    }
                    list.SetGraphicsRoot32BitConstants(1, words, user.as_ptr().cast(), 0);
                    for d in &program.direct_constants {
                        // (the 256 bytes the view begins in)
                        let piece = u64::from((n * VIEWS + d.entry) * PIECE);
                        list.SetGraphicsRootConstantBufferView(2 + u32::from(d.root_slot - SLOT_DIRECT_BASE), at + piece);
                    }
                    if way.indirect {
                        list.ExecuteIndirect(&signature, 1, &arguments, 0, None, 0);
                    } else {
                        list.DispatchMesh(1, 1, 1);
                    }
                }
                let read: Vec<_> = targets.iter().map(|t| transition(t, drawing, reading)).collect();
                list.ResourceBarrier(&read);
                for (k, target) in (0u64..).zip(&targets) {
                    let from = D3D12_TEXTURE_COPY_LOCATION {
                        // SAFETY: borrowed pointers the copy never releases.
                        pResource: std::mem::transmute_copy(target),
                        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                    };
                    let to = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&back),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                                Offset: k * picture,
                                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: width, Height: height, Depth: 1, RowPitch: pitch },
                            },
                        },
                    };
                    list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                }
                list.Close().map_err(say)?;
                queue.ExecuteCommandLists(&[Some(list.cast().map_err(say)?)]);
                let done = round as u64 + 1;
                queue.Signal(&fence, done).map_err(say)?;
                let start = std::time::Instant::now();
                while fence.GetCompletedValue() < done {
                    device.GetDeviceRemovedReason().map_err(say)?;
                    if start.elapsed().as_secs() > 60 {
                        return Err("the draws did not complete".to_owned());
                    }
                    std::thread::yield_now();
                }
                // (A removed device's fences say all is done.)
                device.GetDeviceRemovedReason().map_err(say)?;
                let mut from = std::ptr::null_mut();
                back.Map(0, None, Some(&mut from)).map_err(say)?;
                // (four targets of `picture` bytes, floats of four)
                let floats = picture as usize / 4;
                count(std::slice::from_raw_parts(from.cast::<f32>(), 4 * floats), pitch as usize / 4, floats, way, &mut wrong);
                back.Unmap(0, None);
            }
        }
        Ok(wrong)
    }

    fn transition(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: a borrowed pointer the barrier never releases.
                    pResource: unsafe { std::mem::transmute_copy(r) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: from,
                    StateAfter: to,
                }),
            },
        }
    }

    /// Adds to `wrong` the numbers of four `pictures` (each of `picture` floats, `pitch` a line)
    /// that are not their draw's own.
    fn count(pictures: &[f32], pitch: usize, picture: usize, way: &Way, wrong: &mut Wrong) {
        for n in 0..DRAWS {
            let reads = &way.programs[(n / way.each) as usize % way.programs.len()];
            let (left, top) = ((n % ACROSS * TILE) as usize, (n / ACROSS * TILE) as usize);
            let before = wrong.numbers();
            for (k, &(entry, row)) in reads.iter().enumerate() {
                for y in top..top + TILE as usize {
                    let line = &pictures[k * picture + y * pitch..][4 * left..][..4 * TILE as usize];
                    for (i, &got) in line.iter().enumerate() {
                        if got == number(n, entry, row, i as u32 % 4) {
                            continue;
                        }
                        let of = if got >= 1.0 { Some((got as u32 - 1) / 64 / VIEWS) } else { None };
                        match of {
                            Some(of) if of < n => wrong.before += 1,
                            Some(of) if of > n && of < DRAWS => wrong.after += 1,
                            _ => wrong.other += 1,
                        }
                    }
                }
            }
            wrong.draws += u64::from(wrong.numbers() != before);
        }
    }

    /// What a picture's count says of its numbers: the count can fail.
    #[test]
    fn the_count_tells_whose_a_number_is() {
        let (pitch, picture) = ((ACROSS * TILE * 4) as usize, (ACROSS * TILE * 4 * DOWN * TILE) as usize);
        let way = Way { programs: &[ONE_VIEW], each: DRAWS, indirect: false, flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE };
        let mut pictures = vec![0f32; 4 * picture];
        for (at, p) in pictures.iter_mut().enumerate() {
            let (k, y, x) = (at / picture, at % picture / pitch, at % pitch);
            let n = y as u32 / TILE * ACROSS + x as u32 / 4 / TILE;
            *p = number(n, ONE_VIEW[k].0, ONE_VIEW[k].1, x as u32 % 4);
        }
        let counted = |pictures: &[f32]| {
            let mut wrong = Wrong::default();
            count(pictures, pitch, picture, &way, &mut wrong);
            wrong
        };
        assert_eq!(counted(&pictures), Wrong::default());
        // Draw 1's first pixel: of draw 0, of draw 2, another row of its own, nobody's.
        let at = 4 * TILE as usize;
        pictures[at] = number(0, 0, 0, 0);
        pictures[at + 1] = number(2, 0, 0, 1);
        pictures[at + 2] = number(1, 0, 3, 2);
        pictures[at + 3] = NOBODYS;
        assert_eq!(counted(&pictures), Wrong { before: 1, after: 1, other: 2, draws: 1 });
    }

    /// `form`, every way, on `host`: the numbers wrong in all.
    fn all_ways(label: &str, host: &Host, form: Form, rounds: usize) -> u64 {
        let mut all = 0;
        for way in ways() {
            let wrong = drawn(host, form, &way, rounds).unwrap_or_else(|e| panic!("{label}, {form:?}, {way:?}: {e}"));
            eprintln!(
                "{label}, {form:?}: {} views a program, another program each {} draws, {}, flags {}: {wrong:?} of {} numbers",
                way.programs.iter().map(|p| p.iter().map(|r| r.0).max().map_or(0, |e| e + 1).to_string()).collect::<Vec<_>>().join("/"),
                way.each,
                if way.indirect { "ExecuteIndirect" } else { "DispatchMesh" },
                way.flags.0,
                rounds as u64 * u64::from(DRAWS * TILE * TILE) * 16,
            );
            all += wrong.numbers();
        }
        all
    }

    /// Every draw reads its own constants, in both forms a program may have now.
    #[test]
    fn rows_the_driver_cannot_know_are_each_draws_own_on_the_card() {
        let _one = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let host = match gpu::device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            for form in [Form::InPlace, Form::Zero] {
                let wrong = all_ways(label, &host, form, if warp { 1 } else { ROUNDS });
                assert_eq!(wrong, 0, "{label}: {form:?} gives a draw another's constants");
            }
            ran += 1;
        }
        assert!(ran > 0, "no SM 6.6 device");
    }

    /// The driver's fault itself: at the rows the code names, as the tables' constants were read on
    /// 2026-12-23, some draw on an NVIDIA card gets the constants of an earlier one.
    #[test]
    #[ignore = "shows a fault of NVIDIA's driver, not of ours: a card or driver without it fails"]
    fn rows_the_code_names_are_an_earlier_draws_on_an_nvidia_card() {
        let _one = GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = gpu::device(false).expect("a card");
        let wrong = all_ways("hardware", &host, Form::Named, ROUNDS);
        assert!(
            wrong > 0,
            "this rig does not show the fault on this driver: it says nothing of the forms of now either \
             (LARP_ROOT_ROWS_PROBE=1 asks the title's own programs)"
        );
    }
}
