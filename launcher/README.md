# Off Record launcher

A Windows launcher for Off Record: settings, mods, pre-compile and Play in one window. It ships as
`off-record-launcher.exe` at the top of the package and starts `bin\off-record.exe` (the translation layer). It does not include any game files: the player picks their own game
folder.

**It makes no network connections.** It has no updater, no downloads and no uploads. Home and the About box
have a "Check GitHub releases" link that opens
[github.com/OFR3CORD/off-record/releases](https://github.com/OFR3CORD/off-record/releases) in your browser;
the launcher never fetches anything itself. The one thing that can reach the internet is the keyboard-and-mouse
page's tool install (Python, AutoHotkey), which runs `winget` in its own window after you confirm it.

## What it does

- **Home**: Play, Pre-compile shaders, the console (Series X or S), the last session's frame rate, 1% lows,
  card memory and shader cache, the checks before Play, and Zip logs after a crash.
- **Game**: your game folder. Choose the game's `MicrosoftGame.config`; the launcher reads the game's exe
  name and title id from it. Saves backups, add-ons you own, Steam (Remote Play).
- **Display, Upscaling, Performance, Advanced**: `options.ini` and the layer's `settings.ini`. DLSS and FSR,
  their modes and sharpening, frame generation, Reflex, Ray Reconstruction, HDR.
- **Mods**: shader packs, key profiles, setting presets and plug-ins in `mods\`, kept on this PC.
- **Keyboard and mouse**: `bindings.ini`, and the kbm add-on's switches when the package has `kbm\`.
- **Help and logs**: the last session, the kept runs, the folders, and **Zip logs**.

## Zip logs

Zip logs packs the last run's log (or a chosen run's), the layer's crash and stall notes, the settings files
and a few facts about the PC (Windows, processor, memory, graphics card and driver) into
`logs\reports\off-record-logs-<time>.zip`, and opens the folder. Your Windows user name in paths is replaced
by `<user>`. Nothing is sent: attach the zip to your bug report yourself.

## Folder layout

```
off-record-launcher.exe   this launcher
bin\off-record.exe        the layer
bin\dlss\ bin\streamline\ bin\D3D12\ bin\shader-replace\
                          upscaler, frame-generation and D3D12 libraries; the layer's shader replacements
options.ini               the start options (defaults when missing; written when you save)
bindings.ini              your keyboard and mouse keys (made with the default keys on first run)
game-dir.txt              your game folder (written by the launcher)
launcher.ini              the launcher's own choices
data\                     saves and the layer's settings.ini
cache\                    the shader and pipeline cache
logs\                     play.log, the kept runs, reports\
mods\ backups\            mods; saves backups and removed mods
```

## Building

`build.ps1` builds `out\off-record-launcher.exe` with the C# compiler that comes with .NET Framework 4.8 in
Windows (no SDK, no download). It makes the icon from `assets\logo.png`. The exe runs on any Windows 10/11.

```
powershell -ExecutionPolicy Bypass -File build.ps1 [-Out <path\to.exe>] [-Version yyyy.MM.dd-HHmm]
```

## Licence

GPL-3.0-or-later. Built on larp (LarpCity) and VIctory. Ray Reconstruction, the screen-effect switches,
supersampling, the F9 panel's GPU temperature and impulse triggers are ported from Darner (tyr0nsur /
trustno1-coder and contributors, GPL-3.0-or-later).
