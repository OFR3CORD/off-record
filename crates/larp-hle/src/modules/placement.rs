//! Which of the host's processors the title runs on.
//!
//! The console is uniform: eight cores of one kind with two hardware
//! threads each, seven of them the title's, which are the fourteen
//! processors its masks count. The title places its threads by those
//! numbers with `SetThreadGroupAffinity`, its only placement call (the five
//! recording threads share 8 to 12). On the console that only keeps groups
//! of threads apart; it says nothing about which of a host's cores are the
//! better ones, and a host has kinds: cores with a larger shared cache, or
//! cores of a faster class.
//!
//! `LARP_CORES` says what is done:
//! - `fast`, the default: the threads that run the title are bound to the
//!   host's better cores ([`better`]), with the layer's threads that do a
//!   frame's work beside them, and the title's masks are not passed on: the
//!   host's scheduler spreads those threads over those cores. Every other
//!   thread runs on all the processors the process was started with, so
//!   that compiles and writes do not take processors from the title's
//!   threads while the others idle: the layer's pipeline workers, its
//!   writers and watchers, the emulated storage, and the host
//!   libraries' threads (the host D3D12's, the card driver's, the
//!   host's thread pool). The process itself is not bound: a thread's mask
//!   must lie inside its process's. A new thread starts with its process's
//!   mask, not its creator's (on Windows; Wine's server does the same), so
//!   each thread is bound by itself, before it runs anything of its own:
//!   - the title's main thread first thing (`spawn_main`'s start, [`title_thread`]);
//!   - every thread a title image creates: the title's `CreateThread` is
//!     this module's, which creates it suspended and binds it ([`CreateThread`]);
//!   - the layer's threads that run title code (the task queues' workers,
//!     delayed deliveries and completions, input callbacks, suspend
//!     routines) as each starts ([`title_thread`]);
//!   - the layer's frame threads as each starts (`larp_gpu::on_frame_thread`).
//!
//!   A mask a title image gives a thread with `SetThreadAffinityMask` (the
//!   video library's, for its own threads: one console processor) is not
//!   passed on either ([`SetThreadAffinityMask`]): it would take the thread
//!   off those cores, or put it on one processor of them.
//!
//!   A thread the card driver starts from the host's own side under Proton
//!   is not a Windows thread: it takes its creator's mask (Linux), which is
//!   all of the process's processors unless a bound thread created it. A host
//!   whose cores are all alike to the process binds nothing.
//! - `title`: the process is not bound, and a mask of console processors is
//!   translated: each console processor is one host core, taken in the
//!   host's order, and the thread may run on every hardware thread of the
//!   cores its mask names. (The call as it was put the five recording
//!   threads on two cores and a half on Windows, which numbers a core's two
//!   hardware threads next to each other: the other hardware thread of a
//!   recording thread's core busy for 76 to 84% of its running time, kernel
//!   traces.) A host that cannot give each console processor
//!   a core of its own gets no placement.
//! - `free`: nothing is bound and no mask is passed on.
//!
//! The audio units' threads (Opus decoders `larp-apu-*`, convolution
//! `larp-dsp-*`, XMA decoders) are placed by `LARP_AUDIO_CORES` ([`audio_thread`]):
//! `fast`, the default, binds them with the frame threads (nothing where
//! nothing is bound), so a hybrid host does not run them on its slower
//! cores; `primary` binds them to one hardware thread of each of those cores
//! (of the process's cores where nothing is bound); `all` leaves them on all
//! the process's processors. Each opts out of power throttling (EcoQoS), as
//! does a title thread that asks for "time critical" (the title's mixer).
//! `LARP_AUDIO_MMCSS=1` (off by default) also registers the Opus and
//! convolution threads, and a title thread that raises itself to "time
//! critical", with MMCSS's "Pro Audio" task. From VODKA db5079b (skuza-oss,
//! "SMT/hybrid CPU audio placement, EcoQoS opt-out and opt-in MMCSS").
#![allow(non_snake_case)]
// Title code calls this through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

/// `GROUP_AFFINITY`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

/// Processors the console gives a title, numbered from 0.
const CONSOLE_PROCESSORS: usize = 14;

/// Why the host has no core for each console processor.
#[derive(Clone, Copy)]
enum NoCores {
    /// The host would not describe its cores.
    NotTold,
    /// Its processors are in more than one group: a thread's mask names
    /// processors of one group only.
    Groups,
    /// It has this many cores of its fastest kind, fewer than the console
    /// has processors.
    Few(usize),
}

/// The host's cores of its fastest kind in the host's order, as the mask of
/// each core's processors: the first [`CONSOLE_PROCESSORS`] of them, one
/// for each console processor.
fn cores() -> &'static Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    static CORES: OnceLock<Result<[u64; CONSOLE_PROCESSORS], NoCores>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = host_cores();
        match &cores {
            Ok(cores) => tracing::info!(
                "thread placement: a console processor is a host core; console processors 0 to {} are the host's \
                 processors {}",
                CONSOLE_PROCESSORS - 1,
                cores.iter().map(|&core| listed(core)).collect::<Vec<_>>().join(", ")
            ),
            Err(why) => tracing::info!(
                "thread placement: the host has no core for each of the console's {CONSOLE_PROCESSORS} processors \
                 ({}); the title's placement of its threads is not passed on",
                match why {
                    NoCores::NotTold => "it would not describe its cores".to_owned(),
                    NoCores::Groups => "its processors are in more than one group".to_owned(),
                    NoCores::Few(cores) => format!("it has {cores} cores of its fastest kind"),
                }
            ),
        }
        cores
    })
}

