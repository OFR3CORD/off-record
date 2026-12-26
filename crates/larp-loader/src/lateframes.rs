//! Who runs and who waits in a frame that is late (`larp_gpu::channel::measuring`,
//! `LARP_LATE_FRAMES`).
//!
//! A line about a long frame says what of its time the layer's own timers saw. In many such frames
//! they saw nothing: the title's threads were late with something no timer covers. This names it.
//!
//! In a frame that comes in time the watch does nothing but look at the clock, a hundred times a
//! second. Only once a frame has run [`LATE`] does it look at the threads, every [`EVERY`] until the
//! next present: at the title's main thread, at the thread that presents, and at those that run most
//! by their cycles; not at one whose priority is below normal, a driver's compiler's for example: to
//! stop it takes until it runs again, a quarter of a second and more where every processor is busy
//! (seen in the first flight), and it is named with its share alone. A thread is stopped only for the copy of its registers and of the end of its
//! stack; the walk is made from the copy. So what it costs is paid in frames that are late already,
//! and is said in the line, which has where each of those threads stood and for how many of the
//! looks: `module+offset`, the innermost first, to be read with the build's symbols.
//!
//! The two threads of the title's often wait for a third, and that one may itself stand: in a call of
//! ours, in the driver, in a file read, at a page that has to come from the disk. It does not run, so
//! it is not among those above. From [`DEEP`] on the threads that ran a moment before the frame and
//! run no more are looked at too ([`Watch::sweep`]), and those that stand in such a place are named.
//! That keeps no thread standing for long: [`STILL`] together in a frame, a part of it at a look, and
//! in [`DEEP_FRAMES`] frames a minute; the line says how long it was. `LARP_LATE_STANDS=0` leaves this
//! look out, the rest stays.
//!
//! What is done to a thread while it is stopped is three calls of the system's, and each of them can
//! wait: two looks in the first closing flights with mods kept threads standing for 214 and 73 ms,
//! both while `larp_gpu::drivercache` asked the system for the driver's mapped shader cache (32 GB and
//! more in a view). That they waited for the lock over the process's memory is likely, not shown. A
//! call that waits cannot be broken off. So no thread is stopped while that search and the trim
//! behind it run, nor in the second after ([`AFTER_TRIM`]); none more in a frame once those stopped
//! have stood [`STAND`] together; and none more in the whole run once a single one has stood longer
//! than [`ONCE`]: what else may make a call wait does so once, not twice. The line, or one of its
//! own, says which it was.
//!
//! All it does to other threads or under a lock (a stop, a list of the threads, the names in a line)
//! is done under [`larp_core::leaving`]'s gate, and it ends when that is closed: a watch ended between
//! a stop and its resume would leave nobody to resume that thread, which may be the one that ends the
//! process; one ended inside the loader's or the heap's lock would leave that taken.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, GetProcessIoCounters, IO_COUNTERS, OpenThread,
    ResumeThread, GetThreadPriority, SetThreadPriority, SuspendThread, THREAD_GET_CONTEXT, THREAD_PRIORITY_HIGHEST,
    THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use larp_core::leaving::{Call, driver_call};

use crate::crash::{COPY_SLACK, MAX_FRAMES, locate, unwind_copy};

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> i32;
    fn K32GetProcessMemoryInfo(process: HANDLE, counters: *mut MemoryCounters, bytes: u32) -> i32;
    fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    fn K32GetPerformanceInfo(info: *mut PerformanceInfo, bytes: u32) -> i32;
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut u32, bytes: u32, needed: *mut u32) -> i32;
}

/// `PERFORMANCE_INFORMATION`: counts in pages, but the page's size in bytes.
#[repr(C)]
#[derive(Default)]
struct PerformanceInfo {
    bytes: u32,
    commit: usize,
    commit_limit: usize,
    commit_peak: usize,
    physical: usize,
    available: usize,
    cache: usize,
    kernel: usize,
    paged_pool: usize,
    nonpaged_pool: usize,
    page: usize,
    counts: [u32; 3],
}

/// `PROCESS_MEMORY_COUNTERS`.
#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    bytes: u32,
    page_faults: u32,
    sizes: [usize; 8],
}

/// `MEMORYSTATUSEX`.
#[repr(C)]
#[derive(Default)]
struct MemoryStatus {
    bytes: u32,
    load: u32,
    total: u64,
    available: u64,
    rest: [u64; 5],
}

/// What the process has done with memory pages and files so far.
#[derive(Clone, Copy, Default)]
struct Paged {
    /// Page faults, those the disk had no part in too (the system counts no others by process).
    faults: u32,
    /// Bytes read by calls (not those of files mapped into memory: they are page faults).
    read: u64,
    /// Pages the whole PC read from its disks because somebody touched them, and in how many reads:
    /// out of the page file or a mapped file. `None`: the system does not say.
    disk: Option<(u32, u32)>,
}

/// The whole PC's page reads so far (`SystemPerformanceInformation`: PageReadCount, PageReadIoCount).
fn page_reads() -> Option<(u32, u32)> {
    let mut info = [0u32; 256];
    let mut needed = 0;
    // SAFETY: a plain query into a buffer of the size it is told.
    let status = unsafe { NtQuerySystemInformation(2, info.as_mut_ptr(), size_of_val(&info) as u32, &mut needed) };
    (status >= 0 && needed >= 88).then_some((info[20], info[21]))
}

/// Who holds the PC's memory: this process's working set, the rest that is in use (other programs,
/// the drivers, the system with what it has compressed), the system's pools, and the commit.
fn holders() -> String {
    let mut memory = MemoryCounters { bytes: size_of::<MemoryCounters>() as u32, ..Default::default() };
    let mut pc = PerformanceInfo { bytes: size_of::<PerformanceInfo>() as u32, ..Default::default() };
    // SAFETY: this process; plain queries into structs of their size.
    let ok = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.bytes) != 0
            && K32GetPerformanceInfo(&mut pc, pc.bytes) != 0
    };
    if !ok {
        return String::new();
    }
    let mb = |pages: usize| (pages * pc.page) >> 20;
    let ours = memory.sizes[1] >> 20;
    let used = mb(pc.physical.saturating_sub(pc.available));
    format!(
        " of {} MB (larp and the title hold {ours} MB, all else {} MB; the system's pools {} MB, not all of it in memory; committed {} of {} MB)",
        mb(pc.physical),
        used.saturating_sub(ours),
        mb(pc.paged_pool + pc.nonpaged_pool),
        mb(pc.commit),
        mb(pc.commit_limit),
    )
}

fn paged() -> Paged {
    let mut memory = MemoryCounters { bytes: size_of::<MemoryCounters>() as u32, ..Default::default() };
    let mut files = IO_COUNTERS::default();
    // SAFETY: this process; plain queries into structs of their size.
    unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.bytes);
        GetProcessIoCounters(GetCurrentProcess(), &mut files);
    }
    Paged { faults: memory.page_faults, read: files.ReadTransferCount, disk: page_reads() }
}

