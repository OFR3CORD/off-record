//! Where the card's time goes: as zones in the profiler (builds that are
//! its client, `larp_tracy::ON`), and in any build with the sums on as
//! sums by what ran, printed with the frame line ([`report`]). Nothing
//! otherwise. The sums are on for the test channel's installs
//! (`crate::channel::test`) and off for main; `LARP_CARD_TIMES=1` or `=0`
//! decides instead ([`times`]).
//!
//! A host list recorded while a profiler is connected, or with the sums
//! on, takes a timestamp
//! of the card's clock at its start ([`START`]) and wherever the work
//! recorded into it becomes another kind ([`mark`]): draws into another set of targets, dispatches of
//! another program, work of the layer's own, the title's next render
//! phase ([`title_records`]). Each of these places ends the host's render
//! pass anyway, or follows a call that did. The list's close takes the last
//! one and copies them all into a buffer of the list's that stays mapped;
//! with [`read_once`] (the default) the close takes the last one only, and
//! one list behind every list of its submission copies those of all its
//! lists ([`read_back`]), so that no list's end waits for its timestamps.
//!
//! Nothing waits for them. When the list's flight lands
//! ([`landed`], the thread that lands flights) the values are there, and
//! each stretch between two of them goes to the profiler as a zone on the
//! row of the host queue that ran the list, inside a zone for the title's
//! phase where one was named.
//!
//! What a zone's length is: the time between two timestamps on one queue.
//! The card runs both queues at once, so a zone holds whatever the other
//! queue's work took from it.
//! A list holds at most [`limit`] marks; what it records past them is in
//! the last zone.
//!
//! The layer's own lists, those no title list is recorded into, take
//! timestamps the same way ([`layer`]): each is one kind of work under a
//! name of its own, its first timestamp at its start, the last at its
//! close ([`layer_close`]). They are the sends ahead of a submission's
//! lists on the graphics queue (uploads into texture objects, the texture
//! events' uploads, readback objects' bytes,
//! card copies brought up to date, copies between card copies), and among
//! its lists on its queue the title's waits recorded again, the state
//! preludes, the copies back behind the lists, the compare of card copies,
//! and the present's copy. Their marks are kept on the thread that
//! prepares the submission ([`LAYERS`]) and go with its flight
//! ([`layers_sent`]), whose landing lands them in the order the queues ran
//! them ([`layers_landed`]). The time between two lists' zones on a queue
//! is the card idle, or lists that take no timestamps: the copy queue's
//! (below), the relay's fetch of card copies' pieces, which is no flight's,
//! and every list of a submission that was waited for at once, which lands
//! nothing.
//!
//! Frame generation's lists are no flight's either: with the sums on they
//! keep their marks themselves ([`OwnerLanded`]), and their owner lands each
//! once its fence says the list has run, when it next looks: at the title's
//! next present, before the next list it records, where its pacer wakes,
//! and when frame generation goes off. That is later than the flights
//! around it land, so a list that ran right before a report is summed in
//! the next one, and its time is in the time between lists of the first as
//! well: at most the lists of one of the title's frames.
//!
//! The copy queue's lists take none. Its timestamps are a query heap of
//! their own kind, and under vkd3d-proton the copy queue is the card's
//! transfer-only queue family where it has one (`device.c`,
//! `VKD3D_QUEUE_FAMILY_TRANSFER`), while the runtime resets and reads a
//! timestamp heap with `vkCmdResetQueryPool` and
//! `vkCmdCopyQueryPoolResults` in the list's own command buffer
//! (`command.c`, `d3d12_command_list_EndQuery`, `_ResolveQueryData`),
//! commands Vulkan allows on graphics and compute queues only. With them
//! on the copy queue's lists the card stopped at the third frame on the
//! NVIDIA driver. What the copy queue costs the host queues is in the time
//! their submissions stand behind a wait for it ([`behind`]).
//!
//! The sums (`LARP_CARD_TIMES`, [`times`]): each stretch between two
//! timestamps is added to its mark's name when the list lands, by queue, and
//! the frame line is followed by the heaviest forty. Dispatches go under
//! their program, and with the sums on so do draws, under their pipeline's
//! programs (not their set of targets, the profiler's coarser zones): a
//! timestamp wherever the draws change pipeline. Under vkd3d-proton that
//! does not end its render pass: a timestamp whose index the list has not
//! used yet is written inside the open pass, its reset moved to the list's
//! start (`d3d12_command_list_EndQuery`). A stretch runs to the
//! next mark, so it holds what the title recorded after the work it is
//! named for (clears, copies, barriers) and the layer's own work there.
//! The layer's upscaler is the exception: a mark behind it
//! ([`AFTER_UPSCALER`]) ends its stretch where its work ends.
//! Marks a full list could not take are counted ([`FULL`]): their work is
//! in the stretch of the list's last mark. With the sums on, the time
//! between the end of one list and the start of the next on a queue goes
//! there too ([`BETWEEN`], [`between`]): what no timestamp accounts for.
//! It is told apart by how the next list came to the queue ([`sending`]):
//! between two lists of one submission, which the queue had together;
//! before a submission's first list, the part before the submission was
//! sent, where the queue had nothing to run, and the part after, where it
//! had the list and did not begin it, by the waits the queue was told to
//! make ahead of the submission ([`behind`]: for the copy queue's fence,
//! the other queue's, the relay's fetch), with how long the submission
//! had been sent when the list ahead of it ended: one sent long before
//! did not stand for work that was sent just ahead of it. What else stands where the queue
//! had the list: lists that take no timestamps, the host's own step from
//! one list to the next, and the read-back of the list before, which is
//! behind its last timestamp. That last is measured: one
//! close in [`PROBE_EVERY`] reads its timestamps back twice with a
//! timestamp between, and the report scales what the first took. With
//! [`read_once`] the title lists' read-backs are no list's: they are all
//! in the list of read-backs behind its submission, a list of the layer's
//! own whose time is told under [`READ_ONCE`], and those measured are the
//! layer's own lists'. A submission behind a wait for the copy queue is
//! told by the kinds of copies the wait stood for too ([`behind_copies`]).
//!
//! What the sums cost, which is why main has them off. On the card: a
//! timestamp at each list's start, at each change of pipeline or dispatched
//! program and at its close (some thousands a frame at 6-10k draws), and
//! each list's read-back of them, which the report measures and names
//! ("the lists' read-backs of their timestamps"). A timestamp is a write
//! behind the work before it, which the work after it does not wait for;
//! what the timestamps themselves take is not measured apart (a run with
//! the sums off against one with them on tells it). In memory: each host
//! list that took a mark keeps, for as long as it lives, a heap of
//! [`limit`] + 2 timestamps (32 KiB on the card) and a
//! read-back buffer of twice that, 64 KiB, the least a buffer of its own
//! takes ([`stamps`]); some 600 lists alive make about 20 MB on the card
//! and 40 MB of the PC's. Each list of the layer's own in the air or kept
//! ([`SPARE`]) has a heap of three and a buffer of 64 KiB. On the
//! processor: a lock and the name's look-up at each mark on the title's
//! recording threads, the sums at each landing on the thread that lands
//! flights, the queue's clock read at each submission's first send, and
//! the counts kept beside them (`crate::framewaits`, `crate::tablefill`,
//! `crate::descriptor::stage::ways`): an atomic add at each draw.
//!
//! The kinds by the minute (`LARP_CARD_KINDS`, [`kinds`], on with the sums
//! unless `0`): the report's forty name half the card's work; the rest is
//! some 1,500 kinds too light for it. With this on, each draw and dispatch
//! is counted to the mark it is recorded under ([`mark_command`]: a plain
//! add of the recording thread's), and every minute the log takes one line
//! per kind seen in it, with its milliseconds, stretches and draws or
//! dispatches a frame, and the kinds summed by their last program and by
//! their first ([`kinds_text`]: at most [`KINDS_BYTES`], the lightest
//! summed in one line where more do not fit). Formatted and written on a
//! thread of its own.

use crate::host::HostList;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12GraphicsCommandList, ID3D12QueryHeap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// The mark at the start of a list ([`own`]): what the title records before
/// its first draw or dispatch there (clears, copies, barriers).
pub(crate) const START: &str = "list start, before a draw or dispatch";

/// The mark behind the layer's answer to the title's upscaler dispatch
/// ([`own`]; `crate::dlss`, `crate::fsr`): what the title records from
/// there to its next draw or dispatch (copies, clears, barriers), which
/// the stretches of the upscaler and of the layer's work with it would
/// hold otherwise.
pub(crate) const AFTER_UPSCALER: &str = "the title's work behind its upscaler dispatch";

/// Whether the card's time is summed by what ran: `LARP_CARD_TIMES` set
/// and not 0 (nor empty). Off where it is not set, the test channel too:
/// its timestamp queries and read-backs cost about 3 fps on a 4080 SUPER
/// (A/B 8, 2026-12-11: 38.4 on against 41.7 off). Said once in the log.
pub(crate) fn times() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = times_on(std::env::var("LARP_CARD_TIMES").ok().as_deref());
        if on {
            tracing::info!(
                "the card's time by what ran: summed and reported with the frame line \
                 (LARP_CARD_TIMES; it costs card time, 0 or unset turns it off)"
            );
        }
        on
    })
}

/// `LARP_CARD_TIMES=lists`: the sums ([`times`]) with each list's
/// timestamps at its start and close only, no marks between (no kinds by
/// program or pipeline, no kinds by the minute): the time between lists
/// ([`between`]) and the layer's own lists, at a fraction of the full
/// sums' cost on the card (those cost 39.2 against 46.2 fps off, 12-16).
pub(crate) fn lists_only() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = times() && lists_only_on(std::env::var("LARP_CARD_TIMES").ok().as_deref());
        if on {
            tracing::info!(
                "the card's time by what ran: lists' starts and closes only, no marks between them \
                 (LARP_CARD_TIMES=lists)"
            );
        }
        on
    })
}

/// [`lists_only`] from `LARP_CARD_TIMES` (`None`: not set).
fn lists_only_on(switch: Option<&str>) -> bool {
    switch.is_some_and(|v| v.trim().eq_ignore_ascii_case("lists"))
}

/// [`times`] from `LARP_CARD_TIMES` (`None`: not set).
fn times_on(switch: Option<&str>) -> bool {
    match switch.map(str::trim) {
        Some(value) => !value.is_empty() && value != "0",
        None => false,
    }
}

/// Whether the sums ([`times`]) also count each kind's draws and
/// dispatches and write every kind seen to the log once a minute
/// ([`kinds_text`]): `LARP_CARD_KINDS` not `0` nor `off` (on where it is not
/// set or empty). Never without the sums. Said once in the log.
pub(crate) fn kinds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = times() && !lists_only() && kinds_on(std::env::var("LARP_CARD_KINDS").ok().as_deref());
        if on {
            tracing::info!(
                "card kinds: every kind of the card's work, with its draws and dispatches counted, written to the log \
                 once a minute (LARP_CARD_KINDS=0 turns it off)"
            );
        }
        on
    })
}

