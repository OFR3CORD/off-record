# Controls, Mouse & Keyboard, DualSense & Trainer Guide

---

## 1. Mouse & Keyboard (`LARP_CONTROLS=auto|mnk|pad`)

Off Record adds Raw Input (`WM_INPUT`) mouse camera look, mouse triggers, scroll-wheel cycling, PC keyboard key-cap prompts, and customizable `controls.ini` keybinds.

### Capturing & Releasing the Mouse
- In `auto`, an active physical controller takes priority. Keyboard/mouse mapping returns after the last active pad has been idle for 300 ms, or immediately when it disconnects. `mnk` keeps the configured bindings available regardless of past controller input.
- While captured, a sampled short button/trigger press remains available to the next current pad reading for up to 100 ms. This does not change key bindings, extend mouse movement or generate repeated presses.
- **Capture mouse:** Wait for startup shader compilation to finish, then **left-click inside the game window** (when no controller is active, or anytime when `LARP_CONTROLS=mnk`).
- **Release mouse:** Press **`F10`** (opens the settings overlay) or **`Alt+Tab`** out of the window.

### Default PC Keyboard & Mouse Bindings

| Action | Default Key / Mouse Button | Xbox Equivalent |
|---|---|---|
| **Move / Steer** | `W` `A` `S` `D` | Left Stick |
| **Camera Look / Aim** | **Mouse Movement** | Right Stick |
| **Shoot / Accelerate (Gas)** | **Left Mouse Button** *(or `X`)* | Right Trigger (`RT`) |
| **Aim / Brake / Reverse** | **Right Mouse Button** *(or `Z`)* | Left Trigger (`LT`) |
| **Sprint** | `Shift` | `L3` |
| **Confirm / Accept** | `Enter` | `A` |
| **Jump / Handbrake** | `Space` | `A` |
| **Crouch / Back** | `Ctrl` / `Backspace` | `B` |
| **Melee** | `B` | `X` |
| **Interact / Enter or Exit Vehicle** | `F` or `E` | `Y` |
| **Weapon / Item Wheel** | Hold `Tab` | Left Bumper (`LB`) |
| **Next Inventory Panel** | Middle click while holding `Tab` | `LB` + `RB` |
| **Take Cover** | `Q` or middle click | Right Bumper (`RB`) |
| **Cycle Weapons / D-Pad Left-Right** | **Mouse Scroll Wheel** | D-Pad Left / Right |
| **Look Behind** | `C` | Right Stick Click (`R3`) |
| **Focus / Special** | `CapsLock` *(default; configurable as `focus` in `controls.ini`)* | Left + Right Stick Click (`LS+RS`) |
| **Phone / D-Pad** | `T` for phone, arrow keys for D-pad | D-Pad Up / Down / Left / Right |
| **Map** | `M` or `V` | View |
| **Pause** | `Esc` or `P` | Menu |
| **Off Record Settings Menu** | **`F10`** | — |
| **Off Record Performance Overlay** | **`F9`** | — |
| **Mark a picture fault** (keeps the next second's frames in `picture-marks`, beside the saves: pictures of the game at half size and a text with frame times and free memory, up to about 270 MB a press, ten presses a run. Nothing is sent anywhere. Look at the pictures before you share the folder) | **`Pause`**, or **`F11`** without a mod that owns the keyboard | — |
| **Borderless Window Toggle** | **`Alt + Enter`** | — |

### Controls profiles
`F10` → Controls starts with a **Controls profile** row. **Classic PC** is the default above and uses the game's **Default** controller scheme. **Modern PC** is the previous built-in layout. Picking a preset replaces the bindings and keeps the mouse options. Editing a binding saves the layout as **Custom**.

Use `profile = classic`, `profile = modern` or `profile = custom` in `controls.ini`. A file with an older or unknown profile name is recognised by its layout: the Classic PC layout loads as Classic PC, anything else as Custom. Existing Classic PC preset files pick up the inventory and puzzle shortcuts automatically. Edited layouts retain their bindings. Some INI names predate the game's Default layout. For example, `sprint` sends Xbox A, `crouch` sends L3, and `reload` sends Xbox B. The table above lists what those buttons do in the game.

### Sharing `F10` settings (export / import)
`F10` → Picture → **Export settings** writes every `F10` setting to `off-record-settings-export.ini` beside `settings.ini` and shows it in Explorer; **Import settings** (same tab; `F10` → Display → Menu in the new look) reads such a file chosen in the Windows file dialog and applies it through the menu's own save. The file has `[larp-settings]` (`format`, `version = 1`), `[settings]` (the `settings.ini` options), `[menu]` (the menu's own options and start options) and `[controls]` (profile, mouse options, keyboard driving and, for a Custom profile, every binding). Unknown keys are ignored; invalid values are skipped, and the result line says how many were applied, skipped and ignored and whether some wait for the next start. Never exported or imported: folders and paths (`pipeline_cache_dir`, anything `*_dir` / path / DLL / device-like), and the memory budgets (`stream_budget`, `card_budget`), which depend on the machine. An option fixed by an environment variable or the command line is skipped.

