//! Panels of text the layer draws over the frame it presents: the settings
//! menu (`larp_hle::settings`) in the middle, the performance panel
//! ([`perf`]) in the top left corner, and the pipelines' progress
//! (`crate::pipeline`) in the middle of the top, each shown and hidden on
//! its own.
//! Drawn on the host side, at the output size, after the title's frame is
//! copied into the swap chain's buffer.
//!
//! A panel is opaque. It is drawn into pixels on the processor once per
//! change of its content, into an upload buffer of its own, and each
//! present while it shows copies that buffer into the back buffer
//! (`CopyTextureRegion`), on either path a picture reaches the swap chain
//! by (`Host::present`, and frame generation's own presents). With none
//! shown, the present reads one flag and nothing else is done; nothing runs
//! on the recording threads.

mod font;
pub mod perf;
mod painted;
pub mod panels;
mod sleek;
pub mod ui;

/// Which look the menu and the performance panels have (`LARP_MENU_LOOK`, read once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuLook {
    /// Unset (or `sleek`): the sleek look ([`ui`]); the menu file's `style` may still ask for the
    /// classic panel.
    Sleek,
    /// `classic`: the menu and the panels as before the sleek look, whatever the menu file says.
    Classic,
    /// `plum`: the menu painted as Darner's F1 menu (the panels sleek).
    Plum,
}

/// `LARP_MENU_LOOK`, read the first time.
pub fn menu_look() -> MenuLook {
    static LOOK: std::sync::OnceLock<MenuLook> = std::sync::OnceLock::new();
    *LOOK.get_or_init(|| look_of(std::env::var("LARP_MENU_LOOK").ok().as_deref()))
}

fn look_of(value: Option<&str>) -> MenuLook {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("classic") => MenuLook::Classic,
        Some("plum") => MenuLook::Plum,
        _ => MenuLook::Sleek,
    }
}

/// Whether the performance panels are drawn as before the sleek look.
fn classic_panels() -> bool {
    menu_look() == MenuLook::Classic
}

/// The performance panels painted with sample figures, for pictures of the look made offline
/// (`larp_hle`'s menu shots): the small panel and the medium one, each its size and
/// straight-alpha pixels for an output `height` lines high.
#[doc(hidden)]
pub fn preview_panels(height: u32) -> [(u32, u32, Vec<[u8; 4]>); 2] {
    let pill = sleek::Pill { fps: 62.0, frame_ms: 16.1, low1_fps: 48.0, shown_fps: Some(124.0), counted: true, detail: true };
    let bars: Vec<(f32, bool)> = (0..120)
        .map(|i| {
            let wobble = ((i as f32 * 0.7).sin() + (i as f32 * 0.23).cos()) * 1.6;
            match i {
                37 => (31.0, true),
                88 => (26.5, true),
                _ => (16.1 + wobble, false),
            }
        })
        .collect();
    let pool = |p: crate::hostmem::Pool| perf::pool_colour(p);
    use sleek::Line;
    let stat = |label: &str, value: &str| Line::Stat { label: label.into(), value: value.into(), dot: None, warn: false, dim: false };
    let dot = |label: &str, value: &str, p| Line::Stat { label: label.into(), value: value.into(), dot: Some(pool(p)), warn: false, dim: false };
    use crate::hostmem::Pool;
    let card = sleek::Card {
        rate: Some((62.0, 16.1)),
        shown: Some(124.0),
        bars,
        top_ms: 33.3,
        lows: Some([20.8, 31.9, 33.4]),
        lines: vec![
            stat("GPU", "87%  ·  412 MB/frame"),
            stat(larp_core::i18n::text("perf.gpu_temp"), "64 °C"),
            stat("Commit", "9.8 GB"),
            stat("VRAM", "11.2 / 12.0 / 13.7 GB"),
            Line::Meter {
                parts: vec![(0.30, pool(Pool::Textures)), (0.16, pool(Pool::Streamed)), (0.12, pool(Pool::Geometry)), (0.08, pool(Pool::RayTracing)), (0.06, [84, 92, 110])],
                mark: Some(0.88),
            },
            dot("Textures", "4.1 GB", Pool::Textures),
            dot("Streamed", "2.2 GB", Pool::Streamed),
            dot("Geometry", "1.6 GB", Pool::Geometry),
            dot("Ray tracing", "1.1 GB", Pool::RayTracing),
            stat(larp_core::i18n::text("perf.pipelines"), "12 408"),
        ],
        graph: 120,
    };
    // (Tagged: the figures are made up.)
    [sleek::pill(&pill, height), sleek::card(&card, height)].map(|p| sleek::sample_tagged(p, height))
}

/// The classic look's pictures, for comparison: `panel` as the menu draws it in the middle of an
/// output `width` x `height` (its size and RGB pixels, none if it does not fit), as
/// [`copy::record`] does.
#[doc(hidden)]
pub fn preview_classic_menu(panel: &Panel, width: u32, height: u32) -> Option<(u32, u32, Vec<[u8; 3]>)> {
    let s = scale(panel, width, height);
    (s > 0).then(|| {
        let p = raster(panel, Look::menu(s));
        (p.width, p.height, p.pixels)
    })
}

/// The classic look's performance panels with sample figures for an output `height` lines high,
/// each tagged as sample data under it: the small one and the medium one (at the scale of a 96
/// DPI monitor), each its size and straight-alpha RGBA.
#[doc(hidden)]
pub fn preview_classic_panels(height: u32) -> ((u32, u32, Vec<[u8; 4]>), (u32, u32, Vec<[u8; 4]>)) {
    // (Tagged: the figures are made up.)
    let small = sleek::sample_tagged(painted::preview_small(height), height);
    let (w, h, px) = perf::preview_classic(height);
    let (w, h, px) = sleek::sample_tagged((w, h, px.into_iter().map(|[r, g, b]| [r, g, b, 255]).collect()), height);
    (small, (w, h, px))
}

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The colour of a span of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Heading,
    Text,
    Dim,
    /// A value as it stands.
    Value,
    /// A value fixed elsewhere (by the environment).
    Fixed,
    /// "Takes effect at once".
    Now,
    /// "Takes effect at the next start".
    Later,
    /// A colour of its own (the performance panel's memory pools).
    Rgb([u8; 3]),
}

/// What a row is, which sets its height and its background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Band {
    Plain,
    /// The panel's title row.
    Title,
    /// The row the cursor is on.
    Selected,
    /// A thin row with a line across.
    Rule,
    /// A bar graph across the row, oldest bar first, the newest against
    /// the right margin: each bar's height (255 the row's) and colour.
    /// Its spans are not drawn.
    Bars(Vec<(u8, Tone)>),
    /// A row of two lines' height whose first span is drawn at twice the
    /// size (each of its characters takes two columns); the other spans
    /// stand on its baseline.
    Head,
    /// A thin bar across the row, `thick` pixels high before scaling, a
    /// pixel below the row's top: a dim track, the parts laid on it from
    /// the left (each's length in 65,535ths of the track, and its colour),
    /// and a light mark across the row's height at `mark` (the same
    /// scale). The row is three pixels higher than the bar. Its spans are
    /// not drawn.
    Meter { parts: Vec<(u16, [u8; 3])>, mark: Option<u16>, thick: u8 },
}

/// Text at a column of the panel's grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub column: u16,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub band: Band,
    pub spans: Vec<Span>,
}

/// A panel: rows of spans on a grid `columns` characters wide (what is
/// past the edge is cut).
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub columns: u16,
    pub rows: Vec<Row>,
}

/// The columns kept clear between a row's left text and a value held
/// against its right edge, by [`Panel::fit`].
const FIT_GAP: u16 = 2;

