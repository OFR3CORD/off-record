//! A row of the layer's in the title's own settings menu (`LARP_TITLE_MENU`,
//! off by default; the supported build only, Windows only). A prototype: one
//! switch, `first_person`, under a heading of ours on the title's Display
//! page. F10 stays as it is.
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
//! What this does, at run time and with nothing of the title's in our
//! files: at the entry of the sort-and-count it has the title's factory
//! make one more switch row, bound like a switch row already on the page,
//! and then gives that row a function table of ours (the title's, with the
//! three functions that read, show and write the value replaced), our label
//! and help hashes, and a place in a group of ours. Our hashes get their
//! texts from `larp_core::i18n` where the title's text objects look theirs
//! up. The value is the settings file's, changed the way F10 changes it.
//!
//! `LARP_TITLE_MENU=page` also registers a page of ours with the title's
//! page list and puts the row there (written, not yet seen in a run).
//!
//! `LARP_TITLE_MENU=graphics` registers a page the title describes but does
//! not list: 77 members of its graphics, advanced graphics and video parts
//! name a page `0x7a62ca2d` (69 of them with a label), which is none of the
//! eight pages the console build registers. With it in the list the title
//! makes those rows itself, from its own notes, and a change there goes the
//! way every change of its menu goes. Where its text table has no text for
//! such a row's label or help, ours of the same field is given
//! ([`TITLE_ROWS`]). Written, not yet seen in a run. Words can be joined
//! with commas (`rows,graphics`).
//!
//! `log` (with any of the above) is for reading a test run: every row of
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
/// The menu registers its pages (`rcx` the menu). Hooked for `page`.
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
/// `item_factory(reference) -> item`.
const ITEM_FACTORY: Place =
    Place { name: "the item factory", rva: 0x23a_1050, starts: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48] };
/// `group_of(menu, &[hash, order]) -> group`.
const GROUP_OF: Place =
    Place { name: "the group finder", rva: 0x239_e120, starts: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48] };
/// `grow(group, rows)`.
const GROW: Place =
    Place { name: "the group's grow", rva: 0x22b_e480, starts: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec] };
/// `show_flag(field, value, to, name)`: a byte of a row and its name given to what draws it.
const SHOW_FLAG: Place =
    Place { name: "the flag's show", rva: 0x239_eee0, starts: &[0x48, 0x83, 0xec, 0x38, 0x4c, 0x89, 0xc0, 0x4c] };
/// `item_show(item, to)`: what every row shows (whether it can be changed).
const ITEM_SHOW: Place =
    Place { name: "the row's show", rva: 0x23a_3870, starts: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28] };
/// `add_page(menu, &page, name, kind, style)`: the name is the hash of the
/// page's word (`display`, `audio`, ...), the style that of `default` for
/// six of the title's eight pages.
const ADD_PAGE: Place =
    Place { name: "the page list's add", rva: 0x23a_5790, starts: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57] };

/// The switch row's function table (ten functions) and its second
/// interface's (two), with what the supported build has in the places we read or replace.
const SWITCH_TABLE: usize = 0x61c_ae80;
const SWITCH_FUNCTIONS: usize = 10;
const SWITCH_DROP: (usize, usize) = (0, 0x239_f170);
const SWITCH_READ: (usize, usize) = (7, 0x23a_39c0);
const SWITCH_SHOWN: (usize, usize) = (8, 0x23a_36d0);
const SWITCH_SHOW: (usize, usize) = (9, 0x23a_3b40);
const SWITCH_CHANGE_TABLE: usize = 0x61c_aed0;
/// The list row's class (a number shown as one of so many, with a word
/// where the title has one): its table, the same functions' places, and
/// its change interface's.
const LIST_TABLE: usize = 0x61c_aee0;
const LIST_READ: (usize, usize) = (7, 0x23a_3550);
const LIST_SHOWN: (usize, usize) = (8, 0x23a_36d0);
const LIST_SHOW: (usize, usize) = (9, 0x23a_3770);
const LIST_CHANGE_TABLE: usize = 0x61c_af30;
const LIST_CHANGE_DROP: (usize, usize) = (0, 0x23a_32a0);
const LIST_CHANGE_WRITE: (usize, usize) = (1, 0x23a_3370);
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
/// The word list's hash of a row.
const ITEM_WORDS: u64 = 0x58;
const SWITCH_CHANGE_DROP: (usize, usize) = (0, 0x23a_32a0);
const SWITCH_CHANGE_WRITE: (usize, usize) = (1, 0x23a_3910);

/// In the menu: its groups (0x20 bytes each), how many, and the page being made.
const MENU_GROUP_COUNT: u64 = 0x21c;
const MENU_GROUPS: u64 = 0x220;
const MENU_PAGE: u64 = 0x22c;
const GROUP_BYTES: u64 = 0x20;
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
/// A switch: its value, its off and on values, "is on", "can be on".
const SWITCH_VALUE: u64 = 0x68;
const SWITCH_OFF: u64 = 0x69;
const SWITCH_ON: u64 = 0x6a;
const SWITCH_IS_ON: u64 = 0x6c;
const SWITCH_CAN_BE_ON: u64 = 0x6d;
/// The names the switch's bytes are shown under.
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

/// The title's Display page, and what its registration gives besides the
/// name: the kind its changes are counted under and its style.
const DISPLAY_PAGE: u32 = 0x8cb1_18f1;
const DISPLAY_KIND: u32 = 0xc399_a717;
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
    (0x0b25_dfcf, "FSR quality (the title's)"),
    (0x1e97_cf85, "FSR sharpening (the title's)"),
    (0x6896_de76, "List of field 0x494 (no name known)"),
    (0x3e8c_994e, "List of field 0x4B0 (no name known)"),
    (0x4d02_1b51, "List of field 0x578 (no name known)"),
    (0x75c7_0485, "List of field 0x598 (no name known)"),
    (0x9c47_ea42, "List of field 0x5BC (no name known)"),
    (0x0a00_2f12, "List of field 0x5C0 (no name known)"),
    (0x8a44_6cc3, "List of field 0x5E4 (no name known)"),
    (0x24cb_1f6c, "List of field 0x5FC (no name known)"),
    (0x3df5_6743, "List of field 0x600 (no name known)"),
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
const HIDDEN: [u32; 4] = [0xff7f_05de, 0x51b0_58b3, 0x4399_8925, 0x1861_e5a6];