/// `RelationProcessorCore`.
const CORE: u32 = 0;
/// `RelationCache`.
const CACHE: u32 = 2;

/// The host's description of itself by `relation`
/// (`GetLogicalProcessorInformationEx`): of each entry, its bytes.
fn described(relation: u32) -> Option<Vec<Vec<u8>>> {
    let describe = host!("kernel32.dll", "GetLogicalProcessorInformationEx": extern "system" fn(u32, *mut u8, *mut u32) -> i32);
    let mut len = 0u32;
    describe(relation, std::ptr::null_mut(), &mut len);
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if len == 0 || describe(relation, words.as_mut_ptr().cast(), &mut len) == 0 {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = word(&bytes, at + 4, 4) as usize;
        if size < 8 || at + size > bytes.len() {
            return None;
        }
        if word(&bytes, at, 4) as u32 == relation {
            entries.push(bytes[at..at + size].to_vec());
        }
        at += size;
    }
    Some(entries)
}

/// The `n` bytes of `bytes` at `at` as a number.
fn word(bytes: &[u8], at: usize, n: usize) -> u64 {
    bytes[at..at + n].iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b))
}

/// The host's cores: of each, its efficiency class and its processors.
fn classed_cores() -> Result<Vec<(u8, u64)>, NoCores> {
    /// A `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` of a core with one group:
    /// relationship and size, flags, efficiency class, 20 reserved bytes,
    /// the group count at 30, the group's mask at 32 and its number at 40.
    const ENTRY: usize = 48;
    let mut found = Vec::new();
    for entry in described(CORE).ok_or(NoCores::NotTold)? {
        if entry.len() < ENTRY {
            return Err(NoCores::NotTold);
        }
        if word(&entry, 30, 2) != 1 || word(&entry, 40, 2) != 0 {
            return Err(NoCores::Groups);
        }
        found.push((entry[9], word(&entry, 32, 8)));
    }
    Ok(found)
}

/// The processors under the largest L3 cache(s), restricted to the fastest core class.
///
/// On symmetric multi-CCD CPUs, equally sized L3 domains would otherwise be
/// unioned and disable `fast` placement. Pick the lowest-numbered domain only
/// when it can provide all console processors; otherwise preserve the union.
fn largest_cache_mask(caches: &[(u64, u64)], fast: u64) -> u64 {
    let largest = caches
        .iter()
        .filter(|(_, mask)| *mask & fast != 0)
        .map(|(size, _)| *size)
        .max();
    let Some(largest) = largest else {
        return 0;
    };
    let mut masks: Vec<u64> = caches
        .iter()
        .filter(|(size, mask)| *size == largest && *mask & fast != 0)
        .map(|(_, mask)| *mask & fast)
        .collect();
    masks.sort_unstable();
    masks.dedup();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() > 1
        && let Some(mask) = masks
            .iter()
            .copied()
            .find(|mask| mask.count_ones() >= CONSOLE_PROCESSORS as u32)
    {
        return mask;
    }
    masks.into_iter().fold(0, |all, mask| all | mask)
}

/// The host's better cores, as a mask of their processors: of its cores of
/// the fastest class, those under the largest third-level cache where cache
/// sizes differ, or one sufficiently large domain when equal-sized L3 caches
/// span multiple CCDs; otherwise all of that class. `None` where the host
/// does not describe its cores or has several processor groups.
fn better() -> Option<u64> {
    /// A cache's entry: its level at 8, its size at 12, its processors'
    /// mask at 40 and their group at 48.
    const ENTRY: usize = 56;
    let cores = classed_cores().ok()?;
    let fastest = cores.iter().map(|core| core.0).max()?;
    let fast = cores.iter().filter(|core| core.0 == fastest).fold(0, |all, core| all | core.1);
    // (size, the processors under it) of each third-level cache over them.
    let caches: Vec<(u64, u64)> = described(CACHE)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.len() >= ENTRY && entry[8] == 3 && word(entry, 48, 2) == 0)
        .map(|entry| (word(entry, 12, 4), word(entry, 40, 8)))
        .filter(|cache| cache.1 & fast != 0)
        .collect();
    let under = largest_cache_mask(&caches, fast);
    Some(if under & fast != 0 { under & fast } else { fast })
}

/// What `LARP_CORES` asks for (the module's text).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Fast,
    Title,
    Free,
}

/// The mode, read when first asked ([`start`]).
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_mode(std::env::var_os("LARP_CORES").as_deref());
        if mode == Mode::Free {
            tracing::info!("thread placement: LARP_CORES=free; nothing is bound");
        }
        mode
    })
}

