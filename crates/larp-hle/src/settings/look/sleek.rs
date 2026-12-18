//! The menu's sleek look: one dark translucent card in the middle of the output, the tabs down
//! its left side and the tab's rows on the right, grouped under small headings. A row is its
//! name, a quiet line of its help under it and its control at the right (a switch, a segmented
//! control for a few short values, a bar for a run of numbers, "‹ value ›" for a longer list, a
//! button for an action); the row picked has a light fill, the accent's bar at its left and all
//! of its help. At the foot, the keys in use (the pad's or the keyboard's).
//!
//! Structure and behaviour after 21st.dev's Settings Panel (chatcn,
//! <https://21st.dev/aadixc0de/settings-panel>): a column of sections, groups under a small
//! heading parted by hairlines, rows of a title over one muted line with the control at the end.
//! What is shown and what each key does are the new look's own (`super`): only the painting is
//! here. Drawn with `larp_gpu::overlay::ui` at a 1080-line reference, scaled to the output's
//! height (and the menu's text size), never past the output.

use larp_gpu::overlay::ui::{ACCENT, Canvas, FAINT, FILL, Face, Font, HAIRLINE, MUTED, PRIMARY, RAISED, SURFACE, WHITE};

use super::{Applies, Control, Line, View};

/// The card's size at the reference.
const W: f32 = 1120.0;
const H: f32 = 720.0;
/// The tab column's width, the foot's height, the list's side room.
const SIDE: f32 = 236.0;
const FOOT: f32 = 52.0;
const PAD: f32 = 32.0;
/// Where the list begins and ends.
const LIST_TOP: f32 = 80.0;
const LIST_BOTTOM: f32 = H - FOOT - 12.0;
/// A row's and a heading's height, and the room before a heading.
const ROW: f32 = 58.0;
const HEADING: f32 = 38.0;
const HEADING_GAP: f32 = 14.0;
/// The help's and the notes' lines.
const LINE: f32 = 18.0;
const HELP_LINES: usize = 4;
const NOTE_LINES: usize = 6;
/// The widest a control may be.
const CONTROL_MAX: f32 = 380.0;

/// The type of the look, scaled.
#[derive(Clone, Copy)]
struct Type {
    k: f32,
    /// A small capital label (headings, tags, the keys' words).
    label: Font,
    /// A quiet line (help, notes, counts).
    caption: Font,
    body: Font,
    strong: Font,
    /// The tab's name over the list.
    hero: Font,
    /// A key's cap.
    key: Font,
}

impl Type {
    fn new(k: f32) -> Type {
        Type {
            k,
            label: Font::new(Face::Text, 11.5 * k, 600).tracked(8.0),
            caption: Font::new(Face::Text, 12.5 * k, 400),
            body: Font::new(Face::Text, 15.0 * k, 400),
            strong: Font::new(Face::Text, 15.0 * k, 600),
            hero: Font::new(Face::Display, 28.0 * k, 600),
            key: Font::new(Face::Text, 11.5 * k, 600),
        }
    }

    /// A length at the reference, in the picture's pixels.
    fn s(&self, v: f32) -> f32 {
        v * self.k
    }

    /// A hairline's width: a whole pixel or more.
    fn hair(&self) -> f32 {
        self.k.round().max(1.0)
    }
}

/// How a row's control is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Switch(bool),
    /// Every value side by side, the current one raised.
    Segmented,
    /// A run of numbers: a bar filled to the value's place.
    Slider(f32),
    /// "‹ value ›".
    Picker,
    Action,
    Open,
    /// One value, nothing to choose (fixed by the environment).
    Plain,
}

/// The number a value begins with ("1.25x", "20 %", "+10 dB", "2000 MB").
fn leading_number(v: &str) -> Option<f64> {
    let v = v.trim().trim_start_matches('+');
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(v.len());
    v[..end].parse().ok()
}

/// Whether `values` are a run of numbers going up (the first may be a word, the default).
fn numeric_run(values: &[String]) -> bool {
    let start = usize::from(leading_number(&values[0]).is_none());
    let nums: Option<Vec<f64>> = values[start..].iter().map(|v| leading_number(v)).collect();
    nums.is_some_and(|n| n.len() >= 4 && n.windows(2).all(|w| w[1] > w[0]))
}

fn kind_of(c: &mut Canvas, ty: &Type, control: Control, value: &str, values: &[String]) -> Kind {
    match control {
        Control::Switch(on) => Kind::Switch(on),
        Control::Action => Kind::Action,
        Control::Open => Kind::Open,
        Control::Choice if values.len() <= 1 => Kind::Plain,
        Control::Choice => {
            let at = values.iter().position(|v| v == value);
            if values.len() >= 5 && numeric_run(values) {
                let f = at.map_or(0.0, |i| i as f32 / (values.len() - 1) as f32);
                return Kind::Slider(f);
            }
            if values.len() <= 4 && at.is_some() {
                let widths: Vec<f32> = values.iter().map(|v| c.measure(v, ty.caption)).collect();
                let total: f32 = widths.iter().map(|w| w + ty.s(24.0)).sum::<f32>() + ty.s(6.0);
                if total <= ty.s(CONTROL_MAX) && widths.iter().all(|&w| w <= ty.s(150.0)) {
                    return Kind::Segmented;
                }
            }
            Kind::Picker
        }
    }
}

