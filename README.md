<p align="center">
  <img src="assets/logo.png" alt="Off Record logo" width="160">
</p>

<p align="center"><b>Play your own Xbox Series game files on a Windows PC.</b></p>

<p align="center"><a href="https://fluxer.gg/xFVlE0K0"><b>Join the Off Record community on Fluxer</b></a> · <a href="https://github.com/OFR3CORD/off-record/releases">Download</a></p>

# Off Record

## What Off Record is

Off Record is a translation layer. It runs an Xbox Series title's own files on a Windows PC, using
Direct3D 12 for the graphics. It translates the console's graphics, audio, input and system calls into
their Windows equivalents while the game runs.

**What you need:** your own legally obtained copy of the game's files. Off Record does not include any
game files, and it does not tell you where to get them.

**What the release zip includes:**

- The Off Record translation layer (`bin\off-record.exe`) and its shader fixes (`bin\shader-replace\`).
- The Off Record launcher (`off-record-launcher.exe`, source in `launcher/`).
- NVIDIA's own redistributable runtime files for DLSS (`bin\dlss\`), Streamline and Reflex
  (`bin\streamline\`), as NVIDIA distributes them. These files are not covered by Off Record's GPL licence.
  The NVIDIA licence files next to them govern them (`nvngx_dlss.license.txt`, `streamline.license.txt`
  and `reflex.license.txt`).
- Microsoft's Direct3D 12 Agility SDK runtime (`bin\D3D12\D3D12Core.dll`) and the Visual C++ runtime
  DLLs (`msvcp140.dll`, `vcruntime140.dll`, `vcruntime140_1.dll`), under Microsoft's redistribution terms.
- SDL 3 (`bin\SDL3.dll`) for Switch Pro, 8BitDo and generic pads, under its zlib licence
  (`bin\LICENSE-SDL3.txt`).

**What it does not include:** any game files. No game executable, no game archives, no game assets, no
saves.

## Status

This is an early public release. Expect bugs, and expect some scenes to look wrong.

Off Record includes its own shader fixes for shaders that do not translate correctly on their own. It
ships them as compiled DXIL, and your graphics driver compiles them for your card. It translates the rest
of the game's shaders on first run. **The first start is slower** while the shader cache fills. Later
starts reuse the cache and are much faster.

## Tested on

| Part | Model |
|---|---|
| CPU | AMD Ryzen 7 9800X3D (8 cores, 16 threads) |
| RAM | 32 GB |
| GPU | NVIDIA GeForce RTX 4080 SUPER (driver 610.88) |
| OS | Windows 11 Pro 24H2 |

## Performance

| Version | Output | Rendered at | Average fps | 1% low |
|---|---|---|---|---|
| **0.2.0** | 2560x1440 | 1707x960 (DLSS Quality) | **52.6** | **33.8** |
| 0.1.1 | 2560x1440 | 1707x960 (DLSS Quality) | 47.8 | 32.3 |

Each is the mean of two runs, flown on one day in the order 0.1.1, 0.2.0, 0.2.0, 0.1.1, on a warm shader cache at 13:00 game time: ray-traced sun and local shadows on, global illumination High, frame generation off, a 60 fps cap. The graphics card was the limit in all four. Runs with other settings do not compare with these.

Frame generation 2x (DLSS frame generation, RTX 40 series and newer) shows up to twice as many frames as these numbers; we have not benchmarked it yet. Expect lower numbers on the first start while the shader cache fills, and on busy parts of the map.

The numbers come from the built-in [benchmark](#benchmark) on the PC above.

## Requirements

- **Windows:** Windows 10 22H2 or Windows 11, 64-bit. Windows 11 24H2 or later is recommended: it lets
  Off Record use GPU upload heaps on cards with Resizable BAR.
- **Graphics card:** a Direct3D 12 card with DirectX Raytracing (DXR) tier 1.1, shader model 6.6 mesh
  shaders and `SV_Barycentrics`. In practice, this means an **NVIDIA GeForce RTX 20 series or newer**, or an
  **AMD Radeon RX 6000 series or newer**.
  - Cards without shader model 6.6 mesh shaders or `SV_Barycentrics` are not supported. Examples are
    GTX 10 series, RX 5000 (RDNA 1), Vega and many integrated GPUs. Off Record stops at start and says
    which capability is missing.
  - Cards with no DirectX Raytracing (for example GTX 16 series) are not supported. Off Record stops at
    start with exit code 78. `LARP_ALLOW_NO_RT=1` starts the game anyway with ray tracing off, but it is
    not supported.
  - Cards with DXR tier 1.0 run the game with ray tracing off. Indirectly lit places look dark.
- **DLSS and DLSS frame generation:** an NVIDIA RTX card. DLSS frame generation needs an RTX 40 or 50
  series card.
- **AMD:** AMD Radeon cards use the same build. Off Record detects the card and applies its AMD fixes
  automatically. AMD cards are less tested than NVIDIA cards.
- **Disk space:** room for your game files, plus a few GB for the shader cache.

## Install and first run

1. Download the latest release zip from the [Releases](https://github.com/OFR3CORD/off-record/releases)
   page.
2. Extract the zip to its own folder, for example `C:\Games\OffRecord`. Do not extract it into the game's
   folder.
3. Run the Off Record launcher (`off-record-launcher.exe`).
4. Choose the folder that holds your game files.
5. Pick your settings: for example output resolution, upscaler and frame generation.
6. Select **Start**.

**The first start takes a while.** The first Play builds the shader cache for your PC while the game loads. That takes about 20 to 30 minutes on a fast PC and longer on a slower one, once. Let it finish. After that first run the launcher's pre-compile rebuilds the cache on its own when a new Off Record build arrives, before you play. This happens again only after a graphics driver update or an Off Record update that changes the shader cache key. **Version 0.2.0 is such an update.** Switching Ray Reconstruction on also makes a part of the shaders again, once. Close other heavy programs during it: it uses a lot of memory.

On the first start, wait for the shader compilation counter at the top of the window to reach 100%. The
keyboard, mouse and controller do not respond until it does.

**NVIDIA cards:** if the game stops with a "device removed" error (`0x887A0005`, exit code `-2005270523`),
the driver's shader heap is too small. Open PowerShell **as Administrator** in the Off Record folder and run:

```powershell
.\bin\off-record.exe nv-profile --mb 2048
```

Use `--mb 1024` on cards with 8 to 10 GB of video memory. Run `.\bin\off-record.exe nv-profile` without
`--mb` to check the setting. `--remove` takes the profile away again.

**Laptops with two GPUs:** in **Windows Settings > System > Display > Graphics**, add `bin\off-record.exe`
and set it to **High performance**.

## Controls

Off Record supports keyboard and mouse, Xbox controllers, and PlayStation DualSense, DualSense Edge and
DualShock 4 controllers (USB and Bluetooth). The full guide is
[docs/controls-and-input.md](docs/controls-and-input.md).

| Action | Keyboard and mouse | Xbox controller |
|---|---|---|
| Move or steer | `W` `A` `S` `D` | Left stick |
| Look or aim the camera | Mouse | Right stick |
| Shoot or accelerate | Left mouse button | Right trigger |
| Aim, brake or reverse | Right mouse button | Left trigger |
| Sprint | `Shift` | `L3` |
| Jump or handbrake | `Space` | `A` |
| Confirm | `Enter` | `A` |
| Crouch or back | `Ctrl` or `Backspace` | `B` |
| Melee | `B` | `X` |
| Interact, enter or exit a vehicle | `F` or `E` | `Y` |
| Weapon wheel | Hold `Tab` | `LB` |
| Take cover | `Q` or middle mouse button | `RB` |
| Cycle weapons | Mouse wheel | D-pad left and right |
| Phone and D-pad | `T` for the phone, arrow keys for the D-pad | D-pad |
| Map | `M` or `V` | View |
| Pause | `Esc` or `P` | Menu |
| Off Record settings menu | `F10` | |
| Performance overlay | `F9` | |
| Keep a picture fault for a report | `Pause` or `F11` | |
| Borderless window on or off | `Alt+Enter` | |

- **Capture the mouse:** after shader compilation finishes, left-click inside the game window.
- **Release the mouse:** press `F10` or `Alt+Tab`.
- **Controllers take over:** with the default `LARP_CONTROLS=auto`, an active controller takes priority.
  Keyboard and mouse come back after the controller has been idle for a moment.
- **Change key bindings:** in game, open `F10` > Controls. You can also copy
  [docs/controls.example.ini](docs/controls.example.ini) to `controls.ini` and edit it.
- **PlayStation controllers:** close Steam and DS4Windows before you start the game. Both create virtual
  controllers that get in the way. PlayStation button prompts turn on automatically, and so do the DualSense's
  adaptive triggers and light bar.
- **Other controllers** (Switch Pro, 8BitDo, generic pads) work through SDL 3, which is in the release zip
  (`bin\SDL3.dll`). See the controls guide.

## Benchmark

The built-in benchmark flies a fixed camera route through the city and measures every frame, so runs on
different settings or builds can be compared.

What it does, step by step:

1. It presses `A` through the start screens to continue your latest save, and waits for the world to show.
   It gives up after 5 minutes in which no shader was made, or after 30 minutes in all.
2. It waits until no shader pipelines have been queued for 5 seconds (up to 2 minutes).
3. It flies the route: about 170 seconds, a fast stretch and a slow stretch. It does not measure the
   opening 5-second hold.
4. It writes the results to the log as `BENCH RESULT` lines, then `BENCH DONE ok` or `BENCH FAILED`, and
   closes the game.

The `BENCH RESULT` lines give, for the whole route and for each stretch: average fps, median frame time,
10% low and 1% low fps, 99th percentile frame time, the worst frame, and how many frames took over 50 ms
and over 100 ms.

| Exit code | Meaning |
|---|---|
| `0` | The route was flown and measured. |
| `3` | The flight failed (the route did not start or did not finish, or too few frames were measured). |
| `4` | The world did not show in time. |

Switches:

| Switch | What it does |
|---|---|
| `LARP_BENCH=city` | Runs the benchmark. |
| `LARP_BENCH_CLOCK=13:00` | Starts the game's clock at 13:00 (any `HH:MM`) so every run starts at the same time of day. The clock then runs at its normal rate. Use it for comparable runs: lighting changes a lot from day to night. |
| `LARP_BENCH_CSV=<file>` | Also writes one CSV row per frame to that file. Off Record never overwrites a file, so give each run a new name. |

The launcher's **Benchmark** page runs it with one click. To run it by hand, open a Command Prompt in the Off Record folder:

```bat
set LARP_BENCH=city
set LARP_BENCH_CLOCK=13:00
set LARP_BENCH_CSV=%CD%\logs\bench-1.csv
bin\off-record.exe run "<path to the game's executable>" --execute 2> logs\bench-1.log
echo Exit code %ERRORLEVEL%
```

The results are in `logs\bench-1.log` (search for `BENCH RESULT`). Run the benchmark from the same save
each time, with the same settings, and compare several runs, not one.

## Logs and bug reports

**Where the logs are:**

- The launcher writes each run's log to `logs\play.log` in the Off Record folder and keeps the four runs before it in `logs\runs\`. The Logs button on the launcher's Home page opens the folder, and **Zip logs** packs the last run into one zip with your Windows user name removed from paths.
- Crash details go to `crashes.log`, next to `settings.ini` in the data folder:
  `%LOCALAPPDATA%\OffRecord\data\<title id>\`, unless `LARP_DATA_DIR` names another folder.

**More detail in the log:** set `LARP_LOG` (or `RUST_LOG`) to a log filter, for example
`LARP_LOG=larp_loader=trace,info`. A release build logs at most `info`, whatever the filter asks for.

**Zip the logs:** in the Off Record folder, run:

```powershell
.\bin\off-record.exe zip-logs
```

This writes `logs\off-record-logs-<number>.zip` with your log files, `crashes.log`, `settings.ini`,
`options.ini` and `controls.ini`. It masks common user profile paths. Open the zip and check it before you
share it. Nothing is uploaded anywhere.

**Report a bug:** open an [issue on GitHub](https://github.com/OFR3CORD/off-record/issues) and include:

- your GPU and the exact driver version, CPU, RAM and Windows version
- the Off Record build (shown in the window title and on the `Off Record build` line at the top of the log)
- your settings: resolution, upscaler, frame generation and any `LARP_*` switches you set
- the log zip from `zip-logs`
- for a picture fault: press `Pause` (or `F11`) while you see it. Off Record then keeps about one second of
  pictures and a text with frame times in the `picture-marks` folder, beside your saves (up to about 270 MB a
  press, ten presses a run). Nothing is sent anywhere. They are pictures of your game: look at them before you
  share the folder
- what happened, and the steps that make it happen

## Settings worth knowing

Most settings are in the in-game `F10` menu, and Off Record saves them to `settings.ini` in the data
folder. You can also set them as environment variables. An environment variable wins over the menu.

As a test, `F10` > Display > Menu can also put these settings into the game's own settings menu. It is off by
default, and `F10` stays as it is.

| Switch | Values | What it does |
|---|---|---|
| `LARP_RESOLUTION` | `3840x2160`, `2560x1440`, `1920x1080`, ... or `4k`, `1440p`, `1080p` | Output resolution, chosen at start. |
| `LARP_DISPLAY_MODE` | `windowed`, `borderless` | Starts in borderless window mode. `Alt+Enter` switches in game. |
| `LARP_UPSCALER` | `off`, `dlss`, `fsr`, `dittosr` | What upscales the picture. If you do not set it, Off Record uses DLSS where it is ready. |
| `LARP_UPSCALER_SCALE` | `native`, `ultra quality`, `quality`, `balanced`, `performance`, `ultra performance` | Render size while upscaling. The default is `performance`. |
| `LARP_FRAME_GENERATION` | `off`, `2x` to `6x` | Generated frames between the game's frames. Needs upscaling on. |
| `LARP_REFLEX` | `off`, `on`, `boost` | NVIDIA Reflex low-latency mode. The default is `on`. |
| `LARP_RR` | `0`, `1` | NVIDIA DLSS Ray Reconstruction for the ray-traced reflections. The default is off. `F10` and the launcher have it under Upscaling. |
| `LARP_SUN_RAYS` | `1`, `2`, `4` | Rays a pixel for the ray-traced sun shadows. `F10` has it under Upscaling, Detail. |
| `LARP_HDR` | `0`, `1` | HDR10 output when Windows HDR is on. |
| `LARP_PERF_OVERLAY` | `mini`, `medium` | Shows the performance overlay from the start. In game, `F9` steps through small, medium and off. |
| `LARP_BENCH` | `city` | Runs the [benchmark](#benchmark). |
| `LARP_LOG` | a log filter | Log detail (see [Logs and bug reports](#logs-and-bug-reports)). |
| `LARP_CACHE_DIR`, `LARP_DATA_DIR` | a folder | Moves the shader cache or the saves and settings. The defaults are `%LOCALAPPDATA%\OffRecord\cache` and `%LOCALAPPDATA%\OffRecord\data`. |

The full list is in [docs/environment-variables.md](docs/environment-variables.md).

## Building from source

You need:

- Windows 10 or 11, 64-bit, with the Visual Studio 2022 C++ build tools and a Windows 10/11 SDK.
- Rust, the version that [`rust-toolchain.toml`](rust-toolchain.toml) names (currently 1.98.1, target
  `x86_64-pc-windows-msvc`). `rustup` installs it automatically.
- DXC, the DirectX shader compiler, to compile the shader fixes. A release of DXC 1.9.x is recommended. Set
  `DXC` to the full path of its `dxc.exe`. If `DXC` is not set, the build uses the newest Windows SDK's
  `dxc.exe`, then `dxc` on the `PATH`.
- Optional: set `LARP_DXIL` to the full path of DXC's `dxil.dll`. Only the developer validation option
  (`off-record.exe translate <path> --validate`) and some tests use it.

Build:

```powershell
$env:DXC = 'C:\path\to\dxc\bin\x64\dxc.exe'
cargo build --release --locked -p larp
```

This makes `target\release\off-record.exe` and compiles the shader fixes from `shaders\replace\` into
`target\shader-replace\`. `target\release\off-record.exe` finds that folder by itself. The NVIDIA, Agility
SDK and Visual C++ runtime files are not in this repository. Copy them from a release zip, as
[RELEASE-FILES.md](RELEASE-FILES.md) describes, or copy your `off-record.exe` into a release's `bin\`
folder.

**Shader cache key:** any change under `crates/larp-shader/`, `crates/larp-gpu/` or `shaders/` changes the
shader cache key, so every player translates every shader again. This includes formatting: do not run
`cargo fmt` over whole crates. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Known issues

- **Slow first start.** The first start translates the game's shaders and compiles them. It takes about
  20 to 30 minutes on a fast PC and longer on a slower one, and input stays off until compilation reaches 100%. Pipelines are compiled again
  after a graphics driver update, and shaders are translated again after an Off Record update that
  changes the shader cache key.
- **"Device removed" on NVIDIA cards** (`0x887A0005`). Set the shader heap with `nv-profile` as shown in
  [Install and first run](#install-and-first-run).
- **Some features need the supported build of the game.** The benchmark route, the trainer, first-person
  view and several fixes check the game's executable first. On another build they stay off.
- **Visual glitches.** Roads can show small dark specks in low sun, and some surfaces can show other errors
  with ray tracing on. Light from outside can look grainy on shiny floors. Report what you see with a
  screenshot and the log zip.
- **Longer pauses.** The game can stop for a tenth of a second or more now and then.
- **AMD cards** are less tested than NVIDIA cards.
- **Frame generation** needs upscaling on (DLSS, FSR or DittoSR). DLSS frame generation needs an RTX 40
  or 50 series card.

## Community

Questions, install help, bug reports and fps numbers: join the Off Record community on Fluxer at **https://fluxer.gg/xFVlE0K0**. Use the forums there (install-help, bug-reports, performance-reports) or open a GitHub issue.

## Credits and licence

Off Record is free software under the **GNU General Public License, version 3 or later**
(GPL-3.0-or-later). See [LICENSE](LICENSE). It builds on the work of many other GPL projects and their
authors. [CREDITS.md](CREDITS.md) names each one, with its licence and what Off Record took from it.
Licence notices that other projects require are kept verbatim in [NOTICES.md](NOTICES.md). The trainer's
options are **worldsmith by worldsmithh**.

The NVIDIA, Microsoft and Visual C++ runtime files in the release zip are their owners' own
redistributable files, under their own licences, not under the GPL. NVIDIA, DLSS and Reflex are
trademarks of NVIDIA Corporation.

Off Record is not affiliated with or endorsed by the game's developer or publisher, by Microsoft, or by
NVIDIA.
