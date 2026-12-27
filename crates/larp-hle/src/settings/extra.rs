//! The new look's rows for what the layer reads at its start from
//! elsewhere than the settings file: the start options kept in the menu's
//! own file (read by `off-record run` before the title starts, the environment
//! and the command line going first), the mouse and camera lines of
//! `controls.ini` (read by `crate::modules::gameinput`), and NVIDIA's
//! shader heap (read at the start, set by `off-record nv-profile` as
//! Administrator).

use std::path::PathBuf;
use std::sync::Mutex;

use super::State;
use super::menu;

/// Where a start option is kept.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Store {
    /// The menu's own file, by its key.
    Menu,
    /// `controls.ini`, by its key.
    Controls,
}

/// A row the layer takes at its next start.
pub(super) struct Start {
    pub(super) key: &'static str,
    pub(super) store: Store,
    /// Its values as kept and the message key of each one's name (or the
    /// name itself when it has no key); the first is the default.
    pub(super) values: &'static [(&'static str, &'static str)],
    /// The variable or option of the command line that goes first.
    pub(super) first: Option<&'static str>,
}

const OFF_ON: &[(&str, &str)] = &[("0", "menu.choice.off"), ("1", "menu.choice.on")];
const ON_OFF: &[(&str, &str)] = &[("1", "menu.choice.on"), ("0", "menu.choice.off")];

/// KEY PRESS STRENGTH's values for LT and RT (`gameinput::strength`, percent):
/// every whole percent, full (100, as before) first. From Darner (de4dd7a0).
const KEY_STRENGTHS: &[(&str, &str)] = &[
    ("100", "100%"), ("99", "99%"), ("98", "98%"), ("97", "97%"), ("96", "96%"), ("95", "95%"), ("94", "94%"), ("93", "93%"), ("92", "92%"), ("91", "91%"),
    ("90", "90%"), ("89", "89%"), ("88", "88%"), ("87", "87%"), ("86", "86%"), ("85", "85%"), ("84", "84%"), ("83", "83%"), ("82", "82%"), ("81", "81%"),
    ("80", "80%"), ("79", "79%"), ("78", "78%"), ("77", "77%"), ("76", "76%"), ("75", "75%"), ("74", "74%"), ("73", "73%"), ("72", "72%"), ("71", "71%"),
    ("70", "70%"), ("69", "69%"), ("68", "68%"), ("67", "67%"), ("66", "66%"), ("65", "65%"), ("64", "64%"), ("63", "63%"), ("62", "62%"), ("61", "61%"),
    ("60", "60%"), ("59", "59%"), ("58", "58%"), ("57", "57%"), ("56", "56%"), ("55", "55%"), ("54", "54%"), ("53", "53%"), ("52", "52%"), ("51", "51%"),
    ("50", "50%"), ("49", "49%"), ("48", "48%"), ("47", "47%"), ("46", "46%"), ("45", "45%"), ("44", "44%"), ("43", "43%"), ("42", "42%"), ("41", "41%"),
    ("40", "40%"), ("39", "39%"), ("38", "38%"), ("37", "37%"), ("36", "36%"), ("35", "35%"), ("34", "34%"), ("33", "33%"), ("32", "32%"), ("31", "31%"),
    ("30", "30%"), ("29", "29%"), ("28", "28%"), ("27", "27%"), ("26", "26%"), ("25", "25%"), ("24", "24%"), ("23", "23%"), ("22", "22%"), ("21", "21%"),
    ("20", "20%"), ("19", "19%"), ("18", "18%"), ("17", "17%"), ("16", "16%"), ("15", "15%"), ("14", "14%"), ("13", "13%"), ("12", "12%"), ("11", "11%"),
    ("10", "10%"), ("9", "9%"), ("8", "8%"), ("7", "7%"), ("6", "6%"), ("5", "5%"), ("4", "4%"), ("3", "3%"), ("2", "2%"), ("1", "1%"),
];

/// The step keys' steps: 5 % (the default) first.
const STRENGTH_STEPS: &[(&str, &str)] = &[("5", "5%"), ("1", "1%"), ("2", "2%"), ("10", "10%"), ("20", "20%"), ("25", "25%")];

/// VIBRATION's strengths (`gameinput::vibration`, percent): every whole percent,
/// full (100, as before) first, down to 0 (none). From Darner (58987f79).
const VIBRATION_STRENGTHS: &[(&str, &str)] = &[
    ("100", "100%"), ("99", "99%"), ("98", "98%"), ("97", "97%"), ("96", "96%"), ("95", "95%"), ("94", "94%"), ("93", "93%"), ("92", "92%"), ("91", "91%"),
    ("90", "90%"), ("89", "89%"), ("88", "88%"), ("87", "87%"), ("86", "86%"), ("85", "85%"), ("84", "84%"), ("83", "83%"), ("82", "82%"), ("81", "81%"),
    ("80", "80%"), ("79", "79%"), ("78", "78%"), ("77", "77%"), ("76", "76%"), ("75", "75%"), ("74", "74%"), ("73", "73%"), ("72", "72%"), ("71", "71%"),
    ("70", "70%"), ("69", "69%"), ("68", "68%"), ("67", "67%"), ("66", "66%"), ("65", "65%"), ("64", "64%"), ("63", "63%"), ("62", "62%"), ("61", "61%"),
    ("60", "60%"), ("59", "59%"), ("58", "58%"), ("57", "57%"), ("56", "56%"), ("55", "55%"), ("54", "54%"), ("53", "53%"), ("52", "52%"), ("51", "51%"),
    ("50", "50%"), ("49", "49%"), ("48", "48%"), ("47", "47%"), ("46", "46%"), ("45", "45%"), ("44", "44%"), ("43", "43%"), ("42", "42%"), ("41", "41%"),
    ("40", "40%"), ("39", "39%"), ("38", "38%"), ("37", "37%"), ("36", "36%"), ("35", "35%"), ("34", "34%"), ("33", "33%"), ("32", "32%"), ("31", "31%"),
    ("30", "30%"), ("29", "29%"), ("28", "28%"), ("27", "27%"), ("26", "26%"), ("25", "25%"), ("24", "24%"), ("23", "23%"), ("22", "22%"), ("21", "21%"),
    ("20", "20%"), ("19", "19%"), ("18", "18%"), ("17", "17%"), ("16", "16%"), ("15", "15%"), ("14", "14%"), ("13", "13%"), ("12", "12%"), ("11", "11%"),
    ("10", "10%"), ("9", "9%"), ("8", "8%"), ("7", "7%"), ("6", "6%"), ("5", "5%"), ("4", "4%"), ("3", "3%"), ("2", "2%"), ("1", "1%"),
    ("0", "0%"),
];

