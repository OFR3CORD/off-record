"""make_variants.py [--check]: puts the LARP_SUN_RAYS switch into the sun shadow replacements' sites.

Run once from the repository's root on the sources as they were before (each site tracing three extra
rays); it is kept so the edit can be read and repeated. With --check it changes nothing and prints, for
every site, where the disc's centre it names comes from.

Each site of sun_supersample.hlsli (a block that begins `uint4 ss_lanes = WaveActiveBallot(true);`):
- is wrapped in `#if 1 < LARP_SUN_RAYS`, so the one-ray variant has none of it;
- takes, with LARP_SUN_RAYS 2, one extra direction: the pixel's own point of the sun's disc mirrored through
  the disc's centre (sun_ss_mirror), in place of the three wave reads;
- loops SUN_SS_EXTRA times (3, or 1) and picks its direction with SUN_SS_PICK.
With LARP_SUN_RAYS 4 (or undefined) the tokens the compiler sees are those of before.

Not done here, by hand in the same change: the two lines that clear the extra rays' counts between the two
groups a half-rate dispatch runs (1250dc0656b3c091 and 813783478ebb80e6, under LARP_SUN_TWO_GROUPS) are
under `#if 1 < LARP_SUN_RAYS` too; the one-ray variant has no such counts and does not compile without it.

The disc's centre ("base": the light's axis times the point's cosine) of a site:
- a site that already names it for Ray Reconstruction (sun_ss_direction's five-argument form): that one;
- a site whose direction's parts are `mad(T1.c, s, mad(T2.c, t, B_c))` (the two tangent rows' parts and the
  rest): float3(B_x, B_y, B_z), checked: the same two rows and scalars in x, y and z;
- a site whose parts are `B_c + O_c`, B_c a product of two scalars and O_c a sum: float3(B_x, B_y, B_z);
- a site whose direction is carried from an earlier site of the same pixel (`asfloat(register)`): the base of
  the nearest site before it that has its own, as the Ray Reconstruction sites take it; checked where the
  register is set from that site's direction (`asuint(part)`), reported where it is not found.
"""
import glob, os, re, sys

CHECK = "--check" in sys.argv
DEF = re.compile(r"\s*(?:precise )?(?:float|uint) (_\d+) = (.*);\s*$")
MAD = re.compile(r"mad\((_\d+)\.([xyz]), (_\d+), mad\((_\d+)\.([xyz]), (_\d+), (_\d+)\)\)$")
SUM = re.compile(r"(_\d+) \+ (_\d+)$")
PROD = re.compile(r"(_\d+) \* (_\d+)$")
ASF = re.compile(r"asfloat\((_\d+)\)$")


def own_base(defs, parts, at):
    """The base of a direction whose parts are defined before line `at`, or None."""
    exprs = []
    for p in parts:
        d = [e for (i, e) in defs.get(p, []) if i < at]
        if len(d) != 1:
            return None, "a part with %d definitions" % len(d)
        exprs.append(d[0])
    mads = [MAD.match(e) for e in exprs]
    if all(mads):
        g = [m.groups() for m in mads]
        same = len({(x[0], x[2], x[3], x[5]) for x in g}) == 1
        comps = [x[1] for x in g] == ["x", "y", "z"] and [x[4] for x in g] == ["x", "y", "z"]
        if not (same and comps):
            raise SystemExit("mad form does not hold: %r" % (exprs,))
        return [x[6] for x in g], "mad"
    sums = [SUM.match(e) for e in exprs]
    if all(sums):
        base = []
        for m in sums:
            a, b = m.groups()
            da = [e for (i, e) in defs.get(a, []) if i < at]
            db = [e for (i, e) in defs.get(b, []) if i < at]
            if not (len(da) == 1 and len(db) == 1 and PROD.match(da[0]) and SUM.match(db[0])):
                raise SystemExit("sum form does not hold: %s = %s + %s (%r, %r)" % (m.string, a, b, da, db))
            base.append(a)
        return base, "sum"
    if all(ASF.match(e) for e in exprs):
        return None, [ASF.match(e).group(1) for e in exprs]
    raise SystemExit("unknown direction form: %r" % (exprs,))


def carried(lines, registers, parts):
    """Whether each register is somewhere set from asuint() of the matching part."""
    asu = {}
    for l in lines:
        m = re.match(r"\s*uint (_\d+) = asuint\((_\d+)\);", l)
        if m:
            asu[m.group(1)] = m.group(2)
    ok = True
    for r, p in zip(registers, parts):
        sets = [m.group(1) for l in lines if (m := re.match(r"\s*%s = (_\d+);" % r, l))]
        ok = ok and any(asu.get(s) == p for s in sets)
    return ok