### Vehicle Controls
- **Keyboard driving** (on by default in Classic PC, configurable with `keyboard_driving` in `controls.ini`). At the wheel, `W` / `S` are gas / brake, `A` / `D` steer, `Space` is the handbrake, and `Shift` / `Ctrl` lean.
- **No vehicle camera auto-center** (`vehicle_auto_center = 0`, or `LARP_VEHICLE_AUTO_CENTER=0`): in a vehicle the camera stays where you left it.

- **Horn / radio / headlights** (Classic PC binds `G`, `Q` and `H`). With keyboard driving enabled, these keys sound the horn, open the radio / vehicle menu, and toggle headlights.

- **Pilot-seat flight keys** (Classic PC, configurable with the flight bindings in `controls.ini`). Hold `W` to accelerate or climb in a helicopter and `S` to brake or descend. `A` / `D` work the rudder. To take off in a plane, build speed with `W` and keep it held while pulling the nose up with `Num5` or `K`. `Num8` / `I` lower the nose. `Num4` / `J` and `Num6` / `L` roll left and right. `Num+` / `Num-` are alternate throttle keys and `Num7` / `Num9` are alternate rudder keys. `Space` / `Num0` fire and `G` toggles the landing gear. Turn NumLock on to use the numpad. Mouse buttons keep their trigger inputs unless a flight binding claims them. Set `flight_mouse = 1` (or `LARP_FLIGHT_MOUSE=1`) to control pitch and roll with the mouse in the pilot seat.

These need the supported build (checked at start) and change nothing when left off.

### Puzzle drag (swipe / drag / turn minigames)
When a puzzle shows the **R** stick icon, hold **R** or **Mouse5** and move the mouse in the indicated direction. You can keep the mouse still to hold the angle, or trace a circle to turn the stick. Release the button to center it.

Classic PC uses **Mouse4** for left-stick puzzles. Both drag bindings are editable in F10 or with `left_stick_drag` and `right_stick_drag`. The camera pauses during a drag. `stick_drag_range` (default 400 mouse counts) sets how far you move the mouse to reach the edge of the stick's range.

### Customizing Keybinds & Sensitivity (`controls.ini`)
`controls.ini` is **optional** (defaults work automatically without creating it). To customize bindings or sensitivity:
1. Copy [`docs/controls.example.ini`](controls.example.ini) into your main **Off Record** folder and rename it to **`controls.ini`** (next to `options.ini`).
2. Edit any key or sensitivity value and restart the game.

### Showing PC Key-Cap Button Prompts In-Game
With `LARP_PROMPTS=auto` (the default) key caps are chosen at start when `LARP_CONTROLS=mnk` is set or no controller is connected. To force them anyway (for example with a pad plugged in), set it as an environment variable for `off-record.exe` (see the Off Record launcher, or set it before starting the program):
```powershell
$env:LARP_PROMPTS = 'keys'
```

