//! Rows of the layer's own in the title's settings menu (`LARP_TITLE_MENU=ours`):
//! `F10`'s rows on the title's pages, as objects of our own memory.
//!
//! The title keeps its rows in a pool of a fixed size which its own graphics
//! page nearly fills: asked for ours on top, its row factory found the pool
//! empty and the title stopped itself (seen in a test run). So a row
//! of ours is a block of [`STORE`], a byte copy of a number row the title has
//! just made for the same page, and then made ours. Read in the title's code
//! (the supported build), and what each point asks of us:
//!
//! - A row holds no pointer to itself, is in no list but its heading's array,
//!   and the factory counts nothing on what it is bound to: a byte copy is a
//!   whole row.
//! - A row has FOUR function tables (+0, +8, +0x10, +0x60), and the first
//!   function of each gives the row back to the title's pool by its address,
//!   unchecked. All four of a row of ours are tables of ours whose first
//!   function gives the block back to [`STORE`] and touches nothing else.
//! - The rows of a page are dropped before the next page's are made, a page is
//!   made again and again (also the same one twice in a row), and what draws
//!   the page keeps the addresses of a row's fields: a block given back stays
//!   as it is and stays readable, like a row in the title's pool.
//! - "Restore default" (one row, or all of the page) writes the member's
//!   default to the address in +0x50. In a copy that would be the member of
//!   the row it was copied from; ours point into [`SHADOW`], a copy of the
//!   menu's block that nobody reads, and the hook on the restore
//!   ([`restoring`]) puts OUR setting back to its default.
//! - The title's show functions compare the field they are given with the
//!   value, and only where the two differ write it and tell what draws it. So
//!   a row's shown fields are written when it is made ([`own_fill`]) and from
//!   then on by those functions alone ([`own_show`]): a field we had written
//!   before would never reach the screen.
//! - Leaving asks "Save settings?" once for the page (seen in a test run): "Yes"
//!   gives the title's copy to the game (0x1423a5a50), "No" puts the copy back
//!   to what it was at the entry and gives that (0x1423a7180). A row of ours has
//!   acted at once, like F10's; at "No" it goes back as well ([`refused`]).
//!   With rows of ours alone changed the title does not ask (seen in a test run):
//!   such a change stands, as in F10, and the help of a next-start row says so.
//! - The screen's end saves by comparing the menu's copy of the block with the
//!   settings manager's: a row of ours writes neither, so it causes no save
//!   and hinders none. The one exception is a setting of ours that IS a field
//!   of the title's block (the frame-rate cap): it goes the way `F10`'s change
//!   of it goes, and into the menu's copy as well, whose old value the title
//!   would else bring back when the screen is left ([`chosen`]).
//!
//! The settings themselves are `F10`'s: the same row, the same choices, the
//! same code on a change ([`crate::settings::row_view`], `row_set`), read
//! again each time the title draws a row, so there is one value and no copy.

use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use larp_game::settings::BLOCK_SIZE;

use super::{
    CAMERA_PAGE, CONTROLLER_PAGE, GRAPHICS_PAGE, GROUP_ITEMS, GROUP_ROOM, GROUP_ROWS, ITEM_ABOUT, ITEM_BOUND, ITEM_CHANGE, ITEM_CONTROL, ITEM_LABEL,
    ITEM_MAX, ITEM_NOTES, ITEM_ORDER, ITEM_STATE, LIST_CONTROL, LIST_LAST, LIST_LEAST, LIST_PLACE, MENU_COPY, NAME_CAN_BE_ON, NAME_IS_ON, NAME_VALUE,
    NUMBER_CHANGE_TABLE, NUMBER_TABLE, SWITCH_VALUE, UI_PAGE, each_row, joaat, ptr_ok, u32_at, u64_at,
};
use crate::settings::RowView;

/// A row's size (the pool's own word for it, at +8 of the pool, is compared
/// before a row is made).
pub(super) const ROW_BYTES: usize = 0x90;
/// The functions of a row's four tables: +0, +8, +0x10, +0x60.
const ROW_FUNCTIONS: usize = 10;
const TEXT_FUNCTIONS: usize = 5;
const NOTE_FUNCTIONS: usize = 6;
/// The title's tables at +8 and +0x10 of every value row, and the drops in
/// their first places (compared at the install).
pub(super) const TEXT_TABLE: usize = 0x61c_5df0;
pub(super) const TEXT_DROP: (usize, usize) = (0, 0x239_f0a0);
pub(super) const NOTE_TABLE: usize = 0x61c_5e20;
pub(super) const NOTE_DROP: (usize, usize) = (0, 0x239_efd0);
/// Where a row's second and third table and its change interface are.
const ITEM_TEXTS: u64 = 8;
const ITEM_NOTED: u64 = 0x10;
/// The third word of what a row is bound to: its value's address in the
/// menu's copy of the block.
const ITEM_VALUE_AT: u64 = ITEM_BOUND + 0x10;
/// The word list's hash of a row, the row its control names, and the value's step.
const ITEM_WORDS: u64 = 0x58;
const ITEM_OTHER: u64 = 0x5c;
const LIST_STEP: u64 = 0x74;
/// Two flags every row shows, and their names: it can be changed, and it is
/// not at its default (the title's menu offers "Restore default" by it).
const ITEM_FREE: u64 = 0x39;
const NAME_FREE: u32 = 0x769b_5cd3;
const ITEM_MODIFIED: u64 = 0x3a;
const NAME_MODIFIED: u32 = 0x654f_7df1;

/// F10's rows in the title's menu, in the order of the list.
/// On the graphics page a heading of ours above the title's
/// (the greater order first) with what is changed most at its top, and one
/// below them for what the next start takes; on the title's UI, Camera and
/// Controller pages a heading of ours below the title's. Each: the
/// heading's name, its text (or the text's key), its order, the settings' keys in the order
/// shown, and the page. A key F10 has no row of in this build is passed over.
/// (`graphics_preset` is F10's alone: its two values are things it does, and
/// going past one in the title's list would do it.)
const OWN: [(&str, &str, u32, &[&str], u32); 5] = [
    (
        "larp_heading_frames",
        "title_menu.heading.frames",
        1000,
        &[
            "frame_generation",
            "upscaler",
            "upscaler_mode",
            "frame_rate",
            "ray_reconstruction",
            "upscaler_sharpening",
            "reflex",
            "sun_shadow_rays",
            "fuller_reflections",
            "texture_detail",
            "exposure",
            "frame_generator",
            "fg_backend",
        ],
        GRAPHICS_PAGE,
    ),
    (
        FITTED,
        "title_menu.heading.window",
        0,
        &["display_mode", "resolution", "stretch", "supersampling", "stream_budget", "card_budget", "nvapi_cvv", "shader_compile_speed"],
        GRAPHICS_PAGE,
    ),
    (
        "larp_heading_ui",
        "Off Record",
        0,
        &[
            "hud_placement",
            "hud_scale",
            "advisor",
            "panel_shown",
            "perf_overlay",
            "panel_corner",
            "panel_scale",
            "panel_opacity",
            "panel_color",
            "panel_gpu_temp",
            "panel_small_detail",
        ],
        UI_PAGE,
    ),
    ("larp_heading_camera", "Off Record", 0, &["first_person", "vehicle_auto_center"], CAMERA_PAGE),
    (
        "larp_heading_controller",
        "Off Record",
        0,
        &[
            "controls",
            "prompts",
            "sensitivity",
            "invert_y",
            "wheel_invert",
            "lt_strength",
            "rt_strength",
            "strength_step",
            "ds_triggers",
            "ds_trigger_strength",
            "ds_lightbar",
            "ds_haptics",
            "haptics_gain",
            "vibration_strength",
            "trigger_vibration_strength",
            "vibration_game",
            "vibration_braking",
            "vibration_traction",
            "vibration_shifts",
            "vibration_damage",
            "vibration_crashes",
            "vibration_landings",
        ],
        CONTROLLER_PAGE,
    ),
];

/// The heading whose rows are fitted to the PC ([`restoring`]).
const FITTED: &str = "larp_heading_window";

fn is_fitted(key: &str) -> bool {
    OWN.iter().any(|o| o.0 == FITTED && o.3.contains(&key))
}

/// The title's functions a row of ours needs, where its menu keeps things,
/// and F10's rows: one set for the run (a test here gives its own, of a
/// made-up menu that behaves like the title's).
pub(super) struct Title {
    /// `group_of(menu, &[hash, order]) -> group`, found or made.
    pub(super) group_of: unsafe extern "system" fn(u64, *const [u32; 2]) -> u64,
    /// `grow(group, rows)`: room for so many rows' pointers, the title's own memory.
    pub(super) grow: unsafe extern "system" fn(u64, u32),
    pub(super) show_number: unsafe extern "system" fn(u64, i32, u64, u32),
    pub(super) show_flag: unsafe extern "system" fn(u64, u8, u64, u32),
    /// `row_wrote(address)`: a row's own word that its value was changed; the
    /// menu then has the focused row shown again.
    pub(super) row_wrote: unsafe extern "system" fn(u64),
    /// The image's address (its tables are at their places from it).
    pub(super) base: usize,
    /// Where the pointer to the pool of rows is.
    pub(super) pool: u64,
    pub(super) view: fn(&str) -> Option<RowView>,
    pub(super) set: fn(&str, usize) -> bool,
    /// The setting's value into the menu's copy of the block, where it is a field of it.
    pub(super) into_copy: unsafe fn(&str, *mut u8),
}

static TITLE: OnceLock<Title> = OnceLock::new();

fn title() -> Option<&'static Title> {
    TITLE.get()
}

/// The rows' four tables: the title's of its number row, with ours in the places we answer.
struct Tables {
    row: [AtomicUsize; ROW_FUNCTIONS],
    texts: [AtomicUsize; TEXT_FUNCTIONS],
    notes: [AtomicUsize; NOTE_FUNCTIONS],
    change: [AtomicUsize; 2],
}

static TABLES: Tables = Tables {
    row: [const { AtomicUsize::new(0) }; ROW_FUNCTIONS],
    texts: [const { AtomicUsize::new(0) }; TEXT_FUNCTIONS],
    notes: [const { AtomicUsize::new(0) }; NOTE_FUNCTIONS],
    change: [const { AtomicUsize::new(0) }; 2],
};

