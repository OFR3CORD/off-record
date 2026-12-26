// Off Record launcher: the Benchmark page. One button runs the layer's built-in benchmark
// (LARP_BENCH=city: from the start screens the game flies a fixed route over the city by itself,
// measures every frame, logs a summary and closes), then shows the result: average fps, the 1 % and
// 10 % lows, the worst frame, hitches and a frame-time chart from the per-frame record
// (LARP_BENCH_CSV). Past results stay in benchmarks\ to compare, and one can be copied as text or
// saved and copied as a picture, for a performance report.
//
// It changes nothing of the player's: the run uses the saved settings as they are (unsaved changes
// must be saved or reverted first), and settings.ini, options.ini and the saves folder are copied
// before the run and put back afterwards when the run changed them (what the run left is kept beside
// the copy). The clock is fixed at 13:00 (LARP_BENCH_CLOCK) so runs on any save compare.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        string BenchDir { get { return System.IO.Path.Combine(root, "benchmarks"); } }
        const int BenchKept = 30;           // results kept (the oldest go)
        const int BenchSaveCopiesKept = 3;  // the saves copies of the newest runs; older runs keep only their result

        /// One benchmark run in flight: where its files go and what was copied before it.
        sealed class BenchRun
        {
            public string Dir, Csv, Setup, Build, Log;
            public DateTime When;
            public string SettingsPath, SavesPath;
            public bool HadSettings, HadOptions, HadSaves;
            /// A fresh install's run: the game's first start, which lists its shaders. Not measured: the pre-compile
            /// and the measured run follow by themselves (FinishBench).
            public bool FirstStart;
        }

        /// A result as benchmarks\<time>\result.txt keeps it.
        sealed class BenchResult
        {
            public string Dir, Status, Why, Setup, Build, Gpu, Cpu;
            public DateTime When;
            public double Fps, Median, Low10, Low1, P99, Worst;
            public int Over50, Over100, Frames;
            public List<string> Parts = new List<string>();
            public bool Ok { get { return Status == "ok" && Frames > 0; } }
        }

        BenchRun benchRun;
        StackPanel benchHistory, benchLatest;
        Button benchButton;
        TextBlock benchSetupLine;
        BenchResult benchShown;

        static readonly Regex MeasureText = new Regex(@"fps ([\d.]+), median ([\d.]+) ms, low 10% ([\d.]+) fps, low 1% ([\d.]+) fps, p99 ([\d.]+) ms, worst ([\d.]+) ms, over 50 ms (\d+), over 100 ms (\d+), frames (\d+)");

        // =====================================================================================
        //  The page
        // =====================================================================================

        StackPanel BuildBenchPage()
        {
            var page = new StackPanel();
            var card = Card();
            var body = new Grid { Margin = new Thickness(20, 18, 20, 18) };
            body.ColumnDefinitions.Add(new ColumnDefinition());
            body.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var left = new StackPanel { Margin = new Thickness(0, 0, 20, 0) };
            left.Children.Add(new TextBlock { Text = "Run the benchmark", FontSize = Fs("TypeTitle"), FontWeight = FontWeights.SemiBold });
            left.Children.Add(Text("About five minutes; the first time takes 20-30 minutes on a fast PC, longer on a slower one, while the game makes its shaders. The game starts, flies a fixed route over the city by itself and closes; leave the mouse, keyboard and controller alone meanwhile. Your settings and saves are put back exactly as they were.", Fs("TypeCaption"), Brush("Muted")));
            ((TextBlock)left.Children[1]).Margin = new Thickness(0, 6, 0, 0);
            benchSetupLine = new TextBlock { FontSize = Fs("TypeCaption"), Foreground = Brush("Dim"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 8, 0, 0) };
            left.Children.Add(benchSetupLine);
            body.Children.Add(left);
            benchButton = new Button { Style = StyleOf("Primary"), Height = Fs("ControlHeight") + 8, MinWidth = 190, VerticalAlignment = VerticalAlignment.Center, Content = IconLabel("\uEC4A", "Run benchmark", 9) };
            foreach (var t in ((StackPanel)benchButton.Content).Children.OfType<TextBlock>()) t.Foreground = Brush("OnAccent");
            benchButton.Click += delegate { StartBench(false); };
            Grid.SetColumn(benchButton, 1);
            body.Children.Add(benchButton);
            ((StackPanel)card.Child).Children.Add(body);
            page.Children.Add(card);

            page.Children.Add(GroupTitle("Result"));
            benchLatest = new StackPanel();
            page.Children.Add(benchLatest);

            page.Children.Add(GroupTitle("Earlier results"));
            var hc = Card();
            benchHistory = new StackPanel();
            ((StackPanel)hc.Child).Children.Add(benchHistory);
            page.Children.Add(hc);
            return page;
        }

        /// The page follows the files: the setup a run would use, the newest (or picked) result, the list.
        void FillBench()
        {
            if (benchLatest == null) return;
            benchSetupLine.Text = "This run: " + BenchSetup() + ".";
            var all = BenchResults();
            if (benchShown == null || !all.Any(r => r.Dir == benchShown.Dir)) benchShown = all.FirstOrDefault();
            benchLatest.Children.Clear();
            if (benchShown == null)
            {
                var empty = Card();
                var sp = new StackPanel { Margin = new Thickness(20, 18, 20, 18) };
                sp.Children.Add(Text("No result yet. Run the benchmark once: its average, its lows and a chart of every frame show here, and each run is kept to compare with the next.", Fs("TypeBody"), Brush("Muted")));
                ((StackPanel)empty.Child).Children.Add(sp);
                benchLatest.Children.Add(empty);
            }
            else benchLatest.Children.Add(BenchResultCard(benchShown, all.FirstOrDefault(r => r.Ok && r.When < benchShown.When)));
            benchHistory.Children.Clear();
            if (all.Count == 0)
                benchHistory.Children.Add(new TextBlock { Text = "None yet.", FontSize = Fs("TypeCaption"), Foreground = Brush("Dim"), Margin = new Thickness(20, 14, 20, 14) });
            foreach (var r in all) benchHistory.Children.Add(BenchHistoryRow(r));
        }

        /// The result: the figures, the chart, and copy / save / folder.
        FrameworkElement BenchResultCard(BenchResult r, BenchResult before)
        {
            var card = Card();
            var sp = new StackPanel { Margin = new Thickness(20, 18, 20, 18) };
            var head = new Grid();
            head.ColumnDefinitions.Add(new ColumnDefinition());
            head.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var ht = new StackPanel();
            ht.Children.Add(new TextBlock { Text = r.When.ToString("d MMM yyyy, HH:mm", CultureInfo.InvariantCulture), FontSize = Fs("TypeTitle"), FontWeight = FontWeights.SemiBold });
            ht.Children.Add(new TextBlock { Text = r.Setup + (r.Build != null ? "  ·  build " + r.Build : ""), FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 4, 0, 0) });
            head.Children.Add(ht);
            var pill = Pill(r.Ok ? "MEASURED" : "FAILED", r.Ok ? "ok" : "bad");
            pill.VerticalAlignment = VerticalAlignment.Top;
            Grid.SetColumn(pill, 1);
            head.Children.Add(pill);
            sp.Children.Add(head);

            if (!r.Ok)
            {
                var why = Text(BenchFailText(r), Fs("TypeBody"), Brush("Text"));
                why.Margin = new Thickness(0, 14, 0, 0);
                sp.Children.Add(why);
            }
            else
            {
                var figs = new UniformGrid { Columns = 4, Margin = new Thickness(0, 16, -12, 0) };
                figs.Children.Add(BenchFigure("Average", r.Fps.ToString("0.0", CultureInfo.InvariantCulture), "fps", before != null ? Delta(r.Fps, before.Fps) : null));
                figs.Children.Add(BenchFigure("1% low", r.Low1.ToString("0.0", CultureInfo.InvariantCulture), "fps", before != null ? Delta(r.Low1, before.Low1) : null));
                figs.Children.Add(BenchFigure("10% low", r.Low10.ToString("0.0", CultureInfo.InvariantCulture), "fps", before != null ? Delta(r.Low10, before.Low10) : null));
                figs.Children.Add(BenchFigure("Worst frame", r.Worst.ToString("0", CultureInfo.InvariantCulture), "ms", r.Over50 + " over 50 ms, " + r.Over100 + " over 100 ms"));
                sp.Children.Add(figs);
                var chart = BenchChart(r);
                if (chart != null) sp.Children.Add(chart);
                if (r.Parts.Count > 0)
                {
                    var parts = Text(string.Join("\n", r.Parts.Select(PartLine)), Fs("TypeCaption"), Brush("Dim"));
                    parts.Margin = new Thickness(0, 12, 0, 0);
                    sp.Children.Add(parts);
                }
                if (before != null)
                {
                    var cmp = Text("Compared with " + before.When.ToString("d MMM, HH:mm", CultureInfo.InvariantCulture) + (before.Setup != r.Setup ? " (other settings: " + before.Setup + ")" : " (same settings)") + ".", Fs("TypeCaption"), Brush("Dim"));
                    cmp.Margin = new Thickness(0, 8, 0, 0);
                    sp.Children.Add(cmp);
                }
            }

            var acts = new WrapPanel { Margin = new Thickness(0, 16, 0, 0) };
            if (r.Ok)
            {
                var copy = new Button { Content = IconLabel("\uE8C8", "Copy as text", 7), Margin = new Thickness(0, 0, 8, 0), ToolTip = Tip("The figures and the setup as a few lines, ready to paste in a performance report.") };
                copy.Click += delegate { try { Clipboard.SetText(BenchShareText(r)); SetStatus("Copied: paste it where you like.", "ok"); } catch (Exception e) { SetStatus("Not copied: " + e.Message, "bad"); } };
                acts.Children.Add(copy);
                var pic = new Button { Content = IconLabel("\uEB9F", "Copy as picture", 7), Margin = new Thickness(0, 0, 8, 0), ToolTip = Tip("Saves this card as result.png in the run's folder and copies the picture, ready to paste.") };
                pic.Click += delegate { BenchPicture(card, r); };
                acts.Children.Add(pic);
            }
            var folder = new Button { Content = IconLabel("\uE8B7", "Open folder", 7), ToolTip = Tip("The run's files: result.txt, the per-frame record (bench.csv) and the copies made before it.") };
            folder.Click += delegate { OpenPath(r.Dir, false); };
            acts.Children.Add(folder);
            sp.Children.Add(acts);
            ((StackPanel)card.Child).Children.Add(sp);
            return card;
        }

        static string PartLine(string part)
        {
            // "fast (5-74.2 s): fps 61.0, median ..., low 1% 40.2 fps, ..." -> "fast (5-74.2 s): 61.0 fps, 1% low 40.2 fps"
            int c = part.IndexOf(": ", StringComparison.Ordinal);
            var m = MeasureText.Match(part);
            if (c < 0 || !m.Success) return part;
            return "Route part " + part.Substring(0, c) + ": " + m.Groups[1].Value + " fps, 1% low " + m.Groups[4].Value + " fps, worst " + m.Groups[6].Value + " ms";
        }

        static string Delta(double now, double then)
        {
            if (then <= 0) return null;
            double d = (now - then) / then * 100;
            return (d >= 0 ? "+" : "−") + Math.Abs(d).ToString("0.0", CultureInfo.InvariantCulture) + " % on the last run";
        }

        FrameworkElement BenchFigure(string label, string value, string unit, string note)
        {
            var sp = new StackPanel { Margin = new Thickness(0, 0, 12, 0) };
            sp.Children.Add(new TextBlock { Text = label.ToUpperInvariant(), FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold, Foreground = Brush("Dim") });
            var v = new TextBlock { FontSize = Fs("TypeFigure"), FontWeight = FontWeights.SemiBold, Margin = new Thickness(0, 6, 0, 0) };
            v.Inlines.Add(new System.Windows.Documents.Run(value));
            v.Inlines.Add(new System.Windows.Documents.Run(" " + unit) { FontSize = Fs("TypeBody"), Foreground = Brush("Muted"), FontWeight = FontWeights.Normal });
            sp.Children.Add(v);
            if (note != null) sp.Children.Add(new TextBlock { Text = note, FontSize = Fs("TypeLabel"), Foreground = note.StartsWith("−", StringComparison.Ordinal) ? Brush("Warn") : Brush("Dim"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 2, 0, 0) });
            return sp;
        }

        /// Frame times over the route from bench.csv: the slowest frame of each slice, so a hitch shows, with
        /// lines at 60 and 30 fps. Null when the run has no record.
        FrameworkElement BenchChart(BenchResult r)
        {
            List<double> ms;
            try { ms = BenchFrameTimes(System.IO.Path.Combine(r.Dir, "bench.csv")); } catch { ms = null; }
            if (ms == null || ms.Count < 10) return null;
            var host = new Grid { Height = 150, Margin = new Thickness(0, 18, 0, 0), ClipToBounds = true };
            var canvas = new Canvas();
            host.Children.Add(new Border { Background = Brush("Field"), CornerRadius = Rad("RadiusControl") });
            host.Children.Add(canvas);
            double top = Math.Max(50, Math.Min(150, r.P99 * 1.6));
            Action draw = () =>
            {
                canvas.Children.Clear();
                double w = host.ActualWidth, h = host.ActualHeight;
                if (w < 20) return;
                foreach (var refMs in new[] { 1000.0 / 60, 1000.0 / 30 })
                {
                    if (refMs >= top) continue;
                    double y = h - refMs / top * (h - 8);
                    canvas.Children.Add(new Line { X1 = 0, X2 = w, Y1 = y, Y2 = y, Stroke = Brush("Line"), StrokeThickness = 1, StrokeDashArray = new DoubleCollection { 4, 4 } });
                    var lab = new TextBlock { Text = refMs < 20 ? "60 fps" : "30 fps", FontSize = Fs("TypeLabel"), Foreground = Brush("Dim") };
                    Canvas.SetLeft(lab, 8); Canvas.SetTop(lab, y - 16);
                    canvas.Children.Add(lab);
                }
                int buckets = Math.Max(1, Math.Min(ms.Count, (int)w));
                var line = new Polyline { Stroke = Brush("Accent"), StrokeThickness = 1.5, StrokeLineJoin = PenLineJoin.Round };
                for (int b = 0; b < buckets; b++)
                {
                    int from = b * ms.Count / buckets, to = Math.Max(from + 1, (b + 1) * ms.Count / buckets);
                    double worst = 0;
                    for (int i = from; i < to && i < ms.Count; i++) worst = Math.Max(worst, ms[i]);
                    double x = buckets == 1 ? 0 : b * (w - 1) / (buckets - 1);
                    line.Points.Add(new Point(x, h - Math.Min(worst, top) / top * (h - 8)));
                }
                canvas.Children.Add(line);
                var scale = new TextBlock { Text = "frame time, ms (top " + top.ToString("0", CultureInfo.InvariantCulture) + ")", FontSize = Fs("TypeLabel"), Foreground = Brush("Dim") };
                Canvas.SetRight(scale, 8); Canvas.SetTop(scale, 6);
                canvas.Children.Add(scale);
            };
            host.SizeChanged += delegate { draw(); };
            return host;
        }

        /// frame_ms of the rows flown on the route (tag_seg above 0), or of every row when there is no tag.
        static List<double> BenchFrameTimes(string csv)
        {
            if (!File.Exists(csv)) return null;
            var list = new List<double>();
            using (var rd = new StreamReader(csv))
            {
                string head = rd.ReadLine();
                if (head == null) return null;
                var cols = head.Split(',').Select(c => c.Trim()).ToList();
                int fi = cols.IndexOf("frame_ms"), si = cols.IndexOf("tag_seg");
                if (fi < 0) return null;
                string l;
                while ((l = rd.ReadLine()) != null)
                {
                    var f = l.Split(',');
                    if (f.Length <= fi) continue;
                    if (si >= 0 && (f.Length <= si || f[si].Trim().Length == 0 || f[si].Trim() == "0")) continue;
                    double v;
                    if (double.TryParse(f[fi], NumberStyles.Float, CultureInfo.InvariantCulture, out v) && v > 0) list.Add(v);
                }
            }
            return list;
        }

        FrameworkElement BenchHistoryRow(BenchResult r)
        {
            var b = new Button { Style = StyleOf("Row"), ToolTip = Tip("Show this result") };
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(150) });
            g.ColumnDefinitions.Add(new ColumnDefinition());
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var when = new TextBlock { Text = r.When.ToString("d MMM, HH:mm", CultureInfo.InvariantCulture), FontSize = Fs("TypeBody"), FontWeight = r == benchShown || (benchShown != null && r.Dir == benchShown.Dir) ? FontWeights.SemiBold : FontWeights.Normal };
            g.Children.Add(when);
            var setup = new TextBlock { Text = r.Setup, FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), TextTrimming = TextTrimming.CharacterEllipsis, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 12, 0) };
            Grid.SetColumn(setup, 1);
            g.Children.Add(setup);
            var fig = new TextBlock { Text = r.Ok ? r.Fps.ToString("0.0", CultureInfo.InvariantCulture) + " fps  ·  1% low " + r.Low1.ToString("0.0", CultureInfo.InvariantCulture) : "failed", FontSize = Fs("TypeBody"), Foreground = r.Ok ? Brush("Text") : Brush("Bad"), VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(fig, 2);
            g.Children.Add(fig);
            b.Content = g;
            b.Click += delegate { benchShown = r; FillBench(); };
            return b;
        }

        // =====================================================================================
        //  Running it
        // =====================================================================================

        /// The settings a run uses, in a line: what the results are compared by.
        string BenchSetup()
        {
            Func<string, string> cur = k => { Item it; return byKey.TryGetValue(k, out it) && !string.IsNullOrEmpty(it.Current) ? it.Current : null; };
            var parts = new List<string>();
            string res = cur("@resolution");
            parts.Add(res != null && res != "default" ? res : "game's own resolution");
            string up = cur("upscaler");
            if (up != null && up != "off" && up != "default")
            {
                string mode = cur("upscaler_mode");
                parts.Add(up.ToUpperInvariant() + (mode != null && mode != "default" ? " " + Pretty("", mode) : ""));
            }
            else parts.Add("no upscaler");
            string fg = cur("frame_generation");
            if (fg != null && fg != "off" && fg != "default") parts.Add("frame generation " + fg);
            string fr = cur("@frame_rate");
            if (fr != null && fr != "default") parts.Add("cap " + fr);
            parts.Add(seriesS != null && seriesS.IsChecked == true ? "Series S" : "Series X");
            return string.Join(", ", parts);
        }

        /// A story save in the saves folder: a SARC* folder with a file in it (the profile's Player~ folder alone is
        /// not one; a start that never reached the story leaves only empty folders).
        bool HasStorySave()
        {
            try
            {
                if (!Directory.Exists(SavesDir)) return false;
                return Directory.EnumerateDirectories(SavesDir, "SARC*", SearchOption.AllDirectories)
                    .Any(d => Directory.EnumerateFiles(d, "*", SearchOption.AllDirectories).Any());
            }
            catch { return false; }
        }

        /// The Benchmark button: checks, a pre-compile first when one is due, the copies, then the run.
        void StartBench(bool unattended)
        {
            if (benchRun != null || launching || IsGameRunning()) { SetStatus("The game is running: the benchmark starts once it has closed.", "warn"); return; }
            if (!GameFolderOk(gameDirCurrent)) { SelectPage("game"); SetStatus("Choose your game folder first (the one with the game's MicrosoftGame.config).", "bad"); return; }
            if (!File.Exists(LarpExePath)) { SetStatus(ExeName + " is missing in bin\\: the package is incomplete. Repair it on Help and logs.", "bad"); return; }
            if (AnyDirty()) { SetStatus("Save or revert your changes first: the benchmark measures your saved settings and changes none of them.", "warn"); return; }
            // The route starts from the newest story save (the layer's bench run loads it): with none, the game waits
            // on its start menu until the run gives up (exit 4), pre-compiled or not. A click cannot
            // make a save, so the benchmark asks for one first.
            if (!HasStorySave()) { SetStatus("The benchmark needs a saved game: it loads your newest save and flies from there. Play until the story has saved once, then run it.", "warn"); return; }
            // A fresh install has no shader list for the pre-compile to read: only the game's first start writes it.
            // So the click runs three steps: that first start (as a run, so it closes by itself), the pre-compile,
            // then the measured run.
            bool firstStart = warmProc == null && !HasPipelineList();
            if (!firstStart && (warmProc != null || PrecompileNeeded()))
            {
                // Shaders compiled in the world would be measured as hitches: the pre-compile first, then the run.
                playAfterWarm = 3;
                if (warmProc == null) TogglePrecompile();
                SetStatus("Pre-compiling shaders first; the benchmark starts by itself when it is done.", "info");
                return;
            }
            if (!unattended)
            {
                var ok = MessageBox.Show(this, firstStart
                    ? "The game has not run in this install yet, so the first benchmark runs in three steps, all by itself:\n\n1. The game starts once and makes its shaders (20-30 minutes the first time on a fast PC, longer on a slower one), then flies the route and closes; that run is not kept.\n2. The launcher pre-compiles those shaders (minutes, once; the progress shows on Home).\n3. The game starts again and flies a fixed route over the city (about five minutes), then closes.\n\nLeave the mouse, keyboard and controller alone until the end. Your settings and saves are put back as they were."
                    : "The game starts and flies a fixed route over the city by itself, for about five minutes, then closes; the first time takes 20-30 minutes on a fast PC, longer on a slower one, while the game makes its shaders.\n\nLeave the mouse, keyboard and controller alone until it has closed. Your settings and saves are put back as they were.",
                    "Run the benchmark", MessageBoxButton.OKCancel, MessageBoxImage.Information, MessageBoxResult.OK);
                if (ok != MessageBoxResult.OK) return;
            }
            var b = new BenchRun { When = DateTime.Now, Setup = BenchSetup(), FirstStart = firstStart };
            string md5 = Md5Full(LarpExePath);
            b.Build = md5 != null ? Short(md5) : null;
            b.Dir = System.IO.Path.Combine(BenchDir, b.When.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture));
            b.Csv = System.IO.Path.Combine(b.Dir, "bench.csv");
            b.SettingsPath = FindSettings();
            b.SavesPath = SavesDir;
            try
            {
                Directory.CreateDirectory(b.Dir);
                string before = System.IO.Path.Combine(b.Dir, "before");
                Directory.CreateDirectory(before);
                if (b.HadSettings = File.Exists(b.SettingsPath)) File.Copy(b.SettingsPath, System.IO.Path.Combine(before, "settings.ini"), true);
                if (b.HadOptions = File.Exists(OptionsPath)) File.Copy(OptionsPath, System.IO.Path.Combine(before, "options.ini"), true);
                if (b.HadSaves = Directory.Exists(b.SavesPath))
                {
                    CopyDir(b.SavesPath, System.IO.Path.Combine(before, "saves"));
                    if (Signature(System.IO.Path.Combine(before, "saves")) != Signature(b.SavesPath)) throw new IOException("the copy of the saves is not complete");
                }
                WriteBenchResult(b, "running", null, new List<string>());
            }
            catch (Exception e)
            {
                SetStatus("The benchmark did not start: the copies before it failed (" + e.Message + "). Nothing was changed.", "bad");
                return;
            }
            benchRun = b;
            SetStatus(firstStart ? "Benchmark, step 1 of 3: the game starts once to list its shaders. Leave the controls alone." : "Benchmark: starting the game. Leave the controls alone until it closes.", "info");
            Play(true);
            if (!launching)
            {
                // Play refused (it said why on the status line): nothing ran, nothing to put back.
                benchRun = null;
                try { Directory.Delete(b.Dir, true); } catch { }
            }
        }

        /// At start: a run the launcher did not see end (it was closed or the PC went off meanwhile) gets
        /// its copies put back, once the game is closed.
        void RecoverBench()
        {
            if (IsGameRunning()) return;
            try
            {
                if (!Directory.Exists(BenchDir)) return;
                foreach (var d in Directory.GetDirectories(BenchDir))
                {
                    var r = ReadBenchResult(d);
                    if (r == null || r.Status != "running") continue;
                    string before = System.IO.Path.Combine(d, "before");
                    var b = new BenchRun { Dir = d, When = r.When, Setup = r.Setup, Build = r.Build, Csv = System.IO.Path.Combine(d, "bench.csv"), SettingsPath = FindSettings(), SavesPath = SavesDir,
                        HadSettings = File.Exists(System.IO.Path.Combine(before, "settings.ini")), HadOptions = File.Exists(System.IO.Path.Combine(before, "options.ini")), HadSaves = Directory.Exists(System.IO.Path.Combine(before, "saves")) };
                    FinishBench(b, -1, "the launcher closed before the run ended");
                }
            }
            catch { }
        }

        /// The run's switches, added to the start's plan (Play, off the window's thread).
        static void BenchEnv(BenchRun b, StartPlan plan)
        {
            plan.Env["LARP_BENCH"] = "city";
            plan.Env["LARP_BENCH_CSV"] = b.Csv;
            plan.Env["LARP_BENCH_CLOCK"] = "13:00";
            b.Log = plan.Log;
            plan.Said.Add("benchmark: the city route (LARP_BENCH=city, clock 13:00), record " + b.Csv);
        }

        /// After the run: the copies back where the run changed them, the summary read from the log, the page.
        void FinishBench(BenchRun b, int code, string cut = null)
        {
            var notes = new List<string>();
            string before = System.IO.Path.Combine(b.Dir, "before"), after = System.IO.Path.Combine(b.Dir, "after");
            try
            {
                PutBack(System.IO.Path.Combine(before, "settings.ini"), b.SettingsPath, b.HadSettings, System.IO.Path.Combine(after, "settings.ini"), notes);
                PutBack(System.IO.Path.Combine(before, "options.ini"), OptionsPath, b.HadOptions, System.IO.Path.Combine(after, "options.ini"), notes);
                if (b.HadSaves)
                {
                    string copy = System.IO.Path.Combine(before, "saves");
                    if (!Directory.Exists(b.SavesPath) || Signature(b.SavesPath) != Signature(copy))
                    {
                        Directory.CreateDirectory(after);
                        if (Directory.Exists(b.SavesPath)) Directory.Move(b.SavesPath, System.IO.Path.Combine(after, "saves"));
                        CopyDir(copy, b.SavesPath);
                        if (Signature(b.SavesPath) != Signature(copy)) throw new IOException("the saves put back do not match the copy in " + copy);
                        notes.Add("saves put back");
                    }
                }
            }
            catch (Exception e)
            {
                SetStatus("The benchmark could not put everything back: " + e.Message + ". The copies are in " + b.Dir + "\\before.", "bad");
                notes.Add("NOT PUT BACK: " + e.Message);
            }
            var lines = new List<string>();
            string status = "failed", why = null;
            try
            {
                if (b.Log != null && File.Exists(b.Log))
                    foreach (string l in File.ReadLines(b.Log))
                    {
                        int i = l.IndexOf("BENCH RESULT ", StringComparison.Ordinal);
                        if (i >= 0) { lines.Add(l.Substring(i + 13).Trim()); continue; }
                        if (l.Contains("BENCH DONE ok")) status = "ok";
                        i = l.IndexOf("BENCH FAILED ", StringComparison.Ordinal);
                        if (i >= 0) why = l.Substring(i + 13).Trim();
                    }
            }
            catch { }
            if (cut != null) { status = "failed"; why = cut; }
            if (b.FirstStart && cut == null && HasPipelineList() && !notes.Any(n => n.StartsWith("NOT PUT BACK", StringComparison.Ordinal)))
            {
                // Step 1 of 3 done: the shaders are listed. Its record is not a measurement (it ran while they were
                // compiled), so it goes; steps 2 and 3 run by themselves (the pre-compile's end starts the run).
                try { Directory.Delete(b.Dir, true); } catch { }
                benchShown = null;
                FillBench();
                playAfterWarm = 3;
                if (warmProc == null) TogglePrecompile();
                if (warmProc != null) { SetStatus("Benchmark, step 2 of 3: pre-compiling the game's shaders. The route flies by itself after.", "info"); return; }
                playAfterWarm = 0;
                why = "the shaders were listed, but the pre-compile did not start";
            }
            if (status != "ok" && why == null) why = code == 0 ? "the game closed before the route was flown" : code == 4 ? "the world was not shown in time" : "the game ended with code " + ExitCodeText(code);
            WriteBenchResult(b, status, why, lines, notes);
            PruneBench();
            benchShown = null;
            FillBench();
            if (cut == null) SelectPage("bench");
            var r = ReadBenchResult(b.Dir);
            if (r != null && r.Ok) SetStatus("Benchmark done: " + r.Fps.ToString("0.0", CultureInfo.InvariantCulture) + " fps average, 1% low " + r.Low1.ToString("0.0", CultureInfo.InvariantCulture) + " fps." + (notes.Count > 0 ? " Your " + string.Join(" and ", notes) + "." : ""), "ok");
            else SetStatus("The benchmark did not finish: " + why + ".", "warn");
            if (opts.BenchResult != null)
            {
                try { File.Copy(System.IO.Path.Combine(b.Dir, "result.txt"), opts.BenchResult, true); } catch { }
                Close();
            }
        }

        static void PutBack(string copy, string live, bool had, string keepAs, List<string> notes)
        {
            if (!had)
            {
                // The run made it (settings.ini at a first start): it is the layer's own default, left in place.
                return;
            }
            if (File.Exists(live) && File.ReadAllBytes(live).SequenceEqual(File.ReadAllBytes(copy))) return;
            Directory.CreateDirectory(System.IO.Path.GetDirectoryName(keepAs));
            if (File.Exists(live)) File.Copy(live, keepAs, true);
            File.Copy(copy, live, true);
            notes.Add(System.IO.Path.GetFileName(live) + " put back");
        }

        void WriteBenchResult(BenchRun b, string status, string why, List<string> lines, List<string> notes = null)
        {
            var sb = new StringBuilder();
            sb.AppendLine("when = " + b.When.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture));
            sb.AppendLine("status = " + status);
            if (why != null) sb.AppendLine("why = " + why);
            sb.AppendLine("setup = " + b.Setup);
            if (b.Build != null) sb.AppendLine("build = " + b.Build);
            try { var g = GpuLines().FirstOrDefault(); if (g != null) sb.AppendLine("gpu = " + g); } catch { }
            try { sb.AppendLine("cpu = " + CpuName()); } catch { }
            foreach (string l in lines) sb.AppendLine((l.StartsWith("all: ", StringComparison.Ordinal) ? "all = " + l.Substring(5) : "part = " + l));
            if (notes != null && notes.Count > 0) sb.AppendLine("put back = " + string.Join(", ", notes));
            File.WriteAllText(System.IO.Path.Combine(b.Dir, "result.txt"), sb.ToString(), new UTF8Encoding(false));
        }

        static string CpuName()
        {
            using (var k = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\CentralProcessor\0"))
                return k != null ? ((k.GetValue("ProcessorNameString") as string) ?? "").Trim() : "";
        }

        static BenchResult ReadBenchResult(string dir)
        {
            string f = System.IO.Path.Combine(dir, "result.txt");
            if (!File.Exists(f)) return null;
            var r = new BenchResult { Dir = dir, Status = "failed" };
            foreach (string l in File.ReadAllLines(f))
            {
                int eq = l.IndexOf(" = ", StringComparison.Ordinal);
                if (eq < 0) continue;
                string k = l.Substring(0, eq), v = l.Substring(eq + 3);
                switch (k)
                {
                    case "when": DateTime.TryParseExact(v, "yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture, DateTimeStyles.None, out r.When); break;
                    case "status": r.Status = v; break;
                    case "why": r.Why = v; break;
                    case "setup": r.Setup = v; break;
                    case "build": r.Build = v; break;
                    case "gpu": r.Gpu = v; break;
                    case "cpu": r.Cpu = v; break;
                    case "part": r.Parts.Add(v); break;
                    case "all":
                        var m = MeasureText.Match(v);
                        if (m.Success)
                        {
                            Func<int, double> d = i => double.Parse(m.Groups[i].Value, CultureInfo.InvariantCulture);
                            r.Fps = d(1); r.Median = d(2); r.Low10 = d(3); r.Low1 = d(4); r.P99 = d(5); r.Worst = d(6);
                            r.Over50 = (int)d(7); r.Over100 = (int)d(8); r.Frames = (int)d(9);
                        }
                        break;
                }
            }
            return r;
        }

        List<BenchResult> BenchResults()
        {
            var list = new List<BenchResult>();
            try
            {
                if (!Directory.Exists(BenchDir)) return list;
                foreach (var d in Directory.GetDirectories(BenchDir))
                {
                    if (benchRun != null && string.Equals(d, benchRun.Dir, StringComparison.OrdinalIgnoreCase)) continue;
                    var r = ReadBenchResult(d);
                    if (r != null && r.Status != "running") list.Add(r);
                }
            }
            catch { }
            return list.OrderByDescending(r => r.When).ToList();
        }

        /// Keeps the newest results, and the before/after copies of the newest few runs only.
        void PruneBench()
        {
            var all = BenchResults();
            for (int i = 0; i < all.Count; i++)
            {
                try
                {
                    if (i >= BenchKept) { Directory.Delete(all[i].Dir, true); continue; }
                    if (i >= BenchSaveCopiesKept)
                        foreach (string sub in new[] { "before", "after" })
                        {
                            string p = System.IO.Path.Combine(all[i].Dir, sub);
                            if (Directory.Exists(p)) Directory.Delete(p, true);
                        }
                }
                catch { }
            }
        }

        static string BenchFailText(BenchResult r)
        {
            string why = r.Why ?? "no summary in the log";
            return "Not measured: " + why + ". Run it again with the game's window in front and the controls left alone; if it fails again, Zip logs on Help and logs packs the run's log for a report.";
        }

        string BenchShareText(BenchResult r)
        {
            var ci = CultureInfo.InvariantCulture;
            var sb = new StringBuilder();
            sb.AppendLine(AppName + " benchmark, " + r.When.ToString("d MMM yyyy", ci) + (r.Build != null ? ", build " + r.Build : ""));
            sb.AppendLine("Average " + r.Fps.ToString("0.0", ci) + " fps | 1% low " + r.Low1.ToString("0.0", ci) + " fps | 10% low " + r.Low10.ToString("0.0", ci) + " fps | worst frame " + r.Worst.ToString("0", ci) + " ms | hitches over 50 ms: " + r.Over50);
            sb.AppendLine("Settings: " + r.Setup);
            if (!string.IsNullOrEmpty(r.Gpu) || !string.IsNullOrEmpty(r.Cpu)) sb.AppendLine("PC: " + string.Join(", ", new[] { r.Gpu, r.Cpu }.Where(s => !string.IsNullOrEmpty(s))));
            return sb.ToString().TrimEnd();
        }

        void BenchPicture(FrameworkElement card, BenchResult r)
        {
            try
            {
                var src = PresentationSource.FromVisual(card);
                double scale = 2;
                int w = (int)Math.Ceiling(card.ActualWidth * scale), h = (int)Math.Ceiling(card.ActualHeight * scale);
                var bmp = new RenderTargetBitmap(w, h, 96 * scale, 96 * scale, PixelFormats.Pbgra32);
                var dv = new DrawingVisual();
                using (var dc = dv.RenderOpen())
                {
                    dc.DrawRectangle(Brush("Bg"), null, new Rect(0, 0, card.ActualWidth, card.ActualHeight));
                    dc.DrawRectangle(new VisualBrush(card), null, new Rect(0, 0, card.ActualWidth, card.ActualHeight));
                }
                bmp.Render(dv);
                string png = System.IO.Path.Combine(r.Dir, "result.png");
                using (var fs = File.Create(png))
                {
                    var enc = new PngBitmapEncoder();
                    enc.Frames.Add(BitmapFrame.Create(bmp));
                    enc.Save(fs);
                }
                Clipboard.SetImage(bmp);
                SetStatus("Picture copied, and saved as result.png in the run's folder.", "ok");
            }
            catch (Exception e) { SetStatus("No picture: " + e.Message, "bad"); }
        }
    }
}
