//! The host code of a translated program, kept only while pipelines are made from it
//! (`LARP_DROP_PROGRAMS=1`; off, nothing here runs and every translation keeps its code in
//! `HostShader::dxil` for the whole run, as before).
//!
//! A translation is read at every bind for its small parts (`used`, the user data, the root
//! views, the store flags); its code, the whole DXIL container, is read only when a host
//! pipeline is made from it: for the pipeline's name on disk (`super::blobs::name`), for the
//! description the driver is given, and for the stages made from it (the rectangles' geometry
//! stage, the quad mask's pixel stage). Kept for the run, the code of the programs of one
//! session's pipelines was about 1,020 MB of our heap in 30,600 blocks.
//!
//! With the switch on, a translation's code is moved out of it into a [`Code`] beside it:
//! - held there while pipelines may be made from it, and let go by the sweep
//!   ([`Code::sweep`]) once none took it for `LARP_DROP_PROGRAMS_IDLE_S` seconds (30);
//! - read again when a maker asks for it later ([`Code::held`]): its code alone from a store
//!   that keeps code apart ([`Source::quick`], one read by position), else the whole
//!   translation from the shader cache ([`Source::whole`]), else translated anew from the
//!   console program ([`Source::fresh`]): a read that fails ends in the source, not in a
//!   pipeline that is never made. What is read is held against the BLAKE3 kept from the
//!   first time; code that differs is taken only when everything else of the translation
//!   equals what the binds use. Only a program whose translation anew has another
//!   interface than the one kept is refused: no code fits the binds then;
//! - let go in small steps: the sweep hands the code it lets go to its caller
//!   ([`Code::sweep`]), at most [`SWEEP_MOST`] a pass, and the caller frees it outside its
//!   locks;
//! - shared: equal code of two translations is one allocation while both hold it
//!   ([`share`]).
//!
//! A translation whose code is not the shader cache's (a replacement's, the quad mask's own
//! pixel stage) keeps its code as before: [`Code::default`].

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Whether translations' code is let go between makings (`LARP_DROP_PROGRAMS`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on("LARP_DROP_PROGRAMS");
        if on {
            tracing::info!(
                idle_s = idle_s(),
                "decoded programs: their code is let go once no pipeline was made from it for a while, and read \
                 again from the cache when one is (LARP_DROP_PROGRAMS, LARP_DROP_PROGRAMS_IDLE_S)"
            );
        }
        on
    })
}

/// Seconds a translation's code stays held after a maker last took it, by default.
const IDLE_DEFAULT_S: u64 = 30;
/// The sweep looks at most this often, and every second while a pass left code to let go.
const SWEEP_EVERY_S: u64 = 5;
/// The most code one pass of the sweep lets go: what its caller frees at once, after its
/// locks. (The first pass after a start's makings would else free about 1 GB in 30,000
/// blocks in one go.)
pub(crate) const SWEEP_MOST: usize = 512;
/// The counts are said at most this often.
const SAY_EVERY_S: u64 = 60;

/// `LARP_DROP_PROGRAMS_IDLE_S`: 1 to 3600; the default when unset or not a number.
fn idle_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).map_or(IDLE_DEFAULT_S, |s| s.clamp(1, 3600))
}

fn idle_s() -> u64 {
    static IDLE: OnceLock<u64> = OnceLock::new();
    *IDLE.get_or_init(|| idle_of(std::env::var("LARP_DROP_PROGRAMS_IDLE_S").ok().as_deref()))
}

/// Seconds since this module's clock was first read.
fn now_s() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}

/// Which of a container's translations the code is of: what reads it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `shader_cache::host_shader`.
    Plain,
    /// `shader_cache::host_shader_with_lists`.
    Lists,
    /// `shader_cache::host_shader_quad_masked`.
    Quad,
}

