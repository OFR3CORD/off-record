//! The translated shaders' immediate samplers through a descriptor table of
//! our own instead of host static samplers (`LARP_SAMPLER_TABLE`, on).
//!
//! The title's shaders carry each immediate sampler's four words in their
//! code: which sampler a shader uses is fixed by the shader alone. As host
//! static samplers it was not. On NVIDIA the driver keeps static samplers
//! in the pool of heap samplers (the 4080 takes 4,080 heap samplers without
//! static samplers, 2,048 with them), numbered in the order a process first
//! makes them, and a pipeline made from a kept blob (`super::blobs`) keeps
//! the numbers of the run that compiled it. A run that makes its root
//! signatures in another order (an update's new pipelines, Streamline or
//! NGX making a static sampler first) then samples with other samplers in
//! the pipelines it loads: blocky shadows, wrong mips, until the blobs are
//! deleted and every pipeline compiled in one run. (VIctory's #1461
//! reading, fixed there the same way and checked right with it on, wrong
//! with it off, 2026-11-29.)
//!
//! So the samplers are ours: [`SLOTS`] slots below the top slot of every
//! host sampler heap (from [`BASE`]) hold them, at their place in a list
//! kept beside the blobs (`sampler-table.txt`), and a stage with immediate
//! samplers gets one table of one-descriptor ranges: register `n` at the
//! slot of its sampler `n`. The shaders are unchanged (they bind `s<n>` in
//! `SAMPLER_SPACE`, which a range serves as a static sampler did), so no
//! translation is made again. The slots are in the root signature, which a
//! blob's name hashes: a sampler at another slot (a list deleted) can only
//! make a blob miss, never load a pipeline that samples with another.
//!
//! A heap's slots are written when it is made, and a sampler new to the list
//! is written to every heap before the root signature that asked for it is
//! made, so no table ever names a slot not yet written. The list is only
//! added to, by the game and by `off-record warm`, which never run together.
//!
//! A stage whose samplers do not fit (the slots are full, one more dword
//! would pass the root signature's 64, or an integer border colour) keeps
//! static samplers.
//!
//! `LARP_SAMPLER_TABLE=0`: static samplers, as before.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

/// Slots of every host sampler heap that hold the table.
pub(crate) const SLOTS: u32 = 256;
/// The first of them: right below slot 2,047, the one shaders clamp a
/// computed sampler index to (`descriptor::host`), which stays plain.
pub(crate) const BASE: u32 = 2047 - SLOTS;

/// The list's file, beside the blobs' folder.
const LIST_FILE: &str = "sampler-table.txt";

/// A static sampler as the list holds it (all but register, space and
/// visibility): filter, three address modes, the bias's bits, maximum
/// anisotropy, comparison function, border colour, the bits of the first
/// and the last level.
pub(crate) type Key = [u32; 10];

/// Whether immediate samplers go through the table
/// (`LARP_SAMPLER_TABLE=0`: static samplers).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("LARP_SAMPLER_TABLE").is_none_or(|v| v != "0");
        tracing::info!(
            on,
            "immediate samplers through a table of our own (LARP_SAMPLER_TABLE=0: static samplers)"
        );
        on
    })
}

pub(crate) fn key(s: &D3D12_STATIC_SAMPLER_DESC) -> Key {
    [
        s.Filter.0 as u32,
        s.AddressU.0 as u32,
        s.AddressV.0 as u32,
        s.AddressW.0 as u32,
        s.MipLODBias.to_bits(),
        s.MaxAnisotropy,
        s.ComparisonFunc.0 as u32,
        s.BorderColor.0 as u32,
        s.MinLOD.to_bits(),
        s.MaxLOD.to_bits(),
    ]
}