/// Every start option, by its key in `LAYOUT` (`+key`).
pub(super) const STARTS: &[Start] = &[
    Start {
        key: "vehicle_auto_center",
        store: Store::Controls,
        values: &[("1", "menu.choice.on"), ("auto", "menu.choice.auto"), ("0", "menu.choice.off")],
        first: Some("LARP_VEHICLE_AUTO_CENTER"),
    },
    Start {
        key: "sensitivity",
        store: Store::Controls,
        values: &[("1", "1"), ("0.25", "0.25"), ("0.5", "0.5"), ("0.75", "0.75"), ("1.25", "1.25"), ("1.5", "1.5"), ("2", "2"), ("3", "3")],
        first: Some("LARP_MOUSE_SENS"),
    },
    Start { key: "invert_y", store: Store::Controls, values: OFF_ON, first: Some("LARP_MOUSE_INVERT_Y") },
    // KEY PRESS STRENGTH (live, kept in `controls.ini`): how hard keys press LT and RT.
    Start { key: "lt_strength", store: Store::Controls, values: KEY_STRENGTHS, first: None },
    Start { key: "rt_strength", store: Store::Controls, values: KEY_STRENGTHS, first: None },
    Start { key: "strength_step", store: Store::Controls, values: STRENGTH_STEPS, first: None },
    // VIBRATION (live, kept in `controls.ini`): the motors' strengths and the
    // switches of what makes the pads vibrate (`gameinput::vibration`).
    Start { key: "vibration_strength", store: Store::Controls, values: VIBRATION_STRENGTHS, first: None },
    Start { key: "trigger_vibration_strength", store: Store::Controls, values: VIBRATION_STRENGTHS, first: None },
    Start { key: "vibration_game", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "vibration_braking", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "vibration_traction", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "vibration_shifts", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "vibration_damage", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "vibration_crashes", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "vibration_landings", store: Store::Controls, values: ON_OFF, first: None },
    Start { key: "wheel_invert", store: Store::Controls, values: OFF_ON, first: Some("LARP_WHEEL_SCROLL_INVERT") },
    Start {
        key: "controls",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("mnk", "look.controls.mnk"), ("pad", "look.controls.pad")],
        first: Some("LARP_CONTROLS"),
    },
    Start {
        key: "prompts",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("xbox", "Xbox"), ("playstation", "PlayStation"), ("keys", "look.prompts.keys")],
        first: Some("LARP_PROMPTS"),
    },
    Start {
        key: "ds_triggers",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("1", "menu.choice.on"), ("0", "menu.choice.off")],
        first: Some("LARP_DS_TRIGGERS"),
    },
    Start {
        key: "ds_trigger_strength",
        store: Store::Menu,
        values: &[
            ("strong", "look.intensity.strong"),
            ("medium", "look.intensity.medium"),
            ("weak", "look.intensity.weak"),
            ("off", "menu.choice.off"),
        ],
        first: Some("LARP_DS_TRIGGER_STRENGTH"),
    },
    Start {
        key: "ds_lightbar",
        store: Store::Menu,
        values: &[
            ("dynamic", "look.lightbar.dynamic"),
            ("off", "menu.choice.off"),
            ("blue", "look.lightbar.blue"),
            ("red", "look.lightbar.red"),
            ("amber", "look.lightbar.amber"),
            ("magenta", "look.lightbar.magenta"),
            ("white", "look.lightbar.white"),
        ],
        first: Some("LARP_DS_LIGHTBAR"),
    },
    Start {
        key: "ds_haptics",
        store: Store::Menu,
        values: &[("auto", "menu.choice.auto"), ("1", "menu.choice.on"), ("0", "menu.choice.off")],
        first: Some("LARP_DS_HAPTICS"),
    },
    Start {
        key: "haptics_gain",
        store: Store::Menu,
        values: &[
            ("8", "+8 dB"),
            ("0", "0 dB"),
            ("4", "+4 dB"),
            ("6", "+6 dB"),
            ("10", "+10 dB"),
            ("12", "+12 dB"),
            ("14", "+14 dB"),
        ],
        first: Some("LARP_HAPTICS_GAIN_DB"),
    },
    Start { key: "mfg_unlocker", store: Store::Menu, values: OFF_ON, first: Some("LARP_MFG_UNLOCKER") },
    Start {
        key: "fg_backend",
        store: Store::Menu,
        values: &[("ngx", "look.fg_backend.larp"), ("streamline", "Streamline")],
        first: Some("LARP_FG_BACKEND"),
    },
    Start {
        key: "perf_overlay",
        store: Store::Menu,
        values: &[("0", "menu.choice.off"), ("mini", "look.perf.small"), ("1", "look.perf.medium")],
        first: Some("LARP_PERF_OVERLAY"),
    },
    Start { key: "advisor", store: Store::Menu, values: ON_OFF, first: Some("LARP_NO_ADVISOR") },
    Start {
        key: "panel_shown",
        store: Store::Menu,
        values: &[("0", "menu.choice.off"), ("mini", "look.perf.small"), ("1", "look.perf.medium")],
        first: None,
    },
    Start {
        key: "panel_scale",
        store: Store::Menu,
        values: &[("50", "50%"), ("60", "60%"), ("70", "70%"), ("80", "80%"), ("90", "90%"), ("100", "100%"), ("110", "110%"), ("120", "120%"), ("130", "130%"), ("140", "140%"), ("150", "150%")],
        first: Some("LARP_PANEL_SCALE"),
    },
    Start {
        key: "panel_corner",
        store: Store::Menu,
        values: &[
            ("top-left", "look.corner.top_left"),
            ("top-right", "look.corner.top_right"),
            ("bottom-left", "look.corner.bottom_left"),
            ("bottom-right", "look.corner.bottom_right"),
        ],
        first: Some("LARP_PANEL_CORNER"),
    },
    Start {
        key: "panel_opacity",
        store: Store::Menu,
        values: &[("50", "50%"), ("0", "0%"), ("25", "25%"), ("75", "75%"), ("100", "100%")],
        first: Some("LARP_PANEL_OPACITY"),
    },
    Start {
        key: "panel_color",
        store: Store::Menu,
        values: &[("black", "look.color.black"), ("plum", "look.color.plum"), ("graphite", "look.color.graphite"), ("navy", "look.color.navy"), ("petrol", "look.color.petrol"), ("forest", "look.color.forest"), ("wine", "look.color.wine"), ("violet", "look.color.violet"), ("brown", "look.color.brown"), ("midnight", "look.color.midnight")],
        first: Some("LARP_PANEL_COLOR"),
    },
    Start { key: "panel_small_detail", store: Store::Menu, values: ON_OFF, first: Some("LARP_PANEL_SMALL_DETAIL") },
    Start { key: "panel_gpu_temp", store: Store::Menu, values: OFF_ON, first: Some("LARP_PANEL_GPU_TEMP") },
    Start {
        key: "display_mode",
        store: Store::Menu,
        values: &[("windowed", "look.display.windowed"), ("borderless", "look.display.borderless")],
        first: Some("LARP_DISPLAY_MODE"),
    },
    Start { key: "stretch", store: Store::Menu, values: OFF_ON, first: Some("LARP_STRETCH") },
    // Supersampling (`larp_core::supersample`, Darner 3054daf6): the title's output at the
    // Resolution times the factor, filtered down to the window at the present.
    Start {
        key: "supersampling",
        store: Store::Menu,
        values: &[("0", "menu.choice.off"), ("1.25", "1.25x"), ("1.5", "1.5x"), ("2", "2x")],
        first: Some("LARP_SUPERSAMPLING"),
    },
    Start {
        key: "stream_budget",
        store: Store::Menu,
        // 2200 and 2500 MB for 6 GB cards: Darner abc58a4a (Khaled Abbas, PR #1022).
        values: &[
            ("", "menu.value.default"),
            ("2000", "2000 MB"),
            ("2200", "2200 MB"),
            ("2500", "2500 MB"),
            ("3000", "3000 MB"),
            ("4000", "4000 MB"),
            ("5000", "5000 MB"),
            ("6000", "6000 MB"),
        ],
        first: Some("--stream-budget"),
    },
    Start {
        key: "card_budget",
        store: Store::Menu,
        values: &[("", "menu.value.default"), ("4096", "4096 MB"), ("6144", "6144 MB"), ("8192", "8192 MB"), ("10240", "10240 MB"), ("12288", "12288 MB")],
        first: Some("--card-budget"),
    },
    // Shader compile speed (`larp_gpu` `make::CompileSpeed`): how many workers make
    // pipelines while loading and in play. Normal (today's counts) first.
    Start {
        key: "shader_compile_speed",
        store: Store::Menu,
        values: &[
            ("normal", "look.compile_speed.normal"),
            ("fast", "look.compile_speed.fast"),
            ("max", "look.compile_speed.max"),
        ],
        first: Some("LARP_COMPILE_SPEED"),
    },
    // Ray-traced sun shadow rays (`larp_gpu::sun_rays`): the rays a pixel's sun shadow traces.
    // Default (the layer's own count) first, then the counts `off-record run` hands over as
    // `LARP_SUN_RAYS`.
    Start {
        key: "sun_shadow_rays",
        store: Store::Menu,
        values: &[("", "menu.value.default"), ("1", "1"), ("2", "2"), ("4", "4")],
        first: Some("LARP_SUN_RAYS"),
    },
    // Fuller ray-traced reflections (apps/larp `reflections`): Off (the console's) hands nothing
    // over, On hands over `LARP_RT_REFLECTIONS=full`.
    Start { key: "fuller_reflections", store: Store::Menu, values: OFF_ON, first: Some("LARP_RT_REFLECTIONS") },
    // DLSS Ray Reconstruction (`larp_gpu::dlss::rr`): Off hands nothing over, On hands over `LARP_RR=1`.
    Start { key: "ray_reconstruction", store: Store::Menu, values: OFF_ON, first: Some("LARP_RR") },
    // The tables' constants as root constant buffers (`larp_shader::emit::rooted_constants`): default is what
    // the program asks for by itself (apps/larp `run`: them with an NVIDIA card), Off hands over
    // `LARP_ROOT_CONSTANTS=0`. For a player whose lamps or number plates flash.
    Start {
        key: "root_constants",
        store: Store::Menu,
        values: &[("", "menu.value.default"), ("0", "menu.choice.off")],
        first: Some("LARP_ROOT_CONSTANTS"),
    },
    // The title's own settings menu with its graphics page listed and named (`crate::titlemenu`),
    // a test: Off hands nothing over, On hands over `LARP_TITLE_MENU=graphics`.
    Start { key: "title_menu", store: Store::Menu, values: OFF_ON, first: Some("LARP_TITLE_MENU") },
    Start {
        key: "graphics_preset",
        store: Store::Menu,
        values: &[
            ("performance", "menu.choice.performance"),
            ("restore", "look.preset.performance.restore"),
        ],
        first: None,
    },
];

