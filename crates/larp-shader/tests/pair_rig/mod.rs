//! Runs a title program's translation and the replacement written for it on the same inputs,
//! through the translation's own bindings, on the host card; and times both in turns.
//!
//! `LARP_PAIR_CONSOLE`: the folder of console containers (`<hash>.compute.cdxil`).
//! `LARP_PAIR_NATIVE`: the compiled replacements (`target/shader-replace` of a build).
//! `LARP_PAIR_TIME=1`: the times too. Without the folders nothing is compared, and it says so.
#![allow(dead_code)]

use larp_shader::RootType;
use larp_shader::emit::host::Host;
use larp_shader::emit::{self, HostShader};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

/// The checker's records (`crates/larp-gpu/tests/ncheck/mod.rs`): every [`Rig::run`] and
/// [`timed`] is counted there, whatever the test asserts itself.
#[path = "../../../larp-gpu/tests/ncheck/mod.rs"]
pub mod ncheck;

thread_local! {
    /// By a container's length and hash: the program whose translation it is, or the program
    /// and form of a replacement ([`pair`] fills it).
    static CODE: std::cell::RefCell<std::collections::HashMap<(usize, u64), (String, Option<String>)>> = std::cell::RefCell::new(std::collections::HashMap::new());
    /// The largest dispatch (in groups) the rig timed by itself, by program and form, and how often.
    static AUTOTIMED: std::cell::RefCell<std::collections::HashMap<(String, String), (u64, u32)>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

fn code_print(dxil: &[u8]) -> (usize, u64) {
    (dxil.len(), dxil.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)))
}

/// The view heap of the layer's default layout (`view_heap_layout.hlsli`).
const HEAP_VIEWS: u32 = 1_000_000;
const NULL_SLOT: u32 = HEAP_VIEWS - 1;
const TITLE_LIMIT: u32 = NULL_SLOT - 1 - (1 << 17) - (1 << 18);
/// Where the views placed in title memory are read ([`emit::heap_view_slot`]).
const HEAP_VIEW_SLOT: u32 = TITLE_LIMIT + 1;
/// What lies around the views of a displaced run.
const JUNK: u32 = 0x7fc0_dead;

fn folders() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let console = std::env::var_os("LARP_PAIR_CONSOLE")?;
    let native = std::env::var_os("LARP_PAIR_NATIVE")?;
    Some((console.into(), native.into()))
}