/// `LARP_CORES` (`fast`, `title` or `free`), as [`larp_core::switch::word`]
/// reads it: anything else is [`Mode::Fast`].
fn parse_mode(value: Option<&std::ffi::OsStr>) -> Mode {
    match larp_core::switch::word_in("LARP_CORES", value, &["fast", "title", "free"]) {
        Some("title") => Mode::Title,
        Some("free") => Mode::Free,
        _ => Mode::Fast,
    }
}

/// Reads the mode and, in [`Mode::Fast`], which processors threads are
/// bound to, and has the layer's frame threads bound as they start. Called
/// once, before any title code runs.
pub fn start() {
    if bound_to().is_some() {
        larp_gpu::on_frame_thread(frame_thread);
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(report);
    }
}

/// The processors the title's threads and the layer's frame threads are
/// bound to (the module's text): in [`Mode::Fast`] the host's better cores
/// within the process's processors, where they are fewer than those;
/// otherwise none, and nothing is bound.
fn bound_to() -> Option<usize> {
    static BOUND: OnceLock<Option<usize>> = OnceLock::new();
    *BOUND.get_or_init(|| if mode() == Mode::Fast { chosen() } else { None })
}

fn chosen() -> Option<usize> {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 {
        tracing::warn!("thread placement: the host would not say the process's processors; nothing is bound");
        return None;
    }
    let Some(better) = better() else {
        tracing::info!("thread placement: the host does not describe its cores in one group; nothing is bound");
        return None;
    };
    // (Inside what the process was started with.)
    let wanted = better & allowed as u64;
    if wanted == 0 || wanted == allowed as u64 {
        tracing::info!(
            processors = listed(allowed as u64),
            "thread placement: the host's cores are all alike to the process; nothing is bound"
        );
        return None;
    }
    tracing::info!(
        bound = listed(wanted),
        free = listed(allowed as u64),
        "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
         as each starts; every other thread (pipeline compiles, the layer's writers, storage, the host \
         libraries' threads) runs on all of the process's processors; the audio units' threads go by LARP_AUDIO_CORES"
    );
    Some(wanted as usize)
}

/// Whose a bound thread is.
#[derive(Clone, Copy)]
enum Side {
    Title,
    Layer,
}

/// Threads bound so far: the title's, the layer's frame threads; and binds
/// the host refused.
static BOUND_THREADS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Binds `thread` to [`bound_to`]'s processors, if any.
fn bind(thread: *mut c_void, side: Side) {
    let Some(mask) = bound_to() else { return };
    let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
    if set(thread, mask) == 0 {
        if BOUND_THREADS[2].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "thread placement: the host refused to bind a thread; it runs on all of the process's processors"
            );
        }
        return;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
}

fn current_thread() -> *mut c_void {
    host!("kernel32.dll", "GetCurrentThread": extern "system" fn() -> *mut c_void)()
}

/// `THREAD_PRIORITY_TIME_CRITICAL`.
const TIME_CRITICAL: i32 = 15;

/// Where the audio units' threads run (`LARP_AUDIO_CORES`, the module's text).
#[derive(Clone, Copy, Debug, PartialEq)]
enum AudioCores {
    Fast,
    Primary,
    All,
}

impl AudioCores {
    fn parse(value: Option<&std::ffi::OsStr>) -> Self {
        match larp_core::switch::word_in("LARP_AUDIO_CORES", value, &["fast", "primary", "all"]) {
            Some("primary") => Self::Primary,
            Some("all") => Self::All,
            _ => Self::Fast,
        }
    }

    fn get() -> Self {
        static POLICY: OnceLock<AudioCores> = OnceLock::new();
        *POLICY.get_or_init(|| Self::parse(std::env::var_os("LARP_AUDIO_CORES").as_deref()))
    }

    /// The mask its threads are bound to, if any: `bound` the frame
    /// threads', `primary` one hardware thread of each of their cores.
    fn mask(self, bound: Option<usize>, primary: Option<usize>) -> Option<usize> {
        match self {
            Self::Fast => bound,
            Self::Primary => primary.or(bound),
            Self::All => None,
        }
    }
}

/// The cores threads run on: the bound processors ([`bound_to`]), or else
/// the process's; one hardware thread of each such core (the lowest), if
/// fewer than those; and their number (0 where the host does not describe
/// its cores).
fn primary() -> (Option<usize>, usize) {
    static PRIMARY: OnceLock<(Option<usize>, usize)> = OnceLock::new();
    *PRIMARY.get_or_init(|| {
        let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
        let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
        let (mut allowed, mut system) = (0usize, 0usize);
        if get(process, &mut allowed, &mut system) == 0 {
            return (None, 0);
        }
        let frame = bound_to().unwrap_or(allowed) as u64;
        primary_of(&classed_cores().unwrap_or_default(), frame)
    })
}

/// [`primary`] of `cores` (their processors' masks) within `frame`.
fn primary_of(cores: &[(u8, u64)], frame: u64) -> (Option<usize>, usize) {
    let mask = cores.iter().fold(0u64, |all, &(_, siblings)| {
        let here = siblings & frame;
        all | (here & here.wrapping_neg())
    });
    let restricted = (mask != 0 && mask != frame).then_some(mask as usize);
    (restricted, mask.count_ones() as usize)
}

