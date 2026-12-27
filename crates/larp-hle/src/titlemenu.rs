//! The title's own graphics page, and rows of the layer's, in the title's own
//! settings menu (`LARP_TITLE_MENU`, off by default; the supported build only,
//! Windows only). F10 stays as it is.
//!
//! How the title makes a settings page (read in the code of the supported build):
//! - Its settings block is a described structure. Every member carries a
//!   small object with two functions, "has this kind of note" and "give me
//!   this kind of note", and the notes are what the menu is made of: the
//!   page a member is shown on, its heading, its label and help texts (as
//!   hashes of the text table), its order, its range and step.
//! - `settings_menu_build_page` (`0x14239d470`) walks the structure. For a
//!   member whose page note names the page being made, the item factory
//!   (`0x1423a1050`) makes a row object of the class its type asks for (a
//!   switch, a number, a list, 32 classes for the title's own lists), and
//!   the row goes into its heading's group (`0x14239e120` finds or makes
//!   the group). The walk done, `0x14239e0a0` sorts the groups and counts
//!   the rows that show.
//! - A row holds its value at +0x68, bound both ways to the drawn control.
//!   The control's change comes back through a second interface at +0x60,
//!   whose function writes the member in the menu's copy of the block; the
//!   menu then gives the copy to the settings manager's set.
//! - The texts: the menu asks the text table by hash directly
//!   (`0x14375d280`; in a test run 59 texts went through the title's text
//!   objects, `0x1415047c0` / `0x140c3f3e0`, and not one of them was a row
//!   label, a help text or a tab's name).
//!
//! `LARP_TITLE_MENU=graphics` registers a page the title describes but does
//! not list: 77 members of its graphics, advanced graphics and video parts
//! name a page `0x7a62ca2d` (69 of them with a label), which is none of the
//! eight pages the console build registers. With it in the list the title
//! makes those rows itself, from its own notes, and a change there goes the
//! way every change of its menu goes: into the menu's copy of the block, and
//! from there to the game when the screen is left. Where its text table has
//! no text for such a row's label or help, ours of the same field is given
//! ([`TITLE_ROWS`]).
//!
//! `ours` (asks for `graphics` too) adds F10's own rows to that page, and
//! `ours-all` to the title's UI, Camera and Controller pages as well: objects
//! of our own memory with function tables of our own ([`rows`]).
//!
//! Words can be joined with commas (`ours,log`).
//!
//! `log` (with any of them) is for reading a test run: every row of
//! the first pages made is said (its hashes, its class, its state), and
//! the hash of every text asked of a text object, once each, up to 800.
//! Hashes and numbers only; no text of the title's is logged.
//!
//! `late` (with `graphics`): the page goes into the list only from the
//! second time the settings screen is entered, so that a run can take a
//! picture of the title's menu as it is first. `walk` is a test run's
//! hands ([`walk`]): 3 s after the world is shown it opens the pause menu
//! (a list: Map, Game, Store, Help, Photo Studio, Settings; seen in a
//! test run, where the shoulder button moved nothing and A on Map opened the
//! map), goes five entries down, takes a picture and asks whether the
//! marker stands on Settings in it (a file `ask-settings` in the capture
//! folder; the run's script answers with `settings-yes` or `settings-no`
//! after looking at the picture). Only on a yes does it enter; on a no, or
//! no answer in 6 s, it leaves the pause menu and presses nothing more.
//! In the settings it takes its pictures and goes down the page list to
//! the graphics page and through its rows. It presses nothing
//! that changes a value on purpose, says so if a row wrote one, and presses
//! nothing at all after the 89th second of the process (a rule for scripted presses).
//!
//! Every function called or replaced is compared with what the supported build has
//! before anything is written; if one differs, nothing is hooked, the
//! title's menu is as it was, and the log says so.

use std::collections::HashMap;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use larp_loader::callhook::{self, Regs};

mod rows;
use rows::{own_label, own_text};

/// The first 16 hex digits of the supported build's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// A function of the title's: where it is and how it starts.
struct Place {
    name: &'static str,
    rva: usize,
    starts: &'static [u8],
}

/// The sort-and-count after a page's walk (`rcx` the menu). Hooked.
const COUNT_ROWS: Place = Place {
    name: "the page's sort and count",
    rva: 0x239_e0a0,
    // push r14; push rsi; push rdi; push rbx; sub rsp, 28h.
    starts: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28],
};
/// A text object's text (`rcx` the object). Hooked.
const TEXT_OF: Place = Place {
    name: "the text object's text",
    rva: 0x150_47c0,
    // push rsi; push rbx; sub rsp, 28h.
    starts: &[0x56, 0x53, 0x48, 0x83, 0xec, 0x28],
};
/// A text object's look-up in the table (`rcx` the object). Hooked.
const TEXT_FIND: Place = Place {
    name: "the text object's look-up",
    rva: 0xc3_f3e0,
    // push r14; push rsi; push rdi; push rbp; push rbx.
    starts: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
};
/// `text_by_hash(key, hash, flag) -> text or null`: the table asked by hash,
/// the way the settings menu gets its labels. Hooked.
const TEXT_BY_HASH: Place = Place {
    name: "the text look-up by hash",
    rva: 0x375_d280,
    // push rsi; push rdi; push rbx; sub rsp, 40h.
    starts: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40],
};
/// `text_resolve(text)`: the look-up if it has not been made.
const TEXT_RESOLVE: Place = Place {
    name: "the text object's resolve",
    rva: 0xc3_f380,
    // push rsi; sub rsp, 20h; test byte [rcx+2Fh], 2.
    starts: &[0x56, 0x48, 0x83, 0xec, 0x20, 0xf6, 0x41, 0x2f, 0x02],
};
/// The menu registers its pages (`rcx` the menu). Hooked.
const REGISTER_PAGES: Place = Place {
    name: "the menu's page list",
    rva: 0x23a_5590,
    // push rsi; push rdi; sub rsp, 58h.
    starts: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x58],
};
/// `copy_changed(copy)`: a row of the title's has written its member in the
/// menu's copy of the block. Hooked, to say so.
const ROW_WROTE: Place = Place {
    name: "the copy's changed",
    rva: 0x23a_3420,
    // push rsi; push rdi; sub rsp, 48h.
    starts: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x48],
};
/// `restore(bound)`: a row's member put back to its default (`rcx` what the row
/// is bound to, +0x40 of it), from "Restore default" and "Restore all" alone.
/// Hooked: a row of ours puts OUR setting back.
const RESTORE: Place = Place {
    name: "the row's restore",
    rva: 0x232_0120,
    // push rsi; push rdi; sub rsp, 58h.
    starts: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x58],
};
/// The settings screen closes (`rcx` the menu object). Hooked.
const CLOSE: Place = Place {
    name: "the settings screen's end",
    rva: 0x23a_59a0,
    // push rsi; push rdi; sub rsp, 28h.
    starts: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28],
};
/// The menu's copy put back to what it was when the screen was entered, and given to the game:
/// "No" at "Save settings?" (`rcx` the menu object). Hooked: F10's rows go back too.
const REVERT: Place = Place {
    name: "the settings not saved",
    rva: 0x23a_7180,
    // push rsi; sub rsp, 20h; lea rsi, [rcx+10h].
    starts: &[0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x10],
};
/// `group_of(menu, &[hash, order]) -> group`.
const GROUP_OF: Place =
    Place { name: "the group finder", rva: 0x239_e120, starts: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48] };
/// `grow(group, rows)`.
const GROW: Place =
    Place { name: "the group's grow", rva: 0x22b_e480, starts: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec] };
/// `show_flag(field, value, to, name)`: a byte of a row and its name given to what draws it.
const SHOW_FLAG: Place =
    Place { name: "the flag's show", rva: 0x239_eee0, starts: &[0x48, 0x83, 0xec, 0x38, 0x4c, 0x89, 0xc0, 0x4c] };
/// `add_page(menu, &page, name, kind, style)`: the name is the hash of the
/// page's word (`display`, `audio`, ...), the style that of `default` for
/// six of the title's eight pages.
const ADD_PAGE: Place =
    Place { name: "the page list's add", rva: 0x23a_5790, starts: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57] };

/// The switch row's function table (ten functions) and its second
/// interface's (two), with what the supported build has in the places we read or replace.
const SWITCH_TABLE: usize = 0x61c_ae80;
const SWITCH_DROP: (usize, usize) = (0, 0x239_f170);
const SWITCH_READ: (usize, usize) = (7, 0x23a_39c0);
const SWITCH_SHOWN: (usize, usize) = (8, 0x23a_36d0);
const SWITCH_SHOW: (usize, usize) = (9, 0x23a_3b40);
const SWITCH_CHANGE_TABLE: usize = 0x61c_aed0;
/// `show_number(field, value, to, name)`: a row's number given to what
/// draws it, under a name's hash.
const SHOW_NUMBER: Place = Place {
    name: "a row's number shown",
    rva: 0x23a_38e0,
    // sub rsp, 38h; mov rax, r8.
    starts: &[0x48, 0x83, 0xec, 0x38, 0x4c, 0x89, 0xc0],
};
/// A list row's least value, its place among its values, and its last place.
const LIST_LEAST: u64 = 0x6c;
const LIST_PLACE: u64 = 0x78;
const LIST_LAST: u64 = 0x7c;
const SWITCH_CHANGE_DROP: (usize, usize) = (0, 0x23a_32a0);
const SWITCH_CHANGE_WRITE: (usize, usize) = (1, 0x23a_3910);

/// In the menu: its groups (0x20 bytes each), how many, and the page being made.
const MENU_GROUP_COUNT: u64 = 0x21c;
const MENU_GROUPS: u64 = 0x220;
const MENU_PAGE: u64 = 0x22c;
const GROUP_BYTES: u64 = 0x20;
/// The menu's copy of the settings block, before the list of its page's rows
/// (the menu object has the copy at +0x10 and the list at +0x1008).
const MENU_COPY: u64 = 0x1008 - 0x10;
/// The pointer to the title's pool of rows: the row's size at +8 of the pool,
/// its room at +0xc, how many are in use at +0x10.
const ROW_POOL: usize = 0x752_77b8;
/// In a group: room, rows, the rows' pointers.
const GROUP_ROOM: u64 = 0;
const GROUP_ROWS: u64 = 4;
const GROUP_ITEMS: u64 = 8;
/// In a row.
const ITEM_ORDER: u64 = 0x18;
const ITEM_LABEL: u64 = 0x1c;
const ITEM_ABOUT: u64 = 0x20;
/// Three notes few members have (five, nine and fifty of 290); not ours.
const ITEM_NOTES: [u64; 3] = [0x24, 0x28, 0x30];
/// 0 shown, 1 shown but fixed, 2 not shown.
const ITEM_STATE: u64 = 0x38;
/// The drawn control's kind (a hash).
const ITEM_CONTROL: u64 = 0x34;
/// A number or list row's greatest value (its least is at 0x6c, its step at 0x74).
const ITEM_MAX: u64 = 0x70;
const GROUP_HASH: u64 = 0x10;
const GROUP_ORDER: u64 = 0x14;
/// What the row is bound to: three pointers.
const ITEM_BOUND: u64 = 0x40;
const ITEM_CHANGE: u64 = 0x60;
/// The value of a switch, number or list row.
const SWITCH_VALUE: u64 = 0x68;
/// The names a row's value, its place among the values and the last place are shown under
/// (a switch's value, "is on" and "can be on").
const NAME_VALUE: u32 = 0xf4e5_3011;
const NAME_IS_ON: u32 = 0x3dbc_f2f4;
const NAME_CAN_BE_ON: u32 = 0x3790_f4f2;
/// In a text object: its text, its hash, its flags (1 a text of its own,
/// 4 found in the table).
const TEXT_TEXT: u64 = 0x10;
const TEXT_HASH: u64 = 0x28;
const TEXT_FLAGS: u64 = 0x2f;
const TEXT_OWN: u8 = 1;
const TEXT_FOUND: u8 = 4;

/// The title's Display page: none of ours (the tests' control).
#[cfg(test)]
const DISPLAY_PAGE: u32 = 0x8cb1_18f1;
/// The style a page is registered with.
const PAGE_STYLE: u32 = joaat("default");

/// The page the title's graphics members name and its list leaves out, and
/// the group of its first rows (what a page's registration gives as its kind).
const GRAPHICS_PAGE: u32 = 0x7a62_ca2d;
const GRAPHICS_KIND: u32 = GRAPHICS_NAME;
/// Its name, made as the title makes its pages' names (the hash of the
/// page's word; the title's own member of that part has the same name).
const GRAPHICS_NAME: u32 = joaat("graphics");

/// Rows of that page whose field the layer's settings have too: the label's
/// and the help's hash as the member's notes give them, and our key of the
/// field (`larp_game::settings`).
const TITLE_ROWS: &[(u32, u32, &str)] = &[
    (0x1861_e5a6, 0xd933_1a9f, "desired_fps"),
    (0x8916_3eb1, 0x713d_c7eb, "directional_shadow_quality"),
    (0x588b_587f, 0x1c34_418e, "global_illumination_quality"),
    (0x727f_c65c, 0x07ba_ef5d, "graphics_quality_preset"),
    (0x3fd4_5547, 0x4c71_6b1d, "lighting_quality"),
    (0x82cb_a269, 0x2fe9_195e, "local_shadow_quality"),
    (0xb96b_da6d, 0x104a_c344, "mirror_quality"),
    (0x544b_440f, 0x965f_44b5, "particle_quality"),
    (0xcd67_6af6, 0xe8f5_471e, "reflection_quality"),
    (0xfa0f_3db5, 0x4e4c_6a04, "subsurface_scatter_quality"),
    (0x949a_6d1e, 0x9016_bdb5, "taa"),
    (0x0f98_6bb4, 0x9e79_b35c, "tessellation"),
    (0x78f7_6acc, 0xf3ad_0f6f, "texture_quality"),
    (0x893e_9ed3, 0x3591_e44e, "volumetrics_quality"),
    (0xc43d_3b9f, 0x0026_e7f8, "water_quality"),
    (0xd1cc_b6de, 0x133d_df31, "async_compute_enabled"),
    (0x21ea_1218, 0x0000_0000, "alpha_transmission"),
    (0x328d_c9f4, 0xcb87_dff1, "bvh_quality"),
    (0x29cb_2e71, 0xa16c_8c72, "damage_models_enabled"),
    (0xc527_c1e7, 0xdbb5_0da8, "decal_quality"),
    (0x32ac_bb73, 0x0406_ae28, "deepsurface_quality"),
    (0x053f_8e3b, 0x64b6_7320, "directional_screen_space_shadow_quality"),
    (0x79fb_2767, 0xbed6_0833, "fur_display_quality"),
    (0x2aa5_adda, 0xee79_4b6c, "grass_lod"),
    (0xf77d_32f9, 0x75f8_0ed6, "hair_gpu_memory_budget"),
    (0x8df8_8222, 0x4cad_0abe, "hair_simulation_quality"),
    (0xb95f_c799, 0x3a79_f82a, "object_detail_distance"),
    (0xd6ce_6581, 0xbe0d_49f4, "motion_blur"),
    (0x601b_87d8, 0x58c6_a7b7, "pom_quality"),
    (0x1501_c237, 0x0000_0000, "rt_directional_shadows"),
    (0x24e6_fd43, 0x0000_0000, "rt_local_shadows"),
    (0x7eb7_28dd, 0x0000_0000, "rt_lod_light_shadows"),
    (0x8ef0_e277, 0x0000_0000, "rt_dynamic_shadows"),
    (0x0bf6_1c5c, 0xc463_1129, "scaling_mode"),
    (0xe0b5_f504, 0xaa79_3d00, "shadow_alpha_shadow_quality"),
    (0xe79c_3f8f, 0x9d5c_3548, "shadow_alpha_tinted_shadows"),
    (0x2282_abf1, 0xaf06_fc15, "shadow_grass_shadows"),
    (0xe0fd_16f8, 0x29c3_9892, "shadow_long_shadows"),
    (0x6834_d987, 0x41f7_2f8c, "shadow_particle_shadows"),
    (0x73c2_58a0, 0xb520_3db4, "shadow_soft_shadows"),
    (0x9fc8_6f40, 0xd822_7d6b, "sharpen_intensity"),
    (0xba2b_2657, 0xffeb_863e, "tree_quality"),
    (0xa178_3cb0, 0x2468_2e0b, "tree_tessellation_enabled"),
    (0x479c_9364, 0x4cc0_bc67, "vehicle_lod_bias"),
    (0xaadb_87cf, 0x0612_7053, "volumetrics_lighting_quality"),
    (0xdaf1_5de8, 0x7be6_9fcf, "volumetrics_raymarch_resolution_unclamped"),
    (0x0bd3_a384, 0x70a9_f115, "water_lighting_quality"),
    (0x5e40_2366, 0xd517_62c0, "water_reflection_ssr"),
    (0xd5c4_a187, 0xa7f0_9a54, "water_simulation_quality"),
    (0x4b91_c0f1, 0x0e57_fd01, "water_surface_wave_sim_quality"),
    (0xca83_aa05, 0x8956_da84, "water_tessellation_quality"),
    (0xac7d_ca88, 0x7444_526c, "world_height_shadow_quality"),
    (0x9781_55a1, 0x8d01_bf56, "map_msaa"),
    (0xfb0e_70c2, 0x690e_11f7, "sync_interval"),
];

