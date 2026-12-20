# Builds the Off Record launcher (off-record-launcher.exe) with the C# compiler of the .NET Framework 4.8 in
# Windows (no SDK, no download); the exe runs on any Windows 10/11 as it comes. Refuses while the game runs.
#   build.ps1                     -> .\out\off-record-launcher.exe
#   build.ps1 -Out <path\to.exe>
#   build.ps1 -NoSelfTest         skips the start-up self-test (--selftest: every page built off-screen)
#   build.ps1 -Version 2026.12.18-2200   the version it carries (default: now)
# The exe carries full version information (Off Record, GPL-3.0-or-later) and an application manifest
# (asInvoker, Windows 10/11, DPI aware). Its one network use is the update check (Updates.cs).
param([string]$Out = (Join-Path $PSScriptRoot 'out\off-record-launcher.exe'), [string]$Version = (Get-Date -Format 'yyyy.MM.dd-HHmm'), [switch]$NoSelfTest)
$ErrorActionPreference = 'Stop'
if ($Version -notmatch '^(\d{4})\.(\d{2})\.(\d{2})-(\d{4})$') { throw "-Version is yyyy.MM.dd-HHmm, not $Version" }
$fileVersion = '{0}.{1}.{2}.{3}' -f [int]$Matches[1], [int]$Matches[2], [int]$Matches[3], [int]$Matches[4]
if (Get-Process -Name off-record, larp, larp-diag -ErrorAction SilentlyContinue) { throw 'the game is running: build after it has closed' }

$fw = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319'
$csc = Join-Path $fw 'csc.exe'
$wpf = Join-Path $fw 'WPF'
$obj = Join-Path $PSScriptRoot 'obj'
New-Item -ItemType Directory -Force $obj, (Split-Path -Parent $Out) | Out-Null

$ico = Join-Path $obj 'app.ico'
$logo = Join-Path $PSScriptRoot 'assets\logo.png'
if (-not (Test-Path $logo)) { throw "no logo at $logo" }
Add-Type -AssemblyName System.Drawing
# The icon: the Off Record logo scaled into PNG frames (16 to 256 px) of one .ico, the exe's icon and the window's.
$src = [System.Drawing.Image]::FromFile($logo)
function New-LogoFrame([int]$size) {
    $bmp = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'; $g.InterpolationMode = 'HighQualityBicubic'
    $g.Clear([System.Drawing.Color]::Transparent)
    # the logo has a wide margin: crop to its middle 82 % so small icons stay readable
    $m = [int]($src.Width * 0.09)
    $g.DrawImage($src, (New-Object System.Drawing.Rectangle 0, 0, $size, $size), $m, $m, $src.Width - 2 * $m, $src.Height - 2 * $m, [System.Drawing.GraphicsUnit]::Pixel)
    $g.Dispose()
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
    , @($size, $ms.ToArray())
}
$frames = foreach ($size in 16, 24, 32, 48, 64, 128, 256) { New-LogoFrame $size }
$src.Dispose()
$fs = [System.IO.File]::Create($ico)
$bw = New-Object System.IO.BinaryWriter $fs
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$frames.Count)
$offset = 6 + 16 * $frames.Count
foreach ($f in $frames) {
    $s = $f[0]; $b = $f[1]
    $bw.Write([byte]($s % 256)); $bw.Write([byte]($s % 256)); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([uint16]1); $bw.Write([uint16]32); $bw.Write([uint32]$b.Length); $bw.Write([uint32]$offset)
    $offset += $b.Length
}
foreach ($f in $frames) { $bw.Write([byte[]]$f[1]) }
$bw.Close()

