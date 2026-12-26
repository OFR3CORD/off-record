//! Calls into the graphics driver that a thread of ours makes for the log alone, and the
//! process's end: a thread ended inside such a call can leave the driver holding a lock its own
//! clean-up wants, and the process then never goes. So each such call is made under a [`Gate`]:
//! once the process leaves, no new one begins, and the end waits (for a bounded time) for the one
//! under way. No lock and no allocation: the ways out run while other threads may hold any lock.
//!
//! The watch of late frames (`larp_loader`'s `lateframes`) goes through the same gate for its stops of
//! other threads: one stopped by a watch that is ended before it resumes it stands for good.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32};
use std::sync::atomic::Ordering::{AcqRel, Acquire, Release};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

/// The process is on its way out; the bits below count the calls under way.
const LEAVING: u32 = 1 << 31;

/// How long an end waits for a call under way: one takes a fraction of a millisecond.
const WAIT: Duration = Duration::from_millis(1000);

struct Gate(AtomicU32);

/// A call under way; over when this is dropped.
pub struct Call(&'static Gate);

impl Drop for Call {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Release);
    }
}

impl Gate {
    fn call(&'static self) -> Option<Call> {
        let call = Call(self);
        let before = self.0.fetch_add(1, AcqRel);
        (before & LEAVING == 0).then_some(call)
    }