/// A bar's track's length.
const SLIDER: f32 = 140.0;

/// The room for a bar's value: its widest value's, at least a column's that the bars of a tab
/// line up in (a few of them wider).
fn slider_value_room(c: &mut Canvas, ty: &Type, values: &[String]) -> f32 {
    let widest = values.iter().map(|v| c.measure(v, ty.body)).fold(0.0, f32::max);
    if widest <= ty.s(128.0) { ty.s(128.0) } else { widest.min(ty.s(180.0)) }
}

/// The width a row's control takes.
fn control_width(c: &mut Canvas, ty: &Type, kind: Kind, value: &str, values: &[String]) -> f32 {
    match kind {
        Kind::Switch(_) => ty.s(40.0),
        Kind::Segmented => values.iter().map(|v| c.measure(v, ty.caption) + ty.s(24.0)).sum::<f32>() + ty.s(6.0),
        Kind::Slider(_) => slider_value_room(c, ty, values) + ty.s(16.0 + SLIDER),
        Kind::Picker => (c.measure(value, ty.body) + ty.s(36.0)).min(ty.s(CONTROL_MAX)),
        Kind::Action => (c.measure(value, ty.body) + ty.s(28.0)).min(ty.s(CONTROL_MAX)),
        Kind::Open => (c.measure(value, ty.caption) + ty.s(22.0)).min(ty.s(CONTROL_MAX)),
        Kind::Plain => c.measure(value, ty.body).min(ty.s(CONTROL_MAX)),
    }
}

/// Draws a row's control ending at `right`, its middle at `mid`.
#[allow(clippy::too_many_arguments)]
fn draw_control(c: &mut Canvas, ty: &Type, kind: Kind, value: &str, values: &[String], right: f32, mid: f32, picked: bool, dim: bool) {
    let fade = if dim { 0.45 } else { 1.0 };
    let base = mid + ty.s(5.2);
    match kind {
        Kind::Switch(on) => {
            let (w, h) = (ty.s(40.0), ty.s(22.0));
            let x0 = right - w;
            if on {
                c.round(x0, mid - h / 2.0, right, mid + h / 2.0, h / 2.0, ACCENT, fade, 0.0);
            } else {
                c.round(x0, mid - h / 2.0, right, mid + h / 2.0, h / 2.0, WHITE, 0.16 * fade, 0.0);
            }
            let r = h / 2.0 - ty.s(3.0);
            let cx = if on { right - h / 2.0 } else { x0 + h / 2.0 };
            c.disc(cx, mid, r, WHITE, if on { fade } else { 0.82 * fade });
        }
        Kind::Segmented => {
            let total = control_width(c, ty, kind, value, values);
            let (h, inset) = (ty.s(30.0), ty.s(3.0));
            let x0 = right - total;
            c.round(x0, mid - h / 2.0, right, mid + h / 2.0, ty.s(8.0), WHITE, FILL * fade, 0.0);
            let mut x = x0 + inset;
            for v in values {
                let w = c.measure(v, ty.caption) + ty.s(24.0);
                let current = v == value;
                if current {
                    let (rgb, a) = if picked { (ACCENT, 0.28) } else { (WHITE, 0.13) };
                    c.round(x, mid - h / 2.0 + inset, x + w, mid + h / 2.0 - inset, ty.s(6.0), rgb, a * fade, 0.0);
                }
                let a = if current { PRIMARY } else { MUTED };
                c.text(x + ty.s(12.0), mid + ty.s(4.4), v, ty.caption, WHITE, a * fade);
                x += w;
            }
        }
        Kind::Slider(f) => {
            let vw = slider_value_room(c, ty, values);
            let shown = c.fitted(value, ty.body, vw);
            c.text_right(right, base, &shown, ty.body, WHITE, PRIMARY * fade);
            let (t1, t0) = (right - vw - ty.s(16.0), right - vw - ty.s(16.0 + SLIDER));
            let th = ty.s(4.0);
            c.round(t0, mid - th / 2.0, t1, mid + th / 2.0, th / 2.0, WHITE, 0.14 * fade, 0.0);
            let at = t0 + (t1 - t0) * f;
            let (rgb, a) = if picked { (ACCENT, 1.0) } else { (WHITE, 0.62) };
            if at > t0 + 0.5 {
                c.round(t0, mid - th / 2.0, at, mid + th / 2.0, th / 2.0, rgb, a * fade, 0.0);
            }
            c.disc(at, mid, ty.s(6.5), WHITE, fade);
        }
        Kind::Picker => {
            let room = ty.s(CONTROL_MAX - 36.0);
            let shown = c.fitted(value, ty.body, room);
            let a = if picked { PRIMARY } else { PRIMARY * 0.88 };
            let start = c.text_right(right - ty.s(18.0), base, &shown, ty.body, WHITE, a * fade);
            let ca = if picked { PRIMARY } else { FAINT };
            let (ch, t) = (ty.s(9.0), ty.s(1.5));
            c.chevron(right - ty.s(4.0), mid, ch, true, t, WHITE, ca * fade);
            c.chevron(start - ty.s(14.0), mid, ch, false, t, WHITE, ca * fade);
        }
        Kind::Action => {
            let w = control_width(c, ty, kind, value, values);
            let h = ty.s(30.0);
            let x0 = right - w;
            c.round(x0, mid - h / 2.0, right, mid + h / 2.0, ty.s(8.0), WHITE, if picked { 0.12 } else { 0.05 } * fade, 0.0);
            c.round(x0, mid - h / 2.0, right, mid + h / 2.0, ty.s(8.0), WHITE, 0.14 * fade, ty.hair());
            let shown = c.fitted(value, ty.body, w - ty.s(28.0));
            c.text(x0 + ty.s(14.0), base, &shown, ty.body, WHITE, PRIMARY * fade);
        }
        Kind::Open => {
            let shown = c.fitted(value, ty.caption, ty.s(CONTROL_MAX - 22.0));
            c.text_right(right - ty.s(18.0), mid + ty.s(4.4), &shown, ty.caption, WHITE, MUTED * fade);
            c.chevron(right - ty.s(4.0), mid, ty.s(9.0), true, ty.s(1.5), WHITE, if picked { PRIMARY } else { FAINT } * fade);
        }
        Kind::Plain => {
            let shown = c.fitted(value, ty.body, ty.s(CONTROL_MAX));
            c.text_right(right, base, &shown, ty.body, WHITE, if dim { FAINT } else { MUTED });
        }
    }
}