$refs = @(
    (Join-Path $wpf 'PresentationFramework.dll'), (Join-Path $wpf 'PresentationCore.dll'), (Join-Path $wpf 'WindowsBase.dll'),
    (Join-Path $fw 'System.Xaml.dll'), (Join-Path $fw 'System.dll'), (Join-Path $fw 'System.Core.dll'), (Join-Path $fw 'System.Xml.dll'),
    (Join-Path $fw 'System.Web.Extensions.dll'), (Join-Path $fw 'System.IO.Compression.dll'), (Join-Path $fw 'System.IO.Compression.FileSystem.dll'),
    (Join-Path $fw 'System.Drawing.dll'), (Join-Path $fw 'System.Windows.Forms.dll'), (Join-Path $fw 'System.Numerics.dll')
) | ForEach-Object { "/r:`"$_`"" }
# The version information Windows shows (Properties > Details).
$info = Join-Path $obj 'VersionInfo.cs'
[IO.File]::WriteAllText($info, @"
// Written by build.ps1 for release $Version.
using System.Reflection;
[assembly: AssemblyTitle("Off Record")]
[assembly: AssemblyProduct("Off Record")]
[assembly: AssemblyCompany("Off Record contributors")]
[assembly: AssemblyDescription("Off Record launcher: settings, mods and Play")]
[assembly: AssemblyCopyright("Copyright Off Record contributors. GPL-3.0-or-later.")]
[assembly: AssemblyVersion("1.0.0.0")]
// .NET 4.8 behaviour (per-monitor DPI scaling in WPF among it): without it the runtime keeps 4.0 quirks.
[assembly: System.Runtime.Versioning.TargetFramework(".NETFramework,Version=v4.8", FrameworkDisplayName = ".NET Framework 4.8")]
[assembly: AssemblyFileVersion("$fileVersion")]
[assembly: AssemblyInformationalVersion("$Version")]
"@, (New-Object Text.UTF8Encoding $false))

# The application manifest: runs as the user who starts it (never asks to elevate), Windows 10 and 11, DPI aware.
$manifest = Join-Path $obj 'app.manifest'
[IO.File]::WriteAllText($manifest, @"
<?xml version="1.0" encoding="utf-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" name="OffRecord.Launcher" type="win32"/>
  <description>Off Record launcher</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v2">
    <security>
      <requestedPrivileges xmlns="urn:schemas-microsoft-com:asm.v3">
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"@, (New-Object Text.UTF8Encoding $false))

$src = @('Launcher.cs', 'Ini.cs', 'Kbm.cs', 'Local.cs', 'Runs.cs', 'Saves.cs', 'Extras.cs', 'Home.cs', 'Mods.cs', 'Steam.cs', 'Start.cs', 'Builds.cs', 'Switches.cs', 'Pad.cs', 'Bench.cs', 'Fix.cs', 'TopNav.cs', 'Looks.cs', 'UpdateCore.cs', 'Updates.cs' | ForEach-Object { "`"$(Join-Path $PSScriptRoot $_)`"" }) + "`"$info`""
$cscArgs = @('/nologo', '/target:winexe', '/platform:anycpu', '/optimize+', '/langversion:5', "/out:`"$Out`"", "/win32icon:`"$ico`"", "/win32manifest:`"$manifest`"",
    "/resource:`"$(Join-Path $PSScriptRoot 'Theme.xaml')`",Theme.xaml", "/resource:`"$ico`",app.ico", "/resource:`"$logo`",logo.png", "/resource:`"$(Join-Path $PSScriptRoot 'assets\default-bindings.ini')`",default-bindings.ini") + $refs + $src
& $csc @cscArgs
if ($LASTEXITCODE -ne 0) { throw "csc failed ($LASTEXITCODE)" }
Write-Host "built $Out"

# The self-test: the new exe opens its window and every page off-screen on a throwaway package (a stand-in
# layer, never run; no network) and exits 0, or 1 with the exception. A launcher that cannot open fails the build.
if (-not $NoSelfTest) {
    $st = Join-Path $env:TEMP ('launcher-selftest-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force (Join-Path $st 'bin') | Out-Null
    [IO.File]::WriteAllText((Join-Path $st 'bin\off-record.exe'), 'stand-in, never run')
    $res = Join-Path $st 'selftest.txt'
    try {
        $p = Start-Process -FilePath $Out -ArgumentList @('--root', "`"$st`"", '--selftest', "`"$res`"") -PassThru
        if (-not $p.WaitForExit(90000)) { $p.Kill(); throw 'self-test: the launcher did not finish within 90 s' }
        $report = if (Test-Path $res) { (Get-Content $res -Raw).Trim() } else { 'no report' }
        if ($p.ExitCode -ne 0 -or $report -ne 'ok') { throw "self-test failed (exit $($p.ExitCode)):`n$report" }
        Write-Host 'self-test ok: the window and every page open'
    } finally { Remove-Item -LiteralPath $st -Recurse -Force -ErrorAction SilentlyContinue }
}
