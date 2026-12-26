// Off Record launcher: starting the layer. off-record.exe, beside the launcher, is started directly: every LARP_*
// variable cleared, then the launcher's own (folders, options.ini, mods), the command line, the log files (the
// layer's output to logs\play.log, its error output to play.log.err, both shared read/write, merged after the run),
// the keep-runs rotation, the keyboard-and-mouse add-on's vehicle keys (kbm\after-start.ps1, when the package has
// it), Series S, the intro, and the pre-compile (`warm`).
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32.SafeHandles;

namespace LarpLauncher
{
    /// What a start needs; Error is the reason it cannot start, or null.
    sealed class StartPlan
    {
        public string Here, BinDir, Exe, Title, GameDir, Log, Error;
        public string InputMod;            // the plug-in mod that owns keyboard and mouse for this start, or null
        public bool Warm, SeriesS, Intro;
        public Dictionary<string, string> Opt;
        public SortedDictionary<string, string> Env;
        public string Arguments;           // after the exe: `run "<title>" --execute ... -- -skipToIIS`, or `warm`
        public readonly List<string> Said = new List<string>();   // what the start reports (launcher.log)
    }

    static class LarpStart
    {
        static readonly string[] Resolutions = { "default", "3840x2160", "2560x1440", "1920x1080", "1664x936", "1280x720" };

        /// MD5 of an old default kbm\bindings.ini: a root bindings.ini still byte for byte this one was never edited.
        const string OldDefaultBindingsMd5 = "de679a244cf7c53d41b1b3572cb734d1";

        static string Md5Of(string path)
        {
            try
            {
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                using (var md5 = System.Security.Cryptography.MD5.Create())
                    return BitConverter.ToString(md5.ComputeHash(fs)).Replace("-", "").ToLowerInvariant();
            }
            catch (IOException) { return null; }
            catch (UnauthorizedAccessException) { return null; }
        }

        static bool UneditedOldDefault(string path)
        {
            return File.Exists(path) && string.Equals(Md5Of(path), OldDefaultBindingsMd5, StringComparison.Ordinal);
        }

        static bool SameBytes(string a, string b)
        {
            string ha = Md5Of(a);
            return ha != null && string.Equals(ha, Md5Of(b), StringComparison.Ordinal);
        }

        /// Up to the start: game-dir.txt, options.ini, the environment, and the command line. bin: the package's
        /// bin\ folder (off-record.exe, dlss\, streamline\, D3D12\); its parent is the launcher's folder. env: the environment the launcher hands on (its own, PATH fresh, with
        /// MODS_SHADER_REPLACE / MODS_MNK_BINDINGS / MODS_PLUGINS / MODS_INPUT_MOD / MODS_NONE from the Mods page).
        public static StartPlan Plan(string bin, bool seriesS, bool intro, bool warm, IDictionary<string, string> env)
        {
            var p = new StartPlan { BinDir = bin, Here = Path.GetDirectoryName(bin), Warm = warm, SeriesS = seriesS, Intro = intro };
            p.Exe = Path.Combine(bin, MainWindow.ExeName);
            if (!warm)
            {
                string gameFile = Path.Combine(p.Here, "game-dir.txt");
                if (!File.Exists(gameFile)) { p.Error = "no game folder chosen yet: choose it on the launcher's Game page"; return p; }
                p.GameDir = (File.ReadLines(gameFile).FirstOrDefault() ?? "").Trim();
                p.Title = MainWindow.GameExePath(p.GameDir);
                if (p.Title == null) { p.Error = "no game in " + p.GameDir + " (its MicrosoftGame.config names no exe that is there): choose your game folder again"; return p; }
            }
            // options.ini: `key = value` lines, `;` or `#` starts a comment. A key left out keeps the value below.
            string ini = Path.Combine(p.Here, "options.ini");
            var opt = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase)
            {
                { "frame_rate", "60" }, { "stream_budget", "default" }, { "owned", "" }, { "resolution", "default" },
                { "keyboard_mouse", "on" }, { "vehicle_keys", "on" }, { "keyboard_icons", "on" },
                { "hdr", "off" }, { "hdr_paper_white", "default" },
            };
            if (File.Exists(ini))
                foreach (string line in File.ReadAllLines(ini))
                {
                    string t = Regex.Replace(line, "[;#].*$", "").Trim();
                    if (t.Length == 0) continue;
                    int eq = t.IndexOf('=');
                    string k = (eq < 0 ? t : t.Substring(0, eq)).Trim().ToLowerInvariant();
                    if (eq < 0 || !opt.ContainsKey(k)) { p.Error = ini + ": not an option: " + line; return p; }
                    opt[k] = t.Substring(eq + 1).Trim().ToLowerInvariant();
                }
            p.Opt = opt;
            if (!new[] { "30", "40", "60" }.Contains(opt["frame_rate"])) { p.Error = ini + ": frame_rate is 30, 40 or 60, not " + opt["frame_rate"]; return p; }
            if (!Resolutions.Contains(opt["resolution"])) { p.Error = ini + ": resolution is default, 3840x2160, 2560x1440, 1920x1080, 1664x936 or 1280x720, not " + opt["resolution"]; return p; }
            if (!Regex.IsMatch(opt["stream_budget"], "^(default|[1-9][0-9]{0,6})$")) { p.Error = ini + ": stream_budget is default or a number of MB (as 2000), not " + opt["stream_budget"]; return p; }
            if (opt["hdr"] != "off" && opt["hdr"] != "on") { p.Error = ini + ": hdr is off or on, not " + opt["hdr"]; return p; }
            if (opt["hdr_paper_white"] != "default")
            {
                int pw;
                if (!int.TryParse(opt["hdr_paper_white"], System.Globalization.NumberStyles.None, System.Globalization.CultureInfo.InvariantCulture, out pw) || pw < 80 || pw > 500)
                { p.Error = ini + ": hdr_paper_white is default or a number of nits from 80 to 500 (as 200), not " + opt["hdr_paper_white"]; return p; }
            }

