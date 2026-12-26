# Does "Restore" (Saves.cs) ever lose a save? Runs this launcher with --restore-saves-and-exit in throwaway folders.
#   counts  the oldest, a middle and the newest of four, five and six copies; the 2 GB limit
#   read    a chosen copy that cannot be read; one without its saves beside whole ones
#   full    the disk full in the middle of every single file that is copied, one run for each (--full-after)
#   busy    the saves held open by another program; the launcher ended between the two renames, and before them
#   play    the ordinary copy at Play, while another program has a save open for writing, and while it writes to it, fast or slowly
#   twice   two restores in a row, forth and back; no saves there at all
# In every case: the saves are the chosen copy or exactly what they were, the chosen copy is still there and whole, what
# was there before is the newest copy when it was replaced, and the player's line says which of the two it is.
#   check-restore.ps1 [-New out\off-record-launcher.exe]
# Writes <Work>\restore.txt; exit 0 when every case passes. Never run beside the game.
# SPDX-License-Identifier: GPL-3.0-or-later
param(
    [string]$New = (Join-Path (Split-Path -Parent $PSScriptRoot) 'out\off-record-launcher.exe'),
    [string]$Work = (Join-Path $env:TEMP 'offrecord-restore')
)
$ErrorActionPreference = 'Stop'
if (Get-Process -Name off-record, larp, larp-diag -ErrorAction SilentlyContinue) { throw 'the game is running: run this after the game has closed' }
if (Test-Path $Work) { [IO.Directory]::Delete($Work, $true) }
New-Item -ItemType Directory -Force $Work | Out-Null
$report = Join-Path $Work 'restore.txt'
$fails = 0; $cases = 0
function Say($x) { Add-Content $report $x -Encoding UTF8; Write-Output $x }
Set-Content $report "restore $(Get-Date -Format s): $New ($((Get-FileHash $New -Algorithm MD5).Hash))"
$t = Join-Path $Work ("p t" + [char]0xE4 + "st")
$title = Join-Path $t 'data\7952987A'; $saves = Join-Path $title 'saves'; $copies = Join-Path $t 'backups\saves'
$names = 'slot', 'player\v1\blob', 'player\v1\index'
function Put-Set([string]$dir, [string]$word) { foreach ($n in $names) { $f = Join-Path $dir $n; New-Item -ItemType Directory -Force (Split-Path -Parent $f) | Out-Null; [IO.File]::WriteAllText($f, "$word $n " + ('x' * 2000)) } }
# One word for what a folder holds: the word all three files were written with, or what is wrong with it.
function Get-Set([string]$dir) {
    if (-not (Test-Path -LiteralPath $dir)) { return '<none>' }
    $have = @(Get-ChildItem -LiteralPath $dir -Recurse -File | ForEach-Object { $_.FullName.Substring($dir.Length + 1) } | Sort-Object)
    if (($have -join '|') -ne (($names | Sort-Object) -join '|')) { return "<files: $($have -join ', ')>" }
    $w = foreach ($n in $names) { $x = [IO.File]::ReadAllText((Join-Path $dir $n)); if ($x -notmatch "^(.+) $([regex]::Escape($n)) x{2000}$") { return "<$n is not whole>" }; $Matches[1] }
    $u = @($w | Select-Object -Unique); if ($u.Count -eq 1) { $u[0] } else { "<mixed: $($w -join ', ')>" }
}
function New-Case([int]$count) {      # copy 1 is the oldest; the saves now are "now"
    if (Test-Path $t) { [IO.Directory]::Delete($t, $true) }
    New-Item -ItemType Directory -Force (Join-Path $t 'bin'), (Join-Path $t 'game') | Out-Null
    Set-Content (Join-Path $t 'bin\off-record.exe') 'stand-in, never started here'
    Copy-Item $New (Join-Path $t 'off-record-launcher.exe')
    Set-Content (Join-Path $t 'game\stand-in.exe') 'stand-in game exe'
    # Play takes the folder for a game only by this file; the title id is the one the saves of this test lie under.
    [IO.File]::WriteAllText((Join-Path $t 'game\MicrosoftGame.config'), '<?xml version="1.0" encoding="utf-8"?><Game configVersion="1"><TitleId>7952987A</TitleId><ExecutableList><Executable Name="stand-in.exe" Id="Game" /></ExecutableList></Game>')
    Set-Content (Join-Path $t 'game-dir.txt') (Join-Path $t 'game') -Encoding UTF8
    [IO.File]::WriteAllText((Join-Path $t 'launcher.ini'), "console = x`r`nintro = 0`r`nminimize = 0`r`n")
    Put-Set $saves 'now'
    for ($i = 1; $i -le $count; $i++) { Put-Set (Join-Path $copies "2024010$i-120000-play\saves") "copy $i" }
}
function Get-Copy([int]$i) { Get-Set (Join-Path $copies "2024010$i-120000-play\saves") }
# <word> when some copy holds these saves: the launcher may make a new one, and an old one of the same saves may go.
function Held([string]$word) { if (@(Get-ChildItem $copies -Directory | Where-Object { (Get-Set (Join-Path $_.FullName 'saves')) -eq $word }).Count) { $word } else { '<none>' } }
function Newest { $d = Get-ChildItem $copies -Directory | Where-Object { $_.Name -match '^\d{8}-\d{6}-[a-z-]+$' } | Sort-Object Name | Select-Object -Last 1; "$($d.Name -replace '^\d{8}-\d{6}-', ''): $(Get-Set (Join-Path $d.FullName 'saves'))" }
# index: 0 is the newest, as in the list. Returns the player's line.
function Restore([int]$index, [string[]]$more = @()) {
    # The launcher takes any off-record.exe for the running game, a stand-in of another test's as well.
    for ($k = 0; $k -lt 60 -and (Get-Process off-record, larp -ErrorAction SilentlyContinue); $k++) { Start-Sleep 1 }
    $res = Join-Path $Work 'said.txt'; if (Test-Path $res) { Remove-Item $res }
    $p = Start-Process -PassThru (Join-Path $t 'off-record-launcher.exe') -ArgumentList (@('--restore-saves-and-exit', "`"$res`"", "$index", '--update-url', 'http://127.0.0.1:9') + $more)
    $null = $p.Handle
    if (-not $p.WaitForExit(60000)) { Stop-Process -Id $p.Id -Force; throw 'the launcher did not end within 60 s' }
    ([IO.File]::ReadAllText($res)).Trim() -replace '^status: ', ''
}
function Want([string]$tag, [string]$got, [string]$like) {
    $script:cases++
    if ($got -match $like) { Say "PASS  $tag" } else { $script:fails++; Say "FAIL  $tag : '$got', not like '$like'" }
}
function Left { @(Get-ChildItem $title -Directory | Where-Object { $_.Name -ne 'saves' } | ForEach-Object { $_.Name }) + @(Get-ChildItem $copies -Directory | Where-Object { $_.Name -match 'part|leftover' } | ForEach-Object { $_.Name }) -join ' ' }
$Good = 'Saves restored from \d+ \w+, \d\d:\d\d\. What was there before is the newest backup\.'
$Same = 'Your saves are as they were\. '

# ---- counts ----
foreach ($count in 4, 5, 6) {
    foreach ($i in 1, [int][Math]::Ceiling($count / 2), $count) {
        New-Case $count
        $said = Restore ($count - $i)
        Want "$count copies, back to number ${i}: the saves, the chosen copy, the newest copy, the line" "$(Get-Set $saves) | $(Get-Copy $i) | $(Newest) | $said" "^copy $i \| copy $i \| before-restore: now \| $Good$"
        Want "$count copies, number ${i}: the list is thinned after it, and nothing is left lying about" "$(@(Get-ChildItem $copies -Directory).Count) [$(Left)]" '^[56] \[\]$'
    }
}
New-Case 3
foreach ($i in 2, 3) { $f = Join-Path $copies "2024010$i-120000-play\saves\big"; $null = New-Item -ItemType File -Force $f; $null = fsutil sparse setflag $f; $s = [IO.File]::OpenWrite($f); $s.SetLength(1500MB); $s.Close() }
$said = Restore 2
Want 'copies of 3 GB, back to the small oldest one' "$(Get-Set $saves) | $(Get-Copy 1) | $said" "^copy 1 \| copy 1 \| $Good$"

# ---- a copy that cannot be read ----
New-Case 5
$lock = [IO.File]::Open((Join-Path $copies '20240101-120000-play\saves\player\v1\index'), 'Open', 'Read', 'None')
$said = Restore 4; $lock.Dispose()
Want 'a chosen copy that cannot be read' "$(Get-Set $saves) | $(Get-Copy 1) | $said" "^now \| copy 1 \| ${Same}This backup could not be put back: "
Want 'and nothing is left lying about, no copy was cleared away' "$(@(Get-ChildItem $copies -Directory).Count) [$(Left)]" '^5 \[\]$'
New-Case 5
foreach ($d in 1, 3) { [IO.Directory]::Delete((Join-Path $copies "2024010$d-120000-play\saves"), $true) }
$said = Restore 2
Want 'copies without their saves hide none of the others, count for nothing and are left alone' "$(Get-Set $saves) | $((1..5 | ForEach-Object { Get-Copy $_ }) -join ' ') | $said" "^copy 2 \| <none> copy 2 <none> copy 4 copy 5 \| $Good$"

New-Case 6
$lock = [IO.File]::Open((Join-Path $copies '20240101-120000-play\saves\player\v1\index'), 'Open', 'Read', 'Read')
$said = Restore 0; $lock.Dispose()
Want 'a copy held open while the list is thinned stays whole, or goes whole' "$(Get-Copy 1) | $(Get-Set $saves) | $said" "^(copy 1|<none>) \| copy 6 \| $Good$"

# ---- the disk full in the middle of each file ----
$n = 0
while ($true) {
    New-Case 5
    $said = Restore 4 @('--full-after', "$n")
    if ($said -match "^$Good$") { Want "the disk full: with room for $n files it goes" "$(Get-Set $saves) | $(Get-Copy 1) | $(Newest)" '^copy 1 \| copy 1 \| before-restore: now$'; break }
    $why = if ($n -lt $names.Count) { 'This backup could not be put back' } else { 'They could not be backed up first, so nothing was put back' }
    Want "the disk full in file $($n + 1)" "$(Get-Set $saves) | $(Get-Copy 1) | $(@(Get-ChildItem $copies -Directory).Count) [$(Left)] | $said" "^now \| copy 1 \| 5 \[\] \| $Same${why}: There is not enough space on the disk\.$"
    if (++$n -gt 20) { Want 'the disk full: it goes at some point' "$n" '^x$'; break }
}

# ---- held open; ended in the middle ----
New-Case 5
$lock = [IO.File]::Open((Join-Path $saves 'slot'), 'Open', 'Read', 'ReadWrite')
$said = Restore 4; $lock.Dispose()
Want 'the saves held open by another program' "$(Get-Set $saves) | $(Get-Copy 1) | [$(Left)] | $said" "^now \| copy 1 \| \[\] \| ${Same}The backup could not be put in their place: "
New-Case 5
Rename-Item $saves 'saves.old-20250101-120000'; Put-Set (Join-Path $title 'saves.new-20250101-120000') 'copy 1'
$said = Restore 99
Want 'ended between the two renames: the saves are back in their place' "$(Get-Set $saves) [$(Left)]" '^now \[\]$'
New-Case 5
Rename-Item $saves 'saves.restoring-120000'
$null = Restore 99
Want 'ended there by a launcher before this one: the same' "$(Get-Set $saves) [$(Left)]" '^now \[\]$'

# ---- the ordinary copy: at Play ----
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$fake = Join-Path $Work 'off-record.exe'
& $csc /nologo /target:exe /optimize+ "/out:$fake" (Join-Path $PSScriptRoot 'fake-game.cs') | Out-Null
function Play {
    Copy-Item $fake (Join-Path $t 'bin\off-record.exe') -Force
    [IO.File]::AppendAllText((Join-Path $t 'launcher.ini'), "nv_shader_heap = off`r`n")
    $env:FAKE_DUMP = Join-Path $Work 'dump.txt'; $env:FAKE_SECONDS = '0.2'
    $p = Start-Process -PassThru (Join-Path $t 'off-record-launcher.exe') -ArgumentList '--play-and-exit', '--update-url', 'http://127.0.0.1:9'
    $null = $p.Handle
    if (-not $p.WaitForExit(90000)) { Stop-Process -Id $p.Id -Force; Get-Process off-record -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($t) } | Stop-Process -Force; throw 'the launcher did not end within 90 s' }
}
New-Case 2; Play
Want 'Play makes its copy' (Newest) '^play: now$'
New-Case 2
$open = [IO.File]::Open((Join-Path $saves 'slot'), 'Open', 'ReadWrite', 'ReadWrite'); Play; $open.Dispose()
Want 'and with a save held open for writing by another program: whole, but nobody can say it is finished, so it is marked' (Newest) '^play-mixed: now$'
New-Case 5
$ps = [PowerShell]::Create(); $null = $ps.AddScript({ param($f) $s = [IO.File]::Open($f, 'Open', 'ReadWrite', 'ReadWrite'); $e = [DateTime]::UtcNow.AddSeconds(100); $i = 0; while ([DateTime]::UtcNow -lt $e -and -not (Test-Path "$f.stop")) { $s.Position = 0; $b = [Text.Encoding]::ASCII.GetBytes(($i++).ToString('D12')); $s.Write($b, 0, 12); $s.Flush() }; $s.Dispose() }).AddArgument((Join-Path $saves 'slot'))
$h = $ps.BeginInvoke(); Start-Sleep -Milliseconds 300; Play
$d = Get-ChildItem $copies -Directory | Sort-Object Name | Select-Object -Last 1
$log = [IO.File]::ReadAllText((Join-Path $t 'logs\launcher.log'))
Want 'and while it writes to it all the time: a copy with every file, marked, and the player is told' "$($d.Name -replace '^\d{8}-\d{6}-') $(@(Get-ChildItem (Join-Path $d.FullName 'saves') -Recurse -File).Count) $((Get-Item (Join-Path $d.FullName 'saves\slot')).Length -eq (Get-Item (Join-Path $saves 'slot')).Length) | $([regex]::Match($log, '(?m)The newest copy.*$').Value.Trim())" '^play-mixed 3 True \| The newest copy of your saves may be incomplete: another program was writing to them all the while\. The good copies stay in the list\.$'
Play; Play
[IO.File]::WriteAllText((Join-Path $saves 'slot.stop'), ''); $null = $ps.EndInvoke($h); $ps.Dispose()
Want 'three of those: one is kept, and all five good ones' "$((1..5 | ForEach-Object { Get-Copy $_ }) -join ' ') + $(@(Get-ChildItem $copies -Directory | Where-Object { $_.Name -notmatch '^2024' }).Count)" '^copy 1 copy 2 copy 3 copy 4 copy 5 \+ 1$'

# A save that is written slowly, in small steps: it looks the same for the moment when a copy of it is compared.
Add-Type -TypeDefinition @'
using System; using System.IO; using System.Threading;
public class SlowSave {     // the whole file in one letter, then in the next, 64 KB and 1 ms at a time
    volatile bool stop; Thread t;
    public SlowSave(string file, int size, string copies) {     // copies: writes the file to its end once a copy has begun there, and is done; empty (PowerShell makes that of $null): until Stop
        t = new Thread(() => { using (var s = new FileStream(file, FileMode.Open, FileAccess.ReadWrite, FileShare.ReadWrite, 4096)) {
            byte c = (byte)'a'; var b = new byte[65536];
            while (!stop) {
                c = c == 'z' ? (byte)'a' : (byte)(c + 1); for (int i = 0; i < b.Length; i++) b[i] = c;
                s.Position = 0; for (int n = 0; n < size; n += b.Length) { s.Write(b, 0, b.Length); s.Flush(); Thread.Sleep(1); }
                if (!string.IsNullOrEmpty(copies) && Directory.GetDirectories(copies, "*.part").Length > 0) break;
            } } }); t.IsBackground = true; t.Start(); }
    public void Stop() { stop = true; t.Join(10000); }
    public static string Whole(string file) { var b = File.ReadAllBytes(file); for (int i = 1; i < b.Length; i++) if (b[i] != b[0]) return "torn"; return "whole"; }
}
'@
function Slow-Case { New-Case 5; [IO.File]::WriteAllBytes((Join-Path $saves 'slot'), (New-Object byte[] 6MB)) }
function New-Copies { @(Get-ChildItem $copies -Directory | Where-Object { $_.Name -notmatch '^2024' } | Sort-Object Name | ForEach-Object { ($_.Name -replace '^\d{8}-\d{6}-') + $(if ($_.Name -notmatch 'mixed$') { ' ' + [SlowSave]::Whole((Join-Path $_.FullName 'saves\slot')) }) }) -join ', ' }
Slow-Case; $w = New-Object SlowSave((Join-Path $saves 'slot'), 6MB, $null); Start-Sleep -Milliseconds 300
Play; Play; Play; $w.Stop()
Want 'a save written slowly and without an end, three times Play: no copy of it counts as good, and all five good ones stay' "$(New-Copies) + $((1..5 | ForEach-Object { Get-Copy $_ }) -join ' ')" '^play-mixed \+ copy 1 copy 2 copy 3 copy 4 copy 5$'
Slow-Case; [IO.File]::WriteAllBytes((Join-Path $saves 'slot'), (New-Object byte[] 3MB)); $w = New-Object SlowSave((Join-Path $saves 'slot'), 3MB, $copies); Start-Sleep -Milliseconds 300
Play; $w.Stop()
Want 'a save that is finished just after the copy has begun: a whole copy, and it counts as good' "$(New-Copies) $([IO.File]::ReadAllBytes((Join-Path (Get-ChildItem $copies -Directory | Sort-Object Name | Select-Object -Last 1).FullName 'saves\slot'))[0] -eq [IO.File]::ReadAllBytes((Join-Path $saves 'slot'))[0])" '^play whole True$'

# What the start screen says of the copy, read from the window itself: with a tick (U+E73E) only when one stands
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
function Start-Screen {
    Copy-Item $fake (Join-Path $t 'bin\off-record.exe') -Force
    [IO.File]::AppendAllText((Join-Path $t 'launcher.ini'), "nv_shader_heap = off`r`nlook = cinema`r`n")
    $env:FAKE_DUMP = Join-Path $Work 'dump.txt'; $env:FAKE_SECONDS = '6'
    $p = Start-Process -PassThru (Join-Path $t 'off-record-launcher.exe') -ArgumentList '--play-and-exit', '--update-url', 'http://127.0.0.1:9'
    $null = $p.Handle; $seen = ''
    $mine = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ProcessIdProperty, $p.Id)
    $texts = New-Object Windows.Automation.PropertyCondition([Windows.Automation.AutomationElement]::ControlTypeProperty, [Windows.Automation.ControlType]::Text)
    while (-not $p.HasExited -and $seen -notmatch 'Shaders ready') {
        foreach ($w in [Windows.Automation.AutomationElement]::RootElement.FindAll('Children', $mine)) {
            try { $x = @($w.FindAll('Descendants', $texts) | ForEach-Object { $_.Current.Name }) -join '|' } catch { continue }
            if ($x -match 'Settings saved') { $seen = $x }
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $p.WaitForExit(90000)) { Stop-Process -Id $p.Id -Force }
    $m = [regex]::Match($seen, 'Settings saved\|([^|]*)\|([^|]*)')
    "$(if ($m.Groups[1].Value -eq [string][char]0xE73E) { 'tick' } elseif ($m.Success) { 'no tick' } else { "nothing of saves in: $seen" }): $($m.Groups[2].Value)"
}
New-Case 2
Want 'the start screen: a copy that stands has a tick' (Start-Screen) '^tick: Saves copied$'
New-Case 2
$lock = [IO.File]::Open((Join-Path $saves 'slot'), 'Open', 'Read', 'None'); $s1 = Start-Screen; $lock.Dispose()
Want 'the start screen: no copy could be made, no tick, and it says why; the game started all the same' "$s1 | $(Test-Path (Join-Path $Work 'dump.txt')) $(@(Get-ChildItem $copies -Directory).Count)" '^no tick: Saves not backed up: .*another process.* \| True 2$'
Want 'and it is no half copy that stays behind' "[$(Left)]" '^\[\]$'

# ---- twice; no saves ----
New-Case 5
$a = Restore 4; $first = Get-Set $saves; $b = Restore 0
Want 'back to the oldest, then back to what was there before' "$first | $(Get-Set $saves) | $(Held 'copy 1') | $a | $b" "^copy 1 \| now \| copy 1 \| $Good \| Saves restored from \d+ \w+, \d\d:\d\d\. What was there before is (in the list already \(20240101-120000-play\)|the newest backup)\.$"
New-Case 5
$r = foreach ($k in 1..3) {
    $c = @(Get-ChildItem $copies -Directory | Sort-Object Name -Descending)
    $said = Restore ([Array]::IndexOf(@($c.Name), '20240101-120000-play'))
    "$(Get-Set $saves), $((1..5 | ForEach-Object { Get-Copy $_ }) -join ' '), $($said -replace '^Saves restored from \d+ \w+, \d\d:\d\d\. ', '')"
}
Want 'three times to the oldest: no copy is lost by it' ($r -join ' | ') '^copy 1, copy 1 copy 2 copy 3 copy 4 copy 5, What was there before is the newest backup\.( \| copy 1, copy 1 copy 2 copy 3 copy 4 copy 5, What was there before is in the list already \(20240101-120000-play\)\.){2}$'
New-Case 5
$a = Restore 4; $c = @(Get-ChildItem $copies -Directory | Sort-Object Name -Descending); $at = [Array]::IndexOf(@($c.Name), '20240101-120000-play'); Put-Set $saves 'later'; $b = Restore $at
Want 'twice to the oldest' "$(Get-Set $saves) | $(Get-Copy 1) | $(Newest) | $b" "^copy 1 \| copy 1 \| before-restore: later \| $Good$"
New-Case 5
[IO.Directory]::Delete($saves, $true)
$said = Restore 4
Want 'no saves there now' "$(Get-Set $saves) | $(Get-Copy 1) | $said" '^copy 1 \| copy 1 \| Saves restored from \d+ \w+, \d\d:\d\d\. There were no saves before\.$'

Say $(if ($fails) { "$fails of $cases FAILED" } else { "all $cases passed" })
exit $fails