/// A replacement's containers by form: `plain` reads every constant view through the lists,
/// `direct` (`table_constants.hlsli`; only of a source that names such views) reads them
/// through root SRVs, as the translation it is compared with does. Other folders of the
/// replacements' folder that hold the program are forms too.
pub struct Native(Vec<(&'static str, Vec<u8>)>);

impl Native {
    pub fn forms(&self) -> impl Iterator<Item = (&'static str, &[u8])> {
        self.0.iter().map(|(form, dxil)| (*form, &dxil[..]))
    }
}

/// The translation of `hash` as this card gets it, and the replacement.
pub fn pair(hash: &str) -> Option<(HostShader, Native)> {
    let Some((console, native)) = folders() else {
        eprintln!("native_pair: LARP_PAIR_CONSOLE and LARP_PAIR_NATIVE are not set, nothing compared");
        return None;
    };
    emit::set_host_max_wave(32);
    emit::set_host_nvidia(true);
    emit::set_view_heap_limit(NULL_SLOT);
    emit::set_view_title_limit(TITLE_LIMIT);
    let container = std::fs::read(console.join(format!("{hash}.compute.cdxil"))).expect("the console container");
    let mut translation = emit::translate(&container).expect("the program translates");
    ncheck::made(hash, "compute", translation.root_cbvs.len(), translation.root_srvs.len(), translation.direct_constants.len());
    // The translation has its constant views as root constant buffers (`LARP_ROOT_CONSTANTS`), a
    // replacement's direct form as root SRVs of the same slots: the root signature gets both.
    for slot in translation.root_cbvs.clone() {
        if emit::is_direct_constant_slot(slot) && !translation.root_srvs.contains(&slot) {
            translation.root_srvs.push(slot);
        }
    }
    let file = format!("{hash}.compute.dxil");
    let mut forms = vec![("plain", std::fs::read(native.join(&file)).expect("the replacement's container"))];
    // (`direct`, and any other way of writing it that is to be compared: a folder each.)
    for folder in std::fs::read_dir(&native).expect("the replacements' folder").flatten() {
        let form = folder.file_name().to_string_lossy().into_owned();
        if form.starts_with("heap-") {
            continue; // compiled for another heap than the rig's
        }
        if let Ok(dxil) = std::fs::read(folder.path().join(&file)) {
            forms.push((form.leak(), dxil));
        }
    }
    eprintln!(
        "{hash}: user data {:?}; root CBVs {:?}, SRVs {:?}, UAVs {:?}; translation {} B, replacement {:?} B",
        translation.user_data,
        translation.root_cbvs,
        translation.root_srvs,
        translation.root_uavs,
        translation.dxil.len(),
        forms.iter().map(|f| (f.0, f.1.len())).collect::<Vec<_>>()
    );
    CODE.with_borrow_mut(|m| {
        for (form, dxil) in &forms {
            m.insert(code_print(dxil), (hash.to_owned(), Some((*form).to_owned())));
        }
        // (last: a replacement that is the translation's own bytes would be no candidate)
        m.insert(code_print(&translation.dxil), (hash.to_owned(), None));
    });
    Some((translation, Native(forms)))
}

pub struct Xorshift(pub u64);
impl Xorshift {
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
}

pub fn words(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// What a view-heap slot shows.
pub enum View {
    /// A typed shader resource view, `R32_UINT`, of these dwords.
    Read(Vec<u32>),
    /// A typed unordered view, `R32_UINT`, of this many dwords of `fill`; read back.
    Write(u32, u32),
    /// A typed unordered view, `R32_UINT`, of these dwords, to load from and store into; read back.
    Filled(Vec<u32>),
    /// A raw unordered view of these dwords; read back.
    Raw(Vec<u32>),
    /// A raw shader resource view of these dwords.
    RawRead(Vec<u32>),
    /// A constant view of these dwords, read as a raw view (it begins on 16 bytes).
    Constants(Vec<u32>),
    /// A texture of four floats a texel, this wide and high, to load from.
    Texture([u32; 2], Vec<[f32; 4]>),
    /// The same with mips: the largest level's size, and each level's texels.
    Mips([u32; 2], Vec<Vec<[f32; 4]>>),
    /// The same to store into, zeros before; read back (the floats' bits, row by row).
    TextureOut([u32; 2]),
    /// The same with these texels before: to load from and store into.
    TextureFilled([u32; 2], Vec<[f32; 4]>),
    /// A texture of whole numbers of 1, 2 or 4 bytes, or of two of 4 (8), this wide and high, to
    /// load from.
    Whole(u32, [u32; 2], Vec<u32>),
    /// The same to load from and store into, with these before; read back, one dword a texel.
    WholeOut(u32, [u32; 2], Vec<u32>),
    /// The same with a depth.
    VolumeOut(u32, [u32; 3], Vec<u32>),
    /// A texture of one float a texel (`R32_FLOAT`, which a comparison sampler takes), to sample from.
    Depth([u32; 2], Vec<f32>),
    /// An array of textures of four floats a texel: this wide, this high, this many layers; to
    /// store into, zeros before; read back (the floats' bits, layer by layer, row by row).
    LayersOut([u32; 3]),
}

/// The format of a texture's texels, and their bytes.
#[derive(Clone, Copy)]
struct Texel(DXGI_FORMAT, u32);

const FLOATS: Texel = Texel(DXGI_FORMAT_R32G32B32A32_FLOAT, 16);

/// Whole numbers of this many bytes.
fn whole(bytes: u32) -> Texel {
    match bytes {
        1 => Texel(DXGI_FORMAT_R8_UINT, 1),
        2 => Texel(DXGI_FORMAT_R16_UINT, 2),
        8 => Texel(DXGI_FORMAT_R32G32_UINT, 8),
        _ => Texel(DXGI_FORMAT_R32_UINT, 4),
    }
}

/// The bytes from a row of such a texture to the next in a buffer it is copied from or to.
fn row_bytes(width: u32, texel: Texel) -> u32 {
    (texel.1 * width).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
}

/// The rows of a texture as they lie in such a buffer, from its texels' bytes.
fn rows(texels: &[u8], [width, height, depth]: [u32; 3], texel: Texel) -> Vec<u8> {
    let height = height * depth;
    let (of, row) = ((texel.1 * width) as usize, row_bytes(width, texel) as usize);
    assert_eq!(texels.len(), of * height as usize);
    let mut bytes = vec![0u8; row * height as usize];
    for (from, to) in texels.chunks(of).zip(bytes.chunks_mut(row)) {
        to[..of].copy_from_slice(from);
    }
    bytes
}

/// The bytes from one layer of a texture array to the next in a buffer its layers are copied to:
/// a layer's rows, up to where a copy may begin.
fn layer_bytes(width: u32, height: u32, texel: Texel) -> u64 {
    u64::from(row_bytes(width, texel) * height).next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT))
}

/// (A depth of one is no volume. `layers` above 0 makes an array of so many 2D textures, each
/// a subresource of its own.)
fn texture(
    device: &ID3D12Device,
    texel: Texel,
    [width, height, depth]: [u32; 3],
    levels: u16,
    layers: u32,
    flags: D3D12_RESOURCE_FLAGS,
) -> ID3D12Resource {
    let depth = if layers > 0 { layers } else { depth };
    let mut t = None;
    // SAFETY: plain creation on a live device.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: if depth > 1 && layers == 0 { D3D12_RESOURCE_DIMENSION_TEXTURE3D } else { D3D12_RESOURCE_DIMENSION_TEXTURE2D },
                Width: u64::from(width),
                Height: height,
                DepthOrArraySize: depth as u16,
                MipLevels: levels,
                Format: texel.0,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: flags,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut t,
        )
    }
    .expect("a texture");
    t.expect("a texture")
}

