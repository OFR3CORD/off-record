# Builds tests\UpdaterTests.cs with UpdateCore.cs into a throwaway console exe and runs it: version compare,
# Ed25519 (RFC 8032 and OpenSSL interop), the download checks (tampered, wrong key, downgrade, edited statement),
# unpack refusals (zip-slip, player files, DLSS files not shipped), apply, roll back. No window, no network.
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\updater-tests.ps1
# Exit code 0 when every test passes.
# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $PSScriptRoot
$fw = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319"
$tmp = Join-Path $env:TEMP ('or-updtest-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $exe = Join-Path $tmp 'updater-tests.exe'
    $refs = 'System.dll', 'System.Core.dll', 'System.Numerics.dll', 'System.IO.Compression.dll', 'System.IO.Compression.FileSystem.dll', 'System.Web.Extensions.dll' | ForEach-Object { "/r:$fw\$_" }
    $out = & "$fw\csc.exe" /nologo /target:exe /langversion:5 "/out:$exe" @refs (Join-Path $here 'UpdateCore.cs') (Join-Path $here 'tests\UpdaterTests.cs')
    if ($LASTEXITCODE -ne 0) { $out | Select-Object -First 20; 'FAILED (compile)'; exit 1 }

    # OpenSSL's signature with the RFC 8032 test 1 seed, for the interop check (skipped without OpenSSL).
    $fix = @()
    $ossl = $null
    $c = Get-Command openssl -ErrorAction SilentlyContinue
    if ($c) { $ossl = $c.Source } elseif (Test-Path "$env:ProgramFiles\Git\usr\bin\openssl.exe") { $ossl = "$env:ProgramFiles\Git\usr\bin\openssl.exe" }
    if ($ossl) {
        $seed = '9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60'
        $der = [byte[]](@(0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20) + (0..31 | ForEach-Object { [Convert]::ToByte($seed.Substring($_ * 2, 2), 16) }))
        $keyDer = Join-Path $tmp 'rfc.der'; [IO.File]::WriteAllBytes($keyDer, $der)
        $msg = Join-Path $tmp 'msg.txt'
        [IO.File]::WriteAllText($msg, "off-record-update 1`nversion 0.2.0`nfile OffRecord-0.2.0.zip`nsize 1`nsha256 $('0' * 64)`n", (New-Object Text.UTF8Encoding($false)))
        $sig = Join-Path $tmp 'sig.bin'
        & $ossl pkeyutl -sign -keyform DER -inkey $keyDer -rawin -in $msg -out $sig 2>$null
        if ($LASTEXITCODE -eq 0) {
            $b64 = Join-Path $tmp 'sig.b64'; [IO.File]::WriteAllText($b64, [Convert]::ToBase64String([IO.File]::ReadAllBytes($sig)))
            $fix = @($msg, $b64)
        }
    }
    & $exe @fix
    $code = $LASTEXITCODE
    if ($code -eq 0) { 'OK' } else { 'FAILED' }
    exit $code
}
finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
