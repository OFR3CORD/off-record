//! The performance panels in the sleek look ([`super::ui`]), painted off the present thread:
//!
//! - the small panel is a pill of one line, "62 fps · 16.1 ms · 1% 48" (with frame generation
//!   the rate shown after the title's), painted by `super::painted`'s thread twice a second;
//! - the medium panel is a card: the frame rate large, the frame time beside it, a graph of the
//!   last frames' times (a hitch in amber), the last minute's 1 % and 0.1 % lows and its longest
//!   frame under labels, then the counters the panel has always shown in quiet rows: the card's
//!   busy share and copies, its temperature, the process's commit, the card's memory with a bar
//!   of the layer's pools, and the pipelines. Its figures are taken four times a second on the
//!   present thread as before (`super::perf`); the painting is a thread's of its own.
//!
//! Both sit on the colour and at the strength the F10 menu's HUD tab chooses
//! (`super::panels`), at the size it chooses times the output's height over 1080 lines.

use super::ui::{Canvas, FAINT, Face, Font, HAIRLINE, MUTED, PRIMARY, Rgb, SURFACE, WARN, WHITE};

/// The panels' lengths at a 1080-line output are multiplied by this: they are read at a
/// glance from the corner, a little larger than the menu's text.
const GLANCE: f32 = 1.12;

/// The pixels of a reference unit on an output `height` lines high.
pub(super) fn unit(height: u32) -> f32 {
    (height as f32 / 1080.0 * GLANCE * super::panels::scale()).max(0.5)
}

/// The surface the panels sit on: the chosen colour (near black by default) and how solid it
/// is (the menu's strength of 50 % gives the look's 88 %).
fn surface() -> (Rgb, f32) {
    let colours = super::panels::background();
    let rgb = if colours == super::panels::COLOURS[0].1 {
        SURFACE
    } else {
        let mean = |i: usize| ((colours[0][i] + colours[1][i] + colours[2][i] + colours[3][i]) / 4.0).round() as u8;
        [mean(0), mean(1), mean(2)]
    };
    (rgb, (super::panels::opacity() * 1.76).min(0.96))
}

/// How strong the text's shadow is: none on a surface solid enough to read it on.
fn shadow(alpha: f32) -> f32 {
    ((0.6 - alpha) / 0.6).clamp(0.0, 1.0)
}

/// A painted panel: its size and straight-alpha pixels.
pub(super) type Picture = (u32, u32, Vec<[u8; 4]>);

/// What the small panel shows.
pub(super) struct Pill {
    pub fps: f64,
    pub frame_ms: f64,
    pub low1_fps: f64,
    /// The rate frame generation shows at, while it runs.
    pub shown_fps: Option<f64>,
    /// Whether the minute's frames count yet (else no 1 % low).
    pub counted: bool,
    /// Whether the frame time and the 1 % low show (F10 > HUD > Small panel).
    pub detail: bool,
}