---

## 2. PlayStation DualSense / DualSense Edge / DualShock 4

`off-record.exe` includes **native HID support** over **both USB and Bluetooth** — no third-party remappers needed!

1. **Close DS4Windows and Steam completely** before launching! Both tools intercept or create virtual Xbox controllers that conflict with native HID polling.
2. Connect your DualSense or DualShock 4 via USB or Bluetooth and start the game from the Off Record launcher.
3. **PlayStation Prompts** (`Cross`, `Circle`, `Square`, `Triangle`, `L1`–`R2`, `Touchpad`) activate **automatically** when `LARP_PROMPTS=auto` detects a PlayStation controller.
4. **Full PS5 DualSense Features** activate **automatically** whenever a PlayStation pad is connected — including pads woken from sleep or plugged in **after** `off-record.exe` starts (the supported build; Xbox controllers keep stock Xbox rumble and trigger behavior while no PlayStation pad is connected, and `LARP_PROMPTS=auto` is still chosen once at start):
   - **Adaptive Triggers** (`LARP_DS_TRIGGERS=1`, default auto): byte-accurate PS5 trigger effects (`Weapon`, `Feedback`, `MultiFeedback`, `Slope`, `Vibration`, `MultiVibration`) on L2 & R2 over USB and Bluetooth. Active triggers are automatically released (`0x05`) and rumble motors stopped when the game exits so triggers do not stay stiff.
   - **R2 Vehicle Throttle Notch** & **PS5 Rumble Curve**: authentic PS5 70% R2 car throttle bump and PS5 dual-motor rumble split.
   - **Dynamic Light Bar**: follows the title's live PS5 light bar effects (e.g. flashing red/blue police lights) unless overridden via `LARP_DS_LIGHTBAR`.
   - **USB Audio Haptics (`PadHaptics`)** (`LARP_DS_HAPTICS=1`, default auto): streams the title's `PadHaptics` submix to channels 3–4 (the actuators) of the 4-channel USB DualSense audio endpoint when connected over USB. Channels 1–2 are zeroed, so the **DualSense built-in speaker stays silent**.
   - **Capacitive Touchpad** (`LARP_DS_TOUCHPAD`, default `auto`/`on`, USB and Bluetooth): on the world map (the supported build), **1-finger drag** pans the map and **2-finger pinch** zooms smoothly around the center reticle; during gameplay, deliberate **4-direction 1-finger swipes** emit D-pad taps (up/down/left/right) with deadzone and duration filtering to ignore accidental thumb brushes. Set `LARP_DS_TOUCHPAD=map` for map pan/pinch only, `split` to also split right-half clicks to `Menu` (left half stays `View`), or `0`/`off` to disable capacitive gestures (physical click stays `View`).
   - **With `SDL3.dll` in `bin\` too:** Off Record reads a DualSense or DualShock 4 itself and tells SDL to leave those pads alone, so the trigger effects and the light bar work either way (since 0.2.0; in 0.1.1 they were off while `SDL3.dll` was there). Only `LARP_DUALSENSE=0` hands these pads to SDL, without both.
5. **Optional Customization** (live in **`F10 → Controls → Pad`**, or as environment variables):
   - **DualSense trigger intensity** (`LARP_DS_TRIGGER_STRENGTH`): scale adaptive trigger strength live between `Strong` (default), `Medium`, `Weak`, or `Off`
   - **DualSense light bar** (`LARP_DS_LIGHTBAR`): switch live between `Dynamic (game)`, `Off`, `Blue`, `Red`, `Amber`, `Magenta`, `White` (or set any `#RRGGBB` hex color in env)
   - **DualSense USB haptics & gain** (`LARP_DS_HAPTICS`, `LARP_HAPTICS_GAIN_DB`): toggle USB actuator haptics and adjust gain (`0` to `+14 dB`, default `+8 dB`) live in `F10 → Controls`
   - `$env:LARP_DS_TRIGGER_RUMBLE = 'wall'` (use rigid wall instead of 28–80 Hz vibration for scalar trigger rumble fallback)
   - `$env:LARP_PROMPTS = 'xbox'` (if you prefer Xbox ABXY icons on a PlayStation pad)

