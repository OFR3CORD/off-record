// Off Record launcher: what stays on this PC. The layer's exe beside the launcher, the game's exe and title id read
// from the game's own MicrosoftGame.config, the pre-compile that runs on its own for a new exe, the PC facts, and
// Zip logs: one zip of the last run's logs, the crash notes and the settings files in logs\reports\, for the
// player to attach to a bug report themselves. Nothing here (or anywhere in the launcher) opens a network connection.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Microsoft.Win32;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        // ---- the layer and the game ----

        /// The layer's program, in the launcher's folder.
        internal const string ExeName = "off-record.exe";

        static string OwnExe { get { return Process.GetCurrentProcess().MainModule.FileName; } }

        /// The game's MicrosoftGame.config fields this needs: the exe's file name and the title id. Null when
        /// the folder has no config or the config does not say.
        static string GameConfigValue(string gameDir, string what)
        {
            try
            {
                if (string.IsNullOrEmpty(gameDir)) return null;
                string cfg = Path.Combine(gameDir, "MicrosoftGame.config");
                if (!File.Exists(cfg)) return null;
                string text = File.ReadAllText(cfg);
                Match m = what == "exe"
                    ? Regex.Match(text, @"<Executable\b[^>]*\bName\s*=\s*""([^""\\/:*?<>|]+\.exe)""", RegexOptions.IgnoreCase)
                    : Regex.Match(text, @"<TitleId>\s*([0-9A-Fa-f]{8})\s*</TitleId>", RegexOptions.IgnoreCase);
                return m.Success ? m.Groups[1].Value : null;
            }
            catch { return null; }
        }

        /// The game's exe in gameDir, as its MicrosoftGame.config names it; null when it is not there.
        internal static string GameExePath(string gameDir)
        {
            string name = GameConfigValue(gameDir, "exe");
            if (name == null) return null;
            string p = Path.Combine(gameDir, name);
            return File.Exists(p) ? p : null;
        }

        static bool GameFolderOk(string gameDir) { return GameExePath(gameDir) != null; }

        /// The game's title id, from the chosen game folder's config, or else the one folder under data\ the layer
        /// made for it; "title" when neither is known yet.
        string TitleId()
        {
            string id = GameConfigValue(gameDirCurrent ?? "", "id");
            if (id != null) return id.ToUpperInvariant();
            try
            {
                string data = Path.Combine(root, "data");
                if (Directory.Exists(data))
                    foreach (string d in Directory.GetDirectories(data))
                        if (Regex.IsMatch(Path.GetFileName(d), "^[0-9A-Fa-f]{8}$")) return Path.GetFileName(d);
            }
            catch { }
            return "title";
        }

        static BitmapSource logoPicture;

        /// The Off Record logo (logo.png, built in), or null.
        internal static BitmapSource LogoPicture()
        {
            if (logoPicture != null) return logoPicture;
            try
            {
                using (var s = Assembly.GetExecutingAssembly().GetManifestResourceStream("logo.png"))
                {
                    if (s == null) return null;
                    var bi = new BitmapImage();
                    bi.BeginInit();
                    bi.CacheOption = BitmapCacheOption.OnLoad;
                    bi.DecodePixelWidth = 256;
                    bi.StreamSource = s;
                    bi.EndInit();
                    bi.Freeze();
                    logoPicture = bi;
                }
            }
            catch { }
            return logoPicture;
        }

        // ---- small helpers ----

        public static string Hex(byte[] b)
        {
            var sb = new StringBuilder(b.Length * 2);
            foreach (byte x in b) sb.Append(x.ToString("x2"));
            return sb.ToString();
        }

        static string Now() { return DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture); }

        void SetPref(string key, string value)
        {
            try { var p = IniFile.Load(PrefsPath); if (p.Set(key, value)) p.Save(); } catch { }
        }

        // ---- the pre-compile that runs on its own ----

        bool closingNow;

        /// Starts the pre-compile for a new exe when one is due and nothing is in the way; otherwise it waits
        /// (the game closing calls this again, as does the next start).
        void MaybeAutoWarm()
        {
            if (warmProc != null || launching || closingNow || IsGameRunning()) return;
            if (opts.SaveAndExit || opts.PlayAndExit || opts.PrecompileResult != null || opts.ZipLogsResult != null) return;
            if (opts.PresetResult != null || opts.RestoreResult != null || opts.ChecksResult != null || opts.SummaryResult != null) return;
            if (opts.Screenshot != null && opts.AutoWarmResult == null) return;
            if (opts.DirectPlay || opts.CleanResult != null || opts.BuildFactsResult != null) return;
            if (opts.BenchResult != null || benchRun != null) return;   // the benchmark runs its own pre-compile (Bench.cs)
            // Builds.cs: an exe not pre-compiled yet (auto_precompile, on unless 0).
            string v = AutoWarmDue();
            if (v == null || !File.Exists(LarpExePath)) return;
            autoWarmFor = v;
            warmStarted = DateTime.Now;
            TogglePrecompile();
            if (warmProc == null)
            {
                // The exe missing or would not start: TogglePrecompile said why; Play is open.
                RecordAutoWarm(v, "not started: " + statusText.Text);
                autoWarmFor = null;
                return;
            }
            SetStatus("Pre-compiling shaders for " + v + " before Play (minutes, once). Play (or Cancel) stops it.", "info");
        }

        /// The last pre-compile the launcher ran on its own, in launcher.ini (auto_warm = <build> <result>).
        void RecordAutoWarm(string version, string result)
        {
            string seconds = (DateTime.Now - warmStarted).TotalSeconds.ToString("0", CultureInfo.InvariantCulture);
            SetPref("auto_warm", version + ", " + result.Replace("\r", " ").Replace("\n", " ") + ", " + seconds + " s, " + Now());
        }

        // ---- the PC, in plain words ----

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Auto)]
        sealed class MemoryStatusEx
        {
            public uint dwLength = (uint)Marshal.SizeOf(typeof(MemoryStatusEx));
            public uint dwMemoryLoad;
            public ulong ullTotalPhys, ullAvailPhys, ullTotalPageFile, ullAvailPageFile, ullTotalVirtual, ullAvailVirtual, ullAvailExtendedVirtual;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        static extern bool GlobalMemoryStatusEx([In, Out] MemoryStatusEx buffer);

        static string Reg(RegistryKey k, string name)
        {
            try { object v = k != null ? k.GetValue(name) : null; return v != null ? v.ToString().Trim() : null; } catch { return null; }
        }

        static string WindowsLine()
        {
            using (var k = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion"))
            {
                string build = Reg(k, "CurrentBuild") ?? "?", ubr = Reg(k, "UBR"), disp = Reg(k, "DisplayVersion"), name = Reg(k, "ProductName") ?? "Windows";
                int b;
                if (int.TryParse(build, out b) && b >= 22000) name = name.Replace("Windows 10", "Windows 11");
                return name + (disp != null ? " " + disp : "") + " (build " + build + (ubr != null ? "." + ubr : "") + ")";
            }
        }

        static string CpuLine()
        {
            using (var k = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0"))
                return (Reg(k, "ProcessorNameString") ?? "?") + ", " + Environment.ProcessorCount + " threads";
        }

        static string MemoryLine()
        {
            var m = new MemoryStatusEx();
            return GlobalMemoryStatusEx(m) ? (m.ullTotalPhys / (double)(1L << 30)).ToString("0.0", CultureInfo.InvariantCulture) + " GB" : "?";
        }

        /// Each display adapter with its driver; NVIDIA's version also in its own form (32.0.15.6094 = 560.94).
        static List<string> GpuLines()
        {
            var lines = new List<string>();
            try
            {
                using (var cls = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}"))
                {
                    if (cls == null) return lines;
                    foreach (string sub in cls.GetSubKeyNames().Where(n => n.Length == 4 && n.All(char.IsDigit)))
                    {
                        using (var k = cls.OpenSubKey(sub))
                        {
                            string desc = Reg(k, "DriverDesc");
                            if (desc == null) continue;
                            string ver = Reg(k, "DriverVersion") ?? "?", date = Reg(k, "DriverDate");
                            string line = desc + ", driver " + ver;
                            var p = ver.Split('.');
                            if (desc.IndexOf("NVIDIA", StringComparison.OrdinalIgnoreCase) >= 0 && p.Length == 4)
                            {
                                string tail = (p[2] + p[3].PadLeft(4, '0'));
                                if (tail.Length >= 5) { tail = tail.Substring(tail.Length - 5); line += " (" + tail.Substring(0, 3) + "." + tail.Substring(3) + ")"; }
                            }
                            object mem = k.GetValue("HardwareInformation.qwMemorySize");
                            if (mem is long) line += ", " + ((long)mem / (double)(1L << 30)).ToString("0", CultureInfo.InvariantCulture) + " GB";
                            if (date != null) line += ", " + date;
                            if (!lines.Contains(line)) lines.Add(line);
                        }
                    }
                }
            }
            catch { }
            return lines;
        }

        /// True when one of the graphics cards is NVIDIA's.
        public static bool HasNvidia(IEnumerable<string> gpuLines)
        {
            return gpuLines.Any(g => g.IndexOf("NVIDIA", StringComparison.OrdinalIgnoreCase) >= 0);
        }

        static string Md5Of(string path)
        {
            try
            {
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (var h = System.Security.Cryptography.MD5.Create())
                    return Hex(h.ComputeHash(fs)).Substring(0, 8);
            }
            catch { return "?"; }
        }

        /// The facts info.txt holds, as label/value pairs.
        List<KeyValuePair<string, string>> PcFacts()
        {
            var f = new List<KeyValuePair<string, string>>();
            Action<string, string> add = (k, v) => f.Add(new KeyValuePair<string, string>(k, v));
            string exe = LarpExePath;
            add("Build", File.Exists(exe) ? Md5Of(exe) + ", built " + File.GetLastWriteTime(exe).ToString("d MMM yyyy HH:mm", CultureInfo.InvariantCulture) : ExeName + " missing");
            add("Launcher", AppName + " " + AppVersion + ", " + Md5Of(OwnExe));
            add("Console", seriesS.IsChecked == true ? "Series S" : "Series X");
            add("Mods", ModsFact());
            add("Windows", WindowsLine());
            add("CPU", CpuLine());
            add("Memory", MemoryLine());
            var gpus = GpuLines();
            if (gpus.Count == 0) add("Graphics", "?");
            foreach (string g in gpus) add("Graphics", g);
            return f;
        }

        // ---- Zip logs ----

        const long LogCap = 50L << 20;       // the newest 50 MB of a log at most

        sealed class LogPart { public string Name, Path; }

        /// What the zip holds. Missing files are left out.
        List<LogPart> ReportParts(RunLog run)
        {
            var parts = new List<LogPart>();
            Action<string, string> add = (name, path) => { try { if (path != null && File.Exists(path)) parts.Add(new LogPart { Name = name, Path = path }); } catch { } };
            string logs = Path.Combine(root, "logs");
            if (run != null && !run.Latest) add(run.Name, run.Path);
            else
            {
                string log = Path.Combine(logs, "play.log"), err = log + ".err";
                add("logs/play.log", log);
                // play.log.err is merged into play.log when the game ends: a newer one still holds the run's lines.
                bool errNeeded = true;
                try { errNeeded = !File.Exists(log) || File.GetLastWriteTimeUtc(err) > File.GetLastWriteTimeUtc(log); } catch { }
                if (errNeeded) add("logs/play.log.err", err);
                add("logs/launcher.log", Path.Combine(logs, "launcher.log"));
                add("logs/warm.log", Path.Combine(logs, "warm.log"));
            }
            add("game/crashes.log", Path.Combine(root, "data", TitleId(), "crashes.log"));
            add("game/stalls.log", Path.Combine(root, "data", "stalls.log"));
            add("config/options.ini", OptionsPath);
            add("config/settings.ini", settingsPath);
            add("config/launcher.ini", PrefsPath);
            add("config/bindings.ini", BindingsPath);
            return parts;
        }

        /// The Windows user name in paths (C:\Users\<name>\) becomes <user>, so a zip can go on a public tracker.
        static string Redact(string line, Regex users)
        {
            return users == null ? line : users.Replace(line, m => m.Groups[1].Value + "<user>");
        }

        static Regex UserPattern()
        {
            string name = Environment.UserName;
            if (string.IsNullOrEmpty(name)) return null;
            return new Regex(@"([\\/]Users[\\/])" + Regex.Escape(name) + @"(?=[\\/""'\s]|$)", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
        }

        /// Packs the run's logs, the layer's notes and the settings into logs\reports\off-record-logs-<time>.zip,
        /// then opens the folder. resultPath (tests): the zip's path or the error is written there instead.
        void ZipLogs(string resultPath) { ZipLogs(resultPath, null, null); }

        void ZipLogs(string resultPath, RunLog run, string crashNote)
        {
            if (run == null)
            {
                var runs = RunLogs();
                run = opts.LogRun >= 0 && opts.LogRun < runs.Count ? runs[opts.LogRun] : runs.FirstOrDefault();
            }
            string dir = Path.Combine(root, "logs", "reports");
            string zipPath = Path.Combine(dir, "off-record-logs-" + DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + ".zip");
            try
            {
                Directory.CreateDirectory(dir);
                var users = UserPattern();
                var info = new StringBuilder();
                info.AppendLine("Off Record logs for a bug report. Packed on this PC; nothing was sent anywhere.");
                if (run != null) info.AppendLine("Run:       " + run.Name + ", ended " + run.When.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + " local");
                if (crashNote != null) info.AppendLine("Ending:    " + crashNote);
                info.AppendLine("Packed:    " + DateTime.UtcNow.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + " UTC");
                foreach (var kv in PcFacts()) info.AppendLine((kv.Key + ":").PadRight(11) + kv.Value);
                using (var fs = new FileStream(zipPath, FileMode.CreateNew, FileAccess.Write))
                using (var zip = new ZipArchive(fs, ZipArchiveMode.Create, false, Encoding.UTF8))
                {
                    foreach (var p in ReportParts(run))
                    {
                        using (var src = new FileStream(p.Path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                        {
                            long len = src.Length;
                            if (len > LogCap)
                            {
                                src.Seek(len - LogCap, SeekOrigin.Begin);
                                info.AppendLine("Cut:       " + p.Name + " is " + Size(len) + "; only its last " + Size(LogCap) + " is here");
                            }
                            var e = zip.CreateEntry(p.Name, CompressionLevel.Optimal);
                            using (var reader = new StreamReader(src, Encoding.UTF8, true))
                            using (var w = new StreamWriter(e.Open(), new UTF8Encoding(false)))
                            {
                                string line;
                                while ((line = reader.ReadLine()) != null) w.WriteLine(Redact(line, users));
                            }
                        }
                    }
                    var ie = zip.CreateEntry("info.txt", CompressionLevel.Optimal);
                    using (var w = new StreamWriter(ie.Open(), new UTF8Encoding(false))) w.Write(Redact(info.ToString(), users));
                }
                if (resultPath != null) { try { File.WriteAllText(resultPath, "zip = " + zipPath + Environment.NewLine); } catch { } return; }
                SetStatus("Logs packed: " + Path.GetFileName(zipPath) + " in logs\\reports\\. Attach it to your bug report; nothing was sent.", "ok");
                try { Process.Start(new ProcessStartInfo("explorer.exe", "/select,\"" + zipPath + "\"") { UseShellExecute = true }); } catch { }
            }
            catch (Exception e)
            {
                try { if (File.Exists(zipPath)) File.Delete(zipPath); } catch { }
                if (resultPath != null) { try { File.WriteAllText(resultPath, "error = " + e.Message + Environment.NewLine); } catch { } return; }
                SetStatus("Could not pack the logs: " + e.Message, "bad");
            }
        }
    }
}