/// The rows kept in the menu's own file: each one's key and the variable or option of the command
/// line that goes first. For apps/larp's test that each is decided on for the warm list.
pub fn menu_start_rows() -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
    STARTS.iter().filter(|s| s.store == Store::Menu).map(|s| (s.key, s.first))
}

pub(super) fn start(key: &str) -> Option<usize> {
    STARTS.iter().position(|s| s.key == key)
}

/// A value's name as shown.
pub(super) fn name(text: &'static str) -> &'static str {
    larp_core::i18n::lookup(text).unwrap_or(text)
}

/// The `controls.ini` the layer reads: the first of its places that is
/// there (as `crate::modules::gameinput` looks), else one beside off-record.exe.
fn controls_path() -> PathBuf {
    let mut places = Vec::new();
    if let Ok(p) = std::env::var("LARP_CONTROLS_INI")
        && !p.trim().is_empty()
    {
        places.push(PathBuf::from(p.trim()));
    }
    let exe = std::env::current_exe().ok();
    if let Some(root) = exe.as_deref().and_then(|e| e.parent()).and_then(|p| p.parent()) {
        places.push(root.join("controls.ini"));
        places.push(root.join("data").join("7952987A").join("controls.ini"));
    }
    let beside = exe.as_deref().and_then(|e| e.parent()).map(|b| b.join("controls.ini"));
    places.extend(beside.clone());
    if let Ok(cwd) = std::env::current_dir() {
        places.push(cwd.join("controls.ini"));
    }
    places.into_iter().find(|p| p.is_file()).or(beside).unwrap_or_else(|| PathBuf::from("controls.ini"))
}

fn controls_value(key: &str) -> Option<String> {
    controls_value_at(&controls_path(), key)
}

/// `key`'s value in the `controls.ini` at `path`, decoded as the game reads
/// it (UTF-16 or a code page too).
fn controls_value_at(path: &std::path::Path, key: &str) -> Option<String> {
    controls_value_in(&crate::modules::gameinput::mouse::decode_controls(&std::fs::read(path).ok()?), key)
}

/// `key`'s value in a `controls.ini` text as the game reads it
/// (`crate::modules::gameinput::mouse`): its last line, empty values and a
/// byte order mark skipped.
fn controls_value_in(text: &str, key: &str) -> Option<String> {
    crate::modules::gameinput::mouse::parse_ini_text(text).remove(&key.to_ascii_lowercase())
}

/// `key = to` in `controls.ini`, its other lines kept.
fn set_controls_value(key: &str, to: &str) -> std::io::Result<()> {
    set_controls_value_at(&controls_path(), key, to)
}

/// `key = to` in the `controls.ini` at `path`, decoded as the game reads it
/// (UTF-16 or a code page too). A file that is there but cannot be read is
/// left as it is: written from nothing, it would lose every other line.
fn set_controls_value_at(path: &std::path::Path, key: &str, to: &str) -> std::io::Result<()> {
    let text = match std::fs::read(path) {
        Ok(bytes) => crate::modules::gameinput::mouse::decode_controls(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            tracing::warn!(path = %path.display(), %e, "controls.ini not read, so not written");
            return Err(e);
        }
    };
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            let k = l.split([';', '#']).next().unwrap_or("").split_once('=').map(|(k, _)| k.trim().to_owned());
            // (A byte order mark before the first key is kept, not taken as part of it.)
            if k.is_some_and(|k| k.trim_start_matches('\u{FEFF}').eq_ignore_ascii_case(key)) {
                found = true;
                let bom = if l.starts_with('\u{FEFF}') { "\u{FEFF}" } else { "" };
                format!("{bom}{key} = {to}")
            } else {
                l.to_owned()
            }
        })
        .collect();
    if !found {
        out.push(format!("{key} = {to}"));
    }
    let text = out.join("\r\n") + "\r\n";
    crate::heldfile::write("controls save", path, || std::fs::write(path, &text))
}