/// The cores (not hardware threads) the title's and frame threads run on;
/// half the logical processors where the host does not describe its cores.
pub(crate) fn physical_fast_cores() -> usize {
    match primary().1 {
        0 => (std::thread::available_parallelism().map_or(2, |n| n.get()) / 2).max(1),
        n => n,
    }
}

/// Keeps `thread` out of power throttling (EcoQoS) even if the process's
/// opt-out (`crate::runtime`) did not take.
fn keep_thread_speed(thread: *mut c_void) -> bool {
    use windows_sys::Win32::System::Threading::{
        SetThreadInformation, THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        THREAD_POWER_THROTTLING_STATE, ThreadPowerThrottling,
    };
    let keep = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: a thread handle the caller holds, and the state for this call only.
    unsafe { SetThreadInformation(thread, ThreadPowerThrottling, (&raw const keep).cast(), size_of_val(&keep) as u32) != 0 }
}

/// A registration of this thread with MMCSS's "Pro Audio" task, reverted
/// when dropped, on the thread that made it (not `Send`).
pub(crate) struct ProAudio {
    handle: *mut c_void,
    revert: unsafe extern "system" fn(*mut c_void) -> i32,
}

impl Drop for ProAudio {
    fn drop(&mut self) {
        // SAFETY: this guard's one registration, on its thread.
        unsafe { (self.revert)(self.handle) };
    }
}

fn register_pro_audio() -> Option<ProAudio> {
    type Set = unsafe extern "system" fn(*const u16, *mut u32) -> *mut c_void;
    type Revert = unsafe extern "system" fn(*mut c_void) -> i32;
    static AVRT: OnceLock<Option<(Set, Revert)>> = OnceLock::new();
    let &(set, revert) = AVRT
        .get_or_init(|| {
            let set = crate::host::function("avrt.dll", "AvSetMmThreadCharacteristicsW")?;
            let revert = crate::host::function("avrt.dll", "AvRevertMmThreadCharacteristics")?;
            // SAFETY: the System32 exports' documented signatures.
            Some(unsafe { (std::mem::transmute::<usize, Set>(set), std::mem::transmute::<usize, Revert>(revert)) })
        })
        .as_ref()?;
    let mut index = 0;
    // SAFETY: a NUL-terminated task name and a writable task index.
    let handle = unsafe { set(windows_sys::w!("Pro Audio"), &mut index) };
    (!handle.is_null()).then_some(ProAudio { handle, revert })
}

/// `LARP_AUDIO_MMCSS` (off by default; the module's text): its author keeps
/// it opt-in, as more real-time threads can starve those they wait for on
/// hybrid and six-core hosts.
pub(crate) fn audio_mmcss() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_AUDIO_MMCSS"))
}

/// Places the calling thread, one of the audio units' (the module's text):
/// bound per `LARP_AUDIO_CORES`, and with `priority` out of power throttling
/// at that priority, registered with MMCSS if `mmcss`. The guard is kept
/// for the thread's life.
#[must_use]
pub(crate) fn audio_thread(priority: Option<i32>, role: &'static str, mmcss: bool) -> Option<ProAudio> {
    let thread = current_thread();
    let bound = AudioCores::get().mask(bound_to(), primary().0);
    let bound_ok = bound.is_none_or(|mask| {
        let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
        set(thread, mask) != 0
    });
    let priority = priority?;
    let kept = keep_thread_speed(thread);
    // SAFETY: this thread's own pseudo handle.
    let raised = unsafe { windows_sys::Win32::System::Threading::SetThreadPriority(thread, priority) != 0 };
    let guard = if mmcss { register_pro_audio() } else { None };
    static SAID: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.contains(&role) {
        said.push(role);
        tracing::info!(
            role,
            priority,
            raised,
            eco_qos_off = kept,
            bound = ?bound.filter(|_| bound_ok).map(|m| listed(m as u64)),
            mmcss = guard.is_some(),
            "audio: worker thread placement (LARP_AUDIO_CORES, LARP_AUDIO_MMCSS; said once per kind)"
        );
    }
    guard
}

thread_local! {
    /// This title thread's MMCSS registration, made when it raised itself
    /// to "time critical" ([`SetThreadPriority`], `LARP_AUDIO_MMCSS`).
    static TITLE_AUDIO: std::cell::Cell<Option<ProAudio>> = const { std::cell::Cell::new(None) };
    /// It asked for one (once, whether or not it was given).
    static TITLE_ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A title thread was set to `priority` by itself: with `LARP_AUDIO_MMCSS`,
/// registered with "Pro Audio" on its first "time critical", reverted when
/// it lowers itself again.
fn title_audio(priority: i32, register: impl FnOnce() -> Option<ProAudio>) {
    if priority == TIME_CRITICAL {
        if !TITLE_ASKED.replace(true) {
            let guard = register();
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::info!(mmcss = guard.is_some(), "audio: a title thread raised itself to time critical (LARP_AUDIO_MMCSS)"));
            TITLE_AUDIO.set(guard);
        }
    } else if TITLE_ASKED.replace(false) {
        drop(TITLE_AUDIO.take());
    }
}

