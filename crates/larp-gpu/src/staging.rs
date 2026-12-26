//! Upload memory for bytes the CPU sends to buffers in the card's memory.
//! A user cuts a piece of `n` bytes, writes the bytes into it, and queues a
//! copy out of it; the submission that takes the copy marks the piece taken
//! by its number. Pieces are cut from arenas of [`ARENA`] bytes, and an arena
//! is cut from again once nothing waits in it and the highest submission
//! that took a piece of it has finished. A piece of more than
//! [`ARENA_PIECE_MOST`] bytes is an upload buffer of its own, which the
//! caller retires once its copy is on a queue.
//!
//! Each user keeps its own [`Staging`] behind its own lock (the buffer
//! objects' uploads, `crate::shadow`; the fed heap, `crate::heapfeed`): the
//! arenas are written only under it.
//!
//! The lock protects the arenas; the host's call that makes upload memory is
//! made with no lock held, since the submitting thread waits for the users'
//! locks. So [`Staging::cut`] never makes memory: where no arena has room
//! and none is free, or the piece is a buffer of its own, it says what is
//! wanted ([`Want`]). The user lets its lock go, has it made
//! ([`Want::make`]), takes the lock again and cuts the piece from what was
//! made ([`Staging::cut_with`]). An arena made by a thread that another
//! thread's arena overtook meanwhile is a spare. Idle spares go back
//! after the load ([`Staging::trim`]).
//!
//! What the users keep for it: a piece's bytes are read and its copy queued
//! in one section of the user's lock, the cut included, so that a later
//! copy holds later bytes whichever threads make them.
//!
//! **Arenas in card memory the CPU maps** ([`bar`], on unless `LARP_BUFOBJ_BAR=0`,
//! on by default): a user made with [`Staging::new_card`] (the buffer
//! objects' and taken buffers' uploads) gets its arenas in a `GPU_UPLOAD`
//! heap (a resizable BAR) where the host has one, within a cap. The CPU
//! writes a piece there through the bus as it wrote the upload heap (both
//! write-combined, only written), and the copy out of it reads the card's
//! own memory instead of the PC's over PCIe. Nothing else changes: the same
//! copies in the same order on the same queues, and an arena is cut from
//! again only once the submissions that took its pieces have finished.
//! They are made ahead and kept by a thread of ours ([`reserve`]).

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::host;

/// Bytes of an upload arena.
const ARENA: u64 = 16 << 20;
/// An upload of more than this gets a buffer of its own.
const ARENA_PIECE_MOST: u64 = 4 << 20;
const IDLE_MS: u64 = 5_000;

/// Upload memory cut for one upload: the CPU writes the piece, and the
/// copy of the submission that takes it reads it.
pub(crate) struct Piece {
    pub(crate) buffer: ID3D12Resource,
    /// Where the piece begins in `buffer`.
    pub(crate) offset: u64,
    /// Where the CPU writes it (`buffer`'s mapping at `offset`).
    pub(crate) data: *mut u8,
    /// The arena it was cut from; none for a buffer of its own.
    pub(crate) arena: Option<usize>,
}

/// One arena of upload memory.
struct Arena {
    buffer: ID3D12Resource,
    data: *mut u8,
    /// Bytes cut since it was last (re)started.
    used: u64,
    usage: Usage,
    /// Its bytes under [`bar`]'s cap, given back when the arena goes
    /// ([`Staging::trim`]); none for an arena in the upload heap.
    hold: Option<bar::Hold>,
}

#[derive(Default)]
struct Usage {
    /// Pieces cut and not yet taken by a submission.
    waiting: u32,
    /// The highest submission that took a piece of it: it is used again
    /// once that one has finished and nothing waits in it.
    sent_in: u64,
    idle_since: Option<u64>,
}

impl Usage {
    fn reusable(&self, finished: u64) -> bool {
        self.waiting == 0 && self.sent_in <= finished
    }

    fn expired(&mut self, finished: u64, now: u64) -> bool {
        self.reusable(finished) && now.saturating_sub(*self.idle_since.get_or_insert(now)) >= IDLE_MS
    }
}

