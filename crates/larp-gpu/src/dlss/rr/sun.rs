//! The ray-traced sun shadow while Ray Reconstruction takes the frames.
//!
//! The programs that trace every pixel of their tiles ([`PROGRAMS`]) keep a mean of a pixel's
//! last results, leave a blur width for the passes behind them and, in some blocks, take the
//! same slice of the noise every frame. Ray Reconstruction wants the samples themselves, each
//! pixel's draw its own (NVIDIA's DLSS-RR guide, 3.5). `shaders/replace/sun_rr.hlsli` has that
//! form, chosen by a word in the programs' user data, with the frame's seed beside it. This
//! writes the two: [`ON`] and the seed while the last upscaler dispatch was Ray
//! Reconstruction's, 0 and 0 while it was Super Resolution's in its place (such a frame has its
//! shadow unaveraged once), nothing where Ray Reconstruction is not running.
//!
//! The two tiled half-rate programs run their full-rate siblings' code; which of them take a
//! tile is the tile sorting's choice, full rate with Ray Reconstruction
//! (`crate::shader_replace` `sun_full_rate`).
//!
//! Ported from Fidelity by 808squigg (GPL-3.0-or-later, `crates/larp-gpu/src/rr/sun.rs` and
//! its call in `draw.rs`, as of fd1500e, there merged from "Foxhound's Beer"); the shaders it
//! speaks to came from there too.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

/// `RTShadowTrace32TemporalHQ` and `RTShadowTrace32HQ` in their plain, `_Tiled`, `FarOnly` and
/// `_TiledFarOnly` forms, and `RTShadowTrace32TemporalHQ_OneOver2RPP_Tiled` and `_TiledFarOnly`;
/// sorted.
const PROGRAMS: [&str; 10] = [
    "1250dc0656b3c091",
    "43ce3255529b200a",
    "534b3645dd344ab2",
    "813783478ebb80e6",
    "881646f629ed5b13",
    "a41f0b553a07e79d",
    "b1e1f8b58b12a8bb",
    "e9c39e7efe3c508d",
    "fb515ca95d694c18",
    "ffd9788ba9fec033",
];

/// The other sun shadow programs with four rays a pixel (the lower rates, and the plain forms
/// that take no raw form): they get the word of [`OWN`] only, never [`ON`]. Sorted.
const LOWER_RATES: [&str; 10] = [
    "221925bf9ed4e06e",
    "22f3f0f74693bff9",
    "693d1d787d4a22eb",
    "7ec122fc9eedf367",
    "9701445db7a7e2f9",
    "9ad3577822ed8af2",
    "a96bb7e19625fc8d",
    "c2d3fdeffa839418",
    "d50c03da6d935d87",
    "f656e96a62bb116b",
];

/// `SUN_RR_ON` of `sun_rr.hlsli`: only this value turns the form on.
const ON: u32 = 0x5252_3173;

/// The user-data dwords of the word and of the seed. None of the programs reads its first four.
const DWORDS: [u32; 2] = [0, 1];

/// The last upscaler dispatch was Ray Reconstruction's.
static TAKES: AtomicBool = AtomicBool::new(false);
/// Upscaler dispatches, one a frame: the seed.
static FRAMES: AtomicU32 = AtomicU32::new(0);

/// `LARP_RR_SUN_RAW=1`, off by default: only then does the sun's shadow go to Ray Reconstruction
/// raw. Without it the shadows are what they are without Ray Reconstruction.
pub(crate) fn raw_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| super::asked() && larp_core::switch::on("LARP_RR_SUN_RAW"))
}

/// An upscaler dispatch was recorded, by Ray Reconstruction or by Super Resolution in its place.
pub(super) fn upscaled(by_rr: bool) {
    TAKES.store(by_rr, Relaxed);
    FRAMES.fetch_add(1, Relaxed);
}

/// `SUN_OWN_ON` of `sun_rr.hlsli`: a pixel's three extra rays go toward its own point of the
/// sun's disc turned round the centre, not toward its neighbours' points. Nothing else changes.
const OWN: u32 = 0x4f57_4e34;

