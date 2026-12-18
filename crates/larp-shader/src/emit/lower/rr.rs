//! DLSS Ray Reconstruction's changes to the reflection programs (`LARP_RR=1`), for the
//! emitter: which apply to a program ([`Settings`], [`lower_container`]) and the
//! instruction rewrites, each a method the emitter calls at one instruction and that does
//! nothing (and emits nothing) while its setting is off.
//!
//! Ported from Darner (Darner by TrustNo1, GPL-3.0-or-later), Paul Hachmang's
//! Ray Reconstruction in Darner's `emit/lower.rs`: e110c35b, 6ff6730b, 2ab2c2fd, a9049842,
//! 7dce8c19, 566b54eb, bec050f7, a89e360f, 570ecabd, c5d44fa5 and 893cc7f2, as of Darner
//! 04007a3d. Darner has these blocks inline in the emitter; here they are methods of
//! their own, the code unchanged, so this file is a source the translator is keyed on only
//! with `LARP_RR=1` (`crate::rr_sources`).

use super::*;
use crate::emit::USER_REFLECTION_FRAME;
use crate::emit::rr::{
    RAY_BUDGET_CULL, RAY_NUMBERS_CVT, RAY_NUMBERS_PIXEL, RAY_NUMBERS_TRY, REFLECTION_DITHER_TESTS, REFLECTION_KEEP_MASK, RayPass,
    SampleCycle, ray_numbers, reflection_dither, rr_enabled, sample_cycle,
};

/// What Ray Reconstruction changes in one program: all off (the default) without
/// `LARP_RR=1`.
#[derive(Clone, Copy, Default)]
pub(super) struct Settings {
    pub(super) ray_budget_mask: bool,
    pub(super) rr_packed_word: bool,
    pub(super) resolve_store: Option<(usize, super::reflection_color::Resolve)>,
    pub(super) sample_cycle: Option<SampleCycle>,
    pub(super) ray_numbers: Option<RayPass>,
    pub(super) reflection_dither: bool,
    pub(super) glass_smudge: Option<super::glass_smudge::Plan>,
}

/// [`super::lower`], with Ray Reconstruction's changes for the program of `digest` when
/// `LARP_RR=1`; without it exactly [`super::lower`]. A program whose resolve store or glass
/// smudge split does not translate is translated without them.
pub(in crate::emit) fn lower_container(parts: &Parts, digest: [u8; 16]) -> Result<Lowered, ShaderError> {
    if !rr_enabled() {
        return super::lower(parts);
    }
    let cs = parts.native.stage == HwStage::Cs;
    let mut settings = Settings {
        ray_budget_mask: digest == RAY_BUDGET_CULL && cs,
        rr_packed_word: true,
        resolve_store: super::reflection_color::table(parts, digest),
        sample_cycle: sample_cycle(digest).filter(|_| cs),
        ray_numbers: ray_numbers(digest).filter(|_| cs),
        reflection_dither: reflection_dither(digest) && cs,
        glass_smudge: super::glass_smudge::detect(parts),
    };
    match super::lower_with_settings(parts, settings) {
        Err(_) if settings.resolve_store.is_some() || settings.glass_smudge.is_some() => {
            settings.resolve_store = None;
            settings.glass_smudge = None;
            super::lower_with_settings(parts, settings)
        }
        translated => translated,
    }
}

