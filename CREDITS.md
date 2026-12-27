# Credits

Off Record is free software under the GNU General Public License, version 3 or later (GPL-3.0-or-later).
See [LICENSE](LICENSE). It is built from the work of the projects and people below. The source keeps each
credit line (project, author, commit) next to the code it covers. Licence notices that other projects
require are kept verbatim in [NOTICES.md](NOTICES.md).

Projects and authors are named as the source names them. A project listed with no licence states none in
the code that credits it.

## Upstream: larp

Off Record is a modified version of **larp**, a compatibility layer that runs an Xbox Series title on
Windows from files the user supplies.

- **LarpCity** ([larpcity/larp](https://github.com/larpcity/larp)), GPL-3.0-or-later. The tree Off Record
  starts from: the translation layer, its shader translator, the D3D12 host, the high-level emulation of the
  console's system libraries, input, audio and the settings menu. Its pull requests and fixes are credited
  in the code. Authors named there include moistman7, java1202, gamingwithhomie, Dyll-Dot, weidana678,
  ExzoTikStyle, lysergia25, Yahiake, SnakeD (gabrielcorreabsb), Mert Bak and Jonathan Goyvaerts, and Mitto
  (the drawn-pipelines residency design).
  Taken in 0.2.0: ray-tracing build fixes (`86ae4598` #5464 by gsucristo, `668486fa` #6369 by gamingwithhomie,
  `e67348ee` #373 by ExzoTikStyle and vanya890), reflections at the ultra global-illumination tier (PR #5225 by
  zeldapkmn), a shadow filter chosen for the whole wave (`28560643` #5601 by Christopher Pearce), least mip levels of cube samples (`4249fbfa` #3832 by
  RomanFama592, with Altroo), border modes of `gather4_l` (`b824b0d2` #171 by Logan1h), lane permutes
  (`45ed524c` #6294 by Yahiake), not-a-number sort keys (`905c8040` by aptenstudio), guarded group-memory reads
  (`94d17b14` #5329 by Yaroslav Gontovoy), the tiled cascade shadows' rewrite (`9e7b1c3c` #5603 by jstBRA), the
  checkerboard shadow tracer (`5c252054` #313 by Sophia / TaylorIsBlue: a tile's entry read behind a barrier, with its test), the hair colour tables (#3450) and the upscaler's
  bias mask (#1558).
- **CNF's original larp** ("CNF-Larp", base commit `1c2a608`), GPL-3.0-or-later. The base LarpCity started
  from. Code adapted from CNF-Larp `72dadfb` is in `crates/larp-gpu/src/host.rs`.
- **VIctory** by Marvisak and contributors ([Marvisak/VIctory](https://github.com/Marvisak/VIctory)),
  GPL-3.0-or-later. The project larp is a modified version of. Commits ported or followed in the code
  include `4243a96a`, `da82e444` and `9a6c829d6` by cool_fox (descriptor strides, shader lowering, the
  buffer tests), `077f9da` by Bruno Magalhães (lane pairs in the shader IR), VIctory #1461 (the static
  sampler table), its constrained-before-quiesced lifecycle delivery and its save recovery rule.

LarpCity's contributors, as its README credited them: vanya890, ZerefDragnee1l, Kal0s-design,
weidana678-star, snakeed, erdtreefaithful, yyc160, kadiratesdev, ambrosia-works, Lakanya, smacket-dev,
prikhi, SteamEngineAmur, ExzoTikStyle, unluckiestly, mikakod, az1111mb, HolyRoses, DriifterSelf, Logan1h,
iws322112, rtho782, kirksw, talfour, Sans0001010, owsware, Bud-Open, Dyll-Dot, Skilletz-ttv, Spo7ty,
iceboerg00, Bov3rs, Zelbrad, StormicK, MrStuffnStuff, cadae, r32601366, greedtv92, IndianStalker, Kassadd,
860776819, Logard0, Lynat1k, Wraithstalker90, H-Bole, Magn-coder, SheppardX, Omnicrash and compl3xity1337.

## Darner

**Darner** by TrustNo1 (trustno1-coder) and contributors ([tyr0nsur/Darner](https://github.com/tyr0nsur/Darner)
and its main repository), GPL-3.0 / GPL-3.0-or-later. Contributors named in the ported code include Paul
Hachmang, Khaled Abbas, untried844 and Jesper-Andersson.

What Off Record takes from Darner, with the commits the code cites:

- Mouse and keyboard support: bindings, the 1:1 mouse look hook, map and menu mouse (release v2026.12.04.01).
- DualSense HID, button prompts, `nv-profile`, HDR10, exposure, AMD `amdxc64` fixes, phone audio, the direct
  mouse camera and the Z-ROX controller hold.
- The DLSS history restart after a frame DLSS did not upscale, the record-set guard
  (`apps/larp/src/record_guard.rs`) and DirectStorage zlib chunks decoded by libdeflate (release v2026.12.08.01).
- DLSS Ray Reconstruction and its guides, by Paul Hachmang (`e110c35b`, `6ff6730b`, `2ab2c2fd`, `a9049842`,
  `7dce8c19`, `566b54eb`, `bec050f7`, `a89e360f`, `570ecabd`), and the glass smudge and reflection colour
  passes (`c5d44fa5`, `893cc7f2`).
- The small-card stream budget (`6fad0617`, `aaafc1f4` by trustno1-coder, `abc58a4a` by Khaled Abbas) and the
  camera turn limit taken out (`8d7b3f74`).
- The script update hook, Xbox impulse triggers, vibration strengths and switches, trigger key press strength,
  and controller bindings and macros (2026-12-14; `81d4687d`, `04f7b76b`, `06c8e662`, `3ebf9147`,
  `de4dd7a0`, `734db5eb`).
- The trainer (`06c8e662` to `027b86cf`), photo mode saves (`d7ba1a03`, `507236d4`, `347123d9`) and the GPU
  temperature row (`29ff6f99`).
- The benchmark: the city route, the bench run and the per-frame record (`37d76df6`, `52c914ee`).
- Taken in 0.2.0, by trustno1-coder where no other name stands: loop-invariant code motion (`ce6bd9ca` by
  Jesper-Andersson) and waterfall loops over a register index (`969bdf54` by Jesper-Andersson); the shadow tile
  loop's bound (`4aa5ce6d` by Lucid); reflection repairs with Ray Reconstruction (`d7950894` by Paul Hachmang,
  `66d7c0c5` and `7b7acb84` by BitWuehler, `5dd36bb7`, `333c63ae` and `1a963c15` by luoshengjin, `2b62ac91`,
  `024aed9c`, `cd1ef4ba`); bright clouds in glass and water (`3918ba48`); the water reflections' resolve (`085dc5b9`); `LARP_ANISO`
  (`2290c495`); one rebuild for a walk through the upscaler modes (`850db4ef`); DLSS's jitter count (`ae6d50b3` by
  Jesper-Andersson, `a73884f1` by andrewpozdnakov7); polls that do not sleep (`bb4df555` by andrewpozdnakov7, after
  PR #659 by Nyutt and PR #538 by holoslicer); every form of the character decorations waited for (`c979c189`);
  cutscene bars on wide outputs
  (`3f015d91`); memory ranking (`5cc16033`, `67f13888`); trigger feedback at gear changes and for passengers
  (`f793db13`, `f3b383ea`); thick 3D textures (`0ab5dbef`); thread priorities (`0feb1b3e` by Davetheshrew-git); and the ideas behind
  `LARP_ROOT_CONSTANTS` (`075bf172`, from Vodka's promoted bindings and the Whiskey fork, and `a16566fd`),
  `LARP_ROOT_LISTS` (`72c9f222`), `LARP_HEAP_SPLIT` (`b71ed859`) and `LARP_OWN_PACE` (`f6191ebe`), which are all off by default.
- The hot-path performance bundle (`698373f4`), supersampling (`3054daf6`), native 1440p (`43f6a740`,
  `c123732b`, `c87806e6`, `bb3dc1ba`, `f88bf0b7`), indirect draw fixes (`8d561758` by untried844), pipeline
  blob and crash handling fixes (`d085413c`, `ab62c47`), post-processing switches (`d5cb4901`, `fb6d6844`,
  `1a15691a`, `0277f1a7`, `1d94cb35`, `04007a3d`) and the other fixes cited in the code.

Projects that reached Off Record through Darner:

- **Gimzzy-Larp** 3.0.0 (`recguard.rs`), GPL-3.0-or-later: the origin of the record-set guard.
- **Z-ROX** controller hold patch by Zettrox, GPL-3.0.
- **ImpulseTriggersVI** by okone1995 ([okone1995/ImpulseTriggersVI](https://github.com/okone1995/ImpulseTriggersVI),
  commit `5256d9d`), GPL-3.0: the vehicle trigger feedback model and its defaults, the script functions it
  reads, how their handlers are recognised, and the script call context layout. That layout is in turn
  adapted from an MIT-licensed project whose licence notice is kept verbatim in [NOTICES.md](NOTICES.md)
  and in `crates/larp-hle/src/scripthook.rs`, as its licence requires.

## worldsmith

The trainer's options, the script functions each one calls with their arguments, flags and values, and
the script-function hashes it names are **worldsmith by worldsmithh** and the worldsmith contributors
(WorldSmithTrainerVI), GPL-3.0-or-later. Off Record's trainer was ported from Darner's, by trustno1-coder.
worldsmith's attribution notice, with its GPL-3.0 section 7(b) additional term, is kept verbatim in
[NOTICES.md](NOTICES.md), as that term requires. No worldsmith art is used. In game, the Trainer tab's help
shows "worldsmith by worldsmithh".

## Other GPL projects

- **Kelvaroq** by fablinoo, GPL-3.0-or-later: the host RAM floor (0091/0099), store runs and land stretch in
  the shadow memory, mapped writes of title memory, ray-tracing structure input layouts, and the
  DirectStorage file hold.
- **VODKA** by skuza-oss, GPL-3.0-or-later: the non-blocking logger, async resource work, barrier, heap,
  texture heap, mip and submit-ahead changes, bitcode optimisation passes, the Wave32 clouds replacement and
  the release profile (commits `a3afc7a`, `3fa131b`, `cab1ce0`, `88d765f`, `c0014e1`, `3f1f5ef`, `fb9c548`,
  `6d08b4d`, `79a6612`, `60e4ffd` (#1659 by kench3n), `19c68e6`, `8ae22b0`, `7240810`, `3db3d95`, `db5079b`,
  `30e05ef`, `def3cc7`, `c89b114`, `99b03b8`, `175d868`, `2a524c5`). VODKA credits iPixzl/larp `a0267cf`.
  Taken in 0.2.0: ray-query guards (`d6710c4` by skuzadev, crediting Vados2343 #3699 and LiquidChrist), the
  streetlamp profile as a cube array (PandaChanMan #1221, also in LarpSandwich), integer textures in the material
  masks (found by fromthemoonx, #4684), the hair colour tables (#1881), and, through Darner, the water resolve
  (Nerr/larp-nerr `f73e22b` through aqu1nex, #533, and PoolBoyVI, #1285) and each draw's own root constants on
  NVIDIA cards (#3894 by subbon, after #3213 by shiroaki193; `LARP_ROOT_CONSTANTS`, off by default).
- **jaxe** by MrEikka, GPL-3.0-or-later: join wake-ups, heap feeds, async compute lists, queue and slab changes
  and shader emit changes (`64eb9a0`, `ef06405`, `66e37da`, `251ce4f`, `4da2e64`, amd branch `09023980`), and in
  0.2.0 the local lights' second shadow atlas with its tests (`6282ec2` by DexterZoo) and a log of bursts
  (`cee7825` by SovietBearz0r).
- **Vertex Engine** by proneon, GPL-3.0-or-later: the upscaler's bias mask and the cleaning of its inputs
  (`911761c`, both adapted from **tequila** v0.5.0 by recompdev), and the hair colour tables (`5523844`). From
  **tequila** (`690eb38`) also the cube arrays of the streetlamp programs.
- **larpcity-neo** (`46b4dc1` by starmrgamer123-hub), **LumeGX-RDNA1** (`45f73a8` by SonicRaT) and
  **Layne/larp**: structures of cleaned positions built anew, comparison samplers' reduction, and the blur count's
  flags with Ray Reconstruction.
- **Legend** (`c6d629b` by fixafail) by way of **FUNK** (`f0e5e5c`), GPL-3.0-or-later: the layer's own
  texture writes told after their bytes are in. FUNK 2 `7ec1724`: the row shift behind `LARP_ROOT_CONSTANTS_IN_PLACE` (with `LARP_ROOT_CONSTANTS`, off by default).
- **Vertex** 2.0.5 by GIMZZY, GPL-3.0-or-later: the driver cache (from WIESZJAKbuild v1.1.0 by WIESZJAK), the
  PGO build script, heap index kinds and the placement keep boost.
- **DropItLikeItsHot** (larp-dilih) by RicerBoy, GPL-3.0-or-later: the Wave32 pin by c0ldpiston (`f6d3562`),
  AMD fixes (`14adc5e`, `79c0c93f9`), #345 by simo292a, and the copy-back clear with **DelusionFix** v1.6.0
  by DelusionalWizard (larp-dilih 1.2.4.2).
- **larp-amd** forks, GPL-3.0-or-later: iceboerg00/larp-amd (`750aabb`, `5d7f95f`), larp-amd 4.7.4 pull request
  1127 by TheDragonClaw-dev, gamingwithhomie's amd-test `63a8adf4b`, after Belobug's AMD fork `72e748ea`.
- **ReVIctory**: `c8e29fa` by staticman256, `74ff043`, `f165475`, `34dcb01` by SovietBearz0r (from
  foxhound's LDS bounds), `b2fe291` by Zalthor, and its thin command lists design.
- **VIctory-xmem** (lobomfz/VIctory-xmem), GPL-3.0-or-later: the range allocator (upstream PR #466 by
  vMohammad24), `f77bfe4` by zeex64, DualSense haptics and trigger effects (#273, `f9b5585`), and Bink
  handling (`0a4aadf`, `25b1a09`, with C-GDev's fork PR 613 `75fe122c` and CuteBooty/victory-8gb).
- **VIctory-RTX** `7ef45ba4` and longroad `630bdb4`; **VIctory-Hydra** by ToLIManl (`ecbd78be7`);
  **DexNom/VIctory** PR 62; **tomasoft/larp** `1c7f13e89` by Tom Stefanou; **Beer-by-Foxhound** `7cfbd14` by
  readmet3xt-lab (GPL-3.0-or-later), as adopted by VODKA.
- **larp-more-better** (a branch of **larp-frontier** by CuddlyBlanket), GPL-3.0-or-later: the one-wave LDS
  lowering behind `LARP_ONE_WAVE_LDS` (group meetings, wave ORs and first-lane reads in
  `crates/larp-shader/src/emit/lower/one_wave.rs`) and its tests, from `862f596` (v0.7.0-experimental) and
  its v0.6.2 groundwork `4d2ba45`. In 0.2.0 also PRs #516, #517 and #518 by xueyinsama (kept answers, structure
  sizes and pools, texture lingers) and PRs #571 and #578 by manupa14.
- **PengVIn**, GPL-3.0-or-later, from `9293224`: the record pool grown to 80,000 records (`atMemoryPool`), skipped looping Bink movies kept moving (with the opening movie never skipped), the phone's exposure step and the saved HDR calibration kept at launch. The first fix of the record pool's crash was
  **larp-huang**'s poolfix by garlique (`07ec96e`, `3a718cd`, `8ffcfe8`), GPL-3.0-or-later.
- **SHADDER** `02ce6d8` by shadder6, with rules by hasmangreg, ivorycrayon, rison1337 and adwen-007: the pool
  heap and card memory sharing.
- **SAS CNF LARP LAUNCHER** 1.4.2 by SASKOMANDO, GPL-3.0: found the camera turn limit (taken as LarpCity
  PR 3362 by moistman7).
- **VIscosity** by FrancescoGelosoEterea (author marquezini, commit `d8db7a0`), GPL-3.0: DualShock 4 reading,
  rumble reports and their tests.
- **Fidelity** by 808squigg (808squigg/Fidelity), GPL-3.0-or-later, commits `4495467`..`fd1500e`: the ray-traced
  local shadows' atlas layout and denoise passes (carrying larp #2806 by eipastel), the test
  `crates/larp-shader/tests/shadow_atlas.rs`, and the ray-traced sun shadows' cut-out alpha test, four rays a
  pixel and full-rate leaf blocks (`shaders/replace/sun_*.hlsli`). The local shadows' whole-wave rules match
  Fidelity's, which credits Affluentlizard via Frontier; their first sources are opex `bf038897` (ParkerMcI)
  and Pyiner `fa3870da` (larp PR #3854). The tile reductions over both host waves match Hyperport (mr-zetra,
  crediting sov87). In 0.2.0 also the tree quality rule that keeps the imposter hand-off (tree v10, `4495467`),
  branches around a sample taken by the quad, the raw sun shadow for Ray Reconstruction (`fd1500e`, from
  Beer-by-Foxhound) and text tests of the replacements (`3123403`).
- **XCL** by ivall ([ivall/xcl](https://github.com/ivall/xcl)), GPL-2.0-only: a behavioural reference only.
  No XCL code is copied. Its PR #1053 gave the idea for the Bink handling.
- The PS5 frame generator shader (`mvfg.comp` of a "ps5-mvfg" fork) is the base of
  `crates/larp-gpu/src/mvfg.hlsl`.

## Permissively licensed code in the tree

- **D3D12 Memory Allocator** (D3D12MA) v3.3.0 by AMD, MIT. Vendored with local changes in
  `crates/larp-gpu/d3d12ma/` (changes listed in `LOCAL-CHANGES.md`; licence in `LICENSE.txt` and
  `NOTICES.txt`). "Copyright (c) 2019-2026 Advanced Micro Devices, Inc. All rights reserved."
- **NVIDIA Image Scaling SDK** (NIS) v1.0.3, MIT. Vendored unchanged in `crates/larp-gpu/src/nis/` (licence
  in `LICENSE.txt`). "Copyright(c) 2022 NVIDIA CORPORATION & AFFILIATES. All rights reserved."
- **AMD addrlib**, as shipped in Mesa (`src/amd/addrlib`), MIT: the texture tiling algorithm and micro-tile
  tables in `crates/larp-formats/src/texture.rs`. "Copyright (C) 2007-2026 Advanced Micro Devices, Inc. All
  rights reserved."
- **Mesa ACO** opcode table (`aco_opcodes.py`, tag mesa-22.3.0), MIT: generated into
  `crates/larp-shader/src/gfx10/opcodes.rs`. "Copyright (c) 2018 Valve Corporation"
- **libdeflate** by Eric Biggers ([ebiggers/libdeflate](https://github.com/ebiggers/libdeflate)), MIT, through
  the `libdeflater` crate (Apache-2.0).
- Other Rust crates, each under its own licence (see `Cargo.toml` and `Cargo.lock`), among them iced-x86
  (MIT), zlib-rs (Zlib), fast-bcpack (MIT OR Apache-2.0), opus-pure (BSD-3-Clause) and mimalloc (MIT,
  Microsoft).

Used as references only, with no code copied: vkd3d-proton, LLVM (`SIDefines.h`) and Mesa (`ac_formats.c`,
RADV). Constants and result names from NVIDIA's DLSS SDK headers and AMD's FidelityFX API headers are used
to call those libraries at run time. Off Record links none of their code.

## Runtime files in the release zip

These files are their owners' own redistributable files. They are not covered by Off Record's GPL licence.
The licence files next to them govern them.

- **NVIDIA DLSS** (`bin\dlss\nvngx_dlss.dll`, `nvngx_dlssd.dll`, `nvngx_dlssg.dll`): DLSS Super Resolution,
  Ray Reconstruction and frame generation. Licence: `bin\dlss\nvngx_dlss.license.txt` (NVIDIA RTX SDKs
  licence).
- **NVIDIA Streamline** (`bin\streamline\sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.pcl.dll`,
  and `nvngx_dlssg.dll`). Licence: `bin\streamline\streamline.license.txt` (and
  `nvngx_dlss.license.txt` for the DLSS model).
- **NVIDIA Reflex** (`bin\streamline\sl.reflex.dll`). Licence: `bin\streamline\reflex.license.txt`.
- **Microsoft DirectX 12 Agility SDK** runtime (`bin\D3D12\D3D12Core.dll`, version 1.620), under the
  Agility SDK licence.
- **Microsoft Visual C++ runtime** (`bin\msvcp140.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`), under the
  Visual C++ Redistributable licence.
- **SDL 3.4.22** (`bin\SDL3.dll`, the official win32-x64 build from libsdl-org/SDL): Switch Pro, 8BitDo and
  generic pads. zlib licence: `bin\LICENSE-SDL3.txt`.

NVIDIA, DLSS and Reflex are trademarks of NVIDIA Corporation. Microsoft and DirectX are trademarks of the
Microsoft group of companies. The driver's own files (`_nvngx.dll`, `nvapi64.dll`, `nvml.dll`) are loaded
from the installed driver and are not shipped.
