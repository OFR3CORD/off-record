# Off Record launcher

A Windows launcher for Off Record: settings, mods, pre-compile and Play in one window. It ships as
`off-record-launcher.exe` at the top of the package and starts `bin\off-record.exe` (the translation layer). It does not include any game files: the player picks their own game
folder.

**Updates.** At start (at most every three hours) and every three hours while it is open, never while the game
runs, the launcher asks GitHub's API for the latest release of
[OFR3CORD/off-record](https://github.com/OFR3CORD/off-record/releases): one unauthenticated request, with the
last answer's ETag, within GitHub's rate limit. A newer release shows a dot on Home and its notes on the Updates
card, with **Update now** and **Later**. Nothing is downloaded until you press Update now. Then the launcher
downloads `OffRecord-<version>.zip` and its `.sig`, and installs it only when all of these hold: the signature
matches the Off Record release key built into the launcher (Ed25519), the zip's size and SHA-256 match the signed
statement, the statement names this release's version, and that version is newer than yours. It replaces only its
own files (the launcher, `bin\` and the notices), keeps the previous version in `updates\previous\`, and puts it
back if the new launcher does not start. Your settings, keys, saves, mods, logs and shader cache are never
touched. Turn the check off on the Updates card ("Check when the launcher starts"). Nothing is uploaded.

The keyboard-and-mouse page's tool install (Python, AutoHotkey) runs `winget` in its own window after you confirm it.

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
release.txt               the installed release's version (the updater compares it)
updates\                  the update check's last answer, downloads, the previous version (previous\)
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