impl Lower<'_> {
    /// Takes `settings` for this attempt; a glass smudge split reads the pixel's place, so
    /// the program gets `SV_Position` as an input if it has none.
    pub(super) fn rr_settings(&mut self, settings: Settings) {
        self.ray_budget_mask = settings.ray_budget_mask;
        self.rr_packed_word = settings.rr_packed_word;
        self.resolve_store = settings.resolve_store;
        self.sample_cycle = settings.sample_cycle;
        self.ray_numbers = settings.ray_numbers;
        self.reflection_dither = settings.reflection_dither;
        self.glass_smudge = settings.glass_smudge;
        if self.glass_smudge.is_some() && !self.s.inputs.iter().any(|e| e.kind == 3) {
            let row = self.s.inputs.iter().filter_map(|e| e.row).map(|r| r + 1).max().unwrap_or(0);
            self.s.inputs.push(SigElement {
                name: "SV_Position".into(),
                index: 0,
                kind: 3,
                comp: 9,
                interp: 4,
                row: Some(row),
                col: 0,
                cols: 4,
                usage: 0,
                half: false,
            });
        }
    }

    /// A packed texel and the predicate that selects its UAV at a format join (`LARP_RR=1`).
    pub(super) fn packed_word(&mut self, inst: &Inst, reg: u8, view: &Source) -> Option<(Value, Option<V>)> {
        if !self.rr_packed_word {
            return None;
        }
        let p = self.x.p;
        let writer = |v: Value| {
            p.blocks[*self.def_block.get(&v)?].insts.iter().find(|i| i.writes.iter().any(|w| w.1 == v))
        };
        let source = |mut v: Value| {
            for _ in 0..8 {
                let Some(w) = writer(v) else { return v };
                let Fields::Valu(f) = &w.fields else { return v };
                let from = match (w.name(), f.src.first()) {
                    ("v_mov_b32", Some(&Operand::Vector { reg, .. })) => Reg::V(reg),
                    ("v_mov_b32", Some(&Operand::Scalar { code, .. })) => Reg::S(code),
                    _ => return v,
                };
                let Some(next) = w.read(from) else { return v };
                v = next;
            }
            v
        };
        let channels = [0, 1, 2, 3u8].map(|k| inst.read(Reg::V(reg + k)).map(source));
        let [Some(a), Some(b), Some(c), Some(d)] = channels else { return None };
        // The word 0xffffffff in every channel: the reflection programs' "no ray" owner word
        // (opaque ray pre-pass 0x2424, opaque reflection tile generation 0x08c8).
        let all_ones = |v: Value| {
            writer(v).is_some_and(|w| {
                let src = match &w.fields {
                    Fields::Valu(f) if w.name() == "v_mov_b32" => f.src.first(),
                    Fields::Sop { src, .. } if w.name() == "s_mov_b32" => src.first(),
                    _ => None,
                };
                matches!(src, Some(Operand::Const(193) | Operand::Literal(u32::MAX)))
            })
        };
        if [a, b, c, d].into_iter().all(all_ones) {
            return Some((inst.read(Reg::V(reg))?, None));
        }
        let packed = |[a, b, c, d]: [Value; 4]| {
            a == b
                && a == c
                && a == d
                && writer(a).is_some_and(|w| {
                    matches!(
                        w.name(),
                        "v_or_b32" | "v_or3_b32" | "v_lshl_or_b32" | "v_and_or_b32" | "v_bfi_b32" | "v_perm_b32" | "v_alignbit_b32" | "s_or_b32"
                    )
                })
        };
        if packed([a, b, c, d]) {
            return Some((inst.read(Reg::V(reg))?, None));
        }
        let Source::Phi { block, .. } = view else { return None };
        let channel_phi = |v: Value| {
            let &(owner, index) = self.phi_at.get(&v)?;
            (owner == *block).then(|| &p.blocks[owner].phis[index])
        };
        let phis = [channel_phi(a)?, channel_phi(b)?, channel_phi(c)?, channel_phi(d)?];
        let mut incoming = Vec::new();
        for (index, &pred) in p.blocks[*block].preds.iter().enumerate() {
            if self.block[pred].is_some() {
                let edge = self.edges.get(&(pred, *block)).copied().or(self.tail[pred])?;
                incoming.push((packed(phis.map(|phi| source(phi.args[index]))), edge));
            }
        }
        if !incoming.iter().any(|&(is_packed, _)| is_packed) {
            return None;
        }
        let tag = self.s.m.phi(self.block[*block]?, self.s.t.i1);
        let incoming = incoming.into_iter().map(|(v, edge)| (self.s.m.bool(v), edge)).collect();
        self.s.m.set_phi(tag, incoming);
        Some((inst.read(Reg::V(reg))?, Some(tag)))
    }

    /// (`c`, here and below: the block the emitter's instruction is in, as Darner's inline
    /// code had it.)
    /// `v_mov_b32` at 0x0a08 of the ray budget cull pass: the adaptive tier, `(v12 & 3) + 1`.
    /// `None` elsewhere.
    pub(super) fn rr_budget_tier(&mut self, c: usize, inst: &Inst) -> Result<Option<V>, Why> {
        if !(self.ray_budget_mask && inst.machine.offset == 0x0a08) {
            return Ok(None);
        }
        let v12 = self
            .x
            .p
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .find(|i| i.machine.offset == 0x0990)
            .and_then(|i| i.read(Reg::V(12)))
            .ok_or("reflection adaptive tier")?;
        let v12 = self.i32_of(v12)?;
        let m = &mut self.s.m;
        let three = m.i32(3);
        let one = m.i32(1);
        let t = m.bin(c, Bin::And, v12, three);
        Ok(Some(m.bin(c, Bin::Add, t, one)))
    }

    /// A `v_cvt_f32_ubyte*` of a ray pre-pass's sample-table read (`r` its result): the
    /// title's byte replaced by a per-pixel, per-frame hash.
    pub(super) fn rr_ray_number(&mut self, inst: &Inst, name: &str, r: V) -> Result<V, Why> {
        if self.ray_numbers.is_none() {
            return Ok(r);
        }
        // The prepass maps a byte b to (b + 0.5) / 256. Its two bytes are replaced by
        // 256 u - 0.5, so that the title's mapping receives u in [0, 1) at full precision.
        let offset = inst.machine.offset;
        let table_read = |p: &crate::ir::Program| {
            let source = inst.reads.iter().find(|r| matches!(r.0, Reg::V(_)))?.1;
            let load = p
                .blocks
                .iter()
                .flat_map(|b| &b.insts)
                .find(|i| i.name() == "buffer_load_format_x" && i.writes.iter().any(|w| w.1 == source))?;
            Some((source, load.reads.iter().find(|r| matches!(r.0, Reg::V(_)))?.1))
        };
        let site = match self.ray_numbers {
            Some(RayPass::Opaque) if [RAY_NUMBERS_CVT, RAY_NUMBERS_CVT + 4].contains(&offset) => {
                let native = |at: usize| self.x.p.blocks.iter().flat_map(|b| &b.insts).find(|i| i.machine.offset == at);
                let x = native(RAY_NUMBERS_PIXEL).and_then(|i| i.read(Reg::V(10))).ok_or("ray pixel X")?;
                let y = native(RAY_NUMBERS_PIXEL).and_then(|i| i.read(Reg::V(11))).ok_or("ray pixel Y")?;
                let attempt = native(RAY_NUMBERS_TRY).and_then(|i| i.read(Reg::S(15))).ok_or("ray try")?;
                let (x, y, attempt) = (self.i32_of(x)?, self.i32_of(y)?, self.i32_of(attempt)?);
                let c = self.cur;
                let sixteen = self.s.m.i32(16);
                let attempt = self.s.m.bin(c, Bin::Shl, attempt, sixteen);
                let x = self.s.m.bin(c, Bin::Xor, x, attempt);
                Some((x, y, offset == RAY_NUMBERS_CVT))
            }
            Some(RayPass::Water)
                if matches!(name, "v_cvt_f32_ubyte0" | "v_cvt_f32_ubyte1")
                    && let Some((word, index)) = table_read(self.x.p) =>
            {
                let (word, index) = (self.i32_of(word)?, self.i32_of(index)?);
                let Val::I32(group) = self.compute_id("groupId.i32", 94, 0) else { return Err("ray group") };
                let (e, i32t) = (self.s.entry, self.s.t.i32);
                let thread = self.s.op(e, "flattenedThreadIdInGroup.i32", Attr::ReadNone, i32t, 96, &[]);
                let c = self.cur;
                let m = &mut self.s.m;
                let (golden, eight) = (m.i32(0x9e37_79b9), m.i32(8));
                let x = m.bin(c, Bin::Mul, word, golden);
                let x = m.bin(c, Bin::Add, x, index);
                let y = m.bin(c, Bin::Shl, group, eight);
                let y = m.bin(c, Bin::Add, y, thread);
                Some((x, y, name == "v_cvt_f32_ubyte1"))
            }
            _ => None,
        };
        Ok(match site {
            Some((x, y, second)) => {
                let z = self.host_word(RootType::Other(USER_REFLECTION_FRAME), 0, 0);
                let c = self.cur;
                let f32t = self.s.t.f32;
                let m = &mut self.s.m;
                let sixteen = m.i32(16);
                // PCG3D (Jarzynski and Olano, "Hash Functions for GPU Rendering", 2020).
                let (mul, add) = (m.i32(1_664_525), m.i32(1_013_904_223));
                let mut v = [x, y, z].map(|a| {
                    let a = m.bin(c, Bin::Mul, a, mul);
                    m.bin(c, Bin::Add, a, add)
                });
                for round in 0..2 {
                    for (i, j, k) in [(0, 1, 2), (1, 2, 0), (2, 0, 1)] {
                        let p = m.bin(c, Bin::Mul, v[j], v[k]);
                        v[i] = m.bin(c, Bin::Add, v[i], p);
                    }
                    if round == 0 {
                        v = v.map(|a| {
                            let s = m.bin(c, Bin::LShr, a, sixteen);
                            m.bin(c, Bin::Xor, a, s)
                        });
                    }
                }
                let eight = m.i32(8);
                let bits = m.bin(c, Bin::LShr, v[usize::from(second)], eight);
                let u = m.cast(c, Cast::UiToFp, bits, f32t);
                let scale = m.f32((256.0f32 / 16_777_216.0).to_bits());
                let half = m.f32((-0.5f32).to_bits());
                let u = m.bin(c, Bin::Mul, u, scale);
                m.bin(c, Bin::Add, u, half)
            }
            None => r,
        })
    }

    /// The `v_cndmask_b32` at 0x0b94 of the ray budget cull pass (`r` its result): the
    /// adaptive codes' tag in bits 24 and 25.
    pub(super) fn rr_budget_tag(&mut self, c: usize, inst: &Inst, r: V) -> Result<V, Why> {
        if !(self.ray_budget_mask && inst.machine.offset == 0x0b94) {
            return Ok(r);
        }
        let native = |at: usize| self.x.p.blocks.iter().flat_map(|b| &b.insts).find(|i| i.machine.offset == at);
        let layer = native(0x0038).and_then(|i| i.read(Reg::S(6))).ok_or("reflection layer")?;
        let v21 = native(0x0a3c).and_then(|i| i.read(Reg::V(21))).ok_or("reflection adaptive v21")?;
        let (layer, v21) = (self.i32_of(layer)?, self.i32_of(v21)?);
        let keep_mask = self.host_word(RootType::Other(USER_REFLECTION_FRAME), 0, REFLECTION_KEEP_MASK);
        let m = &mut self.s.m;
        let zero = m.i32(0);
        let one = m.i32(1);
        let two = m.i32(2);
        let three = m.i32(3);
        let four = m.i32(4);
        let five = m.i32(5);
        let six = m.i32(6);
        let seven = m.i32(7);
        let eight = m.i32(8);
        let clear_bits = m.i32(!0x0300_0000u32);
        let twenty_four = m.i32(24);
        let is_opaque = m.cmp(c, pred::EQ, layer, zero);
        let is_glass = m.cmp(c, pred::EQ, layer, one);
        let is_water = m.cmp(c, pred::EQ, layer, two);
        let opaque_c = m.bin(c, Bin::And, keep_mask, seven);
        let g_sh = m.bin(c, Bin::LShr, keep_mask, four);
        let glass_c = m.bin(c, Bin::And, g_sh, seven);
        let w_sh = m.bin(c, Bin::LShr, keep_mask, eight);
        let water_c = m.bin(c, Bin::And, w_sh, seven);
        let count = m.select(c, is_water, water_c, zero);
        let count = m.select(c, is_glass, glass_c, count);
        let count = m.select(c, is_opaque, opaque_c, count);
        let is_adapt_lo = m.cmp(c, pred::EQ, count, five);
        let is_adapt_med = m.cmp(c, pred::EQ, count, six);
        let is_adapt_hi = m.cmp(c, pred::EQ, count, seven);
        let is_adapt = m.bin(c, Bin::Or, is_adapt_lo, is_adapt_med);
        let is_adapt = m.bin(c, Bin::Or, is_adapt, is_adapt_hi);
        let tier_raw = m.bin(c, Bin::Sub, v21, one);
        let adapt_tier = m.bin(c, Bin::And, tier_raw, three);
        // Code 5 (low): v12 {0,1,2,3} -> tag {0,1,2,2} ({1/16, 1/8, 1/4, 1/4}).
        // Code 6 (medium): v12 {0,1,2,3} -> tag {1,2,3,3} ({1/8, 1/4, 1/2, 1/2}).
        // Code 7 (high): v12 {0,1,2,3} -> tag {0,1,2,3} ({1/4, 1/2, 3/4, 1.0}).
        let cap_lo = m.cmp(c, pred::IUGT, adapt_tier, two);
        let tag_lo = m.select(c, cap_lo, two, adapt_tier);
        let plus1 = m.bin(c, Bin::Add, adapt_tier, one);
        let cap_med = m.cmp(c, pred::IUGT, plus1, three);
        let tag_med = m.select(c, cap_med, three, plus1);
        let tag = m.select(c, is_adapt_med, tag_med, tag_lo);
        let tag = m.select(c, is_adapt_hi, adapt_tier, tag);
        let cleared = m.bin(c, Bin::And, r, clear_bits);
        let tag_shifted = m.bin(c, Bin::Shl, tag, twenty_four);
        let tagged = m.bin(c, Bin::Or, cleared, tag_shifted);
        Ok(m.select(c, is_adapt, tagged, r))
    }

    /// An integer instruction's result `r` in the opaque ray pre-pass: the sample-table texel
    /// (`y << 7 | x`, 128x128 texels, 8 layers chosen by `frame mod history length`) shifted by
    /// a fixed torus offset for each 8-frame cycle of the title's 64-frame counter.
    pub(super) fn rr_sample_texel(&mut self, inst: &Inst, name: &str, r: V) -> Result<V, Why> {
        Ok(match self.sample_cycle {
            Some(cycle) if inst.machine.offset == cycle.table && name == "v_and_or_b32" => {
                let frame = self
                    .x
                    .p
                    .blocks
                    .iter()
                    .flat_map(|b| &b.insts)
                    .find(|i| i.machine.offset == cycle.frame_read)
                    .and_then(|i| i.read(Reg::S(cycle.frame_sgpr)))
                    .ok_or("ray prepass frame counter")?;
                let frame = self.i32_of(frame)?;
                let c = self.cur;
                let m = &mut self.s.m;
                let (three, seven, mask) = (m.i32(3), m.i32(7), m.i32(127));
                let phase = m.bin(c, Bin::LShr, frame, three);
                let phase = m.bin(c, Bin::And, phase, seven);
                let [sx, sy] = [37, 89].map(|step| m.i32(step));
                let ox = m.bin(c, Bin::Mul, phase, sx);
                let oy = m.bin(c, Bin::Mul, phase, sy);
                let x = m.bin(c, Bin::Add, r, ox);
                let x = m.bin(c, Bin::And, x, mask);
                let y = m.bin(c, Bin::LShr, r, seven);
                let y = m.bin(c, Bin::Add, y, oy);
                let y = m.bin(c, Bin::And, y, mask);
                let y = m.bin(c, Bin::Shl, y, seven);
                m.bin(c, Bin::Or, y, x)
            }
            _ => r,
        })
    }

    /// A compare's lane result `r`: the ray budget cull's `v_cmpx_ne_u32` at 0x0a4c and the
    /// material mask pass's dither tests, as Ray Reconstruction wants them.
    pub(super) fn rr_compare(&mut self, c: usize, inst: &Inst, r: V) -> Result<V, Why> {
        // With LARP_RR=1, replace the title's irregular adaptive ray budget on opaque (layer 0)
        // and glass (layer 1) with isotropic 2x2 block-stratified sub-sampling (uniform S_4
        // permutation per 2x2 block, refreshed every 4-frame cycle) driven by
        // `REFLECTION_KEEP_MASK` (bits 0..3 opaque count 1..=4, bits 4..7 glass count 1..=4; 0
        // leaves the title's budget intact, including for water on layer 2).
        let r = if self.ray_budget_mask && inst.machine.offset == 0x0a4c && inst.name() == "v_cmpx_ne_u32" {
            let native = |at: usize| self.x.p.blocks.iter().flat_map(|b| &b.insts).find(|i| i.machine.offset == at);
            let layer = native(0x0038).and_then(|i| i.read(Reg::S(6))).ok_or("reflection layer")?;
            let px = native(0x019c).and_then(|i| i.read(Reg::V(2))).ok_or("reflection pixel X")?;
            let py = native(0x01a0).and_then(|i| i.read(Reg::V(3))).ok_or("reflection pixel Y")?;
            let v21 = native(0x0a3c).and_then(|i| i.read(Reg::V(21))).ok_or("reflection adaptive v21")?;
            let (layer, px, py, v21) = (self.i32_of(layer)?, self.i32_of(px)?, self.i32_of(py)?, self.i32_of(v21)?);
            let frame = self.host_word(RootType::Other(USER_REFLECTION_FRAME), 0, 0);
            let keep_mask = self.host_word(RootType::Other(USER_REFLECTION_FRAME), 0, REFLECTION_KEEP_MASK);
            let m = &mut self.s.m;
            let zero = m.i32(0);
            let one = m.i32(1);
            let two = m.i32(2);
            let three = m.i32(3);
            let four = m.i32(4);
            let five = m.i32(5);
            let six = m.i32(6);
            let seven = m.i32(7);
            let eight = m.i32(8);
            let fifteen = m.i32(15);
            let sixteen = m.i32(16);
            let is_opaque = m.cmp(c, pred::EQ, layer, zero);
            let is_glass = m.cmp(c, pred::EQ, layer, one);
            let is_water = m.cmp(c, pred::EQ, layer, two);
            let opaque_count = m.bin(c, Bin::And, keep_mask, seven);
            let glass_shifted = m.bin(c, Bin::LShr, keep_mask, four);
            let glass_count = m.bin(c, Bin::And, glass_shifted, seven);
            let water_shifted = m.bin(c, Bin::LShr, keep_mask, eight);
            let water_count = m.bin(c, Bin::And, water_shifted, seven);
            let count = m.select(c, is_water, water_count, zero);
            let count = m.select(c, is_glass, glass_count, count);
            let count = m.select(c, is_opaque, opaque_count, count);
            let override_active = m.cmp(c, pred::NE, count, zero);
            // Isotropic block-stratified sub-sampling (no bit-27 pinning; ultra uses 1.00 spp):
            // - codes 1..=4: fixed 2x2 S_4 permutation (0.25/0.50/0.75/1.00 spp, 4-frame cycle).
            // - code 5 (low): v12 adaptive {1/16, 1/8, 1/4, 1/4} over a 16-frame cycle.
            // - code 6 (medium): v12 adaptive {1/8, 1/4, 1/2, 1/2} over a 16-frame cycle.
            // - code 7 (high): v12 adaptive {1/4, 1/2, 3/4, 1.00} over a 4-frame cycle.
            let is_adapt_lo = m.cmp(c, pred::EQ, count, five);
            let is_adapt_med = m.cmp(c, pred::EQ, count, six);
            let is_adapt_hi = m.cmp(c, pred::EQ, count, seven);
            let is_adapt_sub = m.bin(c, Bin::Or, is_adapt_lo, is_adapt_med);
            let bx = m.bin(c, Bin::LShr, px, one);
            let by = m.bin(c, Bin::LShr, py, one);
            let cyc4 = m.bin(c, Bin::LShr, frame, two);
            let cyc16 = m.bin(c, Bin::LShr, frame, four);
            let cycle = m.select(c, is_adapt_sub, cyc16, cyc4);
            let bx_hi = m.bin(c, Bin::Shl, bx, sixteen);
            let coord = m.bin(c, Bin::Or, bx_hi, by);
            let k_golden = m.i32(0x9e37_79b9);
            let k_tag = m.i32(0x424c_4b53);
            let k_super_tag = m.i32(0x5355_5052);
            let k_mul1 = m.i32(0x21f0_aaad);
            let k_mul2 = m.i32(0xf35a_2d97);
            let mask16 = m.i32(0xffff);
            let seventeen = m.i32(17);
            let eighteen = m.i32(18);
            let lx = m.bin(c, Bin::And, px, one);
            let ly = m.bin(c, Bin::And, py, one);
            let sbx = m.bin(c, Bin::LShr, bx, one);
            let sby = m.bin(c, Bin::LShr, by, one);
            let sbx_hi = m.bin(c, Bin::Shl, sbx, sixteen);
            let scoord = m.bin(c, Bin::Or, sbx_hi, sby);
            let slx = m.bin(c, Bin::And, bx, one);
            let sly = m.bin(c, Bin::And, by, one);
            let mut s4_perm = |coord: V, cyc: V, tag: V, lx: V, ly: V| {
                let mut rng = m.bin(c, Bin::Xor, coord, k_golden);
                for mix in [cyc, tag] {
                    let l6 = m.bin(c, Bin::Shl, rng, six);
                    let r2 = m.bin(c, Bin::LShr, rng, two);
                    let sum = m.bin(c, Bin::Add, mix, l6);
                    let sum = m.bin(c, Bin::Add, sum, r2);
                    rng = m.bin(c, Bin::Xor, rng, sum);
                }
                let s1 = m.bin(c, Bin::LShr, rng, sixteen);
                rng = m.bin(c, Bin::Xor, rng, s1);
                rng = m.bin(c, Bin::Mul, rng, k_mul1);
                let s2 = m.bin(c, Bin::LShr, rng, fifteen);
                rng = m.bin(c, Bin::Xor, rng, s2);
                rng = m.bin(c, Bin::Mul, rng, k_mul2);
                let s3 = m.bin(c, Bin::LShr, rng, fifteen);
                let h = m.bin(c, Bin::Xor, rng, s3);
                let h_lo = m.bin(c, Bin::And, h, mask16);
                let h_x3 = m.bin(c, Bin::Mul, h_lo, three);
                let pairing = m.bin(c, Bin::LShr, h_x3, sixteen);
                let p_is_0 = m.cmp(c, pred::EQ, pairing, zero);
                let p_is_1 = m.cmp(c, pred::EQ, pairing, one);
                let diag = m.bin(c, Bin::Xor, lx, ly);
                let hi_raw = m.select(c, p_is_1, lx, diag);
                let hi_raw = m.select(c, p_is_0, ly, hi_raw);
                let lo_raw = m.select(c, p_is_0, lx, ly);
                let b16 = m.bin(c, Bin::LShr, h, sixteen);
                let b16 = m.bin(c, Bin::And, b16, one);
                let hi = m.bin(c, Bin::Xor, hi_raw, b16);
                let hi_is_0 = m.cmp(c, pred::EQ, hi, zero);
                let b17 = m.bin(c, Bin::LShr, h, seventeen);
                let b18 = m.bin(c, Bin::LShr, h, eighteen);
                let flip_lo = m.select(c, hi_is_0, b17, b18);
                let flip_lo = m.bin(c, Bin::And, flip_lo, one);
                let lo = m.bin(c, Bin::Xor, lo_raw, flip_lo);
                let hi_shl = m.bin(c, Bin::Shl, hi, one);
                m.bin(c, Bin::Or, hi_shl, lo)
            };
            let quarter = s4_perm(coord, cycle, k_tag, lx, ly);
            let super_q = s4_perm(scoord, cycle, k_super_tag, slx, sly);
            let tier_raw = m.bin(c, Bin::Sub, v21, one);
            let adapt_tier = m.bin(c, Bin::And, tier_raw, three);
            // Codes 1..=4 (fixed 2x2 S_4) and code 7 (high adaptive: count = adapt_tier + 1).
            let hi_count = m.bin(c, Bin::Add, adapt_tier, one);
            let eff_c4 = m.select(c, is_adapt_hi, hi_count, count);
            let f_step = m.bin(c, Bin::Mul, frame, eff_c4);
            let slot_raw = m.bin(c, Bin::Sub, quarter, f_step);
            let slot = m.bin(c, Bin::And, slot_raw, three);
            let sub4 = m.cmp(c, pred::IULT, slot, eff_c4);
            // Codes 5..=6 (low/medium adaptive S_4): tag 0 -> 1/16, 1 -> 1/8, 2 -> 1/4, 3 -> 1/2.
            let f_par = m.bin(c, Bin::And, frame, one);
            let f_par2 = m.bin(c, Bin::Shl, f_par, one);
            let s8_raw = m.bin(c, Bin::Sub, super_q, f_par2);
            let s8 = m.bin(c, Bin::And, s8_raw, three);
            let s8_ok = m.cmp(c, pred::IULT, s8, two);
            let f_half = m.bin(c, Bin::LShr, frame, one);
            let q8_raw = m.bin(c, Bin::Sub, quarter, f_half);
            let q8 = m.bin(c, Bin::And, q8_raw, three);
            let q8_ok = m.cmp(c, pred::EQ, q8, zero);
            let sub8 = m.bin(c, Bin::And, s8_ok, q8_ok);
            let s16_raw = m.bin(c, Bin::Sub, super_q, frame);
            let s16 = m.bin(c, Bin::And, s16_raw, three);
            let s16_ok = m.cmp(c, pred::EQ, s16, zero);
            let q16_raw = m.bin(c, Bin::Sub, quarter, cyc4);
            let q16 = m.bin(c, Bin::And, q16_raw, three);
            let q16_ok = m.cmp(c, pred::EQ, q16, zero);
            let sub16 = m.bin(c, Bin::And, s16_ok, q16_ok);
            let q4_raw = m.bin(c, Bin::Sub, quarter, frame);
            let q4 = m.bin(c, Bin::And, q4_raw, three);
            let sub_q = m.cmp(c, pred::EQ, q4, zero);
            let f_dbl = m.bin(c, Bin::Shl, frame, one);
            let h4_raw = m.bin(c, Bin::Sub, quarter, f_dbl);
            let h4 = m.bin(c, Bin::And, h4_raw, three);
            let sub_h = m.cmp(c, pred::IULT, h4, two);
            let cap_lo = m.cmp(c, pred::IUGT, adapt_tier, two);
            let tag_lo = m.select(c, cap_lo, two, adapt_tier);
            let cap_med = m.cmp(c, pred::IUGT, hi_count, three);
            let tag_med = m.select(c, cap_med, three, hi_count);
            let tag = m.select(c, is_adapt_med, tag_med, tag_lo);
            let tag_is_1 = m.cmp(c, pred::EQ, tag, one);
            let tag_is_2 = m.cmp(c, pred::EQ, tag, two);
            let tag_is_3 = m.cmp(c, pred::EQ, tag, three);
            let sub_adapt = m.select(c, tag_is_1, sub8, sub16);
            let sub_adapt = m.select(c, tag_is_2, sub_q, sub_adapt);
            let sub_adapt = m.select(c, tag_is_3, sub_h, sub_adapt);
            let traced = m.select(c, is_adapt_sub, sub_adapt, sub4);
            m.select(c, override_active, traced, r)
        } else {
            r
        };
        // The material mask pass sets stencil bit 2 (no ray) where its roughness and view
        // term is above an interleaved gradient noise. With the title's reflection denoiser
        // disabled under LARP_RR=1, those dithered holes are not filled by any pass and create
        // grainy steep-angle floor reflections, so keep bit 2 only where the term reaches 1.
        Ok(
            if self.reflection_dither && REFLECTION_DITHER_TESTS.contains(&inst.machine.offset) && inst.name() == "v_cmp_gt_f32" {
                let term = self.fsrc(inst, 0)?;
                let one = self.s.m.f32(1.0f32.to_bits());
                self.s.m.cmp(self.cur, pred::OGE, term, one)
            } else {
                r
            },
        )
    }
}