/// The small panel for an output `height` lines high.
pub(super) fn pill(p: &Pill, height: u32) -> Picture {
    let k = unit(height);
    let num = Font::new(Face::Text, 15.0 * k, 600).tabular();
    let word = Font::new(Face::Text, 12.5 * k, 400);
    // The line's parts: a figure, or a quiet word; a dot between groups.
    let mut parts: Vec<(String, bool)> = vec![(format!("{:.0}", p.fps), true), ("fps".into(), false)];
    let mut groups = vec![parts.len()];
    if let Some(shown) = p.shown_fps {
        parts.push(("FG".into(), false));
        parts.push((format!("{shown:.0}"), true));
        groups.push(parts.len());
    }
    if p.detail {
        parts.push((format!("{:.1}", p.frame_ms), true));
        parts.push(("ms".into(), false));
        groups.push(parts.len());
        if p.counted {
            parts.push(("1%".into(), false));
            parts.push((format!("{:.0}", p.low1_fps), true));
            groups.push(parts.len());
        }
    }
    let (h, pad, gap, dot_gap) = (32.0 * k, 14.0 * k, 4.0 * k, 9.0 * k);
    let mut scratch = Canvas::new(1, 1, false);
    let widths: Vec<f32> = parts.iter().map(|(t, n)| scratch.measure(t, if *n { num } else { word })).collect();
    let mut w = 2.0 * pad;
    for (i, wd) in widths.iter().enumerate() {
        w += wd;
        if i > 0 {
            w += if groups.contains(&i) { 2.0 * dot_gap } else { gap };
        }
    }
    let (cw, ch) = (w.ceil() as u32, h.ceil() as u32);
    let mut c = Canvas::new(cw, ch, false);
    let (rgb, alpha) = surface();
    c.round(0.0, 0.0, cw as f32, ch as f32, h / 2.0, rgb, alpha, 0.0);
    c.round(0.0, 0.0, cw as f32, ch as f32, h / 2.0, WHITE, HAIRLINE * alpha.min(1.0), k.max(1.0));
    let base = h / 2.0 + 15.0 * k * 0.36;
    let sh = shadow(alpha);
    let mut x = pad;
    for (i, ((t, figure), wd)) in parts.iter().zip(&widths).enumerate() {
        if i > 0 {
            if groups.contains(&i) {
                c.disc(x + dot_gap, h / 2.0, 1.4 * k, WHITE, FAINT);
                x += 2.0 * dot_gap;
            } else {
                x += gap;
            }
        }
        let (font, a) = if *figure { (num, PRIMARY) } else { (word, MUTED) };
        c.text_shadowed(x, base, t, font, WHITE, a, sh);
        x += wd;
    }
    (cw, ch, c.finish())
}

/// A quiet row of the card.
pub(super) enum Line {
    /// A label and its value; `dot` a pool's colour before the label, `warn` a value over its
    /// limit (in amber), `dim` one not known yet.
    Stat { label: String, value: String, dot: Option<Rgb>, warn: bool, dim: bool },
    /// A thin bar of parts (each's share of it and colour) on a track, a mark across it at
    /// `mark` (a share).
    Meter { parts: Vec<(f32, Rgb)>, mark: Option<f32> },
}

/// What the medium panel shows.
pub(super) struct Card {
    /// The last second's rate and frame time (none before a frame was counted).
    pub rate: Option<(f32, f32)>,
    /// The rate frame generation shows at, while it runs.
    pub shown: Option<f64>,
    /// The last frames' times (ms), oldest first, each with whether it is a hitch, and the
    /// graph's top.
    pub bars: Vec<(f32, bool)>,
    pub top_ms: f32,
    /// The last minute's 1 % low, 0.1 % low and longest frame, in ms.
    pub lows: Option<[f32; 3]>,
    pub lines: Vec<Line>,
    /// The graph's frames: the card is as wide as it needs for them.
    pub graph: usize,
}

