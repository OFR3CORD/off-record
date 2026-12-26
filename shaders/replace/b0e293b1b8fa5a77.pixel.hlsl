// b0e293b1b8fa5a77, pixel: a G-buffer material pass (five render targets, alpha-test
// discard at the end; no depth output). Near-duplicate of 47ec43235084505f:
// the translations' disassemblies differ in exactly two t252 table
// offsets (416/224 here), everything else identical, so both files come
// from one transform pipeline. What the values mean is not read here;
// the arithmetic is the translation's, which is the console's.
//
// The code: the translation decompiled in two steps (dxil-spirv, then
// SPIRV-Cross), with one change to the SPIR-V between them: dxil-spirv's
// helper for a first-lane read (ballot of non-helper lanes, find-lsb,
// shuffle, fallback 0), which SPIRV-Cross cannot write, is
// OpGroupNonUniformBroadcastFirst, written WaveReadLaneFirst, the
// translation's own operation; the all-helper fallback difference is
// unobservable (helper results are discarded). Bindings restored as
// the translation makes them: user data b0 space0, 16 dwords, of which
// dwords 8, 9, 10 and 14 are read (8 and 9 as view-table bases through
// t252, 10 a table base component, 14 an offset base); t252 and t253 space1; immediate
// samplers s0 (comparison) and s1, plus sampler-heap samplers; heap
// views typed as the translation's handles (ByteAddressBuffer,
// Texture2D<float4>, Texture2DArray<float4>, SamplerState). The
// signature is the translation's, register for register: SV_Position
// (0, noperspective), COLOR1 (1), TEXCOORD0+TEXCOORD9 (2), TEXCOORD1
// (3), TEXCOORD4 (4), TEXCOORD3 (5), COLOR2 (6), TEXCOORD10 (7),
// TEXCOORD17 (8, nointerpolation); SV_Target0-3 xyzw, SV_Target4 xy.
//
// Changes from the translation, in order (each phase file kept beside
// the notes; the dedup phase is the bit-identical state):
// - descriptor/load dedup: the 16 t252 table reads name 16 distinct
//   (base, offset) pairs, so there is nothing to dedup there, and no
//   two load expressions in the decompile are textually identical.
//   What does apply: the decompile scalarized the translation's
//   vector raw loads (14 mask-15 of 119) into per-dword loads (137).
//   Exact consecutive patterns are recombined (2 Load4, 4 Load3,
//   1 Load2, plus 2 partial undef-component patterns via Load4
//   swizzles), bringing rawBufferLoad back to 119. Same receiver,
//   same dwords, out-of-bounds components read 0 either way. And the
//   one loop-invariant descriptor resolution inside the cluster loop
//   (t252 read at _170+2272, its t253 shift, slot and base) is hoisted
//   above the loop; it depends only on user data and constants.
// - the 7 manual float-to-half sequences are the truncate-and-
//   saturate type ((abs - 939524096) >> 13, overflow clamped to the
//   largest finite half 31743, only exact infinity gives 31744), not
//   round-to-nearest-even. They are replaced by f32tof16(): at most
//   one half ulp different in about half the values, and overflow
//   gives infinity where the sequence saturates. Visually identical
//   only, not bit-identical. Compiled: 7 legacyF32ToF16.
// - zero-guarded multiplies: 110 sites in the decompile (59 of 91
//   var-var fmul in the translation). 35 dropped to the plain product
//   after a sink audit; 75 kept because their product can reach a
//   branch, the discard condition, an address (sample/load/heap
//   index) or a quad-derivative read. Dropping changes a result only
//   for 0 x inf/NaN (0 becomes NaN).
// - divisions: 18 in the decompile, 1 converted to rcp() (_2562,
//   shading-only sqrt/clamp chain into SV_Target3). The rest stay
//   exact: they reach branches, the discard, addresses or derivative
//   reads, or their quotient bits are classified via asuint, or the
//   quotient feeds integer packing. `precise` is stripped from 82 of
//   298 declarations, only where the value cannot reach any of those
//   sinks and stripping does not remove the last precise anchor of a
//   sink-feeding chain (9 kept for that reason alone). Compiled:
//   fdiv fast 2, fmul fast 35, fadd fast 11.
// - manual quad derivatives (19 QuadReadLaneAt, 4 quadOp) are kept
//   as the translation computes them; no ddx/ddy substitution. The
//   discard (demote_cond, quad-OR of the alpha-test condition) and
//   its whole feeding chain stay exact.
//
// Not established:
// - The decompile is taken to compute what the translation computes;
//   results were not compared by running either. Compiled op counts
//   match the translation's (samples 11, stores 18, discards 6, quad
//   reads 19, first-lane reads 2, helper reads 3, raw loads 119,
//   heap handles 29); legacyF16ToF32 is 15 vs 19 (dxc CSE of
//   duplicate unpacks, a pure function) and fdiv 19 vs 17.
// - No pipeline was made of this file offline; signature and bindings
//   were compared part for part with the translation's and match.

#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
// The constant views the program's translation reads through root SRVs of its own, read so in the direct form
// (tools/direct_views.py; register, root parameter of the table, entry, end of the bytes read).
LARP_DIRECT_VIEW(128, 2, 0, 288);
LARP_DIRECT_VIEW(129, 1, 13, 208);

static uint _723;
static bool _3540;

#ifdef LARP_QUAD_MASK
// The quad mask variant (`quad/`, `shader_replace::apply_quad`): one row more,
// whose first dword (user data dword 20) is the draw's quad sample mask.
cbuffer UserData : register(b0, space0) { uint4 ud_raw[6]; };
#else
cbuffer UserData : register(b0, space0) { uint4 ud_raw[5]; };
#endif
// NVIDIA USER_ZERO (larp shader.rs): rows read at row + a dword the host sets to 0
// (dword 17, Other(266)), so the driver cannot name the row at compile time.
uint4 udz(uint r) { return ud_raw[r + ud_raw[4].y]; }


ByteAddressBuffer _24 : register(t252, space1);   // the tables' lists of view slots
ByteAddressBuffer _25 : register(t253, space1);   // per slot, the raw view's shift
SamplerComparisonState _33 : register(s0, space0);
SamplerState _34 : register(s1, space0);

ByteAddressBuffer heap_bab(uint i) { ByteAddressBuffer r = ResourceDescriptorHeap[i]; return r; }
Texture2D<float4> heap_tex2d(uint i) { Texture2D<float4> r = ResourceDescriptorHeap[i]; return r; }
Texture2DArray<float4> heap_tex2darray(uint i) { Texture2DArray<float4> r = ResourceDescriptorHeap[i]; return r; }
SamplerState heap_sampler(uint i) { SamplerState r = SamplerDescriptorHeap[i]; return r; }

static float4 gl_FragCoord;
static float4 COLOR_1;
static float2 TEXCOORD;
static float TEXCOORD_9;
static float3 TEXCOORD_1;
static float4 TEXCOORD_4;
static float3 TEXCOORD_3;
static float4 COLOR_2;
static float4 TEXCOORD_10;
static float4 TEXCOORD_17;
static float4 SV_Target = 0.0f.xxxx;
static float4 SV_Target_1 = 0.0f.xxxx;
static float4 SV_Target_2 = 0.0f.xxxx;
static float4 SV_Target_3 = 0.0f.xxxx;
static float2 SV_Target_4 = 0.0f.xx;

struct SPIRV_Cross_Input
{
    noperspective float4 gl_FragCoord : SV_Position;
    float4 COLOR_1 : COLOR1;
    float2 TEXCOORD : TEXCOORD0;
    float TEXCOORD_9 : TEXCOORD9;
    float3 TEXCOORD_1 : TEXCOORD1;
    float4 TEXCOORD_4 : TEXCOORD4;
    float3 TEXCOORD_3 : TEXCOORD3;
    float4 COLOR_2 : COLOR2;
    float4 TEXCOORD_10 : TEXCOORD10;
    nointerpolation float4 TEXCOORD_17 : TEXCOORD17;
};

struct SPIRV_Cross_Output
{
    float4 SV_Target : SV_Target0;
    float4 SV_Target_1 : SV_Target1;
    float4 SV_Target_2 : SV_Target2;
    float4 SV_Target_3 : SV_Target3;
    float2 SV_Target_4 : SV_Target4;
};

uint spvPackHalf2x16(float2 value)
{
    uint2 Packed = f32tof16(value);
    return Packed.x | (Packed.y << 16);
}

float2 spvUnpackHalf2x16(uint value)
{
    return f16tof32(uint2(value & 0xffff, value >> 16));
}

uint WaveReadFirstLane(uint _1273, bool _1274)
{
    return WaveReadLaneFirst(_1273);
}

void demote_cond(bool _3649)
{
    if (_3649)
    {
        discard;
    }
}