/// Binds the calling thread, one that runs title code, where the title's
/// threads run (the module's text). Called first by such a thread.
pub fn title_thread() {
    bind(current_thread(), Side::Title);
}

/// [`title_thread`] for a thread of the layer's that does a frame's work
/// (`larp_gpu::on_frame_thread`).
fn frame_thread() {
    bind(current_thread(), Side::Layer);
}

/// The report's line, when threads were bound since the last one.
#[cfg(feature = "diagnostics")]
fn report() {
    static SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);
    let now: [u64; 3] = std::array::from_fn(|i| BOUND_THREADS[i].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == now {
        return;
    }
    *said = now;
    tracing::debug!(
        "thread placement: bound to the better cores so far: {} title threads, {} of the layer's frame threads; \
         {} binds refused",
        now[0],
        now[1],
        now[2]
    );
}

/// `CREATE_SUSPENDED`.
const CREATE_SUSPENDED: u32 = 4;

/// A title image's new thread, bound where the title's threads run (the
/// module's text) before it runs: created suspended, bound, then let go
/// unless the title asked for it suspended.
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    let create = host!("kernel32.dll", "CreateThread": extern "system" fn(*const c_void, usize, *const c_void, *mut c_void, u32, *mut u32) -> *mut c_void);
    if bound_to().is_none() {
        return create(attributes, stack, start, parameter, flags, id);
    }
    let thread = create(attributes, stack, start, parameter, flags | CREATE_SUSPENDED, id);
    if thread.is_null() {
        return thread;
    }
    bind(thread, Side::Title);
    if flags & CREATE_SUSPENDED == 0 {
        host!("kernel32.dll", "ResumeThread": extern "system" fn(*mut c_void) -> u32)(thread);
    }
    thread
}

/// A title image's mask for a thread: in [`Mode::Fast`] not passed on (the
/// module's text; the answer is the mask the thread is taken to have, the
/// better cores); in the other modes the host's call as it is.
pub extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    static SAID: std::sync::Once = std::sync::Once::new();
    match bound_to() {
        Some(bound) => {
            SAID.call_once(|| {
                tracing::debug!(
                    asked = listed(mask as u64),
                    "thread placement: a title image places a thread with SetThreadAffinityMask; not passed on"
                )
            });
            bound
        }
        None => host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(thread, mask),
    }
}

fn host_cores() -> Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    // (efficiency class, the core's processors)
    let found = classed_cores()?;
    // On a host with two kinds of core, the faster kind (the higher class).
    let fastest = found.iter().map(|core| core.0).max().ok_or(NoCores::NotTold)?;
    let mut masks: Vec<u64> = found.iter().filter(|core| core.0 == fastest && core.1 != 0).map(|core| core.1).collect();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() < CONSOLE_PROCESSORS {
        return Err(NoCores::Few(masks.len()));
    }
    Ok(std::array::from_fn(|k| masks[k]))
}

/// The processors of `mask` as text: "8-12", "0-7, 13".
fn listed(mask: u64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < 64 {
        if mask >> n & 1 == 0 {
            n += 1;
            continue;
        }
        let first = n;
        while n < 64 && mask >> n & 1 == 1 {
            n += 1;
        }
        out.push(if n - 1 == first { format!("{first}") } else { format!("{first}-{}", n - 1) });
    }
    out.join(", ")
}

/// What the layer does with a mask the title places a thread with, in
/// [`Mode::Title`].
enum Placed {
    /// A mask of console processors: these host processors.
    Host(u64),
    /// A mask of console processors on a host with no core for each: the
    /// thread is not placed.
    Dropped,
    /// Not console processors (no processor, or one past the console's:
    /// the title's mask of "all", which it makes from the host's own
    /// count): to the host as it is.
    AsItIs,
}

fn placed(mask: u64) -> Placed {
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 {
        return Placed::AsItIs;
    }
    match cores() {
        Ok(cores) => Placed::Host(
            (0..CONSOLE_PROCESSORS).filter(|k| mask >> k & 1 == 1).fold(0, |host, k| host | cores[k]),
        ),
        Err(_) => Placed::Dropped,
    }
}

/// Says each mask of console processors the title places threads with once,
/// with what became of it.
fn said(mask: u64, host: Option<u64>, done: bool) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match host {
        Some(host) => tracing::debug!(
            console = listed(mask),
            host = listed(host),
            accepted = done,
            "thread placement: the title places a thread on console processors; it runs on the host's"
        ),
        None => tracing::debug!(console = listed(mask), "thread placement: the title places a thread on console processors; not passed on"),
    }
}

