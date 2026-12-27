//! `LARP_WAVE_ROWS=1`: asks the card where it puts the threads of a one-row compute group
//! (`larp_shader::emit::wave_rows`), once, on the host device, before the first translation.
//!
//! A console wave64 compute program runs on a 32-lane host as two host waves a console wave,
//! and each numbers itself by a word of group memory behind a group barrier. Where a host
//! wave is 32 threads in a row of the group, the group index gives the number and the
//! barrier goes. D3D12 promises no layout, so the card is asked: the probe
//! (`shaders/probe/wave_rows.compute.hlsl`, compiled with the build by `apps/larp/build.rs`
//! into `shader-replace/probe/`, one file for each group size the rule covers) is run over
//! [`PROBE_GROUPS`] groups of each size, what every thread stored is read back, and
//! `wave_rows::rows_hold` judges it. Only three times yes is yes ([`judge`]).
//!
//! Everything else is no, and the translations are then the ones without the switch: the
//! switch off (nothing is run, nothing is told), a host of 64-lane waves, a probe file
//! missing or refused by the driver, a run not finished in [`WAIT_MS`], another layout.
//!
//! `off-record warm` and a run make the host device through the same code (`host.rs`), so both
//! ask, in the same place, with the same files. The answer is in the shader cache's key of
//! the programs it changes (`larp_shader::emit::rules_for`, tag 26) and in the warm
//! manifest's translation settings (`pipeline::manifest`), so an entry made under one
//! answer is never served under the other; should the two ever differ (a driver update
//! between them, a run that timed out), those programs are translated again, not served
//! wrong.
//!
//! **Hand-written programs that rest on the same layout.** [`NATIVES_ON_ROWS`] names them, and
//! only it: a group of 64 threads in one row whose source takes a thread's number
//! (`SV_GroupIndex`) for its place in a wave. They do so whether or not `LARP_WAVE_ROWS` is on, so
//! the card is asked for them by itself ([`ask_for_natives`]); where it showed another layout they
//! are not used and the translation runs, whose waves number themselves. (The list is here and not
//! in the translator's `wave_rows`: every source of that crate is in the shader cache's key.)
//!
//! What is run: a queue, an allocator and a list of our own (compute), a buffer of
//! `2 * threads * groups` dwords at `u0` (a root view), a copy of it for reading back. All of
//! it is dropped before the title makes anything. A run that timed out leaves its objects
//! alive (the card may still hold them).

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

use larp_shader::emit::wave_rows::{self, GROUPS, PROBE_GROUPS};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// The replacements (`shaders/replace/<hash>.compute.hlsl`) that are right only where a wave
/// is 32 threads in a row of the group, thread `32k + i` its lane `i`. A new one that rests on
/// it is named here; what it needs exactly:
/// - `03546d9c50d82518`: a pair of texels is read from the lane of its number (`WaveReadLaneAt`);
/// - `f0c91b4d2578f5bf`: a 2 x 2 quad of pixels is lanes `4k` to `4k + 3`;
/// - `2561af9577c47289`: the group's two waves are threads 0 to 31 and 32 to 63 (their meetings),
///   and a quad is four threads in a row;
/// - `117143a278e9a631`: the first wave has the left tile of the group's two;
/// - `a64f464c720ebaed`: a block's eight rays are read from the lanes of their numbers;
/// - `bad01f53f53248e5`: a quarter of the tile lies within one wave.
///
/// (Not named: groups of 32 threads and less, which are one wave whatever the order of its
/// threads is, unless a source reads a lane by a thread's number: those rest on the order
/// within a wave, as the translations of the same programs do.)
///
/// With each, whether it is used where the card could not be asked ([`Rows::Unknown`]): the three
/// that players have had since before the question was put are, so that nothing changes for them
/// without a finding; every later one is not: it has to be shown that it may run.
pub(crate) const NATIVES_ON_ROWS: [(&str, bool); 6] = [
    ("03546d9c50d82518", true),
    ("f0c91b4d2578f5bf", true),
    ("2561af9577c47289", true),
    ("117143a278e9a631", false),
    ("a64f464c720ebaed", false),
    ("bad01f53f53248e5", false),
];