/// The index of a start option's value as kept (0, the default, when not kept).
pub(super) fn current(s: &State, i: usize) -> usize {
    if STARTS[i].key == "graphics_preset" {
        return usize::from(performance_backup_available(s));
    }
    let o = &STARTS[i];
    if o.key == "panel_shown" {
        // (What shows now: F9 changes it too.)
        return larp_gpu::overlay::perf::size() as usize;
    }
    if is_vibration(o.key) {
        return vibration_now(o, o.key);
    }
    if is_strength(o.key) {
        return nearest(o, strength_now(o.key));
    }
    if o.key == "title_menu" && fixed(i) {
        // (The environment decides: the switch shows whether it asks for the graphics page.)
        return usize::from(std::env::var("LARP_TITLE_MENU").is_ok_and(|v| crate::titlemenu::asks_for_the_page(&v)));
    }
    if o.key == "ray_reconstruction" && fixed(i) {
        // (The environment decides, a launcher's switch of its own above all: the row shows that.)
        return usize::from(std::env::var("LARP_RR").is_ok_and(|v| v == "1"));
    }
    if o.key == "fuller_reflections" && fixed(i) {
        // (The environment or the settings file's `rt_reflections` decides: the switch shows that.)
        return usize::from(std::env::var("LARP_RT_REFLECTIONS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("full")));
    }
    let kept = match o.store {
        Store::Menu => menu::value(s, o.key),
        Store::Controls => controls_value(o.key),
    };
    kept.and_then(|k| o.values.iter().position(|(v, _)| *v == k)).unwrap_or_else(|| default_of(o))
}

/// A VIBRATION row's key (`gameinput::vibration`): live, through the mouse
/// layer's `controls.ini` store.
fn is_vibration(key: &str) -> bool {
    key.starts_with("vibration_") || key == "trigger_vibration_strength"
}

/// A KEY PRESS STRENGTH row's key (`gameinput::strength`): live, through the
/// mouse layer's `controls.ini` store.
fn is_strength(key: &str) -> bool {
    matches!(key, "lt_strength" | "rt_strength" | "strength_step")
}

/// What a KEY PRESS STRENGTH row has now (percent).
fn strength_now(key: &str) -> f32 {
    use crate::modules::gameinput::strength;
    crate::modules::gameinput::mouse::ensure_loaded();
    match key {
        "lt_strength" => strength::lt(),
        "rt_strength" => strength::rt(),
        _ => strength::step(),
    }
}

/// The value a VIBRATION row has now.
fn vibration_now(o: &Start, key: &str) -> usize {
    use crate::modules::gameinput::vibration;
    crate::modules::gameinput::mouse::ensure_loaded();
    match vibration::source_of(key) {
        Some(source) => usize::from(!vibration::on(source)),
        None if key == vibration::TRIGGER_KEY => nearest(o, vibration::trigger_strength()),
        None => nearest(o, vibration::strength()),
    }
}

/// The value of `o` nearest to `now` (a number).
fn nearest(o: &Start, now: f32) -> usize {
    o.values
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let distance = |v: &str| (now - v.parse::<f32>().unwrap_or(f32::MAX)).abs();
            distance(a.0).total_cmp(&distance(b.0))
        })
        .map_or(0, |(i, _)| i)
}

/// The value an option has when the file has none: the first, but for the panels' size, whose
/// default (100 %) is in the middle so that smaller sizes come before it.
pub(super) fn default_of(o: &Start) -> usize {
    if o.key == "panel_scale" { o.values.iter().position(|(v, _)| *v == "100").unwrap_or(0) } else { 0 }
}

/// Whether what goes first (the environment, the command line) fixes the option.
pub(super) fn fixed(i: usize) -> bool {
    match STARTS[i].first {
        Some(first) if first.starts_with("--") => std::env::args().any(|a| a == first || a.starts_with(&format!("{first}="))),
        Some(var) => std::env::var_os(var).is_some_and(|v| !v.is_empty()) && !SET_BY_MENU.lock().unwrap_or_else(|e| e.into_inner()).contains(&var),
        None => false,
    }
}

/// The variables `off-record run` set from the menu's file (not fixed by the user).
static SET_BY_MENU: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Notes that `var` was set from the menu's file at the start.
pub fn set_by_menu(var: &'static str) {
    SET_BY_MENU.lock().unwrap_or_else(|e| e.into_inner()).push(var);
}