/// The PC's memory that is free to be used, in MB.
fn available_mb() -> u64 {
    let mut status = MemoryStatus { bytes: size_of::<MemoryStatus>() as u32, ..Default::default() };
    // SAFETY: a plain query into a struct of its size.
    unsafe { GlobalMemoryStatusEx(&mut status) };
    status.available >> 20
}

/// The frame that runs now, as the presents' side knows it.
#[derive(Clone, Copy)]
pub struct Frame {
    /// The title's presents so far.
    pub presents: u64,
    /// Since the last of them.
    pub runs: Duration,
    /// Whether the world is shown: loading is not watched.
    pub world: bool,
    /// The thread that presented last (its id; 0: none yet).
    pub presenter: u32,
}

/// How long a frame has run when the looks begin, where the switch names no other milliseconds.
const LATE: Duration = Duration::from_millis(60);
/// Between two looks at the clock, and between two rounds of looks at the threads.
const EVERY: Duration = Duration::from_millis(10);
const ROUND: Duration = Duration::from_millis(6);
/// Rounds of one frame, and late frames of a run, that are looked at.
const ROUNDS: u32 = 100;
const FRAMES: u32 = 1500;
/// New threads are looked for this often.
const LIST: Duration = Duration::from_secs(20);
/// Threads looked at in a round for having run, and the least they ran of the time since the round
/// before.
const RUNNERS: usize = 3;
const RAN: u64 = 250;
/// The end of a stack copied for a walk.
const COPY: usize = 48 << 10;
/// How long a frame has run when the threads that stand are looked at too, how long all of them
/// together are kept standing for it in one frame and at one round, and frames a minute it is done in.
const DEEP: Duration = Duration::from_millis(80);
const STILL: Duration = Duration::from_micros(2_000);
const STILL_ROUND: Duration = Duration::from_micros(500);
const DEEP_FRAMES: usize = 20;
/// How long all threads stopped in one frame may stand together before no further one is stopped in it,
/// and how long a single one may before none is stopped in this run any more.
const STAND: Duration = Duration::from_millis(3);
const ONCE: Duration = Duration::from_millis(10);
/// No thread is stopped for so long after the driver's cache was looked for or taken out of the working
/// set.
const AFTER_TRIM: Duration = Duration::from_secs(1);
/// Every so often each thread's cycles are noted: who ran since the note before last ran lately.
const NOTE: Duration = Duration::from_millis(500);
/// Threads named for standing, at most.
const NAMED: usize = 8;

struct Thread {
    id: u32,
    handle: HANDLE,
    /// Its environment block (the stack's ends stand there; a fiber has its own).
    teb: usize,
    name: String,
    /// Its cycles at the round before, and at the frame's first round.
    cycles: u64,
    first: u64,
    /// It ran much, at a priority below normal: not stopped.
    low: bool,
    /// Where it stood, and in how many rounds.
    stood: Vec<(Vec<u64>, u32)>,
    /// Whose it is, by its first function.
    of: Of,
    /// Its cycles at the last two notes ([`NOTE`]), the older first.
    noted: [u64; 2],
    /// Where it stood when all that stand were looked at ([`Watch::sweep`]), if that is a place worth
    /// naming; whether it was looked at in this frame, and whether it stood in such a place then.
    held: Vec<(Vec<u64>, u32)>,
    swept: bool,
    holds: bool,
}

/// What a module is to the watch.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Of {
    System,
    Ours,
    Driver,
    Title,
}

#[repr(C, align(16))]
struct Aligned(CONTEXT);

struct Watch {
    threads: Vec<Thread>,
    copy: Vec<u8>,
    listed: Option<Instant>,
    /// The places of the title's image, of ours, of the system's (`module+offset`), kept.
    places: HashMap<u64, String>,
    main: u32,
    /// The name of the module this is in.
    ours: String,
    /// The system's own function that reads a file.
    reads: u64,
    noted: Option<Instant>,
    /// Ticks threads were kept standing in this frame ([`tsc`]).
    still: u64,
    /// Whether threads that stand are looked at (`LARP_LATE_STANDS`, on unless 0).
    stands: bool,
    /// When frames were looked at deep, the last [`DEEP_FRAMES`] of them.
    deep: VecDeque<Instant>,
    /// The process's pages and files early in the frame that presented so many before it.
    paged: (u64, Paged),
    /// Whether the driver's cache is looked for or taken out of the working set now, or was in the last
    /// second; whether that kept this frame's threads from being looked at.
    trims: fn() -> bool,
    trimmed: bool,
    /// A thread stood longer than [`ONCE`]: none is stopped any more.
    gave_up: bool,
    /// What a call takes while the thread is stopped, for the tests.
    #[cfg(test)]
    slow: Duration,
}

/// Starts the watch: `late` milliseconds, 0 for the usual ones. `frame` tells of the frame that
/// runs.
pub fn watch_late_frames(late: u64, frame: fn() -> Frame) {
    let late = if late == 0 { LATE } else { Duration::from_millis(late) };
    let _ = std::thread::Builder::new().name("larp-late-frames".into()).spawn(move || {
        // SAFETY: this thread's own priority. (It runs a few microseconds a look at the clock; it has to
        // run in a late frame though every processor is busy.)
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        tracing::info!(
            "late frames: from {} ms on without a present, where the title's main thread, the one that presents and those \
             that run most stand is noted every {} ms, a line a frame (LARP_LATE_FRAMES, on for the test channel; =0: off)",
            late.as_millis(),
            ROUND.as_millis()
        );
        let mut w = Watch::new();
        let (began, mut said) = (Instant::now(), 0);
        while said < FRAMES {
            std::thread::sleep(EVERY);
            let now = frame();
            if !now.world {
                continue;
            }
            let Some(call) = driver_call() else { return };
            // (The first list opens each of the process's threads: before a late frame needs it.)
            if w.listed.is_none_or(|at| at.elapsed() >= LIST) && now.runs < late / 2 {
                w.list();
            }
            if now.runs < late / 2 {
                w.note();
                if w.paged.0 != now.presents {
                    w.paged = (now.presents, paged());
                }
            }
            drop(call);
            if now.runs < late || w.threads.is_empty() {
                continue;
            }
            said += 1;
            let Some((line, call)) = w.follow(now, frame, driver_call) else { return };
            let share = own_cycles() as f64 / ticks_a_second() / began.elapsed().as_secs_f64();
            tracing::info!("late frame {said}: {line}; the watch has run {:.3} % of one processor's time so far", share * 100.0);
            drop(call);
            // One line a frame, also of one that goes on past the last round.
            while frame().presents == now.presents {
                std::thread::sleep(EVERY);
                if driver_call().is_none() {
                    return;
                }
            }
        }
    });
}