impl Panel {
    /// Widens the panel to what its rows need, at least `least` columns, and
    /// moves every span held against the right edge (its last column the
    /// edge's) out with it. A row needs a span that ends past the edge, and
    /// a value at the edge [`FIT_GAP`] columns clear of the text before it.
    /// The panels lay their values against a width their English labels fit
    /// in; translated labels run longer ("não nomeada por nenhum pool" is 27
    /// columns of a 30-column panel), and a fixed width drew them under their
    /// values. A head row's first span takes two columns a character.
    pub fn fit(mut self, least: u16) -> Self {
        let edge = self.columns;
        let width = |row: &Row, i: usize| {
            let big = if row.band == Band::Head && i == 0 { 2 } else { 1 };
            larp_core::i18n::display_width(&row.spans[i].text) as u16 * big
        };
        let mut wanted = edge.max(least);
        for row in &self.rows {
            if matches!(row.band, Band::Bars(_) | Band::Meter { .. } | Band::Rule) {
                continue;
            }
            let mut spans: Vec<(u16, u16)> =
                (0..row.spans.len()).map(|i| (row.spans[i].column, row.spans[i].column + width(row, i))).collect();
            spans.sort_unstable();
            let mut reach = 0u16;
            for (start, end) in spans {
                if end == edge && start > 0 && reach > 0 {
                    // Moved out by what it lacks, it ends that far past the edge.
                    wanted = wanted.max(edge + (reach + FIT_GAP).saturating_sub(start));
                } else {
                    wanted = wanted.max(end);
                }
                reach = reach.max(end);
            }
        }
        let moved = wanted - edge;
        if moved > 0 {
            for row in &mut self.rows {
                for i in 0..row.spans.len() {
                    if row.spans[i].column + width(row, i) == edge && row.spans[i].column > 0 {
                        row.spans[i].column += moved;
                    }
                }
            }
        }
        self.columns = wanted;
        self
    }
}

/// A place a panel is drawn at, each with a panel of its own: the middle
/// of the output (the menu's, [`show`]), its top left corner
/// ([`show_in_corner`]) and the middle of its top ([`show_at_top`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Middle = 0,
    Corner = 1,
    Top = 2,
}

const PLACES: [Place; 3] = [Place::Middle, Place::Corner, Place::Top];

/// A place's panel: whether it shows, and the panel with its number (one
/// more at each show, over all places).
struct Slot {
    shown: AtomicBool,
    panel: Mutex<Option<(u64, Content)>>,
}

/// Paints a picture for an output `width` x `height`: its size and its
/// pixels (RGBA in display values, rows top to bottom; the alpha is how
/// solid each pixel is over the frame), or none if it does not fit.
pub type Painter = std::sync::Arc<dyn Fn(u32, u32) -> Option<(u32, u32, Vec<[u8; 4]>)> + Send + Sync>;

/// What a place shows: a panel of text, or a picture made ready before the
/// present (in tests also one painted at it, to compare).
#[derive(Clone)]
enum Content {
    Panel(Panel),
    #[cfg(test)]
    Painted(Painter),
    Ready(std::sync::Arc<Ready>),
}

/// A picture made ready for an output by the thread that painted it: in the
/// shape the output wants ([`squeeze`]), and its rows in upload memory. The
/// present records its copy and does nothing else for it. (Made at the
/// present, the panel's four a second took it 5 to 8 ms each: a longer frame
/// four times a second.)
struct Ready {
    output: painted::Output,
    picture: Picture,
    /// `picture`'s own pixels, its rows with nothing between them; none
    /// without a host, or where it had no memory for them.
    rows: Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource>,
}

/// `pixels` (straight alpha, `width` x `height`), painted for `output`, as the
/// overlay draws them there.
fn shaped((width, height, pixels): (u32, u32, Vec<[u8; 4]>), output: painted::Output) -> Option<Picture> {
    if width == 0 || height == 0 || pixels.len() != (width * height) as usize {
        return None;
    }
    let rgb = pixels.iter().map(|&[r, g, b, _]| [r, g, b]).collect();
    let picture = Picture { width, height, pixels: rgb, rgba: Some(pixels) };
    let (fx, fy) = output.squeeze_by();
    Some(squeeze(picture, fx, fy))
}

/// The last pictures a painter showed: held until the present has long taken
/// the next, so that their upload memory is released by the painter's thread
/// and not by the one that presents.
#[derive(Default)]
struct Shown([Option<std::sync::Arc<Ready>>; 2]);

impl Shown {
    fn keep(&mut self, ready: std::sync::Arc<Ready>) {
        self.0.swap(0, 1);
        let oldest = self.0[0].replace(ready);
        Self::let_go(oldest);
    }

    /// A release is a call into the driver: not begun once the process leaves
    /// (its memory then goes with it), and the end waits for one under way.
    fn let_go(ready: Option<std::sync::Arc<Ready>>) {
        match larp_core::leaving::driver_call() {
            Some(_call) => drop(ready),
            None => std::mem::forget(ready),
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        for ready in &mut self.0 {
            Self::let_go(ready.take());
        }
    }
}

impl Ready {
    /// The picture shaped, and its rows sent. On the painter's thread, with no
    /// lock held.
    fn new(painted: (u32, u32, Vec<[u8; 4]>), output: painted::Output) -> Option<std::sync::Arc<Ready>> {
        let picture = shaped(painted, output)?;
        let rows = picture.rgba.as_ref().and_then(|rgba| {
            let host = crate::host::host_if_initialized()?;
            // (Not begun once the process leaves, and its end waits for it.)
            let _call = larp_core::leaving::driver_call()?;
            copy::rows(host, rgba)
        });
        Some(std::sync::Arc::new(Ready { output, picture, rows }))
    }
}

static SLOTS: [Slot; 3] = [const { Slot { shown: AtomicBool::new(false), panel: Mutex::new(None) } }; 3];
/// Whether any panel shows: the one thing the present reads while none does.
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Held while a place's flag and [`SHOWN`] change together, so that one
/// place hiding does not clear [`SHOWN`] while the other is being shown.
static CHANGING: Mutex<()> = Mutex::new(());
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn put(place: Place, panel: Panel) -> u64 {
    put_content(place, Content::Panel(panel))
}

/// Puts `panel` at `place`; its number.
fn put_content(place: Place, panel: Content) -> u64 {
    let slot = &SLOTS[place as usize];
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    let before = slot.panel.lock().unwrap_or_else(|e| e.into_inner()).replace((number, panel));
    // (With the place's lock let go, which each present takes: it may be the last to hold upload memory.)
    drop(before);
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    slot.shown.store(true, Ordering::Release);
    SHOWN.store(true, Ordering::Release);
    number
}

fn take_away(place: Place) {
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    SLOTS[place as usize].shown.store(false, Ordering::Release);
    SHOWN.store(SLOTS.iter().any(|s| s.shown.load(Ordering::Acquire)), Ordering::Release);
}

/// Starts a thread that makes a place's pictures: the newest of what is sent to it (what came
/// between is passed over) is painted and made ready by `paint`, and `show` puts it there, if it
/// is still wanted, under whatever lock takes the place away. No present ever waits for it. It ends
/// when the sender goes. `paint` gives none when nothing is wanted any more: the pictures held go.
fn painting<T: Send + 'static, K: Send + 'static>(
    name: &'static str,
    place: Place,
    mut paint: impl FnMut(T) -> Option<(std::sync::Arc<Ready>, K)> + Send + 'static,
    show: impl Fn(K, &dyn Fn()) + Send + 'static,
) -> std::sync::mpsc::Sender<T> {
    let (to, from) = std::sync::mpsc::channel::<T>();
    let work = move || {
        let mut shown = Shown::default();
        while let Ok(mut asked) = from.recv() {
            while let Ok(newer) = from.try_recv() {
                asked = newer;
            }
            let Some((ready, of)) = paint(asked) else {
                shown = Shown::default();
                continue;
            };
            show(of, &|| {
                put_content(place, Content::Ready(ready.clone()));
            });
            shown.keep(ready);
        }
    };
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(work) {
        tracing::warn!("overlay: no thread {name} ({e})");
    }
    to
}

/// The menu in the middle ([`show_painted`]): what is to be painted, and the thread that does it.
struct Menu {
    to: Option<std::sync::mpsc::Sender<MenuAsk>>,
    /// The painter shown or being painted; none while the menu is closed.
    painter: Option<Painter>,
    /// One more at each closing: what was painted for an earlier opening is not shown.
    closings: u64,
    /// The output a present asked a new picture for, since the last [`show_painted`].
    again: Option<painted::Output>,
}

/// A picture to paint (`painter`: none once the menu closed) for `output`, or for the one the
/// last present had.
struct MenuAsk {
    painter: Option<Painter>,
    output: Option<painted::Output>,
    closings: u64,
}

static MENU: Mutex<Menu> = Mutex::new(Menu { to: None, painter: None, closings: 0, again: None });

fn menu() -> std::sync::MutexGuard<'static, Menu> {
    MENU.lock().unwrap_or_else(|e| e.into_inner())
}