/// [`kinds`] from `LARP_CARD_KINDS` (`None`: not set), with the sums on.
fn kinds_on(switch: Option<&str>) -> bool {
    switch
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// Whether lists take timestamps at all in this run.
#[inline(always)]
fn on() -> bool {
    larp_tracy::ON || times()
}

/// Whether a draw is marked by its pipeline and not by its targets.
#[inline(always)]
pub(crate) fn draws_by_pipeline() -> bool {
    times() && !lists_only()
}

/// Marks a list keeps: one timestamp each and one at the close. By
/// pipeline a list marks far more often than for the profiler's zones.
/// With the sums, the heap holds this and two more, 4096 timestamps: its
/// read-back buffer (twice the heap, [`Stamps::back`]) is then 64 KiB,
/// the least a buffer of its own takes. One more mark (4095, as it was)
/// made every list's buffer 65,552 bytes, which took 128 KiB.
fn limit() -> usize {
    if lists_only() {
        6
    } else if times() {
        4094
    } else {
        255
    }
}

/// Marks not taken since the last report because their list was full.
static FULL: AtomicU64 = AtomicU64::new(0);

/// Frames presented since the last report: what the sums are divided by.
/// (The frame line's own count is of its last second only, and the line
/// and the report come every five.)
static FRAMES: AtomicU64 = AtomicU64::new(0);

/// At each frame presented.
#[inline(always)]
pub(crate) fn frame() {
    if times() {
        FRAMES.fetch_add(1, Ordering::Relaxed);
    }
}

thread_local! {
    /// What the title is recording on this thread ([`title_records`]).
    static SCOPE: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Says what the title records on this thread from here on (`None`:
/// nothing named), and what was said before: the name of a zone around
/// the work recorded meanwhile. For a hook around a stretch of the
/// title's recording, which puts back what it got.
pub fn title_records(what: Option<&'static str>) -> Option<&'static str> {
    SCOPE.replace(what)
}

/// The timestamps of a list and where they are read.
struct Stamps {
    heap: ID3D12QueryHeap,
    /// Room for the heap's timestamps twice: a close reads them back into
    /// the first half, and a close that measures the read-back
    /// ([`PROBE_EVERY`]) into the second half first.
    back: ID3D12Resource,
    /// `back`, mapped for as long as it lives.
    at: *const u64,
    /// The heap's timestamps: the bytes of half of `back`, over 8.
    count: u32,
}

/// A place in a list where its work became another kind.
struct Mark {
    scope: Option<&'static str>,
    name: Cow<'static, str>,
    /// The draws and dispatches recorded under it ([`mark_command`]; with
    /// [`kinds`] only).
    commands: u32,
}

#[derive(Default)]
struct Marks {
    stamps: Option<Stamps>,
    /// Mark `i` is at timestamp `i`.
    marks: Vec<Mark>,
    /// Whether this recording takes timestamps: a profiler was connected
    /// at its first mark.
    on: bool,
    /// Timestamps the close copied out (0: none): one for each mark and
    /// the close's.
    closed: usize,
    /// The close measured its read-back ([`PROBE_EVERY`]): one more
    /// timestamp is behind those, taken after a read-back.
    probed: bool,
    /// The close left the read-back to the list of read-backs of the
    /// submission the list goes in ([`read_back`]).
    later: bool,
}

// SAFETY: the pointer is into a mapped buffer the struct owns.
unsafe impl Send for Marks {}

/// A host list's marks.
#[derive(Default)]
pub(crate) struct OnList {
    /// What the last mark was for (0: none since the reset).
    key: AtomicU64,
    /// Draws and dispatches recorded since the last mark taken
    /// ([`mark_command`]): the recording thread's alone, as the list is.
    commands: AtomicU32,
    marks: Mutex<Marks>,
}

impl OnList {
    fn marks(&self) -> std::sync::MutexGuard<'_, Marks> {
        self.marks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// For a list taken into use again.
    pub(crate) fn reset(&self) {
        if !on() {
            return;
        }
        self.key.store(0, Ordering::Relaxed);
        self.commands.store(0, Ordering::Relaxed);
        let mut m = self.marks();
        m.marks.clear();
        (m.on, m.closed, m.probed, m.later) = (false, 0, false, false);
    }
}

/// Discards any recorded marks on a list that is skipped without submission,
/// so `landed` does not read stale or unpopulated GPU timestamps for it.
pub(crate) fn discard(list: &HostList) {
    list.zones.reset();
}

/// A heap of `count` timestamps for a list and its read-back buffer: one
/// for each mark the list may take, the close's, and the one a close that
/// measures its read-back takes.
fn stamps(count: u32) -> Option<Stamps> {
    let device = &crate::host::host()?.device;
    let mut heap: Option<ID3D12QueryHeap> = None;
    let mut back: Option<ID3D12Resource> = None;
    let readback = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(count) * 8 * 2,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut at = std::ptr::null_mut();
    // SAFETY: plain object creation; a read-back buffer may stay mapped.
    unsafe {
        device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: count,
                    NodeMask: 0,
                },
                &mut heap,
            )
            .ok()?;
        device
            .CreateCommittedResource(
                &readback,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut back,
            )
            .ok()?;
        back.as_ref()?.Map(0, None, Some(&mut at)).ok()?;
    }
    crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &readback, back.as_ref()?);
    Some(Stamps {
        heap: heap?,
        back: back?,
        at: at.cast(),
        count,
    })
}

/// Before work of kind `what` (not 0) is recorded into `list`: a mark
/// named by `name` if the last one was for another kind or under another
/// phase of the title's.
#[inline(always)]
pub(crate) fn mark(list: &HostList, what: u64, name: impl FnOnce() -> Cow<'static, str>) {
    if !on() || (lists_only() && what != START.as_ptr() as u64) {
        return;
    }
    mark_on(list, what, name);
}

/// [`mark`] before one draw or dispatch, counted to the mark it is
/// recorded under with [`kinds`] on.
#[inline(always)]
pub(crate) fn mark_command(list: &HostList, what: u64, name: impl FnOnce() -> Cow<'static, str>) {
    if !on() || lists_only() {
        return;
    }
    mark_on(list, what, name);
    if kinds() {
        // The recording thread's alone: no read-modify-write needed.
        let commands = &list.zones.commands;
        commands.store(
            commands.load(Ordering::Relaxed).wrapping_add(1),
            Ordering::Relaxed,
        );
    }
}

/// [`mark`], with the marks on.
#[inline(always)]
fn mark_on(list: &HostList, what: u64, name: impl FnOnce() -> Cow<'static, str>) {
    let scope = SCOPE.get();
    let key = (what ^ scope.map_or(0, |s| (s.as_ptr() as u64).rotate_left(32))) | 1;
    if list.zones.key.load(Ordering::Relaxed) != key {
        marked(&list.list, &list.zones, key, scope, name());
    }
}

/// [`mark`] for work of the layer's own, by its name.
#[inline(always)]
pub(crate) fn own(list: &HostList, name: &'static str) {
    mark(list, name.as_ptr() as u64, || Cow::Borrowed(name));
}

/// Runs `f` under the name `name` of the layer's own work, then puts what is recorded after
/// it back under the mark that stood before: for work of the layer's that goes onto a list
/// in the middle of a title command's recording, behind that command's own mark
/// (`crate::rt::flush_tops` from a program's structure views).
pub(crate) fn own_within(list: &HostList, name: &'static str, f: impl FnOnce()) {
    if !on() {
        f();
        return;
    }
    let key = list.zones.key.load(Ordering::Relaxed);
    let stood = list.zones.marks().marks.last().map(|m| (m.scope, m.name.clone()));
    own(list, name);
    f();
    if let Some((scope, name)) = stood
        && list.zones.key.load(Ordering::Relaxed) != key
    {
        marked(&list.list, &list.zones, key, scope, name);
    }
}

/// A mark of `zones`, the marks of `list`, open.
fn marked(
    list: &ID3D12GraphicsCommandList,
    zones: &OnList,
    key: u64,
    scope: Option<&'static str>,
    name: Cow<'static, str>,
) {
    zones.key.store(key, Ordering::Relaxed);
    let mut m = zones.marks();
    if m.marks.is_empty() {
        m.on = times() || larp_tracy::connected();
        if m.on && m.stamps.is_none() {
            m.stamps = stamps(limit() as u32 + 2);
            m.on = m.stamps.is_some();
        }
    }
    if !m.on {
        return;
    }
    if m.marks.len() == limit() {
        FULL.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let at = m.marks.len() as u32;
    if let Some(stamps) = &m.stamps {
        // SAFETY: an open list and its own heap.
        unsafe { list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
    }
    // What was recorded since the last mark was under it.
    let commands = zones.commands.swap(0, Ordering::Relaxed);
    if let Some(last) = m.marks.last_mut() {
        last.commands = last.commands.wrapping_add(commands);
    }
    m.marks.push(Mark {
        scope,
        name,
        commands: 0,
    });
}

/// At the close of `list`, behind everything recorded into it: the last
/// timestamp, and all of them into the list's buffer.
/// With [`read_once`] the read-back is not the list's: its submission's
/// list of read-backs takes it ([`read_back`]).
pub(crate) fn close(list: &HostList) {
    if !on() {
        return;
    }
    close_on(&list.list, &list.zones, read_once());
}

/// [`close`] of `list`, whose marks are `zones`; `later`: the read-back
/// is left to the submission's list of read-backs ([`read_back`]).
fn close_on(list: &ID3D12GraphicsCommandList, zones: &OnList, later: bool) {
    let mut m = zones.marks();
    let count = m.marks.len() as u32;
    if !m.on || count == 0 {
        return;
    }
    // What was recorded since the last mark was under it.
    let commands = zones.commands.swap(0, Ordering::Relaxed);
    if let Some(last) = m.marks.last_mut() {
        last.commands = last.commands.wrapping_add(commands);
    }
    let Some(stamps) = &m.stamps else {
        return;
    };
    if later {
        // SAFETY: an open list and its own heap.
        unsafe { list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, count) };
        (m.closed, m.probed, m.later) = (count as usize + 1, false, true);
        return;
    }
    // One close in so many measures what the read-back takes: the same
    // read-back first, into the buffer's second half, and a timestamp
    // behind it. The read-back that counts then takes that timestamp too.
    let probed = times() && PROBES.fetch_add(1, Ordering::Relaxed) % PROBE_EVERY == 0;
    // SAFETY: an open list, its own heap and read-back buffer.
    unsafe {
        list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, count);
        if probed {
            let half = u64::from(stamps.count) * 8;
            list.ResolveQueryData(
                &stamps.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                count + 1,
                &stamps.back,
                half,
            );
            list.EndQuery(&stamps.heap, D3D12_QUERY_TYPE_TIMESTAMP, count + 1);
        }
        list.ResolveQueryData(
            &stamps.heap,
            D3D12_QUERY_TYPE_TIMESTAMP,
            0,
            count + 1 + u32::from(probed),
            &stamps.back,
            0,
        );
    }
    (m.closed, m.probed) = (count as usize + 1, probed);
}

/// `LARP_CARD_TIMES_READ_ONCE` (on unless `0` or `off`): a title list's
/// close takes its last timestamp and leaves the read-back of them all to
/// one list behind every list of its submission, which reads back those
/// of every list it sent ([`read_back`], [`READ_ONCE`]).
///
/// Why. A read-back of timestamps (`ResolveQueryData`) cannot begin before
/// the timestamps it reads are written, and those are written once the
/// work before them is done: a read-back at each list's close held the
/// card at the end of every list until all of its work had drained, and
/// the next list began only behind that, where it could otherwise begin
/// while the last draws of the one before still ran. The play logs of
/// 12-08: some 200 lists a frame, the read-backs 0.6-1.7 ms a
/// frame by those measured, most of the time between two lists of one
/// submission (0.8 ms a frame in 195 stretches on a 4080 SUPER, 4 us
/// each). One list behind them holds the card once a submission, before
/// it ends anyway; its own time is told under its name ([`READ_ONCE`]).
/// What a list's timestamps say is the same: its last is taken at its
/// close as before, and they are all read once its flight has landed,
/// which is behind the list of read-backs. The layer's own lists
/// ([`layer_close`]) still read theirs back each (a few a submission), and
/// one close in [`PROBE_EVERY`] of those still measures it.
pub(crate) fn read_once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_CARD_TIMES_READ_ONCE")
            .ok()
            .map(|v| v.trim().to_owned())
            .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"));
        if on && times() {
            tracing::info!(
                "the card's time by what ran: each submission's lists' timestamps read back at once behind them \
                 (LARP_CARD_TIMES_READ_ONCE=0 reads each list's back at its close)"
            );
        }
        on
    })
}