### Key press strength (`F10 → Controls → Key press strength`)
Keys and mouse buttons press a trigger fully by default. To press it less, set **Left trigger key strength** (aim, brake, aircraft throttle down) or **Right trigger key strength** (shoot, gas, aircraft throttle up) to any whole percentage from 1% to 100%. For example, at LT 60% holding the right mouse button holds the left trigger at 60%. Controllers are not changed, and neither are the world map's clicks. It applies to both key layers: `controls.ini` and the launcher's `bindings.ini` (`LARP_MNK_BINDINGS`). With `LARP_CONTROLS=native` neither layer runs, so neither does this.

To change it while playing, bind **Trigger strength up** and **Trigger strength down** under the key bindings (both are unbound by default; in `bindings.ini` the lines are `TriggerStrengthUp = …` and `TriggerStrengthDown = …`). Each press moves both triggers by the **Key strength step** (5% by default; 1%, 2%, 10%, 20% or 25%), between 1% and 100%. The file also takes tenths (`62.5`). A short note at the top of the screen shows the new values. They are kept in `controls.ini`:

```ini
lt_strength = 60
rt_strength = 87.5
strength_step = 12.5
trigger_strength_up = PAGEUP
trigger_strength_down = PAGEDOWN
```

### Xbox impulse triggers (`LARP_IMPULSE_TRIGGERS`)
Xbox One / Series controllers have a motor in each trigger, which XInput cannot drive. With exactly one Xbox controller connected (USB or the Xbox Wireless Adapter; Bluetooth may not expose the trigger motors), Off Record drives all four motors through Windows.Gaming.Input: the game's own trigger rumble, and at the wheel feedback from the vehicle (the supported build): the left trigger hums while braking and pulses like ABS under hard braking; the right trigger rumbles on wheel spin at launch, in drifts (above about 29 km/h), at upshifts and with a badly damaged engine; both pulse on crashes and landings. On by default; `LARP_IMPULSE_TRIGGERS=0` turns it off, `LARP_IMPULSE_GAIN` (0 to 2) scales the vehicle feedback, `LARP_IMPULSE_TEST=1` cycles the motors to check them, `LARP_IMPULSE_LOG=1` logs the readings. Ported from Darner, whose impulse triggers port ImpulseTriggersVI by okone1995.

### Vibration (`F10 → Controls → Vibration`)
Every row applies at once and is kept in `controls.ini`; the defaults (100%, all on) leave vibration as before.

- **Vibration strength** (0% to 100% in 1% steps): how strongly the grips vibrate — the game's rumble on any controller (Xbox, DualShock 4, DualSense) and a DualSense's USB / Bluetooth haptics. 0% turns the grips off.
- **Trigger vibration strength** (0% to 100%): the trigger motors — an Xbox One / Series controller's impulse triggers (the game's trigger rumble and the vehicle feedback) and the trigger rumble a DualSense gets from the game. DualSense trigger resistance (adaptive triggers) is not vibration and keeps its own row.
- **Game rumble** (on / off): everything the game itself asks for, grips and triggers, and a DualSense's haptics. Off leaves only the vehicle feedback.
- **Vehicle feedback** switches, one per case the impulse triggers tell apart: braking, wheel spin and drifts, gear shifts, engine damage, crashes, landings.

A passenger (in a taxi, say) feels only crashes and landings. A bicycle, a boat and an aircraft have no gear shifts, and a speed that sways a little is no new shift.

The game's own rumble cannot be split by situation: it reaches Off Record only as motor levels. `LARP_IMPULSE_TRIGGERS=0` still turns the impulse triggers off entirely.

```ini
vibration_strength = 40
trigger_vibration_strength = 0
vibration_game = 1
vibration_braking = 1
vibration_traction = 0
vibration_shifts = 0
vibration_damage = 1
vibration_crashes = 1
vibration_landings = 1
```

