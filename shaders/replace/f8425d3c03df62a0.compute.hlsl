// f8425d3c03df62a0, compute: Tier 1 program 2 (0.151 ms/frame in the
// 2026-12-06 1559 gpu-times log). [numthreads(16, 16, 1)], no WaveSize
// in the translation. What the values mean is not read here; the
// arithmetic is the translation's, which is the console's.
//
// The code: the translation decompiled in two steps (dxil-spirv, then
// SPIRV-Cross; no SPIR-V change was needed). Bindings restored as the
// translation makes them: user data b0 space0, 8 dwords, of which only
// dword 4 is read, as a view table's base (through t252); t252 space1
// only, no t253, no samplers; heap views typed as the translation's
// handles (ByteAddressBuffer, RWBuffer<uint4>). Groupshared 4,096 uint
// and both barriers (mode 11) are the translation's, untouched.
//
// One change from the translation, bit-identical outside NaN payloads:
// the 208 manual round-to-nearest-even float-to-half sequences (about
// 35 integer ops each: exponent/mantissa surgery with the 939524096
// marker and overflow to 31744, never the saturating 31743) become
// f32tof16(). Checked in software against IEEE round-to-nearest-even
// over 336,144 values including a subnormal and threshold sweep: the
// only differences are NaN payloads, which the manual sequence keeps
// shifted and f32tof16 canonicalizes. 204 sites pack a pair of halves
// into one uint, 4 stand alone. The 289 half-to-float unpacks stay.
//
// Second, also bit-identical: the table slots at dword offsets 64, 0
// and 32 from the user-data base were each read four times through
// t252; each is read once now (tbl_64, tbl_0, tbl_32), 12 sites
// substituted. The loads run unconditionally; an out-of-bounds
// ByteAddressBuffer load returns 0 and cannot fault.
//
// Not established: the decompile is taken to compute what the translation
// computes; results were not compared by running either. Compiled
// barrier count and mode (2, mode 11), groupshared size, typed-buffer
// loads (12) and stores (4) and half unpacks (289) match the
// translation; handle creations match (14); rawBufferLoad is below the
// translation's count after the dedup. No pipeline was made offline;
// bindings compared with the translation's (cb0 8 dwords, t252 space1,
// numthreads 16,16,1). Picture gate and gpu-times A/B are Drake's, per
// TIER1-PLAN.md Step 4.

#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
// The constant views the program's translation reads through root SRVs of its own, read so in the direct form
// (tools/direct_views.py; register, root parameter of the table, entry, end of the bytes read).
LARP_DIRECT_VIEW(128, 0, 3, 32);

static uint _114;

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

ByteAddressBuffer _18 : register(t252, space1);   // the tables' lists of view slots

ByteAddressBuffer heap_bab(uint i) { ByteAddressBuffer r = ResourceDescriptorHeap[i]; return r; }
RWBuffer<uint4> heap_rwbuf4(uint i) { RWBuffer<uint4> r = ResourceDescriptorHeap[i]; return r; }

static uint3 gl_WorkGroupID;
static uint3 gl_LocalInvocationID;
struct SPIRV_Cross_Input
{
    uint3 gl_WorkGroupID : SV_GroupID;
    uint3 gl_LocalInvocationID : SV_GroupThreadID;
};

groupshared uint _29[4096];

uint spvPackHalf2x16(float2 value)
{
    uint2 Packed = f32tof16(value);
    return Packed.x | (Packed.y << 16);
}

float2 spvUnpackHalf2x16(uint value)
{
    return f16tof32(uint2(value & 0xffff, value >> 16));
}