impl Menu {
    /// Sends what the menu is now to its thread, made at the first time; false if there is none.
    fn send(&mut self, output: Option<painted::Output>) -> bool {
        let mut ask = MenuAsk { painter: self.painter.clone(), output, closings: self.closings };
        // (Twice: a thread that ended in a fault is made anew.)
        for _ in 0..2 {
            let to = self.to.get_or_insert_with(menu_thread);
            match to.send(ask) {
                Ok(()) => return true,
                Err(std::sync::mpsc::SendError(back)) => ask = back,
            }
            self.to = None;
        }
        false
    }

    /// The menu is closed: at once, and nothing painted for it is shown any more.
    fn close(&mut self) {
        self.closings += 1;
        self.again = None;
        if self.painter.take().is_some() {
            self.send(None);
        }
    }
}

fn menu_thread() -> std::sync::mpsc::Sender<MenuAsk> {
    let paint = |ask: MenuAsk| {
        let output = ask.output.unwrap_or_else(painted::output);
        let ready = Ready::new((ask.painter?)(output.width, output.height)?, output)?;
        Some((ready, ask.closings))
    };
    painting("larp-menu-panel", Place::Middle, paint, |closings, put| {
        let menu = menu();
        if menu.painter.is_some() && menu.closings == closings {
            put();
        }
    })
}

/// The present wants the menu for `output`, and what it has was made for another.
fn menu_again(output: painted::Output) {
    let mut menu = menu();
    if menu.painter.is_some() && menu.again.replace(output) != Some(output) {
        menu.send(Some(output));
    }
}

/// Shows `panel` in the middle from the next present on, in place of the
/// one shown there.
pub fn show(panel: Panel) {
    let mut menu = menu();
    menu.close();
    put(Place::Middle, panel);
}

/// Shows in the middle the picture `painter` paints for the output, as soon as it is painted (on a
/// thread of its own; the one shown before stays until then). Called again before that, the newer
/// one is painted next, and one that both came and went meanwhile never. False: there is no thread
/// to paint it.
pub fn show_painted(painter: Painter) -> bool {
    let mut menu = menu();
    menu.painter = Some(painter);
    menu.again = None;
    let sent = menu.send(None);
    if !sent {
        menu.painter = None;
    }
    sent
}

/// Shows no panel in the middle from the next present on.
pub fn hide() {
    let mut menu = menu();
    menu.close();
    take_away(Place::Middle);
}

/// The size of the output presented to, told before each present: what the panels are painted for.
pub(crate) fn output_is(width: u32, height: u32) {
    painted::asked(painted::Output { width, height, squeeze: squeeze_of(width, height) });
}

/// Shows `panel` in the top left corner from the next present on, in place
/// of the one shown there.
pub(crate) fn show_in_corner(panel: Panel) {
    put(Place::Corner, panel);
}

/// Shows no panel in the corner from the next present on.
pub(crate) fn hide_corner() {
    take_away(Place::Corner);
}

/// Shows `panel` in the middle of the top from the next present on, in
/// place of the one shown there.
pub(crate) fn show_at_top(panel: Panel) {
    put(Place::Top, panel);
}

/// Shows no panel at the top from the next present on.
pub(crate) fn hide_top() {
    take_away(Place::Top);
}

/// How long a [`toast`] stays.
const TOAST_FOR: std::time::Duration = std::time::Duration::from_millis(1800);

/// The panel of a [`toast`]: `text` on one row.
fn toast_panel(text: &str) -> Panel {
    Panel { columns: 0, rows: vec![Row { band: Band::Plain, spans: vec![Span { column: 0, text: text.to_owned(), tone: Tone::Value }] }] }
        .fit(8)
}

/// Shows `text` at the top for a moment ([`TOAST_FOR`]), a note one row
/// high (Darner's `display::toast`, 7ddf6d77). Whatever is put at the top
/// after it (the pipelines' progress) stays: only the toast itself is taken
/// away.
pub fn toast(text: &str) {
    let number = put(Place::Top, toast_panel(text));
    let _ = std::thread::Builder::new().name("larp-toast".into()).spawn(move || {
        std::thread::sleep(TOAST_FOR);
        // Held while taking it away, so a panel put meanwhile is not.
        let panel = SLOTS[Place::Top as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
        if panel.as_ref().map(|(n, _)| *n) == Some(number) {
            take_away(Place::Top);
        }
    });
}

/// Makes ahead what a panel or a toast over a back buffer of `format` is blended with
/// (`crate::beside::ahead`).
pub(crate) fn prewarm(host: &crate::host::Host, format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT) {
    blend::ready(host, format);
}

/// Whether a panel is to be drawn.
pub(crate) fn shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}

/// A cell of the grid before scaling: the smoothed glyph (10 x 18) and a
/// pixel of space on either side and below it.
const CELL_W: u32 = 12;
const GLYPH_H: u32 = 18;
/// Rows' heights before scaling, and the panel's margin.
const ROW_H: u32 = 26;
const TITLE_H: u32 = 34;
const RULE_H: u32 = 12;
const MARGIN: u32 = 20;

/// How a panel is drawn: the scale of its pixels, and its spacing before
/// scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// Pixels of the picture for one before scaling; need not be whole.
    scale: f32,
    /// Around the rows, and between the panel's sides and its text.
    margin: u32,
    /// A plain row's height.
    row: u32,
    /// A line around the panel.
    border: bool,
}

impl Look {
    /// The settings menu's, at a whole scale.
    fn menu(scale: u32) -> Look {
        Look { scale: scale as f32, margin: MARGIN, row: ROW_H, border: true }
    }

    /// The corner panel's: closer set, with no line around it.
    fn corner(scale: f32) -> Look {
        Look { scale, margin: 12, row: 22, border: false }
    }

    /// A length before scaling, in the picture's pixels.
    fn px(&self, v: u32) -> u32 {
        (v as f32 * self.scale).round() as u32
    }
}

const BACKGROUND: [u8; 3] = [16, 18, 24];
const BORDER: [u8; 3] = [58, 74, 102];
const TITLE_BAND: [u8; 3] = [26, 32, 46];
const SELECTED_BAND: [u8; 3] = [36, 54, 86];
const RULE: [u8; 3] = [46, 54, 70];
const MARK: [u8; 3] = [238, 241, 246];

fn tone(tone: Tone) -> [u8; 3] {
    match tone {
        Tone::Heading => [238, 241, 246],
        Tone::Text => [214, 220, 230],
        Tone::Dim => [128, 138, 152],
        Tone::Value => [146, 210, 255],
        Tone::Fixed => [228, 182, 100],
        Tone::Now => [132, 204, 148],
        Tone::Later => [212, 170, 112],
        Tone::Rgb(colour) => colour,
    }
}

fn row_height(band: &Band, look: &Look) -> u32 {
    match band {
        Band::Title => TITLE_H,
        Band::Rule => RULE_H,
        Band::Bars(_) | Band::Head => 2 * look.row,
        Band::Meter { thick, .. } => u32::from(*thick) + 3,
        Band::Plain | Band::Selected => look.row,
    }
}

/// Where the first row starts before scaling: a title row against the
/// border, any other a margin below it.
fn top(panel: &Panel, look: &Look) -> u32 {
    if panel.rows.first().is_some_and(|r| r.band == Band::Title) { 1 } else { look.margin }
}

