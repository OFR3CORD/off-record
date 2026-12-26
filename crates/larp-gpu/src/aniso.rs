//! `LARP_ANISO`: anisotropic filtering at least this strong (`2`, `4`, `8`, `16`) on the
//! samplers the title makes (`crate::sampler::console`, `crate::descriptor::host`). Unset (the
//! default): the title's own filtering. `off-record run` sets it from the settings file's
//! `anisotropic_filtering` key when the environment does not.
//!
//! A filtering sampler (linear or anisotropic minification or magnification, with a mip range)
//! becomes anisotropic, at the title's own strength when that is higher. Kept as the title
//! made them: minimum and maximum reduction samplers, samplers whose LOD range is flat (no mips
//! to filter between), and point samplers (pixel-exact reads). Comparison samplers keep their
//! comparison and get the comparison anisotropic filter. Immediate samplers in shader code are
//! not touched (they are part of the translation).
//!
//! Ported from Darner 2290c495 by trustno1-coder, GPL-3.0-or-later (`DARNER_ANISO`; read once here, with
//! no live menu row).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;

/// The switch.
pub const SWITCH: &str = "LARP_ANISO";

/// The strength a value names: 2, 4, 8 or 16 (the nearest step below a number in between),
/// 0 (off, the title's own) for anything else.
pub fn parse(value: &str) -> u32 {
    match value.trim().trim_end_matches(['x', 'X']).parse::<u32>() {
        Ok(n) if n >= 16 => 16,
        Ok(n) if n >= 8 => 8,
        Ok(n) if n >= 4 => 4,
        Ok(n) if n >= 2 => 2,
        _ => 0,
    }
}

fn strength() -> u32 {
    static STRENGTH: OnceLock<u32> = OnceLock::new();
    *STRENGTH.get_or_init(|| {
        let strength = std::env::var(SWITCH).map_or(0, |v| parse(&v));
        if strength > 0 {
            tracing::info!(strength, "LARP_ANISO: the title's filtering samplers are made anisotropic at least this strong");
        }
        strength
    })
}

/// `desc` filtered anisotropically at least `strength` strong, or as it was when it is one of
/// the kinds kept or `strength` is 0.
pub(crate) fn apply(mut desc: D3D12_SAMPLER_DESC, strength: u32) -> D3D12_SAMPLER_DESC {
    let filter = desc.Filter.0;
    let reduction = (filter >> 7) & 3;
    let point = filter & 0x40 == 0 && filter & 0x14 == 0;
    if strength == 0 || reduction > 1 || desc.MinLOD >= desc.MaxLOD || point {
        return desc;
    }
    // 0x55 anisotropic, 0xd5 its comparison form (reduction 1).
    desc.Filter = D3D12_FILTER(0x55 | (reduction << 7));
    desc.MaxAnisotropy = desc.MaxAnisotropy.max(strength).min(16);
    desc
}

/// The sampler the title made, with the switch's filtering. Off (the default): `desc` as it
/// came.
pub(crate) fn adjust(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    match strength() {
        0 => desc,
        s => apply(desc, s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(filter: i32, min_lod: f32, max_lod: f32) -> D3D12_SAMPLER_DESC {
        D3D12_SAMPLER_DESC { Filter: D3D12_FILTER(filter), MaxAnisotropy: 1, MinLOD: min_lod, MaxLOD: max_lod, ..Default::default() }
    }

    #[test]
    fn the_switch_parses_to_steps() {
        assert_eq!(parse("16"), 16);
        assert_eq!(parse("8x"), 8);
        assert_eq!(parse("6"), 4);
        assert_eq!(parse("2"), 2);
        assert_eq!(parse("1"), 0);
        assert_eq!(parse(""), 0);
        assert_eq!(parse("off"), 0);
        assert_eq!(parse("default"), 0);
        assert_eq!(parse("99"), 16);
    }

    #[test]
    fn filtering_samplers_become_anisotropic_and_keep_a_higher_own_strength() {
        let trilinear = apply(desc(0x15, 0.0, 15.0), 16);
        assert_eq!((trilinear.Filter.0, trilinear.MaxAnisotropy), (0x55, 16));
        let mut own = desc(0x55, 0.0, 15.0);
        own.MaxAnisotropy = 16;
        assert_eq!(apply(own, 4).MaxAnisotropy, 16);
        // Comparison keeps its comparison: 0x95 -> 0xd5.
        assert_eq!(apply(desc(0x95, 0.0, 15.0), 8).Filter.0, 0xd5);
    }

    #[test]
    fn point_reduction_flat_and_off_are_kept() {
        for (d, s) in [
            (desc(0x00, 0.0, 15.0), 16),  // point
            (desc(0x01, 0.0, 15.0), 16),  // point with linear mips
            (desc(0x115, 0.0, 15.0), 16), // minimum reduction
            (desc(0x195, 0.0, 15.0), 16), // maximum reduction
            (desc(0x15, 0.0, 0.0), 16),   // no mips
            (desc(0x15, 0.0, 15.0), 0),   // off
        ] {
            let out = apply(d, s);
            assert_eq!((out.Filter.0, out.MaxAnisotropy), (d.Filter.0, d.MaxAnisotropy));
        }
    }
}
