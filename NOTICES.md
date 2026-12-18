# Notices kept as their licences require

Off Record is GPL-3.0-or-later (see `LICENSE`). Parts of it come from other projects whose licences ask
for notices to be kept with the code. They are reproduced here as those licences require.

## worldsmith (trainer options; GPL-3.0-or-later, with a section 7(b) additional term)

The trainer (`crates/larp-hle/src/trainer.rs`, `trainer/`, `settings/trainer.rs`) was ported from
Darner's trainer by trustno1-coder. Its options, the script functions each one calls with their
arguments, flags and values, and the script-function hashes it names are **worldsmith by worldsmithh**
and the worldsmith contributors (WorldSmithTrainerVI, GPL-3.0-or-later). worldsmith's attribution notice,
kept as its section 7(b) additional term asks:

> worldsmith (this menu, its features, its loader, its installer scripts, and the addresses, signatures and methods worked out for it) is by **worldsmithh and the worldsmith contributors** (<https://git.gtahub.st/WorldSmith/WorldSmithTrainerVI>). Banner, logo and menu theme art by **Cavs**. Licence: GPL-3.0-or-later. Code and facts it takes from other projects keep their own credits and licences, named in the code and in the README.
>
> Additional term (GPL-3.0 section 7(b): preservation of author attributions): every copy, fork, port, translation, adaptation or other work that takes code, addresses, signatures, methods or texts from this source must keep this notice and must visibly credit **"worldsmith by worldsmithh"** (and **Cavs** where the art is used) in its documentation and in its about / credits text, including any in-game credits screen.

No art of it is used. In game, the Trainer tab's help shows "worldsmith by worldsmithh".

## gta6master (script call context layout; MIT)

The script update hook (`crates/larp-hle/src/scripthook.rs`) ports ImpulseTriggersVI by okone1995
(GPL-3.0), whose call context layout is adapted from gta6master:

> MIT, Copyright (c) 2026 gta6master contributors

## Other notices in the tree

- AMD D3D12 Memory Allocator (MIT): `crates/larp-gpu/d3d12ma/LICENSE.txt` and `NOTICES.txt`.
- NVIDIA Image Scaling (MIT): `crates/larp-gpu/src/nis/LICENSE.txt`.