/// The name of a submission's list of read-backs ([`read_back`]).
pub(crate) const READ_ONCE: &str =
    "layer: the lists' read-backs of their timestamps, at once behind them";

/// Into `into`, a list behind every list of the submission `list` goes in:
/// the read-back of `list`'s timestamps, if its close left it there
/// ([`read_once`]). Whether it did.
pub(crate) fn read_back(into: &ID3D12GraphicsCommandList, list: &HostList) -> bool {
    if !on() {
        return false;
    }
    let m = list.zones.marks();
    if !m.later || m.closed == 0 {
        return false;
    }
    let Some(stamps) = &m.stamps else {
        return false;
    };
    // SAFETY: an open list; the list's heap, whose timestamps up to
    // `closed` its run writes ahead of this one, and its read-back buffer.
    unsafe {
        into.ResolveQueryData(
            &stamps.heap,
            D3D12_QUERY_TYPE_TIMESTAMP,
            0,
            m.closed as u32,
            &stamps.back,
            0,
        );
    }
    true
}

/// Whether `list`'s close left the read-back of its timestamps to its
/// submission's list of read-backs ([`read_back`]).
pub(crate) fn later(list: &HostList) -> bool {
    on() && {
        let m = list.zones.marks();
        m.later && m.closed != 0
    }
}

/// `list`'s read-back was left to its submission's list of read-backs
/// ([`read_back`]), and there is none: its landing reads nothing.
pub(crate) fn unread(list: &HostList) {
    if !on() {
        return;
    }
    let mut m = list.zones.marks();
    if m.later {
        m.closed = 0;
    }
}

/// A list's read-back of its timestamps is on the card behind its last
/// timestamp, in the time before the next list ([`between`]). One close in
/// this many measures it, on lists as they come.
const PROBE_EVERY: u64 = 8;

/// The closes since the start, for [`PROBE_EVERY`].
static PROBES: AtomicU64 = AtomicU64::new(0);

/// What the measured read-backs took since the last report, per host queue.
static READ_BACKS: [Mutex<Sum>; 2] = [const {
    Mutex::new(Sum {
        stretches: 0,
        ticks: 0,
        longest: 0,
        commands: 0,
    })
}; 2];

/// A list of the layer's own ([`layer`]), one recording of it: its one
/// mark, the host queue that runs it, and where among its submission's
/// lists it runs.
pub(crate) struct Layer {
    /// The list, for [`layer_close`] to find it by.
    list: usize,
    zones: OnList,
    queue: usize,
    /// Sent to the graphics queue at once, ahead of its submission's
    /// lists; else among them, on the submission's queue.
    ahead: bool,
    /// Among them: before the submission's title list of this place in
    /// the order they run (their number: behind all of them). Set by
    /// [`layers_before`].
    at: Option<usize>,
    /// Sent ahead: how it was sent, a submission of its own. Among the
    /// submission's lists, it is sent as they are.
    sent: Sending,
    /// Sent ahead, but kept for the submission's own call and sent in it
    /// (`LARP_FOLD_SENDS`, `LARP_SUBMIT_MERGE`; [`folding`]): sent as the
    /// submission's lists are, though it runs ahead of them.
    folded: bool,
}

/// How a list of the layer's own came to its queue, for its landing: its
/// own send where it went ahead in a call of its own, else as its
/// submission's lists (`sent`, the flight's).
fn layer_sending(ahead: bool, folded: bool, own: Sending, sent: Sending) -> Sending {
    if ahead && !folded { own } else { sent }
}

/// The list of the layer's own at `list` (its address), sent ahead, is
/// kept for its submission's own call ([`Layer::folded`]).
pub(crate) fn folding(list: usize) {
    if !on() {
        return;
    }
    LAYERS.with(|layers| {
        if let Some(layer) = layers
            .borrow_mut()
            .iter_mut()
            .rev()
            .find(|x| x.list == list && x.ahead)
        {
            layer.folded = true;
        }
    });
}

/// The lists of the layer's own kept for the submission's call
/// ([`folding`]) go to the graphics queue now in a call of their own
/// (`crate::host`'s `flush_folded`), all of them one send.
pub(crate) fn folded_sent(host: &crate::host::Host) {
    if !on() {
        return;
    }
    LAYERS.with(|layers| {
        let mut layers = layers.borrow_mut();
        if !layers.iter().any(|x| x.folded) {
            return;
        }
        let sent = if times() {
            Sending::now(host, crate::queues::GRAPHICS)
        } else {
            Sending::default()
        };
        for layer in layers.iter_mut().filter(|x| x.folded) {
            (layer.folded, layer.sent) = (false, sent);
        }
    });
}

thread_local! {
    /// The layer's own lists recorded on this thread for the submission
    /// it prepares, in the order they were closed ([`layers_sent`] takes
    /// them).
    static LAYERS: RefCell<Vec<Layer>> = const { RefCell::new(Vec::new()) };
}

/// Layers whose runs were read, or will not be: their timestamps are
/// used again by the next [`layer`].
static SPARE: Mutex<Vec<Layer>> = Mutex::new(Vec::new());

/// At the start of `list`, a list of the layer's own, open and recorded
/// while a submission is prepared on this thread (or, the present's copy,
/// right before it): its first timestamp, under `name`. `ahead`: the list
/// goes to the graphics queue at once, ahead of the submission's lists;
/// else it runs among them. [`layer_close`] takes its last.
pub(crate) fn layer(list: &ID3D12GraphicsCommandList, ahead: bool, name: &'static str) {
    if !on() || !(times() || larp_tracy::connected()) {
        return;
    }
    let spare = SPARE.lock().unwrap_or_else(|e| e.into_inner()).pop();
    let mut layer = match spare {
        Some(layer) => layer,
        None => {
            // One mark, the close's, and a measured read-back's.
            let Some(stamps) = stamps(3) else {
                return;
            };
            let zones = OnList::default();
            zones.marks().stamps = Some(stamps);
            Layer {
                list: 0,
                zones,
                queue: 0,
                ahead: false,
                at: None,
                sent: Sending::default(),
                folded: false,
            }
        }
    };
    layer.zones.reset();
    (layer.list, layer.queue, layer.ahead, layer.at) =
        (list.as_raw() as usize, crate::queues::GRAPHICS, ahead, None);
    layer.sent = Sending::default();
    layer.folded = false;
    marked(list, &layer.zones, key(name), None, Cow::Borrowed(name));
    LAYERS.with(|l| l.borrow_mut().push(layer));
}

/// Before `list`, a list of the layer's own that [`layer`] began, is
/// closed: [`close`] for it.
pub(crate) fn layer_close(list: &ID3D12GraphicsCommandList) {
    if !on() {
        return;
    }
    let at = list.as_raw() as usize;
    LAYERS.with(|layers| {
        if let Some(layer) = layers
            .borrow_mut()
            .iter_mut()
            .rev()
            .find(|x| x.list == at && x.zones.marks().closed == 0)
        {
            close_on(list, &layer.zones, false);
            // (A send ahead goes to its queue right after its close.)
            if layer.ahead
                && times()
                && let Some(host) = crate::host::host()
            {
                layer.sent = Sending::now(host, crate::queues::GRAPHICS);
            }
        }
    });
}

/// What a mark of the layer's own work under `name` is told from the one
/// before it by ([`OnList::key`]).
fn key(name: &'static str) -> u64 {
    name.as_ptr() as u64 | 1
}

/// Marks a list its owner lands keeps ([`OwnerLanded`]): frame generation's
/// take two.
const OWNER_LANDED_MARKS: usize = 2;

/// The marks of a list of the layer's own that is no flight's (frame
/// generation's, `crate::dlssfg`): its owner sends it to the graphics
/// queue itself, and lands it once it knows the list has run. With the
/// sums on only; nothing otherwise.
#[derive(Default)]
pub(crate) struct OwnerLanded {
    zones: OnList,
    /// How the list was sent, a submission of its own.
    sent: Sending,
}

impl OwnerLanded {
    /// At the start of `list`, open: its first timestamp, under `name`.
    /// The marks of a run before it that did not land ([`Self::landed`])
    /// are dropped.
    pub(crate) fn begin(&mut self, list: &ID3D12GraphicsCommandList, name: &'static str) {
        if !times() {
            return;
        }
        self.zones.reset();
        {
            let mut m = self.zones.marks();
            if m.stamps.is_none() {
                // Its marks, the close's, and a measured read-back's.
                m.stamps = stamps(OWNER_LANDED_MARKS as u32 + 2);
            }
            if m.stamps.is_none() {
                return;
            }
        }
        marked(list, &self.zones, key(name), None, Cow::Borrowed(name));
    }

    /// Before work of another kind is recorded into `list`: a mark under
    /// `name`, if the last one was under another. Nothing if [`Self::begin`]
    /// took no timestamp; a mark past [`OWNER_LANDED_MARKS`] is not taken
    /// but counted ([`FULL`]).
    pub(crate) fn mark(&self, list: &ID3D12GraphicsCommandList, name: &'static str) {
        if !times() {
            return;
        }
        let key = key(name);
        if self.zones.key.load(Ordering::Relaxed) == key {
            return;
        }
        let taken = self.zones.marks().marks.len();
        if taken == 0 {
            return;
        }
        if taken == OWNER_LANDED_MARKS {
            FULL.fetch_add(1, Ordering::Relaxed);
            return;
        }
        marked(list, &self.zones, key, None, Cow::Borrowed(name));
    }

    /// Before `list` is closed and sent to the graphics queue, behind
    /// everything recorded into it: [`close`] for it, and how it is sent.
    pub(crate) fn close(&mut self, host: &crate::host::Host, list: &ID3D12GraphicsCommandList) {
        if !times() {
            return;
        }
        close_on(list, &self.zones, false);
        if self.zones.marks().closed != 0 {
            self.sent = Sending::now(host, crate::queues::GRAPHICS);
        }
    }

    /// The list was closed and not sent after all: nothing of it lands.
    pub(crate) fn not_sent(&mut self) {
        if times() {
            self.zones.reset();
        }
    }

    /// The card has run the list, which the caller knows by the fence it
    /// signalled behind it: [`landed`] for it, once for each run. Lists of
    /// one owner land in the order they ran.
    pub(crate) fn landed(&mut self) {
        if !times() {
            return;
        }
        landed_on(crate::queues::GRAPHICS, &self.zones, self.sent);
        self.zones.reset();
    }
}

/// A wait a host queue was told to make before it runs what is sent to it
/// from then on ([`behind`]): for the copy queue's fence.
pub(crate) const WAIT_COPY: u8 = 1;
/// For the other host queue's fence.
pub(crate) const WAIT_OTHER: u8 = 2;
/// The compute queue's, for the relay's fetch of card copies.
pub(crate) const WAIT_FETCH: u8 = 4;

/// The waits (`WAIT_`) put on each host queue since a submission's first
/// lists were last sent to it.
static WAITS: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];