/// A help's first sentence: up to a full stop before a space ("-2.0", ".ini" go on).
fn first_sentence(text: &str) -> &str {
    let end = [text.find(". ").map(|i| i + 1), text.find('。').map(|i| i + '。'.len_utf8())].into_iter().flatten().min();
    end.map_or(text, |e| &text[..e]).trim()
}

/// The words of a tag for when a change takes effect.
fn applies_text(a: Applies) -> Option<&'static str> {
    Some(larp_core::i18n::text(match a {
        Applies::Now => "menu.when.now",
        Applies::Reset => "menu.when.reset",
        Applies::Restart => "menu.when.start",
        Applies::Env => "menu.when.env",
        Applies::Never => return None,
    }))
}

/// A small tag after a row's name, starting at `x`; its width. `strong`: a change waiting for
/// the next start.
fn tag(c: &mut Canvas, ty: &Type, x: f32, mid: f32, text: &str, strong: bool) -> f32 {
    let text = text.to_uppercase();
    let tw = c.measure(&text, ty.label);
    let (w, h) = (tw + ty.s(14.0), ty.s(18.0));
    if strong {
        c.round(x, mid - h / 2.0, x + w, mid + h / 2.0, h / 2.0, WHITE, 0.14, 0.0);
    } else {
        c.round(x, mid - h / 2.0, x + w, mid + h / 2.0, h / 2.0, WHITE, 0.16, ty.hair());
    }
    c.text(x + ty.s(7.0), mid + ty.s(4.0), &text, ty.label, WHITE, if strong { PRIMARY } else { MUTED });
    w
}

/// A key's glyph ending at `right`, its middle at `mid`: the pad's round button, or a key's cap.
/// Its width.
fn glyph(c: &mut Canvas, ty: &Type, right: f32, mid: f32, key: char, pad: bool) -> f32 {
    let cap = |c: &mut Canvas, text: &str| {
        let tw = c.measure(text, ty.key);
        let (w, h) = ((tw + ty.s(14.0)).max(ty.s(22.0)), ty.s(22.0));
        c.round(right - w, mid - h / 2.0, right, mid + h / 2.0, ty.s(5.0), WHITE, 0.06, 0.0);
        c.round(right - w, mid - h / 2.0, right, mid + h / 2.0, ty.s(5.0), WHITE, 0.22, ty.hair());
        c.text(right - w + (w - tw) / 2.0, mid + ty.s(4.0), text, ty.key, WHITE, PRIMARY);
        w
    };
    match key {
        'T' => cap(c, if pad { "LB  RB" } else { "Q  E" }),
        k if pad => {
            let r = ty.s(11.0);
            c.round(right - 2.0 * r, mid - r, right, mid + r, r, WHITE, 0.30, ty.s(1.3));
            let t = k.to_string();
            let tw = c.measure(&t, ty.key);
            c.text(right - r - tw / 2.0, mid + ty.s(4.0), &t, ty.key, WHITE, PRIMARY);
            2.0 * r
        }
        'A' => cap(c, "Enter"),
        'X' => cap(c, "Space"),
        'Y' => cap(c, "F"),
        _ => cap(c, "Esc"),
    }
}

/// A row as laid out: its kind of control and that control's width, the help shown under it,
/// its notes (the row picked), and its height.
struct Laid {
    kind: Kind,
    control_w: f32,
    help: Vec<String>,
    notes: Vec<(String, bool)>,
    height: f32,
}

