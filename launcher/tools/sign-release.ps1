<#
.SYNOPSIS
  Signs an Off Record release zip for the launcher's updater: writes <zip>.sig beside it.

.DESCRIPTION
  The .sig file is the statement the launcher checks (UpdateCore.cs):
      off-record-update 1
      version <Version>
      file <zip file name>
      size <bytes>
      sha256 <hex>
      signature <base64 Ed25519 signature over the lines above, each ending in LF>
  The key is an Ed25519 private key in PEM (openssl genpkey -algorithm ed25519). It is read by OpenSSL only;
  this script never prints it. After signing, the signature is checked again with the key's public half, and
  with -ExpectPublicKey (base64, as in UpdateCore.ReleaseKey) the script refuses a key the launcher does not trust.

  powershell -ExecutionPolicy Bypass -File sign-release.ps1 -Zip OffRecord-0.2.0.zip -Version 0.2.0 -Key <key.pem>
#>
# SPDX-License-Identifier: GPL-3.0-or-later
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)] [string]$Zip,
    [Parameter(Mandatory = $true)] [string]$Version,
    [Parameter(Mandatory = $true)] [string]$Key,
    [string]$ExpectPublicKey = '',
    [string]$OpenSsl = ''
)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'
if ($Version -notmatch '^v?\d{1,9}(\.\d{1,9}){0,3}(-[0-9A-Za-z.]{1,32})?$') { throw "Version '$Version' is not a release version (0.2.0, 0.2.0-test1)" }
$Version = $Version -replace '^v', ''
if (-not (Test-Path -LiteralPath $Zip -PathType Leaf)) { throw "no zip at $Zip" }
if (-not (Test-Path -LiteralPath $Key -PathType Leaf)) { throw "no key at $Key" }
$Zip = (Resolve-Path -LiteralPath $Zip).Path
$name = Split-Path -Leaf $Zip
if ($name -notmatch '^[A-Za-z0-9._-]{1,128}\.zip$') { throw "zip name '$name': letters, digits, '.', '_' and '-' only" }
if ($name -ne "OffRecord-$Version.zip") { throw "the launcher looks for OffRecord-$Version.zip, not $name" }

if (-not $OpenSsl) {
    $c = Get-Command openssl -ErrorAction SilentlyContinue
    if ($c) { $OpenSsl = $c.Source }
    else { foreach ($p in @("$env:ProgramFiles\Git\usr\bin\openssl.exe", "$env:ProgramFiles\Git\mingw64\bin\openssl.exe")) { if (Test-Path $p) { $OpenSsl = $p; break } } }
}
if (-not $OpenSsl -or -not (Test-Path $OpenSsl)) { throw 'OpenSSL 3 not found (it comes with Git for Windows); pass -OpenSsl <path>' }

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('or-sign-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    # The key's public half (raw 32 bytes: the end of the DER SubjectPublicKeyInfo).
    $pubDer = Join-Path $tmp 'pub.der'
    & $OpenSsl pkey -in $Key -pubout -outform DER -out $pubDer 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'OpenSSL could not read the key (an Ed25519 PEM private key is needed)' }
    $der = [IO.File]::ReadAllBytes($pubDer)
    if ($der.Length -ne 44) { throw 'the key is not an Ed25519 key' }
    $pub = [Convert]::ToBase64String($der, 12, 32)
    if ($ExpectPublicKey -and $pub -ne $ExpectPublicKey) { throw "this key's public half ($pub) is not the one the launcher trusts ($ExpectPublicKey)" }

    $size = (Get-Item -LiteralPath $Zip).Length
    $sha = (Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash.ToLowerInvariant()
    $statement = "off-record-update 1`nversion $Version`nfile $name`nsize $size`nsha256 $sha`n"
    $msg = Join-Path $tmp 'statement.txt'
    [IO.File]::WriteAllText($msg, $statement, (New-Object Text.UTF8Encoding($false)))
    $sigBin = Join-Path $tmp 'sig.bin'
    & $OpenSsl pkeyutl -sign -inkey $Key -rawin -in $msg -out $sigBin 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'OpenSSL could not sign' }
    $pubPem = Join-Path $tmp 'pub.pem'
    & $OpenSsl pkey -in $Key -pubout -out $pubPem 2>$null
    $null = & $OpenSsl pkeyutl -verify -pubin -inkey $pubPem -rawin -in $msg -sigfile $sigBin 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'the new signature does not verify' }
    $sig = [IO.File]::ReadAllBytes($sigBin)
    if ($sig.Length -ne 64) { throw 'unexpected signature length' }
    $out = "$Zip.sig"
    [IO.File]::WriteAllText($out, $statement + 'signature ' + [Convert]::ToBase64String($sig) + "`n", (New-Object Text.UTF8Encoding($false)))
    Write-Host "Signed: $out"
    Write-Host "  version $Version, $size bytes, SHA256 $sha"
    Write-Host "  key (public half) $pub"
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
exit 0