/// A user's arenas.
pub(crate) struct Staging {
    // Keep indices stable while queued pieces still refer to them.
    arenas: Vec<Option<Arena>>,
    /// The arena pieces are cut from now.
    current: Option<usize>,
    /// The name its arenas are given on the host.
    name: &'static str,
    /// Told of every upload buffer made: whether an arena, and its bytes.
    made: fn(bool, u64),
    /// Its arenas may be made in card memory the CPU maps ([`bar`]).
    card: bool,
}

// SAFETY: the arenas' mappings are written only by the holder of the
// `Staging` (each user keeps it behind its own lock); D3D12 objects are
// free-threaded.
unsafe impl Send for Staging {}

impl Staging {
    /// No arenas yet. `name`: what its arenas are called on the host;
    /// `made`: told of each upload buffer made (whether an arena, bytes).
    pub(crate) const fn new(name: &'static str, made: fn(bool, u64)) -> Staging {
        Staging { arenas: Vec::new(), current: None, name, made, card: false }
    }

    /// [`Staging::new`], whose arenas are made in card memory the CPU maps
    /// where [`bar`] says so (on unless `LARP_BUFOBJ_BAR=0`), else in the upload heap.
    pub(crate) const fn new_card(name: &'static str, made: fn(bool, u64)) -> Staging {
        Staging { arenas: Vec::new(), current: None, name, made, card: true }
    }