/// What the host found out for [`NATIVES_ON_ROWS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Rows {
    /// No host has asked (an offline tool, a test): all are used.
    NotAsked,
    /// The card showed rows in order: all are used.
    Shown,
    /// It showed another layout: none is used.
    Other,
    /// The probe did not run: only those marked so are used.
    Unknown,
}

/// The one group size [`NATIVES_ON_ROWS`] have.
const NATIVES_GROUP: u32 = 64;

/// Whether the probe's `words` also show thread `32k + i` as lane `i`: [`wave_rows::rows_hold`] and the order.
pub(crate) fn lanes_in_order(threads: u32, groups: u32, words: &[u32]) -> Result<(), String> {
    wave_rows::rows_hold(threads, groups, words)?;
    for (thread, stored) in words.chunks_exact(2).enumerate() {
        let (index, lane) = (thread as u32 % threads, stored[0] & 0xFFFF);
        if lane != index % 32 {
            return Err(format!("group {}, thread {index}: lane {lane}, not {}", thread as u32 / threads, index % 32));
        }
    }
    Ok(())
}

/// What the host found, a [`Rows`] as its number.
static NATIVES_ROWS: AtomicU8 = AtomicU8::new(Rows::NotAsked as u8);

/// Tells what the card showed of what [`NATIVES_ON_ROWS`] need ([`lanes_in_order`] for
/// [`NATIVES_GROUP`]). Before the first of them is looked up.
pub(crate) fn set_natives_rows(found: Rows) {
    NATIVES_ROWS.store(found as u8, Relaxed);
}

/// Whether the replacement for the compute program `hash` may be used on this card: it is none
/// of [`NATIVES_ON_ROWS`], or [`Rows`] lets it.
pub(crate) fn native_allowed(hash: &str) -> bool {
    let found = match NATIVES_ROWS.load(Relaxed) {
        1 => Rows::Shown,
        2 => Rows::Other,
        3 => Rows::Unknown,
        _ => Rows::NotAsked,
    };
    allowed(hash, found)
}

/// [`native_allowed`] for what was found.
pub(crate) fn allowed(hash: &str, found: Rows) -> bool {
    NATIVES_ON_ROWS.iter().find(|n| n.0 == hash).is_none_or(|(_, unasked)| match found {
        Rows::NotAsked | Rows::Shown => true,
        Rows::Other => false,
        Rows::Unknown => *unasked,
    })
}

/// How long one probe may take on the card: it is three dispatches of at most 16,384
/// threads that store two dwords each. A card that needs longer is busy with something
/// else, and the answer is then no.
const WAIT_MS: u32 = 2000;

/// What the card was found to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// `LARP_WAVE_ROWS` is not on: nothing was run, and the translator is not told.
    NotAsked,
    /// The host runs waves of 64: no program is split, the form has nothing to number.
    WideWaves,
    /// Every group size the rule covers is laid out as rows of 32-lane waves.
    Rows,
    /// A probe did not run, or stored another layout: the group size and why.
    No(u32, String),
}

impl Answer {
    /// What the translator is told (`wave_rows::set_host_wave_rows`); `None`: nothing.
    pub(crate) fn told(&self) -> Option<bool> {
        match self {
            Answer::NotAsked => None,
            Answer::Rows => Some(true),
            Answer::WideWaves | Answer::No(..) => Some(false),
        }
    }
}

