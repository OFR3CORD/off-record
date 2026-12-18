<#
.SYNOPSIS
    Builds the release off-record.exe with no folder of the build machine in it.

.DESCRIPTION
    rustc writes source paths into the program (panic messages, line tables). This
    script maps the three folders they come from to neutral names:
      - Cargo's home (registry and git sources)  -> /cargo
      - this repository                         -> /off-record
      - the target folder (generated sources)   -> /target
    The linker writes only the PDB's file name (`/PDBALTPATH`, apps/larp/build.rs).
    Standard library paths are already /rustc/<hash>.

    Needs DXC (dxc.exe) and, for `translate --validate`, LARP_DXIL; see the README.
    Any arguments are passed on to cargo, e.g. `-- --features diagnostics`.
#>
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
# rustc lets the last matching prefix win: the target folder (often inside the
# repository) comes last.
$maps = @(
    "--remap-path-prefix=$root=/off-record",
    "--remap-path-prefix=$((Resolve-Path $cargoHome).Path)=/cargo",
    "--remap-path-prefix=$([System.IO.Path]::GetFullPath($target))=/target"
)
# CARGO_ENCODED_RUSTFLAGS keeps paths with spaces whole (one flag per 0x1F-separated field).
$env:CARGO_ENCODED_RUSTFLAGS = $maps -join [char]0x1f
Push-Location $root
try {
    cargo build --release --locked -p larp @args
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