def edit(path):
    text = open(path, encoding="utf-8", newline="").read()
    nl = "\r\n" if "\r\n" in text else "\n"
    lines = text.split(nl)
    if not any("uint4 ss_lanes = WaveActiveBallot(true);" in l for l in lines):
        return 0
    defs = {}
    for i, l in enumerate(lines):
        m = DEF.match(l)
        if m:
            defs.setdefault(m.group(1), []).append((i, m.group(2)))
    out, sites, last_dir, last_own, i = [], 0, None, None, 0
    close_at = {}
    name = os.path.basename(path)[:16]
    while i < len(lines):
        l = lines[i]
        m = re.search(r"float3 rq_direction = float3\((_\d+), (_\d+), (_\d+)\);", l)
        if m:
            last_dir = m.groups()
        if i in close_at:
            out.append(l)
            out.append("#endif")
            i += 1
            continue
        if "uint4 ss_lanes = WaveActiveBallot(true);" in l:
            ind = l[: len(l) - len(l.lstrip())]
            d = lines[i + 1 : i + 4]
            for k, dl in enumerate(d, 1):
                assert re.match(r"\s*float3 ss_d%d = sun_ss_direction\(.*, %du\);$" % (k, k), dl), dl
            rr = re.match(r"\s*float3 ss_d1 = sun_ss_direction\(asuint\([^)]*\), (float3\(_\d+, _\d+, _\d+\)), rq_direction, ss_lanes, 1u\);", d[0])
            if rr:
                base, how = rr.group(1), "named for Ray Reconstruction"
                last_own = (base, last_dir)
            else:
                assert d[0].strip() == "float3 ss_d1 = sun_ss_direction(rq_direction, ss_lanes, 1u);", d[0]
                b, form = own_base(defs, last_dir, i)
                if b:
                    base, how = "float3(%s)" % ", ".join(b), form
                    last_own = (base, last_dir)
                else:
                    assert last_own, "a carried direction before any site with its own"
                    base = last_own[0]
                    how = "carried, the site before's" + ("" if carried(lines, form, last_own[1]) else " (NOT found set from its parts)")
            print("%s line %5d: %-40s %s" % (name, i + 1, base, how))
            # the block's opening brace: the nearest `{` line above, comments between
            j = len(out) - 1
            while out[j].strip() != "{":
                assert out[j].strip().startswith("//"), out[j]
                j -= 1
            bind = out[j][: len(out[j]) - len(out[j].lstrip())]
            out.insert(j, "#if 1 < LARP_SUN_RAYS")
            e = i
            while not (lines[e].rstrip() == bind + "}"):
                e += 1
            close_at[e] = True
            out.append("#if 2 == LARP_SUN_RAYS")
            out.append("%s// two rays: the pixel's own point mirrored through the disc's centre (sun_supersample.hlsli)" % ind)
            out.append("%sfloat3 ss_d1 = sun_ss_mirror(%s, rq_direction);" % (ind, base))
            out.append("#else")
            out.extend(lines[i : i + 4])
            out.append("#endif")
            i += 4
            sites += 1
            continue
        if l.strip() == "[loop]" and "for (uint ss_k = 0u; ss_k < 3u; ss_k++)" in lines[i + 1]:
            out.append(l.replace("[loop]", "SUN_SS_LOOP"))
            out.append(lines[i + 1].replace("ss_k < 3u", "ss_k < SUN_SS_EXTRA"))
            i += 2
            continue
        assert "ss_k < 3u" not in l, (path, i + 1)
        if "float3 ss_d = (0u == ss_k) ? ss_d1 : ((1u == ss_k) ? ss_d2 : ss_d3);" in l:
            l = l.replace("(0u == ss_k) ? ss_d1 : ((1u == ss_k) ? ss_d2 : ss_d3)", "SUN_SS_PICK(ss_k, ss_d1, ss_d2, ss_d3)")
        out.append(l)
        i += 1
    assert len(close_at) == sites
    new = nl.join(out)
    assert new.count("SUN_SS_LOOP") == sites and new.count("SUN_SS_EXTRA") == sites and new.count("SUN_SS_PICK(") == sites, path
    if not CHECK:
        open(path, "w", encoding="utf-8", newline="").write(new)
    return sites


total = 0
for f in sorted(glob.glob("shaders/replace/*.compute.hlsl")):
    total += edit(f)
print("sites: %d" % total)
