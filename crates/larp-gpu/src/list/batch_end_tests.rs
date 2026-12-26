//! Every command of the title's that writes on the card, or takes memory into another use,
//! ends a batch of held bottom-level builds (`crate::rt::between`): called through the list's
//! own function table on real title objects. A held build reads its vertices and writes its
//! scratch where the batch is recorded; the memory of both may be a pass-lifetime buffer's,
//! which on a card under 10 GB (`crate::poolheap`) is a render target's too.

use std::mem::transmute;
use std::ptr::null;
use std::sync::atomic::Ordering;

use super::{Barrier, CopyLocation, List, NEWER_LIST_FUNCTIONS, Object, This};
use crate::resource::made_for_tests;

const RENDER_TARGET: u32 = 0x1;
const DEPTH: u32 = 0x2;
const R32_FLOAT: u32 = 41;
const D32_FLOAT: u32 = 40;

fn texture(format: u32, flags: u32, samples: u32) -> This {
    made_for_tests(3, (64, 64), format, samples, 0, flags)
}

fn buffer(size: u64) -> This {
    made_for_tests(1, (size, 1), 0, 1, 1, 0)
}

#[test]
fn what_writes_on_the_card_or_takes_memory_ends_a_held_batch() {
    if crate::host::host().is_none() {
        eprintln!("skipped: no host GPU here");
        return;
    }
    // (a list that records at once, not one written down first: `thin` translates onto such a one)
    let mut made = super::boxed(0, null(), super::Made::Title);
    made.object = Object::new(&NEWER_LIST_FUNCTIONS);
    let list: This = std::ptr::from_ref::<List>(&made).cast();
    let slot = |i: usize| NEWER_LIST_FUNCTIONS.0[i];
    let host = super::host_list(list).expect("a host list");
    let (colour, other, depth, samples) =
        (texture(R32_FLOAT, RENDER_TARGET, 1), texture(R32_FLOAT, RENDER_TARGET, 1), texture(D32_FLOAT, DEPTH, 1), texture(R32_FLOAT, RENDER_TARGET, 4));
    let (from, to) = (buffer(4096), buffer(4096));
    let mut views = [0u64; 64];
    let (rtv, dsv) = (views.as_mut_ptr() as u64, views[32..].as_mut_ptr() as u64);
    crate::descriptor::create_rtv(null(), colour, null(), rtv);
    crate::descriptor::create_dsv(null(), depth, null(), dsv);
    // A title texture barrier: sync, access, layout (before, after), resource, range, flags.
    #[repr(C)]
    struct TextureBarrier {
        words: [u32; 6],
        resource: This,
        sub: [u32; 6],
        flags: [u32; 2],
    }
    #[repr(C)]
    struct BufferBarrier {
        words: [u32; 4],
        resource: This,
        range: [u64; 2],
    }
    #[repr(C)]
    struct Group {
        kind: u32,
        count: u32,
        records: *const u8,
    }
    const _: () = assert!(size_of::<TextureBarrier>() == 64 && size_of::<BufferBarrier>() == 40 && size_of::<Group>() == 16);
    let taken = TextureBarrier { words: [0, 0x40, 0x8000_0000, 0x8, u32::MAX, 0x2], resource: other, sub: [u32::MAX, 0, 0, 0, 0, 0], flags: [1, 0] };
    let taken_kept = TextureBarrier { words: [0, 0x40, 0x8000_0000, 0x8, u32::MAX, 0x2], resource: other, sub: [u32::MAX, 0, 0, 0, 0, 0], flags: [0, 0] };
    let uav = BufferBarrier { words: [0x80, 0x80, 0x10, 0x10], resource: to, range: [0, u64::MAX] };
    // SAFETY (each call below): the function at that slot of the table, with arguments of its
    // own shape: the test's list and objects, which live to its end.
    type Call<'a> = (&'a str, bool, Box<dyn Fn() + 'a>);
    let place = |resource: This| -> CopyLocation {
        // SAFETY: a location of subresource 0: zeros but for its resource.
        let mut l: CopyLocation = unsafe { std::mem::zeroed() };
        l.resource = resource;
        l
    };
    let calls: Vec<Call> = vec![
        ("CopyBufferRegion", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, This, u64, This, u64, u64) = transmute(slot(15));
            f(list, to, 0, from, 0, 256)
        })),
        ("CopyTextureRegion", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, *const CopyLocation, u32, u32, u32, *const CopyLocation, *const [u32; 6]) = transmute(slot(16));
            f(list, &place(other), 0, 0, 0, &place(colour), null())
        })),
        ("CopyResource", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, This, This) = transmute(slot(17));
            f(list, other, colour)
        })),
        ("ResolveSubresource", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, This, u32, This, u32, u32) = transmute(slot(19));
            f(list, other, 0, samples, 0, R32_FLOAT)
        })),
        ("ClearDepthStencilView", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, u64, u32, f32, u8, u32, *const u8) = transmute(slot(51));
            f(list, dsv, 1, 1.0, 0, 0, null())
        })),
        ("ClearRenderTargetView", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, u64, *const [f32; 4], u32, *const u8) = transmute(slot(52));
            f(list, rtv, &[0.0; 4], 0, null())
        })),
        ("a texture barrier from the undefined layout, discarded", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, u32, *const u8) = transmute(slot(146));
            { let group = Group { kind: 1, count: 1, records: (&raw const taken).cast() }; f(list, 1, (&raw const group).cast()) }
        })),
        ("a texture barrier from the undefined layout, kept", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, u32, *const u8) = transmute(slot(146));
            { let group = Group { kind: 1, count: 1, records: (&raw const taken_kept).cast() }; f(list, 1, (&raw const group).cast()) }
        })),
        ("an aliasing barrier", true, Box::new(|| unsafe {
            let f: extern "system" fn(This, u32, *const Barrier) -> u32 = transmute(slot(26));
            f(list, 1, &Barrier { kind: 1, flags: 0, first: null(), second: 0, last: 0 });
        })),
        // What stands between two of the title's calls and must not cut the batch.
        ("a buffer barrier between unordered accesses", false, Box::new(|| unsafe {
            let f: extern "system" fn(This, u32, *const u8) = transmute(slot(146));
            { let group = Group { kind: 2, count: 1, records: (&raw const uav).cast() }; f(list, 1, (&raw const group).cast()) }
        })),
        ("an unordered access barrier", false, Box::new(|| unsafe {
            let f: extern "system" fn(This, u32, *const Barrier) -> u32 = transmute(slot(26));
            f(list, 1, &Barrier { kind: 2, flags: 0, first: to, second: 0, last: 0 });
        })),
    ];
    let mut wrong = Vec::new();
    for (name, ends, call) in &calls {
        host.rt_open.store(crate::rt::OPEN_HELD, Ordering::Relaxed);
        call();
        let ended = host.rt_open.swap(0, Ordering::Relaxed) == 0;
        println!("{name}: {} the batch{}", if ended { "ends" } else { "does not end" }, if ended == *ends { "" } else { "  <-- wrong" });
        if ended != *ends {
            wrong.push(*name);
        }
    }
    assert!(wrong.is_empty(), "held builds stand past, or are cut by: {wrong:?}");
}