/// Of the waits for the copy queue put on each host queue since then, the
/// kinds of copies they stood for (`1 << crate::host::CopyClass`).
static COPY_KINDS: [AtomicU8; 2] = [const { AtomicU8::new(0) }; 2];

/// Host queue `queue` was told to make the wait `what` (a `WAIT_`): the
/// next submission sent to it stands behind it. With the sums on only.
pub(crate) fn behind(queue: usize, what: u8) {
    if times() {
        WAITS[queue].fetch_or(what, Ordering::Relaxed);
    }
}

/// Host queue `queue` was told to wait for the copy queue ([`behind`],
/// [`WAIT_COPY`]), for copies of the kinds `kinds` sent to it since the
/// queue's last such wait (`1 << crate::host::CopyClass`; 0: not known):
/// the time the next submission stands behind it is told by them too
/// ([`report`]).
pub(crate) fn behind_copies(queue: usize, kinds: u8) {
    if times() {
        COPY_KINDS[queue].fetch_or(kinds, Ordering::Relaxed);
        behind(queue, WAIT_COPY);
    }
}

/// What a submission stood behind, for the report: the waits `behind`
/// (`WAIT_` bits) put on its queue ahead of it.
fn behind_name(behind: u8) -> &'static str {
    match behind {
        0 => "no wait put on the queue",
        WAIT_COPY => "behind a wait for the copy queue",
        WAIT_OTHER => "behind a wait for the other queue",
        WAIT_FETCH => "behind a wait for the relay's fetch",
        _ => "behind waits of several kinds",
    }
}

/// How lists came to their queue: the submission they were sent as, by a
/// number of its own (0: none taken); what the queue's clock read before
/// the call that sent its first lists (0: not read); the waits put on
/// the queue ahead of them (`WAIT_` bits), and of a wait for the copy
/// queue, the kinds of copies it stood for ([`behind_copies`]).
#[derive(Clone, Copy, Default)]
pub(crate) struct Sending {
    submission: u64,
    clock: u64,
    behind: u8,
    copies: u8,
    /// Microseconds from the title's call the submission was made of
    /// ([`title_call`]) to the clock's read, plus one (0: not told).
    held_us: u32,
}

impl Sending {
    /// A submission about to go to host queue `queue`.
    fn now(host: &crate::host::Host, queue: usize) -> Self {
        static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
        let held_us = TITLE_CALL
            .get()
            .map_or(0, |at| (at.elapsed().as_micros() as u64).min(u64::from(u32::MAX - 1)) as u32 + 1);
        Sending {
            submission: SUBMISSIONS.fetch_add(1, Ordering::Relaxed) + 1,
            clock: host.queue_clock(queue).map_or(0, |(now, _)| now),
            behind: WAITS[queue].swap(0, Ordering::Relaxed),
            copies: COPY_KINDS[queue].swap(0, Ordering::Relaxed),
            held_us,
        }
    }
}

thread_local! {
    /// How the submission this thread prepares was sent, from its first
    /// lists' send on.
    static SENT: Cell<Sending> = const {
        Cell::new(Sending {
            submission: 0,
            clock: 0,
            behind: 0,
            copies: 0,
            held_us: 0,
        })
    };
    /// When the title made the call whose submission this thread prepares
    /// now ([`title_call`]).
    static TITLE_CALL: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
}

/// The submission this thread prepares next is of the title's call made at
/// `at` (`None`: none, or not told): its `ExecuteCommandLists` taken by
/// `larp-submit-ahead`, or its present for the present's copy. With it the
/// time before a submission was sent is told apart by whether the title
/// had made the call yet ([`between`]).
pub(crate) fn title_call(at: Option<std::time::Instant>) {
    if times() {
        TITLE_CALL.set(at);
    }
}

/// Before lists of the submission this thread prepares go to host queue
/// `queue`: noted at the first of them, for the time between lists
/// ([`between`]). With the sums on only.
pub(crate) fn sending(host: &crate::host::Host, queue: usize) {
    if !times() {
        return;
    }
    if SENT.get().submission == 0 {
        SENT.set(Sending::now(host, queue));
    } else {
        // A wait put between a submission's sends holds lists inside it,
        // not the next submission.
        WAITS[queue].store(0, Ordering::Relaxed);
        COPY_KINDS[queue].store(0, Ordering::Relaxed);
    }
}

/// What [`sending`] noted for the submission this thread prepared, for its
/// flight, which lands its lists with it ([`landed`]).
pub(crate) fn sent_at() -> Sending {
    SENT.take()
}

/// In a submission's preparing on host queue `queue`, once the lists of
/// the layer's own that run before its title list of place `run` (in the
/// order they run) are recorded: those not placed yet are placed there.
pub(crate) fn layers_before(run: usize, queue: usize) {
    if !on() {
        return;
    }
    LAYERS.with(|layers| {
        for layer in layers
            .borrow_mut()
            .iter_mut()
            .filter(|x| !x.ahead && x.at.is_none())
        {
            (layer.at, layer.queue) = (Some(run), queue);
        }
    });
}

/// At the end of a submission's preparing on host queue `queue`, with
/// `runs` title lists: the lists of the layer's own it recorded, those not
/// placed yet behind every title list, in the order the queues run them
/// (the sends ahead first). For its flight, which lands them
/// ([`layers_landed`]).
pub(crate) fn layers_sent(runs: usize, queue: usize) -> Vec<Layer> {
    if !on() {
        return Vec::new();
    }
    layers_before(runs, queue);
    let mut layers = LAYERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    layers.sort_by_key(|l| (l.at.unwrap_or(0), !l.ahead));
    layers
}

/// At the end of a submission waited for at once, once it has run: the
/// lists of the layer's own it recorded are not read, as its title lists
/// are not.
pub(crate) fn layers_unread() {
    if !on() {
        return;
    }
    SENT.take();
    let layers = LAYERS.with(|l| std::mem::take(&mut *l.borrow_mut()));
    SPARE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(layers);
}

/// As a flight lands, before its title list of place `run` in the order
/// they ran (`usize::MAX`: behind the last): its lists of the layer's own
/// that ran before it ([`layers_sent`]), each as [`landed`] lands a list.
/// `sent`: the flight's [`sent_at`].
pub(crate) fn layers_landed(layers: &mut Vec<Layer>, run: usize, sent: Sending) {
    if layers.is_empty() {
        return;
    }
    let n = layers
        .iter()
        .take_while(|l| l.at.unwrap_or(0) <= run)
        .count();
    let done: Vec<Layer> = layers.drain(..n).collect();
    for layer in &done {
        landed_on(
            layer.queue,
            &layer.zones,
            layer_sending(layer.ahead, layer.folded, layer.sent, sent),
        );
    }
    SPARE.lock().unwrap_or_else(|e| e.into_inner()).extend(done);
}

/// A host queue's row in the profiler, and when the profiler was last told
/// what the queue's clock reads.
struct Row {
    row: larp_tracy::CardRow,
    synced: Mutex<std::time::Instant>,
}

/// Host queue `queue`'s row, made at its first use; the profiler is told
/// the clock's reading again every second.
fn row(queue: usize) -> Option<&'static larp_tracy::CardRow> {
    static ROWS: [OnceLock<Option<Row>>; 2] = [const { OnceLock::new() }; 2];
    let host = crate::host::host()?;
    let row = ROWS[queue]
        .get_or_init(|| {
            let made = host.queue_clock(queue).and_then(|(now, hz)| {
                let name = ["card: graphics queue", "card: compute queue"][queue];
                larp_tracy::CardRow::new(name, now as i64, (1e9 / hz.max(1) as f64) as f32)
            });
            if made.is_none() {
                tracing::warn!(
                    queue,
                    "card time zones: none for this queue; its clock could not be read against ours"
                );
            }
            made.map(|row| Row {
                row,
                synced: Mutex::new(std::time::Instant::now()),
            })
        })
        .as_ref()?;
    let mut synced = row.synced.lock().unwrap_or_else(|e| e.into_inner());
    if synced.elapsed().as_secs() >= 1
        && let Some((now, _)) = host.queue_clock(queue)
    {
        row.row.sync(now as i64);
        *synced = std::time::Instant::now();
    }
    Some(&row.row)
}

/// After the card ran `list` on host queue `queue`, lists in the order it
/// ran them: the list's zones, to the profiler. `sent`: how the list's
/// submission was sent ([`sent_at`]).
pub(crate) fn landed(queue: usize, list: &HostList, sent: Sending) {
    if !on() {
        return;
    }
    landed_on(queue, &list.zones, sent);
}

/// [`landed`] for a list whose marks are `zones`.
fn landed_on(queue: usize, zones: &OnList, sent: Sending) {
    let m = zones.marks();
    let Some(stamps) = m.stamps.as_ref().filter(|_| m.closed == m.marks.len() + 1) else {
        return;
    };
    // SAFETY: the mapped buffer the list's run copied `closed` timestamps
    // into; the run is over.
    let t = unsafe { std::slice::from_raw_parts(stamps.at, m.closed + usize::from(m.probed)) };
    if times() {
        sum(queue, &m.marks, t);
        // The list's end: its close, or behind the read-back a close that
        // measured it took first, so that the time to the next list holds
        // one read-back as any list's does.
        let mut end = t[m.closed - 1];
        if m.probed {
            READ_BACKS[queue]
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .add(t[m.closed].saturating_sub(end));
            end = end.max(t[m.closed]);
        }
        let mut spans = SPANS[queue].lock().unwrap_or_else(|e| e.into_inner());
        // Taken by the report, which comes with the frame line: with no
        // present for long (a load), the lists landed meanwhile are not
        // kept past this many, and the time between them is not told.
        if spans.spans.len() < SPANS_MOST {
            spans.spans.push(Span {
                start: t[0],
                end,
                sent,
                last: m.marks[m.marks.len() - 1].name.clone(),
            });
        }
    }
    if !larp_tracy::ON || !larp_tracy::connected() {
        return;
    }
    let Some(row) = row(queue) else {
        return;
    };
    let same = |a: Option<&str>, b: Option<&str>| a.map(str::as_ptr) == b.map(str::as_ptr);
    let mut i = 0;
    while i < m.marks.len() {
        let scope = m.marks[i].scope;
        let end = (i + 1..m.marks.len())
            .find(|&j| !same(m.marks[j].scope, scope))
            .unwrap_or(m.marks.len());
        if let Some(scope) = scope {
            row.begin(scope, t[i] as i64);
        }
        for k in i..end {
            row.begin(&m.marks[k].name, t[k] as i64);
            row.end(t[k + 1] as i64);
        }
        if scope.is_some() {
            row.end(t[end] as i64);
        }
        i = end;
    }
}

/// What the card's time by what ran holds of one kind of work on one queue
/// since the last report: its stretches, their ticks, the longest one's.
#[derive(Default, Clone, Copy)]
struct Sum {
    stretches: u64,
    ticks: u64,
    longest: u64,
    /// The draws and dispatches recorded under the kind ([`kinds`]).
    commands: u64,
}

/// [`Sum`]s by mark name, per host queue.
static SUMS: [Mutex<Option<std::collections::HashMap<String, Sum>>>; 2] =
    [const { Mutex::new(None) }; 2];