fn cycles_of(thread: HANDLE) -> u64 {
    let mut cycles = 0;
    // SAFETY: an open handle; writes one number.
    unsafe { QueryThreadCycleTime(thread, &mut cycles) };
    cycles
}

/// This thread's.
fn own_cycles() -> u64 {
    // SAFETY: a handle that stands for the calling thread.
    cycles_of(unsafe { GetCurrentThread() })
}

fn tsc() -> u64 {
    // SAFETY: every x86-64 processor has it.
    unsafe { std::arch::x86_64::_rdtsc() }
}

/// Of the clock [`tsc`], measured once over the first use's 5 ms.
fn ticks_a_second() -> f64 {
    static RATE: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *RATE.get_or_init(|| {
        let (a, at) = (tsc(), Instant::now());
        std::thread::sleep(Duration::from_millis(5));
        (tsc() - a) as f64 / at.elapsed().as_secs_f64()
    })
}

fn ticks(d: Duration) -> u64 {
    (d.as_secs_f64() * ticks_a_second()) as u64
}

impl Watch {
    fn new() -> Self {
        let ours = locate(watch_late_frames as *const () as usize);
        Self {
            threads: Vec::new(),
            copy: vec![0; COPY + COPY_SLACK],
            listed: None,
            places: HashMap::new(),
            main: 0,
            ours: module(&ours).to_ascii_lowercase(),
            // SAFETY: a module every process has; the name ends with a zero.
            reads: unsafe {
                GetProcAddress(GetModuleHandleW(windows_sys::core::w!("ntdll.dll")), windows_sys::core::s!("NtReadFile"))
                    .map_or(0, |f| f as usize as u64)
            },
            noted: None,
            still: 0,
            stands: std::env::var("LARP_LATE_STANDS").map_or(true, |v| v.trim() != "0"),
            deep: VecDeque::new(),
            paged: (0, paged()),
            trims: || larp_core::trimming::runs_or_ended_within(AFTER_TRIM),
            trimmed: false,
            gave_up: false,
            #[cfg(test)]
            slow: Duration::ZERO,
        }
    }

    /// Whether a further thread may be stopped in this frame.
    fn may_stop(&mut self) -> bool {
        if self.gave_up || self.still >= ticks(STAND) {
            return false;
        }
        let trims = (self.trims)();
        self.trimmed |= trims;
        !trims
    }

    /// Notes each thread's cycles, if the last note is old enough.
    fn note(&mut self) {
        if self.noted.is_some_and(|at| at.elapsed() < NOTE) {
            return;
        }
        self.noted = Some(Instant::now());
        for t in &mut self.threads {
            t.noted = [t.noted[1], cycles_of(t.handle)];
        }
    }