/// The list's line for a sampler: its ten words in hexadecimal.
fn line(k: &Key) -> String {
    k.iter()
        .map(|w| format!("{w:08x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The samplers a list's text names, in its order, each once. A line that
/// is not ten hexadecimal words is left out (a file cut short).
fn parse(text: &str) -> Vec<Key> {
    let mut out: Vec<Key> = Vec::new();
    for l in text.lines() {
        let words: Vec<u32> = l
            .split_whitespace()
            .filter_map(|w| u32::from_str_radix(w, 16).ok())
            .collect();
        let Ok(k) = <Key>::try_from(words.as_slice()) else {
            continue;
        };
        if l.split_whitespace().count() == 10 && !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// The heap form of a listed sampler (the static sampler's border colour as
/// its colour).
fn desc(k: &Key) -> D3D12_SAMPLER_DESC {
    let border = match k[7] {
        1 => [0.0, 0.0, 0.0, 1.0],
        2 => [1.0; 4],
        _ => [0.0; 4],
    };
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(k[0] as i32),
        AddressU: D3D12_TEXTURE_ADDRESS_MODE(k[1] as i32),
        AddressV: D3D12_TEXTURE_ADDRESS_MODE(k[2] as i32),
        AddressW: D3D12_TEXTURE_ADDRESS_MODE(k[3] as i32),
        MipLODBias: f32::from_bits(k[4]),
        MaxAnisotropy: k[5],
        ComparisonFunc: D3D12_COMPARISON_FUNC(k[6] as i32),
        BorderColor: border,
        MinLOD: f32::from_bits(k[8]),
        MaxLOD: f32::from_bits(k[9]),
    }
}

/// Whether a listed sampler can be served from a heap: a static sampler's
/// integer border colours have no plain heap form.
fn fits(k: &Key) -> bool {
    k[7] <= 2
}

/// The list and the heaps that hold it.
struct Table {
    /// Slot `BASE + i` holds `keys[i]`.
    keys: Vec<Key>,
    /// Whether the list was read (at the first root signature, when the
    /// blobs' folder is known).
    started: bool,
    /// The list's file, if there is a cache folder.
    file: Option<PathBuf>,
    /// Every live host sampler heap: the CPU handle of its slot `BASE`.
    heaps: Vec<(ID3D12DescriptorHeap, usize)>,
    step: usize,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Table {}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

impl Table {
    fn new(device: &ID3D12Device) -> Table {
        // SAFETY: a plain query.
        let step =
            unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) }
                as usize;
        Table {
            keys: Vec::new(),
            started: false,
            file: None,
            heaps: Vec::new(),
            step,
        }
    }

    /// Writes listed sampler `i` to the heap whose slot `BASE` is at `at`.
    fn write(&self, device: &ID3D12Device, at: usize, i: usize) {
        let desc = desc(&self.keys[i]);
        // SAFETY: a slot of the table in a live sampler heap of ours.
        unsafe {
            device.CreateSampler(
                &desc,
                D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: at + i * self.step,
                },
            )
        };
    }

    /// Reads the list in `dir`, once, and writes it to the heaps made so far.
    fn start(&mut self, device: &ID3D12Device, dir: Option<&Path>) {
        if self.started {
            return;
        }
        self.started = true;
        let file = dir.map(|d| d.join(LIST_FILE));
        let read = file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| parse(&t))
            .unwrap_or_default();
        self.keys = read.into_iter().filter(fits).take(SLOTS as usize).collect();
        if let Some(file) = &file {
            // As read: a line left out moves the ones after it, whose blobs
            // then miss once (their root signatures name other slots).
            let text: String = self.keys.iter().map(|k| line(k) + "\n").collect();
            if let Err(e) = std::fs::write(file, text) {
                tracing::warn!(error = %e, "the sampler table's list was not written: the next start may place samplers elsewhere (their pipelines then compile again)");
            }
        }
        self.file = file;
        for &(_, at) in &self.heaps {
            for i in 0..self.keys.len() {
                self.write(device, at, i);
            }
        }
        tracing::info!(
            samplers = self.keys.len(),
            slots = SLOTS,
            listed = self.file.is_some(),
            "the sampler table's list was read"
        );
    }

    /// The slot of `k`, added at the list's end (and to every heap) if new.
    fn slot(&mut self, device: &ID3D12Device, k: &Key) -> u32 {
        if let Some(i) = self.keys.iter().position(|x| x == k) {
            return i as u32;
        }
        self.keys.push(*k);
        let i = self.keys.len() - 1;
        for &(_, at) in &self.heaps {
            self.write(device, at, i);
        }
        if let Some(file) = &self.file {
            use std::io::Write;
            let written = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(file)
                .and_then(|mut f| f.write_all((line(k) + "\n").as_bytes()));
            if let Err(e) = written {
                tracing::warn!(error = %e, "the sampler table's list was not added to: the next start may place it elsewhere (its pipelines then compile again)");
            }
        }
        i as u32
    }
}

fn with_table<R>(device: &ID3D12Device, f: impl FnOnce(&mut Table) -> R) -> R {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    f(table.get_or_insert_with(|| Table::new(device)))
}

/// A host sampler heap of at least 2,048 slots was made: the table's slots
/// are written, and so are samplers listed later, until [`heap_gone`].
pub(crate) fn heap_made(device: &ID3D12Device, heap: &ID3D12DescriptorHeap) {
    if !on() {
        return;
    }
    with_table(device, |table| {
        // SAFETY: a live heap.
        let at =
            unsafe { heap.GetCPUDescriptorHandleForHeapStart().ptr } + BASE as usize * table.step;
        for i in 0..table.keys.len() {
            table.write(device, at, i);
        }
        table.heaps.push((heap.clone(), at));
    });
}

/// The title released the heap: samplers listed later are not written to
/// it (lists that still hold it bind no pipeline made after).
pub(crate) fn heap_gone(heap: &ID3D12DescriptorHeap) {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(table) = table.as_mut() {
        table.heaps.retain(|(h, _)| h != heap);
    }
}

/// The table's start in a host sampler heap.
pub(crate) fn start(heap: &ID3D12DescriptorHeap) -> D3D12_GPU_DESCRIPTOR_HANDLE {
    static STEP: OnceLock<u64> = OnceLock::new();
    let step = *STEP.get_or_init(|| {
        crate::host::host().map_or(0, |h| {
            // SAFETY: a plain query.
            u64::from(unsafe {
                h.device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)
            })
        })
    });
    // SAFETY: a live shader-visible heap.
    let gpu = unsafe { heap.GetGPUDescriptorHandleForHeapStart().ptr };
    D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: gpu + u64::from(BASE) * step,
    }
}