---

## 3. Other Controllers via SDL3 (Switch Pro, 8BitDo, Generic Bluetooth/USB Pads)

Without `SDL3.dll`, `off-record.exe` reads PlayStation pads itself and all others through **XInput**, which only sees Xbox controllers (and pads that pretend to be one). A Nintendo Switch Pro Controller, 8BitDo pads in Switch/Android mode, or a generic Bluetooth gamepad can work everywhere else in Windows and still do nothing in the game.

`off-record.exe` can read those through **SDL3**'s gamepad API. It loads `SDL3.dll` at startup if the file is there. The release zip has it in `bin\` since 0.1.1; the steps below are for a copy without it.

1. Download the official Windows build from the [SDL releases](https://github.com/libsdl-org/SDL/releases): `SDL3-<version>-win32-x64.zip` (Off Record is built against SDL 3.4's headers; take a 3.4.x or newer release).
2. Extract **`SDL3.dll`** only, into **`bin\`** (next to `off-record.exe`). To keep it somewhere else, set `LARP_SDL_PATH` to that folder.
3. Start the game as usual. `logs\play.log` says which reader is in use:
   - without the DLL: `host pads: from XInput, and DualShock 4 and DualSense read directly; …`
   - with it, when a pad connects: `host pads: connected: <pad name>`
4. As with the DualSense, close Steam (Steam Input) and remappers such as DS4Windows / BetterJoy, so the pad isn't seen twice.

Notes:
- **Button prompts are chosen once at start.** If the pad is connected after the game has picked its prompts, `LARP_PROMPTS=auto` can show keyboard key caps. Force the style you want: `LARP_PROMPTS=xbox`. Also make sure `LARP_CONTROLS` is not `mnk`.
- **Input starts once pipeline compilation reaches 100 %**, the same as for any pad.
- **A DualSense or DualShock 4 is not read by SDL** (see section 2), whether `SDL3.dll` is there or not.

### Nintendo Layout: Buttons by Printed Letter Instead of Position

SDL reports face buttons **by position**: the bottom button is Xbox **A**, which on a Nintendo pad is printed **B**. So when the game shows "A", you press the button labelled B (and X/Y are swapped the same way). The shoulders, triggers, `+`/`−` and stick clicks already line up (L/R = LB/RB, ZL/ZR = LT/RT, `+` = Menu, `−` = View).

To have the printed letters match the on-screen Xbox letters instead, give SDL a mapping with A↔B and X↔Y swapped. SDL reads `SDL_GAMECONTROLLERCONFIG` from the environment when it starts, so set it in the environment `off-record.exe` starts with (for example in PowerShell before starting it). It covers the **Nintendo Switch Pro Controller** over Bluetooth (`0500…`) and USB (`0300…`):

```powershell
$env:SDL_GAMECONTROLLERCONFIG = "0500b7e67e0500000920000000006803,Nintendo Switch Pro Controller,a:b1,b:b0,back:b4,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,guide:b5,leftshoulder:b9,leftstick:b7,lefttrigger:a4,leftx:a0,lefty:a1,rightshoulder:b10,rightstick:b8,righttrigger:a5,rightx:a2,righty:a3,start:b6,x:b3,y:b2,misc1:b11,`n0300b7e67e0500000920000000006803,Nintendo Switch Pro Controller,a:b1,b:b0,back:b4,dpdown:h0.4,dpleft:h0.8,dpright:h0.2,dpup:h0.1,guide:b5,leftshoulder:b9,leftstick:b7,lefttrigger:a4,leftx:a0,lefty:a1,rightshoulder:b10,rightstick:b8,righttrigger:a5,rightx:a2,righty:a3,start:b6,x:b3,y:b2,misc1:b11,"
```

- The mapping is SDL's own default for this pad with only `a`/`b` and `x`/`y` exchanged; `` `n `` separates the two lines.
- Other pads have their own GUID (the first field). Take that pad's default SDL mapping and swap the same four entries.
- Remove the line to go back to positional buttons. It is read only at startup.

---

## 5. Controller Bindings (`F10 → Controls → Controller bindings`)

Any controller button, the extra ones too (back paddles, Guide / PS, Share / mute), can do something else than it does now: open the F10 menu, show the F9 panel, switch first / third person, play a macro of pad inputs, act as another of the game's buttons, or nothing. Ported from Darner (734db5eb). It reads only the controllers, so it works with `LARP_CONTROLS=native` too.

**In F10:** open `Controls`, scroll to `CONTROLLER BINDINGS`. Each button has a row; left and right (or Enter for the list) pick what it does, X / Space puts it back to `Default`. Not sure which row a paddle is? Pick `FIND A BUTTON`, press Enter, then press the button: the list jumps to its row. A change takes effect at once and is saved to `settings.ini`.

| In F10 | In `settings.ini` | What it does |
|---|---|---|
| Default | `default` | What the button did before (an unbound button is left exactly as it was). |
| Nothing | `none` | Turns the button off. |
| F10 menu | `menu` | Opens or closes the F10 menu. |
| F9 panel | `stats_panel` | Shows the F9 performance panel (medium size), or hides it. |
| First / third person | `first_person` | As F7. |
| Macro 1 to 4 | `macro_1` … `macro_4` | Plays that macro once per press. |
| Acts as A, B, … | `pad:a`, `pad:lt`, … | Holds that game button while held (a trigger is pulled fully). |

A bound button never reaches the game while it is held (a bound trigger's pull neither). While F10 is open only `menu` bindings act: the menu always keeps its own buttons.

```ini
[controller]
bind_paddle_r1 = menu
bind_paddle_l1 = stats_panel
bind_paddle_r2 = macro_1
bind_paddle_l2 = pad:a
bind_misc = none
macro_1 = lb+rs_right 400, lb 100, wait 50, a
```

Button keys: `a`, `b`, `x`, `y`, `lb`, `rb`, `lt`, `rt`, `ls`, `rs`, `view`, `menu`, `up`, `down`, `left`, `right`, `create`, `touchpad`, `guide`, `misc`, `paddle_r1`, `paddle_l1`, `paddle_r2`, `paddle_l2` (also `cross`, `circle`, `square`, `triangle`, `l1`…`r3`, `options`, `share`, `ps`, `mute`, `p1`…`p4`).

### Macros

Steps split by commas, played on the controller whose button started it:

- `a`: a tap, down 80 ms, then up 40 ms.
- `lb 400`: held for 400 ms (`400ms` and `0.4s` work too), then the next step follows at once: `lb 400, lb+a 100` keeps LB down while A is added.
- `lb+rs_right 300`: buttons joined with `+`. `lt` and `rt` pull a trigger fully; `ls_up`, `ls_down`, `ls_left`, `ls_right`, `rs_up` … push a stick fully.
- `wait 150`: nothing pressed for 150 ms.
- `lb hold`: held until you let go of the bound button, then the macro goes on.

At most 64 steps (a tap counts as two), 10 s a step and 30 s in all. Pressing the button again while its macro plays does nothing. A line with a mistake is left out and `play.log` says where (`settings: [controller] macro_1: ...`); its button stays bound and does nothing.

### Which buttons each input path sees

| Button | XInput (no `SDL3.dll`) | PlayStation reader | SDL3 (`SDL3.dll` present) |
|---|---|---|---|
| Console buttons, triggers, sticks | yes | yes | yes |
| Create / Share | — | yes | no: SDL gives it as `view` |
| Touchpad click | — | yes | yes (PlayStation pads) |
| Guide / PS button | no (Windows keeps it) | yes (PS button) | yes |
| Share (Xbox Series) / mute (DualSense) | no | mute: DualSense yes | yes, where SDL's driver for the pad gives it (`misc`) |
| Xbox Elite paddles P1–P4 | no | — | yes, where SDL's driver for the pad gives them |
| DualSense Edge back / Fn buttons | — | yes (`paddle_l1`/`paddle_r1`, `paddle_l2`/`paddle_r2`) | yes, where SDL's driver for the pad gives them |

- **XInput** reports only the console pad's buttons: an Xbox Elite's paddles reach Off Record only as the buttons the Xbox Accessories app maps them to. Bind those, or install `SDL3.dll` (section 3).
- With **Guide** bound, Windows (Game Bar) may also act on the Xbox button; turn that off in Game Bar's settings if it gets in the way.
- **On PlayStation pads** Create and the touchpad click also count as `view` (the game's Select): binding `view` binds them too. Bind `create` or `touchpad` to change only that one.

---

## 4. Native `mods\` Loader & Trainers

`off-record.exe` loads `.dll` and `.asi` mods natively at startup — no `xinput1_4.dll` proxy needed:

1. Create a **`mods`** folder inside your Off Record folder (`mods\`).
2. Drop your trainer or plug-in `.dll` or `.asi` into `mods\`.
   - **Plug-in loaders:** a mods folder that holds a plug-in loader `.dll` which loads every `.asi` beside it itself is left to that loader: once it has loaded, Off Record does not load those `.asi` files a second time (if the loader fails to load, Off Record loads them itself). To have a standalone `.asi` loaded by Off Record alone, put it in another mods folder, such as `%LOCALAPPDATA%\OffRecord\mods`.
3. **Trainer controller hold (`LARP_TRAINER=1`):** maps the shared controller-hold page (`0x5A52_4F58_0000`) some third-party trainers use, so navigating their menu on a gamepad pauses D-Pad / A / B / LB / RB inputs in game.
4. Set `LARP_NO_MODS=1` if you want to temporarily boot with all mods disabled.

### The built-in Trainer tab (F10, new look)

Off Record has a trainer of its own, ported from Darner's (trustno1-coder); its options are **worldsmith by worldsmithh** and the worldsmith contributors (GPL-3.0-or-later; its attribution notice is in NOTICES.md). It works on the supported build of the title only, and only by calling the title's own script functions (each one checked by its hash first; one that does not match is never called). Nothing runs until you turn an option on or run one.

- **Where:** F10, in the new look (Display > Menu style: new), the **Trainer** tab after Controls. The classic panel has no Trainer tab.
- **Cards:** a card per section (Player, Weapons, Vehicle, Police, World, Teleport, Spawn, Money, Character, Camera & HUD, Story, and Bound hotkeys), each saying how many options it has and how many are on. Enter opens a section's page; Esc / B returns to the cards.
- **Options:** a switch flips with Enter or left / right (Space / X turns it off); an action runs with Enter, at the title's next script update. The result of the last action shows under the help.
- **Spawn:** a row per class of vehicle: left and right pick one, Enter spawns it (its row says waiting, loading, placing). The vehicle is yours, with its tracker taken off.
- **Money:** adds to the story character's wallet (single player).
- **Hotkeys:** pick an option and press **Y** (pad) or **F** (keyboard): **Set hotkey**. Press a key, with Ctrl / Shift / Alt if you like; Esc cancels, Delete or Backspace clears. Off Record's own keys (Esc, F7, F8, F9, F10) are refused; a key another option has is given over on a second press. A hotkey runs its option while F10 is closed, and the title does not get that key. Darner's controller combinations are not in Off Record. With `LARP_CONTROLS=native` (a title plug-in owns the keyboard) the hotkeys and the trainer's keyboard steering stand aside.
- **Flying** (Noclip, Fly, Free camera): W A S D or the first pad's left stick, Space / Ctrl or the triggers for up and down, Shift for faster.
- **Don't tempt me**, under the cards, asks first, then takes the Trainer tab away and stops every trainer option and hotkey until `dont_tempt_me = off` is set again in `trainer.ini`.
- **Kept in** `trainer.ini` beside `settings.ini`: Don't tempt me, each switch and each option's key.
