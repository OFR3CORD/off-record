// Off Record launcher: updates from the project's GitHub releases (UpdateCore.cs has the checks; this is the window
// side and the helper that swaps the files).
//
// When: at start (at most every three hours, the last answer kept in updates\latest.json with its ETag, so a
// repeat asks GitHub with If-None-Match), and every three hours while the launcher stays open; never while the game
// runs or starts. It asks api.github.com for the latest release, unauthenticated, and honours its rate limit (after
// a refusal it waits until the reset time GitHub gives). The automatic check can be turned off on the Updates card.
// What the player sees: a dot on Home and the Updates card with the version, the release notes, Update now and
// Later. Nothing is downloaded until Update now. Then the zip and its .sig go to updates\download\, are checked
// (UpdateCore.CheckDownload) and unpacked to updates\staged\; a copy of this launcher (updates\helper\) waits for
// it to close, swaps the files (UpdateCore.Apply), starts the new launcher and waits for it to report its window.
// If the new launcher does not start, the old files are put back and the old launcher opens again.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Net;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        const string ReleaseFeed = "https://api.github.com/repos/OFR3CORD/off-record/releases/latest";
        static readonly TimeSpan CheckEvery = TimeSpan.FromHours(3);
        const long MaxDownload = 1L << 30;

        Border updateBadge;
        ReleaseInfo latestRelease;
        string updateError;
        bool updateBusy, closingForUpdate;
        readonly DispatcherTimer updateTimer = new DispatcherTimer { Interval = TimeSpan.FromMinutes(10) };

        string UpdatesDir { get { return Path.Combine(root, "updates"); } }
        string InstalledRelease { get { return UpdateCore.InstalledVersion(root); } }

        /// A test feed (--update-feed) is honoured only on this PC's loopback address; with it, a test key may be
        /// given (--update-pubkey). The real feed always uses the key built into the launcher.
        bool TestFeed
        {
            get
            {
                Uri u;
                return opts.UpdateFeed != null && Uri.TryCreate(opts.UpdateFeed, UriKind.Absolute, out u) && u.Scheme == "http" && (u.Host == "127.0.0.1" || u.Host == "localhost");
            }
        }
        string Feed { get { return TestFeed ? opts.UpdateFeed : ReleaseFeed; } }
        byte[] TrustedKey { get { return Convert.FromBase64String(TestFeed && opts.UpdatePubKey != null ? opts.UpdatePubKey : UpdateCore.ReleaseKey); } }
        bool AutoCheckOn { get { return PrefValue("update_check") != "0"; } }

        void UpdateLog(string line)
        {
            try { Directory.CreateDirectory(UpdatesDir); File.AppendAllText(Path.Combine(UpdatesDir, "update.log"), Now() + "  " + line + "\r\n"); } catch { }
        }

        /// From the first render: the result of an update just done, the clean-up, then the first check.
        void StartUpdates()
        {
            // The new launcher reports that its window is up (the helper waits for this file).
            if (opts.CheckIn != null)
            {
                try
                {
                    string ci = Path.GetFullPath(opts.CheckIn);
                    if (ci.StartsWith(Path.GetFullPath(UpdatesDir) + "\\", StringComparison.OrdinalIgnoreCase)) File.WriteAllText(ci, AppVersion + "\n");
                }
                catch { }
                if (opts.ExitAfterCheckIn) { var t = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) }; t.Tick += delegate { t.Stop(); Close(); }; t.Start(); return; }
                SetStatus("Updated to Off Record " + InstalledRelease + ". Your settings, saves and mods are as they were.", "ok");
            }
            ShowUpdateResult();
            try
            {
                foreach (var d in new[] { "download", "staged", "helper" })
                {
                    string p = Path.Combine(UpdatesDir, d);
                    if (Directory.Exists(p)) Directory.Delete(p, true);
                }
            }
            catch { }   // the helper may still be closing; the next start tidies it
            bool tool = opts.Screenshot != null || opts.BenchResult != null || opts.SaveAndExit || opts.PlayAndExit || opts.DirectPlay;
            if (tool && !TestFeed) { FillUpdatesCard(); return; }
            updateTimer.Tick += delegate { CheckForUpdate(false); };
            updateTimer.Start();
            if (AutoCheckOn || TestFeed) CheckForUpdate(false);
            else FillUpdatesCard();
        }

        /// What the helper wrote (updates\result.txt) after the last update, shown once.
        void ShowUpdateResult()
        {
            string f = Path.Combine(UpdatesDir, "result.txt");
            if (!File.Exists(f)) return;
            try
            {
                var lines = File.ReadAllLines(f);
                File.Delete(f);
                if (lines.Length == 0) return;
                if (!lines[0].StartsWith("ok ", StringComparison.Ordinal)) SetStatus("The update did not finish, so the previous version was put back: " + (lines.Length > 1 ? lines[1] : lines[0]), "warn");
            }
            catch { }
        }

        // ---------------------------------------------------------------- checking

        void CheckForUpdate(bool force)
        {
            if (updateBusy || gameRunning || launching || IsGameRunning()) return;
            if (!force && !AutoCheckOn && !TestFeed) return;
            Directory.CreateDirectory(UpdatesDir);
            string cache = Path.Combine(UpdatesDir, "latest.json"), etagFile = Path.Combine(UpdatesDir, "latest.etag"), stamp = Path.Combine(UpdatesDir, "last-check.txt"), limit = Path.Combine(UpdatesDir, "rate-limit.txt");
            DateTime last = ReadUtc(stamp), waitUntil = ReadUtc(limit);
            bool cached = File.Exists(cache);
            if (DateTime.UtcNow < waitUntil && !TestFeed)
            {
                if (cached) Evaluate(File.ReadAllText(cache), null);
                else { updateError = "GitHub asked to wait until " + waitUntil.ToLocalTime().ToString("HH:mm", CultureInfo.InvariantCulture) + " before the next check."; FillUpdatesCard(); }
                return;
            }
            if (!force && cached && DateTime.UtcNow - last < CheckEvery && !TestFeed) { Evaluate(File.ReadAllText(cache), null); return; }

            updateBusy = true;
            updateError = null;
            FillUpdatesCard("Checking for updates…");
            string feed = Feed, etag = File.Exists(etagFile) && cached ? File.ReadAllText(etagFile).Trim() : null;
            Task.Factory.StartNew(() =>
            {
                try
                {
                    ServicePointManager.SecurityProtocol |= SecurityProtocolType.Tls12;
                    var req = (HttpWebRequest)WebRequest.Create(feed);
                    req.UserAgent = "OffRecordLauncher/" + AppVersion;
                    req.Accept = "application/vnd.github+json";
                    req.Headers["X-GitHub-Api-Version"] = "2022-11-28";
                    req.Timeout = 20000;
                    req.ReadWriteTimeout = 20000;
                    if (etag != null) req.Headers[HttpRequestHeader.IfNoneMatch] = etag;
                    try
                    {
                        using (var resp = (HttpWebResponse)req.GetResponse())
                        using (var rd = new StreamReader(resp.GetResponseStream(), Encoding.UTF8))
                        {
                            string body = rd.ReadToEnd();
                            File.WriteAllText(cache, body);
                            string tag = resp.Headers[HttpResponseHeader.ETag];
                            if (tag != null) File.WriteAllText(etagFile, tag); else if (File.Exists(etagFile)) File.Delete(etagFile);
                            WriteUtc(stamp, DateTime.UtcNow);
                            return new[] { body, null };
                        }
                    }
                    catch (WebException we)
                    {
                        var r = we.Response as HttpWebResponse;
                        if (r == null) return new[] { null, "GitHub could not be reached (" + we.Status + ")." };
                        using (r)
                        {
                            int code = (int)r.StatusCode;
                            if (code == 304 && cached) { WriteUtc(stamp, DateTime.UtcNow); return new[] { File.ReadAllText(cache), null }; }
                            if (code == 404) { WriteUtc(stamp, DateTime.UtcNow); return new[] { null, "No release is published yet." }; }
                            if (code == 403 || code == 429)
                            {
                                // Rate limited: wait for the reset GitHub names (or an hour), then ask again.
                                DateTime until = DateTime.UtcNow.AddHours(1);
                                long reset;
                                if (long.TryParse(r.Headers["X-RateLimit-Reset"], NumberStyles.None, CultureInfo.InvariantCulture, out reset)) until = new DateTime(1970, 1, 1, 0, 0, 0, DateTimeKind.Utc).AddSeconds(reset).AddMinutes(1);
                                int retry;
                                if (int.TryParse(r.Headers["Retry-After"], NumberStyles.None, CultureInfo.InvariantCulture, out retry)) until = DateTime.UtcNow.AddSeconds(retry + 5);
                                WriteUtc(limit, until);
                                return new[] { cached ? File.ReadAllText(cache) : null, cached ? null : "GitHub asked the launcher to wait before checking again." };
                            }
                            return new[] { null, "GitHub answered " + code + "." };
                        }
                    }
                }
                catch (Exception e) { return new[] { null, "The check failed: " + e.Message }; }
            }).ContinueWith(t => Dispatcher.BeginInvoke(new Action(delegate
            {
                updateBusy = false;
                var res = t.Result;
                UpdateLog("check " + feed + ": " + (res[1] ?? "ok"));
                if (res[0] != null) Evaluate(res[0], res[1]);
                else { updateError = res[1]; latestRelease = null; FillUpdatesCard(); TestOutcome("check-failed", res[1]); }
            })));
        }

        void Evaluate(string json, string note)
        {
            updateError = note;
            latestRelease = null;
            try
            {
                var r = ReleaseInfo.Parse(json);
                if (ReleaseVersion.Compare(r.Version, InstalledRelease) > 0) latestRelease = r;
            }
            catch (Exception e) { updateError = "The release could not be read: " + e.Message; }
            FillUpdatesCard();
            if (latestRelease == null) { TestOutcome("up-to-date", updateError); return; }
            if (opts.UpdateNowAndExit && TestFeed) UpdateNow();
        }

        static DateTime ReadUtc(string f)
        {
            try { long t; if (File.Exists(f) && long.TryParse(File.ReadAllText(f).Trim(), out t)) return new DateTime(t, DateTimeKind.Utc); } catch { }
            return DateTime.MinValue;
        }
        static void WriteUtc(string f, DateTime t) { try { File.WriteAllText(f, t.Ticks.ToString(CultureInfo.InvariantCulture)); } catch { } }

        bool LaterFor(string version)
        {
            string v = PrefValue("update_later");
            if (v == null) return false;
            var parts = v.Split(' ');
            long t;
            return parts.Length == 2 && parts[0] == version && long.TryParse(parts[1], out t) && DateTime.UtcNow < new DateTime(t, DateTimeKind.Utc);
        }

        // ---------------------------------------------------------------- the card on Home

        /// Home's Updates card: this copy's version and, when GitHub has a newer release, its notes with
        /// Update now and Later. progress: a line shown instead of the buttons while something runs.
        void FillUpdatesCard(string progress = null)
        {
            if (notesList == null) return;
            notesList.Children.Clear();
            string installed = InstalledRelease, md5 = Md5Full(LarpExePath);
            string have = (installed == "0" ? "Off Record" : "Off Record " + installed) + "  ·  launcher " + AppVersion + (md5 != null ? "  ·  build " + Short(md5) : "");
            var r = latestRelease;
            bool later = r != null && LaterFor(r.Version);
            if (updateBadge != null) updateBadge.Visibility = r != null && !later && progress == null ? Visibility.Visible : Visibility.Collapsed;

            if (r == null)
            {
                notesHead.Text = have;
                notesHead.Foreground = Brush("Text");
                string line = progress ?? updateError ?? (File.Exists(Path.Combine(UpdatesDir, "last-check.txt"))
                    ? "Up to date. Checked " + Ago(ReadUtc(Path.Combine(UpdatesDir, "last-check.txt"))) + "."
                    : AutoCheckOn ? "Not checked yet." : "The automatic check is off.");
                notesList.Children.Add(Text(line, Fs("TypeCaption"), Brush(updateError != null && progress == null ? "Warn" : "Muted")));
            }
            else
            {
                notesHead.Text = "Off Record " + r.Version + " is available";
                notesHead.Foreground = Brush("Accent");
                string size = r.ZipSize > 0 ? "  ·  " + (r.ZipSize / 1048576.0).ToString("0", CultureInfo.InvariantCulture) + " MB download" : "";
                DateTime pub;
                string when = DateTime.TryParse(r.Published, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal, out pub) ? "  ·  published " + pub.ToLocalTime().ToString("d MMM", CultureInfo.InvariantCulture) : "";
                notesList.Children.Add(Text("You have " + (installed == "0" ? "an earlier version" : installed) + size + when, Fs("TypeCaption"), Brush("Muted")));
                string notes = r.PlainNotes(14);
                if (notes.Length > 0)
                {
                    var nt = new TextBlock { Text = notes, TextWrapping = TextWrapping.Wrap, FontSize = Fs("TypeCaption"), Foreground = Brush("Text"), LineHeight = 18 };
                    notesList.Children.Add(new Border { Margin = new Thickness(0, 10, 0, 0), Padding = new Thickness(12, 10, 12, 10), CornerRadius = Rad("RadiusControl"), Background = Brush("Picked"), Child = new ScrollViewer { MaxHeight = 150, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, Content = nt } });
                }
                if (progress != null) notesList.Children.Add(Text(progress, Fs("TypeCaption"), Brush("Accent")));
                else
                {
                    if (updateError != null) notesList.Children.Add(Text(updateError, Fs("TypeCaption"), Brush("Warn")));
                    var row = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 12, 0, 0) };
                    var now = new Button { Style = StyleOf("Primary"), Content = IconLabel("\uE896", "Update now", 7), Padding = new Thickness(14, 0, 16, 0), Height = 34, ToolTip = Tip("Downloads " + r.ZipName + " from GitHub, checks its signature, then closes the launcher, swaps its files and opens the new one. Your settings, saves, mods and shader cache stay as they are. If the new launcher does not start, the previous version is put back.") };
                    now.Click += delegate { UpdateNow(); };
                    row.Children.Add(now);
                    if (!later)
                    {
                        var lat = new Button { Content = "Later", Height = 34, Padding = new Thickness(14, 0, 14, 0), Margin = new Thickness(8, 0, 0, 0), ToolTip = Tip("Hides the dot for a day. The update stays here.") };
                        lat.Click += delegate { SetPref("update_later", r.Version + " " + DateTime.UtcNow.AddDays(1).Ticks.ToString(CultureInfo.InvariantCulture)); FillUpdatesCard(); };
                        row.Children.Add(lat);
                    }
                    notesList.Children.Add(row);
                    notesList.Children.Add(Text("Your settings, saves, mods and shader cache are not touched. The game must be closed.", Fs("TypeCaption"), Brush("Muted")));
                }
                ((FrameworkElement)notesList.Children[notesList.Children.Count - 1]).Margin = new Thickness(0, 8, 0, 0);
            }

            // Check now, the release page, the automatic check.
            var links = new WrapPanel { Margin = new Thickness(-8, 6, 0, 0) };
            var check = new Button { Style = StyleOf("Link"), Content = IconLabel("\uE72C", "Check now", 7), IsEnabled = progress == null && !updateBusy, ToolTip = Tip("Asks GitHub for the latest release now.") };
            check.Click += delegate { CheckForUpdate(true); };
            links.Children.Add(check);
            var page = new Button { Style = StyleOf("Link"), Content = IconLabel("\uE774", "Release page", 7), ToolTip = Tip(ReleasesUrl + " in your browser.") };
            page.Click += delegate { OpenReleases(); };
            links.Children.Add(page);
            notesList.Children.Add(links);
            var auto = new CheckBox { Style = StyleOf("Switch"), IsChecked = AutoCheckOn, Content = "Check when the launcher starts", Margin = new Thickness(0, 6, 0, 0), ToolTip = Tip("At start and every three hours while the launcher is open, never while the game runs, the launcher asks GitHub for the latest Off Record release. It downloads nothing until you press Update now.") };
            auto.Checked += delegate { SetPref("update_check", "1"); };
            auto.Unchecked += delegate { SetPref("update_check", "0"); };
            notesList.Children.Add(auto);
        }

        static string Ago(DateTime utc)
        {
            if (utc == DateTime.MinValue) return "never";
            var d = DateTime.UtcNow - utc;
            if (d.TotalMinutes < 2) return "just now";
            if (d.TotalHours < 1) return (int)d.TotalMinutes + " minutes ago";
            if (d.TotalHours < 2) return "an hour ago";
            if (d.TotalDays < 1) return (int)d.TotalHours + " hours ago";
            return utc.ToLocalTime().ToString("d MMM, HH:mm", CultureInfo.InvariantCulture);
        }

        // ---------------------------------------------------------------- Update now

        void UpdateNow()
        {
            var r = latestRelease;
            if (r == null || updateBusy) return;
            if (gameRunning || launching || IsGameRunning() || warmProc != null) { SetStatus("Close the game (and let any pre-compile finish) before updating.", "warn"); return; }
            if (r.ZipUrl == null || r.SigUrl == null) { updateError = "This release has no signed launcher package, so it cannot be installed from here. Get it from the release page."; FillUpdatesCard(); TestOutcome("refused", updateError); return; }
            if (AnyDirty() && !Save()) return;
            updateBusy = true;
            string installed = InstalledRelease, dl = Path.Combine(UpdatesDir, "download"), stage = Path.Combine(UpdatesDir, "staged");
            var key = TrustedKey;
            bool test = TestFeed;
            FillUpdatesCard("Downloading…");
            UpdateLog("update " + installed + " -> " + r.Version + " from " + r.ZipUrl);
            var progress = new Action<long>(n => Dispatcher.BeginInvoke(new Action(delegate { FillUpdatesCard("Downloading " + (n / 1048576.0).ToString("0", CultureInfo.InvariantCulture) + (r.ZipSize > 0 ? " of " + (r.ZipSize / 1048576.0).ToString("0", CultureInfo.InvariantCulture) : "") + " MB…"); }), DispatcherPriority.Background));
            Task.Factory.StartNew(() =>
            {
                try
                {
                    if (Directory.Exists(dl)) Directory.Delete(dl, true);
                    Directory.CreateDirectory(dl);
                    string sigPath = Path.Combine(dl, r.ZipName + ".sig"), zipPath = Path.Combine(dl, r.ZipName);
                    Fetch(r.SigUrl, sigPath, 64 * 1024, test, null);
                    var st = UpdateStatement.Parse(File.ReadAllText(sigPath, Encoding.UTF8));
                    if (st.Size > MaxDownload) return "the signed size is larger than the launcher accepts";
                    Fetch(r.ZipUrl, zipPath, st.Size, test, progress);
                    Dispatcher.BeginInvoke(new Action(delegate { FillUpdatesCard("Checking the signature…"); }));
                    string why = UpdateCore.CheckDownload(st, key, zipPath, r.ZipName, r.Version, installed);
                    if (why != null) return why;
                    UpdateCore.Unpack(zipPath, stage, 4 * MaxDownload);
                    // The helper: a copy of this launcher outside the files it replaces.
                    string helperDir = Path.Combine(UpdatesDir, "helper"), helper = Path.Combine(helperDir, "off-record-update.exe");
                    Directory.CreateDirectory(helperDir);
                    File.Copy(Process.GetCurrentProcess().MainModule.FileName, helper, true);
                    var args = new List<string> { "--apply-update", stage, "--root", root, "--update-from", installed, "--update-to", r.Version, "--wait-pid", Process.GetCurrentProcess().Id.ToString(CultureInfo.InvariantCulture) };
                    if (test) args.Add("--update-test");
                    Process.Start(new ProcessStartInfo(helper, string.Join(" ", args.Select(Quote))) { UseShellExecute = false, WorkingDirectory = helperDir });
                    return null;
                }
                catch (Exception e) { return e.Message; }
            }).ContinueWith(t => Dispatcher.BeginInvoke(new Action(delegate
            {
                updateBusy = false;
                if (t.Result != null)
                {
                    UpdateLog("refused: " + t.Result);
                    try { if (Directory.Exists(dl)) Directory.Delete(dl, true); if (Directory.Exists(stage)) Directory.Delete(stage, true); } catch { }
                    updateError = "Not installed: " + t.Result + ". Nothing was changed.";
                    FillUpdatesCard();
                    SetStatus("The update was not installed: " + t.Result + ".", "warn");
                    TestOutcome("refused", t.Result);
                    return;
                }
                FillUpdatesCard("Closing to update. The launcher opens again in a moment.");
                closingForUpdate = true;
                var c = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(600) };
                c.Tick += delegate { c.Stop(); Close(); };
                c.Start();
            })));
        }

        static string Quote(string a) { return "\"" + a.Replace("\"", "") + "\""; }

        /// Downloads url to path, at most max bytes (exactly max when exact). Only https from GitHub, except a test
        /// feed on loopback.
        static void Fetch(string url, string path, long max, bool test, Action<long> progress)
        {
            Uri u;
            if (!Uri.TryCreate(url, UriKind.Absolute, out u)) throw new InvalidDataException("a bad download address");
            bool ok = test ? u.Scheme == "http" && (u.Host == "127.0.0.1" || u.Host == "localhost") : u.Scheme == "https" && u.Host == "github.com";
            if (!ok) throw new InvalidDataException("a download address outside GitHub: " + u.Host);
            var req = (HttpWebRequest)WebRequest.Create(u);
            req.UserAgent = "OffRecordLauncher";
            req.Accept = "application/octet-stream";
            req.Timeout = 30000;
            req.ReadWriteTimeout = 60000;
            using (var resp = (HttpWebResponse)req.GetResponse())
            {
                if (!test && resp.ResponseUri.Scheme != "https") throw new InvalidDataException("the download was redirected away from https");
                using (var s = resp.GetResponseStream())
                using (var f = new FileStream(path + ".part", FileMode.Create, FileAccess.Write))
                {
                    var buf = new byte[1 << 16];
                    long total = 0, shown = 0;
                    int n;
                    while ((n = s.Read(buf, 0, buf.Length)) > 0)
                    {
                        total += n;
                        if (total > max) throw new InvalidDataException("the download is larger than its signature says");
                        f.Write(buf, 0, n);
                        if (progress != null && total - shown > (4 << 20)) { shown = total; progress(total); }
                    }
                }
            }
            if (File.Exists(path)) File.Delete(path);
            File.Move(path + ".part", path);
        }

        /// Tests (--update-now-and-exit with a loopback feed): the outcome in updates\test-outcome.txt, then close.
        void TestOutcome(string state, string detail)
        {
            if (!(opts.UpdateNowAndExit && TestFeed)) return;
            try { File.WriteAllText(Path.Combine(UpdatesDir, "test-outcome.txt"), state + "\n" + (detail ?? "") + "\n"); } catch { }
            closingForUpdate = true;
            Close();
        }
    }

    /// The helper (off-record-update.exe, a copy of the launcher run with --apply-update): waits for the launcher to
    /// close, swaps the files, starts the new launcher and waits for its check-in, else puts the old files back.
    static class UpdateHelper
    {
        /// A Windows program: "MZ", then "PE\0\0" where the header says.
        static bool LooksLikeProgram(string path)
        {
            try
            {
                var b = new byte[4096];
                int n;
                using (var f = File.OpenRead(path)) n = f.Read(b, 0, b.Length);
                if (n < 64 || b[0] != (byte)'M' || b[1] != (byte)'Z') return false;
                int pe = BitConverter.ToInt32(b, 0x3C);
                return pe > 0 && pe + 4 <= n && b[pe] == (byte)'P' && b[pe + 1] == (byte)'E' && b[pe + 2] == 0 && b[pe + 3] == 0;
            }
            catch { return false; }
        }

        public static int Run(Options o)
        {
            string root = Path.GetFullPath(o.Root);
            string dir = Path.Combine(root, "updates"), log = Path.Combine(dir, "update.log"), result = Path.Combine(dir, "result.txt");
            Action<string> say = line => { try { File.AppendAllText(log, DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + "  helper: " + line + "\r\n"); } catch { } };
            string launcher = Path.Combine(root, "off-record-launcher.exe");
            try
            {
                string stage = Path.GetFullPath(o.ApplyUpdate);
                if (!stage.StartsWith(dir + "\\", StringComparison.OrdinalIgnoreCase)) throw new InvalidOperationException("the staged files are not in the install's updates folder");
                if (!ReleaseVersion.IsValid(o.UpdateTo) || (o.UpdateFrom != "0" && !ReleaseVersion.IsValid(o.UpdateFrom))) throw new InvalidOperationException("bad versions");
                if (o.WaitPid > 0)
                {
                    try { using (var p = Process.GetProcessById(o.WaitPid)) if (!p.WaitForExit(60000)) throw new InvalidOperationException("the launcher did not close"); }
                    catch (ArgumentException) { }   // already gone
                }
                Thread.Sleep(300);
                foreach (var name in new[] { "off-record", "larp", "larp-diag" })
                {
                    var ps = Process.GetProcessesByName(name);
                    bool any = ps.Length > 0;
                    foreach (var p in ps) p.Dispose();
                    if (any) throw new InvalidOperationException("the game is running");
                }
                string token = Guid.NewGuid().ToString("N"), checkIn = Path.Combine(dir, "checkin-" + token + ".txt");
                say("applying " + o.UpdateFrom + " -> " + o.UpdateTo);
                string outcome = UpdateCore.Apply(root, stage, o.UpdateFrom, o.UpdateTo, () =>
                {
                    var args = "--update-check-in \"" + checkIn + "\"" + (o.UpdateTest ? " --exit-after-check-in" : "");
                    if (!LooksLikeProgram(launcher)) { say("the new launcher is not a Windows program"); return false; }
                    // Started on its own thread with a time limit: a start that Windows holds up (an error box for a
                    // file it cannot run) must not keep the old version from coming back.
                    Process started = null;
                    Exception startError = null;
                    var starter = new Thread(() =>
                    {
                        try { started = Process.Start(new ProcessStartInfo(launcher, args) { UseShellExecute = false, WorkingDirectory = root }); }
                        catch (Exception e) { startError = e; }
                    }) { IsBackground = true };
                    starter.Start();
                    if (!starter.Join(30000)) { say("the new launcher did not start within 30 s"); return false; }
                    if (startError != null || started == null) { say("the new launcher could not start: " + (startError != null ? startError.Message : "no process")); return false; }
                    using (var p = started)
                    {
                        var until = DateTime.UtcNow.AddSeconds(60);
                        while (DateTime.UtcNow < until)
                        {
                            if (File.Exists(checkIn)) { say("new launcher checked in"); return true; }
                            if (p.HasExited) { say("new launcher exited with " + p.ExitCode + " before its window"); return false; }
                            Thread.Sleep(250);
                        }
                        say("new launcher did not check in within 60 s");
                        try { p.Kill(); p.WaitForExit(5000); } catch { }
                        return false;
                    }
                }, say);
                try { if (File.Exists(checkIn)) File.Delete(checkIn); } catch { }
                if (outcome == null)
                {
                    File.WriteAllText(result, "ok " + o.UpdateTo + "\n");
                    say("done");
                    try { Directory.Delete(stage, true); Directory.Delete(Path.Combine(dir, "download"), true); } catch { }
                    return 0;
                }
                say(outcome);
                File.WriteAllText(result, "failed " + o.UpdateTo + "\n" + outcome + "\n");
            }
            catch (Exception e)
            {
                say("stopped: " + e.Message);
                try { File.WriteAllText(result, "failed " + o.UpdateTo + "\n" + e.Message + "\n"); } catch { }
            }
            // The old launcher (put back, or never replaced) opens again and shows what happened.
            try { Process.Start(new ProcessStartInfo(launcher, o.UpdateTest ? "--exit-after-check-in --update-check-in \"" + Path.Combine(dir, "checkin-rolled-back.txt") + "\"" : "") { UseShellExecute = false, WorkingDirectory = root }).Dispose(); } catch { }
            return 1;
        }
    }
}