/// The sampler heap bound for draws whose title bound none: 2,048 plain
/// point samplers, the table's slots in their place.
pub(crate) fn fallback_heap() -> Option<&'static ID3D12DescriptorHeap> {
    struct Heap(Option<ID3D12DescriptorHeap>);
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Heap {}
    // SAFETY: as above.
    unsafe impl Sync for Heap {}
    static HEAP: OnceLock<Heap> = OnceLock::new();
    HEAP.get_or_init(|| {
        let made = crate::host::host().and_then(|host| {
            // SAFETY: plain shader-visible heap creation; every slot written
            // is inside it.
            unsafe {
                let heap: ID3D12DescriptorHeap = host
                    .device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                        NumDescriptors: 2048,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })
                    .inspect_err(
                        |e| tracing::warn!(error = %e, "the fallback sampler heap was not made"),
                    )
                    .ok()?;
                let plain = D3D12_SAMPLER_DESC {
                    Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                    MaxAnisotropy: 1,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                };
                let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
                let step = host
                    .device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)
                    as usize;
                for i in 0..2048 {
                    host.device.CreateSampler(
                        &plain,
                        D3D12_CPU_DESCRIPTOR_HANDLE {
                            ptr: start + i * step,
                        },
                    );
                }
                heap_made(&host.device, &heap);
                Some(heap)
            }
        });
        Heap(made)
    })
    .0
    .as_ref()
}