/// Rows of that page the layer's settings do not have, by their label's
/// hash: a name where the title's own settings file names the member, the
/// field's place where it does not (the file leaves its lists out); and the
/// page's three headings.
const NAMED: &[(u32, &str)] = &[
    (0x19c1_ad65, "Anisotropic filtering"),
    // The word of the quality lists' fourth step, which the console's table lacks (asked by
    // this hash right after BVH quality's label in a test run, where the row read "4 / 4").
    (0x50a5_e9c8, "Ultra"),
    (0x9a46_cdb1, "Quality"),
    (0xe195_934b, "Advanced"),
    (0x28a4_3c76, "Video"),
];

/// Rows of that page that cannot work on this host, by their label's hash:
/// the adapter and the output (the title's device; "1 / 0" in a test run),
/// triple buffering (the layer presents), and the desired frame rate (a
/// number row without a range, of a field no reader was found for; the
/// frame-rate cap is the setting). They are made by the title and then
/// marked not shown; F10 keeps what it has of them.
///
/// Rows nobody has a name for are not shown either ([`tidy_rows`]): nine
/// lists (fields 0x494, 0x4B0, 0x578, 0x598, 0x5BC, 0x5C0, 0x5E4, 0x5FC and
/// 0x600 of the block), which the title's table has no text for and its
/// settings file leaves out. One of them was the page's first row, and four rows without any label were blank.
///
/// And rows that do nothing on this host, whichever upscaler runs, beside
/// rows of ours that do: the title's FSR quality and FSR sharpening (its FSR
/// object's size is a fixed part by the console's kind, over which ours is
/// written, and its sharpness is the 0 of its constructor: `larp_game::hooks`
/// `UpscalerMode`, `larp_gpu::sharpen`), its own sharpening's switch and
/// strength (that pass runs only below upscaler mode 2, never with the two
/// used here).
const HIDDEN: [u32; 8] = [
    0xff7f_05de, 0x51b0_58b3, 0x4399_8925, 0x1861_e5a6, 0x0b25_dfcf, 0x1e97_cf85, joaat("larp_title_row_sharpen_enabled"), 0x9fc8_6f40,
];

/// The number row's class (unsigned), for the rows of [`HIDDEN`] of it.
const NUMBER_TABLE: usize = 0x61c_ad60;
/// Its read and show functions and its change interface, as the list row's.
const NUMBER_READ: (usize, usize) = (7, 0x23a_4410);
const NUMBER_SHOW: (usize, usize) = (9, 0x23a_4590);
const NUMBER_CHANGE_TABLE: usize = 0x61c_adb0;
const NUMBER_CHANGE_WRITE: (usize, usize) = (1, 0x23a_4360);
/// How many functions a row class's table has.
const ROW_FUNCTIONS: usize = 10;

/// Number rows of that page the title makes without a range (its notes
/// give the range as signed numbers, the row reads the unsigned ones, so
/// the row showed "3 / 0"): the label's hash and the greatest value from
/// the title's own notes (anisotropic filtering 0..4, sync interval 0..2).
const RANGES: [(u32, u32); 2] = [(0x19c1_ad65, 4), (0xfb0e_70c2, 2)];

/// A list row of that page the title draws as a bar without a number
/// (BVH quality): it gets the lists' control like its neighbours.
const BAR_LIST: u32 = 0x328d_c9f4;
/// The drawn control of a list row (`ITEM_CONTROL`).
const LIST_CONTROL: u32 = 0xe870_16bd;

/// Rows of that page the title makes without a label: the member's name
/// hash (as the row's reference gives it), the settings' key and a name.
/// The row gets a label hash of ours ([`unlabelled_label`]).
const UNLABELLED: [(u32, &str, &str); 8] = [
    (0xf4e9_3d4c, "texture_streaming_quality", "Texture streaming quality"),
    (0x0af3_377d, "lens_flares_screen_res_div_exponent", "Lens flare resolution shift"),
    (0xa8d2_e681, "people_texture_limit", "People texture limit"),
    (0xb449_51e0, "people_props_texture_limit", "People props texture limit"),
    (0x9f90_65ee, "sharpen_enabled", "Sharpening (the game's)"),
    (0x6cba_1e7f, "imposter_quality", "Imposter quality"),
    (0xe63a_6729, "water_reflection_res_x", "Water reflection width"),
    (0xe071_5b97, "water_reflection_res_y", "Water reflection height"),
];

/// The label hash an unlabelled row gets: of `larp_title_row_<key>`.
fn unlabelled_label(key: &str) -> u32 {
    joaat(&format!("larp_title_row_{key}"))
}

/// The page's headings in the order shown: the title sorts the greater
/// order first (its own pages count down), and its notes would put Video
/// first and Quality last (seen in a test run).
const HEADINGS: [(u32, u32); 3] = [(0x9a46_cdb1, 3), (0xe195_934b, 2), (0x28a4_3c76, 1)];

/// The page after which the graphics page is listed (Display), by the page
/// the title registers next (its UI page).
const UI_PAGE: u32 = 0xe1fa_e40b;

/// The rows a test run's walk changes and changes back, in the page's order: the label, the
/// settings' key, and the press that changes it first. Damage models (a switch, harmless) and
/// decal quality two rows on (a list that touches the picture; left: one step down, not up).
const CHANGES: [(u32, &str, Press); 2] =
    [(0x29cb_2e71, "damage_models_enabled", Press::Right), (0xc527_c1e7, "decal_quality", Press::Left)];
/// The rows the walk changes: with `ours`, one row of ours near the page's top (the frame-rate
/// cap, a step on and back) and one of the title's own not far below our heading (mirror
/// quality, a list; a step down and back up), so that one flight shows both kinds changed.
fn changes() -> [(u32, &'static str, Press); 2] {
    if OWN_MODE.load(Ordering::Relaxed) {
        [(own_label("frame_rate"), "frame_rate", Press::Right), (0xb96b_da6d, "mirror_quality", Press::Left)]
    } else {
        CHANGES
    }
}

/// `end`: the walk changes nothing and goes straight to the page's end.
static END_MODE: AtomicBool = AtomicBool::new(false);
/// One visit of the settings by a test run's hands: the rows changed on the graphics page, in the
/// page's order, and the answer to the title's question at the end (yes or no).
struct Visit {
    changes: &'static [(&'static str, Press)],
    yes: bool,
}
/// `no-yes`: a row of ours and one of the title's changed and not saved (both must be back when the
/// page is entered again), then changed the same way and saved.
const NO_YES: &[Visit] = &[Visit { changes: BOTH, yes: false }, Visit { changes: BOTH, yes: true }];
/// `back`: after a start with what `no-yes` saved: the row of ours alone changed back (does the
/// title ask then?), then the title's.
const BACK: &[Visit] =
    &[Visit { changes: &[("exposure", Press::Left)], yes: true }, Visit { changes: &[("directional_shadow_quality", Press::Left)], yes: true }];
/// Exposure (ours, live, seen in the picture) and sun shadow quality (the title's, a list).
const BOTH: &[(&str, Press)] = &[("exposure", Press::Right), ("directional_shadow_quality", Press::Right)];
/// The visits asked for: 0 none, 1 [`NO_YES`], 2 [`BACK`].
static VISITS: AtomicU8 = AtomicU8::new(0);
fn visits() -> &'static [Visit] {
    match VISITS.load(Ordering::Relaxed) {
        1 => NO_YES,
        2 => BACK,
        _ => &[],
    }
}
/// A visit's first change is not begun after this second: to its end (two changes, out, the
/// question, its answer) are 6 s at the most.
const LAST_VISIT_S: f32 = 82.5;

/// One step of `redraw`: a row by its setting, the button, whether it begins a change (the next
/// ones take it back), how long the marker rests on the row first, and what the picture shows.
struct Step {
    key: &'static str,
    press: Press,
    begins: bool,
    rest_ms: u64,
    what: &'static str,
}
const fn step(key: &'static str, press: Press, begins: bool, rest_ms: u64, what: &'static str) -> Step {
    Step { key, press, begins, rest_ms, what }
}
/// `redraw`: why a changed row was not drawn again in a test run. (In another one sun shadow
/// quality is, before and after a press on a locked row, with rows of ours above it.) There the row
/// was pressed 150 ms after the marker came to it, and went one step and back: one drawing missed
/// and none at all look the same. So here two steps the same way, the first as soon as then; and
/// the row that now stands where that one stood, after a rest.
const REDRAW: &[Step] = &[
    step("mirror_quality", Press::Left, true, 0, "1: mirror quality, one step, pressed on arriving"),
    step("mirror_quality", Press::Left, false, 0, "2: mirror quality, a second step the same way"),
    step("mirror_quality", Press::Right, false, 0, "3: mirror quality, one step back"),
    step("mirror_quality", Press::Right, false, 0, "4: mirror quality, back at its first value"),
    step("reflection_quality", Press::Left, true, 700, "5: the row in that place, one step after a rest"),
    step("reflection_quality", Press::Right, false, 0, "6: the row in that place, back"),
];
/// `step`: a row of ours near the top and one further down, a step and back.
const OWN_STEPS: &[Step] = &[
    step("upscaler_sharpening", Press::Right, true, 300, "sharpening, one step"),
    step("upscaler_sharpening", Press::Left, false, 0, "sharpening, back"),
    step("exposure", Press::Right, true, 300, "exposure, one step from its default"),
    step("exposure", Press::Left, false, 0, "exposure, back"),
];
/// The steps asked for: 0 none, 1 [`REDRAW`], 2 [`OWN_STEPS`].
static STEPS: AtomicU8 = AtomicU8::new(0);
fn steps() -> &'static [Step] {
    match STEPS.load(Ordering::Relaxed) {
        1 => REDRAW,
        2 => OWN_STEPS,
        _ => &[],
    }
}
/// The menu's file has a test run's words under this key, read only while the bench runs
/// (`LARP_BENCH`): so a test can press in the title's menu while the page is there by F10's own row,
/// which `LARP_TITLE_MENU` would hold.
const WALK_KEY: &str = "title_menu_walk";

/// Whether these words of `LARP_TITLE_MENU` put the graphics page into the title's menu.
pub(crate) fn asks_for_the_page(words: &str) -> bool {
    want_of(Some(words)).graphics
}
/// A change is not begun after this second: it and its way back take 5 s, and the title once stood
/// still for 8.4 s between them (seen in a test run).
const LAST_REDRAW_S: f32 = 76.0;
/// The title stands still when no picture came for so long: a press would be lost and nothing can be
/// judged, so the walk waits.
const STILL: std::time::Duration = std::time::Duration::from_millis(250);

/// The label's hash of a row by its setting: one of ours, else the title's row of the same field.
fn row_label(key: &str) -> u32 {
    let ours = own_label(key);
    if rows::own_of(ours).is_some() { ours } else { TITLE_ROWS.iter().find(|r| r.2 == key).map_or(u32::MAX, |r| r.0) }
}

/// The title's Camera and Controller pages.
const CAMERA_PAGE: u32 = 0xb2a8_1841;
const CONTROLLER_PAGE: u32 = 0x8555_6c49;

/// The hash the title's names go by (Jenkins one-at-a-time over lower case).
const fn joaat(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let (mut hash, mut i) = (0u32, 0);
    while i < bytes.len() {
        hash = hash.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

/// Our text for a label or help hash of one of the title's own rows
/// ([`TITLE_ROWS`]): the layer's name and help of the same field.
fn row_text(hash: u32) -> Option<&'static str> {
    if hash == GRAPHICS_NAME {
        return Some("Graphics");
    }
    if let Some(named) = NAMED.iter().find(|n| n.0 == hash) {
        return Some(named.1);
    }
    if let Some(&(_, key, name)) = UNLABELLED.iter().find(|u| unlabelled_label(u.1) == hash) {
        return Some(larp_core::i18n::lookup(&format!("setting.{key}.label")).unwrap_or(name));
    }
    let &(label, _, key) = TITLE_ROWS.iter().find(|row| row.0 == hash || (row.1 == hash && hash != 0))?;
    let def = larp_game::settings::SETTINGS.iter().find(|s| s.key == key)?;
    let (part, text) = if label == hash { ("label", def.label) } else { ("about", def.about) };
    Some(larp_core::i18n::lookup(&format!("setting.{key}.{part}")).unwrap_or(text))
}

/// What `LARP_TITLE_MENU` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Want {
    /// The title's own graphics page in its page list.
    graphics: bool,
    /// The rows of the pages made and the hashes of the texts asked, said.
    log: bool,
    /// The graphics page only from the second entry of the settings screen.
    late: bool,
    /// A test run's walk to the graphics page ([`walk`]).
    walk: bool,
    /// The walk changes no row and goes straight to the page's end.
    end: bool,
    /// The walk goes through visits of the settings instead ([`Visit`]): 1 [`NO_YES`], 2 [`BACK`].
    visits: u8,
    /// The walk goes through steps instead: 1 [`REDRAW`], 2 [`OWN_STEPS`].
    steps: u8,
    /// F10's own rows on the graphics page ([`rows`]); with `graphics`.
    ours: bool,
    /// And those on the title's UI, Camera and Controller pages.
    ours_all: bool,
}

fn want_of(value: Option<&str>) -> Want {
    let mut want = Want::default();
    for word in value.unwrap_or_default().split(',').map(str::trim) {
        match word {
            "graphics" => want.graphics = true,
            "log" => want.log = true,
            "late" => want.late = true,
            "walk" => want.walk = true,
            "end" => (want.walk, want.end) = (true, true),
            "no-yes" => (want.graphics, want.ours, want.walk, want.visits) = (true, true, true, 1),
            "redraw" => (want.graphics, want.ours, want.walk, want.steps) = (true, true, true, 1),
            // (Asks for no page and no row of ours: whoever turned the page on did.)
            "step" => (want.walk, want.steps) = (true, 2),
            "back" => (want.graphics, want.ours, want.walk, want.visits) = (true, true, true, 2),
            "ours" => (want.graphics, want.ours) = (true, true),
            "ours-all" => (want.graphics, want.ours, want.ours_all) = (true, true, true),
            _ => {}
        }
    }
    want
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static GRAPHICS_MODE: AtomicBool = AtomicBool::new(false);
static LOG_MODE: AtomicBool = AtomicBool::new(false);
static LATE_MODE: AtomicBool = AtomicBool::new(false);
static WALK_MODE: AtomicBool = AtomicBool::new(false);
static LIST_IT: AtomicBool = AtomicBool::new(false);
/// The graphics page is listed where the title registers its UI page (else at the end).
static BEFORE_UI: AtomicBool = AtomicBool::new(false);
static AFTER_BY_HASH: AtomicUsize = AtomicUsize::new(0);
/// The menu whose page was made last.
static LAST_MENU: AtomicU64 = AtomicU64::new(0);
/// The page the title made last, and how often a row of the title's wrote its member.
static LAST_PAGE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static WROTE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static AFTER_PAGES: AtomicUsize = AtomicUsize::new(0);
static OWN_MODE: AtomicBool = AtomicBool::new(false);
/// Rows of ours on the title's other pages too (`ours-all`).
static OWN_ALL_MODE: AtomicBool = AtomicBool::new(false);
/// Things said once.
#[derive(Clone, Copy)]
enum Said {
    Text = 1,
    Page = 2,
    Hidden = 4,
}

static SAID: AtomicU8 = AtomicU8::new(0);
static PAGES_SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ROW_TEXTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SCREENS_SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static OWN_SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn first(what: Said) -> bool {
    SAID.fetch_or(what as u8, Ordering::Relaxed) & what as u8 == 0
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// Whether `len` bytes at `at` are committed, readable memory.
fn readable(at: u64, len: usize) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, VirtualQuery};
        if !ptr_ok(at) {
            return false;
        }
        // SAFETY: a query of our own address space; `info` is ours.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let known = unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
        known
            && info.State == MEM_COMMIT
            && info.Protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
            && info.Protect != 0
            && at as usize + len <= info.BaseAddress as usize + info.RegionSize
    }
    #[cfg(not(windows))]
    {
        let _ = (at, len);
        false
    }
}