/// The answer from the probes: `run(threads)` gives what the probe of that group size
/// stored (`2 * threads * PROBE_GROUPS` dwords) or why it did not run. Rows only when every
/// size of `GROUPS` ran and `wave_rows::rows_hold` says so of each; the first that does not
/// ends it, and no later one is run.
pub(crate) fn judge(asked: bool, wave32: bool, mut run: impl FnMut(u32) -> Result<Vec<u32>, String>) -> Answer {
    if !asked {
        return Answer::NotAsked;
    }
    if !wave32 {
        return Answer::WideWaves;
    }
    for threads in GROUPS {
        let held = run(threads).and_then(|words| wave_rows::rows_hold(threads, PROBE_GROUPS, &words));
        if let Err(why) = held {
            return Answer::No(threads, why);
        }
    }
    Answer::Rows
}

/// What the probe says for the hand-written programs that rest on rows (`NATIVES_ON_ROWS`), and in words.
/// (Also on a card whose widest wave is 64: these programs and the probe both ask for waves of 32.)
pub(crate) fn judge_natives(stored: Result<Vec<u32>, String>) -> (Rows, String) {
    match stored.map(|words| lanes_in_order(NATIVES_GROUP, PROBE_GROUPS, &words)) {
        Ok(Ok(())) => (Rows::Shown, "waves of 32 threads in a row".to_owned()),
        Ok(Err(why)) => (Rows::Other, format!("another layout, {why}")),
        Err(why) => (Rows::Unknown, format!("the probe did not run, {why}")),
    }
}

/// Asks the card for the replacements that rest on rows, if the folder has any. One line says what
/// the probe found and which of them are used.
fn ask_for_natives(device: &ID3D12Device) {
    let named: Vec<&str> = NATIVES_ON_ROWS.iter().map(|n| n.0).filter(|h| crate::shader_replace::has_file(h, "compute")).collect();
    if named.is_empty() {
        return;
    }
    let (found, why) = judge_natives(stored(device, NATIVES_GROUP));
    set_natives_rows(found);
    let (used, refused): (Vec<&str>, Vec<&str>) = named.into_iter().partition(|h| allowed(h, found));
    if refused.is_empty() {
        tracing::info!(?used, "replacements that need rows of threads: {why}; all used");
    } else {
        tracing::warn!(?used, ?refused, "replacements that need rows of threads: {why}; for the refused the translation is used");
    }
}

/// Asks the card and tells the translator. Called once, where the host device is made
/// (`host.rs`), after the widest wave is told and before anything is translated or the
/// shader cache's identity is taken.
pub(crate) fn ask(device: &ID3D12Device) {
    ask_for_natives(device);
    let began = std::time::Instant::now();
    let answer = judge(wave_rows::asked(), larp_shader::emit::host_uses_wave32(), |threads| stored(device, threads));
    if let Some(rows) = answer.told() {
        wave_rows::set_host_wave_rows(rows);
    }
    let ms = began.elapsed().as_millis() as u64;
    match &answer {
        Answer::NotAsked => {}
        Answer::WideWaves => {
            tracing::info!("wave rows (LARP_WAVE_ROWS): the host runs waves of 64, nothing to number; off");
        }
        Answer::Rows => tracing::info!(
            ms,
            groups = ?GROUPS,
            "wave rows (LARP_WAVE_ROWS): the card lays one-row groups out as rows of 32-lane waves; on"
        ),
        Answer::No(threads, why) => tracing::warn!(
            ms,
            threads,
            "wave rows (LARP_WAVE_ROWS): off, the probe of this group size did not show rows: {why}"
        ),
    }
}

/// What the probe of `threads` stored on `device`: `2 * threads * PROBE_GROUPS` dwords.
fn stored(device: &ID3D12Device, threads: u32) -> Result<Vec<u32>, String> {
    let name = wave_rows::probe_file(threads);
    let path = crate::shader_replace::built_folder()?.join(wave_rows::PROBE_FOLDER).join(&name);
    let code = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    run(device, &code, threads, PROBE_GROUPS)
}