/// Records the copy between level `level` of texture `t` (of an array: layer `level`), this wide
/// and high, and buffer `b` from its byte `offset` (`out`: from the texture).
fn copy_texture(
    list: &ID3D12GraphicsCommandList,
    t: &ID3D12Resource,
    level: u32,
    b: &ID3D12Resource,
    offset: u64,
    texel: Texel,
    [width, height, depth]: [u32; 3],
    out: bool,
) {
    let whole = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(t.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: level },
    };
    let rows = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(b.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: offset,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: texel.0,
                    Width: width,
                    Height: height,
                    Depth: depth,
                    RowPitch: row_bytes(width, texel),
                },
            },
        },
    };
    let (to, from) = if out { (&rows, &whole) } else { (&whole, &rows) };
    // SAFETY: live resources on an open list, in the copy states. (The two references the
    // locations hold are never given back: a test's.)
    unsafe { list.CopyTextureRegion(to, 0, 0, 0, from, None) };
}

/// One program's inputs: the views by heap slot, the lists (`t252`), the bytes behind each
/// direct constant view (`t128 + k`), the group base and the groups.
pub struct Case {
    pub views: Vec<(u32, View)>,
    pub lists: Vec<u32>,
    pub constants: Vec<Vec<u8>>,
    /// The `Table` dword of each of the title's root parameters (index = parameter).
    pub tables: Vec<u32>,
    /// The title's root constants: (root parameter, dword, value).
    pub root_constants: Vec<(u8, u32, u32)>,
    pub group_base: u32,
    pub groups: u32,
    pub groups_y: u32,
    pub groups_z: u32,
}

pub struct Rig {
    host: Host,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    signalled: u64,
    frequency: u64,
    /// Lay the buffers out as the layer often has them: raw views to read from placed in the
    /// heap view, raw views to write to beginning some dwords into the view bound.
    pub displaced: bool,
}

fn committed(device: &ID3D12Device, bytes: u64, heap: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if heap == D3D12_HEAP_TYPE_DEFAULT { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut r: Option<ID3D12Resource> = None;
    // SAFETY: valid descriptions and out pointer.
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r) }
        .expect("CreateCommittedResource");
    r.expect("a buffer")
}

