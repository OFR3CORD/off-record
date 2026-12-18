// 59b1ba494f18c894, pixel: a depth-writing material program (three targets plus
// SV_DepthLessEqual, SV_Barycentrics in). What the values mean is not read here; the
// arithmetic is the translation's, which is the console's.
//
// The code: the translation decompiled in two steps (dxil-spirv, then SPIRV-Cross),
// with one change to the SPIR-V between them: dxil-spirv's helper for a first-lane
// read (a ballot of the lanes that are no helpers, its lowest bit, a shuffle), which
// SPIRV-Cross cannot write, is OpGroupNonUniformBroadcastFirst, written
// WaveReadLaneFirst, the translation's own operation. Bindings restored as the
// translation makes them (README "Bindings"): user data b0 space0, 12 dwords, of
// which dword 8 and dword 9 are read, each as a view table's base (through t252);
// t252 and t253 space1; the immediate samplers s0 and s1; heap views typed as the
// translation's handles (ByteAddressBuffer, Texture2D<float4>). The signature is
// the translation's, part for part: SV_Position (register 0, noperspective centroid),
// TEXCOORD1 (1), COLOR1 (2), TEXCOORD2 to TEXCOORD5 (3 to 6), TEXCOORD6 (7, xyz),
// TEXCOORD7 to TEXCOORD9 (8 to 10, nointerpolation; TEXCOORD8 uint), SV_Barycentrics;
// SV_Target0 to SV_Target2 (SV_Target2 xy) and SV_DepthLessEqual.
//
// Two changes from the translation, each marked where it is:
// - the three waterfall loops over the wave's textures (the console compiler's loop
//   that serves one texture a pass, by first-lane read) are one read of the lane's
//   own texture, its heap index marked NonUniformResourceIndex. A lane kept only the
//   pass that served its own index, so the kept sample is the same texture at the
//   same coordinates; the loops' 128-pass cap is unreachable (a wave holds at most
//   64 lanes), so their initial values are never the result. The same three indices
//   are also sampled directly elsewhere in the program, as the translation does.
// - the 229 manual float-to-half conversions (the translation's integer sequence
//   for the console's v_cvt_f16_f32) are f32tof16(), which dxc emits as one
//   legacyF32ToF16. The sequence is round-to-nearest-even with NaN to quiet NaN,
//   as the hardware conversion is; a NaN's payload bits are the one place the two
//   are not shown to agree.
//
// Visual-comparison round (Drake approved, eyeball gate): the zero-guarded
// multiplies are plain a * b (0 x inf/NaN is NaN again, not 0), and the one
// manual quad-derivative group (half-packed sample components) is ddx()/ddy().
// The quad OR-reductions stay exact. Everything else is the translation's: the
// divisions, the clamps, the first-lane broadcast of a packed value (not a
// loop; kept), the discards and the depth write.
//
// Not established:
// - The decompile is taken to compute what the translation computes (dxil-spirv and
//   SPIRV-Cross); the results were not compared with the translation's or the
//   console's by running either. The compiled samples (10 + 4 bias + 2 level),
//   output stores (12), discards (6) and quad reads (15) match the translation's in
//   number. Loads do not: the decompile has 46 load sites against the translation's
//   37 rawBufferLoads (some values read more than once); not deduped here.
// - f32tof16() against the manual sequence on the card: the sequence was checked
//   against IEEE round-to-nearest-even conversion in software (250k values, no
//   difference outside NaN payloads), not by running either on the card.
// - No pipeline was made of this file offline; the signature was compared part for
//   part with the translation's (registers, masks, types, interpolation modes).

#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud_raw[4]; };
// NVIDIA USER_ZERO (larp shader.rs): rows read at row + a dword the host sets to 0
// (dword 15, Other(266)), so the driver cannot name the row at compile time.
uint4 udz(uint r) { return ud_raw[r + ud_raw[3].w]; }


ByteAddressBuffer _5 : register(t252, space1);   // the tables' lists of view slots
ByteAddressBuffer _6 : register(t253, space1);   // per slot, the raw view's shift

ByteAddressBuffer heap_bab(uint i) { ByteAddressBuffer r = ResourceDescriptorHeap[i]; return r; }
Texture2D<float4> heap_tex2d(uint i) { Texture2D<float4> r = ResourceDescriptorHeap[i]; return r; }
SamplerState _8 : register(s0, space0);
SamplerState _9 : register(s1, space0);

static float4 gl_FragCoord;
static float gl_FragDepth = 0.0f;
static float3 gl_BaryCoordEXT;
static float4 TEXCOORD_1;
static float4 COLOR_1;
static float4 TEXCOORD_2;
static float4 TEXCOORD_3;
static float4 TEXCOORD_4;
static float4 TEXCOORD_5;
static float3 TEXCOORD_6;
static float4 TEXCOORD_7;
static uint3 TEXCOORD_8;
static float4 TEXCOORD_9;
static float4 SV_Target = 0.0f.xxxx;
static float4 SV_Target_1 = 0.0f.xxxx;
static float2 SV_Target_2 = 0.0f.xx;

struct SPIRV_Cross_Input
{
    noperspective centroid float4 gl_FragCoord : SV_Position;
    float4 TEXCOORD_1 : TEXCOORD1;
    float4 COLOR_1 : COLOR1;
    float4 TEXCOORD_2 : TEXCOORD2;
    float4 TEXCOORD_3 : TEXCOORD3;
    float4 TEXCOORD_4 : TEXCOORD4;
    float4 TEXCOORD_5 : TEXCOORD5;
    float3 TEXCOORD_6 : TEXCOORD6;
    nointerpolation float4 TEXCOORD_7 : TEXCOORD7;
    nointerpolation uint3 TEXCOORD_8 : TEXCOORD8;
    nointerpolation float4 TEXCOORD_9 : TEXCOORD9;

    float3 gl_BaryCoordEXT : SV_Barycentrics;
};

struct SPIRV_Cross_Output
{
    float4 SV_Target : SV_Target0;
    float4 SV_Target_1 : SV_Target1;
    float2 SV_Target_2 : SV_Target2;
    float gl_FragDepth : SV_DepthLessEqual;
};

float2 spvUnpackHalf2x16(uint value)
{
    return f16tof32(uint2(value & 0xffff, value >> 16));
}

uint WaveReadFirstLane(uint _12865, bool _12866)
{
    return WaveReadLaneFirst(_12865);
}

void demote_cond(bool _12869)
{
    if (_12869)
    {
        discard;
    }
}

