//! DLSS Ray Reconstruction's translator side (`LARP_RR=1`): the reflection programs it
//! changes, by digest, and where in them (`lower/rr.rs`, `lower/reflection_color.rs`,
//! `lower/glass_smudge.rs` do the changing).
//!
//! Ported from Darner (Darner by TrustNo1, GPL-3.0-or-later): Paul Hachmang's
//! Ray Reconstruction, e110c35b, 6ff6730b, 2ab2c2fd, a9049842, 7dce8c19, 566b54eb,
//! bec050f7, a89e360f, 570ecabd, as of Darner 04007a3d (its `emit/mod.rs`).
//!
//! These sources are not among the translator's core sources (`crate::sources`): with
//! `LARP_RR` unset nothing here runs and every translation is as it was, and only a run
//! with `LARP_RR=1` keys its translations on them (`crate::rr_sources`, `larp-gpu`'s
//! `shader_cache`), so a change here translates again only for players with Ray
//! Reconstruction on.

/// Reflection ray budget cull pass (`03e3e26783a5799b`), dispatched once per layer with the
/// layer in s6: 0 opaque, 1 glass, 2 water. With `LARP_RR=1`, the host supplies per-layer
/// 2x2 block sub-sampling counts (`1..=4`, 0 = stock title budget) via `USER_REFLECTION_FRAME`
/// dword [`REFLECTION_KEEP_MASK`].
pub(crate) const RAY_BUDGET_CULL: [u8; 16] = [
    0x46, 0x5a, 0x92, 0x75, 0xaf, 0x3b, 0xb2, 0xb2, 0xd1, 0x75, 0x0b, 0xf4, 0x5f, 0x96, 0x21, 0xa6,
];

/// `USER_REFLECTION_FRAME` dword holding per-layer full-grid sub-sampling codes (`0` stock,
/// `1..=4` fixed 2x2 S_4, `5` adaptive 1/16..1/4, `6` adaptive 1/8..1/2, `7` adaptive 1/4..1.00):
/// bits 0..=2 opaque (`layer == 0`), bits 4..=6 glass (`layer == 1`), bits 8..=10 water (`layer == 2`).
pub const REFLECTION_KEEP_MASK: u32 = 1;

/// Where the opaque ray pre-pass and its screen-space variant form the sample-table texel and read
/// the title's frame counter (constant byte 0x180).
#[derive(Clone, Copy)]
pub(crate) struct SampleCycle {
    pub table: usize,
    pub frame_read: usize,
    pub frame_sgpr: u8,
}

/// `LARP_RR=1`: Ray Reconstruction is active.
pub fn rr_enabled() -> bool {
    static RR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RR.get_or_init(|| std::env::var_os("LARP_RR").is_some_and(|v| v == "1"))
}

/// Ray Reconstruction accumulates longer than the title's 8-frame reflection history, so with
/// `LARP_RR=1` each pixel's ray sample sequence has the 64-frame period of the frame counter.
pub(crate) fn sample_cycle(digest: [u8; 16]) -> Option<SampleCycle> {
    const OPAQUE: [u8; 16] = [0x33, 0xf4, 0xd8, 0x6f, 0x45, 0xf9, 0x18, 0x6a, 0xbc, 0x1f, 0xce, 0x2d, 0x84, 0x3c, 0x01, 0x8b];
    const OPAQUE_SSR: [u8; 16] = [0xad, 0x9b, 0x96, 0x01, 0xbb, 0x2b, 0x2a, 0x5e, 0x7a, 0x77, 0xfb, 0xdc, 0x6a, 0x44, 0x12, 0x60];
    if !rr_enabled() {
        return None;
    }
    match digest {
        OPAQUE => Some(SampleCycle { table: 0x1930, frame_read: 0x19dc, frame_sgpr: 56 }),
        OPAQUE_SSR => Some(SampleCycle { table: 0x1980, frame_read: 0x1a3c, frame_sgpr: 64 }),
        _ => None,
    }
}

/// Offsets in the opaque ray pre-pass (`fd8393c7f4e0e3da`): `v_cvt_f32_ubyte1` of the table read
/// (phi; `ubyte0`, u1, follows at +4), the image load that reads the pixel in v[10:11], and the
/// try counter s15 of the GGX loop.
pub(crate) const RAY_NUMBERS_CVT: usize = 0x1ab8;
pub(crate) const RAY_NUMBERS_PIXEL: usize = 0x0328;
pub(crate) const RAY_NUMBERS_TRY: usize = 0x1a90;

/// `USER_REFLECTION_RESOLVE` dword of the extent of the water or alpha resolve (0: the opaque resolve's).
pub const WATER_RESOLVE_EXTENT: u32 = 16;

/// The prepass whose sample-table numbers are replaced by a per-pixel, per-frame hash.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RayPass {
    /// Opaque ray pre-pass (`fd8393c7f4e0e3da`), at [`RAY_NUMBERS_CVT`].
    Opaque,
    /// Water ray pre-pass (`049459e0c78e0d50`) and its screen-space variant (`11276d0c8bbe180a`):
    /// every `v_cvt_f32_ubyte0`/`ubyte1` of a `buffer_load_format_x` result, which only the GGX
    /// loop's table read is.
    Water,
}

pub(crate) fn ray_numbers(digest: [u8; 16]) -> Option<RayPass> {
    const WATER_SSR: [u8; 16] = [0x05, 0x88, 0xa5, 0x45, 0x32, 0x26, 0xb3, 0xbd, 0x8a, 0x99, 0xd2, 0x58, 0x65, 0x1f, 0xe7, 0x7f];
    const WATER: [u8; 16] = [0x73, 0x68, 0x2c, 0x7e, 0x5b, 0xb2, 0x57, 0x4b, 0x4e, 0xf8, 0xf1, 0xa0, 0x91, 0xcc, 0x47, 0x32];
    if !rr_enabled() {
        return None;
    }
    match digest {
        WATER_SSR | WATER => Some(RayPass::Water),
        _ => {
            sample_cycle(digest).filter(|cycle| cycle.table == 0x1930)?;
            Some(RayPass::Opaque)
        }
    }
}

/// Material mask generation pass (`f0c91b4d2578f5bf`).
const MATERIAL_MASKS: [u8; 16] = [0xe0, 0x06, 0xfc, 0x6e, 0x5e, 0x9c, 0xd5, 0xed, 0x60, 0x11, 0x32, 0xd8, 0x1d, 0x76, 0xbf, 0xc2];

/// Offsets in the material mask pass of `v_cmp_gt_f32 vcc, term, noise`, one per material
/// branch: a pixel whose term is above the interleaved gradient noise gets stencil bit 2, and
/// the opaque ray pre-pass gives it no ray (the tiled reflection upscale fills it from neighbours).
pub(crate) const REFLECTION_DITHER_TESTS: [usize; 8] = [0x334c, 0x3408, 0x34b8, 0x3730, 0x37dc, 0x3a68, 0x3b14, 0x3bc4];

pub(crate) fn reflection_dither(digest: [u8; 16]) -> bool {
    digest == MATERIAL_MASKS && rr_enabled()
}