/// The panel's size in pixels before scaling.
fn size(panel: &Panel, look: &Look) -> (u32, u32) {
    let width = 2 * look.margin + u32::from(panel.columns) * CELL_W;
    let height = top(panel, look) + look.margin + panel.rows.iter().map(|r| row_height(&r.band, look)).sum::<u32>();
    (width, height)
}

/// The largest whole scale at which the menu's panel fits the output, from
/// one for each 1080 rows of it; 0 if it does not fit at 1.
fn scale(panel: &Panel, width: u32, height: u32) -> u32 {
    let (w, h) = size(panel, &Look::menu(1));
    let mut s = (height / 1080).max(1);
    while s > 0 && (w * s > width || h * s > height) {
        s -= 1;
    }
    s
}

/// A panel drawn: `width` x `height` pixels, RGB, rows top to bottom.
pub(crate) struct Picture {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[u8; 3]>,
    /// A painted picture's own pixels with their alpha: blended over the
    /// frame where the pass for it can be made (`blend`).
    pub(crate) rgba: Option<Vec<[u8; 4]>>,
}

/// Draws `panel` as `look` has it. An edge is its place before scaling
/// times the look's scale, rounded to a pixel. A glyph's pixels are laid
/// over the picture by how much of each of the picture's they cover, so
/// text keeps its shape at a scale that is not whole; at a whole scale
/// every pixel is covered wholly or not at all.
fn raster(panel: &Panel, look: Look) -> Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let mut pixels = vec![BACKGROUND; (width * height) as usize];
    let mut fill = |x0: u32, y0: u32, x1: u32, y1: u32, colour: [u8; 3]| {
        let (x0, x1) = (x0.min(width), x1.min(width));
        for y in y0..y1.min(height) {
            let row = (y * width) as usize;
            if x0 < x1 {
                pixels[row + x0 as usize..row + x1 as usize].fill(colour);
            }
        }
    };
    if look.border {
        fill(0, 0, width, one, BORDER);
        fill(0, height - one, width, height, BORDER);
        fill(0, 0, one, height, BORDER);
        fill(width - one, 0, width, height, BORDER);
    }
    let mut y = top(panel, &look);
    // Text, drawn once the bands are down: column, top before scaling, the
    // glyphs' size (1, or 2 for a head row's first span), text, colour.
    let mut texts: Vec<(u32, u32, u32, &str, [u8; 3])> = Vec::new();
    for row in &panel.rows {
        let rh = row_height(&row.band, &look);
        let (y0, y1) = (px(y), px(y + rh));
        match &row.band {
            Band::Title => fill(one, y0, width - one, y1, TITLE_BAND),
            Band::Selected => fill(px(look.margin / 2), y0, width - px(look.margin / 2), y1, SELECTED_BAND),
            Band::Rule => {
                let line = px(y + rh / 2);
                fill(px(look.margin), line, width - px(look.margin), line + one, RULE);
            }
            Band::Bars(bars) => {
                // A baseline, and the bars standing on it in slots of three
                // (two of bar, one of gap) before scaling.
                let (left, right) = (look.margin, w - look.margin);
                let base = y + rh - 1;
                fill(px(left), px(base), px(right), y1, RULE);
                let shown = bars.len().min(((right - left) / 3) as usize);
                let mut x = right - shown as u32 * 3;
                for &(tall, tone_of) in &bars[bars.len() - shown..] {
                    let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                    fill(px(x), px(base - bar), px(x + 2), px(base), tone(tone_of));
                    x += 3;
                }
                y += rh;
                continue;
            }
            Band::Meter { parts, mark, thick } => {
                let (left, right) = (px(look.margin), px(w - look.margin));
                let (top, bottom) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                let bottom = bottom.max(top + 1);
                fill(left, top, right, bottom, RULE);
                let along = |at: u64| left + (at * u64::from(right - left) / u64::from(u16::MAX)) as u32;
                let mut at = 0u64;
                for &(len, colour) in parts {
                    let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                    fill(along(at), top, along(next), bottom, colour);
                    at = next;
                }
                if let Some(mark) = mark {
                    let x = along(u64::from(*mark)).min(right - one);
                    fill(x, y0, x + one, y1, MARK);
                }
                y += rh;
                continue;
            }
            Band::Plain | Band::Head => {}
        }
        // Glyphs sit in the middle of their row. In a head row the first
        // span's are twice the size and the others stand on its baseline (a
        // glyph's is 14 of its 18 rows down).
        let head = row.band == Band::Head;
        let first = y + rh.saturating_sub(GLYPH_H * if head { 2 } else { 1 }) / 2;
        for (n, span) in row.spans.iter().enumerate() {
            let (big, at) = match (head, n) {
                (true, 0) => (2, first),
                (true, _) => (1, first + 14),
                (false, _) => (1, first),
            };
            texts.push((u32::from(span.column), at, big, span.text.as_str(), tone(span.tone)));
        }
        y += rh;
    }
    let is_zh_tw = larp_core::i18n::language() == "zh-TW";
    for (column, top, big, text, colour) in texts {
        let mut col = column;
        for c in text.chars() {
            let cw = larp_core::i18n::char_width(c) as u32 * big;
            if col + cw > u32::from(panel.columns) {
                break;
            }
            if c == ' ' {
                col += cw;
                continue;
            }
            if c.is_ascii() {
                let glyph = font::glyph(c);
                let left = look.margin + col * CELL_W + big;
                // The picture's pixels for one of the glyph's.
                let k = look.scale * big as f32;
                let (x0, y0) = (px(left), px(top));
                let x1 = px(left + glyph[0].len() as u32 * big).min(width);
                let y1 = px(top + GLYPH_H * big).min(height);
                for y in y0..y1 {
                    let (v0, v1) = ((y - y0) as f32 / k, (y + 1 - y0) as f32 / k);
                    for x in x0..x1 {
                        let (u0, u1) = ((x - x0) as f32 / k, (x + 1 - x0) as f32 / k);
                        let mut cover = 0.0f32;
                        for gy in (v0 as usize)..glyph.len().min(v1.ceil() as usize) {
                            let tall = v1.min(gy as f32 + 1.0) - v0.max(gy as f32);
                            for gx in (u0 as usize)..glyph[gy].len().min(u1.ceil() as usize) {
                                if glyph[gy][gx] {
                                    cover += tall * (u1.min(gx as f32 + 1.0) - u0.max(gx as f32));
                                }
                            }
                        }
                        let cover = (cover / ((u1 - u0) * (v1 - v0))).clamp(0.0, 1.0);
                        if cover > 0.0 {
                            let at = (y * width + x) as usize;
                            let under = pixels[at];
                            pixels[at] = std::array::from_fn(|n| {
                                (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round() as u8
                            });
                        }
                    }
                }
            } else {
                let left = look.margin + col * CELL_W;
                let (x0, y0) = (px(left), px(top));
                let cell_w_px = px(cw * CELL_W).max(1);
                let cell_h_px = px(GLYPH_H * big).max(1);
                if let Some(mask) = font::rasterize_unicode(c, cell_w_px, cell_h_px, is_zh_tw) {
                    let x1 = (x0 + cell_w_px).min(width);
                    let y1 = (y0 + cell_h_px).min(height);
                    for y in y0..y1 {
                        let my = (y - y0) as usize;
                        for x in x0..x1 {
                            let mx = (x - x0) as usize;
                            let alpha = mask[my * cell_w_px as usize + mx];
                            if alpha > 0 {
                                let cover = f32::from(alpha) / 255.0;
                                let at = (y * width + x) as usize;
                                let under = pixels[at];
                                pixels[at] = std::array::from_fn(|n| {
                                    (f32::from(under[n]) + (f32::from(colour[n]) - f32::from(under[n])) * cover).round()
                                        as u8
                                });
                            }
                        }
                    }
                }
            }
            col += cw;
        }
    }
    Picture {
        width,
        height,
        pixels,
        rgba: None,
    }
}