fn uploaded(device: &ID3D12Device, bytes: &[u8]) -> ID3D12Resource {
    let b = committed(device, bytes.len() as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
    let mut p = std::ptr::null_mut();
    // SAFETY: a mapped upload buffer at least `bytes.len()` long.
    unsafe {
        b.Map(0, None, Some(&mut p)).expect("Map");
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
        b.Unmap(0, None);
    }
    b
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

/// What one run leaves: the dwords of every written view, in the case's order, and the
/// begin and end of each dispatch, in ticks of the card's clock.
pub struct Ran {
    pub written: Vec<Vec<u32>>,
    ticks: Vec<u64>,
    /// What the written views held before the run, in the same order and layout.
    before: Vec<Vec<u32>>,
}

impl Rig {
    pub fn new() -> Rig {
        let host = Host::new().expect("a D3D12 device");
        // SAFETY: D3D12 calls on a live device with valid descriptions.
        unsafe {
            let queue: ID3D12CommandQueue = host
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("a queue");
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let frequency = queue.GetTimestampFrequency().expect("a timestamp frequency");
            Rig { host, queue, fence, signalled: 0, frequency, displaced: false }
        }
    }

    /// Runs `dxil` under `shader`'s bindings on `case`, `dispatches` times in a row between
    /// two timestamps (the views keep what earlier dispatches wrote).
    pub fn run(&mut self, shader: &HostShader, dxil: &[u8], case: &Case) -> Ran {
        let ran = self.turns(shader, &[dxil], case, 1);
        // For the checker: the translation's own code is the reference of its program, a
        // replacement's container a candidate held against the reference's run before it.
        let Some((hash, form)) = CODE.with_borrow(|m| m.get(&code_print(dxil)).cloned()) else { return ran };
        let work = u64::from(case.groups) * u64::from(case.groups_y) * u64::from(case.groups_z);
        let size = format!("groups {}x{}x{}{}", case.groups, case.groups_y, case.groups_z, if self.displaced { " displaced" } else { "" });
        // (a test may run several cases' translations before their replacements: the case is told again
        // by a print of everything the program is given)
        let key = self.case_print(case);
        let Some(form) = form else {
            let outputs: Vec<String> = ran.written.iter().map(|w| w.len().to_string()).collect();
            ncheck::reference_of(&hash, "compute", "translation", &format!("{size} outputs {}", outputs.join(",")), key, Some(&ran.before), &ran.written);
            return ran;
        };
        ncheck::candidate_of(&hash, "compute", &form, key, &ran.written);
        // And where asked (`LARP_NCHECK_AUTOTIME=1`), the rig's own time of the pair on the largest
        // cases the test compares, for a test that times nothing itself: at most three a form.
        if ncheck::autotime() {
            let due = AUTOTIMED.with_borrow_mut(|m| {
                let e = m.entry((hash.clone(), form.clone())).or_insert((0, 0));
                let due = e.1 < 3 && work > e.0 + e.0 / 2;
                if due {
                    *e = (work, e.1 + 1);
                }
                due
            });
            if due {
                let (turns, ticks) = self.in_turns(shader, &[&shader.dxil[..], dxil], case);
                let frequency = self.frequency as f64;
                let ms = |program: usize| {
                    let mut v: Vec<f64> = ((turns / 3) as usize..turns as usize)
                        .map(|turn| 2 * (turn * 2 + program))
                        .map(|k| 1e3 * (ticks[k + 1] - ticks[k]) as f64 / frequency)
                        .collect();
                    ncheck::spread(&mut v)
                };
                ncheck::timed(&hash, "compute", &form, &size, work, ms(1), ms(0), "auto");
            }
        }
        ran
    }

    /// A print of a case: every word the program is given, and how the rig lays it out.
    fn case_print(&self, case: &Case) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut word = |w: u32| h = (h ^ u64::from(w)).wrapping_mul(0x0000_0100_0000_01b3);
        for w in [case.group_base, case.groups, case.groups_y, case.groups_z, u32::from(self.displaced)] {
            word(w);
        }
        case.lists.iter().chain(&case.tables).for_each(|&w| word(w));
        case.root_constants.iter().for_each(|c| [u32::from(c.0), c.1, c.2].into_iter().for_each(&mut word));
        case.constants.iter().flatten().for_each(|&b| word(u32::from(b)));
        for (slot, view) in &case.views {
            word(*slot);
            // (the views' kinds are not all comparable; their debug text is not there either: the words)
            match view {
                View::Read(w) | View::Raw(w) | View::RawRead(w) | View::Constants(w) | View::Filled(w) => w.iter().for_each(|&x| word(x)),
                View::Write(n, fill) => [*n, *fill].into_iter().for_each(&mut word),
                View::Texture(size, t) | View::TextureFilled(size, t) => {
                    size.iter().for_each(|&x| word(x));
                    t.iter().flatten().for_each(|f| word(f.to_bits()));
                }
                View::Mips(size, levels) => {
                    size.iter().for_each(|&x| word(x));
                    levels.iter().flatten().flatten().for_each(|f| word(f.to_bits()));
                }
                View::Depth(size, t) => {
                    size.iter().for_each(|&x| word(x));
                    t.iter().for_each(|f| word(f.to_bits()));
                }
                View::TextureOut(size) => size.iter().for_each(|&x| word(x)),
                View::LayersOut(size) => size.iter().for_each(|&x| word(x)),
                View::Whole(bytes, size, t) | View::WholeOut(bytes, size, t) => {
                    word(*bytes);
                    size.iter().chain(t).for_each(|&x| word(x));
                }
                View::VolumeOut(bytes, size, t) => {
                    word(*bytes);
                    size.iter().chain(t).for_each(|&x| word(x));
                }
                // (any other kind of view: its slot alone)
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
        h
    }

    /// `programs` in turns on `case` for as many turns as keep the card at its clock (0.4
    /// seconds, at most 4000): the turns and every dispatch's begin and end.
    fn in_turns(&mut self, shader: &HostShader, programs: &[&[u8]], case: &Case) -> (u32, Vec<u64>) {
        let mut turns = 40;
        loop {
            let ticks = self.turns(shader, programs, case, turns).ticks;
            let lasted = (ticks[ticks.len() - 1] - ticks[0]) as f64 / self.frequency as f64;
            if lasted >= 0.4 || turns == 4000 {
                return (turns, ticks);
            }
            turns = ((f64::from(turns) * 0.6 / lasted) as u32).clamp(turns + 1, 4000);
        }
    }

    /// `turns` times each of `programs` in its turn, in one submission, so that the card keeps its
    /// clock between them. Each dispatch is alone on the card and finds the outputs as the case
    /// has them; its time is from the end of all before it to its own end.
    fn turns(&mut self, shader: &HostShader, programs: &[&[u8]], case: &Case, turns: u32) -> Ran {
        let device = self.host.device.clone();
        let root = self.host.root_signature_for(&[(shader, D3D12_SHADER_VISIBILITY_ALL)]).expect("a root signature");
        let psos: Vec<_> = programs.iter().map(|dxil| self.host.compute_pipeline_with(&root, dxil).expect("a pipeline")).collect();
        // SAFETY: D3D12 calls on live objects with valid descriptions; every resource the
        // list names lives until the list has run (waited for below).
        unsafe {
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: HEAP_VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .expect("a view heap");
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let first = heap.GetCPUDescriptorHandleForHeapStart();
            let mut kept = Vec::new();
            // (resource, dwords; of a texture its format, size and layers (0: no array)) of each
            // written view, in the case's order.
            let mut outputs = Vec::new();
            // (what is written, what the case has in it, a texture's format, size and level or layer,
            // a buffer's bytes)
            let mut resets: Vec<(ID3D12Resource, ID3D12Resource, Option<(Texel, [u32; 3], u32)>, u64)> = Vec::new();
            // Of a displaced run: the bytes of the heap view, the list words that say where in it
            // a slot's view lies, and the shifts (`t253`) by slot.
            let mut heap_view = vec![JUNK; 12];
            let mut placed: Vec<(u32, u32)> = Vec::new();
            let mut shifts = vec![0u32; 1 << 14];
            // What each written view holds before the run, as `written` lays it out.
            let mut before: Vec<Vec<u32>> = Vec::new();
            for (slot, view) in &case.views {
                match view {
                    View::TextureOut(size) => before.push(vec![0; (4 * size[0] * size[1]) as usize]),
                    View::TextureFilled(_, t) => before.push(t.iter().flatten().map(|f| f.to_bits()).collect()),
                    View::WholeOut(_, _, t) | View::VolumeOut(_, _, t) => before.push(t.clone()),
                    View::Write(n, fill) => before.push(vec![*fill; *n as usize]),
                    View::Filled(w) => before.push(w.clone()),
                    View::LayersOut([w, h, layers]) => before.push(vec![0; (4 * w * h * layers) as usize]),
                    View::Raw(w) => before.push(w.clone()),
                    _ => {}
                }
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + *slot as usize * step };
                let texels = |t: &[[f32; 4]]| words(&t.iter().flatten().map(|f| f.to_bits()).collect::<Vec<_>>());
                let numbers = |bytes: u32, t: &[u32]| t.iter().flat_map(|n| n.to_le_bytes()[..bytes.min(4) as usize].to_vec()).collect::<Vec<u8>>();
                let flat = |&[w, h]: &[u32; 2]| [w, h, 1];
                // (format, size, the bytes of each level's texels, whether it is written)
                let image = match view {
                    View::Texture(size, t) => Some((FLOATS, flat(size), vec![texels(t)], false)),
                    View::Mips(size, levels) => Some((FLOATS, flat(size), levels.iter().map(|t| texels(t)).collect(), false)),
                    View::TextureOut(size) => Some((FLOATS, flat(size), vec![vec![0; (16 * size[0] * size[1]) as usize]], true)),
                    View::TextureFilled(size, t) => Some((FLOATS, flat(size), vec![texels(t)], true)),
                    View::Whole(bytes, size, t) => Some((whole(*bytes), flat(size), vec![numbers(*bytes, t)], false)),
                    View::WholeOut(bytes, size, t) => Some((whole(*bytes), flat(size), vec![numbers(*bytes, t)], true)),
                    View::VolumeOut(bytes, size, t) => Some((whole(*bytes), *size, vec![numbers(*bytes, t)], true)),
                    View::Depth(size, t) => {
                        let bits: Vec<u32> = t.iter().map(|f| f.to_bits()).collect();
                        Some((Texel(DXGI_FORMAT_R32_FLOAT, 4), flat(size), vec![words(&bits)], false))
                    }
                    // (Of an array `levels` are its layers, each of the whole size.)
                    View::LayersOut([w, h, layers]) => {
                        Some((FLOATS, [*w, *h, 1], vec![vec![0; (16 * w * h) as usize]; *layers as usize], true))
                    }
                    _ => None,
                };
                if let Some((texel, size, levels, written)) = image {
                    let layers = if matches!(view, View::LayersOut(_)) { levels.len() as u32 } else { 0 };
                    let flags = if written { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE };
                    let t = texture(&device, texel, size, if layers > 0 { 1 } else { levels.len() as u16 }, layers, flags);
                    for (level, bytes) in levels.iter().enumerate() {
                        let size = if layers > 0 { size } else { size.map(|n| (n >> level).max(1)) };
                        let up = uploaded(&device, &rows(bytes, size, texel));
                        copy_texture(&list, &t, level as u32, &up, 0, texel, size, false);
                        if written {
                            resets.push((t.clone(), up.clone(), Some((texel, size, level as u32)), 0));
                        }
                        kept.push(up);
                    }
                    if written {
                        list.ResourceBarrier(&[transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
                        if layers > 0 {
                            // (The default view of an array of one layer is no array's.)
                            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                                Format: texel.0,
                                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
                                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                                    Texture2DArray: D3D12_TEX2D_ARRAY_UAV { MipSlice: 0, FirstArraySlice: 0, ArraySize: layers, PlaneSlice: 0 },
                                },
                            };
                            device.CreateUnorderedAccessView(&t, None, Some(&desc), at);
                        } else {
                            device.CreateUnorderedAccessView(&t, None, None, at);
                        }
                        outputs.push((t, 0, Some((texel, size, layers)), 0));
                    } else {
                        list.ResourceBarrier(&[transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                        device.CreateShaderResourceView(&t, None, at);
                        kept.push(t);
                    }
                    continue;
                }
                if let (true, View::RawRead(w) | View::Constants(w)) = (self.displaced, view) {
                    let steps = if matches!(view, View::RawRead(_)) { 1 + slot % 3 } else { 0 };
                    heap_view.resize(heap_view.len().next_multiple_of(4), JUNK);
                    placed.push((*slot, 1 << 31 | steps << 28 | heap_view.len() as u32 / 4));
                    heap_view.extend(std::iter::repeat_n(JUNK, steps as usize));
                    heap_view.extend(w);
                    heap_view.extend([JUNK; 8]);
                    continue;
                }
                // Dwords of the view bound before the program's.
                let before = if self.displaced && matches!(view, View::Raw(_)) { 1 + slot % 3 } else { 0 };
                shifts[*slot as usize] = 4 * before;
                let (init, written, raw) = match view {
                    View::Read(w) => (w.clone(), false, false),
                    View::Write(n, fill) => (vec![*fill; *n as usize], true, false),
                    View::Filled(w) => (w.clone(), true, false),
                    View::Raw(w) => ([&vec![JUNK; before as usize][..], w].concat(), true, true),
                    View::RawRead(w) | View::Constants(w) => (w.clone(), false, true),
                    _ => unreachable!("made above"),
                };
                let n = init.len() as u32;
                let up = uploaded(&device, &words(&init));
                let b = committed(&device, 4 * u64::from(n), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
                list.CopyBufferRegion(&b, 0, &up, 0, 4 * u64::from(n));
                kept.push(up.clone());
                if written {
                    list.ResourceBarrier(&[transition(&b, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
                    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT_R32_UINT },
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_UAV {
                                FirstElement: 0,
                                NumElements: n,
                                Flags: if raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAG_NONE },
                                ..Default::default()
                            },
                        },
                    };
                    device.CreateUnorderedAccessView(&b, None, Some(&desc), at);
                    outputs.push((b.clone(), n, None, before));
                    resets.push((b, up.clone(), None, 4 * u64::from(n)));
                } else {
                    list.ResourceBarrier(&[transition(&b, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT_R32_UINT },
                        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_SRV {
                                FirstElement: 0,
                                NumElements: n,
                                Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
                                ..Default::default()
                            },
                        },
                    };
                    device.CreateShaderResourceView(&b, Some(&desc), at);
                    kept.push(b);
                }
            }
            if !placed.is_empty() {
                let up = uploaded(&device, &words(&heap_view));
                let bytes = 4 * heap_view.len() as u64;
                let b = committed(&device, bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
                list.CopyBufferRegion(&b, 0, &up, 0, bytes);
                list.ResourceBarrier(&[transition(&b, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: 0,
                            NumElements: heap_view.len() as u32,
                            Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                            ..Default::default()
                        },
                    },
                };
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: first.ptr + HEAP_VIEW_SLOT as usize * step };
                device.CreateShaderResourceView(&b, Some(&desc), at);
                kept.push(up);
                kept.push(b);
            }
            // In the card's memory, as the layer has them: read over the bus, each look at a list or a
            // constant would take microseconds that no dispatch of the title's waits.
            let mut on_card = |bytes: &[u8]| {
                let up = uploaded(&device, bytes);
                let b = committed(&device, bytes.len() as u64, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
                list.CopyBufferRegion(&b, 0, &up, 0, bytes.len() as u64);
                list.ResourceBarrier(&[transition(&b, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ)]);
                let at = b.GetGPUVirtualAddress();
                kept.push(up);
                kept.push(b);
                at
            };
            let zeros = on_card(&vec![0u8; 1 << 16]);
            let shifts = on_card(&words(&shifts));
            let word = |&w: &u32| placed.iter().find(|p| p.0 == w).map_or(w, |p| p.1);
            let lists = on_card(&words(&case.lists.iter().map(word).collect::<Vec<_>>()));
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            // As `Host::root_signature_for` orders them: by slot, then CBV, SRV, UAV.
            let mut views: Vec<(u8, u8)> = shader
                .root_cbvs
                .iter()
                .map(|&r| (r, 0))
                .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
                .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
                .collect();
            views.sort_unstable();
            views.dedup();
            for (k, &(slot, kind)) in views.iter().enumerate() {
                let param = 1 + k as u32;
                match kind {
                    0 if emit::is_direct_constant_slot(slot) => {
                        let bytes = &case.constants[usize::from(slot - emit::SLOT_DIRECT_BASE)];
                        list.SetComputeRootConstantBufferView(param, on_card(bytes));
                    }
                    0 => list.SetComputeRootConstantBufferView(param, zeros),
                    1 if slot == emit::SLOT_TABLES => list.SetComputeRootShaderResourceView(param, lists),
                    1 if emit::is_direct_constant_slot(slot) => {
                        let bytes = &case.constants[usize::from(slot - emit::SLOT_DIRECT_BASE)];
                        list.SetComputeRootShaderResourceView(param, on_card(bytes));
                    }
                    1 if slot == emit::SLOT_SHIFTS => list.SetComputeRootShaderResourceView(param, shifts),
                    1 => list.SetComputeRootShaderResourceView(param, zeros),
                    _ => panic!("a root UAV at u{slot}: this rig binds none"),
                }
            }
            let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
            for u in &shader.user_data {
                ud[u.index as usize] = match u.root {
                    RootType::Table => case.tables[usize::from(u.slot)],
                    RootType::Constants => {
                        let c = case.root_constants.iter().find(|c| c.0 == u.slot && c.1 == u.dword);
                        c.unwrap_or_else(|| panic!("no value for root constant {}/{}", u.slot, u.dword)).2
                    }
                    RootType::Other(emit::USER_GROUP_BASE) => case.group_base,
                    other => panic!("user data {other:?} at dword {}: this rig fills none", u.index),
                };
            }
            list.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
            let mut queries: Option<ID3D12QueryHeap> = None;
            let stamps_made = 2 * turns * psos.len() as u32;
            let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: stamps_made, NodeMask: 0 };
            device.CreateQueryHeap(&desc, &mut queries).expect("a query heap");
            let queries = queries.expect("a query heap");
            let everything = [D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
                },
                ..Default::default()
            }];
            for k in 0..stamps_made / 2 {
                if k > 0 {
                    for (b, init, image, bytes) in &resets {
                        list.ResourceBarrier(&[transition(b, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST)]);
                        match image {
                            Some((texel, size, level)) => copy_texture(&list, b, *level, init, 0, *texel, *size, false),
                            None => list.CopyBufferRegion(b, 0, init, 0, *bytes),
                        }
                        list.ResourceBarrier(&[transition(b, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
                    }
                    list.ResourceBarrier(&everything);
                }
                list.SetPipelineState(&psos[k as usize % psos.len()]);
                list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 2 * k);
                list.Dispatch(case.groups, case.groups_y, case.groups_z);
                list.ResourceBarrier(&everything);
                list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 2 * k + 1);
            }
            let stamps = committed(&device, 8 * u64::from(stamps_made), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            list.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, stamps_made, &stamps, 0);
            let mut backs = Vec::new();
            for (b, n, size, _) in &outputs {
                let bytes = size.map_or(4 * u64::from(*n), |(texel, [w, h, d], layers)| match layers {
                    0 => u64::from(row_bytes(w, texel) * h * d),
                    _ => layer_bytes(w, h, texel) * u64::from(layers),
                });
                let back = committed(&device, bytes, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
                list.ResourceBarrier(&[transition(b, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                match size {
                    Some((texel, size, 0)) => copy_texture(&list, b, 0, &back, 0, *texel, *size, true),
                    Some((texel, size, layers)) => {
                        for layer in 0..*layers {
                            let at = layer_bytes(size[0], size[1], *texel) * u64::from(layer);
                            copy_texture(&list, b, layer, &back, at, *texel, *size, true);
                        }
                    }
                    None => list.CopyBufferRegion(&back, 0, b, 0, bytes),
                }
                backs.push(back);
            }
            list.Close().expect("Close");
            self.queue.ExecuteCommandLists(&[Some(list.cast().expect("a command list"))]);
            self.signalled += 1;
            self.queue.Signal(&self.fence, self.signalled).expect("Signal");
            let start = std::time::Instant::now();
            while self.fence.GetCompletedValue() < self.signalled {
                device.GetDeviceRemovedReason().expect("the device is still there");
                assert!(start.elapsed().as_secs() < 120, "the dispatches did not complete");
                std::thread::yield_now();
            }
            let read = |b: &ID3D12Resource, n: usize| {
                let mut p = std::ptr::null_mut();
                b.Map(0, None, Some(&mut p)).expect("Map");
                let v = std::slice::from_raw_parts(p.cast::<u32>(), n).to_vec();
                b.Unmap(0, None);
                v
            };
            let ticks: Vec<u64> =
                read(&stamps, 2 * stamps_made as usize).chunks(2).map(|t| u64::from(t[1]) << 32 | u64::from(t[0])).collect();
            let written = backs
                .iter()
                .zip(&outputs)
                .map(|(back, (_, n, size, before))| match size {
                    Some((texel, [w, h, d], layers)) => {
                        let row = row_bytes(*w, *texel) as usize;
                        // The rows of a layer (of no array: of all of it), and from one layer to the next.
                        let rows = row * (h * d) as usize;
                        let layer = if *layers == 0 { rows } else { layer_bytes(*w, *h, *texel) as usize };
                        let all = words(&read(back, layer / 4 * (*layers).max(1) as usize));
                        // A dword a channel of floats, and a texel of whole numbers.
                        let a_number = texel.1.min(4) as usize;
                        all.chunks(layer)
                            .flat_map(|l| l[..rows].chunks(row))
                            .flat_map(|r| r[..(texel.1 * w) as usize].chunks(a_number))
                            .map(|n| n.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b)))
                            .collect()
                    }
                    None => {
                        let mut all = read(back, *n as usize);
                        let view = all.split_off(*before as usize);
                        assert!(all.iter().all(|&w| w == JUNK), "written before the view's begin");
                        view
                    }
                })
                .collect();
            drop(kept);
            Ran { written, ticks, before }
        }
    }
}

/// The card time of a dispatch of the translation and of each form of the replacement, in turns.
pub fn timed(rig: &mut Rig, name: &str, shader: &HostShader, native: &Native, case: &Case) {
    if std::env::var("LARP_PAIR_TIME").map_or(true, |v| v != "1") {
        return;
    }
    let mut programs = vec![("translation", &shader.dxil[..])];
    programs.extend(native.forms());
    let dxil: Vec<&[u8]> = programs.iter().map(|p| p.1).collect();
    let microseconds = |rig: &Rig, ticks: u64| 1e6 * ticks as f64 / rig.frequency as f64;
    // Long enough that the card reaches its clock and stays there: 0.4 seconds.
    let mut turns = 40;
    let ticks = loop {
        let ticks = rig.turns(shader, &dxil, case, turns).ticks;
        let lasted = microseconds(rig, ticks[ticks.len() - 1] - ticks[0]) / 1e6;
        if lasted >= 0.4 || turns == 4000 {
            break ticks;
        }
        turns = ((f64::from(turns) * 0.6 / lasted) as u32).clamp(turns + 1, 4000);
    };
    let of = |program: usize, from: f64, to: f64| -> Vec<f64> {
        let turns = f64::from(turns);
        let mut v: Vec<f64> = ((turns * from) as usize..(turns * to) as usize)
            .map(|turn| 2 * (turn * programs.len() + program))
            .map(|k| microseconds(rig, ticks[k + 1] - ticks[k]))
            .collect();
        v.sort_by(f64::total_cmp);
        v
    };
    // The card's clock may tick in steps of a microsecond, near a small dispatch's whole time: the
    // mean over many turns has the fraction, a median has not. Without the tenth at each end.
    let mean = |v: &[f64]| {
        let v = &v[v.len() / 10..v.len() - v.len() / 10];
        v.iter().sum::<f64>() / v.len() as f64
    };
    // (The first third is the card's way to its clock.)
    let mut line = format!("{name}: microseconds a dispatch alone, mean (10th..90th of a hundred) of {} turns:", turns - turns / 3);
    let mut first = None;
    for (k, (who, _)) in programs.iter().enumerate() {
        let v = of(k, 1.0 / 3.0, 1.0);
        let middle = mean(&v);
        line += &format!(" {who} {middle:.2} ({:.2}..{:.2}) x{:.3};", v[v.len() / 10], v[v.len() * 9 / 10], middle / *first.get_or_insert(middle));
    }
    // For the checker: each form against the translation, median with least and most, in ms.
    let ms = |program: usize| {
        let v = of(program, 1.0 / 3.0, 1.0);
        [v[v.len() / 2] / 1e3, v[0] / 1e3, v[v.len() - 1] / 1e3]
    };
    let work = u64::from(case.groups) * u64::from(case.groups_y) * u64::from(case.groups_z);
    // (a test names its timing `<hash>` or `<hash>, <what>`)
    let hash = name.get(..16).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or(name);
    let size = format!("groups {}x{}x{}{}", case.groups, case.groups_y, case.groups_z, name.get(16..).unwrap_or_default());
    for (k, (who, _)) in programs.iter().enumerate().skip(1) {
        ncheck::timed(hash, "compute", who, &size, work, ms(k), ms(0), "test");
    }
    let [a, b] = [(1.0 / 3.0, 2.0 / 3.0), (2.0 / 3.0, 1.0)].map(|(from, to)| mean(&of(0, from, to)));
    eprintln!("{line} the translation's in the second third {a:.2}, in the last {b:.2}");
}
