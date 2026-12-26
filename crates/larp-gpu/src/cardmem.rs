//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`off-record run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made; an upload arena may come up to
//!   the target, [`may_upload`]);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), which the
//!   title then streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`off-record run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a sixteenth of
    /// it, at least [`MARGIN_LEAST`].
    pub(crate) fn target(&self) -> u64 {
        self.budget.saturating_sub((self.budget / 16).max(MARGIN_LEAST))
    }

    /// Up to where a copy may be made on the card ([`may_place`]): four fifths of the budget.
    fn place_limit(&self) -> u64 {
        self.budget / 10 * 8
    }

    /// Up to where an upload arena may be made there ([`may_upload`]): the target, or
    /// [`Figures::place_limit`] (on a small budget the margin makes the target the lower one).
    fn upload_limit(&self, to_target: bool) -> u64 {
        if to_target { self.target() } else { self.place_limit() }
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }
}

/// The least margin between the budget and the target.
const MARGIN_LEAST: u64 = 256 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
}

static LOOK: Mutex<Look> = Mutex::new(Look { frame: 0, at: None, figures: None, heaps: 0 });

/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none,
/// or no host is made yet (the frame line's telemetry asks too, and must
/// not make one).
fn look() -> (Option<Figures>, u64) {
    // Before the look is kept: a later caller with a host gets its own.
    let Some(host) = crate::host::host_if_initialized() else {
        return (None, 0);
    };
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return (l.figures, l.heaps);
    }
    let asked = ASKED.load(Relaxed);
    l.figures = host.video_memory().map(|[system, used, ..]| Figures {
        budget: if asked == 0 { system } else { system.min(asked) },
        system,
        used,
    });
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    PLACED_SINCE.store(0, Relaxed);
    (l.frame, l.at) = (frame, Some(Instant::now()));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    let (figures, heaps) = (l.figures, l.heaps);
    drop(l);
    crate::texheap::keep_empty(spare_bytes(figures, crate::texheap::empty_bytes()));
    (figures, heaps)
}

/// The most bytes of empty heaps the streamed textures' pools keep
/// together, however much room the card has.
pub(crate) const SPARE_MOST: u64 = 1 << 30;
/// The bytes of empty heaps the pools keep together however tight the card
/// is: the two heaps emptied last.
pub(crate) const SPARE_LEAST: u64 = 2 * crate::texheap::BLOCK;

/// How many bytes of empty heaps the streamed textures' pools keep
/// together, by the card's room: half of what the use other than the
/// `kept` empty heaps leaves under the target, between [`SPARE_LEAST`] and
/// [`SPARE_MOST`]; with no figures, [`SPARE_LEAST`]. The kept heaps are
/// left out of the use so that keeping them does not shrink their own
/// allowance, and held to half the room they leave the other half to the
/// textures to come. Said to the allocator at each look (`crate::texheap`
/// `keep_empty`), the one place the layer reads the use against the target
/// once a frame.
pub(crate) fn spare_bytes(figures: Option<Figures>, kept: u64) -> u64 {
    let room = figures.map_or(0, |f| {
        f.target().saturating_sub(f.used.saturating_sub(kept))
    });
    // Two heaps of the pools' size at least (128 MiB heaps: `crate::texheap::block`).
    (room / 2).clamp(SPARE_LEAST.max(2 * crate::texheap::block()), SPARE_MOST)
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().0
}

/// The texture detail the player asked for (`larp_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/larp` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes: the bands are four, and the
/// coarsest stays.
const MOST_TEXTURE_DROP: u32 = 2;

/// The levels below the title's choice; read at every band the title
/// chooses.
pub fn texture_drop() -> u32 {
    TEXTURE_DROP.load(Relaxed) as u32
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        larp_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target. With no figures, they may.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let (Some(f), at_look) = look() else { return true };
    let grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(at_look));
    f.used + grown + bytes <= f.target()
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under four fifths of the budget. Copies are made as the world loads,
/// before its textures and targets are on the card: the fifth is theirs.
/// With no figures, it may. What was allowed since the frame's look is
/// counted with the use: a load makes many copies between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    placed(&f, bytes, f.place_limit())
}