    /// Looks at threads that ran lately and are not among `seen` (looked at in this round already), as
    /// long as those stopped for it stand less than [`STILL_ROUND`] now and [`STILL`] in the frame: first
    /// those that stood in a place worth naming when last looked at, then those not looked at yet. How many.
    fn sweep(&mut self, seen: &[usize], began: u64) -> u32 {
        let most = began.saturating_add(ticks(STILL));
        let here = self.still.saturating_add(ticks(STILL_ROUND)).min(most);
        // (A few microseconds of running: more than the note itself makes of a thread that sleeps.)
        let ran = ticks(Duration::from_micros(5));
        let mut next: Vec<(bool, bool, u64, usize)> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(i, t)| !t.low && !seen.contains(i) && t.id != self.main && (t.holds || !t.swept) && t.cycles.saturating_sub(t.noted[0]) > ran)
            .map(|(i, t)| (!t.holds, t.swept, u64::MAX - t.cycles.saturating_sub(t.noted[0]), i))
            .collect();
        next.sort_unstable();
        let mut stops = 0;
        for (_, _, _, i) in next {
            if self.still >= here || !self.may_stop() {
                break;
            }
            // SAFETY: an open handle.
            if unsafe { GetThreadPriority(self.threads[i].handle) } < 0 {
                self.threads[i].low = true;
                continue;
            }
            stops += 1;
            // (Before it is stopped: that costs it cycles of its own.)
            let runs = cycles_of(self.threads[i].handle) != self.threads[i].cycles;
            let stack = self.stack_of(i);
            let t = &mut self.threads[i];
            t.swept = true;
            t.holds = false;
            let Some(stack) = stack else { continue };
            if self.worth_naming(self.threads[i].of, runs, &stack) {
                self.threads[i].holds = true;
                stand(&mut self.threads[i].held, stack);
            }
        }
        stops
    }

    /// Whether a thread of `whose` that stands here may be what others wait for: one of the title's in a
    /// call of ours, one in the driver that is not the driver's own, any in a file read, and one that
    /// stands in no call of the system's (it waits for a page of memory, or for a processor). Not: a
    /// thread at rest, ours, the title's or the driver's.
    fn worth_naming(&mut self, whose: Of, runs: bool, stack: &[u64]) -> bool {
        if self.reads != 0 && stack.iter().take(3).any(|pc| (self.reads..self.reads + 32).contains(pc)) {
            return true;
        }
        if self.of(stack[0]) != Of::System {
            return !runs;
        }
        stack.iter().any(|pc| match self.of(*pc) {
            Of::Driver => whose != Of::Driver,
            Of::Ours => whose == Of::Title,
            _ => false,
        })
    }

    fn of(&mut self, pc: u64) -> Of {
        let place = self.places.entry(pc).or_insert_with(|| locate(pc as usize)).to_ascii_lowercase();
        let module = module(&place);
        if SYSTEM.iter().any(|m| module.starts_with(m)) {
            Of::System
        } else if module == self.ours {
            Of::Ours
        } else if DRIVER.iter().any(|m| module.starts_with(m)) {
            Of::Driver
        } else {
            Of::Title
        }
    }

    /// Looks at the threads until the frame `at` ends or [`ROUNDS`] are over, and says what was seen,
    /// with the hold on the process's end the line is to be written under. `None`: the process leaves
    /// (`enter` lets nobody in any more).
    fn follow(&mut self, at: Frame, frame: fn() -> Frame, enter: fn() -> Option<Call>) -> Option<(String, Call)> {
        let began = Instant::now();
        let mine = own_cycles();
        (self.still, self.trimmed) = (0, false);
        while self.deep.front().is_some_and(|at| at.elapsed() >= Duration::from_secs(60)) {
            self.deep.pop_front();
        }
        let deep = self.stands && self.deep.len() < DEEP_FRAMES;
        let (mut went_deep, mut swept, mut before_sweep) = (false, 0, 0);
        for t in &mut self.threads {
            t.stood.clear();
            t.held.clear();
            (t.swept, t.holds) = (false, false);
            t.low = false;
            t.cycles = cycles_of(t.handle);
            t.first = t.cycles;
        }
        let (mut before, start) = (tsc(), tsc());
        let (mut rounds, mut stops) = (0, 0);
        // How long the frame had run when it was last seen to run.
        let mut ran_yet = at.runs;
        let ended = loop {
            std::thread::sleep(if rounds == 0 { Duration::from_millis(2) } else { ROUND });
            if frame().presents != at.presents {
                break true;
            }
            ran_yet = at.runs + began.elapsed();
            let _call = enter()?;
            let now = tsc();
            let passed = now.wrapping_sub(before).max(1);
            before = now;
            // Who ran since the last round, most first.
            let mut ran: Vec<(u64, usize)> = Vec::with_capacity(self.threads.len());
            for (i, t) in self.threads.iter_mut().enumerate() {
                let cycles = cycles_of(t.handle);
                let share = cycles.saturating_sub(t.cycles) * 1000 / passed;
                t.cycles = cycles;
                if share < RAN {
                    continue;
                }
                // SAFETY: an open handle.
                t.low = unsafe { GetThreadPriority(t.handle) } < 0;
                if !t.low {
                    ran.push((share, i));
                }
            }
            ran.sort_unstable_by(|a, b| b.cmp(a));
            let mut look: Vec<usize> = ran.iter().take(RUNNERS).map(|r| r.1).collect();
            for (i, t) in self.threads.iter().enumerate() {
                if (t.id == self.main || t.id == at.presenter) && !look.contains(&i) {
                    look.push(i);
                }
            }
            for &i in &look {
                if !self.may_stop() {
                    break;
                }
                stops += 1;
                self.look(i);
            }
            if deep && ran_yet >= DEEP {
                if !went_deep {
                    went_deep = true;
                    self.deep.push_back(Instant::now());
                }
                // (What the looks above kept standing is not of the sweep's allowance.)
                let at = self.still;
                swept += self.sweep(&look, at - before_sweep);
                before_sweep += self.still - at;
            }
            rounds += 1;
            if rounds >= ROUNDS {
                break false;
            }
        };
        let total = tsc().wrapping_sub(start).max(1);
        let over = frame();
        let call = enter()?;
        // (Less what the next frame has run already.)
        let took = if ended { (at.runs + began.elapsed()).saturating_sub(over.runs) } else { over.runs };
        let mut line = String::new();
        let _ = write!(
            line,
            "{:.0} ms after present {}{}{}; looked at from {:.0} ms on, {rounds} times, {} stops of a thread, {:.2} ms of \
             the watch's own time, threads kept standing {:.2} ms in all",
            took.as_secs_f64() * 1e3,
            at.presents,
            if ended { "" } else { " and still running" },
            // (The watch stood still itself: other frames may have gone by since.)
            if ended && took > ran_yet + ROUND * 3 { format!(" at most, {:.0} at least", ran_yet.as_secs_f64() * 1e3) } else { String::new() },
            at.runs.as_secs_f64() * 1e3,
            stops + swept,
            own_cycles().saturating_sub(mine) as f64 / ticks_a_second() * 1e3,
            self.still as f64 / ticks_a_second() * 1e3,
        );
        if self.trimmed {
            line.push_str(" (threads not looked at, driver cache being trimmed)");
        }
        if self.gave_up {
            line.push_str(" (no thread is looked at any more in this run)");
        } else if self.still >= ticks(STAND) {
            line.push_str(" (then no further one was stopped)");
        }
        let (since, now) = (self.paged, paged());
        let _ = write!(
            line,
            "; since {} {} page faults and {:.1} MB read from files, the PC has {} MB available",
            if since.0 == at.presents { "early in the frame" } else { "a frame before" },
            now.faults.wrapping_sub(since.1.faults),
            now.read.saturating_sub(since.1.read) as f64 / 1e6,
            available_mb(),
        );
        line.push_str(&holders());
        if let (Some(then), Some(now)) = (since.1.disk, now.disk) {
            let _ = write!(
                line,
                "; the whole PC read {} pages from its disks in {} reads because they were not in memory",
                now.0.wrapping_sub(then.0),
                now.1.wrapping_sub(then.1),
            );
        }
        let mut order: Vec<(bool, u64, usize)> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(_, t)| t.low || !t.stood.is_empty())
            .map(|(i, t)| (t.id != self.main && t.id != at.presenter, u64::MAX - t.cycles.saturating_sub(t.first), i))
            .collect();
        order.sort_unstable();
        for (_, _, i) in order.into_iter().take(9) {
            let t = &mut self.threads[i];
            t.stood.sort_by(|a, b| b.1.cmp(&a.1));
            let what = match t.id {
                id if id == self.main && id == at.presenter => "the main thread, which presents too,",
                id if id == self.main => "the main thread",
                id if id == at.presenter => "the thread that presents",
                _ => "thread",
            };
            let share = t.cycles.saturating_sub(t.first) * 100 / total;
            let low = if t.low { " (its priority is below normal: not stopped)" } else { "" };
            let _ = write!(line, "; {what} {:?} ({}) ran {share} %{low}:", t.name, t.id);
            let stood = std::mem::take(&mut t.stood);
            for (stack, n) in stood.iter().take(3) {
                let _ = write!(line, " {n}x {}", self.places(stack));
            }
        }
        if went_deep {
            let mut held: Vec<usize> = (0..self.threads.len()).filter(|&i| !self.threads[i].held.is_empty()).collect();
            held.sort_by_key(|&i| std::cmp::Reverse(self.threads[i].held.iter().map(|h| h.1).sum::<u32>()));
            let _ = write!(line, "; of {swept} looks at threads that stand, in a call of ours, the driver, a file read or at a page: {}", held.len());
            for i in held.into_iter().take(NAMED) {
                let t = &mut self.threads[i];
                let share = t.cycles.saturating_sub(t.first) * 100 / total;
                let _ = write!(line, "; stands: {:?} ({}) ran {share} %:", t.name, t.id);
                let mut at = std::mem::take(&mut t.held);
                at.sort_by(|a, b| b.1.cmp(&a.1));
                for (stack, n) in at.iter().take(2) {
                    let _ = write!(line, " {n}x {}", self.places(stack));
                }
            }
        }
        Some((line, call))
    }

    /// The innermost place of a stack, then the three innermost outside the system's own modules.
    fn places(&mut self, stack: &[u64]) -> String {
        let mut said: Vec<&u64> = stack.iter().take(1).collect();
        for pc in stack {
            if !self.places.contains_key(pc) {
                self.places.insert(*pc, locate(*pc as usize));
            }
        }
        let system = |pc: &u64| {
            let at = self.places[pc].to_ascii_lowercase();
            SYSTEM.iter().any(|m| at.starts_with(m))
        };
        said.extend(stack.iter().skip(1).filter(|pc| !system(pc)).take(if stack.first().is_some_and(system) { 4 } else { 3 }));
        said.iter().map(|pc| self.places[*pc].as_str()).collect::<Vec<_>>().join(" < ")
    }

    /// The process's threads as they are now; one known already stays as it is.
    fn list(&mut self) {
        self.listed = Some(Instant::now());
        // SAFETY: a snapshot of threads, closed below; entries sized before use.
        unsafe {
            let (me, process) = (GetCurrentThreadId(), GetCurrentProcessId());
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return;
            }
            let mut alive = Vec::with_capacity(256);
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            let mut more = Thread32First(snapshot, &mut entry) != 0;
            while more {
                if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
                    alive.push(entry.th32ThreadID);
                }
                more = Thread32Next(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            self.threads.retain(|t| {
                let keep = alive.contains(&t.id);
                if !keep {
                    CloseHandle(t.handle);
                }
                keep
            });
            for id in alive {
                if self.threads.iter().any(|t| t.id == id) {
                    continue;
                }
                let handle = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id);
                if handle.is_null() {
                    continue;
                }
                let Some(teb) = crate::stacks::teb_of(handle) else {
                    CloseHandle(handle);
                    continue;
                };
                let first = crate::stacks::start_of(handle);
                let of = self.of(first as u64);
                let mut name = crate::stacks::name_of(handle);
                if name == "title-main" {
                    self.main = id;
                } else if name.is_empty() {
                    name = locate(first);
                }
                let noted = [cycles_of(handle); 2];
                self.threads.push(Thread {
                    id,
                    handle,
                    teb,
                    name,
                    cycles: 0,
                    first: 0,
                    low: false,
                    stood: Vec::new(),
                    of,
                    noted,
                    held: Vec::new(),
                    swept: false,
                    holds: false,
                });
            }
        }
    }

    /// Notes where thread `i` stands.
    fn look(&mut self, i: usize) {
        if let Some(frames) = self.stack_of(i) {
            stand(&mut self.threads[i].stood, frames);
        }
    }

    /// Where thread `i` stands, the innermost first: it is stopped for the copy of its registers and its
    /// stack's end alone, and for how long is added to what was kept standing.
    fn stack_of(&mut self, i: usize) -> Option<Vec<u64>> {
        // SAFETY: zeroed is a valid CONTEXT.
        let mut context = Aligned(unsafe { std::mem::zeroed() });
        context.0.ContextFlags = CONTEXT_FULL_AMD64;
        let (thread, teb) = (self.threads[i].handle, self.threads[i].teb);
        let mut got = None;
        let mut ends = [0usize; 2];
        // SAFETY: reads the block's stack base and limit through the kernel (fails cleanly).
        let read = unsafe {
            ReadProcessMemory(GetCurrentProcess(), (teb + 8) as *const _, ends.as_mut_ptr().cast(), 16, std::ptr::null_mut())
        };
        if read == 0 {
            return None;
        }
        let [high, low] = ends;
        // (Before a thread stands: the clock's rate is measured asleep the first time.)
        let once = ticks(ONCE);
        let (registers, stack);
        let stopped = tsc();
        // SAFETY: as `crate::stacks`' own: nothing between the suspend and the resume allocates or takes
        // a lock; the read goes through the kernel and fails cleanly.
        unsafe {
            if SuspendThread(thread) == u32::MAX {
                return None;
            }
            registers = tsc();
            #[cfg(test)]
            std::thread::sleep(self.slow);
            let has = GetThreadContext(thread, &mut context.0) != 0;
            stack = tsc();
            if has {
                let rsp = context.0.Rsp as usize;
                let want = high.saturating_sub(rsp).min(COPY);
                let mut read = 0usize;
                if rsp >= low && want > 0 {
                    let to = self.copy.as_mut_ptr().cast();
                    let ok = ReadProcessMemory(GetCurrentProcess(), rsp as *const _, to, want, &mut read) != 0;
                    got = Some(if ok { want } else { read });
                }
            }
            ResumeThread(thread);
        }
        let goes = tsc();
        self.still += goes.wrapping_sub(stopped);
        if goes.wrapping_sub(stopped) > once {
            self.gave_up = true;
            let ms = |from: u64, to: u64| to.wrapping_sub(from) as f64 / ticks_a_second() * 1e3;
            tracing::warn!(
                "late frames: thread {:?} ({}) was kept standing for {:.1} ms (stopping it {:.1}, its registers {:.1}, its \
                 stack {:.1}), more than {}: no thread is looked at any more in this run",
                self.threads[i].name,
                self.threads[i].id,
                ms(stopped, goes),
                ms(stopped, registers),
                ms(registers, stack),
                ms(stack, goes),
                ONCE.as_millis(),
            );
        }
        let len = got?;
        // (What an earlier, longer copy left: the bytes behind are never written.)
        self.copy[len..COPY].fill(0);
        let mut frames = Vec::with_capacity(MAX_FRAMES);
        unwind_copy(context.0, &self.copy, len, &mut frames);
        while frames.last() == Some(&0) {
            frames.pop();
        }
        if frames.is_empty() {
            return None;
        }
        frames.truncate(12);
        Some(frames)
    }
}