            // Only these switches: none taken over from the process this is started from.
            var e = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var kv in env) if (!kv.Key.StartsWith("LARP_", StringComparison.OrdinalIgnoreCase)) e[kv.Key] = kv.Value;
            string mods;
            if (e.TryGetValue("MODS_SHADER_REPLACE", out mods) && mods.Length > 0 && Directory.Exists(mods)) e["LARP_SHADER_REPLACE"] = mods;
            e["LARP_CACHE_DIR"] = Path.Combine(p.Here, "cache");
            e["LARP_DATA_DIR"] = Path.Combine(p.Here, "data");
            e["LARP_FRAME_RATE"] = opt["frame_rate"];
            e["LARP_MEMORY_LINE"] = "1";   // the layer's memory by pool every 30 s in the log
            e["LARP_DLSS_PATH"] = Path.Combine(p.BinDir, "dlss");
            e["LARP_FSR_PATH"] = Path.Combine(p.BinDir, "fsr");
            e["LARP_STREAMLINE_DIR"] = Path.Combine(p.BinDir, "streamline");
            // DLSS frame generation through Streamline (NGX's frame generation lost 10-15 % in busy scenes). Only
            // with Streamline's files there, since without them that backend leaves frame generation off.
            if (File.Exists(Path.Combine(p.BinDir, "streamline", "sl.interposer.dll"))) e["LARP_FG_BACKEND"] = "streamline";
            string bindings = Path.Combine(p.Here, "bindings.ini");
            // A fresh package ships the keys only as kbm\bindings.ini, so with no bindings.ini of the player's
            // the game would start with no keyboard and mouse at all. The package's is copied, not pointed at, so
            // the player's own edits in the root file stay across newer copies.
            string shipped = Path.Combine(p.Here, "kbm", "bindings.ini");
            if (!File.Exists(bindings)) EnsureBindings(p.Here);
            else if (File.Exists(shipped) && UneditedOldDefault(bindings) && !SameBytes(bindings, shipped))
            {
                // A root file that is still byte for byte the old default was never edited by its player, so it
                // takes the package's newer keys (mouse-as-stick, drive-by and wheel keys) and keeps the old one
                // beside it as bindings.ini.old. An edited file is left alone.
                try
                {
                    File.Copy(bindings, bindings + ".old", true);
                    File.Copy(shipped, bindings, true);
                }
                catch (IOException) { } catch (UnauthorizedAccessException) { }
            }
            string profile;
            if (e.TryGetValue("MODS_MNK_BINDINGS", out profile) && profile.Length > 0 && File.Exists(profile)) bindings = profile;
            if (File.Exists(bindings)) e["LARP_MNK_BINDINGS"] = bindings;
            // Plug-in mods (Mods.cs): their DLLs, mapped into the game by the layer from the mods' folders (only those there).
            string plugins;
            if (e.TryGetValue("MODS_PLUGINS", out plugins) && plugins.Length > 0)
            {
                var there = plugins.Split(';').Where(f => f.Length > 0 && File.Exists(f)).ToList();
                if (there.Count > 0) e["LARP_TITLE_PLUGINS"] = string.Join(";", there);
            }
            // Play without mods: the layer loads none of the .asi and .dll files in its mods folders either.
            string without;
            if (!warm && e.TryGetValue("MODS_NONE", out without) && without == "1") e["LARP_NO_MODS"] = "1";
            // A plug-in that owns keyboard and mouse takes priority for this start, whatever options.ini says:
            // no bindings.ini or key profile, the layer's own keyboard-and-mouse hooks off (LARP_CONTROLS=native), the stock
            // Xbox prompts (it draws its own). options.ini is not changed. The pre-compile gets the same switches (its
            // pipelines are then the run's); a run only with the plug-in itself there to take over.
            string inputMod;
            if (e.TryGetValue("MODS_INPUT_MOD", out inputMod) && inputMod.Length > 0 && (warm || e.ContainsKey("LARP_TITLE_PLUGINS")))
            {
                p.InputMod = inputMod;
                e.Remove("LARP_MNK_BINDINGS");
                e["LARP_CONTROLS"] = "native";
                e["LARP_PROMPTS"] = "xbox";
            }
            if (opt["owned"].Length > 0) e["LARP_OWNED"] = opt["owned"];
            if (opt["resolution"] != "default") e["LARP_RESOLUTION"] = opt["resolution"];
            if (opt["hdr"] == "on") e["LARP_HDR"] = "1";   // HDR10 output; the layer falls back to SDR when Windows has the display in SDR
            if (opt["hdr_paper_white"] != "default") e["LARP_HDR_PAPER_WHITE"] = opt["hdr_paper_white"];
            p.Env = e;
            if (!warm) KbmBeforeStart(p);
            p.Log = Path.Combine(p.Here, "logs", "play.log");
            if (warm) { p.Arguments = "warm"; return p; }
            var a = new List<string> { "run", "\"" + p.Title + "\"", "--execute" };
            // Always said, so a console chosen in F10 never overrides the launcher's choice.
            a.Add("--console"); a.Add(seriesS ? "series-s" : "series-x");
            if (opt["stream_budget"] != "default") { a.Add("--stream-budget"); a.Add(opt["stream_budget"]); }
            a.Add("--");
            if (!intro) a.Add("-skipToIIS");
            // The arguments and a space after them.
            p.Arguments = string.Join(" ", a) + " ";
            return p;
        }

        /// The player's bindings.ini, made when there is none: from the kbm add-on's (kbm\bindings.ini) when the
        /// package has it, else the launcher's own default keys (assets\default-bindings.ini, built in). An
        /// existing file is never touched. Never throws: a folder that cannot be written keeps no file.
        public static void EnsureBindings(string here)
        {
            string bindings = Path.Combine(here, "bindings.ini");
            if (File.Exists(bindings)) return;
            try
            {
                string shipped = Path.Combine(here, "kbm", "bindings.ini");
                if (File.Exists(shipped)) { File.Copy(shipped, bindings); return; }
                using (var s = typeof(LarpStart).Assembly.GetManifestResourceStream("default-bindings.ini"))
                {
                    if (s == null) return;
                    using (var f = new FileStream(bindings, FileMode.CreateNew, FileAccess.Write)) s.CopyTo(f);
                }
            }
            catch (IOException) { } catch (UnauthorizedAccessException) { }
        }

        // ---- keyboard and mouse, and the add-on's vehicle keys (kbm\after-start.ps1); never stops a start ----

        static void KbmBeforeStart(StartPlan p)
        {
            var opt = p.Opt;
            // With a plug-in that owns keyboard and mouse, as with keyboard_mouse = off (options.ini stays as it is).
            bool kbmOn = opt["keyboard_mouse"] != "off" && p.InputMod == null;
            if (p.InputMod != null) p.Said.Add("keyboard and mouse: " + p.InputMod + " (mod); the layer's own and the kbm add-on are off for this start");
            else if (opt["keyboard_mouse"] == "off")
            {
                p.Env.Remove("LARP_MNK_BINDINGS");
                p.Said.Add("keyboard and mouse: off (options.ini)");
            }
            else p.Said.Add("keyboard and mouse: on");
        }

        /// kbm\after-start.ps1: vehicle-keys.ahk with the game's process id (it ends with the game).
        public static void KbmAfterStart(StartPlan p, int gamePid)
        {
            if (!File.Exists(Path.Combine(p.Here, "kbm", "after-start.ps1")) || !File.Exists(Path.Combine(p.Here, "kbm", "vehicle-keys.ahk"))) return;
            if (p.InputMod != null) { p.Said.Add("vehicle keys: off (" + p.InputMod + " owns keyboard and mouse)"); return; }
            if (p.Opt["keyboard_mouse"] == "off" || p.Opt["vehicle_keys"] == "off") { p.Said.Add("vehicle keys: off (options.ini)"); return; }
            string ahk = new[]
            {
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), @"Programs\AutoHotkey\v2\AutoHotkey64.exe"),
                Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), @"AutoHotkey\v2\AutoHotkey64.exe"),
            }.FirstOrDefault(File.Exists);
            if (ahk == null) { p.Said.Add("vehicle keys: skipped (AutoHotkey v2 not installed)"); return; }
            try
            {
                var psi = new ProcessStartInfo(ahk, "\"" + Path.Combine(p.Here, "kbm", "vehicle-keys.ahk") + "\" " + gamePid.ToString(CultureInfo.InvariantCulture)) { UseShellExecute = true, WorkingDirectory = p.Here };
                using (Process.Start(psi)) { }
                p.Said.Add("vehicle keys: on");
            }
            catch (Exception ex) { p.Said.Add("vehicle keys: skipped (" + ex.Message + ")"); }
        }

        static string FindOnPath(string name, IDictionary<string, string> env)
        {
            string path, pathext;
            env.TryGetValue("PATH", out path);
            if (!env.TryGetValue("PATHEXT", out pathext) || string.IsNullOrEmpty(pathext)) pathext = ".COM;.EXE;.BAT;.CMD";
            foreach (string d in (path ?? "").Split(';'))
            {
                if (d.Trim().Length == 0) continue;
                foreach (string ext in pathext.Split(';'))
                {
                    if (!string.Equals(ext, ".exe", StringComparison.OrdinalIgnoreCase) && !string.Equals(ext, ".com", StringComparison.OrdinalIgnoreCase)) continue;
                    try { string f = Path.Combine(d.Trim(), name + ext); if (File.Exists(f)) return f; } catch { }
                }
            }
            return null;
        }

        /// A helper (py) with no window, its output read; the start's environment, as launch.ps1's children had.
        static string RunHidden(string exe, string args, StartPlan p, out int code)
        {
            var psi = new ProcessStartInfo(exe, args) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, WorkingDirectory = p.Here };
            psi.EnvironmentVariables.Clear();
            foreach (var kv in p.Env) psi.EnvironmentVariables[kv.Key] = kv.Value;
            using (var pr = Process.Start(psi))
            {
                var err = pr.StandardError.ReadToEndAsync();
                string o = pr.StandardOutput.ReadToEnd();
                pr.WaitForExit();
                err.Wait();
                code = pr.ExitCode;
                return o;
            }
        }

        /// NVIDIA's shader heap for off-record.exe (`off-record nv-profile`): the driver's default 512 MiB runs out in
        /// big scene changes and the card is removed outside the layer's own lists (0x887A0005, caught with
        /// gpu_crash_data). Below 1024 MiB, Windows asks once (administrator) to set 2048 MiB; declined, it is not asked
        /// again (launcher.ini nv_shader_heap = declined; = ask asks again, = off never checks). Every outcome is one
        /// "NVIDIA shader heap:" line in the start's output (launcher.log). owner: the launcher's window, so the prompt
        /// comes up in front of it rather than as a taskbar button.
        public static void NvShaderHeap(StartPlan p, string prefsPath, IntPtr owner, bool mayAsk)
        {
            string mode = "";
            try { mode = (IniFile.Load(prefsPath).Get("nv_shader_heap") ?? "").Trim().ToLowerInvariant(); } catch { }
            if (mode == "off") { p.Said.Add("NVIDIA shader heap: not checked (launcher.ini nv_shader_heap = off)"); return; }
            string why;
            int heap = NvHeapMb(p, out why);
            if (heap == 0) { p.Said.Add("NVIDIA shader heap: not checked (" + why + ")"); return; }
            if (heap >= 1024) { p.Said.Add("NVIDIA shader heap: " + heap + " MiB, nothing to change"); return; }
            if (mode == "declined") { p.Said.Add("NVIDIA shader heap: the driver's 512 MiB (setting it was declined; nv_shader_heap = ask in launcher.ini asks again)"); return; }
            // The administrator prompt waits for an answer however long it takes (Process.Start does not return
            // until then), so a run with nobody at the PC (the benchmark's unattended mode) never asks.
            if (!mayAsk) { p.Said.Add("NVIDIA shader heap: the driver's 512 MiB (not asked: an unattended run never asks for administrator permission)"); return; }
            p.Said.Add("NVIDIA shader heap: the driver's 512 MiB; asking Windows for administrator permission to set 2048 MiB");
            try
            {
                var psi = new ProcessStartInfo(p.Exe, "nv-profile --mb 2048") { UseShellExecute = true, Verb = "runas", WindowStyle = ProcessWindowStyle.Hidden, WorkingDirectory = p.Here, ErrorDialog = true, ErrorDialogParentHandle = owner };
                using (var pr = Process.Start(psi))
                {
                    if (pr == null) { p.Said.Add("NVIDIA shader heap: Windows started nothing for the setting"); return; }
                    if (!pr.WaitForExit(120000)) { p.Said.Add("NVIDIA shader heap: setting it did not finish in two minutes"); return; }
                    if (pr.ExitCode != 0) p.Said.Add("NVIDIA shader heap: nv-profile --mb 2048 ended with exit code " + pr.ExitCode);
                }
            }
            catch (System.ComponentModel.Win32Exception e)
            {
                if (e.NativeErrorCode == 1223)
                {
                    try { var ini = IniFile.Load(prefsPath); ini.Set("nv_shader_heap", "declined"); ini.Save(); } catch { }
                    p.Said.Add("NVIDIA shader heap: left at the driver's 512 MiB (the administrator prompt was answered No; not asked again)");
                }
                else p.Said.Add("NVIDIA shader heap: could not be set (" + e.Message + ")");
                return;
            }
            int now = NvHeapMb(p, out why);
            p.Said.Add(now >= 1024 ? "NVIDIA shader heap: set to " + now + " MiB (was the driver's 512 MiB)"
                : now == 0 ? "NVIDIA shader heap: set, but reading it back failed (" + why + ")"
                : "NVIDIA shader heap: still the driver's 512 MiB after setting it");
        }

        /// nv-profile's answer for the layer's exe: the heap in MiB, 512 when it is the driver's default, 0 when it gave
        /// no answer (no NVIDIA driver, or the exe failed: why says which, from its own output).
        internal static int NvHeapMb(StartPlan p, out string why)
        {
            why = "";
            try
            {
                var psi = new ProcessStartInfo(p.Exe, "nv-profile") { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true, WorkingDirectory = p.Here };
                string o, e;
                int code;
                using (var pr = Process.Start(psi))
                {
                    var err = pr.StandardError.ReadToEndAsync();
                    o = pr.StandardOutput.ReadToEnd();
                    if (!pr.WaitForExit(30000)) { try { pr.Kill(); } catch { } why = "nv-profile did not answer in 30 s"; return 0; }
                    err.Wait();
                    e = err.Result;
                    code = pr.ExitCode;
                }
                string label = Path.GetFileName(p.Exe) + ":";
                var m = Regex.Match(o, Regex.Escape(label) + @".*?shader heap (\d+) MiB", RegexOptions.IgnoreCase);
                if (m.Success) return int.Parse(m.Groups[1].Value);
                if (o.IndexOf(label, StringComparison.OrdinalIgnoreCase) >= 0 && o.IndexOf("512 MiB", StringComparison.Ordinal) >= 0) return 512;
                string said = ((e ?? "") + " " + (o ?? "")).Trim();
                foreach (string line in said.Split('\n')) { string t = line.Trim(); if (t.Length > 0 && !t.StartsWith("D3D12 runtime", StringComparison.Ordinal)) { said = t; break; } }
                if (said.Length > 160) said = said.Substring(0, 160) + "...";
                why = "nv-profile exit code " + code + (said.Length > 0 ? ": " + said : "");
                return 0;
            }
            catch (Exception ex) { why = "nv-profile could not run: " + ex.Message; return 0; }
        }

        // ---- the run's logs ----

        /// launch.ps1's keep-runs block: the last run's play.log (with play.log.err's lines if they were not added to
        /// it) goes to logs\runs\play-<its end time>.log; the newest four there stay. Never stops the start.
        public static void KeepRuns(StartPlan p)
        {
            string logs = Path.GetDirectoryName(p.Log), log = p.Log, err = log + ".err";
            try
            {
                if (!File.Exists(log)) return;
                string runs = Path.Combine(logs, "runs");
                Directory.CreateDirectory(runs);
                DateTime end = File.GetLastWriteTime(log);
                bool errLeft = File.Exists(err) && File.GetLastWriteTime(err) > end && new FileInfo(err).Length > 0;
                if (errLeft) end = File.GetLastWriteTime(err);
                string kept = Path.Combine(runs, "play-" + end.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + ".log");
                for (int n = 1; File.Exists(kept); n++) kept = Path.Combine(runs, "play-" + end.AddSeconds(n).ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + ".log");
                try { File.Move(log, kept); } catch { File.Copy(log, kept); }
                if (errLeft)
                    using (var i = new FileStream(err, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                    using (var o = new FileStream(kept, FileMode.Append, FileAccess.Write, FileShare.Read))
                        i.CopyTo(o);
                File.SetLastWriteTime(kept, end);
                foreach (var f in new DirectoryInfo(runs).GetFiles().Where(f => Regex.IsMatch(f.Name, @"^play-\d{8}-\d{6}\.log$")).OrderByDescending(f => f.Name, StringComparer.Ordinal).Skip(4))
                    try { f.Delete(); } catch { }
            }
            catch (Exception ex) { p.Said.Add("log: the last run's log was not kept in logs\\runs: " + ex.Message); }
        }

        /// After the run: larp's error output (the run's log lines) goes after play.log's start, both opened sharing
        /// read and write (a process that still holds play.log must not stop it); retried for 15 s, byte for byte.
        public static void MergeErr(StartPlan p)
        {
            string log = p.Log, err = log + ".err";
            bool merged = false;
            for (int t = 0; t < 30 && !merged; t++)
            {
                try
                {
                    using (var i = new FileStream(err, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                    using (var o = new FileStream(log, FileMode.Append, FileAccess.Write, FileShare.ReadWrite | FileShare.Delete))
                        i.CopyTo(o);
                    merged = true;
                }
                catch { System.Threading.Thread.Sleep(500); }
            }
            bool gone = false;
            if (merged)
            {
                for (int t = 0; t < 10 && !gone; t++)
                {
                    try { File.Delete(err); gone = true; } catch { System.Threading.Thread.Sleep(500); }
                }
                if (!gone) p.Said.Add("log: play.log.err kept (its lines are in play.log too): still open elsewhere");
            }
            else p.Said.Add("log: could not add play.log.err to play.log; the run's lines are in play.log.err");
        }

        // ---- starting larp.exe with its output in the log files ----

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct STARTUPINFO
        {
            public int cb;
            public string lpReserved, lpDesktop, lpTitle;
            public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
            public short wShowWindow, cbReserved2;
            public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
        }

        [StructLayout(LayoutKind.Sequential)]
        struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }

        [StructLayout(LayoutKind.Sequential)]
        struct SECURITY_ATTRIBUTES { public int nLength; public IntPtr lpSecurityDescriptor; public bool bInheritHandle; }

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        static extern bool CreateProcess(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, int flags, IntPtr env, string dir, ref STARTUPINFO si, out PROCESS_INFORMATION pi);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        static extern SafeFileHandle CreateFile(string name, uint access, uint share, ref SECURITY_ATTRIBUTES sa, uint disposition, uint flags, IntPtr template);

        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool CloseHandle(IntPtr h);

        [DllImport("kernel32.dll", SetLastError = true)]
        static extern uint WaitForSingleObject(IntPtr h, uint ms);

        [DllImport("kernel32.dll", SetLastError = true)]
        static extern bool GetExitCodeProcess(IntPtr h, out int code);

        const uint GENERIC_WRITE = 0x40000000, GENERIC_READ = 0x80000000, SHARE_ALL = 7, CREATE_ALWAYS = 2, OPEN_EXISTING = 3;
        const int CREATE_UNICODE_ENVIRONMENT = 0x400, CREATE_NO_WINDOW = 0x08000000, STARTF_USESTDHANDLES = 0x100;

        /// The started run: its id, and its handle kept until it is waited for (so its exit code is never lost).
        public sealed class Run : IDisposable
        {
            IntPtr process;
            public int Id { get; private set; }
            internal Run(IntPtr h, int id) { process = h; Id = id; }
            public int WaitForExit()
            {
                WaitForSingleObject(process, 0xFFFFFFFF);
                int code;
                return GetExitCodeProcess(process, out code) ? code : -1;
            }
            public void Dispose() { if (process != IntPtr.Zero) { CloseHandle(process); process = IntPtr.Zero; } }
        }

        static SafeFileHandle Inheritable(string path, bool write)
        {
            var sa = new SECURITY_ATTRIBUTES { nLength = Marshal.SizeOf(typeof(SECURITY_ATTRIBUTES)), bInheritHandle = true };
            var h = CreateFile(path, write ? GENERIC_WRITE : GENERIC_READ, SHARE_ALL, ref sa, write ? CREATE_ALWAYS : OPEN_EXISTING, 0x80, IntPtr.Zero);
            if (h.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error(), "cannot open " + path);
            return h;
        }

        /// Starts the run: larp.exe with play.log as its output and play.log.err as its error output (each opened
        /// for everyone to read and write, as Start-Process -RedirectStandardOutput/-Error did), no window of its own
        /// for the console, in the package's folder.
        public static Run StartRun(StartPlan p)
        {
            foreach (string d in new[] { p.Env["LARP_CACHE_DIR"], p.Env["LARP_DATA_DIR"], Path.GetDirectoryName(p.Log) }) Directory.CreateDirectory(d);
            using (var nul = Inheritable("NUL", false))
            using (var outH = Inheritable(p.Log, true))
            using (var errH = Inheritable(p.Log + ".err", true))
            {
                var si = new STARTUPINFO { cb = Marshal.SizeOf(typeof(STARTUPINFO)), dwFlags = STARTF_USESTDHANDLES, hStdInput = nul.DangerousGetHandle(), hStdOutput = outH.DangerousGetHandle(), hStdError = errH.DangerousGetHandle() };
                return Create(p, si, true);
            }
        }

        static Run Create(StartPlan p, STARTUPINFO si, bool inherit)
        {
            var cmd = new StringBuilder("\"" + p.Exe + "\" " + p.Arguments);
            var block = new StringBuilder();
            foreach (var kv in p.Env) block.Append(kv.Key).Append('=').Append(kv.Value).Append('\0');
            block.Append('\0');
            IntPtr env = Marshal.StringToHGlobalUni(block.ToString());
            PROCESS_INFORMATION pi;
            try
            {
                if (!CreateProcess(p.Exe, cmd, IntPtr.Zero, IntPtr.Zero, inherit, CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW, env, p.Here, ref si, out pi))
                    throw new Win32Exception(Marshal.GetLastWin32Error(), "cannot start " + p.Exe);
            }
            finally { Marshal.FreeHGlobal(env); }
            CloseHandle(pi.hThread);
            return new Run(pi.hProcess, pi.dwProcessId);
        }

        /// The pre-compile: `larp warm` with its output read (progress lines) and its error output for logs\warm.log.
        public static ProcessStartInfo WarmStartInfo(StartPlan p)
        {
            foreach (string d in new[] { p.Env["LARP_CACHE_DIR"], p.Env["LARP_DATA_DIR"], Path.GetDirectoryName(p.Log) }) Directory.CreateDirectory(d);
            var psi = new ProcessStartInfo(p.Exe, p.Arguments)
            {
                UseShellExecute = false, CreateNoWindow = true, WorkingDirectory = p.Here,
                RedirectStandardOutput = true, RedirectStandardError = true,
                StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8,
            };
            psi.EnvironmentVariables.Clear();
            foreach (var kv in p.Env) psi.EnvironmentVariables[kv.Key] = kv.Value;
            return psi;
        }

        /// The environment the launcher hands to a start: its own (as a ProcessStartInfo would copy it).
        public static Dictionary<string, string> OwnEnvironment()
        {
            var d = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (System.Collections.DictionaryEntry kv in Environment.GetEnvironmentVariables()) d[(string)kv.Key] = (string)kv.Value;
            return d;
        }
    }
}