/// The picture of `v` for an output `w` x `h`: the card alone, which the overlay puts in the
/// middle.
pub(super) fn paint(v: &View, w: u32, h: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
    if w < 64 || h < 36 {
        return None;
    }
    // A 1080-line output's pixel is the reference's; the menu's text size makes it all larger,
    // as far as the output has room.
    let fit = (w as f32 * 0.96 / W).min(h as f32 * 0.94 / H);
    let k = ((h as f32 / 1080.0).min(w as f32 / 1920.0) * v.text).min(fit);
    let ty = Type::new(k);
    let (cw, ch) = ((W * k).round() as u32, (H * k).round() as u32);
    let mut c = Canvas::new(cw, ch, v.chinese);
    let (fw, fh) = (cw as f32, ch as f32);
    let s = |x: f32| x * k;
    let radius = s(12.0);
    // The surface: the menu's see-through setting lets that much of the game through, less
    // strongly than the old look's (20 %, its default, gives 88 % solid).
    let solid = (1.0 - f32::from(v.see) / 100.0 * 0.6).clamp(0.3, 1.0);
    c.round(0.0, 0.0, fw, fh, radius, SURFACE, solid, 0.0);
    c.round(0.0, 0.0, fw, fh, radius, WHITE, 0.10, ty.hair());

    // ------------------------------------------------------------------ the tab column
    let hair = ty.hair();
    c.rect(s(SIDE).round(), hair, s(SIDE).round() + hair, s(H - FOOT).round(), WHITE, HAIRLINE);
    let title = c.fitted(&v.title, ty.label, s(SIDE - 40.0));
    c.text(s(24.0), s(40.0), &title, ty.label, WHITE, MUTED);
    // The tabs' tops, the untested ones after a label of their own; slid up when they do not
    // all fit and the one shown would be past the foot.
    let (tab_h, tab_gap) = (s(34.0), s(2.0));
    let mut tops = Vec::with_capacity(v.tab_names.len());
    let mut y = s(58.0);
    let mut label_at = None;
    for (i, _) in v.tab_names.iter().enumerate() {
        if v.untested.get(i).copied().unwrap_or(false) && label_at.is_none() && i > 0 {
            y += s(14.0);
            label_at = Some(y);
            y += s(24.0);
        }
        tops.push(y);
        y += tab_h + tab_gap;
    }
    let room_end = s(H - FOOT - 10.0);
    let slide = tops.get(v.tab).map_or(0.0, |&t| (t + tab_h - room_end).max(0.0));
    if let Some(ly) = label_at.map(|l| l - slide).filter(|&l| l > s(48.0)) {
        c.text(s(24.0), ly + s(14.0), &v.words.untested.to_uppercase(), ty.label, WHITE, FAINT);
    }
    for (i, name) in v.tab_names.iter().enumerate() {
        let top = tops[i] - slide;
        if top < s(48.0) || top + tab_h > room_end {
            continue;
        }
        let (x0, x1) = (s(12.0), s(SIDE - 12.0));
        let active = i == v.tab;
        if active {
            c.round(x0, top, x1, top + tab_h, s(8.0), WHITE, FILL * 1.3, 0.0);
            c.round(x0, top + s(9.0), x0 + s(3.0), top + tab_h - s(9.0), s(1.5), ACCENT, 1.0, 0.0);
        }
        let name = c.fitted(name, ty.body, x1 - x0 - s(28.0));
        let font = if active { ty.strong } else { ty.body };
        c.text(x0 + s(16.0), top + tab_h / 2.0 + s(5.2), &name, font, WHITE, if active { PRIMARY } else { MUTED });
    }

    // ------------------------------------------------------------------ the list
    let (x0, x1) = (s(SIDE + PAD), s(W - PAD));
    let name = v.tab_names.get(v.tab).cloned().unwrap_or_default();
    let name = c.fitted(&name, ty.hero, x1 - x0 - s(120.0));
    c.text(x0, s(54.0), &name, ty.hero, WHITE, PRIMARY);
    // Each line laid out first: the row picked is as tall as its help and notes.
    let mut laid: Vec<Option<Laid>> = Vec::with_capacity(v.lines.len());
    let mut last_help: Option<&str> = None;
    for (i, l) in v.lines.iter().enumerate() {
        match l {
            Line::Heading(_) => {
                last_help = None;
                laid.push(None);
            }
            Line::Row { value, values, control, .. } => {
                let picked = i == v.picked;
                let kind = kind_of(&mut c, &ty, *control, value, values);
                let control_w = control_width(&mut c, &ty, kind, value, values);
                let about = v.info.get(i).and_then(|x| x.as_ref()).map_or("", |x| x.0.as_str());
                // The row picked: the help as the old look gives it beside the list.
                let help_text = if picked && !v.help_text.is_empty() { v.help_text.as_str() } else { about };
                // The help's room: beside the control, under the name.
                let room = (x1 - x0 - control_w - s(28.0)).max(s(160.0));
                let help = if picked {
                    let mut lines = c.wrap(help_text, ty.caption, room);
                    if lines.len() > HELP_LINES {
                        lines.truncate(HELP_LINES);
                        let last = lines[HELP_LINES - 1].clone() + " …";
                        lines[HELP_LINES - 1] = c.fitted(&last, ty.caption, room);
                    }
                    lines
                } else if help_text.is_empty() || last_help == Some(help_text) {
                    // (The same help as the row before's, as every pad button has: once.)
                    Vec::new()
                } else {
                    vec![c.fitted(first_sentence(help_text), ty.caption, room)]
                };
                last_help = Some(help_text).filter(|t| !t.is_empty());
                let mut notes = Vec::new();
                if picked {
                    for note in &v.notes {
                        // A line after a tab: plain help after a note to heed.
                        let (heed, plain) = note.split_once('\t').unwrap_or((note.as_str(), ""));
                        for (part, strong) in [(heed, true), (plain, false)] {
                            for line in c.wrap(part, ty.caption, x1 - x0 - s(8.0)) {
                                if notes.len() < NOTE_LINES {
                                    notes.push((line, strong));
                                }
                            }
                        }
                    }
                }
                let text_h = s(24.0) + help.len() as f32 * s(LINE) + if notes.is_empty() { 0.0 } else { s(10.0) + notes.len() as f32 * s(LINE) };
                let height = (text_h + s(16.0)).max(s(ROW));
                laid.push(Some(Laid { kind, control_w, help, notes, height }));
            }
        }
    }
    let mut ys: Vec<(f32, f32)> = Vec::with_capacity(v.lines.len());
    let mut y = s(LIST_TOP);
    for (i, l) in v.lines.iter().enumerate() {
        let hh = match (&laid[i], l) {
            (Some(r), _) => r.height,
            (None, _) => {
                if i > 0 {
                    y += s(HEADING_GAP);
                }
                s(HEADING)
            }
        };
        ys.push((y, y + hh));
        y += hh;
    }
    let (top, bottom) = (s(LIST_TOP), s(LIST_BOTTOM));
    let content_end = y;
    let mut scroll: f32 = 0.0;
    if let Some(&(_, end)) = ys.get(v.picked) {
        let at = v.picked;
        let first = if at > 0 && matches!(v.lines[at - 1], Line::Heading(_)) { at - 1 } else { at };
        if end > bottom {
            scroll = end - bottom;
        }
        if ys[first].0 - scroll < top {
            scroll = ys[first].0 - top;
        }
    }
    scroll = scroll.clamp(0.0, (content_end - bottom).max(0.0));
    let mut counter = (0usize, 0usize);
    let mut picked_box = None;
    for (i, l) in v.lines.iter().enumerate() {
        if matches!(l, Line::Row { .. }) {
            counter.1 += 1;
            if i == v.picked {
                counter.0 = counter.1;
            }
        }
        let (y0, y1) = (ys[i].0 - scroll, ys[i].1 - scroll);
        if y0 < top - 0.5 || y1 > bottom + 0.5 {
            continue;
        }
        match (l, &laid[i]) {
            (Line::Heading(title), _) => {
                // A heading is not left at the foot without its first row.
                if ys.get(i + 1).is_some_and(|&(_, next)| next - scroll > bottom + 0.5) {
                    continue;
                }
                let title = c.fitted(title, ty.label, x1 - x0);
                c.text(x0, y1 - s(12.0), &title, ty.label, WHITE, MUTED);
            }
            (Line::Row { label, value, values, dim, pending, .. }, Some(r)) => {
                let picked = i == v.picked;
                let next_picked = i + 1 == v.picked;
                if picked {
                    c.round(x0 - s(14.0), y0 + s(2.0), x1 + s(14.0), y1 - s(2.0), s(8.0), WHITE, FILL, 0.0);
                    c.round(x0 - s(14.0), y0 + s(14.0), x0 - s(11.0), y1 - s(14.0), s(1.5), ACCENT, 1.0, 0.0);
                    picked_box = Some((y0, y1, r.control_w));
                } else if !next_picked && matches!(v.lines.get(i + 1), Some(Line::Row { .. })) {
                    c.rect(x0, (y1 - hair).round(), x1, (y1 - hair).round() + hair, WHITE, HAIRLINE * 0.8);
                }
                let one_line = r.help.is_empty() && r.notes.is_empty();
                let title_base = if one_line { (y0 + y1) / 2.0 + s(5.2) } else { y0 + s(26.0) };
                let mid = if one_line || !picked { (y0 + y1) / 2.0 } else { y0 + s(29.0) };
                let mid = if picked { mid.min(y0 + s(29.0)) } else { mid };
                // The name, cut to leave room for its tag and the control.
                let applies = v.info.get(i).and_then(|x| x.as_ref()).map_or(Applies::Never, |x| x.1);
                // (On the row picked; else only a change waiting for the next start, or a value the
                // environment fixes: a tag on every row would be noise.)
                let tag_text = applies_text(applies).filter(|_| picked || applies == Applies::Env || *pending);
                let tag_room = tag_text.map_or(0.0, |t| c.measure(&t.to_uppercase(), ty.label) + s(26.0));
                let name_room = (x1 - x0 - r.control_w - s(28.0) - tag_room).max(s(80.0));
                let name = c.fitted(label, ty.body, name_room);
                let a = if *dim { FAINT + 0.1 } else { PRIMARY };
                let nw = c.text(x0, title_base, &name, ty.body, WHITE, a);
                if let Some(t) = tag_text {
                    tag(&mut c, &ty, x0 + nw + s(10.0), title_base - s(5.0), t, *pending);
                }
                let mut hy = title_base + s(LINE + 2.0);
                for line in &r.help {
                    c.text(x0, hy, line, ty.caption, WHITE, if picked { 0.7 } else { MUTED });
                    hy += s(LINE);
                }
                if !r.notes.is_empty() {
                    hy += s(10.0);
                    for (line, strong) in &r.notes {
                        c.text(x0, hy, line, ty.caption, WHITE, if *strong { 0.84 } else { MUTED });
                        hy += s(LINE);
                    }
                }
                draw_control(&mut c, &ty, r.kind, value, values, x1, mid, picked, *dim);
            }
            _ => {}
        }
    }
    // Where the row picked is in the list: "7 / 24", at the right of the tab's name.
    if counter.0 > 0 {
        let t = format!("{}  /  {}", counter.0, counter.1);
        c.text_right(x1, s(52.0), &t, ty.caption.tabular(), WHITE, MUTED);
    }
    // More above or below: a thin bar at the list's right, as long as the part shown.
    let total = content_end - top;
    if total > bottom - top + 0.5 {
        let (bx0, bx1) = (fw - s(13.0), fw - s(10.0));
        let t0 = top + (bottom - top) * (scroll / total);
        let t1 = (t0 + (bottom - top) * (bottom - top) / total).min(bottom);
        c.round(bx0, t0, bx1, t1, s(1.5), WHITE, 0.18, 0.0);
    }

    // ------------------------------------------------------------------ the foot
    let foot = s(H - FOOT).round();
    c.rect(hair, foot, fw - hair, foot + hair, WHITE, HAIRLINE);
    let mid = foot + s(FOOT / 2.0);
    let mut right = fw - s(24.0);
    for (word, key) in v.words.buttons.iter().rev() {
        let ww = c.measure(word, ty.label);
        c.text(right - ww, mid + s(4.0), word, ty.label, WHITE, MUTED);
        right -= ww + s(8.0);
        right -= glyph(&mut c, &ty, right, mid, *key, v.pad);
        right -= s(22.0);
    }
    if let Some(note) = &v.foot_note {
        let shown = c.fitted(note, ty.caption, right - s(24.0) - s(10.0));
        c.text(s(24.0), mid + s(4.4), &shown, ty.caption, WHITE, 0.84);
    }

    // ------------------------------------------------------------------ a list to choose from
    if let (Some(k), Some((y0, y1, control_w))) = (v.choosing, picked_box)
        && !v.options.is_empty()
    {
        let item = s(32.0);
        let shown = v.options.len().min(9);
        let first = k.saturating_sub(shown / 2).min(v.options.len() - shown);
        let widest = v.options.iter().map(|o| c.measure(&o.0, ty.body)).fold(0.0, f32::max);
        let pw = (widest + s(56.0)).clamp(s(220.0).max(control_w), s(460.0));
        let ph = shown as f32 * item + s(12.0);
        let px1 = x1 + s(6.0);
        let px0 = px1 - pw;
        let below = y1 - s(4.0);
        let py0 = if below + ph <= foot - s(8.0) { below } else { (y0 - ph + s(4.0)).max(s(8.0)) };
        c.round(px0, py0, px1, py0 + ph, s(10.0), RAISED, 0.98, 0.0);
        c.round(px0, py0, px1, py0 + ph, s(10.0), WHITE, 0.12, ty.hair());
        for (n, (text, current)) in v.options.iter().enumerate().skip(first).take(shown) {
            let iy = py0 + s(6.0) + (n - first) as f32 * item;
            let cursor = n == k;
            if cursor {
                c.round(px0 + s(6.0), iy, px1 - s(6.0), iy + item, s(6.0), WHITE, 0.08, 0.0);
                c.round(px0 + s(6.0), iy + s(8.0), px0 + s(9.0), iy + item - s(8.0), s(1.5), ACCENT, 1.0, 0.0);
            }
            if *current {
                c.disc(px0 + s(20.0), iy + item / 2.0, s(3.0), ACCENT, 1.0);
            }
            let t = c.fitted(text, ty.body, pw - s(48.0));
            c.text(px0 + s(32.0), iy + item / 2.0 + s(5.2), &t, ty.body, WHITE, if cursor { PRIMARY } else { 0.72 });
        }
        // More above or below in the list.
        if v.options.len() > shown {
            let (t0, t1) = (py0 + s(6.0), py0 + ph - s(6.0));
            let a = t0 + (t1 - t0) * first as f32 / v.options.len() as f32;
            let b = t0 + (t1 - t0) * (first + shown) as f32 / v.options.len() as f32;
            c.round(px1 - s(5.0), a, px1 - s(3.0), b, s(1.0), WHITE, 0.2, 0.0);
        }
    }

    // ------------------------------------------------------------------ a question over it all
    if v.ask_reset {
        c.round(0.0, 0.0, fw, fh, radius, [0, 0, 0], 0.55, 0.0);
        let dw = s(520.0);
        let text = c.wrap(&v.words.reset_text, ty.caption, dw - s(48.0));
        let dh = s(24.0 + 30.0 + 8.0) + text.len() as f32 * s(LINE) + s(24.0 + 34.0 + 24.0);
        let (dx0, dy0) = ((fw - dw) / 2.0, (fh - dh) / 2.0);
        c.round(dx0, dy0, dx0 + dw, dy0 + dh, s(12.0), RAISED, 1.0, 0.0);
        c.round(dx0, dy0, dx0 + dw, dy0 + dh, s(12.0), WHITE, 0.12, ty.hair());
        let mut ty_ = dy0 + s(24.0 + 18.0);
        let heading = c.fitted(&v.words.reset_heading, ty.strong, dw - s(48.0));
        c.text(dx0 + s(24.0), ty_, &heading, ty.strong, WHITE, PRIMARY);
        ty_ += s(26.0);
        for l in &text {
            c.text(dx0 + s(24.0), ty_, l, ty.caption, WHITE, 0.7);
            ty_ += s(LINE);
        }
        let bh = s(34.0);
        let by = dy0 + dh - s(24.0) - bh;
        let mut right = dx0 + dw - s(24.0);
        for (word, key, primary) in [(&v.words.yes, 'A', true), (&v.words.no, 'B', false)] {
            let ww = c.measure(word, ty.label);
            let gw = if v.pad { s(22.0) } else { c.measure(if key == 'A' { "Enter" } else { "Esc" }, ty.key) + s(14.0) };
            let bw = ww + gw + s(14.0 + 10.0 + 14.0);
            let bx = right - bw;
            if primary {
                c.round(bx, by, right, by + bh, s(8.0), ACCENT, 1.0, 0.0);
            } else {
                c.round(bx, by, right, by + bh, s(8.0), WHITE, 0.08, 0.0);
            }
            glyph(&mut c, &ty, bx + s(14.0) + gw, by + bh / 2.0, key, v.pad);
            let ink = if primary { SURFACE } else { WHITE };
            c.text(bx + s(14.0) + gw + s(10.0), by + bh / 2.0 + s(4.0), word, ty.label, ink, if primary { 1.0 } else { PRIMARY });
            right = bx - s(10.0);
        }
    }
    Some((cw, ch, c.finish()))
}