/// `LARP_SUN_PATTERN=own`, off by default (`shared`: the three extra rays of a pixel go toward
/// the points the next three pixels drew, so pixels side by side share three of four rays).
/// Same number of rays; needs no Ray Reconstruction. Read once.
pub(crate) fn own_asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::word("LARP_SUN_PATTERN", &["shared", "own"]) == Some("own"))
}

fn values(takes: bool, own: bool, frame: u32) -> [u32; 2] {
    if takes {
        [ON, frame]
    } else if own {
        [OWN, 0]
    } else {
        [0, 0]
    }
}

/// For an execution of the compute program `hash`: the user-data dwords to write and their
/// values; `None` leaves its user data as it is. `listed`: whether the program reads a dword.
pub(crate) fn words(hash: &str, listed: impl Fn(u32) -> bool) -> Option<[(usize, u32); 2]> {
    let raw = raw_asked() && super::ready();
    let own = own_asked();
    if !raw && !own {
        return None;
    }
    let full_rate = PROGRAMS.binary_search(&hash).is_ok();
    if !full_rate && !(own && LOWER_RATES.binary_search(&hash).is_ok()) {
        return None;
    }
    let raw = raw && full_rate;
    if DWORDS.into_iter().any(listed) {
        super::once!(warn, program = hash, "Ray Reconstruction: a sun shadow program reads the dwords of the raw form; it keeps its average");
        return None;
    }
    let takes = raw && TAKES.load(Relaxed);
    if own && !takes {
        super::once!(
            info,
            program = hash,
            "ray-traced sun shadows: a pixel's extra rays go toward its own point of the sun's disc, turned (LARP_SUN_PATTERN=own)"
        );
    }
    if takes {
        super::once!(
            info,
            program = hash,
            "Ray Reconstruction: the sun shadow's rays go to it raw, without the title's average, each pixel's draw its own (sun_rr.hlsli)"
        );
    }
    let [word, seed] = values(takes, own, FRAMES.load(Relaxed));
    Some([(DWORDS[0] as usize, word), (DWORDS[1] as usize, seed)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_programs_are_sorted_and_each_has_its_replacement_with_the_form() {
        assert!(PROGRAMS.windows(2).all(|w| w[0] < w[1]));
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
        let text = |p: &str| std::fs::read_to_string(folder.join(p)).expect("the replacement's source");
        for p in PROGRAMS {
            let own = text(&format!("{p}.compute.hlsl"));
            // (the two half-rate programs include their siblings' source)
            let has = |t: &str| t.contains("#include \"sun_rr.hlsli\"");
            let sibling = PROGRAMS.iter().any(|q| own.contains(&format!("#include \"{q}.compute.hlsl\"")));
            assert!(has(&own) || sibling, "{p}");
        }
        assert!(text("sun_rr.hlsli").contains(&format!("SUN_RR_ON = {ON:#x}u")));
        assert!(text("sun_rr.hlsli").contains(&format!("SUN_OWN_ON = {OWN:#x}u")));
        assert!(LOWER_RATES.windows(2).all(|w| w[0] < w[1]));
        for p in LOWER_RATES {
            let own = text(&format!("{p}.compute.hlsl"));
            assert!(own.contains("#include \"sun_rr.hlsli\"") && own.contains("[0u].x), float3("), "{p}");
        }
    }

    #[test]
    fn the_word_is_on_only_where_ray_reconstruction_took_the_last_frame() {
        assert_eq!(values(true, false, 7), [ON, 7]);
        assert_eq!(values(false, false, 7), [0, 0]);
        assert_eq!(values(true, true, 7), [ON, 7]);
        assert_eq!(values(false, true, 7), [OWN, 0]);
    }

    #[test]
    fn nothing_is_written_without_ray_reconstruction() {
        assert!(!crate::dlss::rr::ready());
        for p in PROGRAMS {
            assert_eq!(words(p, |_| false), None, "{p}");
        }
    }
}
