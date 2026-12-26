// Off Record launcher: the runs. The last runs' logs (launch.ps1 moves the previous play.log into logs\runs\ at each
// start and keeps four there, so five runs in all), the notice when the game crashed or looks hung, the last
// session's summary read from the newest log once the game has closed, and the checks before Play, which only warn.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;

namespace LarpLauncher
{
    /// One run's log: logs\play.log (the newest) or logs\runs\play-<end time>.log.
    sealed class RunLog
    {
        public string Path, Name;
        public DateTime When;
        public long Size;
        public bool Latest;

        public string Label
        {
            get
            {
                return (Latest ? "Latest run" : "Run") + "  ·  ended " + When.ToString("d MMM, HH:mm", CultureInfo.InvariantCulture) + "  ·  " + MainWindow.Size(Size);
            }
        }
    }

    /// What the newest log says about the session (`MainWindow.ReadSummary`).
    sealed class SessionSummary
    {
        public string LogPath;
        public DateTime Start, End;
        public bool HasTimes;
        public double AvgFps, AvgFrameMs, AvgPrepMs, Low1Fps, LongestMs;
        public int FpsSeconds, Hitches, Windows, Stalls, TargetFps, PeakCardMb, BudgetMb;
        public string Upscaler, UpscalerMode, TextureDetail;
        public bool Crashed, Hung;
        public string Ending;
        public readonly List<string> Hints = new List<string>();
        // The health card (Home): the process heap every 30 s (larp_gpu::hostmem "the process heap: our heap blocks
        // N MB"), its slope in MB a minute (from the 5th minute on, when 3 or more readings are there); the
        // view-shape leak watch ("shape census") and the host sampler heap's warnings; the pipelines made before the
        // menu, and "from the cache N, compiled M" when larp logs it; the title's own end line ("title: ending (").
        public int HeapSamples, CensusLines, SamplerWarns;
        public double HeapFirstMb, HeapLastMb, HeapMinutes, HeapSlope;
        public long PipelinesMade, PipelinesListed, FromCache = -1, Compiled = -1;
        public bool EndLine, DeviceLost, FaultLine;
        // HDR10 (larp's hdr.rs / queue.rs lines): on, Windows had the display in SDR, the display could not be asked,
        // the swap chain refused HDR10, the HDR10 plane presented as the base.
        public bool HdrOn, HdrNoWindows, HdrAskFailed, HdrNotTaken, HdrBasePlane;
    }

    sealed partial class MainWindow
    {
        string RunsDir { get { return Path.Combine(root, "logs", "runs"); } }
        static readonly Regex RunName = new Regex(@"^play-(\d{8}-\d{6})\.log$", RegexOptions.Compiled);

        /// The kept runs, newest first: play.log, then logs\runs\ (launch.ps1 keeps four there).
        List<RunLog> RunLogs()
        {
            var runs = new List<RunLog>();
            try
            {
                if (File.Exists(LogPath))
                {
                    var fi = new FileInfo(LogPath);
                    runs.Add(new RunLog { Path = LogPath, Name = "logs/play.log", When = fi.LastWriteTime, Size = fi.Length, Latest = true });
                }
                if (Directory.Exists(RunsDir))
                    foreach (var fi in new DirectoryInfo(RunsDir).GetFiles("play-*.log").Where(f => RunName.IsMatch(f.Name)).OrderByDescending(f => f.Name))
                        runs.Add(new RunLog { Path = fi.FullName, Name = "logs/" + fi.Name, When = fi.LastWriteTime, Size = fi.Length });
            }
            catch { }
            return runs;
        }

        // =====================================================================================
        //  Crash and hang
        // =====================================================================================