/// The name hash of the member a row is bound to (0: not known): the
/// row's reference, its member record (`+8`), the record's name (`+0x18`),
/// the way the title's row factory goes to the member's notes.
unsafe fn member_of(item: u64) -> u32 {
    // SAFETY: each pointer is asked of the system before it is read.
    unsafe {
        let bound = u64_at(item + ITEM_BOUND);
        if bound == 0 {
            // Bound by its record alone (the reference's second word; the title's functions
            // take the notes from it at +0x10): its name at the same place, if it is one.
            let record = u64_at(item + ITEM_BOUND + 8);
            if !readable(record, 0x30) {
                return 0;
            }
            // (Its notes are 0x10 further on than a member record's, so its name may be too:
            // the one of the two that is a member we know, else the further one for the log.)
            let (near, far) = (u32_at(record + 0x18), u32_at(record + 0x28));
            return if UNLABELLED.iter().any(|u| u.0 == near) { near } else { far };
        }
        if !readable(bound, 16) {
            return 0;
        }
        let record = u64_at(bound + 8);
        if !readable(record, 0x20) {
            return 0;
        }
        u32_at(record + 0x18)
    }
}

unsafe fn u32_at(at: u64) -> u32 {
    // SAFETY: the caller's.
    unsafe { (at as *const u32).read_unaligned() }
}

unsafe fn u64_at(at: u64) -> u64 {
    // SAFETY: the caller's.
    unsafe { (at as *const u64).read_unaligned() }
}

/// Our texts as the title reads them (NUL at the end), made once for each
/// hash and language and kept: the title may hold the pointer.
fn c_text(hash: u32) -> Option<*const u8> {
    Some(c_text_of(hash, own_text(hash)?))
}

fn c_text_of(hash: u32, text: &'static str) -> *const u8 {
    static KEPT: Mutex<Option<HashMap<(u32, usize), usize>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(HashMap::new);
    let at = *kept.entry((hash, text.as_ptr().addr())).or_insert_with(|| {
        let text = CString::new(text.replace('\0', "")).unwrap_or_default();
        Box::leak(text.into_boxed_c_str()).as_ptr().addr()
    });
    at as *const u8
}

/// At the entry of the two functions through which a text object gets its
/// text: one with a hash of ours gets our text, and is left for the title
/// to hand out as a text it found.
unsafe extern "C" fn text_asked(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers; `rcx` is the text object.
    let text = unsafe { (*regs).rcx };
    if !ptr_ok(text) {
        return;
    }
    // SAFETY: a live text object (0x30 bytes).
    let (hash, flags) = unsafe { (u32_at(text + TEXT_HASH), ((text + TEXT_FLAGS) as *const u8).read()) };
    if LOG_MODE.load(Ordering::Relaxed) {
        say_text(hash, flags);
    }
    if flags & TEXT_OWN != 0 {
        return;
    }
    let Some(ours) = c_text(hash) else {
        return;
    };
    // SAFETY: as above; the text is kept for the run and the object does
    // not free a text it found.
    unsafe {
        ((text + TEXT_TEXT) as *mut u64).write_unaligned(ours as u64);
        ((text + TEXT_FLAGS) as *mut u8).write(flags & !TEXT_FOUND);
    }
    if first(Said::Text) {
        tracing::info!(hash = format_args!("{hash:#x}"), "title menu: the title asked for a text of ours and has it");
    }
}

/// `log`: the hash of a text asked, once each, the first 800.
fn say_text(hash: u32, flags: u8) {
    static SAID: Mutex<Option<std::collections::HashSet<u32>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let said = said.get_or_insert_with(Default::default);
    if said.len() < 800 && said.insert(hash) {
        tracing::info!(hash = format_args!("{hash:#010x}"), flags, "title menu: a text is asked");
    }
}

/// `log`: every row of the page the menu has just walked (the first 12
/// pages made): where it is, its class, hashes, state and value bytes.
unsafe fn say_rows(base: usize, menu: u64, page: u32) {
    static PAGES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if PAGES.fetch_add(1, Ordering::Relaxed) >= 12 {
        return;
    }
    // SAFETY: the menu's live groups, each pointer checked as read; a row is at least 0x80 bytes.
    unsafe {
        let groups = u64_at(menu + MENU_GROUPS);
        let count = u32_at(menu + MENU_GROUP_COUNT) as u64;
        if !ptr_ok(groups) || count > 64 {
            return;
        }
        for g in 0..count {
            let group = groups + g * GROUP_BYTES;
            let (rows, items) = (u32_at(group + GROUP_ROWS) as u64, u64_at(group + GROUP_ITEMS));
            if !ptr_ok(items) || rows > 512 {
                continue;
            }
            for r in 0..rows {
                let item = u64_at(items + r * 8);
                if !ptr_ok(item) {
                    continue;
                }
                tracing::info!(
                    page = format_args!("{page:#010x}"),
                    group = format_args!("{:#010x}/{}", u32_at(group + 0x10), u32_at(group + 0x14)),
                    row = r,
                    class = format_args!("{:#x}", u64_at(item).wrapping_sub(base as u64)),
                    order = u32_at(item + ITEM_ORDER),
                    label = format_args!("{:#010x}", u32_at(item + ITEM_LABEL)),
                    about = format_args!("{:#010x}", u32_at(item + ITEM_ABOUT)),
                    control = format_args!("{:#010x}", u32_at(item + 0x34)),
                    words = format_args!("{:#010x}/{:#010x}", u32_at(item + 0x58), u32_at(item + 0x5c)),
                    state = ((item + ITEM_STATE) as *const u8).read(),
                    value = format_args!("{:016x} {:016x}", u64_at(item + 0x68), u64_at(item + 0x70)),
                    member = format_args!("{:#010x}", member_of(item)),
                    field = format_args!("{:#x}", u64_at(item + ITEM_BOUND + 0x10).wrapping_sub(menu.wrapping_sub(MENU_COPY))),
                    "title menu: a row of the page"
                );
            }
        }
    }
}

/// At the entry of "the text object's text" alone: as [`text_asked`], and
/// (with the title's graphics page registered) a row of the title's whose
/// label or help the title's table has no text for gets ours of the same
/// field. The title's own look-up is made first, by its own function, so
/// that a text it has always wins.
unsafe extern "C" fn text_of_asked(regs: *mut Regs) {
    // SAFETY: forwarded.
    unsafe { text_asked(regs) };
    let (graphics, log) = (GRAPHICS_MODE.load(Ordering::Relaxed), LOG_MODE.load(Ordering::Relaxed));
    if !(graphics || log) {
        return;
    }
    // SAFETY: `callhook`'s saved registers; `rcx` is the text object.
    let text = unsafe { (*regs).rcx };
    if !ptr_ok(text) {
        return;
    }
    // SAFETY: a live text object (0x30 bytes).
    let (hash, flags, mut has) = unsafe {
        (u32_at(text + TEXT_HASH), ((text + TEXT_FLAGS) as *const u8).read(), u64_at(text + TEXT_TEXT) != 0)
    };
    if flags & TEXT_OWN != 0 || own_text(hash).is_some() {
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    if !has {
        // SAFETY: the title's own resolve on the object it is about to
        // resolve (a second call returns at once); then the object as it left it.
        unsafe {
            let resolve: unsafe extern "system" fn(u64) = std::mem::transmute(base + TEXT_RESOLVE.rva);
            resolve(text);
            has = u64_at(text + TEXT_TEXT) != 0;
        }
    }
    if log {
        say_found(hash, has);
    }
    if has || !graphics {
        return;
    }
    let Some(ours) = row_text(hash) else {
        return;
    };
    // SAFETY: as in `text_asked`.
    unsafe {
        let flags = ((text + TEXT_FLAGS) as *const u8).read();
        ((text + TEXT_TEXT) as *mut u64).write_unaligned(c_text_of(hash, ours) as u64);
        ((text + TEXT_FLAGS) as *mut u8).write(flags & !TEXT_FOUND);
    }
    let n = ROW_TEXTS.fetch_add(1, Ordering::Relaxed);
    if n < 4 {
        tracing::info!(
            hash = format_args!("{hash:#x}"),
            "title menu: the title has no text for a row of its graphics page; ours of the same field is given"
        );
    }
}

/// `log`: whether the title's table has a text for a hash asked, once each, the first 800.
fn say_found(hash: u32, found: bool) {
    static SAID: Mutex<Option<std::collections::HashSet<u32>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let said = said.get_or_insert_with(Default::default);
    if said.len() < 800 && said.insert(hash) {
        tracing::info!(hash = format_args!("{hash:#010x}"), found, "title menu: a text is looked up");
    }
}

thread_local! {
    /// The returns taken from the look-up by hash, and the hash asked.
    static BY_HASH: std::cell::RefCell<Vec<(u64, u32)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// At the entry of the look-up by hash (`edx` the hash): its return is taken.
unsafe extern "C" fn by_hash_asked(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers and stack return slot.
    let regs = unsafe { &mut *regs };
    BY_HASH.with(|r| r.borrow_mut().push((regs.ret, regs.rdx as u32)));
    regs.ret = AFTER_BY_HASH.load(Ordering::Relaxed) as u64;
}

/// The look-up by hash has answered: where the title's table has no text
/// (null) and the hash is one of ours, or of a row of the title's we have a
/// name for, our text is the answer.
unsafe extern "C" fn by_hash_answered(rax: u64, slot: *mut u64) {
    let Some((ret, hash)) = BY_HASH.with(|r| r.borrow_mut().pop()) else {
        crate::hook_return_lost("the title menu's text hook");
    };
    // SAFETY: the after stub's return-address slot on the stack.
    unsafe { *slot = ret };
    let ours = if rax == 0 { own_text(hash).or_else(|| row_text(hash)) } else { None };
    if LOG_MODE.load(Ordering::Relaxed) {
        say_by_hash(hash, rax != 0, ours.is_some());
    }
    if let Some(text) = ours {
        // SAFETY: the after stub keeps the function's `rax` in the word
        // below the return slot and gives it back from there
        // (`larp_loader::callhook`'s stub: `sub rsp, 8; push rax; ...;
        // pop rax; ret`; a test here holds it to that).
        unsafe { *slot.sub(1) = c_text_of(hash, text) as u64 };
    }
}

/// `log`: a hash asked of the table directly, whether the title had a text
/// and whether ours was given, once each, the first 1500.
fn say_by_hash(hash: u32, found: bool, ours: bool) {
    static SAID: Mutex<Option<std::collections::HashSet<u32>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    let said = said.get_or_insert_with(Default::default);
    if said.len() < 1500 && said.insert(hash) {
        tracing::info!(hash = format_args!("{hash:#010x}"), found, ours, "title menu: a text is asked by hash");
    }
}

/// Every row of the menu's groups, in the arrays' order: `see(row)` until it says stop.
unsafe fn each_row(menu: u64, mut see: impl FnMut(u64) -> bool) {
    // SAFETY: the menu's live groups, each pointer checked as read.
    unsafe {
        let groups = u64_at(menu + MENU_GROUPS);
        let count = u32_at(menu + MENU_GROUP_COUNT) as u64;
        if !ptr_ok(menu) || !ptr_ok(groups) || count > 64 {
            return;
        }
        for g in 0..count {
            let group = groups + g * GROUP_BYTES;
            let (rows, items) = (u32_at(group + GROUP_ROWS) as u64, u64_at(group + GROUP_ITEMS));
            if !ptr_ok(items) || rows > 512 {
                continue;
            }
            for r in 0..rows {
                let item = u64_at(items + r * 8);
                if ptr_ok(item) && !see(item) {
                    return;
                }
            }
        }
    }
}

/// A hidden row's "is it shown": no, as the title's own says of a row its gate hides (the
/// state 2 and the answer 0).
unsafe extern "system" fn not_shown(item: u64) -> u8 {
    static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // SAFETY: a row's state byte and label.
    unsafe {
        ((item + ITEM_STATE) as *mut u8).write(2);
        // The first askings are said, so that a log shows the title does ask (each hidden row, each time it draws).
        if ASKED.fetch_add(1, Ordering::Relaxed) < 12 {
            tracing::info!(label = format_args!("{:#010x}", u32_at(item + ITEM_LABEL)), "title menu: the title asks whether a hidden row is shown: no");
        }
    }
    0
}

/// The table a row whose table is `class` gets to be hidden: the same functions but for the
/// one the title asks whether it shows, since it asks again whenever it draws the page (in a test
/// run a row only marked not shown was drawn all the same). One for each class, kept.
unsafe fn hidden_table(class: u64) -> Option<u64> {
    static KEPT: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(HashMap::new);
    if let Some(&ours) = kept.get(&class) {
        return Some(ours);
    }
    if kept.values().any(|&ours| ours == class) {
        return Some(class);
    }
    if !readable(class, ROW_FUNCTIONS * 8) {
        return None;
    }
    // SAFETY: readable just now; a row's table has that many functions.
    let mut table: [u64; ROW_FUNCTIONS] = std::array::from_fn(|i| unsafe { u64_at(class + i as u64 * 8) });
    table[SWITCH_SHOWN.0] = not_shown as *const () as u64;
    let ours = Box::leak(Box::new(table)).as_ptr() as u64;
    kept.insert(class, ours);
    Some(ours)
}

/// The name of an unlabelled row's field ([`UNLABELLED`]'s key), by its place in the menu's
/// copy of the block (what the row's third bound word points at), else by its member's hash.
unsafe fn unlabelled_key(menu: u64, item: u64) -> Option<&'static str> {
    // SAFETY: a live row of the menu.
    let (field, member) = unsafe { (u64_at(item + ITEM_BOUND + 0x10).wrapping_sub(menu.wrapping_sub(MENU_COPY)), member_of(item)) };
    let by_place = larp_game::settings::SETTINGS
        .iter()
        .find(|s| matches!(s.target, larp_game::settings::Target::Field { at, .. } if at as u64 == field))
        .and_then(|s| UNLABELLED.iter().find(|u| u.1 == s.key));
    by_place.or_else(|| UNLABELLED.iter().find(|u| u.0 == member)).map(|u| u.1)
}

/// What [`tidy_rows`] did to the graphics page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tidied {
    hidden: u32,
    ranged: u32,
    named: u32,
    headings: u32,
    bar: u32,
    /// Rows nobody has a name for, not shown.
    nameless: u32,
}