void comp_main()
{
    uint4 _49 = ud[1];
    uint _50 = _49.x;
    uint tbl_64 = min(_18.Load(min((((_50 + 64u) >> 5u) << 2u), 2147483584u)), NULL_SLOT);
    uint tbl_0 = min(_18.Load(min(((_50 >> 5u) << 2u), 2147483584u)), NULL_SLOT);
    uint tbl_32 = min(_18.Load(min((((_50 + 32u) >> 5u) << 2u), 2147483584u)), NULL_SLOT);
    uint _64 = LARP_DIRECT_WORD(128, _18.Load(min((((_50 + 96u) >> 5u) << 2u), 2147483584u)));
    bool _68 = (_64 >> 31u) != 0u;
    uint _73 = _68 ? (_64 << 4u) : 0u;
    uint _74 = min((_68 ? HEAP_VIEW_SLOT : _64), NULL_SLOT);
    uint _81 = min((_73 + 16u), 2147483584u) >> 2u;
    float4 _95 = asfloat(uint4(LARP_DIRECT_OR(128, heap_bab(_74)).Load((_81) << 2u), LARP_DIRECT_OR(128, heap_bab(_74)).Load((_81 + 1u) << 2u), LARP_DIRECT_OR(128, heap_bab(_74)).Load((_81 + 2u) << 2u), LARP_DIRECT_OR(128, heap_bab(_74)).Load((_81 + 3u) << 2u)));
    uint _97 = asuint(_95.x);
    uint _99 = asuint(_95.y);
    uint _101 = asuint(_95.z);
    uint _104 = asuint(_95.w) << 8u;
    uint _106 = _104 + 256u;
    uint _109 = (_106 < _99) ? _106 : _99;
    uint _10918;
    uint _10919;
    uint _10920;
    uint _10921;
    uint _10922;
    uint _10923;
    uint _10924;
    uint _10925;
    uint _10926;
    uint _10927;
    uint _10928;
    uint _10929;
    uint _10930;
    uint _10931;
    uint _10932;
    uint _10933;
    uint _10934;
    uint _10935;
    if (_104 >= _109)
    {
        _10918 = (gl_WorkGroupID.y << 6u) + (gl_LocalInvocationID.x << 2u);
        _10919 = (gl_WorkGroupID.x << 6u) + (gl_LocalInvocationID.y << 2u);
        _10920 = 0u;
        _10921 = 0u;
        _10922 = 0u;
        _10923 = 0u;
        _10924 = 0u;
        _10925 = 0u;
        _10926 = 0u;
        _10927 = 0u;
        _10928 = 0u;
        _10929 = 0u;
        _10930 = 0u;
        _10931 = 0u;
        _10932 = 0u;
        _10933 = 0u;
        _10934 = 0u;
        _10935 = 0u;
    }
    else
    {
        uint _111 = gl_LocalInvocationID.y << 2u;
        uint _113 = min(_73, 2147483584u) >> 2u;
        float3 _123 = asfloat(uint3(_114, LARP_DIRECT_OR(128, heap_bab(_74)).Load((_113 + 1u) << 2u), LARP_DIRECT_OR(128, heap_bab(_74)).Load((_113 + 2u) << 2u)));
        uint _128 = gl_LocalInvocationID.y << 6u;
        uint _131 = (gl_WorkGroupID.x << 6u) + _111;
        uint _132 = gl_LocalInvocationID.x << 2u;
        uint _133 = 16u | _128;
        uint _134 = 32u | _128;
        uint _136 = 48u | _128;
        uint _138 = 1u | _131;
        uint _139 = 2u | _131;
        uint _140 = 3u | _131;
        uint _142 = (gl_WorkGroupID.y << 6u) + _132;
        uint _144 = (gl_LocalInvocationID.x + _128) << 3u;
        uint _146 = (gl_LocalInvocationID.x + _133) << 3u;
        uint _148 = (gl_LocalInvocationID.x + _134) << 3u;
        uint _150 = (gl_LocalInvocationID.x + _136) << 3u;
        bool _151 = _97 <= _138;
        uint _152 = _99 * _138;
        uint _153 = _99 * _131;
        uint _154 = _99 * _139;
        uint _155 = _99 * _140;
        bool _156 = _97 <= _139;
        bool _157 = _97 <= _140;
        bool _158 = _97 <= _131;
        uint _159 = 8192u + _144;
        uint _161 = 8192u + _146;
        uint _162 = 8192u + _148;
        uint _163 = 8192u + _150;
        bool _164 = _101 <= _142;
        uint _165 = asuint(_123.y) << 3u;
        uint _166 = asuint(_123.z) << 3u;
        uint _168;
        uint _170;
        uint _172;
        uint _174;
        uint _176;
        uint _178;
        uint _180;
        uint _182;
        uint _184;
        uint _186;
        uint _188;
        uint _190;
        uint _192;
        uint _194;
        uint _196;
        uint _198;
        uint _200;
        uint _202;
        uint _206;
        uint _208;
        uint _210;
        uint _212;
        uint _214;
        uint _167 = 0u;
        uint _169 = _104;
        uint _171 = 0u;
        uint _173 = 0u;
        uint _175 = 0u;
        uint _177 = 0u;
        uint _179 = 0u;
        uint _181 = 0u;
        uint _183 = 0u;
        uint _185 = 0u;
        uint _187 = 0u;
        uint _189 = 0u;
        uint _191 = 0u;
        uint _193 = 0u;
        uint _195 = 0u;
        uint _197 = 0u;
        uint _199 = 0u;
        uint _201 = 0u;
        uint _203 = 0u;
        uint _205 = 0u;
        uint _207 = 0u;
        uint _209 = 0u;
        uint _211 = 0u;
        uint _213 = 0u;
        uint _215;
        uint _216;
        bool _217;
        bool _218;
        for (;;)
        {
            _215 = _169 + _132;
            _216 = _169 + _111;
            _217 = _99 <= _215;
            _218 = _217 || _158;
            uint _254;
            uint _255;
            uint _256;
            uint _257;
            if (_218)
            {
                _254 = 0u;
                _255 = 0u;
                _256 = 0u;
                _257 = 0u;
            }
            else
            {
                uint4 _238 = heap_rwbuf4(tbl_64)[min((((_215 + _153) + _165) >> 2u), 134217727u)];
                uint _245 = (_238.x & 65535u) | ((_238.y & 65535u) << 16u);
                uint _251 = (_238.z & 65535u) | ((_238.w & 65535u) << 16u);
                _254 = _245;
                _255 = _251;
                _256 = _251 >> 16u;
                _257 = _245 >> 16u;
            }
            _29[_159 >> 2u] = (_254 & 65535u) | ((_257 & 65535u) << 16u);
            _29[(_159 + 4u) >> 2u] = (_255 & 65535u) | ((_256 & 65535u) << 16u);
            uint _304;
            uint _305;
            uint _306;
            uint _307;
            if (_217 || _151)
            {
                _304 = 0u;
                _305 = 0u;
                _306 = 0u;
                _307 = 0u;
            }
            else
            {
                uint4 _289 = heap_rwbuf4(tbl_64)[min((((_215 + _152) + _165) >> 2u), 134217727u)];
                uint _295 = (_289.x & 65535u) | ((_289.y & 65535u) << 16u);
                uint _301 = (_289.z & 65535u) | ((_289.w & 65535u) << 16u);
                _304 = _301 >> 16u;
                _305 = _295;
                _306 = _301;
                _307 = _295 >> 16u;
            }
            _29[_161 >> 2u] = (_305 & 65535u) | ((_307 & 65535u) << 16u);
            _29[(_161 + 4u) >> 2u] = (_306 & 65535u) | ((_304 & 65535u) << 16u);
            uint _353;
            uint _354;
            uint _355;
            uint _356;
            if (_217 || _156)
            {
                _353 = 0u;
                _354 = 0u;
                _355 = 0u;
                _356 = 0u;
            }
            else
            {
                uint4 _338 = heap_rwbuf4(tbl_64)[min((((_215 + _154) + _165) >> 2u), 134217727u)];
                uint _344 = (_338.x & 65535u) | ((_338.y & 65535u) << 16u);
                uint _350 = (_338.z & 65535u) | ((_338.w & 65535u) << 16u);
                _353 = _350 >> 16u;
                _354 = _344;
                _355 = _350;
                _356 = _344 >> 16u;
            }
            _29[_162 >> 2u] = (_354 & 65535u) | ((_356 & 65535u) << 16u);
            _29[(_162 + 4u) >> 2u] = (_355 & 65535u) | ((_353 & 65535u) << 16u);
            uint _402;
            uint _403;
            uint _404;
            uint _405;
            if (_217 || _157)
            {
                _402 = 0u;
                _403 = 0u;
                _404 = 0u;
                _405 = 0u;
            }
            else
            {
                uint4 _387 = heap_rwbuf4(tbl_64)[min((((_215 + _155) + _165) >> 2u), 134217727u)];
                uint _393 = (_387.x & 65535u) | ((_387.y & 65535u) << 16u);
                uint _399 = (_387.z & 65535u) | ((_387.w & 65535u) << 16u);
                _402 = _399 >> 16u;
                _403 = _393;
                _404 = _399;
                _405 = _393 >> 16u;
            }
            _29[_163 >> 2u] = (_403 & 65535u) | ((_405 & 65535u) << 16u);
            _29[(_163 + 4u) >> 2u] = (_404 & 65535u) | ((_402 & 65535u) << 16u);
            uint _452;
            uint _453;
            uint _454;
            uint _455;
            if ((_99 <= _216) || _164)
            {
                _452 = 0u;
                _453 = 0u;
                _454 = 0u;
                _455 = 0u;
            }
            else
            {
                uint4 _437 = heap_rwbuf4(tbl_0)[min(((((_216 * _101) + _142) + _166) >> 2u), 134217727u)];
                uint _443 = (_437.x & 65535u) | ((_437.y & 65535u) << 16u);
                uint _449 = (_437.z & 65535u) | ((_437.w & 65535u) << 16u);
                _452 = _449 >> 16u;
                _453 = _443;
                _454 = _449;
                _455 = _443 >> 16u;
            }
            uint _456 = 1u | _216;
            _29[_144 >> 2u] = (_453 & 65535u) | ((_455 & 65535u) << 16u);
            _29[(_144 + 4u) >> 2u] = (_454 & 65535u) | ((_452 & 65535u) << 16u);
            uint _503;
            uint _504;
            uint _505;
            uint _506;
            if ((_99 <= _456) || _164)
            {
                _503 = 0u;
                _504 = 0u;
                _505 = 0u;
                _506 = 0u;
            }
            else
            {
                uint4 _488 = heap_rwbuf4(tbl_0)[min(((((_456 * _101) + _142) + _166) >> 2u), 134217727u)];
                uint _494 = (_488.x & 65535u) | ((_488.y & 65535u) << 16u);
                uint _500 = (_488.z & 65535u) | ((_488.w & 65535u) << 16u);
                _503 = _500 >> 16u;
                _504 = _494;
                _505 = _500;
                _506 = _494 >> 16u;
            }
            uint _507 = 2u | _216;
            _29[_146 >> 2u] = (_504 & 65535u) | ((_506 & 65535u) << 16u);
            _29[(_146 + 4u) >> 2u] = (_505 & 65535u) | ((_503 & 65535u) << 16u);
            uint _554;
            uint _555;
            uint _556;
            uint _557;
            if ((_99 <= _507) || _164)
            {
                _554 = 0u;
                _555 = 0u;
                _556 = 0u;
                _557 = 0u;
            }
            else
            {
                uint4 _539 = heap_rwbuf4(tbl_0)[min(((((_507 * _101) + _142) + _166) >> 2u), 134217727u)];
                uint _545 = (_539.x & 65535u) | ((_539.y & 65535u) << 16u);
                uint _551 = (_539.z & 65535u) | ((_539.w & 65535u) << 16u);
                _554 = _551 >> 16u;
                _555 = _545;
                _556 = _551;
                _557 = _545 >> 16u;
            }
            uint _558 = 3u | _216;
            _29[_148 >> 2u] = (_555 & 65535u) | ((_557 & 65535u) << 16u);
            _29[(_148 + 4u) >> 2u] = (_556 & 65535u) | ((_554 & 65535u) << 16u);
            uint _605;
            uint _606;
            uint _607;
            uint _608;
            if ((_99 <= _558) || _164)
            {
                _605 = 0u;
                _606 = 0u;
                _607 = 0u;
                _608 = 0u;
            }
            else
            {
                uint4 _590 = heap_rwbuf4(tbl_0)[min(((((_558 * _101) + _142) + _166) >> 2u), 134217727u)];
                uint _596 = (_590.x & 65535u) | ((_590.y & 65535u) << 16u);
                uint _602 = (_590.z & 65535u) | ((_590.w & 65535u) << 16u);
                _605 = _596;
                _606 = _602;
                _607 = _596 >> 16u;
                _608 = _602 >> 16u;
            }
            _29[_150 >> 2u] = (_605 & 65535u) | ((_607 & 65535u) << 16u);
            _29[(_150 + 4u) >> 2u] = (_606 & 65535u) | ((_608 & 65535u) << 16u);
            AllMemoryBarrierWithGroupSync();
            uint _623 = 0u;
            uint _625 = _171;
            uint _626 = _173;
            uint _627 = _175;
            uint _628 = _177;
            uint _629 = _179;
            uint _630 = _181;
            uint _631 = _183;
            uint _632 = _185;
            uint _633 = _187;
            uint _634 = _189;
            uint _635 = _191;
            uint _636 = _193;
            uint _637 = _195;
            uint _638 = _197;
            uint _639 = _199;
            uint _640 = _201;
            uint _641 = _203;
            uint _642 = _205;
            uint _643 = _207;
            uint _644 = _209;
            uint _645 = _211;
            uint _646 = _213;
            uint _624;
            bool _4397;
            for (;;)
            {
                uint _648 = (_623 + _128) << 3u;
                uint _651 = (gl_LocalInvocationID.x + (_623 << 6u)) << 3u;
                uint _652 = 8192u + _648;
                uint _653 = 8200u + _648;
                uint _655 = _651 >> 2u;
                uint _659 = (_651 + 4u) >> 2u;
                uint _664 = (_651 + 128u) >> 2u;
                uint _669 = (_651 + 132u) >> 2u;
                uint _672 = _652 >> 2u;
                uint _676 = (_652 + 4u) >> 2u;
                uint _680 = (_651 + 256u) >> 2u;
                uint _685 = (_651 + 260u) >> 2u;
                uint _690 = (_651 + 384u) >> 2u;
                uint _695 = (_651 + 388u) >> 2u;
                uint _698 = _653 >> 2u;
                uint _702 = (_653 + 4u) >> 2u;
                uint _718 = (((_29[_672] & 255u) | (((_29[_672] >> 8u) & 255u) << 8u)) | ((_29[_676] & 255u) << 16u)) | (((_29[_676] >> 8u) & 255u) << 24u);
                uint _732 = ((((_29[_672] >> 16u) & 255u) | (((_29[_672] >> 24u) & 255u) << 8u)) | (((_29[_676] >> 16u) & 255u) << 16u)) | (((_29[_676] >> 24u) & 255u) << 24u);
                uint _744 = (((_29[_655] & 255u) | (((_29[_655] >> 8u) & 255u) << 8u)) | ((_29[_680] & 255u) << 16u)) | (((_29[_680] >> 8u) & 255u) << 24u);
                uint _756 = (((_29[_669] & 255u) | (((_29[_669] >> 8u) & 255u) << 8u)) | ((_29[_695] & 255u) << 16u)) | (((_29[_695] >> 8u) & 255u) << 24u);
                uint _770 = ((((_29[_659] >> 16u) & 255u) | (((_29[_659] >> 24u) & 255u) << 8u)) | (((_29[_685] >> 16u) & 255u) << 16u)) | (((_29[_685] >> 24u) & 255u) << 24u);
                uint _782 = (((_29[_664] & 255u) | (((_29[_664] >> 8u) & 255u) << 8u)) | ((_29[_690] & 255u) << 16u)) | (((_29[_690] >> 8u) & 255u) << 24u);
                float2 _785 = spvUnpackHalf2x16(_732 & 65535u);
                float _786 = _785.x;
                float2 _788 = spvUnpackHalf2x16(_782 & 65535u);
                float _789 = _788.x;
                precise float _790 = _786 * _789;
                uint _h791 = f32tof16(_790);
                float2 _851 = spvUnpackHalf2x16((_732 >> 16u) & 65535u);
                float _852 = _851.x;
                float2 _855 = spvUnpackHalf2x16((_782 >> 16u) & 65535u);
                float _856 = _855.x;
                precise float _857 = _852 * _856;
                uint _h858 = f32tof16(_857);
                uint _903 = _h791 | (_h858 << 16u);
                float2 _905 = spvUnpackHalf2x16(_718 & 65535u);
                float _906 = _905.x;
                float2 _908 = spvUnpackHalf2x16(_744 & 65535u);
                float _909 = _908.x;
                uint _h914 = f32tof16(mad(_906, _909, spvUnpackHalf2x16(_903 & 65535u).x));
                float2 _960 = spvUnpackHalf2x16((_718 >> 16u) & 65535u);
                float _961 = _960.x;
                float2 _964 = spvUnpackHalf2x16((_744 >> 16u) & 65535u);
                float _965 = _964.x;
                uint _h971 = f32tof16(mad(_961, _965, spvUnpackHalf2x16((_903 >> 16u) & 65535u).x));
                uint _1016 = _h914 | (_h971 << 16u);
                precise float _1024 = spvUnpackHalf2x16(_1016 & 65535u).x + spvUnpackHalf2x16((_1016 >> 16u) & 65535u).x;
                uint _h1025 = f32tof16(_1024);
                precise float _1075 = spvUnpackHalf2x16(_h1025 & 65535u).x + spvUnpackHalf2x16(_640 & 65535u).x;
                uint _h1076 = f32tof16(_1075);
                uint _1122 = (_640 & 4294901760u) | _h1076;
                uint _1136 = ((((_29[_655] >> 16u) & 255u) | (((_29[_655] >> 24u) & 255u) << 8u)) | (((_29[_680] >> 16u) & 255u) << 16u)) | (((_29[_680] >> 24u) & 255u) << 24u);
                uint _1150 = ((((_29[_664] >> 16u) & 255u) | (((_29[_664] >> 24u) & 255u) << 8u)) | (((_29[_690] >> 16u) & 255u) << 16u)) | (((_29[_690] >> 24u) & 255u) << 24u);
                float2 _1152 = spvUnpackHalf2x16(_1150 & 65535u);
                float _1153 = _1152.x;
                precise float _1154 = _786 * _1153;
                uint _h1155 = f32tof16(_1154);
                float2 _1201 = spvUnpackHalf2x16((_1150 >> 16u) & 65535u);
                float _1202 = _1201.x;
                precise float _1203 = _852 * _1202;
                uint _h1204 = f32tof16(_1203);
                uint _1249 = _h1155 | (_h1204 << 16u);
                float2 _1251 = spvUnpackHalf2x16(_1136 & 65535u);
                float _1252 = _1251.x;
                uint _h1257 = f32tof16(mad(_906, _1252, spvUnpackHalf2x16(_1249 & 65535u).x));
                float2 _1303 = spvUnpackHalf2x16((_1136 >> 16u) & 65535u);
                float _1304 = _1303.x;
                uint _h1310 = f32tof16(mad(_961, _1304, spvUnpackHalf2x16((_1249 >> 16u) & 65535u).x));
                uint _1355 = _h1257 | (_h1310 << 16u);
                precise float _1363 = spvUnpackHalf2x16(_1355 & 65535u).x + spvUnpackHalf2x16((_1355 >> 16u) & 65535u).x;
                uint _h1364 = f32tof16(_1363);
                uint _1419 = (((_29[_659] & 255u) | (((_29[_659] >> 8u) & 255u) << 8u)) | ((_29[_685] & 255u) << 16u)) | (((_29[_685] >> 8u) & 255u) << 24u);
                uint _1433 = ((((_29[_669] >> 16u) & 255u) | (((_29[_669] >> 24u) & 255u) << 8u)) | (((_29[_695] >> 16u) & 255u) << 16u)) | (((_29[_695] >> 24u) & 255u) << 24u);
                precise float _1440 = spvUnpackHalf2x16(_h1364 & 65535u).x + spvUnpackHalf2x16(_639 & 65535u).x;
                uint _h1441 = f32tof16(_1440);
                uint _1486 = (_639 & 4294901760u) | _h1441;
                float2 _1488 = spvUnpackHalf2x16(_756 & 65535u);
                float _1489 = _1488.x;
                precise float _1490 = _786 * _1489;
                uint _h1491 = f32tof16(_1490);
                float2 _1537 = spvUnpackHalf2x16((_756 >> 16u) & 65535u);
                float _1538 = _1537.x;
                precise float _1539 = _852 * _1538;
                uint _h1540 = f32tof16(_1539);
                uint _1585 = _h1491 | (_h1540 << 16u);
                float2 _1587 = spvUnpackHalf2x16(_1419 & 65535u);
                float _1588 = _1587.x;
                uint _h1593 = f32tof16(mad(_906, _1588, spvUnpackHalf2x16(_1585 & 65535u).x));
                float2 _1639 = spvUnpackHalf2x16((_1419 >> 16u) & 65535u);
                float _1640 = _1639.x;
                uint _h1646 = f32tof16(mad(_961, _1640, spvUnpackHalf2x16((_1585 >> 16u) & 65535u).x));
                uint _1691 = _h1593 | (_h1646 << 16u);
                precise float _1699 = spvUnpackHalf2x16(_1691 & 65535u).x + spvUnpackHalf2x16((_1691 >> 16u) & 65535u).x;
                uint _h1700 = f32tof16(_1699);
                precise float _1750 = spvUnpackHalf2x16(_h1700 & 65535u).x + spvUnpackHalf2x16(_638 & 65535u).x;
                uint _h1751 = f32tof16(_1750);
                float2 _1798 = spvUnpackHalf2x16(_1433 & 65535u);
                float _1799 = _1798.x;
                precise float _1800 = _786 * _1799;
                uint _h1801 = f32tof16(_1800);
                float2 _1847 = spvUnpackHalf2x16((_1433 >> 16u) & 65535u);
                float _1848 = _1847.x;
                precise float _1849 = _852 * _1848;
                uint _h1850 = f32tof16(_1849);
                uint _1895 = _h1801 | (_h1850 << 16u);
                uint _1897 = (_623 + _133) << 3u;
                float2 _1899 = spvUnpackHalf2x16(_770 & 65535u);
                float _1900 = _1899.x;
                uint _h1905 = f32tof16(mad(_906, _1900, spvUnpackHalf2x16(_1895 & 65535u).x));
                float2 _1951 = spvUnpackHalf2x16((_770 >> 16u) & 65535u);
                float _1952 = _1951.x;
                uint _h1958 = f32tof16(mad(_961, _1952, spvUnpackHalf2x16((_1895 >> 16u) & 65535u).x));
                uint _2003 = _h1905 | (_h1958 << 16u);
                precise float _2011 = spvUnpackHalf2x16(_2003 & 65535u).x + spvUnpackHalf2x16((_2003 >> 16u) & 65535u).x;
                uint _h2012 = f32tof16(_2011);
                precise float _2062 = spvUnpackHalf2x16(_h2012 & 65535u).x + spvUnpackHalf2x16(_637 & 65535u).x;
                uint _h2063 = f32tof16(_2062);
                uint _2109 = 8192u + _1897;
                uint _2110 = 8200u + _1897;
                uint _2111 = _2109 >> 2u;
                uint _2115 = (_2109 + 4u) >> 2u;
                uint _2118 = _2110 >> 2u;
                uint _2122 = (_2110 + 4u) >> 2u;
                uint _2136 = (((_29[_2111] & 255u) | (((_29[_2111] >> 8u) & 255u) << 8u)) | ((_29[_2115] & 255u) << 16u)) | (((_29[_2115] >> 8u) & 255u) << 24u);
                uint _2150 = ((((_29[_2111] >> 16u) & 255u) | (((_29[_2111] >> 24u) & 255u) << 8u)) | (((_29[_2115] >> 16u) & 255u) << 16u)) | (((_29[_2115] >> 24u) & 255u) << 24u);
                float2 _2152 = spvUnpackHalf2x16(_2150 & 65535u);
                float _2153 = _2152.x;
                precise float _2154 = _2153 * _789;
                uint _h2155 = f32tof16(_2154);
                float2 _2201 = spvUnpackHalf2x16((_2150 >> 16u) & 65535u);
                float _2202 = _2201.x;
                precise float _2203 = _2202 * _856;
                uint _h2204 = f32tof16(_2203);
                uint _2249 = _h2155 | (_h2204 << 16u);
                precise float _2250 = _2153 * _1489;
                uint _h2251 = f32tof16(_2250);
                precise float _2295 = _2202 * _1538;
                uint _h2296 = f32tof16(_2295);
                uint _2341 = _h2251 | (_h2296 << 16u);
                float2 _2343 = spvUnpackHalf2x16(_2136 & 65535u);
                float _2344 = _2343.x;
                uint _h2349 = f32tof16(mad(_2344, _909, spvUnpackHalf2x16(_2249 & 65535u).x));
                float2 _2395 = spvUnpackHalf2x16((_2136 >> 16u) & 65535u);
                float _2396 = _2395.x;
                uint _h2402 = f32tof16(mad(_2396, _965, spvUnpackHalf2x16((_2249 >> 16u) & 65535u).x));
                uint _2447 = _h2349 | (_h2402 << 16u);
                precise float _2455 = spvUnpackHalf2x16(_2447 & 65535u).x + spvUnpackHalf2x16((_2447 >> 16u) & 65535u).x;
                uint _h2456 = f32tof16(_2455);
                precise float _2506 = spvUnpackHalf2x16(_h2456 & 65535u).x + spvUnpackHalf2x16(_636 & 65535u).x;
                uint _h2507 = f32tof16(_2506);
                precise float _2553 = _2153 * _1153;
                uint _h2554 = f32tof16(_2553);
                precise float _2598 = _2202 * _1202;
                uint _h2599 = f32tof16(_2598);
                uint _2644 = _h2554 | (_h2599 << 16u);
                uint _h2649 = f32tof16(mad(_2344, _1252, spvUnpackHalf2x16(_2644 & 65535u).x));
                uint _h2698 = f32tof16(mad(_2396, _1304, spvUnpackHalf2x16((_2644 >> 16u) & 65535u).x));
                uint _2743 = _h2649 | (_h2698 << 16u);
                precise float _2751 = spvUnpackHalf2x16(_2743 & 65535u).x + spvUnpackHalf2x16((_2743 >> 16u) & 65535u).x;
                uint _h2752 = f32tof16(_2751);
                precise float _2802 = spvUnpackHalf2x16(_h2752 & 65535u).x + spvUnpackHalf2x16(_635 & 65535u).x;
                uint _h2803 = f32tof16(_2802);
                _208 = (_643 & 4294901760u) | _h2803;
                uint _h2852 = f32tof16(mad(_2344, _1588, spvUnpackHalf2x16(_2341 & 65535u).x));
                uint _h2901 = f32tof16(mad(_2396, _1640, spvUnpackHalf2x16((_2341 >> 16u) & 65535u).x));
                uint _2946 = _h2852 | (_h2901 << 16u);
                precise float _2954 = spvUnpackHalf2x16(_2946 & 65535u).x + spvUnpackHalf2x16((_2946 >> 16u) & 65535u).x;
                uint _h2955 = f32tof16(_2954);
                precise float _3005 = spvUnpackHalf2x16(_h2955 & 65535u).x + spvUnpackHalf2x16(_634 & 65535u).x;
                uint _h3006 = f32tof16(_3005);
                _210 = (_644 & 4294901760u) | _h3006;
                precise float _3051 = _2153 * _1799;
                uint _h3052 = f32tof16(_3051);
                precise float _3096 = _2202 * _1848;
                uint _h3097 = f32tof16(_3096);
                uint _3142 = _h3052 | (_h3097 << 16u);
                uint _3144 = (_623 + _134) << 3u;
                uint _h3149 = f32tof16(mad(_2344, _1900, spvUnpackHalf2x16(_3142 & 65535u).x));
                uint _h3198 = f32tof16(mad(_2396, _1952, spvUnpackHalf2x16((_3142 >> 16u) & 65535u).x));
                uint _3243 = _h3149 | (_h3198 << 16u);
                precise float _3251 = spvUnpackHalf2x16(_3243 & 65535u).x + spvUnpackHalf2x16((_3243 >> 16u) & 65535u).x;
                uint _h3252 = f32tof16(_3251);
                precise float _3302 = spvUnpackHalf2x16(_h3252 & 65535u).x + spvUnpackHalf2x16(_633 & 65535u).x;
                uint _h3303 = f32tof16(_3302);
                uint _3349 = 8192u + _3144;
                uint _3350 = 8200u + _3144;
                uint _3351 = _3349 >> 2u;
                uint _3355 = (_3349 + 4u) >> 2u;
                uint _3358 = _3350 >> 2u;
                uint _3362 = (_3350 + 4u) >> 2u;
                uint _3376 = (((_29[_3351] & 255u) | (((_29[_3351] >> 8u) & 255u) << 8u)) | ((_29[_3355] & 255u) << 16u)) | (((_29[_3355] >> 8u) & 255u) << 24u);
                uint _3390 = ((((_29[_3351] >> 16u) & 255u) | (((_29[_3351] >> 24u) & 255u) << 8u)) | (((_29[_3355] >> 16u) & 255u) << 16u)) | (((_29[_3355] >> 24u) & 255u) << 24u);
                float2 _3392 = spvUnpackHalf2x16(_3390 & 65535u);
                float _3393 = _3392.x;
                precise float _3394 = _3393 * _789;
                uint _h3395 = f32tof16(_3394);
                float2 _3441 = spvUnpackHalf2x16((_3390 >> 16u) & 65535u);
                float _3442 = _3441.x;
                precise float _3443 = _3442 * _856;
                uint _h3444 = f32tof16(_3443);
                uint _3489 = _h3395 | (_h3444 << 16u);
                precise float _3490 = _3393 * _1489;
                uint _h3491 = f32tof16(_3490);
                precise float _3535 = _3442 * _1538;
                uint _h3536 = f32tof16(_3535);
                uint _3581 = _h3491 | (_h3536 << 16u);
                float2 _3583 = spvUnpackHalf2x16(_3376 & 65535u);
                float _3584 = _3583.x;
                uint _h3589 = f32tof16(mad(_3584, _909, spvUnpackHalf2x16(_3489 & 65535u).x));
                float2 _3635 = spvUnpackHalf2x16((_3376 >> 16u) & 65535u);
                float _3636 = _3635.x;
                uint _h3642 = f32tof16(mad(_3636, _965, spvUnpackHalf2x16((_3489 >> 16u) & 65535u).x));
                uint _3687 = _h3589 | (_h3642 << 16u);
                precise float _3695 = spvUnpackHalf2x16(_3687 & 65535u).x + spvUnpackHalf2x16((_3687 >> 16u) & 65535u).x;
                uint _h3696 = f32tof16(_3695);
                precise float _3746 = spvUnpackHalf2x16(_h3696 & 65535u).x + spvUnpackHalf2x16(_632 & 65535u).x;
                uint _h3747 = f32tof16(_3746);
                precise float _3793 = _3393 * _1153;
                uint _h3794 = f32tof16(_3793);
                precise float _3838 = _3442 * _1202;
                uint _h3839 = f32tof16(_3838);
                uint _3884 = _h3794 | (_h3839 << 16u);
                uint _h3889 = f32tof16(mad(_3584, _1252, spvUnpackHalf2x16(_3884 & 65535u).x));
                uint _h3938 = f32tof16(mad(_3636, _1304, spvUnpackHalf2x16((_3884 >> 16u) & 65535u).x));
                uint _3983 = _h3889 | (_h3938 << 16u);
                precise float _3991 = spvUnpackHalf2x16(_3983 & 65535u).x + spvUnpackHalf2x16((_3983 >> 16u) & 65535u).x;
                uint _h3992 = f32tof16(_3991);
                precise float _4042 = spvUnpackHalf2x16(_h3992 & 65535u).x + spvUnpackHalf2x16(_631 & 65535u).x;
                uint _h4043 = f32tof16(_4042);
                _212 = (_645 & 4294901760u) | _h4043;
                uint _h4092 = f32tof16(mad(_3584, _1588, spvUnpackHalf2x16(_3581 & 65535u).x));
                uint _h4141 = f32tof16(mad(_3636, _1640, spvUnpackHalf2x16((_3581 >> 16u) & 65535u).x));
                uint _4186 = _h4092 | (_h4141 << 16u);
                precise float _4194 = spvUnpackHalf2x16(_4186 & 65535u).x + spvUnpackHalf2x16((_4186 >> 16u) & 65535u).x;
                uint _h4195 = f32tof16(_4194);
                uint _4250 = (((_29[_698] & 255u) | (((_29[_698] >> 8u) & 255u) << 8u)) | ((_29[_702] & 255u) << 16u)) | (((_29[_702] >> 8u) & 255u) << 24u);
                precise float _4257 = spvUnpackHalf2x16(_h4195 & 65535u).x + spvUnpackHalf2x16(_630 & 65535u).x;
                uint _h4258 = f32tof16(_4257);
                _214 = (_646 & 4294901760u) | _h4258;
                precise float _4303 = _3393 * _1799;
                uint _h4304 = f32tof16(_4303);
                precise float _4348 = _3442 * _1848;
                uint _h4349 = f32tof16(_4348);
                uint _4394 = _h4304 | (_h4349 << 16u);
                uint _4396 = (_623 + _136) << 3u;
                _624 = _623 + 2u;
                _4397 = _624 == 16u;
                uint _h4402 = f32tof16(mad(_3584, _1900, spvUnpackHalf2x16(_4394 & 65535u).x));
                uint _h4451 = f32tof16(mad(_3636, _1952, spvUnpackHalf2x16((_4394 >> 16u) & 65535u).x));
                uint _4496 = _h4402 | (_h4451 << 16u);
                precise float _4504 = spvUnpackHalf2x16(_4496 & 65535u).x + spvUnpackHalf2x16((_4496 >> 16u) & 65535u).x;
                uint _h4505 = f32tof16(_4504);
                precise float _4555 = spvUnpackHalf2x16(_h4505 & 65535u).x + spvUnpackHalf2x16(_629 & 65535u).x;
                uint _h4556 = f32tof16(_4555);
                uint _4602 = 8192u + _4396;
                uint _4603 = 8200u + _4396;
                uint _4604 = _4602 >> 2u;
                uint _4608 = (_4602 + 4u) >> 2u;
                uint _4611 = _4603 >> 2u;
                uint _4615 = (_4603 + 4u) >> 2u;
                uint _4629 = (((_29[_4604] & 255u) | (((_29[_4604] >> 8u) & 255u) << 8u)) | ((_29[_4608] & 255u) << 16u)) | (((_29[_4608] >> 8u) & 255u) << 24u);
                uint _4643 = ((((_29[_4604] >> 16u) & 255u) | (((_29[_4604] >> 24u) & 255u) << 8u)) | (((_29[_4608] >> 16u) & 255u) << 16u)) | (((_29[_4608] >> 24u) & 255u) << 24u);
                float2 _4645 = spvUnpackHalf2x16(_4643 & 65535u);
                float _4646 = _4645.x;
                precise float _4647 = _4646 * _789;
                uint _h4648 = f32tof16(_4647);
                float2 _4694 = spvUnpackHalf2x16((_4643 >> 16u) & 65535u);
                float _4695 = _4694.x;
                precise float _4696 = _4695 * _856;
                uint _h4697 = f32tof16(_4696);
                uint _4742 = _h4648 | (_h4697 << 16u);
                precise float _4743 = _4646 * _1489;
                uint _h4744 = f32tof16(_4743);
                precise float _4788 = _4695 * _1538;
                uint _h4789 = f32tof16(_4788);
                uint _4834 = _h4744 | (_h4789 << 16u);
                float2 _4836 = spvUnpackHalf2x16(_4629 & 65535u);
                float _4837 = _4836.x;
                uint _h4842 = f32tof16(mad(_4837, _909, spvUnpackHalf2x16(_4742 & 65535u).x));
                float2 _4888 = spvUnpackHalf2x16((_4629 >> 16u) & 65535u);
                float _4889 = _4888.x;
                uint _h4895 = f32tof16(mad(_4889, _965, spvUnpackHalf2x16((_4742 >> 16u) & 65535u).x));
                uint _4940 = _h4842 | (_h4895 << 16u);
                precise float _4948 = spvUnpackHalf2x16(_4940 & 65535u).x + spvUnpackHalf2x16((_4940 >> 16u) & 65535u).x;
                uint _h4949 = f32tof16(_4948);
                precise float _4999 = spvUnpackHalf2x16(_h4949 & 65535u).x + spvUnpackHalf2x16(_628 & 65535u).x;
                uint _h5000 = f32tof16(_4999);
                uint _5045 = (_628 & 4294901760u) | _h5000;
                precise float _5046 = _4646 * _1153;
                uint _h5047 = f32tof16(_5046);
                precise float _5091 = _4695 * _1202;
                uint _h5092 = f32tof16(_5091);
                uint _5137 = _h5047 | (_h5092 << 16u);
                uint _h5142 = f32tof16(mad(_4837, _1252, spvUnpackHalf2x16(_5137 & 65535u).x));
                uint _h5191 = f32tof16(mad(_4889, _1304, spvUnpackHalf2x16((_5137 >> 16u) & 65535u).x));
                uint _5236 = _h5142 | (_h5191 << 16u);
                precise float _5244 = spvUnpackHalf2x16(_5236 & 65535u).x + spvUnpackHalf2x16((_5236 >> 16u) & 65535u).x;
                uint _h5245 = f32tof16(_5244);
                uint _h5293 = f32tof16(mad(_4837, _1588, spvUnpackHalf2x16(_4834 & 65535u).x));
                uint _h5342 = f32tof16(mad(_4889, _1640, spvUnpackHalf2x16((_4834 >> 16u) & 65535u).x));
                uint _5387 = _h5293 | (_h5342 << 16u);
                precise float _5394 = spvUnpackHalf2x16(_h5245 & 65535u).x + spvUnpackHalf2x16(_627 & 65535u).x;
                uint _h5395 = f32tof16(_5394);
                uint _5440 = (_627 & 4294901760u) | _h5395;
                precise float _5448 = spvUnpackHalf2x16(_5387 & 65535u).x + spvUnpackHalf2x16((_5387 >> 16u) & 65535u).x;
                uint _h5449 = f32tof16(_5448);
                precise float _5499 = spvUnpackHalf2x16(_h5449 & 65535u).x + spvUnpackHalf2x16(_626 & 65535u).x;
                uint _h5500 = f32tof16(_5499);
                uint _5545 = (_626 & 4294901760u) | _h5500;
                precise float _5546 = _4646 * _1799;
                uint _h5547 = f32tof16(_5546);
                precise float _5591 = _4695 * _1848;
                uint _h5592 = f32tof16(_5591);
                uint _5637 = _h5547 | (_h5592 << 16u);
                uint _5651 = ((((_29[_698] >> 16u) & 255u) | (((_29[_698] >> 24u) & 255u) << 8u)) | (((_29[_702] >> 16u) & 255u) << 16u)) | (((_29[_702] >> 24u) & 255u) << 24u);
                uint _h5656 = f32tof16(mad(_4837, _1900, spvUnpackHalf2x16(_5637 & 65535u).x));
                uint _h5705 = f32tof16(mad(_4889, _1952, spvUnpackHalf2x16((_5637 >> 16u) & 65535u).x));
                uint _5750 = _h5656 | (_h5705 << 16u);
                precise float _5758 = spvUnpackHalf2x16(_5750 & 65535u).x + spvUnpackHalf2x16((_5750 >> 16u) & 65535u).x;
                uint _h5759 = f32tof16(_5758);
                precise float _5809 = spvUnpackHalf2x16(_h5759 & 65535u).x + spvUnpackHalf2x16(_625 & 65535u).x;
                uint _h5810 = f32tof16(_5809);
                uint _5858 = (_651 + 512u) >> 2u;
                uint _5863 = (_651 + 516u) >> 2u;
                uint _5868 = (_651 + 640u) >> 2u;
                uint _5873 = (_651 + 644u) >> 2u;
                uint _5878 = (_651 + 768u) >> 2u;
                uint _5883 = (_651 + 772u) >> 2u;
                uint _5888 = (_651 + 896u) >> 2u;
                uint _5893 = (_651 + 900u) >> 2u;
                uint _5907 = (((_29[_5858] & 255u) | (((_29[_5858] >> 8u) & 255u) << 8u)) | ((_29[_5878] & 255u) << 16u)) | (((_29[_5878] >> 8u) & 255u) << 24u);
                uint _5919 = (((_29[_5868] & 255u) | (((_29[_5868] >> 8u) & 255u) << 8u)) | ((_29[_5888] & 255u) << 16u)) | (((_29[_5888] >> 8u) & 255u) << 24u);
                uint _5933 = ((((_29[_5868] >> 16u) & 255u) | (((_29[_5868] >> 24u) & 255u) << 8u)) | (((_29[_5888] >> 16u) & 255u) << 16u)) | (((_29[_5888] >> 24u) & 255u) << 24u);
                uint _5947 = ((((_29[_5858] >> 16u) & 255u) | (((_29[_5858] >> 24u) & 255u) << 8u)) | (((_29[_5878] >> 16u) & 255u) << 16u)) | (((_29[_5878] >> 24u) & 255u) << 24u);
                uint _5959 = (((_29[_5873] & 255u) | (((_29[_5873] >> 8u) & 255u) << 8u)) | ((_29[_5893] & 255u) << 16u)) | (((_29[_5893] >> 8u) & 255u) << 24u);
                float2 _5961 = spvUnpackHalf2x16(_5651 & 65535u);
                float _5962 = _5961.x;
                float2 _5964 = spvUnpackHalf2x16(_5919 & 65535u);
                float _5965 = _5964.x;
                precise float _5966 = _5962 * _5965;
                uint _h5967 = f32tof16(_5966);
                float2 _6013 = spvUnpackHalf2x16((_5651 >> 16u) & 65535u);
                float _6014 = _6013.x;
                float2 _6017 = spvUnpackHalf2x16((_5919 >> 16u) & 65535u);
                float _6018 = _6017.x;
                precise float _6019 = _6014 * _6018;
                uint _h6020 = f32tof16(_6019);
                uint _6065 = _h5967 | (_h6020 << 16u);
                uint _6079 = ((((_29[_5873] >> 16u) & 255u) | (((_29[_5873] >> 24u) & 255u) << 8u)) | (((_29[_5893] >> 16u) & 255u) << 16u)) | (((_29[_5893] >> 24u) & 255u) << 24u);
                uint _6091 = (((_29[_5863] & 255u) | (((_29[_5863] >> 8u) & 255u) << 8u)) | ((_29[_5883] & 255u) << 16u)) | (((_29[_5883] >> 8u) & 255u) << 24u);
                float2 _6093 = spvUnpackHalf2x16(_5959 & 65535u);
                float _6094 = _6093.x;
                precise float _6095 = _5962 * _6094;
                uint _h6096 = f32tof16(_6095);
                float2 _6142 = spvUnpackHalf2x16((_5959 >> 16u) & 65535u);
                float _6143 = _6142.x;
                precise float _6144 = _6014 * _6143;
                uint _h6145 = f32tof16(_6144);
                uint _6190 = _h6096 | (_h6145 << 16u);
                float2 _6192 = spvUnpackHalf2x16(_4250 & 65535u);
                float _6193 = _6192.x;
                float2 _6195 = spvUnpackHalf2x16(_5907 & 65535u);
                float _6196 = _6195.x;
                uint _h6201 = f32tof16(mad(_6193, _6196, spvUnpackHalf2x16(_6065 & 65535u).x));
                float2 _6247 = spvUnpackHalf2x16((_4250 >> 16u) & 65535u);
                float _6248 = _6247.x;
                float2 _6251 = spvUnpackHalf2x16((_5907 >> 16u) & 65535u);
                float _6252 = _6251.x;
                uint _h6258 = f32tof16(mad(_6248, _6252, spvUnpackHalf2x16((_6065 >> 16u) & 65535u).x));
                uint _6303 = _h6201 | (_h6258 << 16u);
                precise float _6311 = spvUnpackHalf2x16(_6303 & 65535u).x + spvUnpackHalf2x16((_6303 >> 16u) & 65535u).x;
                uint _h6312 = f32tof16(_6311);
                precise float _6362 = spvUnpackHalf2x16(_h6312 & 65535u).x + spvUnpackHalf2x16(_1122 & 65535u).x;
                uint _h6363 = f32tof16(_6362);
                _202 = (_1122 & 4294901760u) | _h6363;
                float2 _6409 = spvUnpackHalf2x16(_5933 & 65535u);
                float _6410 = _6409.x;
                precise float _6411 = _5962 * _6410;
                uint _h6412 = f32tof16(_6411);
                float2 _6458 = spvUnpackHalf2x16((_5933 >> 16u) & 65535u);
                float _6459 = _6458.x;
                precise float _6460 = _6014 * _6459;
                uint _h6461 = f32tof16(_6460);
                uint _6506 = _h6412 | (_h6461 << 16u);
                float2 _6508 = spvUnpackHalf2x16(_5947 & 65535u);
                float _6509 = _6508.x;
                uint _h6514 = f32tof16(mad(_6193, _6509, spvUnpackHalf2x16(_6506 & 65535u).x));
                float2 _6560 = spvUnpackHalf2x16((_5947 >> 16u) & 65535u);
                float _6561 = _6560.x;
                uint _h6567 = f32tof16(mad(_6248, _6561, spvUnpackHalf2x16((_6506 >> 16u) & 65535u).x));
                uint _6612 = _h6514 | (_h6567 << 16u);
                precise float _6620 = spvUnpackHalf2x16(_6612 & 65535u).x + spvUnpackHalf2x16((_6612 >> 16u) & 65535u).x;
                uint _h6621 = f32tof16(_6620);
                precise float _6671 = spvUnpackHalf2x16(_h6621 & 65535u).x + spvUnpackHalf2x16(_1486 & 65535u).x;
                uint _h6672 = f32tof16(_6671);
                _200 = (_1486 & 4294901760u) | _h6672;
                float2 _6718 = spvUnpackHalf2x16(_6091 & 65535u);
                float _6719 = _6718.x;
                uint _h6724 = f32tof16(mad(_6193, _6719, spvUnpackHalf2x16(_6190 & 65535u).x));
                float2 _6770 = spvUnpackHalf2x16((_6091 >> 16u) & 65535u);
                float _6771 = _6770.x;
                uint _h6777 = f32tof16(mad(_6248, _6771, spvUnpackHalf2x16((_6190 >> 16u) & 65535u).x));
                uint _6822 = _h6724 | (_h6777 << 16u);
                float2 _6824 = spvUnpackHalf2x16(_6079 & 65535u);
                float _6825 = _6824.x;
                precise float _6826 = _5962 * _6825;
                uint _h6827 = f32tof16(_6826);
                float2 _6873 = spvUnpackHalf2x16((_6079 >> 16u) & 65535u);
                float _6874 = _6873.x;
                precise float _6875 = _6014 * _6874;
                uint _h6876 = f32tof16(_6875);
                uint _6921 = _h6827 | (_h6876 << 16u);
                precise float _6929 = spvUnpackHalf2x16(_6822 & 65535u).x + spvUnpackHalf2x16((_6822 >> 16u) & 65535u).x;
                uint _h6930 = f32tof16(_6929);
                precise float _6980 = spvUnpackHalf2x16(_h6930 & 65535u).x + spvUnpackHalf2x16(((_642 & 4294901760u) | _h1751) & 65535u).x;
                uint _h6981 = f32tof16(_6980);
                _198 = (_6506 & 4294901760u) | _h6981;
                _206 = ((((_29[_5863] >> 16u) & 255u) | (((_29[_5863] >> 24u) & 255u) << 8u)) | (((_29[_5883] >> 16u) & 255u) << 16u)) | (((_29[_5883] >> 24u) & 255u) << 24u);
                uint _7052 = ((((_29[_2118] >> 16u) & 255u) | (((_29[_2118] >> 24u) & 255u) << 8u)) | (((_29[_2122] >> 16u) & 255u) << 16u)) | (((_29[_2122] >> 24u) & 255u) << 24u);
                float2 _7054 = spvUnpackHalf2x16(_206 & 65535u);
                float _7055 = _7054.x;
                uint _h7060 = f32tof16(mad(_6193, _7055, spvUnpackHalf2x16(_6921 & 65535u).x));
                float2 _7106 = spvUnpackHalf2x16((_206 >> 16u) & 65535u);
                float _7107 = _7106.x;
                uint _h7113 = f32tof16(mad(_6248, _7107, spvUnpackHalf2x16((_6921 >> 16u) & 65535u).x));
                uint _7158 = _h7060 | (_h7113 << 16u);
                float2 _7160 = spvUnpackHalf2x16(_7052 & 65535u);
                float _7161 = _7160.x;
                precise float _7162 = _7161 * _5965;
                uint _h7163 = f32tof16(_7162);
                float2 _7209 = spvUnpackHalf2x16((_7052 >> 16u) & 65535u);
                float _7210 = _7209.x;
                precise float _7211 = _7210 * _6018;
                uint _h7212 = f32tof16(_7211);
                uint _7257 = _h7163 | (_h7212 << 16u);
                precise float _7265 = spvUnpackHalf2x16(_7158 & 65535u).x + spvUnpackHalf2x16((_7158 >> 16u) & 65535u).x;
                uint _h7266 = f32tof16(_7265);
                precise float _7316 = spvUnpackHalf2x16(_h7266 & 65535u).x + spvUnpackHalf2x16(((_732 & 4294901760u) | _h2063) & 65535u).x;
                uint _h7317 = f32tof16(_7316);
                _196 = (_4250 & 4294901760u) | _h7317;
                uint _7373 = (((_29[_2118] & 255u) | (((_29[_2118] >> 8u) & 255u) << 8u)) | ((_29[_2122] & 255u) << 16u)) | (((_29[_2122] >> 8u) & 255u) << 24u);
                uint _7387 = ((((_29[_4611] >> 16u) & 255u) | (((_29[_4611] >> 24u) & 255u) << 8u)) | (((_29[_4615] >> 16u) & 255u) << 16u)) | (((_29[_4615] >> 24u) & 255u) << 24u);
                float2 _7389 = spvUnpackHalf2x16(_7373 & 65535u);
                float _7390 = _7389.x;
                uint _h7395 = f32tof16(mad(_7390, _6196, spvUnpackHalf2x16(_7257 & 65535u).x));
                float2 _7441 = spvUnpackHalf2x16((_7373 >> 16u) & 65535u);
                float _7442 = _7441.x;
                uint _h7448 = f32tof16(mad(_7442, _6252, spvUnpackHalf2x16((_7257 >> 16u) & 65535u).x));
                uint _7493 = _h7395 | (_h7448 << 16u);
                precise float _7501 = spvUnpackHalf2x16(_7493 & 65535u).x + spvUnpackHalf2x16((_7493 >> 16u) & 65535u).x;
                uint _h7502 = f32tof16(_7501);
                precise float _7552 = spvUnpackHalf2x16(_h7502 & 65535u).x + spvUnpackHalf2x16(((_718 & 4294901760u) | _h2507) & 65535u).x;
                uint _h7553 = f32tof16(_7552);
                _194 = (_29[_5883] & 4294901760u) | _h7553;
                precise float _7598 = _7161 * _6410;
                uint _h7599 = f32tof16(_7598);
                precise float _7643 = _7210 * _6459;
                uint _h7644 = f32tof16(_7643);
                uint _7689 = _h7599 | (_h7644 << 16u);
                uint _h7694 = f32tof16(mad(_7390, _6509, spvUnpackHalf2x16(_7689 & 65535u).x));
                uint _h7743 = f32tof16(mad(_7442, _6561, spvUnpackHalf2x16((_7689 >> 16u) & 65535u).x));
                uint _7788 = _h7694 | (_h7743 << 16u);
                precise float _7796 = spvUnpackHalf2x16(_7788 & 65535u).x + spvUnpackHalf2x16((_7788 >> 16u) & 65535u).x;
                uint _h7797 = f32tof16(_7796);
                precise float _7847 = spvUnpackHalf2x16(_h7797 & 65535u).x + spvUnpackHalf2x16(_208 & 65535u).x;
                uint _h7848 = f32tof16(_7847);
                _192 = (_29[_5878] & 4294901760u) | _h7848;
                precise float _7893 = _7161 * _6094;
                uint _h7894 = f32tof16(_7893);
                precise float _7938 = _7210 * _6143;
                uint _h7939 = f32tof16(_7938);
                uint _7984 = _h7894 | (_h7939 << 16u);
                precise float _7985 = _7161 * _6825;
                uint _h7986 = f32tof16(_7985);
                precise float _8030 = _7210 * _6874;
                uint _h8031 = f32tof16(_8030);
                uint _8076 = _h7986 | (_h8031 << 16u);
                uint _h8081 = f32tof16(mad(_7390, _6719, spvUnpackHalf2x16(_7984 & 65535u).x));
                uint _h8130 = f32tof16(mad(_7442, _6771, spvUnpackHalf2x16((_7984 >> 16u) & 65535u).x));
                uint _8175 = _h8081 | (_h8130 << 16u);
                uint _h8180 = f32tof16(mad(_7390, _7055, spvUnpackHalf2x16(_8076 & 65535u).x));
                uint _h8229 = f32tof16(mad(_7442, _7107, spvUnpackHalf2x16((_8076 >> 16u) & 65535u).x));
                uint _8274 = _h8180 | (_h8229 << 16u);
                precise float _8282 = spvUnpackHalf2x16(_8175 & 65535u).x + spvUnpackHalf2x16((_8175 >> 16u) & 65535u).x;
                uint _h8283 = f32tof16(_8282);
                uint _8326 = _h8283;
                precise float _8334 = spvUnpackHalf2x16(_8274 & 65535u).x + spvUnpackHalf2x16((_8274 >> 16u) & 65535u).x;
                uint _h8335 = f32tof16(_8334);
                precise float _8385 = spvUnpackHalf2x16(_8326 & 65535u).x + spvUnpackHalf2x16(_210 & 65535u).x;
                uint _h8386 = f32tof16(_8385);
                _190 = (_8326 & 4294901760u) | _h8386;
                precise float _8437 = spvUnpackHalf2x16(_h8335 & 65535u).x + spvUnpackHalf2x16(((_29[_690] & 4294901760u) | _h3303) & 65535u).x;
                uint _h8438 = f32tof16(_8437);
                _188 = (_4834 & 4294901760u) | _h8438;
                uint _8494 = (((_29[_3358] & 255u) | (((_29[_3358] >> 8u) & 255u) << 8u)) | ((_29[_3362] & 255u) << 16u)) | (((_29[_3362] >> 8u) & 255u) << 24u);
                uint _8508 = ((((_29[_3358] >> 16u) & 255u) | (((_29[_3358] >> 24u) & 255u) << 8u)) | (((_29[_3362] >> 16u) & 255u) << 16u)) | (((_29[_3362] >> 24u) & 255u) << 24u);
                float2 _8510 = spvUnpackHalf2x16(_8508 & 65535u);
                float _8511 = _8510.x;
                precise float _8512 = _8511 * _5965;
                uint _h8513 = f32tof16(_8512);
                float2 _8559 = spvUnpackHalf2x16((_8508 >> 16u) & 65535u);
                float _8560 = _8559.x;
                precise float _8561 = _8560 * _6018;
                uint _h8562 = f32tof16(_8561);
                uint _8607 = _h8513 | (_h8562 << 16u);
                float2 _8609 = spvUnpackHalf2x16(_8494 & 65535u);
                float _8610 = _8609.x;
                uint _h8615 = f32tof16(mad(_8610, _6196, spvUnpackHalf2x16(_8607 & 65535u).x));
                float2 _8661 = spvUnpackHalf2x16((_8494 >> 16u) & 65535u);
                float _8662 = _8661.x;
                uint _h8668 = f32tof16(mad(_8662, _6252, spvUnpackHalf2x16((_8607 >> 16u) & 65535u).x));
                uint _8713 = _h8615 | (_h8668 << 16u);
                precise float _8721 = spvUnpackHalf2x16(_8713 & 65535u).x + spvUnpackHalf2x16((_8713 >> 16u) & 65535u).x;
                uint _h8722 = f32tof16(_8721);
                precise float _8772 = spvUnpackHalf2x16(_h8722 & 65535u).x + spvUnpackHalf2x16(((_29[_695] & 4294901760u) | _h3747) & 65535u).x;
                uint _h8773 = f32tof16(_8772);
                _186 = (_29[_5873] & 4294901760u) | _h8773;
                precise float _8818 = _8511 * _6410;
                uint _h8819 = f32tof16(_8818);
                precise float _8863 = _8560 * _6459;
                uint _h8864 = f32tof16(_8863);
                uint _8909 = _h8819 | (_h8864 << 16u);
                uint _h8914 = f32tof16(mad(_8610, _6509, spvUnpackHalf2x16(_8909 & 65535u).x));
                uint _h8963 = f32tof16(mad(_8662, _6561, spvUnpackHalf2x16((_8909 >> 16u) & 65535u).x));
                uint _9008 = _h8914 | (_h8963 << 16u);
                precise float _9016 = spvUnpackHalf2x16(_9008 & 65535u).x + spvUnpackHalf2x16((_9008 >> 16u) & 65535u).x;
                uint _h9017 = f32tof16(_9016);
                uint _9060 = _h9017;
                precise float _9061 = _8511 * _6094;
                uint _h9062 = f32tof16(_9061);
                precise float _9106 = _8560 * _6143;
                uint _h9107 = f32tof16(_9106);
                uint _9152 = _h9062 | (_h9107 << 16u);
                precise float _9153 = _8511 * _6825;
                uint _h9154 = f32tof16(_9153);
                precise float _9198 = _8560 * _6874;
                uint _h9199 = f32tof16(_9198);
                uint _9244 = _h9154 | (_h9199 << 16u);
                precise float _9251 = spvUnpackHalf2x16(_9060 & 65535u).x + spvUnpackHalf2x16(_212 & 65535u).x;
                uint _h9252 = f32tof16(_9251);
                _184 = (_9060 & 4294901760u) | _h9252;
                uint _h9301 = f32tof16(mad(_8610, _6719, spvUnpackHalf2x16(_9152 & 65535u).x));
                uint _h9350 = f32tof16(mad(_8662, _6771, spvUnpackHalf2x16((_9152 >> 16u) & 65535u).x));
                uint _9395 = _h9301 | (_h9350 << 16u);
                uint _h9400 = f32tof16(mad(_8610, _7055, spvUnpackHalf2x16(_9244 & 65535u).x));
                uint _h9449 = f32tof16(mad(_8662, _7107, spvUnpackHalf2x16((_9244 >> 16u) & 65535u).x));
                uint _9494 = _h9400 | (_h9449 << 16u);
                precise float _9502 = spvUnpackHalf2x16(_9395 & 65535u).x + spvUnpackHalf2x16((_9395 >> 16u) & 65535u).x;
                uint _h9503 = f32tof16(_9502);
                uint _9546 = _h9503;
                precise float _9554 = spvUnpackHalf2x16(_9494 & 65535u).x + spvUnpackHalf2x16((_9494 >> 16u) & 65535u).x;
                uint _h9555 = f32tof16(_9554);
                uint _9598 = _h9555;
                precise float _9605 = spvUnpackHalf2x16(_9546 & 65535u).x + spvUnpackHalf2x16(_214 & 65535u).x;
                uint _h9606 = f32tof16(_9605);
                _182 = (_9546 & 4294901760u) | _h9606;
                precise float _9657 = spvUnpackHalf2x16(_9598 & 65535u).x + spvUnpackHalf2x16(((_641 & 4294901760u) | _h4556) & 65535u).x;
                uint _h9658 = f32tof16(_9657);
                _180 = (_9598 & 4294901760u) | _h9658;
                uint _9714 = (((_29[_4611] & 255u) | (((_29[_4611] >> 8u) & 255u) << 8u)) | ((_29[_4615] & 255u) << 16u)) | (((_29[_4615] >> 8u) & 255u) << 24u);
                float2 _9716 = spvUnpackHalf2x16(_7387 & 65535u);
                float _9717 = _9716.x;
                precise float _9718 = _9717 * _5965;
                uint _h9719 = f32tof16(_9718);
                float2 _9765 = spvUnpackHalf2x16((_7387 >> 16u) & 65535u);
                float _9766 = _9765.x;
                precise float _9767 = _9766 * _6018;
                uint _h9768 = f32tof16(_9767);
                uint _9813 = _h9719 | (_h9768 << 16u);
                float2 _9815 = spvUnpackHalf2x16(_9714 & 65535u);
                float _9816 = _9815.x;
                uint _h9821 = f32tof16(mad(_9816, _6196, spvUnpackHalf2x16(_9813 & 65535u).x));
                float2 _9867 = spvUnpackHalf2x16((_9714 >> 16u) & 65535u);
                float _9868 = _9867.x;
                uint _h9874 = f32tof16(mad(_9868, _6252, spvUnpackHalf2x16((_9813 >> 16u) & 65535u).x));
                uint _9919 = _h9821 | (_h9874 << 16u);
                precise float _9920 = _9717 * _6410;
                uint _h9921 = f32tof16(_9920);
                precise float _9965 = _9766 * _6459;
                uint _h9966 = f32tof16(_9965);
                uint _10011 = _h9921 | (_h9966 << 16u);
                precise float _10019 = spvUnpackHalf2x16(_9919 & 65535u).x + spvUnpackHalf2x16((_9919 >> 16u) & 65535u).x;
                uint _h10020 = f32tof16(_10019);
                precise float _10070 = spvUnpackHalf2x16(_h10020 & 65535u).x + spvUnpackHalf2x16(_5045 & 65535u).x;
                uint _h10071 = f32tof16(_10070);
                _178 = (_5045 & 4294901760u) | _h10071;
                uint _h10120 = f32tof16(mad(_9816, _6509, spvUnpackHalf2x16(_10011 & 65535u).x));
                uint _h10169 = f32tof16(mad(_9868, _6561, spvUnpackHalf2x16((_10011 >> 16u) & 65535u).x));
                uint _10214 = _h10120 | (_h10169 << 16u);
                precise float _10222 = spvUnpackHalf2x16(_10214 & 65535u).x + spvUnpackHalf2x16((_10214 >> 16u) & 65535u).x;
                uint _h10223 = f32tof16(_10222);
                precise float _10273 = spvUnpackHalf2x16(_h10223 & 65535u).x + spvUnpackHalf2x16(_5440 & 65535u).x;
                uint _h10274 = f32tof16(_10273);
                _176 = (_5440 & 4294901760u) | _h10274;
                precise float _10319 = _9717 * _6094;
                uint _h10320 = f32tof16(_10319);
                precise float _10364 = _9766 * _6143;
                uint _h10365 = f32tof16(_10364);
                uint _10410 = _h10320 | (_h10365 << 16u);
                precise float _10411 = _9717 * _6825;
                uint _h10412 = f32tof16(_10411);
                precise float _10456 = _9766 * _6874;
                uint _h10457 = f32tof16(_10456);
                uint _10502 = _h10412 | (_h10457 << 16u);
                uint _h10507 = f32tof16(mad(_9816, _6719, spvUnpackHalf2x16(_10410 & 65535u).x));
                uint _h10556 = f32tof16(mad(_9868, _6771, spvUnpackHalf2x16((_10410 >> 16u) & 65535u).x));
                uint _10601 = _h10507 | (_h10556 << 16u);
                uint _h10606 = f32tof16(mad(_9816, _7055, spvUnpackHalf2x16(_10502 & 65535u).x));
                uint _h10655 = f32tof16(mad(_9868, _7107, spvUnpackHalf2x16((_10502 >> 16u) & 65535u).x));
                uint _10700 = _h10606 | (_h10655 << 16u);
                precise float _10708 = spvUnpackHalf2x16(_10601 & 65535u).x + spvUnpackHalf2x16((_10601 >> 16u) & 65535u).x;
                uint _h10709 = f32tof16(_10708);
                precise float _10760 = spvUnpackHalf2x16(_10700 & 65535u).x + spvUnpackHalf2x16((_10700 >> 16u) & 65535u).x;
                uint _h10761 = f32tof16(_10760);
                precise float _10811 = spvUnpackHalf2x16(_h10709 & 65535u).x + spvUnpackHalf2x16(_5545 & 65535u).x;
                uint _h10812 = f32tof16(_10811);
                _174 = (_5545 & 4294901760u) | _h10812;
                precise float _10863 = spvUnpackHalf2x16(_h10761 & 65535u).x + spvUnpackHalf2x16(((_756 & 4294901760u) | _h5810) & 65535u).x;
                uint _h10864 = f32tof16(_10863);
                _172 = (_5919 & 4294901760u) | _h10864;
                if (_4397)
                {
                    break;
                }
                else
                {
                    _623 = _624;
                    _625 = _172;
                    _626 = _174;
                    _627 = _176;
                    _628 = _178;
                    _629 = _180;
                    _630 = _182;
                    _631 = _184;
                    _632 = _186;
                    _633 = _188;
                    _634 = _190;
                    _635 = _192;
                    _636 = _194;
                    _637 = _196;
                    _638 = _198;
                    _639 = _200;
                    _640 = _202;
                    _641 = 16778500u;
                    _642 = _206;
                    _643 = _208;
                    _644 = _210;
                    _645 = _212;
                    _646 = _214;
                    continue;
                }
            }
            AllMemoryBarrierWithGroupSync();
            _170 = _169 + 64u;
            _168 = _167 + 1u;
            if ((_170 >= _109) || (_168 >= 4096u))
            {
                break;
            }
            else
            {
                _167 = _168;
                _169 = _170;
                _171 = _172;
                _173 = _174;
                _175 = _176;
                _177 = _178;
                _179 = _180;
                _181 = _182;
                _183 = _184;
                _185 = _186;
                _187 = _188;
                _189 = _190;
                _191 = _192;
                _193 = _194;
                _195 = _196;
                _197 = _198;
                _199 = _200;
                _201 = _202;
                _203 = 16778500u;
                _205 = _206;
                _207 = _208;
                _209 = _210;
                _211 = _212;
                _213 = _214;
                continue;
            }
        }
        _10918 = _142;
        _10919 = _131;
        _10920 = _172;
        _10921 = _174;
        _10922 = _176;
        _10923 = _178;
        _10924 = _180;
        _10925 = _182;
        _10926 = _184;
        _10927 = _186;
        _10928 = _188;
        _10929 = _190;
        _10930 = _192;
        _10931 = _194;
        _10932 = _196;
        _10933 = _198;
        _10934 = _200;
        _10935 = _202;
    }
    bool _10937 = _101 <= _10918;
    if (!(_10937 || (_97 <= _10919)))
    {
        uint _10949 = (_10935 & 65535u) | ((_10934 & 65535u) << 16u);
        uint _10953 = (_10933 & 65535u) | ((_10932 & 65535u) << 16u);
        uint _10967 = tbl_32;
        uint _10970 = min((((LARP_DIRECT_OR(128, heap_bab(_74)).Load(min(_73, 2147483584u)) << 3u) + ((_101 * _10919) + _10918)) >> 2u), 134217727u);
        uint4 _10971 = heap_rwbuf4(_10967)[_10970];
        uint _10977 = (_10971.x & 65535u) | ((_10971.y & 65535u) << 16u);
        uint _10983 = (_10971.z & 65535u) | ((_10971.w & 65535u) << 16u);
        precise float _10990 = spvUnpackHalf2x16(_10977 & 65535u).x + spvUnpackHalf2x16(_10949 & 65535u).x;
        uint _h10991 = f32tof16(_10990);
        precise float _11043 = spvUnpackHalf2x16((_10977 >> 16u) & 65535u).x + spvUnpackHalf2x16((_10949 >> 16u) & 65535u).x;
        uint _h11044 = f32tof16(_11043);
        uint _11089 = _h10991 | (_h11044 << 16u);
        precise float _11096 = spvUnpackHalf2x16(_10983 & 65535u).x + spvUnpackHalf2x16(_10953 & 65535u).x;
        uint _h11097 = f32tof16(_11096);
        precise float _11149 = spvUnpackHalf2x16((_10983 >> 16u) & 65535u).x + spvUnpackHalf2x16((_10953 >> 16u) & 65535u).x;
        uint _h11150 = f32tof16(_11149);
        uint _11195 = _h11097 | (_h11150 << 16u);
        heap_rwbuf4(_10967)[_10970] = uint4(_11089 & 65535u, (_11089 >> 16u) & 65535u, _11195 & 65535u, (_11195 >> 16u) & 65535u);
    }
    uint _11203 = 1u | _10919;
    if (!((_97 <= _11203) || _10937))
    {
        uint _11216 = (_10931 & 65535u) | ((_10930 & 65535u) << 16u);
        uint _11220 = (_10929 & 65535u) | ((_10928 & 65535u) << 16u);
        uint _11234 = tbl_32;
        uint _11237 = min((((LARP_DIRECT_OR(128, heap_bab(_74)).Load(min(_73, 2147483584u)) << 3u) + ((_101 * _11203) + _10918)) >> 2u), 134217727u);
        uint4 _11238 = heap_rwbuf4(_11234)[_11237];
        uint _11244 = (_11238.x & 65535u) | ((_11238.y & 65535u) << 16u);
        uint _11250 = (_11238.z & 65535u) | ((_11238.w & 65535u) << 16u);
        precise float _11257 = spvUnpackHalf2x16(_11244 & 65535u).x + spvUnpackHalf2x16(_11216 & 65535u).x;
        uint _h11258 = f32tof16(_11257);
        precise float _11310 = spvUnpackHalf2x16((_11244 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11216 >> 16u) & 65535u).x;
        uint _h11311 = f32tof16(_11310);
        uint _11356 = _h11258 | (_h11311 << 16u);
        precise float _11363 = spvUnpackHalf2x16(_11250 & 65535u).x + spvUnpackHalf2x16(_11220 & 65535u).x;
        uint _h11364 = f32tof16(_11363);
        precise float _11416 = spvUnpackHalf2x16((_11250 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11220 >> 16u) & 65535u).x;
        uint _h11417 = f32tof16(_11416);
        uint _11462 = _h11364 | (_h11417 << 16u);
        heap_rwbuf4(_11234)[_11237] = uint4(_11356 & 65535u, (_11356 >> 16u) & 65535u, _11462 & 65535u, (_11462 >> 16u) & 65535u);
    }
    uint _11470 = 2u | _10919;
    if (!((_97 <= _11470) || _10937))
    {
        uint _11483 = (_10927 & 65535u) | ((_10926 & 65535u) << 16u);
        uint _11487 = (_10925 & 65535u) | ((_10924 & 65535u) << 16u);
        uint _11501 = tbl_32;
        uint _11504 = min((((LARP_DIRECT_OR(128, heap_bab(_74)).Load(min(_73, 2147483584u)) << 3u) + ((_101 * _11470) + _10918)) >> 2u), 134217727u);
        uint4 _11505 = heap_rwbuf4(_11501)[_11504];
        uint _11511 = (_11505.x & 65535u) | ((_11505.y & 65535u) << 16u);
        uint _11517 = (_11505.z & 65535u) | ((_11505.w & 65535u) << 16u);
        precise float _11524 = spvUnpackHalf2x16(_11511 & 65535u).x + spvUnpackHalf2x16(_11483 & 65535u).x;
        uint _h11525 = f32tof16(_11524);
        precise float _11577 = spvUnpackHalf2x16((_11511 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11483 >> 16u) & 65535u).x;
        uint _h11578 = f32tof16(_11577);
        uint _11623 = _h11525 | (_h11578 << 16u);
        precise float _11630 = spvUnpackHalf2x16(_11517 & 65535u).x + spvUnpackHalf2x16(_11487 & 65535u).x;
        uint _h11631 = f32tof16(_11630);
        precise float _11683 = spvUnpackHalf2x16((_11517 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11487 >> 16u) & 65535u).x;
        uint _h11684 = f32tof16(_11683);
        uint _11729 = _h11631 | (_h11684 << 16u);
        heap_rwbuf4(_11501)[_11504] = uint4(_11623 & 65535u, (_11623 >> 16u) & 65535u, _11729 & 65535u, (_11729 >> 16u) & 65535u);
    }
    uint _11737 = 3u | _10919;
    if (!((_97 <= _11737) || _10937))
    {
        uint _11750 = (_10923 & 65535u) | ((_10922 & 65535u) << 16u);
        uint _11754 = (_10921 & 65535u) | ((_10920 & 65535u) << 16u);
        uint _11768 = tbl_32;
        uint _11771 = min((((LARP_DIRECT_OR(128, heap_bab(_74)).Load(min(_73, 2147483584u)) << 3u) + ((_101 * _11737) + _10918)) >> 2u), 134217727u);
        uint4 _11772 = heap_rwbuf4(_11768)[_11771];
        uint _11778 = (_11772.x & 65535u) | ((_11772.y & 65535u) << 16u);
        uint _11784 = (_11772.z & 65535u) | ((_11772.w & 65535u) << 16u);
        precise float _11791 = spvUnpackHalf2x16(_11778 & 65535u).x + spvUnpackHalf2x16(_11750 & 65535u).x;
        uint _h11792 = f32tof16(_11791);
        precise float _11844 = spvUnpackHalf2x16((_11778 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11750 >> 16u) & 65535u).x;
        uint _h11845 = f32tof16(_11844);
        uint _11890 = _h11792 | (_h11845 << 16u);
        precise float _11897 = spvUnpackHalf2x16(_11784 & 65535u).x + spvUnpackHalf2x16(_11754 & 65535u).x;
        uint _h11898 = f32tof16(_11897);
        precise float _11950 = spvUnpackHalf2x16((_11784 >> 16u) & 65535u).x + spvUnpackHalf2x16((_11754 >> 16u) & 65535u).x;
        uint _h11951 = f32tof16(_11950);
        uint _11996 = _h11898 | (_h11951 << 16u);
        heap_rwbuf4(_11768)[_11771] = uint4(_11890 & 65535u, (_11890 >> 16u) & 65535u, _11996 & 65535u, (_11996 >> 16u) & 65535u);
    }
}

[numthreads(16, 16, 1)]
void main(SPIRV_Cross_Input stage_input)
{
    gl_WorkGroupID = stage_input.gl_WorkGroupID;
    gl_LocalInvocationID = stage_input.gl_LocalInvocationID;
    comp_main();
}
