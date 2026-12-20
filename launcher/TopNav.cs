// Off Record launcher: the top navigation, as one notch cut from the window's frame. The window is a black frame
// with a rounded panel inside; the notch hangs from its top edge into the panel's centre, joined to it by concave
// curves, and holds the six sections (Home, Settings, Controls, Mods, Benchmark, Help), with one pill that springs to
// the open one, then Play, on every page. A section with pages of its own (Settings, Controls) shows them
// under the notch as a strip of tabs with a sliding pill. Narrow windows drop the tab icons, so the notch always fits.
// Keyboard: Tab and the arrows; a controller: LB/RB step through the pages (Pad.cs).
// References (structure and motion, rebuilt here with this launcher's tokens; no code or styles taken):
// - the notches, their wing curves and the active pill's spring (stiffness 400, damping 30: here a BackEase of
//   0.15 over MotionHover), after https://21st.dev/@arunachalam/components/adaptive-notch-navigation-bar;
// - the hover highlight that springs from tab to tab, after https://21st.dev/@ibelick/components/animated-tabs;
// - the page strip's sliding pill, after https://21st.dev/@educalvolpz/components/animated-tabs.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;
using System.Windows.Media.Animation;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        /// The sections across the top: id, label, glyph, and the pages under it (the first is where it opens).
        static readonly string[][] Sections =
        {
            new[] { "home", "Home", "\uE80F", "home" },
            new[] { "settings", "Settings", "\uE713", "game display upscale perf advanced" },
            new[] { "controls", "Controls", "\uE7FC", "kbm keys" },
            new[] { "mods", "Mods", "\uE74C", "mods" },
            new[] { "bench", "Benchmark", "\uEC4A", "bench" },
            new[] { "help", "Help", "\uE897", "help" },
        };

        readonly Dictionary<string, RadioButton> sectionTabs = new Dictionary<string, RadioButton>();
        readonly Dictionary<string, string> sectionLast = new Dictionary<string, string>();
        readonly Dictionary<string, FrameworkElement> subStrips = new Dictionary<string, FrameworkElement>();
        Border topUnderline, subPill, hoverPill;
        Grid tabsHost, subHost;
        string currentSection;
        bool navSync;

        static string SectionOf(string page)
        {
            foreach (var s in Sections) if (s[3].Split(' ').Contains(page)) return s[0];
            return "home";
        }

        const double NotchHeight = 54, WingSize = 16;
        readonly List<TextBlock> tabIcons = new List<TextBlock>();
        FrameworkElement notchMid;

        /// The one notch over the panel's top edge, centred: the sections, then Play.
        FrameworkElement BuildNotches()
        {
            var layer = new Grid { VerticalAlignment = VerticalAlignment.Top };
            double r = Rad("RadiusNotch").TopLeft;

            // centre: the sections, a hover highlight and the active pill behind them
            tabsHost = new Grid { VerticalAlignment = VerticalAlignment.Center };
            hoverPill = new Border { Background = Brush("NotchHover"), CornerRadius = new CornerRadius(17), Height = 34, Width = 0, HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false, RenderTransform = new TranslateTransform(), Opacity = 0 };
            tabsHost.Children.Add(hoverPill);
            topUnderline = new Border { Background = Brush("NotchActive"), BorderBrush = Brush("AccentLine"), BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(17), Width = 0, HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false, RenderTransform = new TranslateTransform(), Opacity = 0 };
            tabsHost.Children.Add(topUnderline);
            var tabs = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            tabs.MouseLeave += delegate { HoverTo(null); };
            foreach (var s in Sections)
            {
                string sid = s[0];
                var content = IconLabel(s[2], s[1], 8);
                var icon = (TextBlock)content.Children[0];
                icon.FontSize = Fs("IconSmall");
                tabIcons.Add(icon);
                if (sid == "mods" || sid == "controls" || sid == "home")
                {
                    // A dot after the name: a mod conflict (Mods), a missing keyboard-and-mouse tool (Controls), a
                    // newer release on GitHub (Home, in the accent colour; Updates.cs).
                    var badge = new Border { Width = 7, Height = 7, CornerRadius = Rad("RadiusSmall"), Margin = new Thickness(7, 1, 0, 0), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed, Background = Brush(sid == "home" ? "Accent" : "Warn") };
                    content.Children.Add(badge);
                    if (sid == "controls") kbmBadge = badge; else if (sid == "home") updateBadge = badge; else modsBadge = badge;
                }
                var rb = new RadioButton { Style = StyleOf("Top"), GroupName = "section", Content = content };
                rb.Checked += delegate { if (!navSync) OpenSection(sid); };
                rb.MouseEnter += delegate { HoverTo(rb); };
                rb.GotKeyboardFocus += delegate { HoverTo(rb); };
                rb.LostKeyboardFocus += delegate { if (!tabs.IsMouseOver) HoverTo(null); };
                sectionTabs[sid] = rb;
                tabs.Children.Add(rb);
            }
            tabsHost.Children.Add(tabs);
            tabs.SizeChanged += delegate { if (currentPage != null) MoveIndicator(currentPage); };
            // Play, at the notch's right end
            sidePlay = new Button { Style = StyleOf("Primary"), Height = 36, MinWidth = 116, Padding = new Thickness(14, 0, 18, 0), VerticalAlignment = VerticalAlignment.Center, ToolTip = Tip("Saves, then starts the game with the console chosen on Home. A pre-compile that is due runs first.") };
            var spc = new StackPanel { Orientation = Orientation.Horizontal };
            spc.Children.Add(Glyph("\uE768", Fs("IconBody"), Brush("OnAccent")));
            sidePlayLabel = new TextBlock { Text = "PLAY", Margin = new Thickness(10, 0, 0, 1), VerticalAlignment = VerticalAlignment.Center, FontSize = Fs("TypeBody"), FontWeight = FontWeights.Bold, Foreground = Brush("OnAccent") };
            spc.Children.Add(sidePlayLabel);
            sidePlay.Content = spc;
            sidePlay.Click += delegate { Play(false); };
            sidePlay.Margin = new Thickness(10, 0, 0, 0);
            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            row.Children.Add(tabsHost);
            row.Children.Add(sidePlay);
            var mid = Notch(row, new CornerRadius(0, 0, r, r), new Thickness(10, 0, 9, 0), true, true, 0);
            mid.HorizontalAlignment = HorizontalAlignment.Center;
            notchMid = mid;
            layer.Children.Add(mid);
            return layer;
        }

        /// One notch: the frame-coloured body hanging from the top edge, a concave wing where it meets the top edge on
        /// each open side, and (at the panel's left or right edge, corner = -1 or 1) a wing under it where it meets
        /// that edge. The wings are the reference's curves at 16 px.
        FrameworkElement Notch(UIElement child, CornerRadius radius, Thickness pad, bool wingLeft, bool wingRight, int corner)
        {
            var g = new Grid { VerticalAlignment = VerticalAlignment.Top, SnapsToDevicePixels = true };
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(wingLeft ? WingSize : 0) });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(wingRight ? WingSize : 0) });
            g.RowDefinitions.Add(new RowDefinition { Height = new GridLength(NotchHeight) });
            g.RowDefinitions.Add(new RowDefinition { Height = new GridLength(corner != 0 ? WingSize : 0) });
            var body = new Border { Background = Brush("Frame"), CornerRadius = radius, Padding = pad, Child = child };
            Grid.SetColumn(body, 1);
            g.Children.Add(body);
            Func<string, int, int, HorizontalAlignment, FrameworkElement> wing = (data, row, col, h) =>
            {
                var p = new System.Windows.Shapes.Path { Data = Geometry.Parse(data), Fill = Brush("Frame"), Width = WingSize, Height = WingSize, Stretch = Stretch.None, HorizontalAlignment = h, VerticalAlignment = VerticalAlignment.Top, IsHitTestVisible = false };
                Grid.SetRow(p, row);
                Grid.SetColumn(p, col);
                g.Children.Add(p);
                return p;
            };
            // Each wing overlaps the body by a hair, so no seam shows between them.
            if (wingLeft) wing("M0,0 C8.837,0 16,7.163 16,16 L16.6,16 L16.6,0 Z", 0, 0, HorizontalAlignment.Right);
            if (wingRight) wing("M16,0 C7.163,0 0,7.163 0,16 L-0.6,16 L-0.6,0 Z", 0, 2, HorizontalAlignment.Left);
            if (corner < 0) wing("M0,-0.6 L16,-0.6 L16,0 C7.163,0 0,7.163 0,16 Z", 1, 1, HorizontalAlignment.Left);
            if (corner > 0) wing("M16,-0.6 L0,-0.6 L0,0 C8.837,0 16,7.163 16,16 Z", 1, 1, HorizontalAlignment.Right);
            return g;
        }

        /// Narrow windows: the tab icons go, measured, so the notch always fits.
        void FitNotches(double width)
        {
            if (notchMid == null) return;
            foreach (var t in tabIcons) t.Visibility = Visibility.Visible;
            notchMid.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
            if (notchMid.DesiredSize.Width + 16 > width)
                foreach (var t in tabIcons) t.Visibility = Visibility.Collapsed;
            if (currentPage != null) Dispatcher.BeginInvoke(new Action(delegate { MoveIndicator(currentPage); }), System.Windows.Threading.DispatcherPriority.Loaded);
        }

        /// The strip of a section's pages, under the bar; one per section with more than one page.
        FrameworkElement BuildSubStrips()
        {
            subHost = new Grid { Margin = new Thickness(40, 18, 40, 0), HorizontalAlignment = HorizontalAlignment.Left };
            var frame = new Border { Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusCard"), Padding = new Thickness(4) };
            var inner = new Grid();
            subPill = new Border { Background = Brush("AccentBg"), BorderBrush = Brush("AccentLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusControl"), HorizontalAlignment = HorizontalAlignment.Left, Width = 0, IsHitTestVisible = false, RenderTransform = new TranslateTransform(), Opacity = 0 };
            inner.Children.Add(subPill);
            foreach (var s in Sections)
            {
                var ids = s[3].Split(' ');
                if (ids.Length < 2) continue;
                var row = new StackPanel { Orientation = Orientation.Horizontal, Visibility = Visibility.Collapsed };
                foreach (string id in ids)
                {
                    var p = Pages.First(x => x[0] == id);
                    string pid = id;
                    var content = IconLabel(p[2], p[1], 8);
                    ((TextBlock)content.Children[0]).FontSize = Fs("IconSmall");
                    var rb = new RadioButton { Style = StyleOf("SubTab"), GroupName = "sub-" + s[0], Content = content };
                    rb.Checked += delegate { if (!navSync) SelectPage(pid); };
                    navButtons[pid] = rb;
                    row.Children.Add(rb);
                }
                row.SizeChanged += delegate { if (currentPage != null) MoveIndicator(currentPage); };
                subStrips[s[0]] = row;
                inner.Children.Add(row);
            }
            frame.Child = inner;
            subHost.Children.Add(frame);
            subHost.Visibility = Visibility.Collapsed;
            // Single-page sections: their tab is the page's button.
            foreach (var s in Sections) if (!s[3].Contains(' ')) navButtons[s[3]] = sectionTabs[s[0]];
            return subHost;
        }

        /// A section tab: the page last open in it, else its first.
        void OpenSection(string sid)
        {
            var s = Sections.First(x => x[0] == sid);
            string page;
            if (!sectionLast.TryGetValue(sid, out page)) page = s[3].Split(' ')[0];
            SelectPage(page);
        }

        /// After SelectPage: the section tab, its strip, both indicators.
        void SyncNav(string id)
        {
            string sid = SectionOf(id);
            sectionLast[sid] = id;
            navSync = true;
            try
            {
                if (sectionTabs[sid].IsChecked != true) sectionTabs[sid].IsChecked = true;
                if (navButtons[id].IsChecked != true) navButtons[id].IsChecked = true;
            }
            finally { navSync = false; }
            bool changed = currentSection != sid;
            currentSection = sid;
            FrameworkElement strip;
            bool hasStrip = subStrips.TryGetValue(sid, out strip);
            foreach (var kv in subStrips) kv.Value.Visibility = kv.Key == sid ? Visibility.Visible : Visibility.Collapsed;
            subHost.Visibility = hasStrip ? Visibility.Visible : Visibility.Collapsed;
            if (changed) subPill.Opacity = 0; // a new strip: the pill appears in place, it does not slide across
        }

        /// The underline under the section, the pill under the page.
        void MoveIndicator(string id)
        {
            if (topUnderline == null) return;
            RadioButton tab;
            if (currentSection != null && sectionTabs.TryGetValue(currentSection, out tab)) Slide(topUnderline, tab, tabsHost, 0, true);
            RadioButton sub;
            if (subHost.Visibility == Visibility.Visible && navButtons.TryGetValue(id, out sub) && sub.Style == StyleOf("SubTab")) Slide(subPill, sub, (FrameworkElement)subPill.Parent, 0, false);
        }

        /// The hover highlight to a tab (springing over from the last one), or away (null: it fades out).
        void HoverTo(RadioButton tab)
        {
            if (tab == null)
            {
                if (AnimationsOn) hoverPill.BeginAnimation(OpacityProperty, new DoubleAnimation(0, Ms("MotionFast")));
                else { hoverPill.BeginAnimation(OpacityProperty, null); hoverPill.Opacity = 0; }
                return;
            }
            double x, w = tab.ActualWidth;
            try { x = tab.TranslatePoint(new Point(0, 0), tabsHost).X; }
            catch (InvalidOperationException) { return; }
            var tt = (TranslateTransform)hoverPill.RenderTransform;
            if (hoverPill.Opacity < 0.05 || !AnimationsOn)
            {
                // From nothing it appears in place: it only springs between tabs.
                tt.BeginAnimation(TranslateTransform.XProperty, null);
                hoverPill.BeginAnimation(FrameworkElement.WidthProperty, null);
                tt.X = x;
                hoverPill.Width = w;
                if (AnimationsOn) hoverPill.BeginAnimation(OpacityProperty, new DoubleAnimation(1, Ms("MotionFast")));
                else { hoverPill.BeginAnimation(OpacityProperty, null); hoverPill.Opacity = 1; }
                return;
            }
            var spring = new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.2 };
            tt.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(x, Ms("MotionHover")) { EasingFunction = spring });
            hoverPill.BeginAnimation(FrameworkElement.WidthProperty, new DoubleAnimation(w, Ms("MotionHover")) { EasingFunction = spring });
            hoverPill.BeginAnimation(OpacityProperty, new DoubleAnimation(1, Ms("MotionFast")));
        }

        /// Moves and sizes a marker to sit under (or behind) a button: animated, unless it is hidden yet or
        /// Windows' animation effects are off.
        static void Slide(Border marker, FrameworkElement to, FrameworkElement within, double inset, bool spring)
        {
            if (to.ActualWidth <= 0 || !to.IsVisible) return;
            double x, w = Math.Max(0, to.ActualWidth - 2 * inset);
            try { x = to.TranslatePoint(new Point(inset, 0), within).X; }
            catch (InvalidOperationException) { return; }
            if (marker.VerticalAlignment != VerticalAlignment.Bottom) marker.Height = to.ActualHeight;
            var tt = (TranslateTransform)marker.RenderTransform;
            if (marker.Opacity == 0 || !AnimationsOn)
            {
                tt.BeginAnimation(TranslateTransform.XProperty, null);
                marker.BeginAnimation(FrameworkElement.WidthProperty, null);
                tt.X = x;
                marker.Width = w;
                marker.Opacity = 1;
                return;
            }
            // The notch's pill springs (the reference's stiffness 400, damping 30); the page strip's eases.
            IEasingFunction ease = spring ? (IEasingFunction)new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.15 } : new CubicEase { EasingMode = EasingMode.EaseOut };
            var time = Ms(spring ? "MotionHover" : "MotionPage");
            tt.BeginAnimation(TranslateTransform.XProperty, new DoubleAnimation(x, time) { EasingFunction = ease });
            marker.BeginAnimation(FrameworkElement.WidthProperty, new DoubleAnimation(w, time) { EasingFunction = ease });
        }
    }
}
