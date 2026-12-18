/// A compute replacement's source with `[WaveSize(32)]` put before its `[numthreads(...)]`,
/// where it declares no wave size of its own; `None` where it does, or where it has no one
/// `[numthreads]` line to put it before. The replacements were made and tested on NVIDIA, whose
/// waves are all 32 lanes; an AMD card (RDNA: waves of 32 or 64) is otherwise free to run them
/// in waves of 64, which changes what their wave operations, lane masks and group layout see.
/// The pin goes on that line, after a `#line` naming the source (`name`), so dxc's messages keep
/// its lines. Ported from RicerBoy/DropItLikeItsHot (GPL-3.0-or-later) f6d3562 by c0ldpiston
/// (`pin_wave32`), which stands in for the four `WaveSize(32)` edits of iceboerg00/larp-amd
/// 750aabb.
pub(crate) fn pin_wave32(source: &str, name: &str) -> Option<String> {
    let attribute = |l: &str, attr: &str| l.trim_start().starts_with(attr);
    if source.lines().any(|l| attribute(l, "[WaveSize")) {
        return None;
    }
    let mut at = source.lines().enumerate().filter(|(_, l)| attribute(l, "[numthreads")).map(|(i, _)| i);
    let (Some(line), None) = (at.next(), at.next()) else {
        return None;
    };
    let mut pinned = format!("#line 1 \"{}\"\n", name.replace('\\', "/"));
    for (i, l) in source.lines().enumerate() {
        if i == line {
            pinned.push_str("[WaveSize(32)] ");
        }
        pinned.push_str(l);
        pinned.push('\n');
    }
    Some(pinned)
}