void frag_main()
{
    float _67 = 1.0f / gl_FragCoord.w;
    uint4 _74 = udz(2);
    uint _75 = _74.y;
    uint4 _78 = udz(3);
    uint _79 = _78.z;
    uint _80 = _79 + 4u;
    uint _81 = _79 + 20u;
    uint _85 = asuint(TEXCOORD_4.x);
    uint _86 = _79 + 12u;
    uint _90 = asuint(TEXCOORD_1.z);
    uint _134 = (f32tof16(asfloat(_85)) & 65535u);
    uint _138 = asuint(TEXCOORD_4.y);
    uint _165 = (f32tof16(asfloat(_90)) & 65535u);
    uint _170 = _74.x;
    uint _184 = _24.Load(min((((_170 + 2752u) >> 5u) << 2u), 2147483584u));
    bool _186 = (_184 >> 31u) != 0u;
    uint _190 = min((_186 ? HEAP_VIEW_SLOT : _184), NULL_SLOT);
    uint _204 = _186 ? (_184 << 4u) : _25.Load(min((min(_184, 2097151u) << 2u), 2147483584u));
    uint _205 = _79 + _204;
    uint _214 = _80 + _204;
    uint _223 = _81 + _204;
    uint _261 = asuint(TEXCOORD_4.z);
    uint _262 = _86 + _204;
    uint _271 = _79 + 16u;
    float2 _272 = spvUnpackHalf2x16(_165);
    float _273 = _272.x;
    float2 _274 = spvUnpackHalf2x16(_134);
    float _275 = _274.x;
    uint _278 = _271 + _204;
    uint _313 = (f32tof16(asfloat(_261)) & 65535u);
    uint _316 = asuint(TEXCOORD_4.w);
    uint _326 = LARP_DIRECT_WORD(129, _24.Load(min((((_75 + 416u) >> 5u) << 2u), 2147483584u)));
    bool _328 = (_326 >> 31u) != 0u;
    uint _332 = min((_328 ? HEAP_VIEW_SLOT : _326), NULL_SLOT);
    uint _338 = min(((_328 ? (_326 << 4u) : 0u) + 192u), 2147483584u) >> 2u;
    float3 _349 = asfloat(LARP_DIRECT_OR(129, heap_bab(_332)).Load3((_338) << 2u));
    float _350 = _349.x;
    float _351 = _349.y;
    uint _385 = asuint(TEXCOORD_1.x);
    uint _402 = _24.Load(min((((_75 + 96u) >> 5u) << 2u), 2147483584u));
    bool _404 = (_402 >> 31u) != 0u;
    uint _407 = min((_404 ? HEAP_VIEW_SLOT : _402), NULL_SLOT);
    uint _418 = _404 ? (_402 << 4u) : _25.Load(min((min(_402, 2097151u) << 2u), 2147483584u));
    uint _419 = 20u + _418;
    uint _427 = heap_bab(_407).Load(min(((_419 < _418) ? 20u : _419), 2147483584u));
    uint _454 = (f32tof16(asfloat(_385)) & 65535u);
    uint _457 = asuint(TEXCOORD_1.y);
    float2 _460 = spvUnpackHalf2x16(_454);
    float _461 = _460.x;
    float2 _462 = spvUnpackHalf2x16((f32tof16(asfloat(_138)) & 65535u));
    float _463 = _462.x;
    float2 _495 = spvUnpackHalf2x16(_313);
    float _496 = _495.x;
    precise float _497 = (-0.0f) - mad(_273, _275, 0.0f);
    float2 _501 = spvUnpackHalf2x16((_457 & 4294901760u) | ((f32tof16(asfloat(_457)) & 65535u)));
    float _502 = _501.x;
    precise float _504 = (-0.0f) - mad(_461, _463, 0.0f);
    float2 _506 = spvUnpackHalf2x16((f32tof16(asfloat(_316)) & 65535u));
    float _507 = _506.x;
    float _508 = mad(mad(_461, _496, _497), _507, 0.0f);
    float2 _510 = spvUnpackHalf2x16(_134 & 65535u);
    float _511 = _510.x;
    precise float _512 = (-0.0f) - mad(_502, _496, 0.0f);
    float _514 = mad(mad(_502, _275, _504), _507, 0.0f);
    float2 _516 = spvUnpackHalf2x16(_313 & 65535u);
    float _517 = _516.x;
    float2 _521 = spvUnpackHalf2x16(_454 & 65535u);
    float _522 = _521.x;
    uint _523 = (_427 * 48u) + 36u;
    float _525 = mad(mad(_273, _463, _512), _507, 0.0f);
    uint _535 = _24.Load(min((((_170 + 2848u) >> 5u) << 2u), 2147483584u));
    bool _537 = (_535 >> 31u) != 0u;
    uint _551 = _537 ? (_535 << 4u) : _25.Load(min((min(_535, 2097151u) << 2u), 2147483584u));
    uint _552 = _523 + _551;
    uint _570 = _24.Load(min((((_75 + 224u) >> 5u) << 2u), 2147483584u));
    bool _572 = (_570 >> 31u) != 0u;
    uint _575 = min((_572 ? HEAP_VIEW_SLOT : _570), NULL_SLOT);
    uint _586 = _572 ? (_570 << 4u) : _25.Load(min((min(_570, 2097151u) << 2u), 2147483584u));
    uint _587 = 16u + _586;
    uint _595 = 20u + _586;
    uint _603 = 24u + _586;
    uint _612 = 28u + _586;
    uint _621 = 32u + _586;
    uint _630 = 36u + _586;
    uint _638 = 40u + _586;
    uint _647 = 44u + _586;
    uint _656 = 48u + _586;
    uint _664 = 68u + _586;
    float _672 = asfloat(heap_bab(_575).Load(min(((_664 < _586) ? 68u : _664), 2147483584u)));
    uint _673 = 72u + _586;
    float _681 = asfloat(heap_bab(_575).Load(min(((_673 < _586) ? 72u : _673), 2147483584u)));
    uint _682 = 76u + _586;
    uint _691 = 80u + _586;
    precise float _700 = gl_FragCoord.y + gl_FragCoord.y;
    precise float _701 = gl_FragCoord.x + gl_FragCoord.x;
    uint _710 = LARP_DIRECT_WORD(128, _24.Load(min(((_74.z >> 5u) << 2u), 2147483584u)));
    bool _712 = (_710 >> 31u) != 0u;
    uint _715 = _712 ? (_710 << 4u) : 0u;
    uint _716 = min((_712 ? HEAP_VIEW_SLOT : _710), NULL_SLOT);
    uint _722 = min((_715 + 144u), 2147483584u) >> 2u;
    float4 _731 = asfloat(uint4(_723, _723, LARP_DIRECT_OR(128, heap_bab(_716)).Load4((_722) << 2u).zw));
    float _733 = _731.w;
    float2 _735 = spvUnpackHalf2x16(_165 & 65535u);
    float _736 = _735.x;
    precise float _737 = TEXCOORD_3.y - _351;
    precise float _738 = TEXCOORD_3.z - _349.z;
    precise float _739 = (-0.0f) - _700;
    float _740 = mad(_739, asfloat(heap_bab(_575).Load(min(((_691 < _586) ? 80u : _691), 2147483584u))), 1.0f);
    float _741 = mad(_701, asfloat(heap_bab(_575).Load(min(((_682 < _586) ? 76u : _682), 2147483584u))), -1.0f);
    float _746 = mad(asfloat(heap_bab(_575).Load(min(((_638 < _586) ? 40u : _638), 2147483584u))), _741, mad(_740, asfloat(heap_bab(_575).Load(min(((_647 < _586) ? 44u : _647), 2147483584u))), asfloat(heap_bab(_575).Load(min(((_656 < _586) ? 48u : _656), 2147483584u)))));
    uint _756 = _24.Load(min((((_170 + 1600u) >> 5u) << 2u), 2147483584u));
    bool _758 = (_756 >> 31u) != 0u;
    uint _761 = min((_758 ? HEAP_VIEW_SLOT : _756), NULL_SLOT);
    uint _772 = _758 ? (_756 << 4u) : _25.Load(min((min(_756, 2097151u) << 2u), 2147483584u));
    uint _773 = 532u + _772;
    uint _783 = 536u + _772;
    float _791 = asfloat(heap_bab(_761).Load(min(((_783 < _772) ? 536u : _783), 2147483584u)));
    float _792 = mad(asfloat(heap_bab(_575).Load(min(((_587 < _586) ? 16u : _587), 2147483584u))), _741, mad(_740, asfloat(heap_bab(_575).Load(min(((_595 < _586) ? 20u : _595), 2147483584u))), asfloat(heap_bab(_575).Load(min(((_603 < _586) ? 24u : _603), 2147483584u)))));
    float _793 = mad(asfloat(heap_bab(_575).Load(min(((_612 < _586) ? 28u : _612), 2147483584u))), _741, mad(_740, asfloat(heap_bab(_575).Load(min(((_621 < _586) ? 32u : _621), 2147483584u))), asfloat(heap_bab(_575).Load(min(((_630 < _586) ? 36u : _630), 2147483584u)))));
    float _794 = _746 * _67;
    bool _796 = _67 == 0.0f;
    float _798 = _794;
    precise float _799 = _792 * _67;
    float _802 = ((_792 == 0.0f) || _796) ? 0.0f : _799;
    precise float _803 = _793 * _67;
    float _806 = ((_793 == 0.0f) || _796) ? 0.0f : _803;
    precise float _807 = TEXCOORD_3.x - _350;
    uint _1119;
    if ((heap_bab(_761).Load(min(((_773 < _772) ? 532u : _773), 2147483584u)) & 1u) == 0u)
    {
        uint _1039 = 160u + _772;
        uint _1048 = 164u + _772;
        uint _1057 = 168u + _772;
        uint _1066 = 148u + _772;
        uint _1075 = 152u + _772;
        uint _1084 = 156u + _772;
        _1119 = asuint(heap_tex2d(min(_24.Load(min((((_170 + 5216u) >> 5u) << 2u), 2147483584u)), NULL_SLOT)).SampleCmpLevelZero(_33, float2(mad(asfloat(heap_bab(_761).Load(min(((_1066 < _772) ? 148u : _1066), 2147483584u))), _807, asfloat(heap_bab(_761).Load(min(((_1039 < _772) ? 160u : _1039), 2147483584u)))), mad(asfloat(heap_bab(_761).Load(min(((_1075 < _772) ? 152u : _1075), 2147483584u))), _737, asfloat(heap_bab(_761).Load(min(((_1048 < _772) ? 164u : _1048), 2147483584u))))), clamp(mad(asfloat(heap_bab(_761).Load(min(((_1084 < _772) ? 156u : _1084), 2147483584u))), _738, asfloat(heap_bab(_761).Load(min(((_1057 < _772) ? 168u : _1057), 2147483584u)))), 0.0f, 1.0f)).xxxx.x);
    }
    else
    {
        uint _832 = 172u + _772;
        uint _841 = 176u + _772;
        uint _850 = 180u + _772;
        uint _859 = 184u + _772;
        uint _868 = 188u + _772;
        uint _877 = 192u + _772;
        uint _885 = 468u + _772;
        uint _894 = heap_bab(_761).Load(min(((_885 < _772) ? 468u : _885), 2147483584u));
        uint _895 = 472u + _772;
        uint _904 = heap_bab(_761).Load(min(((_895 < _772) ? 472u : _895), 2147483584u));
        uint _905 = 504u + _772;
        float _924 = (-0.0f) - spvUnpackHalf2x16(_904 >> 16u).x;
        float4 _943 = heap_tex2d(min(_24.Load(min((((_170 + 5184u) >> 5u) << 2u), 2147483584u)), NULL_SLOT)).Sample(_34, float2(mad(asfloat(heap_bab(_761).Load(min(((_832 < _772) ? 172u : _832), 2147483584u))), _807, asfloat(heap_bab(_761).Load(min(((_859 < _772) ? 184u : _859), 2147483584u)))), mad(asfloat(heap_bab(_761).Load(min(((_841 < _772) ? 176u : _841), 2147483584u))), _737, asfloat(heap_bab(_761).Load(min(((_868 < _772) ? 188u : _868), 2147483584u))))));
        float _950 = (-0.0f) - spvUnpackHalf2x16(heap_bab(_761).Load(min(((_905 < _772) ? 504u : _905), 2147483584u))).x;
        float _952 = 1.0f / mad(spvUnpackHalf2x16(_904).x, 1.0f, _924);
        uint _953 = asuint(_952);
        float _954 = 1.0f / mad(spvUnpackHalf2x16(_894).x, 1.0f, _950);
        uint _955 = asuint(_954);
        uint _958 = (_953 >> 23u) & 255u;
        bool _963 = _958 == 255u;
        bool _964 = (_953 & 8388607u) == 0u;
        uint _973 = _963 ? 9u : ((_958 == 0u) ? (_964 ? 6u : 7u) : 8u);
        uint _990 = (_955 >> 23u) & 255u;
        bool _994 = _990 == 255u;
        bool _995 = (_955 & 8388607u) == 0u;
        uint _1000 = _994 ? 9u : ((_990 == 0u) ? (_995 ? 6u : 7u) : 8u);
        float _1012 = clamp(mad(asfloat(heap_bab(_761).Load(min(((_850 < _772) ? 180u : _850), 2147483584u))), _738, asfloat(heap_bab(_761).Load(min(((_877 < _772) ? 192u : _877), 2147483584u)))), 0.0f, 1.0f) - _943.x;
        float _1013 = mad(_1012, 1.0f, _924);
        float _1014 = asfloat((((516u >> (((!_964) && _963) ? uint((_953 & 4194304u) != 0u) : (((_953 >> 31u) != 0u) ? (11u - _973) : _973))) & 1u) != 0u) ? (2147483647u & _953) : _953);
        float _1015 = _1014 * _1013;
        float _1020 = clamp(_1015, 0.0f, 1.0f);
        float _1021 = (-1.44269502162933349609375f) * _1020;
        float _1030 = mad(exp2(mad(_1021, spvUnpackHalf2x16(_894 >> 16u).x, 0.0f)), 1.0f, _950);
        float _1031 = asfloat((((516u >> (((!_995) && _994) ? uint((_955 & 4194304u) != 0u) : (((_955 >> 31u) != 0u) ? (11u - _1000) : _1000))) & 1u) != 0u) ? (2147483647u & _955) : _955);
        float _1032 = _1031 * _1030;
        _1119 = asuint(clamp(_1032, 0.0f, 1.0f));
    }
    precise float _1121 = _508 * _508;
    uint _1128 = heap_bab(_190).Load(min(((_262 < _204) ? _86 : _262), 2147483584u)) << 5u;
    precise float _1135 = (-0.0f) - _731.z;
    float _1143 = rsqrt(mad(_517, _517, mad(_511, _511, mad(_463, _463, 0.0f))));
    float2 _1154 = asfloat(uint2(_723, LARP_DIRECT_OR(128, heap_bab(_716)).Load(((min((_715 + 112u), 2147483584u) >> 2u) + 1u) << 2u)));
    float _1155 = _1154.y;
    uint _1159 = min((_715 + 208u), 2147483584u) >> 2u;
    float4 _1170 = asfloat(uint4(_723, LARP_DIRECT_OR(128, heap_bab(_716)).Load4((_1159) << 2u).yzw));
    float _1171 = _1170.y;
    float _1172 = _1170.z;
    float _1173 = _1170.w;
    uint _1176 = min((_715 + 224u), 2147483584u) >> 2u;
    float4 _1189 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load4((_1176) << 2u));
    float _1190 = _1189.x;
    float _1191 = rsqrt(mad(_514, _514, mad(_525, _525, _1121)));
    uint _1198 = min(67u, 2047u);
    float4 _1204 = heap_tex2d(min(min(((heap_bab(_190).Load(min(((_214 < _204) ? _80 : _214), 2147483584u)) << 5u) >> 5u), TITLE_LIMIT), NULL_SLOT)).Sample(heap_sampler(_1198), float2(TEXCOORD.x, TEXCOORD.y));
    float _1206 = _1204.x;
    float _1207 = _1204.y;
    float _1208 = _1204.z;
    uint _1211 = min((_715 + 80u), 2147483584u) >> 2u;
    float4 _1224 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load4((_1211) << 2u));
    float _1229 = _1189.y;
    float _1232 = _1189.w;
    uint _1237 = min((_715 + 240u), 2147483584u) >> 2u;
    float3 _1247 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load3((_1237) << 2u));
    float _1251 = rsqrt(mad(_736, _736, mad(_522, _522, mad(_502, _502, 0.0f))));
    precise float _1253 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load(min((_715 + 96u), 2147483584u))) + clamp(((asuint(_1135) & 2147483647u) == 0u) ? _1135 : max(_1135, _1135), 0.0f, 1.0f);
    uint _1255 = asuint(clamp(_1253, 0.0f, 1.0f));
    precise float _1258 = _1191 * _525;
    bool _1259 = _1191 == 0.0f;
    precise float _1263 = _1191 * _514;
    precise float _1267 = _1191 * _508;
    bool _1271 = IsHelperLane();
    uint _1285 = WaveReadFirstLane(_1255, _1271);
    bool _1286 = IsHelperLane();
    uint _1287 = _1286 ? _1255 : _1285;
    float _1288 = mad(_1251, _461, 0.0f);
    float _1289 = mad(_1251, _502, 0.0f);
    float _1290 = mad(_1251, _273, 0.0f);
    float4 _1297 = heap_tex2d(min(min(((heap_bab(_190).Load(min(((_278 < _204) ? _271 : _278), 2147483584u)) << 5u) >> 5u), TITLE_LIMIT), NULL_SLOT)).Sample(heap_sampler(_1198), float2(TEXCOORD.x, TEXCOORD.y));
    float _1299 = _1297.x;
    float4 _1311 = heap_tex2d(min(min(((heap_bab(_190).Load(min(((_205 < _204) ? _79 : _205), 2147483584u)) << 5u) >> 5u), TITLE_LIMIT), NULL_SLOT)).Sample(heap_sampler(min(82u, 2047u)), float2(TEXCOORD.x, TEXCOORD.y));
    float _1313 = _1311.x;
    float _1314 = _1311.y;
    float _1315 = _1311.z;
    precise float _1317 = 16.0f * _1207;
    uint _1357;
    uint _1358;
    if (asuint(_1232) == 0u)
    {
        _1357 = asuint(TEXCOORD.y);
        _1358 = asuint(TEXCOORD.x);
    }
    else
    {
        precise float _1321 = 0.002777777612209320068359375f * _1232;
        precise float _1326 = (-0.0f) - trunc((_1232 == 0.0f) ? 0.0f : _1321);
        float _1327 = mad(0.002777777612209320068359375f, _1232, _1326);
        precise float _1329 = _1327 - round(_1327);
        float _1331 = (_1327 == 0.0f) ? _1327 : _1329;
        precise float _1332 = _1331 * 6.283185482025146484375f;
        float _1335 = abs(_1331);
        float _1338 = (_1335 == 0.5f) ? 0.0f : sin(_1332);
        float _1342 = (_1335 == 0.25f) ? 0.0f : cos(_1332);
        precise float _1343 = _1338 * TEXCOORD.y;
        bool _1344 = _1338 == 0.0f;
        precise float _1348 = _1338 * TEXCOORD.x;
        precise float _1352 = (-0.0f) - ((_1344 || (TEXCOORD.y == 0.0f)) ? 0.0f : _1343);
        _1357 = asuint(mad(_1342, TEXCOORD.y, (_1344 || (TEXCOORD.x == 0.0f)) ? 0.0f : _1348));
        _1358 = asuint(mad(_1342, TEXCOORD.x, _1352));
    }
    uint _1612;
    uint _1613;
    uint _1614;
    if ((24.0f == _1173) && (24.0f == _1172))
    {
        _1612 = 0u;
        _1613 = 0u;
        _1614 = 1056964608u;
    }
    else
    {
        precise float _1364 = _1190 - _1206;
        precise float _1365 = _1172 * TEXCOORD_9;
        bool _1367 = TEXCOORD_9 == 0.0f;
        float _1369 = ((_1172 == 0.0f) || _1367) ? 0.0f : _1365;
        precise float _1370 = _1173 * TEXCOORD_9;
        float _1373 = ((_1173 == 0.0f) || _1367) ? 0.0f : _1370;
        float _1378 = mad(asfloat((_1190 < 0.0f) ? 0u : 1065353216u), _1364, _1206);
        uint _1415;
        if (_1229 >= 0.0f)
        {
            _1415 = asuint(_1229);
        }
        else
        {
            uint _1382 = min((_715 + 272u), 2147483584u) >> 2u;
            float3 _1392 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load3((_1382) << 2u));
            uint _1401 = (uint((_1207 == 0.0f) ? 0.0f : _1317) << 1u) & 31u;
            _1415 = asuint(float((((((asuint(_1392.y) >> _1401) & 3u) << 2u) | ((asuint(_1392.x) >> _1401) & 3u)) | (((asuint(_1392.z) >> _1401) & 3u) << 4u)) & 255u));
        }
        float _1419 = asfloat(_1357);
        precise float _1420 = _1373 * _1419;
        float _1424 = ((_1373 == 0.0f) || (_1419 == 0.0f)) ? 0.0f : _1420;
        uint _1425 = asuint(_1424);
        float _1426 = asfloat(_1358);
        precise float _1427 = _1369 * _1426;
        float _1431 = ((_1369 == 0.0f) || (_1426 == 0.0f)) ? 0.0f : _1427;
        uint _1432 = asuint(_1431);
        float _1433 = round(trunc(asfloat(_1415)));
        uint _1583;
        uint _1584;
        uint _1585;
        if (_1189.z == 0.0f)
        {
            float4 _1575 = heap_tex2darray(min(min((_1128 >> 5u), TITLE_LIMIT), NULL_SLOT)).Sample(heap_sampler(min(75u, 2047u)), float3(_1431, _1424, _1433));
            _1583 = asuint(_1575.x);
            _1584 = asuint(_1575.y);
            _1585 = asuint(_1575.z);
        }
        else
        {
            precise float _1434 = 0.0199999995529651641845703125f * _1431;
            precise float _1438 = 0.0199999995529651641845703125f * _1424;
            float4 _1463 = heap_tex2darray(min(_24.Load(min((((_170 + 5056u) >> 5u) << 2u), 2147483584u)), NULL_SLOT)).SampleLevel(heap_sampler(min(66u, 2047u)), float3((_1431 == 0.0f) ? 0.0f : _1434, (_1424 == 0.0f) ? 0.0f : _1438, 0.0f), 0.0f);
            float _1465 = _1463.x;
            float _1469 = asfloat(QuadReadLaneAt(_1432, 0u));
            precise float _1470 = asfloat(QuadReadLaneAt(_1432, 2u)) - _1469;
            precise float _1472 = asfloat(QuadReadLaneAt(_1432, 1u)) - _1469;
            float _1476 = asfloat(QuadReadLaneAt(_1425, 0u));
            precise float _1477 = asfloat(QuadReadLaneAt(_1425, 1u)) - _1476;
            precise float _1479 = asfloat(QuadReadLaneAt(_1425, 2u)) - _1476;
            precise float _1480 = 8.0f * _1465;
            float _1483 = (_1465 == 0.0f) ? 0.0f : _1480;
            float _1484 = frac(_1483);
            float _1488 = floor(_1483);
            precise float _1489 = 0.47746479511260986328125f * _1488;
            precise float _1493 = 1.0f + _1488;
            precise float _1495 = (-0.0f) - trunc((_1488 == 0.0f) ? 0.0f : _1489);
            float _1496 = mad(0.47746479511260986328125f, _1488, _1495);
            precise float _1497 = 0.47746479511260986328125f * _1493;
            precise float _1501 = _1496 - round(_1496);
            float _1503 = (_1496 == 0.0f) ? _1496 : _1501;
            precise float _1504 = _1503 * 6.283185482025146484375f;
            float _1508 = (abs(_1503) == 0.5f) ? 0.0f : sin(_1504);
            precise float _1510 = (-0.0f) - trunc((_1493 == 0.0f) ? 0.0f : _1497);
            float _1511 = mad(0.47746479511260986328125f, _1493, _1510);
            precise float _1513 = _1511 - round(_1511);
            float _1515 = (_1511 == 0.0f) ? _1511 : _1513;
            precise float _1516 = _1515 * 6.283185482025146484375f;
            float _1520 = (abs(_1515) == 0.5f) ? 0.0f : sin(_1516);
            precise float _1521 = _1508 + _1431;
            precise float _1522 = _1508 + _1424;
            uint _1525 = min(min((_1128 >> 5u), TITLE_LIMIT), NULL_SLOT);
            uint _1528 = min(75u, 2047u);
            float4 _1533 = heap_tex2darray(_1525).SampleGrad(heap_sampler(_1528), float3(_1521, _1522, _1433), float2(_1472, _1477), float2(_1470, _1479));
            float _1537 = _1533.x;
            float _1538 = _1533.y;
            float _1539 = _1533.z;
            precise float _1540 = _1520 + _1431;
            precise float _1541 = _1520 + _1424;
            float4 _1542 = heap_tex2darray(_1525).SampleGrad(heap_sampler(_1528), float3(_1540, _1541, _1433), float2(_1472, _1477), float2(_1470, _1479));
            float _1546 = _1542.x;
            float _1547 = _1542.y;
            float _1548 = _1542.z;
            precise float _1549 = _1537 + _1539;
            precise float _1550 = _1549 + _1538;
            precise float _1551 = _1550 - _1548;
            precise float _1552 = _1551 - _1546;
            precise float _1553 = _1552 - _1547;
            precise float _1554 = _1546 - _1537;
            precise float _1555 = _1548 - _1539;
            float _1558 = clamp(mad(-0.100000001490116119384765625f, _1553, (_1484 >= 1.0f) ? 0.999999940395355224609375f : _1484), 0.0f, 1.0f);
            precise float _1559 = _1547 - _1538;
            _1583 = asuint(mad(_1554, _1558, _1537));
            _1584 = asuint(mad(_1559, _1558, _1538));
            _1585 = asuint(mad(_1555, _1558, _1539));
        }
        float _1587 = mad(asfloat(_1583), 2.0f, -1.0f);
        precise float _1590 = (-0.5f) + asfloat(_1585);
        precise float _1592 = _1171 * _1378;
        float _1596 = ((_1171 == 0.0f) || (_1378 == 0.0f)) ? 0.0f : _1592;
        float _1598 = mad(asfloat(_1584), 2.0f, -1.0f);
        precise float _1601 = _1596 * _1587;
        bool _1602 = _1596 == 0.0f;
        precise float _1607 = _1596 * _1598;
        _1612 = asuint((_1602 || (_1598 == 0.0f)) ? 0.0f : _1607);
        _1613 = asuint((_1602 || (_1587 == 0.0f)) ? 0.0f : _1601);
        _1614 = asuint(mad(_1590, _1378, 0.5f));
    }
    precise float _1616 = 1.0f - _1208;
    precise float _1617 = _1616 * 2.0f;
    uint _1620 = min((_715 + 160u), 2147483584u) >> 2u;
    float3 _1630 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load3((_1620) << 2u));
    float _1631 = _1630.x;
    float _1632 = _1630.y;
    float _1633 = _1630.z;
    float3 _1642 = asfloat(uint3(_723, _723, LARP_DIRECT_OR(128, heap_bab(_716)).Load(((min((_715 + 256u), 2147483584u) >> 2u) + 2u) << 2u)));
    float _1643 = _1642.z;
    float _1644 = asfloat(_1614);
    bool _1653 = (_1155 < 1.0f) || (_1155 > 1.0f);
    float _1655 = mad(mad(clamp(((_1614 & 2147483647u) == 0u) ? _1644 : max(_1644, _1644), 0.0f, 1.0f), 2.0f, -1.0f), _1247.x, 1.0f);
    float4 _1665 = heap_tex2d(min(min(((heap_bab(_190).Load(min(((_223 < _204) ? _81 : _223), 2147483584u)) << 5u) >> 5u), TITLE_LIMIT), NULL_SLOT)).Sample(heap_sampler(min(75u, 2047u)), float2(TEXCOORD.x, TEXCOORD.y));
    precise float _1669 = _1208 + _1208;
    precise float _1670 = 1.0f - _1644;
    precise float _1673 = (-0.0f) - _1669;
    precise float _1675 = (-0.0f) - _1208;
    precise float _1677 = (-0.0f) - _1617;
    float _1679 = _1644 * (-2.0f);
    float _1681 = _1679 + 1.0f;
    precise float _1683 = _1655 * _1315;
    bool _1684 = _1655 == 0.0f;
    float _1687 = (_1684 || (_1315 == 0.0f)) ? 0.0f : _1683;
    float _1690 = clamp(mad(_1644, 2.0f, -1.0f), 0.0f, 1.0f);
    float _1691 = 0.5f * _1690;
    float _1695 = clamp(mad(_1691, _1247.z, mad(_1247.y, clamp(_1681, 0.0f, 1.0f), _1297.y)), 0.0f, 1.0f);
    float _1698 = mad(mad(_1677, _1670, mad(_1673, _1644, 1.0f)), asfloat((0.5f > _1208) ? 0u : 1065353216u), mad(_1669, _1644, _1675));
    precise float _1699 = _1655 * _1313;
    float _1702 = (_1684 || (_1313 == 0.0f)) ? 0.0f : _1699;
    precise float _1703 = _1655 * _1314;
    float _1706 = (_1684 || (_1314 == 0.0f)) ? 0.0f : _1703;
    precise float _1707 = _1643 * _1698;
    float _1712 = mad(_1665.y, 2.0f, -1.0f);
    float _1713 = mad(_1665.x, 2.0f, -1.0f);
    float _1714 = asfloat(_1612);
    precise float _1715 = _1712 * _1714;
    float _1720 = asfloat(_1613);
    precise float _1721 = (-0.0f) - _1720;
    precise float _1722 = (-0.0f) - (((_1712 == 0.0f) || (_1714 == 0.0f)) ? 0.0f : _1715);
    precise float _1724 = mad(_1713, _1721, _1722) + 2.0f;
    precise float _1725 = _1724 * 0.5f;
    float _1726 = mad(_1725, _1712, _1714);
    float _1728 = mad(_1725, _1713, _1720);
    precise float _1730 = (-0.0f) - _1726;
    precise float _1732 = (-0.0f) - _1728;
    float _1733 = mad(_1732, _1728, mad(_1730, _1726, 1.0f));
    uint _1734 = asuint(_1733);
    float _1744 = sqrt((((953267991u | _1734) & 2147483647u) == 0u) ? asfloat(953267991u & _1734) : max(9.9999997473787516355514526367188e-05f, _1733));
    precise float _1745 = _1288 * _1744;
    bool _1747 = _1744 == 0.0f;
    precise float _1750 = _1290 * _1744;
    precise float _1754 = _1289 * _1744;
    precise float _1758 = _1155 * _1726;
    bool _1759 = _1155 == 0.0f;
    precise float _1764 = _1155 * _1728;
    float _1770 = asfloat(_1653 ? asuint((_1759 || (_1726 == 0.0f)) ? 0.0f : _1758) : asuint(_1726));
    float _1775 = asfloat(_1653 ? asuint((_1759 || (_1728 == 0.0f)) ? 0.0f : _1764) : asuint(_1728));
    float _1776 = mad(mad(_1143, _463, 0.0f), _1775, mad((_1259 || (_508 == 0.0f)) ? 0.0f : _1267, _1770, ((_1289 == 0.0f) || _1747) ? 0.0f : _1754));
    float _1777 = mad(mad(_1143, _275, 0.0f), _1775, mad((_1259 || (_525 == 0.0f)) ? 0.0f : _1258, _1770, ((_1288 == 0.0f) || _1747) ? 0.0f : _1745));
    float _1778 = mad(mad(_1143, _496, 0.0f), _1775, mad((_1259 || (_514 == 0.0f)) ? 0.0f : _1263, _1770, ((_1290 == 0.0f) || _1747) ? 0.0f : _1750));
    precise float _1779 = _1776 * _1776;
    float _1782 = rsqrt(mad(_1778, _1778, mad(_1777, _1777, _1779)));
    precise float _1783 = _1776 * _1782;
    bool _1785 = _1782 == 0.0f;
    float _1787 = ((_1776 == 0.0f) || _1785) ? 0.0f : _1783;
    uint _1788 = asuint(_1787);
    precise float _1789 = _1777 * _1782;
    float _1792 = ((_1777 == 0.0f) || _1785) ? 0.0f : _1789;
    uint _1793 = asuint(_1792);
    precise float _1794 = _1778 * _1782;
    float _1797 = ((_1778 == 0.0f) || _1785) ? 0.0f : _1794;
    uint _1798 = asuint(_1797);
    uint _1817;
    if (0.040449999272823333740234375f < _1631)
    {
        precise float _1804 = 0.054999999701976776123046875f + _1631;
        precise float _1806 = 0.947867333889007568359375f * _1804;
        float _1810 = log2((_1804 == 0.0f) ? 0.0f : _1806);
        precise float _1811 = 2.400000095367431640625f * _1810;
        _1817 = asuint(exp2((_1810 == 0.0f) ? 0.0f : _1811));
    }
    else
    {
        precise float _1799 = 0.077399380505084991455078125f * _1631;
        _1817 = asuint((_1631 == 0.0f) ? 0.0f : _1799);
    }
    uint _1833;
    if (0.040449999272823333740234375f < _1632)
    {
        precise float _1823 = 0.054999999701976776123046875f + _1632;
        precise float _1824 = 0.947867333889007568359375f * _1823;
        float _1827 = log2((_1823 == 0.0f) ? 0.0f : _1824);
        precise float _1828 = 2.400000095367431640625f * _1827;
        _1833 = asuint(exp2((_1827 == 0.0f) ? 0.0f : _1828));
    }
    else
    {
        precise float _1819 = 0.077399380505084991455078125f * _1632;
        _1833 = asuint((_1632 == 0.0f) ? 0.0f : _1819);
    }
    uint _1849;
    if (0.040449999272823333740234375f < _1633)
    {
        precise float _1839 = 0.054999999701976776123046875f + _1633;
        precise float _1840 = 0.947867333889007568359375f * _1839;
        float _1843 = log2((_1839 == 0.0f) ? 0.0f : _1840);
        precise float _1844 = 2.400000095367431640625f * _1843;
        _1849 = asuint(exp2((_1843 == 0.0f) ? 0.0f : _1844));
    }
    else
    {
        precise float _1835 = 0.077399380505084991455078125f * _1633;
        _1849 = asuint((_1633 == 0.0f) ? 0.0f : _1835);
    }
    precise float _1850 = _802 - _350;
    precise float _1851 = _806 - _351;
    float _1852 = _806 * _806;
    uint _1862 = _24.Load(min((((_170 + 1760u) >> 5u) << 2u), 2147483584u));
    bool _1864 = (_1862 >> 31u) != 0u;
    uint _1867 = min((_1864 ? HEAP_VIEW_SLOT : _1862), NULL_SLOT);
    uint _1878 = _1864 ? (_1862 << 4u) : _25.Load(min((min(_1862, 2097151u) << 2u), 2147483584u));
    uint _1879 = 312u + _1878;
    float _1887 = asfloat(heap_bab(_1867).Load(min(((_1879 < _1878) ? 312u : _1879), 2147483584u)));
    uint _1888 = 316u + _1878;
    uint _1897 = 320u + _1878;
    float _1905 = asfloat(heap_bab(_1867).Load(min(((_1897 < _1878) ? 320u : _1897), 2147483584u)));
    uint _1906 = 324u + _1878;
    float _1914 = asfloat(heap_bab(_1867).Load(min(((_1906 < _1878) ? 324u : _1906), 2147483584u)));
    uint _1915 = 232u + _772;
    uint _1926 = 504u + _772;
    uint _1935 = 548u + _772;
    uint _1944 = heap_bab(_761).Load(min(((_1935 < _772) ? 548u : _1935), 2147483584u));
    float _1946 = _1224.z + 1.0f;
    float _1953 = (-0.0f) - _1695;
    float _1954 = mad(_1946, _1695, _1953);
    uint _1957 = min((_715 + 32u), 2147483584u) >> 2u;
    float2 _1964 = asfloat(LARP_DIRECT_OR(128, heap_bab(_716)).Load2((_1957) << 2u));
    float _1965 = _1964.x;
    float _1966 = _1964.y;
    float4 _1975 = asfloat(uint4(_723, _723, _723, LARP_DIRECT_OR(128, heap_bab(_716)).Load(((min((_715 + 64u), 2147483584u) >> 2u) + 3u) << 2u)));
    float _1976 = _1975.w;
    precise float _1977 = (-0.4941176474094390869140625f) + _1208;
    float4 _1996 = heap_tex2d(min(_24.Load(min((((_170 + 3136u) >> 5u) << 2u), 2147483584u)), NULL_SLOT)).SampleLevel(heap_sampler(min(66u, 2047u)), float2(mad(_791, _1850, 0.5f), mad(_791, _1851, 0.5f)), 0.0f);
    float _1998 = _1996.x;
    precise float _2001 = asfloat(heap_bab(_1867).Load(min(((_1888 < _1878) ? 316u : _1888), 2147483584u))) - _1887;
    precise float _2002 = (-0.0f) - asfloat(heap_bab(_761).Load(min(((_1915 < _772) ? 232u : _1915), 2147483584u)));
    float _2003 = mad(_2002, 1.0f, _273);
    precise float _2004 = _1977 + (((_1643 == 0.0f) || (_1698 == 0.0f)) ? 0.0f : _1707);
    precise float _2005 = _67 - _1887;
    float _2008 = clamp(mad(_1224.w, 0.039999999105930328369140625f, 0.039999999105930328369140625f), 0.0f, 1.0f);
    float _2010 = 1.53846156597137451171875f * _2003;
    float _2014 = clamp(_2010, 0.0f, 1.0f);
    float _2015 = (-0.0f) - rsqrt(mad(_798, _798, mad(_802, _802, _1852)));
    float _2016 = _806 * _2015;
    float _2020 = _2016;
    float _2021 = _802 * _2015;
    float _2024 = _2021;
    float2 _2026 = spvUnpackHalf2x16((_1944 >> 16u) & 65535u);
    float _2027 = _2026.x;
    float2 _2030 = spvUnpackHalf2x16(_1944 & 65535u);
    float _2031 = _2030.x;
    float _2033 = _798 * _2015;
    float _2036 = _2033;
    precise float _2040 = (-0.0f) - spvUnpackHalf2x16(heap_bab(_761).Load(min(((_1926 < _772) ? 504u : _1926), 2147483584u)) >> 16u).x;
    float _2041 = mad(0.503921568393707275390625f, 1.0f, _2040);
    float _2043 = (-0.0f) - _2020;
    precise float _2044 = _1787 * _2043;
    bool _2045 = _1787 == 0.0f;
    precise float _2049 = 1.0f / _2001;
    uint _2050 = asuint(_2049);
    precise float _2051 = _1976 * _2004;
    float _2057 = (-0.0f) - (_2044);
    float _2061 = (-0.0f) - _1797;
    float _2062 = (-0.0f) - _2036;
    uint _2066 = (_2050 >> 23u) & 255u;
    bool _2070 = _2066 == 255u;
    bool _2071 = (_2050 & 8388607u) == 0u;
    uint _2076 = _2070 ? 9u : ((_2066 == 0u) ? (_2071 ? 6u : 7u) : 8u);
    float _2087 = 1.0f - mad(_2061, _2062, mad(_1792, _2024, _2057));
    float _2088 = clamp(_2087, 0.0f, 1.0f);
    float _2091 = _2088 * _2088;
    float _2092 = min(_1998, _2031);
    float _2105 = ((((asuint(_1998) & 2147483647u) > 2139095040u) || ((asuint(_2031) & 2147483647u) > 2139095040u)) || ((asuint(_2027) & 2147483647u) > 2139095040u)) ? min(_2092, _2027) : max(_2092, min(max(_1998, _2031), _2027));
    float _2106 = _2091 * _2091;
    float _2107 = asfloat(_1119);
    precise float _2108 = _2105 * _2107;
    float _2112 = _2108;
    float _2113 = _2106 * _2106;
    float _2114 = _2112 * _2014;
    float _2118 = _2114;
    float _2119 = _2118 * _2041;
    precise float _2127 = asfloat(_1833) - COLOR_1.y;
    precise float _2129 = asfloat(_1817) - COLOR_1.x;
    float _2130 = mad(_733, _2127, COLOR_1.y);
    precise float _2132 = asfloat(_1849) - COLOR_1.z;
    float _2133 = mad(_733, _2129, COLOR_1.x);
    precise float _2134 = _1706 * _2130;
    float _2138 = ((_1706 == 0.0f) || (_2130 == 0.0f)) ? 0.0f : _2134;
    float _2139 = mad(_733, _2132, COLOR_1.z);
    precise float _2140 = _1702 * _2133;
    float _2144 = ((_1702 == 0.0f) || (_2133 == 0.0f)) ? 0.0f : _2140;
    precise float _2145 = 0.7153999805450439453125f * _2138;
    precise float _2149 = _1687 * _2139;
    float _2153 = ((_1687 == 0.0f) || (_2139 == 0.0f)) ? 0.0f : _2149;
    float _2154 = asfloat((asfloat(heap_bab(_407).Load(min(_418, 2147483584u))) <= 0.0f) ? asuint(_2119) : 0u);
    float _2155 = (-0.0f) - _2154;
    float _2156 = 10.0f * _2155;
    float _2160 = (_2156) + 1.0f;
    float _2164 = (-0.0f) - clamp(_2160, 0.0f, 1.0f);
    float _2165 = mad(_2164, _1224.y, _2154);
    precise float _2167 = _1965 * COLOR_2.w;
    float _2171 = ((_1965 == 0.0f) || (COLOR_2.w == 0.0f)) ? 0.0f : _2167;
    float _2172 = asfloat((((516u >> (((!_2071) && _2070) ? uint((_2050 & 4194304u) != 0u) : (((_2050 >> 31u) != 0u) ? (11u - _2076) : _2076))) & 1u) != 0u) ? (2147483647u & _2050) : _2050);
    precise float _2173 = _2172 * _2005;
    float _2178 = clamp(((_2172 == 0.0f) || (_2005 == 0.0f)) ? 0.0f : _2173, 0.0f, 1.0f);
    float _2179 = mad(0.07209999859333038330078125f, _2153, mad(0.2125000059604644775390625f, _2144, (_2138 == 0.0f) ? 0.0f : _2145));
    float _2181 = min(_2165, -1.0f);
    precise float _2189 = _1966 * _2179;
    float _2193 = ((_1966 == 0.0f) || (_2179 == 0.0f)) ? 0.0f : _2189;
    precise float _2194 = (-0.0f) - _2144;
    precise float _2196 = (-0.0f) - _2138;
    precise float _2198 = (-0.0f) - _2153;
    float _2200 = _2113 * _2091;
    float _2204 = _2200;
    float _2205 = mad(mad(_2193, COLOR_2.x, _2194), _2171, _2144);
    uint _2206 = asuint(_2205);
    float _2207 = mad(mad(_2193, COLOR_2.y, _2196), _2171, _2138);
    uint _2208 = asuint(_2207);
    float _2209 = mad(mad(_2193, COLOR_2.z, _2198), _2171, _2153);
    uint _2210 = asuint(_2209);
    float _2211 = _2204 * _1954;
    precise float _2216 = 1.0f - sqrt(abs(_1905));
    uint _2220;
    if (_1905 > 0.0f)
    {
        precise float _2218 = 1.0f / _2216;
        _2220 = asuint(_2218);
    }
    else
    {
        _2220 = asuint(_2216);
    }
    precise float _2221 = _1914 - _2178;
    float _2222 = asfloat(_2220);
    precise float _2223 = _2221 * _2222;
    float _2227 = ((_2221 == 0.0f) || (_2222 == 0.0f)) ? 0.0f : _2223;
    bool _2228 = _1914 > _2178;
    precise float _2229 = _2227 + _2178;
    precise float _2231 = _1914 * _2178;
    float _2236 = _2228 ? (((_1914 == 0.0f) || (_2178 == 0.0f)) ? 0.0f : _2231) : _2178;
    precise float _2237 = 1.0f / (_2228 ? _2229 : _2227);
    float _2238 = _2228 ? _2237 : _2227;
    precise float _2239 = _2236 * _2238;
    float _2244 = _2228 ? (((_2236 == 0.0f) || (_2238 == 0.0f)) ? 0.0f : _2239) : _2178;
    bool _2245 = !_2228;
    precise float _2246 = 1.00000095367431640625f - _2244;
    precise float _2249 = (-1.0f) + _2244;
    float _2250 = _2245 ? _2249 : _2244;
    precise float _2251 = (_2245 ? _2246 : _2221) - _2238;
    precise float _2253 = 1.0f - _1914;
    float _2254 = _2245 ? _2253 : _2221;
    precise float _2255 = 1.0f / (_2245 ? _2251 : _2238);
    precise float _2257 = _2254 * _2250;
    float _2264 = _2245 ? mad(_2245 ? (((_2254 == 0.0f) || (_2250 == 0.0f)) ? 0.0f : _2257) : _2244, _2245 ? _2255 : _2238, 1.0f) : _2244;
    float _2270 = clamp(((asuint(_2264) & 2147483647u) == 0u) ? _2264 : max(_2264, _2264), 0.0f, 1.0f);
    uint _2272 = 308u + _1878;
    float _2280 = asfloat(heap_bab(_1867).Load(min(((_2272 < _1878) ? 308u : _2272), 2147483584u)));
    uint _2281 = 1520u + _1878;
    uint _2290 = heap_bab(_1867).Load(min(((_2281 < _1878) ? 1520u : _2281), 2147483584u));
    uint _2291 = 304u + _1878;
    float _2299 = asfloat(heap_bab(_1867).Load(min(((_2291 < _1878) ? 304u : _2291), 2147483584u)));
    precise float _2301 = _1224.x + (((_1976 == 0.0f) || (_2004 == 0.0f)) ? 0.0f : _2051);
    precise float _2304 = _672 * 0.5f;
    float _2307 = mad(_736, _2036, mad(_522, _2024, mad(_502, _2020, 0.0f)));
    uint _2308 = asuint(_2307);
    precise float _2309 = _681 * 0.5f;
    precise float _2312 = 1.0f / TEXCOORD_10.w;
    float _2322 = (((1043451567u | _2308) & 2147483647u) == 0u) ? asfloat(1043451567u & _2308) : max(0.17363999783992767333984375f, _2307);
    float _2328 = float(((_2290 + 19u) & 63u) & 255u);
    float _2329 = mad(5.588237762451171875f, _2328, gl_FragCoord.y);
    float _2331 = mad(5.588237762451171875f, _2328, gl_FragCoord.x);
    uint _2333 = QuadReadAcrossX(0u);
    precise float _2334 = 0.005837149918079376220703125f * _2329;
    float _2338 = mad(0.067110560834407806396484375f, _2331, (_2329 == 0.0f) ? 0.0f : _2334);
    uint _2341 = QuadReadAcrossY(_2333);
    float _2342 = frac(_2338);
    float _2344 = (_2342 >= 1.0f) ? 0.999999940395355224609375f : _2342;
    float _2346 = TEXCOORD_10.x * _2312;
    bool _2348 = _2312 == 0.0f;
    float _2351 = 52.98291778564453125f * _2344;
    float _2356 = TEXCOORD_10.y * _2312;
    float _2360 = frac(_2351);
    precise float _2363 = _2280 - _2299;
    float _2364 = mad(_2363, _2270, _2299);
    float _2365 = _2364 * _2301;
    float _2369 = _2365;
    uint _2381;
    bool _2382;
    if (_2333 != (-_2341))
    {
        _2381 = asuint(_2312);
        _2382 = asfloat(_1287) > 0.0f;
    }
    else
    {
        precise float _2373 = asfloat(_1287) + asfloat(QuadReadAcrossX(_1287));
        uint _2375 = QuadReadAcrossY(asuint(_2373));
        float _2377 = _2373 + asfloat(_2375);
        _2381 = _2375;
        _2382 = 0.0f < _2377;
    }
    float2 _2391 = asfloat(uint2(_723, LARP_DIRECT_OR(128, heap_bab(_716)).Load(((min((_715 + 128u), 2147483584u) >> 2u) + 1u) << 2u)));
    float _2392 = _2391.y;
    uint _2393 = uint(_2382);
    bool _2394 = IsHelperLane();
    uint _2395 = WaveReadFirstLane(_2393, _2394);
    bool _2396 = IsHelperLane();
    float _2398 = (_2211) + _1695;
    uint _2473;
    uint _2474;
    uint _2475;
    uint _2476;
    uint _2477;
    uint _2478;
    uint _2479;
    if (_2392 <= 0.0f)
    {
        _2473 = asuint(_2398);
        _2474 = _2381;
        _2475 = asuint(_2338);
        _2476 = asuint(_2270);
        _2477 = asuint(_2301);
        _2478 = asuint(_2331);
        _2479 = _2333;
    }
    else
    {
        uint _2401 = QuadReadLaneAt(_1788, 0u);
        uint _2402 = QuadReadLaneAt(_1788, 1u);
        uint _2403 = QuadReadLaneAt(_1788, 2u);
        uint _2404 = QuadReadLaneAt(_1793, 0u);
        uint _2405 = QuadReadLaneAt(_1793, 1u);
        uint _2406 = QuadReadLaneAt(_1793, 2u);
        uint _2407 = QuadReadLaneAt(_1798, 0u);
        uint _2408 = QuadReadLaneAt(_1798, 1u);
        uint _2409 = QuadReadLaneAt(_1798, 2u);
        uint _2410 = 1568u + _1878;
        float _2420 = asfloat(_2401);
        precise float _2421 = asfloat(_2402) - _2420;
        float _2423 = asfloat(_2403) - _2420;
        float _2425 = asfloat(_2404);
        float _2426 = asfloat(_2405) - _2425;
        precise float _2428 = asfloat(_2406) - _2425;
        float _2430 = _2421 * _2421;
        float _2431 = _2423 * _2423;
        float _2433 = asfloat(_2407);
        precise float _2434 = asfloat(_2408) - _2433;
        precise float _2437 = asfloat(_2409) - _2433;
        precise float _2441 = asfloat(heap_bab(_1867).Load(min(((_2410 < _1878) ? 1568u : _2410), 2147483584u))) + 1.0f;
        float _2445 = mad(_2437, _2437, mad(_2428, _2428, _2431)) + mad(_2434, _2434, mad(_2426, _2426, _2430));
        precise float _2446 = _2392 * 0.15915493667125701904296875f;
        float _2449 = _2446;
        float _2450 = _2449 * _2445;
        float _2454 = _2450;
        float _2455 = _2454 * _2441;
        float _2459 = _2455;
        uint _2463 = 1043878380u | asuint(_2459);
        float _2470 = sqrt(((_2463 & 2147483647u) == 0u) ? asfloat(_2463) : min(0.180000007152557373046875f, _2459)) + _2398;
        _2473 = asuint(clamp(_2470, 0.0f, 1.0f));
        _2474 = asuint(_2441);
        _2475 = asuint(_2428);
        _2476 = asuint(_2434);
        _2477 = asuint(_2437);
        _2478 = _2407;
        _2479 = _2408;
    }
    float _2480 = 2.879520893096923828125f * _2322;
    float _2483 = _2480;
    uint _2484 = 1728u + _1878;
    float _2492 = asfloat(heap_bab(_1867).Load(min(((_2484 < _1878) ? 1728u : _2484), 2147483584u)));
    uint _2493 = 1732u + _1878;
    uint _2511 = _24.Load(min((((_170 + 288u) >> 5u) << 2u), 2147483584u));
    bool _2513 = (_2511 >> 31u) != 0u;
    uint _2516 = min((_2513 ? HEAP_VIEW_SLOT : _2511), NULL_SLOT);
    uint _2527 = _2513 ? (_2511 << 4u) : _25.Load(min((min(_2511, 2097151u) << 2u), 2147483584u));
    uint _2528 = 40u + _2527;
    float _2537 = _2483 * _2280;
    float _2542 = (((TEXCOORD_10.x == 0.0f) || _2348) ? 0.0f : _2346) - gl_FragCoord.x;
    float _2543 = (((TEXCOORD_10.y == 0.0f) || _2348) ? 0.0f : _2356) - gl_FragCoord.y;
    float _2550 = (((_2206 | _2208) & 2147483647u) == 0u) ? asfloat(_2206 & _2208) : max(_2205, _2207);
    uint _2552 = asuint(_2550);
    float _2559 = mad((_2360 >= 1.0f) ? 0.999999940395355224609375f : _2360, 0.007843137718737125396728515625f, -0.0039215688593685626983642578125f);
    float _2562 = rcp((_2537));
    float _2563 = _2542 + (_2304);
    float _2566 = abs(_1787) + abs(_1792);
    float _2567 = _2543 + (_2309);
    bool _2568 = (_2396 ? _2393 : _2395) != 0u;
    float _2570 = 1.0f - asfloat(_2473);
    float _2572 = _2566 + abs(_1797);
    float _2573 = _2369 * _2562;
    float _2577 = _2573;
    precise float _2579 = asfloat(heap_bab(_1867).Load(min(((_2493 < _1878) ? 1732u : _2493), 2147483584u))) - _2492;
    float _2580 = 1.0f / _2572;
    precise float _2581 = ((((_2552 | _2210) & 2147483647u) == 0u) ? asfloat(_2552 & _2210) : max(_2550, _2209)) - _2492;
    precise float _2582 = 1.0f / _2579;
    uint _2583 = asuint(_2582);
    float _2584 = _1792 * _2580;
    bool _2586 = _2580 == 0.0f;
    float _2589 = (-0.0f) - _2580;
    float _2590 = _1797 * _2589;
    float _2595 = clamp(_2590, 0.0f, 1.0f);
    float _2597 = (-0.0f) - _2595;
    uint _2600 = (_2583 >> 23u) & 255u;
    bool _2604 = _2600 == 255u;
    bool _2605 = (_2583 & 8388607u) == 0u;
    uint _2610 = _2604 ? 9u : ((_2600 == 0u) ? (_2605 ? 6u : 7u) : 8u);
    uint _2625 = uint(mad(2047.5f, mad(_1792, _2580, (0.0f <= (((_1792 == 0.0f) || _2586) ? 0.0f : _2584)) ? _2595 : _2597), 2047.5f));
    float _2627 = _1787 * _2580;
    float _2630 = asfloat((((516u >> (((!_2605) && _2604) ? uint((_2583 & 4194304u) != 0u) : (((_2583 >> 31u) != 0u) ? (11u - _2610) : _2610))) & 1u) != 0u) ? (2147483647u & _2583) : _2583);
    precise float _2631 = _2630 * _2581;
    float _2638 = 1.0f - _1299;
    float _2639 = clamp(_2638, 0.0f, 1.0f);
    float _2641 = _2639 * _2207;
    precise float _2646 = (-0.0f) - clamp(((_2630 == 0.0f) || (_2581 == 0.0f)) ? 0.0f : _2631, 0.0f, 1.0f);
    float _2649 = _2639 * _2205;
    float _2653 = _2639 * _2209;
    float _2659 = mad(_2646, _2008, 1.0f);
    float _2666 = float((_427 >> 8u) & 255u);
    float _2667 = (-0.0f) - mad(_2646, _2008, _2207);
    float _2669 = (-0.0f) - mad(_2646, _2008, _2205);
    precise float _2671 = (-0.0f) - mad(_2646, _2008, _2209);
    float _2680 = _2559 + (((asuint(_2165) & 2147483647u) > 2139095040u) ? min(_2181, 1.0f) : max(_2181, min(max(_2165, -1.0f), 1.0f)));
    float _2683 = float(_427 & 255u);
    float _2684 = 0.0039215688593685626983642578125f * _2666;
    float _2688 = sqrt(mad(_2671, _1299, _2659));
    uint _2694 = (uint(mad(2047.5f, mad(_1787, _2580, (0.0f <= ((_2045 || _2586) ? 0.0f : _2627)) ? _2595 : _2597), 2047.5f)) << 12u) | _2625;
    float _2697 = 0.0039215688593685626983642578125f * _2683;
    float _2702 = float(_2625 & 255u);
    float _2705 = float((_2694 >> 8u) & 255u);
    float _2708 = float((_2694 >> 16u) & 255u);
    float _2709 = clamp(mad(asfloat((2147483648u & asuint(_2577)) | (2147483647u & asuint(sqrt(abs(_2577))))), 0.5f, 0.5f), 0.0f, 1.0f) + _2559;
    float _2712 = 0.0039215688593685626983642578125f * _2702;
    float _2715 = 0.0039215688593685626983642578125f * _2705;
    float _2718 = 0.0039215688593685626983642578125f * _2708;
    float _2722 = 1.0f - sqrt(mad(_1299, _2669, _2659));
    float _2723 = 1.0f - sqrt(mad(_1299, _2667, _2659));
    precise float _2724 = 1.0f - _2688;
    uint _3380;
    if ((heap_bab(_2516).Load(min(((_2528 < _2527) ? 40u : _2528), 2147483584u)) & 1u) == 0u)
    {
        _3380 = 1065353216u;
    }
    else
    {
        uint _2729 = (heap_bab(min((_537 ? HEAP_VIEW_SLOT : _535), NULL_SLOT)).Load(min(((_552 < _551) ? _523 : _552), 2147483584u)) & 65535u) * 76u;
        uint _2730 = _2729 + 72u;
        uint _2740 = _24.Load(min((((_170 + 800u) >> 5u) << 2u), 2147483584u));
        bool _2742 = (_2740 >> 31u) != 0u;
        uint _2745 = min((_2742 ? HEAP_VIEW_SLOT : _2740), NULL_SLOT);
        uint _2756 = _2742 ? (_2740 << 4u) : _25.Load(min((min(_2740, 2097151u) << 2u), 2147483584u));
        uint _2757 = _2730 + _2756;
        uint _3544;
        if ((heap_bab(_2745).Load(min(((_2757 < _2756) ? _2730 : _2757), 2147483584u)) & 16u) != 0u)
        {
            _3544 = 1065353216u;
        }
        else
        {
            uint _2768 = _2729 + _2756;
            uint _2776 = heap_bab(_2745).Load(min(((_2768 < _2756) ? _2729 : _2768), 2147483584u));
            uint _3256;
            uint _3257;
            uint _3258;
            uint _3259;
            uint _3260;
            uint _3261;
            uint _3262;
            uint _3263;
            uint _3264;
            if (0u >= _2776)
            {
                _3256 = asuint(_2724);
                _3257 = asuint(_2688);
                _3258 = _2474;
                _3259 = _2475;
                _3260 = _2476;
                _3261 = _2477;
                _3262 = _2478;
                _3263 = _2479;
                _3264 = 4294967295u;
            }
            else
            {
                uint _3242;
                uint _2783;
                bool _3539;
                uint _2778 = 0u;
                uint _2780 = 0u;
                uint _2782 = _2476;
                uint _3001;
                uint _3002;
                float _3003;
                uint _3004;
                float _3005;
                uint _3006;
                uint _3008;
                float _3010;
                uint _3011;
                uint _3032;
                float _3037;
                float _3042;
                float _3051;
                uint _3060;
                uint _3062;
                float _3075;
                uint _3076;
                float _3081;
                uint _3082;
                float _3088;
                uint _3089;
                bool _3095;
                uint _2808 = _24.Load(min((((_170 + 2272u) >> 5u) << 2u), 2147483584u));
                bool _2810 = (_2808 >> 31u) != 0u;
                uint _2813 = min((_2810 ? HEAP_VIEW_SLOT : _2808), NULL_SLOT);
                uint _2824 = _2810 ? (_2808 << 4u) : _25.Load(min((min(_2808, 2097151u) << 2u), 2147483584u));
                for (;;)
                {
                    uint _2786 = _2729 + ((_2780 << 2u) + 4u);
                    uint _2787 = _2786 + _2756;
                    uint _2796 = heap_bab(_2745).Load(min(((_2787 < _2756) ? _2786 : _2787), 2147483584u)) * 84u;
                    uint _2798 = _2796 + 4u;
                    uint _2825 = _2798 + _2824;
                    float _2832 = asfloat(heap_bab(_2813).Load(min(((_2825 < _2824) ? _2798 : _2825), 2147483584u)));
                    uint _2833 = _2798 + 4u;
                    uint _2834 = _2833 + _2824;
                    float _2841 = asfloat(heap_bab(_2813).Load(min(((_2834 < _2824) ? _2833 : _2834), 2147483584u)));
                    uint _2842 = _2798 + 8u;
                    uint _2843 = _2842 + _2824;
                    float _2850 = asfloat(heap_bab(_2813).Load(min(((_2843 < _2824) ? _2842 : _2843), 2147483584u)));
                    uint _2851 = _2798 + 12u;
                    uint _2852 = _2851 + _2824;
                    uint _2860 = _2798 + 16u;
                    uint _2861 = _2860 + _2824;
                    uint _2869 = _2798 + 20u;
                    uint _2870 = _2869 + _2824;
                    uint _2878 = _2798 + 24u;
                    uint _2879 = _2878 + _2824;
                    uint _2887 = _2798 + 28u;
                    uint _2888 = _2887 + _2824;
                    uint _2896 = _2798 + 32u;
                    uint _2897 = _2896 + _2824;
                    uint _2905 = _2798 + 36u;
                    uint _2906 = _2905 + _2824;
                    uint _2914 = _2798 + 40u;
                    uint _2915 = _2914 + _2824;
                    uint _2923 = _2798 + 44u;
                    uint _2924 = _2923 + _2824;
                    uint _2932 = _2798 + 48u;
                    uint _2933 = _2932 + _2824;
                    uint _2941 = heap_bab(_2813).Load(min(((_2933 < _2824) ? _2932 : _2933), 2147483584u));
                    uint _2942 = _2798 + 52u;
                    uint _2944 = _2942 + _2824;
                    float _2951 = asfloat(heap_bab(_2813).Load(min(((_2944 < _2824) ? _2942 : _2944), 2147483584u)));
                    uint _2952 = _2798 + 56u;
                    uint _2954 = _2952 + _2824;
                    float _2961 = asfloat(heap_bab(_2813).Load(min(((_2954 < _2824) ? _2952 : _2954), 2147483584u)));
                    uint _2962 = _2798 + 60u;
                    uint _2964 = _2962 + _2824;
                    float _2971 = asfloat(heap_bab(_2813).Load(min(((_2964 < _2824) ? _2962 : _2964), 2147483584u)));
                    uint _2972 = _2796 + 68u;
                    uint _2973 = _2972 + _2824;
                    uint _2981 = _2972 + 4u;
                    uint _2982 = _2981 + _2824;
                    uint _2990 = _2972 + 8u;
                    uint _2991 = _2990 + _2824;
                    _3001 = (_2941 >> 10u) & 1023u;
                    _3002 = _2941 & 1023u;
                    _3003 = float(_3001);
                    _3004 = asuint(_3003);
                    _3005 = float(_3002);
                    _3006 = asuint(_3005);
                    _3008 = (_2941 >> 20u) & 1023u;
                    precise float _3009 = _807 - asfloat(heap_bab(_2813).Load(min(((_2852 < _2824) ? _2851 : _2852), 2147483584u)));
                    _3010 = float(_3008);
                    _3011 = asuint(_3010);
                    precise float _3012 = 1.0f / _3003;
                    precise float _3013 = 1.0f / _3005;
                    precise float _3014 = asfloat(heap_bab(_2813).Load(min(((_2982 < _2824) ? _2981 : _2982), 2147483584u))) - _2961;
                    precise float _3015 = asfloat(heap_bab(_2813).Load(min(((_2973 < _2824) ? _2972 : _2973), 2147483584u))) - _2951;
                    precise float _3016 = 1.0f / _3010;
                    precise float _3017 = _2832 * _3009;
                    bool _3019 = _3009 == 0.0f;
                    precise float _3022 = _2841 * _3009;
                    precise float _3026 = _737 - asfloat(heap_bab(_2813).Load(min(((_2888 < _2824) ? _2887 : _2888), 2147483584u)));
                    precise float _3027 = _2850 * _3009;
                    precise float _3031 = asfloat(heap_bab(_2813).Load(min(((_2991 < _2824) ? _2990 : _2991), 2147483584u))) - _2971;
                    _3032 = asuint(_3031);
                    precise float _3033 = _3014 * _3012;
                    _3037 = ((_3014 == 0.0f) || (_3012 == 0.0f)) ? 0.0f : _3033;
                    precise float _3038 = _3015 * _3013;
                    _3042 = ((_3015 == 0.0f) || (_3013 == 0.0f)) ? 0.0f : _3038;
                    precise float _3043 = _738 - asfloat(heap_bab(_2813).Load(min(((_2924 < _2824) ? _2923 : _2924), 2147483584u)));
                    precise float _3047 = _3031 * _3016;
                    _3051 = ((_3031 == 0.0f) || (_3016 == 0.0f)) ? 0.0f : _3047;
                    uint _3052 = _2796 + _2824;
                    _3060 = heap_bab(_2813).Load(min(((_3052 < _2824) ? _2796 : _3052), 2147483584u));
                    float _3061 = mad(asfloat(heap_bab(_2813).Load(min(((_2906 < _2824) ? _2905 : _2906), 2147483584u))), _3043, mad(asfloat(heap_bab(_2813).Load(min(((_2870 < _2824) ? _2869 : _2870), 2147483584u))), _3026, ((_2841 == 0.0f) || _3019) ? 0.0f : _3022));
                    _3062 = asuint(_3061);
                    precise float _3064 = 1.0f / _3037;
                    precise float _3066 = _3061 - _2961;
                    precise float _3067 = mad(asfloat(heap_bab(_2813).Load(min(((_2897 < _2824) ? _2896 : _2897), 2147483584u))), _3043, mad(asfloat(heap_bab(_2813).Load(min(((_2861 < _2824) ? _2860 : _2861), 2147483584u))), _3026, ((_2832 == 0.0f) || _3019) ? 0.0f : _3017)) - _2951;
                    precise float _3068 = 1.0f / _3042;
                    precise float _3069 = mad(asfloat(heap_bab(_2813).Load(min(((_2915 < _2824) ? _2914 : _2915), 2147483584u))), _3043, mad(asfloat(heap_bab(_2813).Load(min(((_2879 < _2824) ? _2878 : _2879), 2147483584u))), _3026, ((_2850 == 0.0f) || _3019) ? 0.0f : _3027)) - _2971;
                    precise float _3070 = 1.0f / _3051;
                    precise float _3071 = _3066 * _3064;
                    _3075 = ((_3066 == 0.0f) || (_3064 == 0.0f)) ? 0.0f : _3071;
                    _3076 = asuint(_3075);
                    precise float _3077 = _3067 * _3068;
                    _3081 = ((_3067 == 0.0f) || (_3068 == 0.0f)) ? 0.0f : _3077;
                    _3082 = asuint(_3081);
                    precise float _3084 = _3069 * _3070;
                    _3088 = ((_3069 == 0.0f) || (_3070 == 0.0f)) ? 0.0f : _3084;
                    _3089 = asuint(_3088);
                    _3095 = (0.0f <= _3088) ? ((0.0f <= _3081) ? (!(0.0f <= _3075)) : true) : true;
                    uint _3163;
                    uint _3164;
                    if (_3095)
                    {
                        _3163 = _2782;
                        _3164 = _3062;
                    }
                    else
                    {
                        bool _3101 = (_3088 < _3010) ? ((_3075 < _3003) ? (!(_3081 < _3005)) : true) : true;
                        uint _3159;
                        uint _3160;
                        if (_3101)
                        {
                            _3159 = _3062;
                            _3160 = _3032;
                        }
                        else
                        {
                            precise float _3102 = _3005 - _3081;
                            precise float _3104 = _3003 - _3075;
                            precise float _3106 = _3010 - _3088;
                            uint _3109 = asuint(_3102) | _3082;
                            float _3113 = ((_3109 & 2147483647u) == 0u) ? asfloat(_3109) : min(_3102, _3081);
                            uint _3115 = asuint(_3104) | _3076;
                            float _3119 = ((_3115 & 2147483647u) == 0u) ? asfloat(_3115) : min(_3104, _3075);
                            uint _3121 = asuint(_3106) | _3089;
                            float _3125 = ((_3121 & 2147483647u) == 0u) ? asfloat(_3121) : min(_3106, _3088);
                            precise float _3126 = _3113 * _3042;
                            float _3130 = ((_3113 == 0.0f) || (_3042 == 0.0f)) ? 0.0f : _3126;
                            precise float _3132 = _3119 * _3037;
                            float _3136 = ((_3119 == 0.0f) || (_3037 == 0.0f)) ? 0.0f : _3132;
                            precise float _3138 = _3125 * _3051;
                            float _3142 = ((_3125 == 0.0f) || (_3051 == 0.0f)) ? 0.0f : _3138;
                            uint _3145 = asuint(_3130) | asuint(_3136);
                            float _3149 = ((_3145 & 2147483647u) == 0u) ? asfloat(_3145) : min(_3130, _3136);
                            uint _3152 = asuint(_3149) | asuint(_3142);
                            precise float _3157 = 0.0f - (((_3152 & 2147483647u) == 0u) ? asfloat(_3152) : min(_3149, _3142));
                            _3159 = 0u;
                            _3160 = asuint(_3157);
                        }
                        _3163 = _3101 ? _2782 : _3160;
                        _3164 = _3101 ? 1u : _3159;
                    }
                    if (0u != (_3095 ? 1u : _3164))
                    {
                        float _3167 = min(_3081, 0.0f);
                        float _3178 = min(_3075, 0.0f);
                        float _3189 = min(_3088, 0.0f);
                        precise float _3200 = _3081 - ((((_3082 & 2147483647u) > 2139095040u) || ((_3006 & 2147483647u) > 2139095040u)) ? min(_3167, _3005) : max(_3167, min(max(_3081, 0.0f), _3005)));
                        precise float _3201 = _3075 - ((((_3076 & 2147483647u) > 2139095040u) || ((_3004 & 2147483647u) > 2139095040u)) ? min(_3178, _3003) : max(_3178, min(max(_3075, 0.0f), _3003)));
                        precise float _3202 = _3088 - ((((_3089 & 2147483647u) > 2139095040u) || ((_3011 & 2147483647u) > 2139095040u)) ? min(_3189, _3010) : max(_3189, min(max(_3088, 0.0f), _3010)));
                        precise float _3203 = _3200 * _3042;
                        float _3207 = ((_3200 == 0.0f) || (_3042 == 0.0f)) ? 0.0f : _3203;
                        precise float _3208 = _3201 * _3037;
                        float _3212 = ((_3201 == 0.0f) || (_3037 == 0.0f)) ? 0.0f : _3208;
                        precise float _3213 = _3202 * _3051;
                        float _3217 = ((_3202 == 0.0f) || (_3051 == 0.0f)) ? 0.0f : _3213;
                        precise float _3218 = _3207 * _3207;
                        _2783 = asuint(sqrt(mad(_3217, _3217, mad(_3212, _3212, _3218))));
                    }
                    else
                    {
                        _2783 = _3163;
                    }
                    uint _3223 = 32u + _2527;
                    float _3230 = asfloat(heap_bab(_2516).Load(min(((_3223 < _2527) ? 32u : _3223), 2147483584u)));
                    bool _3232 = _3060 != 4294967295u;
                    float _3237 = ((asuint(_3230) & 2147483647u) == 0u) ? 0.0f : max(_3230, 0.0f);
                    bool _3240 = asfloat(_2783) <= _3237;
                    _3242 = (_3240 && _3232) ? 0u : asuint(_3237);
                    if (_3240 ? (!_3232) : true)
                    {
                        uint _2781 = _2780 + 1u;
                        uint _2779 = _2778 + 1u;
                        if ((_2781 >= _2776) || (_2779 >= 128u))
                        {
                            _3539 = false;
                            break;
                        }
                        else
                        {
                            _2778 = _2779;
                            _2780 = _2781;
                            _2782 = _2783;
                            continue;
                        }
                    }
                    else
                    {
                        _3539 = true;
                        break;
                    }
                }
                uint _3545;
                uint _3546;
                uint _3547;
                uint _3548;
                uint _3549;
                uint _3550;
                uint _3551;
                uint _3552;
                uint _3553;
                if (_3539)
                {
                    _3545 = _3008;
                    _3546 = _3001;
                    _3547 = _3060;
                    _3548 = _3002;
                    _3549 = _2783;
                    _3550 = _3089;
                    _3551 = _3082;
                    _3552 = _3076;
                    _3553 = _3242;
                }
                else
                {
                    _3545 = _3008;
                    _3546 = _3001;
                    _3547 = _3060;
                    _3548 = _3002;
                    _3549 = _2783;
                    _3550 = _3089;
                    _3551 = _3082;
                    _3552 = _3076;
                    _3553 = 4294967295u;
                }
                _3256 = _3545;
                _3257 = _3546;
                _3258 = _3547;
                _3259 = _3548;
                _3260 = _3549;
                _3261 = _3550;
                _3262 = _3551;
                _3263 = _3552;
                _3264 = _3553;
            }
            bool _3265 = 4294967295u == _3264;
            uint _3543;
            if (_3265)
            {
                _3543 = _3265 ? 1065353216u : _3264;
            }
            else
            {
                float _3267 = asfloat(_3262);
                float _3269 = asfloat(_3263);
                float _3271 = asfloat(_3261);
                uint _3273 = uint(int(floor(_3267)));
                uint _3274 = uint(int(floor(_3269)));
                uint _3275 = uint(int(floor(_3271)));
                uint _3542;
                if (0.0f >= asfloat(_3260))
                {
                    uint _3278 = 12u + _2527;
                    float _3285 = asfloat(heap_bab(_2516).Load(min(((_3278 < _2527) ? 12u : _3278), 2147483584u)));
                    precise float _3286 = 0.5f - _3271;
                    precise float _3287 = 0.5f - _3267;
                    precise float _3288 = 0.5f - _3269;
                    uint _3290;
                    uint _3292;
                    precise float _3370;
                    uint _3294;
                    uint _3300;
                    uint _3302;
                    uint _3303;
                    uint _3289 = 4294967295u;
                    uint _3291 = 0u;
                    uint _3293 = 0u;
                    uint _3295;
                    bool _3297;
                    precise float _3299;
                    for (;;)
                    {
                        _3295 = _3289 + _3273;
                        _3297 = _3295 < _3259;
                        precise float _3298 = _3287 + float(int(_3295));
                        _3299 = _3298 * _3298;
                        _3300 = 4294967295u;
                        _3302 = _3291;
                        _3303 = _3293;
                        uint _3301;
                        uint _3310;
                        uint _3312;
                        uint _3313;
                        uint _3304;
                        bool _3306;
                        uint _3307;
                        float _3309;
                        for (;;)
                        {
                            _3304 = _3300 + _3274;
                            _3306 = _3304 < _3257;
                            _3307 = _3304 | _3295;
                            precise float _3308 = _3288 + float(int(_3304));
                            _3309 = mad(_3308, _3308, _3299);
                            _3310 = 4294967295u;
                            _3312 = _3302;
                            _3313 = _3303;
                            uint _3314;
                            bool _3317;
                            bool _3319;
                            float _3335;
                            bool _3339;
                            for (;;)
                            {
                                _3314 = _3310 + _3275;
                                _3317 = _3314 < _3256;
                                precise float _3318 = _3286 + float(int(_3314));
                                _3319 = int(4294967295u) < int(_3307 | _3314);
                                precise float _3322 = (-1.5f) + sqrt(mad(_3318, _3318, _3309));
                                precise float _3324 = (-0.666666686534881591796875f) * _3322;
                                float _3329 = log2(clamp((_3322 == 0.0f) ? 0.0f : _3324, 0.0f, 1.0f));
                                precise float _3330 = _3285 * _3329;
                                _3335 = exp2(((_3285 == 0.0f) || (_3329 == 0.0f)) ? 0.0f : _3330);
                                _3339 = _3319 ? (_3317 ? (_3306 ? (!_3297) : true) : true) : true;
                                if (_3339)
                                {
                                    _3294 = _3313;
                                }
                                else
                                {
                                    precise float _3342 = _3335 + asfloat(_3313);
                                    uint _3346 = (((_3314 * _3257) + _3304) * _3259) + _3295;
                                    uint _3352 = (536870908u & (_3346 >> 3u)) + _3258;
                                    uint _3353 = _3352 + _204;
                                    _3294 = ((0u != (heap_bab(_190).Load(min(((_3353 < _204) ? _3352 : _3353), 2147483584u)) & (1u << (_3346 & 31u)))) && (_3319 && (_3317 && (_3306 && _3297)))) ? asuint(_3342) : _3313;
                                }
                                _3370 = _3335 + asfloat(_3312);
                                _3292 = asuint(_3370);
                                uint _3311 = _3310 + 1u;
                                if (_3311 == 2u)
                                {
                                    break;
                                }
                                else
                                {
                                    _3310 = _3311;
                                    _3312 = _3292;
                                    _3313 = _3294;
                                    continue;
                                }
                            }
                            _3301 = _3300 + 1u;
                            if (_3301 == 2u)
                            {
                                break;
                            }
                            else
                            {
                                _3300 = _3301;
                                _3302 = _3292;
                                _3303 = _3294;
                                continue;
                            }
                        }
                        _3290 = _3289 + 1u;
                        if (_3290 == 2u)
                        {
                            break;
                        }
                        else
                        {
                            _3289 = _3290;
                            _3291 = _3292;
                            _3293 = _3294;
                            continue;
                        }
                    }
                    precise float _3374 = 1.0f / _3370;
                    precise float _3376 = (-0.0f) - asfloat(_3294);
                    _3542 = asuint(mad(_3376, _3374, 1.0f));
                }
                else
                {
                    _3542 = 1065353216u;
                }
                _3543 = _3542;
            }
            _3544 = _3543;
        }
        _3380 = _3544;
    }
    float _3381 = asfloat(_3380);
    precise float _3382 = (-0.0f) - _3381;
    precise float _3385 = _3381 * TEXCOORD_17.x;
    uint _3399 = _24.Load(min((((_75 + 32u) >> 5u) << 2u), 2147483584u));
    bool _3401 = (_3399 >> 31u) != 0u;
    uint _3415 = _3401 ? (_3399 << 4u) : _25.Load(min((min(_3399, 2097151u) << 2u), 2147483584u));
    uint _3416 = 32u + _3415;
    float _3429 = float(((_2290 + 9u) & 63u) & 255u);
    float _3430 = mad(5.588237762451171875f, _3429, gl_FragCoord.y);
    precise float _3432 = 0.005837149918079376220703125f * _3430;
    float _3436 = frac(mad(0.067110560834407806396484375f, mad(5.588237762451171875f, _3429, gl_FragCoord.x), (_3430 == 0.0f) ? 0.0f : _3432));
    float _3438 = (_3436 >= 1.0f) ? 0.999999940395355224609375f : _3436;
    precise float _3440 = 52.98291778564453125f * _3438;
    float _3443 = frac((_3438 == 0.0f) ? 0.0f : _3440);
    bool _3448 = !(((_3443 >= 1.0f) ? 0.999999940395355224609375f : _3443) > asfloat((heap_bab(min((_3401 ? HEAP_VIEW_SLOT : _3399), NULL_SLOT)).Load(min(((_3416 < _3415) ? 32u : _3416), 2147483584u)) != 0u) ? asuint(mad(_3382, TEXCOORD_17.x, 1.0f)) : asuint(((_3381 == 0.0f) || (TEXCOORD_17.x == 0.0f)) ? 0.0f : _3385)));
    bool _3449 = IsHelperLane();
    uint _3452 = uint(_3448 && (!_3449));
    if (((((_3452 | QuadReadLaneAt(_3452, 0u)) | QuadReadLaneAt(_3452, 1u)) | QuadReadLaneAt(_3452, 2u)) | QuadReadLaneAt(_3452, 3u)) != 0u)
    {
        bool _3463 = !_3448;
        demote_cond(_3463);
        SV_Target.x = _2649;
        SV_Target.y = _2641;
        SV_Target.z = _2653;
        SV_Target.w = asfloat(_2568 ? 1017159841u : 0u);
        demote_cond(_3463);
        SV_Target_1.x = _2570;
        SV_Target_1.y = _2712;
        SV_Target_1.z = _2715;
        SV_Target_1.w = _2718;
        demote_cond(_3463);
        SV_Target_2.x = sqrt(_2722);
        SV_Target_2.y = sqrt(_2723);
        SV_Target_2.z = sqrt(_2724);
        SV_Target_2.w = asfloat(_2568 ? _1287 : 1056964608u);
        demote_cond(_3463);
        SV_Target_3.x = clamp(_2709, 0.0f, 1.0f);
        SV_Target_3.y = clamp(_2680, 0.0f, 1.0f);
        SV_Target_3.z = _2697;
        SV_Target_3.w = _2684;
        demote_cond(_3463);
        SV_Target_4.x = _2563;
        SV_Target_4.y = _2567;
        return;
    }
    else
    {
        demote_cond(!_3448);
        return;
    }
}