/// The number row's class (unsigned), for the rows of [`HIDDEN`] of it.
const NUMBER_TABLE: usize = 0x61c_ad60;
/// Its read and show functions and its change interface, as the list row's.
const NUMBER_READ: (usize, usize) = (7, 0x23a_4410);
const NUMBER_SHOW: (usize, usize) = (9, 0x23a_4590);
const NUMBER_CHANGE_TABLE: usize = 0x61c_adb0;
const NUMBER_CHANGE_WRITE: (usize, usize) = (1, 0x23a_4360);
/// How many functions a row class's table has, with its change interface's two and the last.
const ROW_FUNCTIONS: usize = 13;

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
    (0x9f90_65ee, "sharpen_enabled", "Sharpening (the title's)"),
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

/// F10's own rows in the title's menu (`ours`), in the order of the list
/// (2026-12-24). On the graphics page a heading of ours above the title's
/// (the greater order first) with what is changed most at its top, and one
/// below them for what the next start takes; on the title's UI, Camera and
/// Controller pages a heading of ours below the title's. Each: the
/// heading's name, its text, its order, the settings' keys in the order
/// shown, and the page. A key F10 has no row of in this build is passed over.
const OWN: [(&str, &str, u32, &[&str], u32); 5] = [
    (
        "larp_heading_frames",
        "Frames and upscaling",
        1000,
        &[
            "frame_generation",
            "upscaler",
            "upscaler_mode",
            "frame_rate",
            "reflex",
            "sun_shadow_rays",
            "fuller_reflections",
            "graphics_preset",
            "texture_detail",
            "exposure",
            "frame_generator",
            "fg_backend",
            "upscaler_sharpening",
            "mfg_unlocker",
        ],
        GRAPHICS_PAGE,
    ),
    (
        "larp_heading_window",
        "Window and memory (next start)",
        0,
        &["display_mode", "resolution", "stretch", "supersampling", "stream_budget", "card_budget", "nvapi_cvv", "shader_compile_speed"],
        GRAPHICS_PAGE,
    ),
    (
        "larp_heading_ui",
        "Larp",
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
    ("larp_heading_camera", "Larp", 0, &["first_person", "vehicle_auto_center"], CAMERA_PAGE),
    (
        "larp_heading_controller",
        "Larp",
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
/// The title's Camera and Controller pages.
const CAMERA_PAGE: u32 = 0xb2a8_1841;
const CONTROLLER_PAGE: u32 = 0x8555_6c49;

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
enum Own {
    Heading(&'static str),
    Label(&'static str),
    About(&'static str),
}

fn own_label(key: &str) -> u32 {
    joaat(&format!("larp_row_{key}_label"))
}

fn own_about(key: &str) -> u32 {
    joaat(&format!("larp_row_{key}_about"))
}

/// The hashes of [`OWN`], made once.
fn own_of(hash: u32) -> Option<Own> {
    static HASHES: std::sync::OnceLock<HashMap<u32, Own>> = std::sync::OnceLock::new();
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

/// The text of a hash of [`OWN`]: a heading's, or a row's name or help as
/// F10 has them. Kept for the run once made (the title holds the pointer).
fn own_text(hash: u32) -> Option<&'static str> {
    static KEPT: Mutex<Option<HashMap<u32, &'static str>>> = Mutex::new(None);
    let (own, choice) = (own_of(hash), own_choice(hash));
    if let Some(Own::Heading(text)) = own {
        return Some(text);
    }
    if own.is_none() && choice.is_none() {
        return None;
    }
    if let Some(&kept) = KEPT.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).get(&hash) {
        return Some(kept);
    }
    let text = match (own, choice) {
        (Some(Own::Label(key)), _) => crate::settings::row_view(key)?.label,
        (Some(Own::About(key)), _) => crate::settings::row_view(key)?.about,
        // A choice's name as F10 shows it.
        (_, Some((key, at))) => crate::settings::row_view(key)?.choices.into_iter().nth(at)?,
        _ => return None,
    };
    let text: &'static str = Box::leak(text.into_boxed_str());
    KEPT.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(HashMap::new).insert(hash, text);
    Some(text)
}

/// The key of a row of ours, by its label.
unsafe fn own_key(item: u64) -> Option<&'static str> {
    // SAFETY: a row's label.
    match own_of(unsafe { u32_at(item + ITEM_LABEL) }) {
        Some(Own::Label(key)) => Some(key),
        _ => None,
    }
}

/// A row of ours filled from F10's row of its key: the chosen one's value
/// ([`OWN_VALUES`]) as the row's value, between the first choice's and the
/// last one's. Gives the row's least value, the choice's place and the last place.
unsafe fn own_fill(item: u64) -> Option<(i32, i32, i32)> {
    // SAFETY: a list row's own fields.
    unsafe {
        let key = own_key(item)?;
        let (view, least) = (crate::settings::row_view(key)?, own_least(key)?);
        let (at, last) = (view.at.min(255) as i32, view.choices.len().saturating_sub(1).min(255) as i32);
        ((item + SWITCH_VALUE) as *mut i32).write_unaligned(least + at);
        ((item + LIST_LEAST) as *mut i32).write_unaligned(least);
        ((item + ITEM_MAX) as *mut i32).write_unaligned(least + last);
        ((item + LIST_LAST) as *mut i32).write_unaligned(last);
        // Shown, and fixed where the environment or the command line holds it.
        ((item + ITEM_STATE) as *mut u8).write(u8::from(view.fixed));
        Some((least, at, last))
    }
}

/// A row of ours "reads its value": the title's own first (what every list
/// row sets up), then F10's value in the place of the member's.
unsafe extern "system" fn own_read(item: u64) {
    // SAFETY: forwarded; a row of the title's list class, which this one is.
    unsafe { own_read_as(item, LIST_READ.1) }
}

/// The same for a row of ours of the number class.
unsafe extern "system" fn own_read_number(item: u64) {
    // SAFETY: forwarded; a row of the title's number class.
    unsafe { own_read_as(item, NUMBER_READ.1) }
}

unsafe fn own_read_as(item: u64, class_read: usize) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's read function of the row's class.
    unsafe {
        let read: unsafe extern "system" fn(u64) = std::mem::transmute(base + class_read);
        read(item);
        let _ = std::panic::catch_unwind(|| own_fill(item));
    }
}

/// A row of ours "is it shown": always.
unsafe extern "system" fn own_shown(item: u64) -> u8 {
    // SAFETY: as above.
    let _ = std::panic::catch_unwind(|| unsafe { own_fill(item) });
    1
}

/// A row of ours "show": what every row shows, then F10's value under the
/// list's three names (the title's own would show the member's).
unsafe extern "system" fn own_show(item: u64, to: u64) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's functions with a row and what it is shown to.
    unsafe {
        let item_show: unsafe extern "system" fn(u64, u64) = std::mem::transmute(base + ITEM_SHOW.rva);
        let show_number: unsafe extern "system" fn(u64, i32, u64, u32) = std::mem::transmute(base + SHOW_NUMBER.rva);
        item_show(item, to);
        let (least, at, last) = std::panic::catch_unwind(|| own_fill(item)).ok().flatten().unwrap_or((0, 0, 0));
        show_number(item + SWITCH_VALUE, least + at, to, NAME_VALUE);
        show_number(item + LIST_PLACE, at, to, NAME_IS_ON);
        show_number(item + LIST_LAST, last, to, NAME_CAN_BE_ON);
    }
}

/// A row of ours "the control changed the value" (`change` is the row's
/// second interface, the value 8 bytes on): F10's row takes the choice at
/// that place, by the code F10 runs. The title calls this for a change of
/// any member too: a value that is F10's already changes nothing.
unsafe extern "system" fn own_changed(change: u64) {
    let item = change.wrapping_sub(ITEM_CHANGE);
    let done = std::panic::catch_unwind(|| {
        // SAFETY: the row this interface belongs to.
        let (key, value) = unsafe { (own_key(item)?, ((item + SWITCH_VALUE) as *const i32).read_unaligned()) };
        let (view, to) = (crate::settings::row_view(key)?, value.checked_sub(own_least(key)?)?);
        if to < 0 || to as usize >= view.choices.len() || to as usize == view.at {
            return None;
        }
        let done = crate::settings::row_set(key, to as usize);
        // SAFETY: as above; a refused change shows F10's value again.
        unsafe { own_fill(item) };
        Some((key, to, done))
    });
    if let Ok(Some((key, to, done))) = done {
        // (Counted with the title's own rows' writes: a test run's walk waits for it. The
        // settings are not told as for a title row: this change is theirs already.)
        WROTE.fetch_add(1, Ordering::Relaxed);
        tracing::info!(key, to, done, "title menu: a row of ours was changed in the title's menu");
    }
}

/// F10's rows put on the graphics page just made ([`OWN`]): each a list
/// row made by the title's own factory from what one of the page's list
/// rows is bound to, then given our texts, our functions and its place.
unsafe fn add_own_rows(base: usize, menu: u64, page: u32) {
    if !OWN.iter().any(|o| o.4 == page) || (page != GRAPHICS_PAGE && !OWN_ALL_MODE.load(Ordering::Relaxed)) {
        return;
    }
    // SAFETY: the menu the title is making a page of; every function called was compared at install.
    unsafe {
        // A number row first (every page of the title's has one, and for its kind the value
        // was seen asked as the word's hash), else a list row; both show the same three numbers.
        let (mut number, mut list) = (None, None);
        each_row(menu, |item| {
            if u64_at(item) == (base + NUMBER_TABLE) as u64 {
                number = number.or(Some(item));
            } else if u64_at(item) == (base + LIST_TABLE) as u64 {
                list = list.or(Some(item));
            }
            number.is_none()
        });
        let Some((model, class, table, change)) = number
            .map(|m| (m, NUMBER_TABLE, &OWN_NUMBER_TABLE, &OWN_NUMBER_CHANGE_TABLE))
            .or(list.map(|m| (m, LIST_TABLE, &OWN_TABLE, &OWN_CHANGE_TABLE)))
        else {
            tracing::warn!(page = format_args!("{page:#x}"), "title menu: no row to model ours on; the page is as the title made it");
            return;
        };
        let bound: [u64; 3] = std::array::from_fn(|i| u64_at(model + ITEM_BOUND + i as u64 * 8));
        let factory: unsafe extern "system" fn(*const [u64; 3]) -> u64 = std::mem::transmute(base + ITEM_FACTORY.rva);
        let group_of: unsafe extern "system" fn(u64, *const [u32; 2]) -> u64 = std::mem::transmute(base + GROUP_OF.rva);
        let grow: unsafe extern "system" fn(u64, u32) = std::mem::transmute(base + GROW.rva);
        let (mut made, mut passed) = (0, 0);
        for (heading, _, order, keys, _) in OWN.iter().filter(|o| o.4 == page).copied() {
            let mut group = 0;
            for (place, key) in keys.iter().enumerate() {
                if crate::settings::row_view(key).is_none() {
                    passed += 1;
                    continue;
                }
                let item = factory(&bound);
                if !ptr_ok(item) {
                    continue;
                }
                if u64_at(item) != (base + class) as u64 {
                    drop_row(item);
                    continue;
                }
                // (The heading is made with its first row, so that none stands empty.)
                if group == 0 {
                    group = group_of(menu, &[joaat(heading), order]);
                }
                let mut items = if ptr_ok(group) { u64_at(group + GROUP_ITEMS) } else { 0 };
                if ptr_ok(group) {
                    let (room, rows) = (u32_at(group + GROUP_ROOM), u32_at(group + GROUP_ROWS));
                    if rows >= room {
                        grow(group, room + (room / 2).max(4));
                        items = u64_at(group + GROUP_ITEMS);
                    }
                }
                if !ptr_ok(group) || !ptr_ok(items) || u32_at(group + GROUP_ROWS) >= u32_at(group + GROUP_ROOM) {
                    drop_row(item);
                    continue;
                }
                // The greater order first: the list's own order.
                ((item + ITEM_ORDER) as *mut u32).write_unaligned((keys.len() - place) as u32);
                ((item + ITEM_LABEL) as *mut u32).write_unaligned(own_label(key));
                ((item + ITEM_ABOUT) as *mut u32).write_unaligned(own_about(key));
                ((item + ITEM_WORDS) as *mut u32).write_unaligned(0);
                // Drawn as a list (one of so many), whatever the row it was modelled on is drawn as.
                ((item + ITEM_CONTROL) as *mut u32).write_unaligned(LIST_CONTROL);
                for note in ITEM_NOTES {
                    ((item + note) as *mut u32).write_unaligned(0);
                }
                (item as *mut u64).write_unaligned(table.as_ptr() as u64);
                ((item + ITEM_CHANGE) as *mut u64).write_unaligned(change.as_ptr() as u64);
                own_fill(item);
                let rows = u32_at(group + GROUP_ROWS);
                ((items + u64::from(rows) * 8) as *mut u64).write_unaligned(item);
                ((group + GROUP_ROWS) as *mut u32).write_unaligned(rows + 1);
                made += 1;
            }
        }
        if first(Said::Own) {
            tracing::info!(page = format_args!("{page:#x}"), made, passed, number_class = class == NUMBER_TABLE, "title menu: F10's own rows are on the title's page");
        }
    }
}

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

/// Our names in the title's tables.
const OUR_GROUP: u32 = joaat("larp_menu_group");
const OUR_PAGE: u32 = joaat("larp_menu_page");
const OUR_LABEL: u32 = joaat("larp_setting_first_person_label");
const OUR_ABOUT: u32 = joaat("larp_setting_first_person_about");
/// Our group after the title's own on a page (theirs are 0 to 4).
const OUR_GROUP_ORDER: u32 = 1000;
/// The setting the row changes.
const KEY: &str = "first_person";

/// The text of one of our hashes; `None` for any other.
fn our_text(hash: u32) -> Option<&'static str> {
    match hash {
        OUR_GROUP | OUR_PAGE => Some("Larp"),
        OUR_LABEL => Some(larp_core::i18n::lookup("setting.first_person.label").unwrap_or("First-person view")),
        OUR_ABOUT => Some(larp_core::i18n::lookup("setting.first_person.about").unwrap_or("")),
        _ => own_text(hash),
    }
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
    /// The row (on the title's Display page unless `page`).
    row: bool,
    /// A page of ours, with the row there.
    page: bool,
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
    /// F10's own rows on the graphics page ([`OWN`]); with `graphics`.
    ours: bool,
    /// And those on the title's UI, Camera and Controller pages.
    ours_all: bool,
}

fn want_of(value: Option<&str>) -> Want {
    let mut want = Want::default();
    for word in value.unwrap_or_default().split(',').map(str::trim) {
        match word {
            "1" | "rows" | "on" => want.row = true,
            "page" => (want.row, want.page) = (true, true),
            "graphics" => want.graphics = true,
            "log" => want.log = true,
            "late" => want.late = true,
            "walk" => want.walk = true,
            "end" => (want.walk, want.end) = (true, true),
            "ours" => (want.graphics, want.ours) = (true, true),
            "ours-all" => (want.graphics, want.ours, want.ours_all) = (true, true, true),
            _ => {}
        }
    }
    want
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static PAGE_MODE: AtomicBool = AtomicBool::new(false);
static GRAPHICS_MODE: AtomicBool = AtomicBool::new(false);
static LOG_MODE: AtomicBool = AtomicBool::new(false);
static ROW_MODE: AtomicBool = AtomicBool::new(false);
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
/// Our switch row's tables: the title's, with our functions in three places.
static OUR_TABLE: [AtomicUsize; SWITCH_FUNCTIONS] = [const { AtomicUsize::new(0) }; SWITCH_FUNCTIONS];
static OUR_CHANGE_TABLE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The same for the list rows of ours ([`OWN`]).
static OWN_TABLE: [AtomicUsize; SWITCH_FUNCTIONS] = [const { AtomicUsize::new(0) }; SWITCH_FUNCTIONS];
static OWN_CHANGE_TABLE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// And for rows of ours of the number class.
static OWN_NUMBER_TABLE: [AtomicUsize; SWITCH_FUNCTIONS] = [const { AtomicUsize::new(0) }; SWITCH_FUNCTIONS];
static OWN_NUMBER_CHANGE_TABLE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// Whether rows of ours may be made at all: not while the title's factory makes them (see `install`).
const OWN_ROWS_READY: bool = false;
static OWN_MODE: AtomicBool = AtomicBool::new(false);
/// Rows of ours on the title's other pages too (`ours-all`).
static OWN_ALL_MODE: AtomicBool = AtomicBool::new(false);
/// The switch's and the number row's tables with "is it shown" answering no ([`not_shown`]):
/// what a row of [`HIDDEN`] gets, since the title asks that function again whenever it
/// draws the page (in a test run a row only marked not shown was drawn all the same).
static HIDDEN_TABLES: [[AtomicUsize; ROW_FUNCTIONS]; 2] = [const { [const { AtomicUsize::new(0) }; ROW_FUNCTIONS] }; 2];
/// A switch row seen on another page (page mode): the menu and what the row is bound to.
static SEEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Things said once.
#[derive(Clone, Copy)]
enum Said {
    NoSwitch = 2,
    OtherRow = 4,
    Text = 8,
    Changed = 16,
    Page = 32,
    NoGroup = 64,
    Hidden = 128,
    Own = 256,
}

static SAID: AtomicU8 = AtomicU8::new(0);
static PAGES_SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ROW_TEXTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static SCREENS_SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ROWS_SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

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
    Some(c_text_of(hash, our_text(hash)?))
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
    if flags & TEXT_OWN != 0 || our_text(hash).is_some() {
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
    let ours = if rax == 0 { our_text(hash).or_else(|| row_text(hash)) } else { None };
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

/// The value the row shows: the settings file's.
fn value() -> bool {
    crate::settings::switch_on(KEY).unwrap_or(false)
}

/// Our row's "read the value": the title's own first (the ranges and what
/// the row is bound to), then our value in its place.
unsafe extern "system" fn switch_read(item: u64) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's function for a row of its switch class, which ours is.
    unsafe {
        let read: unsafe extern "system" fn(u64) = std::mem::transmute(base + SWITCH_READ.1);
        read(item);
        let on = value();
        ((item + SWITCH_OFF) as *mut u8).write(0);
        ((item + SWITCH_ON) as *mut u8).write(1);
        ((item + SWITCH_VALUE) as *mut u8).write(u8::from(on));
        ((item + SWITCH_IS_ON) as *mut u8).write(u8::from(on));
        ((item + SWITCH_CAN_BE_ON) as *mut u8).write(1);
    }
}

/// Our row's "is it shown": always, and changeable.
unsafe extern "system" fn switch_shown(item: u64) -> u8 {
    // SAFETY: a row's state byte.
    unsafe { ((item + ITEM_STATE) as *mut u8).write(0) };
    1
}

/// Our row's "show": what every row shows, then our value under the
/// switch's three names (the title's own would show the member's).
unsafe extern "system" fn switch_show(item: u64, to: u64) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's functions with a row and what it is shown to.
    unsafe {
        let item_show: unsafe extern "system" fn(u64, u64) = std::mem::transmute(base + ITEM_SHOW.rva);
        let show_flag: unsafe extern "system" fn(u64, u8, u64, u32) = std::mem::transmute(base + SHOW_FLAG.rva);
        item_show(item, to);
        let on = u8::from(value());
        show_flag(item + SWITCH_VALUE, on, to, NAME_VALUE);
        show_flag(item + SWITCH_IS_ON, on, to, NAME_IS_ON);
        show_flag(item + SWITCH_CAN_BE_ON, 1, to, NAME_CAN_BE_ON);
    }
}

/// Our row's "the control changed the value" (`change` is the row's second
/// interface, the value 8 bytes on): the setting changes as from F10. The
/// title's own would write the member the row was modelled on.
unsafe extern "system" fn switch_changed(change: u64) {
    // SAFETY: the row's value byte.
    let on = unsafe { ((change + 8) as *const u8).read() } != 0;
    let done = std::panic::catch_unwind(|| crate::settings::set_switch(KEY, on)).unwrap_or(false);
    if first(Said::Changed) || !done {
        tracing::info!(key = KEY, on, done, "title menu: the row was changed in the title's menu");
    }
}

/// The first switch row in the menu's groups.
unsafe fn a_switch(base: usize, menu: u64) -> Option<u64> {
    // SAFETY: the menu's live groups, each pointer checked as read.
    unsafe {
        let groups = u64_at(menu + MENU_GROUPS);
        let count = u32_at(menu + MENU_GROUP_COUNT) as u64;
        if !ptr_ok(groups) || count > 64 {
            return None;
        }
        for g in 0..count {
            let group = groups + g * GROUP_BYTES;
            let (rows, items) = (u32_at(group + GROUP_ROWS) as u64, u64_at(group + GROUP_ITEMS));
            if !ptr_ok(items) || rows > 512 {
                continue;
            }
            for r in 0..rows {
                let item = u64_at(items + r * 8);
                if ptr_ok(item) && u64_at(item) == (base + SWITCH_TABLE) as u64 {
                    return Some(item);
                }
            }
        }
        None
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

/// What [`tidy_rows`] did to the graphics page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tidied {
    hidden: u32,
    ranged: u32,
    named: u32,
    headings: u32,
    bar: u32,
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
            let label = u32_at(item + ITEM_LABEL);
            if HIDDEN.contains(&label) {
                let base = BASE.load(Ordering::Acquire) as u64;
                // The row keeps its class's functions but for the one the title asks whether it shows.
                let class = [SWITCH_TABLE, NUMBER_TABLE].iter().position(|&c| u64_at(item) == base + c as u64);
                let hidden = HIDDEN_TABLES.iter().position(|h| u64_at(item) == h.as_ptr() as u64);
                if let Some(class) = class.filter(|_| base != 0) {
                    (item as *mut u64).write_unaligned(HIDDEN_TABLES[class].as_ptr() as u64);
                }
                if class.is_some() || hidden.is_some() || base == 0 {
                    ((item + ITEM_STATE) as *mut u8).write(2);
                    did.hidden += 1;
                }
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
            if label == 0 {
                let member = member_of(item);
                if let Some(&(_, key, _)) = UNLABELLED.iter().find(|u| u.0 == member) {
                    ((item + ITEM_LABEL) as *mut u32).write_unaligned(unlabelled_label(key));
                    did.named += 1;
                }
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

/// The rows that show in the menu's other groups than `ours`: how many
/// rows lie before ours on the page (our group is its last).
unsafe fn shown_rows(menu: u64, ours: u64) -> u32 {
    // SAFETY: the menu's live groups, each pointer checked as read.
    unsafe {
        let groups = u64_at(menu + MENU_GROUPS);
        let count = u32_at(menu + MENU_GROUP_COUNT) as u64;
        if !ptr_ok(groups) || count > 64 {
            return 0;
        }
        let mut shown = 0;
        for g in 0..count {
            let group = groups + g * GROUP_BYTES;
            let (rows, items) = (u32_at(group + GROUP_ROWS) as u64, u64_at(group + GROUP_ITEMS));
            if group == ours || !ptr_ok(items) || rows > 512 {
                continue;
            }
            for r in 0..rows {
                let item = u64_at(items + r * 8);
                if ptr_ok(item) && ((item + ITEM_STATE) as *const u8).read() != 2 {
                    shown += 1;
                }
            }
        }
        shown
    }
}

/// Gives a row back to the title's pool.
unsafe fn drop_row(item: u64) {
    // SAFETY: a row the factory has just made, in no group; its first
    // function frees it when asked to (`edx` 1).
    unsafe {
        let drop: unsafe extern "system" fn(u64, u32) -> u64 = std::mem::transmute(u64_at(u64_at(item)));
        drop(item, 1);
    }
}

/// Our row into the page the menu has just walked, if it is the one.
unsafe fn add_row(menu: u64) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !ptr_ok(menu) {
        return;
    }
    let page_mode = PAGE_MODE.load(Ordering::Relaxed);
    // SAFETY: the menu the title is making a page of; pointers checked as
    // read; every function called was compared at install.
    unsafe {
        let page = u32_at(menu + MENU_PAGE);
        LAST_PAGE.store(page, Ordering::Relaxed);
        let switch = a_switch(base, menu);
        // The first pages made are said, so that a log shows where the player was.
        if PAGES_SAID.fetch_add(1, Ordering::Relaxed) < 24 {
            tracing::info!(
                page = format_args!("{page:#x}"),
                groups = u32_at(menu + MENU_GROUP_COUNT),
                has_switch = switch.is_some(),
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
        if OWN_MODE.load(Ordering::Relaxed) {
            add_own_rows(base, menu, page);
        }
        if !ROW_MODE.load(Ordering::Relaxed) {
            return;
        }
        if page_mode && page != OUR_PAGE {
            if let Some(switch) = switch {
                SEEN[0].store(menu, Ordering::Relaxed);
                for i in 0..3 {
                    SEEN[i + 1].store(u64_at(switch + ITEM_BOUND + i as u64 * 8), Ordering::Relaxed);
                }
            }
            return;
        }
        if page != if page_mode { OUR_PAGE } else { DISPLAY_PAGE } {
            return;
        }
        let bound: [u64; 3] = match switch {
            Some(switch) => std::array::from_fn(|i| u64_at(switch + ITEM_BOUND + i as u64 * 8)),
            None if page_mode && SEEN[0].load(Ordering::Relaxed) == menu => {
                std::array::from_fn(|i| SEEN[i + 1].load(Ordering::Relaxed))
            }
            None => {
                if first(Said::NoSwitch) {
                    tracing::warn!(
                        page = format_args!("{page:#x}"),
                        "title menu: no switch row to model ours on; the title's page is as it was"
                    );
                }
                return;
            }
        };
        let factory: unsafe extern "system" fn(*const [u64; 3]) -> u64 = std::mem::transmute(base + ITEM_FACTORY.rva);
        let item = factory(&bound);
        if !ptr_ok(item) {
            return;
        }
        if u64_at(item) != (base + SWITCH_TABLE) as u64 {
            if first(Said::OtherRow) {
                tracing::warn!("title menu: the title made another kind of row; given back, the page is as it was");
            }
            drop_row(item);
            return;
        }
        let group_of: unsafe extern "system" fn(u64, *const [u32; 2]) -> u64 = std::mem::transmute(base + GROUP_OF.rva);
        let group = group_of(menu, &[OUR_GROUP, OUR_GROUP_ORDER]);
        let mut items = if ptr_ok(group) { u64_at(group + GROUP_ITEMS) } else { 0 };
        if ptr_ok(group) {
            let (room, rows) = (u32_at(group + GROUP_ROOM), u32_at(group + GROUP_ROWS));
            if rows >= room {
                let grow: unsafe extern "system" fn(u64, u32) = std::mem::transmute(base + GROW.rva);
                grow(group, room + (room / 2).max(1));
                items = u64_at(group + GROUP_ITEMS);
            }
        }
        if !ptr_ok(group) || !ptr_ok(items) || u32_at(group + GROUP_ROWS) >= u32_at(group + GROUP_ROOM) {
            if first(Said::NoGroup) {
                tracing::warn!("title menu: no group for our row; given back, the page is as it was");
            }
            drop_row(item);
            return;
        }
        // The row is ours from here: our texts, none of the notes of the
        // member it was modelled on, our functions.
        ((item + ITEM_ORDER) as *mut u32).write_unaligned(0);
        ((item + ITEM_LABEL) as *mut u32).write_unaligned(OUR_LABEL);
        ((item + ITEM_ABOUT) as *mut u32).write_unaligned(OUR_ABOUT);
        for note in ITEM_NOTES {
            ((item + note) as *mut u32).write_unaligned(0);
        }
        (item as *mut u64).write_unaligned(OUR_TABLE.as_ptr() as u64);
        ((item + ITEM_CHANGE) as *mut u64).write_unaligned(OUR_CHANGE_TABLE.as_ptr() as u64);
        switch_read(item);
        switch_shown(item);
        let rows = u32_at(group + GROUP_ROWS);
        ((items + u64::from(rows) * 8) as *mut u64).write_unaligned(item);
        ((group + GROUP_ROWS) as *mut u32).write_unaligned(rows + 1);
        if ROWS_SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::info!(
                page = format_args!("{page:#x}"),
                key = KEY,
                on = value(),
                shown_before = shown_rows(menu, group),
                "title menu: our row is on the title's page, the last of its last group"
            );
        }
    }
}

/// The title has walked a page's members and is about to sort its groups
/// and count its rows (`rcx` the menu).
unsafe extern "C" fn page_walked(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers.
    let menu = unsafe { (*regs).rcx };
    // SAFETY: the menu, on the thread that makes its page.
    let _ = std::panic::catch_unwind(|| unsafe { add_row(menu) });
}

thread_local! {
    /// The returns taken from the page registration, and its menu.
    static RETURNS: std::cell::RefCell<Vec<(u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The settings screen is entered (the menu registers its pages): said,
/// so that a log shows when the player was there.
unsafe extern "C" fn screen_entered(_regs: *mut Regs) {
    if SCREENS_SAID.fetch_add(1, Ordering::Relaxed) < 8 {
        tracing::info!("title menu: the title's settings screen is entered");
    }
}

/// A row of the title's has written its member in the menu's copy of the
/// block (the player, or a run's press, changed a value in the title's menu).
unsafe extern "C" fn row_wrote(_regs: *mut Regs) {
    // The settings follow a value changed in the title's menu (`settings::applying`).
    crate::settings::title_row_wrote();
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
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: the title's own registration with the menu it has just
        // registered its pages with, as it calls it for its Display page.
        unsafe {
            let add: unsafe extern "system" fn(u64, *const u32, u32, u32, u32) =
                std::mem::transmute(base + ADD_PAGE.rva);
            if GRAPHICS_MODE.load(Ordering::Relaxed) && !BEFORE_UI.load(Ordering::Relaxed) {
                add_graphics_page(menu);
            }
            if PAGE_MODE.load(Ordering::Relaxed) {
                add(menu, &OUR_PAGE, OUR_PAGE, DISPLAY_KIND, PAGE_STYLE);
            }
        }
    });
    if first(Said::Page) {
        tracing::info!(
            ours = PAGE_MODE.load(Ordering::Relaxed),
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
    /// Along the tabs to the graphics page.
    Tabs { moves: u32 },
    /// Down the graphics page's rows, the marker on row `at`; `step` 0 down,
    /// 1 to 7 the change of the one row and its change back.
    Rows { at: u32, step: u8 },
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
}

impl Walk {
    const fn new(late: bool) -> Self {
        Self { phase: Phase::Start, late, screens: 0, last: None, wrote: 0, value: None, by: None, done: 0 }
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
                self.phase = Phase::Tabs { moves: 0 };
                self.press(Press::A, 1100, None)
            }
            Phase::Tabs { moves } => {
                if seen.page == GRAPHICS_PAGE {
                    self.phase = Phase::Rows { at: 0, step: 0 };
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
        Hands { walk, held: None, until: now, next: now }
    });
    if hands.held.is_some() && now < hands.until {
        return hands.held;
    }
    hands.held = None;
    if now < hands.next {
        return None;
    }
    if hands.walk.phase == Phase::Start && !larp_gpu::route::world_since().is_some_and(|w| now >= w + Duration::from_secs(3)) {
        return None;
    }
    let page = LAST_PAGE.load(Ordering::Relaxed);
    let (target, rows, value) = match hands.walk.phase {
        // SAFETY: the menu whose page was made last, read between the walk's presses.
        // (A label no row has, once every change is behind: the rows are still counted.)
        Phase::Rows { .. } if page == GRAPHICS_PAGE => unsafe {
            place_of(LAST_MENU.load(Ordering::Relaxed), changes().get(hands.walk.done).map_or(u32::MAX, |c| c.0))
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
    };
    let age_s = age.as_secs_f32();
    let key = changes()[hands.walk.done.min(CHANGES.len() - 1)].1;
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
    if act.say {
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
        [TEXT_OF, TEXT_FIND, TEXT_RESOLVE, TEXT_BY_HASH, REGISTER_PAGES, ROW_WROTE, ITEM_FACTORY, GROUP_OF, GROW, SHOW_FLAG, SHOW_NUMBER, ITEM_SHOW, ADD_PAGE]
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
        || !slot(NUMBER_CHANGE_TABLE, LIST_CHANGE_DROP)
        || !slot(NUMBER_CHANGE_TABLE, NUMBER_CHANGE_WRITE)
    {
        return Some("the number row's read, show or change function is not where expected".to_owned());
    }
    if !slot(NUMBER_TABLE, SWITCH_DROP) || !slot(NUMBER_TABLE, SWITCH_SHOWN) {
        return Some("the number row's functions are not where expected".to_owned());
    }
    for place in [SWITCH_DROP, LIST_READ, LIST_SHOWN, LIST_SHOW] {
        if !slot(LIST_TABLE, place) {
            return Some(format!("the list row's function {} is not at {:#x}", place.0, place.1));
        }
    }
    for place in [LIST_CHANGE_DROP, LIST_CHANGE_WRITE] {
        if !slot(LIST_CHANGE_TABLE, place) {
            return Some(format!("the list row's change function {} is not at {:#x}", place.0, place.1));
        }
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
    let want = want_of(std::env::var("LARP_TITLE_MENU").ok().as_deref());
    if !cfg!(windows) || !(want.row || want.graphics) || BASE.load(Ordering::Acquire) != 0 {
        return;
    }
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
    // SAFETY: inside the image, compared just above.
    unsafe {
        for (i, ours) in OUR_TABLE.iter().enumerate() {
            ours.store(u64_at((base + SWITCH_TABLE + i * 8) as u64) as usize, Ordering::Relaxed);
        }
        OUR_CHANGE_TABLE[0].store(u64_at((base + SWITCH_CHANGE_TABLE) as u64) as usize, Ordering::Relaxed);
    }
    OUR_TABLE[SWITCH_READ.0].store(switch_read as *const () as usize, Ordering::Relaxed);
    OUR_TABLE[SWITCH_SHOWN.0].store(switch_shown as *const () as usize, Ordering::Relaxed);
    OUR_TABLE[SWITCH_SHOW.0].store(switch_show as *const () as usize, Ordering::Relaxed);
    OUR_CHANGE_TABLE[SWITCH_CHANGE_WRITE.0].store(switch_changed as *const () as usize, Ordering::Relaxed);
    // SAFETY: inside the image, compared just above.
    unsafe {
        for (i, ours) in OWN_TABLE.iter().enumerate() {
            ours.store(u64_at((base + LIST_TABLE + i * 8) as u64) as usize, Ordering::Relaxed);
        }
        OWN_CHANGE_TABLE[0].store(u64_at((base + LIST_CHANGE_TABLE) as u64) as usize, Ordering::Relaxed);
    }
    OWN_TABLE[LIST_READ.0].store(own_read as *const () as usize, Ordering::Relaxed);
    OWN_TABLE[LIST_SHOWN.0].store(own_shown as *const () as usize, Ordering::Relaxed);
    OWN_TABLE[LIST_SHOW.0].store(own_show as *const () as usize, Ordering::Relaxed);
    OWN_CHANGE_TABLE[LIST_CHANGE_WRITE.0].store(own_changed as *const () as usize, Ordering::Relaxed);
    // SAFETY: inside the image, compared just above.
    unsafe {
        for (i, ours) in OWN_NUMBER_TABLE.iter().enumerate() {
            ours.store(u64_at((base + NUMBER_TABLE + i * 8) as u64) as usize, Ordering::Relaxed);
        }
        OWN_NUMBER_CHANGE_TABLE[0].store(u64_at((base + NUMBER_CHANGE_TABLE) as u64) as usize, Ordering::Relaxed);
    }
    OWN_NUMBER_TABLE[NUMBER_READ.0].store(own_read_number as *const () as usize, Ordering::Relaxed);
    OWN_NUMBER_TABLE[SWITCH_SHOWN.0].store(own_shown as *const () as usize, Ordering::Relaxed);
    OWN_NUMBER_TABLE[NUMBER_SHOW.0].store(own_show as *const () as usize, Ordering::Relaxed);
    OWN_NUMBER_CHANGE_TABLE[NUMBER_CHANGE_WRITE.0].store(own_changed as *const () as usize, Ordering::Relaxed);
    // Seen in a test run: the title keeps its rows in a pool of a fixed size that
    // its own graphics page nearly fills; asked for rows of ours on top, its factory found
    // the pool empty and the title stopped itself. Until rows of ours are objects of our
    // own, the words ask for the page alone.
    if want.ours && !OWN_ROWS_READY {
        tracing::warn!("title menu: the words ours and ours-all do nothing in this version (the title's pool of rows has no room for rows of ours); the graphics page is shown without them");
    }
    OWN_MODE.store(want.ours && OWN_ROWS_READY, Ordering::Relaxed);
    OWN_ALL_MODE.store(want.ours_all && OWN_ROWS_READY, Ordering::Relaxed);
    // SAFETY: inside the image, compared just above.
    unsafe {
        for (class, table) in [SWITCH_TABLE, NUMBER_TABLE].into_iter().zip(&HIDDEN_TABLES) {
            for (i, ours) in table.iter().enumerate() {
                ours.store(u64_at((base + class + i * 8) as u64) as usize, Ordering::Relaxed);
            }
            table[SWITCH_SHOWN.0].store(not_shown as *const () as usize, Ordering::Relaxed);
        }
    }
    LOG_MODE.store(want.log, Ordering::Relaxed);
    ROW_MODE.store(want.row, Ordering::Relaxed);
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
    if want.graphics {
        // SAFETY: as above.
        match unsafe { callhook::hook_entry(base + ADD_PAGE.rva, ADD_PAGE.starts, adding_page) } {
            Ok(()) => BEFORE_UI.store(true, Ordering::Relaxed),
            Err(e) => tracing::warn!(error = %e, "title menu: the graphics page goes to the end of the page list"),
        }
    }
    if want.page || want.graphics {
        match callhook::after_stub(pages_registered) {
            Ok(stub) => {
                AFTER_PAGES.store(stub, Ordering::Relaxed);
                // SAFETY: as above.
                match unsafe { callhook::hook_entry(base + REGISTER_PAGES.rva, REGISTER_PAGES.starts, registering_pages) }
                {
                    Ok(()) => {
                        PAGE_MODE.store(want.page, Ordering::Relaxed);
                        GRAPHICS_MODE.store(want.graphics, Ordering::Relaxed);
                    }
                    Err(e) => tracing::warn!(error = %e, "title menu: no more pages; the row goes on the Display page"),
                }
            }
            Err(e) => tracing::warn!(error = %e, "title menu: no more pages; the row goes on the Display page"),
        }
    }
    if !(want.page || want.graphics) {
        // SAFETY: as above.
        if let Err(e) = unsafe { callhook::hook_entry(base + REGISTER_PAGES.rva, REGISTER_PAGES.starts, screen_entered) } {
            tracing::warn!(error = %e, "title menu: the settings screen's entry is not said");
        }
    }
    // SAFETY: as above.
    if let Err(e) = unsafe { callhook::hook_entry(base + ROW_WROTE.rva, ROW_WROTE.starts, row_wrote) } {
        tracing::warn!(error = %e, "title menu: a value changed in the title's menu is not said");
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
            WALK_MODE.store(want.walk, Ordering::Relaxed);
            END_MODE.store(want.end, Ordering::Relaxed);
            tracing::info!(
            page = PAGE_MODE.load(Ordering::Relaxed),
            graphics = GRAPHICS_MODE.load(Ordering::Relaxed),
                row = want.row,
                late = want.late,
                walk = want.walk,
                ours = want.ours,
                "title menu: placed (LARP_TITLE_MENU); F10 is as it was"
            );
        }
        Err(e) => tracing::warn!(error = %e, "title menu: not placed; the title's menu is as it was"),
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
    fn our_hashes_are_four_and_have_texts() {
        let ours = [OUR_GROUP, OUR_PAGE, OUR_LABEL, OUR_ABOUT];
        for (i, a) in ours.iter().enumerate() {
            assert!(our_text(*a).is_some());
            assert!(ours.iter().skip(i + 1).all(|b| b != a));
        }
        // The control: a hash of the title's (its Display page) is not ours.
        assert_eq!(our_text(DISPLAY_PAGE), None);
    }

    #[test]
    fn a_text_is_made_once_and_ends_in_a_nul() {
        let first = c_text(OUR_GROUP).unwrap();
        assert_eq!(c_text(OUR_GROUP), Some(first));
        // SAFETY: a leaked C string.
        let text = unsafe { std::ffi::CStr::from_ptr(first.cast()) };
        assert_eq!(text.to_str(), Ok("Larp"));
        assert_eq!(c_text(DISPLAY_PAGE), None);
    }

    #[test]
    fn the_switch_is_off_unless_asked_for() {
        let off = Want::default();
        assert_eq!(want_of(None), off);
        assert_eq!(want_of(Some("0")), off);
        assert_eq!(want_of(Some("yes")), off);
        let row = Want { row: true, ..off };
        assert_eq!(want_of(Some("1")), row);
        assert_eq!(want_of(Some(" rows ")), row);
        assert_eq!(want_of(Some("page")), Want { page: true, ..row });
        assert_eq!(want_of(Some("rows, graphics")), Want { graphics: true, ..row });
        assert_eq!(want_of(Some("page,graphics")), Want { page: true, graphics: true, ..row });
        // The graphics page alone brings no row of ours.
        assert_eq!(want_of(Some("graphics,late,walk")), Want { graphics: true, late: true, walk: true, ..off });
        // `log` alone places nothing.
        assert_eq!(want_of(Some("log")), Want { log: true, ..off });
        assert_eq!(want_of(Some("1,log")), Want { log: true, ..row });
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
            assert_eq!(our_text(label), None, "{key}");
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
                (Press::A, Phase::Find { .. }) | (Press::A, Phase::Tabs { .. }) => {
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
            (0x28a4_3c76, 3, &[(0xff7f_05de, 5, 0, u32::MAX), (0xfb0e_70c2, 6, 2, u32::MAX), (0xfb0e_70c2, 7, 9, u32::MAX)]),
        ]);
        // SAFETY: the fake menu's own memory, laid out as the hooks read it.
        unsafe {
            (f.row(2) as *mut u32).byte_add(ITEM_CONTROL as usize).write_unaligned(0x80f3_187a);
            let did = tidy_rows(f.menu());
            assert_eq!(did, Tidied { hidden: 2, ranged: 2, named: 1, headings: 3, bar: 1 });
            let state = |i: usize| ((f.row(i) + ITEM_STATE) as *const u8).read();
            // Hidden: the desired frame rate and the adapter; the others show.
            assert_eq!([state(0), state(1), state(2), state(6), state(7)], [0, 2, 0, 2, 0]);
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
            assert_eq!(place_of(f.menu(), 0xe0fd_16f8), (Some(4), 7, Some(0)));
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

    #[test]
    fn the_rows_of_ours_have_one_hash_each_and_the_user_s_order() {
        // The five changed most stand first; no key twice; every hash stands for one thing.
        assert_eq!(OWN[0].3[..4], ["frame_generation", "upscaler", "upscaler_mode", "frame_rate"]);
        assert!(OWN[0].2 > HEADINGS.iter().map(|h| h.1).max().unwrap(), "our first heading above the title's");
        assert!(OWN[1].2 < HEADINGS.iter().map(|h| h.1).min().unwrap(), "our last heading below them");
        // Fifty-seven rows on four of the title's pages; no key twice.
        let pages: Vec<u32> = OWN.iter().map(|o| o.4).collect();
        assert_eq!(pages, [GRAPHICS_PAGE, GRAPHICS_PAGE, UI_PAGE, CAMERA_PAGE, CONTROLLER_PAGE]);
        let keys: Vec<&str> = OWN.iter().flat_map(|o| o.3.iter().copied()).collect();
        assert_eq!(keys.len(), 57);
        let mut once = keys.clone();
        once.sort_unstable();
        once.dedup();
        assert_eq!(once.len(), keys.len());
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
        }
        // No value of ours is a hash we name anything else by.
        assert!(keys.iter().all(|k| own_of(own_least(k).unwrap() as u32).is_none()));
        // The control: a hash that is none of ours, and none of the title's rows we name.
        assert_eq!(own_of(0x1234_5678), None);
        assert!(TITLE_ROWS.iter().all(|r| own_of(r.0).is_none()) && NAMED.iter().all(|n| own_of(n.0).is_none()));
        // Rows of ours are not made in this version (the title's pool of rows).
        assert!(!OWN_ROWS_READY);
        // `ours` asks for the graphics page too.
        let want = want_of(Some("ours,log"));
        assert!(want.ours && want.graphics && want.log && !want.row && !want.walk);
        assert!(!want_of(Some("graphics")).ours);
        // The other pages' rows only with the word for all.
        assert!(!want.ours_all);
        let all = want_of(Some("ours-all"));
        assert!(all.ours_all && all.ours && all.graphics);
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
        let (at, flags) = asked(OUR_LABEL, TEXT_FOUND | 2);
        assert_eq!(at, c_text(OUR_LABEL).unwrap() as u64);
        assert_eq!(flags, 2, "found is cleared, the rest kept");
        // The controls: the title's own hash, and a text of its own under our hash.
        assert_eq!(asked(DISPLAY_PAGE, TEXT_FOUND), (0, TEXT_FOUND));
        assert_eq!(asked(OUR_LABEL, TEXT_OWN), (0, TEXT_OWN));
    }
}