/// A start option set to its value `to` and kept.
pub(super) fn set(s: &mut State, i: usize, to: usize) {
    let o = &STARTS[i];
    let value = o.values[to].0;
    if o.key == "panel_shown" {
        // At once and not kept: the panel at the start is `perf_overlay`'s.
        larp_gpu::overlay::perf::set_size(larp_gpu::overlay::perf::Size::of(to as u32));
        println!("settings       menu: panel_shown -> {}", name(o.values[to].1));
        return;
    }
    if is_strength(o.key) {
        // At once, and kept in `controls.ini` (full and the 5 % step left out).
        match crate::modules::gameinput::mouse::set_strength_option(o.key, value.parse().unwrap_or(100.0)) {
            Ok(_) => println!("settings       menu: {} -> {}", o.key, name(o.values[to].1)),
            Err(e) => println!("settings       menu: controls.ini not written ({e})"),
        }
        return;
    }
    if is_vibration(o.key) {
        // At once, and kept in `controls.ini` (defaults left out).
        match crate::modules::gameinput::mouse::set_vibration_option(o.key, value) {
            Ok(_) => println!("settings       menu: {} -> {}", o.key, name(o.values[to].1)),
            Err(e) => println!("settings       menu: controls.ini not written ({e})"),
        }
        return;
    }
    match o.store {
        Store::Menu => menu::set_value(s, o.key, (to != default_of(o) && !value.is_empty()).then_some(value)),
        Store::Controls => {
            if let Err(e) = set_controls_value(o.key, value) {
                println!("settings       menu: controls.ini not written ({e})");
            }
        }
    }
    if o.key.starts_with("panel_") {
        // At once: the panels read it at their next painting.
        larp_gpu::overlay::panels::set(o.key, value);
        println!("settings       menu: {} -> {}", o.key, name(o.values[to].1));
        return;
    }
    if o.key == "display_mode" {
        // Also at once, as Alt+Enter does.
        let now = larp_gpu::set_borderless(value == "borderless");
        println!("settings       menu: display_mode -> {}{}", name(o.values[to].1), if now { "" } else { " at the next start" });
        return;
    }
    if o.key == "ds_trigger_strength" {
        crate::modules::gameinput::set_dualsense_trigger_intensity(value);
        println!("settings       menu: ds_trigger_strength -> {}", name(o.values[to].1));
        return;
    }
    if o.key == "ds_lightbar" {
        crate::modules::gameinput::set_dualsense_lightbar((value != "dynamic").then_some(value));
        println!("settings       menu: ds_lightbar -> {}", name(o.values[to].1));
        return;
    }
    if o.key == "ds_haptics" {
        let now = crate::modules::gameinput::set_dualsense_haptics(value);
        println!(
            "settings       menu: ds_haptics -> {}{}",
            name(o.values[to].1),
            if now { "" } else { " at the next start" }
        );
        return;
    }
    if o.key == "haptics_gain" {
        if let Ok(db) = value.parse::<f32>() {
            crate::modules::gameinput::set_dualsense_haptics_gain_db(db);
        }
        println!("settings       menu: haptics_gain -> {}", name(o.values[to].1));
        return;
    }
    println!("settings       menu: {} at the next start -> {}", o.key, name(o.values[to].1));
}

/// Alt+Enter switched the window (`larp_gpu::on_alt_enter`): the display
/// mode is kept as the menu's row keeps it, so the row shows what is on the
/// screen and the next start opens in it. Nothing is kept while the
/// environment or the command line fixes the option, as it goes first at the
/// next start anyway.
pub(super) fn alt_enter_switched(s: &mut State, borderless: bool) {
    let Some(i) = STARTS.iter().position(|o| o.key == "display_mode") else {
        return;
    };
    if fixed(i) {
        return;
    }
    let o = &STARTS[i];
    let wanted = if borderless { "borderless" } else { "windowed" };
    let to = o.values.iter().position(|(v, _)| *v == wanted).unwrap_or(0);
    if current(s, i) == to {
        return;
    }
    menu::set_value(s, o.key, (to != 0).then_some(o.values[to].0));
    println!("settings       Alt+Enter: display_mode -> {} (kept for the next start)", name(o.values[to].1));
}

const PERFORMANCE_SETTINGS: &[(&str, &str)] = &[
    ("upscaler_mode", "ultra performance"),
    ("texture_detail", "2 levels down"),
];
const PERFORMANCE_BACKUP_MARKER: &str = "performance_preset_backup";

fn performance_backup_key(key: &str) -> String {
    format!("{PERFORMANCE_BACKUP_MARKER}_{key}")
}

pub(super) fn performance_backup_available(s: &State) -> bool {
    menu::value(s, PERFORMANCE_BACKUP_MARKER).as_deref() == Some("1")
}

/// Apply only the two graphics options with a documented, direct performance
/// trade-off. Save their previous values in menu_style.ini for later restore.
pub(super) fn apply_performance_preset(s: &mut State) {
    let had_backup = performance_backup_available(s);
    let targets: Vec<(usize, &str, super::Pick)> = PERFORMANCE_SETTINGS
        .iter()
        .filter_map(|&(key, value)| {
            let index = s.opts.iter().position(|o| o.def.key == key)?;
            let opt = &s.opts[index];
            if opt.env.is_some() {
                return None;
            }
            Some((index, key, super::parse(opt.def, value)?))
        })
        .collect();

    if targets.is_empty() {
        s.menu.note = Some(larp_core::i18n::text("look.preset.performance.fixed").to_owned());
        return;
    }

    if !had_backup {
        for &(index, key, _) in &targets {
            let opt = &s.opts[index];
            let previous = opt.wanted.map_or_else(
                || "default".to_owned(),
                |i| opt.def.choices[i].text.to_owned(),
            );
            menu::set_value(s, &performance_backup_key(key), Some(&previous));
        }
        menu::set_value(s, PERFORMANCE_BACKUP_MARKER, Some("1"));
    }

    for (index, _, value) in targets {
        menu::change(s, index, value);
    }
    s.menu.note = Some(larp_core::i18n::text("look.preset.performance.applied").to_owned());
}

/// Restore the exact values captured before the first preset application.
pub(super) fn restore_performance_preset(s: &mut State) {
    if !performance_backup_available(s) {
        s.menu.note = Some(larp_core::i18n::text("look.preset.performance.no_backup").to_owned());
        return;
    }

    let previous: Vec<(usize, super::Pick)> = PERFORMANCE_SETTINGS
        .iter()
        .filter_map(|&(key, _)| {
            let value = menu::value(s, &performance_backup_key(key))?;
            let index = s.opts.iter().position(|o| o.def.key == key)?;
            Some((index, super::parse(s.opts[index].def, &value)?))
        })
        .collect();

    for (index, value) in previous {
        menu::change(s, index, value);
    }
    for &(key, _) in PERFORMANCE_SETTINGS {
        menu::set_value(s, &performance_backup_key(key), None);
    }
    menu::set_value(s, PERFORMANCE_BACKUP_MARKER, None);
    s.menu.note = Some(larp_core::i18n::text("look.preset.performance.restored").to_owned());
}

pub(super) fn toggle_performance_preset(s: &mut State) {
    if performance_backup_available(s) {
        restore_performance_preset(s);
    } else {
        apply_performance_preset(s);
    }
}

// ---------------------------------------------------------------- restart