        [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
        [DllImport("user32.dll")] static extern bool IsHungAppWindow(IntPtr hwnd);
        [DllImport("user32.dll")] static extern bool FlashWindow(IntPtr hwnd, bool invert);

        /// The game writes its log lines every second while it makes frames (and the memory line every 30 s); two
        /// minutes with no new byte, while larp.exe still runs and its window is in front or marked not responding,
        /// is past anything a normal run does: the longest waits seen are pipelines made in the driver (~25 s each)
        /// and the title's own watchdog ends a stuck title after ~30 s. The launcher only says so; it never ends
        /// the game.
        static readonly TimeSpan HangAfter = TimeSpan.FromMinutes(2);
        DispatcherTimer runWatch;
        DateTime launchStarted, lastLogGrowth;
        long lastLogSize = -1;
        bool hangNoticed;

        void StartRunWatch()
        {
            launchStarted = DateTime.Now;
            lastLogGrowth = DateTime.Now;
            lastLogSize = -1;
            hangNoticed = false;
            if (runWatch == null)
            {
                runWatch = new DispatcherTimer { Interval = TimeSpan.FromSeconds(5) };
                runWatch.Tick += delegate { WatchRun(); };
            }
            runWatch.Start();
        }

        void StopRunWatch() { if (runWatch != null) runWatch.Stop(); }

        void WatchRun()
        {
            if (!launching) { StopRunWatch(); return; }
            long size = 0;
            try
            {
                if (File.Exists(LogPath)) size += new FileInfo(LogPath).Length;
                if (File.Exists(LogPath + ".err")) size += new FileInfo(LogPath + ".err").Length;
            }
            catch { return; }
            if (size != lastLogSize) { lastLogSize = size; lastLogGrowth = DateTime.Now; return; }
            if (hangNoticed || DateTime.Now - lastLogGrowth < HangAfter) return;
            Process game = null;
            try
            {
                game = Process.GetProcessesByName("off-record").Concat(Process.GetProcessesByName("larp")).FirstOrDefault();
                if (game == null) return;
                IntPtr win = game.MainWindowHandle;
                uint fgPid;
                GetWindowThreadProcessId(GetForegroundWindow(), out fgPid);
                bool inFront = fgPid == (uint)game.Id;
                bool hung = win != IntPtr.Zero && IsHungAppWindow(win);
                if (!inFront && !hung) return;
            }
            catch { return; }
            finally { if (game != null) game.Dispose(); }
            hangNoticed = true;
            runningText.Text = "The game has made no progress for " + (int)(DateTime.Now - lastLogGrowth).TotalMinutes + " minutes and looks hung. If it is stuck, close it (Alt+F4, or end off-record.exe in Task Manager); Zip logs then packs its log for a bug report.";
            SetStatus("The game looks hung: no new log lines for 2 minutes.", "bad");
            if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
            try { FlashWindow(new System.Windows.Interop.WindowInteropHelper(this).Handle, true); } catch { }
        }

        static string ExitCodeText(int code)
        {
            return code < 0 || code > 0xFFFF ? "0x" + ((uint)code).ToString("X8", CultureInfo.InvariantCulture) : code.ToString(CultureInfo.InvariantCulture);
        }

        /// The layer's exit code when the game was closed properly and a mod did not end within 30 seconds, so the layer ended it.
        const int ModsHeldTheEnd = 70;

        /// After the launch ended: did the game itself run (its log was written in this launch), and did it crash?
        /// Returns the note for Zip logs, or null when the run ended normally.
        string CrashNote(int code)
        {
            try
            {
                if (!File.Exists(LogPath) || File.GetLastWriteTime(LogPath) < launchStarted.AddSeconds(-2)) return null;
            }
            catch { return null; }
            bool crashLog = false;
            try
            {
                string cl = Path.Combine(root, "data", TitleId(), "crashes.log");
                crashLog = File.Exists(cl) && File.GetLastWriteTime(cl) >= launchStarted;
            }
            catch { }
            if ((code == 0 || code == ModsHeldTheEnd) && !crashLog && !hangNoticed) return null;
            string when = DateTime.Now.ToString("HH:mm", CultureInfo.InvariantCulture);
            if (hangNoticed) return "The game stopped responding (no new log lines for 2 minutes) and ended at " + when + " with code " + ExitCodeText(code) + ".";
            if (crashLog) return "The game crashed at " + when + " (the layer wrote a crash report; exit code " + ExitCodeText(code) + ").";
            return "The game ended at " + when + " with exit code " + ExitCodeText(code) + " (a normal close gives 0).";
        }

        // =====================================================================================
        //  Last session
        // =====================================================================================

        static readonly Regex Ansi = new Regex("\x1b\\[[0-9;]*m", RegexOptions.Compiled);
        static readonly Regex StampRx = new Regex(@"^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.\d+)?Z", RegexOptions.Compiled);
        static readonly Regex FpsRx = new Regex(@"larp_gpu::host: (\d+(?:\.\d+)?) fps, (\d+(?:\.\d+)?) ms/frame \((\d+(?:\.\d+)?) ms preparing", RegexOptions.Compiled);
        static readonly Regex WinRx = new Regex(@"times between presents over (\d+) frames: shortest [\d.]+ ms, median ([\d.]+), 95th percentile ([\d.]+), 99th ([\d.]+), longest ([\d.]+)", RegexOptions.Compiled);
        static readonly Regex MemRx = new Regex(@"the card's own memory in use (\d+) of a budget of (\d+)", RegexOptions.Compiled);
        static readonly Regex HeapRx = new Regex(@"the process heap: our heap blocks (\d+) MB", RegexOptions.Compiled);
        static readonly Regex MadeRx = new Regex(@"every queued one is made.*\bmade=(\d+)", RegexOptions.Compiled);
        static readonly Regex ListedRx = new Regex(@"are queued\s+listed=(\d+)", RegexOptions.Compiled);
        static readonly Regex FromCacheRx = new Regex(@"from the cache (\d+), compiled (\d+)", RegexOptions.Compiled);

        static double Num(string s) { return double.Parse(s, CultureInfo.InvariantCulture); }

        static string SettingIn(string line, string key)
        {
            var m = Regex.Match(line, @"(?:^|[ ,:])" + Regex.Escape(key) + @"=([a-z0-9 ./]+?)(?:,|;| \(|$)");
            return m.Success ? m.Groups[1].Value.Trim() : null;
        }

        /// Reads one run's log (after the game has closed). exitCode: the launch's, when known.
        static SessionSummary ReadSummary(string path, int? exitCode, bool hung)
        {
            var s = new SessionSummary { LogPath = path, Hung = hung };
            double fpsSum = 0, msSum = 0, prepSum = 0, p99Sum = 0;
            long frames = 0;
            bool crashLine = false;
            var heap = new List<KeyValuePair<DateTime, double>>();
            DateTime lineTime = DateTime.MinValue;
            using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
            using (var r = new StreamReader(fs, Encoding.UTF8, true, 1 << 16))
            {
                string raw;
                while ((raw = r.ReadLine()) != null)
                {
                    string line = raw.IndexOf('\x1b') >= 0 ? Ansi.Replace(raw, "") : raw;
                    var st = StampRx.Match(line);
                    if (st.Success)
                    {
                        DateTime t;
                        if (DateTime.TryParseExact(st.Groups[1].Value, "yyyy-MM-ddTHH:mm:ss", CultureInfo.InvariantCulture, DateTimeStyles.AssumeUniversal | DateTimeStyles.AdjustToUniversal, out t))
                        {
                            t = t.ToLocalTime();
                            if (!s.HasTimes) { s.Start = t; s.HasTimes = true; }
                            s.End = t;
                            lineTime = t;
                        }
                    }
                    // The health card's lines.
                    if (line.IndexOf("the process heap:", StringComparison.Ordinal) >= 0)
                    {
                        var m = HeapRx.Match(line);
                        if (m.Success && lineTime != DateTime.MinValue) heap.Add(new KeyValuePair<DateTime, double>(lineTime, Num(m.Groups[1].Value)));
                        continue;
                    }
                    if (line.IndexOf("shape census", StringComparison.Ordinal) >= 0) { s.CensusLines++; continue; }
                    if (line.IndexOf("host sampler heap:", StringComparison.Ordinal) >= 0) { if (line.Contains(" WARN ")) s.SamplerWarns++; continue; }
                    if (line.IndexOf("HDR", StringComparison.Ordinal) >= 0)
                    {
                        if (line.IndexOf("HDR: on (HDR10)", StringComparison.Ordinal) >= 0) { s.HdrOn = true; continue; }
                        if (line.IndexOf("HDR: Windows does not have this display in HDR", StringComparison.Ordinal) >= 0) { s.HdrNoWindows = true; continue; }
                        if (line.IndexOf("HDR: the display could not be asked", StringComparison.Ordinal) >= 0) { s.HdrAskFailed = true; continue; }
                        if (line.IndexOf("swap chain: HDR10 not taken", StringComparison.Ordinal) >= 0) { s.HdrNotTaken = true; continue; }
                        if (line.IndexOf("present: the plane in the HDR10 colour space is the base", StringComparison.Ordinal) >= 0) { s.HdrBasePlane = true; continue; }
                    }
                    if (line.IndexOf("pipelines: ", StringComparison.Ordinal) >= 0)
                    {
                        var m = MadeRx.Match(line);
                        if (m.Success) s.PipelinesMade = long.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture);
                        m = ListedRx.Match(line);
                        if (m.Success) s.PipelinesListed = long.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture);
                    }
                    if (line.IndexOf("from the cache ", StringComparison.Ordinal) >= 0)
                    {
                        var m = FromCacheRx.Match(line);
                        if (m.Success) { s.FromCache = long.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture); s.Compiled = long.Parse(m.Groups[2].Value, CultureInfo.InvariantCulture); }
                    }
                    if (line.IndexOf("title: ending (", StringComparison.Ordinal) >= 0) s.EndLine = true;
                    if (line.IndexOf("device removed", StringComparison.Ordinal) >= 0 || line.IndexOf("DEVICE_HUNG", StringComparison.Ordinal) >= 0 || line.IndexOf("DEVICE_REMOVED", StringComparison.Ordinal) >= 0) s.DeviceLost = true;
                    if (line.IndexOf(" ERROR ", StringComparison.Ordinal) >= 0 && line.IndexOf("fault", StringComparison.OrdinalIgnoreCase) >= 0) s.FaultLine = true;
                    if (line.IndexOf("larp_gpu::host", StringComparison.Ordinal) >= 0)
                    {
                        var m = FpsRx.Match(line);
                        if (m.Success)
                        {
                            double fps = Num(m.Groups[1].Value);
                            if (fps >= 1)
                            {
                                fpsSum += fps; msSum += Num(m.Groups[2].Value); prepSum += Num(m.Groups[3].Value);
                                s.FpsSeconds++;
                            }
                            continue;
                        }
                        m = WinRx.Match(line);
                        if (m.Success)
                        {
                            long n = long.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture);
                            double p99 = Num(m.Groups[4].Value), longest = Num(m.Groups[5].Value);
                            frames += n; p99Sum += p99 * n;
                            s.Windows++;
                            if (longest >= 100) s.Hitches++;
                            if (longest > s.LongestMs) s.LongestMs = longest;
                            continue;
                        }
                    }
                    if (line.IndexOf("the card's own memory", StringComparison.Ordinal) >= 0)
                    {
                        var m = MemRx.Match(line);
                        if (m.Success)
                        {
                            int use = int.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture);
                            if (use > s.PeakCardMb) { s.PeakCardMb = use; s.BudgetMb = int.Parse(m.Groups[2].Value, CultureInfo.InvariantCulture); }
                        }
                        continue;
                    }
                    if (line.StartsWith("settings ", StringComparison.Ordinal) && line.Contains("options set"))
                    {
                        s.Upscaler = SettingIn(line, "upscaler") ?? s.Upscaler;
                        s.UpscalerMode = SettingIn(line, "upscaler_mode") ?? s.UpscalerMode;
                        s.TextureDetail = SettingIn(line, "texture_detail") ?? s.TextureDetail;
                        int fr;
                        string f = SettingIn(line, "frame_rate");
                        if (f != null && int.TryParse(f, out fr)) s.TargetFps = fr;
                        continue;
                    }
                    if (line.Contains("no frame begun for")) { s.Stalls++; continue; }
                    if (line.Contains("unhandled exception") || line.Contains("panicked at")) crashLine = true;
                }
            }
            if (s.FpsSeconds > 0) { s.AvgFps = fpsSum / s.FpsSeconds; s.AvgFrameMs = msSum / s.FpsSeconds; s.AvgPrepMs = prepSum / s.FpsSeconds; }
            if (frames > 0 && p99Sum > 0) s.Low1Fps = 1000.0 / (p99Sum / frames);
            if (heap.Count >= 2)
            {
                s.HeapSamples = heap.Count;
                s.HeapFirstMb = heap[0].Value;
                s.HeapLastMb = heap[heap.Count - 1].Value;
                s.HeapMinutes = (heap[heap.Count - 1].Key - heap[0].Key).TotalMinutes;
                // The slope from the 5th minute on (loading grows the heap on its own), least squares.
                var use = heap.Where(h => (h.Key - heap[0].Key).TotalMinutes >= 5).ToList();
                if (use.Count < 3) use = heap;
                double t0 = 0, n = use.Count, sx = 0, sy = 0, sxx = 0, sxy = 0;
                foreach (var h in use)
                {
                    double x = (h.Key - use[0].Key).TotalMinutes + t0, y = h.Value;
                    sx += x; sy += y; sxx += x * x; sxy += x * y;
                }
                double den = n * sxx - sx * sx;
                s.HeapSlope = den > 1e-9 ? (n * sxy - sx * sy) / den : 0;
            }
            s.Crashed = hung || crashLine || s.DeviceLost || s.FaultLine || (exitCode.HasValue && exitCode.Value != 0);
            s.Ending = hung ? "Stopped responding" + (exitCode.HasValue ? " (exit code " + ExitCodeText(exitCode.Value) + ")" : "")
                : crashLine ? "Crashed (the layer reported an exception)"
                : s.DeviceLost ? "Crashed (the card's device was lost)"
                : s.FaultLine ? "Crashed (the layer reported a fault)"
                : exitCode.HasValue && exitCode.Value != 0 ? "Crashed (exit code " + ExitCodeText(exitCode.Value) + ")"
                : exitCode.HasValue ? "Closed normally" : "Ended (exit code not known)";
            Hint(s);
            return s;
        }

        static string NextMode(string mode)
        {
            switch ((mode ?? "").ToLowerInvariant())
            {
                case "quality": case "default": return "DLSS or FSR Balanced (the Balanced preset)";
                case "balanced": return "Performance mode (the Performance preset)";
                case "performance": return "Ultra performance mode, or a lower resolution";
                default: return "a lower resolution";
            }
        }

        static void Hint(SessionSummary s)
        {
            var ci = CultureInfo.InvariantCulture;
            if (s.PeakCardMb > 0 && s.BudgetMb > 0 && s.PeakCardMb >= 0.97 * s.BudgetMb)
                s.Hints.Add(string.Format(ci, "The card's memory was full ({0:N1} of {1:N1} GB): set Texture detail to 1 level down, or use the Balanced or Performance preset. Programs beside the game (a stream, a browser) take from the same memory.", s.PeakCardMb / 1024.0, s.BudgetMb / 1024.0));
            if (s.TargetFps > 0 && s.FpsSeconds >= 30 && s.AvgFps < 0.9 * s.TargetFps)
            {
                bool upscaling = s.Upscaler == "dlss" || s.Upscaler == "fsr";
                if (s.AvgPrepMs < 0.5 * s.AvgFrameMs)
                    s.Hints.Add(string.Format(ci, "The card looks like the limit: frames took {0:0.0} ms on average against the {1:0.0} ms of {2} fps, while the game's own work took {3:0.0} ms. Try {4}.",
                        s.AvgFrameMs, 1000.0 / s.TargetFps, s.TargetFps, s.AvgPrepMs, upscaling ? NextMode(s.UpscalerMode) : "DLSS or FSR (Upscaling page; the presets set it)"));
                else
                    s.Hints.Add(string.Format(ci, "The game's own work took most of each frame ({0:0.0} of {1:0.0} ms): the processor is the limit here, not the card. A frame-rate cap of 30 keeps it steady.", s.AvgPrepMs, s.AvgFrameMs));
            }
            if (s.Hitches >= 5)
                s.Hints.Add("Hitches over 100 ms in " + s.Hitches + " stretches of a few seconds. On first visits to places they are pipelines being made: Pre-compile shaders helps after a new build.");
            if (s.Stalls > 0)
                s.Hints.Add("The layer saw the game make no frame for 20 s " + (s.Stalls == 1 ? "once" : s.Stalls + " times") + ": Zip logs packs the log for a bug report.");
        }

        static string Duration(TimeSpan t)
        {
            var ci = CultureInfo.InvariantCulture;
            if (t.TotalHours >= 1) return string.Format(ci, "{0} h {1} m", (int)t.TotalHours, t.Minutes);
            if (t.TotalMinutes >= 1) return string.Format(ci, "{0} m", (int)Math.Round(t.TotalMinutes));
            return string.Format(ci, "{0} s", Math.Max(0, (int)Math.Round(t.TotalSeconds)));
        }

        static string Worse(string a, string b)
        {
            Func<string, int> rank = x => x == "bad" ? 2 : x == "warn" ? 1 : 0;
            return rank(b) > rank(a) ? b : a;
        }

        /// The Home card's words: { the line, the detail, the state (ok / warn / bad) }.
        /// "Last run: 1 h 12 m, ended normally, memory steady, 3 hitches over 100 ms".
        internal static string[] HealthOf(SessionSummary s)
        {
            var ci = CultureInfo.InvariantCulture;
            var parts = new List<string>();
            var detail = new List<string>();
            string state = "ok";
            if (s.HasTimes) parts.Add(Duration(s.End - s.Start));
            if (s.Crashed) { parts.Add(char.ToLowerInvariant(s.Ending[0]) + s.Ending.Substring(1)); state = "bad"; }
            else if (s.EndLine) parts.Add("ended normally");
            else { parts.Add("ended without the title's end line"); state = Worse(state, "warn"); }
            if (s.HeapSamples >= 2)
            {
                double sl = s.HeapSlope;
                if (sl < 10) parts.Add("memory steady");
                else { parts.Add("memory climbing (" + sl.ToString("+0", ci) + " MB a minute)"); state = Worse(state, sl >= 40 ? "bad" : "warn"); }
                detail.Add(string.Format(ci, "Process heap {0:N0} → {1:N0} MB over {2} ({3} MB a minute from the 5th minute)", s.HeapFirstMb, s.HeapLastMb, Duration(TimeSpan.FromMinutes(s.HeapMinutes)), sl.ToString("+0.0;-0.0;0.0", ci)));
            }
            if (s.Windows > 0)
            {
                parts.Add(s.Hitches == 0 ? "no hitches" : s.Hitches + (s.Hitches == 1 ? " hitch" : " hitches") + " over 100 ms");
                // Amber only when they come more than once a minute: a few on first visits are normal play.
                double mins = s.HasTimes ? (s.End - s.Start).TotalMinutes : 0;
                if (s.Hitches >= 5 && s.Hitches > mins) state = Worse(state, "warn");
            }
            if (s.Stalls > 0) { parts.Add(s.Stalls + (s.Stalls == 1 ? " stall" : " stalls") + " (no frame for 20 s)"); state = Worse(state, "warn"); }
            if (s.CensusLines > 0) { parts.Add("shape-census lines"); detail.Add(s.CensusLines + " shape-census line" + (s.CensusLines == 1 ? "" : "s") + " (the view-shape leak watch fired; there should be none)"); state = Worse(state, "warn"); }
            if (s.SamplerWarns > 0) { parts.Add("sampler heap warning"); detail.Add("The layer warned about the host sampler heap " + (s.SamplerWarns == 1 ? "once" : s.SamplerWarns + " times")); state = Worse(state, "warn"); }
            if (s.FromCache >= 0 && s.Compiled >= 0)
            {
                long total = s.FromCache + s.Compiled;
                detail.Add(string.Format(ci, "Pipelines: from the cache {0:N0}, compiled {1:N0}", s.FromCache, s.Compiled));
                if (s.Compiled >= 100 && s.Compiled * 4 >= total) { parts.Add("many pipelines compiled (the pre-compile was stale)"); state = Worse(state, "warn"); }
            }
            else if (s.PipelinesMade > 0)
                detail.Add(string.Format(ci, "{0:N0} pipelines made before the menu{1}", s.PipelinesMade, s.PipelinesListed > 0 ? string.Format(ci, " ({0:N0} listed from earlier runs)", s.PipelinesListed) : ""));
            if (s.HdrNotTaken)
            {
                parts.Add("HDR10 not taken (SDR, washed out)");
                detail.Add("HDR was on but the swap chain refused HDR10, so the picture was SDR and looks washed out: set HDR off, or check the display's HDR in Windows");
                state = Worse(state, "warn");
            }
            else if (s.HdrNoWindows)
            {
                parts.Add("HDR asked, but Windows has the display in SDR");
                detail.Add("Turn on Use HDR for this display (Windows Settings, System, Display), or set HDR off on the Display page");
                state = Worse(state, "warn");
            }
            else if (s.HdrAskFailed)
            {
                parts.Add("HDR asked, but the display could not be asked (SDR)");
                state = Worse(state, "warn");
            }
            else if (s.HdrOn)
            {
                parts.Add("HDR on");
                detail.Add(s.HdrBasePlane ? "HDR10: the HDR plane was presented as the base, overlays laid over it" : "HDR10 on (no present line yet)");
            }
            if (s.CensusLines == 0 && s.SamplerWarns == 0) detail.Add("no shape-census or sampler-heap warnings");
            return new[] { "Last run: " + string.Join(", ", parts), string.Join("  ·  ", detail), state };
        }

        void ShowHealth(SessionSummary s)
        {
            if (healthCard == null) return;
            if (s == null || (!s.HasTimes && s.FpsSeconds == 0)) { healthCard.Visibility = Visibility.Collapsed; return; }
            var h = HealthOf(s);
            healthLine.Text = h[0];
            healthDetail.Text = h[1];
            healthDetail.Visibility = h[1].Length > 0 ? Visibility.Visible : Visibility.Collapsed;
            healthDot.Fill = Brush(h[2] == "bad" ? "Bad" : h[2] == "warn" ? "Warn" : "Good");
            healthCard.Visibility = Visibility.Visible;
        }

        TextBlock sessionTitle, sessionEnding, sessionFrom;
        WrapPanel sessionStats;
        StackPanel sessionHints;
        Border sessionCard;
        TextBlock sessionGroup;

        /// The "Last session" card, at the top of the Game page.
        void AddSessionCard(StackPanel page)
        {
            sessionGroup = GroupTitle("Last session");
            sessionCard = Card();
            var body = new StackPanel { Margin = new Thickness(20, 16, 20, 16) };
            var top = new Grid();
            top.ColumnDefinitions.Add(new ColumnDefinition());
            top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            sessionTitle = Text("Reading the last log…", 13.5, null, FontWeights.SemiBold);
            top.Children.Add(sessionTitle);
            sessionEnding = new TextBlock { FontSize = Fs("TypeCaption"), FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(sessionEnding, 1);
            top.Children.Add(sessionEnding);
            body.Children.Add(top);
            sessionStats = new WrapPanel { Margin = new Thickness(0, 12, 0, 0) };
            body.Children.Add(sessionStats);
            sessionHints = new StackPanel { Margin = new Thickness(0, 4, 0, 0) };
            body.Children.Add(sessionHints);
            sessionFrom = Text("", Fs("TypeLabel"), Brush("Dim"));
            sessionFrom.Margin = new Thickness(0, 10, 0, 0);
            body.Children.Add(sessionFrom);
            ((StackPanel)sessionCard.Child).Children.Add(body);
            sessionGroup.Visibility = sessionCard.Visibility = Visibility.Collapsed;
            page.Children.Insert(0, sessionCard);
            page.Children.Insert(0, sessionGroup);
        }

        static FrameworkElement Stat(string value, string label)
        {
            var sp = new StackPanel { Margin = new Thickness(0, 0, 30, 8), MinWidth = 96 };
            sp.Children.Add(new TextBlock { Text = value, FontSize = Fs("TypeTitle"), FontWeight = FontWeights.SemiBold });
            sp.Children.Add(new TextBlock { Text = label, FontSize = Fs("TypeLabel"), Foreground = Brush("Muted") });
            return sp;
        }

        /// Reads the newest log in the background and fills the card. Never while the game runs.
        void LoadSessionAsync(int? exitCode, bool hung)
        {
            if (sessionCard == null || IsGameRunning() || launching) return;
            string path = LogPath;
            if (!File.Exists(path)) return;
            if (!exitCode.HasValue) exitCode = LastExitCode();
            ThreadPool.QueueUserWorkItem(delegate
            {
                SessionSummary s = null;
                try { s = ReadSummary(path, exitCode, hung); } catch { }
                Dispatcher.BeginInvoke(new Action(() => ShowSession(s)));
            });
        }

        /// The exit code launch.ps1 printed last (logs\launcher.log, written by the launcher after each launch),
        /// when that launch wrote the current play.log.
        int? LastExitCode()
        {
            try
            {
                string ll = Path.Combine(root, "logs", "launcher.log");
                if (!File.Exists(ll) || File.GetLastWriteTime(ll) < File.GetLastWriteTime(LogPath).AddMinutes(-1)) return null;
                foreach (string l in File.ReadAllLines(ll).Reverse())
                {
                    var m = Regex.Match(l, @"^exit (-?\d+)\s*$");
                    if (m.Success) return int.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture);
                }
            }
            catch { }
            return null;
        }

        void ShowSession(SessionSummary s)
        {
            ShowHomeStats(s);
            if (s == null || (!s.HasTimes && s.FpsSeconds == 0))
            {
                sessionGroup.Visibility = sessionCard.Visibility = Visibility.Collapsed;
                return;
            }
            var ci = CultureInfo.InvariantCulture;
            sessionGroup.Visibility = sessionCard.Visibility = Visibility.Visible;
            if (s.HasTimes)
            {
                var len = s.End - s.Start;
                sessionTitle.Text = s.Start.ToString("d MMM, HH:mm", ci) + " – " + s.End.ToString("HH:mm", ci) + "  ·  " + (len.TotalHours >= 1 ? string.Format(ci, "{0} h {1:00} min", (int)len.TotalHours, len.Minutes) : string.Format(ci, "{0} min", Math.Max(1, (int)Math.Round(len.TotalMinutes))));
            }
            else sessionTitle.Text = "The last run";
            sessionEnding.Text = (s.Crashed ? "✖  " : "✔  ") + s.Ending;
            sessionEnding.Foreground = s.Crashed ? Brush("Bad") : Brush("Good");
            sessionStats.Children.Clear();
            sessionStats.Children.Add(Stat(s.FpsSeconds > 0 ? s.AvgFps.ToString("0.0", ci) + " fps" : "–", "average" + (s.TargetFps > 0 ? " (cap " + s.TargetFps + ")" : "")));
            sessionStats.Children.Add(Stat(s.Low1Fps > 0 ? s.Low1Fps.ToString("0.0", ci) + " fps" : "–", "1% lows"));
            sessionStats.Children.Add(Stat(s.Windows > 0 ? s.Hitches.ToString(ci) : "–", s.LongestMs > 0 ? "hitches over 100 ms (longest " + s.LongestMs.ToString("0", ci) + " ms)" : "hitches over 100 ms"));
            sessionStats.Children.Add(Stat(s.PeakCardMb > 0 ? (s.PeakCardMb / 1024.0).ToString("0.0", ci) + " GB" : "–", s.BudgetMb > 0 ? "peak card memory (of " + (s.BudgetMb / 1024.0).ToString("0.0", ci) + " GB)" : "peak card memory (not in this log)"));
            sessionHints.Children.Clear();
            foreach (string h in s.Hints)
            {
                var row = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 6, 0, 0) };
                var g = Glyph("\uE82F", Fs("IconSmall"), Brush("Warn"));
                g.VerticalAlignment = VerticalAlignment.Top;
                g.Margin = new Thickness(0, 2, 9, 0);
                row.Children.Add(g);
                row.Children.Add(new TextBlock { Text = h, FontSize = Fs("TypeCaption"), TextWrapping = TextWrapping.Wrap, MaxWidth = 700, LineHeight = 18 });
                sessionHints.Children.Add(row);
            }
            sessionFrom.Text = "From " + (s.LogPath == LogPath ? "logs\\play.log" : s.LogPath) + ". 1% lows: the slowest hundredth of frames, as a rate. Read after the game closed.";
        }

        // =====================================================================================
        //  Checks before Play (warnings only: nothing is changed)
        // =====================================================================================

        TextBlock checksText;
        string vramWarning;
        DateTime vramCheckedAt = DateTime.MinValue;
        bool vramChecking;

        static string GameExeStamp(string exe)
        {
            var fi = new FileInfo(exe);
            return fi.Length.ToString(CultureInfo.InvariantCulture) + "|" + fi.LastWriteTimeUtc.Ticks.ToString(CultureInfo.InvariantCulture);
        }

        /// The quick checks (disk, the game's folder and exe); recordExe: note the exe as the one played now.
        List<string> QuickChecks(bool recordExe)
        {
            var w = new List<string>();
            try
            {
                var drive = new DriveInfo(Path.GetPathRoot(root));
                long free = drive.AvailableFreeSpace;
                if (free < (10L << 30))
                    w.Add(string.Format(CultureInfo.InvariantCulture, "Only {0:0.0} GB free on {1}: the cache and the logs grow there. Keep 10 GB free.", free / (double)(1L << 30), drive.Name.TrimEnd('\\')));
            }
            catch { }
            string exe = gameDirCurrent.Length > 0 ? GameExePath(gameDirCurrent) : null;
            if (gameDirCurrent.Length > 0 && !Directory.Exists(gameDirCurrent)) w.Add("Your game folder is gone: " + gameDirCurrent + ". Choose it again on the Game page.");
            else if (gameDirCurrent.Length > 0 && exe == null) w.Add("No game in your game folder any more (its MicrosoftGame.config names no exe that is there). Choose the folder again on the Game page.");
            else if (exe != null)
            {
                try
                {
                    var p = IniFile.Load(PrefsPath);
                    string was = p.Get("game_exe"), now = GameExeStamp(exe);
                    if (was != null && was != now)
                        w.Add("The game's exe changed since your last play (a game update?). The first start makes parts of the cache again and loads slowly; Pre-compile shaders helps.");
                    if (recordExe && was != now && p.Exists) { p.Set("game_exe", now); p.Save(); }
                }
                catch { }
            }
            return w;
        }

        /// The card's memory others hold (the game closed): GPU Adapter Memory's Dedicated Usage against the
        /// biggest card's size (the display adapters' HardwareInformation.qwMemorySize). In the background.
        void CheckVramAsync()
        {
            if (vramChecking || IsGameRunning() || launching || DateTime.Now - vramCheckedAt < TimeSpan.FromSeconds(50)) return;
            vramChecking = true;
            ThreadPool.QueueUserWorkItem(delegate
            {
                string w = null;
                try
                {
                    long total = 0;
                    using (var cls = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}"))
                        if (cls != null)
                            foreach (string sub in cls.GetSubKeyNames().Where(n => Regex.IsMatch(n, @"^\d{4}$")))
                                using (var k = cls.OpenSubKey(sub))
                                {
                                    object v = k == null ? null : k.GetValue("HardwareInformation.qwMemorySize");
                                    if (v is long) total = Math.Max(total, (long)v);
                                    else if (v is byte[] && ((byte[])v).Length >= 8) total = Math.Max(total, BitConverter.ToInt64((byte[])v, 0));
                                }
                    long used = 0;
                    if (total > 0 && PerformanceCounterCategory.Exists("GPU Adapter Memory"))
                    {
                        var cat = new PerformanceCounterCategory("GPU Adapter Memory");
                        foreach (string inst in cat.GetInstanceNames())
                            using (var c = new PerformanceCounter("GPU Adapter Memory", "Dedicated Usage", inst, true))
                                used = Math.Max(used, c.RawValue);
                    }
                    if (total > (1L << 30) && used > Math.Max(2L << 30, total / 4))
                        w = string.Format(CultureInfo.InvariantCulture, "Other programs hold {0:0.0} GB of the card's {1:0.0} GB (a stream, a browser, another game?). The game gets less for its textures: close what you can, or set Texture detail lower.", used / (double)(1L << 30), total / (double)(1L << 30));
                }
                catch { }
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    vramChecking = false;
                    vramCheckedAt = DateTime.Now;
                    vramWarning = w;
                    ShowChecks(QuickChecks(false));
                }));
            });
        }

        void ShowChecks(List<string> quick)
        {
            if (checksText == null) return;
            var all = new List<string>(quick);
            if (vramWarning != null) all.Add(vramWarning);
            checksText.Text = string.Join("\n", all.Select(x => "⚠  " + x));
            checksText.Visibility = all.Count > 0 && !gameRunning && !launching ? Visibility.Visible : Visibility.Collapsed;
            if (checksOk != null) checksOk.Visibility = all.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        }

        /// At Play: the checks once more, noted in launcher.log; they never stop the start.
        void ChecksAtPlay()
        {
            var w = QuickChecks(true);
            if (vramWarning != null) w.Add(vramWarning);
            lock (launchOutput) foreach (string x in w) launchOutput.Add("launcher check: " + x);
        }
    }
}