/// The title's placement of a thread: not passed on, or translated from the
/// console's processors to the host's, by the mode (the module's text).
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GroupAffinity,
    previous: *mut GroupAffinity,
) -> i32 {
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    if affinity.is_null() {
        return set(thread, affinity, previous);
    }
    // SAFETY: the title passes a `GROUP_AFFINITY`.
    let asked = unsafe { affinity.read_unaligned() };
    let placed = if mode() == Mode::Title { placed(asked.mask as u64) } else { Placed::Dropped };
    match placed {
        Placed::AsItIs => set(thread, affinity, previous),
        Placed::Host(mask) => {
            // (The group as the title has it: it reads the thread's own
            // first, and the cores are all of group 0.)
            let host = GroupAffinity { mask: mask as usize, ..asked };
            let done = set(thread, &host, previous);
            said(asked.mask as u64, Some(mask), done != 0);
            done
        }
        Placed::Dropped => {
            said(asked.mask as u64, None, true);
            if previous.is_null() {
                return 1;
            }
            // What the thread has, as the call would have told it.
            let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
            get(thread, previous)
        }
    }
}

/// The title's thread priorities, as given to the host (port of main's
/// `kernel.rs` `title_priority`/`held_at`, 1ce7cc4c4 and a606a442b).
///
/// - `LARP_TITLE_PRIORITIES` (on by default; `0` passes the title's asks
///   unchanged): the title's "idle" and "lowest" threads (the streaming
///   pager's among them) run "below normal". On the console they get what the
///   rest of the title leaves of its cores; on a PC with other programs and
///   the layer's own workers busy such a thread ran once in four seconds, and
///   the loading that waits for it with it (loads seen done 1.1 s late on
///   average, 4.8 s at worst).
/// - `LARP_TITLE_PRIORITY_MAX=n` (-1 to 2, 0 by default; 2 caps nothing):
///   every title thread held at `n` at most, but for "time critical" (the
///   title's audio thread), which is kept. Ten of the title's job threads ask
///   for "highest" and spin while they wait; with `n = 0` a heavy stretch went
///   from 44.7 to 40.8 ms on an RTX 5070 and a 7500X3D (main a606a442b).
///
/// Background mode begin/end is no level: passed on as asked.
fn title_priority(asked: i32, raise: bool, max: i32) -> i32 {
    const IDLE: i32 = -15;
    const LOWEST: i32 = -2;
    const BELOW_NORMAL: i32 = -1;
    const HIGHEST: i32 = 2;
    let given = match asked {
        IDLE..=LOWEST if raise => BELOW_NORMAL,
        other => other,
    };
    if given <= HIGHEST { given.min(max) } else { given }
}

/// `LARP_TITLE_PRIORITY_MAX`, clamped to -1..=2; 0 (normal) where it is
/// unset or no number.
fn priority_max(value: Option<&std::ffi::OsStr>) -> i32 {
    value.and_then(|v| v.to_str()?.trim().parse::<i32>().ok()).unwrap_or(0).clamp(-1, 2)
}

fn priority_rules() -> (bool, i32) {
    static RULES: OnceLock<(bool, i32)> = OnceLock::new();
    *RULES.get_or_init(|| {
        let raise = !std::env::var_os("LARP_TITLE_PRIORITIES").is_some_and(|v| v == "0");
        let max = priority_max(std::env::var_os("LARP_TITLE_PRIORITY_MAX").as_deref());
        tracing::info!(max, "the title's thread priorities are capped (LARP_TITLE_PRIORITY_MAX, 2 caps nothing), time critical kept");
        (raise, max)
    })
}

/// The title's thread priority: [`title_priority`]. Each value the title asks
/// for is logged once.
pub extern "system" fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32 {
    static ASKED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    let (raise, max) = priority_rules();
    let given = title_priority(priority, raise, max);
    {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if !asked.contains(&priority) {
            asked.push(priority);
            tracing::info!(asked = priority, given, "a title thread asks for this priority (logged once per value)");
        }
    }
    let set = host!("kernel32.dll", "SetThreadPriority": extern "system" fn(*mut c_void, i32) -> i32);
    let done = set(thread, given);
    if done == 0 {
        return done;
    }
    if given == TIME_CRITICAL {
        // The title's mixer: kept off throttled clocks, and placed as the
        // audio units are with `LARP_AUDIO_CORES=primary` (not over a
        // translated mask, `LARP_CORES=title`).
        keep_thread_speed(thread);
        if AudioCores::get() == AudioCores::Primary
            && mode() != Mode::Title
            && let Some(mask) = AudioCores::Primary.mask(bound_to(), primary().0)
        {
            let bind = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
            bind(thread, mask);
        }
    }
    if audio_mmcss() {
        use windows_sys::Win32::System::Threading::{GetCurrentThreadId, GetThreadId};
        // MMCSS registers and reverts the calling thread only.
        // SAFETY: a handle the host just took; a failed query is 0.
        if unsafe { GetThreadId(thread) == GetCurrentThreadId() } {
            let had = TITLE_ASKED.get();
            title_audio(given, register_pro_audio);
            if had && !TITLE_ASKED.get() {
                // The revert can put back the priority MMCSS raised from.
                set(thread, given);
            }
        }
    }
    done
}

