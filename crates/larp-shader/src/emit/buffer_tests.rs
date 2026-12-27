//! Typed buffer accesses as the console's buffer unit makes them, after
//! cool_fox 9a6c829d6 (whose `valu_tests` these follow):
//!
//! - Normalized buffer codes load as the float nearest their quotient
//!   (`lower.rs` `norm_quotient`, `exact_norm`; VIctory da82e444). The
//!   method itself is checked for every code of every width it takes, on
//!   the CPU, by a model of the emitted arithmetic (`u32` integers,
//!   conversions of integers below 2^24 to `f32`).
//! - d16 data through a typed view of an integer format the program picks
//!   from the view heap keeps its 16 bits (`lower.rs` `integer_view`,
//!   `shader.rs` `VIEW_INTEGER`; VIctory 4243a96a).
//!
//! On Windows, synthetic console programs are translated and run on the
//! host GPU and on WARP, their results compared bit for bit.

/// `(Q, r)`: `Q = floor(a * 2^32 / d)` as the translation computes it in
/// 32 bits, `d = 2^w - 1`, and the remainder of `a * (2^32 mod d)` by `d`.
fn quotient(a: u32, w: u32) -> (u32, u32) {
    let d = (1u64 << w) - 1;
    let (kk, r) = ((1u64 << 32) / d, (1u64 << 32) % d);
    let mut q = a.wrapping_mul(kk as u32);
    let mut rem = a;
    if r != 1 {
        let t = a.wrapping_mul(r as u32);
        q = q.wrapping_add(t / d as u32);
        rem = t % d as u32;
    }
    (q, rem)
}

/// A model of `Lower::norm_quotient` (widths but 11 and 12).
fn model_quotient(a: u32, w: u32) -> u32 {
    let (q, _) = quotient(a, w);
    let top = ((q >> 8) as f32).to_bits();
    let e = top >> 23;
    let shift = if q < 1 << 24 { 0 } else { e.wrapping_sub(127 + 15) };
    let up = (q << 1) >> shift & 1;
    let m = (q >> shift) + up;
    let scale = f32::from_bits((shift + 127 - 32) << 23);
    (m as f32 * scale).to_bits()
}

/// A model of `Lower::exact_norm`.
fn model_exact(a: u32, w: u32) -> u32 {
    let d = (1u64 << w) - 1;
    let kk = (1u64 << 32) / d;
    let (mut q, mut rem) = quotient(a, w);
    let mut bias = 127 + 23 - 32u32;
    if kk < 1 << 24 && q < 1 << 24 {
        let t = rem << 8;
        q = (q << 8) | (t / d as u32);
        rem = t % d as u32;
        bias = 127 + 23 - 40;
    }
    let shift = 1 + (25..32).filter(|&bit| q >= 1 << bit).count() as u32;
    let mant = q >> shift;
    let half = q >> (shift - 1) & 1;
    let rest = (q & ((1 << (shift - 1)) - 1)) | rem;
    let up = half & if rest != 0 { 1 } else { mant & 1 };
    let mant = mant + up;
    let carry = mant >> 24;
    let mant = mant >> carry;
    let bits = (bias + shift + carry) << 23 | (mant & 0x7F_FFFF);
    if a == 0 { 0 } else { bits }
}

/// The bits of the float nearest to `a / d`, ties to even, by exact
/// integer comparison of the candidates around the host's quotient.
fn nearest(a: u32, d: u32) -> u32 {
    if a == 0 {
        return 0;
    }
    let f = (f64::from(a) / f64::from(d)) as f32;
    // |m * 2^e * d - a| as an exact rational over 2^-e: compare
    // |m * d - a * 2^-e| at a common scale (the floats here lie in (0, 1)).
    let error = |bits: u32| -> u128 {
        let (exp, frac) = (bits >> 23 & 0xFF, bits & 0x7F_FFFF);
        let m = u128::from(frac | 0x80_0000);
        let k = 150 - exp; // value = m / 2^k
        let lhs = m * u128::from(d);
        let rhs = u128::from(a) << k;
        lhs.abs_diff(rhs)
    };
    let b = f.to_bits();
    let mut best = b;
    for c in [b - 1, b + 1] {
        let (ec, eb) = (error(c), error(best));
        if ec < eb || (ec == eb && c & 1 == 0) {
            best = c;
        }
    }
    best
}

/// Every code of every width from 2 to 16 gives the nearest float by the
/// method `norm_quotient` takes for its width, and by `exact_norm` for any.
#[test]
fn normalized_quotients_are_nearest_for_every_code() {
    for w in 2..=16u32 {
        let d = (1u32 << w) - 1;
        for a in 0..d {
            let want = nearest(a, d);
            let exact = model_exact(a, w);
            assert_eq!(exact, want, "exact_norm: {w}-bit code {a}: {exact:#010x}, want {want:#010x}");
            if !matches!(w, 11 | 12) {
                let got = model_quotient(a, w);
                assert_eq!(got, want, "norm_quotient: {w}-bit code {a}: {got:#010x}, want {want:#010x}");
            }
        }
    }
}

/// Every code of every width from 1 to 16, its top and the signed ones too, gives the nearest
/// float by the three operations of `norm_float_quotient`, whichever of its two multiply-adds the
/// host fuses.
#[test]
fn float_quotients_are_nearest_for_every_code() {
    let mad = |fused: bool, a: f32, b: f32, c: f32| if fused { a.mul_add(b, c) } else { a * b + c };
    for w in 1..=16u32 {
        let d = (1u32 << w) - 1;
        let (top, per) = (d as f32, 1.0 / d as f32);
        for a in 0..=d {
            let want = if a == d { 1.0f32.to_bits() } else { nearest(a, d) };
            for sign in [1.0f32, -1.0] {
                let f = if a == 0 { 0.0 } else { sign * a as f32 };
                let want = if a != 0 && sign < 0.0 { want | 0x8000_0000 } else { want };
                for (one, two) in [(true, true), (true, false), (false, true), (false, false)] {
                    let q = f * per;
                    let got = mad(two, mad(one, q, -top, f), per, q).to_bits();
                    assert_eq!(got, want, "{w}-bit code {a} by {sign}, fused {one} {two}: {got:#010x}, want {want:#010x}");
                }
            }
        }
    }
}

#[cfg(windows)]
pub(super) mod gpu {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::core::Interface;

    use super::super::host::Host;
    use super::super::{HostShader, lower, validator};
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;