/// How a back buffer's texel is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    /// Ten bits a colour in HDR10 (PQ over BT.2020): the colours made PQ
    /// with white at the paper white (`crate::hdr`).
    Rgb10a2Pq,
    /// Four half floats; the colours are made linear.
    Rgba16f,
}

impl Texel {
    pub(crate) fn bytes(self) -> usize {
        if self == Texel::Rgba16f { 8 } else { 4 }
    }
}

/// An f32 in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

/// Writes `picture` into `to`, rows `pitch` bytes apart, as `texel`s.
/// The colours are display values: stored as they are in the eight- and
/// ten-bit formats (which the title's frame fills with display values),
/// made linear for the float one.
///
/// # Safety
/// `to` must be writable for `pitch * picture.height` bytes, and `pitch`
/// at least `picture.width * texel.bytes()`.
pub(crate) unsafe fn encode(picture: &Picture, texel: Texel, to: *mut u8, pitch: usize) {
    let linear = |v: u8| {
        let c = f32::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    // PQ by colour: a panel has few of them, and the curve is dear.
    let mut pq_of = std::collections::HashMap::<[u8; 3], u32>::new();
    let paper_white = crate::hdr::paper_white();
    for y in 0..picture.height as usize {
        let row = &picture.pixels[y * picture.width as usize..(y + 1) * picture.width as usize];
        // SAFETY: inside the caller's rows.
        let out = unsafe { to.add(y * pitch) };
        for (x, &[r, g, b]) in row.iter().enumerate() {
            // SAFETY: as above; `x` is below the width.
            unsafe {
                match texel {
                    Texel::Rgba8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([r, g, b, 255]),
                    Texel::Bgra8 => out
                        .add(4 * x)
                        .cast::<[u8; 4]>()
                        .write_unaligned([b, g, r, 255]),
                    Texel::Rgb10a2 => {
                        let ten = |v: u8| u32::from(v) * 1023 / 255;
                        let v = ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30;
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgb10a2Pq => {
                        let v = *pq_of.entry([r, g, b]).or_insert_with(|| {
                            let [r, g, b] = crate::hdr::srgb_to_pq(
                                [f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0],
                                paper_white,
                            );
                            let ten = |v: f32| (v.clamp(0.0, 1.0) * 1023.0).round() as u32;
                            ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30
                        });
                        out.add(4 * x).cast::<u32>().write_unaligned(v);
                    }
                    Texel::Rgba16f => {
                        let v = [half(linear(r)), half(linear(g)), half(linear(b)), half(1.0)];
                        out.add(8 * x).cast::<[u16; 4]>().write_unaligned(v);
                    }
                }
            }
        }
    }
}

/// The panel to draw at `place`: its number, its picture and the look it
/// was drawn with (`look_of` gives it, or none if the panel does not fit),
/// unless it is the one numbered `drawn`. Drawn outside the place's lock,
/// which [`show`] takes.
fn picture(
    place: Place,
    drawn: u64,
    output: painted::Output,
    draw: impl FnOnce(&Panel) -> Option<(Picture, u32)>,
) -> Option<(u64, Drawing, u32)> {
    let (number, panel) = {
        let panel = SLOTS[place as usize].panel.lock().unwrap_or_else(|e| e.into_inner());
        let (number, panel) = panel.as_ref()?;
        if *number == drawn {
            return None;
        }
        (*number, panel.clone())
    };
    match panel {
        Content::Panel(panel) => {
            let (picture, inset) = draw(&panel)?;
            Some((number, Drawing::Here(picture), inset))
        }
        #[cfg(test)]
        Content::Painted(paint) => {
            let painted = paint(output.width, output.height)?;
            Some((number, Drawing::Here(shaped(painted, output)?), 0))
        }
        Content::Ready(ready) => {
            // (Told each time: what the painter makes the next one for.)
            painted::asked(output);
            // (The corner's is made anew four times a second by itself; the menu's is not.)
            if place == Place::Middle && ready.output != output {
                menu_again(output);
            }
            // (One of the output's size made for the window's shape of a moment ago
            // shows until the next: the panel does not go while a window is dragged.)
            let fits = (ready.output.width, ready.output.height) == (output.width, output.height);
            fits.then_some((number, Drawing::Ready(ready), 0))
        }
    }
}

/// A picture to record: drawn at this present, or made ready before it.
enum Drawing {
    Here(Picture),
    Ready(std::sync::Arc<Ready>),
}

impl Drawing {
    fn picture(&self) -> &Picture {
        match self {
            Drawing::Here(picture) => picture,
            Drawing::Ready(ready) => &ready.picture,
        }
    }

    /// The upload memory its rows lie in already.
    fn rows(&self) -> Option<&windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
        match self {
            Drawing::Here(_) => None,
            Drawing::Ready(ready) => ready.rows.as_ref(),
        }
    }
}

/// `picture` made `fx` as wide and `fy` as high, each pixel the mean of what it covers:
/// the window stretches the swap chain's buffer to another shape (a monitor wider than
/// 16:9), and the title's picture is drawn narrower to make up for it
/// (`planes::aspect_viewport`); so is a panel, or the window would stretch it.
fn squeeze(picture: Picture, fx: f32, fy: f32) -> Picture {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let nw = ((w as f32 * fx).round() as usize).clamp(1, w.max(1));
    let nh = ((h as f32 * fy).round() as usize).clamp(1, h.max(1));
    if nw == w && nh == h {
        return picture;
    }
    // Each of `to` taking the mean of the `from` it covers, along one axis.
    fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
        let step = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
                (a.floor() as usize..(b.ceil() as usize).min(from))
                    .map(|j| (j, ((j + 1) as f32).min(b) - (j as f32).max(a)))
                    .filter(|&(_, wt)| wt > 0.0)
                    .map(|(j, wt)| (j, wt / step))
                    .collect()
            })
            .collect()
    }
    // The pixels of `N` channels, `w` x `h`, made `nw` x `nh`.
    fn resample<const N: usize>(from: &[[u8; N]], (w, h): (usize, usize), (nw, nh): (usize, usize)) -> Vec<[u8; N]> {
        let (wx, wy) = (weights(w, nw), weights(h, nh));
        let mut across = vec![[0f32; N]; nw * h];
        for y in 0..h {
            for (x, taps) in wx.iter().enumerate() {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = from[y * w + j];
                    for n in 0..N {
                        sum[n] += f32::from(p[n]) * wt;
                    }
                }
                across[y * nw + x] = sum;
            }
        }
        let mut pixels = vec![[0u8; N]; nw * nh];
        for (y, taps) in wy.iter().enumerate() {
            for x in 0..nw {
                let mut sum = [0f32; N];
                for &(j, wt) in taps {
                    let p = across[j * nw + x];
                    for n in 0..N {
                        sum[n] += p[n] * wt;
                    }
                }
                pixels[y * nw + x] = sum.map(|v| v.round().clamp(0.0, 255.0) as u8);
            }
        }
        pixels
    }
    let rgba = picture.rgba.as_deref().map(|p| resample(p, (w, h), (nw, nh)));
    let pixels = match &rgba {
        Some(rgba) => rgba.iter().map(|&[r, g, b, _]| [r, g, b]).collect(),
        None => resample(&picture.pixels, (w, h), (nw, nh)),
    };
    Picture { width: nw as u32, height: nh as u32, pixels, rgba }
}

/// How much narrower (or lower) a panel is drawn on an output `width` x `height`, so that
/// the window's stretch gives it back its shape, in 4096ths: `(4096, 4096)` when the
/// window has the buffer's shape.
fn squeeze_of(width: u32, height: u32) -> (u32, u32) {
    match crate::planes::aspect_viewport([width, height]) {
        Some(vp) if width > 0 && height > 0 => (
            ((vp.Width / width as f32) * 4096.0).round().clamp(256.0, 4096.0) as u32,
            ((vp.Height / height as f32) * 4096.0).round().clamp(256.0, 4096.0) as u32,
        ),
        _ => (4096, 4096),
    }
}

pub(crate) use copy::record;