/// The title's graphics page, just made and not yet sorted: the rows of
/// [`HIDDEN`] marked not shown, the ranges of [`RANGES`] given, the rows
/// without a label given one of ours ([`UNLABELLED`]), the bar made a list
/// ([`BAR_LIST`]), and the headings put in the order of [`HEADINGS`].
unsafe fn tidy_rows(menu: u64) -> Tidied {
    let mut did = Tidied::default();
    // SAFETY: live rows and groups of the page just walked, on the thread that made them.
    unsafe {
        each_row(menu, |item| {
            if u32_at(item + ITEM_LABEL) == 0
                && let Some(key) = unlabelled_key(menu, item)
            {
                ((item + ITEM_LABEL) as *mut u32).write_unaligned(unlabelled_label(key));
                did.named += 1;
            }
            let label = u32_at(item + ITEM_LABEL);
            // No row without a name reaches the page.
            let nameless = row_text(label).is_none_or(str::is_empty);
            if nameless || HIDDEN.contains(&label) {
                // The row keeps its class's functions but for the one the title asks whether it shows.
                if let Some(table) = hidden_table(u64_at(item)) {
                    (item as *mut u64).write_unaligned(table);
                }
                ((item + ITEM_STATE) as *mut u8).write(2);
                if HIDDEN.contains(&label) { did.hidden += 1 } else { did.nameless += 1 }
                return true;
            }
            if let Some(&(_, max)) = RANGES.iter().find(|r| r.0 == label) {
                // Only a row that has no range, and whose value fits ours.
                if u32_at(item + ITEM_MAX) == u32::MAX && u32_at(item + SWITCH_VALUE) <= max {
                    ((item + ITEM_MAX) as *mut u32).write_unaligned(max);
                    did.ranged += 1;
                }
            }
            if label == BAR_LIST && u32_at(item + ITEM_CONTROL) != LIST_CONTROL {
                ((item + ITEM_CONTROL) as *mut u32).write_unaligned(LIST_CONTROL);
                did.bar += 1;
            }
            true
        });
        let groups = u64_at(menu + MENU_GROUPS);
        let count = u32_at(menu + MENU_GROUP_COUNT) as u64;
        if ptr_ok(groups) && count <= 64 {
            for g in 0..count {
                let group = groups + g * GROUP_BYTES;
                if let Some(&(_, order)) = HEADINGS.iter().find(|h| h.0 == u32_at(group + GROUP_HASH)) {
                    ((group + GROUP_ORDER) as *mut u32).write_unaligned(order);
                    did.headings += 1;
                }
            }
        }
    }
    did
}

/// Among the rows that show, in the arrays' order (the order the page
/// lists them in once the title has sorted them): the place of the row
/// with this label, how many rows show, and that row's value byte.
unsafe fn place_of(menu: u64, label: u32) -> (Option<u32>, u32, Option<u8>) {
    let (mut place, mut shown, mut value) = (None, 0, None);
    // SAFETY: live rows, read only; the page is not being made (the walk reads between presses).
    unsafe {
        each_row(menu, |item| {
            if ((item + ITEM_STATE) as *const u8).read() != 2 {
                if u32_at(item + ITEM_LABEL) == label && place.is_none() {
                    place = Some(shown);
                    value = Some(((item + SWITCH_VALUE) as *const u8).read());
                }
                shown += 1;
            }
            true
        });
    }
    (place, shown, value)
}

/// The page the menu has just walked, not yet sorted: said, the graphics page tidied, and
/// F10's own rows put on it.
unsafe fn page_made(menu: u64) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !ptr_ok(menu) {
        return;
    }
    // SAFETY: the menu the title is making a page of; pointers checked as
    // read; every function called was compared at install.
    unsafe {
        let page = u32_at(menu + MENU_PAGE);
        LAST_PAGE.store(page, Ordering::Relaxed);
        // The first pages made are said, so that a log shows where the player was.
        if PAGES_SAID.fetch_add(1, Ordering::Relaxed) < 24 {
            let mut rows = 0;
            each_row(menu, |_| {
                rows += 1;
                true
            });
            tracing::info!(
                page = format_args!("{page:#x}"),
                groups = u32_at(menu + MENU_GROUP_COUNT),
                rows,
                "title menu: the title has made a settings page"
            );
        }
        LAST_MENU.store(menu, Ordering::Relaxed);
        if LOG_MODE.load(Ordering::Relaxed) {
            say_rows(base, menu, page);
        }
        if page == GRAPHICS_PAGE && GRAPHICS_MODE.load(Ordering::Relaxed) {
            let did = tidy_rows(menu);
            if first(Said::Hidden) {
                tracing::info!(?did, "title menu: the graphics page is tidied (rows that cannot work here not shown, ranges, names, headings' order)");
            }
        }
        if OWN_MODE.load(Ordering::Relaxed)
            && rows::has_rows(page, OWN_ALL_MODE.load(Ordering::Relaxed))
            && let Some(made) = rows::add(menu, page)
            && OWN_SAID.fetch_add(1, Ordering::Relaxed) < 12
        {
            tracing::info!(page = format_args!("{page:#x}"), ?made, "title menu: F10's own rows are on the title's page");
        }
    }
}

/// The title has walked a page's members and is about to sort its groups
/// and count its rows (`rcx` the menu).
unsafe extern "C" fn page_walked(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers.
    let menu = unsafe { (*regs).rcx };
    // SAFETY: the menu, on the thread that makes its page.
    let _ = std::panic::catch_unwind(|| unsafe { page_made(menu) });
}

