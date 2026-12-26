//! Fuller ray-traced reflections (`LARP_RT_REFLECTIONS`, off by default).
//!
//! What the title does: a reflecting pixel's rays are averaged by a spatial filter (63381c3250b287fa) and
//! over a few frames by a resolve (71883e40620a567a), and in both a sample of luminance Y counts only
//! `1 / (1 + weight x exposure x Y)`. That keeps lone bright dots away, and it takes light: where few of
//! a pixel's rays meet a bright window, those few are weighed down before they are averaged, so the
//! window's reflection on a floor comes out dimmer and smaller than its rays say. The more samples stand
//! in one average before the next weight, the less is lost. The console takes 8 taps (64 only in the
//! quality row "ultra", which also traces four times the rays and lights four times the probes).
//!
//! What this does: the title makes the reflections' constants once a frame from numbers in its data
//! (title+0x358e2e0). Four of those loads read numbers of ours instead, in a block of ours near the image, so
//! nothing of the title's data is written: its own table, which it copies again at every change of settings,
//! scene or resolution, stays as it is and stays without effect here. With the switch unset no byte of the
//! title is touched. Its accumulation mode (the photo mode's) keeps its own frames.

use larp_loader::{near_data, patch};

/// One load of the maker: the place of its 32-bit displacement, the end of its instruction, and the
/// number it reads.
struct Load {
    displacement: usize,
    end: usize,
    number: usize,
}

/// `vmovss xmm2, [weight]` of the spatial filter, `vmovss xmm0, [weight]` of the resolve,
/// `shlx ecx, [taps], ecx` (a quarter of the taps), `mov esi, [most frames]` of the resolve.
const SPATIAL_WEIGHT: Load = Load { displacement: 0x358_e426, end: 0x358_e42a, number: 0x6b4_df20 };
const RESOLVE_WEIGHT: Load = Load { displacement: 0x358_e4ce, end: 0x358_e4d2, number: 0x6b4_df40 };
const TAPS: Load = Load { displacement: 0x358_e3f0, end: 0x358_e3f4, number: 0x6b4_df1c };
const FRAMES: Load = Load { displacement: 0x358_e488, end: 0x358_e48c, number: 0x6b4_df50 };

impl Load {
    fn stock(&self) -> [u8; 4] {
        ((self.number as i64 - self.end as i64) as i32).to_le_bytes()
    }
}

/// The numbers a form puts in place of the title's; `None`: the title's own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Form {
    /// Taps of the spatial filter (the title takes four times the number it reads).
    pub taps: Option<u32>,
    /// Most frames the resolve averages.
    pub frames: Option<u32>,
    /// The weight on bright samples in the spatial filter.
    pub spatial_weight: Option<f32>,
    /// The same in the resolve.
    pub resolve_weight: Option<f32>,
}

/// `LARP_RT_REFLECTIONS`' value: `console` and nothing are the title's own (`None`).
pub fn form(value: &str) -> Option<Form> {
    match value.trim().to_ascii_lowercase().as_str() {
        "full" => Some(FULL),
        other => other.strip_prefix("test:").and_then(test_form),
    }
}

/// The form `full`: 64 taps where the title takes 8 (its own quality row "ultra" takes as many) and a quarter
/// of the weight where the taps are averaged. Measured 12-24 on the reflection of a bright door on a wooden
/// floor (three rounds): twice the light, half the change from picture to picture, no brighter dots,
/// the filter 0.243 ms in place of 0.055. A longer memory (`frames`) gained nothing there and would trail
/// behind what moves in a reflection, so it is the title's.
const FULL: Form = Form { taps: Some(64), frames: None, spatial_weight: Some(0.0125), resolve_weight: None };

/// `test:<taps>:<frames>:<spatial weight>:<resolve weight>`, `-` for the title's own: for comparisons.
fn test_form(text: &str) -> Option<Form> {
    let mut parts = text.split(':');
    let mut next = || parts.next().map(str::trim).filter(|p| *p != "-");
    let (taps, frames, spatial, resolve) = (next(), next(), next(), next());
    let whole = |p: Option<&str>, most: u32| match p {
        None => Some(None),
        Some(p) => p.parse::<u32>().ok().filter(|n| (1..=most).contains(n)).map(Some),
    };
    let weight = |p: Option<&str>| match p {
        None => Some(None),
        Some(p) => p.parse::<f32>().ok().filter(|w| (0.0..=1.0).contains(w)).map(Some),
    };
    let taps = whole(taps, 64)?;
    if taps.is_some_and(|n| n % 4 != 0) {
        return None;
    }
    Some(Form { taps, frames: whole(frames, 31)?, spatial_weight: weight(spatial)?, resolve_weight: weight(resolve)? })
}