/// Adds a landed list's stretches to the sums of `queue`.
fn sum(queue: usize, marks: &[Mark], t: &[u64]) {
    let mut sums = SUMS[queue].lock().unwrap_or_else(|e| e.into_inner());
    let sums = sums.get_or_insert_with(Default::default);
    for (k, mark) in marks.iter().enumerate() {
        let ticks = t[k + 1].saturating_sub(t[k]);
        let s = match sums.get_mut(mark.name.as_ref()) {
            Some(s) => s,
            None => sums.entry(mark.name.as_ref().to_owned()).or_default(),
        };
        s.stretches += 1;
        s.ticks += ticks;
        s.longest = s.longest.max(ticks);
        s.commands += u64::from(mark.commands);
    }
}

/// The name of the time on a queue between its lists ([`between`]).
const BETWEEN: &str = "between lists";

/// A list landed on a host queue: its first and last timestamp, how it was
/// sent, and the name of its last mark.
struct Span {
    start: u64,
    end: u64,
    sent: Sending,
    last: Cow<'static, str>,
}

/// A host queue's lists landed since the last report, and of those before
/// the one that reached furthest: its last timestamp, its last mark and
/// its submission.
struct Spans {
    spans: Vec<Span>,
    reach: u64,
    last: Cow<'static, str>,
    submission: u64,
}

/// Lists a queue's [`Spans`] keep at most between two reports: some 70
/// bytes each, against the few thousand that land in five seconds.
const SPANS_MOST: usize = 1 << 16;

/// [`Spans`] per host queue.
static SPANS: [Mutex<Spans>; 2] = [const {
    Mutex::new(Spans {
        spans: Vec::new(),
        reach: 0,
        last: Cow::Borrowed(""),
        submission: 0,
    })
}; 2];

/// The time on a host queue that no landed list's timestamps cover
/// ([`between`]).
#[derive(Default)]
struct Gaps {
    all: Sum,
    /// Between two lists of one submission.
    inside: Sum,
    /// Before a submission's first list, until the submission was sent:
    /// the queue had nothing to run.
    unsent: Sum,
    /// Of `unsent`, where the title's call was told ([`title_call`]): the
    /// part before the title made it, and the part from it to the send,
    /// the layer's own (its line of calls, the submission's preparing).
    unsent_title: Sum,
    unsent_ours: Sum,
    /// Before a submission's first list, from when it was sent; and by the
    /// waits put on the queue ahead of the submission (`WAIT_` bits).
    sent: Sum,
    sent_behind: [Sum; 8],
    /// Of `sent_behind`, the stretches before a submission sent less than
    /// [`SENT_LATE_MS`] before the list ahead of it ended, or after: what
    /// the queue was told to wait for may still have been running.
    sent_late: [Sum; 8],
    /// By the same waits: how long a submission had been sent when the
    /// list ahead of it ended, of those sent before that.
    sent_lead: [Sum; 8],
    /// Of the stretches behind a wait for the copy queue, by the kinds of
    /// copies the wait stood for ([`behind_copies`], `crate::host::CopyClass`):
    /// a stretch behind copies of several kinds counts under each, and
    /// one whose kinds were not told under the last.
    copy_kinds: [Sum; crate::host::COPY_CLASSES + 1],
    /// Of the stretches behind a wait for the copy queue, those of
    /// [`COPY_WAIT_SAID_MS`] or more ([`copy_wait_text`]), and of the
    /// longest, its submission and the kinds of copies its wait stood for.
    copy_long: Sum,
    copy_long_at: (u64, u8),
    /// Before a submission's first list, when it was sent not read.
    unknown: Sum,
    /// `inside` and `sent`, by the last kind of work before the stretch.
    after: std::collections::HashMap<String, Sum>,
}

impl Sum {
    fn add(&mut self, ticks: u64) {
        if ticks > 0 {
            self.stretches += 1;
            self.ticks += ticks;
            self.longest = self.longest.max(ticks);
        }
    }
}

/// A stretch of `ticks` before a submission behind a wait for the copy
/// queue that stood for copies of the kinds `kinds`
/// (`1 << crate::host::CopyClass`), added to `sums` under each of them, or
/// under the last (not told) where none is set ([`Gaps`]'s `copy_kinds`).
fn add_copy_kinds(sums: &mut [Sum; crate::host::COPY_CLASSES + 1], kinds: u8, ticks: u64) {
    let mut told = false;
    for (class, sum) in sums.iter_mut().take(crate::host::COPY_CLASSES).enumerate() {
        if kinds & (1 << class) != 0 {
            sum.add(ticks);
            told = true;
        }
    }
    if !told {
        sums[crate::host::COPY_CLASSES].add(ticks);
    }
}

/// A submission that stood sent and not begun behind a wait for the copy
/// queue this long or longer is said on a line of its own with the report
/// ([`copy_wait_text`]): a tester's run of 12-09 had the graphics
/// queue stand 2,469.8 ms so in one stretch, seen only as the longest in
/// the card's times.
const COPY_WAIT_SAID_MS: u64 = 500;

/// The line of the stretches of [`COPY_WAIT_SAID_MS`] or more that
/// submissions on a queue (`tag`: "" or " (compute queue)") stood sent and
/// not begun behind a wait for the copy queue since the last report:
/// `n` of them, the longest `longest_ms`, its submission (by the card
/// times' own number) and the kinds of copies its wait stood for
/// (`1 << crate::host::CopyClass`; 0: not told).
fn copy_wait_text(tag: &str, n: u64, longest_ms: f64, submission: u64, kinds: u8) -> String {
    let named: Vec<&str> = crate::host::COPY_CLASS_NAMES
        .iter()
        .enumerate()
        .filter(|(class, _)| kinds & (1 << class) != 0)
        .map(|(_, &name)| name)
        .collect();
    let kinds = if named.is_empty() {
        "kinds not told".to_owned()
    } else {
        named.join(", ")
    };
    format!(
        "freeze watch: a submission{tag} stood {longest_ms:.1} ms sent and not begun behind a wait for the copy \
         queue (submission {submission} of the card times; the wait stood for copies of {kinds}); {n} such \
         stretches of {COPY_WAIT_SAID_MS} ms or more since the last report (LARP_CARD_TIMES)"
    )
}

/// A submission sent less than this before the list ahead of it ended is
/// counted apart ([`Gaps`]): the copies and the other queue's work it was
/// put behind are sent just ahead of it, and take about this long or less.
const SENT_LATE_MS: u64 = 1;

/// The time on host queue `queue` since the last report that no landed
/// list's timestamps cover: each stretch from the end of one list to the
/// start of the next, in the order of their timestamps, by how the next
/// came to the queue ([`Gaps`]). The clock at a send is read on the
/// sending thread before the call that sends, so what the host's own
/// queueing of the call takes counts as time the queue had the list.
/// `late`: [`SENT_LATE_MS`] in the queue's ticks; `long`:
/// [`COPY_WAIT_SAID_MS`] in them (0: none counted).
fn between(queue: usize, late: u64, long: u64) -> Gaps {
    let mut spans = SPANS[queue].lock().unwrap_or_else(|e| e.into_inner());
    let mut landed = std::mem::take(&mut spans.spans);
    landed.sort_unstable_by_key(|s| s.start);
    let mut gaps = Gaps::default();
    for s in landed {
        if spans.reach != 0 && s.start > spans.reach {
            let gap = s.start - spans.reach;
            gaps.all.add(gap);
            let had = if s.sent.submission != 0 && s.sent.submission == spans.submission {
                gaps.inside.add(gap);
                gap
            } else if s.sent.clock == 0 {
                gaps.unknown.add(gap);
                0
            } else {
                let cut = s.sent.clock.clamp(spans.reach, s.start);
                gaps.unsent.add(cut - spans.reach);
                if s.sent.held_us != 0 && cut > spans.reach {
                    // `late` is [`SENT_LATE_MS`] in the queue's ticks.
                    let held = u64::from(s.sent.held_us - 1) * late / (1000 * SENT_LATE_MS);
                    let called = cut.saturating_sub(held).max(spans.reach);
                    gaps.unsent_title.add(called - spans.reach);
                    gaps.unsent_ours.add(cut - called);
                }
                gaps.sent.add(s.start - cut);
                let behind = usize::from(s.sent.behind & 7);
                gaps.sent_behind[behind].add(s.start - cut);
                if s.sent.behind & WAIT_COPY != 0 {
                    add_copy_kinds(&mut gaps.copy_kinds, s.sent.copies, s.start - cut);
                    if long != 0 && s.start - cut >= long {
                        if s.start - cut > gaps.copy_long.longest {
                            gaps.copy_long_at = (s.sent.submission, s.sent.copies);
                        }
                        gaps.copy_long.add(s.start - cut);
                    }
                }
                let lead = spans.reach.saturating_sub(s.sent.clock);
                gaps.sent_lead[behind].add(lead);
                if lead < late {
                    gaps.sent_late[behind].add(s.start - cut);
                }
                s.start - cut
            };
            if had > 0 {
                match gaps.after.get_mut(spans.last.as_ref()) {
                    Some(sum) => sum.add(had),
                    None => gaps
                        .after
                        .entry(spans.last.as_ref().to_owned())
                        .or_default()
                        .add(had),
                }
            }
        }
        if s.end >= spans.reach {
            (spans.reach, spans.last, spans.submission) = (s.end, s.last, s.sent.submission);
        }
    }
    gaps
}