/// How many rows of ours can be on a page at once (its rows are dropped
/// before the next page's are made): the controller page has the most, 22.
const ROOM: usize = 48;

#[repr(C, align(16))]
struct Block(UnsafeCell<[u8; ROW_BYTES]>);

/// Our rows' memory: never given back to the system, a block free or taken.
struct Store {
    blocks: [Block; ROOM],
    taken: [AtomicBool; ROOM],
}

// SAFETY: a block is written by whoever took it (`taken`), on the thread the
// title makes and draws its menu on; nothing keeps a reference into one.
unsafe impl Sync for Store {}

static STORE: Store = Store { blocks: [const { Block(UnsafeCell::new([0; ROW_BYTES])) }; ROOM], taken: [const { AtomicBool::new(false) }; ROOM] };

impl Store {
    /// The place of the block that begins at `item`; `None` for any other address.
    fn place(&self, item: u64) -> Option<usize> {
        let from = item.checked_sub(self.blocks.as_ptr() as u64)? as usize;
        (from.is_multiple_of(ROW_BYTES) && from / ROW_BYTES < ROOM).then_some(from / ROW_BYTES)
    }

    /// A free block, now taken; `None` when all are.
    fn take(&self) -> Option<u64> {
        let at = self.taken.iter().position(|t| t.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_ok())?;
        Some(self.blocks[at].0.get() as u64)
    }

    /// Whether `item` is a row of ours that stands on a page.
    fn holds(&self, item: u64) -> bool {
        self.place(item).is_some_and(|at| self.taken[at].load(Ordering::Acquire))
    }

    /// The block is free again (its bytes stay as they are); false for one that was not taken.
    fn give_back(&self, item: u64) -> bool {
        let was = self.place(item).is_some_and(|at| self.taken[at].swap(false, Ordering::AcqRel));
        // No row of ours stands any more: the menu whose copy we knew may be gone.
        if self.taken.iter().all(|t| !t.load(Ordering::Acquire)) {
            COPY.store(0, Ordering::Relaxed);
        }
        was
    }
}

/// A copy of the menu's block, into which our rows' third bound word points:
/// what the title writes there ("Restore default") is read by nobody.
#[repr(C, align(16))]
struct Shadow(UnsafeCell<[u8; BLOCK_SIZE]>);
// SAFETY: plain bytes, written on the menu's thread; no reference is kept.
unsafe impl Sync for Shadow {}
static SHADOW: Shadow = Shadow(UnsafeCell::new([0; BLOCK_SIZE]));

/// The menu's copy of the block the rows on the page belong to.
static COPY: AtomicU64 = AtomicU64::new(0);

/// What the rows of ours changed on this visit of the settings had when it
/// began, and what a row of ours gave them last: the title's "No" at its
/// question "Save settings?" puts every row of the page back ([`refused`]).
static VISIT: Mutex<Vec<(&'static str, usize, usize)>> = Mutex::new(Vec::new());

fn visit() -> std::sync::MutexGuard<'static, Vec<(&'static str, usize, usize)>> {
    VISIT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The settings screen is entered: what was changed on an earlier visit stands.
pub(super) fn entered() {
    visit().clear();
}

/// The player does not save (the title is about to put its copy of the block
/// back to what it was when the screen was entered, and to give it to the
/// game): each row of ours changed on this visit goes back too, unless F10 has
/// changed it since.
pub(super) fn refused() {
    let Some(title) = title() else { return };
    let changed = std::mem::take(&mut *visit());
    for (key, had, gave) in changed {
        let _ = std::panic::catch_unwind(|| {
            if had != gave && (title.view)(key).is_some_and(|v| v.at == gave) {
                let done = (title.set)(key, had);
                tracing::info!(key, done, "title menu: not saved, a row of ours goes back to what it was");
            }
        });
    }
}

/// F10's row of `key` takes its choice `to`, and the menu's copy of the block
/// the value, on the menu's thread while its screen is open. What it `had` is
/// kept for a "No".
unsafe fn chosen(title: &Title, key: &'static str, had: usize, to: usize) -> bool {
    let done = (title.set)(key, to);
    if done {
        let mut visit = visit();
        match visit.iter_mut().find(|v| v.0 == key) {
            // (Changed in F10 between two changes here: that is what a "No" goes back to.)
            Some(v) if v.2 != had => *v = (key, had, to),
            Some(v) => v.2 = to,
            None => visit.push((key, had, to)),
        }
    }
    let copy = COPY.load(Ordering::Relaxed);
    if done && copy != 0 {
        // SAFETY: the copy of the menu whose page a row of ours stands on (the caller).
        unsafe { (title.into_copy)(key, copy as *mut u8) };
    }
    done
}

/// Whether an address the title says it wrote is a row of ours' (and so no field of its block).
pub(super) fn is_ours(address: u64) -> bool {
    (SHADOW.0.get() as u64..SHADOW.0.get() as u64 + BLOCK_SIZE as u64).contains(&address)
}

/// The values of a row of ours: a row without a word list has its value
/// itself asked of the text table as the hash of the value's word (in a
/// test run 0x2, 0x100 and 0x200 were asked for the number rows; the lists'
/// words are hashes of names no rule gives from the list's hash). So a row
/// of ours counts its choices from a number of its own: this, the row's
/// place among [`OWN`]'s keys in the third byte, the choice in the fourth.
/// The title shows the place among the values (value less the least) and
/// asks for the value's word, which is then one row's one choice.
const OWN_VALUES: u32 = 0x4c52_0000;

/// The key at this place among [`OWN`]'s keys.
fn own_key_at(place: usize) -> Option<&'static str> {
    OWN.iter().flat_map(|o| o.3.iter().copied()).nth(place)
}

/// The least value of the row of `key` ([`OWN_VALUES`]).
fn own_least(key: &str) -> Option<i32> {
    let place = OWN.iter().flat_map(|o| o.3.iter()).position(|k| *k == key)?;
    Some((OWN_VALUES | (place as u32) << 8) as i32)
}

/// The row's key and the choice a value of ours stands for; `None` for any other number.
fn own_choice(value: u32) -> Option<(&'static str, usize)> {
    if value & 0xffff_0000 != OWN_VALUES {
        return None;
    }
    Some((own_key_at((value >> 8 & 0xff) as usize)?, (value & 0xff) as usize))
}

/// What a hash of ours stands for among [`OWN`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Own {
    Heading(&'static str),
    Label(&'static str),
    About(&'static str),
}

pub(super) fn own_label(key: &str) -> u32 {
    joaat(&format!("larp_row_{key}_label"))
}

fn own_about(key: &str) -> u32 {
    joaat(&format!("larp_row_{key}_about"))
}

/// The hashes of [`OWN`], made once.
pub(super) fn own_of(hash: u32) -> Option<Own> {
    static HASHES: OnceLock<HashMap<u32, Own>> = OnceLock::new();
    HASHES
        .get_or_init(|| {
            let mut all = HashMap::new();
            for (heading, text, _, keys, _) in OWN {
                all.insert(joaat(heading), Own::Heading(text));
                for key in keys {
                    all.insert(own_label(key), Own::Label(key));
                    all.insert(own_about(key), Own::About(key));
                }
            }
            all
        })
        .get(&hash)
        .copied()
}

/// A text kept for the run, once for each different one: the title holds
/// the pointer it is given. (F10's words can change while the game runs, a
/// default's value or the language; each asking has the words of now.)
fn kept(text: String) -> &'static str {
    static KEPT: Mutex<Option<std::collections::HashSet<&'static str>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(Default::default);
    if let Some(&same) = kept.get(text.as_str()) {
        return same;
    }
    let text: &'static str = Box::leak(text.into_boxed_str());
    kept.insert(text);
    text
}

/// The text of a hash of [`OWN`]: a heading's, or a row's name, its help or
/// one of its choices as F10 has them.
pub(super) fn own_text(hash: u32) -> Option<&'static str> {
    let row = |key: &str| Some(as_listed(key, (title()?.view)(key)?));
    match own_of(hash) {
        Some(Own::Heading(text)) => Some(larp_core::i18n::lookup(text).unwrap_or(text)),
        Some(Own::Label(key)) => Some(kept(row(key)?.label)),
        Some(Own::About(key)) => Some(kept(about_of(key, row(key)?))),
        None => {
            let (key, at) = own_choice(hash)?;
            Some(kept(as_the_title_writes(&row(key)?.choices.into_iter().nth(at)?)))
        }
    }
}

/// What the default of the upscaler and of the frame generator is, in F10's words.
const WHICH_DEFAULT: &str = "menu.default.dlss_or_fsr";

/// A choice's word as the title writes its own ("High", "On"): a capital
/// first, and names as their makers write them.
fn as_the_title_writes(word: &str) -> String {
    match word {
        "dlss" => "DLSS".to_owned(),
        "fsr" => "FSR".to_owned(),
        "dittosr" => "DittoSR".to_owned(),
        "mvfg" => "MVFG".to_owned(),
        _ => {
            // (F10's whole sentence would break the row into two lines; the row's help says it.)
            let word = word.replace(larp_core::i18n::text(WHICH_DEFAULT), "DLSS/FSR");
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
        }
    }
}

/// A row's help in the title's menu: a short one in plain words where there
/// is one (F10's own goes into files and switches), else F10's; and what the
/// row itself cannot show: that it is held by the launcher or a start switch,
/// that a change waits for the next start (and that "No" takes it back all the
/// same), that Restore all passes the row over ([`is_fitted`]).
fn about_of(key: &str, row: RowView) -> String {
    let about = larp_core::i18n::lookup(&format!("title_menu.{key}.about")).map_or(row.about, str::to_owned);
    let mut said = vec![about];
    let which = larp_core::i18n::text(WHICH_DEFAULT);
    if row.choices.iter().any(|c| c.contains(which)) {
        said.push(format!("{}: {which}.", as_the_title_writes(larp_core::i18n::text("menu.value.default"))));
    }
    let mut say = |key: &str| {
        let sentence = larp_core::i18n::text(key);
        if !said[0].contains(sentence) {
            said.push(sentence.to_owned());
        }
    };
    if row.fixed {
        say(if row.first_session { "title_menu.held_first" } else { "title_menu.held" });
    }
    if row.next_start {
        say("look.console.next");
    }
    if is_fitted(key) {
        say("title_menu.not_in_restore_all");
    }
    // What "No" means where nothing is seen of the change until the next start.
    if row.next_start && !row.fixed {
        say("title_menu.no_takes_back");
    }
    said.join(" ")
}