    /// SOP1 `s_mov_b32 sdst, src0`.
    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0` (soffset = null).
    const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), 125 << 25]
    }

    /// VOP1 `op vdst, src0` (`src0`: 0..105 = SGPR, 256..511 = VGPR).
    const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
        0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    /// MUBUF `buffer_store_dword vdata, off, s[srsrc:srsrc+3], 0 offset:byte_off`.
    const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    /// MTBUF `op vdata, off, s[srsrc:srsrc+3], 0 format:format` (at byte 0).
    const fn mtbuf(op: u8, vdata: u8, srsrc: u8, format: u8) -> [u32; 2] {
        [
            0x3A << 26 | (format as u32 & 0x7F) << 19 | (op as u32 & 7) << 16,
            0x80 << 24 | (op as u32 >> 3 & 1) << 21 | (srsrc as u32 >> 2 & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    const fn sgpr(n: u8) -> u16 {
        n as u16
    }

    const fn vgpr(n: u8) -> u16 {
        256 + n as u16
    }

    /// MUBUF `op vdata, vaddr, s[srsrc:srsrc+3], 0 [idxen] offset:byte_off`
    /// (soffset the inline constant 0).
    const fn mubuf(op: u8, vdata: u8, vaddr: u8, srsrc: u8, idxen: bool, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | (op as u32 >> 7 & 1) << 25 | (op as u32 & 0x7F) << 18 | (idxen as u32) << 13 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8 | vaddr as u32,
        ]
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], s<soffset>`.
    const fn s_load_dwordx4_at(dst: u8, base: u8, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25]
    }

    /// A one-thread console compute program: 4 dwords of root constants in
    /// `s0..s3` (copied to `v1..v4`), the descriptor of a raw buffer from a
    /// table (user data `s4`) in `s[8:11]`; runs `body`, then stores `v0` to
    /// byte 0 of the buffer. Translated, and validated where `dxil.dll` is.
    fn build_valu_cs(body: &[u32]) -> HostShader {
        build_cs(body, false)
    }

    /// [`build_valu_cs`], with `heap` the view heap's address in `s6` (a
    /// `ResourceHeap` parameter; the body sets `s7`), for descriptors the
    /// body picks from it.
    fn build_cs(body: &[u32], heap: bool) -> HostShader {
        build_cs_full(body, heap, [1, 1, 1], false, false, None, |_| {})
    }

    /// [`build_cs`] for `threads`, a wave64 program with `wave64`; `emitted`: through
    /// [`super::super::emit`] (its retries included, such as taking per-lane branches
    /// wave-wide), else lowered once.
    fn build_cs_with(body: &[u32], heap: bool, threads: [u32; 3], wave64: bool, emitted: bool) -> HostShader {
        build_cs_full(body, heap, threads, wave64, emitted, None, |_| {})
    }

    fn build_cs_with_table_entry(
        body: &[u32],
        heap: bool,
        extra_view: Option<(u32, ResourceType)>,
        check: impl FnOnce(&lower::Lowered),
    ) -> HostShader {
        build_cs_full(body, heap, [1, 1, 1], false, false, extra_view, check)
    }

    fn build_cs_full(
        body: &[u32],
        heap: bool,
        threads: [u32; 3],
        wave64: bool,
        emitted: bool,
        extra_view: Option<(u32, ResourceType)>,
        check: impl FnOnce(&lower::Lowered),
    ) -> HostShader {
        build_cs_lds(body, heap, threads, wave64, emitted, extra_view, 0, check)
    }

    /// The console program [`build_cs_lds`] translates: user data in `s0..s4`, `body`, then
    /// every lane stores `v0`. `lds_bytes` of group memory. (After upstream c35dbc4c, #6131.)
    fn cs_native(
        body: &[u32],
        heap: bool,
        threads: [u32; 3],
        wave64: bool,
        extra_view: Option<(u32, ResourceType)>,
        lds_bytes: u32,
    ) -> NativeProgram {
        let lds = lds_bytes.div_ceil(512) << 15;
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.extend_from_slice(body);
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);
        let mut native = NativeProgram {
            stage: HwStage::Cs,
            wave64,
            vgprs: 8,
            layout: vec![
                RootParam {
                    root: RootType::Constants,
                    table_offset_dwords: 0,
                    sgprs: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 4,
                    slot: 1,
                },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo {
                rsrc2: 5 << 1 | lds, // 5 user SGPRs: s0..s4
                threads,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        if let Some((table_offset_dwords, kind)) = extra_view {
            native.used.push(UsedResource { table_offset_dwords, kind, ..native.used[0] });
        }
        if heap {
            native.layout.push(RootParam {
                root: RootType::ResourceHeap,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 6,
                slot: 2,
            });
            native.io = StageIo::Cs(ComputeIo {
                rsrc2: 8 << 1 | lds, // 8 user SGPRs: s0..s7
                threads,
            });
        }
        native
    }

    /// A container with no parts, for translating a program built here.
    fn no_container() -> crate::dxbc::Container<'static> {
        crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] }
    }

    /// [`build_cs_full`] with `lds_bytes` of group memory.
    #[allow(clippy::too_many_arguments)]
    fn build_cs_lds(
        body: &[u32],
        heap: bool,
        threads: [u32; 3],
        wave64: bool,
        emitted: bool,
        extra_view: Option<(u32, ResourceType)>,
        lds_bytes: u32,
        check: impl FnOnce(&lower::Lowered),
    ) -> HostShader {
        let native = cs_native(body, heap, threads, wave64, extra_view, lds_bytes);
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        if emitted {
            let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
            let shader = super::super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
            if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
                let mut copy = shader.dxil.clone();
                v.validate(&mut copy).expect("DXIL validation failed");
            }
            return shader;
        }
        let l = lower::lower(&lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("lower");
        check(&l);
        let shader = HostShader {
            stage: HwStage::Cs,
            dxil: l.dxil,
            user_data: l.user_data,
            static_samplers: Vec::new(),
            samplers: l.samplers,
            root_cbvs: l.root_cbvs,
            root_srvs: l.root_srvs,
            root_uavs: l.root_uavs,
            root_indexed_views: res.root_indexed_views.clone(),
            half_views: l.half_views,
            half_accesses: l.half_accesses,
            lds_meetings: l.lds_meetings,
            waves: [0; 2],
            constant_reads: l.constant_reads,
            slot_views: l.slot_views,
            direct_constants: l.direct_constants,
        };
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        shader
    }

    /// Stores `v1` to the buffer, then reads it back into `v0` with the
    /// tbuffer load `op` in buffer format `format`.
    fn tbuffer_load_of_v1(op: u8, format: u8) -> HostShader {
        let mut body = buffer_store_dword(1, 8, 0).to_vec();
        body.extend(mtbuf(op, 0, 8, format));
        build_valu_cs(&body)
    }

    #[test]
    fn scalar_table_srv_reads_at_computed_offsets_take_a_bounded_view_by_hash() {
        use super::super::by_hash::{Lowering, enter_lowering};

        let mut descriptor = s_load_dwordx4(12, 4);
        descriptor[1] |= 32; // table slot 1, entry 1
        // s_buffer_load_dwordx2 s[16:17], s[12:15], immediate 8 or register s0.
        for listed in [false, true] {
            let _lowering = enter_lowering(Lowering {
                bounded_scalar_reads: listed,
                ..Lowering::default()
            });
            for (offset, computed) in [((125 << 25) | 8, false), (0, true)] {
                let mut body = descriptor.to_vec();
                body.extend([0xf424_0406, offset]);
                body.push(vop1(0x001, 0, sgpr(17)));
                build_cs_with_table_entry(&body, false, Some((8, ResourceType::Srv)), |lowered| {
                    // Only a read the code places may pass the view's end, and only a
                    // program `by_hash` names is bound by it: every other keeps the heap form.
                    assert_eq!(
                        lowered.slot_views.contains(&(1, 1)),
                        listed && computed,
                        "listed {listed}, computed {computed}"
                    );
                });
                build_cs_with_table_entry(&body, false, Some((8, ResourceType::Cbv)), |lowered| {
                    assert!(!lowered.slot_views.contains(&(1, 1)));
                });
            }
        }
    }

    #[test]
    fn scalar_uint_table_uav_emits_integer_load_and_full_mask_store() {
        use super::super::by_hash::{Lowering, enter_lowering};

        let _lowering = enter_lowering(Lowering {
            uint_buffer: Some((4, 480)),
            ..Lowering::default()
        });
        for (dword, format, ty) in [(480, 0x105, "i32"), (484, 0x409, "f32")] {
            let mut body = vec![vop1(0x001, 5, 128)]; // element 0
            let mut descriptor = s_load_dwordx4(12, 4);
            descriptor[1] |= dword * 4;
            body.extend(descriptor);
            body.extend(mubuf(0x07, 1, 5, 12, true, 0));
            body.extend(mubuf(0x00, 0, 5, 12, true, 0));
            // Put the next descriptor inside the same declared UAV range; it is not the UINT view.
            build_cs_with_table_entry(&body, false, Some((480, ResourceType::Uav)), |lowered| {
                assert_eq!(
                    lowered.typed_buffer_accesses,
                    [
                        (format!("dx.op.bufferStore.{ty}"), [0x100a, format], Some(15)),
                        (format!("dx.op.bufferLoad.{ty}"), [0x100a, format], None),
                    ],
                    "table dword {dword}"
                );
            });
        }
    }

    /// The shadow tile list (an `R32_UINT` view at table 0 dword 480) through the float
    /// handle most of its 30 programs use and through the unsigned one
    /// ([`super::super::by_hash::Lowering::uint_buffer`]): on each device there is, every
    /// packed word comes through both handles bit for bit, stored typed and read raw, stored
    /// raw and read typed, and read, ORed and stored typed (`CS_ShadowRenderTiledCascadesAlpha`'s
    /// tile mark). Small words (denormals as floats), large ones, both zeros, infinities and
    /// quiet and signalling NaN patterns of both signs.
    ///
    /// Each step is a program of its own, a UAV barrier between them ([`Bound::then`]): the
    /// raw view the test plants and reads the words through and the typed view are two views
    /// of the same memory, and within one program the card does not order accesses through
    /// two views (in one program the RTX 4080 SUPER gave the last raw load the first raw
    /// store's word in 7 of 25 runs, the OR missing from every word). The tile programs
    /// read and write the list through one view each.
    ///
    /// So on a card that runs this test green the mixed state (some programs integers, some
    /// floats) loses no bits; a card that flushes denormals or quiets NaNs through the float
    /// handle fails here and says which words.
    #[test]
    fn tile_list_words_keep_their_bits_through_float_and_unsigned_handles() {
        use super::super::by_hash::{Lowering, enter_lowering};

        const OR: u32 = 0x8000_0000;
        let mut words: Vec<u32> = vec![
            0, 1, 2, 3, 0xF, 0x10, 0xFF, 0x1234, 0xFFFF, 0x0001_0000, 0x007F_FFFF, 0x0080_0000, 0x0080_0001,
            0x3F80_0000, 0x4000_3C00, 0x7F7F_FFFF, 0x7F80_0000, 0x7F80_0001, 0x7FA0_0000, 0x7FBF_FFFF, 0x7FC0_0000,
            0x7FC0_0001, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0001, 0x8000_FFFF, 0x807F_FFFF, 0xBF80_0000, 0xFF7F_FFFF,
            0xFF80_0000, 0xFF80_0001, 0xFFA5_5AA5, 0xFFC0_0000, 0xFFFF_0000, 0xFFFF_FFFE, 0xFFFF_FFFF,
        ];
        // (and words of no pattern, fixed seed; the OR's bit clear in every second one)
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for k in 0..220 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            words.push(if k % 2 == 0 { x as u32 & !OR } else { x as u32 });
        }
        let cases: Vec<[u32; 4]> = words.iter().map(|&w| [w, OR, 0, 0]).collect();
        // s[12:15]: the descriptor at table dword 480; v5 = 0, the element.
        let head = || {
            let mut body = vec![vop1(0x001, 5, 128)];
            let mut descriptor = s_load_dwordx4(12, 4);
            descriptor[1] |= 480 * 4;
            body.extend(descriptor);
            body
        };
        // (the harness's typed view lies at byte 32 of the buffer s[8:11] views raw)
        let raw_store = buffer_store_dword(1, 8, 32).to_vec();
        let raw_load = mubuf(0x0C, 0, 0, 8, false, 32).to_vec();
        // buffer_store_format_xyzw v[1:4] / buffer_load_format_x v0 / v6, v5, s[12:15] idxen
        let typed_store = mubuf(0x07, 1, 5, 12, true, 0);
        let typed_load = |v: u8| mubuf(0x00, v, 5, 12, true, 0);
        // v_or_b32 v1, v6, v2
        let or = 0x1C << 25 | 1 << 17 | 2 << 9 | 256 + 6;
        // (what it does, its programs in order, the bits ORed in)
        let paths: [(&str, Vec<Vec<u32>>, u32); 3] = [
            ("stored typed, read raw", vec![typed_store.to_vec(), raw_load.clone()], 0),
            ("stored raw, read typed", vec![raw_store.clone(), typed_load(0).to_vec()], 0),
            (
                "read, ORed and stored typed",
                vec![raw_store, [&typed_load(6)[..], &[or], &typed_store].concat(), raw_load],
                OR,
            ),
        ];
        let mut list = vec![0u32; 61];
        list[60] = 1;
        let typed = Typed { slot: 1, format: DXGI_FORMAT_R32_UINT, stride: 4, view: TestView::Store };
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut wrong = Vec::new();
        let mut ran = Vec::new();
        for (handle, uint) in [("float", false), ("unsigned", true)] {
            for (what, programs, ored) in &paths {
                let ty = if uint { "i32" } else { "f32" };
                let mut typed_accesses = 0;
                let mut shaders: Vec<HostShader> = programs
                    .iter()
                    .map(|access| {
                        let mut body = head();
                        // (a typed load nothing reads, so that every program declares the same views)
                        body.extend(typed_load(7));
                        body.extend(access);
                        let _lowering =
                            enter_lowering(Lowering { uint_buffer: uint.then_some((4, 480)), ..Lowering::default() });
                        build_cs_with_table_entry(&body, false, Some((480, ResourceType::Uav)), |lowered| {
                            // (the handle the test means: every typed access through it)
                            for a in &lowered.typed_buffer_accesses {
                                assert!(a.0.ends_with(ty), "{handle}, {what}: {a:?}");
                            }
                            typed_accesses += lowered.typed_buffer_accesses.len();
                        })
                    })
                    .collect();
                assert!(typed_accesses > 0, "{handle}, {what}: no typed access");
                let first = shaders.remove(0);
                let bound = Bound { list: list.clone(), then: shaders, ..Default::default() };
                for (label, warp) in [("hardware", false), ("warp", true)] {
                    let host = match device(warp) {
                        Ok(host) => host,
                        Err(e) => {
                            eprintln!("no SM 6.6 {label} device ({e}); skipped");
                            continue;
                        }
                    };
                    let got = run_bound(&host, &first, &cases, Some(typed), &bound).unwrap_or_else(|e| panic!("{label}: {e}"));
                    let lost: Vec<String> = cases
                        .iter()
                        .zip(&got)
                        .filter(|(case, got)| **got != case[0] | ored)
                        .map(|(case, got)| format!("{:#010x} -> {got:#010x}", case[0]))
                        .collect();
                    ran.push(format!("{label}: {handle} handle, {what}: {} of {} words kept", cases.len() - lost.len(), cases.len()));
                    if !lost.is_empty() {
                        wrong.push(format!("{label}: {handle} handle, {what}: {}", lost.join(", ")));
                    }
                }
            }
        }
        eprintln!("{}", ran.join("\n"));
        assert!(!ran.is_empty(), "no SM 6.6 device");
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// One GPU test at a time (several at once on WARP have hung or
    /// crashed the test process in cool_fox's runs).
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub(in crate::emit) fn device(warp: bool) -> Result<Host, String> {
        let err = |e: windows::core::Error| e.message().to_string();
        // SAFETY: plain D3D12/DXGI calls with valid out pointers.
        unsafe {
            // (`LARP_D3D12_DEBUG`: as `Host::new`)
            if std::env::var_os("LARP_D3D12_DEBUG").is_some() {
                let mut debug: Option<ID3D12Debug> = None;
                if D3D12GetDebugInterface(&mut debug).is_ok()
                    && let Some(debug) = debug
                {
                    debug.EnableDebugLayer();
                }
            }
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(err)?;
            let mut device: Option<ID3D12Device> = None;
            if warp {
                let adapter: IDXGIAdapter = factory.EnumWarpAdapter().map_err(err)?;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(err)?;
            } else {
                D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(err)?;
                if let Some(made) = &device
                    && let Ok(adapter) = factory.EnumAdapterByLuid::<IDXGIAdapter1>(made.GetAdapterLuid())
                    && let Ok(desc) = adapter.GetDesc1()
                    && (desc.Flags & 2 != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c))
                {
                    return Err("the default device is the software adapter".to_owned());
                }
            }
            let device = device.ok_or("no device")?;
            let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_6 };
            device
                .CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, (&raw mut sm).cast(), size_of_val(&sm) as u32)
                .map_err(err)?;
            if sm.HighestShaderModel.0 < D3D_SHADER_MODEL_6_6.0 {
                return Err(format!("SM {:#x} only", sm.HighestShaderModel.0));
            }
            Ok(Host { device })
        }
    }

    pub(in crate::emit) fn buffer(device: &ID3D12Device, bytes: u64, heap: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if heap == D3D12_HEAP_TYPE_DEFAULT {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: valid descriptions and out pointer.
        unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r) }
            .expect("CreateCommittedResource");
        r.expect("a buffer")
    }

    pub(in crate::emit) fn transition(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: a borrowed pointer the barrier never releases.
                    pResource: unsafe { std::mem::transmute_copy(r) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: from,
                    StateAfter: to,
                }),
            },
        }
    }

    /// What the view heap holds besides the raw view of the buffer at slot
    /// 0: at `slot`, a view of `format` (`view` says which), and the host's
    /// table of strides by slot ([`super::super::SLOT_STRIDES`]) its
    /// `stride` there.
    #[derive(Clone, Copy)]
    pub(in crate::emit) struct Typed {
        slot: u32,
        format: DXGI_FORMAT,
        stride: u32,
        view: TestView,
    }

    /// The view at [`Typed::slot`].
    #[derive(Clone, Copy)]
    enum TestView {
        /// An unordered view of 4 elements of the buffer from byte 64 (for
        /// stores; the translation reads a view the program picks from the
        /// heap and does not write as a shader resource).
        Store,
        /// A shader resource view of 4 elements of other memory whose first
        /// two dwords are these.
        Read([u32; 2]),
        /// A shader resource view of a one-row texture `width` wide at level
        /// 0, with `levels` levels, whose texel x holds x at every level (so a
        /// sample tells which texel it read).
        Texture { width: u32, levels: u16 },
    }

    /// Runs `shader` once per case (the case in its root constants) on
    /// `host`; the dword it stores, per case. The table's list (t252), the
    /// shifts (t253) and every other root view the translation declares
    /// read zeros (the table's descriptor is the raw view at heap slot 0),
    /// but the table of strides, which holds `typed`'s.
    pub(in crate::emit) fn run(host: &Host, shader: &HostShader, cases: &[[u32; 4]], typed: Option<Typed>) -> Result<Vec<u32>, String> {
        run_bound(host, shader, cases, typed, &Bound::default())
    }

    /// What [`run_bound`] binds besides [`run`]'s zeros: the table's list (t252) as
    /// these dwords, a raw view in the view heap (slot, bytes, the view's size in bytes),
    /// and root SRVs at these slots on these bytes. `then`: programs of the same interface
    /// dispatched after the shader in each case, each behind a UAV barrier on the buffer (so
    /// what one program stored through one view, the next reads through another: within one
    /// program the card does not order accesses through two views of the same memory).
    #[derive(Default)]
    struct Bound {
        list: Vec<u32>,
        raw: Option<(usize, Vec<u8>, u32)>,
        root_srvs: Vec<(u8, Vec<u8>)>,
        then: Vec<HostShader>,
        /// The program's `USER_DIRECT_ROWS` dword 0 (`rooted_in_place`).
        rows: u32,
    }

    /// A barrier between accesses of `r` through unordered views.
    fn uav_barrier(r: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    // SAFETY: a borrowed pointer the barrier never releases.
                    pResource: unsafe { std::mem::transmute_copy(r) },
                }),
            },
        }
    }

    /// An upload buffer holding `bytes` (at least 256).
    fn uploaded(device: &ID3D12Device, bytes: &[u8]) -> Result<ID3D12Resource, String> {
        let b = buffer(device, (bytes.len() as u64).max(256), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        let mut p = std::ptr::null_mut();
        // SAFETY: a mapped upload buffer at least `bytes.len()` long.
        unsafe {
            b.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
            b.Unmap(0, None);
        }
        Ok(b)
    }

    /// [`run`] with `bound`'s list, heap view and root SRVs.
    fn run_bound(host: &Host, shader: &HostShader, cases: &[[u32; 4]], typed: Option<Typed>, bound: &Bound) -> Result<Vec<u32>, String> {
        let (root, pso) = host.compute_pipeline(shader)?;
        // (the programs after it run under the first one's root signature and bindings)
        let mut then = Vec::new();
        for next in &bound.then {
            let same = (&next.user_data, &next.root_cbvs, &next.root_srvs, &next.root_uavs, &next.static_samplers)
                == (&shader.user_data, &shader.root_cbvs, &shader.root_srvs, &shader.root_uavs, &shader.static_samplers);
            if !same {
                return Err(format!(
                    "a program after the first with another interface: {:?} {:?} {:?} {:?} against {:?} {:?} {:?} {:?}",
                    next.user_data, next.root_cbvs, next.root_srvs, next.root_uavs, shader.user_data, shader.root_cbvs,
                    shader.root_srvs, shader.root_uavs
                ));
            }
            then.push(host.compute_pipeline_with(&root, &next.dxil)?);
        }
        let device = &host.device;
        let n = cases.len() as u64;
        // SAFETY: D3D12 calls on live objects with valid descriptions; the
        // list's resources outlive its execution (waited for below).
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .map_err(|e| e.to_string())?;
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| e.to_string())?;
            let target = buffer(device, 256, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let zeros = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let back = buffer(device, 4 * n.max(1), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 16,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: 64,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateUnorderedAccessView(&target, None, Some(&uav), cpu);
            for k in 1..16 {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + k * step };
                device.CreateUnorderedAccessView(&target, None, Some(&uav), at);
            }
            let mut kept = Vec::new();
            if let Some((slot, bytes, size)) = &bound.raw {
                let b = uploaded(device, bytes)?;
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: size / 4, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
                    },
                };
                device.CreateShaderResourceView(&b, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + slot * step });
                kept.push(b);
            }
            let strides = buffer(device, 1 << 16, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            strides.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(p.cast::<u8>(), 0, 1 << 16);
            let mut _source = Vec::new();
            if let Some(t) = typed {
                p.cast::<u32>().add(t.slot as usize).write(t.stride);
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + t.slot as usize * step };
                match t.view {
                    TestView::Texture { width, levels } => {
                        let desc = D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                            Width: u64::from(width),
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: levels,
                            Format: t.format,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            ..Default::default()
                        };
                        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                        let mut tex: Option<ID3D12Resource> = None;
                        device
                            .CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut tex)
                            .map_err(|e| e.to_string())?;
                        let tex = tex.ok_or("a texture")?;
                        for mip in 0..levels {
                            let width = (width >> mip).max(1);
                            let pitch = (4 * width).next_multiple_of(256);
                            let up = buffer(device, u64::from(pitch), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
                            let mut q = std::ptr::null_mut();
                            up.Map(0, None, Some(&mut q)).map_err(|e| e.to_string())?;
                            for x in 0..width {
                                q.cast::<f32>().add(x as usize).write(x as f32);
                            }
                            up.Unmap(0, None);
                            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                                Offset: 0,
                                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                    Format: t.format,
                                    Width: width,
                                    Height: 1,
                                    Depth: 1,
                                    RowPitch: pitch,
                                },
                            };
                            let src = D3D12_TEXTURE_COPY_LOCATION {
                                // SAFETY: borrowed pointers the copy never releases.
                                pResource: std::mem::transmute_copy(&up),
                                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
                            };
                            let dst = D3D12_TEXTURE_COPY_LOCATION {
                                // SAFETY: as above.
                                pResource: std::mem::transmute_copy(&tex),
                                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: mip.into() },
                            };
                            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                            _source.push(up);
                        }
                        list.ResourceBarrier(&[transition(
                            &tex,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                        )]);
                        device.CreateShaderResourceView(&tex, None, at);
                        _source.push(tex);
                    }
                    TestView::Store => {
                        let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                            Format: t.format,
                            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_UAV { FirstElement: 8, NumElements: 4, ..Default::default() },
                            },
                        };
                        device.CreateUnorderedAccessView(&target, None, Some(&view), at);
                    }
                    TestView::Read(words) => {
                        let b = buffer(device, 256, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
                        let mut q = std::ptr::null_mut();
                        b.Map(0, None, Some(&mut q)).map_err(|e| e.to_string())?;
                        std::ptr::write_bytes(q.cast::<u8>(), 0, 256);
                        std::ptr::copy_nonoverlapping(words.as_ptr(), q.cast::<u32>(), 2);
                        b.Unmap(0, None);
                        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                            Format: t.format,
                            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: 4, ..Default::default() },
                            },
                        };
                        device.CreateShaderResourceView(&b, Some(&view), at);
                        _source.push(b);
                    }
                }
            }
            strides.Unmap(0, None);
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            // Root views after the user data, by slot then kind, as
            // `Host::root_signature_for` declares them.
            let mut views: Vec<(u8, u8)> = shader
                .root_cbvs
                .iter()
                .map(|&r| (r, 0))
                .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
                .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
                .collect();
            views.sort_unstable();
            views.dedup();
            let zero_va = zeros.GetGPUVirtualAddress();
            let mut scratch = Vec::new();
            for (k, &(slot, kind)) in views.iter().enumerate() {
                let param = 1 + k as u32;
                match kind {
                    // (a table's constant view as a root constant buffer: `rooted_constants`)
                    0 if let Some((_, bytes)) = bound.root_srvs.iter().find(|r| r.0 == slot) => {
                        let b = uploaded(device, bytes)?;
                        list.SetComputeRootConstantBufferView(param, b.GetGPUVirtualAddress());
                        kept.push(b);
                    }
                    0 => list.SetComputeRootConstantBufferView(param, zero_va),
                    1 if slot == super::super::SLOT_STRIDES => {
                        list.SetComputeRootShaderResourceView(param, strides.GetGPUVirtualAddress())
                    }
                    1 if slot == super::super::SLOT_TABLES && !bound.list.is_empty() => {
                        let words: Vec<u8> = bound.list.iter().flat_map(|w| w.to_le_bytes()).collect();
                        let b = uploaded(device, &words)?;
                        list.SetComputeRootShaderResourceView(param, b.GetGPUVirtualAddress());
                        kept.push(b);
                    }
                    1 if let Some((_, bytes)) = bound.root_srvs.iter().find(|r| r.0 == slot) => {
                        let b = uploaded(device, bytes)?;
                        list.SetComputeRootShaderResourceView(param, b.GetGPUVirtualAddress());
                        kept.push(b);
                    }
                    1 => list.SetComputeRootShaderResourceView(param, zero_va),
                    _ => {
                        let b = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                        list.SetComputeRootUnorderedAccessView(param, b.GetGPUVirtualAddress());
                        scratch.push(b);
                    }
                }
            }
            let dwords = shader.user_data_dwords().max(1) as usize;
            for (i, case) in cases.iter().enumerate() {
                let mut ud = vec![0u32; dwords];
                for u in &shader.user_data {
                    ud[u.index as usize] = match (u.root, u.slot) {
                        (RootType::Constants, 0) => case[u.dword as usize],
                        (RootType::Table, 1) | (RootType::ResourceHeap, 2) => 0,
                        (RootType::Other(crate::emit::USER_ZERO), 0) => 0,
                        (RootType::Other(crate::emit::USER_DIRECT_ROWS), 0) if u.dword == 0 => bound.rows,
                        other => return Err(format!("unexpected user data {other:?}")),
                    };
                }
                list.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
                list.Dispatch(1, 1, 1);
                for next in &then {
                    list.ResourceBarrier(&[uav_barrier(&target)]);
                    list.SetPipelineState(next);
                    list.Dispatch(1, 1, 1);
                }
                if !then.is_empty() {
                    list.SetPipelineState(&pso);
                }
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                list.CopyBufferRegion(&back, 4 * i as u64, &target, 0, 4);
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
            }
            list.Close().map_err(|e| e.to_string())?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(|e| e.to_string())?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            queue.Signal(&fence, 1).map_err(|e| e.to_string())?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if let Err(e) = device.GetDeviceRemovedReason() {
                    return Err(format!("device removed: {e}"));
                }
                if start.elapsed().as_secs() > 60 {
                    return Err("the dispatches did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            let out = std::slice::from_raw_parts(p.cast::<u32>(), cases.len()).to_vec();
            back.Unmap(0, None);
            Ok(out)
        }
    }

    /// [`run`] on the hardware adapter and WARP (those there are), checking
    /// each result with `check(backend, case, result)`.
    fn run_cases(shader: &HostShader, cases: &[[u32; 4]], check: impl FnMut(&str, [u32; 4], u32)) {
        run_cases_with(shader, cases, None, check);
    }

    /// [`run_cases`] with a typed view in the heap ([`Typed`]).
    fn run_cases_with(
        shader: &HostShader,
        cases: &[[u32; 4]],
        typed: Option<Typed>,
        mut check: impl FnMut(&str, [u32; 4], u32),
    ) {
        let _one = super::super::host::GPU_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let host = match device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            let got = run(&host, shader, cases, typed).unwrap_or_else(|e| panic!("{label}: {e}"));
            for (case, got) in cases.iter().zip(got) {
                check(label, *case, got);
            }
            ran += 1;
        }
        assert!(ran > 0, "no SM 6.6 device");
    }

    /// Codes of the normalized formats sampled below: every code of up to
    /// 10 bits; for 16 bits a stride, the RX 6700 XT's division misses
    /// (257, 261, ...) and the ends.
    fn normalized_codes(bits: u32) -> Vec<u32> {
        if bits <= 10 {
            return (0..1 << bits).collect();
        }
        let edges = [1, 2, 3, 255, 256, 257, 261, 265, 269, 511, 512, 1000, 0x7FFF, 0x8000, 0x8001, 0xFFFE, 0xFFFF];
        (0..=0xFFFF).step_by(257).chain(edges).collect()
    }

    /// A normalized format's ends load as exactly 1.0 and -1.0, the signed
    /// formats' two lowest codes both -1.0.
    #[test]
    fn normalized_buffer_formats_load_their_ends_exactly() {
        // tbuffer_load_format_x; (format, dword stored, value loaded).
        let cases: &[(u8, u32, f32)] = &[
            (1, 0xFF, 1.0),   // 8_UNORM
            (7, 0xFFFF, 1.0), // 16_UNORM
            (2, 0x7F, 1.0),   // 8_SNORM: the top, the one above the lowest, the lowest
            (2, 0x81, -1.0),
            (2, 0x80, -1.0),
            (8, 0x7FFF, 1.0), // 16_SNORM
            (8, 0x8001, -1.0),
            (8, 0x8000, -1.0),
        ];
        for &(format, stored, want) in cases {
            let shader = tbuffer_load_of_v1(0, format);
            run_cases(&shader, &[[stored, 0, 0, 0]], |backend, _, got| {
                assert_eq!(got, want.to_bits(), "{backend}: format {format} of {stored:#x} = {got:#010x}, want {want}");
            });
        }
    }

    /// Every normalized code loads as the float nearest its exact quotient,
    /// as the console's buffer unit converts it, not as the host divides:
    /// unsigned and signed, 8, 10 (the x channel of 2_10_10_10) and 16
    /// bits, the signed formats' two lowest codes -1.0.
    #[test]
    fn normalized_buffer_formats_load_correctly_rounded_quotients() {
        // (format, bits, signed): 8_UNORM, 16_UNORM, 8_SNORM, 16_SNORM,
        // 2_10_10_10_UNORM and _SNORM.
        for (format, bits, signed) in [(1u8, 8u32, false), (7, 16, false), (2, 8, true), (8, 16, true), (50, 10, false), (51, 10, true)] {
            let shader = tbuffer_load_of_v1(0, format);
            let cases: Vec<[u32; 4]> = normalized_codes(bits).iter().map(|&a| [a, 0, 0, 0]).collect();
            run_cases(&shader, &cases, |backend, [a, ..], got| {
                // The magnitude's nearest quotient, its sign; the ends 1.0
                // and -1.0 (and the lowest code -1.0 too).
                let (m, d, negative) = if signed {
                    let top = (1i32 << (bits - 1)) - 1;
                    let s = (((a << (32 - bits)) as i32) >> (32 - bits)).max(-top);
                    (s.unsigned_abs(), top as u32, s < 0)
                } else {
                    (a, (1u32 << bits) - 1, false)
                };
                let q = if m == d { 1.0f32.to_bits() } else { super::nearest(m, d) };
                let want = if negative { q | 0x8000_0000 } else { q };
                let sign = if signed { "signed" } else { "unsigned" };
                assert_eq!(got, want, "{backend}: {bits}-bit {sign} normalized {a:#x} loads as {got:#010x}, want {want:#010x}");
            });
        }
    }

    /// [`lower::TEST_NORM_FUSED`] while it lives.
    struct NormFused;
    impl NormFused {
        fn set(on: bool) -> Self {
            lower::TEST_NORM_FUSED.set(Some(on));
            Self
        }
    }
    impl Drop for NormFused {
        fn drop(&mut self) {
            lower::TEST_NORM_FUSED.set(None);
        }
    }

    /// EVERY code of every width a normalized buffer format has (2, 8, 10, 11 and 16 bits, unsigned
    /// and signed, both lowest signed codes -1.0, code 0 as +0) loads as the nearest float, by the
    /// float way and by the integer way, as the host's own compiler makes them.
    #[test]
    fn every_normalized_code_loads_as_the_nearest_float() {
        // The first format of each (width of its first channel, signed).
        let mut formats: Vec<(u8, u32, bool)> = Vec::new();
        for format in 1..=128u8 {
            let Some((bits, signed)) = lower::normalized_format(format) else { continue };
            if !formats.iter().any(|&(_, b, s)| (b, s) == (bits[0], signed)) {
                formats.push((format, bits[0], signed));
            }
        }
        let mut widths: Vec<(u32, bool)> = formats.iter().map(|&(_, b, s)| (b, s)).collect();
        widths.sort_unstable();
        let all = [2, 8, 10, 11, 16].iter().flat_map(|&b| [(b, false), (b, true)]).collect::<Vec<_>>();
        assert_eq!(widths, all, "the widths of the normalized formats' first channels");
        for on in [true, false] {
            let _way = NormFused::set(on);
            for &(format, bits, signed) in &formats {
                let shader = tbuffer_load_of_v1(0, format);
                // The other channels' bits must not matter: all set in every other code.
                let codes: Vec<u32> = (0..1u32 << bits).collect();
                for part in codes.chunks(4096) {
                    let cases: Vec<[u32; 4]> =
                        part.iter().map(|&a| [if a & 1 == 1 { a | (!0u32).checked_shl(bits).unwrap_or(0) } else { a }, 0, 0, 0]).collect();
                    let mut seen = 0;
                    run_cases(&shader, &cases, |backend, [stored, ..], got| {
                        seen += 1;
                        let a = stored & ((1u64 << bits) - 1) as u32;
                        let (m, d, negative) = if signed {
                            let top = (1i32 << (bits - 1)) - 1;
                            let s = (((a << (32 - bits)) as i32) >> (32 - bits)).max(-top);
                            (s.unsigned_abs(), top as u32, s < 0)
                        } else {
                            (a, (1u32 << bits) - 1, false)
                        };
                        let q = if m == d { 1.0f32.to_bits() } else { super::nearest(m, d) };
                        let want = if negative { q | 0x8000_0000 } else { q };
                        assert_eq!(
                            got, want,
                            "{backend}, float way {on}: {bits}-bit, signed {signed}, format {format}: {a:#x} loads as {got:#010x}, want {want:#010x}"
                        );
                    });
                    assert!(seen >= cases.len());
                }
                eprintln!("float way {on}: format {format}, {bits} bits, signed {signed}: {} codes", codes.len());
            }
        }
    }

    /// `normalized_codes_truncate_back_to_themselves` by the integer way (the float way is on).
    #[test]
    fn normalized_codes_truncate_back_by_the_integer_way() {
        let _way = NormFused::set(false);
        normalized_codes_truncate_back_to_themselves();
    }

    /// A title truncates `x * (2^n - 1)` back to the code it stored (a
    /// material index read from a vertex colour's alpha, as
    /// `v_mul_legacy_f32` by 255.0 then `v_cvt_u32_f32`): every code comes
    /// back as itself, which a quotient one ulp low breaks.
    #[test]
    fn normalized_codes_truncate_back_to_themselves() {
        for (format, bits) in [(1u8, 8u32), (7, 16)] {
            let scale = (((1u32 << bits) - 1) as f32).to_bits();
            let mut body = buffer_store_dword(1, 8, 0).to_vec();
            body.extend(mtbuf(0, 0, 8, format));
            // v_mul_legacy_f32 v0, literal, v0; v_cvt_u32_f32 v0, v0.
            body.extend([0x07 << 25 | 0xFF, scale]);
            body.push(vop1(0x07, 0, vgpr(0)));
            let shader = build_valu_cs(&body);
            let cases: Vec<[u32; 4]> = normalized_codes(bits).iter().map(|&a| [a, 0, 0, 0]).collect();
            run_cases(&shader, &cases, |backend, [a, ..], got| {
                assert_eq!(got, a, "{backend}: {bits}-bit code {a} comes back as {got}");
            });
        }
    }

    /// d16 data through a typed view the program picks from the view heap,
    /// as the face network keeps its tensors (`R16G16B16A16_UINT`): stored
    /// (`buffer_store_format_d16_xyzw` at element 0 of the unordered view at
    /// slot 1, then the memory read back raw) and loaded
    /// (`buffer_load_format_d16_xyzw` of the view at slot 2), each channel's
    /// 16 bits through a view of an integer format, unsigned or signed, as
    /// they are; through a float view (`R16G16B16A16_FLOAT`) halves, as
    /// before.
    #[test]
    fn d16_data_of_integer_views_picked_from_the_heap_keeps_its_bits() {
        use super::super::{VIEW_INTEGER, VIEW_SIGNED};
        // s7 = 0, the heap address's high half; v_mov_b32 v5, 0: element 0;
        // s[12:15] the descriptor at byte s3 of the view heap.
        let program = |access: [u32; 2], out: [u32; 2]| {
            let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 128)];
            body.extend(s_load_dwordx4_at(12, 6, 3));
            body.extend(access);
            body.extend(out);
            build_cs(&body, true)
        };
        // buffer_store_format_d16_xyzw v[1:2], v5, s[12:15] idxen, then
        // buffer_load_dword v0, off, s[8:11] offset:64 / 68.
        let store = mubuf(0x87, 1, 5, 12, true, 0);
        let stores = [mubuf(0x0C, 0, 0, 8, false, 64), mubuf(0x0C, 0, 0, 8, false, 68)];
        // buffer_load_format_d16_xyzw v[6:7], v5, s[12:15] idxen, then
        // v_mov_b32 v0, v6 / v7 (and once more, for two words).
        let load = mubuf(0x83, 6, 5, 12, true, 0);
        let loads = [6, 7].map(|r| [vop1(0x001, 0, vgpr(r)), vop1(0x001, 0, vgpr(r))]);
        // (format, the table's dword, two dwords of data)
        let views = [
            (DXGI_FORMAT_R16G16B16A16_UINT, 8 | VIEW_INTEGER, [0xBEEF_1234u32, 0x8001_7FFF]),
            (DXGI_FORMAT_R16G16B16A16_SINT, 8 | VIEW_INTEGER | VIEW_SIGNED, [0xBEEF_1234, 0x8001_7FFF]),
            (DXGI_FORMAT_R16G16B16A16_FLOAT, 8, [0x4000_3C00, 0x3555_C200]),
        ];
        let mut wrong = Vec::new();
        for (format, stride, data) in views {
            for k in 0..2 {
                for (what, slot, access, out, view) in [
                    ("stored", 1u32, store, stores[k], TestView::Store),
                    ("loaded", 2, load, loads[k], TestView::Read(data)),
                ] {
                    let typed = Typed { slot, format, stride, view };
                    let case = [data[0], data[1], 0, 32 * slot];
                    run_cases_with(&program(access, out), &[case], Some(typed), |backend, _, got| {
                        let want = data[k];
                        if got != want {
                            wrong.push(format!(
                                "{backend}: {format:?} ({stride:#x}), dword {k} {what}: {got:#010x}, want {want:#010x}"
                            ));
                        }
                    });
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// In a program `by_hash::ROUNDED_POINT_SAMPLES` names (the test stands in for one with
    /// an override), a point sample through an immediate sampler whose truncation bit is clear
    /// reads the texel a 1/256 grid of a texel rounds to (ties to even, then truncated): at
    /// u = n * (1 / w), the corners the title's shadow min/max mips read (the host read n - 1
    /// there for most n on NVIDIA), and below each edge by 1/1024 and 1/560 of a texel (texel
    /// n) and by 1/480 and 1/256 (texel n - 1). Any truncating host, WARP too, reads n - 1 at
    /// the first two without the move, and a step outside 1/560 to 1/480 misses one pair. Each
    /// at the level the host reads: named (`image_sample_l`) or 0 (`image_sample_lz`), with the
    /// sampler's bias, within the sampler's levels, and within a view of fewer levels.
    #[test]
    fn point_samples_on_a_texel_edge_read_the_texel_after_it() {
        use super::super::by_hash::{Lowering, set_test_lowering};

        struct Restore(Option<Lowering>);
        impl Drop for Restore {
            fn drop(&mut self) {
                set_test_lowering(self.0);
            }
        }
        let listed = Lowering { rounded_points: true, ..Lowering::default() };
        let _restore = Restore(set_test_lowering(Some(listed)));
        // A 1D row in a 2D texture. Its mips have widths 80, 40 and 20.
        let typed = Typed {
            slot: 1,
            format: DXGI_FORMAT_R32_FLOAT,
            stride: 0,
            view: TestView::Texture { width: 80, levels: 3 },
        };
        let mut wrong = Vec::new();
        // (`_lz`, named LOD, bias in 1/256 units, minimum mip, maximum mip, expected mip).
        for (lz, lod, bias, min_mip, max_mip, mip) in [
            (false, 0.0f32, 0, 0, 2, 0),
            (false, 2.0, 0, 0, 2, 2),
            (false, 0.5, 0, 0, 2, 1),
            (false, 0.0, 512, 0, 2, 2),
            (false, 0.0, 0, 2, 2, 2),
            (false, 2.0, 0, 0, 1, 1),
            (false, 8.0, 0, 0, 12, 2),
            (true, 0.0, 0, 0, 2, 0),
            (true, 0.0, 512, 0, 2, 2),
            (true, 0.0, 0, 2, 2, 2),
        ] {
            // Load the image from the heap, then sample at (v1, v2), level v3 unless `_lz`,
            // through an immediate clamp sampler with point filters.
            let mut body = vec![s_mov_b32(7, 0x80)];
            body.extend([0x3D << 26 | 0x03 << 18 | 12 << 6 | 6 >> 1, 3 << 25]);
            let words = [(20, 0x92), (21, min_mip << 8 | max_mip << 20), (22, 1 << 26 | bias)];
            for (reg, word) in words {
                body.extend([s_mov_b32(reg, 0xFF), word]);
            }
            body.push(s_mov_b32(23, 0x80));
            let op: u32 = if lz { 0x27 } else { 0x24 };
            body.extend([0x3C << 26 | op << 18 | 0x108, 1 | 3 << 16 | 5 << 21]);
            let shader = build_cs_full(&body, true, [1, 1, 1], false, true, None, |_| {});

            let width = (80 >> mip) as u32;
            let w = width as f32;
            let case = |u: f32| [u.to_bits(), 0.5f32.to_bits(), lod.to_bits(), 32];
            let below = [1024.0, 560.0, 480.0, 256.0];
            let cases: Vec<_> = (0..width)
                .map(|n| case(n as f32 * (1.0 / w)))
                .chain((1..width).flat_map(|n| below.map(|d| case((n as f32 - 1.0 / d) / w))))
                .collect();
            let name = if lz { "_lz" } else { "_l" };
            run_cases_with(&shader, &cases, Some(typed), |backend, [u, ..], got| {
                let u = f32::from_bits(u);
                let scaled = f64::from(u) * f64::from(width);
                let texel = ((scaled * 256.0).round_ties_even() / 256.0).floor() as f32;
                if got != texel.to_bits() {
                    let got = f32::from_bits(got);
                    wrong.push(format!(
                        "{backend}: image_sample{name} lod={lod} bias={bias}/256 \
                         range={min_mip}..{max_mip} mip={mip} u={u}: read {got}, expected {texel}"
                    ));
                }
            });
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn gather4_l_honors_border_address_mode_and_clamps_mip() {
        let typed = Typed {
            slot: 1,
            format: DXGI_FORMAT_R32_FLOAT,
            stride: 0,
            view: TestView::Texture { width: 8, levels: 2 },
        };
        // (address_xy_bits, border_type, dmask, lod, u, expected_v0_x)
        let cases_spec = [
            // BORDER transparent black (0.0) out-of-bounds left & right
            (0x36u32, 0u32, 0x1u32, 0.0f32, -0.25f32, 0.0f32),
            (0x36, 0, 0x1, 0.0, 1.25, 0.0),
            // BORDER opaque white (1.0) out-of-bounds
            (0x36, 2, 0x1, 0.0, 1.25, 1.0),
            // BORDER opaque black: R=0.0, A(ch=3, dmask=0x8)=1.0
            (0x36, 1, 0x1, 0.0, 1.25, 0.0),
            (0x36, 1, 0x8, 0.0, 1.25, 1.0),
            // CLAMP inversion: out-of-bounds right clamps to texel 7 (mip 0) or 3 (mip 1, lod=20.0 clamped)
            (0x12, 0, 0x1, 0.0, 1.25, 7.0),
            (0x12, 0, 0x1, 20.0, 1.25, 3.0),
        ];
        for (addr, border, dmask, lod, u, expected) in cases_spec {
            let mut body = vec![s_mov_b32(7, 0x80)];
            body.extend([0x3D << 26 | 0x03 << 18 | 12 << 6 | 6 >> 1, 3 << 25]);
            let words = [
                (20, addr),
                (21, 12u32 << 20), // min_lod=0, max_lod=12
                (22, 1 << 26),     // mip point filter
                (23, border << 30),
            ];
            for (reg, word) in words {
                body.extend([s_mov_b32(reg, 0xFF), word]);
            }
            // image_gather4_l v[4..7], v1, s[12:19], s[20:23] dmask:<dmask>
            // v4 receives (u0,v1); run_cases_with returns v0, so move v4 -> v0 after s_waitcnt.
            body.extend([
                0x3C << 26 | 0x44 << 18 | (dmask << 8) | 0x8,
                1 | (4 << 8) | (3 << 16) | (5 << 21),
                0xBF8C_0F70, // s_waitcnt vmcnt(0)
                0x7E00_0304, // v_mov_b32 v0, v4
            ]);
            let shader = build_cs_full(&body, true, [1, 1, 1], false, true, None, |_| {});
            let cases = [[u.to_bits(), 0.5f32.to_bits(), lod.to_bits(), 32]];
            run_cases_with(&shader, &cases, Some(typed), |backend, _, got| {
                assert_eq!(
                    got,
                    expected.to_bits(),
                    "{backend}: addr={addr:#x} border={border} dmask={dmask:#x} lod={lod} u={u}: got {}, expected {expected}",
                    f32::from_bits(got)
                );
            });
        }
    }

    mod host_float_tests {
        use super::*;

        struct ResetFloatBits(Option<u32>);
        impl Drop for ResetFloatBits {
            fn drop(&mut self) {
                crate::emit::lower::set_test_host_float_bits(self.0);
            }
        }

        fn with_float_bits<R>(bits: u32, f: impl FnOnce() -> R) -> R {
            let prev = crate::emit::lower::set_test_host_float_bits(Some(bits));
            let _guard = ResetFloatBits(prev);
            f()
        }

        const fn vop2(op: u32, vdst: u8, vsrc1: u8, src0: u16) -> u32 {
            (op << 25) | ((vdst as u32) << 17) | ((vsrc1 as u32) << 9) | (src0 as u32 & 0x1FF)
        }

        const fn v_mov_lit(vdst: u8, lit: u32) -> [u32; 2] {
            [vop1(0x01, vdst, 0xFF), lit]
        }

        const fn vop3_med3(vdst: u8, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
            [
                (0x35 << 26) | (0x157 << 16) | (vdst as u32),
                ((src2 as u32) << 18) | ((src1 as u32) << 9) | (src0 as u32),
            ]
        }

        fn eval_shader(bits: u32, body: &[u32], cases: &[[u32; 4]]) -> Vec<(&'static str, Vec<u32>)> {
            let shader = with_float_bits(bits, || build_valu_cs(body));
            let mut by_backend: Vec<(&'static str, Vec<u32>)> = Vec::new();
            run_cases(&shader, cases, |label, _, got| {
                let static_label: &'static str = match label {
                    "hardware" => "hardware",
                    "warp" => "warp",
                    other => panic!("unexpected backend {other}"),
                };
                if let Some((_, vec)) = by_backend.iter_mut().find(|(l, _)| *l == static_label) {
                    vec.push(got);
                } else {
                    let mut vec = Vec::with_capacity(cases.len());
                    vec.push(got);
                    by_backend.push((static_label, vec));
                }
            });
            by_backend
        }

        const EDGE_F32: [u32; 13] = [
            0x0000_0000, // +0.0
            0x8000_0000, // -0.0
            0x3F80_0000, // 1.0
            0xBF80_0000, // -1.0
            0x3F00_0000, // 0.5
            0x4000_0000, // 2.0
            f32::MIN_POSITIVE.to_bits(),
            0x0000_0001, // +subnormal
            0x8000_0001, // -subnormal
            f32::INFINITY.to_bits(),
            f32::NEG_INFINITY.to_bits(),
            0x7FC0_0000, // +qNaN
            0xFFC0_0001, // -qNaN
        ];

        fn bits_match_nan_aware(got: u32, want: u32) -> bool {
            if f32::from_bits(got).is_nan() && f32::from_bits(want).is_nan() {
                true
            } else {
                got == want
            }
        }

        #[test]
        fn bitmask_isolates_each_fast_path_in_emitted_dxil() {
            // 1. FMax/FMin: only bit 0 changes emitted DXIL.
            let max_body = [vop2(0x10, 0, 2, vgpr(1))];
            let dxil_0 = with_float_bits(0, || build_valu_cs(&max_body).dxil);
            let dxil_1 = with_float_bits(1, || build_valu_cs(&max_body).dxil);
            let dxil_2 = with_float_bits(2, || build_valu_cs(&max_body).dxil);
            let dxil_4 = with_float_bits(4, || build_valu_cs(&max_body).dxil);
            assert_ne!(dxil_0, dxil_1, "bit 0 must affect v_max_f32 lowering");
            assert_eq!(dxil_0, dxil_2, "bit 1 must not affect v_max_f32 lowering");
            assert_eq!(dxil_0, dxil_4, "bit 2 must not affect v_max_f32 lowering");

            // 2. legacy_mul (dynamic): bit 1 only optimizes constant factors; two dynamic operands stay unchanged.
            let mul_body = [vop2(0x07, 0, 2, vgpr(1))];
            let m0 = with_float_bits(0, || build_valu_cs(&mul_body).dxil);
            let m1 = with_float_bits(1, || build_valu_cs(&mul_body).dxil);
            let m2 = with_float_bits(2, || build_valu_cs(&mul_body).dxil);
            let m4 = with_float_bits(4, || build_valu_cs(&mul_body).dxil);
            assert_eq!(m0, m1, "bit 0 must not affect v_mul_legacy_f32 lowering");
            assert_eq!(m0, m2, "bit 1 must leave dynamic v_mul_legacy_f32 unchanged");
            assert_eq!(m0, m4, "bit 2 must not affect v_mul_legacy_f32 lowering");

            // 3. legacy_mul with inline normal constant vs subnormal literal:
            // normal constant skips its own zero check; subnormal literal must NOT.
            let sub_const_body = [vop2(0x07, 0, 1, 0xFF), 0x0000_0001];
            let norm_const_body = [vop2(0x07, 0, 1, 244)]; // 2.0 inline float
            let sub_dxil = with_float_bits(2, || build_valu_cs(&sub_const_body).dxil);
            let norm_base = with_float_bits(0, || build_valu_cs(&norm_const_body).dxil);
            let norm_dxil = with_float_bits(2, || build_valu_cs(&norm_const_body).dxil);
            assert_ne!(sub_dxil, norm_dxil, "subnormal constant must not use normal-constant shortcut");
            assert!(norm_dxil.len() <= norm_base.len(), "bit 1 constant shortcut must not bloat DXIL");

            // 4. med3 with two non-NaN inline constants in all 3 permutations: only bit 2 changes emitted DXIL.
            for perm in [
                [vgpr(1), 128u16, 242u16], // (v, 0.0, 1.0)
                [128u16, vgpr(1), 242u16], // (0.0, v, 1.0)
                [128u16, 242u16, vgpr(1)], // (0.0, 1.0, v)
            ] {
                let med_body = vop3_med3(0, perm[0], perm[1], perm[2]);
                let d0 = with_float_bits(0, || build_valu_cs(&med_body).dxil);
                let d1 = with_float_bits(1, || build_valu_cs(&med_body).dxil);
                let d2 = with_float_bits(2, || build_valu_cs(&med_body).dxil);
                let d4 = with_float_bits(4, || build_valu_cs(&med_body).dxil);
                assert_eq!(d0, d1, "bit 0 must not affect med3 lowering");
                assert_eq!(d0, d2, "bit 1 must not affect med3 lowering");
                assert_ne!(d0, d4, "bit 2 must affect two-constant med3 lowering");
            }

            // 5. med3 with a NaN constant or 3 dynamic operands stays byte-identical under bit 2.
            let mut nan_med = v_mov_lit(2, 0x7FC0_0000).to_vec();
            nan_med.extend_from_slice(&v_mov_lit(3, 1.0f32.to_bits()));
            nan_med.extend_from_slice(&vop3_med3(0, vgpr(1), vgpr(2), vgpr(3)));
            assert_eq!(
                with_float_bits(0, || build_valu_cs(&nan_med).dxil),
                with_float_bits(4, || build_valu_cs(&nan_med).dxil),
                "NaN constant in med3 must fall back to baseline lowering"
            );
            let dyn_med = vop3_med3(0, vgpr(1), vgpr(2), vgpr(3));
            assert_eq!(
                with_float_bits(0, || build_valu_cs(&dyn_med).dxil),
                with_float_bits(4, || build_valu_cs(&dyn_med).dxil),
                "dynamic med3 must fall back to baseline lowering"
            );
        }

        #[test]
        fn fmax_fmin_bit0_matches_baseline_across_edge_cases() {
            let mut cases = Vec::new();
            for &a in &EDGE_F32 {
                for &b in &EDGE_F32 {
                    cases.push([a, b, 0, 0]);
                }
            }
            for (op, name) in [(0x10u32, "v_max_f32"), (0x0F, "v_min_f32")] {
                let body = [vop2(op, 0, 2, vgpr(1))];
                let base = eval_shader(0, &body, &cases);
                let fast = eval_shader(1, &body, &cases);
                for ((label_b, b_res), (label_f, f_res)) in base.iter().zip(fast.iter()) {
                    assert_eq!(label_b, label_f);
                    for (idx, (&[a, b, ..], (&g0, &g1))) in cases.iter().zip(b_res.iter().zip(f_res.iter())).enumerate() {
                        let both_zero = (a & 0x7FFF_FFFF) == 0 && (b & 0x7FFF_FFFF) == 0;
                        if both_zero && *label_f == "warp" {
                            // DXIL FMax/FMin leaves +0 vs -0 sign unspecified when both inputs are zero;
                            // verify both results are zero.
                            assert_eq!(g1 & 0x7FFF_FFFF, 0, "warp {name} case {idx} ({a:#010x}, {b:#010x}): got {g1:#010x}");
                        } else {
                            assert!(
                                bits_match_nan_aware(g1, g0),
                                "{label_f} {name} mismatch at ({a:#010x}, {b:#010x}): fast={g1:#010x}, base={g0:#010x}"
                            );
                        }
                    }
                }
            }
        }

        #[test]
        fn legacy_mul_bit1_matches_baseline_across_edge_cases_and_constants() {
            let mut pair_cases = Vec::new();
            for &a in &EDGE_F32 {
                for &b in &EDGE_F32 {
                    pair_cases.push([a, b, 0, 0]);
                }
            }
            let dyn_body = [vop2(0x07, 0, 2, vgpr(1))];
            let base = eval_shader(0, &dyn_body, &pair_cases);
            let fast = eval_shader(2, &dyn_body, &pair_cases);
            for ((label_b, b_res), (label_f, f_res)) in base.iter().zip(fast.iter()) {
                assert_eq!(label_b, label_f);
                for (&[a, b, ..], (&g0, &g1)) in pair_cases.iter().zip(b_res.iter().zip(f_res.iter())) {
                    assert!(
                        bits_match_nan_aware(g1, g0),
                        "{label_f} dynamic legacy_mul ({a:#010x}, {b:#010x}): fast={g1:#010x}, base={g0:#010x}"
                    );
                }
            }

            let single_cases: Vec<[u32; 4]> = EDGE_F32.iter().map(|&a| [a, 0, 0, 0]).collect();
            for (cname, cbits) in [
                ("normal +2.0", 2.0f32.to_bits()),
                ("normal -0.5", (-0.5f32).to_bits()),
                ("subnormal", 0x0000_0001),
                ("zero", 0.0f32.to_bits()),
                ("inf", f32::INFINITY.to_bits()),
                ("qNaN", 0x7FC0_0000),
            ] {
                let body = [vop2(0x07, 0, 1, 0xFF), cbits];
                let base_c = eval_shader(0, &body, &single_cases);
                let fast_c = eval_shader(2, &body, &single_cases);
                for ((_, b_res), (label_f, f_res)) in base_c.iter().zip(fast_c.iter()) {
                    for (&[a, ..], (&g0, &g1)) in single_cases.iter().zip(b_res.iter().zip(f_res.iter())) {
                        assert!(
                            bits_match_nan_aware(g1, g0),
                            "{label_f} const({cname}) legacy_mul ({a:#010x}): fast={g1:#010x}, base={g0:#010x}"
                        );
                    }
                }
            }
        }

        #[test]
        fn med3_bit2_matches_baseline_for_all_permutations_and_edge_cases() {
            let single_cases: Vec<[u32; 4]> = EDGE_F32.iter().map(|&a| [a, 0, 0, 0]).collect();
            let configs: [(&str, u32, u32, [u32; 2]); 5] = [
                ("perm0 (v, 0, 1)", 0.0f32.to_bits(), 1.0f32.to_bits(), vop3_med3(0, vgpr(1), 128, 242)),
                ("perm1 (0, v, 1)", 0.0f32.to_bits(), 1.0f32.to_bits(), vop3_med3(0, 128, vgpr(1), 242)),
                ("perm2 (0, 1, v)", 0.0f32.to_bits(), 1.0f32.to_bits(), vop3_med3(0, 128, 242, vgpr(1))),
                ("reversed (v, 1, -1)", 1.0f32.to_bits(), (-1.0f32).to_bits(), vop3_med3(0, vgpr(1), 242, 243)),
                ("signed zeros (v, -0, +0)", 0x8000_0000, 0x0000_0000, vop3_med3(0, vgpr(1), 240, 128)),
            ];
            for (label, c1, c2, body) in configs {
                // For the signed-zeros check use v_mov_lit(-0.0) + inline +0.0 (`128`);
                // for the first four inline-constant configs, emit `vop3_med3` directly.
                let body_vec: Vec<u32> = if c1 == 0x8000_0000 {
                    let mut v = v_mov_lit(2, 0x8000_0000).to_vec();
                    v.extend_from_slice(&vop3_med3(0, vgpr(1), vgpr(2), 128));
                    v
                } else {
                    body.to_vec()
                };
                let base = eval_shader(0, &body_vec, &single_cases);
                let fast = eval_shader(4, &body_vec, &single_cases);
                let lo_bits = if f32::from_bits(c1).total_cmp(&f32::from_bits(c2)).is_le() { c1 } else { c2 };
                for ((_, b_res), (backend, f_res)) in base.iter().zip(fast.iter()) {
                    for (&[a, ..], (&g0, &g1)) in single_cases.iter().zip(b_res.iter().zip(f_res.iter())) {
                        if f32::from_bits(a).is_nan() {
                            if (lo_bits & 0x7FFF_FFFF) == 0 && (c2 & 0x7FFF_FFFF) == 0 && *backend == "warp" {
                                assert_eq!(g1 & 0x7FFF_FFFF, 0, "warp med3 {label} NaN input {a:#010x}: got {g1:#010x}");
                            } else {
                                // For med3(NaN, lo, hi), clamp yields lo (the non-NaN minimum), matching RDNA2.
                                assert_eq!(
                                    g1, lo_bits,
                                    "{backend} med3 {label} NaN input {a:#010x}: expected lo={lo_bits:#010x}, got {g1:#010x}"
                                );
                            }
                        } else if (g0 & 0x7FFF_FFFF) == 0
                            && (g1 & 0x7FFF_FFFF) == 0
                            && (*backend == "warp" || ((c1 & 0x7FFF_FFFF) == 0 && (c2 & 0x7FFF_FFFF) == 0))
                        {
                            // WARP's DXIL FMax/FMin and raw hardware FMin(FMax)/FMax(FMin) on (-0.0, +0.0)
                            // may differ in zero sign.
                        } else {
                            assert_eq!(
                                g1, g0,
                                "{backend} med3 {label} input {a:#010x}: fast={g1:#010x}, base={g0:#010x}"
                            );
                        }
                    }
                }
            }
        }

        #[test]
        fn all_bitmask_combinations_match_baseline_on_combined_shader() {
            // Exercises v_max_f32, v_min_f32, v_mul_legacy_f32, and med3(x, -1.0, 1.0) together.
            let body = [
                vop2(0x10, 5, 2, vgpr(1)), // v5 = max(v1, v2)
                vop2(0x0F, 6, 2, vgpr(1)), // v6 = min(v1, v2)
                vop2(0x07, 7, 6, vgpr(5)), // v7 = legacy_mul(v5, v6)
                vop3_med3(0, vgpr(7), 243, 242)[0], // v0 = med3(v7, -1.0, 1.0)
                vop3_med3(0, vgpr(7), 243, 242)[1],
            ];

            let mut cases = Vec::new();
            for &a in &EDGE_F32 {
                for &b in &EDGE_F32 {
                    cases.push([a, b, 0, 0]);
                }
            }
            let base = eval_shader(0, &body, &cases);
            for mask in 1..=7u32 {
                let fast = eval_shader(mask, &body, &cases);
                for ((_, b_res), (backend, f_res)) in base.iter().zip(fast.iter()) {
                    for (&[a, b, ..], (&g0, &g1)) in cases.iter().zip(b_res.iter().zip(f_res.iter())) {
                        // When bit 2 is set and v7 is NaN, clamp produces -1.0 while baseline returns min = -1.0 too;
                        // if WARP leaves +/-0 sign unspecified under bit 0, check magnitude for all-zero pairs.
                        let both_zero = (a & 0x7FFF_FFFF) == 0 && (b & 0x7FFF_FFFF) == 0;
                        if both_zero && *backend == "warp" && (mask & 1 != 0) {
                            assert_eq!(g1 & 0x7FFF_FFFF, 0);
                        } else if f32::from_bits(g0).is_nan() && (mask & 4 != 0) {
                            assert_eq!(g1, (-1.0f32).to_bits());
                        } else {
                            assert!(
                                bits_match_nan_aware(g1, g0),
                                "{backend} combined mask={mask} ({a:#010x}, {b:#010x}): fast={g1:#010x}, base={g0:#010x}"
                            );
                        }
                    }
                }
            }
        }

        #[test]
        fn wave32_non_nvidia_keeps_host_float_disabled_while_nvidia_enables_it() {
            assert_eq!(crate::emit::lower::resolve_host_float_bits(0b111, false), 0);
            assert_eq!(crate::emit::lower::resolve_host_float_bits(0b111, true), 0b111);
            assert_eq!(crate::emit::lower::resolve_host_float_bits(0b101, true), 0b101);

            let max_body = [vop2(0x10, 0, 2, vgpr(1))];
            let prev_wave = crate::emit::lower::TEST_HOST_WAVE32.replace(Some(true));
            let base_w32 = with_float_bits(0, || build_valu_cs(&max_body).dxil);
            let non_nv_w32 = with_float_bits(
                crate::emit::lower::resolve_host_float_bits(0b111, false),
                || build_valu_cs(&max_body).dxil,
            );
            let nv_w32 = with_float_bits(
                crate::emit::lower::resolve_host_float_bits(0b111, true),
                || build_valu_cs(&max_body).dxil,
            );
            crate::emit::lower::TEST_HOST_WAVE32.set(prev_wave);

            assert_eq!(base_w32, non_nv_w32, "wave32 non-NVIDIA must match baseline DXIL");
            assert_ne!(base_w32, nv_w32, "wave32 NVIDIA with LARP_HOST_FLOAT must emit optimized DXIL");
        }
    }

    const VCC_LO: u32 = 106;
    const EXEC_LO: u32 = 126;
    /// VOPC `v_cmp_eq_u32 vcc_lo, k, v0` (`k` an inline constant 0..=64; v0: the thread's id).
    const fn v_cmp_eq_v0(k: u32) -> u32 {
        0x7C00_0000 | 0xC2 << 17 | (128 + k)
    }
    /// SOP1 `s_and_saveexec_b32 s<sdst>, vcc_lo`.
    const fn s_and_saveexec_vcc(sdst: u32) -> u32 {
        0xBE80_0000 | sdst << 16 | 0x3C << 8 | VCC_LO
    }
    /// SOP2 `s_or_b32 exec_lo, exec_lo, s<s>`.
    const fn s_or_exec(s: u32) -> u32 {
        0x8000_0000 | 0x10 << 23 | EXEC_LO << 16 | s << 8 | EXEC_LO
    }
    /// SOPP `s_cbranch_execz` `skip` dwords ahead of the next instruction.
    const fn s_cbranch_execz(skip: u32) -> u32 {
        0xBF80_0000 | 8 << 16 | skip
    }

    /// SOPP `s_barrier`.
    const S_BARRIER: u32 = 0xBF8A_0000;
    /// SOP1 `s_and_saveexec_b64 s[sdst:sdst+1], vcc`.
    const fn s_and_saveexec_vcc64(sdst: u32) -> u32 {
        0xBE80_0000 | sdst << 16 | 0x24 << 8 | VCC_LO
    }
    /// SOP2 `s_or_b64 exec, exec, s[s:s+1]`.
    const fn s_or_exec64(s: u32) -> u32 {
        0x8000_0000 | 0x11 << 23 | EXEC_LO << 16 | s << 8 | EXEC_LO
    }

    /// The heap handles (`(sampler, nonuniform)`) that translating `body` (a wave64 program
    /// with `wave64`) in a group of `threads` as `emit` does makes, and how many branches it
    /// took wave-wide. `host_wave32`: on a host whose widest wave is 32 lanes.
    fn translated(body: &[u32], threads: u32, wave64: bool, host_wave32: bool) -> (Vec<(bool, bool)>, usize) {
        super::super::shader::HEAP_HANDLES.with(|h| h.borrow_mut().clear());
        super::super::WIDENED.set(0);
        let was = lower::TEST_HOST_WAVE32.replace(Some(host_wave32));
        build_cs_with(body, false, [threads, 1, 1], wave64, true);
        lower::TEST_HOST_WAVE32.set(was);
        let handles = super::super::shader::HEAP_HANDLES.with(|h| h.take());
        assert!(!handles.is_empty(), "no heap handle made");
        (handles, super::super::WIDENED.get())
    }

    /// [`translated`] for a wave32 program in a group of 32 threads.
    fn handles_of(body: &[u32]) -> (Vec<(bool, bool)>, usize) {
        translated(body, 32, false, false)
    }

    fn all_uniform(handles: &[(bool, bool)]) -> bool {
        handles.iter().all(|&(_, nonuniform)| !nonuniform)
    }

    fn all_non_uniform(handles: &[(bool, bool)]) -> bool {
        handles.iter().all(|&(_, nonuniform)| nonuniform)
    }

    /// A descriptor loaded again in a region that lanes skip on their own (`s_and_saveexec`
    /// of a per-lane compare, `s_cbranch_execz`), used after the join: a phi of two edges,
    /// the skip's and the region's.
    fn per_lane_skip() -> Vec<u32> {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(2)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.push(s_or_exec(20));
        body
    }

    /// [`per_lane_skip`] in wave64 form (`s_and_saveexec_b64`, `s_or_b64 exec`).
    fn per_lane_skip64() -> Vec<u32> {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc64(20), s_cbranch_execz(2)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.push(s_or_exec64(20));
        body
    }

    /// [`per_lane_skip`]: the descriptor phi joins the skip's edge and the region's. On the
    /// console the region's scalar load runs once for the wave; the lowering asks for the skip
    /// to be the wave's, the retry takes that one branch wave-wide, and the joined descriptor
    /// is the wave's one, a uniform handle.
    #[test]
    fn a_descriptor_joined_from_two_edges_after_a_per_lane_skip_takes_the_skip_wave_wide() {
        let (handles, widened) = handles_of(&per_lane_skip());
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// Per-lane skips one inside the other, each loading the descriptor: both taken
    /// wave-wide, uniform.
    #[test]
    fn a_descriptor_joined_after_nested_per_lane_skips_takes_both_wave_wide() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(8)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([v_cmp_eq_v0(1), s_and_saveexec_vcc(21), s_cbranch_execz(2)]);
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([s_or_exec(21), s_or_exec(20)]);
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 2, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A wave32 program on a wave32 host in a group of one wave: the console wave is the
    /// host's, the skip is taken wave-wide.
    #[test]
    fn a_wave32_join_on_a_wave32_host_takes_the_skip_wave_wide() {
        let (handles, widened) = translated(&per_lane_skip(), 32, false, true);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A wave64 program on a host of 64-lane waves in a group of one wave: the console wave is
    /// the host's, the skip is taken wave-wide.
    #[test]
    fn a_wave64_join_on_a_wave64_host_takes_the_skip_wave_wide() {
        let (handles, widened) = translated(&per_lane_skip64(), 64, true, false);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// The same joins in groups of several console waves (four of 32 lanes, on either host;
    /// two of 64 on a wave64 host): each wave would take the skip on its own, so it is not
    /// taken wave-wide. Each lane keeps its own descriptor (non-uniform), nothing is asked of
    /// the retry, and the program is still translated.
    #[test]
    fn a_join_in_a_group_of_several_waves_falls_back_to_non_uniform() {
        for (body, threads, wave64, host_wave32) in [
            (per_lane_skip(), 128, false, true),
            (per_lane_skip(), 128, false, false),
            (per_lane_skip64(), 128, true, false),
        ] {
            let (handles, widened) = translated(&body, threads, wave64, host_wave32);
            let case = format!("{threads} threads, wave64 {wave64}, wave32 host {host_wave32}");
            assert_eq!(widened, 0, "{case}: {handles:?}");
            assert!(all_non_uniform(&handles), "{case}: {handles:?}");
        }
    }

    /// [`per_lane_skip`] with a group barrier (`s_barrier`) in the skipped region, in a group of
    /// four waves: taking the skip wave-wide would leave the barrier to the waves with a lane
    /// in the region, and the group would wait for the others forever. Not widened: each
    /// lane's own descriptor, non-uniform, and still a translation.
    #[test]
    fn a_join_after_a_skip_holding_a_group_barrier_in_several_waves_falls_back_to_non_uniform() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(3)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([S_BARRIER, s_or_exec(20)]);
        for host_wave32 in [true, false] {
            let (handles, widened) = translated(&body, 128, false, host_wave32);
            assert_eq!(widened, 0, "wave32 host {host_wave32}: {handles:?}");
            assert!(all_non_uniform(&handles), "wave32 host {host_wave32}: {handles:?}");
        }
    }

    /// A panic inside [`lower::with_split_joins`] (caught, as a compile worker does) leaves the
    /// setting it found: the next program on the thread is widened again, and inside an outer
    /// `with_split_joins` it stays per-lane.
    #[test]
    fn a_panic_inside_with_split_joins_restores_the_setting_before() {
        let caught = std::panic::catch_unwind(|| lower::with_split_joins(|| panic!("a lowering that panics")));
        assert!(caught.is_err());
        let (handles, widened) = handles_of(&per_lane_skip());
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
        lower::with_split_joins(|| {
            let caught = std::panic::catch_unwind(|| lower::with_split_joins(|| panic!("a lowering that panics")));
            assert!(caught.is_err());
            let (handles, widened) = handles_of(&per_lane_skip());
            assert_eq!(widened, 0, "{handles:?}");
            assert!(all_non_uniform(&handles), "{handles:?}");
        });
    }

    /// A console mesh program of one wave of 32 lanes with a raw buffer view in its table (user
    /// data 0, so `s8` after the 8 system SGPRs: [`HwStage::user_sgpr`]): `s[12:15]` holds the
    /// view's descriptor, the lane's number is in `v0`, then `body` runs and every lane stores
    /// `v0` through `s[12:15]`. It exports nothing. Translated as `emit` does, and validated
    /// where `dxil.dll` is. The heap handles it made.
    fn mesh_handles_of(body: &[u32]) -> Vec<(bool, bool)> {
        let handles = mesh_translated(body).1;
        assert!(!handles.is_empty(), "no heap handle made");
        handles
    }

    /// [`mesh_handles_of`]'s program, translated, and the heap handles it made.
    fn mesh_translated(body: &[u32]) -> (HostShader, Vec<(bool, bool)>) {
        let mut words = vec![s_mov_b32(9, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(12, 8));
        // v_mbcnt_lo_u32_b32 v0, -1, 0
        words.extend([0xD765_0000, 193 | 128 << 9]);
        words.extend_from_slice(body);
        words.extend_from_slice(&buffer_store_dword(0, 12, 0));
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64: false,
            vgprs: 8,
            layout: vec![RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 0,
                slot: 0,
            }],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 0,
                slot: 0,
            }],
            io: StageIo::Ms(crate::native::MeshIo {
                outputs: Vec::new(),
                clip_cntl: 0,
                threads: 32,
                max_vertices: 3,
                max_primitives: 1,
                topology: 2,
                lds_bytes: 0,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
        super::super::shader::HEAP_HANDLES.with(|h| h.borrow_mut().clear());
        super::super::WIDENED.set(0);
        let shader = super::super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
        assert_eq!(shader.stage, HwStage::Ms);
        assert_eq!(super::super::WIDENED.get(), 0, "a mesh program is not widened");
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        let handles = super::super::shader::HEAP_HANDLES.with(|h| h.take());
        (shader, handles)
    }

    /// A console mesh program of `threads` lanes (waves of 64 lanes with `wave64`) that
    /// numbers its lanes with `v_mbcnt_lo/hi_u32_b32 v0, -1, ...` and exports `v0` as its
    /// position and as its primitive's indices, translated as `emit` does on a host whose
    /// widest wave is 32 lanes (`host_wave32`) or 64, and validated where `dxil.dll` is.
    /// Whether the translation folded it to one wave of 32 (`Shader::try_fold_mesh_wave32`).
    fn mesh_export_folds(threads: u32, wave64: bool, host_wave32: bool) -> bool {
        // v_mbcnt_lo_u32_b32 v0, -1, 0
        let mut words = vec![0xD765_0000, 193 | 128 << 9];
        if wave64 {
            // v_mbcnt_hi_u32_b32 v0, -1, v0
            words.extend([0xD766_0000, 193 | 256 << 9]);
        }
        // exp pos0 v0, v0, v0, v0 done; exp prim v0 done
        let exp = |target: u32, en: u32| [0xF800_0000 | 1 << 11 | target << 4 | en, 0];
        words.extend(exp(12, 0xF));
        words.extend(exp(20, 0x1));
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64,
            vgprs: 8,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Ms(crate::native::MeshIo {
                outputs: Vec::new(),
                clip_cntl: 0,
                threads,
                max_vertices: threads,
                max_primitives: threads,
                topology: 2,
                lds_bytes: 0,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let was = lower::TEST_HOST_WAVE32.replace(Some(host_wave32));
        let folds_before = super::super::shader::MESH_FOLDS.get();
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st))
            .expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        let c = crate::dxbc::Container {
            digest: [0; 16],
            version: (0, 0),
            size: 0,
            parts: Vec::new(),
            raw: &[],
        };
        let shader = super::super::emit(&c, &native, &p, &st, &io, &res);
        lower::TEST_HOST_WAVE32.set(was);
        let shader = shader.expect("emit");
        assert_eq!(shader.stage, HwStage::Ms);
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        super::super::shader::MESH_FOLDS.get() > folds_before
    }

    /// A 128-lane console mesh program goes through `emit` into the fold on waves of 32, for
    /// console waves of 32 and of 64 (both arms of the `v_mbcnt` shortcut), and stays as it
    /// is on waves of 64; a group of one host wave has nothing to fold.
    #[test]
    fn a_console_mesh_program_of_128_lanes_folds_through_emit_on_waves_of_32() {
        for wave64 in [false, true] {
            assert!(mesh_export_folds(128, wave64, true), "wave64 {wave64}, host wave32");
            assert!(!mesh_export_folds(128, wave64, false), "wave64 {wave64}, host wave64");
        }
        assert!(!mesh_export_folds(32, false, true), "one host wave");
    }

    /// [`per_lane_skip`] in a mesh program (the descriptor `s[12:15]`, loaded again in the
    /// region from the table at `s[8:9]`): only compute programs take a skip wave-wide, so each
    /// lane keeps its own descriptor (non-uniform) and the mesh program still translates.
    #[test]
    fn a_descriptor_joined_after_a_per_lane_skip_in_a_mesh_program_is_non_uniform() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(2)];
        body.extend_from_slice(&s_load_dwordx4(12, 8));
        body.push(s_or_exec(20));
        let handles = mesh_handles_of(&body);
        assert!(all_non_uniform(&handles), "{handles:?}");
    }

    /// The control for [`a_descriptor_joined_after_a_per_lane_skip_in_a_mesh_program_is_non_uniform`]:
    /// the same mesh program without the skip makes a uniform handle.
    #[test]
    fn a_descriptor_loaded_once_in_a_mesh_program_is_uniform() {
        let handles = mesh_handles_of(&[]);
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// SMEM `op s[dst..], s[base:base+1], offset` with SGPR `soffset` (125: none).
    const fn smem(op: u8, dst: u8, base: u8, offset: u32, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | (op as u32) << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25 | (offset & 0x1F_FFFF)]
    }
    const S_LOAD_DWORDX4: u8 = 0x02;
    const S_BUFFER_LOAD_DWORD: u8 = 0x08;
    const S_BUFFER_LOAD_DWORDX4: u8 = 0x0A;
    const NO_SOFFSET: u8 = 125;

    /// [`build_cs_full`] (through `emit`) with a constant view at entry 1 of the table: the
    /// translation and how many heap handles it made (the stored-to view's is one).
    fn constants_cs(body: &[u32]) -> (HostShader, usize) {
        let shader = build_cs_full(body, false, [1, 1, 1], false, true, Some((8, ResourceType::Cbv)), |_| {});
        (shader, super::super::shader::HEAP_HANDLES.with(|h| h.take()).len())
    }

    /// [`constants_cs`] with the views read through root views of their own bound as root
    /// constant buffers (`LARP_ROOT_CONSTANTS=1`, [`super::super::rooted_constants`]) at the
    /// view or its copy (`LARP_ROOT_CONSTANTS_IN_PLACE=0`).
    fn rooted_constants_cs(body: &[u32]) -> (HostShader, usize) {
        rooted_cs(body, false)
    }

    /// [`rooted_constants_cs`] with the root constant buffers read where their views lie
    /// (`LARP_ROOT_CONSTANTS_IN_PLACE=1`, [`super::super::rooted_in_place`]).
    fn rooted_in_place_cs(body: &[u32]) -> (HostShader, usize) {
        rooted_cs(body, true)
    }

    fn rooted_cs(body: &[u32], in_place: bool) -> (HostShader, usize) {
        super::super::TEST_ROOTED_CONSTANTS.set(Some(true));
        super::super::TEST_ROOTED_IN_PLACE.set(Some(in_place));
        let r = constants_cs(body);
        super::super::TEST_ROOTED_IN_PLACE.set(None);
        super::super::TEST_ROOTED_CONSTANTS.set(None);
        r
    }

    /// `LARP_ROOT_CONSTANTS_IN_PLACE=1`: the root constant buffer of
    /// [`a_constant_view_read_at_fixed_offsets_is_a_root_constant_buffer_when_asked`] stays
    /// the same view at the same register, and the program asks the host for the rows its
    /// buffer begins before the view (one dword for the first eight views); without the
    /// switch, and through a root SRV, no such dword is asked for.
    #[test]
    fn a_root_constant_buffer_read_in_place_asks_for_its_rows() {
        use super::super::{DirectConstant, SLOT_DIRECT_BASE, USER_DIRECT_ROWS};
        let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
        body.extend(smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 16, NO_SOFFSET));
        body.extend(smem(0x09, 20, 12, 44, NO_SOFFSET));
        body.push(vop1(0x001, 0, sgpr(17)));
        let rows = |s: &HostShader| {
            s.user_data.iter().filter(|u| u.root == RootType::Other(USER_DIRECT_ROWS)).map(|u| (u.slot, u.dword)).collect::<Vec<_>>()
        };
        let (in_place, _) = rooted_in_place_cs(&body);
        assert_eq!(
            in_place.direct_constants,
            [DirectConstant { root_slot: SLOT_DIRECT_BASE, table_param: 1, entry: 1, end: 52 }]
        );
        assert!(in_place.root_cbvs.contains(&SLOT_DIRECT_BASE), "{:?}", in_place.root_cbvs);
        assert_eq!(rows(&in_place), [(0, 0)], "{:?}", in_place.user_data);
        // The controls: the copied form and the root SRV ask for none.
        let (rooted, _) = rooted_constants_cs(&body);
        assert!(rows(&rooted).is_empty(), "{:?}", rooted.user_data);
        assert_eq!(rooted.direct_constants, in_place.direct_constants);
        super::super::TEST_ROOTED_CONSTANTS.set(Some(false));
        super::super::TEST_ROOTED_IN_PLACE.set(Some(true));
        let (srv, _) = constants_cs(&body);
        super::super::TEST_ROOTED_IN_PLACE.set(None);
        super::super::TEST_ROOTED_CONSTANTS.set(None);
        assert!(rows(&srv).is_empty() && srv.root_srvs.contains(&SLOT_DIRECT_BASE), "{:?}", srv.user_data);
        // Within the stage's budget, with the dword.
        assert!(in_place.root_dwords_bound() <= super::super::DIRECT_BUDGET_COMPUTE);
    }

    /// A root constant buffer bound at the 256 bytes below a view that begins `rows` rows
    /// into them, with the rows in the program's user data, reads on the hardware and on
    /// WARP the dword a root SRV bound at the view itself reads: for every row count a view
    /// on 16 bytes can have, and loads at the buffer's first rows and far into it. With the
    /// rows left at 0 the same binding reads other bytes: the test can fail.
    #[test]
    fn a_root_constant_buffer_below_its_view_reads_the_view_where_it_lies() {
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // The buffer the view lies in, no dword zero and no two rows alike (fixed seed).
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let bytes: Vec<u8> = (0..1 << 16)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x as u8) | 1
            })
            .collect();
        let dword = |at: u32| u32::from_le_bytes(bytes[at as usize..at as usize + 4].try_into().unwrap());
        let (mut ran, mut compared, mut wrong_without_rows) = (0, 0, 0);
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let host = match device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            ran += 1;
            for offset in [0u32, 16, 240, 4080] {
                // s[12:15] = entry 1's descriptor; s[16:19] = its 16 bytes at `offset`; v0 = s19.
                let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
                body.extend(smem(S_BUFFER_LOAD_DWORDX4, 16, 12, offset, NO_SOFFSET));
                body.push(vop1(0x001, 0, sgpr(19)));
                let (srv, _) = constants_cs(&body);
                let d = *srv.direct_constants.first().expect("read through a root SRV of its own");
                let (in_place, _) = rooted_in_place_cs(&body);
                assert_eq!(in_place.direct_constants, srv.direct_constants);
                assert!(in_place.root_cbvs.contains(&d.root_slot));
                let k = u32::from(d.root_slot - super::super::SLOT_DIRECT_BASE);
                for rows in [0u32, 1, 7, 15] {
                    // The view begins `rows` rows into the buffer.
                    let view = 16 * rows;
                    let want = dword(view + offset + 12);
                    assert_eq!(super::super::direct_rows(0x7_0000_0000 + u64::from(view), d.end), Some(rows));
                    // A root SRV at the view itself.
                    let at_view = Bound { root_srvs: vec![(d.root_slot, bytes[view as usize..].to_vec())], ..Default::default() };
                    let a = run_bound(&host, &srv, &[[0; 4]], None, &at_view).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    assert_eq!(a, want, "{label}: the root SRV, offset {offset}, {rows} rows");
                    // The root constant buffer at the 256 bytes below, with the rows.
                    let below = Bound { root_srvs: vec![(d.root_slot, bytes.clone())], rows: rows << (4 * k), ..Default::default() };
                    let b = run_bound(&host, &in_place, &[[0; 4]], None, &below).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    assert_eq!(b, want, "{label}: the root constant buffer below its view, offset {offset}, {rows} rows");
                    compared += 1;
                    // The control: bound below with no rows told.
                    let untold = Bound { root_srvs: vec![(d.root_slot, bytes.clone())], ..Default::default() };
                    let c = run_bound(&host, &in_place, &[[0; 4]], None, &untold).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    wrong_without_rows += usize::from(c != want);
                }
            }
        }
        assert!(ran > 0, "no SM 6.6 device");
        assert!(compared >= 16, "{compared} compared");
        assert!(wrong_without_rows > 0, "the test cannot tell a buffer bound below its view from one bound at it");
    }

    /// `LARP_ROOT_CONSTANTS=1`: the view of
    /// [`a_constant_view_read_at_fixed_offsets_is_a_root_srv_of_its_own`] is a root constant
    /// buffer at the same register, with the same place and end, and no heap handle; the
    /// lists' and the quad mask's forms stay as they are; a view read otherwise too goes back
    /// to the lists.
    #[test]
    fn a_constant_view_read_at_fixed_offsets_is_a_root_constant_buffer_when_asked() {
        use super::super::{DirectConstant, SLOT_DIRECT_BASE, is_direct_constant_slot};
        // Rows 1 and 2 of entry 1: bytes 16..32 with one load, 44..52 across two rows.
        let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
        body.extend(smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 16, NO_SOFFSET));
        body.extend(smem(0x09, 20, 12, 44, NO_SOFFSET));
        body.push(vop1(0x001, 0, sgpr(17)));
        let (shader, handles) = rooted_constants_cs(&body);
        assert_eq!(
            shader.direct_constants,
            [DirectConstant { root_slot: SLOT_DIRECT_BASE, table_param: 1, entry: 1, end: 52 }]
        );
        assert!(shader.root_cbvs.contains(&SLOT_DIRECT_BASE), "{:?}", shader.root_cbvs);
        assert!(!shader.root_srvs.iter().any(|&s| is_direct_constant_slot(s)), "{:?}", shader.root_srvs);
        assert_eq!(handles, 1, "the stored-to view's heap handle alone");
        assert!(shader.constant_reads.iter().any(|r| (r.0, r.1, r.2) == (1, 8, 52)), "{:?}", shader.constant_reads);
        // As many root signature dwords as through a root SRV.
        let (srv, _) = constants_cs(&body);
        assert_eq!(root_dwords(&shader), root_dwords(&srv));
        assert_eq!(srv.constant_reads, shader.constant_reads);
        super::super::TEST_ROOTED_CONSTANTS.set(Some(true));
        let (lists, _) = lower::with_lists(|| constants_cs(&body));
        let (quad, _) = lower::with_quad_mask(|| constants_cs(&body));
        // Read as a buffer too: back to the lists.
        let mut other = body.clone();
        other.extend(mubuf(0x0C, 0, 0, 12, false, 0));
        lower::FORCED_DIRECT.set(Some(((1, 1), 52, 3)));
        let (clash, _) = constants_cs(&other);
        super::super::TEST_ROOTED_CONSTANTS.set(None);
        for (what, s) in [("lists", lists), ("quad mask", quad), ("read otherwise", clash)] {
            assert!(s.direct_constants.is_empty(), "{what}");
            assert!(!s.root_cbvs.iter().chain(&s.root_srvs).any(|&x| is_direct_constant_slot(x)), "{what}");
        }
    }

    /// The root signature dwords of `s`'s bindings ([`HostShader::root_dwords_bound`]).
    fn root_dwords(s: &HostShader) -> u32 {
        s.root_dwords_bound()
    }

    /// A table's constant view read only at offsets fixed in the code is read through a root
    /// SRV of its own at byte 0: no heap handle (no list word) is made for it.
    #[test]
    fn a_constant_view_read_at_fixed_offsets_is_a_root_srv_of_its_own() {
        use super::super::{DirectConstant, SLOT_DIRECT_BASE};
        // s[12:15] = entry 1's descriptor; s[16:19] = its bytes 16..32; v0 = s17.
        let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
        body.extend(smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 16, NO_SOFFSET));
        body.push(vop1(0x001, 0, sgpr(17)));
        let (shader, handles) = constants_cs(&body);
        assert_eq!(
            shader.direct_constants,
            [DirectConstant { root_slot: SLOT_DIRECT_BASE, table_param: 1, entry: 1, end: 32 }]
        );
        assert!(shader.root_srvs.contains(&SLOT_DIRECT_BASE), "{:?}", shader.root_srvs);
        assert_eq!(handles, 1, "the stored-to view's heap handle alone");
        // Read through the lists, as a replacement's interface has it.
        let (lists, handles) = lower::with_lists(|| constants_cs(&body));
        assert!(lists.direct_constants.is_empty() && !lists.root_srvs.contains(&SLOT_DIRECT_BASE));
        assert_eq!(handles, 2);
        // The quad mask variant too: its root SRVs must not push a pipeline that fit past 64
        // dwords, and its stage cannot fall back to the lists (`larp-gpu`'s `host::bindings`).
        let (quad, handles) = lower::with_quad_mask(|| constants_cs(&body));
        assert!(quad.direct_constants.is_empty() && !quad.root_srvs.contains(&SLOT_DIRECT_BASE));
        assert_eq!(handles, 2);
    }

    /// A constant view read at an offset the code computes, read as a buffer too, or in a
    /// table the code also reads at a place it computes stays in the lists.
    #[test]
    fn a_constant_view_read_otherwise_stays_in_the_lists() {
        let load = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET);
        // At s0, a root constant.
        let computed = [&load[..], &smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 0, 0), &[vop1(0x001, 0, sgpr(17))]].concat();
        // At 16, and as a buffer (`buffer_load_dword v0, off, s[12:15], 0`).
        let as_buffer = [&load[..], &smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 16, NO_SOFFSET), &mubuf(0x0C, 0, 0, 12, false, 0)].concat();
        // At 16, beside a descriptor of the table at s7 = s0 << 5 (`s_lshl_b32 s7, s0, 5`).
        let picked = [
            &load[..],
            &smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 16, NO_SOFFSET),
            &[0x8000_0000 | 0x1E << 23 | 7 << 16 | 133 << 8],
            &smem(S_LOAD_DWORDX4, 20, 4, 0, 7),
            &smem(S_BUFFER_LOAD_DWORD, 24, 20, 0, NO_SOFFSET),
            &[vop1(0x001, 0, sgpr(24))],
        ]
        .concat();
        for (what, body) in [("computed", computed), ("as a buffer", as_buffer), ("picked", picked)] {
            let (shader, handles) = constants_cs(&body);
            assert!(shader.direct_constants.is_empty(), "{what}: {:?}", shader.direct_constants);
            assert!(!shader.root_srvs.iter().any(|&s| super::super::is_direct_constant_slot(s)), "{what}");
            assert!(handles >= 2, "{what}: the view's heap handle too");
        }
    }

    /// A view read through a root SRV of its own that the code reads otherwise too (here as a
    /// buffer, which [`lower`]'s own search would not have taken) is read through the lists at
    /// the attempt after: the translation stands, with no root SRV of its own.
    #[test]
    fn a_root_srv_view_found_read_otherwise_goes_back_to_the_lists() {
        let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
        body.extend(smem(S_BUFFER_LOAD_DWORDX4, 16, 12, 16, NO_SOFFSET));
        body.extend(mubuf(0x0C, 0, 0, 12, false, 0));
        lower::FORCED_DIRECT.set(Some(((1, 1), 32, 1)));
        let (shader, handles) = constants_cs(&body);
        assert_eq!(lower::FORCED_DIRECT.take(), None, "taken");
        assert!(shader.direct_constants.is_empty(), "{:?}", shader.direct_constants);
        assert!(!shader.root_srvs.iter().any(|&s| super::super::is_direct_constant_slot(s)));
        assert!(handles >= 2);
    }

    /// Sixteen constant views, entry 16 read three times and entry 15 twice: a mesh program
    /// reads as many through root SRVs of their own as keep its bindings within 30 dwords,
    /// most read first, then by place; a compute program all sixteen, within 56.
    #[test]
    fn root_srvs_of_constant_views_keep_within_the_stages_budget() {
        let views = |table: u8| {
            let mut body = Vec::new();
            for entry in 1..=16u32 {
                body.extend(smem(S_LOAD_DWORDX4, 16, table, 32 * entry, NO_SOFFSET));
                for k in 0..entry.saturating_sub(13).max(1) {
                    body.extend(smem(S_BUFFER_LOAD_DWORD, 20 + k as u8, 16, 4 * k, NO_SOFFSET));
                }
            }
            body
        };
        let order = |s: &HostShader| s.direct_constants.iter().map(|d| (d.root_slot, d.entry)).collect::<Vec<_>>();
        let (mesh, _) = mesh_translated(&views(8));
        let kept = mesh.direct_constants.len();
        assert!((3..16).contains(&kept), "{:?}", order(&mesh));
        assert!(root_dwords(&mesh) <= super::super::DIRECT_BUDGET_GRAPHICS, "{} dwords: {:?}", root_dwords(&mesh), order(&mesh));
        let want: Vec<(u8, u32)> =
            [16, 15].into_iter().chain(1..).take(kept).enumerate().map(|(k, e)| (128 + k as u8, e)).collect();
        assert_eq!(order(&mesh), want);
        let compute = build_cs_full(&views(4), false, [1, 1, 1], false, true, None, |_| {});
        assert_eq!(compute.direct_constants.len(), 16, "{:?}", order(&compute));
        assert!(root_dwords(&compute) <= super::super::DIRECT_BUDGET_COMPUTE, "{} dwords", root_dwords(&compute));
    }

    /// The same program translated twice, its constant view through a root SRV of its own
    /// and through the lists, each bound as the host binds it, reads the same dword on the
    /// hardware and on WARP: for loads before, across and past the view's 256-byte rounding,
    /// over views of every size around them. Through the lists: the list's word for entry 1
    /// names heap slot 5, a raw view of the view's size rounded up to 256 bytes (`raw_at`,
    /// zeros past it). Through the root SRV: the bytes `direct_plan` binds, in place or the
    /// view's bytes then zeros. Bound as #3458's head bound them (in place, on to the
    /// buffer's end), some of them read other bytes: the test can fail.
    #[test]
    fn a_root_srv_of_a_constant_view_reads_what_the_lists_read() {
        use super::super::{DirectPlan, DirectSource, direct_plan};
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // The buffer the view's bytes lie in, no dword zero (fixed seed).
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let bytes: Vec<u8> = (0..1 << 16)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x as u8) | 1
            })
            .collect();
        let dword = |b: &[u8], at: u32| u32::from_le_bytes(b[at as usize..at as usize + 4].try_into().unwrap());
        let mut ran = 0;
        let mut head_differs = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let host = match device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            ran += 1;
            for offset in [0u32, 16, 224, 240, 256, 272, 496, 4080] {
                // s[12:15] = entry 1's descriptor; s[16:19] = its 16 bytes at `offset`; v0 = s19.
                let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
                body.extend(smem(S_BUFFER_LOAD_DWORDX4, 16, 12, offset, NO_SOFFSET));
                body.push(vop1(0x001, 0, sgpr(19)));
                let (direct, _) = constants_cs(&body);
                let d = *direct.direct_constants.first().expect("read through a root SRV of its own");
                let (rooted, _) = rooted_constants_cs(&body);
                assert_eq!(rooted.direct_constants, direct.direct_constants);
                assert!(rooted.root_cbvs.contains(&d.root_slot) && !rooted.root_srvs.contains(&d.root_slot));
                let (lists, _) = lower::with_lists(|| constants_cs(&body));
                assert!(lists.direct_constants.is_empty());
                let read = offset + 12;
                let mut sizes = vec![4, 16, 252, 256, 260, 4096];
                sizes.extend([read, read + 4, d.end, d.end + 4].into_iter().map(|s| s.next_multiple_of(4)));
                for size in sizes {
                    let rounded = size.next_multiple_of(256);
                    let through_lists = Bound {
                        list: vec![0, 5],
                        raw: Some((5, bytes.clone(), rounded)),
                        ..Default::default()
                    };
                    let a = run_bound(&host, &lists, &[[0; 4]], None, &through_lists).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    // What the list read: the view's dword, or zeros past its rounding.
                    let want = if read + 4 <= rounded { dword(&bytes, read) } else { 0 };
                    assert_eq!(a, want, "{label}: lists, offset {offset}, size {size}");
                    let bound = match direct_plan(DirectSource::Card, bytes.len() as u64, size, d.end) {
                        DirectPlan::InPlace => bytes.clone(),
                        DirectPlan::Padded { copy, .. } => {
                            let mut b = bytes[..copy as usize].to_vec();
                            b.resize(bytes.len(), 0);
                            b
                        }
                    };
                    let through_root = Bound { root_srvs: vec![(d.root_slot, bound)], ..Default::default() };
                    let b = run_bound(&host, &direct, &[[0; 4]], None, &through_root).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    assert_eq!(b, a, "{label}: offset {offset}, size {size}, end {}", d.end);
                    // The same bytes through a root constant buffer (`rooted_constants`).
                    let c = run_bound(&host, &rooted, &[[0; 4]], None, &through_root).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    assert_eq!(c, a, "{label}: root constant buffer, offset {offset}, size {size}, end {}", d.end);
                    // #3458's head: in place on to the buffer's end.
                    let head = Bound { root_srvs: vec![(d.root_slot, bytes.clone())], ..Default::default() };
                    let h = run_bound(&host, &direct, &[[0; 4]], None, &head).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    head_differs += usize::from(h != a);
                }
            }
        }
        assert!(ran > 0, "no SM 6.6 device");
        assert!(head_differs > 0, "the test cannot tell #3458's head's binding from the list's");
    }

    /// [`cs_native`]'s program with a buffer view at entry 1 of the table, whose dword at `offset`
    /// it stores; with the table's list as a root constant buffer (`LARP_ROOT_LISTS=1`,
    /// [`super::super::rooted_lists`]) or not.
    fn listed_cs(offset: u32, rooted: bool, check: impl FnOnce(&lower::Lowered)) -> HostShader {
        let mut body = smem(S_LOAD_DWORDX4, 12, 4, 32, NO_SOFFSET).to_vec();
        body.extend(mubuf(0x0C, 0, 0, 12, false, offset as _));
        super::super::TEST_ROOTED_LISTS.set(Some(rooted));
        let shader = build_cs_full(&body, false, [1, 1, 1], false, false, Some((8, ResourceType::Srv)), check);
        super::super::TEST_ROOTED_LISTS.set(None);
        shader
    }

    /// `LARP_ROOT_LISTS=1`: a table read at two places fixed in the code has its list in a root
    /// constant buffer, named by the table's root parameter, and the program reads neither a slot
    /// nor a view's shift from memory, nor the table's user data. The lists' and the quad mask's
    /// forms, which a pipeline falls back to, keep their lists. Where the host wants it, no row of
    /// the list is one the driver knows (`USER_ZERO`).
    #[test]
    fn a_tables_list_is_a_root_constant_buffer_when_asked() {
        use super::super::{SLOT_LIST_BASE, SLOT_SHIFTS, SLOT_TABLES, USER_ZERO, list_table};
        let list = SLOT_LIST_BASE + 1;
        assert_eq!((list_table(list), list_table(SLOT_LIST_BASE - 1), list_table(SLOT_LIST_BASE + 64)), (Some(1), None, None));
        let table = |s: &HostShader| s.user_data.iter().any(|u| u.root == RootType::Table);
        for wanted in [false, true] {
            lower::TEST_USER_ZERO.set(Some(wanted));
            let rooted = listed_cs(16, true, |l| {
                // The slots of both views and the shift of the raw one read (the stored-to view's
                // shift too): each at a row behind or in what stands before the list.
                assert!(l.rooted_rows.len() >= 3, "{:?}", l.rooted_rows);
                assert!(l.rooted_rows.iter().all(|&(row, added)| (0..=4).contains(&row) && added.is_some() == wanted), "{:?}", l.rooted_rows);
            });
            lower::TEST_USER_ZERO.set(None);
            assert_eq!(rooted.root_cbvs, [list]);
            assert!(!rooted.root_srvs.iter().any(|s| [SLOT_TABLES, SLOT_SHIFTS].contains(s)), "{:?}", rooted.root_srvs);
            assert!(!table(&rooted), "{:?}", rooted.user_data);
            assert_eq!(rooted.user_data.iter().any(|u| u.root == RootType::Other(USER_ZERO)), wanted);
        }
        let lists = listed_cs(16, false, |_| ());
        assert!(lists.root_cbvs.is_empty() && lists.root_srvs.contains(&SLOT_TABLES) && table(&lists), "{:?}", lists.root_srvs);
        for (what, s) in [
            ("lists", lower::with_lists(|| listed_cs(16, true, |_| ()))),
            ("quad mask", lower::with_quad_mask(|| listed_cs(16, true, |_| ()))),
        ] {
            assert!(s.root_cbvs.is_empty() && s.root_srvs.contains(&SLOT_TABLES), "{what}: {:?}", s.root_cbvs);
        }
        // One place alone (the view stored to) is not worth a root view.
        super::super::TEST_ROOTED_LISTS.set(Some(true));
        let one = build_cs_full(&[], false, [1, 1, 1], false, false, None, |_| {});
        super::super::TEST_ROOTED_LISTS.set(None);
        assert!(one.root_cbvs.is_empty() && one.root_srvs.contains(&SLOT_TABLES), "{:?}", one.root_cbvs);
    }

    /// The program that reads its table's list from a root constant buffer stores on the hardware
    /// and on WARP what the one that reads it from memory stores: the dword of a view that begins
    /// 0, 4, 8 or 12 bytes early, wherever its slot's shift stands. With another shift before the
    /// list the dword is another: the test can fail.
    #[test]
    fn a_tables_list_through_a_root_constant_buffer_reads_what_the_lists_read() {
        use super::super::{LIST_LEAD, SLOT_LIST_BASE, SLOT_SHIFTS};
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let bytes: Vec<u8> = (0..1024u32).flat_map(|k| (0x1000_0000 + k).to_le_bytes()).collect();
        let le = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        // The table's list: the view stored to at heap slot 0, the one read at slot 5.
        let list = [0u32, 5];
        let (mut ran, mut compared) = (0, 0);
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let host = match device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            ran += 1;
            for offset in [0u32, 4, 64, 2000] {
                let (lists, rooted) = (listed_cs(offset, false, |_| ()), listed_cs(offset, true, |_| ()));
                for shift in [0u32, 4, 8, 12] {
                    let mut shifts = vec![0u32; 64];
                    shifts[5] = shift;
                    let raw = Some((5, bytes.clone(), bytes.len() as u32));
                    let through_lists = Bound { list: list.to_vec(), raw: raw.clone(), root_srvs: vec![(SLOT_SHIFTS, le(&shifts))], ..Default::default() };
                    // As the host writes it (`larp-gpu`'s `write_list`): entry 1's shift in bits 2 and 3.
                    let mut shown = vec![0u32; LIST_LEAD as usize];
                    shown[0] = shift / 4 << 2;
                    shown.extend(list);
                    let through_root = Bound { raw, root_srvs: vec![(SLOT_LIST_BASE + 1, le(&shown))], ..Default::default() };
                    let read = |s: &HostShader, b: &Bound| run_bound(&host, s, &[[0; 4]], None, b).unwrap_or_else(|e| panic!("{label}: {e}"))[0];
                    let want = 0x1000_0000 + (offset + shift) / 4;
                    assert_eq!(read(&lists, &through_lists), want, "{label}: the lists, offset {offset}, shift {shift}");
                    assert_eq!(read(&rooted, &through_root), want, "{label}: the root constant buffer, offset {offset}, shift {shift}");
                    let mut other = shown.clone();
                    other[0] ^= 1 << 2;
                    let other = Bound { raw: Some((5, bytes.clone(), bytes.len() as u32)), root_srvs: vec![(SLOT_LIST_BASE + 1, le(&other))], ..Default::default() };
                    assert_ne!(read(&rooted, &other), want, "{label}: the shift before the list is not read");
                    compared += 1;
                }
            }
        }
        assert!(ran > 0, "no SM 6.6 device");
        assert!(compared >= 16, "{compared} compared");
    }

    /// A wave64 program on a wave32 host, in a group of one console wave and of two: each
    /// console wave is two host waves, and such programs go through the forms of their own
    /// (`emit_forms`), so the skip is not taken wave-wide. Each lane keeps its own descriptor
    /// (non-uniform), nothing is asked of the retry, and the program is still translated.
    #[test]
    fn a_wave64_join_split_across_wave32_halves_falls_back_to_non_uniform() {
        for threads in [64, 128] {
            let (handles, widened) = translated(&per_lane_skip64(), threads, true, true);
            assert_eq!(widened, 0, "{threads} threads: {handles:?}");
            assert!(all_non_uniform(&handles), "{threads} threads: {handles:?}");
        }
    }

    /// [`per_lane_skip`] where the skip is not taken wave-wide (the form after the retry
    /// failed): each lane's own descriptor, a non-uniform handle, and still a translation.
    #[test]
    fn a_descriptor_joined_after_a_skip_left_per_lane_falls_back_to_non_uniform() {
        let (handles, widened) = lower::with_split_joins(|| handles_of(&per_lane_skip()));
        assert_eq!(widened, 0, "{handles:?}");
        assert!(all_non_uniform(&handles), "{handles:?}");
    }

    /// The same join after a branch on SCC of a scalar compare: the whole wave goes one way;
    /// uniform, nothing asked.
    #[test]
    fn a_descriptor_joined_after_a_scalar_branch_stays_uniform() {
        let mut body = vec![
            // s_cmp_eq_u32 s0, 0
            0xBF00_0000 | 0x06 << 16 | 128 << 8,
            // s_cbranch_scc0 over the load
            0xBF80_0000 | 4 << 16 | 2,
        ];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 0, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// [`per_lane_skip`] with another scalar the region writes (`s12`) read past the join: with
    /// the skip the wave's, every lane holds the wave's `s12` as on the console; uniform.
    #[test]
    fn a_descriptor_joined_beside_another_escaping_scalar_is_uniform_once_the_skip_is_the_waves() {
        let mut body = vec![s_mov_b32(12, 128), v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(3)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([s_mov_b32(12, 133), s_or_exec(20), vop1(0x001, 0, sgpr(12))]);
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// [`per_lane_skip`] taken by `s_cbranch_execnz` (the region runs only when no lane is left
    /// in the mask): wave-wide too, uniform.
    #[test]
    fn a_descriptor_joined_after_an_execnz_skip_is_uniform_once_the_skip_is_the_waves() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), 0xBF80_0000 | 9 << 16 | 2];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.push(s_or_exec(20));
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A one-group console compute program of 32 threads (wave32) with two raw buffer views in
    /// its table, at table bytes 0 and 32 (`s4` the table, `s0..s3` root constants): `s[8:11]`
    /// holds the first view's descriptor, then `body` runs. Translated as `emit` does, and
    /// validated where `dxil.dll` is.
    fn build_two_view_cs(body: &[u32]) -> HostShader {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(body);
        words.push(S_ENDPGM);
        let used = |at: u32| UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: at,
            lower_bound: at / 8,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        };
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![used(0), used(8)],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        // (as `emit` translates it, its retries included)
        let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
        let shader = super::super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        shader
    }

    /// A device as [`device`] makes it, with the debug layer and GPU-based validation on when
    /// `LARP_TEST_GBV` is set: then an error if either cannot be turned on or the device has no
    /// info queue (no debug layer on it), rather than a device without them.
    fn checked_device(warp: bool) -> Result<Host, String> {
        let gbv = std::env::var_os("LARP_TEST_GBV").is_some();
        if gbv {
            // SAFETY: a plain D3D12 call with a valid out pointer, before any device is made.
            unsafe {
                let mut debug: Option<ID3D12Debug1> = None;
                D3D12GetDebugInterface(&mut debug)
                    .map_err(|e| format!("LARP_TEST_GBV: no debug interface: {}", e.message()))?;
                let d = debug.ok_or("LARP_TEST_GBV: no ID3D12Debug1 for GPU-based validation")?;
                d.EnableDebugLayer();
                d.SetEnableGPUBasedValidation(true);
            }
        }
        let host = device(warp)?;
        if gbv {
            host.device
                .cast::<ID3D12InfoQueue>()
                .map_err(|e| format!("LARP_TEST_GBV: the device has no info queue: {}", e.message()))?;
        }
        Ok(host)
    }

    /// Forgets the debug layer's stored messages on `host`'s device.
    fn clear_debug_messages(host: &Host) {
        if let Ok(queue) = host.device.cast::<ID3D12InfoQueue>() {
            // SAFETY: a plain call on a live info queue.
            unsafe { queue.ClearStoredMessages() };
        }
    }

    /// The debug layer's stored messages on `host`'s device (none without it), each with its
    /// severity (`D3D12_MESSAGE_SEVERITY`: 0 corruption, 1 error, 2 warning, 3 info, 4 message).
    /// An error if the device has no info queue (no debug layer).
    fn debug_messages(host: &Host) -> Result<Vec<(i32, String)>, String> {
        let queue = host.device.cast::<ID3D12InfoQueue>().map_err(|e| format!("no info queue: {}", e.message()))?;
        let mut out = Vec::new();
        // SAFETY: the message is read into a buffer of the length the queue reports.
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut len = 0usize;
                let _ = queue.GetMessage(i, None, &mut len);
                let mut buffer = vec![0u64; len.div_ceil(8)];
                let m = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if queue.GetMessage(i, Some(m), &mut len).is_ok() {
                    let m = &*m;
                    let b = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                    out.push((m.Severity.0, String::from_utf8_lossy(b).into_owned()));
                }
            }
        }
        Ok(out)
    }

    /// Runs `shader` (from [`build_two_view_cs`]) as one group of 32 threads on `host`, the
    /// table's first view the raw buffer view of bytes 0..256 of a buffer (heap slot 0), the
    /// second that of bytes 256..512 (slot 1); the table's list (t252) names them. The buffer's
    /// 128 dwords after the run.
    fn run_two_views(host: &Host, shader: &HostShader) -> Result<Vec<u32>, String> {
        let (root, pso) = host.compute_pipeline(shader)?;
        let device = &host.device;
        // SAFETY: D3D12 calls on live objects with valid descriptions; the list's resources
        // outlive its execution (waited for below).
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .map_err(|e| e.to_string())?;
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).map_err(|e| e.to_string())?;
            let target = buffer(device, 512, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let zeros = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let back = buffer(device, 512, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            // (the root signature indexes the sampler heap too: one must be bound)
            let samplers: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            for k in 0..2u64 {
                let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_UAV {
                            FirstElement: 64 * k,
                            NumElements: 64,
                            Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                            ..Default::default()
                        },
                    },
                };
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + k as usize * step };
                device.CreateUnorderedAccessView(&target, None, Some(&uav), at);
            }
            // the table's list: the descriptor at table byte b is the view at the slot in dword b / 32
            let lists = buffer(device, 256, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            lists.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(p.cast::<u8>(), 0, 256);
            p.cast::<u32>().add(1).write(1);
            lists.Unmap(0, None);
            list.SetDescriptorHeaps(&[Some(heap.clone()), Some(samplers.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            let mut views: Vec<(u8, u8)> = shader
                .root_cbvs
                .iter()
                .map(|&r| (r, 0))
                .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
                .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
                .collect();
            views.sort_unstable();
            views.dedup();
            let zero_va = zeros.GetGPUVirtualAddress();
            let mut scratch = Vec::new();
            for (k, &(slot, kind)) in views.iter().enumerate() {
                let param = 1 + k as u32;
                match kind {
                    0 => list.SetComputeRootConstantBufferView(param, zero_va),
                    1 if slot == super::super::SLOT_TABLES => list.SetComputeRootShaderResourceView(param, lists.GetGPUVirtualAddress()),
                    1 => list.SetComputeRootShaderResourceView(param, zero_va),
                    _ => {
                        let b = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
                        list.SetComputeRootUnorderedAccessView(param, b.GetGPUVirtualAddress());
                        scratch.push(b);
                    }
                }
            }
            let dwords = shader.user_data_dwords().max(1) as usize;
            let mut ud = vec![0u32; dwords];
            for u in &shader.user_data {
                ud[u.index as usize] = match (u.root, u.slot) {
                    (RootType::Constants, 0) | (RootType::Table, 1) => 0,
                    (RootType::Other(crate::emit::USER_ZERO), 0) => 0,
                    other => return Err(format!("unexpected user data {other:?}")),
                };
            }
            list.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
            list.Dispatch(1, 1, 1);
            list.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyBufferRegion(&back, 0, &target, 0, 512);
            list.Close().map_err(|e| e.to_string())?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(|e| e.to_string())?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            queue.Signal(&fence, 1).map_err(|e| e.to_string())?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if let Err(e) = device.GetDeviceRemovedReason() {
                    return Err(format!("device removed: {e}"));
                }
                if start.elapsed().as_secs() > 60 {
                    return Err("the dispatch did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            let out = std::slice::from_raw_parts(p.cast::<u32>(), 128).to_vec();
            back.Unmap(0, None);
            Ok(out)
        }
    }

    /// Lanes 0..7 of a wave of 32 load the table's second descriptor in a region the others
    /// skip (`s_and_saveexec` of `v_cmp_gt_u32 8, v0`, `s_cbranch_execz`), and after the join
    /// every lane stores 1 at byte `4 * (lane + 1)` through `s[8:11]`. On the console the
    /// region's scalar load runs once for the wave, so every lane stores through the second
    /// view. Per backend (hardware, WARP): the view each lane stored through. With
    /// `LARP_TEST_GBV` (the debug layer and GPU-based validation) the hardware backend must run
    /// and the debug layer must report no corruption, error or warning; WARP may refuse the
    /// console's wave size.
    #[test]
    fn lanes_that_skipped_a_region_store_through_the_descriptor_it_loaded() {
        let gbv = std::env::var_os("LARP_TEST_GBV").is_some();
        const VCC_LO: u32 = 106;
        const EXEC_LO: u32 = 126;
        let body = [
            // v_cmp_gt_u32 vcc_lo, 8, v0
            0x7C00_0000 | 0xC4 << 17 | (128 + 8),
            // s_mov_b32 s13, 32
            s_mov_b32(13, 128 + 32),
            // s_and_saveexec_b32 s20, vcc_lo
            0xBE80_0000 | 20 << 16 | 0x3C << 8 | VCC_LO,
            // s_cbranch_execz over the load
            0xBF80_0000 | 8 << 16 | 2,
            // s_load_dwordx4 s[8:11], s[4:5], s13 (the table's second descriptor)
            s_load_dwordx4_at(8, 4, 13)[0],
            s_load_dwordx4_at(8, 4, 13)[1],
            // s_or_b32 exec_lo, exec_lo, s20
            0x8000_0000 | 0x10 << 23 | EXEC_LO << 16 | 20 << 8 | EXEC_LO,
            // v_lshlrev_b32 v1, 2, v0; v_add_nc_u32 v1, 4, v1; v_mov_b32 v2, 1
            0x1A << 25 | 1 << 17 | (128 + 2), // (vsrc1 v0: 0 in bits 9..17)
            0x25 << 25 | 1 << 17 | 1 << 9 | (128 + 4),
            vop1(0x001, 2, 128 + 1),
            // buffer_store_dword v2, v1, s[8:11], 0 offen
            0x38 << 26 | 0x1C << 18 | 1 << 12,
            0x80 << 24 | (8 >> 2) << 16 | 2 << 8 | 1,
        ];
        let shader = build_two_view_cs(&body);
        let mut wrong = Vec::new();
        let mut ran = Vec::new();
        let mut skipped = Vec::new();
        for (backend, warp) in [("hardware", false), ("WARP", true)] {
            let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
            let host = match checked_device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("{backend}: no device: {e}");
                    skipped.push(format!("{backend}: no device: {e}"));
                    continue;
                }
            };
            // (what the debug layer said of making the device, such as CheckFeatureSupport being
            // superseded under the Agility SDK, is not this program's)
            clear_debug_messages(&host);
            // (WARP's waves are not of 32 lanes: a pipeline that keeps the console's wave of 32
            // is refused there)
            if let Err(e) = host.compute_pipeline(&shader) {
                eprintln!("{backend}: no pipeline: {e}");
                skipped.push(format!("{backend}: no pipeline: {e}"));
                continue;
            }
            let got = run_two_views(&host, &shader);
            let messages = match debug_messages(&host) {
                Ok(messages) => messages,
                Err(e) if gbv => panic!("{backend}: LARP_TEST_GBV: {e}"),
                Err(_) => Vec::new(),
            };
            for (severity, m) in messages {
                eprintln!("{backend} debug layer ({severity}): {m}");
                if gbv && severity <= 2 {
                    wrong.push(format!("{backend}: debug layer message of severity {severity}: {m}"));
                }
            }
            ran.push(backend);
            let words = match got {
                Ok(words) => words,
                Err(e) => panic!("{backend}: {e}"),
            };
            let by: Vec<char> = (0..32)
                .map(|lane| match (words[lane + 1], words[64 + lane + 1]) {
                    (0, 1) => 'B',
                    (1, 0) => 'A',
                    (0, 0) => '-',
                    _ => '?',
                })
                .collect();
            let by: String = by.into_iter().collect();
            eprintln!("{backend}: lanes 0..31 stored through {by}");
            if by != "B".repeat(32) {
                wrong.push(format!("{backend}: a lane that skipped the region stored through another view: {by}"));
            }
        }
        if gbv {
            assert!(ran.contains(&"hardware"), "LARP_TEST_GBV: the hardware backend did not run ({})", skipped.join("; "));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// MUBUF `buffer_atomic_add` (0x32) or `buffer_atomic_cmpswap` (0x31)
    /// `vdata, vaddr, s[srsrc:srsrc+3], 0 [idxen]`, returning the memory's
    /// value with `glc`.
    const fn buffer_atomic(op: u8, vdata: u8, vaddr: u8, srsrc: u8, idxen: bool, glc: bool) -> [u32; 2] {
        let [w0, w1] = mubuf(op, vdata, vaddr, srsrc, idxen, 0);
        [w0 | (glc as u32) << 14, w1]
    }

    /// A buffer atomic (`op`) through a view picked from the heap, at
    /// element 1 of the slot in root constant 3, or at byte 0 of the
    /// table's raw view (`heap` false): the `dx.op` calls and handles it
    /// emits.
    fn atomic_ops(op: u8, heap: bool) -> Vec<String> {
        // s7 = 0 (the heap's high dword), v5 = 1 (the element), v0 = 7, v1 = 3.
        let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 129), vop1(0x001, 0, 135), vop1(0x001, 1, 131)];
        let srsrc = if heap {
            body.extend(s_load_dwordx4_at(12, 6, 3));
            12
        } else {
            8
        };
        body.extend(buffer_atomic(op, 0, 5, srsrc, heap, true));
        let (_, ops) = super::super::shader::recording(|| build_cs(&body, heap));
        ops
    }

    fn after<'a>(ops: &'a [String], handle: &str) -> Vec<&'a str> {
        let at = ops.iter().position(|o| o == handle).unwrap_or_else(|| panic!("no {handle} in {ops:?}"));
        ops[at + 1..].iter().map(String::as_str).collect()
    }

    /// An atomic through a view the program picks from the heap is a typed
    /// one at the element where the host's table marks the slot's view as
    /// one of a 32-bit integer format (a typed view on the host, unsigned
    /// or signed as the table says), raw
    /// elsewhere; one through the table's view stays raw alone.
    #[test]
    fn heap_atomics_go_typed_through_integer_views_and_raw_elsewhere() {
        for (op, name) in [(0x32, "atomicBinOp.i32"), (0x31, "atomicCompareExchange.i32")] {
            let ops = atomic_ops(op, true);
            for handle in ["handle 0x100a 0x105", "handle 0x100a 0x104"] {
                let typed = after(&ops, handle);
                assert_eq!(typed.iter().find(|o| o.starts_with("atomic")), Some(&name), "{handle}: {ops:?}");
            }
            assert_eq!(ops.iter().filter(|o| *o == name).count(), 3, "two typed and a raw {name}: {ops:?}");
            assert!(ops.iter().any(|o| o == "handle 0x100b 0x0"), "the raw handle: {ops:?}");

            let ops = atomic_ops(op, false);
            assert!(!ops.iter().any(|o| o.starts_with("handle 0x100a")), "no typed handle: {ops:?}");
            assert_eq!(ops.iter().filter(|o| *o == name).count(), 1, "{ops:?}");
        }
    }

    #[test]
    fn scoped_reachability_witness() {
        let plain: Vec<u32> = Vec::new();
        let skip32 = per_lane_skip();
        let skip64 = per_lane_skip64();
        // `v_mbcnt_lo_u32_b32 v1, -1, 0`: crosses 32-lane halves so wave64>32 on a
        // wave32 host enters split-wave lowering and calls `own_bits::find`.
        let cross_half = [0xD765_0001u32, 193 | (128 << 9)];
        let mut saw_own_positive = false;
        for wave64 in [false, true] {
            let skip = if wave64 { &skip64 } else { &skip32 };
            let bodies: [(&str, &[u32]); 3] = [
                ("plain", &plain),
                ("per_lane_skip", skip),
                ("cross_half", &cross_half),
            ];
            for threads in [32u32, 64, 128] {
                for host_wave32 in [false, true] {
                    for (label, body) in bodies {
                        super::super::own_bits::FIND_HITS.set(0);
                        super::super::alike::FIND_HITS.set(0);
                        lower::rayquery::SYNTHETIC_HITS.set(0);
                        let was = lower::TEST_HOST_WAVE32.replace(Some(host_wave32));
                        let _ = build_cs_with(body, false, [threads, 1, 1], wave64, true);
                        lower::TEST_HOST_WAVE32.set(was);

                        let program = NativeProgram {
                            stage: HwStage::Cs,
                            wave64,
                            vgprs: 8,
                            layout: Vec::new(),
                            used: Vec::new(),
                            io: StageIo::Cs(ComputeIo { rsrc2: 0, threads: [threads, 1, 1] }),
                            code: Vec::new(),
                        };
                        let gate13 = super::super::by_hash::tag13_gate(&program, host_wave32);
                        let own_hits = super::super::own_bits::FIND_HITS.get();
                        let alike_hits = super::super::alike::FIND_HITS.get();
                        let syn_hits = lower::rayquery::SYNTHETIC_HITS.get();
                        assert!(
                            own_hits == 0 || gate13,
                            "own_bits ran without tag 13 gate ({label}, wave64={wave64}, threads={threads}, host32={host_wave32})"
                        );
                        if own_hits > 0 {
                            saw_own_positive = true;
                        }
                        assert_eq!(alike_hits, 0, "alike ran for unlisted shader");
                        assert_eq!(syn_hits, 0, "synthetic ran for unlisted shader");
                    }
                }
            }
        }
        assert!(saw_own_positive, "expected at least one wave64>32 on wave32-host case to run own_bits::find");
    }

    /// `v_cvt_f16_f32` (to nearest even) through the emitter, on the hardware adapter and
    /// WARP: the conversion-free lowering (`lower.rs` `f16_bits_rne`) gives the bits of its
    /// CPU model (which `rne_tests` holds to the bit path) for every f16 tie and its
    /// neighbours over a stride of halves, both signs, the denormal, overflow and FTZ
    /// edges, infinity and NaN payloads.
    #[test]
    fn f16_narrowing_to_nearest_even_matches_its_model_on_the_gpu() {
        let mut inputs = vec![
            0x0000_0000, 0x0000_0001, 0x007F_FFFF, 0x0080_0000, 0x3300_0000, 0x3300_0001,
            0x3380_0000, 0x387F_E000, 0x387F_F000, 0x3880_0000, 0x3F80_0000, 0x477F_E000,
            0x477F_EFFF, 0x477F_F000, 0x4780_0000, 0x7F7F_FFFF, 0x7F80_0000, 0x7F80_0001,
            0x7FC0_0000, 0x7FBF_E000, 0x7FFF_FFFF, 0x7FA0_2000,
        ];
        for h in (0u32..0x7C00).step_by(37).chain([0x3FF, 0x400, 0x7BFF]) {
            // The f32 value of half h and the tie above it, with their f32 neighbours.
            let v = if h < 0x400 {
                (h as f32 * 2f32.powi(-24)).to_bits()
            } else {
                (h & 0x3FF | 0x400) << 13 & 0x7F_FFFF | ((h >> 10) + 112) << 23
            };
            let tie = ((f32::from_bits(v) as f64 + 2f64.powi(((h >> 10).max(1) as i32) - 25)) as f32).to_bits();
            for b in [v, tie] {
                inputs.extend([b.wrapping_sub(1), b, b + 1]);
            }
        }
        let inputs: Vec<u32> = inputs.iter().flat_map(|&x| [x, x | 0x8000_0000]).collect();
        let cases: Vec<[u32; 4]> = inputs.iter().map(|&x| [x, 0, 0, 0]).collect();
        let shader = build_valu_cs(&[vop1(0x0A, 0, vgpr(1))]);
        let mut wrong = Vec::new();
        run_cases(&shader, &cases, |label, [x, ..], got| {
            let want = crate::emit::lower::f16_bits_rne_model(x, false);
            if got & 0xFFFF != want && wrong.len() < 20 {
                wrong.push(format!("{label}: {x:#010x} -> {:#06x}, want {want:#06x}", got & 0xFFFF));
            }
        });
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Shader-level differential equivalence tests for `opt::FINITE_MUL` on both
    /// the host GPU and WARP: translates real GFX10 compute shaders with
    /// `FINITE_MUL` disabled vs enabled and verifies bit-for-bit identical
    /// outputs across `0 * Inf`, `0 * NaN`, `-0.0`, subnormals, finite values,
    /// and control-flow merges (`Phi`).
    #[test]
    fn finite_mul_matches_baseline_bit_for_bit_on_gpu() {
        use super::super::{bitcode::opt, with_shader_opt};

        const fn vop3(op: u32, vdst: u8, clamp: bool, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
            let w0 = (0xD5u32 << 24)
                | ((op & 0x3FF) << 16)
                | ((clamp as u32) << 15)
                | (vdst as u32);
            let w1 = (src0 as u32 & 0x1FF)
                | ((src1 as u32 & 0x1FF) << 9)
                | ((src2 as u32 & 0x1FF) << 18);
            [w0, w1]
        }
        const fn vop2(op: u32, vdst: u8, src0: u16, vsrc1: u8) -> u32 {
            ((op & 0x3F) << 25) | ((vdst as u32) << 17) | ((vsrc1 as u32) << 9) | (src0 as u32 & 0x1FF)
        }

        let cases: &[[u32; 4]] = &[
            [0x0000_0000, 0x7F80_0000, 0, 0], // (+0.0, +Inf)
            [0x0000_0000, 0xFF80_0000, 0, 0], // (+0.0, -Inf)
            [0x0000_0000, 0x7FC0_0000, 0, 0], // (+0.0, qNaN)
            [0x8000_0000, 0x7F80_0000, 0, 0], // (-0.0, +Inf)
            [0x8000_0000, 0x4000_0000, 0, 0], // (-0.0, +2.0) -> legacy_mul must give +0.0
            [0x0000_0000, 0xC000_0000, 0, 0], // (+0.0, -2.0) -> legacy_mul must give +0.0
            [0x3F00_0000, 0x7F80_0000, 0, 0], // (0.5, +Inf)
            [0x3F00_0000, 0x7FC0_0000, 0, 0], // (0.5, qNaN)
            [0x3F80_0000, 0x8000_0000, 0, 0], // (1.0, -0.0)
            [0xBF80_0000, 0xBF00_0000, 0, 0], // (-1.0, -0.5)
            [0x0000_0001, 0x7F80_0000, 0, 0], // (f32 subnormal, +Inf)
            [0x3F00_0000, 0x3E80_0000, 1, 0], // (0.5, 0.25, branch=1)
            [0x0000_0000, 0x7F80_0000, 1, 0], // (+0.0, +Inf, branch=1)
        ];

        let mut s1 = Vec::new();
        s1.extend(vop3(0x103, 3, true, vgpr(1), 128, 0));
        s1.extend(vop3(0x103, 4, true, vgpr(2), 128, 0));
        s1.push(vop2(0x07, 0, vgpr(3), 4));

        let mut s2 = Vec::new();
        s2.extend(vop3(0x103, 3, true, vgpr(1), 128, 0));
        s2.extend(vop3(0x140, 0, false, vgpr(3), vgpr(2), 242));

        let s3 = vec![vop2(0x07, 0, vgpr(1), 2)];

        let mut s4 = Vec::new();
        s4.push(vop1(0x002, 0, vgpr(3)));
        s4.push(0xBF00_0000 | (128u32 << 8));
        s4.push(0xBF85_0002);
        s4.push(vop1(0x001, 4, vgpr(2)));
        s4.push(0xBF82_0002);
        s4.extend(vop3(0x103, 4, true, vgpr(1), 128, 0));
        s4.push(vop2(0x07, 0, vgpr(4), 1));

        for (name, body, expect_smaller) in [
            ("both_saturate", s1, true),
            ("one_sided_mad", s2, true),
            ("unknown_unknown", s3, false),
            ("phi_merge", s4, false),
        ] {
            let base_sh = with_shader_opt(opt::ALL & !opt::FINITE_MUL, || build_valu_cs(&body));
            let opt_sh = with_shader_opt(opt::ALL, || build_valu_cs(&body));
            if expect_smaller {
                assert!(
                    opt_sh.dxil.len() < base_sh.dxil.len(),
                    "{name}: FINITE_MUL DXIL ({}) should be smaller than baseline ({})",
                    opt_sh.dxil.len(),
                    base_sh.dxil.len()
                );
            }
            let mut base_out: Vec<(String, [u32; 4], u32)> = Vec::new();
            run_cases(&base_sh, cases, |backend, case, got| {
                base_out.push((backend.to_string(), case, got));
            });
            let mut idx = 0usize;
            run_cases(&opt_sh, cases, |backend, case, got| {
                let (ref b2, c2, want) = base_out[idx];
                idx += 1;
                assert_eq!(backend, b2);
                assert_eq!(case, c2);
                let both_nan = f32::from_bits(got).is_nan() && f32::from_bits(want).is_nan();
                assert!(
                    got == want || both_nan,
                    "{name} ({backend}): mismatch on ({:#010x}, {:#010x}, {}): got {got:#010x}, want {want:#010x}",
                    case[0], case[1], case[2]
                );
            });
        }
    }

    /// `opt::LEGACY_SIGN` on the host GPU and WARP: `v_mul_legacy_f32` by a constant
    /// of either sign and many magnitudes, and by a computed factor in [1, 2] and
    /// [-2, -1], translated with the rewrite and without, give the same bits for
    /// zeros of both signs, denormals of both signs, the smallest and largest
    /// normals, products that underflow to a signed zero, infinities and NaNs.
    #[test]
    fn legacy_sign_matches_the_guard_bit_for_bit_on_gpu() {
        use super::super::{bitcode::opt, with_shader_opt};

        const fn vop2(op: u32, vdst: u8, src0: u16, vsrc1: u8) -> u32 {
            ((op & 0x3F) << 25) | ((vdst as u32) << 17) | ((vsrc1 as u32) << 9) | (src0 as u32 & 0x1FF)
        }
        const fn vop3(op: u32, vdst: u8, clamp: bool, src0: u16, src1: u16) -> [u32; 2] {
            [
                (0xD5u32 << 24) | ((op & 0x3FF) << 16) | ((clamp as u32) << 15) | (vdst as u32),
                (src0 as u32 & 0x1FF) | ((src1 as u32 & 0x1FF) << 9),
            ]
        }
        let mut xs = Vec::new();
        for bits in [
            0x0000_0000u32, 0x0000_0001, 0x0040_0000, 0x007F_FFFF, 0x0080_0000, 0x0080_0001,
            0x0C00_0000, 0x0D80_0001, 0x3E80_0000, 0x3F80_0000, 0x3FC0_0000, 0x4B7F_FFFF,
            0x7F7F_FFFF, 0x7F80_0000, 0x7F80_0001, 0x7FC0_0000, 0x7FFF_FFFF,
        ] {
            xs.extend([bits, bits | 0x8000_0000]);
        }
        // A stride over every exponent: products that round, underflow and overflow.
        xs.extend((0..=u32::MAX).step_by(0x00F0_0F0F));
        // v1 = x; v2 = the factor's input for the computed factors (0, 0.3, 1, -5, NaN).
        let cases: Vec<[u32; 4]> = xs
            .iter()
            .flat_map(|&x| [0u32, 0x3E99_999A, 0x3F80_0000, 0xC0A0_0000, 0x7FC0_0000].map(|y| [x, y, 0, 0]))
            .collect();

        let mut bodies: Vec<(String, Vec<u32>)> = Vec::new();
        for k in [
            2.0f32, 255.0, 1.0, 0.5, 0.25, 0.031_25, 0.299_999_99, 1.0e-30, f32::MIN_POSITIVE, f32::MAX,
            -0.5, -255.0, -1.0e-30, -f32::MIN_POSITIVE, -f32::MAX,
        ] {
            // v_mul_legacy_f32 v0, k, v1 (and with the factors swapped).
            bodies.push((format!("k {k:e}"), vec![vop2(0x07, 0, 255, 1), k.to_bits()]));
            // v_mov_b32 v0, k, then v_mul_legacy_f32 v0, v1, v0.
            bodies.push((format!("k {k:e} second"), vec![vop1(0x01, 0, 255), k.to_bits(), vop2(0x07, 0, vgpr(1), 0)]));
        }
        // v3 = exp2(saturate(v2)), in [1, 2]; v4 = 0 - v3, in [-2, -1].
        let mut pos = Vec::new();
        pos.extend(vop3(0x103, 3, true, vgpr(2), 128));
        pos.push(vop1(0x25, 3, vgpr(3)));
        let mut neg = pos.clone();
        neg.push(vop2(0x04, 4, 128, 3));
        pos.push(vop2(0x07, 0, vgpr(1), 3));
        neg.push(vop2(0x07, 0, vgpr(1), 4));
        bodies.push(("exp2(saturate) factor".into(), pos));
        bodies.push(("-exp2(saturate) factor".into(), neg));

        for (name, body) in bodies {
            let base_sh = with_shader_opt(opt::ALL & !opt::LEGACY_SIGN, || build_valu_cs(&body));
            let new_sh = with_shader_opt(opt::ALL, || build_valu_cs(&body));
            // The rewrite happened (a negated factor adds a constant, so the size can grow).
            assert_ne!(new_sh.dxil, base_sh.dxil, "{name}: LEGACY_SIGN changed nothing");
            let mut want = Vec::new();
            run_cases(&base_sh, &cases, |backend, _, got| want.push((backend.to_string(), got)));
            let mut at = 0;
            let mut wrong = Vec::new();
            run_cases(&new_sh, &cases, |backend, case, got| {
                let (ref b, w) = want[at];
                at += 1;
                assert_eq!(backend, b);
                let both_nan = f32::from_bits(got).is_nan() && f32::from_bits(w).is_nan();
                if got != w && !both_nan && wrong.len() < 20 {
                    wrong.push(format!("{name} ({backend}): x {:#010x} y {:#010x}: got {got:#010x}, guard {w:#010x}", case[0], case[1]));
                }
            });
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        }
    }

    /// Timing, not a check (`--ignored`, hardware only): `v_mul_legacy_f32`'s guard
    /// as larp emits it (`fcmp oeq a, 0 | fcmp oeq b, 0`, select `+0 : a*b`) vs a
    /// plain `fmul` and `a*b + 0.0`, in 8 pairs of dependent chains per thread
    /// over enough threads to fill the card. HLSL compiled by `DXC`; prints the
    /// GPU time per mode from timestamp queries (median of the repeats).
    #[test]
    #[ignore]
    fn legacy_guard_cost_microbenchmark() {
        const SRC: &str = r#"
#define RS "RootFlags(0), UAV(u0)"
RWByteAddressBuffer buf : register(u0);
static float z;
float op(float a, float b) {
    precise float p = a * b;
#if MODE == 0
    return p;
#elif MODE == 1
    return select(or(a == 0.0f, b == 0.0f), 0.0f, p);
#elif MODE == 2
    return select(a == 0.0f, 0.0f, select(b == 0.0f, z, p));
#elif MODE == 3
    return select(min(abs(a), abs(b)) == 0.0f, 0.0f, p);
#elif MODE == 4
    return select(a == 0.0f, 0.0f, p);
#elif MODE == 5
    precise float a0 = a + 0.0f;
    precise float q = a0 * b;
    return q;
#else
    precise float q = p + 0.0f;
    return q;
#endif
}
[RootSignature(RS)]
[numthreads(256, 1, 1)]
void main(uint id : SV_DispatchThreadID) {
#define LD(k) float x##k = asfloat(buf.Load(4 * k)); float y##k = asfloat(buf.Load(32 + 4 * k));
    LD(0) LD(1) LD(2) LD(3) LD(4) LD(5) LD(6) LD(7)
    uint n = buf.Load(64); z = asfloat(buf.Load(68));
#define STEP(k) x##k = op(x##k, y##k); y##k = op(y##k, x##k);
    for (uint i = 0; i < n; i++) {
        STEP(0) STEP(1) STEP(2) STEP(3) STEP(4) STEP(5) STEP(6) STEP(7)
    }
    float s = x0 + y0 + x1 + y1 + x2 + y2 + x3 + y3 + x4 + y4 + x5 + y5 + x6 + y6 + x7 + y7;
    if (s == 12345.678f) buf.Store(128 + 4 * (id & 63), asuint(s));
}
"#;
        let dxc = std::env::var("DXC").expect("DXC: path of dxc.exe");
        let dir = std::env::temp_dir().join(format!("larp-legacy-bench-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hlsl = dir.join("bench.hlsl");
        std::fs::write(&hlsl, SRC).unwrap();
        let compile = |mode: u32| -> Vec<u8> {
            let out = dir.join(format!("bench{mode}.dxil"));
            let st = std::process::Command::new(&dxc)
                .args(["-T", "cs_6_6", "-E", "main", "-HV", "2021", "-O3", "-Gis", &format!("-DMODE={mode}"), "-Fo"])
                .arg(&out)
                .arg(&hlsl)
                .status()
                .expect("run dxc");
            assert!(st.success(), "dxc failed for mode {mode}");
            std::fs::read(out).unwrap()
        };
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("hardware device");
        let device = &host.device;
        let iters: u32 = std::env::var("LARP_BENCH_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(4096);
        let groups: u32 = std::env::var("LARP_BENCH_GROUPS").ok().and_then(|v| v.parse().ok()).unwrap_or(80 * 32);
        let repeats = 9usize;
        let ops = f64::from(groups) * 256.0 * f64::from(iters) * 16.0;
        // SAFETY: D3D12 calls on live objects; everything outlives the waited-for work.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let freq = queue.GetTimestampFrequency().unwrap() as f64;
            let data = buffer(device, 256, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut init = [0u32; 64];
            for w in init.iter_mut().take(16) {
                *w = 1.0f32.to_bits();
            }
            init[16] = iters;
            let bytes: Vec<u8> = init.iter().flat_map(|w| w.to_le_bytes()).collect();
            let up = uploaded(device, &bytes).unwrap();
            let qheap: ID3D12QueryHeap = {
                let mut q: Option<ID3D12QueryHeap> = None;
                device
                    .CreateQueryHeap(
                        &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * repeats as u32, NodeMask: 0 },
                        &mut q,
                    )
                    .unwrap();
                q.unwrap()
            };
            let back = buffer(device, 16 * repeats as u64, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let mut fence_value = 0u64;
            let mut first = true;
            for mode in [0u32, 1, 2, 3, 4, 5, 6, 0, 1, 2, 3, 4, 5, 6] {
                let dxil = compile(mode);
                let root: ID3D12RootSignature = device.CreateRootSignature(0, &dxil).unwrap();
                let pso = host.compute_pipeline_with(&root, &dxil).unwrap();
                let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
                if first {
                    list.CopyBufferRegion(&data, 0, &up, 0, 256);
                    list.ResourceBarrier(&[transition(&data, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
                    first = false;
                }
                list.SetComputeRootSignature(&root);
                list.SetPipelineState(&pso);
                list.SetComputeRootUnorderedAccessView(0, data.GetGPUVirtualAddress());
                // Warm-up (clocks up), then the timed repeats.
                list.Dispatch(groups, 1, 1);
                list.Dispatch(groups, 1, 1);
                for r in 0..repeats as u32 {
                    let uav = D3D12_RESOURCE_BARRIER {
                        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                        Anonymous: D3D12_RESOURCE_BARRIER_0 {
                            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::transmute_copy(&data) }),
                        },
                    };
                    list.ResourceBarrier(&[uav]);
                    list.EndQuery(&qheap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * r);
                    list.Dispatch(groups, 1, 1);
                    list.EndQuery(&qheap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * r + 1);
                }
                list.ResolveQueryData(&qheap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2 * repeats as u32, &back, 0);
                list.Close().unwrap();
                queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                fence_value += 1;
                queue.Signal(&fence, fence_value).unwrap();
                let start = std::time::Instant::now();
                while fence.GetCompletedValue() < fence_value {
                    assert!(device.GetDeviceRemovedReason().is_ok(), "device removed");
                    assert!(start.elapsed().as_secs() < 120, "timed out");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                let mut p = std::ptr::null_mut();
                back.Map(0, None, Some(&mut p)).unwrap();
                let ts = std::slice::from_raw_parts(p.cast::<u64>(), 2 * repeats);
                let mut ms: Vec<f64> = (0..repeats).map(|r| (ts[2 * r + 1] - ts[2 * r]) as f64 / freq * 1e3).collect();
                back.Unmap(0, None);
                ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let med = ms[repeats / 2];
                let name = ["fmul", "or guard", "nested sel", "min-abs", "single", "(a+0)*b", "a*b+0"][mode as usize];
                println!(
                    "BENCH mode {mode} {name:12} median {med:8.3} ms (min {:.3}, max {:.3})  {:.4} ns/op-per-card  {:.1} Gop/s  ({} iters x {} groups x 256 x 16 ops)",
                    ms[0], ms[repeats - 1], med * 1e6 / ops, ops / (med * 1e6), iters, groups
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// VOPC `op vcc_lo, src0, v<vsrc1>` (64-bit compares read `src0` and `vsrc1` as pairs).
    const fn vopc(op: u32, src0: u16, vsrc1: u8) -> u32 {
        0x7C00_0000 | op << 17 | (vsrc1 as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    /// VOP1 `v_mov_b32 v7, 1` then VOP2 `v_cndmask_b32 v0, 0, v7, vcc_lo`: v0 = the lane's
    /// bit of vcc.
    fn vcc_to_v0() -> [u32; 2] {
        [vop1(0x001, 7, 129), (0x01 << 25) | (7 << 9) | 128]
    }

    /// `LARP_I64_COMPARE_DWORDS` (an AMD switch, on here): every 64-bit integer compare, dword
    /// by dword, gives what one 64-bit compare gives, on the hardware adapter and WARP, also
    /// where the operands share a dword (`v[1:2]` against `v[2:3]`); off, the same.
    #[test]
    fn i64_compares_dword_by_dword_are_exact() {
        // (VOPC op, name, the model)
        let ops: [(u32, &str, fn(u64, u64) -> bool); 12] = [
            (0xe1, "lt_u64", |a, b| a < b),
            (0xe2, "eq_u64", |a, b| a == b),
            (0xe3, "le_u64", |a, b| a <= b),
            (0xe4, "gt_u64", |a, b| a > b),
            (0xe5, "ne_u64", |a, b| a != b),
            (0xe6, "ge_u64", |a, b| a >= b),
            (0xa1, "lt_i64", |a, b| (a as i64) < (b as i64)),
            (0xa2, "eq_i64", |a, b| a == b),
            (0xa3, "le_i64", |a, b| (a as i64) <= (b as i64)),
            (0xa4, "gt_i64", |a, b| (a as i64) > (b as i64)),
            (0xa5, "ne_i64", |a, b| a != b),
            (0xa6, "ge_i64", |a, b| (a as i64) >= (b as i64)),
        ];
        let words = [0u32, 1, 2, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0001, 0xFFFF_FFFE, 0xFFFF_FFFF];
        let mut cases = Vec::new();
        for &a in &words {
            for &b in &words {
                cases.push([a, b, b, a]);
                cases.push([a, b, a, b ^ 1]);
                cases.push([b, a, a, a]);
            }
        }
        for (op, name, model) in ops {
            // (b: v[3:4], apart; v[2:3], sharing v2 with a)
            for (shared, b_reg) in [(false, 3u8), (true, 2)] {
                let mut body = vec![vopc(op, vgpr(1), b_reg)];
                body.extend(vcc_to_v0());
                for amd in [true, false] {
                    let shader = super::super::with_amd_windows(amd, || build_valu_cs(&body));
                    run_cases(&shader, &cases, |backend, c, got| {
                        let a = u64::from(c[0]) | u64::from(c[1]) << 32;
                        let b = if shared {
                            u64::from(c[1]) | u64::from(c[2]) << 32
                        } else {
                            u64::from(c[2]) | u64::from(c[3]) << 32
                        };
                        assert_eq!(
                            got,
                            u32::from(model(a, b)),
                            "{backend}: v_cmp_{name} {a:#x}, {b:#x} (shared {shared}, AMD forms {amd})"
                        );
                    });
                }
            }
        }
    }

    /// `LARP_MAD64_CARRY_DWORDS` (an AMD switch, on here): the carry out of `v_mad_u64_u32`
    /// compared dword by dword is the carry of `a * b + c`, on the hardware adapter and WARP,
    /// also where the addend shares a register with the second factor (`v[2:3]`); off, the
    /// same.
    #[test]
    fn mad64_carry_dword_by_dword_is_exact() {
        /// VOP3B `v_mad_u64_u32 v[5:6], vcc_lo, src0, src1, src2`.
        const fn mad_u64_u32(src0: u16, src1: u16, src2: u16) -> [u32; 2] {
            [0xD400_0000 | 0x176 << 16 | VCC_LO << 8 | 5, src0 as u32 | (src1 as u32) << 9 | (src2 as u32) << 18]
        }
        let words = [0u32, 1, 2, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFE, 0xFFFF_FFFF];
        let mut cases = Vec::new();
        for &a in &words {
            for &b in &words {
                for &c in &[0u32, 1, 0xFFFF_FFFF] {
                    cases.push([a, b, c, 0xFFFF_FFFF]);
                    cases.push([a, b, 0xFFFF_FFFF, c]);
                }
            }
        }
        for (shared, c_reg) in [(false, 3u8), (true, 2)] {
            let mut body = mad_u64_u32(vgpr(1), vgpr(2), vgpr(c_reg)).to_vec();
            body.extend(vcc_to_v0());
            for amd in [true, false] {
                let shader = super::super::with_amd_windows(amd, || build_valu_cs(&body));
                run_cases(&shader, &cases, |backend, w, got| {
                    let (a, b) = (u128::from(w[0]), u128::from(w[1]));
                    let c = if shared {
                        u128::from(w[1]) | u128::from(w[2]) << 32
                    } else {
                        u128::from(w[2]) | u128::from(w[3]) << 32
                    };
                    let carry = u32::from((a * b + c) >> 64 != 0);
                    assert_eq!(got, carry, "{backend}: {a:#x} * {b:#x} + {c:#x} (shared {shared}, AMD forms {amd})");
                });
            }
        }
    }

    // From upstream c35dbc4c (#6131, lysergia25): the GPU exchange tests are left out (they need
    // upstream's test harness).
    /// A loop each lane leaves on its own. It reads a dword of group memory and adds to another
    /// one, like the slot ring of CS_Emit_Dynamic_Model_Skinned (ae0deeafe219c15c) at
    /// 0x1c00-0x1c5c. The first round skips the loop's head, and a lane leaves when the dword it
    /// read is below the one its add found.
    fn slot_ring_loop() -> Vec<u32> {
        let mut body = vec![
            vop1(0x001, 5, 128), // v_mov_b32 v5, 0
            0xBE8E_047E,         // s_mov_b64 s[14:15], exec
            0xBE8C_047E,         // s_mov_b64 s[12:13], exec
            0xBF82_0001,         // s_branch past the head
            0x87FE_0C00,         // head: s_and_b64 exec, s[0:1], s[12:13]
        ];
        body.extend([0xD8D8_0014, 0x0600_0005]); // ds_read_b32 v6, v5 offset:20
        body.extend([0xD880_0040, 0x0700_0005]); // ds_add_rtn_u32 v7, v5, v0 offset:64
        let below = 0x7C00_0000 | 0xC1 << 17 | 7 << 9 | vgpr(6) as u32;
        body.extend([
            0xBF8C_C07F,             // s_waitcnt lgkmcnt(0)
            below,                   // v_cmp_lt_u32 vcc, v6, v7
            s_and_saveexec_vcc64(0), // s_and_saveexec_b64 s[0:1], vcc
            0x8A8C_7E0C,             // s_andn2_b64 s[12:13], s[12:13], exec
            0xBF85_FFF6,             // s_cbranch_scc1 head
            0xBEFE_040E,             // s_mov_b64 exec, s[14:15]
        ]);
        body
    }

    /// [`slot_ring_loop`] in a group of 64 lanes with 68 bytes of group memory. With `emitted`,
    /// `emit` builds it and tries its forms. Without, it is lowered once.
    fn slot_ring(emitted: bool) -> HostShader {
        let body = slot_ring_loop();
        build_cs_lds(
            &body,
            false,
            [64, 1, 1],
            true,
            emitted,
            None,
            68,
            |_| {},
        )
    }

    /// [`slot_ring_loop`] in a group of one console wave on a host of 32-lane waves. Lowered once
    /// as two host waves, the loop keeps a barrier for each access inside it. `emit` takes the
    /// program as lane pairs instead, so the group is one host wave and makes no LDS meeting.
    #[test]
    fn group_memory_in_a_loop_each_lane_leaves_on_its_own_takes_lane_pairs() {
        let was = lower::TEST_HOST_WAVE32.replace(Some(true));
        lower::take_loop_barriers();
        let split = slot_ring(false);
        let kept = lower::take_loop_barriers();
        let paired = slot_ring(true);
        lower::TEST_HOST_WAVE32.set(was);
        let meetings = split.lds_meetings;
        assert!(kept, "split meetings {meetings:?}");
        assert!(meetings[0] > 0, "split meetings {meetings:?}");
        assert_eq!(paired.lds_meetings, [0, 0]);
    }

    /// LDS accesses outside the program's memory, as the console does them (`LARP_LDS_BOUNDS`,
    /// on by default; 512 bytes, one allocation granule): reads give 0, writes are dropped and touch nothing a later read sees, a
    /// two-dword read that runs past the end gives the dword inside and 0. Inputs: `v1` a write's
    /// byte address, `v2` its data, `v3` the place read, `v4` a mark written there first.
    #[test]
    fn group_memory_outside_the_program_reads_zero_and_drops_writes() {
        const WAIT: u32 = 0xBF8C_C07F; // s_waitcnt lgkmcnt(0)
        let ds = |op: u32, addr: u8, data: u8, vdst: u8| -> [u32; 2] {
            [0xD800_0000 | op << 18, u32::from(addr) | u32::from(data) << 8 | u32::from(vdst) << 24]
        };
        let (write_b32, read_b32, read_b64) = (0x0D, 0x36, 0x76);
        // (the hardware adapter only: WARP refuses this program's pipeline, with the bounds
        // off as well, "The parameter is incorrect")
        let on_card = |shader: &HostShader, inputs: &[[u32; 4]], mut check: Box<dyn FnMut(&str, [u32; 4], u32) + '_>| {
            let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let Ok(host) = device(false) else {
                eprintln!("no SM 6.6 hardware device; skipped");
                return;
            };
            let got = run(&host, shader, inputs, None).unwrap_or_else(|e| panic!("hardware: {e}"));
            for (case, got) in inputs.iter().zip(got) {
                check("hardware", *case, got);
            }
        };
        let mut one = Vec::new();
        one.extend(ds(write_b32, 3, 4, 0)); // ds_write_b32 v3, v4 (the mark)
        one.push(WAIT);
        one.extend(ds(write_b32, 1, 2, 0)); // ds_write_b32 v1, v2
        one.push(WAIT);
        one.extend(ds(read_b32, 3, 0, 0)); // ds_read_b32 v0, v3
        one.push(WAIT);
        let shader = build_cs_lds(&one, false, [1, 1, 1], false, false, None, 512, |_| {});
        let mark = 0x1111;
        let cases: [([u32; 4], u32); 9] = [
            ([0, 7, 0, mark], 7),
            ([4, 7, 0, mark], mark),
            ([508, 9, 508, mark], 9),
            ([512, 7, 0, mark], mark),
            ([512, 7, 512, mark], 0),
            ([516, 7, 512, mark], 0),
            ([1600, 7, 1600, mark], 0),
            ([512, 7, 508, mark], mark),
            ([0x7FFF_FFFC, 7, 0x7FFF_FFFC, mark], 0),
        ];
        let inputs: Vec<[u32; 4]> = cases.iter().map(|c| c.0).collect();
        on_card(&shader, &inputs, Box::new(|backend, case, got| {
            let want = cases.iter().find(|c| c.0 == case).map(|c| c.1).unwrap_or_default();
            assert_eq!(got, want, "{backend}: write {:#x} <- {:#x}, read {:#x}", case[0], case[1], case[2]);
        }));
        for (dword, wants) in [(5u8, [(508u32, mark), (512, 0), (504, mark)]), (6, [(508, 0), (512, 0), (500, 0)])] {
            let mut two = Vec::new();
            two.extend(ds(write_b32, 3, 4, 0)); // ds_write_b32 v3, v4
            two.extend(ds(write_b32, 1, 2, 0)); // ds_write_b32 v1, v2
            two.push(WAIT);
            two.extend(ds(read_b64, 3, 0, 5)); // ds_read_b64 v[5:6], v3
            two.push(WAIT);
            two.push(vop1(0x001, 0, vgpr(dword))); // v_mov_b32 v0, v5 or v6
            let shader = build_cs_lds(&two, false, [1, 1, 1], false, false, None, 512, |_| {});
            // (v1/v2 write 0 at the dword after the mark, so that dword is known inside)
            let inputs: Vec<[u32; 4]> = wants.iter().map(|&(at, _)| [at + 4, 0, at, mark]).collect();
            on_card(&shader, &inputs, Box::new(|backend, case, got| {
                let want = wants.iter().find(|w| w.0 == case[2]).map(|w| w.1).unwrap_or_default();
                assert_eq!(got, want, "{backend}: v{dword} of a two-dword read at {:#x}", case[2]);
            }));
        }
    }

    /// Through `emit` on a host of 32-lane waves, lane pairs are taken only for the shape above:
    /// a group of one console wave whose group memory accesses are in no loop each lane leaves
    /// on its own keeps the form of two host waves, which meet at its group memory accesses.
    #[test]
    fn group_memory_outside_such_a_loop_keeps_two_host_waves() {
        let straight = [
            0xD765_0005,
            126 | 128 << 9, // v_mbcnt_lo_u32_b32 v5, exec_lo, 0
            0xD766_0005,
            127 | 261 << 9, // v_mbcnt_hi_u32_b32 v5, exec_hi, v5
            0x340C_0A82,    // v_lshlrev_b32 v6, 2, v5
            0xD834_0000,
            0x0000_0506, // ds_write_b32 v6, v5
            0xD8D8_0000,
            0x0900_0006, // ds_read_b32 v9, v6
            0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        ];
        let was = lower::TEST_HOST_WAVE32.replace(Some(true));
        let shader = build_cs_lds(
            &straight,
            false,
            [64, 1, 1],
            true,
            true,
            None,
            256,
            |_| {},
        );
        lower::TEST_HOST_WAVE32.set(was);
        assert!(
            shader.lds_meetings[0] > 0,
            "meetings {:?}",
            shader.lds_meetings
        );
    }

    /// A loop each lane leaves on its own whose test counts the lanes still going around below
    /// each lane (`v_mbcnt` of `exec`). The lowest of them leaves each round, so console lanes
    /// 0..31 are gone after 32 rounds and lanes 32..63 go around 32 more.
    fn rank_loop() -> Vec<u32> {
        let mut body = vec![
            0xBE8E_047E, // s_mov_b64 s[14:15], exec
            0xBE8C_047E, // s_mov_b64 s[12:13], exec
            0xBF82_0001, // s_branch past the head
            0x87FE_0C00, // head: s_and_b64 exec, s[0:1], s[12:13]
        ];
        body.extend([0xD765_0008, 126 | 128 << 9]); // v_mbcnt_lo_u32_b32 v8, exec_lo, 0
        body.extend([0xD766_0008, 127 | 264 << 9]); // v_mbcnt_hi_u32_b32 v8, exec_hi, v8
        let first = 0x7C00_0000 | 0xC2 << 17 | 8 << 9 | 128;
        body.extend([
            first,                   // v_cmp_eq_u32 vcc, 0, v8
            s_and_saveexec_vcc64(0), // s_and_saveexec_b64 s[0:1], vcc
            0x8A8C_7E0C,             // s_andn2_b64 s[12:13], s[12:13], exec
            0xBF85_FFF7,             // s_cbranch_scc1 head
            0xBEFE_040E,             // s_mov_b64 exec, s[14:15]
        ]);
        body
    }

    /// [`rank_loop`] in a group of one console wave on a host of 32-lane waves. Lowered once as
    /// two host waves, the halves exchange their lane masks in the loop's test behind a group
    /// barrier. `emit` takes the program as lane pairs instead.
    #[test]
    fn a_lane_count_in_a_loop_each_lane_leaves_on_its_own_takes_lane_pairs() {
        let body = rank_loop();
        let threads = [64, 1, 1];
        let was = lower::TEST_HOST_WAVE32.replace(Some(true));
        lower::take_loop_barriers();
        build_cs_lds(
            &body,
            false,
            threads,
            true,
            false,
            None,
            0,
            |l| assert_eq!(l.wave_size, Some(32)),
        );
        let kept = lower::take_loop_barriers();
        let emitted = build_cs_lds(
            &body,
            false,
            threads,
            true,
            true,
            None,
            0,
            |_| {},
        );
        lower::TEST_HOST_WAVE32.set(was);
        let native = cs_native(&body, false, threads, true, None, 0);
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let (paired, wave) = super::super::lane_pairs(&no_container(), &native, &p)
        .expect("lane pairs");
        assert!(kept);
        assert_eq!(wave, Some(32));
        assert_eq!(emitted.dxil, paired.dxil);
    }

    /// [`rank_loop`] as above, with its lane pairs refused. The form `emit` chose runs the
    /// console wave as two host waves that meet in the loop's test, which can hang the GPU, so
    /// the program is refused, and the error names the program and both causes. Each refusal
    /// is given as the lowering returns it: the one `pair_lanes` gives a write to memory other
    /// than the group's (`OTHER_MEMORY` in `bitcode/pairs.rs`), and resource tracking's of a
    /// per-lane descriptor written where some lanes may keep the old one. The controls: the
    /// same form with the pairing that succeeds gives the paired form, a paired form of 64-lane
    /// waves is refused too, and without a pairing (no loop barriers kept) the chosen form is
    /// kept. On a 64-lane host's retry with the forms for 32 lanes, a pairing that succeeds
    /// gives the paired form, and one that is refused, or asks for 64-lane waves, gives the
    /// chosen form. The test gives the forms to [`super::super::paired_or_refused`] rather than
    /// building programs `emit` refuses for each reason.
    #[test]
    fn a_loop_barrier_form_whose_lane_pairs_are_refused_is_refused() {
        const OTHER_MEMORY: &str = "lane pairs: a write to memory other than the thread group's";
        const PER_LANE_DESCRIPTOR: &str =
            "a per-lane descriptor written where some lanes may keep the old one";
        let body = rank_loop();
        let threads = [64, 1, 1];
        let was = lower::TEST_HOST_WAVE32.replace(Some(true));
        lower::take_loop_barriers();
        let split = build_cs_lds(
            &body,
            false,
            threads,
            true,
            false,
            None,
            0,
            |_| {},
        );
        let kept = lower::take_loop_barriers();
        lower::TEST_HOST_WAVE32.set(was);
        assert!(kept, "the split form keeps a group barrier in the loop");
        let native = cs_native(&body, false, threads, true, None, 0);
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let paired = super::super::lane_pairs(&no_container(), &native, &p);
        let hash = 0x0123_4567_89ab_cdef;
        let refusal = crate::ShaderError::Unsupported {
            offset: 0,
            what: OTHER_MEMORY,
        };

        let descriptor = crate::ShaderError::Unsupported {
            offset: 0,
            what: PER_LANE_DESCRIPTOR,
        };
        for (refusal, reason) in [(refusal, OTHER_MEMORY), (descriptor, PER_LANE_DESCRIPTOR)] {
            let got =
                super::super::paired_or_refused(Ok(split.clone()), Some(Err(refusal)), hash, true);
            let Err(crate::ShaderError::Unsupported { what, .. }) = &got else {
                panic!(
                    "{reason}: expected a refusal, got {:?}",
                    got.map(|s| (s.dxil.len(), s.lds_meetings))
                );
            };
            for cause in [
                "0123456789abcdef",
                "a loop each lane leaves on its own",
                "32-lane",
                reason,
            ] {
                assert!(what.contains(cause), "{cause:?} not in {what:?}");
            }
        }

        let (pairs, wave) = paired.expect("lane pairs");
        assert_eq!(wave, Some(32));
        let paired = Some(Ok((pairs.clone(), wave)));
        let got = super::super::paired_or_refused(Ok(split.clone()), paired, hash, true);
        assert_eq!(got.map(|s| s.dxil), Ok(pairs.dxil.clone()));
        let wide = Some(Ok((pairs.clone(), Some(64))));
        let got = super::super::paired_or_refused(Ok(split.clone()), wide, hash, true);
        assert!(
            matches!(&got, Err(crate::ShaderError::Unsupported { what, .. }) if what.contains("64-lane waves")),
            "a paired form of 64-lane waves: {:?}",
            got.map(|s| s.dxil.len())
        );
        let kept_form = super::super::paired_or_refused(Ok(split.clone()), None, hash, true);
        assert_eq!(kept_form, Ok(split.clone()));

        // A 64-lane host's retry with the forms for 32 lanes keeps a pairing that succeeded, and
        // falls back to the chosen form where the pairing is refused or asks for 64-lane waves;
        // the 32-lane host's refusals above are its own.
        let retry =
            |paired| super::super::paired_or_refused(Ok(split.clone()), Some(paired), hash, false);
        let refused = crate::ShaderError::Unsupported {
            offset: 0,
            what: OTHER_MEMORY,
        };
        assert_eq!(
            retry(Ok((pairs.clone(), Some(32)))).map(|s| s.dxil),
            Ok(pairs.dxil.clone()),
            "a successful pairing gives the paired form"
        );
        assert_eq!(retry(Err(refused)), Ok(split.clone()), "a refused pairing");
        let wide = (split.clone(), Some(64));
        assert_eq!(
            retry(Ok(wide)),
            Ok(split.clone()),
            "a pairing of 64-lane waves"
        );
    }

    /// [`rank_loop`] with the program's own `s_barrier` at the top of the loop's head, a block of
    /// the loop other than its test. Lowered as two host waves, the barrier waits there while
    /// lanes 32..63 go around 32 rounds after lanes 0..31 have left; `emit` takes the program as
    /// lane pairs instead.
    #[test]
    fn a_barrier_in_a_loop_each_lane_leaves_on_its_own_takes_lane_pairs() {
        let mut body = vec![
            0xBE8E_047E, // s_mov_b64 s[14:15], exec
            0xBE8C_047E, // s_mov_b64 s[12:13], exec
            0xBF82_0001, // s_branch past the head
            0x87FE_0C00, // head: s_and_b64 exec, s[0:1], s[12:13]
            0xBF8A_0000, // s_barrier
            0xBF82_0000, // s_branch to the next instruction (the barrier keeps a block of its own)
        ];
        body.extend([0xD765_0008, 126 | 128 << 9]); // v_mbcnt_lo_u32_b32 v8, exec_lo, 0
        body.extend([0xD766_0008, 127 | 264 << 9]); // v_mbcnt_hi_u32_b32 v8, exec_hi, v8
        let first = 0x7C00_0000 | 0xC2 << 17 | 8 << 9 | 128;
        body.extend([
            first,                   // v_cmp_eq_u32 vcc, 0, v8
            s_and_saveexec_vcc64(0), // s_and_saveexec_b64 s[0:1], vcc
            0x8A8C_7E0C,             // s_andn2_b64 s[12:13], s[12:13], exec
            0xBF85_FFF5,             // s_cbranch_scc1 head
            0xBEFE_040E,             // s_mov_b64 exec, s[14:15]
        ]);
        let threads = [64, 1, 1];
        let was = lower::TEST_HOST_WAVE32.replace(Some(true));
        let emitted = build_cs_lds(
            &body,
            false,
            threads,
            true,
            true,
            None,
            0,
            |_| {},
        );
        lower::TEST_HOST_WAVE32.set(was);
        let native = cs_native(&body, false, threads, true, None, 0);
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let (paired, wave) = super::super::lane_pairs(&no_container(), &native, &p)
        .expect("lane pairs");
        assert_eq!(wave, Some(32));
        assert_eq!(emitted.dxil, paired.dxil);
    }

    /// `LARP_ONE_WAVE_LDS` on the card (12-18): the OR-reduction and first-lane programs of
    /// `lds_or_reduction_tests` and `first_lane_broadcast_tests` (larp-more-better 862f596's)
    /// give the same results with the switch on (wave operations) as off (LDS), and the right
    /// ones: the threads below 16 store 0 or-ed with 1..15, every thread stores `s0`.
    /// The hardware adapter only (a group of one wave of 32).
    #[test]
    fn one_wave_lds_wave_forms_match_the_lds_forms_on_the_card() {
        use super::{first_lane_broadcast_tests as broadcast, lds_or_reduction_tests as ors};
        let emitted = |native: &NativeProgram, on: bool| -> HostShader {
            let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
            let st = structure::structure(&p).expect("structure");
            let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
            let io = io::raise(&p, native).expect("io::raise");
            let wave32 = lower::TEST_HOST_WAVE32.replace(Some(true));
            let switch = super::super::TEST_ONE_WAVE_LDS.replace(Some(on));
            let (shader, ops) =
                super::super::shader::recording(|| super::super::emit(&no_container(), native, &p, &st, &io, &res));
            super::super::TEST_ONE_WAVE_LDS.set(switch);
            lower::TEST_HOST_WAVE32.set(wave32);
            let shader = shader.expect("emit");
            if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
                v.validate(&mut shader.dxil.clone()).expect("DXIL validation failed");
            }
            let waves = ops.iter().filter(|o| *o == "waveActiveBit.i32" || *o == "waveReadLaneAt.i32").count();
            assert_eq!(waves > 0, on, "wave operations with the switch {on}");
            shader
        };
        let cases: Vec<[u32; 4]> = vec![[7, 0, 0, 0], [0xDEAD_BEEF, 1, 2, 3], [0, 0, 0, 0], [u32::MAX, 0, 0, 0]];
        let _one = super::super::host::GPU_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(host) = device(false) else {
            eprintln!("no SM 6.6 hardware device; skipped");
            return;
        };
        let or_program = ors::program_with(ors::Twist::None, &[]);
        let broadcast_program = broadcast::program_with(broadcast::Twist::None, &[]);
        for on in [false, true] {
            let got = run(&host, &emitted(&or_program, on), &cases, None).unwrap_or_else(|e| panic!("ors, on {on}: {e}"));
            assert_eq!(got, vec![15; cases.len()], "ors, switch {on}");
            let got = run(&host, &emitted(&broadcast_program, on), &cases, None)
                .unwrap_or_else(|e| panic!("broadcast, on {on}: {e}"));
            assert_eq!(got, cases.iter().map(|c| c[0]).collect::<Vec<_>>(), "broadcast, switch {on}");
        }
    }
}


// `LARP_ONE_WAVE_LDS` (12-18): the tests of larp-more-better 862f596 (`v0.7.0-experimental`,
// GPL-3.0-or-later) for `lower::one_wave`, ported; each emitted count also with the switch
// off, where the lowering is as before.

/// Translations through `emit` on a host of 32-lane waves with `LARP_ONE_WAVE_LDS` `on` or off,
/// and the `dx.op` calls they emitted, by name.
fn one_wave_ops(native: &crate::native::NativeProgram, on: bool) -> Vec<String> {
    use super::{lower, shader, validator::Validator};
    use crate::{io, ir, resource, structure};
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, native).expect("io::raise");
    let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
    let wave32 = lower::TEST_HOST_WAVE32.replace(Some(true));
    let switch = super::TEST_ONE_WAVE_LDS.replace(Some(on));
    let (shader, ops) = shader::recording(|| super::emit(&c, native, &p, &st, &io, &res));
    super::TEST_ONE_WAVE_LDS.set(switch);
    lower::TEST_HOST_WAVE32.set(wave32);
    let shader = shader.expect("emit");
    if let Ok(mut v) = Validator::load(Validator::default_path().as_deref()) {
        v.validate(&mut shader.dxil.clone()).expect("DXIL validation");
    }
    ops
}

fn one_wave_count(native: &crate::native::NativeProgram, on: bool, op: &str) -> usize {
    one_wave_ops(native, on).iter().filter(|o| *o == op).count()
}

mod one_wave_lds_meeting_tests {
    use super::super::lower;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{ir, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;
    const S_MOV_S5_ZERO: u32 = 0xBE85_0380;
    const S_LOAD_DWORDX4_S8_S4: [u32; 2] = [0xF408_0202, 125 << 25];
    const V_MOV_V1_ZERO: u32 = 0x7E02_0280;
    const V_MOV_V2_S0: u32 = 0x7E04_0200;
    const V_MOV_V0_S1: u32 = 0x7E00_0201;
    const V_CMP_EQ_U32_VCC_ZERO_V0: u32 = 0x7D84_0080;
    const S_AND_SAVEEXEC_B32_S20_VCC: u32 = 0xBE94_3C6A;
    const S_CBRANCH_EXECZ_OVER_THE_WRITE: u32 = 0xBF88_0002;
    const DS_WRITE_B32_V1_V2: [u32; 2] = [0xD834_0000, 0x0000_0201];
    const S_OR_B32_EXEC_S20: u32 = 0x887E_147E;
    const DS_READ_B32_V0_V1: [u32; 2] = [0xD8D8_0000, 0x0000_0001];
    const S_WAITCNT_LGKMCNT_0: u32 = 0xBF8C_C07F;
    const BUFFER_STORE_DWORD_V0_S8: [u32; 2] = [0xE070_0000, 0x8002_0000];
    const S_MOV_B32_S14_EXEC: u32 = 0xBE8E_037E;
    const S_MOV_B32_S12_EXEC: u32 = 0xBE8C_037E;
    const S_BRANCH_PAST_THE_HEAD: u32 = 0xBF82_0001;
    const S_AND_B32_EXEC_S0_S12: u32 = 0x877E_0C00;
    const V_MBCNT_LO_V8_EXEC: [u32; 2] = [0xD765_0008, 0x0001_007E];
    const V_CMP_EQ_U32_VCC_ZERO_V8: u32 = 0x7D84_1080;
    const S_AND_SAVEEXEC_B32_S0_VCC: u32 = 0xBE80_3C6A;
    const S_ANDN2_B32_S12_EXEC: u32 = 0x8A0C_7E0C;
    const S_CBRANCH_SCC1_HEAD: u32 = 0xBF85_FFF7;
    const S_MOV_B32_EXEC_S14: u32 = 0xBEFE_030E;
    const S_CBRANCH_EXECZ_OVER_THE_READ: u32 = 0xBF88_0003;

    #[derive(Clone, Copy)]
    enum Writer {
        LaneZero,
        EveryLane,
        EachLaneOnItsWayOut,
    }

    fn program(writer: Writer, read_after: bool) -> NativeProgram {
        let mut words = vec![S_MOV_S5_ZERO];
        words.extend(S_LOAD_DWORDX4_S8_S4);
        words.extend([V_MOV_V1_ZERO, V_MOV_V2_S0]);
        match writer {
            Writer::LaneZero => {
                words.extend([V_CMP_EQ_U32_VCC_ZERO_V0, S_AND_SAVEEXEC_B32_S20_VCC, S_CBRANCH_EXECZ_OVER_THE_WRITE]);
                words.extend(DS_WRITE_B32_V1_V2);
                words.push(S_OR_B32_EXEC_S20);
            }
            Writer::EveryLane => words.extend(DS_WRITE_B32_V1_V2),
            Writer::EachLaneOnItsWayOut => {
                words.extend([S_MOV_B32_S14_EXEC, S_MOV_B32_S12_EXEC, S_BRANCH_PAST_THE_HEAD, S_AND_B32_EXEC_S0_S12]);
                words.extend(V_MBCNT_LO_V8_EXEC);
                words.extend([V_CMP_EQ_U32_VCC_ZERO_V8, S_AND_SAVEEXEC_B32_S0_VCC]);
                words.extend(DS_WRITE_B32_V1_V2);
                words.extend([S_ANDN2_B32_S12_EXEC, S_CBRANCH_SCC1_HEAD, S_MOV_B32_EXEC_S14]);
            }
        }
        if read_after {
            words.extend(DS_READ_B32_V0_V1);
            words.push(S_WAITCNT_LGKMCNT_0);
        } else {
            words.push(V_MOV_V0_S1);
        }
        words.extend(BUFFER_STORE_DWORD_V0_S8);
        words.push(S_ENDPGM);
        native_of(&words)
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Reader {
        Nobody,
        EveryLane,
        LaneZero,
    }

    fn lane_zero_writes_in_line(reader: Reader) -> NativeProgram {
        let mut words = vec![S_MOV_S5_ZERO];
        words.extend(S_LOAD_DWORDX4_S8_S4);
        words.extend([V_MOV_V1_ZERO, V_MOV_V2_S0, V_CMP_EQ_U32_VCC_ZERO_V0, S_AND_SAVEEXEC_B32_S20_VCC]);
        words.extend(DS_WRITE_B32_V1_V2);
        words.push(S_OR_B32_EXEC_S20);
        match reader {
            Reader::Nobody => words.push(V_MOV_V0_S1),
            Reader::EveryLane => {
                words.extend(DS_READ_B32_V0_V1);
                words.push(S_WAITCNT_LGKMCNT_0);
            }
            Reader::LaneZero => {
                words.extend([V_MOV_V0_S1, V_CMP_EQ_U32_VCC_ZERO_V0, S_AND_SAVEEXEC_B32_S20_VCC, S_CBRANCH_EXECZ_OVER_THE_READ]);
                words.extend(DS_READ_B32_V0_V1);
                words.extend([S_WAITCNT_LGKMCNT_0, S_OR_B32_EXEC_S20]);
            }
        }
        words.extend(BUFFER_STORE_DWORD_V0_S8);
        words.push(S_ENDPGM);
        native_of(&words)
    }

    fn native_of(words: &[u32]) -> NativeProgram {
        NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 15, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    fn block_with(p: &ir::Program, name: &str) -> usize {
        p.blocks.iter().position(|b| b.insts.iter().any(|i| i.name() == name)).unwrap_or_else(|| panic!("no {name}"))
    }

    fn meeting_blocks(native: &NativeProgram) -> (ir::Program, Vec<bool>, Vec<usize>) {
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let whole = lower::all_lane_blocks(&st).expect("all-lane blocks");
        let meet = lower::one_wave_lds_meetings(&p, &st, Some(&whole));
        let at = meet.iter().enumerate().filter(|&(_, &m)| m).map(|(b, _)| b).collect();
        (p, whole, at)
    }

    /// The group barriers `emit` makes with the switch on, and asserts none with it off.
    fn emitted_barriers(native: &NativeProgram) -> usize {
        assert_eq!(super::one_wave_count(native, false, "barrier"), 0, "switch off");
        super::one_wave_count(native, true, "barrier")
    }

    fn fences(native: &NativeProgram) -> (ir::Program, structure::Structured, Vec<bool>, lower::WaveFences) {
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let whole = lower::all_lane_blocks(&st).expect("all-lane blocks");
        let meet = lower::one_wave_lds_meetings(&p, &st, Some(&whole));
        let fences = lower::guarded_lds_fences(&p, &st, Some(&whole), &meet);
        (p, st, whole, fences)
    }

    fn inst_at(p: &ir::Program, name: &str) -> (usize, usize) {
        let b = block_with(p, name);
        (b, p.blocks[b].insts.iter().position(|i| i.name() == name).expect(name))
    }

    #[test]
    fn a_lane_guarded_lds_write_every_lane_passes_meets_before_the_next_read() {
        let native = lane_zero_writes_in_line(Reader::EveryLane);
        let (p, st, whole, fences) = fences(&native);
        let (wb, wi) = inst_at(&p, "ds_write_b32");
        assert!(whole[wb], "the write sits in flow every lane runs");
        assert!(st.guards[wb][wi].is_some(), "only lane 0 writes");
        let read = inst_at(&p, "ds_read_b32");
        assert!(whole[read.0], "the read runs on every lane");
        assert_eq!(fences.before.iter().copied().collect::<Vec<_>>(), [read]);
        assert!(!fences.exit.contains(&true));
        assert_eq!(emitted_barriers(&native), 1);
    }

    #[test]
    fn a_lane_guarded_lds_write_meets_before_the_lane_region_that_reads_it() {
        let native = lane_zero_writes_in_line(Reader::LaneZero);
        let (p, _, whole, fences) = fences(&native);
        let (wb, _) = inst_at(&p, "ds_write_b32");
        let (rb, _) = inst_at(&p, "ds_read_b32");
        assert!(!whole[rb], "the read runs in a lane region");
        assert!(fences.before.is_empty());
        let exits: Vec<usize> = (0..fences.exit.len()).filter(|&b| fences.exit[b]).collect();
        assert_eq!(exits, [wb]);
        assert_eq!(emitted_barriers(&native), 1);
    }

    #[test]
    fn a_lane_guarded_lds_write_nobody_reads_does_not_meet() {
        let native = lane_zero_writes_in_line(Reader::Nobody);
        let (_, _, _, fences) = fences(&native);
        assert!(fences.before.is_empty() && !fences.exit.contains(&true));
        assert_eq!(emitted_barriers(&native), 0);
    }

    #[test]
    fn a_lane_region_lds_write_read_after_the_merge_meets_at_the_merge() {
        let native = program(Writer::LaneZero, true);
        let (p, whole, at) = meeting_blocks(&native);
        let write = block_with(&p, "ds_write_b32");
        let read = block_with(&p, "ds_read_b32");
        assert!(!whole[write], "the write runs in a lane region");
        assert!(whole[read], "the read runs on every lane");
        assert_eq!(at, [read]);
        assert_eq!(emitted_barriers(&native), 1);
    }

    #[test]
    fn a_loop_each_lane_leaves_on_its_own_meets_after_the_loop_not_at_its_test() {
        let native = program(Writer::EachLaneOnItsWayOut, true);
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let tests = lower::own_loop_tests(&st).expect("own loop tests");
        let (_, whole, at) = meeting_blocks(&native);
        let test = block_with(&p, "s_cbranch_scc1");
        assert!(whole[test] && tests[test], "{whole:?} {tests:?}");
        assert_eq!(at, [block_with(&p, "ds_read_b32")]);
        assert_eq!(emitted_barriers(&native), 1);
    }

    #[test]
    fn meetings_never_land_in_a_lane_region() {
        for (writer, read_after) in
            [(Writer::LaneZero, true), (Writer::LaneZero, false), (Writer::EveryLane, true), (Writer::EachLaneOnItsWayOut, true)]
        {
            let (_, whole, at) = meeting_blocks(&program(writer, read_after));
            assert!(at.iter().all(|&b| whole[b]), "{at:?}");
        }
    }

    #[test]
    fn a_lane_region_lds_write_nobody_reads_does_not_meet() {
        let native = program(Writer::LaneZero, false);
        assert_eq!(meeting_blocks(&native).2, Vec::<usize>::new());
        assert_eq!(emitted_barriers(&native), 0);
    }

    #[test]
    fn an_lds_write_every_lane_makes_does_not_meet() {
        let native = program(Writer::EveryLane, true);
        assert_eq!(meeting_blocks(&native).2, Vec::<usize>::new());
        assert_eq!(emitted_barriers(&native), 0);
    }

    /// A group of 64 threads is two host waves of 32: nothing of the switch (the split form's
    /// own meetings, if any, are the same either way).
    #[test]
    fn a_group_of_two_host_waves_is_left_as_it_was() {
        let mut native = lane_zero_writes_in_line(Reader::EveryLane);
        native.io = StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 15, threads: [64, 1, 1] });
        assert_eq!(super::one_wave_ops(&native, true), super::one_wave_ops(&native, false));
    }

    /// On a host of 64-lane waves (AMD) the switch is off, set or not.
    #[test]
    fn a_host_of_64_lane_waves_keeps_it_off() {
        let wave32 = lower::TEST_HOST_WAVE32.replace(Some(false));
        let switch = super::super::TEST_ONE_WAVE_LDS.replace(Some(true));
        let on = super::super::one_wave_lds();
        super::super::TEST_ONE_WAVE_LDS.set(switch);
        lower::TEST_HOST_WAVE32.set(wave32);
        assert!(!on);
    }
}

mod first_lane_broadcast_tests {
    use super::super::lower;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{ir, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;
    const S_MOV_S5_ZERO: u32 = 0xBE85_0380;
    const S_LOAD_DWORDX4_S8_S4: [u32; 2] = [0xF408_0202, 125 << 25];
    const V_MBCNT_LO_V8_EXEC: [u32; 2] = [0xD765_0008, 0x0001_007E];
    const S_MOV_B32_S14_EXEC: u32 = 0xBE8E_037E;
    const V_CMPX_EQ_U32_ZERO_V8: u32 = 0x7DA4_1080;
    const V_CMPX_EQ_U32_ZERO_V0: u32 = 0x7DA4_0080;
    const V_CMP_EQ_U32_VCC_ZERO_V8: u32 = 0x7D84_1080;
    const S_ANDN2_B32_EXEC_EXEC_VCC: u32 = 0x8A7E_6A7E;
    const S_CBRANCH_EXECZ_OVER_THE_WRITE: u32 = 0xBF88_0005;
    const V_MOV_V1_ZERO: u32 = 0x7E02_0280;
    const V_MOV_V1_FOUR: u32 = 0x7E02_0284;
    const V_MOV_V2_S0: u32 = 0x7E04_0200;
    const V_MOV_V3_S0: u32 = 0x7E06_0200;
    const DS_WRITE_B32_V1_V2: [u32; 2] = [0xD834_0000, 0x0000_0201];
    const DS_WRITE_B32_V1_V8: [u32; 2] = [0xD834_0000, 0x0000_0801];
    const S_ANDN2_B32_EXEC_S14_EXEC: u32 = 0x8A7E_7E0E;
    const S_WAITCNT_LGKMCNT_0: u32 = 0xBF8C_C07F;
    const S_MOV_B32_EXEC_S14: u32 = 0xBEFE_030E;

    #[derive(Clone, Copy, PartialEq)]
    pub(in crate::emit) enum Twist {
        None,
        SameScalar,
        LaneZeroTest,
        WriteBeforeRead,
        OtherRegister,
        OtherSlot,
        AllButTheLowestWrite,
    }

    /// The lowest lane of EXEC stores `s0` (in `v2`) to dword 0 in a branch of its own; the
    /// other lanes read dword 0 back into `v2` (`target`), which every lane had set to `s0`
    /// too. `tail`: what comes after, with EXEC whole again (a store of `target`).
    pub(in crate::emit) fn program_with(twist: Twist, tail: &[u32]) -> NativeProgram {
        let target: u32 = match twist {
            Twist::SameScalar => 3,
            Twist::OtherRegister => 8,
            _ => 2,
        };
        let mut words = vec![S_MOV_S5_ZERO];
        words.extend(S_LOAD_DWORDX4_S8_S4);
        words.extend(V_MBCNT_LO_V8_EXEC);
        words.push(S_MOV_B32_S14_EXEC);
        match twist {
            Twist::LaneZeroTest => words.push(V_CMPX_EQ_U32_ZERO_V0),
            Twist::AllButTheLowestWrite => words.extend([V_CMP_EQ_U32_VCC_ZERO_V8, S_ANDN2_B32_EXEC_EXEC_VCC]),
            _ => words.push(V_CMPX_EQ_U32_ZERO_V8),
        }
        words.extend([S_CBRANCH_EXECZ_OVER_THE_WRITE, V_MOV_V1_ZERO, V_MOV_V2_S0, V_MOV_V3_S0]);
        words.extend(DS_WRITE_B32_V1_V2);
        words.push(S_ANDN2_B32_EXEC_S14_EXEC);
        words.push(if twist == Twist::OtherSlot { V_MOV_V1_FOUR } else { V_MOV_V1_ZERO });
        if twist == Twist::WriteBeforeRead {
            words.extend(DS_WRITE_B32_V1_V8);
        }
        words.extend([0xD8D8_0000, target << 24 | 1]);
        words.extend([S_WAITCNT_LGKMCNT_0, S_MOV_B32_EXEC_S14]);
        if tail.is_empty() {
            words.extend([0xE070_0000, 0x8002_0000 | target << 8]);
        } else {
            words.extend(tail);
        }
        words.push(S_ENDPGM);
        NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 16,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 15, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    fn program(twist: Twist) -> NativeProgram {
        program_with(twist, &[])
    }

    fn found(native: &NativeProgram) -> (ir::Program, Vec<((usize, usize), usize)>) {
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let mut all: Vec<_> = lower::first_lane_broadcasts(&p, &st, 128).into_iter().collect();
        all.sort_unstable();
        (p, all)
    }

    /// The lane reads `emit` makes with the switch on, and asserts none with it off.
    fn lane_reads(native: &NativeProgram) -> usize {
        assert_eq!(super::one_wave_count(native, false, "waveReadLaneAt.i32"), 0, "switch off");
        super::one_wave_count(native, true, "waveReadLaneAt.i32")
    }

    fn at(p: &ir::Program, name: &str) -> (usize, usize) {
        p.blocks
            .iter()
            .enumerate()
            .find_map(|(b, blk)| blk.insts.iter().position(|i| i.name() == name).map(|i| (b, i)))
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn the_lowest_lane_store_read_back_by_the_others_is_a_lane_read() {
        let native = program(Twist::None);
        let (p, all) = found(&native);
        let writer = at(&p, "v_cmpx_eq_u32").0;
        assert_eq!(all, [(at(&p, "ds_read_b32"), writer)]);
        assert_eq!(lane_reads(&native), 1);
    }

    #[test]
    fn a_register_moved_from_the_stored_scalar_is_read_from_the_writer() {
        let native = program(Twist::SameScalar);
        let (p, all) = found(&native);
        assert_eq!(all.iter().map(|&(read, _)| read).collect::<Vec<_>>(), [at(&p, "ds_read_b32")]);
        assert_eq!(lane_reads(&native), 1);
    }

    #[test]
    fn a_store_by_lane_zero_is_not_a_lowest_lane_broadcast() {
        let native = program(Twist::LaneZeroTest);
        assert_eq!(found(&native).1, []);
        assert_eq!(lane_reads(&native), 0);
    }

    #[test]
    fn an_lds_write_before_the_read_keeps_the_load() {
        let native = program(Twist::WriteBeforeRead);
        assert_eq!(found(&native).1, []);
        assert_eq!(lane_reads(&native), 0);
    }

    #[test]
    fn a_read_into_a_register_that_never_held_the_stored_value_keeps_the_load() {
        let native = program(Twist::OtherRegister);
        assert_eq!(found(&native).1, []);
        assert_eq!(lane_reads(&native), 0);
    }

    #[test]
    fn a_read_of_a_slot_the_writer_did_not_store_keeps_the_load() {
        let native = program(Twist::OtherSlot);
        assert_eq!(found(&native).1, []);
        assert_eq!(lane_reads(&native), 0);
    }

    #[test]
    fn a_store_by_every_lane_but_the_lowest_keeps_the_load() {
        let native = program(Twist::AllButTheLowestWrite);
        assert_eq!(found(&native).1, []);
        assert_eq!(lane_reads(&native), 0);
    }
}

mod lds_or_reduction_tests {
    use super::super::lower;
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{ir, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;
    const S_MOV_S5_ZERO: u32 = 0xBE85_0380;
    const S_LOAD_DWORDX4_S8_S4: [u32; 2] = [0xF408_0202, 125 << 25];
    const S_MOV_B32_S14_EXEC: u32 = 0xBE8E_037E;
    const V_CMPX_EQ_U32_ZERO_V0: u32 = 0x7DA4_0080;
    const V_MOV_V1_ZERO: u32 = 0x7E02_0280;
    const V_MOV_V1_FOUR: u32 = 0x7E02_0284;
    const DS_WRITE_B32_V1_V1: [u32; 2] = [0xD834_0000, 0x0000_0101];
    const DS_WRITE_B32_V1_V0: [u32; 2] = [0xD834_0000, 0x0000_0001];
    const S_MOV_B32_EXEC_S14: u32 = 0xBEFE_030E;
    const V_CMP_GT_U32_VCC_SIXTEEN_V0: u32 = 0x7D88_0090;
    const S_AND_SAVEEXEC_B32_S20_VCC: u32 = 0xBE94_3C6A;
    const V_CMP_NE_U32_VCC_ZERO_V0: u32 = 0x7D8A_0080;
    const S_AND_SAVEEXEC_B32_S21_VCC: u32 = 0xBE95_3C6A;
    const DS_OR_B32_V1_V0: [u32; 2] = [0xD828_0000, 0x0000_0001];
    const S_MOV_B32_EXEC_S21: u32 = 0xBEFE_0315;
    const DS_READ_B32_V3_V1: [u32; 2] = [0xD8D8_0000, 0x0300_0001];
    const S_WAITCNT_LGKMCNT_0: u32 = 0xBF8C_C07F;
    const BUFFER_STORE_DWORD_V3_S8: [u32; 2] = [0xE070_0000, 0x8002_0300];
    const S_MOV_B32_S30_TWO: u32 = 0xBE9E_0382;
    const S_SUB_U32_S30_S30_ONE: u32 = 0x809E_811E;
    const S_CMP_LG_U32_S30_ZERO: u32 = 0xBF07_801E;
    const S_CBRANCH_SCC1: u32 = 0xBF85_0000;

    #[derive(Clone, Copy, PartialEq)]
    pub(in crate::emit) enum Twist {
        None,
        InitFromALane,
        StoreAfterTheOr,
        ReadOfAnotherSlot,
        OrOfAnotherSlot,
        InAScalarLoop,
    }

    /// Thread 0 sets dword 0 to 0; the threads below 16 but thread 0 OR their id into it, and
    /// the threads below 16 read it back into `v3` and store it (or do `tail` instead, with
    /// that EXEC still).
    pub(in crate::emit) fn program_with(twist: Twist, tail: &[u32]) -> NativeProgram {
        let mut words = vec![S_MOV_S5_ZERO];
        words.extend(S_LOAD_DWORDX4_S8_S4);
        words.extend([S_MOV_B32_S14_EXEC, V_CMPX_EQ_U32_ZERO_V0, V_MOV_V1_ZERO]);
        words.extend(if twist == Twist::InitFromALane { DS_WRITE_B32_V1_V0 } else { DS_WRITE_B32_V1_V1 });
        words.extend([S_MOV_B32_EXEC_S14, V_CMP_GT_U32_VCC_SIXTEEN_V0, S_AND_SAVEEXEC_B32_S20_VCC]);
        let looped = twist == Twist::InAScalarLoop;
        let mut region = if looped { vec![S_MOV_B32_S30_TWO] } else { Vec::new() };
        region.extend([
            V_CMP_NE_U32_VCC_ZERO_V0,
            S_AND_SAVEEXEC_B32_S21_VCC,
            if twist == Twist::OrOfAnotherSlot { V_MOV_V1_FOUR } else { V_MOV_V1_ZERO },
        ]);
        region.extend(DS_OR_B32_V1_V0);
        if twist == Twist::StoreAfterTheOr {
            region.extend(DS_WRITE_B32_V1_V0);
        }
        region.extend([S_MOV_B32_EXEC_S21, if twist == Twist::ReadOfAnotherSlot { V_MOV_V1_FOUR } else { V_MOV_V1_ZERO }]);
        region.extend(DS_READ_B32_V3_V1);
        region.push(S_WAITCNT_LGKMCNT_0);
        if tail.is_empty() {
            region.extend(BUFFER_STORE_DWORD_V3_S8);
        } else {
            region.extend(tail);
        }
        if looped {
            region.extend([S_SUB_U32_S30_S30_ONE, S_CMP_LG_U32_S30_ZERO]);
            region.push(S_CBRANCH_SCC1 | u32::from((-(region.len() as i16)) as u16));
        }
        words.push(0xBF88_0000 | region.len() as u32);
        words.extend(region);
        words.push(S_ENDPGM);
        NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 16,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 15, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    fn program(twist: Twist) -> NativeProgram {
        program_with(twist, &[])
    }

    fn found(native: &NativeProgram) -> (ir::Program, lower::OrReductions) {
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let found = lower::or_reductions_of(&p, &st, [32, 1, 1], 128, 128);
        (p, found)
    }

    /// The wave ORs `emit` makes with the switch on, and asserts none with it off.
    fn wave_ors(native: &NativeProgram) -> usize {
        assert_eq!(super::one_wave_count(native, false, "waveActiveBit.i32"), 0, "switch off");
        super::one_wave_count(native, true, "waveActiveBit.i32")
    }

    fn at(p: &ir::Program, name: &str) -> (usize, usize) {
        p.blocks
            .iter()
            .enumerate()
            .find_map(|(b, blk)| blk.insts.iter().position(|i| i.name() == name).map(|i| (b, i)))
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn a_first_thread_zero_ored_by_the_lanes_still_here_is_a_wave_or() {
        let native = program(Twist::None);
        let (p, found) = found(&native);
        assert_eq!(found.reads.into_iter().collect::<Vec<_>>(), [(at(&p, "ds_read_b32"), (0, 0))]);
        assert_eq!(found.ors.into_iter().collect::<Vec<_>>(), [(at(&p, "ds_or_b32"), (0, true))]);
        assert_eq!(wave_ors(&native), 1);
    }

    #[test]
    fn a_start_value_no_lane_is_known_to_write_keeps_the_load() {
        let native = program(Twist::InitFromALane);
        assert!(found(&native).1.reads.is_empty());
        assert_eq!(wave_ors(&native), 0);
    }

    #[test]
    fn a_store_to_the_slot_besides_the_ors_keeps_the_load() {
        let native = program(Twist::StoreAfterTheOr);
        assert!(found(&native).1.reads.is_empty());
        assert_eq!(wave_ors(&native), 0);
    }

    #[test]
    fn a_read_of_a_slot_no_lane_ored_keeps_the_load() {
        let native = program(Twist::ReadOfAnotherSlot);
        assert!(found(&native).1.reads.is_empty());
        assert_eq!(wave_ors(&native), 0);
    }

    #[test]
    fn an_or_into_another_slot_keeps_the_load() {
        let native = program(Twist::OrOfAnotherSlot);
        assert!(found(&native).1.reads.is_empty());
        assert_eq!(wave_ors(&native), 0);
    }

    #[test]
    fn ors_and_a_read_inside_a_loop_keep_the_load() {
        let native = program(Twist::InAScalarLoop);
        assert!(found(&native).1.reads.is_empty());
        assert_eq!(wave_ors(&native), 0);
    }
}

/// Translations of a saved corpus, for comparing two builds of the translator (`LARP_ONE_WAVE_LDS`,
/// 12-18: off must translate every program as before). `LARP_CORPUS=<folder>` of `.cdxil`
/// files, also in folders of it (a run's `LARP_SHADER_SAVE`), `LARP_CORPUS_OUT=<file>`: one line per program, its
/// name and the BLAKE3 of its DXIL (or the error), translated as on a host of 32-lane waves,
/// on `LARP_CORPUS_THREADS` threads (8). `LARP_CORPUS_NVIDIA=1`: as with an NVIDIA card, whose
/// forms differ. Ignored: run with `--ignored corpus_translations`.
mod corpus_translations {
    use super::super::{lower, translate};

    /// `LARP_CORPUS_NVIDIA=1`: the rest of this process translates as with an NVIDIA card.
    fn as_asked() {
        if std::env::var_os("LARP_CORPUS_NVIDIA").is_some_and(|v| v == "1") {
            super::super::set_host_nvidia(true);
        }
    }

    fn line(path: &std::path::Path) -> String {
        let bytes = std::fs::read(path).expect("read");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // (`LARP_CORPUS_DETAIL=1`: the group barriers and wave ORs / lane reads made, and whether
        // the validator takes the DXIL)
        let detail = std::env::var_os("LARP_CORPUS_DETAIL").is_some_and(|v| v == "1");
        let (got, ops) = super::super::shader::recording(|| std::panic::catch_unwind(|| translate(&bytes)));
        match got {
            Ok(Ok(shader)) => {
                // (and the branches a pixel program's quads took together, and the lanes left)
                let left: Vec<String> =
                    super::super::lanes_left().iter().map(|l| format!("{:#x} {}", l.offset, l.what)).collect();
                let quads = super::super::quad_branches_taken();
                let mut line = format!(
                    "{name}\t{}\t{}\t{quads}\t{}",
                    shader.dxil.len(),
                    blake3::hash(&shader.dxil).to_hex(),
                    left.join("; ")
                );
                if detail {
                    let count = |op: &str| ops.iter().filter(|o| *o == op).count();
                    let valid = match super::super::validator::Validator::load(
                        super::super::validator::Validator::default_path().as_deref(),
                    ) {
                        Ok(mut v) => match v.validate(&mut shader.dxil.clone()) {
                            Ok(_) => "valid".to_owned(),
                            Err(e) => format!("INVALID {e}"),
                        },
                        Err(_) => "no validator".to_owned(),
                    };
                    line.push_str(&format!(
                        "\tbarrier {} waveActiveBit {} waveReadLaneAt {}\t{valid}",
                        count("barrier"),
                        count("waveActiveBit.i32"),
                        count("waveReadLaneAt.i32")
                    ));
                }
                line
            }
            Ok(Err(e)) => format!("{name}\terror\t{e}"),
            Err(_) => format!("{name}\tpanic"),
        }
    }

    #[test]
    #[ignore]
    fn corpus_translations() {
        let (Some(dir), Some(out)) = (std::env::var_os("LARP_CORPUS"), std::env::var_os("LARP_CORPUS_OUT")) else {
            return;
        };
        as_asked();
        let mut names = Vec::new();
        containers(std::path::Path::new(&dir), &mut names);
        names.sort();
        let threads: usize = std::env::var("LARP_CORPUS_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(8).max(1);
        let names = std::sync::Arc::new(names);
        let workers: Vec<_> = (0..threads)
            .map(|t| {
                let names = names.clone();
                std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn(move || {
                        lower::TEST_HOST_WAVE32.set(Some(true));
                        names.iter().skip(t).step_by(threads).map(|p| line(p)).collect::<Vec<String>>()
                    })
                    .expect("thread")
            })
            .collect();
        let mut lines: Vec<String> = workers.into_iter().flat_map(|w| w.join().expect("worker")).collect();
        lines.sort();
        let failed = lines.iter().filter(|l| l.contains("\terror\t") || l.ends_with("\tpanic")).count();
        let mut text = lines.join("\n");
        text.push('\n');
        std::fs::write(out, text).expect("write");
        eprintln!("corpus: {} programs, {} translated, {failed} not", names.len(), lines.len() - failed);
    }

    /// The containers below `at`.
    fn containers(at: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(at).expect("corpus folder").flatten().map(|e| e.path()) {
            if entry.is_dir() {
                containers(&entry, into);
            } else if entry.extension().is_some_and(|e| e == "cdxil") {
                into.push(entry);
            }
        }
    }

    /// The validator takes every translation of a saved corpus (`LARP_CORPUS`, folders of
    /// `.cdxil` files), a pixel program's also as its quad mask variant. A mesh program whose
    /// outputs take more than D3D12 allows is asked for with each pixel program it is paired
    /// with (`LARP_CORPUS_PAIRS`, a file with a line `<mesh> <pixel>` for each, by their
    /// files' names), both as a pipeline of the two gets them; one with no pair there is wrong.
    /// The game does not ask the validator: it computes the container's hash itself, so a refused
    /// program goes to the driver unsaid. Ignored (it needs the title's programs); the one command:
    /// `LARP_CORPUS=<folder> LARP_CORPUS_PAIRS=<file> cargo test --release -p larp-shader --lib -- --ignored every_translation_passes_the_validator`
    #[test]
    #[ignore = "needs a saved corpus of the title's programs"]
    fn every_translation_passes_the_validator() {
        use super::super::{
            Semantic, declared_inputs, mesh_output_over, translate_for_inputs, translate_quad_masked, translate_without_unread,
            validator::Validator,
        };

        as_asked();
        // (Translations that read tables' constants, and tables' lists, through root constant buffers of
        // ours: a switch for them that does nothing would pass unseen.)
        let rooted = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];
        let corpus = std::env::var_os("LARP_CORPUS").expect("LARP_CORPUS: a folder of .cdxil files");
        let mut files = Vec::new();
        containers(std::path::Path::new(&corpus), &mut files);
        assert!(!files.is_empty(), "no .cdxil file below {}", corpus.display());
        let stem = |path: &std::path::Path| path.file_name().unwrap().to_string_lossy().split('.').next().unwrap().to_owned();
        let by_name: std::collections::HashMap<String, &std::path::PathBuf> = files.iter().map(|f| (stem(f), f)).collect();
        let listed = std::env::var_os("LARP_CORPUS_PAIRS").map(|p| std::fs::read_to_string(p).expect("the pairs")).unwrap_or_default();
        let pairs: Vec<(&str, &str)> = listed.lines().filter_map(|l| l.split_once(' ')).collect();
        // A mesh program over the limit with each of its pixel programs, and the quad mask
        // variants of those: how many the validator took, and what is wrong with the others.
        let paired = |name: &str, mesh: &[u8], v: &mut Validator| -> (usize, Vec<String>) {
            let (mut taken, mut wrong) = (0, Vec::new());
            for &(_, pixel) in pairs.iter().filter(|p| p.0 == name) {
                let bytes = std::fs::read(by_name[pixel]).expect("the pixel program");
                for masked in [false, true] {
                    let mut one = || -> Result<(), String> {
                        let text = |e: crate::ShaderError| e.to_string();
                        let mut ps = translate_without_unread(&bytes, masked).map_err(text)?;
                        let asked: Vec<Semantic> = declared_inputs(&ps.dxil).map_err(text)?.into_iter().map(|i| i.0).collect();
                        let mut ms = translate_for_inputs(mesh, &asked).map_err(text)?;
                        // (the bindings are the ones of the program's own translation)
                        let own = if masked { translate_quad_masked(&bytes) } else { translate(&bytes) }.map_err(text)?;
                        for (made, own) in [(&ps, own), (&ms, translate(mesh).map_err(text)?)] {
                            if (super::super::HostShader { dxil: own.dxil.clone(), ..made.clone() }) != own {
                                return Err(format!("the {:?} stage binds otherwise", own.stage));
                            }
                        }
                        // (`LARP_TEST_DUMP`, a folder: both forms of both stages, for `tools/compare_forms.py`)
                        if let Some(dir) = std::env::var_os("LARP_TEST_DUMP") {
                            let own_ps = if masked { translate_quad_masked(&bytes) } else { translate(&bytes) }.map_err(text)?;
                            let own_ms = translate(mesh).map_err(text)?;
                            for (stage, form, code) in
                                [("ps", "whole", &own_ps), ("ps", "short", &ps), ("ms", "whole", &own_ms), ("ms", "short", &ms)]
                            {
                                let file = format!("{name}-{pixel}{}.{stage}.{form}.dxil", if masked { "-q" } else { "" });
                                std::fs::write(std::path::Path::new(&dir).join(file), &code.dxil).expect("the dump");
                            }
                        }
                        v.validate(&mut ps.dxil).map_err(|e| format!("pixel: {e}"))?;
                        v.validate(&mut ms.dxil).map_err(|e| format!("mesh: {e}"))
                    };
                    match one() {
                        Ok(()) => taken += 1,
                        Err(e) => wrong.push(format!("with {pixel}{}: {}", if masked { ", quad mask" } else { "" }, e.lines().next().unwrap_or(""))),
                    }
                }
            }
            if taken == 0 && wrong.is_empty() {
                wrong.push("more output than D3D12 allows, and no pixel program of its known".to_owned());
            }
            (taken, wrong)
        };
        let threads: usize = std::env::var("LARP_CORPUS_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(4).max(1);
        // Of one file: its name, how many translations the validator took, and what it said of the others.
        let check = |path: &std::path::Path, v: &mut Validator| -> (String, usize, Vec<String>) {
            let bytes = std::fs::read(path).expect("read");
            let name = stem(path);
            let pixel = path.to_string_lossy().ends_with(".pixel.cdxil");
            let (mut taken, mut refused) = (0, Vec::new());
            for masked in [false, true] {
                if masked && !pixel {
                    continue;
                }
                let made = std::panic::catch_unwind(|| if masked { translate_quad_masked(&bytes) } else { translate(&bytes) });
                // (a program the translator does not take is another test's matter)
                let Ok(Ok(mut shader)) = made else { continue };
                let of = |is: fn(u8) -> bool| shader.root_cbvs.iter().any(|&slot| is(slot));
                for (count, some) in
                    rooted.iter().zip([of(super::super::is_direct_constant_slot), of(|s| super::super::list_table(s).is_some())])
                {
                    count.fetch_add(usize::from(some), std::sync::atomic::Ordering::Relaxed);
                }
                if path.to_string_lossy().ends_with(".mesh.cdxil") && mesh_output_over(&shader.dxil) {
                    let (pairs_taken, wrong) = paired(&name, &bytes, v);
                    taken += pairs_taken;
                    refused.extend(wrong);
                    continue;
                }
                match v.validate(&mut shader.dxil) {
                    Ok(()) => taken += 1,
                    Err(e) => refused.push(format!("{}{}", if masked { "quad mask variant: " } else { "" }, e.lines().next().unwrap_or(""))),
                }
            }
            (name, taken, refused)
        };
        let of_all: Vec<(String, usize, Vec<String>)> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|t| {
                    let (files, check) = (&files, &check);
                    std::thread::Builder::new()
                        .stack_size(256 << 20)
                        .spawn_scoped(scope, move || {
                            lower::TEST_HOST_WAVE32.set(Some(true));
                            let mut v = Validator::load(Validator::default_path().as_deref()).expect("the validator (LARP_DXIL)");
                            files.iter().skip(t).step_by(threads).map(|p| check(p, &mut v)).collect::<Vec<_>>()
                        })
                        .expect("thread")
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().expect("worker")).collect()
        });
        let taken: usize = of_all.iter().map(|f| f.1).sum();
        let [constants, lists] = rooted.map(std::sync::atomic::AtomicUsize::into_inner);
        eprintln!(
            "{} programs, {taken} translations taken; {constants} read tables' constants through root constant buffers, {lists} tables' lists",
            files.len()
        );
        let mut wrong: Vec<String> =
            of_all.iter().filter(|f| !f.2.is_empty()).map(|f| format!("{}: {}", f.0, f.2.join("; "))).collect();
        wrong.sort();
        assert!(wrong.is_empty(), "{} programs:\n{}", wrong.len(), wrong.join("\n"));
    }
}