/// With `LARP_CARD_TIMES`, behind the frame line: the card's time since
/// the last report by what ran, over the frames presented since. Per queue the sum of all
/// stretches a frame and the marks full lists did not take; then the
/// heaviest forty kinds of both queues with their milliseconds a frame,
/// stretches a frame and longest stretch, the time between lists
/// ([`between`]) among them but not in the queue's sum (all of it, its
/// parts, what the lists' read-backs took by those measured, and on the
/// graphics queue the three heaviest kinds of work that the time a list
/// was the queue's and not begun followed); then the draws
/// summed over all pipelines by the program of their last stage, the
/// heaviest thirty.
pub(crate) fn report() {
    if !times() {
        return;
    }
    let counted = FRAMES.swap(0, Ordering::Relaxed);
    let frames = counted.max(1) as f64;
    let mut all: Vec<(f64, f64, f64, String)> = Vec::new();
    let mut queues = [(0.0, 0); 2];
    // The draws again by the program of their last stage: one pixel
    // program is in many pipelines, each too light for the forty.
    let mut last_stage: std::collections::HashMap<String, f64> = Default::default();
    // Per queue, by the waits put on it: how its submissions stood.
    let mut stood: Vec<String> = Vec::new();
    for queue in 0..2 {
        let hz = crate::host::host_if_initialized()
            .and_then(|h| h.queue_clock(queue))
            .map(|(_, hz)| hz)
            .filter(|&hz| hz != 0);
        let gaps = between(
            queue,
            hz.map_or(0, |hz| hz * SENT_LATE_MS / 1000),
            hz.map_or(0, |hz| hz * COPY_WAIT_SAID_MS / 1000),
        );
        if let Some(hz) = hz
            && gaps.copy_long.stretches > 0
        {
            tracing::warn!(
                "{}",
                copy_wait_text(
                    ["", " (compute queue)"][queue],
                    gaps.copy_long.stretches,
                    gaps.copy_long.longest as f64 * 1e3 / hz as f64,
                    gaps.copy_long_at.0,
                    gaps.copy_long_at.1,
                )
            );
        }
        let Some(sums) = SUMS[queue].lock().unwrap_or_else(|e| e.into_inner()).take() else {
            continue;
        };
        let Some(hz) = hz else {
            continue;
        };
        let ms = |ticks: u64| ticks as f64 * 1e3 / hz as f64;
        queues[queue] = (
            sums.values().map(|s| ms(s.ticks)).sum::<f64>() / frames,
            sums.len(),
        );
        let tag = ["", " (compute queue)"][queue];
        if kinds() {
            kinds_add(queue, &sums, 1e3 / hz as f64);
        }
        for (name, s) in &sums {
            if let Some(programs) = name.strip_prefix(DRAWS) {
                let last = programs.rsplit(" + ").next().unwrap_or(programs);
                *last_stage.entry(last.to_owned()).or_default() += ms(s.ticks) / frames;
            }
        }
        all.extend(sums.into_iter().map(|(name, s)| {
            (
                ms(s.ticks) / frames,
                s.stretches as f64 / frames,
                ms(s.longest),
                format!("{name}{tag}"),
            )
        }));
        let mut gap = |s: Sum, name: String| {
            if s.stretches > 0 {
                all.push((
                    ms(s.ticks) / frames,
                    s.stretches as f64 / frames,
                    ms(s.longest),
                    name,
                ));
            }
        };
        gap(gaps.all, format!("{BETWEEN}{tag}"));
        gap(
            gaps.inside,
            format!("{BETWEEN}: lists of one submission{tag}"),
        );
        gap(
            gaps.unsent,
            format!("{BETWEEN}: a submission not yet sent{tag}"),
        );
        gap(
            gaps.unsent_title,
            format!("{BETWEEN}: a submission not yet sent, the title's call not made yet{tag}"),
        );
        gap(
            gaps.unsent_ours,
            format!("{BETWEEN}: a submission not yet sent, the title's call made, the send ours to make{tag}"),
        );
        gap(
            gaps.sent,
            format!("{BETWEEN}: a submission sent and not begun{tag}"),
        );
        for (behind, s) in gaps.sent_behind.into_iter().enumerate() {
            if s.stretches > 0 {
                let (late, lead) = (gaps.sent_late[behind], gaps.sent_lead[behind]);
                stood.push(format!(
                    "{}{tag} {:.3} ms in {:.1} stretches, of them {:.3} ms in {:.1} before a submission sent under \
                     {SENT_LATE_MS} ms before the list ahead of it ended or after; {:.1} were sent before that, by {:.2} \
                     ms on average and {:.2} at most",
                    behind_name(behind as u8),
                    ms(s.ticks) / frames,
                    s.stretches as f64 / frames,
                    ms(late.ticks) / frames,
                    late.stretches as f64 / frames,
                    lead.stretches as f64 / frames,
                    ms(lead.ticks) / lead.stretches.max(1) as f64,
                    ms(lead.longest),
                ));
            }
            gap(
                s,
                format!(
                    "{BETWEEN}: a submission sent and not begun, {}{tag}",
                    behind_name(behind as u8)
                ),
            );
        }
        // Behind a wait for the copy queue, by what it waited for.
        if gaps.copy_kinds.iter().any(|s| s.stretches > 0) {
            let kinds: Vec<String> = crate::host::COPY_CLASS_NAMES
                .iter()
                .chain(&["kinds not told"])
                .zip(&gaps.copy_kinds)
                .filter(|(_, s)| s.stretches > 0)
                .map(|(name, s)| {
                    format!(
                        "{name} {:.3} ms in {:.1} stretches (the longest {:.3})",
                        ms(s.ticks) / frames,
                        s.stretches as f64 / frames,
                        ms(s.longest)
                    )
                })
                .collect();
            stood.push(format!(
                "behind a wait for the copy queue{tag}, by the copies sent to it since the queue's wait before \
                 (a stretch behind several kinds counts under each): {}",
                kinds.join(", ")
            ));
        }
        gap(
            gaps.unknown,
            format!("{BETWEEN}: when a submission was sent not read{tag}"),
        );
        // What the read-backs of all the lists took, by those measured.
        let mut read =
            std::mem::take(&mut *READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()));
        (read.ticks, read.stretches) = (read.ticks * PROBE_EVERY, read.stretches * PROBE_EVERY);
        gap(
            read,
            format!(
                "{BETWEEN}: the lists' read-backs of their timestamps, by one in {PROBE_EVERY} measured{tag}"
            ),
        );
        if queue == crate::queues::GRAPHICS {
            let mut after: Vec<(String, Sum)> = gaps.after.into_iter().collect();
            after.sort_by_key(|(_, s)| std::cmp::Reverse(s.ticks));
            for (name, s) in after.into_iter().take(3) {
                gap(
                    s,
                    format!("{BETWEEN}: a list the queue had and not begun, after {name}"),
                );
            }
        }
    }
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    // The heaviest passes of each queue on lines of their own, gaps left out
    // (Darner 698373f4). Times on the two queues overlap: never summed.
    for (queue, tag) in ["graphics", "compute"].into_iter().enumerate() {
        let mut rank = 0;
        for (ms, stretches, peak, name) in &all {
            if name.starts_with(BETWEEN) || name.ends_with(" (compute queue)") != (queue == 1) {
                continue;
            }
            rank += 1;
            tracing::info!("card times: {tag} queue #{rank}: {ms:.3} ms/frame, {stretches:.1} stretches/frame, peak {peak:.3} ms | {name}");
            if rank == 8 {
                break;
            }
        }
    }
    let heaviest: Vec<String> = all
        .iter()
        .take(40)
        .map(|(ms, n, longest, name)| format!("{name} {ms:.3} ({n:.1}, {longest:.3})"))
        .collect();
    let mut last_stage: Vec<(String, f64)> = last_stage.into_iter().collect();
    last_stage.sort_by(|a, b| b.1.total_cmp(&a.1));
    let draws: Vec<String> = last_stage
        .iter()
        .take(30)
        .map(|(name, ms)| format!("{name} {ms:.3}"))
        .collect();
    tracing::info!(
        "the card's time by what ran (LARP_CARD_TIMES), per frame over {frames:.0} frames: graphics queue {:.2} ms in {} kinds, compute \
         queue {:.2} ms in {} kinds, {:.1} marks not taken (list full); the heaviest as ms a frame (stretches a \
         frame, the longest stretch in ms): {}; the draws of all pipelines by their last stage's program (the pixel \
         program where there is one), the heaviest thirty of {} as ms a frame: {}",
        queues[0].0,
        queues[0].1,
        queues[1].0,
        queues[1].1,
        FULL.swap(0, Ordering::Relaxed) as f64 / frames,
        heaviest.join("; "),
        last_stage.len(),
        draws.join("; ")
    );
    if kinds() {
        kinds_frames(counted);
    }
    crate::framewaits::report(frames);
    crate::tablefill::report(frames);
    crate::descriptor::stage::ways::report(frames);
    if !stood.is_empty() {
        tracing::info!(
            "the time submissions stood sent and not begun (LARP_CARD_TIMES), per frame over {frames:.0} frames, by the \
             waits put on their queue ahead of them: {}",
            stood.join("; ")
        );
    }
}

/// One kind's sums over a dump of the kinds ([`kinds`]): its milliseconds,
/// stretches, and the draws and dispatches recorded under it.
#[derive(Default, Clone, Copy)]
struct KindSum {
    ms: f64,
    stretches: u64,
    commands: u64,
}

/// The kinds of the reports since the last dump, per host queue, and the
/// frames presented over them ([`kinds_add`], [`kinds_frames`]).
struct Minute {
    since: std::time::Instant,
    frames: u64,
    kinds: [std::collections::HashMap<String, KindSum>; 2],
}

/// [`Minute`], from the end of the first report on.
static MINUTE: Mutex<Option<Minute>> = Mutex::new(None);

/// The dumps of the kinds written so far.
static DUMPS: AtomicU64 = AtomicU64::new(0);

/// How often the kinds are written ([`kinds`]).
const KINDS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// [`KINDS_EVERY`], or `LARP_CARD_KINDS_SECS` (5 to 600 seconds) where it is set: a dump is
/// written at the first report that ends this long after the dump before.
fn kinds_every() -> std::time::Duration {
    static EVERY: std::sync::OnceLock<std::time::Duration> = std::sync::OnceLock::new();
    *EVERY.get_or_init(|| kinds_every_of(std::env::var("LARP_CARD_KINDS_SECS").ok().as_deref()))
}

/// [`kinds_every`] from `LARP_CARD_KINDS_SECS` (`None`: not set).
fn kinds_every_of(value: Option<&str>) -> std::time::Duration {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| (5..=600).contains(s))
        .map_or(KINDS_EVERY, std::time::Duration::from_secs)
}

/// The dumps of the kinds written so far: the number of the dump the work recorded now goes
/// into, less one.
pub(crate) fn dumps() -> u64 {
    DUMPS.load(Ordering::Relaxed)
}

/// The most a dump of the kinds takes in the log, in bytes: some 1,600
/// kinds of 85 bytes, against the 1,450-1,750 seen in five seconds in the
/// world. Where more do not fit, the lightest are one line ([`kinds_text`]).
const KINDS_BYTES: usize = 150_000;

/// The groups a dump holds of each sort, the heaviest ([`kinds_text`]).
const KINDS_GROUPS: usize = 150;

/// At a report, queue `queue`'s sums since the last (`ms`: one tick's
/// milliseconds) into the kinds since the last dump. Not before the end of
/// the first report, which starts the first minute.
fn kinds_add(queue: usize, sums: &std::collections::HashMap<String, Sum>, ms: f64) {
    let mut minute = MINUTE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(minute) = minute.as_mut() else {
        return;
    };
    let kinds = &mut minute.kinds[queue];
    for (name, s) in sums {
        let k = match kinds.get_mut(name.as_str()) {
            Some(k) => k,
            None => kinds.entry(name.clone()).or_default(),
        };
        k.ms += s.ticks as f64 * ms;
        k.stretches += s.stretches;
        k.commands += s.commands;
    }
}

/// At the end of a report, with `frames` presented since the last: a
/// minute after the last dump, the kinds since go to a thread of their own
/// that writes them ([`kinds_write`]).
fn kinds_frames(frames: u64) {
    let mut minute = MINUTE.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = || Minute {
        since: std::time::Instant::now(),
        frames: 0,
        kinds: Default::default(),
    };
    let Some(m) = minute.as_mut() else {
        *minute = Some(fresh());
        return;
    };
    m.frames += frames;
    let secs = m.since.elapsed();
    if secs < kinds_every() {
        return;
    }
    let done = std::mem::replace(m, fresh());
    drop(minute);
    let seq = DUMPS.fetch_add(1, Ordering::Relaxed) + 1;
    let spawned = std::thread::Builder::new()
        .name("larp card kinds".into())
        .spawn(move || kinds_write(seq, secs.as_secs_f64(), done));
    if let Err(error) = spawned {
        tracing::warn!(
            %error,
            "card kinds: no thread to write them; this minute's are not written"
        );
    }
}

/// A kind as a dump of the kinds holds it ([`kinds_text`]): its host queue
/// (0 graphics, 1 compute), what it is (`b'd'` draws, `b'c'` dispatches,
/// `b'o'` other: the layer's own work, a list's start), its sums over the
/// dump, and its name.
struct KindRow {
    queue: u8,
    class: u8,
    ms: f64,
    stretches: u64,
    commands: u64,
    name: String,
}