/// The key of a row of ours, by its label.
unsafe fn own_key(item: u64) -> Option<&'static str> {
    // SAFETY: a row's label.
    match own_of(unsafe { u32_at(item + ITEM_LABEL) }) {
        Some(Own::Label(key)) => Some(key),
        _ => None,
    }
}

/// What a row of ours shows now, from F10's row of its key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Shows {
    /// The first choice's value ([`OWN_VALUES`]), the chosen one's place and the last one's.
    least: i32,
    at: i32,
    last: i32,
    modified: bool,
    free: bool,
}

/// F10 lists a row's default first. Here one step from it must be a small one,
/// so where F10's next choice is an extreme or a dear one the default stands
/// at its real place: how many choices F10 has, and their places there in this menu's order. A place left out is
/// the choice the default itself is (0.0 beside "Default (0.0 EV)"); where a
/// player chose that by name, the row shows the default.
///
/// Not here: `stream_budget`, whose default is found by the card (a third of a
/// 6 GB card's memory, the console's whole amount on a large one) and so has no
/// one place; F10's order goes to its lowest choice, which is never too much.
const IN_ORDER: &[(&str, usize, &[u8])] = &[
    ("upscaler", 5, &[1, 0, 2, 3, 4]),
    // Performance is the default's.
    ("upscaler_mode", 7, &[1, 2, 3, 4, 0, 6]),
    // On.
    ("reflex", 4, &[1, 0, 3]),
    // Four rays, the most.
    ("sun_shadow_rays", 4, &[1, 2, 0]),
    // 0.0.
    ("exposure", 14, &[1, 2, 3, 4, 5, 6, 0, 8, 9, 10, 11, 12, 13]),
    // What the system gives: any limit is lower.
    ("card_budget", 6, &[1, 2, 3, 4, 5, 0]),
    // 100%.
    ("hud_scale", 6, &[1, 2, 0, 4, 5]),
    ("panel_opacity", 5, &[1, 2, 0, 3, 4]),
    ("sensitivity", 8, &[1, 2, 3, 0, 4, 5, 6, 7]),
    ("strength_step", 6, &[1, 2, 0, 3, 4, 5]),
    ("haptics_gain", 7, &[1, 2, 3, 0, 4, 5, 6]),
];

/// The order of `key`'s choices here, where it is not F10's: only for a row
/// with as many choices as [`IN_ORDER`] is written for.
fn order_of(key: &str, choices: usize) -> Option<&'static [u8]> {
    IN_ORDER.iter().find(|o| o.0 == key && o.1 == choices).map(|o| o.2)
}

/// The place of F10's choice `at` in this menu, and F10's choice at a place.
fn place_of(order: Option<&[u8]>, at: usize) -> usize {
    let Some(order) = order else { return at };
    let place = |at: usize| order.iter().position(|&o| usize::from(o) == at);
    // (A choice left out is the default's.)
    place(at).or_else(|| place(0)).unwrap_or(0)
}
fn choice_at(order: Option<&[u8]>, place: usize) -> usize {
    order.map_or(place, |o| o.get(place).map_or(usize::MAX, |&at| usize::from(at)))
}

/// F10's row as it stands in this menu, its choices in this menu's order.
fn as_listed(key: &str, mut view: RowView) -> RowView {
    if let Some(order) = order_of(key, view.choices.len()) {
        view.choices = order.iter().map(|&at| std::mem::take(&mut view.choices[usize::from(at)])).collect();
        view.at = place_of(Some(order), view.at);
        view.default_at = place_of(Some(order), view.default_at);
    }
    view
}

/// What the row of `key` shows now.
fn shows(key: &str) -> Option<Shows> {
    let view = as_listed(key, (title()?.view)(key)?);
    let last = view.choices.len().saturating_sub(1).min(255);
    Some(Shows {
        least: own_least(key)?,
        at: view.at.min(last) as i32,
        last: last as i32,
        modified: view.at != view.default_at,
        free: !view.fixed,
    })
}

/// A row of ours just made (or read anew by the title), filled from F10's row
/// of its key; not after it is shown (the module's note on the show functions).
unsafe fn own_fill(item: u64) -> Option<()> {
    // SAFETY: a block of ours, written on the title's menu thread.
    unsafe {
        let s = shows(own_key(item)?)?;
        ((item + SWITCH_VALUE) as *mut i32).write_unaligned(s.least + s.at);
        ((item + LIST_LEAST) as *mut i32).write_unaligned(s.least);
        ((item + ITEM_MAX) as *mut i32).write_unaligned(s.least + s.last);
        ((item + LIST_STEP) as *mut i32).write_unaligned(1);
        ((item + LIST_PLACE) as *mut i32).write_unaligned(s.at);
        ((item + LIST_LAST) as *mut i32).write_unaligned(s.last);
        // Shown, and fixed where the environment or the command line holds it.
        ((item + ITEM_STATE) as *mut u8).write(u8::from(!s.free));
        ((item + ITEM_FREE) as *mut u8).write(u8::from(s.free));
        ((item + ITEM_MODIFIED) as *mut u8).write(u8::from(s.modified));
        Some(())
    }
}

/// The four drops: the row at `this` less the table's place in it goes back
/// to [`STORE`] when asked to (`free` not 0), and is answered as the title's
/// own drops answer it. Nothing of the title's is touched: a copied row holds
/// nothing of its own.
unsafe extern "system" fn own_drop<const AT: u64>(this: u64, free: u32) -> u64 {
    let item = this.wrapping_sub(AT);
    if free != 0 && !STORE.give_back(item) {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!("title menu: a row of ours was dropped twice; nothing done");
        }
    }
    item
}

/// A row of ours "reads its value": F10's, now.
unsafe extern "system" fn own_read(item: u64) {
    // SAFETY: the title calls a row's functions with the row.
    let _ = std::panic::catch_unwind(|| unsafe { own_fill(item) });
}

/// A row of ours "is it shown": always, and whether it can be changed (the
/// one field the title's own writes here too).
unsafe extern "system" fn own_shown(item: u64) -> u8 {
    // SAFETY: as above.
    let _ = std::panic::catch_unwind(|| unsafe {
        let s = shows(own_key(item)?)?;
        ((item + ITEM_STATE) as *mut u8).write(u8::from(!s.free));
        Some(())
    });
    1
}

/// A row of ours "show": the two flags every row shows and the list's three
/// numbers, under the names the title's own show functions give them.
unsafe extern "system" fn own_show(item: u64, to: u64) {
    let Some(title) = title() else { return };
    // SAFETY: as above; the title's functions with a row's field and what it is shown to.
    unsafe {
        let Some(s) = std::panic::catch_unwind(|| shows(own_key(item)?)).ok().flatten() else { return };
        (title.show_flag)(item + ITEM_MODIFIED, u8::from(s.modified), to, NAME_MODIFIED);
        (title.show_flag)(item + ITEM_FREE, u8::from(s.free), to, NAME_FREE);
        (title.show_number)(item + SWITCH_VALUE, s.least + s.at, to, NAME_VALUE);
        (title.show_number)(item + LIST_PLACE, s.at, to, NAME_IS_ON);
        (title.show_number)(item + LIST_LAST, s.last, to, NAME_CAN_BE_ON);
    }
}

/// The choice a value the control wrote stands for: ours, counted from the
/// row's least; or the place itself, a small number no value of ours is (the
/// control is shown both, and which of them it writes back is in the title's
/// archives, not in its code). Else no choice of this row.
fn choice_of(value: i32, least: i32, choices: usize) -> Option<usize> {
    let from = if value as u32 & 0xffff_0000 == OWN_VALUES { least } else { 0 };
    let at = usize::try_from(value.checked_sub(from)?).ok()?;
    (at < choices).then_some(at)
}

/// A row of ours "the control changed the value" (`change` is the row's
/// interface at +0x60, the value 8 bytes on): F10's row takes the choice at
/// that place, by the code F10 runs, and the menu is told as the title's own
/// rows tell it: it has the focused row shown again, with the new place, or
/// with F10's old value where the change was refused. A value that is F10's
/// already changes nothing.
unsafe extern "system" fn own_changed(change: u64) {
    let item = change.wrapping_sub(ITEM_CHANGE);
    // (A word for a row whose page is gone changes nothing.)
    let Some(title) = title().filter(|_| STORE.holds(item)) else { return };
    let done = std::panic::catch_unwind(|| {
        // SAFETY: the row this interface belongs to.
        let (key, value) = unsafe { (own_key(item)?, ((item + SWITCH_VALUE) as *const i32).read_unaligned()) };
        let view = (title.view)(key)?;
        let order = order_of(key, view.choices.len());
        let to = choice_of(value, own_least(key)?, order.map_or(view.choices.len(), <[u8]>::len));
        let done = match to {
            Some(to) if to == place_of(order, view.at) => return None,
            // SAFETY: a row of ours on the page of an open settings screen.
            Some(to) => unsafe { chosen(title, key, view.at, choice_at(order, to)) },
            None => false,
        };
        Some((key, value, to, done))
    });
    if let Ok(Some((key, value, to, done))) = done {
        // (Counted with the title's own rows' writes: a test run's walk waits for it.)
        super::WROTE.fetch_add(1, Ordering::Relaxed);
        tracing::info!(key, value = format_args!("{value:#x}"), ?to, done, "title menu: a row of ours was changed in the title's menu");
        // SAFETY: the title's own message, with the address the row is bound to. Last: a
        // message may have the page made again.
        unsafe { (title.row_wrote)(u64_at(item + ITEM_VALUE_AT)) };
    }
}

/// The title is about to put a row's member back to its default (`triple` is
/// what the row is bound to, at +0x40 of it): for a row of ours that stands on
/// the page, OUR setting goes back to its default. True if it was one of ours.
/// `all`: "Restore all", which leaves the rows of [`FITTED`] as they are: they
/// are fitted to this PC (the output size to its monitor, once), and their
/// defaults are the console's.
pub(super) unsafe fn restoring(triple: u64, all: bool) -> bool {
    let item = triple.wrapping_sub(ITEM_BOUND);
    if !STORE.holds(item) {
        return false;
    }
    let Some(title) = title() else { return true };
    let done = std::panic::catch_unwind(|| {
        // SAFETY: a row of ours on the page.
        let key = unsafe { own_key(item)? };
        if all && is_fitted(key) {
            return None;
        }
        let view = (title.view)(key)?;
        // SAFETY: as above, on the page of an open settings screen.
        let done = view.at != view.default_at && unsafe { chosen(title, key, view.at, view.default_at) };
        Some((key, done))
    });
    if let Ok(Some((key, true))) = done {
        tracing::info!(key, "title menu: a row of ours is back at its default (Restore default in the title's menu)");
    }
    true
}