/// Where a translation's code is read again from.
pub(crate) struct Source<'a> {
    /// Its code alone (of the length given), from a store that keeps it apart from the rest
    /// of the translation; `None` when there is no such store or it has no entry.
    pub(crate) quick: &'a dyn Fn(Kind, usize) -> Option<Vec<u8>>,
    /// The whole translation again: its code, and whether everything else of it equals what
    /// is kept (and used at the binds).
    pub(crate) whole: &'a dyn Fn(Kind) -> Result<(Vec<u8>, bool), String>,
    /// The program translated anew, with no store between: asked only when `whole` fails or
    /// gives a translation that cannot be used.
    pub(crate) fresh: &'a dyn Fn(Kind) -> Result<(Vec<u8>, bool), String>,
}

/// A program's code in memory: counted while alive ([`LIVE`]).
pub(crate) struct Bytes(Box<[u8]>);

impl Drop for Bytes {
    fn drop(&mut self) {
        LIVE[0].fetch_sub(1, Relaxed);
        LIVE[1].fetch_sub(self.0.len() as u64, Relaxed);
    }
}

/// A translation's code for the time a pipeline is made from it.
pub(crate) enum Held<'a> {
    /// In the translation itself, where it stays ([`Code::default`]).
    Here(&'a [u8]),
    /// Out of a [`Code`]: alive until dropped, also when the sweep lets go of it meanwhile.
    Shared(Arc<Bytes>),
}

impl Deref for Held<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Held::Here(bytes) => bytes,
            Held::Shared(bytes) => &bytes.0,
        }
    }
}

/// The code of one translation: in the translation's own `dxil` (the default: nothing here
/// holds or reads anything), or taken out of it ([`Code::take`]).
#[derive(Default)]
pub(crate) struct Code(Option<Taken>);

struct Taken {
    kind: Kind,
    /// The BLAKE3 of the code as first decoded, and its length.
    digest: [u8; 32],
    len: usize,
    /// The code while held; `None` once the sweep let go of it. Locked over a read, so two
    /// makers of one program read it once.
    held: Mutex<Option<Arc<Bytes>>>,
    /// When a maker last took it ([`now_s`]).
    taken: AtomicU64,
}

/// Programs' code alive now and its bytes (each allocation once, however many hold it).
static LIVE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Since the start: codes taken out of their translations and their bytes; times the sweep
/// let one go; bytes not allocated because equal code was alive ([`share`]).
static TAKEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static LET_GO: AtomicU64 = AtomicU64::new(0);
static SHARED_BYTES: AtomicU64 = AtomicU64::new(0);
/// Reads after a sweep: how many, their microseconds, the longest; how many of them were the
/// code alone ([`Source::quick`]); quick reads that gave other bytes; whole reads whose code
/// differed and was taken (the same interface); reads refused or failed.
static AGAIN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static QUICK: AtomicU64 = AtomicU64::new(0);
static QUICK_WRONG: AtomicU64 = AtomicU64::new(0);
static DIFFERED: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
/// Reads that ended in a translation anew ([`Source::fresh`]).
static ANEW: AtomicU64 = AtomicU64::new(0);
/// The last pass of the sweep left code to let go ([`SWEEP_MOST`]).
static MORE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The bytes of programs' code alive now: what `super::kept` adds to the code that
/// translations keep in themselves.
pub(crate) fn live_bytes() -> u64 {
    LIVE[1].load(Relaxed)
}

/// Code alive by its BLAKE3: what [`share`] finds equal code in.
static ALIVE: Mutex<Option<HashMap<[u8; 32], Weak<Bytes>>>> = Mutex::new(None);

/// `bytes` as a shared allocation: the one alive with this digest if there is one (equal
/// programs of two containers, or one program's code read again while a maker still holds
/// what the sweep let go), else a new one.
fn share(bytes: Vec<u8>, digest: &[u8; 32]) -> Arc<Bytes> {
    let mut alive = ALIVE.lock().unwrap_or_else(|e| e.into_inner());
    let alive = alive.get_or_insert_with(HashMap::new);
    if let Some(found) = alive.get(digest).and_then(Weak::upgrade) {
        SHARED_BYTES.fetch_add(bytes.len() as u64, Relaxed);
        return found;
    }
    LIVE[0].fetch_add(1, Relaxed);
    LIVE[1].fetch_add(bytes.len() as u64, Relaxed);
    let made = Arc::new(Bytes(bytes.into_boxed_slice()));
    alive.insert(*digest, Arc::downgrade(&made));
    made
}