/// The card for an output `height` lines high.
pub(super) fn card(d: &Card, height: u32) -> Picture {
    let k = unit(height);
    let hero = Font::new(Face::Display, 40.0 * k, 600).tabular();
    let body = Font::new(Face::Text, 15.0 * k, 400).tabular();
    let label = Font::new(Face::Text, 11.5 * k, 600).tracked(6.0);
    let small = Font::new(Face::Text, 12.5 * k, 400);
    let small_num = small.tabular();
    let (w, pad) = (288.0 * k, 16.0 * k);
    let (x0, x1) = (pad, w - pad);
    // The rows' heights, to size the picture first.
    let row = 22.0 * k;
    let meter = 10.0 * k;
    let rows_h: f32 = d.lines.iter().map(|l| if matches!(l, Line::Meter { .. }) { meter } else { row }).sum();
    let (head_h, graph_h, strip_h) = (56.0 * k, 40.0 * k, 48.0 * k);
    let h = pad + head_h + 8.0 * k + graph_h + 12.0 * k + strip_h + if d.lines.is_empty() { 0.0 } else { 12.0 * k + rows_h } + 12.0 * k;
    let (cw, ch) = (w.ceil() as u32, h.ceil() as u32);
    let mut c = Canvas::new(cw, ch, false);
    let (rgb, alpha) = surface();
    let r = 12.0 * k;
    c.round(0.0, 0.0, cw as f32, ch as f32, r, rgb, alpha, 0.0);
    c.round(0.0, 0.0, cw as f32, ch as f32, r, WHITE, HAIRLINE * alpha.min(1.0), k.max(1.0));
    let sh = shadow(alpha);

    // The head: the rate large, "fps" after it; the frame time at the right, and the rate
    // frame generation shows at above it.
    let mut y = pad;
    let base = y + 40.0 * k;
    match d.rate {
        Some((fps, ms)) => {
            let fw = c.text_shadowed(x0 - 1.0 * k, base, &format!("{fps:.0}"), hero, WHITE, PRIMARY, sh);
            c.text_shadowed(x0 + fw + 6.0 * k, base, "fps", small, WHITE, MUTED, sh);
            let unit_w = c.measure(" ms", small);
            c.text_shadowed(x1 - unit_w, base, " ms", small, WHITE, MUTED, sh);
            c.text_right(x1 - unit_w, base, &format!("{ms:.1}"), body, WHITE, PRIMARY);
        }
        None => {
            c.text_shadowed(x0, base, "–", hero, WHITE, FAINT, sh);
            let dash = c.measure("–", hero);
            c.text_shadowed(x0 + dash + 6.0 * k, base, "fps", small, WHITE, MUTED, sh);
        }
    }
    if let Some(shown) = d.shown {
        let t = format!("{shown:.0}");
        let at = c.text_right(x1, base - 22.0 * k, &t, small_num, WHITE, PRIMARY);
        c.text_right(at - 4.0 * k, base - 22.0 * k, "FG", small, WHITE, MUTED);
    }
    y += head_h + 8.0 * k;

    // The graph: a bar a frame, the newest at the right; the top the longest (at least a
    // 30 fps frame).
    let n = d.graph.max(1);
    let step = (x1 - x0) / n as f32;
    let bottom = y + graph_h;
    c.rect(x0, bottom - k.max(1.0), x1, bottom, WHITE, HAIRLINE);
    // A line at the frame time of 60 fps, when the graph's top is above it.
    if d.top_ms > 1000.0 / 60.0 {
        let at = bottom - graph_h * (1000.0 / 60.0) / d.top_ms;
        let mut x = x0;
        while x < x1 {
            c.rect(x, at, (x + 3.0 * k).min(x1), at + k.max(1.0) * 0.8, WHITE, HAIRLINE * 1.4);
            x += 6.0 * k;
        }
    }
    let shown = d.bars.len().min(n);
    for (i, &(ms, hitch)) in d.bars[d.bars.len() - shown..].iter().enumerate() {
        let left = x1 - (shown - i) as f32 * step;
        let tall = (ms / d.top_ms).clamp(0.0, 1.0) * (graph_h - 2.0 * k);
        let tall = tall.max(k);
        let (rgb, a) = if hitch { (WARN, 0.95) } else { (WHITE, 0.42) };
        c.rect(left + step * 0.12, bottom - k.max(1.0) - tall, left + step * 0.88, bottom - k.max(1.0), rgb, a);
    }
    y = bottom + 12.0 * k;

    // The minute's lows and its longest frame, each under its label.
    let cols = 3.0;
    let col_w = (x1 - x0) / cols;
    let labels = [
        larp_core::i18n::text("perf.1pct_low"),
        larp_core::i18n::text("perf.01pct_low"),
        larp_core::i18n::text("perf.longest"),
    ];
    for (i, l) in labels.iter().enumerate() {
        let x = x0 + i as f32 * col_w;
        let l = l.to_uppercase();
        let l = c.fitted(&l, label, col_w - 6.0 * k);
        c.text_shadowed(x, y + 12.0 * k, &l, label, WHITE, MUTED, sh);
        let (value, unit) = match d.lows {
            Some(lows) if i < 2 => (format!("{:.0}", 1000.0 / lows[i].max(0.001)), "fps"),
            Some(lows) => (if lows[2] < 99.95 { format!("{:.1}", lows[2]) } else { format!("{:.0}", lows[2]) }, "ms"),
            None => ("–".to_owned(), ""),
        };
        let vw = c.text_shadowed(x, y + 34.0 * k, &value, body, WHITE, if d.lows.is_some() { PRIMARY } else { FAINT }, sh);
        if !unit.is_empty() {
            c.text_shadowed(x + vw + 4.0 * k, y + 34.0 * k, unit, small, WHITE, MUTED, sh);
        }
    }
    y += strip_h;

    if !d.lines.is_empty() {
        c.rect(x0, y, x1, y + k.max(1.0), WHITE, HAIRLINE);
        y += 12.0 * k;
        for l in &d.lines {
            match l {
                Line::Stat { label: name, value, dot, warn, dim } => {
                    let base = y + 15.0 * k;
                    let mut lx = x0;
                    if let Some(rgb) = dot {
                        c.disc(x0 + 3.5 * k, y + row / 2.0 - 0.5 * k, 3.5 * k, *rgb, 1.0);
                        lx += 14.0 * k;
                    }
                    let (vrgb, va) = if *warn { (WARN, 1.0) } else if *dim { (WHITE, FAINT) } else { (WHITE, PRIMARY) };
                    let vw = c.measure(value, small_num);
                    c.text_shadowed(x1 - vw, base, value, small_num, vrgb, va, sh);
                    let name = c.fitted(name, small, (x1 - vw - 10.0 * k - lx).max(0.0));
                    c.text_shadowed(lx, base, &name, small, WHITE, MUTED, sh);
                    y += row;
                }
                Line::Meter { parts, mark } => {
                    let (t0, t1) = (y + 2.0 * k, y + 6.0 * k);
                    c.round(x0, t0, x1, t1, 2.0 * k, WHITE, HAIRLINE * 1.5, 0.0);
                    let mut at = x0;
                    for &(share, rgb) in parts {
                        let next = (at + share.clamp(0.0, 1.0) * (x1 - x0)).min(x1);
                        if next - at > 0.05 {
                            c.rect(at, t0, next, t1, rgb, 0.95);
                        }
                        at = next;
                    }
                    if let Some(m) = mark {
                        let mx = x0 + m.clamp(0.0, 1.0) * (x1 - x0);
                        c.rect(mx - 0.75 * k, y, mx + 0.75 * k, y + 8.0 * k, WHITE, PRIMARY);
                    }
                    y += meter;
                }
            }
        }
    }
    (cw, ch, c.finish())
}