    /// Upload memory for `len` bytes: from an arena, or a buffer of its own
    /// over [`ARENA_PIECE_MOST`]. Makes nothing: where that takes upload
    /// memory not yet made, what is wanted, which the caller makes with its
    /// lock let go and cuts from with [`Staging::cut_with`].
    pub(crate) fn cut(&mut self, len: u64) -> Result<Piece, Want> {
        let (name, made, card) = (self.name, self.made, self.card);
        let want = |own| Want { len, own, name, made, card };
        if len > ARENA_PIECE_MOST {
            return Err(want(true));
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            let finished = crate::host::finished();
            // (One in the card's memory first: those made in the PC's while the card had no room
            // fall idle then, and go.)
            let free = first_free(
                self.arenas.iter().map(|a| a.as_ref().filter(|a| a.usage.reusable(finished)).map(|a| a.hold.is_some())),
                crate::perf_flags::arena_reserve(),
            );
            let Some(i) = free else {
                return Err(want(false));
            };
            self.arenas[i].as_mut().unwrap().used = 0;
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// Upload memory for `len` bytes from `made` (a [`Want`]'s, made with
    /// no lock held): a buffer of its own is the piece; an arena is added
    /// to the arenas, becomes the current one if that has no room for the
    /// piece, and the piece is cut from the current one. `Err(made)`, with
    /// nothing changed, where `made` cannot hold the piece (an arena for a
    /// piece over [`ARENA_PIECE_MOST`], a buffer of its own shorter than
    /// `len`): never for the `len` of the [`Want`] it was made for. The
    /// caller drops it with its lock let go.
    pub(crate) fn cut_with(&mut self, len: u64, made: Made) -> Result<Piece, Made> {
        if made.own {
            if made.len < len {
                return Err(made);
            }
            return Ok(Piece { buffer: made.buffer, offset: 0, data: made.data, arena: None });
        }
        if len > ARENA_PIECE_MOST {
            return Err(made);
        }
        let arena = Some(Arena { buffer: made.buffer, data: made.data, used: 0, usage: Usage::default(), hold: made.hold });
        let i = self.arenas.iter().position(Option::is_none).unwrap_or(self.arenas.len());
        if i == self.arenas.len() {
            self.arenas.push(arena);
        } else {
            self.arenas[i] = arena;
        }
        let piece = len.max(1).next_multiple_of(16);
        if !self.has_room(piece) {
            self.current = Some(i);
        }
        Ok(self.cut_current(piece))
    }

    /// [`Staging::cut_with`] of `made` where there is some and it holds the
    /// piece, else [`Staging::cut`]. What of `made` is not used stays in it,
    /// for the caller to drop with its lock let go.
    pub(crate) fn cut_from(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        match made.take().map(|m| self.cut_with(len, m)) {
            Some(Ok(piece)) => Ok(piece),
            Some(Err(m)) => {
                *made = Some(m);
                self.cut(len)
            }
            None => self.cut(len),
        }
    }

    fn has_room(&self, piece: u64) -> bool {
        self.current.is_some_and(|i| self.arenas[i].as_ref().unwrap().used + piece <= ARENA)
    }

    /// A piece of `piece` bytes (on 16) from the current arena, which has
    /// room for it.
    fn cut_current(&mut self, piece: u64) -> Piece {
        let i = self.current.expect("an arena with room is current");
        let a = self.arenas[i].as_mut().unwrap();
        let at = a.used;
        a.used += piece;
        a.usage.waiting += 1;
        a.usage.idle_since = None;
        // SAFETY: inside the arena's mapping (`ARENA` bytes).
        Piece { buffer: a.buffer.clone(), offset: at, data: unsafe { a.data.add(at as usize) }, arena: Some(i) }
    }

    /// A piece cut from arena `arena` (a [`Piece`]'s) is taken by
    /// submission `number`: the arena is used again once that one has
    /// finished. Nothing for a buffer of its own.
    pub(crate) fn taken(&mut self, arena: Option<usize>, number: u64) {
        if let Some(i) = arena {
            let usage = &mut self.arenas[i].as_mut().unwrap().usage;
            usage.waiting = usage.waiting.saturating_sub(1);
            usage.sent_in = usage.sent_in.max(number);
        }
    }

    /// Takes spare arenas no upload has used for a while. Keep the current
    /// arena ready for the next cut. The caller drops the returned buffers
    /// outside its lock.
    pub(crate) fn trim(&mut self, finished: u64, now: u64) -> Vec<Spare> {
        let mut released = Vec::new();
        for (i, slot) in self.arenas.iter_mut().enumerate() {
            if Some(i) != self.current && slot.as_mut().is_some_and(|a| a.usage.expired(finished, now)) {
                // (Its bytes under [`bar`]'s cap go back with its hold.)
                let a = slot.take().unwrap();
                released.push(Spare { buffer: a.buffer, data: a.data, hold: a.hold });
            }
        }
        released
    }
}

/// Of arenas in their order, each `None` where it is still in use, else whether it is in the card's
/// memory: the first free one, with `card_first` the first in the card's memory if there is one.
fn first_free(arenas: impl Iterator<Item = Option<bool>> + Clone, card_first: bool) -> Option<usize> {
    let card = if card_first { arenas.clone().position(|a| a == Some(true)) } else { None };
    card.or_else(|| arenas.clone().position(|a| a.is_some()))
}

/// An arena no upload uses any more: nothing waits in it, and every submission that took a piece
/// of it has finished.
pub(crate) struct Spare {
    buffer: ID3D12Resource,
    data: *mut u8,
    /// Its bytes under [`bar`]'s cap; none for an arena in the PC's memory.
    hold: Option<bar::Hold>,
}

// SAFETY: as [`Staging`]: nobody writes an arena no user has, and D3D12 objects are free-threaded.
unsafe impl Send for Spare {}

/// Lets go of a user's idle arenas ([`Staging::trim`]), with no lock held: those in the card's
/// memory go to the reserve while it has room, the others are released by its thread. (Without
/// `LARP_ARENA_RESERVE` all are released here, by the thread that presents, as before.)
pub(crate) fn let_go(spares: Vec<Spare>) {
    if crate::perf_flags::arena_reserve() {
        reserve::back(spares);
    }
}

/// Finished arenas in the card's memory, ready for whoever finds no room
/// (`LARP_ARENA_RESERVE`, on by default).
///
/// Why. Making one is calls into the kernel that were seen to stand for 5 to 75 ms in play, mostly
/// on a title thread that had just written a buffer: in 68 flights a frame of 50 ms and more stood
/// behind 36 % of the arenas made on the route, and behind 4.8 % of other moments. They were given
/// back after [`IDLE_MS`] and made again.
///
/// How. [`READY`] of them wait here. Who takes one wakes a thread of ours, which makes the next
/// with no lock of a user's held. A user's idle arenas come back here, up to [`KEEP`]. Nothing ever
/// waits for the reserve: where it is empty the arena is made as before. All count under [`bar`]'s
/// cap, none is made ahead or kept where the card has no room for more ([`room`]), and all go once
/// it is past its limit ([`tend`]).
pub(crate) mod reserve {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::{Mutex, OnceLock};

    use super::{ARENA, Spare, bar};

    /// Arenas made ahead.
    const READY: usize = 2;
    /// Arenas kept at most, those that came back with them: 128 MiB.
    const KEEP: usize = 8;
    /// Room under the limit that stays free of what is made ahead or kept, so that the reserve is
    /// not what brings the card to its limit, to be given back and made again.
    const APART: u64 = 4 * ARENA;

    static HERE: Mutex<Vec<Spare>> = Mutex::new(Vec::new());
    /// How many are in [`HERE`] (asked at every present with no lock).
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    /// Arenas needed (a cut that found no room and none free), and those of them the reserve had.
    static NEEDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

    enum Job {
        /// Make arenas until [`READY`] are here.
        Fill,
        Release(Vec<Spare>),
    }

    fn change<R>(f: impl FnOnce(&mut Vec<Spare>) -> R) -> R {
        let mut here = HERE.lock().unwrap_or_else(|e| e.into_inner());
        let r = f(&mut here);
        COUNT.store(here.len(), Relaxed);
        r
    }

    /// Whether the card has room for what the reserve makes or keeps.
    fn room() -> bool {
        crate::cardmem::room_to_upload(ARENA + APART)
    }

    /// Adds of `spares` those `keep` lets in while fewer than `most` are here; gives the others back.
    fn put<T>(here: &mut Vec<T>, spares: Vec<T>, most: usize, keep: impl Fn(&T) -> bool) -> Vec<T> {
        spares
            .into_iter()
            .filter_map(|s| {
                if here.len() < most && keep(&s) {
                    here.push(s);
                    None
                } else {
                    Some(s)
                }
            })
            .collect()
    }

    /// A user's idle arenas come back.
    pub(super) fn back(spares: Vec<Spare>) {
        let room = room();
        let over = change(|here| put(here, spares, KEEP, |s| room && s.hold.is_some()));
        release(over);
    }

    /// Once a present: a card past its limit gets back what is kept here.
    pub(crate) fn tend() {
        if COUNT.load(Relaxed) != 0 && !crate::cardmem::room_to_upload(0) {
            let all = change(std::mem::take);
            tracing::debug!(arenas = all.len(), "upload arenas: the card is at its limit, the reserve is given back");
            release(all);
        }
    }

    /// An arena that is ready, if there is one; the next is made by our thread.
    pub(super) fn take() -> Option<Spare> {
        if !crate::perf_flags::arena_reserve() {
            return None;
        }
        let got = change(Vec::pop);
        let n = NEEDS[0].fetch_add(1, Relaxed) + 1;
        let had = NEEDS[1].fetch_add(u64::from(got.is_some()), Relaxed) + u64::from(got.is_some());
        // (Each that was not ready is a title thread that makes one; of the others the powers of two.)
        if (got.is_none() && n - had <= 200) || n.is_power_of_two() {
            tracing::info!(
                "upload arenas: number {n} was needed, {}; {had} of them were (LARP_ARENA_RESERVE)",
                if got.is_some() { "and was ready" } else { "and was not ready" }
            );
        }
        send(Job::Fill);
        got
    }

    fn release(spares: Vec<Spare>) {
        if !spares.is_empty() {
            send(Job::Release(spares));
        }
    }

    /// Gives the thread `job`; it is started by the first. Where there is none, an arena to be
    /// released is released here.
    fn send(job: Job) {
        static TO: OnceLock<Option<Sender<Job>>> = OnceLock::new();
        let to = TO.get_or_init(|| {
            let (to, from) = std::sync::mpsc::channel();
            std::thread::Builder::new().name("larp-arenas".into()).spawn(move || run(&from)).ok().map(|_| to)
        });
        if let Some(to) = to {
            let _ = to.send(job);
        }
    }

    fn run(from: &Receiver<Job>) {
        while let Ok(job) = from.recv() {
            // (Nothing is begun once the process leaves, and its end waits for what has begun. What
            // waits then is left to the system with the process.)
            let Some(call) = larp_core::leaving::driver_call() else {
                std::mem::forget(job);
                loop {
                    std::thread::park();
                }
            };
            match job {
                Job::Release(spares) => drop(spares),
                Job::Fill => fill(),
            }
            drop(call);
        }
    }

    /// Makes arenas until [`READY`] are here, or the cap or the card has no room (asked again at the
    /// next need).
    fn fill() {
        while COUNT.load(Relaxed) < READY && room() {
            let Some(host) = crate::host::host() else { return };
            let Some((buffer, data, hold)) = bar::arena(host, ARENA) else { return };
            crate::host::name(&buffer, || "upload arena of the reserve, in card memory the CPU maps".into());
            // (More than were wanted if some came back meanwhile: within KEEP they stay.)
            drop(change(|here| put(here, vec![Spare { buffer, data, hold: Some(hold) }], KEEP, |_| true)));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::put;

        #[test]
        fn the_reserve_keeps_no_more_than_its_most_and_only_what_it_wants() {
            let mut here = vec![1, 2];
            assert_eq!(put(&mut here, vec![3, 4, 5, 6], 4, |_| true), [5, 6], "given back past the most");
            assert_eq!(here, [1, 2, 3, 4]);
            assert_eq!((here.pop(), here.pop()), (Some(4), Some(3)));
            // (An arena in the PC's memory, or a card without room.)
            assert_eq!(put(&mut here, vec![7, 8, 9], 4, |n| n % 2 == 0), [7, 9]);
            assert_eq!(here, [1, 2, 8]);
            assert_eq!(put(&mut here, vec![10], 4, |_| false), [10]);
        }
    }
}

/// Upload memory a [`Staging::cut`] wants made: an arena, or a buffer of
/// its own of `len` bytes.
pub(crate) struct Want {
    len: u64,
    own: bool,
    name: &'static str,
    made: fn(bool, u64),
    card: bool,
}

impl Want {
    /// Makes it on the host, with no lock of the user's held (the host's
    /// call may wait). `None` if the host made no upload buffer. An arena of
    /// a [`Staging::new_card`] user is made in card memory the CPU maps
    /// where [`bar::arena`] gives one, else in the upload heap.
    pub(crate) fn make(self) -> Option<Made> {
        let host = host()?;
        let bytes = if self.own { self.len } else { ARENA };
        let card = if self.card && !self.own {
            match reserve::take() {
                Some(Spare { buffer, data, hold: Some(hold) }) => Some((buffer, data, hold)),
                _ => bar::arena(host, bytes),
            }
        } else {
            None
        };
        let (buffer, data, hold) = match card {
            Some((buffer, data, hold)) => (buffer, data, Some(hold)),
            None => {
                let (buffer, data) = host.upload_buffer(crate::hostmem::Pool::Upload, bytes)?;
                (buffer, data, None)
            }
        };
        if !self.own {
            let name = self.name;
            let in_card = hold.is_some();
            crate::host::name(&buffer, || {
                if in_card { format!("{name}, in card memory the CPU maps") } else { name.into() }
            });
        }
        (self.made)(!self.own, bytes);
        Some(Made { buffer, data, own: self.own, len: bytes, hold })
    }
}

/// Upload memory made for a [`Want`], for [`Staging::cut_with`].
pub(crate) struct Made {
    buffer: ID3D12Resource,
    data: *mut u8,
    own: bool,
    len: u64,
    /// Its bytes under [`bar`]'s cap (an arena in card memory the CPU maps).
    hold: Option<bar::Hold>,
}

/// On unless `LARP_BUFOBJ_BAR=0`: the arenas of the buffer objects'
/// and taken buffers' uploads (`crate::shadow`'s [`Staging::new_card`]) in
/// card memory the CPU maps (`GPU_UPLOAD`, `crate::host::Host::card_mapped_buffer`)
/// instead of the upload heap in the PC's memory.
///
/// Why. Each write lock's close sends a whole object up: title memory to an
/// upload piece (the CPU), then a copy on the card to the object's copy in
/// the card's memory. Out of the upload heap that copy reads the PC's memory
/// over PCIe: on the heavy city route (1440p, RTX 4080 SUPER, 12-13) some
/// 70 copies and 19 MB of buffer objects and 8 copies and 7 MB of taken
/// buffers a frame took 0.9-1.0 ms of the graphics queue, about the bus's
/// rate. Out of the card's own memory the same copies run at its rate.
///
/// What stays as it was, so it is correct as before for frames in flight:
/// the CPU writes only a piece freshly cut (never a byte an earlier copy
/// still reads: an arena is cut from again only once every submission that
/// took a piece of it has finished, [`Usage::reusable`]); the copies into
/// the objects' copies go in the same order on the same queues; the copies
/// themselves (and anything shaders write there) stay in the card's memory,
/// unmapped. The CPU never reads these arenas (reading such memory crosses
/// the bus a few bytes at a time).
///
/// Bounded: arenas there hold at most `LARP_BUFOBJ_BAR_MB` (default
/// [`CAP_MB_DEFAULT`]) together, and one is made only while the layer's
/// card budget has room (`crate::cardmem::may_upload`); else, or where the
/// host has no such memory, the arena is made in the upload heap as before.
/// Counted in the `Upload` pool of the card's memory (`crate::hostmem`), and
/// said at each power of two of arenas made or refused.
pub(crate) mod bar {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

    /// The cap's default, in MiB: 16 arenas of 16 MiB.
    pub(crate) const CAP_MB_DEFAULT: u64 = 256;

    /// Whether `LARP_BUFOBJ_BAR`'s value leaves it on: anything but `0`,
    /// `off`, `false`, `no` (on where unset; 12-13, RTX 4080 SUPER, heavy
    /// city route: the copies' card time 0.83-0.97 -> 0.074 ms a frame for
    /// the same bytes, CPU preparing unchanged, picture unchanged).
    pub(crate) fn parse_on(value: Option<&str>) -> bool {
        !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
    }

    /// `LARP_BUFOBJ_BAR_MB`'s value as the cap in bytes ([`CAP_MB_DEFAULT`]
    /// where unset or not a number).
    pub(crate) fn parse_cap(value: Option<&str>) -> u64 {
        value.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(CAP_MB_DEFAULT).saturating_mul(1 << 20)
    }

    /// The switch and the cap in bytes, read once and said.
    fn asked() -> Option<u64> {
        static ASKED: OnceLock<Option<u64>> = OnceLock::new();
        *ASKED.get_or_init(|| {
            let on = parse_on(std::env::var("LARP_BUFOBJ_BAR").ok().as_deref());
            let cap = parse_cap(std::env::var("LARP_BUFOBJ_BAR_MB").ok().as_deref());
            tracing::info!(
                on,
                cap_mb = cap >> 20,
                "buffer objects' and taken buffers' upload arenas in card memory the CPU maps (LARP_BUFOBJ_BAR=0 turns \
                 it off, on by default; LARP_BUFOBJ_BAR_MB caps them, default {CAP_MB_DEFAULT}; needs GPU upload heaps, \
                 else the upload heap as before)"
            );
            on.then_some(cap)
        })
    }

    /// Says whether it is on (`crate::shadow` asks it once at the start, so
    /// that the line is in every log).
    pub(crate) fn said() -> bool {
        asked().is_some()
    }

    /// Bytes of arenas alive under the cap.
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Arenas made there, and those refused (cap, budget).
    static MADE: AtomicU64 = AtomicU64::new(0);
    static REFUSED: AtomicU64 = AtomicU64::new(0);
    /// The host made none when asked: not asked again.
    static FAILED: AtomicBool = AtomicBool::new(false);

    /// Whether `bytes` more fit under `most` with `held` alive: added if so.
    pub(crate) fn reserve(held: &AtomicU64, most: u64, bytes: u64) -> bool {
        held.fetch_update(Ordering::AcqRel, Ordering::Acquire, |now| now.checked_add(bytes).filter(|&after| after <= most))
            .is_ok()
    }

    /// Bytes reserved under a cap ([`reserve`]), given back when it goes.
    pub(crate) struct Hold {
        held: &'static AtomicU64,
        bytes: u64,
    }

    impl Hold {
        pub(crate) fn new(held: &'static AtomicU64, bytes: u64) -> Hold {
            Hold { held, bytes }
        }
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            self.held.fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }

    /// An arena of `bytes` in card memory the CPU maps, mapped, with its
    /// hold under the cap: where it is on, the host has such memory, the
    /// cap and the layer's card budget have room. `None`: the caller makes
    /// it in the upload heap.
    pub(crate) fn arena(host: &crate::host::Host, bytes: u64) -> Option<(ID3D12Resource, *mut u8, Hold)> {
        let cap = asked()?;
        if FAILED.load(Ordering::Relaxed) {
            return None;
        }
        if !reserve(&HELD, cap, bytes) {
            refused(cap);
            return None;
        }
        // From here on the bytes go back when `hold` goes, whatever happens.
        let hold = Hold::new(&HELD, bytes);
        if !crate::cardmem::may_upload(bytes) {
            refused(cap);
            return None;
        }
        match host.card_mapped_buffer(crate::hostmem::Pool::Upload, bytes, crate::hitch::CardUse::Arena) {
            Some((buffer, data)) => {
                let n = MADE.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_power_of_two() {
                    tracing::info!(
                        arenas = n,
                        held_mb = HELD.load(Ordering::Relaxed) >> 20,
                        cap_mb = cap >> 20,
                        "buffer objects' upload arenas: one more in card memory the CPU maps (LARP_BUFOBJ_BAR)"
                    );
                }
                Some((buffer, data, hold))
            }
            None => {
                FAILED.store(true, Ordering::Relaxed);
                tracing::warn!(
                    "buffer objects' upload arenas: no card memory the CPU maps; in the upload heap from now on \
                     (LARP_BUFOBJ_BAR)"
                );
                None
            }
        }
    }

    /// An arena refused by the cap or the card budget (said at powers of two).
    fn refused(cap: u64) {
        let n = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::info!(
                refused = n,
                held_mb = HELD.load(Ordering::Relaxed) >> 20,
                cap_mb = cap >> 20,
                "buffer objects' upload arenas: one made in the upload heap instead, the cap or the card budget is \
                 reached (LARP_BUFOBJ_BAR_MB)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spare_waits_for_every_piece_and_its_last_submission() {
        let mut usage = Usage { waiting: 1, sent_in: 12, idle_since: None };
        assert!(!usage.expired(12, 0));
        assert!(!usage.expired(12, IDLE_MS));
        usage.waiting = 0;
        usage.sent_in = 14;
        assert!(!usage.expired(13, 2 * IDLE_MS));
        let idle_since = 3 * IDLE_MS;
        assert!(!usage.expired(14, idle_since));
        assert!(!usage.expired(14, idle_since + IDLE_MS - 1));
        assert!(usage.expired(14, idle_since + IDLE_MS));
    }

    #[test]
    fn a_free_arena_in_the_cards_memory_comes_first() {
        let arenas = [None, Some(false), None, Some(true), Some(true)];
        assert_eq!(first_free(arenas.into_iter(), true), Some(3));
        assert_eq!(first_free(arenas.into_iter(), false), Some(1), "the old way: the first");
        assert_eq!(first_free([None, Some(false)].into_iter(), true), Some(1));
        assert_eq!(first_free([None, None].into_iter(), true), None);
    }

    #[test]
    fn bar_switch_is_off_unless_asked() {
        assert!(bar::parse_on(None));
        assert!(bar::parse_on(Some("")));
        assert!(!bar::parse_on(Some("0")));
        assert!(!bar::parse_on(Some("off")));
        assert!(bar::parse_on(Some("1")));
        assert!(bar::parse_on(Some(" ON ")));
        assert!(bar::parse_on(Some("true")));
    }

    #[test]
    fn bar_cap_defaults_and_parses_in_mib() {
        assert_eq!(bar::parse_cap(None), bar::CAP_MB_DEFAULT << 20);
        assert_eq!(bar::parse_cap(Some("x")), bar::CAP_MB_DEFAULT << 20);
        assert_eq!(bar::parse_cap(Some(" 64 ")), 64 << 20);
        assert_eq!(bar::parse_cap(Some("0")), 0);
        // A cap of whole arenas: 256 MiB holds 16.
        assert_eq!(bar::parse_cap(None) / ARENA, 16);
    }

    #[test]
    fn bar_cap_refuses_past_it_and_gives_back_on_drop() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static HELD: AtomicU64 = AtomicU64::new(0);
        let most = 2 * ARENA;
        assert!(bar::reserve(&HELD, most, ARENA));
        let first = bar::Hold::new(&HELD, ARENA);
        assert!(bar::reserve(&HELD, most, ARENA));
        let second = bar::Hold::new(&HELD, ARENA);
        // Full: refused, and nothing added.
        assert!(!bar::reserve(&HELD, most, ARENA));
        assert!(!bar::reserve(&HELD, most, 1));
        assert_eq!(HELD.load(Ordering::Relaxed), most);
        drop(first);
        assert_eq!(HELD.load(Ordering::Relaxed), ARENA);
        assert!(bar::reserve(&HELD, most, ARENA));
        let third = bar::Hold::new(&HELD, ARENA);
        drop((second, third));
        assert_eq!(HELD.load(Ordering::Relaxed), 0);
        // No overflow past u64: refused, not wrapped.
        assert!(bar::reserve(&HELD, u64::MAX, u64::MAX));
        assert!(!bar::reserve(&HELD, u64::MAX, 1));
        drop(bar::Hold::new(&HELD, u64::MAX));
        assert_eq!(HELD.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn only_a_card_user_wants_card_memory() {
        let mut plain = Staging::new("test", |_, _| {});
        let mut card = Staging::new_card("test", |_, _| {});
        let (Err(p), Err(c)) = (plain.cut(64), card.cut(64)) else { panic!("no arenas yet: a want") };
        assert!(!p.card && !p.own);
        assert!(c.card && !c.own);
        // A buffer of its own is never made there.
        let Err(own) = card.cut(ARENA_PIECE_MOST + 1) else { panic!("a buffer of its own: a want") };
        assert!(own.own && own.card);
    }

    #[test]
    #[ignore = "requires D3D12 upload buffers"]
    fn trimming_a_spare_preserves_the_indices_of_queued_uploads() {
        let mut staging = Staging::new("test upload", |_, _| {});
        let make = || Want { len: ARENA_PIECE_MOST, own: false, name: "test upload", made: |_, _| {}, card: false }.make().unwrap();
        let first = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        for _ in 1..ARENA / ARENA_PIECE_MOST {
            let piece = staging.cut(ARENA_PIECE_MOST).ok().unwrap();
            staging.taken(piece.arena, 7);
        }
        let active = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(first.arena, Some(0));
        assert_eq!(active.arena, Some(1));

        assert!(staging.trim(7, IDLE_MS).is_empty());
        staging.taken(first.arena, 8);
        assert!(staging.trim(7, IDLE_MS * 2).is_empty());
        assert!(staging.trim(8, IDLE_MS * 3).is_empty());
        let released = staging.trim(8, IDLE_MS * 4);
        assert_eq!(released.iter().map(|s| &s.buffer).collect::<Vec<_>>(), [&first.buffer]);
        assert!(staging.arenas[0].is_none());
        staging.taken(active.arena, 9);
        let _ = staging.cut_with(ARENA_PIECE_MOST, make()).ok().unwrap();
        assert_eq!(staging.arenas.len(), 2);
        assert_eq!(staging.arenas[1].as_ref().unwrap().usage.sent_in, 9);
    }
}