/// Aims the loads at numbers of ours. `base`: the image, before a title thread runs.
///
/// # Safety
/// The image at `base` is the build `known` says it is, mapped, and nothing of it runs yet.
pub unsafe fn install(known: bool, base: usize) {
    let Ok(asked) = std::env::var("LARP_RT_REFLECTIONS") else {
        return;
    };
    let Some(form) = form(&asked) else {
        if !matches!(asked.trim(), "" | "console" | "default") {
            println!("title patch    LARP_RT_REFLECTIONS={asked}: not a value it has (console, full); the game's own");
        }
        return;
    };
    if std::env::var_os("LARP_RR").is_some_and(|v| v == "1") {
        // (the filter these numbers are for does not run with it, and its own brightness step reads one of them)
        println!("title patch    LARP_RT_REFLECTIONS={asked} left out: Ray Reconstruction (LARP_RR=1) takes the reflections and counts");
        return;
    }
    if !known {
        println!("title patch    LARP_RT_REFLECTIONS left out: not known for this build");
        return;
    }
    let mut numbers: Vec<(&Load, u32)> = Vec::new();
    if let Some(w) = form.spatial_weight {
        numbers.push((&SPATIAL_WEIGHT, w.to_bits()));
    }
    if let Some(w) = form.resolve_weight {
        numbers.push((&RESOLVE_WEIGHT, w.to_bits()));
    }
    if let Some(taps) = form.taps {
        numbers.push((&TAPS, taps / 4));
    }
    if let Some(frames) = form.frames {
        numbers.push((&FRAMES, frames));
    }
    let placed = (|| {
        let ours = near_data(base + TAPS.end, 64).map_err(|e| e.to_string())?;
        for (i, (load, number)) in numbers.iter().enumerate() {
            let at = ours + 4 * i;
            // SAFETY: 64 writable bytes of ours, four words at most.
            unsafe { (at as *mut u32).write(*number) };
            let to = i32::try_from(at as i64 - (base + load.end) as i64).map_err(|_| "out of reach".to_owned())?;
            // SAFETY: the caller's; the displacement is compared with the build's before it is written.
            unsafe { patch(base + load.displacement, &load.stock(), &to.to_le_bytes()) }.map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(())
    })();
    match placed {
        Ok(()) => println!("title patch    LARP_RT_REFLECTIONS={asked}: reflections averaged by {form:?}"),
        Err(e) => println!("title patch    LARP_RT_REFLECTIONS: not whole ({e})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_words_change_the_reflections() {
        assert_eq!(form("full"), Some(FULL));
        assert_eq!(form(" Full "), Some(FULL));
        for other in ["", "console", "default", "ultra", "1", "test", "test:", "test:x"] {
            assert_eq!(form(other), None, "{other}");
        }
        let all = Form { taps: Some(16), frames: Some(8), spatial_weight: Some(0.0125), resolve_weight: Some(0.5) };
        assert_eq!(form("test:16:8:0.0125:0.5"), Some(all));
        assert_eq!(form("test:-:8"), Some(Form { frames: Some(8), ..Form::default() }));
        assert!(form("test:128").is_none() && form("test:6").is_none() && form("test:-:-:2").is_none());
    }

    /// The displacements the build has, as its code was read.
    #[test]
    fn each_load_reads_the_number_it_is_said_to() {
        assert_eq!(SPATIAL_WEIGHT.stock(), 0x35b_faf6i32.to_le_bytes());
        assert_eq!(RESOLVE_WEIGHT.stock(), 0x35b_fa6ei32.to_le_bytes());
        assert_eq!(TAPS.stock(), 0x35b_fb28i32.to_le_bytes());
        assert_eq!(FRAMES.stock(), 0x35b_fac4i32.to_le_bytes());
    }
}
