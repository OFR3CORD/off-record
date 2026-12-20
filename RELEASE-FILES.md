# Files in the release zip that are not built from this repository

The repository holds no vendor DLLs. The release zip adds the redistributable files below, each in the
folder the program looks in. Paths are relative to the folder that holds `off-record.exe` (`bin\` in the
zip). Every file is optional: without it the feature it serves is off and the log says why.

## NVIDIA DLSS (NGX models), folder `dlss\`

`off-record.exe` loads NVIDIA's NGX core from the driver (`_nvngx.dll`, found through the driver's
`NGXCore` registry values; never shipped). It passes `dlss\` beside the program to NGX as the model
folder (`LARP_DLSS_PATH` names another; `crates/larp-gpu/src/dlss.rs` `model_folder`). NGX loads the
models from there by name:

| File | Feature | Code |
|---|---|---|
| `dlss\nvngx_dlss.dll` | DLSS Super Resolution / DLAA | `crates/larp-gpu/src/dlss.rs` |
| `dlss\nvngx_dlssg.dll` | DLSS Frame Generation (also used by Streamline's DLSS-G plugin) | `crates/larp-gpu/src/dlssfg.rs` |
| `dlss\nvngx_dlssd.dll` | DLSS Ray Reconstruction (`LARP_RR=1`); without it NGX uses the driver's copy | `crates/larp-gpu/src/dlss.rs` `DLSSD_MODEL` |

These are NVIDIA's redistributable DLSS SDK binaries (DLSS SDK, `lib/Windows_x86_64/rel/`), shipped under
the NVIDIA DLSS SDK licence. No DLSS 5 / neural-rendering library (`nvngx_dlssnr.dll`) is shipped or
used.

## NVIDIA Streamline, folder `streamline\`

Only used with `LARP_FG_BACKEND=streamline` (the default backend, `ngx`, needs none of them).
`crates/larp-gpu/src/slfg.rs` takes the folder from `LARP_STREAMLINE_DIR`, else the first of
`streamline\` and `dlss\` beside the program that holds `sl.interposer.dll`. The interposer's NVIDIA
Authenticode signature is checked before it is loaded (`LARP_STREAMLINE_VERIFY=0` skips it). It must hold:

| File | Role |
|---|---|
| `streamline\sl.interposer.dll` | Streamline's interposer (device and swap-chain proxies) |
| `streamline\sl.common.dll` | Streamline's common plugin |
| `streamline\sl.dlss_g.dll` | DLSS-G plugin (frame generation) |
| `streamline\sl.reflex.dll` | Reflex plugin |
| `streamline\sl.pcl.dll` | PC Latency markers plugin |

The plugins also search `dlss\` (passed second to `slInit`), so `nvngx_dlssg.dll` need not be copied
into `streamline\`. Ship the production (signed, non-development) Streamline SDK binaries, version 2.x,
from `bin/x64/` of the Streamline SDK, under its licence.

## Microsoft D3D12 Agility SDK, folder `D3D12\`

| File | Role |
|---|---|
| `D3D12\D3D12Core.dll` | Agility SDK runtime, version 1.620 (`apps/larp/src/agility.rs`, `D3D12SDKVersion = 620`) |
| `D3D12\d3d12SDKLayers.dll` | Its debug layer (only for `LARP_D3D12_DEBUG=1`) |

From the NuGet package `Microsoft.Direct3D.D3D12`, `build/native/bin/x64` (redistributable). Without
them Windows' own runtime is used.

## SDL 3, beside the program

| File | Role |
|---|---|
| `SDL3.dll` | DualShock 4 and DualSense pads (`crates/larp-hle/src/modules/gameinput/sdl.rs`; `LARP_SDL_PATH` overrides) |
| `LICENSE-SDL3.txt` | Its zlib licence |

The official `SDL3-3.4.22-win32-x64.zip` from the libsdl-org/SDL GitHub release. SDL does not code-sign it, so the
packer checks the DLL against its SHA-256 (`6cffcf8abea2d0368ac7685e1e9bdf02a4f8d02bc33f623801f5898de70c9aa1`).
Without it, pads work only through XInput.

## Optional, not shipped by default

- `fsr\amd_fidelityfx_loader_dx12.dll` (+ the FidelityFX DLLs it loads): AMD FSR (`LARP_FSR_PATH`).
- `dittosr\amd_fidelityfx_dx12.dll` and `dittosr\dittosr.ini`: DittoSR (`LARP_DITTOSR_PATH`).
- The frame-generation unlocker's third-party `winmm.dll` / `MFGUnlocker.dll` (`LARP_MFG_UNLOCKER`, folders
  `mfg\` beside the program or `%LOCALAPPDATA%\OffRecord\mfg`): supplied by the user, never shipped.

## Loaded from the system, never shipped

`_nvngx.dll` (driver NGX core), `nvapi64.dll` (driver profile for the shader heap), `nvml.dll` (GPU
temperature row), `GFSDK_Aftermath_Lib.x64.dll` only if the user supplies it for crash dumps.