SPIRV_Cross_Output main(SPIRV_Cross_Input stage_input)
{
#ifdef LARP_QUAD_MASK
    // A pixel whose bit of the quad sample mask is clear is not drawn (bit
    // x & 1 | (y & 1) << 1, as `larp_shader::emit::translate_quad_masked`).
    uint quad_bit = (uint(stage_input.gl_FragCoord.x) & 1u) | ((uint(stage_input.gl_FragCoord.y) & 1u) << 1);
    if (((ud_raw[5].x >> quad_bit) & 1u) == 0u)
    {
        discard;
    }
#endif
    gl_FragCoord = stage_input.gl_FragCoord;
    gl_FragCoord.w = 1.0 / gl_FragCoord.w;
    COLOR_1 = stage_input.COLOR_1;
    TEXCOORD = stage_input.TEXCOORD;
    TEXCOORD_9 = stage_input.TEXCOORD_9;
    TEXCOORD_1 = stage_input.TEXCOORD_1;
    TEXCOORD_4 = stage_input.TEXCOORD_4;
    TEXCOORD_3 = stage_input.TEXCOORD_3;
    COLOR_2 = stage_input.COLOR_2;
    TEXCOORD_10 = stage_input.TEXCOORD_10;
    TEXCOORD_17 = stage_input.TEXCOORD_17;
    frag_main();
    SPIRV_Cross_Output stage_output;
    stage_output.SV_Target = SV_Target;
    stage_output.SV_Target_1 = SV_Target_1;
    stage_output.SV_Target_2 = SV_Target_2;
    stage_output.SV_Target_3 = SV_Target_3;
    stage_output.SV_Target_4 = SV_Target_4;
    return stage_output;
}