/// One look more at a thread that stood here.
fn stand(stood: &mut Vec<(Vec<u64>, u32)>, frames: Vec<u64>) {
    // (Where it stands in a running function moves from look to look: its callers do not.)
    match stood.iter_mut().find(|(s, _)| s[1..] == frames[1..]) {
        Some((_, n)) => *n += 1,
        None => stood.push((frames, 1)),
    }
}

/// The module of a place (`module+offset`).
fn module(place: &str) -> &str {
    place.rsplit_once('+').map_or(place, |p| p.0)
}

/// The system's own modules, and those of the graphics driver and of what stands between it and us.
const SYSTEM: [&str; 5] = ["ntdll.", "kernelbase.", "kernel32.", "win32u.", "ucrtbase."];
const DRIVER: [&str; 11] =
    ["nvwgf2", "nvapi", "nvngx", "_nvngx", "nvgpucomp", "sl.", "d3d12", "dxgi", "dcomp", "amdxc", "amdihk"];

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst};

    static PRESENTS: AtomicU64 = AtomicU64::new(7);
    static PRESENTER: AtomicU32 = AtomicU32::new(0);
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    /// Microseconds from it to the last present.
    static PRESENTED: AtomicU64 = AtomicU64::new(0);

    fn frame() -> Frame {
        let began = START.get_or_init(Instant::now).elapsed();
        let (presents, last) = (PRESENTS.load(SeqCst), Duration::from_micros(PRESENTED.load(SeqCst)));
        Frame { presents, runs: began.saturating_sub(last), world: true, presenter: PRESENTER.load(SeqCst) }
    }

    /// A thread that waits, the one that presents, and one that runs: each is in the line with what it
    /// did, and the line ends with the frame.
    #[test]
    fn a_late_frame_says_who_ran_and_who_waited() {
        let (go, waits) = std::sync::mpsc::channel::<()>();
        let presents = std::thread::Builder::new()
            .name("test-presents".into())
            .spawn(move || {
                PRESENTER.store(unsafe { GetCurrentThreadId() }, SeqCst);
                let _ = waits.recv();
            })
            .unwrap();
        let runs = std::thread::Builder::new()
            .name("test-runs".into())
            .spawn(|| {
                while PRESENTS.load(SeqCst) == 7 {
                    std::hint::spin_loop();
                }
            })
            .unwrap();
        while PRESENTER.load(SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        frame();
        let ends = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            PRESENTED.store(START.get().unwrap().elapsed().as_micros() as u64, SeqCst);
            PRESENTS.store(8, SeqCst);
        });
        let line = w.follow(frame(), frame, driver_call).expect("the process stays").0;
        println!("{line}");
        assert!(line.contains("after present 7;"), "{line}");
        let took: u32 = line.split(' ').next().unwrap().parse().unwrap();
        assert!((150..400).contains(&took), "{line}");
        let of = |name: &str| line.split("; ").find(|p| p.contains(name)).unwrap_or_else(|| panic!("no {name} in {line}"));
        assert!(of("test-presents").contains("the thread that presents") && of("test-presents").contains(" ran 0 %"), "{line}");
        let share: u32 = of("test-runs").split(" ran ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        assert!(share >= 25, "{line}");
        go.send(()).unwrap();
        for t in [presents, runs, ends] {
            t.join().unwrap();
        }
    }

    static SLEPT: AtomicU64 = AtomicU64::new(0);

    /// A frame that goes on until the sleepers of the test are awake.
    fn sleeps() -> Frame {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let runs = DEEP + START.get_or_init(Instant::now).elapsed();
        Frame { presents: SLEPT.load(SeqCst), runs, world: true, presenter: 0 }
    }

    /// Stands for a call of ours that waits in the system: it runs a little, then sleeps.
    #[inline(never)]
    fn a_call_of_ours(started: &std::sync::Barrier, listed: &std::sync::Barrier) {
        started.wait();
        listed.wait();
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(2) {
            std::hint::spin_loop();
        }
        std::thread::sleep(Duration::from_millis(250));
        SLEPT.store(1, SeqCst);
    }

    /// The thread the others wait for does not run: a thread of the title's that sleeps in a call of ours is
    /// named with that call; a thread of ours that sleeps the same way is at rest and is not.
    #[test]
    fn a_thread_that_sleeps_in_a_call_of_ours_is_named() {
        let [started, listed] = std::array::from_fn(|_| std::sync::Arc::new(std::sync::Barrier::new(3)));
        let of = ["test-sleeps", "test-rests"].map(|name| {
            let (started, listed) = (started.clone(), listed.clone());
            std::thread::Builder::new().name(name.into()).spawn(move || a_call_of_ours(&started, &listed)).unwrap()
        });
        started.wait();
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        // (Every thread of a test's program begins in the test's own module: this one stands for the title's.)
        w.threads.iter_mut().find(|t| t.name == "test-sleeps").unwrap().of = Of::Title;
        assert_eq!(w.threads.iter().find(|t| t.name == "test-rests").unwrap().of, Of::Ours);
        listed.wait();
        std::thread::sleep(Duration::from_millis(20));
        let line = w.follow(sleeps(), sleeps, driver_call).expect("the process stays").0;
        println!("{line}");
        let named = line.split("; ").find(|p| p.starts_with("stands: \"test-sleeps\"")).unwrap_or_else(|| panic!("{line}"));
        assert!(named.contains(&*w.ours) || named.to_ascii_lowercase().contains(&w.ours), "{line}");
        assert!(!line.contains("stands: \"test-rests\""), "{line}");
        assert!(line.contains(" page faults and ") && line.contains(" MB available of "), "{line}");
        assert!(line.contains("larp and the title hold ") && line.contains("the whole PC read "), "{line}");
        for t in of {
            t.join().unwrap();
        }
    }

    /// What the looks may keep standing in a frame is bounded, and so are the frames a minute.
    #[test]
    fn no_more_threads_are_stopped_once_the_allowance_is_used() {
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        for t in &mut w.threads {
            // (Every one ran a second ago.)
            (t.noted, t.cycles) = ([0, 0], u64::MAX / 2);
        }
        w.still = (STILL.as_secs_f64() * ticks_a_second()) as u64 + 1;
        assert_eq!(w.sweep(&[], 0), 0, "the frame's allowance is used");
        w.still = 0;
        w.stands = true;
        w.deep = std::iter::repeat_n(Instant::now(), DEEP_FRAMES).collect();
        fn ends() -> Frame {
            static CALLS: AtomicU64 = AtomicU64::new(0);
            Frame { presents: u64::from(CALLS.fetch_add(1, SeqCst) > 3), runs: DEEP * 2, world: true, presenter: 0 }
        }
        let at = Frame { presents: 0, runs: DEEP * 2, world: true, presenter: 0 };
        let line = w.follow(at, ends, driver_call).expect("the process stays").0;
        assert!(!line.contains("looks at threads that stand"), "{line}");
        assert_eq!(w.deep.len(), DEEP_FRAMES);
        // The same with room for a frame, once with the look and once without.
        for stands in [true, false] {
            fn goes_on() -> Frame {
                static CALLS: AtomicU64 = AtomicU64::new(0);
                Frame { presents: CALLS.fetch_add(1, SeqCst) / 4, runs: DEEP * 2, world: true, presenter: 0 }
            }
            (w.stands, w.deep) = (stands, VecDeque::new());
            let line = w.follow(goes_on(), goes_on, driver_call).expect("the process stays").0;
            assert_eq!(line.contains("looks at threads that stand"), stands, "{line}");
        }
    }

    static ROUNDS_SEEN: AtomicU64 = AtomicU64::new(0);

    /// The line of a frame that is late and ends after a few rounds.
    fn late_line(w: &mut Watch) -> String {
        fn some_rounds() -> Frame {
            Frame { presents: ROUNDS_SEEN.fetch_add(1, SeqCst) / 5, runs: DEEP * 2, world: true, presenter: 0 }
        }
        ROUNDS_SEEN.store(0, SeqCst);
        w.deep.clear();
        w.follow(some_rounds(), some_rounds, driver_call).expect("the process stays").0
    }

    /// Whether the count goes on.
    fn still_counts(count: &AtomicU64) -> bool {
        let (was, began) = (count.load(SeqCst), Instant::now());
        while began.elapsed() < Duration::from_secs(5) {
            if count.load(SeqCst) != was {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    }

    /// No thread is stopped while memory is taken out of the working set. The looks of one frame end once
    /// their time is used, and the next frame has its own. A call that takes long while a thread is
    /// stopped does so once: the thread runs on, and no other look is made in the run.
    #[test]
    fn no_look_after_a_slow_one_nor_during_a_trim() {
        let count = std::sync::Arc::new(AtomicU64::new(0));
        let of = count.clone();
        let runs = std::thread::Builder::new()
            .name("test-counts".into())
            .spawn(move || while of.fetch_add(1, SeqCst) < u64::MAX / 2 {})
            .unwrap();
        while count.load(SeqCst) == 0 {
            std::thread::yield_now();
        }
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        let none = ", 0 stops of a thread, ";
        let line = late_line(&mut w);
        assert!(!line.contains(none) && line.contains("\"test-counts\""), "{line}");

        w.trims = || true;
        let line = late_line(&mut w);
        println!("{line}");
        assert!(line.contains(none) && !line.contains("\"test-counts\""), "{line}");
        assert!(line.contains("kept standing 0.00 ms in all (threads not looked at, driver cache being trimmed)"), "{line}");
        w.trims = || false;

        // More than the frame's time, less than what ends the looks for the run.
        w.slow = Duration::from_millis(4);
        let line = late_line(&mut w);
        println!("{line}");
        assert!(line.contains(", 1 stops of a thread, "), "{line}");
        assert!(w.gave_up || line.contains("(then no further one was stopped)"), "{line}");
        (w.slow, w.gave_up) = (Duration::ZERO, false);
        let line = late_line(&mut w);
        assert!(!line.contains(none), "{line}");

        w.slow = Duration::from_millis(60);
        let line = late_line(&mut w);
        println!("{line}");
        assert!(w.gave_up && line.contains(", 1 stops of a thread, "), "{line}");
        assert!(still_counts(&count), "the thread was let go");
        // The next frame: another look would take 60 ms again.
        let line = late_line(&mut w);
        println!("{line}");
        assert!(line.contains(none), "{line}");
        assert!(line.contains("kept standing 0.00 ms in all (no thread is looked at any more in this run)"), "{line}");
        assert!(still_counts(&count));

        // The watch asks the trim itself.
        let w = Watch::new();
        drop(larp_core::trimming::begin());
        assert!((w.trims)(), "it ended less than a second ago");
        std::thread::sleep(AFTER_TRIM + Duration::from_millis(100));
        assert!(!(w.trims)());
        count.store(u64::MAX / 2, SeqCst);
        runs.join().unwrap();
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;
    use windows_sys::Win32::System::Diagnostics::Debug::{IMAGE_RUNTIME_FUNCTION_ENTRY, RtlAddFunctionTable, RtlCaptureContext};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
    };

    const PAGE: usize = 4096;

    /// Pages that can be read, with one that cannot on either side (kept for the run).
    fn between_guards(bytes: usize) -> &'static mut [u8] {
        assert!(bytes.is_multiple_of(PAGE));
        // SAFETY: a fresh allocation; its first and last pages are closed, the rest handed out once.
        unsafe {
            let at = VirtualAlloc(std::ptr::null(), bytes + 2 * PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE).cast::<u8>();
            assert!(!at.is_null());
            let mut was = 0;
            for page in [at, at.add(PAGE + bytes)] {
                assert_ne!(VirtualProtect(page.cast(), PAGE, PAGE_NOACCESS, &mut was), 0);
            }
            std::slice::from_raw_parts_mut(at.add(PAGE), bytes)
        }
    }

    /// An image of functions made up, each with the unwind codes given and its frame register's byte,
    /// known to the system: the address inside each.
    fn functions(of: &[(u8, &[u16])]) -> Vec<u64> {
        const EACH: usize = 256;
        let image = between_guards(8 * PAGE);
        let base = image.as_ptr() as u64;
        let table: &'static mut Vec<IMAGE_RUNTIME_FUNCTION_ENTRY> = Box::leak(Box::default());
        for (n, (register, codes)) in of.iter().enumerate() {
            let info = 4 * PAGE + n * EACH;
            // Version 1, no handler; the prologue is behind (its codes are at offset 0).
            image[info..info + 4].copy_from_slice(&[1, 0, codes.len() as u8, *register]);
            for (i, code) in codes.iter().enumerate() {
                image[info + 4 + 2 * i..][..2].copy_from_slice(&code.to_le_bytes());
            }
            // (No epilogue: what stands at the address is no `ret`, `pop` or `add rsp`.)
            image[PAGE + n * EACH..][..EACH].fill(0xCC);
            let mut entry = IMAGE_RUNTIME_FUNCTION_ENTRY {
                BeginAddress: (PAGE + n * EACH) as u32,
                EndAddress: (PAGE + (n + 1) * EACH) as u32,
                ..Default::default()
            };
            entry.Anonymous.UnwindInfoAddress = info as u32;
            table.push(entry);
        }
        // SAFETY: a table and an image that stay for the run.
        assert!(unsafe { RtlAddFunctionTable(table.as_ptr(), table.len() as u32, base) });
        (0..of.len()).map(|n| base + (PAGE + n * EACH + 64) as u64).collect()
    }

    /// An allocation of `bytes`, whole.
    fn allocates(bytes: u32) -> [u16; 3] {
        [1 << 12 | 1 << 8, bytes as u16, (bytes >> 16) as u16]
    }

    fn context(rip: u64, rsp: u64) -> CONTEXT {
        // SAFETY: zeroed is a valid CONTEXT.
        let mut c: CONTEXT = unsafe { std::mem::zeroed() };
        (c.Rip, c.Rsp) = (rip, rsp);
        c
    }

    /// Frames larger than what was copied, the title's largest and the driver's compiler's, and frame
    /// registers at the ends of the copy, with a page that cannot be read right behind the copy and
    /// before it: the walk ends there and reads nothing outside. A frame that fits is walked.
    #[test]
    fn a_walk_reads_nothing_outside_the_copy() {
        const TITLES: u32 = 393_352 - 8;
        const DRIVERS: u32 = 792_552 - 8;
        let far = [allocates(TITLES), allocates(DRIVERS)];
        let near = allocates(1024);
        // `rbx` is the frame register, 240 bytes above `rsp`; the frame has a page.
        let by_register = [3 << 8, 1 << 12 | 1 << 8, 4096, 0];
        let saves = [4 << 8 | 3 << 12, 8000];
        let at = functions(&[(0, &far[0]), (0, &far[1]), (0, &near), (15 << 4 | 3, &by_register), (0, &saves)]);
        let copy = between_guards(16 * PAGE);
        let (len, stack) = (copy.len(), 0x7000_0000u64);
        // A frame that fits, whose return address is the title's largest frame's function; every other
        // word of the copy names a function too, so that a walk gone wrong goes on.
        for word in copy.chunks_exact_mut(8) {
            word.copy_from_slice(&at[0].to_le_bytes());
        }
        let walk = |c: CONTEXT| {
            let mut frames = Vec::with_capacity(MAX_FRAMES);
            unwind_copy(c, copy, len, &mut frames);
            frames
        };
        for (n, name) in [(0, "the title's largest frame"), (1, "the driver's compiler's")] {
            assert_eq!(walk(context(at[n], stack)), [at[n]], "{name}");
        }
        assert_eq!(walk(context(at[2], stack)), [at[2], at[0]], "one that fits, then one that does not");
        // Registers at the copy's last word, last byte, and its first ones (whose base lies before it).
        for from_start in [len as u64 - 8, len as u64 - 1, len as u64 - 2048, 0, 8, 232] {
            let mut c = context(at[3], stack);
            c.Rbx = stack + from_start;
            assert_eq!(walk(c), [at[3]], "frame register {from_start} bytes into the copy");
        }
        let mut c = context(at[3], stack);
        c.Rbx = stack + 240;
        assert_eq!(walk(c), [at[3], at[0]], "a frame register whose frame fits");
        // A register saved above a frame that fits, past a copy of 64 KB less a little.
        let mut frames = Vec::new();
        unwind_copy(context(at[4], stack), &copy[len - 4096..], 4096, &mut frames);
        assert_eq!(frames, [at[4]], "a register saved past the copy's end");
    }

    /// The walk of a real thread's stack from a copy names every frame the system's own walk does.
    #[test]
    fn a_whole_stack_is_walked_to_its_end() {
        #[inline(never)]
        fn deeper(n: u32, then: &mut dyn FnMut()) -> u32 {
            let kept = std::hint::black_box([n; 300]);
            if n == 0 { then() } else { deeper(n - 1, then); }
            std::hint::black_box(kept)[n as usize]
        }
        std::thread::spawn(|| {
            deeper(12, &mut || {
                let mut at = Aligned(unsafe { std::mem::zeroed() });
                let mut theirs = [std::ptr::null_mut(); 62];
                // SAFETY: this thread's registers and return addresses; its stack from them to its base.
                let (n, copy) = unsafe {
                    RtlCaptureContext(&mut at.0);
                    let n = windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(0, 62, theirs.as_mut_ptr(), std::ptr::null_mut());
                    let (mut low, mut high) = (0, 0);
                    windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high);
                    let mut copy = vec![0u8; high - at.0.Rsp as usize];
                    let len = copy.len();
                    ReadProcessMemory(GetCurrentProcess(), at.0.Rsp as *const _, copy.as_mut_ptr().cast(), len, std::ptr::null_mut());
                    (usize::from(n), copy)
                };
                let mut ours = Vec::with_capacity(MAX_FRAMES);
                unwind_copy(at.0, &copy, copy.len(), &mut ours);
                while ours.last() == Some(&0) {
                    ours.pop();
                }
                assert!(n >= 15, "{n}");
                // (The innermost differs: it is where each of the two was asked.)
                let theirs: Vec<u64> = theirs[1..n].iter().map(|p| *p as u64).collect();
                assert_eq!(ours[1..], theirs, "from the caller of this on");
            });
        })
        .join()
        .unwrap();
    }

    /// Once the process leaves no thread is stopped any more, and the watch is told to end.
    #[test]
    fn a_process_that_leaves_is_not_looked_at() {
        fn late() -> Frame {
            Frame { presents: 1, runs: Duration::from_millis(70), world: true, presenter: 0 }
        }
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        // (Every thread the test's program has counts as one that would be looked at.)
        w.main = w.threads[0].id;
        assert!(w.follow(late(), late, || None).is_none());
        assert!(w.threads.iter().all(|t| t.stood.is_empty()), "none was stopped");
    }

    /// A thread below normal priority that runs much is named and not stopped: another thread keeps it
    /// from its only processor, and a look at it lasts until that one lets it run.
    #[test]
    fn a_starved_thread_is_not_waited_for() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
        use windows_sys::Win32::System::Threading::{SetThreadAffinityMask, THREAD_PRIORITY_LOWEST};
        static OVER: AtomicBool = AtomicBool::new(false);
        static HOLD: AtomicBool = AtomicBool::new(false);
        static PRESENTS: AtomicU64 = AtomicU64::new(1);
        static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        // Both on one processor, the last of the process's: 0 and 1 are busy with the rest of the system.
        let mask = 1usize << (std::thread::available_parallelism().unwrap().get().min(64) - 1);
        let on_it = move |priority: i32, body: fn()| {
            move || {
                // SAFETY: this thread's own processor and priority.
                unsafe {
                    SetThreadAffinityMask(GetCurrentThread(), mask);
                    SetThreadPriority(GetCurrentThread(), priority);
                }
                body();
            }
        };
        let starved = std::thread::Builder::new()
            .name("test-starved".into())
            .spawn(on_it(THREAD_PRIORITY_LOWEST, || {
                while !OVER.load(SeqCst) {
                    std::hint::spin_loop();
                }
            }))
            .unwrap();
        // It holds the processor for 300 ms once told to.
        let holds = std::thread::Builder::new()
            .name("test-holds".into())
            .spawn(on_it(THREAD_PRIORITY_HIGHEST, || {
                while !HOLD.load(SeqCst) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let began = Instant::now();
                while began.elapsed() < Duration::from_millis(300) {
                    std::hint::spin_loop();
                }
            }))
            .unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        let i = w.threads.iter().position(|t| t.name == "test-starved").unwrap();
        fn frame() -> Frame {
            Frame { presents: PRESENTS.load(SeqCst), runs: BEGAN.get_or_init(Instant::now).elapsed(), world: true, presenter: 0 }
        }
        // What the line says of it while it runs freely.
        frame();
        let ends = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(60));
            PRESENTS.store(2, SeqCst);
        });
        let line = w.follow(frame(), frame, driver_call).expect("the process stays").0;
        let of = line.split("; ").find(|p| p.contains("test-starved")).unwrap_or_else(|| panic!("not named: {line}"));
        assert!(of.contains("not stopped") && w.threads[i].stood.is_empty(), "{of}");
        ends.join().unwrap();
        // And what a look at it costs while it is starved: why it is not looked at.
        HOLD.store(true, SeqCst);
        std::thread::sleep(Duration::from_millis(20));
        let began = Instant::now();
        w.look(i);
        println!("a look at a starved thread: {:.0} ms", began.elapsed().as_secs_f64() * 1e3);
        OVER.store(true, SeqCst);
        holds.join().unwrap();
        starved.join().unwrap();
    }

    /// How long a look at a thread takes. Printed.
    #[test]
    fn what_a_look_costs() {
        let (go, waits) = std::sync::mpsc::channel::<()>();
        let waiter = std::thread::Builder::new().name("test-looked-at".into()).spawn(move || waits.recv().is_err()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let mut w = Watch::new();
        w.trims = || false;
        w.list();
        let i = w.threads.iter().position(|t| t.name == "test-looked-at").unwrap();
        for _ in 0..5 {
            let (began, mine) = (Instant::now(), own_cycles());
            for _ in 0..4000 {
                w.look(i);
            }
            println!(
                "a look: {:.2} us, {:.2} us of this thread's time",
                began.elapsed().as_secs_f64() * 1e6 / 4000.0,
                (own_cycles() - mine) as f64 / ticks_a_second() * 1e6 / 4000.0
            );
        }
        assert!(!w.threads[i].stood.is_empty());
        drop(go);
        waiter.join().unwrap();
    }
}