#[cfg(test)]
mod tests {
    use super::super::super::State;
    use super::*;

    #[test]
    fn a_run_of_numbers_is_a_bar_and_a_shuffled_one_is_not() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(numeric_run(&v(&["0.20", "0.35", "0.50", "0.75", "1.00"])));
        assert!(numeric_run(&v(&["Default", "2000 MB", "2200 MB", "2500 MB", "3000 MB"])));
        assert!(numeric_run(&v(&["0 dB", "+2 dB", "+4 dB", "+6 dB", "+8 dB"])));
        assert!(!numeric_run(&v(&["50%", "0%", "25%", "75%", "100%"])));
        assert!(!numeric_run(&v(&["low", "medium", "high", "ultra", "max"])));
    }

    /// A PNG of RGB pixels.
    fn png(path: &std::path::Path, w: u32, h: u32, rgb: &[u8]) {
        let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
        for row in rgb.chunks_exact(w as usize * 3) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut packer = libdeflater::Compressor::new(libdeflater::CompressionLvl::new(6).unwrap());
        let mut z = vec![0; packer.zlib_compress_bound(raw.len())];
        let n = packer.zlib_compress(&raw, &mut z).unwrap();
        z.truncate(n);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&body);
            out.extend_from_slice(&libdeflater::crc32(&body).to_be_bytes());
        };
        let mut head = Vec::new();
        head.extend_from_slice(&w.to_be_bytes());
        head.extend_from_slice(&h.to_be_bytes());
        head.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(b"IHDR", &head);
        chunk(b"IDAT", &z);
        chunk(b"IEND", &[]);
        std::fs::write(path, out).unwrap();
    }

    /// The backdrop (a P6 PPM from `LARP_UI_BACKDROP`, else a grey ramp) stretched to `w` x `h`.
    fn backdrop(w: u32, h: u32) -> Vec<u8> {
        let src = std::env::var_os("LARP_UI_BACKDROP").and_then(|p| std::fs::read(p).ok()).and_then(|b| {
            let text = String::from_utf8_lossy(&b[..b.len().min(64)]).into_owned();
            let mut it = text.split_ascii_whitespace();
            (it.next()? == "P6").then_some(())?;
            let (sw, sh): (usize, usize) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
            let _max = it.next()?;
            // The pixels start after the fourth field's one white space.
            let mut fields = 0;
            let mut at = 0;
            let mut in_field = false;
            while fields < 4 {
                let ws = b[at].is_ascii_whitespace();
                if !ws && !in_field {
                    in_field = true;
                } else if ws && in_field {
                    in_field = false;
                    fields += 1;
                }
                at += 1;
            }
            Some((sw, sh, b[at..].to_vec()))
        });
        let mut out = vec![0u8; (w * h * 3) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let o = (y * w as usize + x) * 3;
                match &src {
                    Some((sw, sh, px)) => {
                        let fx = (x as f32 + 0.5) * *sw as f32 / w as f32 - 0.5;
                        let fy = (y as f32 + 0.5) * *sh as f32 / h as f32 - 0.5;
                        let (x0, y0) = (fx.floor().max(0.0) as usize, fy.floor().max(0.0) as usize);
                        let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
                        let (tx, ty) = ((fx - x0 as f32).clamp(0.0, 1.0), (fy - y0 as f32).clamp(0.0, 1.0));
                        for c in 0..3 {
                            let at = |xx: usize, yy: usize| f32::from(px[(yy * sw + xx) * 3 + c]);
                            let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
                            let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
                            out[o + c] = (top * (1.0 - ty) + bottom * ty).round() as u8;
                        }
                    }
                    None => {
                        let v = (60.0 + 120.0 * x as f32 / w as f32) as u8;
                        out[o..o + 3].copy_from_slice(&[v, v, v.saturating_add(10)]);
                    }
                }
            }
        }
        out
    }

    /// `pic` (straight-alpha RGBA) laid over `rgb` (`w` wide) at `(x, y)`.
    fn over(rgb: &mut [u8], w: u32, (pw, ph, px): &(u32, u32, Vec<[u8; 4]>), x: u32, y: u32) {
        for j in 0..*ph {
            for i in 0..*pw {
                let p = px[(j * pw + i) as usize];
                let a = f32::from(p[3]) / 255.0;
                let o = (((y + j) * w + x + i) * 3) as usize;
                if o + 2 >= rgb.len() {
                    continue;
                }
                for c in 0..3 {
                    rgb[o + c] = (f32::from(p[c]) * a + f32::from(rgb[o + c]) * (1.0 - a)).round() as u8;
                }
            }
        }
    }

    /// Pictures of the menu and the performance panels over a game frame at 1080p, 1440p and
    /// 4K, and of the classic look at 1440p, into `LARP_UI_SHOTS` (a folder):
    /// `cargo test -p larp-hle --lib sleek::tests::shots -- --ignored`.
    #[test]
    #[ignore]
    fn shots() {
        let Some(dir) = std::env::var_os("LARP_UI_SHOTS").map(std::path::PathBuf::from) else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let home = std::env::temp_dir().join(format!("larp-ui-shots-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut s = State {
            path: home.join("settings.ini"),
            file: super::super::super::file::File::parse(&super::super::super::file::default_text()),
            opts: larp_game::settings::SETTINGS
                .iter()
                .map(|def| super::super::super::Opt { def, wanted: None, running: None, queued: None, title: None, env: None })
                .collect(),
            menu: Default::default(),
            manager: None,
            live: false,
            applied: false,
        };
        let count = super::super::tabs(&s).len();
        s.menu.look.row = vec![0; count];
        let picks = [2usize, 4, 1, 3, 5, 0, 2, 6, 1, 3, 2, 4, 1, 3];
        let only = std::env::var("LARP_UI_ONLY").ok();
        for (w, h) in [(1920u32, 1080u32), (2560, 1440), (3840, 2160)] {
            let res = format!("{h}p");
            if only.as_deref().is_some_and(|o| !o.contains(&res)) {
                continue;
            }
            let base = backdrop(w, h);
            let shot = |name: &str, s: &State| {
                let v = super::super::view(s);
                let pic = paint(&v, w, h).unwrap();
                let mut rgb = base.clone();
                over(&mut rgb, w, &pic, (w - pic.0) / 2, (h - pic.1) / 2);
                png(&dir.join(format!("{name}-{res}.png")), w, h, &rgb);
            };
            for tab in 0..count {
                s.menu.look.tab = tab;
                s.menu.look.row[tab] = picks[tab % picks.len()];
                s.menu.look.pad = tab % 2 == 0;
                shot(&format!("menu-tab{tab:02}"), &s);
            }
            // The first tab scrolled to its end, a list open, the reset question.
            s.menu.look.tab = 0;
            s.menu.look.pad = true;
            s.menu.look.row[0] = 99;
            shot("menu-tab00-end", &s);
            for (tab, row) in [(0usize, 1usize), (1, 2)] {
                s.menu.look.tab = tab;
                s.menu.look.row[tab] = row;
                s.menu.look.choosing = Some(1);
                shot(&format!("menu-tab{tab:02}-list"), &s);
                s.menu.look.choosing = None;
            }
            // The Controls tab's keyboard and mouse rows (as the classic tab's): a key's row,
            // and the profile's list open.
            if let Some(tab) = super::super::tabs(&s).iter().position(|t| t.name == "look.tab.controls") {
                let list = super::super::rows(&super::super::tabs(&s)[tab]);
                s.menu.look.tab = tab;
                s.menu.look.pad = false;
                for (name, item, open) in [("keys", super::super::Item::KeyBind(2), None), ("profile-list", super::super::Item::KeyProfile, Some(0))] {
                    s.menu.look.row[tab] = list.iter().position(|&i| i == item).unwrap_or(0);
                    s.menu.look.choosing = open;
                    shot(&format!("menu-tab{tab:02}-{name}"), &s);
                }
                s.menu.look.choosing = None;
            }
            s.menu.look.tab = 0;
            s.menu.look.row[0] = 2;
            s.menu.look.ask_reset = true;
            s.menu.look.pad = false;
            shot("menu-reset-keys", &s);
            s.menu.look.ask_reset = false;
            // The performance panels: the medium card and the small pill in the corner.
            let margin = (14 * h).div_ceil(941);
            let [pill, card] = larp_gpu::overlay::preview_panels(h);
            for (name, pic) in [("telemetry-card", &card), ("telemetry-pill", &pill)] {
                let mut rgb = base.clone();
                over(&mut rgb, w, pic, margin, margin);
                png(&dir.join(format!("{name}-{res}.png")), w, h, &rgb);
            }
            // The classic look, for comparison.
            if h == 1440 {
                let mut rgb = base.clone();
                if let Some((pw, ph, px)) = larp_gpu::overlay::preview_classic_menu(&super::super::super::menu::classic_panel(&s), w, h) {
                    let pic = (pw, ph, px.iter().map(|p| [p[0], p[1], p[2], 255]).collect());
                    over(&mut rgb, w, &pic, (w - pw) / 2, (h - ph) / 2);
                }
                png(&dir.join(format!("classic-menu-{res}.png")), w, h, &rgb);
                let (small, medium) = larp_gpu::overlay::preview_classic_panels(h);
                let mut rgb = base.clone();
                over(&mut rgb, w, &medium, margin, margin);
                png(&dir.join(format!("classic-telemetry-card-{res}.png")), w, h, &rgb);
                let mut rgb = base.clone();
                over(&mut rgb, w, &small, margin, margin);
                png(&dir.join(format!("classic-telemetry-pill-{res}.png")), w, h, &rgb);
            }
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}