thread_local! {
    /// The returns taken from the page registration, and its menu.
    static RETURNS: std::cell::RefCell<Vec<(u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The settings screen is entered (the menu registers its pages): said,
/// so that a log shows when the player was there.
unsafe extern "C" fn screen_entered(_regs: *mut Regs) {
    // (A row's write of an earlier visit that no apply took is forgotten.)
    crate::settings::title_screen_entered();
    rows::entered();
    if SCREENS_SAID.fetch_add(1, Ordering::Relaxed) < 8 {
        tracing::info!("title menu: the title's settings screen is entered");
    }
}

/// The title's menu has written the field at `at` of its copy of the block: the settings
/// follow that field when the title gives the copy to the game (`settings::applying`).
fn field_written(at: u64) {
    let copy = LAST_MENU.load(Ordering::Relaxed).wrapping_sub(MENU_COPY);
    if let Ok(field) = usize::try_from(at.wrapping_sub(copy))
        && field < larp_game::settings::BLOCK_SIZE
    {
        // SAFETY: the menu's copy, whose field was just written (the address lies in it).
        unsafe { crate::settings::title_row_wrote(field, copy as *const u8) };
    }
}

/// Where "Restore all" calls [`RESTORE`] from (the instruction after the call); the other
/// caller is "Restore default" of one row.
const RESTORE_ALL_FROM: usize = 0x23a_7001;
static AFTER_RESTORE: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// The returns taken from the restore of a row of the title's, and the field's address.
    static RESTORES: std::cell::RefCell<Vec<(u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// "Restore default" or "Restore all" is about to put a row's member back (`rcx` what the row
/// is bound to): a row of ours puts our setting back; a row of the title's has its field
/// noted once the title has written it ([`restored`]).
unsafe extern "C" fn restoring(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers and stack return slot; the title's three words of a row.
    unsafe {
        let regs = &mut *regs;
        let all = regs.ret == (BASE.load(Ordering::Acquire) + RESTORE_ALL_FROM) as u64;
        if ptr_ok(regs.rcx) && !rows::restoring(regs.rcx, all) {
            let field = u64_at(regs.rcx + 0x10);
            RESTORES.with(|r| r.borrow_mut().push((regs.ret, field)));
            regs.ret = AFTER_RESTORE.load(Ordering::Relaxed) as u64;
        }
    }
}

static CLOSED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

unsafe extern "C" fn screen_closed(_regs: *mut Regs) {
    if CLOSED.fetch_add(1, Ordering::Relaxed) < 8 {
        tracing::info!("title menu: the title's settings screen closes");
    }
}

unsafe extern "C" fn not_saved(_regs: *mut Regs) {
    tracing::info!("title menu: the settings are not saved (No)");
    let _ = std::panic::catch_unwind(rows::refused);
}

/// `walk`: the rows by label, each with the way to it on the screen when it was drawn last.
static DRAWN: Mutex<Vec<(u32, Vec<u32>)>> = Mutex::new(Vec::new());

/// `walk`: how many of a row's shown places after a row's write are still to be said.
static SHOWS_TO_SAY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `walk`: after a row's write, which row the title shows again, and whether its place on the
/// screen is told a new value (in a test run a row of the title's changed and its number stood
/// still). `rcx` the row's field, `edx` the value, `r9` the name.
unsafe extern "C" fn number_shown(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers; a row's own field.
    unsafe {
        let r = &*regs;
        if r.r9 as u32 != NAME_IS_ON || !ptr_ok(r.rcx) || !ptr_ok(r.r8) {
            return;
        }
        let item = r.rcx - LIST_PLACE;
        let label = u32_at(item + ITEM_LABEL);
        // The way to the row on the screen (`r8`: its numbers and how many), as it was drawn last
        // and as it is shown now: what listens for a new value listens there.
        let (at, count) = (u64_at(r.r8), u64_at(r.r8 + 8));
        let way: Vec<u32> = if ptr_ok(at) && count <= 48 { (0..count).map(|i| u32_at(at + i * 4)).collect() } else { Vec::new() };
        let Ok(mut drawn) = DRAWN.try_lock() else { return };
        let before = drawn.iter().position(|d| d.0 == label);
        if SHOWS_TO_SAY.load(Ordering::Relaxed) == 0 {
            match before {
                Some(i) => drawn[i].1 = way,
                None => drawn.push((label, way)),
            }
            return;
        }
        SHOWS_TO_SAY.fetch_sub(1, Ordering::Relaxed);
        tracing::info!(
            label = format_args!("{label:#010x}"),
            as_drawn = before.is_some_and(|i| drawn[i].1 == way),
            ?way,
            on_screen = u32_at(r.rcx),
            now = r.rdx as u32,
            "title menu: a row is shown after a write"
        );
    }
}

/// A row of the title's is back at its default.
unsafe extern "C" fn restored(_rax: u64, slot: *mut u64) {
    let Some((ret, field)) = RESTORES.with(|r| r.borrow_mut().pop()) else {
        crate::hook_return_lost("the title menu's restore hook");
    };
    // SAFETY: the after stub's return-address slot on the stack.
    unsafe { *slot = ret };
    field_written(field);
}

/// A row of the title's has written its member in the menu's copy of the
/// block (the player, or a run's press, changed a value in the title's menu).
unsafe extern "C" fn row_wrote(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers; `rcx` is the address of the value written.
    let at = unsafe { (*regs).rcx };
    if WALK_MODE.load(Ordering::Relaxed) {
        SHOWS_TO_SAY.store(4, Ordering::Relaxed);
    }
    if rows::is_ours(at) {
        // (A row of ours tells the menu so too; its setting is F10's, and has the value already.)
        return;
    }
    field_written(at);
    if WROTE.fetch_add(1, Ordering::Relaxed) < 8 {
        tracing::info!("title menu: a row of the title's wrote its member (a value was changed in the title's menu)");
    }
}

unsafe extern "C" fn registering_pages(regs: *mut Regs) {
    // SAFETY: forwarded.
    unsafe { screen_entered(regs) };
    // SAFETY: `callhook`'s saved registers and stack return slot.
    let regs = unsafe { &mut *regs };
    RETURNS.with(|r| r.borrow_mut().push((regs.ret, regs.rcx)));
    regs.ret = AFTER_PAGES.load(Ordering::Relaxed) as u64;
}

/// Whether the graphics page may be listed now (`late`: from the second
/// entry of the settings screen, or with a walk from when it says so).
fn listed() -> bool {
    if !LATE_MODE.load(Ordering::Relaxed) {
        return true;
    }
    if WALK_MODE.load(Ordering::Relaxed) { LIST_IT.load(Ordering::Relaxed) } else { SCREENS_SAID.load(Ordering::Relaxed) >= 2 }
}

unsafe fn add_graphics_page(menu: u64) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's own registration, as it calls it for its Display page.
    unsafe {
        let add: unsafe extern "system" fn(u64, *const u32, u32, u32, u32) = std::mem::transmute(base + ADD_PAGE.rva);
        add(menu, &GRAPHICS_PAGE, GRAPHICS_NAME, GRAPHICS_KIND, PAGE_STYLE);
    }
}

/// At the entry of the title's page registration call (`rcx` the menu,
/// `rdx` the page's id): before its UI page, that is right after Display,
/// the graphics page is registered by the same call.
unsafe extern "C" fn adding_page(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers.
    let (menu, page) = unsafe { ((*regs).rcx, (*regs).rdx) };
    if !GRAPHICS_MODE.load(Ordering::Relaxed) || !ptr_ok(menu) || !ptr_ok(page) {
        return;
    }
    // SAFETY: the id the title passes by address.
    if unsafe { u32_at(page) } != UI_PAGE || !listed() {
        return;
    }
    // SAFETY: the menu the title is registering pages with; the call comes
    // back through this hook with the graphics page's id and passes.
    let _ = std::panic::catch_unwind(|| unsafe { add_graphics_page(menu) });
}

/// The title's pages are registered: ours after them.
unsafe extern "C" fn pages_registered(_rax: u64, slot: *mut u64) {
    let Some((ret, menu)) = RETURNS.with(|r| r.borrow_mut().pop()) else {
        crate::hook_return_lost("the title menu's page hook");
    };
    // SAFETY: the after stub's return-address slot on the stack.
    unsafe { *slot = ret };
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !ptr_ok(menu) {
        return;
    }
    if !listed() {
        tracing::info!("title menu: the page list is left as it is at the first entry (late)");
        return;
    }
    if GRAPHICS_MODE.load(Ordering::Relaxed) && !BEFORE_UI.load(Ordering::Relaxed) {
        // SAFETY: the title's own registration with the menu it has just registered its pages with.
        let _ = std::panic::catch_unwind(|| unsafe { add_graphics_page(menu) });
    }
    if first(Said::Page) {
        tracing::info!(
            graphics = GRAPHICS_MODE.load(Ordering::Relaxed),
            after_display = BEFORE_UI.load(Ordering::Relaxed),
            "title menu: the title's page list has more pages"
        );
    }
}

/// A button of the pad a test run's walk holds ([`walk`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Menu,
    A,
    B,
    Up,
    Down,
    Left,
    Right,
    /// The right shoulder button: the next tab.
    Next,
}

/// What the hooks have seen when the walk decides its next step.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Seen {
    /// Entries of the settings screen.
    screens: u32,
    /// The id of the page made last.
    page: u32,
    /// Values a row of the title's wrote.
    wrote: u32,
    /// The answer to "is the marker on Settings in the picture": none yet, yes, no.
    front: Option<bool>,
    /// On the graphics page: the place of the row to change among the rows
    /// that show, how many show, and that row's value.
    target: Option<u32>,
    rows: u32,
    value: Option<u8>,
    /// How often the settings screen was closed.
    closed: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Now {
    Next,
    Rested,
    Pressed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Start,
    /// To the settings: `downs` entries of the pause menu's list left behind;
    /// then `sub` 1 wait once more for the screen, 2 give up.
    Find { downs: u32, sub: u8 },
    /// Asked at `since_ms` of the process whether the marker is on Settings.
    Confirm { since_ms: u32 },
    /// In the settings as the title lists them (`late`): pictured, left, entered again.
    AsIs,
    Reenter,
    /// Pressed to enter again: on only once the title says its screen is entered.
    Back { waits: u32 },
    /// Along the tabs to the graphics page.
    Tabs { moves: u32 },
    /// Down the graphics page's rows, the marker on row `at`; `step` 0 down,
    /// 1 to 7 the change of the one row and its change back.
    Rows { at: u32, step: u8 },
    /// `redraw`, `step`: the marker is on row `at`, step `step` of them is next, or its rest is over,
    /// or its button was pressed.
    Redraw { at: u32, step: usize, now: Now },
    /// A visit's rows are changed: out (B); then the title closes the screen, or asks whether to
    /// save and gets the visit's answer, and closes it.
    Leave,
    Asked { waits: u32 },
    Closing { waits: u32 },
    /// Outside: what F10 shows is said; then the next visit, or the end.
    Left,
    Last(&'static str),
    Done,
}

/// One step: a picture to take first, a press to hold, and how long to
/// wait after it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct Act {
    picture: Option<&'static str>,
    press: Option<Press>,
    /// How long the press is held (0: 140 ms) and the wait after it.
    hold_ms: u64,
    wait_ms: u64,
    /// From here on the graphics page may be listed (`late`).
    list_it: bool,
    /// The picture just asked for is the one to judge: is the marker on Settings?
    ask: bool,
    /// What F10 shows for the row's setting is to be said now.
    say: bool,
}

/// No press begins after this second of the process: a press is held 140 ms
/// at the most and scripted presses end at 90 s.
const LAST_PRESS_S: f32 = 89.0;
/// The settings are the pause menu's sixth entry (a test run's pictures):
/// five downs from the first.
const SETTINGS_DOWNS: u32 = 5;
/// How long the walk waits for the picture's judgement.
const CONFIRM_MS: f32 = 6000.0;
/// A picture of the rows every so many rows (a screen holds about nine).
const ROWS_A_PICTURE: u32 = 8;
/// A row's change is not begun after this second, so that none is left
/// undone: its last press back comes 3.4 s after its first at the latest
/// (the first press, A where that did nothing, the title's apply, the
/// press back, and the first press again where that did nothing).
const LAST_CHANGE_S: f32 = 85.5;

struct Walk {
    phase: Phase,
    /// The graphics page is listed only after a picture of the menu as it is (`late`).
    late: bool,
    /// Entries of the settings screen when the walk began.
    screens: u32,
    last: Option<Press>,
    /// The row's change: the writes seen before a press, the press that
    /// changed it, and whether the change (or giving it up) is behind.
    wrote: u32,
    value: Option<u8>,
    by: Option<Press>,
    /// How many of [`CHANGES`] are behind (changed and changed back, or given up).
    done: usize,
    /// The visits to make, the one being made, and how many of its rows are changed.
    visits: &'static [Visit],
    visit: usize,
    changed: usize,
    /// Closings of the settings screen when the walk went out of it.
    closed: u32,
    /// The walk goes through these steps.
    steps: &'static [Step],
}

impl Walk {
    const fn new(late: bool) -> Self {
        Self { phase: Phase::Start, late, screens: 0, last: None, wrote: 0, value: None, by: None, done: 0, visits: &[], visit: 0, changed: 0, closed: 0, steps: &[] }
    }

    fn press(&mut self, press: Press, wait_ms: u64, picture: Option<&'static str>) -> Act {
        self.last = Some(press);
        Act { picture, press: Some(press), wait_ms, ..Act::default() }
    }

    /// The next step, `age_s` seconds after the process started.
    fn next(&mut self, seen: Seen, age_s: f32) -> Act {
        if age_s >= LAST_PRESS_S {
            let was = std::mem::replace(&mut self.phase, Phase::Done);
            return Act { picture: (was != Phase::Done).then_some("no press after this (the 90 s rule)"), ..Act::default() };
        }
        match self.phase {
            Phase::Start => {
                self.screens = seen.screens;
                self.phase = Phase::Find { downs: 0, sub: 0 };
                // (2 s: what a test run waited before its first press in the menu, which was taken)
                self.press(Press::Menu, 2000, None)
            }
            Phase::Find { downs, sub } => {
                if self.last == Some(Press::Menu) {
                    // Whatever opening the pause menu itself entered is not the walk's entry.
                    self.screens = seen.screens;
                    self.last = None;
                }
                if seen.screens > self.screens {
                    self.phase = if self.late { Phase::AsIs } else { Phase::Tabs { moves: 0 } };
                    return Act { wait_ms: 700, ..Act::default() };
                }
                match (downs, sub) {
                    (downs, _) if downs < SETTINGS_DOWNS => {
                        self.phase = Phase::Find { downs: downs + 1, sub: 0 };
                        // The last down waits for the marker to settle before the picture that is judged.
                        let wait = if downs + 1 == SETTINGS_DOWNS { 500 } else { 220 };
                        self.press(Press::Down, wait, (downs == 0).then_some("the pause menu"))
                    }
                    (_, 0) => {
                        // Not entered blind: the picture is judged first.
                        self.phase = Phase::Confirm { since_ms: (age_s * 1000.0) as u32 };
                        Act { picture: Some("the pause menu after five downs, before A"), ask: true, wait_ms: 100, ..Act::default() }
                    }
                    (_, 1) => {
                        self.phase = Phase::Find { downs, sub: 2 };
                        Act { wait_ms: 1200, ..Act::default() }
                    }
                    _ => {
                        self.phase = Phase::Done;
                        Act { picture: Some("the settings screen did not say it is entered"), ..Act::default() }
                    }
                }
            }
            Phase::Confirm { since_ms } => match seen.front {
                Some(true) => {
                    self.phase = Phase::Find { downs: SETTINGS_DOWNS, sub: 1 };
                    self.press(Press::A, 1000, None)
                }
                None if age_s * 1000.0 < since_ms as f32 + CONFIRM_MS => Act { wait_ms: 100, ..Act::default() },
                answer => {
                    // The marker is not on Settings, or nobody said so: out of the pause menu, and no more.
                    self.phase = Phase::Last(if answer == Some(false) {
                        "the marker was not on Settings: the pause menu left, no more presses"
                    } else {
                        "the picture was not judged in time: the pause menu left, no more presses"
                    });
                    self.press(Press::B, 800, None)
                }
            },
            Phase::AsIs => {
                self.phase = Phase::Reenter;
                Act { list_it: true, ..self.press(Press::B, 600, Some("the title's settings as they are")) }
            }
            Phase::Reenter => {
                self.screens = seen.screens;
                self.phase = Phase::Back { waits: 0 };
                self.press(Press::A, 600, None)
            }
            Phase::Back { waits } => {
                if seen.screens > self.screens {
                    self.phase = Phase::Tabs { moves: 0 };
                    return Act { wait_ms: 700, ..Act::default() };
                }
                // Not in the settings (yet): no press goes anywhere else.
                self.phase = if waits < 10 { Phase::Back { waits: waits + 1 } } else { Phase::Last("the settings were not entered again: no more presses") };
                Act { wait_ms: 300, ..Act::default() }
            }
            Phase::Tabs { moves } => {
                if seen.page == GRAPHICS_PAGE {
                    self.phase = if !self.steps.is_empty() { Phase::Redraw { at: 0, step: 0, now: Now::Next } } else { Phase::Rows { at: 0, step: 0 } };
                    return Act { wait_ms: 900, ..Act::default() };
                }
                if moves >= 10 {
                    self.phase = Phase::Done;
                    return Act { picture: Some("the graphics page was not reached"), ..Act::default() };
                }
                // The settings' pages are tabs moved by the shoulder button.
                self.phase = Phase::Tabs { moves: moves + 1 };
                self.press(Press::Next, 350, (moves == 0).then_some("the settings, their tabs"))
            }
            Phase::Rows { at, step } => {
                if seen.page != GRAPHICS_PAGE {
                    self.phase = Phase::Last("another page was made under the walk: no more presses");
                    return Act::default();
                }
                match step {
                    0 if self.visit < self.visits.len() && seen.target == Some(at) => {
                        if self.changed == 0 && age_s >= LAST_VISIT_S {
                            self.phase = Phase::Last("no time left for this visit: nothing changed on it");
                            return Act { say: true, ..Act::default() };
                        }
                        (self.wrote, self.value) = (seen.wrote, seen.value);
                        self.phase = Phase::Rows { at, step: 8 };
                        Act { say: true, ..self.press(self.visits[self.visit].changes[self.changed].1, 500, Some("the row to change, before")) }
                    }
                    8 if seen.wrote > self.wrote && seen.value != self.value => {
                        self.changed += 1;
                        self.phase = if self.changed == self.visits[self.visit].changes.len() { Phase::Leave } else { Phase::Rows { at, step: 0 } };
                        Act { picture: Some("the row, changed"), wait_ms: 300, ..Act::default() }
                    }
                    8 if seen.wrote > self.wrote => {
                        // Another row than the one meant wrote: the opposite press puts it back, and no more.
                        let back = match self.last {
                            Some(Press::Right) => Press::Left,
                            _ => Press::Right,
                        };
                        self.phase = Phase::Last("another row than the one meant wrote a value: put back, no more presses");
                        self.press(back, 900, Some("a row that was not meant changed"))
                    }
                    8 => {
                        self.phase = Phase::Last("the row did not change: no more presses");
                        Act { say: true, ..Act::default() }
                    }
                    // (A visit's rows are never passed by: the page's end without them ends the walk.)
                    0 if self.done < CHANGES.len() && seen.target == Some(at) && age_s >= LAST_CHANGE_S => {
                        self.done += 1;
                        Act { picture: Some("no time left to change the row and change it back: it is left alone"), ..Act::default() }
                    }
                    0 if self.done < CHANGES.len() && seen.target == Some(at) => {
                        // The row to change: its first press, the writes counted before.
                        (self.wrote, self.value) = (seen.wrote, seen.value);
                        self.phase = Phase::Rows { at, step: 1 };
                        Act { say: true, ..self.press(changes()[self.done].2, 700, Some("the row to change, before")) }
                    }
                    0 if at + 1 >= seen.rows => {
                        self.phase = Phase::Last("the graphics page, its last rows");
                        Act { wait_ms: 300, ..Act::default() }
                    }
                    0 => {
                        // No picture on the way to a row that is to be changed: its time is short.
                        let on_the_way = self.done < CHANGES.len() && seen.target.is_some_and(|t| t > at);
                        // (The page's top is pictured all the same: the tab's name and the first rows.)
                        let picture = (at.is_multiple_of(ROWS_A_PICTURE) && (!on_the_way || at == 0)).then_some("the graphics page, rows");
                        self.phase = Phase::Rows { at: at + 1, step: 0 };
                        // (the down before a picture waits for the list to come to rest)
                        let wait = if (at + 1).is_multiple_of(ROWS_A_PICTURE) && !on_the_way { 240 } else { 70 };
                        Act { hold_ms: 70, ..self.press(Press::Down, wait, picture) }
                    }
                    1 | 2 if seen.wrote > self.wrote && seen.value == self.value => {
                        // A row wrote, but the one meant has its old value: the marker was on
                        // another row. The opposite press puts that one back, and no more.
                        let back = match self.last {
                            Some(Press::Right) => Press::Left,
                            Some(Press::Left) => Press::Right,
                            _ => Press::A,
                        };
                        self.phase = Phase::Last("another row than the one meant wrote a value: put back, no more presses");
                        Act { say: true, ..self.press(back, 900, Some("a row that was not meant changed")) }
                    }
                    1 | 2 if seen.wrote > self.wrote => {
                        // Changed: the title's row wrote its member. Time for the title to apply it.
                        self.by = self.last;
                        self.phase = Phase::Rows { at, step: 3 };
                        Act { wait_ms: 900, ..Act::default() }
                    }
                    1 => {
                        self.phase = Phase::Rows { at, step: 2 };
                        self.press(Press::A, 700, None)
                    }
                    2 => {
                        self.done += 1;
                        self.phase = Phase::Rows { at, step: 0 };
                        Act { picture: Some("the row did not change by right or by A"), say: true, ..Act::default() }
                    }
                    3 => {
                        // Back: the opposite press for a row that right or left changed, the same button for A.
                        self.wrote = seen.wrote;
                        self.phase = Phase::Rows { at, step: 4 };
                        let back = match self.by {
                            Some(Press::Right) => Press::Left,
                            Some(Press::Left) => Press::Right,
                            _ => Press::A,
                        };
                        Act { say: true, ..self.press(back, 700, Some("the row, changed")) }
                    }
                    4 if seen.wrote == self.wrote && matches!(self.by, Some(Press::Right | Press::Left)) => {
                        // The opposite press wrote nothing: a switch that the first press toggles.
                        self.phase = Phase::Rows { at, step: 5 };
                        self.press(self.by.unwrap_or(Press::Right), 700, None)
                    }
                    4 | 5 => {
                        self.phase = Phase::Rows { at, step: 6 };
                        Act { wait_ms: 900, ..Act::default() }
                    }
                    _ => {
                        self.done += 1;
                        self.phase = Phase::Rows { at, step: 0 };
                        let what = if seen.value == self.value { "the row, changed back" } else { "the row is NOT at its first value" };
                        Act { picture: Some(what), say: true, ..Act::default() }
                    }
                }
            }
            Phase::Redraw { at, step, now } => {
                if seen.page != GRAPHICS_PAGE {
                    self.phase = Phase::Last("another page was made under the walk: no more presses");
                    return Act::default();
                }
                let Some(next) = self.steps.get(step) else {
                    self.phase = Phase::Last("every step is done");
                    return Act::default();
                };
                if now == Now::Pressed {
                    self.phase = if seen.wrote > self.wrote && seen.value != self.value {
                        Phase::Redraw { at, step: step + 1, now: Now::Next }
                    } else {
                        Phase::Last(if seen.wrote > self.wrote { "another row than the one meant wrote: no more presses" } else { "the row did not change: no more presses" })
                    };
                    // (The picture on its own, and time for it, before any other press.)
                    return Act { picture: Some(next.what), say: true, wait_ms: 350, ..Act::default() };
                }
                match seen.target {
                    // A change is begun only with time for its way back; a way back always.
                    _ if next.begins && age_s >= LAST_REDRAW_S => {
                        self.phase = Phase::Last("no time left for the next row");
                        Act::default()
                    }
                    Some(target) if target == at && now == Now::Next && next.rest_ms > 0 => {
                        self.phase = Phase::Redraw { at, step, now: Now::Rested };
                        Act { wait_ms: next.rest_ms, ..Act::default() }
                    }
                    Some(target) if target == at => {
                        (self.wrote, self.value) = (seen.wrote, seen.value);
                        self.phase = Phase::Redraw { at, step, now: Now::Pressed };
                        self.press(next.press, 600, None)
                    }
                    Some(target) => {
                        let (press, at) = if target > at { (Press::Down, at + 1) } else { (Press::Up, at - 1) };
                        self.phase = Phase::Redraw { at, step, now: Now::Next };
                        Act { hold_ms: 70, ..self.press(press, 70, None) }
                    }
                    None => {
                        self.phase = Phase::Last("the row is not on the page: no more presses");
                        Act::default()
                    }
                }
            }
            Phase::Leave => {
                self.closed = seen.closed;
                self.phase = Phase::Asked { waits: 0 };
                self.press(Press::B, 1300, None)
            }
            Phase::Asked { waits } => {
                if seen.closed > self.closed {
                    self.phase = Phase::Left;
                    return Act { picture: Some("the title did not ask, the settings are closed"), wait_ms: 1800, ..Act::default() };
                }
                if waits < 3 {
                    self.phase = Phase::Asked { waits: waits + 1 };
                    return Act { wait_ms: 300, ..Act::default() };
                }
                // Still open: its question "Save settings?" (A yes, B no).
                self.phase = Phase::Closing { waits: 0 };
                let answer = if self.visits.get(self.visit).is_some_and(|v| v.yes) { Press::A } else { Press::B };
                self.press(answer, 300, Some("the title's question"))
            }
            Phase::Closing { waits } => {
                if seen.closed > self.closed {
                    self.phase = Phase::Left;
                    // (The pause menu takes a press only when it is back: in a test run, under 2 s.)
                    return Act { wait_ms: 1800, ..Act::default() };
                }
                self.phase = if waits < 20 { Phase::Closing { waits: waits + 1 } } else { Phase::Last("the settings did not close: no more presses") };
                Act { wait_ms: 200, ..Act::default() }
            }
            Phase::Left => {
                self.visit += 1;
                self.changed = 0;
                self.phase = if self.visit < self.visits.len() { Phase::Reenter } else { Phase::Last("the last visit is over") };
                Act { picture: Some("the settings left"), say: true, wait_ms: 200, ..Act::default() }
            }
            Phase::Last(what) => {
                self.phase = Phase::Done;
                Act { picture: Some(what), ..Act::default() }
            }
            Phase::Done => Act { wait_ms: 1000, ..Act::default() },
        }
    }
}

fn capture_folder() -> Option<&'static std::path::Path> {
    static FOLDER: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    FOLDER.get_or_init(|| std::env::var_os("LARP_CAPTURE").filter(|f| !f.is_empty()).map(Into::into)).as_deref()
}

/// A picture asked of the capture (`LARP_CAPTURE=<folder>`: a file `now`
/// there), and said with the process's age so that the pictures can be told apart.
fn picture(what: &str, age_s: f32) {
    let asked = capture_folder().is_some_and(|f| std::fs::write(f.join("now"), b"").is_ok());
    tracing::info!(what, age_s, asked, "title menu walk: a picture");
}

/// The question to the run's script, beside the picture just asked for:
/// is the marker on Settings? (A file `ask-settings` in the capture folder.)
fn ask() {
    let asked = capture_folder().is_some_and(|f| std::fs::write(f.join("ask-settings"), b"").is_ok());
    tracing::info!(asked, "title menu walk: is the marker on Settings in that picture?");
}