/// Runs the compiled probe `code` over `groups` groups of `threads` and reads back what it
/// stored.
fn run(device: &ID3D12Device, code: &[u8], threads: u32, groups: u32) -> Result<Vec<u32>, String> {
    let dwords = (2 * threads * groups) as usize;
    let bytes = (dwords * 4) as u64;
    let buffer = |kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> Result<ID3D12Resource, String> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if kind == D3D12_HEAP_TYPE_DEFAULT {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain committed buffer creation (zeroed: no flag asks otherwise).
        unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }
            .map_err(|e| format!("its buffer ({e})"))?;
        made.ok_or_else(|| "its buffer (none made)".to_owned())
    };
    let root = crate::host::root_signature_from_params(
        device,
        &[crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0)],
    )
    .map_err(|e| format!("its root signature ({e})"))?;
    // SAFETY: the description points at the live code and root signature through the call.
    let pso: ID3D12PipelineState = unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })
    }
    .map_err(|e| format!("its pipeline ({e})"))?;
    let words = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)?;
    let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
    // SAFETY: plain D3D12 objects of our own, a list recorded and run once, and a bounded
    // wait on an event of our own; the readback is mapped only once the card has finished.
    unsafe {
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COMPUTE, ..Default::default() })
            .map_err(|e| format!("its queue ({e})"))?;
        let alloc: ID3D12CommandAllocator =
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE).map_err(|e| format!("its allocator ({e})"))?;
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &alloc, None)
            .map_err(|e| format!("its list ({e})"))?;
        list.SetComputeRootSignature(&root);
        list.SetPipelineState(&pso);
        list.SetComputeRootUnorderedAccessView(0, words.GetGPUVirtualAddress());
        list.Dispatch(groups, 1, 1);
        list.ResourceBarrier(&[crate::host::transition(
            &words,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyBufferRegion(&back, 0, &words, 0, bytes);
        list.Close().map_err(|e| format!("its list did not close ({e})"))?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| format!("its fence ({e})"))?;
        let event = CreateEventW(None, false, false, None).map_err(|e| format!("its event ({e})"))?;
        let commands: ID3D12CommandList = list.cast().map_err(|e| format!("its list ({e})"))?;
        queue.ExecuteCommandLists(&[Some(commands)]);
        let waited = queue
            .Signal(&fence, 1)
            .and_then(|()| fence.SetEventOnCompletion(1, event))
            .map(|()| WaitForSingleObject(event, WAIT_MS) == WAIT_OBJECT_0);
        let _ = CloseHandle(event);
        match waited {
            Ok(true) => {}
            other => {
                // The card may still hold these: they are left alive, not released under it.
                std::mem::forget((queue, alloc, list, fence, root, pso, words, back));
                return Err(match other {
                    Err(e) => format!("its run could not be waited for ({e})"),
                    _ => format!("not finished after {WAIT_MS} ms"),
                });
            }
        }
        let range = D3D12_RANGE { Begin: 0, End: bytes as usize };
        let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
        back.Map(0, Some(&range), Some(&mut data)).map_err(|e| format!("its readback ({e})"))?;
        if data.is_null() {
            return Err("its readback (no memory mapped)".to_owned());
        }
        let out = std::slice::from_raw_parts(data.cast::<u32>(), dwords).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the probe stores for `groups` groups of `threads` where thread `i`'s wave is
    /// `wave(i)`: (lane, lane count, lowest, highest).
    fn stored_as(threads: u32, groups: u32, wave: impl Fn(u32) -> (u32, u32, u32, u32)) -> Vec<u32> {
        (0..groups)
            .flat_map(|_| (0..threads))
            .flat_map(|i| {
                let (lane, count, lowest, highest) = wave(i);
                [lane | count << 16, lowest | highest << 16]
            })
            .collect()
    }

    /// Rows: thread `i` is lane `i % 32` of the wave of threads `i - i % 32` on.
    fn rows(i: u32) -> (u32, u32, u32, u32) {
        (i % 32, 32, i & !31, (i & !31) + 31)
    }

    /// NVIDIA's 8 x 8 kind of split: one wave takes the even threads, the other the odd.
    fn interleaved(i: u32) -> (u32, u32, u32, u32) {
        (i / 2 % 32, 32, i & !63 | i % 2, (i & !63) + 62 + i % 2)
    }

    #[test]
    fn rows_in_every_group_size_is_yes_and_each_size_is_asked_once() {
        let mut asked = Vec::new();
        let answer = judge(true, true, |threads| {
            asked.push(threads);
            Ok(stored_as(threads, PROBE_GROUPS, rows))
        });
        assert_eq!(answer, Answer::Rows);
        assert_eq!(answer.told(), Some(true));
        assert_eq!(asked, GROUPS);
    }

    /// The control: one group size laid out otherwise, whichever, is no, with its size named.
    #[test]
    fn another_layout_in_any_one_group_size_is_no() {
        for odd in GROUPS {
            let answer = judge(true, true, |threads| {
                Ok(stored_as(threads, PROBE_GROUPS, if threads == odd { interleaved } else { rows }))
            });
            assert!(matches!(&answer, Answer::No(threads, _) if *threads == odd), "{odd}: {answer:?}");
            assert_eq!(answer.told(), Some(false));
        }
    }

    /// The replacements on rows: rows in order, another layout and a probe that did not run are three answers.
    #[test]
    fn the_natives_question_has_three_answers() {
        let answer = |stored| judge_natives(stored).0;
        assert_eq!(answer(Ok(stored_as(64, PROBE_GROUPS, rows))), Rows::Shown);
        assert_eq!(answer(Ok(stored_as(64, PROBE_GROUPS, interleaved))), Rows::Other);
        assert_eq!(answer(Ok(stored_as(64, PROBE_GROUPS, |i| (31 - i % 32, 32, i & !31, (i & !31) + 31)))), Rows::Other);
        assert_eq!(answer(Ok(vec![0; (2 * 64 * PROBE_GROUPS) as usize])), Rows::Other);
        assert_eq!(answer(Err("not finished after 2000 ms".to_owned())), Rows::Unknown);
    }

    #[test]
    fn the_natives_need_the_lanes_in_order_too() {
        assert_eq!(lanes_in_order(64, 4, &stored_as(64, 4, rows)), Ok(()));
        let turned = |i: u32| (31 - i % 32, 32, i & !31, (i & !31) + 31);
        assert!(wave_rows::rows_hold(64, 4, &stored_as(64, 4, turned)).is_ok());
        assert!(lanes_in_order(64, 4, &stored_as(64, 4, turned)).is_err(), "lanes the other way round");
        assert!(lanes_in_order(64, 4, &stored_as(64, 4, interleaved)).is_err());
    }

    #[test]
    fn only_the_named_natives_go_and_only_where_the_card_showed_another_layout() {
        for (hash, _) in NATIVES_ON_ROWS {
            assert!(allowed(hash, Rows::Shown) && allowed(hash, Rows::NotAsked), "{hash}");
            assert!(!allowed(hash, Rows::Other), "{hash}: used where its waves are not rows");
        }
        for found in [Rows::Other, Rows::Unknown] {
            assert!(allowed("b233a46eb9e0afed", found), "a source without a wave in it");
        }
    }

    /// Where the card could not be asked: those that players had before stay, the later ones go.
    #[test]
    fn a_probe_that_did_not_run_leaves_the_released_natives_only() {
        let used: Vec<&str> = NATIVES_ON_ROWS.iter().map(|n| n.0).filter(|h| allowed(h, Rows::Unknown)).collect();
        assert_eq!(used, ["03546d9c50d82518", "f0c91b4d2578f5bf", "2561af9577c47289"]);
    }

    /// Each named program's source is there, has the group the probe is run for, and says so.
    #[test]
    fn the_named_natives_are_groups_of_64_in_a_row() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        for (hash, _) in NATIVES_ON_ROWS {
            let text = std::fs::read_to_string(folder.join(format!("{hash}.compute.hlsl"))).unwrap_or_else(|e| panic!("{hash}: {e}"));
            assert!(text.contains(&format!("[numthreads({NATIVES_GROUP}, 1, 1)]")) && text.contains("[WaveSize(32)]"), "{hash}");
        }
    }

    /// A probe that cannot run (no file, a refused pipeline, a time-out) is no, and the sizes
    /// after it are not run.
    #[test]
    fn a_probe_that_did_not_run_is_no_and_ends_the_asking() {
        for (failing, why) in [(64, "no file"), (128, "not finished after 2000 ms"), (256, "its pipeline (refused)")] {
            let mut asked = Vec::new();
            let answer = judge(true, true, |threads| {
                asked.push(threads);
                if threads == failing { Err(why.to_owned()) } else { Ok(stored_as(threads, PROBE_GROUPS, rows)) }
            });
            assert_eq!(answer, Answer::No(failing, why.to_owned()));
            assert_eq!(asked.last(), Some(&failing), "asked on after the failure: {asked:?}");
            assert_eq!(answer.told(), Some(false));
        }
    }

    /// What a card that ran nothing leaves in the buffer (zeros), a short read, and too few
    /// groups are each no: a yes needs every thread of every group to have said where it is.
    #[test]
    fn a_buffer_no_thread_wrote_or_of_another_size_is_no() {
        let zeros = judge(true, true, |threads| Ok(vec![0; (2 * threads * PROBE_GROUPS) as usize]));
        assert!(matches!(zeros, Answer::No(64, _)), "{zeros:?}");
        let short = judge(true, true, |threads| Ok(stored_as(threads, PROBE_GROUPS - 1, rows)));
        assert!(matches!(short, Answer::No(64, _)), "{short:?}");
        // one thread of the last group that stored nothing
        let hole = judge(true, true, |threads| {
            let mut words = stored_as(threads, PROBE_GROUPS, rows);
            let n = words.len();
            words[n - 2..].fill(0);
            Ok(words)
        });
        assert!(matches!(hole, Answer::No(64, _)), "{hole:?}");
    }

    /// Without the switch nothing is run and nothing is told; on a host of 64-lane waves
    /// nothing is run and the answer is no.
    #[test]
    fn the_switch_off_or_wide_waves_run_no_probe() {
        let never = |_: u32| -> Result<Vec<u32>, String> { panic!("a probe was run") };
        assert_eq!(judge(false, true, never), Answer::NotAsked);
        assert_eq!(judge(false, false, never), Answer::NotAsked);
        assert_eq!(Answer::NotAsked.told(), None);
        assert_eq!(judge(true, false, never), Answer::WideWaves);
        assert_eq!(Answer::WideWaves.told(), Some(false));
    }

    /// On the card (`with-gpu.sh`). Needs the compiled probes: `target/shader-replace/probe`
    /// as a build of `apps/larp` leaves it, or `LARP_SHADER_REPLACE=<folder>`. The probes run
    /// and their answer is whatever this card does; it is printed, and a probe that could
    /// not run fails the test.
    #[test]
    #[ignore = "requires a D3D12 device with shader model 6.6 and the compiled probes"]
    fn the_probes_run_on_this_card_and_give_an_answer() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("D3D12CreateDevice");
        let device = device.expect("a D3D12 device");
        let mut ran = 0;
        let answer = judge(true, true, |threads| {
            let words = stored(&device, threads)?;
            ran += 1;
            assert_eq!(words.len(), (2 * threads * PROBE_GROUPS) as usize);
            // every thread stored a lane count: the probe ran over the whole buffer
            assert!(words.chunks(2).all(|w| w[0] >> 16 != 0), "{threads}: a thread that stored nothing");
            Ok(words)
        });
        eprintln!("wave rows on this card: {answer:?} ({ran} probes ran)");
        match answer {
            Answer::Rows => assert_eq!(ran, GROUPS.len()),
            // a layout answer (`rows_hold` names the group and thread), not a failure to run
            Answer::No(threads, why) => assert!(why.starts_with("group "), "the probe of {threads} did not run: {why}"),
            other => panic!("{other:?}"),
        }
    }
}