/// How many rows of ours were put on the page, how many keys F10 has no row
/// of here, and how many found no room.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Made {
    pub(super) rows: u32,
    pub(super) passed: u32,
    pub(super) no_room: u32,
}

/// Whether this page gets rows of ours: the graphics page, and with `all` the others.
pub(super) fn has_rows(page: u32, all: bool) -> bool {
    OWN.iter().any(|o| o.4 == page) && (page == GRAPHICS_PAGE || all)
}

/// F10's rows put on the page just made ([`OWN`]), before the title sorts it.
/// `None` where the page is left as the title made it.
///
/// # Safety
/// `menu` is the title's list of the page it has just walked, on the thread that made it.
pub(super) unsafe fn add(menu: u64, page: u32) -> Option<Made> {
    let title = title()?;
    // SAFETY: the menu's live groups and rows; the pool is only read.
    unsafe {
        // Only for the row size the copies are made in; and its room is said once, for whoever
        // makes rows by the title's factory.
        let pool = u64_at(title.pool);
        let size = if ptr_ok(pool) { u32_at(pool + 8) } else { 0 };
        if size as usize != ROW_BYTES {
            warn_once(page, "the title's rows are not of the size expected");
            return None;
        }
        static POOL_SAID: AtomicU32 = AtomicU32::new(0);
        if POOL_SAID.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::info!(page = format_args!("{page:#x}"), room = u32_at(pool + 0xc), in_use = u32_at(pool + 0x10), "title menu: the title's pool of rows");
        }
        // The model: a number row (every page of the title's has one, and for its kind the
        // value was seen asked as the word's hash) bound to a field of the menu's copy.
        let copy = menu.wrapping_sub(MENU_COPY);
        let mut model = None;
        each_row(menu, |item| {
            let at = u64_at(item + ITEM_VALUE_AT).wrapping_sub(copy);
            if u64_at(item) == (title.base + NUMBER_TABLE) as u64
                && u64_at(item + ITEM_CHANGE) == (title.base + NUMBER_CHANGE_TABLE) as u64
                && at < BLOCK_SIZE as u64 - 8
            {
                model = Some((item, at));
            }
            model.is_none()
        });
        let Some((model, field)) = model else {
            warn_once(page, "no row to model ours on");
            return None;
        };
        let shadow = SHADOW.0.get().cast::<u8>();
        COPY.store(copy, Ordering::Relaxed);
        std::ptr::copy_nonoverlapping(copy as *const u8, shadow, BLOCK_SIZE);
        let mut made = Made::default();
        for (heading, _, order, keys, _) in OWN.iter().filter(|o| o.4 == page).copied() {
            // (The heading is made with its first row, so that none stands empty.)
            let mut group = 0;
            for (place, key) in keys.iter().enumerate() {
                if (title.view)(key).is_none_or(|v| v.choices.is_empty() || v.label.trim().is_empty()) {
                    made.passed += 1;
                    continue;
                }
                if group == 0 {
                    group = (title.group_of)(menu, &[joaat(heading), order]);
                }
                let Some(slot) = next_slot(title, group) else {
                    made.no_room += 1;
                    continue;
                };
                let Some(item) = STORE.take() else {
                    made.no_room += 1;
                    continue;
                };
                std::ptr::copy_nonoverlapping(model as *const u8, item as *mut u8, ROW_BYTES);
                (item as *mut u64).write_unaligned(TABLES.row.as_ptr() as u64);
                ((item + ITEM_TEXTS) as *mut u64).write_unaligned(TABLES.texts.as_ptr() as u64);
                ((item + ITEM_NOTED) as *mut u64).write_unaligned(TABLES.notes.as_ptr() as u64);
                ((item + ITEM_CHANGE) as *mut u64).write_unaligned(TABLES.change.as_ptr() as u64);
                ((item + ITEM_VALUE_AT) as *mut u64).write_unaligned(shadow as u64 + field);
                // The greater order first: the list's own order.
                ((item + ITEM_ORDER) as *mut u32).write_unaligned((keys.len() - place) as u32);
                ((item + ITEM_LABEL) as *mut u32).write_unaligned(own_label(key));
                ((item + ITEM_ABOUT) as *mut u32).write_unaligned(own_about(key));
                ((item + ITEM_WORDS) as *mut u32).write_unaligned(0);
                ((item + ITEM_OTHER) as *mut u32).write_unaligned(0);
                // Drawn as a list (one of so many), whatever the row it was modelled on is drawn as.
                ((item + ITEM_CONTROL) as *mut u32).write_unaligned(LIST_CONTROL);
                for note in ITEM_NOTES {
                    ((item + note) as *mut u32).write_unaligned(0);
                }
                own_fill(item);
                (slot as *mut u64).write_unaligned(item);
                ((group + GROUP_ROWS) as *mut u32).write_unaligned(u32_at(group + GROUP_ROWS) + 1);
                made.rows += 1;
            }
        }
        Some(made)
    }
}

/// Where the heading's next row's pointer goes, its array grown by the title
/// where it is full (the title frees that array).
unsafe fn next_slot(title: &Title, group: u64) -> Option<u64> {
    // SAFETY: a heading of the title's.
    unsafe {
        if !ptr_ok(group) {
            return None;
        }
        let (room, rows) = (u32_at(group + GROUP_ROOM), u32_at(group + GROUP_ROWS));
        if rows >= room {
            // As the title grows it (0x14239e01e): by half, by one at the least.
            (title.grow)(group, rows + (rows / 2).max(1));
        }
        let items = u64_at(group + GROUP_ITEMS);
        (ptr_ok(items) && rows < u32_at(group + GROUP_ROOM)).then_some(items + u64::from(rows) * 8)
    }
}

fn warn_once(page: u32, why: &str) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::warn!(page = format_args!("{page:#x}"), "title menu: no rows of ours ({why}); the page is as the title made it");
    }
}