/// Its answer: a file `settings-yes` or `settings-no` there; none yet, or no folder: `None`.
fn answer() -> Option<bool> {
    let folder = capture_folder()?;
    let answer = if folder.join("settings-yes").exists() {
        true
    } else if folder.join("settings-no").exists() {
        false
    } else {
        return None;
    };
    tracing::info!(on_settings = answer, "title menu walk: the picture is judged");
    Some(answer)
}

/// A test run's hands (`LARP_TITLE_MENU=...,walk`): the button to hold on
/// pad slot 0 at this poll, `age` after the process started. Nothing
/// without the word; nothing before the world has been shown for 3 s
/// (as in a test run, where the pause menu opened);
/// nothing after [`LAST_PRESS_S`].
pub fn walk(age: std::time::Duration) -> Option<Press> {
    use std::time::{Duration, Instant};
    struct Hands {
        walk: Walk,
        held: Option<Press>,
        until: Instant,
        next: Instant,
        /// The title's pictures so far, and when the last one came.
        shown: (u64, Instant),
    }
    static HANDS: Mutex<Option<Hands>> = Mutex::new(None);
    if !WALK_MODE.load(Ordering::Relaxed) {
        return None;
    }
    let now = Instant::now();
    let mut hands = HANDS.lock().unwrap_or_else(PoisonError::into_inner);
    let hands = hands.get_or_insert_with(|| {
        let mut walk = Walk::new(LATE_MODE.load(Ordering::Relaxed));
        if END_MODE.load(Ordering::Relaxed) {
            walk.done = CHANGES.len();
        }
        walk.visits = visits();
        walk.steps = steps();
        if !walk.visits.is_empty() || !walk.steps.is_empty() {
            walk.done = CHANGES.len();
        }
        Hands { walk, held: None, until: now, next: now, shown: (0, now) }
    });
    let pictures = larp_gpu::queue::presented();
    if hands.shown.0 != pictures {
        hands.shown = (pictures, now);
    }
    if hands.held.is_some() && now < hands.until {
        return hands.held;
    }
    hands.held = None;
    if now < hands.next || (now.duration_since(hands.shown.1) > STILL && age.as_secs_f32() < LAST_PRESS_S) {
        return None;
    }
    if hands.walk.phase == Phase::Start && !larp_gpu::route::world_since().is_some_and(|w| now >= w + Duration::from_secs(3)) {
        return None;
    }
    let page = LAST_PAGE.load(Ordering::Relaxed);
    let (target, rows, value) = match hands.walk.phase {
        // SAFETY: the menu whose page was made last, read between the walk's presses.
        // (A label no row has, once every change is behind: the rows are still counted.)
        Phase::Redraw { step, .. } if page == GRAPHICS_PAGE => unsafe {
            place_of(LAST_MENU.load(Ordering::Relaxed), hands.walk.steps.get(step).map_or(u32::MAX, |s| row_label(s.key)))
        },
        // SAFETY: as above.
        Phase::Rows { .. } if page == GRAPHICS_PAGE => unsafe {
            let next = hands.walk.visits.get(hands.walk.visit).and_then(|v| v.changes.get(hands.walk.changed)).map(|c| row_label(c.0));
            place_of(LAST_MENU.load(Ordering::Relaxed), next.or(changes().get(hands.walk.done).map(|c| c.0)).unwrap_or(u32::MAX))
        },
        _ => (None, 0, None),
    };
    let seen = Seen {
        screens: SCREENS_SAID.load(Ordering::Relaxed),
        page,
        wrote: WROTE.load(Ordering::Relaxed),
        front: match hands.walk.phase {
            Phase::Confirm { .. } => answer(),
            _ => None,
        },
        target,
        rows,
        value,
        closed: CLOSED.load(Ordering::Relaxed),
    };
    let age_s = age.as_secs_f32();
    let keys: Vec<&str> = if let Phase::Redraw { step, .. } = hands.walk.phase {
        hands.walk.steps.get(step).map(|s| s.key).into_iter().collect()
    } else if hands.walk.visits.is_empty() {
        vec![changes()[hands.walk.done.min(CHANGES.len() - 1)].1]
    } else {
        BOTH.iter().map(|c| c.0).collect()
    };
    let act = hands.walk.next(seen, age_s);
    if let Some(what) = act.picture {
        picture(what, age_s);
    }
    if act.ask {
        ask();
    }
    if act.list_it {
        LIST_IT.store(true, Ordering::Relaxed);
    }
    for key in keys.iter().filter(|_| act.say) {
        tracing::info!(
            key,
            f10_shows = crate::settings::shown_in_f10(key).as_deref().unwrap_or("?"),
            wrote = seen.wrote,
            row_value = ?seen.value,
            age_s,
            "title menu walk: what F10 shows for the row's setting"
        );
    }
    let hold = if act.hold_ms == 0 { 140 } else { act.hold_ms };
    hands.until = now + Duration::from_millis(hold);
    hands.next = now + Duration::from_millis(act.wait_ms.max(50) + if act.press.is_some() { hold } else { 0 });
    if let Some(press) = act.press {
        tracing::info!(?press, age_s, ?seen, "title menu walk: a press");
        hands.held = Some(press);
    }
    act.press
}

/// Why the row is not placed, if a function is not the supported build's: `image` is
/// the mapped image, `base` the address its pointers are made for.
fn differs(image: &[u8], base: usize) -> Option<String> {
    let bytes = |rva: usize, n: usize| -> Option<&[u8]> { image.get(rva..rva.checked_add(n)?) };
    // The function the page's rows are counted in may begin with another hook's jump (a mod may
    // detour it as well): ours then goes in front of theirs (`install`).
    if bytes(COUNT_ROWS.rva, COUNT_ROWS.starts.len()) != Some(COUNT_ROWS.starts)
        && bytes(COUNT_ROWS.rva, 5).and_then(|b| callhook::jump_target(b, base + COUNT_ROWS.rva)).is_none()
    {
        return Some(format!("{} is neither the code expected at {:#x} nor another hook's jump", COUNT_ROWS.name, COUNT_ROWS.rva));
    }
    for place in
        [TEXT_OF, TEXT_FIND, TEXT_RESOLVE, TEXT_BY_HASH, REGISTER_PAGES, ROW_WROTE, RESTORE, CLOSE, REVERT, GROUP_OF, GROW, SHOW_FLAG, SHOW_NUMBER, ADD_PAGE]
    {
        if bytes(place.rva, place.starts.len()) != Some(place.starts) {
            return Some(format!("{} is not the code expected at {:#x}", place.name, place.rva));
        }
    }
    let slot = |table: usize, (index, rva): (usize, usize)| -> bool {
        bytes(table + index * 8, 8)
            .and_then(|b| b.try_into().ok())
            .is_some_and(|b: [u8; 8]| u64::from_le_bytes(b) == (base + rva) as u64)
    };
    for place in [SWITCH_DROP, SWITCH_READ, SWITCH_SHOWN, SWITCH_SHOW] {
        if !slot(SWITCH_TABLE, place) {
            return Some(format!("the switch row's function {} is not at {:#x}", place.0, place.1));
        }
    }
    for place in [SWITCH_CHANGE_DROP, SWITCH_CHANGE_WRITE] {
        if !slot(SWITCH_CHANGE_TABLE, place) {
            return Some(format!("the switch row's change function {} is not at {:#x}", place.0, place.1));
        }
    }
    if !slot(NUMBER_TABLE, NUMBER_READ)
        || !slot(NUMBER_TABLE, NUMBER_SHOW)
        || !slot(NUMBER_CHANGE_TABLE, SWITCH_CHANGE_DROP)
        || !slot(NUMBER_CHANGE_TABLE, NUMBER_CHANGE_WRITE)
    {
        return Some("the number row's read, show or change function is not where expected".to_owned());
    }
    if !slot(NUMBER_TABLE, SWITCH_DROP) || !slot(NUMBER_TABLE, SWITCH_SHOWN) {
        return Some("the number row's functions are not where expected".to_owned());
    }
    // (A row's second and third table, whose first functions give it back too.)
    if !slot(rows::TEXT_TABLE, rows::TEXT_DROP) || !slot(rows::NOTE_TABLE, rows::NOTE_DROP) {
        return Some("a row's second or third table is not where expected".to_owned());
    }
    None
}

