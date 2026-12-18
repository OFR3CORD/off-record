#[path = "../build_support/wave_pin.rs"]
mod wave_pin;

use wave_pin::pin_wave32;

/// A compute source without a wave size gets `[WaveSize(32)]` on its one `[numthreads]`
/// line, after a `#line` naming it; its lines stay where they were.
#[test]
fn a_source_without_a_wave_size_is_pinned_to_32_lanes() {
    let source = "// [WaveSize(64)] in a comment is no declaration\n#include \"a.hlsli\"\n  [numthreads(64, 1, 1)]\nvoid main() {}\n";
    let pinned = pin_wave32(source, r"D:\shaders\replace\0123456789abcdef.compute.hlsl").expect("pinned");
    let lines: Vec<&str> = pinned.lines().collect();
    assert_eq!(lines[0], "#line 1 \"D:/shaders/replace/0123456789abcdef.compute.hlsl\"");
    assert_eq!(lines[3], "[WaveSize(32)]   [numthreads(64, 1, 1)]");
    assert_eq!(&lines[1..], &["// [WaveSize(64)] in a comment is no declaration", "#include \"a.hlsli\"", "[WaveSize(32)]   [numthreads(64, 1, 1)]", "void main() {}"][..]);
}

/// A source that declares its own wave size, or has no single `[numthreads]` line, is left
/// as it is.
#[test]
fn sources_with_their_own_wave_size_or_no_single_group_line_are_left() {
    assert_eq!(pin_wave32("[WaveSize(32)]\n[numthreads(32, 1, 1)]\nvoid main() {}\n", "a"), None);
    assert_eq!(pin_wave32("  [WaveSize(64)] [numthreads(64, 1, 1)]\nvoid main() {}\n", "a"), None);
    assert_eq!(pin_wave32("void main() {}\n", "a"), None);
    assert_eq!(pin_wave32("[numthreads(8, 8, 1)]\nvoid a() {}\n[numthreads(8, 8, 1)]\nvoid main() {}\n", "a"), None);
}