/// Writes the kinds of `minute`, the dump numbered `seq`, over `secs`
/// seconds, to the log ([`kinds_text`]).
fn kinds_write(seq: u64, secs: f64, minute: Minute) {
    let mut rows = Vec::with_capacity(minute.kinds.iter().map(|k| k.len()).sum());
    {
        let named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        for (queue, kinds) in minute.kinds.into_iter().enumerate() {
            for (name, k) in kinds {
                let class = if name == "draws" || name.starts_with(DRAWS) {
                    b'd'
                } else if named.as_ref().is_some_and(|n| n.contains(name.as_str())) {
                    b'c'
                } else {
                    b'o'
                };
                rows.push(KindRow {
                    queue: queue as u8,
                    class,
                    ms: k.ms,
                    stretches: k.stretches,
                    commands: k.commands,
                    name,
                });
            }
        }
    }
    let text = kinds_text(seq, secs, minute.frames, rows, KINDS_BYTES);
    tracing::info!(
        "card kinds (LARP_CARD_KINDS): every kind of the card's work in the last {secs:.0} s, {} frames, one a line as \
         queue and what (g graphics, c compute; d draws, c dispatches, o other) | ms a frame | stretches a frame | \
         draws and dispatches a frame | name, the heaviest first; then summed by their last program (gl) and their \
         first (gf), each as ms | stretches | draws and dispatches a frame | kinds | program:{text}",
        minute.frames
    );
}

/// A number of a dump of the kinds: three or four figures, small ones as
/// `1.23e-4`.
fn fig(v: f64) -> String {
    if v == 0.0 {
        "0".to_owned()
    } else if v >= 100.0 {
        format!("{v:.1}")
    } else if v >= 10.0 {
        format!("{v:.2}")
    } else if v >= 1.0 {
        format!("{v:.3}")
    } else if v >= 0.01 {
        format!("{v:.4}")
    } else {
        format!("{v:.2e}")
    }
}

/// The lines of a dump of the kinds, each behind a line break and two
/// spaces, fields between " | ", the name last:
/// `dump | seq | seconds | frames | kinds | ms | stretches | commands` (the
/// totals a frame); per kind, the heaviest first,
/// `k | queue and class | ms | stretches | commands` and its name, a frame
/// (`gd`: draws on the graphics queue; `cc`: dispatches on the compute
/// queue); `rest | kinds | ms | stretches | commands` for those that did
/// not fit in `budget` bytes; the heaviest [`KINDS_GROUPS`] of the kinds
/// summed by their last program (`gl`: the pixel program of draws) and by
/// their first (`gf`), `gl | ms | stretches | commands | kinds | program`;
/// and `end | seq`. A '|' or line break in a name is written '/' or ' '.
fn kinds_text(seq: u64, secs: f64, frames: u64, mut rows: Vec<KindRow>, budget: usize) -> String {
    use std::fmt::Write;
    let per = 1.0 / frames.max(1) as f64;
    for r in &mut rows {
        if r.name.contains(['|', '\n', '\r']) {
            r.name = r.name.replace('|', "/").replace(['\n', '\r'], " ");
        }
    }
    rows.sort_by(|a, b| b.ms.total_cmp(&a.ms).then_with(|| a.name.cmp(&b.name)));
    let (mut ms, mut stretches, mut commands) = (0.0, 0, 0);
    // By last program and by first: ms, stretches, commands, kinds.
    let mut groups: [std::collections::HashMap<&str, (f64, u64, u64, u64)>; 2] = Default::default();
    for r in &rows {
        (ms, stretches, commands) = (ms + r.ms, stretches + r.stretches, commands + r.commands);
        let programs = match r.class {
            b'd' => r.name.strip_prefix(DRAWS).unwrap_or(&r.name),
            _ => &r.name,
        };
        let (last, first) = match r.class {
            b'o' => (programs, programs),
            _ => (
                programs.rsplit(" + ").next().unwrap_or(programs),
                programs.split(" + ").next().unwrap_or(programs),
            ),
        };
        for (sums, program) in groups.iter_mut().zip([last, first]) {
            let g = sums.entry(program).or_default();
            (g.0, g.1, g.2, g.3) = (g.0 + r.ms, g.1 + r.stretches, g.2 + r.commands, g.3 + 1);
        }
    }
    let head = format!(
        "\n  dump | {seq} | {secs:.1} | {frames} | {} | {} | {} | {}",
        rows.len(),
        fig(ms * per),
        fig(stretches as f64 * per),
        fig(commands as f64 * per)
    );
    let mut tail = String::new();
    for (tag, sums) in ["gl", "gf"].into_iter().zip(groups) {
        let mut sums: Vec<(&str, (f64, u64, u64, u64))> = sums.into_iter().collect();
        sums.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then_with(|| a.0.cmp(b.0)));
        for (program, (ms, stretches, commands, kinds)) in sums.into_iter().take(KINDS_GROUPS) {
            let line = format!(
                "\n  {tag} | {} | {} | {} | {kinds} | {program}",
                fig(ms * per),
                fig(stretches as f64 * per),
                fig(commands as f64 * per)
            );
            if tail.len() + line.len() > budget / 3 {
                break;
            }
            tail.push_str(&line);
        }
    }
    let _ = write!(tail, "\n  end | {seq}");
    // What the kinds may take: the rest's line is under 100 bytes.
    let room = budget.saturating_sub(head.len() + tail.len() + 100);
    let mut text = head;
    let start = text.len();
    let mut shown = 0;
    for r in &rows {
        let line = format!(
            "\n  k | {}{} | {} | {} | {} | {}",
            ['g', 'c'][usize::from(r.queue.min(1))],
            char::from(r.class),
            fig(r.ms * per),
            fig(r.stretches as f64 * per),
            fig(r.commands as f64 * per),
            r.name
        );
        if text.len() - start + line.len() > room {
            break;
        }
        text.push_str(&line);
        shown += 1;
    }
    let rest = &rows[shown..];
    let _ = write!(
        text,
        "\n  rest | {} | {} | {} | {}",
        rest.len(),
        fig(rest.iter().map(|r| r.ms).sum::<f64>() * per),
        fig(rest.iter().map(|r| r.stretches).sum::<u64>() as f64 * per),
        fig(rest.iter().map(|r| r.commands).sum::<u64>() as f64 * per)
    );
    text.push_str(&tail);
    text
}

/// What the name of a graphics pipeline's work starts with ([`pipeline`];
/// [`report`] finds the draws by it).
const DRAWS: &str = "draws: ";

/// What a pipeline's work goes under: its programs, each by [`program`]
/// and joined by " + ". Made once per pipeline and kept for the run, one
/// text for all pipelines of the same programs ([`NAMED`]): a pipeline the
/// title destroys and makes again takes no more memory for it.
pub(crate) fn pipeline(p: &crate::pipeline::host::HostPipeline) -> Cow<'static, str> {
    Cow::Borrowed(p.card_name.get_or_init(|| {
        let programs: Vec<Cow<'static, str>> = p
            .stages
            .iter()
            .map(|s| program(s.shader.stage, &s.shader.hash))
            .collect();
        let text = match (p.compute, programs.is_empty()) {
            (true, true) => "dispatches".to_owned(),
            (true, false) => programs.join(" + "),
            (false, true) => "draws".to_owned(),
            (false, false) => format!("{DRAWS}{}", programs.join(" + ")),
        };
        let mut named = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        let named = named.get_or_insert_with(Default::default);
        match named.get(text.as_str()) {
            Some(&kept) => kept,
            None => {
                let kept: &'static str = Box::leak(text.into_boxed_str());
                named.insert(kept);
                kept
            }
        }
    }))
}

/// The texts [`pipeline`] made, kept for the run.
static NAMED: Mutex<Option<std::collections::HashSet<&'static str>>> = Mutex::new(None);