/// A painted picture blended over the back buffer by each pixel's alpha:
/// one triangle whose pixel shader reads the picture from an upload
/// buffer (after Darner's see-through pass, host/overlay.rs).
mod blend {
    use std::sync::{Mutex, OnceLock};

    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::s;

    use crate::host::{Host, transition};

    const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), SRV(t0)"
cbuffer Set : register(b0) { uint left; uint top; uint pitch; uint linear_light; uint wide; uint high; uint pq; float paper_white; };
ByteAddressBuffer picture : register(t0);
static const float PQ_M1 = 0.1593017578125, PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375, PQ_C2 = 18.8515625, PQ_C3 = 18.6875;
static const float3x3 BT709_TO_BT2020 = {
    0.6274039, 0.3292830, 0.0433131,
    0.0690973, 0.9195404, 0.0113623,
    0.0163914, 0.0880133, 0.8955953,
};
[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
[RootSignature(RS)]
float4 shade(float4 at : SV_Position) : SV_Target {
    // Kept inside the picture: helper lanes past its edge must not read
    // outside the buffer (a root view has no bounds check).
    uint2 p = uint2(clamp(int2(at.xy) - int2(left, top), int2(0, 0), int2(wide, high) - 1));
    uint word = picture.Load(p.y * pitch + p.x * 4);
    float4 c = float4(word & 255, (word >> 8) & 255, (word >> 16) & 255, word >> 24) / 255.0;
    if (linear_light != 0) {
        float3 lo = c.rgb / 12.92;
        float3 hi = pow((c.rgb + 0.055) / 1.055, 2.4);
        c.rgb = lerp(hi, lo, step(c.rgb, 0.04045));
    }
    if (pq != 0) {
        c.rgb = mul(BT709_TO_BT2020, pow(c.rgb, 2.2)) * (paper_white / 10000.0);
        float3 q = pow(saturate(c.rgb), PQ_M1);
        c.rgb = pow((PQ_C1 + PQ_C2 * q) / (1 + PQ_C3 * q), PQ_M2);
    }
    return c;
}
"#;

    struct Pass {
        root: ID3D12RootSignature,
        vs: Vec<u8>,
        ps: Vec<u8>,
        made: Mutex<Vec<(i32, Option<ID3D12PipelineState>)>>,
    }
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Pass {}
    // SAFETY: as above.
    unsafe impl Sync for Pass {}

    fn pass(host: &Host) -> Option<&'static Pass> {
        static PASS: OnceLock<Option<Pass>> = OnceLock::new();
        PASS.get_or_init(|| {
            let made = || -> windows::core::Result<Pass> {
                let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
                let ps = crate::host::compile(SOURCE, s!("shade"), s!("ps_5_1"))?;
                // SAFETY: the root signature is inside the pixel shader.
                let root: ID3D12RootSignature = unsafe { host.device.CreateRootSignature(0, &ps[..])? };
                Ok(Pass { root, vs, ps, made: Mutex::default() })
            };
            made().inspect_err(|e| tracing::warn!(error = %e, "overlay: no blend pass, the menu is drawn solid")).ok()
        })
        .as_ref()
    }

    fn pipeline(host: &Host, pass: &Pass, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        crate::beside::kept(&pass.made, format.0, || make(host, pass, format))
    }

    fn make(host: &Host, pass: &Pass, format: DXGI_FORMAT) -> Option<ID3D12PipelineState> {
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D12_BLEND_SRC_ALPHA,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ZERO,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0x7,
            ..Default::default()
        };
        let mut formats = [DXGI_FORMAT(0); 8];
        formats[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&pass.root),
                VS: code(&pass.vs[..]),
                PS: code(&pass.ps[..]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            host.device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        }
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "overlay: no blend pipeline for this format"))
        .ok()
    }

    fn takes(format: DXGI_FORMAT) -> bool {
        [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT]
            .contains(&format)
    }

    /// Whether a picture can be blended over a back buffer of `format`.
    pub(super) fn ready(host: &Host, format: DXGI_FORMAT) -> bool {
        takes(format) && pass(host).is_some_and(|p| pipeline(host, p, format).is_some())
    }

    /// Records `picture` (RGBA rows `pitch` bytes apart, `size` pixels)
    /// blended over `back` (a copy destination, left so) at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        (width, height): (u32, u32),
        picture: &ID3D12Resource,
        pitch: u32,
        at: (u32, u32),
        size: (u32, u32),
    ) -> bool {
        if !takes(format) || at.0 >= width || at.1 >= height {
            return false;
        }
        let Some(pass) = pass(host) else { return false };
        let Some(pipeline) = pipeline(host, pass, format) else { return false };
        let rtv = host.rtv(0, Some(back), None);
        let linear = u32::from(format == DXGI_FORMAT_R16G16B16A16_FLOAT);
        let pq = u32::from(format == DXGI_FORMAT_R10G10B10A2_UNORM && crate::hdr::hdr_active());
        let words = [at.0, at.1, pitch, linear, size.0.max(1), size.1.max(1), pq, crate::hdr::paper_white().to_bits()];
        let rect = RECT {
            left: at.0 as i32,
            top: at.1 as i32,
            right: (at.0 + size.0).min(width) as i32,
            bottom: (at.1 + size.1).min(height) as i32,
        };
        // SAFETY: an open list; live resources; the pass lives as long as the process.
        unsafe {
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            list.SetGraphicsRootSignature(&pass.root);
            list.SetPipelineState(&pipeline);
            list.SetGraphicsRoot32BitConstants(0, words.len() as u32, words.as_ptr().cast(), 0);
            list.SetGraphicsRootShaderResourceView(1, picture.GetGPUVirtualAddress());
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[rect]);
            list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        true
    }
}

/// The copy of the drawn panel into the back buffer (D3D12).
mod copy {
    use std::sync::Mutex;

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    use super::{Look, PLACES, Panel, Place, SLOTS, Texel, encode, picture, raster, scale, size, squeeze, squeeze_of};