fn digest_of(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

impl Code {
    /// Moves a translation's code out of `dxil` (left empty): held from now, let go by the
    /// sweep, read again as `kind` says.
    pub(crate) fn take(dxil: &mut Vec<u8>, kind: Kind) -> Code {
        Self::take_at(dxil, kind, now_s())
    }

    fn take_at(dxil: &mut Vec<u8>, kind: Kind, now: u64) -> Code {
        let bytes = std::mem::take(dxil);
        let (digest, len) = (digest_of(&bytes), bytes.len());
        TAKEN[0].fetch_add(1, Relaxed);
        TAKEN[1].fetch_add(len as u64, Relaxed);
        let shared = share(bytes, &digest);
        Code(Some(Taken { kind, digest, len, held: Mutex::new(Some(shared)), taken: AtomicU64::new(now) }))
    }

    /// Whether the code was taken out of its translation ([`Code::take`]).
    pub(crate) fn taken(&self) -> bool {
        self.0.is_some()
    }

    /// The code, for a maker: `here` (the translation's own `dxil`) when it was never taken
    /// out, else what is held, read again from `source` if the sweep let go of it. An error
    /// says why it cannot be had: the pipeline is then not made.
    pub(crate) fn held<'a>(&'a self, here: &'a [u8], source: &Source<'_>) -> Result<Held<'a>, String> {
        self.held_at(here, source, now_s())
    }

    fn held_at<'a>(&'a self, here: &'a [u8], source: &Source<'_>, now: u64) -> Result<Held<'a>, String> {
        let Some(taken) = &self.0 else { return Ok(Held::Here(here)) };
        taken.taken.store(now, Relaxed);
        let mut held = taken.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = held.as_ref() {
            return Ok(Held::Shared(bytes.clone()));
        }
        let began = Instant::now();
        let read = taken.read(source);
        note_again(began.elapsed());
        let (bytes, digest) = read.inspect_err(|_| {
            FAILED.fetch_add(1, Relaxed);
        })?;
        let shared = share(bytes, &digest);
        *held = Some(shared.clone());
        Ok(Held::Shared(shared))
    }

    /// Lets go of the code if no maker took it for `idle` seconds before `now`; one a maker
    /// is reading now is left. The code let go is handed to the caller, which drops it
    /// where freeing it holds nobody up (outside the lock it walks the translations under):
    /// nothing is freed in here.
    pub(crate) fn sweep(&self, now: u64, idle: u64) -> Option<Arc<Bytes>> {
        let taken = self.0.as_ref()?;
        if now.saturating_sub(taken.taken.load(Relaxed)) < idle {
            return None;
        }
        let let_go = taken.held.try_lock().ok()?.take()?;
        LET_GO.fetch_add(1, Relaxed);
        Some(let_go)
    }
}

impl Taken {
    /// The code read again, with its digest: the quick store's when it gives the bytes first
    /// decoded; else the whole translation's ([`Taken::usable`]); else, when that read fails
    /// or cannot be used, the program's translated anew, by the same rule.
    fn read(&self, source: &Source<'_>) -> Result<(Vec<u8>, [u8; 32]), String> {
        if let Some(code) = (source.quick)(self.kind, self.len) {
            let digest = digest_of(&code);
            if digest == self.digest {
                QUICK.fetch_add(1, Relaxed);
                return Ok((code, digest));
            }
            QUICK_WRONG.fetch_add(1, Relaxed);
        }
        let again = (source.whole)(self.kind).and_then(|read| self.usable(read));
        let why = match again {
            Ok(code) => return Ok(code),
            Err(why) => why,
        };
        // From the source: the stores failed (an entry that does not read, a translation that
        // is not the one kept). A pipeline is not left unmade for a store's fault.
        ANEW.fetch_add(1, Relaxed);
        tracing::debug!(kind = ?self.kind, %why, "decoded programs: a program's code is not read again, it is translated anew");
        (source.fresh)(self.kind)
            .and_then(|read| self.usable(read))
            .map_err(|anew| format!("{why}; translated anew: {anew}"))
    }

