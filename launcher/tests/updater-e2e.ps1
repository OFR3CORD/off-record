# End-to-end test of the launcher's updater against a fake release served on this PC's loopback address (never
# GitHub). Builds two launchers (A and B), installs A in a scratch package with player files, then runs the real
# launcher with --update-feed http://127.0.0.1:<port>/... --update-pubkey <a throwaway test key> --update-now-and-exit:
#   1. 0.1.0 -> 0.2.0, signed by tools\sign-release.ps1: installed, A kept in updates\previous, player files untouched
#   2. 0.3.0 whose launcher cannot start: rolled back to 0.2.0
#   3. a zip changed after signing, 4. another key, 5. an older version, 6. a zip-slip entry, 7. a player file in
#      the zip: nothing installed, nothing written outside
# Never starts the game: the layer is a stand-in text file and nothing presses Play. Run it while no game runs (the
# builds refuse otherwise), e.g. inside the build slot.
#   powershell -NoProfile -ExecutionPolicy Bypass -File tests\updater-e2e.ps1 [-Keep] [-GameCheck <script>]
# -GameCheck: a bash script that exits 0 while a game runs (checked before every launcher start).
# Exit code 0 when every check passes.
# SPDX-License-Identifier: GPL-3.0-or-later
param([switch]$Keep, [string]$GameCheck = '')
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $PSScriptRoot
$work = Join-Path $env:TEMP ('or-upde2e-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Path $work | Out-Null
$script:fails = 0
function Check([bool]$ok, [string]$what) { if ($ok) { "ok    $what" } else { $script:fails++; "FAIL  $what" } }
function Sha([string]$p) { if (Test-Path -LiteralPath $p) { (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash } else { 'missing' } }
$utf8 = New-Object Text.UTF8Encoding($false)
function Put([string]$path, [string]$text) { New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null; [IO.File]::WriteAllText($path, $text, $utf8) }

$ossl = $null
$c = Get-Command openssl -ErrorAction SilentlyContinue
if ($c) { $ossl = $c.Source } elseif (Test-Path "$env:ProgramFiles\Git\usr\bin\openssl.exe") { $ossl = "$env:ProgramFiles\Git\usr\bin\openssl.exe" }
if (-not $ossl) { 'OpenSSL not found'; exit 1 }
$bash = "$env:ProgramFiles\Git\bin\bash.exe"
function No-Game {
    foreach ($n in 'off-record', 'larp', 'larp-diag') { if (Get-Process -Name $n -ErrorAction SilentlyContinue) { return $false } }
    if ($GameCheck) { & $bash $GameCheck *> $null; if ($LASTEXITCODE -ne 1) { return $false } }
    return $true
}

$server = $null
try {
    # ---- two launcher builds (different bytes: different version stamps)
    $a = Join-Path $work 'build-a\off-record-launcher.exe'; $b = Join-Path $work 'build-b\off-record-launcher.exe'
    foreach ($pair in @(@($a, '2026.12.20-0701'), @($b, '2026.12.20-0702'))) {
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $here 'build.ps1') -Out $pair[0] -Version $pair[1] | Out-Null
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path $pair[0])) { throw "build failed: $($pair[1])" }
    }
    $hashA = Sha $a; $hashB = Sha $b
    "built A $($hashA.Substring(0,12)), B $($hashB.Substring(0,12))"

    # ---- throwaway test keys (never the release key)
    $key = Join-Path $work 'test-key.pem'; $other = Join-Path $work 'other-key.pem'
    & $ossl genpkey -algorithm ed25519 -out $key 2>$null; & $ossl genpkey -algorithm ed25519 -out $other 2>$null
    & $ossl pkey -in $key -pubout -outform DER -out "$key.der" 2>$null
    $pub = [Convert]::ToBase64String([IO.File]::ReadAllBytes("$key.der"), 12, 32)

    # ---- the install (A) with player files
    $root = Join-Path $work 'install'
    $game = Join-Path $work 'game'
    New-Item -ItemType Directory -Force $root | Out-Null
    Copy-Item $a (Join-Path $root 'off-record-launcher.exe') -Force
    Put "$root\bin\off-record.exe" 'stand-in layer A, never run'
    Put "$root\bin\shader-replace\0000000000000001.pixel.dxil" 'dropped in 0.2.0'
    Put "$root\release.txt" "0.1.0`n"
    $sums = foreach ($r in 'off-record-launcher.exe', 'bin/off-record.exe', 'bin/shader-replace/0000000000000001.pixel.dxil') { (Sha (Join-Path $root $r)).ToLower() + '  ' + $r }
    Put "$root\SHA256SUMS.txt" (($sums -join "`n") + "`n")
    Put "$game\MicrosoftGame.config" '<?xml version="1.0" encoding="utf-8"?><Game configVersion="1"><TitleId>0000ABCD</TitleId><ExecutableList><Executable Name="stand-in.exe" Id="Game" /></ExecutableList></Game>'
    Put "$game\stand-in.exe" 'stand-in'
    Put "$root\game-dir.txt" $game
    $players = 'options.ini', 'bindings.ini', 'data\0000ABCD\settings.ini', 'data\7952987A\settings.ini', 'mods\pack\notes.txt', 'cache\pipelines.bin', 'logs\play.log', 'backups\saves-1.zip'
    foreach ($p in $players) { Put (Join-Path $root $p) ("player file " + $p + " " + [guid]::NewGuid()) }
    $playerHash = ($players | ForEach-Object { Sha (Join-Path $root $_) }) -join '|'
    Put "$work\outside-canary.txt" 'outside'

    # ---- the fake release feed on loopback
    $feed = Join-Path $work 'feed'
    New-Item -ItemType Directory -Force "$feed\releases", "$feed\dl" | Out-Null
    $l = New-Object Net.Sockets.TcpListener([Net.IPAddress]::Loopback, 0); $l.Start(); $port = $l.LocalEndpoint.Port; $l.Stop()
    $py = (Get-Command python -ErrorAction Stop).Source
    $server = Start-Process -FilePath $py -ArgumentList @('-I', '-m', 'http.server', "$port", '--bind', '127.0.0.1', '--directory', $feed) -PassThru -WindowStyle Hidden
    Start-Sleep -Milliseconds 800
    $base = "http://127.0.0.1:$port"
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

    function Make-Release([string]$version, [hashtable]$files, [string]$signKey, [switch]$TamperAfter, [string[]]$RawEntries) {
        $zip = Join-Path "$feed\dl" "OffRecord-$version.zip"
        Remove-Item "$zip*" -ErrorAction SilentlyContinue
        $z = [IO.Compression.ZipFile]::Open($zip, 'Create')
        try {
            foreach ($k in $files.Keys) {
                $e = $z.CreateEntry("OffRecord-$version/$k")
                $s = $e.Open(); $bytes = $files[$k]; $s.Write($bytes, 0, $bytes.Length); $s.Dispose()
            }
            foreach ($r in $RawEntries) { $e = $z.CreateEntry($r); $s = $e.Open(); $s.WriteByte(65); $s.Dispose() }
        } finally { $z.Dispose() }
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $here 'tools\sign-release.ps1') -Zip $zip -Version $version -Key $signKey | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "signing $version failed" }
        if ($TamperAfter) { $bytes = [IO.File]::ReadAllBytes($zip); $bytes[[int]($bytes.Length / 3)] = $bytes[[int]($bytes.Length / 3)] -bxor 0x40; [IO.File]::WriteAllBytes($zip, $bytes) }
        $size = (Get-Item $zip).Length
        $json = '{"tag_name":"v' + $version + '","name":"Off Record ' + $version + '","draft":false,"prerelease":false,"published_at":"2026-12-20T00:00:00Z","body":"## Test release ' + $version + '\r\n- a fake release on loopback","assets":[' +
            '{"name":"OffRecord-' + $version + '.zip","size":' + $size + ',"browser_download_url":"' + $base + '/dl/OffRecord-' + $version + '.zip"},' +
            '{"name":"OffRecord-' + $version + '.zip.sig","size":300,"browser_download_url":"' + $base + '/dl/OffRecord-' + $version + '.zip.sig"}]}'
        Put "$feed\releases\latest" $json
    }

    function Run-Launcher([string]$label) {
        if (-not (No-Game)) { throw "a game is running: stopped before $label" }
        foreach ($f in 'result.txt', 'test-outcome.txt', 'latest.json', 'latest.etag', 'last-check.txt') { Remove-Item (Join-Path $root "updates\$f") -ErrorAction SilentlyContinue }
        $p = Start-Process -FilePath (Join-Path $root 'off-record-launcher.exe') -ArgumentList @('--root', $root, '--size', '1040x680', '--update-feed', "$base/releases/latest", '--update-pubkey', $pub, '--update-now-and-exit') -PassThru
        if (-not $p.WaitForExit(90000)) { $p.Kill(); "timeout: $label" }
        # The helper (when one started) writes result.txt; the reopened launcher closes by itself in tests.
        $until = (Get-Date).AddSeconds(120)
        while ((Get-Date) -lt $until) {
            if ((Test-Path "$root\updates\test-outcome.txt") -or (Test-Path "$root\updates\result.txt")) { break }
            Start-Sleep -Milliseconds 500
        }
        $until = (Get-Date).AddSeconds(30)
        while ((Get-Date) -lt $until -and (Get-Process | Where-Object { $_.Path -and ($_.Path -like "$work*") })) { Start-Sleep -Milliseconds 500 }
        foreach ($q in (Get-Process | Where-Object { $_.Path -and ($_.Path -like "$work*") -and $_.Id -ne $server.Id })) { "left running: $($q.Path)"; $q.Kill() }
    }
    function Outcome { if (Test-Path "$root\updates\test-outcome.txt") { (Get-Content "$root\updates\test-outcome.txt" -Raw).Trim() } else { '' } }
    function Result { if (Test-Path "$root\updates\result.txt") { (Get-Content "$root\updates\result.txt" -Raw).Trim() } else { '' } }
    $bytesB = [IO.File]::ReadAllBytes($b)
    $ascii = [Text.Encoding]::ASCII

    # 1. a good update
    Make-Release '0.2.0' @{ 'off-record-launcher.exe' = $bytesB; 'bin/off-record.exe' = $ascii.GetBytes('stand-in layer B, never run'); 'release.txt' = $ascii.GetBytes("0.2.0`n"); 'README.md' = $ascii.GetBytes('readme B') } $key
    Run-Launcher '0.2.0'
    Check ((Result) -like 'ok 0.2.0*') "1. update to 0.2.0 reports ok ($(Result))"
    Check ((Sha "$root\off-record-launcher.exe") -eq $hashB) '1. the launcher is B'
    Check ((Get-Content "$root\bin\off-record.exe" -Raw) -like '*layer B*') '1. the layer is B'
    Check ((Get-Content "$root\release.txt" -Raw).Trim() -eq '0.2.0') '1. release.txt is 0.2.0'
    Check ((Sha "$root\updates\previous\off-record-launcher.exe") -eq $hashA) '1. A is kept in updates\previous'
    Check (-not (Test-Path "$root\bin\shader-replace\0000000000000001.pixel.dxil")) '1. a file 0.2.0 dropped is moved out'
    Check ((($players | ForEach-Object { Sha (Join-Path $root $_) }) -join '|') -eq $playerHash) '1. player files untouched'
    $stateB = (Get-ChildItem $root -Recurse -File | Where-Object { $_.FullName -notlike "$root\updates\*" -and $_.Name -ne 'launcher.ini' } | Sort-Object FullName | ForEach-Object { $_.FullName + '=' + (Sha $_.FullName) }) -join "`n"

    # 2. a launcher that cannot start: rolled back
    Make-Release '0.3.0' @{ 'off-record-launcher.exe' = $ascii.GetBytes('this is not a program'); 'bin/off-record.exe' = $ascii.GetBytes('stand-in layer C'); 'release.txt' = $ascii.GetBytes("0.3.0`n") } $key
    Run-Launcher '0.3.0'
    $state = (Get-ChildItem $root -Recurse -File | Where-Object { $_.FullName -notlike "$root\updates\*" -and $_.Name -ne 'launcher.ini' } | Sort-Object FullName | ForEach-Object { $_.FullName + '=' + (Sha $_.FullName) }) -join "`n"
    Check ((Result) -like 'failed 0.3.0*') "2. the broken 0.3.0 reports failed ($((Result) -replace "`n", ' / '))"
    Check ($state -eq $stateB) '2. rolled back: the install is 0.2.0 again, byte for byte'

    # 3-7. refused before anything is written
    $cases = @(
        @{ Label = '3. zip changed after signing'; Version = '0.4.0'; Key = $key; Tamper = $true; Raw = @(); Expect = 'SHA-256|bytes|zip' },
        @{ Label = '4. signed with another key'; Version = '0.4.0'; Key = $other; Tamper = $false; Raw = @(); Expect = 'signature does not match' },
        @{ Label = '6. zip-slip entry'; Version = '0.5.0'; Key = $key; Tamper = $false; Raw = @('OffRecord-0.5.0/../../outside-evil.txt'); Expect = 'leaves its folder|outside' },
        @{ Label = '7. a player file in the zip'; Version = '0.6.0'; Key = $key; Tamper = $false; Raw = @('OffRecord-0.6.0/options.ini'); Expect = "launcher's own files" }
    )
    foreach ($t in $cases) {
        Make-Release $t.Version @{ 'off-record-launcher.exe' = $bytesB; 'bin/off-record.exe' = $ascii.GetBytes('stand-in layer X') } $t.Key -TamperAfter:$t.Tamper -RawEntries $t.Raw
        Run-Launcher $t.Label
        $state = (Get-ChildItem $root -Recurse -File | Where-Object { $_.FullName -notlike "$root\updates\*" -and $_.Name -ne 'launcher.ini' } | Sort-Object FullName | ForEach-Object { $_.FullName + '=' + (Sha $_.FullName) }) -join "`n"
        Check (((Outcome) -like 'refused*') -and ((Outcome) -match $t.Expect)) "$($t.Label): refused ($((Outcome) -replace "`n", ' / '))"
        Check ($state -eq $stateB) "$($t.Label): install unchanged"
    }
    Make-Release '0.1.5' @{ 'off-record-launcher.exe' = $bytesB } $key
    Run-Launcher '5. older version'
    Check ((Outcome) -like 'up-to-date*') "5. an older release (0.1.5) is not offered ($((Outcome) -replace "`n", ' / '))"
    Check (@(Get-ChildItem $work -Recurse -Filter 'outside-evil.txt').Count -eq 0) 'nothing written outside the install (zip-slip)'
    Check ((Get-Content "$work\outside-canary.txt" -Raw) -eq 'outside') 'the file beside the install is untouched'
    Check ((($players | ForEach-Object { Sha (Join-Path $root $_) }) -join '|') -eq $playerHash) 'player files untouched after every case'
    ''
    'update.log:'
    Get-Content "$root\updates\update.log" | Select-Object -Last 40
}
catch { $script:fails++; "FAIL  stopped: $($_.Exception.Message)" }
finally {
    if ($server -and -not $server.HasExited) { $server.Kill() }
    if ($Keep) { "kept: $work" } else { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }
}
if ($script:fails -eq 0) { 'OK'; exit 0 } else { "FAILED ($($script:fails))"; exit 1 }