    /// A place's drawn panel: an upload buffer laid out as a texture of the
    /// back buffer's format, for one output, and the number of the panel in
    /// it. A changed panel is drawn into a new buffer; the one before lives
    /// on with the lists that copy from it.
    struct Drawn {
        output: (u32, u32, i32, (u32, u32), Texel),
        buffer: Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)>,
        number: u64,
        /// How far the picture stands in from the output's edges (the
        /// corner's panel).
        inset: u32,
        /// The buffer holds RGBA blended over the frame, not a texture copied.
        blend: bool,
    }

    /// Between the corner's panel and the output's edges, before scaling.
    const CORNER_INSET: u32 = 16;

    /// The scale the corner's panel is drawn at: the monitor's scale for
    /// text (its DPI over 96) times how much the picture is stretched into
    /// the window, so that the panel is as large on the screen as the
    /// system's setting asks of text. At 96 DPI it is 3/4: the font's lines
    /// are 18 pixels, a little above the system's own text. In eighths, so
    /// that the panel's edges fall the same from one drawing to the next.
    fn corner_scale(back_height: u32) -> f32 {
        const AT_96_DPI: f32 = 0.75;
        let (dpi, client_height) = crate::host::shown_dpi().unwrap_or((96, back_height));
        let stretch = if client_height > 0 { back_height as f32 / client_height as f32 } else { 1.0 };
        ((dpi as f32 / 96.0 * AT_96_DPI * stretch * 8.0).round() / 8.0).clamp(0.5, 4.0)
    }

    static DRAWN: [Mutex<Option<Drawn>>; 3] = [const { Mutex::new(None) }; 3];

    fn texel(format: DXGI_FORMAT) -> Option<Texel> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Texel::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Texel::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM if crate::hdr::hdr_active() => Texel::Rgb10a2Pq,
            DXGI_FORMAT_R10G10B10A2_UNORM => Texel::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Texel::Rgba16f,
            _ => return None,
        })
    }

    /// Records into `list` the copies of the panels shown into `back` (in
    /// the copy-destination state, `width` x `height` of `format`), drawing
    /// a panel first if it changed. Returns the buffers copied from, which
    /// the caller keeps until the list has run; `None` if nothing was
    /// recorded.
    pub(crate) fn record(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Option<Vec<ID3D12Resource>> {
        let texel = texel(format)?;
        let buffers: Vec<ID3D12Resource> = PLACES
            .iter()
            .filter(|&&place| SLOTS[place as usize].shown.load(std::sync::atomic::Ordering::Acquire))
            .filter_map(|&place| record_one(host, list, back, format, texel, width, height, place))
            .collect();
        (!buffers.is_empty()).then_some(buffers)
    }

    /// `rgba` in upload memory of its own.
    pub(super) fn rows(host: &crate::host::Host, rgba: &[[u8; 4]]) -> Option<ID3D12Resource> {
        let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, rgba.len() as u64 * 4)?;
        // SAFETY: the new buffer, mapped, holds the picture's rows; nothing reads it yet.
        unsafe { std::ptr::copy_nonoverlapping(rgba.as_ptr().cast::<u8>(), data, rgba.len() * 4) };
        Some(resource)
    }

    /// [`record`] for the panel at `place`.
    #[allow(clippy::too_many_arguments)]
    fn record_one(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        texel: Texel,
        width: u32,
        height: u32,
        place: Place,
    ) -> Option<ID3D12Resource> {
        let mut drawn = DRAWN[place as usize].lock().unwrap_or_else(|e| e.into_inner());
        let sq = squeeze_of(width, height);
        let output = (width, height, format.0, sq, texel);
        if drawn.as_ref().is_some_and(|d| d.output != output) {
            *drawn = None;
        }
        let d = drawn.get_or_insert_with(|| Drawn { output, buffer: None, number: 0, inset: 0, blend: false });
        let (fx, fy) = (sq.0 as f32 / 4096.0, sq.1 as f32 / 4096.0);
        let draw = |panel: &Panel| {
            let (picture, inset) = match place {
                Place::Middle => {
                    let s = scale(panel, width, height);
                    (s > 0).then_some(())?;
                    (raster(panel, Look::menu(s)), 0)
                }
                Place::Corner | Place::Top => {
                    let look = Look::corner(corner_scale(height));
                    let (w, h) = size(panel, &look);
                    (look.px(w + 2 * CORNER_INSET) <= width && look.px(h + 2 * CORNER_INSET) <= height).then_some(())?;
                    (raster(panel, look), look.px(CORNER_INSET))
                }
            };
            Some((squeeze(picture, fx, fy), inset))
        };
        let for_output = super::painted::Output { width, height, squeeze: sq };
        if let Some((number, drawing, inset)) = picture(place, d.number, for_output, draw) {
            let picture = drawing.picture();
            if let Some(rgba) = picture.rgba.as_ref().filter(|_| super::blend::ready(host, format)) {
                let pitch = u64::from(picture.width) * 4;
                let resource = match drawing.rows() {
                    Some(rows) => rows.clone(),
                    None => rows(host, rgba)?,
                };
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: picture.width,
                        Height: picture.height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                };
                d.buffer = Some((resource, footprint));
                d.number = number;
                d.inset = 0;
                d.blend = true;
                return blended(host, list, back, format, width, height, d, place);
            }
            d.blend = false;
            let pitch = (picture.width as u64 * texel.bytes() as u64)
                .next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT));
            let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, pitch * u64::from(picture.height))?;
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: picture.width,
                    Height: picture.height,
                    Depth: 1,
                    RowPitch: pitch as u32,
                },
            };
            // SAFETY: the new buffer, mapped, is `pitch` bytes a row for the
            // picture's rows, and nothing reads it yet.
            unsafe { encode(picture, texel, data, pitch as usize) };
            d.buffer = Some((resource, footprint));
            d.number = number;
            d.inset = inset;
        }
        if d.blend {
            return blended(host, list, back, format, width, height, d, place);
        }
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        let inset = d.inset;
        if f.Width + inset > width || f.Height + inset > height {
            return None;
        }
        let (x, y) = match place {
            Place::Middle => ((width - f.Width) / 2, (height - f.Height) / 2),
            Place::Corner => super::panels::place((f.Width, f.Height), (width, height), inset),
            Place::Top => ((width - f.Width) / 2, inset),
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list; the back buffer is a copy destination and
        // holds the footprint at (x, y); the caller keeps the buffer until
        // the list has run.
        unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, None) };
        Some(buffer.clone())
    }

    /// The painted picture in `d`, blended over the middle of the output.
    fn blended(
        host: &crate::host::Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
        d: &Drawn,
        place: Place,
    ) -> Option<ID3D12Resource> {
        let (buffer, footprint) = d.buffer.as_ref()?;
        let f = footprint.Footprint;
        if f.Width > width || f.Height > height {
            return None;
        }
        let at = match place {
            Place::Corner => super::panels::place((f.Width, f.Height), (width, height), (14 * height).div_ceil(941)),
            _ => ((width - f.Width) / 2, (height - f.Height) / 2),
        };
        super::blend::draw(host, list, back, format, (width, height), buffer, f.RowPitch, at, (f.Width, f.Height))
            .then(|| buffer.clone())
    }

}

