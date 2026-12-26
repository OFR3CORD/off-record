// Off Record launcher: the three looks prototyped for the "wow" pass, one switch apart
// (launcher.ini look = living | cinema | bigscreen; --look for tests). "living" is the one shipped.
//
// living    Home's hero shows tiles cut from the player's own installed game art (the splash picture the
//           game's MicrosoftGame.config names, read at runtime from the game folder; nothing of the game is
//           in this launcher's files, and never the title's name or logo: see ArtPanels), drifting slowly,
//           graded by the time of day on this PC (dawn, day, dusk, night) with a small clock chip.
// cinema    living, plus a launch sequence: Play fades the window into the art with a ring and the
//           steps of the start (settings saved, saves copied, shaders, the game starting).
// bigscreen living, laid out for a TV and a controller: everything larger, pad hints along the bar
//           and the foot of the window.
// Reference for the launch card: https://21st.dev/@kokonutd/components/kokonut-liquid-glass-card
// (the glass card over a picture), rebuilt with this launcher's tokens.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Globalization;
using System.IO;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using System.Windows.Threading;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        string look = "living";
        Border timeTint;
        TextBlock timeChip;
        Grid launchOverlay;
        TextBlock launchHead;
        StackPanel launchSteps;
        BitmapSource gameArt;
        Grid heroGrid;

        void PickLook()
        {
            string v = opts.Look ?? PrefValue("look");
            if (v == "cinema" || v == "bigscreen" || v == "living") look = v;
        }

        /// The splash picture of the player's installed game (MicrosoftGame.config SplashScreenImage), or null.
        BitmapSource GameArt()
        {
            if (gameArt != null) return gameArt;
            try
            {
                string dir = gameDirCurrent;
                if (string.IsNullOrEmpty(dir)) return null;
                string cfg = System.IO.Path.Combine(dir, "MicrosoftGame.config");
                if (!File.Exists(cfg)) return null;
                var m = Regex.Match(File.ReadAllText(cfg), @"SplashScreenImage\s*=\s*""([^""\\/:*?<>|]+\.(png|jpg))""", RegexOptions.IgnoreCase);
                if (!m.Success) return null;
                string f = System.IO.Path.Combine(dir, m.Groups[1].Value);
                if (!File.Exists(f)) return null;
                var bi = new BitmapImage();
                bi.BeginInit();
                bi.CacheOption = BitmapCacheOption.OnLoad;
                bi.DecodePixelWidth = 1920;
                bi.UriSource = new Uri(f);
                bi.EndInit();
                bi.Freeze();
                gameArt = bi;
            }
            catch { gameArt = null; }
            return gameArt;
        }

        /// The time of day on this PC: its name, its glyph and the light it grades the art with.
        static void TimeOfDay(DateTime now, out string name, out string glyph, out Color c1, out Color c2)
        {
            int h = now.Hour;
            if (h >= 5 && h < 8) { name = "Dawn"; glyph = "\uE706"; c1 = Color.FromRgb(0xF5, 0x9E, 0x0B); c2 = Color.FromRgb(0xF4, 0x72, 0xB6); }
            else if (h >= 8 && h < 17) { name = "Day"; glyph = "\uE706"; c1 = Color.FromRgb(0x60, 0xA5, 0xFA); c2 = Color.FromRgb(0x38, 0xBD, 0xF8); }
            else if (h >= 17 && h < 20) { name = "Dusk"; glyph = "\uE708"; c1 = Color.FromRgb(0xF9, 0x73, 0x16); c2 = Color.FromRgb(0xDB, 0x27, 0x77); }
            else { name = "Night"; glyph = "\uE708"; c1 = Color.FromRgb(0x1E, 0x3A, 0x8A); c2 = Color.FromRgb(0x63, 0x66, 0xF1); }
        }

        /// Home's hero as the living art (every look has it).
        void LivingHero(Grid hero)
        {
            heroGrid = hero;
            timeTint = new Border { IsHitTestVisible = false };
            hero.Children.Insert(1, timeTint);
            timeChip = new TextBlock { FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold, Foreground = Brush("Text") };
            var chip = new Border { Background = Brush("Glass"), BorderBrush = Brush("GlassLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusPill"), Padding = new Thickness(12, 6, 14, 6), HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(0, 18, 18, 0), Child = timeChip, ToolTip = Tip("The picture follows the time of day on this PC.") };
            hero.Children.Add(chip);
            GradeHero();
            var t = new DispatcherTimer { Interval = TimeSpan.FromMinutes(1) };
            t.Tick += delegate { GradeHero(); };
            t.Start();
            SetHeroArt();
        }

        /// The art into the hero, once the game folder is known (FillHome calls it again).
        // The public launcher never shows the title's name or logo. The splash is a collage of panels with the
        // wordmark over its middle, so only edge panels wholly outside the wordmark's box are cut out and shown, as
        // tall tiles. Fractions of a 16:9 splash; the wordmark's box is x 0.29-0.67, y 0.29-0.80. A splash of another
        // shape shows no art at all.
        static readonly double[][] ArtPanels =
        {
            new[] { 0.797, 0.035, 0.982, 0.515 },
            new[] { 0.797, 0.540, 0.982, 0.960 },
            new[] { 0.022, 0.035, 0.190, 0.420 },
            new[] { 0.510, 0.035, 0.778, 0.290 },
            new[] { 0.022, 0.455, 0.190, 0.960 },
        };
        static readonly double[] WordmarkBox = { 0.29, 0.29, 0.67, 0.80 };

        /// The panels cut from the installed splash, or none (not 16:9, or a panel would touch the wordmark's box).
        System.Collections.Generic.List<ImageBrush> ArtTiles()
        {
            var tiles = new System.Collections.Generic.List<ImageBrush>();
            var art = GameArt();
            if (art == null) return tiles;
            int w = art.PixelWidth, h = art.PixelHeight;
            if (Math.Abs((double)w / h - 16.0 / 9.0) > 0.02) return tiles;
            foreach (var p in ArtPanels)
            {
                bool clear = p[2] <= WordmarkBox[0] || p[0] >= WordmarkBox[2] || p[3] <= WordmarkBox[1] || p[1] >= WordmarkBox[3];
                if (!clear) continue;
                var rect = new Int32Rect((int)(p[0] * w), (int)(p[1] * h), (int)((p[2] - p[0]) * w), (int)((p[3] - p[1]) * h));
                var crop = new CroppedBitmap(art, rect);
                crop.Freeze();
                var brush = new ImageBrush(crop) { Stretch = Stretch.UniformToFill, AlignmentY = AlignmentY.Top };
                RenderOptions.SetBitmapScalingMode(brush, BitmapScalingMode.HighQuality);
                tiles.Add(brush);
            }
            return tiles;
        }

        /// Three tall tiles on the hero's right; every few seconds one fades to the next panel. Brushes only, so the
        /// picture never sizes the hero.
        Grid ArtStrip(System.Collections.Generic.List<ImageBrush> tiles, double leftShare, Thickness pad)
        {
            var g = new Grid { Margin = pad, IsHitTestVisible = false };
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(leftShare, GridUnitType.Star) });
            int n = Math.Min(3, tiles.Count);
            var cells = new Border[n];
            for (int i = 0; i < n; i++)
            {
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                var cell = new Border { CornerRadius = Rad("RadiusCard"), Background = tiles[i], Margin = new Thickness(i == 0 ? 0 : 10, 0, 0, 0), RenderTransformOrigin = new Point(0.5, 0.5), RenderTransform = new ScaleTransform(1, 1) };
                Grid.SetColumn(cell, i + 1);
                g.Children.Add(cell);
                cells[i] = cell;
                if (AnimationsOn)
                {
                    // Each tile rises a little at its own pace: alive, never busy.
                    var tt = new TranslateTransform();
                    cell.RenderTransform = tt;
                    tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(-6, 6, TimeSpan.FromSeconds(9 + 3 * i)) { AutoReverse = true, RepeatBehavior = RepeatBehavior.Forever, EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut } });
                }
            }
            if (AnimationsOn && tiles.Count > n)
            {
                int next = n, slot = 0;
                var t = new DispatcherTimer { Interval = TimeSpan.FromSeconds(7) };
                t.Tick += delegate
                {
                    var cell = cells[slot];
                    var brush = tiles[next];
                    var fade = new DoubleAnimation(0, Ms("MotionPage"));
                    fade.Completed += delegate
                    {
                        cell.Background = brush;
                        cell.BeginAnimation(OpacityProperty, new DoubleAnimation(1, TimeSpan.FromMilliseconds(600)));
                    };
                    cell.BeginAnimation(OpacityProperty, fade);
                    next = (next + 1) % tiles.Count;
                    slot = (slot + 1) % n;
                };
                t.Start();
            }
            return g;
        }

        /// The art into the hero, once the game folder is known (FillHome calls it again).
        void SetHeroArt()
        {
            if (heroPicture == null || heroPicture.Tag != null) return;
            var tiles = ArtTiles();
            if (tiles.Count == 0) return;
            heroPicture.Background = Brush("Bg");
            heroPicture.Child = ArtStrip(tiles, 0.9, new Thickness(0, 14, 14, 14));
            heroPicture.Tag = "art";
            heroPicture.Opacity = 1;
        }

        static readonly string[] LaunchSteps = { "Settings saved", "Saves copied", "Shaders ready", "Starting the game" };

        void GradeHero()
        {
            if (timeTint == null) return;
            string name, glyph; Color c1, c2;
            var now = opts.Hour >= 0 ? DateTime.Today.AddHours(opts.Hour) : DateTime.Now;
            TimeOfDay(now, out name, out glyph, out c1, out c2);
            var g = new LinearGradientBrush { StartPoint = new Point(1, 1), EndPoint = new Point(0.25, 0) };
            g.GradientStops.Add(new GradientStop(Color.FromArgb(0x70, c1.R, c1.G, c1.B), 0));
            g.GradientStops.Add(new GradientStop(Color.FromArgb(0x30, c2.R, c2.G, c2.B), 0.45));
            g.GradientStops.Add(new GradientStop(Color.FromArgb(0, c2.R, c2.G, c2.B), 1));
            timeTint.Background = g;
            timeChip.Inlines.Clear();
            timeChip.Inlines.Add(new System.Windows.Documents.Run(glyph + "  ") { FontFamily = Family("FontIcons") });
            timeChip.Inlines.Add(new System.Windows.Documents.Run(name + "  ·  " + now.ToString("HH:mm", CultureInfo.InvariantCulture)));
        }

        // =====================================================================================
        //  cinema: the launch sequence
        // =====================================================================================

        /// The overlay Play fades in over the window (cinema only): the art, a turning ring, the steps.
        /// warn: the step that did not go well, shown without a tick (-1: none).
        void ShowLaunchSequence(string[] steps, int done, int warn = -1)
        {
            var rootGrid = Content as Grid;
            if (rootGrid == null) return;
            if (launchOverlay == null)
            {
                launchOverlay = new Grid { Opacity = 0 };
                Grid.SetRowSpan(launchOverlay, 2);
                launchOverlay.Children.Add(new Border { Background = Brush("Bg") });
                var tiles = ArtTiles();
                if (tiles.Count > 0) launchOverlay.Children.Add(ArtStrip(tiles, 0.15, new Thickness(28, 28, 28, 28)));
                var shade = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(0, 1) };
                shade.GradientStops.Add(new GradientStop(Col("C.Surface", 0x40), 0));
                shade.GradientStops.Add(new GradientStop(Col("C.Surface", 0xE8), 1));
                launchOverlay.Children.Add(new Border { Background = shade });

                var card = new Border { Background = Brush("Glass"), BorderBrush = Brush("GlassLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusHero"), Padding = new Thickness(28, 24, 32, 24), HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Bottom, Margin = new Thickness(56, 0, 0, 56), MinWidth = 380 };
                var sp = new StackPanel();
                var head = new StackPanel { Orientation = Orientation.Horizontal };
                head.Children.Add(Ring());
                launchHead = new TextBlock { FontSize = Fs("TypeHeading"), FontWeight = FontWeights.SemiBold, Margin = new Thickness(16, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
                head.Children.Add(launchHead);
                sp.Children.Add(head);
                launchSteps = new StackPanel { Margin = new Thickness(2, 18, 0, 0) };
                sp.Children.Add(launchSteps);
                card.Child = sp;
                launchOverlay.Children.Add(card);
                rootGrid.Children.Add(launchOverlay);
            }
            launchHead.Text = done >= steps.Length ? "Have fun" : "Starting";
            launchSteps.Children.Clear();
            for (int i = 0; i < steps.Length; i++)
            {
                var row = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 5, 0, 5) };
                bool bad = i == warn, ok = i < done && !bad, now = i == done;
                row.Children.Add(Glyph(bad ? "\uE7BA" : ok ? "\uE73E" : now ? "\uE768" : "\uE915", Fs("IconSmall"), bad ? Brush("Warn") : ok ? Brush("Good") : now ? Brush("Accent") : Brush("Dim")));
                row.Children.Add(new TextBlock { Text = steps[i], FontSize = Fs("TypeBody"), Foreground = ok || now || bad ? Brush("Text") : Brush("Dim"), Margin = new Thickness(12, 0, 0, 0) });
                launchSteps.Children.Add(row);
            }
            launchOverlay.Visibility = Visibility.Visible;
            if (AnimationsOn && launchOverlay.Opacity < 1) launchOverlay.BeginAnimation(OpacityProperty, new DoubleAnimation(1, Ms("MotionPage")));
            else launchOverlay.Opacity = 1;
        }

        void HideLaunchSequence()
        {
            if (launchOverlay == null || launchOverlay.Visibility != Visibility.Visible) return;
            launchOverlay.BeginAnimation(OpacityProperty, null);
            launchOverlay.Opacity = 0;
            launchOverlay.Visibility = Visibility.Collapsed;
        }

        /// A turning accent arc.
        FrameworkElement Ring()
        {
            var g = new Grid { Width = 34, Height = 34 };
            g.Children.Add(new Ellipse { Stroke = Brush("Line"), StrokeThickness = 3 });
            var arc = new System.Windows.Shapes.Path { Stroke = Brush("Accent"), StrokeThickness = 3, StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round, Data = Geometry.Parse("M 17,1.5 A 15.5,15.5 0 0 1 32.5,17"), RenderTransformOrigin = new Point(0.5, 0.5) };
            var rt = new RotateTransform();
            arc.RenderTransform = rt;
            if (AnimationsOn) rt.BeginAnimation(RotateTransform.AngleProperty, new DoubleAnimation(0, 360, TimeSpan.FromSeconds(1.1)) { RepeatBehavior = RepeatBehavior.Forever });
            g.Children.Add(arc);
            return g;
        }

        // =====================================================================================
        //  bigscreen: a TV and a controller
        // =====================================================================================

        void ApplyBigScreen()
        {
            var rootGrid = Content as Grid;
            if (rootGrid == null) return;
            rootGrid.LayoutTransform = new ScaleTransform(1.3, 1.3);
            var hints = new Border { Background = Brush("Side"), BorderBrush = Brush("Line"), BorderThickness = new Thickness(0, 1, 0, 0), Padding = new Thickness(28, 8, 28, 8) };
            var row = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Right };
            foreach (var h in new[] { new[] { "LB", "RB", "Pages" }, new[] { "A", null, "Choose" }, new[] { "B", null, "Back" }, new[] { "\u2195", null, "Move" } })
            {
                row.Children.Add(PadKey(h[0]));
                if (h[1] != null) row.Children.Add(PadKey(h[1]));
                row.Children.Add(new TextBlock { Text = h[2], FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(8, 0, 22, 0) });
            }
            hints.Child = row;
            rootGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            Grid.SetRow(hints, rootGrid.RowDefinitions.Count - 1);
            rootGrid.Children.Add(hints);
        }

        FrameworkElement PadKey(string k)
        {
            return new Border { Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusPill"), Padding = new Thickness(8, 2, 8, 2), Margin = new Thickness(0, 0, 4, 0), Child = new TextBlock { Text = k, FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold } };
        }
    }
}