/// The table slots of a stage's static samplers, in their order (added to
/// the list if new), or `None` if they do not all fit: the stage keeps
/// static samplers.
pub(crate) fn slots(
    device: &ID3D12Device,
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
) -> Option<Vec<u32>> {
    if !on() || samplers.is_empty() {
        return None;
    }
    let keys: Vec<Key> = samplers.iter().map(key).collect();
    if !keys.iter().all(fits) {
        return None;
    }
    let dir = super::blobs::dir().map(PathBuf::as_path);
    with_table(device, |table| {
        table.start(device, dir);
        let mut new: Vec<&Key> = keys.iter().filter(|k| !table.keys.contains(k)).collect();
        new.sort_unstable();
        new.dedup();
        if table.keys.len() + new.len() > SLOTS as usize {
            static FULL: std::sync::Once = std::sync::Once::new();
            FULL.call_once(|| {
                tracing::warn!(
                    slots = SLOTS,
                    "the sampler table is full: stages with samplers not in it keep static samplers"
                )
            });
            return None;
        }
        Some(keys.iter().map(|k| table.slot(device, k)).collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(filter: i32, border: D3D12_STATIC_BORDER_COLOR) -> D3D12_STATIC_SAMPLER_DESC {
        D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER(filter),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_BORDER,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            MipLODBias: -0.5,
            MaxAnisotropy: 4,
            ComparisonFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
            BorderColor: border,
            MinLOD: 0.0,
            MaxLOD: 12.0,
            ShaderRegister: 3,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        }
    }

    /// The table sits right below the slot computed indices clamp to,
    /// inside the 2,048 every host sampler heap has.
    #[test]
    fn the_table_sits_below_the_clamp_slot() {
        assert_eq!(BASE + SLOTS, 2047);
        assert!(
            !(BASE..BASE + SLOTS).contains(&127),
            "a title heap of 128 samplers"
        );
    }

    /// Integer border colours have no plain heap form: such a stage keeps
    /// static samplers.
    #[test]
    fn integer_borders_stay_static() {
        assert!(fits(&key(&some(
            0x15,
            D3D12_STATIC_BORDER_COLOR_OPAQUE_WHITE
        ))));
        assert!(fits(&key(&some(
            0x95,
            D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK
        ))));
        assert!(!fits(&key(&some(
            0x15,
            D3D12_STATIC_BORDER_COLOR_OPAQUE_WHITE_UINT
        ))));
    }

    /// A list reads back as written, each sampler once and in its order; a
    /// line cut short is left out.
    #[test]
    fn the_list_reads_back_in_order() {
        let a = key(&some(0x15, D3D12_STATIC_BORDER_COLOR_OPAQUE_WHITE));
        let b = key(&some(0x95, D3D12_STATIC_BORDER_COLOR_OPAQUE_BLACK));
        let text = format!(
            "{}\n{}\n{}\n00000015 00000003\n",
            line(&b),
            line(&a),
            line(&b)
        );
        assert_eq!(parse(&text), vec![b, a]);
    }

    /// A listed sampler's heap form is the static sampler's.
    #[test]
    fn the_heap_form_keeps_every_field() {
        let s = some(0x95, D3D12_STATIC_BORDER_COLOR_OPAQUE_BLACK);
        let d = desc(&key(&s));
        assert_eq!(d.Filter, s.Filter);
        assert_eq!(
            (d.AddressU, d.AddressV, d.AddressW),
            (s.AddressU, s.AddressV, s.AddressW)
        );
        assert_eq!(
            (d.MipLODBias, d.MaxAnisotropy, d.ComparisonFunc),
            (s.MipLODBias, s.MaxAnisotropy, s.ComparisonFunc)
        );
        assert_eq!(d.BorderColor, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!((d.MinLOD, d.MaxLOD), (s.MinLOD, s.MaxLOD));
    }
}
