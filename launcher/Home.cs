// Off Record launcher: the look, Home and Help.
// - The window: Windows 11's Mica behind it (DwmSetWindowAttribute DWMWA_SYSTEMBACKDROP_TYPE); on Windows 10, or
//   when that fails, the dark colours as before.
// - Motion: the nav indicator slides to the chosen page (120 ms), a page's cards fade in, a slow light drifts
//   behind the hero. All of it off when Windows' animation effects are off.
// - Home: the hero (the Off Record logo), Play, the console, the pre-compile; the last session's numbers;
//   updates (a link to the GitHub releases page, nothing downloaded); the checks; Zip logs after a crash.
// - Help and logs: the last session, the kept runs, Zip logs, the folders, about Off Record.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using System.Windows.Threading;
using Microsoft.Win32;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        internal const string AppName = "Off Record";
        /// The release page; the update check (Updates.cs) reads the same project's latest release through the API.
        internal const string ReleasesUrl = "https://github.com/OFR3CORD/off-record/releases";
        /// The version the launcher was built as (build.ps1 -Version, as yyyy.MM.dd-HHmm).
        internal static readonly string AppVersion = ReadAppVersion();

        static string ReadAppVersion()
        {
            try
            {
                var a = (AssemblyInformationalVersionAttribute)Attribute.GetCustomAttribute(typeof(MainWindow).Assembly, typeof(AssemblyInformationalVersionAttribute));
                if (a != null && !string.IsNullOrEmpty(a.InformationalVersion)) return a.InformationalVersion;
            }
            catch { }
            return "unknown";
        }

        // =====================================================================================
        //  Icon and Mica
        // =====================================================================================

        static BitmapFrame[] iconFrames;

        /// The Off Record icon (app.ico, made by build.ps1 from the logo), the frame nearest to size; null when it is missing.
        internal static ImageSource AppIcon(int size)
        {
            try
            {
                if (iconFrames == null)
                {
                    using (var s = Assembly.GetExecutingAssembly().GetManifestResourceStream("app.ico"))
                    {
                        if (s == null) return null;
                        var ms = new MemoryStream();
                        s.CopyTo(ms);
                        ms.Position = 0;
                        var dec = new IconBitmapDecoder(ms, BitmapCreateOptions.PreservePixelFormat, BitmapCacheOption.OnLoad);
                        iconFrames = dec.Frames.ToArray();
                    }
                }
                BitmapFrame best = null;
                foreach (var f in iconFrames)
                    if (best == null || Math.Abs(f.PixelWidth - size) < Math.Abs(best.PixelWidth - size)) best = f;
                return best;
            }
            catch { return null; }
        }

        [StructLayout(LayoutKind.Sequential)]
        struct Margins { public int Left, Right, Top, Bottom; }

        [DllImport("dwmapi.dll")]
        static extern int DwmExtendFrameIntoClientArea(IntPtr hwnd, ref Margins m);

        /// Mica needs Windows 11 22H2 (build 22621) or newer, and no high contrast.
        static bool MicaPossible()
        {
            try
            {
                if (SystemParameters.HighContrast) return false;
                using (var k = Registry.LocalMachine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion"))
                {
                    int b;
                    return k != null && int.TryParse(k.GetValue("CurrentBuildNumber") as string, NumberStyles.Integer, CultureInfo.InvariantCulture, out b) && b >= 22621;
                }
            }
            catch { return false; }
        }

        /// Mica behind the whole window, the dark title bar; false when Windows refused (the caller goes opaque).
        bool EnableMica()
        {
            try
            {
                IntPtr h = new WindowInteropHelper(this).Handle;
                var src = HwndSource.FromHwnd(h);
                if (src == null || src.CompositionTarget == null) return false;
                int on = 1;
                DwmSetWindowAttribute(h, 20, ref on, 4);             // immersive dark mode
                var m = new Margins { Left = -1, Right = -1, Top = -1, Bottom = -1 };
                if (DwmExtendFrameIntoClientArea(h, ref m) != 0) return false;
                int type = 2;                                         // DWMSBT_MAINWINDOW: Mica
                if (DwmSetWindowAttribute(h, 38, ref type, 4) != 0) return false;
                src.CompositionTarget.BackgroundColor = Colors.Transparent;
                return true;
            }
            catch { return false; }
        }

        void SideAndContentOpaque()
        {
            if (footerBorder != null) footerBorder.Background = Brush("Side");
            if (shellContent != null) shellContent.Background = Brushes.Transparent;
        }

        // =====================================================================================
        //  Motion
        // =====================================================================================

        /// Windows' "Animation effects" (Settings > Accessibility > Visual effects) and a card that draws them.
        static bool AnimationsOn { get { return SystemParameters.ClientAreaAnimation && (RenderCapability.Tier >> 16) > 0; } }

        /// The page's cards come in one after another: 200 ms each, 28 ms apart, from 10 px lower.
        static void FadeIn(Panel page)
        {
            if (page == null || !AnimationsOn) return;
            int i = 0;
            foreach (UIElement c in page.Children)
            {
                if (c.Visibility != Visibility.Visible) continue;
                if (i >= 14) break;
                var delay = TimeSpan.FromMilliseconds(Fs("MotionStagger") * i);
                var end = delay + Ms("MotionPage");
                var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
                var op = new DoubleAnimationUsingKeyFrames();
                op.KeyFrames.Add(new DiscreteDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.Zero)));
                op.KeyFrames.Add(new DiscreteDoubleKeyFrame(0, KeyTime.FromTimeSpan(delay)));
                op.KeyFrames.Add(new EasingDoubleKeyFrame(1, KeyTime.FromTimeSpan(end), ease));
                c.BeginAnimation(UIElement.OpacityProperty, op);
                var tt = c.RenderTransform as TranslateTransform;
                if (tt == null && (c.RenderTransform == null || c.RenderTransform == Transform.Identity)) { tt = new TranslateTransform(); c.RenderTransform = tt; }
                if (tt != null)
                {
                    var mv = new DoubleAnimationUsingKeyFrames();
                    mv.KeyFrames.Add(new DiscreteDoubleKeyFrame(10, KeyTime.FromTimeSpan(TimeSpan.Zero)));
                    mv.KeyFrames.Add(new DiscreteDoubleKeyFrame(10, KeyTime.FromTimeSpan(delay)));
                    mv.KeyFrames.Add(new EasingDoubleKeyFrame(0, KeyTime.FromTimeSpan(end), ease));
                    tt.BeginAnimation(TranslateTransform.YProperty, mv);
                }
                i++;
            }
        }

        // =====================================================================================
        //  Small parts
        // =====================================================================================

        /// A small rounded label: works, conflict, later... Colour only says the state.
        internal static Border Pill(string text, string kind)
        {
            string fg = kind == "ok" ? "Good" : kind == "warn" ? "Warn" : kind == "bad" ? "Bad" : kind == "accent" ? "Accent" : "Muted";
            string bg = kind == "ok" ? "GoodBg" : kind == "warn" ? "WarnBg" : kind == "bad" ? "BadBg" : kind == "accent" ? "WarnBg" : "InfoBg";
            var b = new Border { Background = kind == "accent" ? Brush("AccentBg") : Brush(bg), CornerRadius = Rad("RadiusPill"), Padding = new Thickness(8, 2, 8, 3), VerticalAlignment = VerticalAlignment.Center, HorizontalAlignment = HorizontalAlignment.Left };
            b.Child = new TextBlock { Text = text, FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold, Foreground = Brush(fg) };
            return b;
        }

        /// A glass card: a faint white wash, a fine edge, a light along its top.
        static Grid GlassCard(UIElement child, Thickness padding)
        {
            var g = new Grid();
            g.Children.Add(new Border { Background = Brush("Glass"), BorderBrush = Brush("GlassLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusCard"), Padding = padding, Child = child });
            g.Children.Add(new Border { Height = 1, Background = Brush("GlassTop"), VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(18, 0.5, 18, 0), IsHitTestVisible = false });
            return g;
        }

        static BitmapSource LoadPicture(string path, int decodeWidth)
        {
            try
            {
                if (path == null || !File.Exists(path)) return null;
                var bi = new BitmapImage();
                bi.BeginInit();
                bi.CacheOption = BitmapCacheOption.OnLoad;              // the file is not held open
                bi.CreateOptions = BitmapCreateOptions.IgnoreColorProfile;
                if (decodeWidth > 0) bi.DecodePixelWidth = decodeWidth;
                bi.UriSource = new Uri(path, UriKind.Absolute);
                bi.EndInit();
                bi.Freeze();
                return bi;
            }
            catch { return null; }
        }


        // =====================================================================================
        //  Home
        // =====================================================================================

        sealed class StatCard { public FrameworkElement Root; public TextBlock Value, Note; public Ellipse Dot; }

        StatCard statFps, statLows, statMemory, statShaders;
        Border heroPicture, crashCard, healthCard, guideCard;
        UniformGrid guideSteps;
        Ellipse healthDot;
        TextBlock healthLine, healthDetail;
        Image heroLogo;
        TextBlock heroTitle, heroLine, crashText, checksOk, modsSummary, notesHead;
        StackPanel notesList;
        Button playNoMods, crashNoMods;

        StackPanel BuildHomePage()
        {
            var page = new StackPanel();

            // ---------- hero ----------
            var hero = new Grid { MinHeight = 330, ClipToBounds = true };
            heroPicture = new Border { CornerRadius = Rad("RadiusHero"), Background = Brush("Brand"), Opacity = 0.9 };
            hero.Children.Add(heroPicture);
            var shade = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(1, 0) };
            shade.GradientStops.Add(new GradientStop(Col("C.Surface", 0xF2), 0));
            shade.GradientStops.Add(new GradientStop(Col("C.Surface", 0xC8), 0.48));
            shade.GradientStops.Add(new GradientStop(Col("C.Surface", 0x38), 1));
            hero.Children.Add(new Border { CornerRadius = Rad("RadiusHero"), Background = shade });
            hero.Children.Add(HeroLight());
            LivingHero(hero);   // Looks.cs: the installed game's art, graded by the time of day
            hero.Children.Add(new Border { CornerRadius = Rad("RadiusHero"), BorderBrush = Brush("GlassLine"), BorderThickness = new Thickness(1), IsHitTestVisible = false });
            hero.SizeChanged += delegate { hero.Clip = new RectangleGeometry(new Rect(0, 0, hero.ActualWidth, hero.ActualHeight), 18, 18); };

            var body = heroBody = new StackPanel { Margin = new Thickness(36, 30, 36, 28), HorizontalAlignment = HorizontalAlignment.Left, MaxWidth = 640 };
            heroLogo = new Image { Height = 74, HorizontalAlignment = HorizontalAlignment.Left, Stretch = Stretch.Uniform, Source = LogoPicture(), Margin = new Thickness(-6, 0, 0, 6) };
            RenderOptions.SetBitmapScalingMode(heroLogo, BitmapScalingMode.HighQuality);
            body.Children.Add(heroLogo);
            heroTitle = new TextBlock { Text = "Off Record", FontSize = Fs("TypeHero"), FontWeight = FontWeights.Black, Margin = new Thickness(0, -4, 0, 0) };
            body.Children.Add(heroTitle);
            heroLine = new TextBlock { FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), Margin = new Thickness(2, 6, 0, 22), TextWrapping = TextWrapping.Wrap };
            body.Children.Add(heroLine);

            var actions = new WrapPanel();
            playButton.Height = 56;
            playButton.Margin = new Thickness(0, 0, 14, 10);
            actions.Children.Add(playButton);
            precompileButton.Margin = new Thickness(0, 6, 10, 10);
            precompileButton.VerticalAlignment = VerticalAlignment.Top;
            actions.Children.Add(precompileButton);
            playNoMods = new Button { Style = StyleOf("Link"), Content = IconLabel("", "Play without mods", 7), Margin = new Thickness(0, 10, 0, 10), VerticalAlignment = VerticalAlignment.Top, Visibility = Visibility.Collapsed, ToolTip = Tip("Starts the game as it comes: no shader packs and no key profile from Mods, this time only. The mods stay as they are set.") };
            playNoMods.Click += delegate { Play(true); };
            actions.Children.Add(playNoMods);
            body.Children.Add(actions);

            var consoleRow = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 6, 0, 0) };
            consoleRow.Children.Add(new TextBlock { Text = "CONSOLE", FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold, Foreground = Brush("Dim"), VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(2, 0, 12, 0) });
            consoleSeg.Width = 210;
            consoleRow.Children.Add(consoleSeg);
            introSwitch.Margin = new Thickness(22, 0, 0, 0);
            consoleRow.Children.Add(introSwitch);
            body.Children.Add(consoleRow);
            precompileBar.Width = 420;
            precompileBar.HorizontalAlignment = HorizontalAlignment.Left;
            body.Children.Add(precompileBar);
            precompileText.Margin = new Thickness(2, 10, 0, 0);
            body.Children.Add(precompileText);
            hero.Children.Add(body);
            page.Children.Add(hero);

            // ---------- after a crash: Zip logs ----------
            crashCard = new Border { Background = Brush("BadBg"), BorderBrush = Brush("BadLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusCard"), Padding = new Thickness(18, 14, 18, 14), Margin = new Thickness(0, 16, 0, 0), Visibility = Visibility.Collapsed };
            var cg = new Grid();
            cg.ColumnDefinitions.Add(new ColumnDefinition());
            cg.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var cl = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            cl.Children.Add(Glyph("", Fs("IconBody"), Brush("Bad")));
            crashText = new TextBlock { FontSize = Fs("TypeBody"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(12, 0, 16, 0), VerticalAlignment = VerticalAlignment.Center, MaxWidth = 620 };
            cl.Children.Add(crashText);
            cg.Children.Add(cl);
            var cb = new StackPanel { Orientation = Orientation.Horizontal };
            crashNoMods = new Button { Content = IconLabel("", "Play without mods", 7), Margin = new Thickness(0, 0, 8, 0), Visibility = Visibility.Collapsed };
            crashNoMods.Click += delegate { Play(true); };
            cb.Children.Add(crashNoMods);
            var crashSend = new Button { Content = IconLabel("", "Zip logs", 7), ToolTip = Tip("Packs that run\'s log, the crash notes and your settings into one zip on this PC, for a bug report. Nothing is sent anywhere.") };
            crashSend.Click += delegate { ZipLogs(null, RunLogs().FirstOrDefault(), lastCrashNote); };
            cb.Children.Add(crashSend);
            Grid.SetColumn(cb, 1);
            cg.Children.Add(cb);
            crashCard.Child = cg;
            page.Children.Add(crashCard);

            // ---------- get started: what to do next, until the first run ----------
            guideCard = Card();
            var gp = new StackPanel { Margin = new Thickness(20, 16, 20, 18) };
            gp.Children.Add(new TextBlock { Text = "GET STARTED", FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold, Foreground = Brush("Dim") });
            guideSteps = new UniformGrid { Columns = 3, Margin = new Thickness(0, 12, -16, 0) };
            gp.Children.Add(guideSteps);
            ((StackPanel)guideCard.Child).Children.Add(gp);
            guideCard.Margin = new Thickness(0, 16, 0, 0);
            page.Children.Add(guideCard);

            // ---------- the last session's numbers ----------
            var stats = new UniformGrid { Columns = 4, Margin = new Thickness(0, 16, -12, 0) };
            statFps = MakeStat("", "Frame rate");
            statLows = MakeStat("", "1% lows");
            statMemory = MakeStat("", "Card memory");
            statShaders = MakeStat("", "Shaders");
            foreach (var st in new[] { statFps, statLows, statMemory, statShaders }) stats.Children.Add(st.Root);
            page.Children.Add(stats);

            // ---------- the last run's health, in plain words (Runs.cs HealthOf) ----------
            healthCard = Card();
            healthCard.Margin = new Thickness(0, 12, 0, 0);
            healthCard.Cursor = System.Windows.Input.Cursors.Hand;
            healthCard.ToolTip = Tip("Read from logs\\play.log after the game closed. Click to open the logs folder.");
            healthCard.MouseLeftButtonUp += delegate { OpenPath(System.IO.Path.Combine(root, "logs"), false); };
            var hg = new Grid { Margin = new Thickness(18, 14, 16, 14) };
            hg.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            hg.ColumnDefinitions.Add(new ColumnDefinition());
            hg.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            healthDot = new Ellipse { Width = 10, Height = 10, Fill = Brush("Dim"), VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(0, 5, 14, 0) };
            hg.Children.Add(healthDot);
            var ht = new StackPanel();
            healthLine = Text("Last run: none yet.", 13.5, null, FontWeights.SemiBold);
            healthDetail = Text("", Fs("TypeCaption"), Brush("Muted"));
            healthDetail.Margin = new Thickness(0, 4, 0, 0);
            healthDetail.LineHeight = 17;
            ht.Children.Add(healthLine);
            ht.Children.Add(healthDetail);
            Grid.SetColumn(ht, 1);
            hg.Children.Add(ht);
            var hb = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(12, 0, 0, 0) };
            var hLogs = new Button { Content = IconLabel("", "Logs", 7), Margin = new Thickness(0, 0, 8, 0) };
            hLogs.Click += delegate { OpenPath(System.IO.Path.Combine(root, "logs"), false); };
            hb.Children.Add(hLogs);
            var hSend = new Button { Content = IconLabel("", "Zip logs", 7), ToolTip = Tip("Packs the last run\'s log, the crash notes and your settings into one zip on this PC, for a bug report. Nothing is sent anywhere.") };
            hSend.Click += delegate { ZipLogs(null); };
            hb.Children.Add(hSend);
            Grid.SetColumn(hb, 2);
            hg.Children.Add(hb);
            ((StackPanel)healthCard.Child).Children.Add(hg);
            page.Children.Add(healthCard);

            // ---------- What's new | Checks and mods ----------
            var cols = new Grid { Margin = new Thickness(0, 4, 0, 0) };
            cols.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1.45, GridUnitType.Star) });
            cols.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(16) });
            cols.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            var left = new StackPanel();
            left.Children.Add(GroupTitle("Updates"));
            var notesCard = Card();
            var nb = new StackPanel { Margin = new Thickness(20, 16, 20, 14) };
            notesHead = Text("", 13.5, null, FontWeights.SemiBold);
            nb.Children.Add(notesHead);
            notesList = new StackPanel { Margin = new Thickness(0, 12, 0, 0) };
            nb.Children.Add(notesList);
            ((StackPanel)notesCard.Child).Children.Add(nb);
            left.Children.Add(notesCard);
            cols.Children.Add(left);

            var right = new StackPanel();
            right.Children.Add(GroupTitle("Checks before Play"));
            var checksCard = Card();
            var kb = new StackPanel { Margin = new Thickness(20, 14, 20, 16) };
            checksText.Margin = new Thickness(0);
            checksText.FontSize = Fs("TypeCaption");
            checksText.LineHeight = 18;
            kb.Children.Add(checksText);
            checksOk = new TextBlock { Text = "✔  Nothing to warn about: disk space, the game's folder and the card's memory are fine.", Foreground = Brush("Good"), FontSize = Fs("TypeCaption"), TextWrapping = TextWrapping.Wrap, LineHeight = 18 };
            kb.Children.Add(checksOk);
            ((StackPanel)checksCard.Child).Children.Add(kb);
            right.Children.Add(checksCard);
            right.Children.Add(GroupTitle("Mods"));
            var modsCard = Card();
            var mg = new Grid { Margin = new Thickness(20, 14, 16, 14) };
            mg.ColumnDefinitions.Add(new ColumnDefinition());
            mg.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            modsSummary = Text("", Fs("TypeCaption"), Brush("Muted"));
            modsSummary.VerticalAlignment = VerticalAlignment.Center;
            mg.Children.Add(modsSummary);
            var toMods = new Button { Content = IconLabel("", "Mods", 7), Margin = new Thickness(12, 0, 0, 0) };
            toMods.Click += delegate { SelectPage("mods"); };
            Grid.SetColumn(toMods, 1);
            mg.Children.Add(toMods);
            ((StackPanel)modsCard.Child).Children.Add(mg);
            right.Children.Add(modsCard);
            Grid.SetColumn(right, 2);
            cols.Children.Add(right);
            page.Children.Add(cols);

            ShowHomeStats(null);
            return page;
        }

        /// The slow light behind the hero: two soft sunset glows drifting across it (one full pass in 18 s).
        UIElement HeroLight()
        {
            var canvas = new Canvas { IsHitTestVisible = false, ClipToBounds = true };
            Func<Color, double, double, double, double, Ellipse> glow = (c, size, x, y, secs) =>
            {
                var rg = new RadialGradientBrush();
                rg.GradientStops.Add(new GradientStop(c, 0));
                rg.GradientStops.Add(new GradientStop(Color.FromArgb(0, c.R, c.G, c.B), 1));
                var e = new Ellipse { Width = size, Height = size, Fill = rg };
                Canvas.SetLeft(e, x);
                Canvas.SetTop(e, y);
                var tt = new TranslateTransform();
                e.RenderTransform = tt;
                if (AnimationsOn)
                {
                    tt.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(-140, 220, TimeSpan.FromSeconds(secs)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut } });
                    tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(-30, 40, TimeSpan.FromSeconds(secs * 0.7)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut } });
                }
                canvas.Children.Add(e);
                return e;
            };
            glow(Col("C.Accent", 0x48), 560, 380, -180, 18);
            glow(Col("C.AccentDeep", 0x30), 460, 640, 40, 23);
            glow(Col("C.Indigo", 0x26), 420, 120, 120, 27);
            return canvas;
        }

        StatCard MakeStat(string glyph, string label)
        {
            var c = new StatCard();
            var sp = new StackPanel();
            var top = new Grid();
            top.ColumnDefinitions.Add(new ColumnDefinition());
            top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var lab = IconLabel(glyph, label.ToUpperInvariant(), 8);
            foreach (TextBlock t in lab.Children) { t.Foreground = Brush("Muted"); t.FontSize = t == lab.Children[0] ? 12 : 10.5; t.FontWeight = FontWeights.SemiBold; }
            top.Children.Add(lab);
            c.Dot = new Ellipse { Width = 8, Height = 8, Fill = Brush("Dim"), VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(c.Dot, 1);
            top.Children.Add(c.Dot);
            sp.Children.Add(top);
            c.Value = new TextBlock { Text = "–", FontSize = Fs("TypeFigure"), FontWeight = FontWeights.SemiBold, Margin = new Thickness(0, 10, 0, 2) };
            sp.Children.Add(c.Value);
            c.Note = new TextBlock { FontSize = Fs("TypeLabel"), Foreground = Brush("Dim"), TextWrapping = TextWrapping.Wrap, LineHeight = 16, TextTrimming = TextTrimming.CharacterEllipsis, MaxHeight = 34 };
            sp.Children.Add(c.Note);
            var card = GlassCard(sp, new Thickness(18, 16, 18, 16));
            card.Margin = new Thickness(0, 0, 12, 0);
            c.Root = card;
            return c;
        }

        static void SetStat(StatCard c, string value, string note, string state)
        {
            if (c == null) return;
            c.Value.Text = value;
            c.Note.Text = note;
            c.Dot.Fill = Brush(state == "ok" ? "Good" : state == "warn" ? "Warn" : state == "bad" ? "Bad" : "Dim");
        }

        string lastCrashNote;

        /// The last session's numbers on Home (from Runs.cs ShowSession); null: no session read yet.
        void ShowHomeStats(SessionSummary s)
        {
            if (statFps == null) return;
            ShowHealth(s);
            var ci = CultureInfo.InvariantCulture;
            if (s == null || (!s.HasTimes && s.FpsSeconds == 0))
            {
                SetStat(statFps, "–", "Play once: the numbers come from the last session's log.", "");
                SetStat(statLows, "–", "The slowest hundredth of frames, as a rate.", "");
                SetStat(statMemory, "–", "The most the card held for the game.", "");
                crashCard.Visibility = Visibility.Collapsed;
                return;
            }
            string when = s.HasTimes ? s.Start.ToString("d MMM", ci) : "last session";
            bool capped = s.TargetFps > 0;
            SetStat(statFps, s.FpsSeconds > 0 ? s.AvgFps.ToString("0.0", ci) : "–",
                (capped ? "Average, cap " + s.TargetFps : "Average") + " · " + when,
                s.FpsSeconds == 0 ? "" : !capped || s.AvgFps >= s.TargetFps * 0.9 ? "ok" : "warn");
            SetStat(statLows, s.Low1Fps > 0 ? s.Low1Fps.ToString("0.0", ci) : "–",
                s.Windows > 0 ? s.Hitches + (s.Hitches == 1 ? " hitch" : " hitches") + " over 100 ms" + (s.LongestMs > 0 ? ", longest " + s.LongestMs.ToString("0", ci) + " ms" : "") : "1% lows, as a rate",
                s.Low1Fps <= 0 ? "" : s.Hitches > 10 || (capped && s.Low1Fps < s.TargetFps * 0.5) ? "warn" : "ok");
            SetStat(statMemory, s.PeakCardMb > 0 ? (s.PeakCardMb / 1024.0).ToString("0.0", ci) + " GB" : "–",
                s.BudgetMb > 0 ? "Peak, of a " + (s.BudgetMb / 1024.0).ToString("0.0", ci) + " GB budget" : "Peak card memory (not in this log)",
                s.PeakCardMb <= 0 || s.BudgetMb <= 0 ? "" : s.PeakCardMb > s.BudgetMb * 0.95 ? "warn" : "ok");
            if (s.Crashed)
            {
                lastCrashNote = "The game ended: " + s.Ending;
                crashText.Text = "The last session ended badly: " + s.Ending + ". Zip logs packs that run's log for a bug report.";
                crashCard.Visibility = Visibility.Visible;
                crashNoMods.Visibility = EnabledModCount() > 0 ? Visibility.Visible : Visibility.Collapsed;
            }
            else crashCard.Visibility = Visibility.Collapsed;
        }

        /// Shaders: warm when the listed pipelines are compiled and no new exe waits for a pre-compile.
        void ShowShaderStat(long blobs, long listed)
        {
            var ci = CultureInfo.InvariantCulture;
            bool due = PrecompileNeeded(); // Builds.cs: an exe not pre-compiled yet
            if (blobs == 0 && !due) SetStat(statShaders, "Cold", "First start: building shaders for your PC. 20-30 minutes on a fast PC, longer on a slower one; once.", "warn");
            else if (due) SetStat(statShaders, "Cold", "Pre-compile needed: build " + Short(Md5Full(LarpExePath)) + (PrecompiledOtherBuild() ? " is new." : " is not pre-compiled on this PC yet."), "warn");
            else if (listed > 0 && blobs < listed * 0.95) SetStat(statShaders, "Partly", string.Format(ci, "{0:N0} of {1:N0} listed pipelines compiled: Pre-compile helps.", blobs, listed), "warn");
            else SetStat(statShaders, "Warm", string.Format(ci, "{0:N0} pipelines compiled", blobs), "ok");
        }

        void FillHome()
        {
            if (heroLine == null) return;
            string exe = LarpExePath;
            // Builds.cs: the launcher's version and the short MD5 of off-record.exe.
            heroLine.Text = "Xbox Series layer  ·  " + BuildLine();
            heroLine.ToolTip = Tip(File.Exists(exe) ? ExeName + " built " + File.GetLastWriteTime(exe).ToString("d MMM yyyy, HH:mm", CultureInfo.InvariantCulture) + ", MD5 " + Md5Full(exe) : ExeName + " missing in bin\\");
            int on = EnabledModCount();
            playNoMods.Visibility = on > 0 ? Visibility.Visible : Visibility.Collapsed;
            modsSummary.Text = ModsSummaryLine();
            FillUpdatesCard();
            FillGuide();
            SetHeroArt();
        }

        /// A short window (a small screen, or 175-200 % scaling): the hero drops its logo and the sidebar its
        /// three links (Help and logs has them), so Play, the guide and the nav stay in view.
        void Compact(bool on)
        {
            if (heroLogo != null) heroLogo.Visibility = on ? Visibility.Collapsed : Visibility.Visible;
            if (heroBody != null) heroBody.Margin = on ? new Thickness(30, 20, 30, 18) : new Thickness(36, 30, 36, 28);
        }

        /// Get started: the game folder, the settings, Play. Each step says where it stands and has the one
        /// button that moves it on; the card goes once the folder is found and a run has finished.
        void FillGuide()
        {
            if (guideCard == null) return;
            bool folder = GameFolderOk(gameDirCurrent);
            bool saved = File.Exists(OptionsPath);
            bool ran = RunLogs().Count > 0;
            guideCard.Visibility = folder && ran ? Visibility.Collapsed : Visibility.Visible;
            guideSteps.Children.Clear();
            string folderName = folder ? System.IO.Path.GetFileName((gameDirCurrent ?? "").TrimEnd('\\', '/')) : null;
            guideSteps.Children.Add(GuideStep(1, folder, "Your game folder",
                folder ? "Found: " + folderName + "." : "Choose the folder that holds the game's MicrosoftGame.config.",
                folder ? "Change" : "Choose folder", "\uE8B7", delegate { SelectPage("game"); }));
            guideSteps.Children.Add(GuideStep(2, saved, "Your settings",
                saved ? "Saved. The game's F10 menu changes the same settings while you play."
                      : "Display, Upscaling and Performance hold the main choices. The defaults work; Save keeps yours.",
                "Open settings", "\uE713", delegate { SelectPage("display"); }));
            string playLine = !folder ? "Ready once the game folder is chosen."
                : PrecompileNeeded() ? "Pre-compile shaders first: it runs on its own, then Play is quick."
                : "The first start builds shaders for your PC: 20-30 minutes on a fast PC, longer on a slower one; once. Later starts are quick.";
            var play = GuideStep(3, false, "Play", playLine, "Play", "\uE768", delegate { Play(); });
            if (!folder) play.IsEnabled = false;
            guideSteps.Children.Add(play);
        }

        /// One step of Get started: its number (a tick once done), name, one line and a button.
        FrameworkElement GuideStep(int n, bool done, string title, string line, string action, string glyph, RoutedEventHandler click)
        {
            var sp = new DockPanel { Margin = new Thickness(0, 0, 16, 0), LastChildFill = false };
            var head = new StackPanel { Orientation = Orientation.Horizontal };
            var dot = new Border { Width = 22, Height = 22, CornerRadius = Rad("RadiusDot"), Background = done ? Brush("GoodBg") : Brush("AccentBg"), VerticalAlignment = VerticalAlignment.Center };
            dot.Child = done ? (UIElement)Glyph("\uE73E", Fs("IconSmall"), Brush("Good"))
                             : new TextBlock { Text = n.ToString(CultureInfo.InvariantCulture), FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold, Foreground = Brush("Accent"), HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            if (done) ((TextBlock)dot.Child).HorizontalAlignment = HorizontalAlignment.Center;
            head.Children.Add(dot);
            head.Children.Add(new TextBlock { Text = title, FontSize = Fs("TypeBody"), FontWeight = FontWeights.SemiBold, Margin = new Thickness(10, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center });
            DockPanel.SetDock(head, Dock.Top);
            sp.Children.Add(head);
            var b = new Button { Content = IconLabel(glyph, action, 7), HorizontalAlignment = HorizontalAlignment.Left, Margin = new Thickness(32, 0, 0, 0) };
            b.Click += click;
            DockPanel.SetDock(b, Dock.Bottom);
            sp.Children.Add(b);
            var text = new TextBlock { Text = line, FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(32, 6, 0, 12) };
            DockPanel.SetDock(text, Dock.Top);
            sp.Children.Add(text);
            return sp;
        }

        // =====================================================================================
        //  Updates
        // =====================================================================================

        void OpenReleases()
        {
            try { Process.Start(new ProcessStartInfo(ReleasesUrl) { UseShellExecute = true }); }
            catch (Exception e) { SetStatus("Could not open the browser: " + e.Message + ". The page is " + ReleasesUrl, "warn"); }
        }

        // =====================================================================================
        //  Help and logs
        // =====================================================================================

        StackPanel runsList;

        StackPanel BuildHelpPage()
        {
            var page = new StackPanel();
            AddSessionCard(page); // the last session, at the top

            page.Children.Add(GroupTitle("Kept runs"));
            var runsCard = Card();
            runsList = new StackPanel();
            ((StackPanel)runsCard.Child).Children.Add(runsList);
            page.Children.Add(runsCard);

            page.Children.Add(GroupTitle("Logs for a bug report"));
            var sendCard = Card();
            var send = new Button { Content = IconLabel("", "Zip logs", 7) };
            send.Click += delegate { ZipLogs(null); };
            AddRow(sendCard, "Pack the last run's logs into one zip", "The zip holds the run's log, the layer's crash and stall notes, your settings files, the mods you had on and the PC's parts (Windows, processor, memory, graphics card and driver). It is saved in logs\\reports\\ on this PC and the folder opens: attach it to a bug report yourself. Nothing is sent anywhere.", null, send, null, "logs\\reports\\");
            page.Children.Add(sendCard);

            AddFixCard(page);   // Fix.cs

            page.Children.Add(GroupTitle("Folders"));
            var foldersCard = Card();
            var wrap = new WrapPanel { Margin = new Thickness(16, 14, 16, 8) };
            Action<string, string, Func<string>> folder = (glyph, label, path) =>
            {
                var b = new Button { Content = IconLabel(glyph, label, 7), Margin = new Thickness(0, 0, 8, 8) };
                b.Click += delegate { string p = path(); if (p != null) OpenPath(p, false); else SetStatus("Choose the game's folder first (Game page).", "warn"); };
                wrap.Children.Add(b);
            };
            folder("", "Launcher\'s folder", () => root);
            folder("", "Logs", () => System.IO.Path.Combine(root, "logs"));
            folder("", "Saves and settings (data)", () => System.IO.Path.Combine(root, "data"));
            folder("", "Mods", () => ModsDir);
            folder("", "Cache", () => CacheDir);
            folder("", "Backups", () => System.IO.Path.Combine(root, "backups"));
            folder("", "Game folder", () => gameDirCurrent.Length > 0 ? gameDirCurrent : null);
            ((StackPanel)foldersCard.Child).Children.Add(wrap);
            page.Children.Add(foldersCard);

            page.Children.Add(GroupTitle("Play on another device"));
            var steamCard = Card();
            var toGame = new Button { Content = IconLabel("", "Steam settings", 7) };
            toGame.Click += delegate { SelectPage("game"); };
            AddRow(steamCard, "Steam Deck, Mac, phone or TV", "Add Off Record to Steam (Settings > Game) and Steam's Remote Play streams the game to your other devices: Steam on both ends, this PC awake and unlocked.", null, toGame, null, "Steam");
            page.Children.Add(steamCard);

            page.Children.Add(GroupTitle("About Off Record"));
            var about = Card();
            var ab = new Grid { Margin = new Thickness(20, 18, 20, 18) };
            ab.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            ab.ColumnDefinitions.Add(new ColumnDefinition());
            var icon = new Image { Source = AppIcon(64), Width = 56, Height = 56, VerticalAlignment = VerticalAlignment.Top };
            ab.Children.Add(icon);
            var at = new StackPanel { Margin = new Thickness(16, 0, 0, 0) };
            at.Children.Add(Text("Off Record " + AppVersion, 15, null, FontWeights.SemiBold));
            at.Children.Add(Text("The launcher of Off Record, an Xbox Series translation layer for PC. " + ExeName + " is the layer (its logs and settings); this window only sets it up and starts it. It connects only to GitHub, to check for and download Off Record releases, and never uploads anything.", Fs("TypeCaption"), Brush("Muted")));
            at.Children.Add(Text("Free software under the GPL, version 3 or later. It ships no game files: it starts the game from your own game folder.", Fs("TypeCaption"), Brush("Dim")));
            at.Children.Add(Text("Built on larp (LarpCity) and VIctory. Ray Reconstruction, the screen-effect switches, supersampling, the F9 panel's GPU temperature and impulse triggers are ported from Darner (tyr0nsur / trustno1-coder and contributors, GPL-3.0-or-later).", Fs("TypeCaption"), Brush("Dim")));
            foreach (TextBlock t in at.Children.OfType<TextBlock>().Skip(1)) t.Margin = new Thickness(0, 6, 0, 0);
            var rel = new Button { Style = StyleOf("Link"), Content = IconLabel("\uE774", "GitHub releases", 7), HorizontalAlignment = HorizontalAlignment.Left, Margin = new Thickness(-8, 8, 0, 0), ToolTip = Tip(ReleasesUrl) };
            rel.Click += delegate { OpenReleases(); };
            at.Children.Add(rel);
            Grid.SetColumn(at, 1);
            ab.Children.Add(at);
            ((StackPanel)about.Child).Children.Add(ab);
            page.Children.Add(about);
            return page;
        }

        /// The kept runs: play.log, then logs\runs\ (four are kept), each with Open and Zip.
        void FillRuns()
        {
            if (runsList == null) return;
            runsList.Children.Clear();
            var runs = RunLogs();
            if (runs.Count == 0)
            {
                runsList.Children.Add(new TextBlock { Text = "No runs yet: each Play writes logs\\play.log, and the four before it are kept in logs\\runs\\.", Margin = new Thickness(20, 16, 20, 16), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap });
                return;
            }
            var ci = CultureInfo.InvariantCulture;
            foreach (var r in runs)
            {
                var run = r;
                if (runsList.Children.Count > 0) runsList.Children.Add(new Border { Height = 1, Background = Brush("CardLine"), Margin = new Thickness(20, 0, 20, 0) });
                var row = new Grid { Margin = new Thickness(20, 11, 16, 11) };
                row.ColumnDefinitions.Add(new ColumnDefinition());
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                var l = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
                var head = new StackPanel { Orientation = Orientation.Horizontal };
                head.Children.Add(new TextBlock { Text = run.When.ToString("ddd d MMM, HH:mm", ci), FontSize = Fs("TypeBody"), FontWeight = FontWeights.SemiBold });
                if (run.Latest) { var p = Pill("NEWEST", "info"); p.Margin = new Thickness(10, 0, 0, 0); head.Children.Add(p); }
                l.Children.Add(head);
                l.Children.Add(new TextBlock { Text = run.Name + "  ·  " + Size(run.Size), FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), Margin = new Thickness(0, 2, 0, 0) });
                row.Children.Add(l);
                var b = new StackPanel { Orientation = Orientation.Horizontal };
                var open = new Button { Content = IconLabel("", "Open", 7), Margin = new Thickness(0, 0, 8, 0) };
                open.Click += delegate { OpenPath(run.Path, true); };
                var send = new Button { Content = IconLabel("", "Zip", 7), ToolTip = Tip("Packs this run's log, the crash notes and your settings into one zip on this PC.") };
                send.Click += delegate { ZipLogs(null, run, null); };
                b.Children.Add(open);
                b.Children.Add(send);
                Grid.SetColumn(b, 1);
                row.Children.Add(b);
                runsList.Children.Add(row);
            }
        }

        // =====================================================================================
        //  A screen capture (the test of Mica: RenderTargetBitmap draws the window without it)
        // =====================================================================================

        [StructLayout(LayoutKind.Sequential)]
        struct Rect32 { public int Left, Top, Right, Bottom; }

        [DllImport("dwmapi.dll")]
        static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out Rect32 value, int size);

        void ScreenSnap(string path)
        {
            try
            {
                Topmost = true;
                Activate();
                UpdateLayout();
                IntPtr h = new WindowInteropHelper(this).Handle;
                Rect32 r;
                if (DwmGetWindowAttribute(h, 9, out r, Marshal.SizeOf(typeof(Rect32))) != 0) return; // DWMWA_EXTENDED_FRAME_BOUNDS
                using (var bmp = new System.Drawing.Bitmap(r.Right - r.Left, r.Bottom - r.Top))
                {
                    using (var g = System.Drawing.Graphics.FromImage(bmp)) g.CopyFromScreen(r.Left, r.Top, 0, 0, bmp.Size);
                    bmp.Save(path, System.Drawing.Imaging.ImageFormat.Png);
                }
            }
            catch { }
        }
    }
}
