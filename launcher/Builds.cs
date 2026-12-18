// Off Record launcher: which build of the layer this copy runs, and what follows from it.
//  - The build: Home shows the short MD5 of off-record.exe.
//  - The pre-compile: launcher.ini warmed_for holds the MD5 of the off-record.exe the last finished `warm` ran
//    with. `warm` compiles the pipelines earlier runs listed (cache\pipelines\created-pipelines.bin), so on a fresh
//    install there is nothing to pre-compile: the first start builds the shaders in the game (minutes, once) and
//    Home says so. Once a list is there and this off-record.exe has no finished `warm` (never on this PC, or a
//    newer copy, which changes the blobs' names), Home says "Pre-compile needed" and, with auto_precompile (on
//    unless 0), the pre-compile runs before the next Play. Play stays open: pressing it stops the pre-compile.
//  - The cache clean-up: the layer writes cache\pipelines\used\<unix start secs>-<pid>.txt for every run (game and
//    warm), one 32-hex blob name a line. The launcher keeps the newest 10 lists; once the newest 3 were all made by
//    this off-record.exe, blobs named in none of the kept lists and older than the oldest of them can go, after a confirm.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace LarpLauncher
{
    /// What the cache clean-up would take (`MainWindow.PlanCacheClean`).
    sealed class CachePlan
    {
        /// Null when the clean-up can be offered; otherwise why not, in plain words.
        public string Why;
        public int Lists, ListsByThis, ListsDropped, Named;
        public DateTime OldestKeptUtc;
        public readonly List<FileInfo> Candidates = new List<FileInfo>();
        public long Bytes;
        /// Scoped blobs-windows-v1-* folders walked; the legacy blobs\ offered whole (its files are in Candidates,
        /// with their count and size here), and the time its files must be older than.
        public int Folders;
        public bool LegacyWhole;
        public long LegacyFiles, LegacyBytes;
        public DateTime LegacyCutoffUtc;
    }

    sealed partial class MainWindow
    {
        string LarpExePath { get { return Path.Combine(Bin, ExeName); } }

        // ---- hashes, cached by size and time (the exe is ~16 MB; Home asks often) ----

        static readonly Dictionary<string, string> hashCache = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

        /// MD5 or SHA-256 (lower-case hex) of a file, or null when it is missing or cannot be read.
        static string HashOf(string path, bool sha256)
        {
            try
            {
                var fi = new FileInfo(path);
                if (!fi.Exists) return null;
                string key = (sha256 ? "sha256|" : "md5|") + fi.FullName + "|" + fi.Length.ToString(CultureInfo.InvariantCulture) + "|" + fi.LastWriteTimeUtc.Ticks.ToString(CultureInfo.InvariantCulture);
                lock (hashCache)
                {
                    string h;
                    if (hashCache.TryGetValue(key, out h)) return h;
                }
                string hex;
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (HashAlgorithm alg = sha256 ? (HashAlgorithm)SHA256.Create() : MD5.Create())
                    hex = Hex(alg.ComputeHash(fs)).ToLowerInvariant();
                lock (hashCache) hashCache[key] = hex;
                return hex;
            }
            catch { return null; }
        }

        static string Md5Full(string path) { return HashOf(path, false); }
        static string Short(string hex) { return hex == null ? "?" : hex.Substring(0, Math.Min(8, hex.Length)); }

        string PrefValue(string key)
        {
            try { string v = IniFile.Load(PrefsPath).Get(key); return string.IsNullOrEmpty(v) ? null : v.Trim(); } catch { return null; }
        }

        bool AutoPrecompileOn { get { return PrefValue("auto_precompile") != "0"; } }

        // ---- the build line ----

        /// "launcher 2026.12.18-2200  ·  build 9adb210e".
        string BuildLine()
        {
            string md5 = Md5Full(LarpExePath);
            return "launcher " + AppVersion + "  ·  " + (md5 != null ? "build " + Short(md5) : ExeName + " missing");
        }

        static long UnixSecs(DateTime utc) { return (long)(utc - new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc)).TotalSeconds; }
        static DateTime FromUnix(long secs) { return new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc).AddSeconds(secs); }

        /// When this exe became the copy's build, as far as the launcher saw: launcher.ini larp_seen = <md5> <unix secs>,
        /// written when the launcher first meets an MD5 (a copy put in by hand). Never earlier than the file's
        /// own time. Lists of used pipelines (cache\pipelines\used) from before it were made by another build.
        DateTime LarpSinceUtc(string md5)
        {
            if (md5 == null) return DateTime.MaxValue;
            DateTime seen = DateTime.MinValue;
            string v = PrefValue("larp_seen");
            var m = v == null ? Match.Empty : Regex.Match(v, @"^([0-9a-fA-F]{32})\s+(\d+)$");
            if (m.Success && string.Equals(m.Groups[1].Value, md5, StringComparison.OrdinalIgnoreCase))
                seen = FromUnix(long.Parse(m.Groups[2].Value, CultureInfo.InvariantCulture));
            else
            {
                seen = DateTime.UtcNow;
                SetPref("larp_seen", md5 + " " + UnixSecs(seen).ToString(CultureInfo.InvariantCulture));
            }
            DateTime file = DateTime.MinValue;
            try { file = File.GetLastWriteTimeUtc(LarpExePath); } catch { }
            return seen > file ? seen : file;
        }

        void NoteLarpSeenNow()
        {
            string md5 = Md5Full(LarpExePath);
            if (md5 != null) SetPref("larp_seen", md5 + " " + UnixSecs(DateTime.UtcNow).ToString(CultureInfo.InvariantCulture));
        }

        /// At start: larp_seen for the exe this launcher meets. It never counts as pre-compiled before a finished
        /// `warm` (a fresh install's cache is empty: the first start alone takes minutes building shaders).
        void SeedBuildState()
        {
            string md5 = Md5Full(LarpExePath);
            if (md5 == null) return;
            LarpSinceUtc(md5);
        }

        /// Earlier runs listed pipelines (cache\pipelines\created-pipelines.bin, more than its header): `warm` has
        /// something to compile. A fresh install has no list until its first start.
        bool HasPipelineList()
        {
            try
            {
                var f = new FileInfo(Path.Combine(CacheDir, "pipelines", "created-pipelines.bin"));
                return f.Exists && f.Length > 64;
            }
            catch { return false; }
        }

        /// No finished pre-compile for this exe (never on this PC, or a newer copy) while there is a list to compile.
        bool PrecompileNeeded()
        {
            string md5 = Md5Full(LarpExePath);
            if (md5 == null || !HasPipelineList()) return false;
            return !string.Equals(PrefValue("warmed_for"), md5, StringComparison.OrdinalIgnoreCase);
        }

        /// warmed_for names another exe: a newer copy since the last pre-compile (not just never pre-compiled here).
        bool PrecompiledOtherBuild()
        {
            string w = PrefValue("warmed_for");
            return w != null && !string.Equals(w, Md5Full(LarpExePath), StringComparison.OrdinalIgnoreCase);
        }

        /// The pre-compile the launcher would run on its own now: an exe never pre-compiled that the player has
        /// not cancelled one for. Null: none.
        string AutoWarmDue()
        {
            if (!AutoPrecompileOn) return null;
            string md5 = Md5Full(LarpExePath);
            if (md5 == null || !PrecompileNeeded()) return null;
            if (string.Equals(PrefValue("warm_declined"), md5, StringComparison.OrdinalIgnoreCase)) return null;
            return "build " + Short(md5);
        }

        /// The Pre-compile button's face: with a "NEEDED" pill while a new exe waits for it.
        object PrecompileLabel()
        {
            var sp = IconLabel("", "Pre-compile shaders");
            if (PrecompileNeeded())
            {
                var pill = Pill("NEEDED", "warn");
                pill.Margin = new Thickness(10, 0, 0, 0);
                sp.Children.Add(pill);
            }
            return sp;
        }

        /// Home, the build chip, the cache card and the pre-compile follow a new off-record.exe.
        void AfterBuildChanged()
        {
            string exe = LarpExePath;
            if (buildText != null) buildText.Text = File.Exists(exe) ? ExeName + "  ·  built " + File.GetLastWriteTime(exe).ToString("d MMM yyyy, HH:mm", CultureInfo.InvariantCulture) : ExeName + " missing";
            if (warmProc == null && precompileButton != null) precompileButton.Content = PrecompileLabel();
            FillHome();
            ScanCacheAsync();
            MaybeAutoWarm();
        }

        /// Tests: what Home would say about the build.
        void WriteBuildFacts(string path)
        {
            var sb = new StringBuilder();
            sb.AppendLine("line = " + BuildLine());
            sb.AppendLine("larp_md5 = " + (Md5Full(LarpExePath) ?? "none"));
            sb.AppendLine("warmed_for = " + (PrefValue("warmed_for") ?? "none"));
            sb.AppendLine("needed = " + (PrecompileNeeded() ? "yes" : "no"));
            sb.AppendLine("auto = " + (AutoWarmDue() ?? "none"));
            var dirs = BlobDirs(Path.Combine(CacheDir, "pipelines"));
            var cur = CurrentBlobDir(dirs);
            sb.AppendLine("blobs = " + (cur == null ? "none" : cur.Dir.Name + " " + cur.Files) + ", other " + dirs.Where(d => d != cur).Sum(d => d.Files));
            sb.AppendLine("status = " + statusText.Text);
            try { File.WriteAllText(path, sb.ToString()); } catch { }
        }

        // ---- the compiled-pipeline folders ----

        /// One folder of compiled pipelines: legacy cache\pipelines\blobs\ (larp before 1.3) or a scoped
        /// blobs-windows-v1-<adapter>-<driver>-<mode>\ (larp 1.3 on: one per adapter, driver and PIX mode, with its
        /// warm-manifest-v1.bin). blobs-pix\ and the Wine blobs-<vkd3d host>\ folders are never read or touched.
        internal sealed class BlobDir
        {
            public DirectoryInfo Dir;
            public bool Legacy;
            public long Files, Bytes;
            public DateTime ActiveUtc;   // last write to it: the folder, its xx\ folders, its warm manifest
        }

        const string ScopedPrefix = "blobs-windows-v1-";

        /// The folders, with their counts. Only xx\<name> files count (not the manifest or odd files).
        internal static List<BlobDir> BlobDirs(string pipes)
        {
            var dirs = new List<BlobDir>();
            if (!Directory.Exists(pipes)) return dirs;
            foreach (var d in new DirectoryInfo(pipes).EnumerateDirectories())
            {
                bool legacy = d.Name.Equals("blobs", StringComparison.OrdinalIgnoreCase);
                if (!legacy && !d.Name.StartsWith(ScopedPrefix, StringComparison.OrdinalIgnoreCase)) continue;
                var b = new BlobDir { Dir = d, Legacy = legacy, ActiveUtc = d.LastWriteTimeUtc };
                foreach (var x in d.EnumerateDirectories())
                {
                    if (!Hex2.IsMatch(x.Name.ToLowerInvariant())) continue;
                    if (x.LastWriteTimeUtc > b.ActiveUtc) b.ActiveUtc = x.LastWriteTimeUtc;
                    foreach (var f in x.EnumerateFiles()) { b.Files++; b.Bytes += f.Length; }
                }
                var man = new FileInfo(Path.Combine(d.FullName, "warm-manifest-v1.bin"));
                if (man.Exists && man.LastWriteTimeUtc > b.ActiveUtc) b.ActiveUtc = man.LastWriteTimeUtc;
                dirs.Add(b);
            }
            return dirs;
        }

        /// The folder the current larp.exe uses: the one written to last (a larp 1.3 build writes its scoped
        /// folder; an older build, gone back to, writes blobs\ again).
        internal static BlobDir CurrentBlobDir(List<BlobDir> dirs)
        {
            return dirs.Where(d => d.Files > 0).OrderByDescending(d => d.ActiveUtc).FirstOrDefault()
                ?? dirs.OrderByDescending(d => d.ActiveUtc).FirstOrDefault();
        }

        // ---- the cache clean-up ----

        static readonly Regex UsedListName = new Regex(@"^(\d{9,12})-(\d+)\.txt$", RegexOptions.Compiled);
        static readonly Regex Hex2 = new Regex("^[0-9a-f]{2}$", RegexOptions.Compiled);
        static readonly Regex Hex30 = new Regex("^[0-9a-f]{30}$", RegexOptions.Compiled);
        static readonly Regex Hex32 = new Regex("^[0-9a-f]{32}$", RegexOptions.Compiled);
        const int KeepLists = 10, ListsNeeded = 3;

        /// What a clean-up would delete now. trimLists: delete the lists beyond the newest 10 (only while nothing
        /// that writes them runs). Reads every kept list and walks legacy cache\pipelines\blobs\ and the scoped
        /// blobs-windows-v1-*\ folders (never blobs-pix\ or any other folder); runs off the window's thread.
        /// Blobs named in no kept list and older than the oldest kept list are candidates. The whole legacy blobs\
        /// is offered once this larp.exe writes a scoped folder: 3 runs with it, a scoped folder written since it
        /// arrived, and nothing written to blobs\ since the oldest of those 3 runs began.
        CachePlan PlanCacheClean(bool trimLists, string larpMd5, DateTime sinceUtc)
        {
            var p = new CachePlan();
            string pipes = Path.Combine(CacheDir, "pipelines");
            string used = Path.Combine(pipes, "used");
            if (!Directory.Exists(used))
            {
                p.Why = "Needs a build that notes the pipelines each run uses (cache\\pipelines\\used): not this one yet.";
                return p;
            }
            var lists = new List<KeyValuePair<long, FileInfo>>();
            foreach (var f in new DirectoryInfo(used).GetFiles("*.txt"))
            {
                var m = UsedListName.Match(f.Name);
                if (m.Success) lists.Add(new KeyValuePair<long, FileInfo>(long.Parse(m.Groups[1].Value, CultureInfo.InvariantCulture), f));
            }
            lists = lists.OrderByDescending(kv => kv.Key).ThenByDescending(kv => kv.Value.Name, StringComparer.Ordinal).ToList();
            if (trimLists)
                foreach (var kv in lists.Skip(KeepLists))
                    try { kv.Value.Delete(); p.ListsDropped++; } catch { }
            var kept = lists.Take(KeepLists).ToList();
            p.Lists = kept.Count;
            long since = sinceUtc == DateTime.MaxValue ? long.MaxValue : UnixSecs(sinceUtc);
            // The newest lists made by this larp.exe, counted from the newest down.
            p.ListsByThis = kept.TakeWhile(kv => kv.Key >= since).Count();
            if (larpMd5 == null) { p.Why = ExeName + " is missing."; return p; }
            if (kept.Count < ListsNeeded || p.ListsByThis < ListsNeeded)
            {
                p.Why = string.Format(CultureInfo.InvariantCulture, "Clean-up opens after {0} runs with this off-record.exe (the game or Pre-compile): {1} so far.", ListsNeeded, Math.Min(ListsNeeded, p.ListsByThis));
                return p;
            }
            var names = new HashSet<string>(StringComparer.Ordinal);
            foreach (var kv in kept)
                foreach (string raw in File.ReadLines(kv.Value.FullName))
                {
                    string n = raw.Trim().ToLowerInvariant();
                    if (n.Length == 32 && Hex32.IsMatch(n)) names.Add(n);
                }
            p.Named = names.Count;
            p.OldestKeptUtc = FromUnix(kept.Min(kv => kv.Key));
            var dirs = BlobDirs(pipes);
            p.Folders = dirs.Count(d => !d.Legacy);
            // The legacy folder as a whole: this larp.exe's runs (the newest 3 lists) write a scoped folder, not it.
            var legacy = dirs.FirstOrDefault(d => d.Legacy);
            if (legacy != null && legacy.Files > 0)
            {
                DateTime runsFrom = FromUnix(kept.Take(ListsNeeded).Min(kv => kv.Key));
                DateTime legacyNewest = DateTime.MinValue;
                foreach (var x in legacy.Dir.EnumerateDirectories())
                    if (Hex2.IsMatch(x.Name.ToLowerInvariant()))
                        foreach (var f in x.EnumerateFiles()) if (f.LastWriteTimeUtc > legacyNewest) legacyNewest = f.LastWriteTimeUtc;
                bool scopedByThis = dirs.Any(d => !d.Legacy && d.ActiveUtc >= sinceUtc && d.ActiveUtc > legacyNewest);
                if (scopedByThis && legacyNewest < runsFrom && legacy.ActiveUtc < runsFrom)
                {
                    p.LegacyWhole = true;
                    p.LegacyCutoffUtc = runsFrom;
                }
            }
            foreach (var bd in dirs)
            {
                bool whole = bd.Legacy && p.LegacyWhole;
                foreach (var d in bd.Dir.EnumerateDirectories())
                {
                    string dn = d.Name.ToLowerInvariant();
                    if (!Hex2.IsMatch(dn)) continue;
                    foreach (var f in d.EnumerateFiles())
                    {
                        string fn = f.Name.ToLowerInvariant();
                        if (!Hex30.IsMatch(fn)) continue;
                        if (whole)
                        {
                            if (f.LastWriteTimeUtc >= p.LegacyCutoffUtc) continue;
                            p.LegacyFiles++;
                            p.LegacyBytes += f.Length;
                        }
                        else
                        {
                            if (names.Contains(dn + fn)) continue;
                            if (f.LastWriteTimeUtc >= p.OldestKeptUtc) continue;
                        }
                        p.Candidates.Add(f);
                        p.Bytes += f.Length;
                    }
                }
            }
            return p;
        }

        CachePlan cachePlan;
        TextBlock cleanText;
        Button cleanButton;
        bool cachePlanning;

        /// Plans the clean-up in the background and shows the result on the Performance page's cache card.
        void PlanCacheCleanAsync()
        {
            if (cleanText == null || cachePlanning) return;
            if (opts.CleanResult != null) return; // --cache-clean-and-exit plans (and trims) itself, once
            cachePlanning = true;
            bool trim = !IsGameRunning() && !launching && warmProc == null;
            string md5 = Md5Full(LarpExePath);
            DateTime since = LarpSinceUtc(md5);
            ThreadPool.QueueUserWorkItem(delegate
            {
                CachePlan p;
                try { p = PlanCacheClean(trim, md5, since); }
                catch (Exception e) { p = new CachePlan { Why = "Could not read the cache: " + e.Message }; }
                Dispatcher.BeginInvoke(new Action(() => { cachePlanning = false; cachePlan = p; ShowCachePlan(); }));
            });
        }

        static string CleanLine(CachePlan p)
        {
            var ci = CultureInfo.InvariantCulture;
            if (p.Why != null) return p.Why;
            if (p.Candidates.Count == 0) return string.Format(ci, "Nothing to clean: every compiled pipeline was used in the last {0} runs or is newer than them.", p.Lists);
            string legacy = p.LegacyWhole ? string.Format(ci, "the old cache\\pipelines\\blobs\\ folder ({0:N0}, {1}), which this off-record.exe no longer reads", p.LegacyFiles, Size(p.LegacyBytes)) : null;
            long rest = p.Candidates.Count - p.LegacyFiles;
            if (rest == 0 && legacy != null) return char.ToUpperInvariant(legacy[0]) + legacy.Substring(1) + ".";
            string line = string.Format(ci, "{0:N0} compiled pipelines ({1}) were used in none of the last {2} runs and are older than them: most likely from earlier builds", rest, Size(p.Bytes - p.LegacyBytes), p.Lists);
            return legacy != null ? line + "; also " + legacy + "." : line + ".";
        }

        void ShowCachePlan()
        {
            if (cleanText == null || cachePlan == null) return;
            var p = cachePlan;
            cleanText.Text = CleanLine(p);
            bool can = p.Why == null && p.Candidates.Count > 0;
            cleanButton.Visibility = can ? Visibility.Visible : Visibility.Collapsed;
            cleanButton.Content = IconLabel("", "Free " + (p.Bytes / (double)(1L << 30)).ToString("0.0", CultureInfo.InvariantCulture) + " GB", 7);
            cleanButton.IsEnabled = !IsGameRunning() && !launching && warmProc == null;
        }

        /// The Free button: asks (it cannot be undone), plans once more, then deletes those blobs only.
        void CleanCache()
        {
            if (IsGameRunning() || launching || warmProc != null) { SetStatus("Close the game (and let the pre-compile finish) first: they use the cache.", "warn"); return; }
            var p = cachePlan;
            if (p == null || p.Why != null || p.Candidates.Count == 0) { PlanCacheCleanAsync(); return; }
            var ci = CultureInfo.InvariantCulture;
            string question = string.Format(ci, "Delete {0:N0} old compiled pipelines ({1})?\n\n", p.Candidates.Count, Size(p.Bytes)) +
                (p.Candidates.Count > p.LegacyFiles ? string.Format(ci, "{0:N0} were used in none of the last {1} runs and are older than them, so they most likely belong to earlier builds. ", p.Candidates.Count - p.LegacyFiles, p.Lists) : "") +
                (p.LegacyWhole ? string.Format(ci, "{0:N0} are the old cache\\pipelines\\blobs\\ folder, which this off-record.exe no longer reads (it keeps its pipelines in a blobs-windows-v1 folder); an older build, if you go back to one, compiles them again. ", p.LegacyFiles) : "") +
                "This cannot be undone: if the game needs one of them again, it compiles it again (a slower first visit to that place). Nothing else in the cache is touched.";
            bool yes = opts.CleanResult != null ? opts.CleanAnswer == "yes"
                : MessageBox.Show(this, question, AppName, MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No) == MessageBoxResult.Yes;
            if (!yes) { SetStatus("Nothing deleted.", "info"); WriteCleanResult(p, 0, 0, 0); return; }
            // Planned again right before: a run since the window opened may have used some of them.
            string md5 = Md5Full(LarpExePath);
            var fresh = PlanCacheClean(false, md5, LarpSinceUtc(md5));
            if (fresh.Why != null) { SetStatus("Not cleaned: " + fresh.Why, "warn"); cachePlan = fresh; ShowCachePlan(); WriteCleanResult(fresh, 0, 0, 0); return; }
            int gone = 0, failed = 0;
            long freed = 0;
            foreach (var f in fresh.Candidates)
            {
                try
                {
                    f.Refresh();
                    bool inLegacy = fresh.LegacyWhole && IsLegacyBlob(f);
                    if (!f.Exists || f.LastWriteTimeUtc >= (inLegacy ? fresh.LegacyCutoffUtc : fresh.OldestKeptUtc)) continue;
                    long len = f.Length;
                    f.Delete();
                    gone++;
                    freed += len;
                }
                catch { failed++; }
            }
            if (fresh.LegacyWhole) RemoveEmptyLegacy();
            SetStatus(string.Format(ci, "Freed {0}: {1:N0} old compiled pipelines deleted{2}.", Size(freed), gone, failed > 0 ? string.Format(ci, " ({0:N0} could not be)", failed) : ""), failed > 0 ? "warn" : "ok");
            WriteCleanResult(fresh, gone, failed, freed);
            cachePlan = null;
            ScanCacheAsync();
        }

        string LegacyBlobsDir { get { return Path.Combine(CacheDir, "pipelines", "blobs"); } }

        bool IsLegacyBlob(FileInfo f)
        {
            var x = f.Directory;
            return x != null && x.Parent != null && string.Equals(x.Parent.FullName.TrimEnd('\\'), LegacyBlobsDir.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase);
        }

        /// After the legacy folder was cleaned: its empty xx\ folders, then blobs\ itself if nothing is left in it.
        void RemoveEmptyLegacy()
        {
            try
            {
                var d = new DirectoryInfo(LegacyBlobsDir);
                if (!d.Exists) return;
                foreach (var x in d.EnumerateDirectories())
                    if (Hex2.IsMatch(x.Name.ToLowerInvariant()) && !x.EnumerateFileSystemInfos().Any())
                        try { x.Delete(); } catch { }
                if (!d.EnumerateFileSystemInfos().Any()) d.Delete();
            }
            catch { }
        }

        void WriteCleanResult(CachePlan p, int gone, int failed, long freed)
        {
            if (opts.CleanResult == null) return;
            var sb = new StringBuilder();
            sb.AppendLine("why = " + (p.Why ?? "none"));
            sb.AppendLine("lists = " + p.Lists + ", by this build " + p.ListsByThis + ", dropped " + p.ListsDropped);
            sb.AppendLine("named = " + p.Named);
            sb.AppendLine("candidates = " + p.Candidates.Count + " (" + p.Bytes + " bytes)");
            sb.AppendLine("folders = " + p.Folders + " scoped, legacy whole " + (p.LegacyWhole ? "yes (" + p.LegacyFiles + ", " + p.LegacyBytes + " bytes)" : "no"));
            foreach (var f in p.Candidates.OrderBy(x => x.FullName, StringComparer.Ordinal)) sb.AppendLine("candidate = " + (f.Directory.Parent != null ? f.Directory.Parent.Name + "\\" : "") + f.Directory.Name + "\\" + f.Name);
            sb.AppendLine("deleted = " + gone + ", failed " + failed + ", freed " + freed);
            sb.AppendLine("status = " + statusText.Text);
            try { File.AppendAllText(opts.CleanResult, sb.ToString()); } catch { }
        }

        /// Tests: --cache-clean-and-exit <file> plan|yes|no.
        void CacheCleanAndExit()
        {
            bool trim = !IsGameRunning();
            string md5 = Md5Full(LarpExePath);
            cachePlan = PlanCacheClean(trim, md5, LarpSinceUtc(md5));
            if (opts.CleanAnswer == "plan") WriteCleanResult(cachePlan, 0, 0, 0);
            else CleanCache();
            Close();
        }
    }
}