/// `pic` with a "SAMPLE DATA" tag under it: for the offline pictures of the look
/// (`super::preview_panels`), whose figures are made up; never in the game.
pub(super) fn sample_tagged((w, h, px): Picture, height: u32) -> Picture {
    let k = unit(height);
    let font = Font::new(Face::Text, 11.5 * k, 700).tracked(8.0);
    let text = "SAMPLE DATA · NOT MEASURED";
    let mut scratch = Canvas::new(1, 1, false);
    let tw = scratch.measure(text, font);
    let (tag_w, tag_h, gap) = ((tw + 16.0 * k).ceil() as u32, (20.0 * k).ceil() as u32, (6.0 * k).ceil() as u32);
    let mut tag = Canvas::new(tag_w, tag_h, false);
    tag.round(0.0, 0.0, tag_w as f32, tag_h as f32, tag_h as f32 / 2.0, WARN, 0.95, 0.0);
    tag.text(8.0 * k, tag_h as f32 / 2.0 + 4.0 * k, text, font, SURFACE, 1.0);
    let tag = tag.finish();
    let (ow, oh) = (w.max(tag_w), h + gap + tag_h);
    let mut out = vec![[0u8; 4]; (ow * oh) as usize];
    for y in 0..h {
        let (from, to) = ((y * w) as usize, (y * ow) as usize);
        out[to..to + w as usize].copy_from_slice(&px[from..from + w as usize]);
    }
    for y in 0..tag_h {
        let (from, to) = ((y * tag_w) as usize, ((h + gap + y) * ow) as usize);
        out[to..to + tag_w as usize].copy_from_slice(&tag[from..from + tag_w as usize]);
    }
    (ow, oh, out)
}