/// A program's name in a mark: the name the names file gives its hash
/// (`LARP_SHADER_NAMES`: a file of lines `hash<TAB>name`, read once),
/// else its stage and hash. With the sums on, the stage and hash follow a
/// name: the sums are read to find a program by.
pub(crate) fn program(stage: &str, hash: &str) -> Cow<'static, str> {
    static NAMES: OnceLock<std::collections::HashMap<String, String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let text = std::env::var_os("LARP_SHADER_NAMES")
            .and_then(|path| std::fs::read_to_string(path).ok());
        text.iter()
            .flat_map(|t| t.lines())
            .filter_map(|line| {
                let mut columns = line.split('\t');
                let (hash, name) = (columns.next()?, columns.next()?);
                (!name.is_empty()).then(|| (hash.to_owned(), name.to_owned()))
            })
            .collect()
    });
    match names.get(hash) {
        Some(name) if times() => Cow::Owned(format!("{name} [{stage} {hash}]")),
        Some(name) => Cow::Owned(name.clone()),
        None => Cow::Owned(format!("{stage} {hash}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        KINDS_BYTES, KINDS_GROUPS, KindRow, Sum, add_copy_kinds, copy_wait_text, fig, kinds_every_of, kinds_on,
        kinds_text, lists_only_on, times_on,
    };

    /// The line of long stretches behind a wait for the copy queue: the
    /// longest's kinds by name, or not told.
    #[test]
    fn copy_wait_line() {
        assert_eq!(
            copy_wait_text("", 1, 2469.84, 81234, 0b0001),
            "freeze watch: a submission stood 2469.8 ms sent and not begun behind a wait for the copy queue \
             (submission 81234 of the card times; the wait stood for copies of the fed graphics heap); 1 such \
             stretches of 500 ms or more since the last report (LARP_CARD_TIMES)"
        );
        let line = copy_wait_text(" (compute queue)", 3, 612.0, 9, 0b1010);
        assert!(line.contains("a submission (compute queue) stood 612.0 ms"), "{line}");
        assert!(line.contains("copies of buffer objects, pieces); 3 such"), "{line}");
        assert!(copy_wait_text("", 1, 500.0, 1, 0).contains("copies of kinds not told);"));
    }

    fn row(queue: u8, class: u8, ms: f64, stretches: u64, commands: u64, name: &str) -> KindRow {
        KindRow {
            queue,
            class,
            ms,
            stretches,
            commands,
            name: name.to_owned(),
        }
    }

    /// A dump's lines: totals, kinds by weight, the rest, groups by last
    /// and first program, its end; names cleaned of the field separator.
    #[test]
    fn kinds_lines() {
        let rows = vec![
            row(0, b'd', 100.0, 100, 100, "draws: vertex a2 + pixel p1"),
            row(0, b'o', 10.0, 100, 0, "layer: texture | uploads"),
            row(1, b'c', 50.0, 100, 200, "compute c1"),
            row(0, b'd', 300.0, 100, 1000, "draws: vertex a1 + pixel p1"),
        ];
        let text = kinds_text(7, 60.0, 100, rows, KINDS_BYTES);
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(
            lines,
            vec![
                "  dump | 7 | 60.0 | 100 | 4 | 4.600 | 4.000 | 13.00",
                "  k | gd | 3.000 | 1.000 | 10.00 | draws: vertex a1 + pixel p1",
                "  k | gd | 1.000 | 1.000 | 1.000 | draws: vertex a2 + pixel p1",
                "  k | cc | 0.5000 | 1.000 | 2.000 | compute c1",
                "  k | go | 0.1000 | 1.000 | 0 | layer: texture / uploads",
                "  rest | 0 | 0 | 0 | 0",
                "  gl | 4.000 | 2.000 | 11.00 | 2 | pixel p1",
                "  gl | 0.5000 | 1.000 | 2.000 | 1 | compute c1",
                "  gl | 0.1000 | 1.000 | 0 | 1 | layer: texture / uploads",
                "  gf | 3.000 | 1.000 | 10.00 | 1 | vertex a1",
                "  gf | 1.000 | 1.000 | 1.000 | 1 | vertex a2",
                "  gf | 0.5000 | 1.000 | 2.000 | 1 | compute c1",
                "  gf | 0.1000 | 1.000 | 0 | 1 | layer: texture / uploads",
                "  end | 7",
            ]
        );
    }

    /// More kinds than fit: the dump stays in its bytes, the heaviest are
    /// shown, the rest is one line whose count and time make up the whole,
    /// and each sort of group stops at its most.
    #[test]
    fn kinds_bounded() {
        let n = 20_000u64;
        let rows: Vec<KindRow> = (0..n)
            .map(|i| {
                let name = format!("draws: vertex {i:016x} + pixel {:016x}", i % 700);
                row((i % 2) as u8, b'd', 1.0 + i as f64, 1, 3, &name)
            })
            .collect();
        let total: f64 = (0..n).map(|i| 1.0 + i as f64).sum::<f64>() / 10.0;
        let text = kinds_text(1, 60.0, 10, rows, KINDS_BYTES);
        assert!(text.len() <= KINDS_BYTES, "{} bytes", text.len());
        let field = |l: &str, i: usize| -> f64 { l.split(" | ").nth(i).unwrap().parse().unwrap() };
        let kinds: Vec<&str> = text.lines().filter(|l| l.starts_with("  k | ")).collect();
        assert!(kinds.len() > 1000, "{} kinds shown", kinds.len());
        assert!(kinds[0].ends_with(&format!(
            "vertex {:016x} + pixel {:016x}",
            n - 1,
            (n - 1) % 700
        )));
        let rest = text.lines().find(|l| l.starts_with("  rest | ")).unwrap();
        assert_eq!(kinds.len() as u64 + field(rest, 1) as u64, n);
        let shown: f64 = kinds.iter().map(|l| field(l, 2)).sum();
        assert!(((shown + field(rest, 2)) / total - 1.0).abs() < 1e-3);
        for tag in ["  gl | ", "  gf | "] {
            let groups = text.lines().filter(|l| l.starts_with(tag)).count();
            assert_eq!(groups, KINDS_GROUPS);
        }
        assert!(text.ends_with("\n  end | 1"));
    }

    /// Three or four figures; small numbers in exponent form, which a
    /// script's float() reads.
    #[test]
    fn kinds_figures() {
        assert_eq!(fig(0.0), "0");
        assert_eq!(fig(123.456), "123.5");
        assert_eq!(fig(12.345), "12.35");
        assert_eq!(fig(1.5), "1.500");
        assert_eq!(fig(0.0123), "0.0123");
        assert_eq!(fig(0.000123), "1.23e-4");
    }

    /// `LARP_CARD_KINDS_SECS`: a minute unless 5 to 600 seconds are asked.
    #[test]
    fn kinds_period() {
        let secs = |v| kinds_every_of(v).as_secs();
        assert_eq!(secs(None), 60);
        assert_eq!(secs(Some("10")), 10);
        assert_eq!(secs(Some(" 5\r\n")), 5);
        assert_eq!(secs(Some("600")), 600);
        for other in ["", "4", "601", "ten", "-10"] {
            assert_eq!(secs(Some(other)), 60);
        }
    }

    /// `LARP_CARD_KINDS`: on with the sums unless 0 or off.
    #[test]
    fn kinds_switch() {
        assert!(kinds_on(None));
        assert!(kinds_on(Some("")));
        assert!(kinds_on(Some("1")));
        assert!(!kinds_on(Some("0")));
        assert!(!kinds_on(Some(" off\r\n")));
    }

    /// A stretch behind a wait for the copy queue counts under each kind of
    /// copy the wait stood for, or under "not told".
    #[test]
    fn copy_kinds() {
        let mut sums = [Sum::default(); crate::host::COPY_CLASSES + 1];
        add_copy_kinds(&mut sums, 0b1001, 5);
        add_copy_kinds(&mut sums, 0b0001, 7);
        add_copy_kinds(&mut sums, 0, 3);
        add_copy_kinds(&mut sums, 0b0010, 0);
        let got: Vec<(u64, u64, u64)> = sums
            .iter()
            .map(|s| (s.stretches, s.ticks, s.longest))
            .collect();
        assert_eq!(
            got,
            vec![(2, 12, 7), (0, 0, 0), (0, 0, 0), (1, 5, 5), (1, 3, 3)]
        );
    }

    /// `LARP_CARD_TIMES` decides; off where it is not set (any channel).
    #[test]
    fn the_switch() {
        assert!(times_on(Some("1")));
        assert!(times_on(Some(" yes ")));
        assert!(!times_on(Some("0")));
        assert!(!times_on(Some(" 0\r\n")));
        assert!(!times_on(Some("")));
        assert!(!times_on(None));
        assert!(times_on(Some("lists")));
        assert!(lists_only_on(Some(" Lists ")));
        assert!(!lists_only_on(Some("1")));
        assert!(!lists_only_on(None));
    }
}

#[cfg(test)]
mod folded_tests {
    use super::{Sending, layer_sending};

    /// A list of the layer's own lands as sent in a call of its own only
    /// where it went ahead and was not kept for its submission's call
    /// (`LARP_FOLD_SENDS`, `LARP_SUBMIT_MERGE`): kept, the time from it to
    /// the submission's next list is the call's, between lists of one
    /// submission.
    #[test]
    fn a_kept_list_lands_with_its_submission() {
        let own = Sending { submission: 7, clock: 70, behind: 1, copies: 2, held_us: 0 };
        let flight = Sending { submission: 9, clock: 90, behind: 0, copies: 0, held_us: 0 };
        let of = |s: Sending| (s.submission, s.clock, s.behind, s.copies);
        assert_eq!(of(layer_sending(true, false, own, flight)), (7, 70, 1, 2));
        assert_eq!(of(layer_sending(true, true, own, flight)), (9, 90, 0, 0));
        assert_eq!(of(layer_sending(false, false, own, flight)), (9, 90, 0, 0));
        assert_eq!(of(layer_sending(false, true, own, flight)), (9, 90, 0, 0));
    }
}

#[cfg(test)]
mod name_tests {
    use super::{AFTER_UPSCALER, START};
    use crate::ffx::Library;

    /// The card's time is summed by a mark's name: two kinds of work under
    /// one name are one row, and a name changed changes the rows a report
    /// is read by.
    #[test]
    fn the_upscalers_and_the_work_around_them_have_card_names_of_their_own() {
        let names = [
            START,
            crate::dlss::CARD_UPSCALING,
            crate::fsr::card_name(Library::Amd),
            crate::fsr::card_name(Library::Ditto),
            crate::dlssfg::CARD_INPUTS,
            AFTER_UPSCALER,
            crate::hudless::CARD_COPY,
        ];
        let wanted = [
            "list start, before a draw or dispatch",
            "layer: DLSS upscaling",
            "layer: FSR upscaling",
            "layer: DittoSR upscaling",
            "layer: frame generation's copies of depth and motion vectors",
            "the title's work behind its upscaler dispatch",
            "layer: frame generation's copy of the colour without the interface",
        ];
        assert_eq!(names, wanted);
    }
}

#[cfg(test)]
mod owner_landed_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COMMON, ID3D12CommandAllocator, ID3D12Fence,
    };

    const NOTHING: &str = "test: nothing recorded";
    const FIRST: &str = "test: the first copies";
    const SECOND: &str = "test: the second copies";
    const REFUSED: &str = "test: a mark past the list's two";
    const UNSENT: &str = "test: a list not sent";
    const UNLANDED: &str = "test: a run not landed";

    /// The bytes of each buffer the copies read and write.
    const BYTES: u64 = 256 << 20;

    /// A buffer of [`BYTES`] on the card.
    fn buffer(host: &crate::host::Host) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut made: Option<ID3D12Resource> = None;
        let state = D3D12_RESOURCE_STATE_COMMON;
        // SAFETY: plain object creation.
        unsafe {
            host.device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut made,
            )
        }
        .expect("a buffer on the card");
        made.expect("a buffer on the card")
    }

    /// The sum under `name` on the graphics queue, if a list landed one.
    fn summed(name: &str) -> Option<Sum> {
        let sums = SUMS[crate::queues::GRAPHICS].lock().unwrap();
        sums.as_ref().and_then(|sums| sums.get(name).copied())
    }

    /// With a D3D12 device and the sums on (the switch is read once, so it
    /// is set for the whole process):
    /// `LARP_CARD_TIMES=1 <larp-gpu test binary> --ignored owner_landed`.
    /// Without the switch nothing is taken and there is nothing to check.
    #[test]
    #[ignore = "requires a D3D12 device and LARP_CARD_TIMES=1"]
    fn a_list_its_owner_lands_is_summed_stretch_by_stretch_under_its_names() {
        if !times() {
            eprintln!("skipped: LARP_CARD_TIMES is not set, so no list takes timestamps");
            return;
        }
        let host = crate::host::host().expect("a D3D12 device");
        // SAFETY: plain object creation.
        let (allocator, list, fence) = unsafe {
            let allocator: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .unwrap();
            list.Close().unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (allocator, list, fence)
        };
        let (from, to) = (buffer(host), buffer(host));
        let copies = || {
            for _ in 0..4 {
                // SAFETY: an open list and two live buffers of this size.
                unsafe { list.CopyBufferRegion(&to, 0, &from, 0, BYTES) };
            }
        };
        let open = || {
            // SAFETY: the list's last run is over, or it never ran.
            unsafe {
                allocator.Reset().unwrap();
                list.Reset(&allocator, None).unwrap();
            }
        };
        let run = |value: u64| {
            // SAFETY: an open list, closed before it runs; our fence.
            unsafe { list.Close().unwrap() };
            host.run_own(&list, &fence, value).unwrap();
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            // SAFETY: our fence.
            while unsafe { fence.GetCompletedValue() } < value {
                assert!(std::time::Instant::now() < until, "the list did not run");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut marks = OwnerLanded::default();

        // Work behind the second mark only; a third mark is not taken but
        // counted (other tests' lists may count theirs meanwhile).
        open();
        marks.begin(&list, NOTHING);
        marks.mark(&list, FIRST);
        copies();
        let full = FULL.load(Ordering::Relaxed);
        marks.mark(&list, REFUSED);
        assert!(FULL.load(Ordering::Relaxed) > full);
        marks.close(host, &list);
        run(1);
        marks.landed();

        // A run that is not landed: the list's next run drops its marks.
        open();
        marks.begin(&list, UNLANDED);
        marks.close(host, &list);
        run(2);

        // Work behind the first mark; the same name again is no mark; a
        // second landing of one run adds nothing.
        open();
        marks.begin(&list, SECOND);
        copies();
        marks.mark(&list, SECOND);
        marks.close(host, &list);
        run(3);
        marks.landed();
        marks.landed();

        // A list closed and not sent lands nothing.
        open();
        marks.begin(&list, UNSENT);
        marks.close(host, &list);
        // SAFETY: an open list.
        unsafe { list.Close().unwrap() };
        marks.not_sent();
        marks.landed();

        let (first, second) = (summed(FIRST).expect(FIRST), summed(SECOND).expect(SECOND));
        let nothing = summed(NOTHING).expect(NOTHING);
        eprintln!(
            "ticks: {NOTHING} {}, {FIRST} {}, {SECOND} {}",
            nothing.ticks, first.ticks, second.ticks
        );
        assert_eq!(
            (first.stretches, second.stretches, nothing.stretches),
            (1, 1, 1)
        );
        assert!(first.ticks > 0 && second.ticks > 0);
        // The control: a stretch holds the work behind its own mark only.
        assert!(nothing.ticks < first.ticks / 100);
        for name in [REFUSED, UNSENT, UNLANDED] {
            assert!(summed(name).is_none(), "{name}");
        }
    }
}