    /// `read` (a translation's code, and whether the rest of it is what is kept) as code
    /// to make pipelines from: the code first decoded, or other code with the same
    /// interface (counted). Code with another interface is not usable: the binds kept
    /// would not fit it.
    fn usable(&self, (code, same_rest): (Vec<u8>, bool)) -> Result<(Vec<u8>, [u8; 32]), String> {
        let digest = digest_of(&code);
        if digest == self.digest {
            return Ok((code, digest));
        }
        if !same_rest {
            return Err("the translation differs from the one its binds use (code and interface)".to_owned());
        }
        if DIFFERED.fetch_add(1, Relaxed) == 0 {
            tracing::debug!(
                kind = ?self.kind,
                "decoded programs: a program's code read again differs from the code first decoded, with the \
                 same interface; it is used (counted in the decoded programs line)"
            );
        }
        Ok((code, digest))
    }
}

fn note_again(took: Duration) {
    let us = took.as_micros() as u64;
    AGAIN[0].fetch_add(1, Relaxed);
    AGAIN[1].fetch_add(us, Relaxed);
    AGAIN[2].fetch_max(us, Relaxed);
}

/// Whether a pass of the sweep is due at `now`, the last having been at `last`: every
/// [`SWEEP_EVERY_S`] seconds, and every second while the last pass left code to let go.
fn due(now: u64, last: u64, more: bool) -> bool {
    now >= last + if more { 1 } else { SWEEP_EVERY_S }
}

/// For the host's sweep (once a second): the time and the idle limit to sweep with, when a
/// pass is due ([`due`]) and the switch is on.
pub(crate) fn sweep_now() -> Option<(u64, u64)> {
    if !on() {
        return None;
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = now_s();
    let last = LAST.load(Relaxed);
    if !due(now, last, MORE.load(Relaxed)) || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return None;
    }
    Some((now, idle_s()))
}

/// After a pass of the sweep, `more` if it stopped at [`SWEEP_MOST`]: forgets the digests of
/// code no longer alive, and says the counts when they changed, at most every
/// [`SAY_EVERY_S`] seconds.
pub(crate) fn swept(now: u64, more: bool) {
    MORE.store(more, Relaxed);
    if let Some(alive) = ALIVE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        alive.retain(|_, code| code.strong_count() > 0);
    }
    static SAID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let moved = LET_GO.load(Relaxed) + AGAIN[0].load(Relaxed) + TAKEN[0].load(Relaxed);
    if now < SAID[0].load(Relaxed) + SAY_EVERY_S || SAID[1].swap(moved, Relaxed) == moved {
        return;
    }
    SAID[0].store(now, Relaxed);
    say();
}

