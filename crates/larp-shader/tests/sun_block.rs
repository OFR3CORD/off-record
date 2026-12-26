//! The full-rate kernels of the ray-traced sun shadows trace an 8 x 4 slice of pixels in each
//! 32-thread group, but the flags and the blur width they store are one texel for an 8 x 8
//! block (x >> 3, y >> 3): the console's group is one 64-lane wave, the whole block. Two groups
//! storing that texel leave the last one's answer: a block whose last slice is all lit or all
//! dark gets width 0 and the "uniform" flag, an unblurred 8 x 8 patch, however the other slice
//! looks. Each kernel now runs both slices in one group (the odd rows of groups return at
//! once), folds the flags and the width over both, and stores them once (`sun_block.hlsli`).
//!
//! Text tests of the replacements (from Fidelity 3123403 by 808squigg, GPL-3.0-or-later: the
//! change; the tests are ours).

const KERNELS: [(&str, &str); 8] = [
    ("1250dc0656b3c091", include_str!("../../../shaders/replace/1250dc0656b3c091.compute.hlsl")),
    ("43ce3255529b200a", include_str!("../../../shaders/replace/43ce3255529b200a.compute.hlsl")),
    ("534b3645dd344ab2", include_str!("../../../shaders/replace/534b3645dd344ab2.compute.hlsl")),
    ("813783478ebb80e6", include_str!("../../../shaders/replace/813783478ebb80e6.compute.hlsl")),
    ("881646f629ed5b13", include_str!("../../../shaders/replace/881646f629ed5b13.compute.hlsl")),
    ("b1e1f8b58b12a8bb", include_str!("../../../shaders/replace/b1e1f8b58b12a8bb.compute.hlsl")),
    ("e9c39e7efe3c508d", include_str!("../../../shaders/replace/e9c39e7efe3c508d.compute.hlsl")),
    ("fb515ca95d694c18", include_str!("../../../shaders/replace/fb515ca95d694c18.compute.hlsl")),
];

/// `source` without its `//` comments.
fn code(source: &str) -> String {
    source.lines().map(|l| l.split("//").next().unwrap_or("").trim_end()).collect::<Vec<_>>().join("\n")
}

/// The kernels dispatched over the screen (a group is a slice of 8 x 4 pixels, `gl_WorkGroupID.y`
/// the slice) and the four dispatched over a list of 16 x 16 tiles (eight slices a tile: bit 0
/// of the group the column, bits 1-2 the slice; four groups a tile where a half-rate program's
/// dispatch runs the code of two of them, `LARP_SUN_TWO_GROUPS`).
#[test]
fn one_group_owns_each_block() {
    for (name, source) in KERNELS {
        let code = code(source);
        let (body, entry) = code.split_once("[numthreads(32, 1, 1)]").unwrap_or_else(|| panic!("{name}: 8 x 4 groups"));
        let tiled = matches!(name, "1250dc0656b3c091" | "813783478ebb80e6" | "534b3645dd344ab2" | "fb515ca95d694c18");
        if tiled {
            assert!(entry.contains("uint group = stage_input.gl_WorkGroupID.x + first;"), "{name}: groups by the tile list");
            assert!(entry.contains("if ((group & 2u) != 0u)\n        return;"), "{name}: the lower slices' groups return");
            if matches!(name, "1250dc0656b3c091" | "813783478ebb80e6") {
                assert!(entry.contains("uint top = ((group & ~1u) << 1u) | (group & 1u);"), "{name}: four groups a tile are four blocks");
            }
            assert!(entry.contains("gl_WorkGroupID = uint3(top + 2u * k - first, stage_input.gl_WorkGroupID.yz);"), "{name}: the second slice is the one below");
        } else {
            assert!(entry.contains("if ((stage_input.gl_WorkGroupID.y & 1u) != 0u)\n        return;"), "{name}: the odd rows of groups return");
            assert!(entry.contains("gl_WorkGroupID = stage_input.gl_WorkGroupID + uint3(0u, k, 0u);"), "{name}: the second slice is the group below");
        }
        assert!(entry.contains("for (uint k = 0u; k < 2u; k++)"), "{name}: both slices in one group");
        let store = entry.find("sun_block_store(metadata,").unwrap_or_else(|| panic!("{name}: one store"));
        assert!(entry.find("comp_main(metadata);").is_some_and(|at| at < store), "{name}: the store follows both slices");
        assert_eq!(entry.matches("sun_block_store(").count(), 1, "{name}");
        assert!(body.contains("sun_block_add(metadata,"), "{name}: the slices fold their flags and width");
    }
}

/// No slice stores the block's width itself: `sun_rr_width` is the value of the width store,
/// and it is only ever passed on to the fold.
#[test]
fn no_slice_stores_the_block_texel() {
    for (name, source) in KERNELS {
        for line in code(source).lines().filter(|l| l.contains("sun_rr_width(")) {
            assert!(!line.trim_start().starts_with("heap_RWTexture2D_float4("), "{name}: {}", line.trim());
        }
    }
}

/// The fold: flags every slice agrees on (and the "any" bit 2), the widest width, and a width
/// only where the block's visibility is not one value.
#[test]
fn the_store_reduces_over_the_whole_wave() {
    let block = code(include_str!("../../../shaders/replace/sun_block.hlsli"));
    for part in [
        "WaveActiveBitAnd(b.allBits) | (anyBits & 2u)",
        "WaveActiveMin(b.lo)",
        "WaveActiveMax(b.hi)",
        "WaveActiveMax(b.width)",
        "if (WaveIsFirstLane() && anyBits != 0u)",
        "float w = lo == hi ? 0.0f : width;",
    ] {
        assert!(block.contains(part), "{part}");
    }
}