void frag_main()
{
    uint4 _345 = udz(2);
    uint _346 = _345.y;
    precise float _31 = 5.0f * TEXCOORD_9.x;
    uint _351 = uint(TEXCOORD_9.x);
    uint _352 = uint(int(_31));
    uint _409 = f32tof16(TEXCOORD_7.x);
    uint _410 = TEXCOORD_8.x >> 3u;
    uint _411 = _351 * 64u;
    uint _412 = _411 + 24u;
    uint _413 = _345.x;
    uint _422 = _5.Load(min(((_413 >> 5u) << 2u), 2147483584u));
    bool _424 = (_422 >> 31u) != 0u;
    uint _436 = _424 ? (_422 << 4u) : _6.Load(min((min(_422, 2097151u) << 2u), 2147483584u));
    uint _437 = _412 + _436;
    uint _440 = min((_424 ? HEAP_VIEW_SLOT : _422), NULL_SLOT);
    uint _448 = heap_bab(_440).Load(min(((_437 < _436) ? _412 : _437), 2147483584u));
    uint _449 = _352 * 4u;
    uint _458 = _5.Load(min((((_413 + 480u) >> 5u) << 2u), 2147483584u));
    bool _460 = (_458 >> 31u) != 0u;
    uint _471 = _460 ? (_458 << 4u) : _6.Load(min((min(_458, 2097151u) << 2u), 2147483584u));
    uint _472 = _449 + _471;
    uint _475 = min((_460 ? HEAP_VIEW_SLOT : _458), NULL_SLOT);
    uint _484 = (1u + _352) * 4u;
    uint _485 = _484 + _471;
    uint _494 = (2u + _352) * 4u;
    uint _495 = _494 + _471;
    uint _504 = _411 + 40u;
    uint _505 = _504 + _436;
    uint _513 = heap_bab(_440).Load(min(((_505 < _436) ? _504 : _505), 2147483584u));
    uint _514 = _411 + 44u;
    uint _515 = _514 + _436;
    float _522 = asfloat(heap_bab(_440).Load(min(((_515 < _436) ? _514 : _515), 2147483584u)));
    uint _523 = asuint(_522);
    uint _524 = _411 + 36u;
    uint _525 = _524 + _436;
    uint _533 = heap_bab(_440).Load(min(((_525 < _436) ? _524 : _525), 2147483584u));
    float _538 = clamp(((asuint(TEXCOORD_3.x) & 2147483647u) == 0u) ? TEXCOORD_3.x : max(TEXCOORD_3.x, TEXCOORD_3.x), 0.0f, 1.0f);
    uint _565 = asuint(TEXCOORD_4.y);
    precise float _32 = clamp(((asuint(TEXCOORD_3.y) & 2147483647u) == 0u) ? TEXCOORD_3.y : max(TEXCOORD_3.y, TEXCOORD_3.y), 0.0f, 1.0f) + float(_410);
    precise float _33 = _538 + float((7u & TEXCOORD_8.x) & 255u);
    float2 _583 = spvUnpackHalf2x16(15360u);
    float _584 = _583.x;
    float2 _586 = spvUnpackHalf2x16(_409 & 65535u);
    float _587 = _586.x;
    precise float _34 = _584 - _587;
    precise float _35 = 0.125f * _33;
    uint _682 = (asuint(_538) & 4294901760u) | (f32tof16(TEXCOORD_7.y));
    uint _727 = (_410 & 4294901760u) | (f32tof16(TEXCOORD_7.z));
    float2 _730 = spvUnpackHalf2x16(16896u);
    float _731 = _730.x;
    precise float _36 = 0.125f * _32;
    uint _735 = heap_bab(_475).Load(min(((_472 < _471) ? _449 : _472), 2147483584u)) << 5u;
    uint _736 = heap_bab(_475).Load(min(((_485 < _471) ? _484 : _485), 2147483584u)) << 5u;
    uint _737 = heap_bab(_475).Load(min(((_495 < _471) ? _494 : _495), 2147483584u)) << 5u;
    uint _750 = asuint(TEXCOORD_6.x);
    uint _759 = asuint(COLOR_1.z);
    uint _762 = asuint(COLOR_1.x);
    uint _37 = min(min((_735 >> 5u), TITLE_LIMIT), NULL_SLOT);
    float4 _781 = heap_tex2d(NonUniformResourceIndex(_37)).SampleBias(_8, float2(_35, _36), mad(spvUnpackHalf2x16(f32tof16(_34)).x, _731, _584));
    uint _871 = f32tof16(_781.x) | (f32tof16(_781.y) << 16u);
    float2 _873 = spvUnpackHalf2x16(0u);
    float _874 = _873.x;
    float2 _876 = spvUnpackHalf2x16(_682 & 65535u);
    float _877 = _876.x;
    uint _1042;
    uint _1043;
    uint _1044;
    if (_874 < _877)
    {
        precise float _40 = _584 - _877;
        uint _937 = f32tof16(_40);
        precise float _41 = clamp(((asuint(TEXCOORD_4.x) & 2147483647u) == 0u) ? TEXCOORD_4.x : max(TEXCOORD_4.x, TEXCOORD_4.x), 0.0f, 1.0f) + float((7u & TEXCOORD_8.y) & 255u);
        precise float _42 = clamp(((_565 & 2147483647u) == 0u) ? TEXCOORD_4.y : max(TEXCOORD_4.y, TEXCOORD_4.y), 0.0f, 1.0f) + float(TEXCOORD_8.y >> 3u);
        precise float _43 = 0.125f * _41;
        precise float _44 = 0.125f * _42;
        float4 _949 = heap_tex2d(NonUniformResourceIndex(_37)).SampleBias(_8, float2(_43, _44), mad(spvUnpackHalf2x16(_937).x, _731, _584));
        uint _1039 = f32tof16(_949.x) | (f32tof16(_949.y) << 16u);
        _1042 = _1039;
        _1043 = _1039 >> 16u;
        _1044 = _937;
    }
    else
    {
        _1042 = 0u;
        _1043 = 0u;
        _1044 = 0u;
    }
    float2 _1046 = spvUnpackHalf2x16(_727 & 65535u);
    float _1047 = _1046.x;
    uint _1216;
    uint _1217;
    uint _1218;
    if (_874 < _1047)
    {
        float _1058 = clamp(((asuint(TEXCOORD_5.y) & 2147483647u) == 0u) ? TEXCOORD_5.y : max(TEXCOORD_5.y, TEXCOORD_5.y), 0.0f, 1.0f);
        precise float _46 = clamp(((asuint(TEXCOORD_5.x) & 2147483647u) == 0u) ? TEXCOORD_5.x : max(TEXCOORD_5.x, TEXCOORD_5.x), 0.0f, 1.0f) + float((7u & TEXCOORD_8.z) & 255u);
        precise float _47 = _1058 + float(TEXCOORD_8.z >> 3u);
        precise float _48 = _584 - _1047;
        precise float _49 = 0.125f * _46;
        precise float _50 = 0.125f * _47;
        float _1120 = mad(spvUnpackHalf2x16((asuint(_1058) & 4294901760u) | (f32tof16(_48))).x, _731, _584);
        float4 _1123 = heap_tex2d(NonUniformResourceIndex(_37)).SampleBias(_8, float2(_49, _50), _1120);
        uint _1213 = f32tof16(_1123.x) | (f32tof16(_1123.y) << 16u);
        _1216 = _1213;
        _1217 = _1213 >> 16u;
        _1218 = asuint(_1120);
    }
    else
    {
        _1216 = 0u;
        _1217 = 0u;
        _1218 = _1044;
    }
    uint _1219 = _1043 & 65535u;
    precise float _52 = _877 * spvUnpackHalf2x16(_1219).x;
    uint _1267 = (_1218 & 4294901760u) | (f32tof16(_52));
    uint _1268 = (_871 >> 16u) & 65535u;
    uint _1320 = (_1267 & 4294901760u) | (f32tof16(mad(_587, spvUnpackHalf2x16(_1268).x, spvUnpackHalf2x16(_1267 & 65535u).x)) & 65535u);
    float2 _1322 = spvUnpackHalf2x16(_1217 & 65535u);
    float _1323 = _1322.x;
    float2 _1375 = spvUnpackHalf2x16(((_1320 & 4294901760u) | (f32tof16(mad(_1047, _1323, spvUnpackHalf2x16(_1320 & 65535u).x)) & 65535u)) & 65535u);
    float _1376 = _1375.x;
    bool _1377 = _874 == _1376;
    bool _1378 = !_1377;
    bool _1379 = IsHelperLane();
    uint _1382 = uint(_1378 && (!_1379));
    bool _10748;
    if (((((_1382 | QuadReadLaneAt(_1382, 0u)) | QuadReadLaneAt(_1382, 1u)) | QuadReadLaneAt(_1382, 2u)) | QuadReadLaneAt(_1382, 3u)) != 0u)
    {
        uint _1398 = (_871 & 65535u) | ((_1042 & 65535u) << 16u);
        uint _1400 = _1268 | (_1219 << 16u);
        float2 _1401 = spvUnpackHalf2x16(14336u);
        float _1402 = _1401.x;
        precise float _53 = _1402 - spvUnpackHalf2x16(_1216 & 65535u).x;
        uint _1451 = (_1042 & 4294901760u) | (f32tof16(_53));
        precise float _54 = (-0.0f) - spvUnpackHalf2x16(_1398 & 65535u).x;
        precise float _55 = _54 + _1402;
        precise float _56 = (-0.0f) - spvUnpackHalf2x16((_1398 >> 16u) & 65535u).x;
        precise float _57 = _56 + _1402;
        uint _1549 = (f32tof16(_55)) | ((f32tof16(_57)) << 16u);
        precise float _58 = spvUnpackHalf2x16(_1451 & 65535u).x * _1323;
        uint _1601 = uint(float(TEXCOORD_8.x));
        precise float _59 = spvUnpackHalf2x16(_1400 & 65535u).x * spvUnpackHalf2x16(_1549 & 65535u).x;
        precise float _60 = spvUnpackHalf2x16((_1400 >> 16u) & 65535u).x * spvUnpackHalf2x16((_1549 >> 16u) & 65535u).x;
        uint _1705 = (f32tof16(_59)) | ((f32tof16(_60)) << 16u);
        precise float _61 = _877 * spvUnpackHalf2x16((_1705 >> 16u) & 65535u).x;
        uint _1753 = f32tof16(_61);
        uint _1806 = (_1753 & 4294901760u) | (f32tof16(mad(_587, spvUnpackHalf2x16(_1705 & 65535u).x, spvUnpackHalf2x16(_1753 & 65535u).x)) & 65535u);
        float2 _1807 = spvUnpackHalf2x16(1678u);
        float _1808 = _1807.x;
        precise float _62 = _1808 + _1376;
        uint _1854 = (_1705 & 4294901760u) | (f32tof16(_62));
        float _63 = rcp(spvUnpackHalf2x16(_1854 & 65535u).x);
        uint _1956 = (_1854 & 4294901760u) | (f32tof16(_63));
        float2 _1958 = spvUnpackHalf2x16(_1956 & 65535u);
        float _1959 = _1958.x;
        precise float _64 = _1959 + _1959;
        uint _2005 = (_1956 & 4294901760u) | (f32tof16(_64));
        precise float _65 = spvUnpackHalf2x16(((_1806 & 4294901760u) | (f32tof16(mad(_1047, spvUnpackHalf2x16(((_1451 & 4294901760u) | (f32tof16(_58))) & 65535u).x, spvUnpackHalf2x16(_1806 & 65535u).x)) & 65535u)) & 65535u).x * spvUnpackHalf2x16(_2005 & 65535u).x;
        uint _2057 = (_2005 & 4294901760u) | (f32tof16(_65));
        float2 _2059 = spvUnpackHalf2x16(_2057 & 65535u);
        float _2060 = _2059.x;
        float2 _2061 = spvUnpackHalf2x16(48128u);
        float _2062 = _2061.x;
        float _2063 = min(_2060, _2062);
        float2 _2127 = spvUnpackHalf2x16(((_2057 & 4294901760u) | (f32tof16(((((asuint(_2060) & 2147483647u) > 2139095040u) || ((asuint(_2062) & 2147483647u) > 2139095040u)) || ((asuint(_584) & 2147483647u) > 2139095040u)) ? min(_2063, _584) : max(_2063, min(max(_2060, _2062), _584))) & 65535u)) & 65535u);
        float _2128 = _2127.x;
        precise float _66 = TEXCOORD_3.z - TEXCOORD_3.x;
        precise float _67 = TEXCOORD_3.w - TEXCOORD_3.y;
        float _2132 = clamp(mad(_2128, _67, TEXCOORD_3.y), 0.0f, 1.0f);
        float _2137 = float((7u & _1601) & 255u);
        precise float _68 = _2137 + clamp(mad(_2128, _66, TEXCOORD_3.x), 0.0f, 1.0f);
        precise float _69 = _2132 + float(_1601 >> 3u);
        precise float _70 = 0.125f * _68;
        float _2141 = _70;
        precise float _71 = 0.125f * _69;
        float _2143 = _71;
        uint _2188 = (asuint(_2132) & 4294901760u) | (f32tof16(TEXCOORD_6.z));
        uint _2276 = (asuint(_2137) & 4294901760u) | (f32tof16(TEXCOORD_6.x));
        // The translation's waterfall loop over the wave's textures (one texture a
        // pass, by first-lane read) is one read of the lane's own texture.
        float4 _2317 = heap_tex2d(NonUniformResourceIndex(min(min((_735 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_2141, _2143));
        uint _2282 = f32tof16(_2317.x) | (f32tof16(_2317.y) << 16u);
        uint _2284 = f32tof16(_2317.z) | (f32tof16(_2317.w) << 16u);
        uint _2504 = _2284 >> 16u;
        float4 _2545 = heap_tex2d(NonUniformResourceIndex(min(min((_736 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_2141, _2143));
        uint _2510 = f32tof16(_2545.x) | (f32tof16(_2545.y) << 16u);
        uint _2512 = f32tof16(_2545.z);
        float4 _2726 = heap_tex2d(NonUniformResourceIndex(min(min((_737 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_2141, _2143));
        uint _2691 = f32tof16(_2726.x) | (f32tof16(_2726.y) << 16u);
        uint _2693 = f32tof16(_2726.z) | (f32tof16(_2726.w) << 16u);
        float2 _2915 = spvUnpackHalf2x16(16384u);
        float _2916 = _2915.x;
        uint _3012 = (f32tof16(mad(spvUnpackHalf2x16(_2510 & 65535u).x, _2916, _2062)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_2510 >> 16u) & 65535u).x, _2916, _2062)) & 65535u) << 16u);
        uint _3020 = _5.Load(min(((_346 >> 5u) << 2u), 2147483584u));
        bool _3022 = (_3020 >> 31u) != 0u;
        uint _3042 = heap_bab(min((_3022 ? HEAP_VIEW_SLOT : _3020), NULL_SLOT)).Load(min((_3022 ? (_3020 << 4u) : asuint(asfloat(_6.Load(min((min(_3020, 2097151u) << 2u), 2147483584u))))), 2147483584u));
        uint _3092 = (_1217 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(_2512 & 65535u).x, _2916, _2062)) & 65535u);
        float2 _3095 = spvUnpackHalf2x16((_3012 >> 16u) & 65535u);
        float _3096 = _3095.x;
        precise float _72 = _3096 * _3096;
        uint _3140 = f32tof16(_72);
        float _3144 = mad(spvUnpackHalf2x16(_2691 >> 16u).x, 1.0f, -0.501960813999176025390625f);
        float _3148 = mad(spvUnpackHalf2x16(_2691).x, 1.0f, -0.501960813999176025390625f);
        float2 _3151 = spvUnpackHalf2x16(_3012 & 65535u);
        float _3152 = _3151.x;
        precise float _73 = abs(_3096) + abs(_3152);
        uint _3197 = f32tof16(_73);
        uint _3247 = (_3140 & 4294901760u) | (f32tof16(mad(_3152, _3152, spvUnpackHalf2x16(_3140 & 65535u).x)) & 65535u);
        float2 _3252 = spvUnpackHalf2x16(_3092 & 65535u);
        float _3253 = _3252.x;
        precise float _74 = spvUnpackHalf2x16(_3197 & 65535u).x + abs(_3253);
        uint _3348 = (_3247 & 4294901760u) | (f32tof16(mad(_3253, _3253, spvUnpackHalf2x16(_3247 & 65535u).x)) & 65535u);
        float2 _3349 = spvUnpackHalf2x16(_2284);
        float _3350 = _3349.x;
        uint _3397 = (_3197 & 4294901760u) | f32tof16(clamp(mad(_3144, 1.39999997615814208984375f, _3350), 0.0f, 1.0f));
        uint _3490 = (_3348 & 4294901760u) | (f32tof16(asfloat(_3042)) & 65535u);
        bool _3492 = IsHelperLane();
        uint _3493 = WaveReadFirstLane(_3490, _3492);
        bool _3494 = IsHelperLane();
        uint4 _3497 = WaveActiveBallot(true && (!_3494));
        uint _3498 = _3497.x;
        uint _3499 = _3497.y;
        bool _3503 = _3498 != 0u;
        bool _3505 = _3503 || (_3499 != 0u);
        uint _3509 = WaveReadLaneAt(_3490, _3505 ? (_3503 ? firstbitlow(_3498) : (firstbitlow(_3499) + 32u)) : WaveGetLaneIndex());
        bool _3511 = IsHelperLane();
        uint _3559 = (_3490 & 4294901760u) | f32tof16(clamp(mad(_3148, 1.76499998569488525390625f, _3350), 0.0f, 1.0f));
        uint _3606 = (asuint(_3144) & 4294901760u) | f32tof16(clamp(mad(_3144, -0.711000025272369384765625f, mad(_3148, -0.342999994754791259765625f, _3350)), 0.0f, 1.0f));
        float2 _3608 = spvUnpackHalf2x16((f32tof16(rsqrt(spvUnpackHalf2x16(_3348 & 65535u).x)) & 65535u) & 65535u);
        float _3609 = _3608.x;
        float _75 = _3609 * _3253;
        uint _3655 = (_2284 & 4294901760u) | (f32tof16(_75));
        float _76 = _3609 * _3096;
        uint _3699 = f32tof16(_76);
        float _77 = _3609 * _3152;
        uint _3745 = (_3092 & 4294901760u) | (f32tof16(_77));
        float2 _3747 = spvUnpackHalf2x16((_3511 ? _3490 : (_3505 ? _3509 : _3493)) & 65535u);
        float _3748 = _3747.x;
        precise float _78 = _3748 * spvUnpackHalf2x16((_2282 >> 16u) & 65535u).x;
        uint _3797 = f32tof16(clamp(_78, 0.0f, 1.0f)) & 65535u;
        uint _3977;
        uint _3978;
        uint _3979;
        if ((_1808 > spvUnpackHalf2x16((f32tof16(_74)) & 65535u).x) ? false : true)
        {
            _3977 = _3655;
            _3978 = _3745;
            _3979 = _3699;
        }
        else
        {
            uint _3814 = _5.Load(min((((_346 + 224u) >> 5u) << 2u), 2147483584u));
            bool _3816 = (_3814 >> 31u) != 0u;
            uint _3820 = min((_3816 ? HEAP_VIEW_SLOT : _3814), NULL_SLOT);
            uint _3825 = min(((_3816 ? (_3814 << 4u) : 0u) + 160u), 2147483584u) >> 2u;
            float3 _3835 = asfloat(uint3(heap_bab(_3820).Load((_3825) << 2u), heap_bab(_3820).Load((_3825 + 1u) << 2u), heap_bab(_3820).Load((_3825 + 2u) << 2u)));
            _3977 = (_3655 & 4294901760u) | (f32tof16(_3835.z));
            _3978 = (_3745 & 4294901760u) | (f32tof16(_3835.x));
            _3979 = (_3699 & 4294901760u) | (f32tof16(_3835.y));
        }
        precise float _79 = spvUnpackHalf2x16(_2282 & 65535u).x + spvUnpackHalf2x16(_2276 & 65535u).x;
        uint _4032 = _3797 & 65535u;
        precise float _80 = spvUnpackHalf2x16(_4032).x * spvUnpackHalf2x16(((_2282 & 4294901760u) | (f32tof16(_79))) & 65535u).x;
        uint _4083 = (_2276 & 4294901760u) | (f32tof16(_80));
        uint _4088 = (_2693 & 65535u) | (((_2693 >> 16u) & 65535u) << 16u);
        uint _6835;
        uint _6836;
        uint _6837;
        uint _6838;
        uint _6839;
        uint _6840;
        uint _6841;
        uint _6842;
        uint _6843;
        uint _6844;
        uint _6845;
        uint _6846;
        if ((0.0f < TEXCOORD_7.y) ? false : true)
        {
            _6835 = _2504;
            _6836 = _4088;
            _6837 = _3977;
            _6838 = _3559;
            _6839 = _565;
            _6840 = asuint(TEXCOORD_4.z);
            _6841 = _4083;
            _6842 = _3397;
            _6843 = _3797;
            _6844 = _3606;
            _6845 = _3978;
            _6846 = _3979;
        }
        else
        {
            precise float _81 = TEXCOORD_4.z - TEXCOORD_4.x;
            precise float _82 = TEXCOORD_4.w - TEXCOORD_4.y;
            uint _4094 = uint(float(TEXCOORD_8.y));
            precise float _83 = clamp(mad(_2128, _81, TEXCOORD_4.x), 0.0f, 1.0f) + float((7u & _4094) & 255u);
            precise float _84 = 0.125f * _83;
            float _4103 = _84;
            precise float _85 = clamp(mad(_2128, _82, TEXCOORD_4.y), 0.0f, 1.0f) + float(_4094 >> 3u);
            precise float _86 = 0.125f * _85;
            float _4107 = _86;
            float4 _4109 = heap_tex2d(NonUniformResourceIndex(_37)).Sample(_8, float2(_4103, _4107));
            uint _4287 = f32tof16(_4109.x) | (f32tof16(_4109.y) << 16u);
            uint _4289 = f32tof16(_4109.z) | (f32tof16(_4109.w) << 16u);
            float4 _4295 = heap_tex2d(NonUniformResourceIndex(min(min((_736 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_4103, _4107));
            uint _4429 = f32tof16(_4295.x) | (f32tof16(_4295.y) << 16u);
            float4 _4434 = heap_tex2d(NonUniformResourceIndex(min(min((_737 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_4103, _4107));
            uint _4612 = f32tof16(_4434.x) | (f32tof16(_4434.y) << 16u);
            uint _4614 = f32tof16(_4434.z) | (f32tof16(_4434.w) << 16u);
            uint _4713 = (f32tof16(mad(spvUnpackHalf2x16(_4429 & 65535u).x, _2916, _2062)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_4429 >> 16u) & 65535u).x, _2916, _2062)) & 65535u) << 16u);
            float2 _4764 = spvUnpackHalf2x16((_4713 >> 16u) & 65535u);
            float _4765 = _4764.x;
            precise float _94 = _4765 * _4765;
            uint _4809 = f32tof16(_94);
            float2 _4812 = spvUnpackHalf2x16(_4713 & 65535u);
            float _4813 = _4812.x;
            precise float _95 = abs(_4765) + abs(_4813);
            float _4861 = mad(spvUnpackHalf2x16(_4612).x, 1.0f, -0.501960813999176025390625f);
            uint _4912 = (_4809 & 4294901760u) | (f32tof16(mad(_4813, _4813, spvUnpackHalf2x16(_4809 & 65535u).x)) & 65535u);
            float2 _4917 = spvUnpackHalf2x16((f32tof16(mad(spvUnpackHalf2x16(f32tof16(_4295.z)).x, _2916, _2062)) & 65535u) & 65535u);
            float _4918 = _4917.x;
            precise float _96 = spvUnpackHalf2x16((f32tof16(_95)) & 65535u).x + abs(_4918);
            float2 _4964 = spvUnpackHalf2x16(_4289);
            float _4965 = _4964.x;
            float _4966 = mad(_4861, -0.342999994754791259765625f, _4965);
            float _5116 = mad(spvUnpackHalf2x16(_4612 >> 16u).x, 1.0f, -0.501960813999176025390625f);
            precise float _97 = _3748 * spvUnpackHalf2x16((_4287 >> 16u) & 65535u).x;
            uint _5260 = f32tof16(clamp(_97, 0.0f, 1.0f)) & 65535u;
            float2 _5262 = spvUnpackHalf2x16((f32tof16(rsqrt(spvUnpackHalf2x16(((_4912 & 4294901760u) | (f32tof16(mad(_4918, _4918, spvUnpackHalf2x16(_4912 & 65535u).x)) & 65535u)) & 65535u).x)) & 65535u) & 65535u);
            float _5263 = _5262.x;
            float _98 = _5263 * _4813;
            uint _5309 = (asuint(_5116) & 4294901760u) | (f32tof16(_98));
            float _99 = _5263 * _4765;
            uint _5353 = f32tof16(_99);
            precise float _100 = _5263 * _4918;
            uint _5399 = (_4713 & 4294901760u) | (f32tof16(_100));
            uint _5579;
            uint _5580;
            uint _5581;
            if ((_1808 > spvUnpackHalf2x16((f32tof16(_96)) & 65535u).x) ? false : true)
            {
                _5579 = _5399;
                _5580 = _5309;
                _5581 = _5353;
            }
            else
            {
                uint _5416 = _5.Load(min((((_346 + 224u) >> 5u) << 2u), 2147483584u));
                bool _5418 = (_5416 >> 31u) != 0u;
                uint _5422 = min((_5418 ? HEAP_VIEW_SLOT : _5416), NULL_SLOT);
                uint _5427 = min(((_5418 ? (_5416 << 4u) : 0u) + 160u), 2147483584u) >> 2u;
                float3 _5437 = asfloat(uint3(heap_bab(_5422).Load((_5427) << 2u), heap_bab(_5422).Load((_5427 + 1u) << 2u), heap_bab(_5422).Load((_5427 + 2u) << 2u)));
                _5579 = (_5399 & 4294901760u) | (f32tof16(_5437.z));
                _5580 = (_5309 & 4294901760u) | (f32tof16(_5437.x));
                _5581 = (_5353 & 4294901760u) | (f32tof16(_5437.y));
            }
            uint _5585 = (_5580 & 65535u) | ((_5581 & 65535u) << 16u);
            uint _5589 = (((_4612 & 4294901760u) | f32tof16(clamp(mad(_5116, 1.39999997615814208984375f, _4965), 0.0f, 1.0f))) & 65535u) | ((((asuint(_4966) & 4294901760u) | f32tof16(clamp(mad(_5116, -0.711000025272369384765625f, _4966), 0.0f, 1.0f))) & 65535u) << 16u);
            uint _5591 = _5260 & 65535u;
            uint _5593 = (((asuint(_4861) & 4294901760u) | f32tof16(clamp(mad(_4861, 1.76499998569488525390625f, _4965), 0.0f, 1.0f))) & 65535u) | (_5591 << 16u);
            uint _5597 = (_3397 & 65535u) | ((_3606 & 65535u) << 16u);
            uint _5600 = (_3559 & 65535u) | (_4032 << 16u);
            uint _5604 = (_3978 & 65535u) | ((_3979 & 65535u) << 16u);
            float _101 = _877 * spvUnpackHalf2x16(_5589 & 65535u).x;
            float _102 = _877 * spvUnpackHalf2x16((_5589 >> 16u) & 65535u).x;
            uint _5701 = (f32tof16(_101)) | ((f32tof16(_102)) << 16u);
            precise float _103 = _877 * spvUnpackHalf2x16(_5593 & 65535u).x;
            precise float _104 = _877 * spvUnpackHalf2x16((_5593 >> 16u) & 65535u).x;
            uint _5798 = (f32tof16(_103)) | ((f32tof16(_104)) << 16u);
            float _105 = _877 * spvUnpackHalf2x16(_5585 & 65535u).x;
            float _106 = _877 * spvUnpackHalf2x16((_5585 >> 16u) & 65535u).x;
            uint _5895 = (f32tof16(_105)) | ((f32tof16(_106)) << 16u);
            precise float _107 = spvUnpackHalf2x16(_4287 & 65535u).x + spvUnpackHalf2x16((f32tof16(TEXCOORD_6.y)) & 65535u).x;
            float _108 = spvUnpackHalf2x16(_2504 & 65535u).x * _587;
            uint _5996 = (_2504 & 4294901760u) | (f32tof16(_108));
            float _109 = spvUnpackHalf2x16(_3977 & 65535u).x * _587;
            uint _6045 = (_3977 & 4294901760u) | (f32tof16(_109));
            precise float _110 = spvUnpackHalf2x16(_4088 & 65535u).x * _587;
            precise float _111 = spvUnpackHalf2x16((_4088 >> 16u) & 65535u).x * _587;
            uint _6142 = (f32tof16(_110)) | ((f32tof16(_111)) << 16u);
            uint _6147 = (_4614 & 65535u) | (((_4614 >> 16u) & 65535u) << 16u);
            uint _6253 = (f32tof16(mad(_587, spvUnpackHalf2x16(_5604 & 65535u).x, spvUnpackHalf2x16(_5895 & 65535u).x)) & 65535u) | ((f32tof16(mad(_587, spvUnpackHalf2x16((_5604 >> 16u) & 65535u).x, spvUnpackHalf2x16((_5895 >> 16u) & 65535u).x)) & 65535u) << 16u);
            uint _6359 = (f32tof16(mad(_587, spvUnpackHalf2x16(_5597 & 65535u).x, spvUnpackHalf2x16(_5701 & 65535u).x)) & 65535u) | ((f32tof16(mad(_587, spvUnpackHalf2x16((_5597 >> 16u) & 65535u).x, spvUnpackHalf2x16((_5701 >> 16u) & 65535u).x)) & 65535u) << 16u);
            uint _6465 = (f32tof16(mad(_587, spvUnpackHalf2x16(_5600 & 65535u).x, spvUnpackHalf2x16(_5798 & 65535u).x)) & 65535u) | ((f32tof16(mad(_587, spvUnpackHalf2x16((_5600 >> 16u) & 65535u).x, spvUnpackHalf2x16((_5798 >> 16u) & 65535u).x)) & 65535u) << 16u);
            precise float _112 = spvUnpackHalf2x16(_4083 & 65535u).x * _587;
            uint _6514 = (_4083 & 4294901760u) | (f32tof16(_112));
            precise float _113 = spvUnpackHalf2x16(((_4287 & 4294901760u) | (f32tof16(_107))) & 65535u).x * _877;
            _6835 = (_5996 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16((_4289 >> 16u) & 65535u).x, _877, spvUnpackHalf2x16(_5996 & 65535u).x)) & 65535u);
            _6836 = (f32tof16(mad(spvUnpackHalf2x16(_6147 & 65535u).x, _877, spvUnpackHalf2x16(_6142 & 65535u).x)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_6147 >> 16u) & 65535u).x, _877, spvUnpackHalf2x16((_6142 >> 16u) & 65535u).x)) & 65535u) << 16u);
            _6837 = (_6045 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(_5579 & 65535u).x, _877, spvUnpackHalf2x16(_6045 & 65535u).x)) & 65535u);
            _6838 = _6465;
            _6839 = _5260;
            _6840 = _5579;
            _6841 = (_6514 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(((_409 & 4294901760u) | (f32tof16(_113))) & 65535u).x, spvUnpackHalf2x16(_5591).x, spvUnpackHalf2x16(_6514 & 65535u).x)) & 65535u);
            _6842 = _6359;
            _6843 = _6465 >> 16u;
            _6844 = _6359 >> 16u;
            _6845 = _6253;
            _6846 = _6253 >> 16u;
        }
        uint _9064;
        uint _9065;
        uint _9066;
        uint _9067;
        uint _9068;
        uint _9069;
        uint _9070;
        uint _9071;
        uint _9072;
        uint _9073;
        uint _9074;
        uint _9075;
        uint _9076;
        uint _9077;
        if ((0.0f < TEXCOORD_7.z) ? false : true)
        {
            _9064 = _6835;
            _9065 = _6836;
            _9066 = _6837;
            _9067 = asuint(TEXCOORD_5.z);
            _9068 = asuint(TEXCOORD_5.w);
            _9069 = _682;
            _9070 = _6838;
            _9071 = _6839;
            _9072 = _6841;
            _9073 = _6842;
            _9074 = _6843;
            _9075 = _6844;
            _9076 = _6845;
            _9077 = _6846;
        }
        else
        {
            precise float _114 = TEXCOORD_5.z - TEXCOORD_5.x;
            precise float _115 = TEXCOORD_5.w - TEXCOORD_5.y;
            uint _6852 = uint(float(TEXCOORD_8.z));
            precise float _116 = clamp(mad(_2128, _114, TEXCOORD_5.x), 0.0f, 1.0f) + float((7u & _6852) & 255u);
            precise float _117 = 0.125f * _116;
            float _6861 = _117;
            precise float _118 = clamp(mad(_2128, _115, TEXCOORD_5.y), 0.0f, 1.0f) + float(_6852 >> 3u);
            precise float _119 = 0.125f * _118;
            float _6865 = _119;
            float4 _6867 = heap_tex2d(NonUniformResourceIndex(_37)).Sample(_8, float2(_6861, _6865));
            uint _7045 = f32tof16(_6867.x) | (f32tof16(_6867.y) << 16u);
            uint _7047 = f32tof16(_6867.z) | (f32tof16(_6867.w) << 16u);
            float4 _7053 = heap_tex2d(NonUniformResourceIndex(min(min((_736 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_6861, _6865));
            uint _7185 = f32tof16(_7053.z);
            uint _7187 = f32tof16(_7053.x) | (f32tof16(_7053.y) << 16u);
            float4 _7192 = heap_tex2d(NonUniformResourceIndex(min(min((_737 >> 5u), TITLE_LIMIT), NULL_SLOT))).Sample(_8, float2(_6861, _6865));
            uint _7370 = f32tof16(_7192.x) | (f32tof16(_7192.y) << 16u);
            uint _7372 = f32tof16(_7192.z) | (f32tof16(_7192.w) << 16u);
            uint _7471 = (f32tof16(mad(spvUnpackHalf2x16(_7187 & 65535u).x, _2916, _2062)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_7187 >> 16u) & 65535u).x, _2916, _2062)) & 65535u) << 16u);
            float2 _7524 = spvUnpackHalf2x16((_7471 >> 16u) & 65535u);
            float _7525 = _7524.x;
            precise float _127 = _7525 * _7525;
            uint _7569 = f32tof16(_127);
            float _7572 = mad(spvUnpackHalf2x16(_7370).x, 1.0f, -0.501960813999176025390625f);
            precise float _128 = _3748 * spvUnpackHalf2x16((_7045 >> 16u) & 65535u).x;
            float2 _7624 = spvUnpackHalf2x16(_7471 & 65535u);
            float _7625 = _7624.x;
            uint _7675 = (_7569 & 4294901760u) | (f32tof16(mad(_7625, _7625, spvUnpackHalf2x16(_7569 & 65535u).x)) & 65535u);
            float2 _7676 = spvUnpackHalf2x16(_7047);
            float _7677 = _7676.x;
            float2 _7680 = spvUnpackHalf2x16(((_7187 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(_7185 & 65535u).x, _2916, _2062)) & 65535u)) & 65535u);
            float _7681 = _7680.x;
            uint _7828 = (_7185 & 4294901760u) | (f32tof16(rsqrt(spvUnpackHalf2x16(((_7675 & 4294901760u) | (f32tof16(mad(_7681, _7681, spvUnpackHalf2x16(_7675 & 65535u).x)) & 65535u)) & 65535u).x)) & 65535u);
            float _7832 = mad(spvUnpackHalf2x16(_7370 >> 16u).x, 1.0f, -0.501960813999176025390625f);
            precise float _129 = abs(_7525) + abs(_7625);
            uint _7879 = f32tof16(_129);
            precise float _130 = spvUnpackHalf2x16(_7879 & 65535u).x + abs(_7681);
            float2 _8025 = spvUnpackHalf2x16(_7828 & 65535u);
            float _8026 = _8025.x;
            precise float _131 = _8026 * _7625;
            uint _8072 = (asuint(_7832) & 4294901760u) | (f32tof16(_131));
            precise float _132 = _8026 * _7525;
            uint _8116 = f32tof16(_132);
            float _133 = _8026 * _7681;
            uint _8162 = (_7047 & 4294901760u) | (f32tof16(_133));
            uint _8342;
            uint _8343;
            uint _8344;
            if ((_1808 > spvUnpackHalf2x16(((_6840 & 4294901760u) | (f32tof16(_130))) & 65535u).x) ? false : true)
            {
                _8342 = _8162;
                _8343 = _8072;
                _8344 = _8116;
            }
            else
            {
                uint _8179 = _5.Load(min((((_346 + 224u) >> 5u) << 2u), 2147483584u));
                bool _8181 = (_8179 >> 31u) != 0u;
                uint _8185 = min((_8181 ? HEAP_VIEW_SLOT : _8179), NULL_SLOT);
                uint _8190 = min(((_8181 ? (_8179 << 4u) : 0u) + 160u), 2147483584u) >> 2u;
                float3 _8200 = asfloat(uint3(heap_bab(_8185).Load((_8190) << 2u), heap_bab(_8185).Load((_8190 + 1u) << 2u), heap_bab(_8185).Load((_8190 + 2u) << 2u)));
                _8342 = (_8162 & 4294901760u) | (f32tof16(_8200.z));
                _8343 = (_8072 & 4294901760u) | (f32tof16(_8200.x));
                _8344 = (_8116 & 4294901760u) | (f32tof16(_8200.y));
            }
            uint _8348 = (((_736 & 4294901760u) | f32tof16(clamp(mad(_7832, 1.39999997615814208984375f, _7677), 0.0f, 1.0f))) & 65535u) | ((((_7879 & 4294901760u) | f32tof16(clamp(mad(_7832, -0.711000025272369384765625f, mad(_7572, -0.342999994754791259765625f, _7677)), 0.0f, 1.0f))) & 65535u) << 16u);
            uint _8352 = (_6842 & 65535u) | ((_6844 & 65535u) << 16u);
            precise float _134 = spvUnpackHalf2x16(_7045 & 65535u).x + spvUnpackHalf2x16(_2188 & 65535u).x;
            uint _8404 = (_7045 & 4294901760u) | (f32tof16(_134));
            uint _8406 = (f32tof16(clamp(_128, 0.0f, 1.0f)) & 65535u) & 65535u;
            uint _8408 = (((asuint(_7572) & 4294901760u) | f32tof16(clamp(mad(_7572, 1.76499998569488525390625f, _7677), 0.0f, 1.0f))) & 65535u) | (_8406 << 16u);
            uint _8412 = (_6838 & 65535u) | ((_6843 & 65535u) << 16u);
            uint _8416 = (_8343 & 65535u) | ((_8344 & 65535u) << 16u);
            uint _8522 = (f32tof16(mad(_1047, spvUnpackHalf2x16(_8348 & 65535u).x, spvUnpackHalf2x16(_8352 & 65535u).x)) & 65535u) | ((f32tof16(mad(_1047, spvUnpackHalf2x16((_8348 >> 16u) & 65535u).x, spvUnpackHalf2x16((_8352 >> 16u) & 65535u).x)) & 65535u) << 16u);
            uint _8526 = (_6845 & 65535u) | ((_6846 & 65535u) << 16u);
            precise float _135 = spvUnpackHalf2x16(_8404 & 65535u).x * _1047;
            uint _8681 = (f32tof16(mad(_1047, spvUnpackHalf2x16(_8408 & 65535u).x, spvUnpackHalf2x16(_8412 & 65535u).x)) & 65535u) | ((f32tof16(mad(_1047, spvUnpackHalf2x16((_8408 >> 16u) & 65535u).x, spvUnpackHalf2x16((_8412 >> 16u) & 65535u).x)) & 65535u) << 16u);
            uint _8686 = (_7372 & 65535u) | (((_7372 >> 16u) & 65535u) << 16u);
            uint _8793 = (f32tof16(mad(_1047, spvUnpackHalf2x16(_8416 & 65535u).x, spvUnpackHalf2x16(_8526 & 65535u).x)) & 65535u) | ((f32tof16(mad(_1047, spvUnpackHalf2x16((_8416 >> 16u) & 65535u).x, spvUnpackHalf2x16((_8526 >> 16u) & 65535u).x)) & 65535u) << 16u);
            _9064 = (_6835 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16((_7047 >> 16u) & 65535u).x, _1047, spvUnpackHalf2x16(_6835 & 65535u).x)) & 65535u);
            _9065 = (f32tof16(mad(spvUnpackHalf2x16(_8686 & 65535u).x, _1047, spvUnpackHalf2x16(_6836 & 65535u).x)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_8686 >> 16u) & 65535u).x, _1047, spvUnpackHalf2x16((_6836 >> 16u) & 65535u).x)) & 65535u) << 16u);
            _9066 = (_6837 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(_8342 & 65535u).x, _1047, spvUnpackHalf2x16(_6837 & 65535u).x)) & 65535u);
            _9067 = _8686;
            _9068 = _8416;
            _9069 = _8344;
            _9070 = _8681;
            _9071 = _7828;
            _9072 = (_6841 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(((_8404 & 4294901760u) | (f32tof16(_135))) & 65535u).x, spvUnpackHalf2x16(_8406).x, spvUnpackHalf2x16(_6841 & 65535u).x)) & 65535u);
            _9073 = _8522;
            _9074 = _8681 >> 16u;
            _9075 = _8522 >> 16u;
            _9076 = _8793;
            _9077 = _8793 >> 16u;
        }
        float2 _9079 = spvUnpackHalf2x16(_9074 & 65535u);
        float _9080 = _9079.x;
        precise float _136 = _1808 + _9080;
        uint _9126 = (_727 & 4294901760u) | (f32tof16(_136));
        float _9127 = floor(gl_FragCoord.x);
        float _9128 = floor(gl_FragCoord.y);
        float _137 = rcp(spvUnpackHalf2x16(_9126 & 65535u).x);
        precise float _138 = 0.3333333432674407958984375f * _9127;
        float _9224 = _138;
        precise float _139 = 0.3333333432674407958984375f * _9128;
        float _9226 = _139;
        uint _9271 = (_533 & 4294901760u) | (f32tof16(asfloat(_533)) & 65535u);
        uint _9280 = _5.Load(min((((_413 + 6080u) >> 5u) << 2u), 2147483584u));
        bool _9282 = (_9280 >> 31u) != 0u;
        uint _9285 = _9282 ? (_9280 << 4u) : 0u;
        uint _9286 = min((_9282 ? HEAP_VIEW_SLOT : _9280), NULL_SLOT);
        uint _9291 = min((_9285 + 32u), 2147483584u) >> 2u;
        float4 _9304 = asfloat(uint4(heap_bab(_9286).Load((_9291) << 2u), heap_bab(_9286).Load((_9291 + 1u) << 2u), heap_bab(_9286).Load((_9291 + 2u) << 2u), heap_bab(_9286).Load((_9291 + 3u) << 2u)));
        precise float _140 = (-0.0f) - _9224;
        uint _9316 = min((_9285 + 48u), 2147483584u) >> 2u;
        float2 _9323 = asfloat(uint2(heap_bab(_9286).Load((_9316) << 2u), heap_bab(_9286).Load((_9316 + 1u) << 2u)));
        precise float _141 = _9080 - spvUnpackHalf2x16(_9271 & 65535u).x;
        precise float _142 = spvUnpackHalf2x16(_9072 & 65535u).x * spvUnpackHalf2x16(((_9126 & 4294901760u) | (f32tof16(_137))) & 65535u).x;
        uint _9427 = (_9271 & 4294901760u) | (f32tof16(_142));
        float _9429 = frac(abs(_9224));
        float _9431 = (_9429 >= 1.0f) ? 0.999999940395355224609375f : _9429;
        uint _9440 = _5.Load(min((((_413 + 1760u) >> 5u) << 2u), 2147483584u));
        bool _9442 = (_9440 >> 31u) != 0u;
        uint _9445 = min((_9442 ? HEAP_VIEW_SLOT : _9440), NULL_SLOT);
        uint _9456 = _9442 ? (_9440 << 4u) : _6.Load(min((min(_9440, 2097151u) << 2u), 2147483584u));
        uint _9457 = 1520u + _9456;
        precise float _143 = 0.15915493667125701904296875f * TEXCOORD_2.y;
        uint _9471 = (_9076 & 65535u) | ((_9077 & 65535u) << 16u);
        uint _9475 = (_9073 & 65535u) | ((_9075 & 65535u) << 16u);
        precise float _144 = (-0.0f) - _9431;
        float _9476 = (_9224 >= _140) ? _9431 : _144;
        precise float _145 = (-0.0f) - _9226;
        uint _9479 = _9065 >> 16u;
        precise float _146 = 3.0f * _9476;
        precise float _147 = (-0.0f) - trunc(_143);
        float _9482 = mad(TEXCOORD_2.y, 0.15915493667125701904296875f, _147);
        float _9484 = frac(abs(_9226));
        float _9486 = (_9484 >= 1.0f) ? 0.999999940395355224609375f : _9484;
        uint _9577 = (((_9069 & 4294901760u) | (f32tof16(_9304.x))) & 65535u) | ((f32tof16(_9304.y)) << 16u);
        precise float _148 = _9482 - round(_9482);
        float _9580 = (_9482 == 0.0f) ? _9482 : _148;
        precise float _149 = _9580 * 6.283185482025146484375f;
        float _9582 = abs(_9580);
        uint _9585 = asuint((_9582 == 0.5f) ? 0.0f : sin(_149));
        precise float _150 = (-0.0f) - _9486;
        uint _9635 = asuint((_9582 == 0.25f) ? 0.0f : cos(_149));
        precise float _151 = TEXCOORD_2.x - _9323.x;
        uint _9681 = (_9585 & 4294901760u) | (f32tof16((_9582 == 0.5f) ? 0.0f : sin(_149)) & 65535u);
        uint _9729 = (_9071 & 4294901760u) | f32tof16(clamp(mad(_151, _9323.y, 0.0f), 0.0f, 1.0f));
        float _152 = spvUnpackHalf2x16(_9577 & 65535u).x + _2062;
        float _153 = spvUnpackHalf2x16((_9577 >> 16u) & 65535u).x + _2062;
        uint _9826 = (f32tof16(_152)) | ((f32tof16(_153)) << 16u);
        precise float _154 = 1.0f - COLOR_1.w;
        uint _9872 = heap_bab(_9445).Load(min(((_9457 < _9456) ? 1520u : _9457), 2147483584u)) + uint(int(mad(9.0f, (_9226 >= _145) ? _9486 : _150, _146)));
        float2 _9878 = spvUnpackHalf2x16(_9729 & 65535u);
        float _9879 = _9878.x;
        uint _9975 = (f32tof16(mad(spvUnpackHalf2x16(_9826 & 65535u).x, _9879, _584)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_9826 >> 16u) & 65535u).x, _9879, _584)) & 65535u) << 16u);
        uint _9977 = ((_9635 & 4294901760u) | (f32tof16((_9582 == 0.25f) ? 0.0f : cos(_149)) & 65535u)) & 65535u;
        uint _9979 = (_9681 & 65535u) | (_9977 << 16u);
        precise float _155 = _2062 + spvUnpackHalf2x16(((_2188 & 4294901760u) | (f32tof16(_9304.z))) & 65535u).x;
        uint _10028 = (_9681 & 4294901760u) | (f32tof16(_155));
        uint _10032 = uint((954437177ull * uint64_t(_9872)) >> 32ull);
        uint _10035 = _9977 | (((32768u ^ _9681) & 65535u) << 16u);
        float2 _10037 = spvUnpackHalf2x16(_9471 & 65535u);
        float _10038 = _10037.x;
        float _156 = _10038 * spvUnpackHalf2x16(_9979 & 65535u).x;
        float2 _10088 = spvUnpackHalf2x16((_9471 >> 16u) & 65535u);
        float _10089 = _10088.x;
        float _157 = _10089 * spvUnpackHalf2x16((_9979 >> 16u) & 65535u).x;
        uint _10139 = (f32tof16(_156)) | ((f32tof16(_157)) << 16u);
        uint _10189 = (_10028 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(_10028 & 65535u).x, _9879, _584)) & 65535u);
        float _158 = _10038 * spvUnpackHalf2x16(_10035 & 65535u).x;
        float _159 = _10089 * spvUnpackHalf2x16((_10035 >> 16u) & 65535u).x;
        uint _10286 = (f32tof16(_158)) | ((f32tof16(_159)) << 16u);
        float _160 = spvUnpackHalf2x16(_9475 & 65535u).x * spvUnpackHalf2x16(_9975 & 65535u).x;
        float _161 = spvUnpackHalf2x16((_9475 >> 16u) & 65535u).x * spvUnpackHalf2x16((_9975 >> 16u) & 65535u).x;
        uint _10390 = (f32tof16(_160)) | ((f32tof16(_161)) << 16u);
        float _162 = spvUnpackHalf2x16(_10139 & 65535u).x + spvUnpackHalf2x16((_10139 >> 16u) & 65535u).x;
        uint _10441 = f32tof16(_162);
        uint _10442 = _10032 >> 1u;
        float _163 = spvUnpackHalf2x16(_10189 & 65535u).x * spvUnpackHalf2x16(_9070 & 65535u).x;
        uint _10494 = (_9475 & 4294901760u) | (f32tof16(_163));
        float2 _10496 = spvUnpackHalf2x16(((_9067 & 4294901760u) | (f32tof16(clamp(_141, 0.0f, 1.0f)) & 65535u)) & 65535u);
        float _10497 = _10496.x;
        precise float _164 = _10497 + _10497;
        uint _10588 = (_10032 & 4294901760u) | (f32tof16(_9304.w));
        float _165 = spvUnpackHalf2x16(_10286 & 65535u).x + spvUnpackHalf2x16((_10286 >> 16u) & 65535u).x;
        uint _10639 = f32tof16(_165);
        uint _10642 = _10390 >> 16u;
        float _10647 = mad(spvUnpackHalf2x16((_9068 & 4294901760u) | (f32tof16(asfloat(_513)) & 65535u)).x, spvUnpackHalf2x16((_10189 & 4294901760u) | (f32tof16(_164))).x, _874);
        uint _10700 = (_9479 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(_10588 & 65535u).x, _9879, spvUnpackHalf2x16(_9479 & 65535u).x)) & 65535u);
        uint _10708 = _9872 - ((_10442 << 3u) + _10442);
        bool _10709 = 0u != _10708;
        uint _10718 = _10709 ? ((407331666u >> ((_10709 ? (28u & (_10709 ? ((_10708 << 2u) + 28u) : 1063675494u)) : 1063675494u) & 31u)) & 15u) : 1063675494u;
        float _10721 = asfloat(_10718);
        float _10722 = _10709 ? float(_10718 & 255u) : _10721;
        precise float _166 = 0.100000001490116119384765625f * _10722;
        precise float _167 = 1.0f - (_10709 ? (_166) : _10721);
        precise float _168 = _10647 * _154;
        bool _10730 = _167 > (_168);
        bool _10731 = _10730 ? false : _1378;
        bool _10732 = IsHelperLane();
        uint _10735 = uint(_10731 && (!_10732));
        if (((((_10735 | QuadReadLaneAt(_10735, 0u)) | QuadReadLaneAt(_10735, 1u)) | QuadReadLaneAt(_10735, 2u)) | QuadReadLaneAt(_10735, 3u)) != 0u)
        {
            uint _12148;
            uint _12149;
            uint _12150;
            uint _12151;
            uint _12152;
            uint _12153;
            uint _12154;
            uint _12155;
            uint _12156;
            if ((0.0f < _522) ? false : true)
            {
                _12148 = _523;
                _12149 = _351;
                _12150 = asuint(TEXCOORD_2.z);
                _12151 = asuint(TEXCOORD_2.w);
                _12152 = _9427;
                _12153 = _10700;
                _12154 = _10441;
                _12155 = _10639;
                _12156 = _9066;
            }
            else
            {
                uint _10761 = (_10639 & 65535u) | ((_10441 & 65535u) << 16u);
                precise float _169 = spvUnpackHalf2x16(_10700 & 65535u).x * spvUnpackHalf2x16(17408u).x;
                uint _10858 = (_10700 & 4294901760u) | (f32tof16(clamp(_169, 0.0f, 1.0f)) & 65535u);
                float4 _10874 = heap_tex2d(min(_5.Load(min((((_346 + 192u) >> 5u) << 2u), 2147483584u)), NULL_SLOT)).SampleLevel(_9, float2(TEXCOORD_2.z, TEXCOORD_2.w), 0.0f);
                uint _10964 = f32tof16(_10874.x) | (f32tof16(_10874.y) << 16u);
                uint _10965 = _411 + 48u;
                uint _10966 = _10965 + _436;
                uint _10974 = heap_bab(_440).Load(min(((_10966 < _436) ? _10965 : _10966), 2147483584u));
                uint _10975 = _411 + 52u;
                uint _10976 = _10975 + _436;
                uint _10984 = heap_bab(_440).Load(min(((_10976 < _436) ? _10975 : _10976), 2147483584u));
                uint _10985 = 65535u & _10964;
                uint _10986 = _10964 >> 16u;
                uint _11076 = (_10974 & 4294901760u) | (f32tof16(asfloat(_10974)) & 65535u);
                float _170 = ddx(spvUnpackHalf2x16(_10985).x);
                float _171 = ddy(spvUnpackHalf2x16(_10985).x);
                float2 _11187 = spvUnpackHalf2x16(((_523 & 4294901760u) | (f32tof16(_522))) & 65535u);
                float _11188 = _11187.x;
                precise float _172 = spvUnpackHalf2x16(_10985).x * _11188;
                precise float _173 = spvUnpackHalf2x16(_10986 & 65535u).x * _11188;
                uint _11281 = (f32tof16(_172)) | ((f32tof16(_173)) << 16u);
                float _174 = ddy(spvUnpackHalf2x16(_10986 & 65535u).x);
                uint _11334 = (f32tof16(_171) & 65535u) | ((f32tof16(_174)) << 16u);
                float _175 = ddx(spvUnpackHalf2x16(_10986 & 65535u).x);
                uint _11384 = (f32tof16(_170) & 65535u) | ((f32tof16(_175)) << 16u);
                float2 _11389 = spvUnpackHalf2x16(_10858 & 65535u);
                float _11390 = _11389.x;
                precise float _176 = spvUnpackHalf2x16(_11281 & 65535u).x * _11390;
                precise float _177 = spvUnpackHalf2x16((_11281 >> 16u) & 65535u).x * _11390;
                uint _11484 = (f32tof16(_176)) | ((f32tof16(_177)) << 16u);
                float _178 = spvUnpackHalf2x16(_11384 & 65535u).x + spvUnpackHalf2x16(_11334 & 65535u).x;
                float _179 = spvUnpackHalf2x16((_11384 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11334 >> 16u) & 65535u).x;
                uint _11588 = (f32tof16(_178)) | ((f32tof16(_179)) << 16u);
                precise float _180 = spvUnpackHalf2x16(_11484 & 65535u).x - spvUnpackHalf2x16((_11484 >> 16u) & 65535u).x;
                float2 _11644 = spvUnpackHalf2x16(((_10984 & 4294901760u) | (f32tof16(asfloat(_10984)) & 65535u)) & 65535u);
                float _11645 = _11644.x;
                uint _11748 = (f32tof16(mad(spvUnpackHalf2x16(_11588 & 65535u).x, _11645, spvUnpackHalf2x16(_10761 & 65535u).x)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_11588 >> 16u) & 65535u).x, _11645, spvUnpackHalf2x16((_10761 >> 16u) & 65535u).x)) & 65535u) << 16u);
                float2 _11807 = spvUnpackHalf2x16((_11748 >> 16u) & 65535u);
                float _11808 = _11807.x;
                float _181 = _11808 * _11808;
                uint _11852 = f32tof16(_181);
                float2 _11854 = spvUnpackHalf2x16(_11748 & 65535u);
                float _11855 = _11854.x;
                uint _11905 = (_11852 & 4294901760u) | (f32tof16(mad(_11855, _11855, spvUnpackHalf2x16(_11852 & 65535u).x)) & 65535u);
                float2 _11907 = spvUnpackHalf2x16(_9066 & 65535u);
                float _11908 = _11907.x;
                uint _12008 = (_10858 & 4294901760u) | (f32tof16(rsqrt(spvUnpackHalf2x16(((_11905 & 4294901760u) | (f32tof16(mad(_11908, _11908, spvUnpackHalf2x16(_11905 & 65535u).x)) & 65535u)) & 65535u).x)) & 65535u);
                float2 _12010 = spvUnpackHalf2x16(_12008 & 65535u);
                float _12011 = _12010.x;
                float _182 = _12011 * _11808;
                float _183 = _12011 * _11855;
                float _184 = _12011 * _11908;
                _12148 = _11484;
                _12149 = _11748;
                _12150 = _10964;
                _12151 = _11076;
                _12152 = (_9427 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16((f32tof16(_180)) & 65535u).x, spvUnpackHalf2x16(_11076 & 65535u).x, spvUnpackHalf2x16(_9427 & 65535u).x)) & 65535u);
                _12153 = _12008;
                _12154 = f32tof16(_182);
                _12155 = (_11588 & 4294901760u) | (f32tof16(_183));
                _12156 = (_9066 & 4294901760u) | (f32tof16(_184));
            }
            uint _12667;
            uint _12668;
            uint _12669;
            uint _12670;
            uint _12671;
            uint _12672;
            if ((16777215u < _448) ? (_10730 || _1377) : true)
            {
                _12667 = _448;
                _12668 = _12148;
                _12669 = _12149;
                _12670 = _10390;
                _12671 = _10494;
                _12672 = _10642;
            }
            else
            {
                float _12167 = mad(spvUnpackHalf2x16(_10390).x, 0.2125000059604644775390625f, mad(spvUnpackHalf2x16(_10642).x, 0.7153999805450439453125f, 0.0f));
                uint _12213 = (_759 & 4294901760u) | (f32tof16(COLOR_1.z));
                uint _12261 = (asuint(_12167) & 4294901760u) | f32tof16(mad(spvUnpackHalf2x16(_10494).x, 0.07209999859333038330078125f, _12167));
                float2 _12308 = spvUnpackHalf2x16(_12261 & 65535u);
                float _12309 = _12308.x;
                float2 _12314 = spvUnpackHalf2x16(_10494 & 65535u);
                float _12315 = _12314.x;
                float _185 = (-0.0f) - _12315;
                float2 _12367 = spvUnpackHalf2x16(_9064 & 65535u);
                float _12368 = _12367.x;
                uint _12461 = (((_762 & 4294901760u) | (f32tof16(COLOR_1.x))) & 65535u) | ((f32tof16(COLOR_1.y)) << 16u);
                float2 _12466 = spvUnpackHalf2x16(_10390 & 65535u);
                float _12467 = _12466.x;
                float _186 = (-0.0f) - _12467;
                float2 _12518 = spvUnpackHalf2x16(_10642 & 65535u);
                float _12519 = _12518.x;
                float _187 = (-0.0f) - _12519;
                uint _12566 = (f32tof16(mad(_12309, spvUnpackHalf2x16(_12461 & 65535u).x, _186)) & 65535u) | ((f32tof16(mad(_12309, spvUnpackHalf2x16((_12461 >> 16u) & 65535u).x, _187)) & 65535u) << 16u);
                uint _12665 = (f32tof16(mad(spvUnpackHalf2x16(_12566 & 65535u).x, _12368, _12467)) & 65535u) | ((f32tof16(mad(spvUnpackHalf2x16((_12566 >> 16u) & 65535u).x, _12368, _12519)) & 65535u) << 16u);
                _12667 = _12261;
                _12668 = _12566;
                _12669 = _12461;
                _12670 = _12665;
                _12671 = (_10494 & 4294901760u) | (f32tof16(mad(spvUnpackHalf2x16(((_12213 & 4294901760u) | (f32tof16(mad(_12309, spvUnpackHalf2x16(_12213 & 65535u).x, _185)) & 65535u)) & 65535u).x, _12368, _12315)) & 65535u);
                _12672 = _12665 >> 16u;
            }
            float2 _12674 = spvUnpackHalf2x16(_12154);
            float _12675 = _12674.x;
            float2 _12677 = spvUnpackHalf2x16(_12155);
            float _12678 = _12677.x;
            float _12681 = asfloat(_12667);
            float _188 = rcp(_10731 ? mad(_10731 ? mad(abs(_12675), 1.0f, abs(_12678)) : _12681, 1.0f, abs(spvUnpackHalf2x16(_12156).x)) : _12681);
            float _12698 = asfloat(_12150);
            float _12699 = _10731 ? _188 : _12698;
            float _12706 = _10731 ? mad(_12699, _12678, 0.0f) : asfloat(_12151);
            float _12709 = _10731 ? mad(_12699, _12675, 0.0f) : _12698;
            bool _12716 = (_874 >= spvUnpackHalf2x16(_12156 & 65535u).x) && _10731;
            float _189 = 1.0f - abs(_12706);
            float _12719 = _12716 ? _189 : asfloat(_12153);
            float _190 = 1.0f - abs(_12709);
            float _12722 = _12716 ? _190 : asfloat(_12670);
            float _12727 = asfloat(_12716 ? (((0.0f <= _12706) && _12716) ? 1065353216u : 3212836864u) : asuint(_12706));
            float _191 = _12722 * _12727;
            float _12736 = asfloat(_12716 ? (((0.0f <= _12709) && _12716) ? 1065353216u : 3212836864u) : asuint(_12709));
            float _192 = _12719 * _12736;
            uint _12750 = _5.Load(min((((_346 + 128u) >> 5u) << 2u), 2147483584u));
            bool _12752 = (_12750 >> 31u) != 0u;
            uint _12755 = min((_12752 ? HEAP_VIEW_SLOT : _12750), NULL_SLOT);
            uint _12766 = _12752 ? (_12750 << 4u) : _6.Load(min((min(_12750, 2097151u) << 2u), 2147483584u));
            uint _12767 = 8u + _12766;
            uint _12775 = 12u + _12766;
            uint _12786 = 1324u + _9456;
            float _12793 = asfloat(heap_bab(_9445).Load(min(((_12786 < _9456) ? 1324u : _12786), 2147483584u)));
            uint _12794 = 68u + _12766;
            uint _12802 = 72u + _12766;
            precise float _193 = 1.0f / (_10731 ? mad(spvUnpackHalf2x16(_12152).x, TEXCOORD_7.w, TEXCOORD_2.x) : TEXCOORD_7.w);
            precise float _194 = asfloat(heap_bab(_12755).Load(min(((_12775 < _12766) ? 12u : _12775), 2147483584u))) + 1.0f;
            float _195 = rcp(TEXCOORD_1.w);
            float _12818 = _10731 ? _195 : asfloat(_12154);
            precise float _196 = (-0.0f) - asfloat(heap_bab(_12755).Load(min(((_12767 < _12766) ? 8u : _12767), 2147483584u)));
            float _12820 = _10731 ? mad(_196, _10731 ? _193 : TEXCOORD_7.w, _10731 ? _194 : TEXCOORD_2.x) : TEXCOORD_2.x;
            precise float _197 = _12793 * _12820;
            float _12825 = _10731 ? (_197) : gl_BaryCoordEXT.z;
            float _198 = (-0.0f) - gl_FragCoord.x;
            float _12830 = asfloat(_12669);
            float _199 = (-0.0f) - gl_FragCoord.y;
            uint _12839 = asuint(_12825) | asuint(gl_FragCoord.z);
            bool _12849 = !_10731;
            demote_cond(_12849);
            gl_FragDepth = _10731 ? (((_12839 & 2147483647u) == 0u) ? asfloat(_12839) : min(_12825, gl_FragCoord.z)) : TEXCOORD_1.y;
            demote_cond(_12849);
            SV_Target.x = _10731 ? spvUnpackHalf2x16(_12670 & 65535u).x : _12681;
            SV_Target.y = _10731 ? spvUnpackHalf2x16(_12672 & 65535u).x : asfloat(_12668);
            SV_Target.z = _10731 ? spvUnpackHalf2x16(_12671 & 65535u).x : asfloat(_12671);
            SV_Target.w = _10731 ? spvUnpackHalf2x16(_9065 & 65535u).x : TEXCOORD_1.x;
            demote_cond(_12849);
            SV_Target_1.x = _10731 ? mad(_12716 ? (_191) : _12727, 0.5f, 0.5f) : asfloat(_9064);
            SV_Target_1.y = _10731 ? mad(_12716 ? (_192) : _12736, 0.5f, 0.5f) : TEXCOORD_2.x;
            SV_Target_1.z = mad(spvUnpackHalf2x16(_10588).x, spvUnpackHalf2x16(_9729).x, spvUnpackHalf2x16(_9479).x);
            SV_Target_1.w = asfloat(_10731 ? 0u : _12155);
            demote_cond(_12849);
            SV_Target_2.x = _10731 ? mad(asfloat(heap_bab(_12755).Load(min(((_12794 < _12766) ? 68u : _12794), 2147483584u))), 0.5f, _10731 ? mad(TEXCOORD_1.x, _12818, _198) : _12830) : _12830;
            SV_Target_2.y = _10731 ? mad(asfloat(heap_bab(_12755).Load(min(((_12802 < _12766) ? 72u : _12802), 2147483584u))), 0.5f, _10731 ? mad(TEXCOORD_1.y, _12818, _199) : TEXCOORD_1.w) : TEXCOORD_1.w;
            return;
        }
        _10748 = _10731;
    }
    else
    {
        _10748 = _1378;
    }
    demote_cond(!_10748);
}