/// The tables made from the title's and the set of [`Title`] kept, once.
///
/// # Safety
/// The title's four tables of a number row are at their places from `given.base`.
pub(super) unsafe fn prepare(given: Title) {
    let base = given.base;
    let copy = |ours: &[AtomicUsize], theirs: usize| {
        for (i, slot) in ours.iter().enumerate() {
            // SAFETY: the caller's tables.
            slot.store(unsafe { u64_at((base + theirs + i * 8) as u64) } as usize, Ordering::Relaxed);
        }
    };
    if TITLE.set(given).is_err() {
        return;
    }
    copy(&TABLES.row, NUMBER_TABLE);
    copy(&TABLES.texts, TEXT_TABLE);
    copy(&TABLES.notes, NOTE_TABLE);
    copy(&TABLES.change, NUMBER_CHANGE_TABLE);
    TABLES.row[0].store(own_drop::<0> as *const () as usize, Ordering::Relaxed);
    TABLES.texts[0].store(own_drop::<ITEM_TEXTS> as *const () as usize, Ordering::Relaxed);
    TABLES.notes[0].store(own_drop::<ITEM_NOTED> as *const () as usize, Ordering::Relaxed);
    TABLES.change[0].store(own_drop::<ITEM_CHANGE> as *const () as usize, Ordering::Relaxed);
    TABLES.row[super::NUMBER_READ.0].store(own_read as *const () as usize, Ordering::Relaxed);
    TABLES.row[super::SWITCH_SHOWN.0].store(own_shown as *const () as usize, Ordering::Relaxed);
    TABLES.row[super::NUMBER_SHOW.0].store(own_show as *const () as usize, Ordering::Relaxed);
    TABLES.change[super::NUMBER_CHANGE_WRITE.0].store(own_changed as *const () as usize, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::super::{
        DISPLAY_PAGE, GROUP_BYTES, GROUP_HASH, GROUP_ORDER, HEADINGS, MENU_GROUP_COUNT, MENU_GROUPS, MENU_PAGE, NAMED, NUMBER_CHANGE_WRITE, NUMBER_READ,
        NUMBER_SHOW, SWITCH_SHOWN, TITLE_ROWS,
    };
    use super::*;
    use std::cell::{Cell, RefCell};

    /// A menu that treats its rows as the title's does (read in its code): rows
    /// of its own from a pool of 80 that takes any address for one of its rows,
    /// every page's rows dropped before the next page's are made, arrays that
    /// move when they grow and are freed with the page, "Restore default"
    /// written to the address a row is bound to, and a save decided by comparing
    /// two blocks when the screen is left. What it frees it fills with 0xdd.
    struct World {
        /// The menu object: the copy of the block at +0x10, the page's list at +0x1008.
        menu: Vec<u64>,
        pool: Vec<u64>,
        free: Vec<usize>,
        /// Rows handed to the pool that are none of its own.
        foreign: u32,
        /// The settings manager's block, and how often the title saved.
        current: Vec<u8>,
        saves: u32,
        room: usize,
    }

    /// F10's rows as the made-up menu sees them.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Row {
        choices: usize,
        at: usize,
        default_at: usize,
        fixed: bool,
    }

    thread_local! {
        static WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
        static F10: RefCell<HashMap<String, Row>> = RefCell::new(HashMap::new());
        /// What the show functions were given, and what of it reached the screen.
        static SHOWN: RefCell<Vec<(u64, i32, u32)>> = const { RefCell::new(Vec::new()) };
        static ON_SCREEN: RefCell<Vec<(u64, i32)>> = const { RefCell::new(Vec::new()) };
        static POSTED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
        static INTO_COPY: RefCell<Vec<(String, u64)>> = const { RefCell::new(Vec::new()) };
        static FOCUS: Cell<u64> = const { Cell::new(0) };
    }

    const POOL_ROOM: usize = 80;
    const DEFAULT: u32 = 0x0de_fa17;

    fn world<T>(with: impl FnOnce(&mut World) -> T) -> T {
        WORLD.with(|w| with(w.borrow_mut().as_mut().expect("a world")))
    }

    unsafe extern "system" fn pool_drop(item: u64, free: u32) -> u64 {
        if free != 0 {
            world(|w| {
                let from = item.wrapping_sub(w.pool.as_ptr() as u64) as usize;
                if from.is_multiple_of(ROW_BYTES) && from / ROW_BYTES < POOL_ROOM {
                    w.free.push(from / ROW_BYTES);
                } else {
                    w.foreign += 1;
                }
            });
        }
        item
    }
    unsafe extern "system" fn pool_drop_8(this: u64, free: u32) -> u64 {
        // SAFETY: the row this table is in.
        unsafe { pool_drop(this - 8, free) }
    }
    unsafe extern "system" fn pool_drop_10(this: u64, free: u32) -> u64 {
        // SAFETY: as above.
        unsafe { pool_drop(this - 0x10, free) }
    }
    unsafe extern "system" fn pool_drop_60(this: u64, free: u32) -> u64 {
        // SAFETY: as above.
        unsafe { pool_drop(this - 0x60, free) }
    }
    unsafe extern "system" fn class_function(_: u64) -> u8 {
        1
    }
    unsafe extern "system" fn number_read(item: u64) {
        // SAFETY: a row of the made-up title's.
        unsafe { ((item + SWITCH_VALUE) as *mut u32).write_unaligned(u32_at(u64_at(item + ITEM_VALUE_AT))) }
    }
    unsafe extern "system" fn number_shown(item: u64) -> u8 {
        // SAFETY: as above.
        unsafe { ((item + ITEM_STATE) as *mut u8).write(0) };
        1
    }
    unsafe extern "system" fn number_show(item: u64, to: u64) {
        // SAFETY: as above.
        unsafe { show_number(item + SWITCH_VALUE, u32_at(item + SWITCH_VALUE) as i32, to, NAME_VALUE) }
    }
    unsafe extern "system" fn number_changed(change: u64) {
        // SAFETY: as above: the value into the member, then the word to the menu.
        unsafe {
            let at = u64_at(change - ITEM_CHANGE + ITEM_VALUE_AT);
            (at as *mut u32).write_unaligned(u32_at(change + 8));
            row_wrote(at);
        }
    }
    unsafe extern "system" fn show_number(field: u64, value: i32, to: u64, name: u32) {
        assert_eq!(to, 0x70);
        SHOWN.with(|s| s.borrow_mut().push((field, value, name)));
        // As the title's: only a field that differs is written, and only then the screen is told.
        // SAFETY: a row's field.
        if unsafe { u32_at(field) } as i32 != value {
            unsafe { (field as *mut i32).write_unaligned(value) };
            ON_SCREEN.with(|s| s.borrow_mut().push((field, value)));
        }
    }
    unsafe extern "system" fn show_flag(field: u64, value: u8, to: u64, name: u32) {
        assert_eq!(to, 0x70);
        SHOWN.with(|s| s.borrow_mut().push((field, i32::from(value), name)));
        // SAFETY: as above, a byte.
        unsafe {
            if (field as *const u8).read() != value {
                (field as *mut u8).write(value);
                ON_SCREEN.with(|s| s.borrow_mut().push((field, i32::from(value))));
            }
        }
    }
    /// The menu has the focused row shown again, as the title's does on a row's word.
    unsafe extern "system" fn row_wrote(at: u64) {
        POSTED.with(|p| p.borrow_mut().push(at));
        let focus = FOCUS.get();
        if focus != 0 {
            // SAFETY: a row on the page.
            unsafe { show(focus) };
        }
    }
    unsafe extern "system" fn group_of(list: u64, of: *const [u32; 2]) -> u64 {
        // SAFETY: the made-up menu's own memory.
        unsafe {
            let [hash, order] = *of;
            let (count, mut groups) = (u32_at(list + MENU_GROUP_COUNT), u64_at(list + MENU_GROUPS));
            for g in 0..u64::from(count) {
                if u32_at(groups + g * GROUP_BYTES + GROUP_HASH) == hash {
                    return groups + g * GROUP_BYTES;
                }
            }
            // The headings' array moves every time (the title's does when it is full).
            let more = memory((count as usize + 1) * GROUP_BYTES as usize);
            if count > 0 {
                std::ptr::copy_nonoverlapping(groups as *const u8, more as *mut u8, count as usize * GROUP_BYTES as usize);
                std::ptr::write_bytes(groups as *mut u8, 0xdd, count as usize * GROUP_BYTES as usize);
            }
            groups = more;
            ((list + MENU_GROUPS) as *mut u64).write_unaligned(groups);
            ((list + MENU_GROUP_COUNT) as *mut u32).write_unaligned(count + 1);
            let group = groups + u64::from(count) * GROUP_BYTES;
            ((group + GROUP_HASH) as *mut u32).write_unaligned(hash);
            ((group + GROUP_ORDER) as *mut u32).write_unaligned(order);
            group
        }
    }
    unsafe extern "system" fn grow(group: u64, rows: u32) {
        // SAFETY: as above.
        unsafe {
            let (had, items) = (u32_at(group + GROUP_ROWS) as usize, u64_at(group + GROUP_ITEMS));
            assert!(rows as usize > had, "grown");
            let more = memory(rows as usize * 8);
            if had > 0 {
                std::ptr::copy_nonoverlapping(items as *const u8, more as *mut u8, had * 8);
                std::ptr::write_bytes(items as *mut u8, 0xdd, had * 8);
            }
            ((group + GROUP_ITEMS) as *mut u64).write_unaligned(more);
            ((group + GROUP_ROOM) as *mut u32).write_unaligned(rows);
        }
    }
    /// Zeroed memory that stays (so that a stale pointer into it reads 0xdd, not another's bytes).
    fn memory(bytes: usize) -> u64 {
        vec![0u64; bytes.div_ceil(8)].leak().as_ptr() as u64
    }

    fn view(key: &str) -> Option<RowView> {
        F10.with(|f| {
            f.borrow().get(key).map(|r| RowView {
                label: format!("{key} label"),
                about: format!("{key} help"),
                choices: (0..r.choices).map(|c| format!("{key} {c}")).collect(),
                at: r.at,
                default_at: r.default_at,
                fixed: r.fixed,
                next_start: key == "card_budget",
                first_session: FIRST.get(),
            })
        })
    }
    fn set(key: &str, at: usize) -> bool {
        F10.with(|f| match f.borrow_mut().get_mut(key) {
            Some(r) if !r.fixed && at < r.choices => {
                r.at = at;
                true
            }
            _ => false,
        })
    }
    unsafe fn into_copy(key: &str, copy: *mut u8) {
        INTO_COPY.with(|i| i.borrow_mut().push((key.to_owned(), copy as u64)));
    }
    /// The value of F10's choice `at` of `key`, as the row in this menu has it.
    fn value_of(key: &str, at: usize) -> i32 {
        own_least(key).unwrap() + place_of(order_of(key, f10(key).choices), at) as i32
    }

    fn f10(key: &str) -> Row {
        F10.with(|f| f.borrow()[key].clone())
    }

    thread_local! {
        static FIRST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// The object the pointer to the pool points at (the row's size at +8).
    static POOL_OBJECT: Mutex<u64> = Mutex::new(0);

    /// One test at a time: [`STORE`] and [`TITLE`] are the process's.
    fn begin() -> std::sync::MutexGuard<'static, u64> {
        let mut pool = POOL_OBJECT.lock().unwrap_or_else(PoisonError::into_inner);
        if *pool == 0 {
            // The four tables at their places from a base of ours: a window of the image.
            const FROM: usize = 0x61c_5000;
            let window = memory(0x6000);
            let base = window as usize - FROM;
            let put = |table: usize, functions: &[usize]| {
                for (i, f) in functions.iter().enumerate() {
                    // SAFETY: inside the window.
                    unsafe { ((base + table + i * 8) as *mut u64).write(*f as u64) };
                }
            };
            let class = class_function as *const () as usize;
            let mut row = [class; ROW_FUNCTIONS];
            row[0] = pool_drop as *const () as usize;
            row[NUMBER_READ.0] = number_read as *const () as usize;
            row[SWITCH_SHOWN.0] = number_shown as *const () as usize;
            row[NUMBER_SHOW.0] = number_show as *const () as usize;
            put(NUMBER_TABLE, &row);
            let mut change = [pool_drop_60 as *const () as usize, 0];
            change[NUMBER_CHANGE_WRITE.0] = number_changed as *const () as usize;
            put(NUMBER_CHANGE_TABLE, &change);
            put(TEXT_TABLE, &[pool_drop_8 as *const () as usize, class, class, class, class]);
            put(NOTE_TABLE, &[pool_drop_10 as *const () as usize, class, class, class, class, class]);
            *pool = memory(0x38);
            let pointer = memory(8);
            // SAFETY: just made; the tables stand in the window.
            unsafe {
                (pointer as *mut u64).write(*pool);
                prepare(Title { group_of, grow, show_number, show_flag, row_wrote, base, pool: pointer, view, set, into_copy });
            }
        }
        // SAFETY: the pool's object: a row's size.
        unsafe { ((*pool + 8) as *mut u32).write(ROW_BYTES as u32) };
        STORE.taken.iter().for_each(|t| t.store(false, Ordering::Relaxed));
        F10.with(|f| {
            *f.borrow_mut() = OWN
                .iter()
                .flat_map(|o| o.3)
                .enumerate()
                .map(|(i, k)| ((*k).to_owned(), Row { choices: 2 + i % 4, at: i % 2, default_at: 0, fixed: false }))
                .collect();
        });
        WORLD.with(|w| {
            *w.borrow_mut() = Some(World {
                menu: vec![0; 0x1c00 / 8],
                pool: vec![0; POOL_ROOM * ROW_BYTES / 8],
                free: (0..POOL_ROOM).rev().collect(),
                foreign: 0,
                current: (0..BLOCK_SIZE).map(|i| (i % 251) as u8).collect(),
                saves: 0,
                room: POOL_ROOM,
            });
        });
        FOCUS.set(0);
        POSTED.take();
        INTO_COPY.take();
        SHOWN.take();
        ON_SCREEN.take();
        entered();
        pool
    }

    fn list() -> u64 {
        world(|w| w.menu.as_ptr() as u64 + 0x1008)
    }
    fn copy_of_block() -> Vec<u8> {
        // SAFETY: the menu's copy of the block.
        unsafe { std::slice::from_raw_parts((list() - MENU_COPY) as *const u8, BLOCK_SIZE).to_vec() }
    }

    /// The screen entered: the copy taken from the manager's block.
    fn enter() {
        let current = world(|w| w.current.clone());
        // SAFETY: as above.
        unsafe { std::ptr::copy_nonoverlapping(current.as_ptr(), (list() - MENU_COPY) as *mut u8, BLOCK_SIZE) };
    }

    /// The page's rows dropped, their arrays freed, no heading left.
    fn clear() {
        // SAFETY: the made-up menu's memory; a row's first function, as the title calls it.
        unsafe {
            let (groups, count) = (u64_at(list() + MENU_GROUPS), u32_at(list() + MENU_GROUP_COUNT));
            for g in 0..u64::from(count) {
                let group = groups + g * GROUP_BYTES;
                let (rows, items) = (u64::from(u32_at(group + GROUP_ROWS)), u64_at(group + GROUP_ITEMS));
                for r in 0..rows {
                    let item = u64_at(items + r * 8);
                    let drop: unsafe extern "system" fn(u64, u32) -> u64 = std::mem::transmute(u64_at(u64_at(item)));
                    assert_eq!(drop(item, 1), item, "a drop answers the row");
                }
                if rows > 0 {
                    std::ptr::write_bytes(items as *mut u8, 0xdd, rows as usize * 8);
                }
                std::ptr::write_bytes(group as *mut u8, 0, GROUP_BYTES as usize);
            }
            ((list() + MENU_GROUP_COUNT) as *mut u32).write_unaligned(0);
        }
        FOCUS.set(0);
    }

    /// The title's page made: `rows` rows of its own under three headings, ours, then its sort.
    fn build(page: u32, rows: usize) -> Option<Made> {
        clear();
        // SAFETY: the made-up menu's memory, laid out as the title's.
        unsafe {
            ((list() + MENU_PAGE) as *mut u32).write_unaligned(page);
            for i in 0..rows {
                let at = world(|w| w.free.pop()).expect("the title stops itself: its pool is empty");
                let item = world(|w| w.pool.as_ptr() as u64) + (at * ROW_BYTES) as u64;
                std::ptr::write_bytes(item as *mut u8, 0, ROW_BYTES);
                let base = title().expect("prepared").base;
                for (at, table) in [(0, NUMBER_TABLE), (ITEM_TEXTS, TEXT_TABLE), (ITEM_NOTED, NOTE_TABLE), (ITEM_CHANGE, NUMBER_CHANGE_TABLE)] {
                    ((item + at) as *mut u64).write_unaligned((base + table) as u64);
                }
                ((item + ITEM_LABEL) as *mut u32).write_unaligned(0x100 + i as u32);
                ((item + ITEM_WORDS) as *mut u32).write_unaligned(0xa24f_3f28);
                ((item + ITEM_NOTES[2]) as *mut u32).write_unaligned(7);
                ((item + ITEM_VALUE_AT) as *mut u64).write_unaligned(list() - MENU_COPY + 0x460 + i as u64 * 4);
                number_read(item);
                let (hash, order) = HEADINGS[i * HEADINGS.len() / rows];
                let group = group_of(list(), &[hash, order]);
                let had = u32_at(group + GROUP_ROWS);
                if had == u32_at(group + GROUP_ROOM) {
                    grow(group, had + (had / 2).max(1));
                }
                ((u64_at(group + GROUP_ITEMS) + u64::from(had) * 8) as *mut u64).write_unaligned(item);
                ((group + GROUP_ROWS) as *mut u32).write_unaligned(had + 1);
            }
            let made = add(list(), page);
            sort();
            made
        }
    }

    /// The headings by their order, the rows of each by theirs, the greater first.
    unsafe fn sort() {
        // SAFETY: as above.
        unsafe {
            let (groups, count) = (u64_at(list() + MENU_GROUPS), u32_at(list() + MENU_GROUP_COUNT) as usize);
            if count == 0 {
                return;
            }
            let groups = std::slice::from_raw_parts_mut(groups as *mut [u64; 4], count);
            groups.sort_by_key(|g| std::cmp::Reverse((g[2] >> 32) as u32));
            for g in groups {
                let rows = std::slice::from_raw_parts_mut(g[1] as *mut u64, (g[0] >> 32) as usize);
                rows.sort_by_key(|&r| std::cmp::Reverse(u32_at(r + ITEM_ORDER)));
            }
        }
    }

    /// The page's rows as it lists them: (heading, row).
    fn listed() -> Vec<(u32, u64)> {
        let mut all = Vec::new();
        // SAFETY: as above.
        unsafe {
            let (groups, count) = (u64_at(list() + MENU_GROUPS), u32_at(list() + MENU_GROUP_COUNT));
            for g in 0..u64::from(count) {
                let group = groups + g * GROUP_BYTES;
                for r in 0..u64::from(u32_at(group + GROUP_ROWS)) {
                    all.push((u32_at(group + GROUP_HASH), u64_at(u64_at(group + GROUP_ITEMS) + r * 8)));
                }
            }
        }
        all
    }
    fn ours() -> Vec<u64> {
        listed().into_iter().map(|r| r.1).filter(|&r| STORE.holds(r)).collect()
    }
    fn row_of(key: &str) -> u64 {
        // SAFETY: rows of ours on the page.
        ours().into_iter().find(|&r| unsafe { own_key(r) } == Some(key)).expect("the key's row")
    }

    /// The title draws a row: is it shown, and what.
    unsafe fn show(item: u64) -> Vec<(u64, i32, u32)> {
        SHOWN.take();
        ON_SCREEN.take();
        // SAFETY: a row on the page, its own functions.
        unsafe {
            let table = u64_at(item);
            let shown: unsafe extern "system" fn(u64) -> u8 = std::mem::transmute(u64_at(table + 8 * 8));
            let show: unsafe extern "system" fn(u64, u64) = std::mem::transmute(u64_at(table + 9 * 8));
            assert_eq!(shown(item), 1);
            show(item, 0x70);
        }
        SHOWN.with(|s| s.borrow().clone())
    }

    /// The control writes a value and says so by the row's change interface.
    fn change(item: u64, value: i32) {
        FOCUS.set(item);
        // SAFETY: as above.
        unsafe {
            ((item + SWITCH_VALUE) as *mut i32).write_unaligned(value);
            let write: unsafe extern "system" fn(u64) = std::mem::transmute(u64_at(u64_at(item + ITEM_CHANGE) + 8));
            write(item + ITEM_CHANGE);
        }
    }

    /// "Restore default" on a row: the hook, then the title's own write.
    fn restore(item: u64, all: bool) -> bool {
        // SAFETY: as above.
        unsafe {
            let one_of_ours = restoring(item + ITEM_BOUND, all);
            (u64_at(item + ITEM_VALUE_AT) as *mut u32).write_unaligned(DEFAULT);
            one_of_ours
        }
    }

    /// The screen left: saved if the copy is not the manager's block any more; the page cleared.
    fn leave() {
        let copy = copy_of_block();
        world(|w| {
            if copy != w.current {
                w.saves += 1;
                w.current = copy;
            }
        });
        clear();
    }

    fn in_pool() -> usize {
        world(|w| w.room - w.free.len())
    }
    fn taken() -> usize {
        STORE.taken.iter().filter(|t| t.load(Ordering::Relaxed)).count()
    }

    const GRAPHICS_ROWS: usize = 77;

    #[test]
    fn pages_made_again_and_again_leave_the_title_s_pool_and_our_store_as_they_were() {
        let _one = begin();
        enter();
        for turn in 0..300 {
            // The graphics page, the same one again, the page after it, the one with the most of ours.
            for (page, rows, own) in [(GRAPHICS_PAGE, GRAPHICS_ROWS, 21), (GRAPHICS_PAGE, GRAPHICS_ROWS, 21), (UI_PAGE, 73, 11), (CONTROLLER_PAGE, 31, 22)] {
                assert_eq!(build(page, rows), Some(Made { rows: own, passed: 0, no_room: 0 }), "turn {turn}");
                assert_eq!((in_pool(), taken()), (rows, own as usize), "turn {turn}");
                assert_eq!(listed().len(), rows + own as usize);
                for (_, item) in listed() {
                    // SAFETY: a row on the page.
                    unsafe { show(item) };
                }
            }
        }
        leave();
        assert_eq!((in_pool(), taken()), (0, 0));
        assert_eq!(world(|w| (w.foreign, w.saves)), (0, 0), "no row of ours in the title's pool, nothing saved");
        // The control: a row of ours with the title's own table is what would go into its pool.
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        // SAFETY: a row of ours on the page.
        unsafe { (ours()[0] as *mut u64).write_unaligned((title().unwrap().base + NUMBER_TABLE) as u64) };
        clear();
        assert_eq!(world(|w| w.foreign), 1);
    }

    #[test]
    fn the_page_has_our_headings_first_and_last_and_each_row_its_words() {
        let _one = begin();
        enter();
        set("upscaler", 1);
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        let all = listed();
        let keys: Vec<_> = all.iter().filter(|r| STORE.holds(r.1)).map(|r| unsafe { own_key(r.1) }.unwrap()).collect();
        assert_eq!(keys[..5], ["frame_generation", "upscaler", "upscaler_mode", "frame_rate", "ray_reconstruction"]);
        assert_eq!(keys.len(), 21);
        assert!(all[..13].iter().all(|r| r.0 == joaat("larp_heading_frames")));
        assert!(all[13..90].iter().all(|r| !STORE.holds(r.1)), "the title's rows between ours");
        assert!(all[90..].iter().all(|r| r.0 == joaat("larp_heading_window")));
        let item = row_of("upscaler");
        // SAFETY: a row of ours on the page.
        unsafe {
            let shown = show(item);
            let names: Vec<_> = shown.iter().map(|s| (s.0 - item, s.2)).collect();
            assert_eq!(
                names,
                [(0x3a, NAME_MODIFIED), (0x39, NAME_FREE), (0x68, NAME_VALUE), (0x78, NAME_IS_ON), (0x7c, NAME_CAN_BE_ON)],
                "the fields and names the title's number rows show"
            );
            let row = f10("upscaler");
            let values: Vec<_> = shown.iter().map(|s| s.1).collect();
            assert_eq!([values[0], values[1], values[3], values[4]], [1, 1, 1, row.choices as i32 - 1]);
            // The word the title asks for the value, the name and the help.
            assert_eq!(own_text(values[2] as u32), Some("Upscaler 1"));
            assert_eq!(own_text(u32_at(item + ITEM_LABEL)), Some("upscaler label"));
            assert_eq!(own_text(u32_at(item + ITEM_ABOUT)), larp_core::i18n::lookup("title_menu.upscaler.about"));
            // Nothing of the row it was copied from: no word list, no notes, not its field.
            assert_eq!([u32_at(item + ITEM_WORDS), u32_at(item + ITEM_NOTES[2])], [0, 0]);
            assert!(is_ours(u64_at(item + ITEM_VALUE_AT)));
            assert_eq!(u32_at(item + ITEM_CONTROL), LIST_CONTROL);
        }
        // A change made in F10 meanwhile is what the next drawing shows, and its word.
        set("upscaler", 0);
        // SAFETY: as above.
        let values: Vec<_> = unsafe { show(item) }.iter().map(|s| s.1).collect();
        assert_eq!((values[0], values[3]), (0, 0), "at its default, the first choice");
        let least = own_least("upscaler").unwrap();
        assert_eq!(ON_SCREEN.take(), [(item + ITEM_MODIFIED, 0), (item + SWITCH_VALUE, least), (item + LIST_PLACE, 0)], "and the screen is told");
        // (Drawn again with nothing changed, it is told nothing.)
        // SAFETY: as above.
        unsafe { show(item) };
        assert!(ON_SCREEN.take().is_empty());
        assert_eq!(own_text(values[2] as u32), Some("Upscaler 0"));
        // A row without a short help has F10's; one the next start takes says so, once.
        assert_eq!(own_text(own_about("nvapi_cvv")), Some("nvapi_cvv help \"Restore all\" does not change this."));
        assert_eq!(own_text(own_about("card_budget")), Some("card_budget help Takes effect at the next start. \"Restore all\" does not change this. \"No\" at \"Save settings?\" takes a change back; if the game does not ask, the change stands."));
        F10.with(|f| f.borrow_mut().get_mut("card_budget").unwrap().fixed = true);
        // In the first session the launcher had to: that is said, and that it passes.
        FIRST.set(true);
        assert!(own_text(own_about("card_budget")).unwrap().starts_with("card_budget help Locked in this first session: "));
        assert!(!own_text(own_about("nvapi_cvv")).unwrap().contains("Locked"), "a free row says nothing of it");
        FIRST.set(false);
        assert_eq!(
            own_text(own_about("card_budget")),
            Some("card_budget help Locked: set in the launcher or by a start switch. Takes effect at the next start. \"Restore all\" does not change this.")
        );
        // A key F10 has no row of is passed over, and a heading without rows is not made.
        F10.with(|f| f.borrow_mut().retain(|k, _| k != "fuller_reflections" && !OWN[1].3.contains(&k.as_str())));
        assert_eq!(build(GRAPHICS_PAGE, GRAPHICS_ROWS), Some(Made { rows: 12, passed: 9, no_room: 0 }));
        assert!(listed().iter().all(|r| r.0 != joaat("larp_heading_window")));
    }

    #[test]
    fn a_change_in_the_title_s_menu_is_f10_s_change_and_no_save_of_the_title_s() {
        let _one = begin();
        enter();
        set("upscaler_mode", 1);
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        let item = row_of("upscaler_mode");
        let least = own_least("upscaler_mode").unwrap();
        let before = copy_of_block();
        change(item, least + 3);
        assert_eq!(f10("upscaler_mode").at, 3);
        // The menu is told as by a row of its own, with an address that is no field of its block,
        // and shows the row again: the new value.
        assert_eq!(POSTED.with(|p| p.borrow().clone()).len(), 1);
        assert!(POSTED.with(|p| p.borrow().iter().all(|&a| is_ours(a))));
        assert_eq!(ON_SCREEN.take(), [(item + LIST_PLACE, 3)], "the control has the value itself, the place is new");
        // The place written back in place of the value is the same choice.
        change(item, 2);
        assert_eq!(f10("upscaler_mode").at, 2);
        // The same value again (the title calls this for any member's change): nothing said, nothing set.
        change(item, least + 2);
        assert_eq!(POSTED.with(|p| p.borrow().len()), 2);
        // No choice of the row: F10 keeps its value and the row shows it again.
        for value in [least - 1, least + 4, -1, i32::MIN, i32::MAX, 0x50a5_e9c8] {
            change(item, value);
            assert_eq!(f10("upscaler_mode").at, 2, "{value:#x}");
            assert_eq!(ON_SCREEN.take(), [(item + SWITCH_VALUE, least + 2)], "the control is told the value that holds");
            // SAFETY: a row of ours on the page.
            assert_eq!(unsafe { u32_at(item + SWITCH_VALUE) } as i32, least + 2);
        }
        // Held by the environment: shown fixed, a change refused.
        F10.with(|f| f.borrow_mut().get_mut("reflex").unwrap().fixed = true);
        let reflex = row_of("reflex");
        let was = f10("reflex");
        change(reflex, value_of("reflex", 1 - was.at));
        assert_eq!(f10("reflex"), was);
        // SAFETY: as above.
        assert_eq!(unsafe { ((reflex + ITEM_STATE) as *const u8).read() }, 1);
        // The menu's copy was given the values of the changes that were made, and no other write.
        let given = INTO_COPY.take();
        assert_eq!(given, [("upscaler_mode".to_owned(), list() - MENU_COPY), ("upscaler_mode".to_owned(), list() - MENU_COPY)]);
        assert_eq!(copy_of_block(), before);
        leave();
        assert_eq!(world(|w| w.saves), 0);
        // The control: the same change of a row of the title's is in its copy, and saved.
        enter();
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        let theirs = listed().into_iter().map(|r| r.1).find(|&r| !STORE.holds(r)).unwrap();
        change(theirs, 0x1234);
        assert!(POSTED.with(|p| p.borrow().last().is_some_and(|&a| !is_ours(a))));
        assert_ne!(copy_of_block(), before);
        leave();
        assert_eq!(world(|w| w.saves), 1);
    }

    /// "Save settings?" answered with "No": the hook, then what the title does.
    fn refuse(at_entry: &[u8]) {
        refused();
        // SAFETY: the menu's copy of the block.
        unsafe { std::ptr::copy_nonoverlapping(at_entry.as_ptr(), (list() - MENU_COPY) as *mut u8, BLOCK_SIZE) };
        world(|w| w.current = at_entry.to_vec());
        clear();
    }

    #[test]
    fn a_no_puts_our_rows_back_with_the_title_s_and_a_yes_keeps_them() {
        let _one = begin();
        let at = |key: &str| f10(key).at;
        for (key, was) in [("exposure", 1), ("reflex", 2), ("upscaler", 3), ("card_budget", 4), ("texture_detail", 5)] {
            F10.with(|f| *f.borrow_mut().get_mut(key).unwrap() = Row { choices: 6, at: was, default_at: 0, fixed: false });
        }
        enter();
        let before = copy_of_block();
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        let to = |key: &str, choice: usize| change(row_of(key), value_of(key, choice));
        // A row of the title's; ours: twice, by Restore default, for the next start, there and back.
        change(listed().into_iter().map(|r| r.1).find(|&r| !STORE.holds(r)).unwrap(), 0x1234);
        to("exposure", 2);
        to("exposure", 4);
        restore(row_of("reflex"), false);
        to("card_budget", 0);
        to("upscaler", 0);
        to("upscaler", 3);
        // Another page and back: the same visit.
        build(UI_PAGE, 73);
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        to("texture_detail", 1);
        assert_eq!([at("exposure"), at("reflex"), at("card_budget"), at("texture_detail")], [4, 0, 0, 1]);
        // F10 changes one of them after that: the last hand on it stays.
        set("texture_detail", 3);
        refuse(&before);
        assert_eq!([at("exposure"), at("reflex"), at("upscaler"), at("card_budget")], [1, 2, 3, 4], "back to the entry");
        assert_eq!(at("texture_detail"), 3, "F10's later change");
        assert_eq!(copy_of_block(), before);
        // Said twice, it does nothing more.
        set("exposure", 5);
        refused();
        assert_eq!(at("exposure"), 5);
        // The next visit: saved; a "No" of a later one goes back to that, not further.
        entered();
        enter();
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        to("exposure", 2);
        leave();
        entered();
        enter();
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        to("exposure", 0);
        refuse(&before);
        assert_eq!(at("exposure"), 2);
    }

    #[test]
    fn one_step_from_the_default_is_a_small_one_and_f10_gets_its_own_choice() {
        let _one = begin();
        let row = |choices: usize, at: usize| {
            F10.with(|f| *f.borrow_mut().get_mut("exposure").unwrap() = Row { choices, at, default_at: 0, fixed: false });
        };
        row(14, 0);
        enter();
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        let item = row_of("exposure");
        let least = own_least("exposure").unwrap();
        let word = |place: i32| own_text((least + place) as u32).map(str::to_owned);
        // The default at the seventh of thirteen places, not "modified"; its neighbours are F10's.
        let s = shows("exposure").unwrap();
        assert_eq!((s.at, s.last, s.modified), (6, 12, false));
        assert_eq!([word(0), word(5), word(6), word(7), word(12)], [1, 6, 0, 8, 13].map(|c| Some(format!("Exposure {c}"))));
        assert_eq!(word(13), None);
        change(item, least + 7);
        assert_eq!(f10("exposure").at, 8);
        change(item, least + 5);
        assert_eq!(f10("exposure").at, 6);
        assert!(shows("exposure").unwrap().modified);
        // "No" gives F10 its own choice back, one chosen by name in F10 too.
        refused();
        assert_eq!(f10("exposure").at, 0);
        set("exposure", 7);
        let s = shows("exposure").unwrap();
        assert_eq!((s.at, s.modified), (6, false), "0.0 by name is shown as the default");
        change(item, least + 7);
        assert_eq!(f10("exposure").at, 8);
        refused();
        assert_eq!(f10("exposure").at, 7);
        // Restore default: from any other choice to the default.
        set("exposure", 1);
        restore(item, false);
        assert_eq!(f10("exposure").at, 0);
        // A row with another number of choices than the order is written for keeps F10's.
        row(9, 0);
        let s = shows("exposure").unwrap();
        assert_eq!((s.at, s.last), (0, 8));
    }

    /// The orders against F10's real choices: every one there but the default's own, which is left
    /// out; numbers rise; and the default stands beside what it is.
    #[test]
    fn the_orders_fit_f10_s_choices() {
        for &(key, _, order) in IN_ORDER {
            assert!(own_least(key).is_some(), "{key} is a row of ours");
            let (choices, own) = crate::settings::choices_for_test(key).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(order_of(key, choices.len()), Some(order), "{key}: as many choices as F10 has");
            let missing: Vec<usize> = (0..choices.len()).filter(|&c| !order.contains(&(c as u8))).collect();
            assert!(missing.len() <= 1 && order.iter().filter(|&&c| c == 0).count() == 1, "{key}");
            // The choice left out is the default by its name.
            if let Some(&twin) = missing.first() {
                assert!(own.is_none_or(|own| own.trim_end_matches(" EV") == choices[twin]), "{key}: {own:?} is not {}", choices[twin]);
            }
            let number = |c: &str| c.trim_end_matches(['%', 'B', 'M', 'd', ' ']).parse::<f64>().ok();
            let there: Vec<&String> = order.iter().map(|&c| if c == 0 { missing.first().map_or(&choices[0], |&t| &choices[t]) } else { &choices[usize::from(c)] }).collect();
            let numbers: Vec<f64> = there.iter().filter_map(|c| number(c)).collect();
            assert!(numbers.len() < 3 || numbers.is_sorted(), "{key}: {there:?}");
        }
    }

    #[test]
    fn a_choice_is_written_as_the_title_writes_its_own() {
        for (ours, shown) in [("dlss", "DLSS"), ("off", "Off"), ("game's own (30)", "Game's own (30)"), ("2x", "2x"), ("default (DLSS where the card has it, else FSR)", "Default (DLSS/FSR)"), ("1.5", "1.5"), ("выкл.", "Выкл."), ("质量", "质量"), ("", "")] {
            assert_eq!(as_the_title_writes(ours), shown);
        }
    }

    #[test]
    fn restore_default_puts_our_setting_back_and_no_field_of_the_title_s() {
        let _one = begin();
        enter();
        build(GRAPHICS_PAGE, GRAPHICS_ROWS);
        F10.with(|f| {
            for (key, at, default_at) in [("upscaler", 2, 0), ("frame_rate", 1, 0), ("exposure", 0, 1), ("resolution", 2, 0)] {
                *f.borrow_mut().get_mut(key).unwrap() = Row { choices: 4, at, default_at, fixed: false };
            }
            *f.borrow_mut().get_mut("reflex").unwrap() = Row { choices: 4, at: 1, default_at: 0, fixed: true };
        });
        let before = copy_of_block();
        // One row.
        assert!(restore(row_of("upscaler"), false));
        assert_eq!((f10("upscaler").at, f10("frame_rate").at), (0, 1));
        assert_eq!(copy_of_block(), before, "the row it was copied from keeps its value");
        // All of ours on the page: each to its own default, one the environment holds stays.
        for item in ours() {
            assert!(restore(item, true));
        }
        assert_eq!((f10("frame_rate").at, f10("exposure").at, f10("reflex").at), (0, 1, 1));
        // What is fitted to the PC stays, but for the row's own "Restore default".
        assert_eq!(f10("resolution").at, 2);
        assert!(restore(row_of("resolution"), false));
        assert_eq!(f10("resolution").at, 0);
        assert_eq!(copy_of_block(), before);
        // Shown again, a row is marked as changed where F10's value is not its default
        // ("Restore default" is offered by it).
        for item in ours() {
            // SAFETY: a row of ours on the page.
            unsafe {
                show(item);
                let row = f10(own_key(item).unwrap());
                assert_eq!(((item + ITEM_MODIFIED) as *const u8).read(), u8::from(row.at != row.default_at));
            }
        }
        // The control: a row of the title's is not ours, and its field is reset.
        let theirs = listed().into_iter().map(|r| r.1).find(|&r| !STORE.holds(r)).unwrap();
        assert!(!restore(theirs, false));
        assert_ne!(copy_of_block(), before);
        // A row no page has any more (its page dropped) resets nothing.
        let gone = row_of("upscaler");
        set("upscaler", 2);
        clear();
        // SAFETY: a block of ours, given back.
        assert!(!unsafe { restoring(gone + ITEM_BOUND, false) });
        assert_eq!(f10("upscaler").at, 2);
        // Nor does a late word of its control change anything, or write a copy that may be gone.
        INTO_COPY.take();
        POSTED.take();
        change(gone, own_least("upscaler").unwrap() + 1);
        assert_eq!(f10("upscaler").at, 2);
        assert!(INTO_COPY.take().is_empty() && POSTED.take().is_empty());
        assert_eq!(COPY.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn every_drop_of_a_row_gives_it_back_once_and_only_when_asked() {
        let _one = begin();
        enter();
        for at in [0, ITEM_TEXTS, ITEM_NOTED, ITEM_CHANGE] {
            build(GRAPHICS_PAGE, GRAPHICS_ROWS);
            let item = row_of("upscaler");
            // SAFETY: a row of ours on the page; the first function of each of its tables.
            unsafe {
                let drop: unsafe extern "system" fn(u64, u32) -> u64 = std::mem::transmute(u64_at(u64_at(item + at)));
                assert_eq!((drop(item + at, 0), taken()), (item, 21), "asked not to free: nothing");
                assert_eq!((drop(item + at, 1), taken()), (item, 20));
                // Its bytes stay as they were (what drew it may still read them).
                assert_eq!(own_key(item), Some("upscaler"));
                // A second time does nothing.
                assert_eq!((drop(item + at, 1), taken()), (item, 20));
            }
        }
        clear();
        assert_eq!((taken(), world(|w| w.foreign)), (0, 0));
    }

    #[test]
    fn a_page_we_cannot_add_to_is_left_as_the_title_made_it() {
        let pool = begin();
        enter();
        // No room of ours: as many rows as there are blocks, the rest left out, no stop.
        let held: Vec<u64> = (0..ROOM - 5).map(|_| STORE.take().unwrap()).collect();
        assert_eq!(build(GRAPHICS_PAGE, GRAPHICS_ROWS), Some(Made { rows: 5, passed: 0, no_room: 16 }));
        assert_eq!(listed().len(), GRAPHICS_ROWS + 5);
        clear();
        held.iter().for_each(|&h| assert!(STORE.give_back(h)));
        // No row to copy.
        assert_eq!(build(GRAPHICS_PAGE, 0), None);
        assert!(listed().is_empty());
        // Rows of another size than we copy.
        // SAFETY: the pool's object of these tests.
        unsafe { ((*pool + 8) as *mut u32).write(0xa0) };
        assert_eq!(build(GRAPHICS_PAGE, GRAPHICS_ROWS), None);
        assert_eq!((listed().len(), taken()), (GRAPHICS_ROWS, 0));
        // A page that gets none of ours.
        assert!(!has_rows(DISPLAY_PAGE, true) && !has_rows(UI_PAGE, false));
        assert!(has_rows(UI_PAGE, true) && has_rows(GRAPHICS_PAGE, false));
    }

    #[test]
    fn the_rows_of_ours_have_one_hash_each_and_the_user_s_order() {
        let _one = begin();
        // What is changed most stands first; no key twice; every hash stands for one thing.
        assert_eq!(OWN[0].3[..4], ["frame_generation", "upscaler", "upscaler_mode", "frame_rate"]);
        assert!(OWN[0].2 > HEADINGS.iter().map(|h| h.1).max().unwrap(), "our first heading above the title's");
        assert!(OWN[1].2 < HEADINGS.iter().map(|h| h.1).min().unwrap(), "our last heading below them");
        let pages: Vec<u32> = OWN.iter().map(|o| o.4).collect();
        assert_eq!(pages, [GRAPHICS_PAGE, GRAPHICS_PAGE, UI_PAGE, CAMERA_PAGE, CONTROLLER_PAGE]);
        // Every page's rows find room at once.
        for page in pages {
            assert!(OWN.iter().filter(|o| o.4 == page).map(|o| o.3.len()).sum::<usize>() <= ROOM);
        }
        let keys: Vec<&str> = OWN.iter().flat_map(|o| o.3.iter().copied()).collect();
        assert_eq!(keys.len(), 56);
        let mut once = keys.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(once.len(), keys.len());
        // Each key is a row F10 has, or will have: an option, or one taken at the next start.
        let mut hashes: Vec<u32> = keys.iter().flat_map(|k| [own_label(k), own_about(k)]).chain(OWN.iter().map(|o| joaat(o.0))).collect();
        let n = hashes.len();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), n);
        assert_eq!(own_of(own_label("upscaler")), Some(Own::Label("upscaler")));
        assert_eq!(own_of(own_about("upscaler")), Some(Own::About("upscaler")));
        assert_eq!(own_text(joaat("larp_heading_frames")), Some("Frames and upscaling"));
        // A row's values are its own: the row's place and the choice give the number, the number gives them back.
        let least = own_least("upscaler").expect("a row of ours") as u32;
        assert_eq!(least, OWN_VALUES | 1 << 8);
        assert_eq!(own_choice(least + 3), Some(("upscaler", 3)));
        assert_eq!(own_choice(own_least("frame_generation").unwrap() as u32), Some(("frame_generation", 0)));
        assert_eq!(own_least("no_such_row"), None);
        // The controls: a small number (what a number row of the title's asks: its value), a text hash, a row past ours.
        for other in [2, 0x100, 0x200, 0x50a5_e9c8, OWN_VALUES | 0xff00] {
            assert_eq!(own_choice(other), None, "{other:#x}");
            assert_eq!(own_text(other), None, "{other:#x}");
        }
        // No value of ours is a hash we name anything else by, and no row of the title's has a hash of ours.
        assert!(keys.iter().all(|k| own_of(own_least(k).unwrap() as u32).is_none()));
        assert_eq!(own_of(0x1234_5678), None);
        assert!(TITLE_ROWS.iter().all(|r| own_of(r.0).is_none()) && NAMED.iter().all(|n| own_of(n.0).is_none()));
    }
}
