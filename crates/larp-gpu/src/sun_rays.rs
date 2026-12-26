//! `LARP_SUN_RAYS`: how many rays a pixel's ray-traced sun shadow takes: `1`, `2` or `4`. `off-record run` sets
//! it from the menu's "Ray-traced sun shadow rays" row or the settings file's `rt_sun_shadow_rays` key when
//! the environment does not. Read once, when the replacement shaders are read: it takes effect at the next
//! start.
//!
//! The console traces one ray a pixel toward one point of the sun's disc. The replacements of the twenty
//! RTShadowTrace32HQ / RTShadowTrace32TemporalHQ programs can trace more of the same pixel and take the
//! mean (`shaders/replace/sun_supersample.hlsli`): three more toward other pixels' points (4), or one more
//! toward the pixel's own point mirrored through the disc's centre (2). With 1 they trace the console's one
//! ray and nothing else. The build compiles each program once for each count: 4 into the replacements'
//! folder itself, 2 and 1 into its `sun-rays-2` and `sun-rays-1` folders (`apps/larp/build.rs`), and
//! [`crate::shader_replace`] takes the count's files. A count is a different program, so a different
//! pipeline: nothing can switch it while the title runs.

use std::sync::OnceLock;

/// The switch.
pub const SWITCH: &str = "LARP_SUN_RAYS";

/// The rays a pixel's sun shadow takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SunRays {
    /// The console's one ray.
    One,
    /// The pixel's ray and its mirror through the disc's centre.
    Two,
    /// The pixel's ray and three more.
    Four,
}

/// The count when nothing chooses one. The one line to change to move the default.
pub const DEFAULT: SunRays = SunRays::Four;

impl SunRays {
    /// The count a value names: `1`, `2` or `4` (spaces round it allowed); none for anything else.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "1" => Some(Self::One),
            "2" => Some(Self::Two),
            "4" => Some(Self::Four),
            _ => None,
        }
    }

    /// How many rays.
    pub fn count(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Four => 4,
        }
    }

    /// The folder under the replacements' folder that holds this count's programs; none for four, whose
    /// programs are the folder's own.
    pub(crate) fn folder(self) -> Option<&'static str> {
        match self {
            Self::One => Some("sun-rays-1"),
            Self::Two => Some("sun-rays-2"),
            Self::Four => None,
        }
    }
}

/// The count of a switch's value: [`DEFAULT`] when it is unset or names none.
pub fn choose(value: Option<&str>) -> SunRays {
    value.and_then(SunRays::parse).unwrap_or(DEFAULT)
}

/// The count this run uses, read once.
pub fn chosen() -> SunRays {
    static CHOSEN: OnceLock<SunRays> = OnceLock::new();
    *CHOSEN.get_or_init(|| {
        let value = std::env::var(SWITCH).ok();
        let rays = choose(value.as_deref());
        match &value {
            Some(v) if SunRays::parse(v).is_none() => {
                tracing::warn!(value = %v, rays = rays.count(), "LARP_SUN_RAYS takes 1, 2 or 4: the default is used");
            }
            _ => tracing::info!(rays = rays.count(), "ray-traced sun shadows: rays a pixel"),
        }
        rays
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_takes_one_two_and_four_only() {
        assert_eq!(SunRays::parse("1"), Some(SunRays::One));
        assert_eq!(SunRays::parse(" 2 "), Some(SunRays::Two));
        assert_eq!(SunRays::parse("4"), Some(SunRays::Four));
        for other in ["", "0", "3", "8", "four", "default", "4x", "-1"] {
            assert_eq!(SunRays::parse(other), None, "{other}");
        }
    }

    #[test]
    fn unset_or_unknown_is_the_default() {
        assert_eq!(choose(None), DEFAULT);
        assert_eq!(choose(Some("3")), DEFAULT);
        assert_eq!(choose(Some("1")), SunRays::One);
        assert_eq!(choose(Some("2")), SunRays::Two);
        assert_eq!(choose(Some("4")), SunRays::Four);
    }

    #[test]
    fn four_is_the_folder_itself_and_the_others_have_their_own() {
        assert_eq!(SunRays::Four.folder(), None);
        assert_eq!(SunRays::Two.folder(), Some("sun-rays-2"));
        assert_eq!(SunRays::One.folder(), Some("sun-rays-1"));
        assert_eq!([SunRays::One, SunRays::Two, SunRays::Four].map(SunRays::count), [1, 2, 4]);
    }
}