/// Starts larp again with the same command line and ends this run. The
/// variables `off-record run` set from the menu's file are left out, so the new
/// run reads that file again. False if the new run could not be started.
pub(super) fn restart() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(std::env::args_os().skip(1));
    for var in SET_BY_MENU.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        cmd.env_remove(var);
    }
    if larp_core::leaving::has_foreign_code() {
        // As when the window is closed: the title saves, the mods end orderly, and only then does
        // the new run start and read what they wrote.
        println!("settings       menu: restarting");
        crate::modules::lifecycle::end_title(
            "restart from the menu",
            Box::new(move || crate::modules::lifecycle::start_after_us(cmd)),
        );
        return true;
    }
    match cmd.spawn() {
        Ok(_) => {
            println!("settings       menu: restarting");
            crate::modules::gameinput::shutdown();
            larp_core::leaving::leave();
            larp_core::logging::flush();
            std::process::exit(0);
        }
        Err(e) => {
            println!("settings       menu: restart not started ({e})");
            false
        }
    }
}

// ------------------------------------------------------------ shader heap

/// NVIDIA's shader heap for off-record.exe as read at the start: none if it
/// could not be read (no NVIDIA driver), else the profile's size in MiB
/// (none: the driver's default, 512).
static HEAP: Mutex<Option<Option<u32>>> = Mutex::new(None);

/// The shader heap as `off-record run` read it at the start; said in the log, as
/// device-removed reports need it (the driver's 512 MiB default is a known
/// cause of 0x887A0005, #2925).
pub fn shader_heap_is(read: Option<Option<u32>>) {
    if let Some(line) = heap_line(read) {
        println!("nvidia         {line}");
    }
    *HEAP.lock().unwrap_or_else(|e| e.into_inner()) = read;
}

/// The log's line for the heap read at the start (`None`: no NVIDIA driver,
/// nothing to say).
fn heap_line(read: Option<Option<u32>>) -> Option<String> {
    Some(match read? {
        None => "shader heap: 512 MiB, the driver's default".to_owned(),
        Some(mb) => format!("shader heap: {mb} MiB, from the driver profile"),
    })
}

pub(super) fn heap() -> Option<Option<u32>> {
    *HEAP.lock().unwrap_or_else(|e| e.into_inner())
}

/// The sizes `off-record nv-profile` sets.
pub(super) const HEAPS: [u32; 2] = [1024, 2048];

/// The heap's size asked of `off-record nv-profile` in this run, if any.
static ASKED: Mutex<Option<u32>> = Mutex::new(None);

pub(super) fn asked() -> Option<u32> {
    *ASKED.lock().unwrap_or_else(|e| e.into_inner())
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> isize;
}