/// `LARP_PRIORITY_BOOST` (on unless `0`/`off`): the title turns Windows'
/// dynamic priority boost (the wake boost) off for the whole process at start
/// with `SetProcessPriorityBoost`, which takes it from the layer's threads too
/// (the list translators, the relay and lander, the audio units). A call that
/// asks the boost off is answered done and not passed on, so the boost stays on
/// as for any Windows program; a call asking it on goes to the host. `0`: the
/// call goes to the host as asked (the old path). Ported from RicerBoy /
/// DropItLikeItsHot larp-dilih v1.2.3 via Vertex 2.0.5 (GIMZZY),
/// `engine-cnf/crates/larp-hle/src/modules/placement.rs` (`boost_mode`,
/// `SetProcessPriorityBoost`), GPL-3.0-or-later.
fn keep_boost(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "off"))
}

pub extern "system" fn SetProcessPriorityBoost(process: *mut c_void, disable: i32) -> i32 {
    static KEEP: OnceLock<bool> = OnceLock::new();
    let keep = *KEEP.get_or_init(|| {
        let keep = keep_boost(std::env::var("LARP_PRIORITY_BOOST").ok().as_deref());
        tracing::info!(keep, "the title's SetProcessPriorityBoost: the wake boost is kept on (LARP_PRIORITY_BOOST=0: as asked)");
        keep
    });
    if keep && disable != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("the title asks the process's wake boost off; kept on (LARP_PRIORITY_BOOST)"));
        return 1;
    }
    let set = host!("kernel32.dll", "SetProcessPriorityBoost": extern "system" fn(*mut c_void, i32) -> i32);
    set(process, disable)
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "placement",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processtopology-*",
            "api-ms-win-core-processthreads-*",
        ],
        exports: vec![hle_export!(SetThreadGroupAffinity), hle_export!(SetThreadAffinityMask), hle_export!(CreateThread), hle_export!(SetThreadPriority), hle_export!(SetProcessPriorityBoost)],
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioCores, CONSOLE_PROCESSORS, Mode, largest_cache_mask, parse_mode, primary_of, title_priority};
    use std::ffi::OsStr;

    #[test]
    fn audio_cores_are_fast_unless_asked() {
        for value in [None, Some(""), Some("fast"), Some("other")] {
            assert_eq!(AudioCores::parse(value.map(OsStr::new)), AudioCores::Fast, "{value:?}");
        }
        assert_eq!(AudioCores::parse(Some(OsStr::new(" Primary "))), AudioCores::Primary);
        assert_eq!(AudioCores::parse(Some(OsStr::new("all"))), AudioCores::All);
        assert_eq!(AudioCores::Fast.mask(Some(0xff), Some(0x55)), Some(0xff));
        assert_eq!(AudioCores::Fast.mask(None, Some(0x55)), None);
        assert_eq!(AudioCores::Primary.mask(Some(0xff), Some(0x55)), Some(0x55));
        assert_eq!(AudioCores::Primary.mask(Some(0xff), None), Some(0xff));
        assert_eq!(AudioCores::All.mask(Some(0xff), Some(0x55)), None);
    }

    /// One hardware thread of each core within the frame's processors, and
    /// how many cores those are.
    #[test]
    fn primary_takes_one_hardware_thread_a_core() {
        // 8 cores of two threads (a 9800X3D): all of them.
        let smt: Vec<_> = (0..8).map(|i| (1, 3u64 << (2 * i))).collect();
        assert_eq!(primary_of(&smt, 0xffff), (Some(0x5555), 8));
        // Bound to the first four cores.
        assert_eq!(primary_of(&smt, 0x00ff), (Some(0x0055), 4));
        // A process with only the second threads of two cores: nothing to narrow.
        assert_eq!(primary_of(&smt, 0x000a), (None, 2));
        // 6 P-cores with two threads and 8 E-cores, bound to the P-cores.
        let mut hybrid = smt[..6].to_vec();
        hybrid.extend((12..20).map(|i| (0, 1u64 << i)));
        assert_eq!(primary_of(&hybrid, 0x0fff), (Some(0x0555), 6));
        // No SMT: nothing to narrow.
        let plain: Vec<_> = (0..8).map(|i| (0, 1u64 << i)).collect();
        assert_eq!(primary_of(&plain, 0xff), (None, 8));
        // The host did not describe its cores.
        assert_eq!(primary_of(&[], 0xff), (None, 0));
    }

    /// A title thread is registered once on its first "time critical", and
    /// the registration goes when it lowers itself; a refused one is not
    /// asked again until then.
    #[test]
    fn title_audio_registers_once_and_reverts_on_lowering() {
        use super::{ProAudio, TITLE_ASKED, title_audio};
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
        static REVERTS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn revert(_: *mut std::ffi::c_void) -> i32 {
            REVERTS.fetch_add(1, Relaxed);
            1
        }
        std::thread::spawn(|| {
            for priority in [0, 2] {
                title_audio(priority, || panic!("not time critical"));
            }
            let mut asked = 0;
            for _ in 0..3 {
                title_audio(15, || {
                    asked += 1;
                    None
                });
            }
            assert_eq!(asked, 1);
            title_audio(2, || panic!("lowering"));
            assert!(!TITLE_ASKED.get());
            title_audio(15, || Some(ProAudio { handle: std::ptr::dangling_mut(), revert }));
            title_audio(15, || panic!("registered"));
            assert_eq!(REVERTS.load(Relaxed), 0);
            title_audio(0, || panic!("lowering"));
            assert_eq!(REVERTS.load(Relaxed), 1);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn priority_boost_kept_unless_zero_or_off() {
        assert!(super::keep_boost(None));
        assert!(super::keep_boost(Some("1")));
        assert!(super::keep_boost(Some("keep")));
        assert!(!super::keep_boost(Some("0")));
        assert!(!super::keep_boost(Some(" OFF ")));
    }

    #[test]
    fn title_priorities_raise_idle_and_lowest_only() {
        let given: Vec<i32> = [-15, -2, -1, 0, 1, 2, 15].into_iter().map(|p| title_priority(p, true, 2)).collect();
        assert_eq!(given, [-1, -1, -1, 0, 1, 2, 15]);
        let asked: Vec<i32> = [-15, -2, -1, 0, 1, 2, 15].into_iter().map(|p| title_priority(p, false, 2)).collect();
        assert_eq!(asked, [-15, -2, -1, 0, 1, 2, 15]);
    }

    #[test]
    fn priority_max_holds_all_but_time_critical() {
        let asks = [-15, -2, -1, 0, 1, 2, 15];
        let held = |max| -> Vec<i32> { asks.iter().map(|&p| title_priority(p, true, max)).collect() };
        assert_eq!(held(0), [-1, -1, -1, 0, 0, 0, 15]);
        assert_eq!(held(1), [-1, -1, -1, 0, 1, 1, 15]);
        assert_eq!(held(-1), [-1, -1, -1, -1, -1, -1, 15]);
    }

    #[test]
    fn unset_the_title_is_held_at_normal() {
        let unset = super::priority_max(None);
        let given: Vec<i32> = [-1, 0, 1, 2, 15].into_iter().map(|p| title_priority(p, true, unset)).collect();
        assert_eq!(given, [-1, 0, 0, 0, 15]);
    }

    #[test]
    fn background_mode_is_no_level_and_not_capped() {
        // THREAD_MODE_BACKGROUND_BEGIN and _END.
        for mode in [0x10000, 0x20000] {
            assert_eq!(title_priority(mode, true, 0), mode);
        }
    }

    #[test]
    fn priority_max_reads_a_clamped_number() {
        let max = |v: &str| super::priority_max(Some(OsStr::new(v)));
        assert_eq!(max("0"), 0);
        assert_eq!(max(" 2 "), 2);
        assert_eq!(max("9"), 2);
        assert_eq!(max("-9"), -1);
        assert_eq!(max("x"), 0);
    }

    #[test]
    fn cores_mode_reads_each_word_whatever_its_case() {
        let mode = |v: &str| parse_mode(Some(OsStr::new(v)));
        assert_eq!(parse_mode(None), Mode::Fast, "unset");
        assert_eq!(mode("fast"), Mode::Fast);
        assert_eq!(mode("title"), Mode::Title);
        assert_eq!(mode("free"), Mode::Free);
        assert_eq!(mode("FREE"), Mode::Free);
        assert_eq!(mode(" Title\r"), Mode::Title);
    }

    #[test]
    fn cores_mode_reads_empty_and_other_values_as_fast() {
        let mode = |v: &str| parse_mode(Some(OsStr::new(v)));
        for value in ["", " ", "fre", "freely", "1"] {
            assert_eq!(mode(value), Mode::Fast, "{value:?}");
        }
    }

    #[test]
    fn symmetric_l3_domains_choose_one_console_sized_domain() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, second), (32, first)], first | second),
            first
        );
    }

    #[test]
    fn symmetric_l3_domains_smaller_than_console_keep_the_union() {
        let first = 0x0fff;
        let second = 0x0fff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (32, second)], first | second),
            first | second
        );
    }

    #[test]
    fn symmetric_l3_tie_uses_the_exact_console_processor_threshold() {
        let fourteen = (1u64 << CONSOLE_PROCESSORS) - 1;
        let second_fourteen = fourteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_fourteen), (32, fourteen)],
                fourteen | second_fourteen
            ),
            fourteen
        );

        let thirteen = (1u64 << (CONSOLE_PROCESSORS - 1)) - 1;
        let second_thirteen = thirteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_thirteen), (32, thirteen)],
                thirteen | second_thirteen
            ),
            thirteen | second_thirteen
        );
    }

    #[test]
    fn unequal_l3_sizes_keep_the_largest_domain() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (96, second)], first | second),
            second
        );
    }

    #[test]
    fn a_single_largest_l3_domain_keeps_existing_selection() {
        let larger_cache = 0x0fff;
        let smaller_cache = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(
                &[(96, larger_cache), (32, smaller_cache)],
                larger_cache | smaller_cache
            ),
            larger_cache
        );
    }

    #[test]
    fn selected_l3_mask_is_limited_to_the_fastest_class() {
        let first = 0xffff;
        let fastest = 0x00ff;
        assert_eq!(largest_cache_mask(&[(96, first)], fastest), fastest);
    }

    #[test]
    fn no_l3_cache_data_returns_an_empty_mask() {
        assert_eq!(largest_cache_mask(&[], u64::MAX), 0);
    }
}