    fn close(&self, wait: Duration) -> bool {
        self.0.fetch_or(LEAVING, AcqRel);
        let from = Instant::now();
        while self.0.load(Acquire) & !LEAVING != 0 {
            if from.elapsed() >= wait {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

static GATE: Gate = Gate(AtomicU32::new(0));

/// Code of others runs in this process: a mod's `.dll` or `.asi`.
static FOREIGN: AtomicBool = AtomicBool::new(false);

/// Said when the first library of a mod is loaded.
pub fn foreign_code() {
    FOREIGN.store(true, Release);
}

/// Whether a library of a mod was loaded. Then the process must not end by the ordinary way
/// (`std::process::exit`, the CRT's `exit`): Windows ends every other thread first and then runs
/// each library's clean-up. A script loader's plug-in calls the title there and the title calls us;
/// the lock it meets can belong to a thread that is gone, and the process then stays for ever, with
/// its memory and the card's, and nothing but a restart of the PC (or ending its last thread) frees them.
pub fn has_foreign_code() -> bool {
    FOREIGN.load(Acquire)
}

/// A mod's own orderly end ([`on_goodbye`]).
type Goodbye = Box<dyn FnOnce() + Send>;

/// Whose goodbyes there are, in the order they were loaded.
static GOODBYES: Mutex<Vec<(String, Goodbye)>> = Mutex::new(Vec::new());

/// How long all goodbyes may take together. A script loader takes seconds here, always: the title is suspended,
/// so what it wants done on the title's script thread runs into its limits of half a second each, and
/// only then come its hooks and, last, its scripts' own `on_unload`. Three seconds were too few: they
/// ended it before the scripts (two closes of two).
const GOODBYE: Duration = Duration::from_secs(12);

/// How long an end with mods may take in all, from its first step: the title's save (10 s at
/// most), the goodbyes, our own files.
const END: Duration = Duration::from_secs(30);

/// The exit code of an end that [`limit_end`] had to make: something hung. Nothing else uses it.
const OVER_LIMIT: i32 = 70;

/// First step of an end with mods, before anything is asked of anybody: whatever hangs or faults
/// from here on, the process is gone after [`END`]. The thread that sees to it only sleeps and then
/// ends the process: no lock, no allocation, no log line; the exit code (70) tells. Once; without
/// mods nothing.
pub fn limit_end() {
    static LIMITED: AtomicBool = AtomicBool::new(false);
    static RUNS: AtomicBool = AtomicBool::new(false);
    if !has_foreign_code() || LIMITED.swap(true, AcqRel) {
        return;
    }
    let started = std::thread::Builder::new().name("larp: limit of the end".into()).spawn(|| {
        RUNS.store(true, Release);
        std::thread::sleep(END);
        end_hard(OVER_LIMIT);
    });
    // Its start needs the loader's lock and the heap: done before a mod can hold either for ever.
    let from = Instant::now();
    while started.is_ok() && !RUNS.load(Acquire) && from.elapsed() < WAIT {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The goodbyes run or have run: a fault from here on is not a crash of the game ([`fault`]).
static LEFT: AtomicBool = AtomicBool::new(false);
/// Threads stopped by [`fault`], for the log.
static FAULTS: AtomicU32 = AtomicU32::new(0);

/// `end` is what `who` offers for an orderly end while the process lives on: called once by
/// [`goodbye`]. A mod may write its last only there (one keeps there that the game was closed
/// properly; after two ends without it a part of it switches itself off).
pub fn on_goodbye(who: &str, end: impl FnOnce() + Send + 'static) {
    GOODBYES.lock().unwrap_or_else(|e| e.into_inner()).push((who.to_owned(), Box::new(end)));
}

/// Every library in the process stays mapped from here to the end, whoever lets go of it; how many
/// there are. A mod's end frees its libraries, and a thread of one can be asleep in its own code just
/// then: one mod's reader of a DualSense looks every 2 s for ever, and nothing tells it to stop. It
/// woke up in code that was gone, and Windows ended the game with a crash (two closes of
/// three). The mods' own ends run as before; only the unmapping, and the libraries' clean-up with it, is
/// left out. [`end_hard`] leaves that out too, and of the libraries read none writes anything there.
/// Not before the end: a plug-in that is loaded anew while the game runs must go.
#[cfg(windows)]
fn keep_code() -> usize {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32EnumProcessModules(process: *mut c_void, modules: *mut *mut c_void, bytes: u32, needed: *mut u32) -> i32;
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
    }
    const PIN: u32 = 1;
    const FROM_ADDRESS: u32 = 4;
    const ONE: usize = size_of::<*mut c_void>();
    let mut modules = vec![std::ptr::null_mut(); 1024];
    loop {
        let mut needed = 0;
        // SAFETY: our own process, by its pseudo handle, and a buffer of the size given.
        if unsafe { K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), (modules.len() * ONE) as u32, &mut needed) } == 0 {
            return 0;
        }
        let there = needed as usize / ONE;
        if there <= modules.len() {
            modules.truncate(there);
            break;
        }
        modules.resize(there + 64, std::ptr::null_mut());
    }
    let mut kept = 0;
    for module in modules {
        let mut found = std::ptr::null_mut();
        // SAFETY: only looks the address up; a library that went meanwhile is not found.
        kept += usize::from(unsafe { GetModuleHandleExW(PIN | FROM_ADDRESS, module, &mut found) } != 0);
    }
    kept
}

/// On every way out a player can take, before anything of ours is closed and while every thread
/// still lives: the mods end orderly, the last loaded first, on a thread of their own. No lock's
/// owner is gone yet, so what hangs at an ordinary exit ([`has_foreign_code`]) does not hang here;
/// and after [`GOODBYE`] the end goes on without those that did not answer. Once; a second way out
/// that comes meanwhile waits for the first. The log says who answered and in what time.
pub fn goodbye() {
    static DONE: Mutex<bool> = Mutex::new(false);
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if std::mem::replace(&mut *done, true) {
        return;
    }
    let mut ends = std::mem::take(&mut *GOODBYES.lock().unwrap_or_else(|e| e.into_inner()));
    if ends.is_empty() {
        return;
    }
    limit_end();
    // The gate closes here, not only when all of ours is closed: the watch of late frames would take the
    // mods' seconds for a late frame and stop threads in it, among them those the mods' end waits for.
    leave();
    LEFT.store(true, Release);
    let mut waiting: Vec<String> = ends.iter().rev().map(|(who, _)| who.clone()).collect();
    let (said, answers) = mpsc::channel();
    let asked = std::thread::Builder::new().name("larp: mods' goodbye".into()).spawn(move || {
        // Here, and not on the thread that waits: it needs the loader's lock, which a mod can hold.
        // Not inside the line of the log: what stands there runs only if somebody reads it.
        #[cfg(windows)]
        let libraries = keep_code();
        #[cfg(windows)]
        tracing::info!(libraries, "mods: their code stays in memory to the end");
        while let Some((who, end)) = ends.pop() {
            let from = Instant::now();
            let whole = std::panic::catch_unwind(std::panic::AssertUnwindSafe(end)).is_ok();
            if said.send((who, from.elapsed(), whole)).is_err() {
                return;
            }
        }
    });
    let from = Instant::now();
    while asked.is_ok() && !waiting.is_empty() {
        let Ok((who, took, whole)) = answers.recv_timeout(GOODBYE.saturating_sub(from.elapsed())) else { break };
        waiting.retain(|w| *w != who);
        let ms = took.as_millis() as u64;
        if whole {
            tracing::info!(ms, "mods: {who} ended orderly");
        } else {
            tracing::warn!(ms, "mods: {who} broke off its orderly end");
        }
    }
    if !waiting.is_empty() {
        tracing::warn!(after_ms = from.elapsed().as_millis() as u64, "mods: no answer, ended without it: {}", waiting.join(", "));
    }
    let faults = FAULTS.load(Acquire);
    if faults != 0 {
        tracing::warn!(threads = faults, "mods: threads faulted while the mods ended; no crash report, the game was closing");
    }
}

/// An unhandled fault, before a crash report is made of it. Once the mods are ending
/// ([`goodbye`]) the game is closing and what the title saves is saved: a thread that runs into a
/// hook that is just taken out must not make a crash of that. It stops here for good, and the end
/// goes on without it, or [`limit_end`] ends the process should it hold what the end needs, or be
/// the end itself. Returns at once in every other case. No lock, no allocation.
pub fn fault() {
    if !LEFT.load(Acquire) {
        return;
    }
    FAULTS.fetch_add(1, AcqRel);
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Ends this process here and now: no library's clean-up runs. Everything of ours that must be on
/// disk is written before, and [`leave`] was called.
#[cfg(windows)]
pub fn end_hard(code: i32) -> ! {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn TerminateProcess(process: *mut std::ffi::c_void, code: u32) -> i32;
    }
    // SAFETY: ends this process, by its pseudo handle.
    unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    std::process::abort()
}

/// As above, elsewhere: the ordinary way.
#[cfg(not(windows))]
pub fn end_hard(code: i32) -> ! {
    std::process::exit(code)
}

/// The code the title gave its own `exit`; none yet above 32 bits.
static EXIT_CODE: AtomicI64 = AtomicI64::new(i64::MIN);

/// The title calls the CRT's `exit` with `code`.
pub fn exits_with(code: i32) {
    EXIT_CODE.store(code.into(), Release);
}

/// Last of all in the CRT's exit functions, the title's own among them: with code of others here
/// the title's exit ends now ([`end_hard`]), before Windows runs the libraries' clean-up.
pub fn end_of_exit() {
    if has_foreign_code()
        && let Ok(code) = i32::try_from(EXIT_CODE.load(Acquire))
    {
        end_hard(code)
    }
}

/// The last step of a way out of ours: [`end_hard`] when code of others runs here, else
/// `std::process::exit` as before. Call [`leave`] and write everything first.
pub fn exit(code: i32) -> ! {
    if has_foreign_code() {
        end_hard(code)
    }
    std::process::exit(code)
}

/// Before a call into the driver that only the log wants, kept while it runs; `None` once the
/// process leaves: the call is not made then.
pub fn driver_call() -> Option<Call> {
    GATE.call()
}

/// On every way out of the process, before threads are ended: no such call begins any more, and
/// none is under way when this returns true (false: one still was after a second).
pub fn leave() -> bool {
    GATE.close(WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one test that uses this process's goodbyes.
    #[test]
    fn the_mods_end_last_loaded_first_and_one_that_hangs_holds_nobody() {
        let order = std::sync::Arc::new(Mutex::new(Vec::new()));
        let say = |who: &'static str| {
            let order = order.clone();
            move || order.lock().unwrap().push(who)
        };
        on_goodbye("never asked", say("never asked"));
        on_goodbye("hangs", || std::thread::sleep(Duration::from_secs(60)));
        on_goodbye("breaks off", || std::panic::resume_unwind(Box::new("a fault of its own")));
        // From the goodbye on no thread is stopped for the log's sake, and no such call is made.
        assert!(driver_call().is_some());
        let last = say("last loaded");
        on_goodbye("last loaded", move || {
            if driver_call().is_none() {
                last();
            }
        });
        let from = Instant::now();
        // A second way out meanwhile waits for the first.
        let second = std::thread::spawn(goodbye);
        goodbye();
        second.join().unwrap();
        let took = from.elapsed();
        assert!(took >= GOODBYE && took < GOODBYE + Duration::from_secs(2), "{took:?}");
        assert_eq!(*order.lock().unwrap(), ["last loaded"]);
        // Once only: nothing is asked again.
        let from = Instant::now();
        on_goodbye("too late", say("too late"));
        goodbye();
        assert!(from.elapsed() < Duration::from_millis(200));
        assert_eq!(*order.lock().unwrap(), ["last loaded"]);
    }

    #[test]
    fn the_end_waits_for_the_call_under_way_and_lets_no_new_one_begin() {
        static G: Gate = Gate(AtomicU32::new(0));
        let call = G.call().expect("open");
        // One under way: the end does not get past it, and says so.
        assert!(!G.close(Duration::from_millis(20)));
        assert!(G.call().is_none(), "no new call while the process leaves");
        // Refused calls leave no trace: the one under way still counts, alone.
        assert_eq!(G.0.load(Acquire), LEAVING | 1);
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let theirs = done.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            theirs.store(true, Release);
            drop(call);
        });
        assert!(G.close(Duration::from_secs(10)));
        assert!(done.load(Acquire), "the end came before the call was over");
        thread.join().expect("the thread");
        assert!(G.call().is_none());
    }

    #[test]
    fn calls_come_and_go_while_the_process_stays() {
        static G: Gate = Gate(AtomicU32::new(0));
        for _ in 0..3 {
            let (a, b) = (G.call(), G.call());
            assert!(a.is_some() && b.is_some());
        }
        assert_eq!(G.0.load(Acquire), 0);
        assert!(G.close(Duration::ZERO));
    }
}