/// Runs `off-record nv-profile --mb <mb>` as Administrator (Windows asks first)
/// for off-record.exe and the title's executable. True if it was started.
pub(super) fn set_heap(mb: u32) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut params = format!("nv-profile --mb {mb}");
    // `off-record run <title exe> ...`: the title's executable by its name.
    if let Some(title) = std::env::args().nth(2).as_deref().and_then(|a| std::path::Path::new(a).file_name().map(|n| n.to_string_lossy().into_owned()))
        && title.to_ascii_lowercase().ends_with(".exe")
    {
        params.push_str(&format!(" --exe \"{title}\""));
    }
    let wide = |t: &str| t.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file, params) = (wide("runas"), wide(&exe.to_string_lossy()), wide(&params));
    // SAFETY: zero-ended strings that live through the call; no window.
    let r = unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), std::ptr::null(), 0) };
    let started = r > 32;
    if started {
        *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(mb);
    }
    println!("settings       menu: shader heap {mb} MiB {}", if started { "asked as Administrator" } else { "not asked (refused)" });
    started
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The heap's size reaches the log at the start (#2925), and nothing is
    /// said without an NVIDIA driver.
    #[test]
    fn heap_line_says_the_size_and_nothing_without_an_nvidia_driver() {
        assert_eq!(heap_line(None), None);
        assert_eq!(
            heap_line(Some(None)).as_deref(),
            Some("shader heap: 512 MiB, the driver's default")
        );
        assert_eq!(heap_line(Some(Some(2048))).as_deref(), Some("shader heap: 2048 MiB, from the driver profile"));
    }

    /// A start option toggled in a UTF-16 controls.ini (PowerShell 5's `>`)
    /// changes its line and keeps the others, instead of writing a file of
    /// that one line.
    #[test]
    fn a_toggle_in_a_utf16_controls_ini_keeps_its_other_lines() {
        let dir = std::env::temp_dir().join(format!("larp-extra-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("controls.ini");
        let text = "jump = E\r\nkeyboard_driving = 0\r\nsensitivity = 2\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&path, bytes).expect("the file written");
        set_controls_value_at(&path, "keyboard_driving", "1").expect("written");
        let after = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            after,
            "jump = E\r\nkeyboard_driving = 1\r\nsensitivity = 2\r\n"
        );
    }

    /// A start option's row reads a UTF-16 controls.ini, and a first key
    /// after a UTF-8 byte order mark, as the game does: the value in the
    /// file, not the default.
    #[test]
    fn a_row_reads_its_value_from_a_utf16_or_bom_controls_ini() {
        let dir = std::env::temp_dir().join(format!("larp-extra-read16-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let wide = dir.join("wide.ini");
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend("jump = E\r\nsensitivity = 2\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&wide, bytes).expect("the file written");
        let bom = dir.join("bom.ini");
        std::fs::write(&bom, "\u{FEFF}sensitivity = 1.5\r\njump = E\r\n").expect("the file written");
        let (from_wide, from_bom) = (controls_value_at(&wide, "sensitivity"), controls_value_at(&bom, "sensitivity"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(from_wide.as_deref(), Some("2"));
        assert_eq!(from_bom.as_deref(), Some("1.5"));
    }

    /// A key on the first line of a controls.ini saved as UTF-8 with a byte
    /// order mark is changed in place, not written a second time at the end.
    #[test]
    fn a_toggle_of_the_first_key_after_a_bom_changes_that_line() {
        let dir = std::env::temp_dir().join(format!("larp-extra-bom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("controls.ini");
        std::fs::write(&path, "\u{FEFF}sensitivity = 2\r\njump = E\r\n").expect("the file written");
        set_controls_value_at(&path, "sensitivity", "3").expect("written");
        let after = std::fs::read_to_string(&path).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after, "\u{FEFF}sensitivity = 3\r\njump = E\r\n");
    }

    /// A missing controls.ini is made with the one line; one that is there
    /// but cannot be read (here a folder by that name) is not written over.
    #[test]
    fn a_controls_ini_that_cannot_be_read_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("larp-extra-unread-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("folder.ini")).expect("a scratch folder");
        let missing = dir.join("missing.ini");
        set_controls_value_at(&missing, "keyboard_driving", "1").expect("made");
        let made = std::fs::read_to_string(&missing).unwrap_or_default();
        let refused = set_controls_value_at(&dir.join("folder.ini"), "keyboard_driving", "1");
        let still_a_folder = dir.join("folder.ini").is_dir();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(made, "keyboard_driving = 1\r\n");
        assert!(refused.is_err());
        assert!(still_a_folder);
    }

    #[test]
    fn performance_preset_only_uses_known_picture_settings() {
        for &(key, value) in PERFORMANCE_SETTINGS {
            let setting = larp_game::settings::SETTINGS
                .iter()
                .find(|setting| setting.key == key)
                .unwrap();
            assert_eq!(
                setting.page,
                larp_game::settings::Page::Picture,
                "{key} must remain a tested picture setting"
            );
            assert!(super::super::parse(setting, value).is_some(), "{key} must offer {value}");
        }
    }

    /// Alt+Enter keeps the mode it switched to in the menu's file, the way
    /// the menu's row does: borderless written, windowed (the default) taken
    /// out, and a switch to what is already kept writes nothing.
    #[test]
    fn alt_enter_keeps_the_display_mode_for_the_next_start() {
        if fixed(STARTS.iter().position(|o| o.key == "display_mode").expect("display_mode")) {
            return; // LARP_DISPLAY_MODE set where the tests run: the option is fixed
        }
        let dir = std::env::temp_dir().join(format!("larp-extra-alt-enter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: Vec::new(),
            menu: super::super::menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        let kept = |s: &State| menu::value(s, "display_mode");
        alt_enter_switched(&mut s, true);
        let after_on = kept(&s);
        let file_on = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        alt_enter_switched(&mut s, true);
        let after_again = kept(&s);
        alt_enter_switched(&mut s, false);
        let after_off = kept(&s);
        let file_off = std::fs::read_to_string(dir.join("menu_style.ini")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after_on.as_deref(), Some("borderless"));
        assert!(file_on.contains("display_mode = borderless"), "{file_on:?}");
        assert_eq!(after_again.as_deref(), Some("borderless"));
        assert_eq!(after_off, None);
        assert!(!file_off.contains("display_mode"), "{file_off:?}");
    }

    #[test]
    fn a_controls_row_shows_the_value_the_game_reads() {
        // `crate::modules::gameinput::mouse` takes a key's last line, skips
        // empty values and a byte order mark; the row must show the same.
        let text = "\u{FEFF}sensitivity = 2\ninvert_y = 1\nINVERT_Y = 0\nwheel_invert = 1\nwheel_invert =\n";
        assert_eq!(controls_value_in(text, "sensitivity").as_deref(), Some("2"));
        assert_eq!(controls_value_in(text, "invert_y").as_deref(), Some("0"));
        assert_eq!(controls_value_in(text, "wheel_invert").as_deref(), Some("1"));
        assert_eq!(controls_value_in(text, "vehicle_auto_center"), None);
    }

    /// KEY PRESS STRENGTH's rows: kept in `controls.ini`, full (and the 5 % step)
    /// first, every value one the file reads back as itself, and the row shows
    /// the value nearest to what the step keys set. From Darner (de4dd7a0).
    #[test]
    fn the_key_strength_rows_offer_full_first_and_values_the_file_reads_back() {
        use crate::modules::gameinput::strength;
        for key in ["lt_strength", "rt_strength", "strength_step"] {
            let o = STARTS.iter().find(|o| o.key == key).expect("a row");
            assert_eq!(o.store, Store::Controls, "{key}");
            assert!(o.first.is_none(), "{key}: no variable");
            assert!(is_strength(key));
            let read: fn(&str) -> Option<f32> = if key == "strength_step" { strength::parse_step } else { strength::parse };
            for (v, name) in o.values {
                let n = read(v).unwrap_or_else(|| panic!("{key} = {v}"));
                assert_eq!(strength::text(n), *v);
                assert_eq!(strength::shown(n), *name);
            }
            for name in ["label", "about"] {
                let text = format!("look.start.{key}.{name}");
                assert!(larp_core::i18n::lookup(&text).is_some(), "{text} has no text");
            }
        }
        let lt = STARTS.iter().find(|o| o.key == "lt_strength").unwrap();
        assert_eq!(lt.values[0].0, "100");
        assert_eq!(lt.values[nearest(lt, 60.0)].0, "60");
        assert_eq!(lt.values[nearest(lt, 1.0)].0, "1");
        assert_eq!(lt.values[nearest(lt, 46.2)].0, "46");
        assert_eq!(lt.values.len(), 100);
        let step = STARTS.iter().find(|o| o.key == "strength_step").unwrap();
        assert_eq!(step.values[0].0, "5");
        assert_eq!(step.values[nearest(step, 10.0)].0, "10");
        assert!(larp_core::i18n::lookup("look.section.key_strength").is_some());
        assert!(larp_core::i18n::format("look.strength.note", &[&"60%", &"75%"]).contains("60%"));
    }

    /// VIBRATION's rows: kept in `controls.ini` with no variable, the defaults
    /// (100 %, on) first, every strength one the file reads back as itself, and
    /// a switch row for each switch `gameinput::vibration` has. From Darner.
    #[test]
    fn the_vibration_rows_offer_the_defaults_first_and_values_the_file_reads_back() {
        use crate::modules::gameinput::vibration;
        for key in [vibration::STRENGTH_KEY, vibration::TRIGGER_KEY] {
            let o = STARTS.iter().find(|o| o.key == key).expect("a row");
            assert_eq!(o.store, Store::Controls, "{key}");
            assert!(o.first.is_none(), "{key}: no variable");
            assert_eq!(o.values[0].0, "100");
            assert_eq!(o.values.len(), 101, "{key}: 0 to 100 in steps of 1");
            for (v, name) in o.values {
                let n = vibration::parse(v).unwrap_or_else(|| panic!("{key} = {v}"));
                assert_eq!(vibration::text(n), *v);
                assert_eq!(format!("{v}%"), *name);
            }
            assert_eq!(o.values[nearest(o, 0.0)].0, "0");
            assert_eq!(o.values[nearest(o, 37.0)].0, "37");
        }
        for (_, key) in vibration::SOURCES {
            let o = STARTS.iter().find(|o| o.key == key).unwrap_or_else(|| panic!("{key}: a row"));
            assert_eq!(o.store, Store::Controls, "{key}");
            assert!(o.first.is_none(), "{key}: no variable");
            assert_eq!(o.values, ON_OFF, "{key}: on (as before) first");
            assert_eq!(vibration::parse_switch(o.values[1].0), Some(false));
            assert!(is_vibration(key));
        }
        let keys = [vibration::STRENGTH_KEY, vibration::TRIGGER_KEY].into_iter().chain(vibration::SOURCES.iter().map(|(_, k)| *k));
        for key in keys {
            for name in ["label", "about"] {
                let text = format!("look.start.{key}.{name}");
                assert!(larp_core::i18n::lookup(&text).is_some(), "{text} has no text");
            }
        }
        assert!(larp_core::i18n::lookup("look.section.vibration").is_some());
    }

    #[test]
    fn every_start_option_has_a_default_first_and_distinct_values() {
        for o in STARTS {
            let mut seen: Vec<&str> = Vec::new();
            for (v, _) in o.values {
                assert!(!seen.contains(v), "{}: {v} twice", o.key);
                seen.push(v);
            }
        }
    }

    /// Darner abc58a4a (Khaled Abbas, PR #1022, GPL-3.0-or-later).
    #[test]
    fn stream_budget_offers_mid_6gb_options() {
        let i = start("stream_budget").expect("stream_budget");
        let vals: Vec<&str> = STARTS[i].values.iter().map(|&(v, _)| v).collect();
        assert_eq!(vals, ["", "2000", "2200", "2500", "3000", "4000", "5000", "6000"]);
    }

    /// Shader compile speed: Normal first (today's counts), then the words
    /// `off-record run` hands over as `LARP_COMPILE_SPEED` and `make::CompileSpeed`
    /// reads; every value has a name, the row a label, help and a section.
    #[test]
    fn shader_compile_speed_offers_normal_first_then_fast_and_max() {
        let i = start("shader_compile_speed").expect("shader_compile_speed");
        let o = &STARTS[i];
        let vals: Vec<&str> = o.values.iter().map(|&(v, _)| v).collect();
        assert_eq!(vals, ["normal", "fast", "max"]);
        assert_eq!((o.store, o.first, default_of(o)), (Store::Menu, Some("LARP_COMPILE_SPEED"), 0));
        for &(_, text) in o.values {
            assert!(larp_core::i18n::lookup(text).is_some(), "{text}");
        }
        for key in ["look.start.shader_compile_speed.label", "look.start.shader_compile_speed.about", "look.section.shaders"] {
            assert!(larp_core::i18n::lookup(key).is_some(), "{key}");
        }
    }

    /// The title's own menu with the graphics page: a switch, Off first, with a label and help that
    /// say it is a test, whose rows stand there, that a change stays, and that the next start takes it.
    #[test]
    fn title_menu_is_a_test_switch_that_is_off_first() {
        let o = &STARTS[start("title_menu").expect("title_menu")];
        assert_eq!(o.values, OFF_ON);
        assert_eq!((o.store, o.first, default_of(o)), (Store::Menu, Some("LARP_TITLE_MENU"), 0));
        assert_eq!(larp_core::i18n::lookup("look.start.title_menu.label"), Some("Settings inside the game's own menu (test)"));
        let about = larp_core::i18n::lookup("look.start.title_menu.about").expect("its help");
        assert!(about.contains("next start") && about.contains("F10's own") && about.contains("stay"), "{about}");
    }

    /// Fuller ray-traced reflections: a switch, Off (the console's picture) first; the row has a
    /// label and help and stands beside the sun shadow rays.
    #[test]
    fn fuller_reflections_is_a_switch_that_is_off_first() {
        let o = &STARTS[start("fuller_reflections").expect("fuller_reflections")];
        assert_eq!(o.values, OFF_ON);
        assert_eq!((o.store, o.first, default_of(o)), (Store::Menu, Some("LARP_RT_REFLECTIONS"), 0));
        assert_eq!(larp_core::i18n::lookup("look.start.fuller_reflections.label"), Some("Fuller ray-traced reflections"));
        let about = larp_core::i18n::lookup("look.start.fuller_reflections.about").expect("its help");
        assert!(about.contains("next start"), "{about}");
    }

    /// Ray Reconstruction: a switch, Off first, whose help names what it needs and when it takes effect.
    #[test]
    fn ray_reconstruction_is_a_switch_that_is_off_first() {
        let o = &STARTS[start("ray_reconstruction").expect("ray_reconstruction")];
        assert_eq!(o.values, OFF_ON);
        assert_eq!((o.store, o.first, default_of(o)), (Store::Menu, Some("LARP_RR"), 0));
        assert_eq!(larp_core::i18n::lookup("look.start.ray_reconstruction.label"), Some("Ray Reconstruction"));
        let about = larp_core::i18n::lookup("look.start.ray_reconstruction.about").expect("its help");
        assert!(about.contains("RTX card") && about.contains("next start"), "{about}");
    }

    /// Root constants: Default first, then Off and nothing else; the help says what Off is for, that
    /// the shaders are prepared again, and when it takes effect.
    #[test]
    fn root_constants_offers_the_default_and_off() {
        let i = start("root_constants").expect("root_constants");
        let o = &STARTS[i];
        assert_eq!(o.values.iter().map(|&(v, _)| v).collect::<Vec<_>>(), ["", "0"]);
        assert_eq!((o.store, o.first, default_of(o)), (Store::Menu, Some("LARP_ROOT_CONSTANTS"), 0));
        assert!(larp_core::i18n::lookup("look.start.root_constants.label").is_some());
        let about = larp_core::i18n::lookup("look.start.root_constants.about").expect("its help");
        for said in ["NVIDIA", "flash", "prepared again", "next start"] {
            assert!(about.contains(said), "{said}: {about}");
        }
    }

    /// Ray-traced sun shadow rays: Default first (the layer's own count, so the row never
    /// names one), then 1, 2 and 4, the words `off-record run` hands over as `LARP_SUN_RAYS` and
    /// `larp_gpu::sun_rays` reads; the row has a label and help.
    #[test]
    fn sun_shadow_rays_offers_the_default_first_then_one_two_and_four() {
        let i = start("sun_shadow_rays").expect("sun_shadow_rays");
        let o = &STARTS[i];
        let vals: Vec<&str> = o.values.iter().map(|&(v, _)| v).collect();
        assert_eq!(vals, ["", "1", "2", "4"]);
        assert_eq!((o.store, o.first, default_of(o)), (Store::Menu, Some("LARP_SUN_RAYS"), 0));
        assert!(larp_core::i18n::lookup(o.values[0].1).is_some());
        assert_eq!(larp_core::i18n::lookup("look.start.sun_shadow_rays.label"), Some("Ray-traced sun shadow rays"));
        let about = larp_core::i18n::lookup("look.start.sun_shadow_rays.about").expect("its help");
        assert!(about.contains("next start"), "{about}");
    }
}
