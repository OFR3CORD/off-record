param([string]$Dir = (Split-Path -Parent $PSScriptRoot))
# Compile check of a launcher tree into a throwaway DLL: the source list and references come from its build.ps1.
# Exit code: 0 only when the sources compile with no errors and Theme.xaml parses; 1 otherwise (so a commit or a
# build chained after it with && or `if ($?)` stops).
#   powershell -NoProfile -File tests\compile-check.ps1 [<launcher folder>]
# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference = 'Stop'
$bad = 0
try {
    Set-Location $Dir
    $fw = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319"; $wpf = "$fw\WPF"
    $b = Get-Content build.ps1 -Raw
    $src = @([regex]::Matches(([regex]::Match($b, '\$src = @\(([^)]*)\)').Groups[1].Value), "'([^']+\.cs)'") | ForEach-Object { $_.Groups[1].Value })
    if ($src.Count -eq 0) { "no sources found in build.ps1"; exit 1 }
    $names = 'PresentationFramework','PresentationCore','WindowsBase','System.Xaml','System','System.Core','System.Xml','System.Web.Extensions','System.IO.Compression','System.IO.Compression.FileSystem','System.Net.Http','System.Drawing','System.Windows.Forms','System.Numerics'
    $refs = foreach ($n in $names) { foreach ($d in $wpf, $fw) { if (Test-Path "$d\$n.dll") { "/reference:$d\$n.dll"; break } } }
    $dll = Join-Path $env:TEMP ("lch-check-" + [guid]::NewGuid().ToString('N') + ".dll")
    $out = & "$fw\csc.exe" /nologo /target:library /langversion:5 "/out:$dll" @refs @src
    $code = $LASTEXITCODE
    $out | Where-Object { $_ -match ': (error|warning) ' } | Select-Object -First 12
    $errors = @($out | Where-Object { $_ -match ': error ' }).Count
    "files: " + $src.Count + "  errors: " + $errors
    if ($errors -gt 0 -or $code -ne 0) { $bad = 1 }
    Remove-Item $dll -ErrorAction SilentlyContinue
    try { [xml](Get-Content Theme.xaml -Raw) | Out-Null; "Theme.xaml parses" }
    catch { "Theme.xaml does not parse: " + $_.Exception.Message; $bad = 1 }
}
catch { "check failed: " + $_.Exception.Message; $bad = 1 }
if ($bad) { "FAILED" } else { "OK" }
exit $bad