/// Places the hooks when `LARP_TITLE_MENU` asks for them and the image is
/// the supported build; otherwise, and when a function is not the one expected,
/// nothing of the title's is changed.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    let mut words = std::env::var("LARP_TITLE_MENU").unwrap_or_default();
    if std::env::var_os("LARP_BENCH").is_some()
        && let Some(walk) = crate::settings::kept_in_the_menu_s_file(WALK_KEY)
    {
        words = format!("{words},{walk}");
    }
    let want = want_of(Some(&words));
    if !cfg!(windows) || !want.graphics || BASE.load(Ordering::Acquire) != 0 {
        return;
    }
    tracing::info!(words, "title menu: asked for");
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::warn!("title menu: not placed (its places are known for the supported build); the title's menu is as it was");
        return;
    }
    // SAFETY: the mapped image, whose headers give its size.
    let image = unsafe { std::slice::from_raw_parts(base as *const u8, crate::runtime::image_size(base)) };
    if let Some(why) = differs(image, base) {
        tracing::warn!("title menu: not placed ({why}); the title's menu is as it was");
        return;
    }
    if want.ours {
        // SAFETY: the title's functions and tables, compared just above, called as it calls them.
        unsafe {
            rows::prepare(rows::Title {
                group_of: std::mem::transmute::<usize, unsafe extern "system" fn(u64, *const [u32; 2]) -> u64>(base + GROUP_OF.rva),
                grow: std::mem::transmute::<usize, unsafe extern "system" fn(u64, u32)>(base + GROW.rva),
                show_number: std::mem::transmute::<usize, unsafe extern "system" fn(u64, i32, u64, u32)>(base + SHOW_NUMBER.rva),
                show_flag: std::mem::transmute::<usize, unsafe extern "system" fn(u64, u8, u64, u32)>(base + SHOW_FLAG.rva),
                row_wrote: std::mem::transmute::<usize, unsafe extern "system" fn(u64)>(base + ROW_WROTE.rva),
                base,
                pool: (base + ROW_POOL) as u64,
                view: crate::settings::row_view,
                set: crate::settings::row_set,
                into_copy: crate::settings::into_title_copy,
            });
        }
    }
    LOG_MODE.store(want.log, Ordering::Relaxed);
    LATE_MODE.store(want.late, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // The texts first: with them alone the title's menu is unchanged (no
    // text of the title's has a hash of ours), and without them a row
    // would have no label, so the row waits for both.
    for (place, asked) in [(TEXT_OF, text_of_asked as callhook::Before), (TEXT_FIND, text_asked as callhook::Before)] {
        // SAFETY: the caller's promise; `hook_entry` compares the start first.
        if let Err(e) = unsafe { callhook::hook_entry(base + place.rva, place.starts, asked) } {
            tracing::warn!(error = %e, "title menu: not placed ({}); the title's menu is as it was", place.name);
            return;
        }
    }
    // The table asked by hash: the path the settings menu's own texts take.
    match callhook::after_stub(by_hash_answered) {
        Ok(stub) => {
            AFTER_BY_HASH.store(stub, Ordering::Relaxed);
            // SAFETY: as above.
            if let Err(e) = unsafe { callhook::hook_entry(base + TEXT_BY_HASH.rva, TEXT_BY_HASH.starts, by_hash_asked) } {
                tracing::warn!(error = %e, "title menu: not placed ({}); the title's menu is as it was", TEXT_BY_HASH.name);
                return;
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "title menu: not placed (no stub for the text look-up); the title's menu is as it was");
            return;
        }
    }
    // SAFETY: as above.
    match unsafe { callhook::hook_entry(base + ADD_PAGE.rva, ADD_PAGE.starts, adding_page) } {
        Ok(()) => BEFORE_UI.store(true, Ordering::Relaxed),
        Err(e) => tracing::warn!(error = %e, "title menu: the graphics page goes to the end of the page list"),
    }
    match callhook::after_stub(pages_registered) {
        Ok(stub) => {
            AFTER_PAGES.store(stub, Ordering::Relaxed);
            // SAFETY: as above.
            match unsafe { callhook::hook_entry(base + REGISTER_PAGES.rva, REGISTER_PAGES.starts, registering_pages) } {
                Ok(()) => GRAPHICS_MODE.store(true, Ordering::Relaxed),
                Err(e) => tracing::warn!(error = %e, "title menu: the graphics page is not listed"),
            }
        }
        Err(e) => tracing::warn!(error = %e, "title menu: the graphics page is not listed"),
    }
    // SAFETY: as above.
    if let Err(e) = unsafe { callhook::hook_entry(base + ROW_WROTE.rva, ROW_WROTE.starts, row_wrote) } {
        tracing::warn!(error = %e, "title menu: a value changed in the title's menu is not said");
    }
    // (Without it "Restore default" on a row of ours does nothing: what the title writes goes
    // where nobody reads.)
    for (place, seen) in [(CLOSE, screen_closed as callhook::Before), (REVERT, not_saved as callhook::Before)] {
        // SAFETY: as above.
        if let Err(e) = unsafe { callhook::hook_entry(base + place.rva, place.starts, seen) } {
            tracing::warn!(error = %e, "title menu: {} is not seen", place.name);
        }
    }
    if want.walk {
        // SAFETY: as above.
        if let Err(e) = unsafe { callhook::hook_entry(base + SHOW_NUMBER.rva, SHOW_NUMBER.starts, number_shown) } {
            tracing::warn!(error = %e, "title menu: what is shown after a write is not said");
        }
    }
    let hooked = callhook::after_stub(restored).and_then(|stub| {
        AFTER_RESTORE.store(stub, Ordering::Relaxed);
        // SAFETY: as above.
        unsafe { callhook::hook_entry(base + RESTORE.rva, RESTORE.starts, restoring) }
    });
    if let Err(e) = hooked {
        tracing::warn!(error = %e, "title menu: Restore default does nothing for F10's rows");
    }
    // SAFETY: as above.
    let theirs = image.get(COUNT_ROWS.rva..COUNT_ROWS.rva + 5).and_then(|b| callhook::jump_target(b, base + COUNT_ROWS.rva));
    if let Some(theirs) = theirs {
        tracing::info!(theirs = format_args!("{theirs:#x}"), "title menu: another hook is on the page's row count (a mod loader's): ours goes in front of it");
    }
    // SAFETY: as above; the bytes there were compared: the title's own, or another hook's jump.
    let placed = unsafe {
        match theirs {
            Some(_) => callhook::hook_before_jump(base + COUNT_ROWS.rva, page_walked),
            None => callhook::hook_entry(base + COUNT_ROWS.rva, COUNT_ROWS.starts, page_walked),
        }
    };
    match placed {
        Ok(()) => {
            OWN_MODE.store(want.ours, Ordering::Relaxed);
            OWN_ALL_MODE.store(want.ours_all, Ordering::Relaxed);
            WALK_MODE.store(want.walk, Ordering::Relaxed);
            END_MODE.store(want.end, Ordering::Relaxed);
            VISITS.store(want.visits, Ordering::Relaxed);
            STEPS.store(want.steps, Ordering::Relaxed);
            tracing::info!(
                graphics = GRAPHICS_MODE.load(Ordering::Relaxed),
                ours = want.ours,
                ours_all = want.ours_all,
                late = want.late,
                walk = want.walk,
                "title menu: placed (LARP_TITLE_MENU); F10 is as it was"
            );
        }
        Err(e) => {
            // (The page is not listed either: its rows would stand there without names or limits.)
            GRAPHICS_MODE.store(false, Ordering::Relaxed);
            tracing::warn!(error = %e, "title menu: not placed; the title's menu is as it was");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A title image file as the loader maps it (its sections at their
    /// places, nothing moved), and the base its pointers are made for.
    fn mapped(file: &[u8]) -> Option<(Vec<u8>, usize)> {
        let u16_at = |at: usize| Some(u16::from_le_bytes(file.get(at..at + 2)?.try_into().ok()?) as usize);
        let u32_at = |at: usize| Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?) as usize);
        let nt = u32_at(0x3c)?;
        let (sections, optional) = (u16_at(nt + 6)?, u16_at(nt + 20)?);
        let base = u64::from_le_bytes(file.get(nt + 24 + 24..nt + 24 + 32)?.try_into().ok()?) as usize;
        let mut image = vec![0u8; u32_at(nt + 24 + 56)?];
        for s in 0..sections {
            let at = nt + 24 + optional + s * 40;
            let (to, len, from) = (u32_at(at + 12)?, u32_at(at + 16)?, u32_at(at + 20)?);
            image.get_mut(to..to + len)?.copy_from_slice(file.get(from..from + len)?);
        }
        Some((image, base))
    }

    /// With `LARP_TITLE_IMAGE=<the player's own executable>`:
    /// every place the hooks call or replace is what they expect in that
    /// file, and one changed byte is told apart. Without the variable the
    /// test says so and passes over (no file of the title's is in the tree).
    #[test]
    fn the_places_are_those_of_the_title_image_given() {
        let Some(path) = std::env::var_os("LARP_TITLE_IMAGE") else {
            eprintln!("LARP_TITLE_IMAGE is not set: the places were not compared with a title image");
            return;
        };
        let file = std::fs::read(&path).expect("the title image is read");
        let (mut image, base) = mapped(&file).expect("a PE image");
        assert_eq!(differs(&image, base), None);
        // The controls: a byte of a function's start and a pointer of the
        // switch row's table changed.
        image[COUNT_ROWS.rva] ^= 1;
        assert!(differs(&image, base).is_some_and(|why| why.contains(COUNT_ROWS.name)));
        image[COUNT_ROWS.rva] ^= 1;
        // Another hook's jump at the start of the row count (a mod loader's detour) is accepted:
        // ours goes in front of it. On any other function it is not.
        let own: Vec<u8> = image[COUNT_ROWS.rva..COUNT_ROWS.rva + 5].to_vec();
        image[COUNT_ROWS.rva..COUNT_ROWS.rva + 5].copy_from_slice(&[0xE9, 0x10, 0x20, 0x30, 0x00]);
        assert_eq!(differs(&image, base), None);
        image[COUNT_ROWS.rva..COUNT_ROWS.rva + 5].copy_from_slice(&own);
        let own: Vec<u8> = image[REGISTER_PAGES.rva..REGISTER_PAGES.rva + 5].to_vec();
        image[REGISTER_PAGES.rva..REGISTER_PAGES.rva + 5].copy_from_slice(&[0xE9, 0x10, 0x20, 0x30, 0x00]);
        assert!(differs(&image, base).is_some_and(|why| why.contains(REGISTER_PAGES.name)));
        image[REGISTER_PAGES.rva..REGISTER_PAGES.rva + 5].copy_from_slice(&own);
        image[SWITCH_TABLE + SWITCH_READ.0 * 8] ^= 1;
        assert!(differs(&image, base).is_some_and(|why| why.contains("function 7")));
    }

    #[test]
    fn the_hash_is_the_titles() {
        // The hash's known value for one letter.
        assert_eq!(joaat("a"), 0xca2e_9442);
        // Names the title's code carries: what it registers its Display and
        // Audio pages under, and the style of both (`0x1423a5590`).
        assert_eq!(joaat("display"), 0x17d8_2a47);
        assert_eq!(joaat("audio"), 0xb80c_6ae8);
        assert_eq!(PAGE_STYLE, 0xe4df_46d5);
        assert_eq!(GRAPHICS_NAME, 0xbc09_8ed9);
        assert_eq!(joaat("A"), joaat("a"));
        // The control: another text is another hash.
        assert_ne!(joaat("b"), joaat("a"));
    }

    #[test]
    fn a_text_is_made_once_and_ends_in_a_nul() {
        let heading = joaat("larp_heading_frames");
        let first = c_text(heading).unwrap();
        assert_eq!(c_text(heading), Some(first));
        // SAFETY: a leaked C string.
        let text = unsafe { std::ffi::CStr::from_ptr(first.cast()) };
        assert_eq!(text.to_str(), Ok("Frames and upscaling"));
        // The control: a hash of the title's (its Display page) is not ours.
        assert_eq!(c_text(DISPLAY_PAGE), None);
    }

    #[test]
    fn the_switch_is_off_unless_asked_for() {
        let off = Want::default();
        assert_eq!(want_of(None), off);
        assert_eq!(want_of(Some("0")), off);
        assert_eq!(want_of(Some("yes")), off);
        // The graphics page alone brings no row of ours.
        assert_eq!(want_of(Some("graphics,late,walk")), Want { graphics: true, late: true, walk: true, ..off });
        // `log` alone places nothing.
        assert_eq!(want_of(Some("log")), Want { log: true, ..off });
        // The words of the first prototype (a row and a page made by the title's own factory) are gone.
        assert_eq!(want_of(Some("1,rows,page")), off);
        // Rows of ours ask for the page they stand on; the other pages' only with the word for all.
        let ours = Want { graphics: true, ours: true, ..off };
        assert_eq!(want_of(Some(" ours ")), ours);
        assert_eq!(want_of(Some("ours-all,log")), Want { ours_all: true, log: true, ..ours });
        assert_eq!(want_of(Some("redraw")), Want { walk: true, steps: 1, ..ours });
        // A test's steps alone put no page there; with what F10's row hands over they do.
        assert_eq!(want_of(Some("step")), Want { walk: true, steps: 2, ..Want::default() });
        assert_eq!(want_of(Some("ours,step")), Want { walk: true, steps: 2, ..ours });
        assert_eq!(["graphics", "ours", "ours-all,log", "step", "log", ""].map(asks_for_the_page), [true, true, true, false, false, false]);
        assert_eq!(want_of(Some("no-yes")), Want { walk: true, visits: 1, ..ours });
        assert_eq!(want_of(Some("back")), Want { walk: true, visits: 2, ..ours });
    }

    #[test]
    fn every_row_of_the_titles_names_a_field_of_ours_once() {
        for (i, &(label, about, key)) in TITLE_ROWS.iter().enumerate() {
            let def = larp_game::settings::SETTINGS.iter().find(|s| s.key == key);
            assert!(def.is_some_and(|def| def.target.in_block()), "{key}");
            assert!(TITLE_ROWS.iter().skip(i + 1).all(|other| other.0 != label && other.2 != key), "{key}");
            assert_eq!(row_text(label).is_some(), true, "{key}");
            assert!(about == 0 || row_text(about).is_some(), "{key}");
            // None of them is a hash of ours.
            assert_eq!(own_text(label), None, "{key}");
        }
        // The page's own name falls back to ours too.
        assert_eq!(row_text(GRAPHICS_NAME), Some("Graphics"));
        // The controls: no row has hash 0 or the Display page's.
        assert_eq!(row_text(0), None);
        assert_eq!(row_text(DISPLAY_PAGE), None);
    }

    /// The title as a test has it: the settings open when entered, the
    /// graphics page is the fifth tab, a switch row writes on right and left.
    struct Title {
        seen: Seen,
        tab: u32,
        /// The row to change answers to these buttons (none: it does not change).
        changes_by: &'static [Press],
        /// The marker is on another row than the walk thinks: that one writes.
        another_row: bool,
        /// Where the rows to change stand among the rows that show.
        targets: [u32; 2],
    }

    impl Title {
        fn pressed(&mut self, press: Press, phase: Phase) {
            match (press, phase) {
                (Press::A, Phase::Find { .. } | Phase::Back { .. }) => {
                    (self.seen.screens, self.seen.page, self.tab) = (self.seen.screens + 1, 1, 0);
                }
                (Press::Next, Phase::Tabs { .. }) => {
                    self.tab += 1;
                    self.seen.page = if self.tab == 4 { GRAPHICS_PAGE } else { self.tab + 1 };
                    if self.tab == 4 {
                        (self.seen.target, self.seen.rows, self.seen.value) = (Some(self.targets[0]), 12, Some(0));
                    }
                }
                (press, Phase::Rows { .. } | Phase::Last(_)) if self.changes_by.contains(&press) => {
                    self.seen.wrote += 1;
                    if !self.another_row {
                        self.seen.value = self.seen.value.map(|v| 1 - v);
                    }
                }
                _ => {}
            }
        }
    }

    /// The walk's presses and pictures against that title, the script's answer `front`.
    fn walked(late: bool, front: Option<bool>, changes_by: &'static [Press]) -> (Vec<Press>, Vec<&'static str>, Walk, Vec<usize>) {
        walked_with(late, front, changes_by, false)
    }

    fn walked_with(
        late: bool,
        front: Option<bool>,
        changes_by: &'static [Press],
        another_row: bool,
    ) -> (Vec<Press>, Vec<&'static str>, Walk, Vec<usize>) {
        let mut walk = Walk::new(late);
        let mut title = Title { seen: Seen::default(), tab: 0, changes_by, another_row, targets: [3, 6] };
        let (mut presses, mut pictures, mut said) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..200 {
            if title.seen.target.is_some() {
                // (As the hooks see it: the place of the next row to change, none when all are behind.)
                title.seen.target = title.targets.get(walk.done).copied();
            }
            let act = walk.next(title.seen, 60.0 + i as f32 * 0.1);
            pictures.extend(act.picture);
            if act.ask {
                title.seen.front = front;
            }
            if act.say {
                said.push(presses.len());
            }
            if let Some(press) = act.press {
                presses.push(press);
                title.pressed(press, walk.phase);
            }
            if walk.phase == Phase::Done {
                break;
            }
        }
        (presses, pictures, walk, said)
    }

    #[test]
    fn the_walk_goes_to_the_graphics_page_changes_one_row_and_changes_it_back() {
        use Press::{A, Down, Left, Menu, Next, Right};
        let (presses, pictures, walk, said) = walked(false, Some(true), &[Right, Left]);
        // The pause menu, five downs, the picture judged, A; four tabs on; three rows down;
        // right and left on the first row; three more down; left and right on the second (a
        // list goes a step down first); then down to the page's last row (12 show).
        let mut expected = vec![Menu, Down, Down, Down, Down, Down, A, Next, Next, Next, Next, Down, Down, Down, Right, Left];
        expected.extend([Down, Down, Down, Left, Right]);
        expected.extend([Down; 5]);
        assert_eq!(presses, expected);
        assert_eq!(walk.phase, Phase::Done);
        for picture in ["the pause menu after five downs, before A", "the row to change, before", "the row, changed", "the row, changed back"] {
            assert!(pictures.contains(&picture), "{picture}");
        }
        // F10's value is said before the change, after it and after the change back.
        assert_eq!(said, [14, 15, 16, 19, 20, 21]);
        // A switch that right toggles and left does not move: right again puts it back.
        let (presses, ..) = walked(false, Some(true), &[Right]);
        assert_eq!(presses[14..17], [Right, Left, Right]);
        // One that only A changes: A, and A again.
        let (presses, ..) = walked(false, Some(true), &[A]);
        assert_eq!(presses[14..17], [Right, A, A]);
        // The control: a row nothing changes is left after right and A, with no press to change it back.
        let (presses, pictures, ..) = walked(false, Some(true), &[]);
        assert_eq!(presses[14..17], [Right, A, Down]);
        assert!(pictures.contains(&"the row did not change by right or by A"));
        assert!(!pictures.contains(&"the row, changed"));
        // The marker on another row than the one meant: that row's change is put back at once, and no more.
        let (presses, pictures, walk, _) = walked_with(false, Some(true), &[Right, Left], true);
        assert_eq!(presses[14..], [Right, Left]);
        assert_eq!(walk.phase, Phase::Done);
        assert!(pictures.contains(&"a row that was not meant changed"));
    }

    /// The title for a walk through visits: it asks at the end of a visit on which a row changed
    /// (`asks`), closes on any answer, and is entered again unless it is `lost`.
    fn visited(visits: &'static [Visit], asks: bool, lost: bool) -> (Vec<Press>, Vec<&'static str>, Walk) {
        let mut walk = Walk { visits, done: CHANGES.len(), ..Walk::new(false) };
        let mut title = Title { seen: Seen::default(), tab: 0, changes_by: &[Press::Right, Press::Left], another_row: false, targets: [2, 4] };
        let (mut presses, mut pictures) = (Vec::new(), Vec::new());
        for i in 0..400 {
            if matches!(walk.phase, Phase::Rows { .. }) {
                title.seen.target = visits.get(walk.visit).filter(|v| walk.changed < v.changes.len()).map(|_| [2, 4][walk.changed]);
            }
            let before = walk.phase;
            let act = walk.next(title.seen, 60.0 + i as f32 * 0.04);
            pictures.extend(act.picture);
            if act.ask {
                title.seen.front = Some(true);
            }
            if let Some(press) = act.press {
                presses.push(press);
                match before {
                    // Out: the title closes at once, or asks and closes on the answer.
                    Phase::Leave if !asks => title.seen.closed += 1,
                    Phase::Asked { .. } => title.seen.closed += 1,
                    Phase::Reenter if lost => {}
                    _ => title.pressed(press, walk.phase),
                }
            }
            if walk.phase == Phase::Done {
                break;
            }
        }
        (presses, pictures, walk)
    }

    #[test]
    fn the_walk_through_visits_answers_the_question_and_presses_only_inside_the_settings() {
        use Press::{A, B, Down, Left, Menu, Next, Right};
        let to_page = [Next, Next, Next, Next, Down, Down];
        let start = [Menu, Down, Down, Down, Down, Down, A];
        let both = [Right, Down, Down, Right];
        // Changed and not saved, entered again, changed and saved.
        let (presses, pictures, walk) = visited(NO_YES, true, false);
        let expected = [&start[..], &to_page, &both, &[B, B, A], &to_page, &both, &[B, A]].concat();
        assert_eq!(presses, expected);
        assert_eq!((walk.phase, walk.visit), (Phase::Done, 2));
        assert_eq!(pictures.iter().filter(|p| **p == "the title's question").count(), 2);
        // The way back, by a title that does not ask: no answer is pressed.
        let (presses, pictures, _) = visited(BACK, false, false);
        let expected = [&start[..], &to_page, &[Left, B, A], &to_page, &[Left, B]].concat();
        assert_eq!(presses, expected);
        assert!(!pictures.contains(&"the title's question"));
        // Not entered again (in a test run the walk pressed on beside the settings): no press more.
        let (presses, pictures, walk) = visited(NO_YES, true, true);
        let expected = [&start[..], &to_page, &both, &[B, B, A]].concat();
        assert_eq!(presses, expected);
        assert_eq!(walk.phase, Phase::Done);
        assert!(pictures.contains(&"the settings were not entered again: no more presses"));
        // Too late for a visit: nothing is changed on it.
        let mut late = Walk { visits: NO_YES, phase: Phase::Rows { at: 2, step: 0 }, ..Walk::new(false) };
        let at_row = Seen { screens: 1, page: GRAPHICS_PAGE, rows: 80, target: Some(2), value: Some(0), ..Seen::default() };
        assert_eq!(late.next(at_row, LAST_VISIT_S).press, None);
        // The rows it changes are on the page: one of ours, one of the title's.
        assert_eq!(row_label("exposure"), own_label("exposure"));
        assert_eq!(row_label("directional_shadow_quality"), 0x8916_3eb1);
        assert_eq!(row_label("no_such_row"), u32::MAX);
    }

    /// The page for a walk by steps: its two rows at 5 and 8, each at its place 2 of 0 to 3; `from` the second it is reached, `dead` if the first of them does not change.
    fn redrawn(steps: &'static [Step], rows: [&str; 2], from: f32, dead: bool) -> (Vec<Press>, Vec<&'static str>, [u8; 2]) {
        let mut walk = Walk { steps, done: CHANGES.len(), phase: Phase::Tabs { moves: 4 }, ..Walk::new(false) };
        let (places, mut values, mut marker) = ([5u32, 8], [2u8; 2], 0u32);
        let (mut presses, mut pictures, mut wrote, mut age) = (Vec::new(), Vec::new(), 0, from);
        while walk.phase != Phase::Done && presses.len() < 200 {
            let row = match walk.phase {
                Phase::Redraw { step, .. } => steps.get(step).and_then(|s| rows.iter().position(|k| *k == s.key)),
                _ => None,
            };
            let (target, value) = (row.map(|r| places[r]), row.map(|r| values[r]));
            let act = walk.next(Seen { screens: 1, page: GRAPHICS_PAGE, rows: 80, wrote, target, value, ..Seen::default() }, age);
            pictures.extend(act.picture);
            age += act.wait_ms.max(50) as f32 / 1000.0;
            if let Some(press) = act.press {
                age += if act.hold_ms == 0 { 0.14 } else { act.hold_ms as f32 / 1000.0 };
                presses.push(press);
                match press {
                    Press::Down => marker += 1,
                    Press::Up => marker -= 1,
                    _ => {
                        let on = places.iter().position(|p| *p == marker).expect("a press beside the rows meant");
                        if !dead {
                            values[on] = if press == Press::Right { values[on] + 1 } else { values[on] - 1 };
                            wrote += 1;
                        }
                    }
                }
            }
        }
        (presses, pictures, values)
    }

    #[test]
    fn the_redraw_walk_takes_two_steps_the_same_way_and_leaves_all_as_it_was() {
        let only = |presses: &[Press]| presses.iter().copied().filter(|p| !matches!(p, Press::Up | Press::Down)).collect::<Vec<_>>();
        use Press::{Left, Right};
        let rows = ["mirror_quality", "reflection_quality"];
        let (presses, pictures, values) = redrawn(REDRAW, rows, 62.0, false);
        assert_eq!(only(&presses), [Left, Left, Right, Right, Left, Right]);
        assert_eq!(presses[..5], [Press::Down; 5]);
        assert_eq!(pictures, REDRAW.iter().map(|s| s.what).chain(["every step is done"]).collect::<Vec<_>>());
        assert_eq!(values, [2; 2]);
        // Whenever the page is reached: every change begun is taken back.
        for tenth in 600..900 {
            assert_eq!(redrawn(REDRAW, rows, tenth as f32 / 10.0, false).2, [2; 2], "from {tenth}");
        }
        // A row that does not change: one press, and no more.
        assert_eq!(only(&redrawn(REDRAW, rows, 62.0, true).0), [Left]);
        // Its rows are the title's own.
        assert_eq!((row_label("mirror_quality"), row_label("reflection_quality")), (0xb96b_da6d, 0xcd67_6af6));
        // The steps on rows of ours: each one there and back, whenever the page is reached.
        let rows = ["upscaler_sharpening", "exposure"];
        let (presses, _, values) = redrawn(OWN_STEPS, rows, 62.0, false);
        assert_eq!((only(&presses), values), (vec![Right, Left, Right, Left], [2; 2]));
        for tenth in 600..900 {
            assert_eq!(redrawn(OWN_STEPS, rows, tenth as f32 / 10.0, false).2, [2; 2], "from {tenth}");
        }
        assert!(rows.iter().all(|r| row_label(r) == own_label(r)));
    }

    #[test]
    fn the_walk_enters_the_settings_only_on_a_yes_and_lists_the_page_late_only_after_its_picture() {
        use Press::{A, B, Down, Menu, Next};
        // The marker is not on Settings in the picture: no A, out of the pause menu, no more.
        let (presses, _, walk, _) = walked(false, Some(false), &[]);
        assert_eq!(presses, [Menu, Down, Down, Down, Down, Down, B]);
        assert_eq!(walk.phase, Phase::Done);
        // Nobody judges the picture: the same, 6 s later.
        let (presses, pictures, ..) = walked(false, None, &[]);
        assert_eq!(presses, [Menu, Down, Down, Down, Down, Down, B]);
        assert!(pictures.contains(&"the picture was not judged in time: the pause menu left, no more presses"));
        // `late`: the settings pictured as they are, left, entered again, then the tabs.
        let (presses, pictures, ..) = walked(true, Some(true), &[]);
        assert_eq!(presses[..12], [Menu, Down, Down, Down, Down, Down, A, B, A, Next, Next, Next]);
        assert!(pictures.contains(&"the title's settings as they are"));
        // The page may be listed from the leaving press on, not before.
        let mut walk = Walk::new(true);
        let mut listed = Vec::new();
        let mut seen = Seen::default();
        for i in 0..40 {
            let act = walk.next(seen, 60.0 + i as f32 * 0.1);
            if act.ask {
                seen.front = Some(true);
            }
            if act.press == Some(A) {
                seen.screens += 1;
            }
            if act.list_it {
                listed.push(act.press);
            }
        }
        assert_eq!(listed, [Some(B)]);
    }

    /// A hidden row's table is its class's but for "is it shown", whatever the class; asked
    /// again it is the same one, and a table of ours is not copied once more.
    #[cfg(windows)]
    #[test]
    fn a_row_of_any_class_can_be_hidden() {
        let class: Box<[u64; ROW_FUNCTIONS]> = Box::new(std::array::from_fn(|i| 0x1000 + i as u64));
        // SAFETY: tables of our own.
        unsafe {
            let ours = hidden_table(class.as_ptr() as u64).expect("a table");
            for i in 0..ROW_FUNCTIONS {
                let expected = if i == SWITCH_SHOWN.0 { not_shown as *const () as u64 } else { class[i] };
                assert_eq!(u64_at(ours + i as u64 * 8), expected, "function {i}");
            }
            assert_eq!(hidden_table(class.as_ptr() as u64), Some(ours));
            assert_eq!(hidden_table(ours), Some(ours));
            assert_eq!(hidden_table(0), None);
        }
        Box::leak(class);
    }

    #[test]
    fn what_opening_the_pause_menu_enters_is_not_taken_for_the_settings() {
        let mut walk = Walk::new(false);
        assert_eq!(walk.next(Seen::default(), 60.0).press, Some(Press::Menu));
        // The settings screen was entered while the pause menu opened: the walk goes on down the list.
        let opened = Seen { screens: 1, page: 1, ..Seen::default() };
        assert_eq!(walk.next(opened, 62.0).press, Some(Press::Down));
        // The control: entered after that, it is the entry.
        assert_eq!(walk.next(Seen { screens: 2, ..opened }, 63.0).press, None);
        assert_eq!(walk.phase, Phase::Tabs { moves: 0 });
    }

    #[test]
    fn the_walk_presses_nothing_from_the_89th_second() {
        // The control of the walks above: the same walk a second too late presses nothing.
        let mut late = Walk::new(false);
        assert_eq!(late.next(Seen::default(), 89.0).press, None);
        assert_eq!(late.next(Seen::default(), 60.0).press, None, "done stays done");
        // Before it, the first step is the pause menu's button.
        assert_eq!(Walk::new(false).next(Seen::default(), 88.9).press, Some(Press::Menu));
        // The row to change is reached too late to change it and change it back: it is left alone.
        let at_row = Seen { screens: 1, page: GRAPHICS_PAGE, rows: 76, target: Some(5), value: Some(0), ..Seen::default() };
        let mut walk = Walk { phase: Phase::Rows { at: 5, step: 0 }, ..Walk::new(false) };
        let act = walk.next(at_row, LAST_CHANGE_S);
        assert_eq!((act.press, walk.done), (None, 1));
        assert_eq!(walk.next(Seen { target: None, ..at_row }, 85.0).press, Some(Press::Down));
        // The control: a moment earlier it is changed.
        let mut walk = Walk { phase: Phase::Rows { at: 5, step: 0 }, ..Walk::new(false) };
        assert_eq!(walk.next(at_row, LAST_CHANGE_S - 0.1).press, Some(Press::Right));
        // In the middle of the rows too.
        let on_page = Seen { screens: 1, page: GRAPHICS_PAGE, rows: 76, ..Seen::default() };
        let mut walk = Walk { phase: Phase::Rows { at: 5, step: 0 }, ..Walk::new(false) };
        assert_eq!(walk.next(on_page, 88.0).press, Some(Press::Down));
        assert_eq!(walk.next(on_page, 89.2).press, None);
        assert_eq!(walk.phase, Phase::Done);
    }

    /// A fake menu: groups of rows as the title lays them out (the fields the hooks read).
    struct Fake {
        rows: Vec<Box<[u64; 16]>>,
        records: Vec<Box<[u64; 4]>>,
        bounds: Vec<Box<[u64; 3]>>,
        lists: Vec<Vec<u64>>,
        groups: Vec<[u64; 4]>,
        menu: Vec<u64>,
    }

    impl Fake {
        /// `groups`: (hash, order, rows: (label, member name hash, value, max)).
        fn new(groups: &[(u32, u32, &[(u32, u32, u32, u32)])]) -> Self {
            let mut f = Fake { rows: vec![], records: vec![], bounds: vec![], lists: vec![], groups: vec![], menu: vec![0; 0x240 / 8] };
            for &(hash, order, rows) in groups {
                let mut list = Vec::new();
                for &(label, member, value, max) in rows {
                    let mut record = Box::new([0u64; 4]);
                    record[3] = member as u64; // +0x18
                    let mut bound = Box::new([0u64; 3]);
                    bound[1] = record.as_ptr() as u64; // +8
                    let mut row = Box::new([0u64; 16]);
                    row[3] = (label as u64) << 32; // +0x1c
                    row[8] = bound.as_ptr() as u64; // +0x40
                    row[13] = value as u64; // +0x68
                    row[14] = max as u64 | 1 << 32; // +0x70, step at +0x74
                    list.push(row.as_ptr() as u64);
                    f.rows.push(row);
                    f.records.push(record);
                    f.bounds.push(bound);
                }
                f.groups.push([(rows.len() as u64) << 32, list.as_ptr() as u64, hash as u64 | (order as u64) << 32, 0]);
                f.lists.push(list);
            }
            f.menu[0x218 / 8] = (f.groups.len() as u64) << 32; // the count at +0x21c
            f.menu[0x220 / 8] = f.groups.as_ptr() as u64;
            f
        }

        fn menu(&self) -> u64 {
            self.menu.as_ptr() as u64
        }

        fn row(&self, i: usize) -> u64 {
            self.rows[i].as_ptr() as u64
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_graphics_page_is_tidied_and_other_rows_are_left() {
        let f = Fake::new(&[
            (0x9a46_cdb1, 1, &[(0x19c1_ad65, 1, 0, u32::MAX), (0x1861_e5a6, 2, 30, u32::MAX), (0x328d_c9f4, 3, 3, 3)]),
            (0xe195_934b, 2, &[(0, 0xf4e9_3d4c, 2, 3), (0, 0x1234_5678, 2, 3), (0xe0fd_16f8, 4, 0, 0)]),
            (0x28a4_3c76, 3, &[(0xff7f_05de, 5, 0, u32::MAX), (0xfb0e_70c2, 6, 2, u32::MAX), (0xfb0e_70c2, 7, 9, u32::MAX), (0x6896_de76, 8, 1, 3), (0, 0x9999_9999, 1, 3)]),
        ]);
        // The last row's label is missing and its member unknown; its place in the block names it.
        let at = larp_game::settings::SETTINGS.iter().find(|s| s.key == "imposter_quality").and_then(|s| match s.target {
            larp_game::settings::Target::Field { at, .. } => Some(at as u64),
            _ => None,
        });
        let place = f.menu().wrapping_sub(MENU_COPY) + at.expect("a field of the block");
        // SAFETY: the fake menu's own memory, laid out as the hooks read it.
        unsafe {
            (f.row(2) as *mut u32).byte_add(ITEM_CONTROL as usize).write_unaligned(0x80f3_187a);
            ((f.row(10) + ITEM_BOUND + 0x10) as *mut u64).write_unaligned(place);
            let did = tidy_rows(f.menu());
            assert_eq!(did, Tidied { hidden: 2, ranged: 2, named: 2, headings: 3, bar: 1, nameless: 2 });
            let state = |i: usize| ((f.row(i) + ITEM_STATE) as *const u8).read();
            // Hidden: the desired frame rate, the adapter, a list nobody has a name for and a row
            // without a label of a member we do not know; the others show.
            assert_eq!([0, 1, 2, 4, 6, 7, 9, 10].map(state), [0, 2, 0, 2, 2, 0, 2, 0]);
            // Whatever rows a page has: one that shows has a name.
            for i in 0..11 {
                assert!(state(i) == 2 || row_text(u32_at(f.row(i) + ITEM_LABEL)).is_some_and(|n| !n.is_empty()), "row {i}");
            }
            assert_eq!(row_text(u32_at(f.row(10) + ITEM_LABEL)), Some("Imposter quality"));
            // Ranges: anisotropic filtering 0..4, the sync interval 0..2; a value outside ours keeps the title's row as it is.
            assert_eq!([u32_at(f.row(0) + ITEM_MAX), u32_at(f.row(7) + ITEM_MAX), u32_at(f.row(8) + ITEM_MAX)], [4, 2, u32::MAX]);
            assert_eq!(u32_at(f.row(2) + ITEM_CONTROL), LIST_CONTROL);
            // The unlabelled row of a member we know has a label that gives its name; the unknown one stays unlabelled.
            let label = u32_at(f.row(3) + ITEM_LABEL);
            assert_eq!(label, unlabelled_label("texture_streaming_quality"));
            assert_eq!(row_text(label), Some("Texture streaming quality"));
            assert_eq!(u32_at(f.row(4) + ITEM_LABEL), 0);
            // The headings' orders: quality the greatest (shown first), video the least.
            let order = |g: usize| (f.groups[g][2] >> 32) as u32;
            assert_eq!([order(0), order(1), order(2)], [3, 2, 1]);
            // Where the walk finds the row to change: among the rows that show, in the arrays' order.
            assert_eq!(place_of(f.menu(), 0xe0fd_16f8), (Some(3), 7, Some(0)));
            // The control: a label no row has is nowhere, and the rows are counted all the same.
            assert_eq!(place_of(f.menu(), u32::MAX), (None, 7, None));
        }
        // Every hash of the tables is one hash only (no name given to two rows).
        let mut all: Vec<u32> = NAMED.iter().map(|n| n.0).chain(UNLABELLED.iter().map(|u| unlabelled_label(u.1))).collect();
        all.extend(TITLE_ROWS.iter().map(|r| r.0));
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n);
    }

    /// The after stub gives the function's `rax` back from the word below
    /// the return slot: what `by_hash_answered` relies on to answer with a
    /// text of ours.
    #[test]
    fn the_after_stub_keeps_rax_below_the_return_slot() {
        unsafe extern "C" fn nothing(_rax: u64, _slot: *mut u64) {}
        let stub = callhook::after_stub(nothing).expect("a stub");
        // SAFETY: the stub's own code, 47 bytes.
        let code = unsafe { std::slice::from_raw_parts(stub as *const u8, 47) };
        // sub rsp, 8; push rax; sub rsp, 30h
        assert_eq!(code[..9], [0x48, 0x83, 0xEC, 0x08, 0x50, 0x48, 0x83, 0xEC, 0x30]);
        // mov rcx, rax; lea rdx, [rsp+38h]: the slot is 8 above the pushed rax
        assert_eq!(code[15..23], [0x48, 0x89, 0xC1, 0x48, 0x8D, 0x54, 0x24, 0x38]);
        // add rsp, 30h; pop rax; ret
        assert_eq!(code[41..47], [0x48, 0x83, 0xC4, 0x30, 0x58, 0xC3]);
    }

    /// A text object as the title lays it out, and what the hook does to it.
    #[test]
    fn a_text_object_with_our_hash_gets_our_text_and_no_other_does() {
        #[repr(C, align(8))]
        struct Text([u8; 0x30]);
        let asked = |hash: u32, flags: u8| -> (u64, u8) {
            let mut text = Text([0; 0x30]);
            text.0[TEXT_HASH as usize..TEXT_HASH as usize + 4].copy_from_slice(&hash.to_le_bytes());
            text.0[TEXT_FLAGS as usize] = flags;
            let mut regs = Regs { r11: 0, r10: 0, r9: 0, r8: 0, rdx: 0, rcx: text.0.as_ptr() as u64, rax: 0, flags: 0, ret: 0 };
            // SAFETY: a text object of our own.
            unsafe { text_asked(&mut regs) };
            let at = u64::from_le_bytes(text.0[TEXT_TEXT as usize..TEXT_TEXT as usize + 8].try_into().unwrap());
            (at, text.0[TEXT_FLAGS as usize])
        };
        let heading = joaat("larp_heading_frames");
        let (at, flags) = asked(heading, TEXT_FOUND | 2);
        assert_eq!(at, c_text(heading).unwrap() as u64);
        assert_eq!(flags, 2, "found is cleared, the rest kept");
        // The controls: the title's own hash, and a text of its own under our hash.
        assert_eq!(asked(DISPLAY_PAGE, TEXT_FOUND), (0, TEXT_FOUND));
        assert_eq!(asked(heading, TEXT_OWN), (0, TEXT_OWN));
    }
}