SPIRV_Cross_Output main(SPIRV_Cross_Input stage_input)
{
    gl_FragCoord = stage_input.gl_FragCoord;
    gl_FragCoord.w = 1.0 / gl_FragCoord.w;
    gl_BaryCoordEXT = stage_input.gl_BaryCoordEXT;
    TEXCOORD_1 = stage_input.TEXCOORD_1;
    COLOR_1 = stage_input.COLOR_1;
    TEXCOORD_2 = stage_input.TEXCOORD_2;
    TEXCOORD_3 = stage_input.TEXCOORD_3;
    TEXCOORD_4 = stage_input.TEXCOORD_4;
    TEXCOORD_5 = stage_input.TEXCOORD_5;
    TEXCOORD_6 = stage_input.TEXCOORD_6;
    TEXCOORD_7 = stage_input.TEXCOORD_7;
    TEXCOORD_8 = stage_input.TEXCOORD_8;
    TEXCOORD_9 = stage_input.TEXCOORD_9;
    frag_main();
    SPIRV_Cross_Output stage_output;
    stage_output.gl_FragDepth = gl_FragDepth;
    stage_output.SV_Target = SV_Target;
    stage_output.SV_Target_1 = SV_Target_1;
    stage_output.SV_Target_2 = SV_Target_2;
    return stage_output;
}