/// The counts' line.
pub(crate) fn say() {
    if !on() {
        return;
    }
    let mb = |bytes: &AtomicU64| bytes.load(Relaxed) as f64 / 1e6;
    tracing::info!(
        alive = LIVE[0].load(Relaxed),
        alive_mb = format_args!("{:.1}", mb(&LIVE[1])),
        taken = TAKEN[0].load(Relaxed),
        taken_mb = format_args!("{:.1}", mb(&TAKEN[1])),
        let_go = LET_GO.load(Relaxed),
        shared_mb = format_args!("{:.1}", mb(&SHARED_BYTES)),
        read_again = AGAIN[0].load(Relaxed),
        read_again_ms = format_args!("{:.1}", AGAIN[1].load(Relaxed) as f64 / 1e3),
        longest_ms = format_args!("{:.1}", AGAIN[2].load(Relaxed) as f64 / 1e3),
        code_alone = QUICK.load(Relaxed),
        code_alone_wrong = QUICK_WRONG.load(Relaxed),
        differed = DIFFERED.load(Relaxed),
        translated_anew = ANEW.load(Relaxed),
        failed = FAILED.load(Relaxed),
        "decoded programs: code alive now and its MB; since the start, code taken out of translations and its \
         MB, times the sweep let one go, MB not allocated because equal code was alive, and reads after a sweep \
         (their time, the longest, how many were the code alone from the pack, quick reads with other bytes, code \
         that differed with the same interface, reads that ended in a translation anew, reads refused)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Code no other test makes: the tests share [`ALIVE`].
    fn code_of(tag: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| tag ^ (i as u8).wrapping_mul(31)).collect()
    }

    fn never() -> Source<'static> {
        Source {
            quick: &|_, _| panic!("the code alone was read"),
            whole: &|_| panic!("the translation was read again"),
            fresh: &|_| panic!("the program was translated anew"),
        }
    }

    #[test]
    fn code_left_in_its_translation_is_given_as_it_is_and_never_read() {
        let here = code_of(1, 100);
        let code = Code::default();
        assert!(!code.taken());
        let held = code.held_at(&here, &never(), 0).unwrap();
        assert!(matches!(held, Held::Here(_)));
        assert_eq!(&*held, &here[..]);
        // The sweep has nothing of it to let go.
        code.sweep(1_000_000, 1);
        assert_eq!(&*code.held_at(&here, &never(), 1_000_001).unwrap(), &here[..]);
    }

    #[test]
    fn taken_code_is_held_until_idle_and_read_again_after() {
        let first = code_of(2, 4096);
        let mut dxil = first.clone();
        let code = Code::take_at(&mut dxil, Kind::Lists, 100);
        assert!(dxil.is_empty() && code.taken());
        // Held: no read, the same bytes.
        assert_eq!(&*code.held_at(&[], &never(), 110).unwrap(), &first[..]);
        // Not idle long enough (taken at 110): kept.
        code.sweep(139, 30);
        assert_eq!(&*code.held_at(&[], &never(), 139).unwrap(), &first[..]);
        // Idle: let go, and the next maker reads it again, as the kind it was taken as.
        code.sweep(169, 30);
        let reads = Cell::new(0);
        let whole = |kind: Kind| {
            assert_eq!(kind, Kind::Lists);
            reads.set(reads.get() + 1);
            Ok::<_, String>((first.clone(), true))
        };
        let source = Source { quick: &|_, _| None, whole: &whole, fresh: &|_| panic!("translated anew") };
        assert_eq!(&*code.held_at(&[], &source, 170).unwrap(), &first[..]);
        assert_eq!(reads.get(), 1);
        // Held again: the second maker does not read.
        assert_eq!(&*code.held_at(&[], &never(), 171).unwrap(), &first[..]);
        assert_eq!(reads.get(), 1);
    }

    /// The control of the test above: without the sweep's idle time passing, a source that
    /// would be read is not, and with it, it is.
    #[test]
    fn a_sweep_before_the_idle_time_lets_nothing_go() {
        let first = code_of(3, 512);
        let code = Code::take_at(&mut first.clone(), Kind::Plain, 0);
        code.sweep(29, 30);
        assert!(code.held_at(&[], &never(), 29).is_ok());
        code.sweep(59, 30);
        let failing = Source {
            quick: &|_, _| None,
            whole: &|_| Err("no entry".to_owned()),
            fresh: &|_| Err("does not translate".to_owned()),
        };
        assert_eq!(
            code.held_at(&[], &failing, 60).err().as_deref(),
            Some("no entry; translated anew: does not translate")
        );
    }

    #[test]
    fn the_code_alone_is_taken_only_when_it_is_the_code_first_decoded() {
        let first = code_of(4, 2048);
        let code = Code::take_at(&mut first.clone(), Kind::Quad, 0);
        code.sweep(100, 30);
        // The pack gives the right bytes: the whole translation is not read.
        let quick = Source { quick: &|_, _| Some(first.clone()), whole: &|_| panic!("read whole"), fresh: &|_| panic!("translated anew") };
        assert_eq!(&*code.held_at(&[], &quick, 100).unwrap(), &first[..]);
        // The pack gives other bytes (a damaged entry): the whole translation decides.
        code.sweep(200, 30);
        let mut wrong = first.clone();
        wrong[7] ^= 1;
        let whole_reads = Cell::new(0);
        let whole = |_: Kind| {
            whole_reads.set(whole_reads.get() + 1);
            Ok::<_, String>((first.clone(), true))
        };
        let source = Source { quick: &|_, _| Some(wrong.clone()), whole: &whole, fresh: &|_| panic!("translated anew") };
        assert_eq!(&*code.held_at(&[], &source, 200).unwrap(), &first[..]);
        assert_eq!(whole_reads.get(), 1);
    }

    #[test]
    fn code_that_differs_is_taken_with_the_same_interface_and_refused_with_another() {
        let first = code_of(5, 1024);
        let mut other = first.clone();
        other[0] ^= 0x80;
        let code = Code::take_at(&mut first.clone(), Kind::Plain, 0);
        code.sweep(100, 30);
        // Another interface from the store and from the source: no code fits the binds kept.
        let another_interface = Source {
            quick: &|_, _| None,
            whole: &|_| Ok((other.clone(), false)),
            fresh: &|_| Ok((other.clone(), false)),
        };
        assert!(code.held_at(&[], &another_interface, 100).is_err());
        // Refused, so still not held: the next maker reads again.
        let same_interface =
            Source { quick: &|_, _| None, whole: &|_| Ok((other.clone(), true)), fresh: &|_| panic!("translated anew") };
        assert_eq!(&*code.held_at(&[], &same_interface, 101).unwrap(), &other[..]);
        assert_eq!(&*code.held_at(&[], &never(), 102).unwrap(), &other[..]);
    }

    /// A read that fails in the stores ends in the source: the store has no entry, or an
    /// entry of another translation, and the program translated anew gives the code.
    #[test]
    fn a_read_that_fails_is_tried_again_from_the_source() {
        let first = code_of(9, 2048);
        let mut other = first.clone();
        other[5] ^= 1;
        let code = Code::take_at(&mut first.clone(), Kind::Lists, 0);
        for (at, whole) in [(100u64, Err("no entry".to_owned())), (200, Ok((other.clone(), false)))] {
            code.sweep(at, 30);
            let translated = Cell::new(0);
            let fresh = |kind: Kind| {
                assert_eq!(kind, Kind::Lists);
                translated.set(translated.get() + 1);
                Ok::<_, String>((first.clone(), true))
            };
            let source = Source { quick: &|_, _| None, whole: &|_| whole.clone(), fresh: &fresh };
            assert_eq!(&*code.held_at(&[], &source, at).unwrap(), &first[..], "at {at}");
            assert_eq!(translated.get(), 1);
        }
        // The control: the source is not asked while a store gives usable code.
        code.sweep(300, 30);
        let source = Source { quick: &|_, _| None, whole: &|_| Ok((first.clone(), true)), fresh: &|_| panic!("anew") };
        assert_eq!(&*code.held_at(&[], &source, 300).unwrap(), &first[..]);
    }

    /// The quick store is asked for exactly the code's length.
    #[test]
    fn the_code_alone_is_asked_for_by_its_length() {
        let first = code_of(10, 777);
        let code = Code::take_at(&mut first.clone(), Kind::Plain, 0);
        code.sweep(100, 30);
        let quick = |_: Kind, len: usize| {
            assert_eq!(len, 777);
            Some(first.clone())
        };
        let source = Source { quick: &quick, whole: &|_| panic!("read whole"), fresh: &|_| panic!("anew") };
        assert_eq!(&*code.held_at(&[], &source, 100).unwrap(), &first[..]);
    }

    /// The sweep frees nothing itself: it hands the code to its caller, which drops it
    /// after the lock it walks under.
    #[test]
    fn the_sweep_hands_out_what_it_lets_go() {
        let code = Code::take_at(&mut code_of(11, 4096), Kind::Plain, 0);
        let alive = match code.held_at(&[], &never(), 0).unwrap() {
            Held::Shared(bytes) => Arc::downgrade(&bytes),
            Held::Here(_) => panic!("taken code is shared"),
        };
        assert!(code.sweep(29, 30).is_none(), "not idle yet");
        let let_go = code.sweep(100, 30).expect("idle code is handed out");
        assert!(alive.upgrade().is_some(), "freed inside the sweep");
        drop(let_go);
        assert!(alive.upgrade().is_none(), "the control: freed when the caller drops it");
        assert!(code.sweep(200, 30).is_none(), "nothing held, nothing to hand out");
        assert!(Code::default().sweep(200, 30).is_none());
    }

    #[test]
    fn a_pass_is_due_every_second_only_while_code_is_left_to_let_go() {
        assert!(!due(104, 100, false));
        assert!(due(105, 100, false));
        assert!(due(101, 100, true));
        assert!(!due(100, 100, true));
    }

    #[test]
    fn equal_code_of_two_translations_is_one_allocation() {
        let bytes = code_of(6, 3000);
        let a = Code::take_at(&mut bytes.clone(), Kind::Plain, 0);
        let b = Code::take_at(&mut bytes.clone(), Kind::Lists, 0);
        let c = Code::take_at(&mut code_of(7, 3000), Kind::Plain, 0);
        let shared = |code: &Code| match code.held_at(&[], &never(), 0).unwrap() {
            Held::Shared(bytes) => bytes,
            Held::Here(_) => panic!("taken code is shared"),
        };
        assert!(Arc::ptr_eq(&shared(&a), &shared(&b)));
        assert!(!Arc::ptr_eq(&shared(&a), &shared(&c)), "other code is another allocation");
        // A maker's hold outlives the sweep, and the code read again meanwhile is that hold.
        let maker = shared(&a);
        a.sweep(100, 30);
        b.sweep(100, 30);
        let source = Source { quick: &|_, _| Some(bytes.clone()), whole: &|_| panic!("read whole"), fresh: &|_| panic!("translated anew") };
        match a.held_at(&[], &source, 100).unwrap() {
            Held::Shared(again) => assert!(Arc::ptr_eq(&again, &maker)),
            Held::Here(_) => panic!("taken code is shared"),
        }
    }

    #[test]
    fn two_makers_of_one_program_read_it_once() {
        let first = code_of(8, 1 << 16);
        let code = Code::take_at(&mut first.clone(), Kind::Plain, 0);
        code.sweep(100, 30);
        let reads = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let whole = |_: Kind| {
                        reads.fetch_add(1, Relaxed);
                        std::thread::sleep(Duration::from_millis(20));
                        Ok::<_, String>((first.clone(), true))
                    };
                    let source = Source { quick: &|_, _| None, whole: &whole, fresh: &|_| panic!("translated anew") };
                    assert_eq!(&*code.held_at(&[], &source, 100).unwrap(), &first[..]);
                });
            }
        });
        assert_eq!(reads.load(Relaxed), 1);
    }

    #[test]
    fn the_idle_time_is_a_bounded_number_of_seconds() {
        assert_eq!(idle_of(None), IDLE_DEFAULT_S);
        assert_eq!(idle_of(Some("soon")), IDLE_DEFAULT_S);
        assert_eq!(idle_of(Some(" 5 ")), 5);
        assert_eq!(idle_of(Some("0")), 1);
        assert_eq!(idle_of(Some("999999")), 3600);
    }
}