/// Whether an upload arena of `bytes` may be made in the card's memory
/// (`crate::staging`'s `bar`): with it the use stays at or under the target.
/// An arena is the copies' source of every frame, 16 of 16 MiB at most, and
/// out of the PC's memory each of those copies crosses the bus: it is not
/// held to [`may_place`]'s four fifths, where a player's card stood for
/// 92 % of an evening. `LARP_ARENA_TO_TARGET=0`: as [`may_place`]; so too
/// without the arenas' reserve (`LARP_ARENA_RESERVE=0`), which has them made
/// ahead: made by the thread that needs one, each was seen to stop it for 5
/// to 46 ms in play.
pub(crate) fn may_upload(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    let to_target = crate::perf_flags::arena_reserve() && crate::perf_flags::arena_to_target();
    placed(&f, bytes, f.upload_limit(to_target))
}

/// Whether [`may_upload`] leaves room for `bytes` and does not count them: is there room to make
/// arenas ahead, or to keep idle ones.
pub(crate) fn room_to_upload(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    let to_target = crate::perf_flags::arena_reserve() && crate::perf_flags::arena_to_target();
    fits(f.used, PLACED_SINCE.load(Relaxed), bytes, f.upload_limit(to_target))
}

/// Whether `bytes` fit under `limit` with the use and what was allowed since the look; counted if so.
fn placed(f: &Figures, bytes: u64, limit: u64) -> bool {
    let may = fits(f.used, PLACED_SINCE.load(Relaxed), bytes, limit);
    if may {
        PLACED_SINCE.fetch_add(bytes, Relaxed);
    }
    may
}

