//! The corner panel's hand-over from its painter to the present (`Ready`), on a device: what a
//! back buffer shows, byte for byte, against the same strip painted at the present.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::{Content, Place, Ready, Shown, painted, put_content, record, take_away};
use crate::host::{Host, HostList, transition};

type Strip = (u32, u32, Vec<[u8; 4]>);

/// A strip whose pixels are its own, of every alpha.
fn strip(seed: u32) -> Strip {
    let (w, h) = (203, 91);
    let mut v = seed;
    let mut next = || {
        v = v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (v >> 24) as u8
    };
    (w, h, (0..w * h).map(|_| [next(), next(), next(), next()]).collect())
}

/// A back buffer of its own and a list that records the panels into it, not run yet.
struct Frame {
    list: HostList,
    back_bytes: ID3D12Resource,
    len: usize,
    _back: ID3D12Resource,
    /// What [`record`] says must live until the list has run.
    kept: Option<Vec<ID3D12Resource>>,
}

fn frame(host: &Host, format: DXGI_FORMAT, texel: u32, (width, height): (u32, u32)) -> Frame {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let pitch = (width * texel).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
    let len = pitch as usize * height as usize;
    let back_bytes = host.read_back_buffer(crate::hostmem::Pool::Copies, len as u64).expect("read-back memory");
    let list = host.new_list().expect("a list");
    let mut back: Option<ID3D12Resource> = None;
    // SAFETY: a live device and an open list; both resources live in the frame until it has run.
    unsafe {
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut back)
            .expect("a back buffer");
        let back = back.expect("a back buffer");
        let rtv = host.rtv(0, Some(&back), None);
        list.list.ClearRenderTargetView(rtv, &[0.25, 0.5, 0.75, 1.0], None);
        list.list.ResourceBarrier(&[transition(&back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        let kept = record(host, &list.list, &back, format, width, height);
        list.list.ResourceBarrier(&[transition(&back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back_bytes),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: width, Height: height, Depth: 1, RowPitch: pitch },
                },
            },
        };
        list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.list.Close().expect("close");
        Frame { list, back_bytes, len, _back: back, kept }
    }
}

impl Frame {
    /// Runs it, waits at most ten seconds, and gives what the back buffer held.
    fn run(self, host: &Host) -> Vec<u8> {
        // SAFETY: a private fence; the list and all it names live to the end of the wait, and the
        // read-back memory is mapped after it.
        unsafe {
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            host.run_own(&self.list.list, &fence, 1).expect("run");
            let from = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                assert!(from.elapsed().as_secs() < 10, "the list did not end");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let mut at = std::ptr::null_mut();
            self.back_bytes.Map(0, None, Some(&mut at)).expect("map");
            let bytes = std::slice::from_raw_parts(at.cast::<u8>(), self.len).to_vec();
            self.back_bytes.Unmap(0, None);
            bytes
        }
    }
}

fn paint_at_present(s: Strip) {
    put_content(Place::Top, Content::Painted(Arc::new(move |_, _| Some(s.clone()))));
}

const FORMATS: [(DXGI_FORMAT, u32); 3] =
    [(DXGI_FORMAT_R8G8B8A8_UNORM, 4), (DXGI_FORMAT_R10G10B10A2_UNORM, 4), (DXGI_FORMAT_R16G16B16A16_FLOAT, 8)];
const SIZE: (u32, u32) = (640, 360);

fn output((width, height): (u32, u32)) -> painted::Output {
    painted::Output { width, height, squeeze: (4096, 4096) }
}

/// The card three frames behind, and refreshes in quick succession between them: each frame shows
/// the picture it was recorded with, byte for byte what the same strip painted at the present
/// gives. (Upload memory written again, or given out again, before its list has run would show a
/// later strip.)
#[test]
fn a_late_card_shows_each_frame_its_own_picture() {
    let _top = super::TOP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = crate::host::host() else { return };
    for (format, texel) in FORMATS {
        let expected: Vec<_> = (1..=3)
            .map(|n| {
                paint_at_present(strip(n));
                frame(host, format, texel, SIZE).run(host)
            })
            .collect();
        assert!(expected[0] != expected[1] && expected[1] != expected[2], "the strips look alike");
        let mut shown = Shown::default();
        let mut refresh = |n: u32| {
            let ready = Ready::new(strip(n), output(SIZE)).expect("made ready");
            let rows = ready.rows.as_ref().expect("its rows sent").as_raw();
            put_content(Place::Top, Content::Ready(ready.clone()));
            shown.keep(ready);
            rows
        };
        let late: Vec<_> = (1..=3)
            .map(|n| {
                // One that no present takes, then the one this frame shows.
                refresh(100 + n);
                let rows = refresh(n);
                let f = frame(host, format, texel, SIZE);
                let kept = f.kept.as_ref().expect("nothing recorded");
                assert!(kept.iter().any(|k| k.as_raw() == rows), "the present did not take the finished memory");
                f
            })
            .collect();
        for n in 200..212 {
            refresh(n);
        }
        for (f, expected) in late.into_iter().zip(&expected) {
            assert!(f.run(host) == *expected, "{format:?}: a frame shows another picture than its own");
        }
    }
    take_away(Place::Top);
}

/// Between the painting and the present: the panel goes, the output changes its size, the swap
/// chain is made anew (new buffers, the same or another format).
#[test]
fn a_picture_made_for_what_is_gone_is_not_shown() {
    let _top = super::TOP.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = crate::host::host() else { return };
    let (format, texel) = FORMATS[0];
    let show = |n: u32, o: painted::Output| put_content(Place::Top, Content::Ready(Ready::new(strip(n), o).expect("made ready")));
    // The panel goes.
    show(1, output(SIZE));
    take_away(Place::Top);
    assert!(frame(host, format, texel, SIZE).kept.is_none(), "shown after it went");
    // The output grows: not shown, asked for anew, and shown once made for it.
    let larger = (800, 450);
    show(2, output(SIZE));
    assert!(frame(host, format, texel, larger).kept.is_none(), "a picture for another size was shown");
    assert_eq!(painted::output(), output(larger), "the painter was not told");
    show(2, painted::output());
    let got = frame(host, format, texel, larger).run(host);
    paint_at_present(strip(2));
    assert!(got == frame(host, format, texel, larger).run(host), "another picture after the change of size");
    // A new swap chain: other buffers of the same format, then of each other one, with no new picture.
    show(3, output(SIZE));
    let mut shows = vec![frame(host, format, texel, SIZE).run(host)];
    shows.extend(FORMATS.iter().map(|&(format, texel)| frame(host, format, texel, SIZE).run(host)));
    paint_at_present(strip(3));
    assert!(shows[0] == shows[1], "the same format, another picture");
    for (&(format, texel), got) in FORMATS.iter().zip(&shows[1..]) {
        assert!(*got == frame(host, format, texel, SIZE).run(host), "{format:?} after a new swap chain");
    }
    take_away(Place::Top);
}