#[cfg(test)]
mod ready_tests;
/// Held by a test that shows something at [`Place::Top`].
#[cfg(test)]
static TOP: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::{Band, Panel, Row, Span, Tone};
    use super::{Content, Drawing, Place, Ready, painted, picture, put_content, shaped};

    /// A painted strip of `w` x `h` with every pixel its own.
    fn strip(w: u32, h: u32) -> (u32, u32, Vec<[u8; 4]>) {
        let mut v = 7u32;
        let mut next = || {
            v = v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (v >> 24) as u8
        };
        (w, h, (0..w * h).map(|_| [next(), next(), next(), next()]).collect())
    }

    /// A picture made ready before the present is the one the present would have made of the same
    /// strip, handed over as it is; at another output it does not show, and the output asked for
    /// is told to the painter.
    #[test]
    fn a_ready_picture_is_the_presents_own_and_only_for_its_output() {
        let _top = super::TOP.lock().unwrap_or_else(|e| e.into_inner());
        for squeeze in [(4096, 4096), (3072, 4096), (4096, 3000)] {
            let output = painted::Output { width: 2560, height: 1440, squeeze };
            let none = |_: &Panel| None;
            put_content(Place::Top, Content::Painted(std::sync::Arc::new(|_, _| Some(strip(301, 97)))));
            let (_, at_present, _) = picture(Place::Top, 0, output, none).expect("painted at the present");
            let ready = std::sync::Arc::new(Ready { output, picture: shaped(strip(301, 97), output).unwrap(), rows: None });
            let number = put_content(Place::Top, Content::Ready(ready.clone()));
            let (n, taken, _) = picture(Place::Top, 0, output, none).expect("made for this output");
            assert_eq!(n, number);
            assert!(matches!(&taken, Drawing::Ready(r) if std::sync::Arc::ptr_eq(r, &ready)), "copied");
            let (a, b) = (at_present.picture(), taken.picture());
            assert_eq!((a.width, a.height), (b.width, b.height));
            assert!(a.pixels == b.pixels && a.rgba == b.rgba, "another picture");
            assert!(picture(Place::Top, number, output, none).is_none(), "drawn already");
            let other = painted::Output { width: 1920, ..output };
            assert!(picture(Place::Top, 0, other, none).is_none(), "made for another output");
            assert_eq!(painted::output(), other, "the painter was not told");
            // The window's shape alone changed: shown until the next one, which is made for it.
            let dragged = painted::Output { squeeze: (3500, 4096), ..output };
            assert!(picture(Place::Top, 0, dragged, none).is_some(), "gone while the window is dragged");
            assert_eq!(painted::output(), dragged, "the painter was not told of the shape");
        }
        super::take_away(Place::Top);
    }

    const MENU_OUTPUT: painted::Output = painted::Output { width: 2560, height: 1440, squeeze: (4096, 4096) };

    /// A menu whose picture says which press it is of (its red), painted in `ms`.
    fn menu_of(press: u8, ms: u64) -> super::Painter {
        std::sync::Arc::new(move |_, _| {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            Some((2, 2, vec![[press, 0, 0, 255]; 4]))
        })
    }

    /// What presents to `output` show in the middle until `until`: each press shown once, in the
    /// order they came; and the longest any present took.
    fn presents(output: painted::Output, until: impl Fn(&[u8]) -> bool) -> (Vec<u8>, std::time::Duration) {
        use std::time::{Duration, Instant};
        let (mut seen, mut drawn, mut longest, from) = (Vec::new(), 0, Duration::ZERO, Instant::now());
        while !until(&seen) {
            assert!(from.elapsed() < Duration::from_secs(20), "never shown: {seen:?}");
            let began = Instant::now();
            super::output_is(output.width, output.height);
            if super::SLOTS[Place::Middle as usize].shown.load(super::Ordering::Acquire)
                && let Some((number, drawing, _)) = picture(Place::Middle, drawn, output, |_| None)
            {
                drawn = number;
                seen.push(drawing.picture().pixels[0][0]);
            }
            longest = longest.max(began.elapsed());
            std::thread::sleep(Duration::from_millis(2));
        }
        (seen, longest)
    }

    /// A menu that takes 150 ms to paint holds no present; the last picture shows until the new
    /// one is there; a fast run of presses ends on the last, none out of order; closing is at once
    /// and nothing painted for the menu that closed comes after.
    #[test]
    fn a_menu_painted_in_150_ms_holds_no_present_and_ends_on_the_last_press() {
        use std::time::{Duration, Instant};
        // (With the other tests that change the output the painters are told.)
        let _top = super::TOP.lock().unwrap_or_else(|e| e.into_inner());
        super::output_is(MENU_OUTPUT.width, MENU_OUTPUT.height);
        let quick = Duration::from_millis(100);
        // Asking does not wait for the painting either.
        let began = Instant::now();
        assert!(super::show_painted(menu_of(1, 150)));
        assert!(began.elapsed() < quick, "asking took {:?}", began.elapsed());
        let (seen, longest) = presents(MENU_OUTPUT, |s| s.last() == Some(&1));
        assert_eq!(seen, [1]);
        assert!(longest < quick, "a present took {longest:?}");
        // Twenty presses, one each 20 ms, from a thread of their own as the pad's are.
        let presses = std::thread::spawn(|| {
            for press in 2..=21 {
                assert!(super::show_painted(menu_of(press, 150)));
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let (seen, longest) = presents(MENU_OUTPUT, |s| s.last() == Some(&21));
        presses.join().expect("the presses");
        assert!(longest < quick, "a present took {longest:?}");
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "out of order: {seen:?}");
        assert!(seen.len() < 20, "each one painted, the last far behind the press: {seen:?}");
        // Another output: painted anew for it with no press.
        let smaller = painted::Output { width: 1920, height: 1080, squeeze: (4096, 4096) };
        assert_eq!(presents(smaller, |s| s.last() == Some(&21)).0, [21]);
        // Closing: at once, while one is being painted, and that one never shows.
        assert!(super::show_painted(menu_of(30, 150)));
        std::thread::sleep(Duration::from_millis(20));
        let began = Instant::now();
        super::hide();
        assert!(began.elapsed() < quick, "closing took {:?}", began.elapsed());
        let shows = || super::SLOTS[Place::Middle as usize].shown.load(super::Ordering::Acquire);
        // Opened again meanwhile: only the new one shows.
        assert!(!shows());
        assert!(super::show_painted(menu_of(31, 150)));
        assert_eq!(presents(smaller, |s| s.last() == Some(&31)).0, [31]);
        super::hide();
        std::thread::sleep(Duration::from_millis(400));
        assert!(!shows(), "shown after it closed");
    }

    /// What a refresh of the panel costs the thread that presents, made there and made ready:
    /// `--ignored --nocapture`.
    #[test]
    #[ignore = "prints times"]
    fn what_a_refresh_costs_the_present() {
        let _top = super::TOP.lock().unwrap_or_else(|e| e.into_inner());
        for squeeze in [(4096, 4096), (3072, 4096)] {
            let output = painted::Output { width: 2560, height: 1440, squeeze };
            let (w, h, pixels) = super::perf::sample_card(1440);
            let best = |f: &mut dyn FnMut()| {
                (0..20).map(|_| { let t = std::time::Instant::now(); f(); t.elapsed().as_secs_f64() * 1e3 }).fold(f64::MAX, f64::min)
            };
            let here = best(&mut || drop(std::hint::black_box(shaped((w, h, pixels.clone()), output))));
            let ready = std::sync::Arc::new(Ready { output, picture: shaped((w, h, pixels.clone()), output).unwrap(), rows: None });
            let number = put_content(Place::Top, Content::Ready(ready));
            let taken = best(&mut || drop(std::hint::black_box(picture(Place::Top, number - 1, output, |_| None))));
            println!("card {w} x {h}, squeezed by {squeeze:?}: at the present {here:.3} ms, made ready {taken:.4} ms");
        }
        super::take_away(Place::Top);
    }

    /// A toast is its text on one row, as wide as the text.
    #[test]
    fn a_toast_is_one_row_as_wide_as_its_text() {
        let p = super::toast_panel("Trigger strength: LT 60%  RT 75%");
        assert_eq!(p.rows.len(), 1);
        assert_eq!(p.rows[0].spans[0].text, "Trigger strength: LT 60%  RT 75%");
        assert_eq!(p.columns, 32);
        assert_eq!(super::toast_panel("Hi").columns, 8);
    }

    fn row(spans: &[(u16, &str)]) -> Row {
        Row {
            band: Band::Plain,
            spans: spans.iter().map(|&(column, text)| Span { column, text: text.into(), tone: Tone::Text }).collect(),
        }
    }

    fn columns(row: &Row) -> Vec<u16> {
        row.spans.iter().map(|s| s.column).collect()
    }

    #[test]
    fn a_panel_whose_labels_fit_keeps_its_width() {
        let panel = Panel { columns: 30, rows: vec![row(&[(0, "named by no pool"), (24, "504 MB")])] }.fit(0);
        assert_eq!(panel.columns, 30);
        assert_eq!(columns(&panel.rows[0]), [0, 24]);
    }

    #[test]
    fn a_long_label_widens_the_panel_and_moves_its_value_out() {
        let panel = Panel {
            columns: 30,
            rows: vec![row(&[(0, "não nomeada por nenhum pool"), (24, "504 MB")]), row(&[(0, "RAM"), (24, "6.3 GB")])],
        }
        .fit(0);
        // 27 columns of label, two clear, six of value.
        assert_eq!(panel.columns, 35);
        assert_eq!(columns(&panel.rows[0]), [0, 29]);
        assert_eq!(columns(&panel.rows[1]), [0, 29]);
    }

    #[test]
    fn a_title_past_the_edge_widens_the_panel() {
        let panel = Panel { columns: 40, rows: vec![row(&[(0, "Carregando cache de pipelines"), (27, "46016 / 84251")])] }
            .fit(0);
        assert_eq!(panel.columns, 44);
        assert_eq!(columns(&panel.rows[0]), [0, 31]);
    }

    #[test]
    fn the_width_does_not_fall_under_the_least_asked() {
        let panel = Panel { columns: 30, rows: vec![row(&[(0, "RAM"), (24, "6.3 GB")])] }.fit(33);
        assert_eq!(panel.columns, 33);
        assert_eq!(columns(&panel.rows[0]), [0, 27]);
    }

    #[test]
    fn a_head_rows_large_figure_counts_twice() {
        let head = Row {
            band: Band::Head,
            spans: vec![
                Span { column: 0, text: "144".into(), tone: Tone::Heading },
                Span { column: 7, text: "(288)".into(), tone: Tone::Text },
                Span { column: 13, text: "fps".into(), tone: Tone::Dim },
                Span { column: 23, text: "6.9 ms".into(), tone: Tone::Value },
            ],
        };
        let panel = Panel { columns: 29, rows: vec![head] }.fit(0);
        assert_eq!(panel.columns, 29);
    }
}