fn fits(used: u64, since: u64, bytes: u64, limit: u64) -> bool {
    used.saturating_add(since).saturating_add(bytes) <= limit
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`), as far as is known
/// now: on a card whose budget is under [`SHARE_UNDER`], and from the first
/// placement of the pool whose members need it ([`share_pool_of`]) where
/// `LARP_ALIAS_SHARE=need` asks for that ([`BY_NEED_DEFAULT`]). Sharing
/// saves memory and nothing else, so a card with room keeps a host copy of
/// its own for each resource. `LARP_ALIAS_SHARE=1` or `0` (also
/// `true`/`on`/`yes` or `false`/`off`/`no`) says it for the run, whatever
/// the card.
pub(crate) fn share_pool() -> bool {
    share_pool_why().is_some()
}

/// As [`share_pool`], with the reason.
pub(crate) fn share_pool_why() -> Option<&'static str> {
    by_card().or_else(|| BY_NEED.get().copied())
}

/// Why the pool shares by the card alone (the switch, or the budget against
/// [`SHARE_UNDER`]), if it does.
fn by_card() -> Option<&'static str> {
    if let Some(share) = share_asked() {
        return share.then_some("LARP_ALIAS_SHARE");
    }
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let share = match BY_BUDGET.get() {
        Some(&share) => share,
        None => {
            let f = figures()?;
            *BY_BUDGET.get_or_init(|| {
                let share = f.budget < SHARE_UNDER;
                tracing::info!(
                    "alias pool: host memory sharing {} (card budget {} MB, threshold {} MB){}; \
                     LARP_ALIAS_SHARE=1 or 0 sets it, =need shares where the pool would take over {SHARE_OVER}% of the budget",
                    if share { "on" } else { "off" },
                    f.budget >> 20,
                    SHARE_UNDER >> 20,
                    // Whether a pool of any size would share here by its
                    // need: the line of its layout then says the opposite.
                    if !share && shares_by_need(may_share_by_need(), f.budget, u64::MAX).is_some() {
                        format!("; a pool whose members would take over {SHARE_OVER}% of that budget still shares")
                    } else {
                        String::new()
                    }
                );
                share
            })
        }
    };
    share.then_some("the card's budget is under 10 GB")
}

/// What `LARP_ALIAS_SHARE` says, if anything.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShareAsked {
    /// `1`: shared, whatever the card.
    On,
    /// `0`: not shared, whatever the card.
    Off,
    /// `need`: the card's rules, and sharing by need ([`shares_by_need`]).
    Need,
}

/// What `LARP_ALIAS_SHARE` says, read once.
fn alias_share_asked() -> Option<ShareAsked> {
    static ASKED: std::sync::LazyLock<Option<ShareAsked>> =
        std::sync::LazyLock::new(|| parse_alias_share(std::env::var_os("LARP_ALIAS_SHARE").as_deref()));
    *ASKED
}

/// What `LARP_ALIAS_SHARE` forces, if anything (`1` or `0`).
fn share_asked() -> Option<bool> {
    parse_forced(alias_share_asked())
}

/// Whether the pool may share by its need ([`may_share_by_need`]):
/// `LARP_ALIAS_SHARE=need`, else [`BY_NEED_DEFAULT`].
fn by_need_asked() -> bool {
    alias_share_asked().map_or(BY_NEED_DEFAULT, |asked| asked == ShareAsked::Need)
}

/// Sharing by need ([`shares_by_need`]) when `LARP_ALIAS_SHARE` is unset:
/// off. Zeros for the discarded members (`crate::barriers`) make what a
/// member takes with discard safe, but a member taken out of the undefined
/// layout without it (about a tenth of the takes in a 10 GB run, 12-16)
/// keeps what the members sharing its memory wrote. SHADDER saw that as
/// coloured outlines along water edges until it bounded each pair's
/// overlap to their common console bytes and kept the shoreline targets
/// apart; `crate::poolheap` does both now (`LARP_ALIAS_OVERLAP_LIMIT`),
/// but no night shoreline has been looked at with it on this card. So a
/// 12 GB card keeps its pool whole unless it asks.
const BY_NEED_DEFAULT: bool = false;

/// Parses `LARP_ALIAS_SHARE` using the shared switch words (case-insensitive,
/// surrounding whitespace ignored), and `need`. Blank or unrecognised values
/// return `None` so the card's rules apply.
fn parse_alias_share(value: Option<&std::ffi::OsStr>) -> Option<ShareAsked> {
    match larp_core::switch::word_in(
        "LARP_ALIAS_SHARE",
        value,
        &["1", "true", "on", "yes", "0", "false", "off", "no", "need"],
    ) {
        Some("1" | "true" | "on" | "yes") => Some(ShareAsked::On),
        Some("0" | "false" | "off" | "no") => Some(ShareAsked::Off),
        Some("need") => Some(ShareAsked::Need),
        _ => None,
    }
}

/// What a reading of `LARP_ALIAS_SHARE` forces: `1` or `0`, not `need`.
fn parse_forced(asked: Option<ShareAsked>) -> Option<bool> {
    match asked {
        Some(ShareAsked::On) => Some(true),
        Some(ShareAsked::Off) => Some(false),
        Some(ShareAsked::Need) | None => None,
    }
}

/// [`parse_alias_share`] as what it forces ([`parse_forced`]).
#[cfg(test)]
fn parse_alias_share_override(value: Option<&std::ffi::OsStr>) -> Option<bool> {
    parse_forced(parse_alias_share(value))
}

/// Whether [`share_pool`] may still become true by what a placement of the
/// pool needs ([`share_pool_of`]): only there is a placement's need worked
/// out before its members get memory of their own. A discrete NVIDIA card's
/// on Windows' own driver: no other was measured sharing above
/// [`SHARE_UNDER`]. Not before there are figures to go by.
pub(crate) fn may_share_by_need() -> bool {
    // Asked for every member placed while the pool does not share; the
    // card is the same one for the run.
    static NVIDIA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    share_asked().is_none()
        && by_need_asked()
        && figures().is_some()
        && !crate::host::on_wine()
        && crate::host::host().is_some_and(|h| *NVIDIA.get_or_init(|| h.is_discrete_nvidia()))
}

/// Whether the members of a placement of the pool share memory, whose host
/// copies come to `own` bytes with memory of their own each: the reason, if
/// they do. Asked once for a placement, before any host copy of it is made.
/// Once one shares, every later one does. `budget`: the card's
/// ([`figures`]), as the caller read it for the line it logs, so the line
/// and the decision go by one figure.
pub(crate) fn share_pool_of(own: u64, budget: Option<u64>) -> Option<&'static str> {
    share_pool_why().or_else(|| {
        let why = shares_by_need(may_share_by_need(), budget?, own)?;
        Some(*BY_NEED.get_or_init(|| why))
    })
}

/// Set by the first placement of the pool that shares by its need
/// ([`share_pool_of`]).
static BY_NEED: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// [`share_pool_of`]'s rule past the card's own: why a pool shares whose
/// members come to `own` bytes with memory of their own each, on a card with
/// `budget`. `by_need`: the card is one whose pool shares by what it needs
/// ([`may_share_by_need`]). Only under [`SHARE_BY_NEED_UNDER`]: a card above
/// it has room for the pool.
fn shares_by_need(by_need: bool, budget: u64, own: u64) -> Option<&'static str> {
    (by_need && budget < SHARE_BY_NEED_UNDER && own > budget * SHARE_OVER / 100)
        .then_some("memory of their own each would take too much of the card's budget")
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]): as a Series S, with a host copy each, the layer held
/// 9.4 to 9.7 GB on the card. (The system's budget is under the card's
/// size: a card of 10 GB has about 9.)
const SHARE_UNDER: u64 = 10 << 30;

/// The percentage of the budget past which the members of the alias pool
/// share memory on a larger card ([`shares_by_need`]). What they come to
/// follows the sizes the title renders at: as a Series X about half of a
/// 12 GB card's budget at native 4K and three tenths of it at 1440p, where a
/// session without sharing went over the budget; an estimated 1.8 GB as a
/// Series S at 1080p. The line of the pool's layout (`crate::poolheap`)
/// says the figure for a run. At 1440p with DLSS the pool still takes
/// 2774 MiB of an 11229 MiB budget, just below a quarter. A fifth includes
/// that pool but leaves the smaller Series S pool alone.
const SHARE_OVER: u64 = 20;

/// The budget from which the alias pool no longer shares by what it needs
/// ([`shares_by_need`]). A budget is under its card's size, so a card of
/// 16 GB is under this line and one of 20 GB or more is not. Sharing by need
/// was measured at budgets of 11 to 12 GB. On a card of 24 GB the pool at
/// native 4K as a Series X comes to about a quarter of the budget.
/// By [`SHARE_OVER`] alone it would share on a card with room to spare.
const SHARE_BY_NEED_UNDER: u64 = 16 << 30;

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
/// Heaps of the host textures emptied of kept textures to give memory back
/// (`crate::mips` `give_back`), their bytes, and looks that found none.
pub(crate) const HEAPS_GIVEN: usize = 9;
pub(crate) const HEAPS_GIVEN_BYTES: usize = 10;
pub(crate) const GIVE_NONE: usize = 11;
/// The heaps' compaction (`crate::mips`, LarpCity PR #5691): shown
/// textures moved into fuller heaps and their bytes, kept textures dropped
/// from sparse heaps, moves refused for want of room.
pub(crate) const COMPACT_MOVED: usize = 12;
pub(crate) const COMPACT_MOVED_BYTES: usize = 13;
pub(crate) const COMPACT_DROPPED: usize = 14;
pub(crate) const COMPACT_REFUSED: usize = 15;
const COUNTS: usize = 16;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    let heaps = crate::texheap::blocks().zip(crate::texheap::empty_since_line()).map_or(
        String::new(),
        |([blocks, pooled, all, mip, spare], [most, ceiling, oldest])| {
            format!(
                "; the streamed textures' heaps: {blocks} of {} MB ({mip} of them of mip textures alone), {spare} of them empty and kept (the oldest for {} s; \
                 at most {} MB of empty heaps at a look since the last line, under a ceiling of {} MB now), {} MB in \
                 heaps of one texture",
                mb(crate::texheap::block()),
                oldest / 1000,
                mb(most),
                mb(ceiling),
                mb(all.saturating_sub(pooled))
            )
        },
    );
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} heaps emptied of kept textures and given back ({} MB; {} looks found none), {} \
         textures moved out of sparse heaps ({} MB; {} kept ones dropped there, {} moves refused), {} \
         textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB",
        mb(f.target()),
        mb(f.budget),
        if f.budget < f.system { " (--card-budget)" } else { "" },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[HEAPS_GIVEN],
        mb(c[HEAPS_GIVEN_BYTES]),
        c[GIVE_NONE],
        c[COMPACT_MOVED],
        mb(c[COMPACT_MOVED_BYTES]),
        c[COMPACT_DROPPED],
        c[COMPACT_REFUSED],
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}

#[cfg(test)]
mod tests {
    use super::{Figures, SPARE_LEAST, SPARE_MOST, fits, spare_bytes};

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    fn figures(budget: u64, used: u64) -> Option<Figures> {
        Some(Figures {
            budget,
            system: budget,
            used,
        })
    }

    /// An upload arena is made on the card up to the target, a copy up to four fifths; the old way
    /// holds both to four fifths. The figures are a player's: 13.3 of 15.0 GB in use.
    #[test]
    fn an_arena_goes_up_to_the_target_and_a_copy_does_not() {
        let arena = 16 * MB;
        let f = figures(15_000 * MB, 13_350 * MB).unwrap();
        assert!(!fits(f.used, 0, arena, f.place_limit()), "a copy: 89 % is over four fifths");
        assert!(fits(f.used, 0, arena, f.upload_limit(true)));
        assert!(!fits(f.used, 0, arena, f.upload_limit(false)), "the old way");
        // Up to the target and not past it, what was allowed since the look included.
        let limit = f.upload_limit(true);
        assert_eq!(limit, f.budget - f.budget / 16);
        assert!(fits(limit - arena, 0, arena, limit));
        assert!(!fits(limit - arena, 1, arena, limit));
        assert!(!fits(u64::MAX, u64::MAX, arena, limit), "no wrap");
        // A card with room: both.
        let f = figures(15_000 * MB, 8_000 * MB).unwrap();
        assert!(fits(f.used, 0, arena, f.place_limit()) && fits(f.used, 0, arena, f.upload_limit(true)));
    }

    fn target(budget: u64) -> u64 {
        figures(budget, 0).unwrap().target()
    }

    #[test]
    fn the_ceiling_is_half_the_room_on_cards_of_4_8_and_16_gib() {
        assert_eq!(target(4 * GB), 4 * GB - 256 * MB);
        assert_eq!(spare_bytes(figures(4 * GB, 3 * GB), 0), 384 * MB);
        assert_eq!(target(8 * GB), 7 * GB + 512 * MB);
        assert_eq!(spare_bytes(figures(8 * GB, 6 * GB), 0), 768 * MB);
        assert_eq!(target(16 * GB), 15 * GB);
        assert_eq!(spare_bytes(figures(16 * GB, 14 * GB), 0), 512 * MB);
    }

    #[test]
    fn the_ceiling_never_passes_its_most_in_bytes() {
        assert_eq!(spare_bytes(figures(16 * GB, 8 * GB), 0), SPARE_MOST);
        assert_eq!(spare_bytes(figures(16 * GB, 0), 0), SPARE_MOST);
    }

    #[test]
    fn the_ceiling_drops_to_its_least_at_the_target_and_past_it() {
        for budget in [4 * GB, 8 * GB, 16 * GB] {
            for used in [target(budget), target(budget) + 1, budget, 2 * budget] {
                assert_eq!(
                    spare_bytes(figures(budget, used), 0),
                    SPARE_LEAST,
                    "{} GiB card, {} MB in use",
                    budget / GB,
                    used / MB
                );
            }
        }
    }

    #[test]
    fn a_series_x_pool_at_1440p_with_dlss_shares_above_one_fifth_of_the_budget() {
        use super::shares_by_need;
        let mib = |n: u64| n << 20;
        // 639 members on a 12 GB RTX 4070 SUPER, 1968x1104 upscaled to 2560x1440.
        assert!(shares_by_need(true, mib(11229), mib(2774)).is_some());
        assert!(shares_by_need(true, mib(12000), mib(2400)).is_none());
        assert!(shares_by_need(true, mib(12000), mib(2400) + 1).is_some());
        assert!(shares_by_need(true, mib(15200), mib(2774)).is_none());
        assert!(shares_by_need(false, mib(11229), mib(2774)).is_none());
    }

    #[test]
    fn a_larger_card_shares_its_pool_only_where_the_pool_takes_much_of_it() {
        use super::shares_by_need;
        let mb = |n: u64| n << 20;
        // A 12 GB NVIDIA card on Windows: at native 4K and at 1440p as a
        // Series X, whatever the budget at the first placement, and at
        // 1080p as a Series S.
        assert!(shares_by_need(true, mb(11323), mb(5500)).is_some());
        assert!(shares_by_need(true, mb(11323), mb(3400)).is_some());
        assert!(shares_by_need(true, mb(12200), mb(3400)).is_some());
        assert!(shares_by_need(true, mb(11323), mb(1800)).is_none());
        // One of 24 GB has room for the pool at native 4K, on either side of
        // the quarter of its budget that pool comes to.
        assert!(shares_by_need(true, mb(23400), mb(5855)).is_none());
        assert!(shares_by_need(true, mb(23500), mb(5855)).is_none());
        // A card of 16 GB is under the line the rule stops at; from that
        // line on, no pool shares by its need.
        assert!(shares_by_need(true, mb(15200), mb(5855)).is_some());
        assert!(shares_by_need(true, mb(16383), mb(5855)).is_some());
        assert!(shares_by_need(true, mb(16384), mb(5855)).is_none());
        assert!(shares_by_need(true, mb(16384), u64::MAX).is_none());
        // Another vendor's card, or Wine: as before, by the budget alone.
        assert!(shares_by_need(false, mb(11323), mb(5500)).is_none());
        assert!(shares_by_need(false, mb(15500), mb(15000)).is_none());
    }

    #[test]
    fn the_alias_share_switch_takes_the_switch_words() {
        use super::parse_alias_share_override as parse;
        use std::ffi::OsStr;
        for on in ["1", "on", "TRUE", " yes "] {
            assert_eq!(parse(Some(OsStr::new(on))), Some(true), "{on}");
        }
        for off in ["0", "off", "False", "no "] {
            assert_eq!(parse(Some(OsStr::new(off))), Some(false), "{off}");
        }
        assert_eq!(parse(None), None);
        assert_eq!(parse(Some(OsStr::new(""))), None);
        // `need` forces nothing: the card's rules, with sharing by need.
        assert_eq!(parse(Some(OsStr::new("need"))), None);
        assert_eq!(super::parse_alias_share(Some(OsStr::new(" Need "))), Some(super::ShareAsked::Need));
        assert_eq!(super::parse_alias_share(None), None);
        // Unset, a pool does not share by its need.
        assert!(!super::BY_NEED_DEFAULT);
    }

    #[test]
    fn the_ceiling_is_its_least_with_no_figures() {
        assert_eq!(spare_bytes(None, 0), SPARE_LEAST);
        assert_eq!(spare_bytes(None, 4 * GB), SPARE_LEAST);
    }

    /// Over every use from none to the budget, on cards of 4, 8 and 16 GiB,
    /// the ceiling stays in bytes between its least and its most and never
    /// passes half the room above its least.
    #[test]
    fn the_ceiling_is_bounded_in_bytes_for_every_use() {
        for budget in [4 * GB, 8 * GB, 16 * GB] {
            for used in (0..=budget).step_by(32 << 20) {
                let most = spare_bytes(figures(budget, used), 0);
                let half_room = target(budget).saturating_sub(used) / 2;
                assert!(
                    (SPARE_LEAST..=SPARE_MOST).contains(&most)
                        && most <= half_room.max(SPARE_LEAST),
                    "{} GiB card, {} MB in use: {} MB",
                    budget / GB,
                    used / MB,
                    most / MB
                );
            }
        }
    }

    #[test]
    fn the_heaps_kept_do_not_shrink_their_own_ceiling() {
        let without = spare_bytes(figures(8 * GB, 6 * GB), 0);
        assert_eq!(
            spare_bytes(figures(8 * GB, 6 * GB + without), without),
            without
        );
    }

    /// With the heaps kept at the ceiling, the use stays under the target
    /// wherever half the room is more than the least.
    #[test]
    fn heaps_kept_at_the_ceiling_leave_the_use_under_the_target() {
        for budget in [4 * GB, 8 * GB, 16 * GB] {
            for other in (0..=target(budget)).step_by(32 << 20) {
                let kept = spare_bytes(figures(budget, other), 0);
                if (target(budget) - other) / 2 >= SPARE_LEAST {
                    assert!(
                        other + kept <= target(budget),
                        "{} GiB card, {} MB in use besides the heaps",
                        budget / GB,
                        other / MB
                    );
                }
            }
        }
    }
}
