// Off Record launcher: the package's settings (options.ini, the layer's settings.ini, game-dir.txt) in one
// window, the pipeline pre-compile, and Play, which starts off-record.exe from the same folder (Start.cs).
// Every path is relative to the folder the exe is in (the package's folder). It makes no network connections.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;

// The version information (title, product, company, description, copyright, file and release version) is in
// obj\VersionInfo.cs, written by build.ps1 for the release being built.

namespace LarpLauncher
{
    static class Program
    {
        [STAThread]
        static int Main(string[] args)
        {
            var opts = Options.Parse(args);
            var app = new Application();
            app.ShutdownMode = ShutdownMode.OnMainWindowClose;
            using (var s = Assembly.GetExecutingAssembly().GetManifestResourceStream("Theme.xaml"))
                app.Resources.MergedDictionaries.Add((ResourceDictionary)XamlReader.Load(s));
            var w = new MainWindow(opts);
            if (opts.DirectPlay)
            {
                // --play (the Steam entry): no settings window, a small "starting" splash, exit with the game.
                app.ShutdownMode = ShutdownMode.OnExplicitShutdown;
                return app.Run(w.DirectPlaySplash());
            }
            return app.Run(w);
        }
    }

    /// Command line: for testing and the screenshot, never needed to play.
    sealed class Options
    {
        public string Root;
        public readonly List<KeyValuePair<string, string>> Sets = new List<KeyValuePair<string, string>>();
        public bool SaveAndExit, PlayAndExit;
        public string Screenshot, PrecompileResult;
        public int Page;
        public string PageId;
        public double Scroll;
        // --play [--series-s] (the Steam entry); --no-mods (Play without mods, also with --play-and-exit);
        // --mods-and-exit <file> with --mods-op <op> (repeated) and --steam-and-exit <file> <op> for the tests;
        // --steam-root <dir> stands for Steam's folder; --screen-shot <png> captures the screen (Mica shows).
        public bool DirectPlay, ForceSeriesS, NoMods, PageGiven;
        public string ModsResult, SteamResult, SteamOp, SteamRoot, ScreenShot;
        public readonly List<string> ModsOps = new List<string>();
        // --auto-warm-and-exit <file>: the pre-compile a new off-record.exe asks for, its result, exit.
        public string AutoWarmResult;
        // Tests: which run the summary reads (0 = newest); a preset without its dialog; a save backup restored
        // without its dialog (0 = newest); --exit-code <n> stands for the launch's exit code (crash note tests);
        // --checks-and-exit writes the pre-Play checks; --summary-and-exit writes the last session's summary;
        // --zip-logs-and-exit <file> packs the bug-report zip and writes its path.
        public int LogRun = -1, RestoreIndex = -1, FakeExit = int.MinValue;
        public string PresetName, PresetResult, RestoreResult, ChecksResult, SummaryResult, ZipLogsResult;
        // Builds.cs, for tests: the last-build swap without its dialog (yes|no); the cache clean-up (plan|yes|no);
        // what Home and the update check say about the build.
        public string CleanResult, CleanAnswer, BuildFactsResult;
        // Switches.cs, for tests: --switches-and-exit <file> with --switch-op <op> (repeated).
        public string SwitchResult;
        public readonly List<string> SwitchOps = new List<string>();

        public static Options Parse(string[] a)
        {
            var o = new Options();
            for (int i = 0; i < a.Length; i++)
            {
                switch (a[i])
                {
                    case "--root": o.Root = a[++i]; break;
                    case "--set":
                        string kv = a[++i];
                        int eq = kv.IndexOf('=');
                        o.Sets.Add(new KeyValuePair<string, string>(kv.Substring(0, eq).Trim(), kv.Substring(eq + 1).Trim()));
                        break;
                    case "--save-and-exit": o.SaveAndExit = true; break;
                    case "--play-and-exit": o.PlayAndExit = true; break;
                    case "--screenshot": o.Screenshot = a[++i]; break;
                    case "--precompile-and-exit": o.PrecompileResult = a[++i]; break;
                    case "--page":
                        {
                            // A number: the old order (0-6); else a page id (home, mods, help...).
                            string pg = a[++i];
                            int n;
                            if (int.TryParse(pg, NumberStyles.Integer, CultureInfo.InvariantCulture, out n)) { o.Page = n; o.PageGiven = true; } else o.PageId = pg;
                            break;
                        }
                    case "--play": o.DirectPlay = true; break;
                    case "--series-s": o.ForceSeriesS = true; break;
                    case "--no-mods": o.NoMods = true; break;
                    case "--mods-and-exit": o.ModsResult = a[++i]; break;
                    case "--mods-op": o.ModsOps.Add(a[++i]); break;
                    case "--steam-and-exit": o.SteamResult = a[++i]; o.SteamOp = a[++i]; break;
                    case "--steam-root": o.SteamRoot = a[++i]; break;
                    case "--screen-shot": o.ScreenShot = a[++i]; break;
                    case "--scroll": o.Scroll = double.Parse(a[++i], CultureInfo.InvariantCulture); break;
                    case "--auto-warm-and-exit": o.AutoWarmResult = a[++i]; break;
                    case "--log-run": o.LogRun = int.Parse(a[++i]); break;
                    case "--zip-logs-and-exit": o.ZipLogsResult = a[++i]; break;
                    case "--preset-and-exit": o.PresetResult = a[++i]; o.PresetName = a[++i]; break;
                    case "--restore-saves-and-exit": o.RestoreResult = a[++i]; o.RestoreIndex = int.Parse(a[++i]); break;
                    case "--checks-and-exit": o.ChecksResult = a[++i]; break;
                    case "--summary-and-exit": o.SummaryResult = a[++i]; break;
                    case "--exit-code": o.FakeExit = int.Parse(a[++i]); break;
                    case "--cache-clean-and-exit": o.CleanResult = a[++i]; o.CleanAnswer = a[++i]; break;
                    case "--build-facts-and-exit": o.BuildFactsResult = a[++i]; break;
                    case "--switches-and-exit": o.SwitchResult = a[++i]; break;
                    case "--switch-op": o.SwitchOps.Add(a[++i]); break;
                }
            }
            return o;
        }
    }

    enum Src { Options, Settings }

    /// A key shown in the window: where it lives, what it allows, what is saved and what is chosen.
    sealed class Item
    {
        public Src File;
        public Spec Spec;
        public string Saved, Current;
        public ComboBox Combo;
        public CheckBox Toggle;
        public FrameworkElement Row;
        public FrameworkElement Dot;
        public string Search;
        public bool Dirty { get { return !string.Equals(Saved ?? "", Current ?? "", StringComparison.Ordinal); } }
    }

    sealed partial class MainWindow : Window
    {
        Border kbmBadge, modsBadge;
        // ---- package layout (all relative to Root) ----
        readonly string root;
        string Bin { get { return Path.Combine(root, "bin"); } }
        string OptionsPath { get { return Path.Combine(root, "options.ini"); } }
        string GameDirPath { get { return Path.Combine(root, "game-dir.txt"); } }
        string PrefsPath { get { return Path.Combine(root, "launcher.ini"); } }
        string LogPath { get { return Path.Combine(root, "logs", "play.log"); } }
        string CacheDir { get { return Path.Combine(root, "cache"); } }
        string settingsPath;


        readonly Options opts;
        readonly List<Item> items = new List<Item>();
        readonly Dictionary<string, Item> byKey = new Dictionary<string, Item>(StringComparer.OrdinalIgnoreCase);
        bool suppress;

        // Settings the launcher passes on its own, kept out of the layer's file in the window: launch.ps1
        // always sets LARP_FRAME_RATE and (when not default) LARP_RESOLUTION from options.ini, which win.
        static readonly HashSet<string> Shadowed = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "frame_rate", "resolution" };

        // id, nav name, glyph, the page's line under its title, the nav group it sits under ("" = none).
        static readonly string[][] Pages =
        {
            new[] { "home", "Home", "", "", "" },
            new[] { "mods", "Mods", "", "Shader packs, key profiles and setting presets, kept on this PC.", "" },
            new[] { "game", "Game", "", "Where the game is, its add-ons, saves, and Steam for playing on another device.", "Settings" },
            new[] { "display", "Display", "", "Output size, frame rate and the picture's post-processing.", "Settings" },
            new[] { "upscale", "Upscaling", "", "DLSS or FSR, their mode and sharpening, frame generation and Reflex.", "Settings" },
            new[] { "perf", "Performance", "", "Memory budgets and the shader and pipeline cache.", "Settings" },
            new[] { "advanced", "Advanced", "", "Every other setting of the layer. Settings marked untested have no known effect on PC.", "Settings" },
            new[] { "kbm", "Keyboard and mouse", "", "Keys and mouse as a controller (the kbm add-on): its parts, what they need on this PC, and the keys.", "Controls" },
            new[] { "keys", "In-game keys", "", "Off Record's keys in the game: F10 settings, F9 performance panel, Alt+Enter, and the keyboard as a controller.", "Controls" },
            new[] { "help", "Help and logs", "", "The last session, the kept runs, a zip of the logs for a bug report, the folders, and about Off Record.", "" },
        };
        static readonly Dictionary<string, string> GroupGlyph = new Dictionary<string, string> { { "Settings", "" }, { "Controls", "" } };
        // --page <n>: a page by number (the tests use it).
        static readonly string[] OldPageOrder = { "game", "kbm", "display", "upscale", "perf", "advanced", "keys" };

        static readonly string[] DisplayKeys = { "@resolution", "@frame_rate", "scaling_mode", "taa", "motion_blur", "motion_blur_limit", "motion_blur_scale", "gamma", "@hdr", "@hdr_paper_white", "sync_interval" };
        static readonly string[] UpscaleKeys = { "upscaler", "upscaler_mode", "upscaler_sharpening", "frame_generation", "frame_generator", "reflex" };
        static readonly string[] PerfKeys = { "@stream_budget", "texture_detail" };

        // ---- UI parts ----
        readonly Dictionary<string, FrameworkElement> pageViews = new Dictionary<string, FrameworkElement>();
        readonly Dictionary<string, RadioButton> navButtons = new Dictionary<string, RadioButton>();
        readonly ScrollViewer scroller = new ScrollViewer { VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
        TextBlock pageTitle, pageSub, statusText, buildText, gameDirState, cacheLine, cacheDetail, precompileText;
        System.Windows.Shapes.Ellipse statusDot;
        Border runningBanner;
        TextBlock runningText;
        Button playButton, saveButton, revertButton, precompileButton;
        TextBlock playLabel;
        RadioButton seriesX, seriesS;
        CheckBox introSwitch, minimizeSwitch;
        TextBox gameDirBox, ownedBox, filterBox;
        ProgressBar precompileBar;
        StackPanel advancedList;
        readonly List<FrameworkElement> lockable = new List<FrameworkElement>();

        // ---- state ----
        string gameDirSaved = "", gameDirCurrent = "";
        string ownedSaved = "";
        bool gameRunning, launching;
        Process warmProc;
        string autoWarmFor;   // the build the launcher's own pre-compile runs for, or null
        readonly List<string> launchOutput = new List<string>();
        readonly DispatcherTimer poll = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1.5) };
        int pollTicks;

        public MainWindow(Options o)
        {
            opts = o;
            root = Path.GetFullPath(o.Root ?? AppDomain.CurrentDomain.BaseDirectory);
            settingsPath = FindSettings();
            LarpStart.EnsureBindings(root);

            Title = AppName;
            Icon = AppIcon(256);
            Width = 1240; Height = 840; MinWidth = 1000; MinHeight = 660;
            WindowStartupLocation = WindowStartupLocation.CenterScreen;
            mica = MicaPossible() && o.Screenshot == null;
            Background = mica ? (Brush)Brushes.Transparent : Brush("Bg");
            Foreground = Brush("Text");
            FontFamily = new FontFamily("Segoe UI Variable Text, Segoe UI");
            FontSize = 13;
            TextOptions.SetTextFormattingMode(this, TextFormattingMode.Display);
            UseLayoutRounding = true;
            SnapsToDevicePixels = true;

            Content = BuildShell();
            LoadAll();
            BuildPages();
            ApplyValues();
            LoadPrefs();
            LoadMods(); // before the first page: Home's mods card and Play without mods read it
            string first = o.PageId != null && Pages.Any(p => p[0] == o.PageId) ? o.PageId
                : o.PageGiven ? OldPageOrder[o.Page >= 0 && o.Page < OldPageOrder.Length ? o.Page : 0]
                : "home";
            SelectPage(first);
            RefreshRunning();
            UpdateDirty();
            ScanCacheAsync();
            ScanToolsAsync();

            SourceInitialized += delegate { if (!mica || !EnableMica()) { mica = false; Background = Brush("Bg"); DarkTitleBar(); SideAndContentOpaque(); } };
            poll.Tick += delegate
            {
                RefreshRunning();
                // The pre-Play checks, about once a minute while the game is closed (warnings only).
                if (++pollTicks % 40 == 0 && !gameRunning && !launching) { CheckVramAsync(); ShowChecks(QuickChecks(false)); }
            };
            poll.Start();
            Closing += OnClosing;
            ContentRendered += OnFirstRender;
        }

        // =====================================================================================
        //  Files
        // =====================================================================================

        string FindSettings()
        {
            string data = Path.Combine(root, "data");
            string p = Path.Combine(data, TitleId(), "settings.ini");
            if (File.Exists(p) || !Directory.Exists(data)) return p;
            foreach (string d in Directory.GetDirectories(data))
            {
                string q = Path.Combine(d, "settings.ini");
                if (File.Exists(q) && Regex.IsMatch(Path.GetFileName(d), "^[0-9A-Fa-f]{8}$")) return q;
            }
            return p;
        }

        IniFile optionsIni, settingsIni;

        void LoadAll()
        {
            optionsIni = IniFile.Load(OptionsPath);
            settingsIni = IniFile.Load(settingsPath);
            gameDirSaved = ReadGameDir();
            gameDirCurrent = gameDirSaved;
            if (items.Count == 0) CreateItems();
            else
            {
                foreach (var it in items)
                {
                    var ini = it.File == Src.Options ? optionsIni : settingsIni;
                    it.Saved = ini.Get(it.Spec.Key) ?? OptionDefault(it);
                    it.Current = it.Saved;
                }
            }
            ownedSaved = optionsIni.Get("owned") ?? "";
        }

        string ReadGameDir()
        {
            try
            {
                if (!File.Exists(GameDirPath)) return "";
                string first = File.ReadAllLines(GameDirPath).FirstOrDefault() ?? "";
                return first.Trim().Trim('﻿').Trim();
            }
            catch { return ""; }
        }

        static string OptionDefault(Item it)
        {
            if (it.File != Src.Options) return "default";
            switch (it.Spec.Key)
            {
                case "frame_rate": return "60";
                case "hdr": return "off";
                case "owned": return "";
                case "keyboard_mouse": case "vehicle_keys": case "keyboard_icons": return "on"; // launch.ps1's defaults (# larp-kbm)
                default: return "default";
            }
        }

        void CreateItems()
        {
            // options.ini: what launch.ps1 accepts (it refuses anything else), described by the file's comments.
            var optComments = SpecParser.Parse(optionsIni).ToDictionary(s => s.Key, s => s, StringComparer.OrdinalIgnoreCase);
            AddOption(optComments, "frame_rate", "Frame-rate cap", "Frames a second the game aims for. Wins over the in-game cap (F10).", new[] { "30", "40", "60" });
            AddOption(optComments, "resolution", "Resolution", "The size the game renders at.", new[] { "default", "3840x2160", "2560x1440", "1920x1080", "1664x936", "1280x720" });
            var budgets = new List<string> { "default", "1500", "2000", "2500", "3000", "3500", "4000", "4500", "5000", "5500", "6000" };
            string sb = optionsIni.Get("stream_budget");
            if (sb != null && !budgets.Contains(sb) && Regex.IsMatch(sb, "^[1-9][0-9]{0,6}$")) budgets.Add(sb);
            budgets.Sort((a, b) => a == "default" ? -1 : b == "default" ? 1 : int.Parse(a).CompareTo(int.Parse(b)));
            AddOption(optComments, "stream_budget", "Streaming budget", "The game's budget for streamed textures and geometry. Lower it for a card whose memory fills (VRAM row of the F9 panel).", budgets.ToArray());
            AddOption(optComments, "hdr", "HDR (needs Windows HDR on for that display)",
                "HDR10 output. Turn on Use HDR for this display first (Windows Settings, System, Display); with it off the layer shows SDR and says so in the log.",
                new[] { "off", "on" });
            var whites = new List<string> { "default", "80", "100", "120", "150", "200", "250", "300", "400", "500" };
            string pw = optionsIni.Get("hdr_paper_white");
            int pwn;
            if (pw != null && !whites.Contains(pw) && int.TryParse(pw, NumberStyles.None, CultureInfo.InvariantCulture, out pwn) && pwn >= 80 && pwn <= 500) whites.Add(pw);
            whites.Sort((a, b) => a == "default" ? -1 : b == "default" ? 1 : int.Parse(a).CompareTo(int.Parse(b)));
            AddOption(optComments, "hdr_paper_white", "HDR menu brightness",
                "How bright menus and the HUD are with HDR on, in nits (80 to 500). Raise it in a bright room. No effect with HDR off.",
                whites.ToArray());
            CreateKbmItems(optComments);

            foreach (var spec in SpecParser.Parse(settingsIni))
            {
                if (Shadowed.Contains(spec.Key) || byKey.ContainsKey(spec.Key)) continue;
                // [controller] (F10's controller bindings, bind_* and macro_*) is larp's own: never shown, never written here.
                if (string.Equals(spec.Section, "controller", StringComparison.OrdinalIgnoreCase) || spec.Key.StartsWith("bind_", StringComparison.OrdinalIgnoreCase) || spec.Key.StartsWith("macro_", StringComparison.OrdinalIgnoreCase)) continue;
                var it = new Item { File = Src.Settings, Spec = spec };
                it.Saved = settingsIni.Get(spec.Key) ?? "default";
                it.Current = it.Saved;
                items.Add(it);
                byKey[spec.Key] = it;
            }
        }

        void AddOption(Dictionary<string, Spec> comments, string key, string label, string about, string[] values)
        {
            Spec c;
            var spec = new Spec { Key = key, Section = "options.ini", Label = label, About = about };
            spec.Values.AddRange(values);
            if (comments.TryGetValue(key, out c)) spec.Comment.AddRange(c.Comment);
            var it = new Item { File = Src.Options, Spec = spec };
            it.Saved = optionsIni.Get(key) ?? OptionDefault(it);
            it.Current = it.Saved;
            items.Add(it);
            byKey["@" + key] = it;
        }

        static void Backup(string path)
        {
            string bak = path + ".bak-before-launcher";
            if (File.Exists(path) && !File.Exists(bak)) File.Copy(path, bak);
        }

        /// Writes what changed: each file read again from disk, only the changed keys' values replaced.
        bool Save()
        {
            if (IsGameRunning())
            {
                SetStatus("The game is running: settings are saved only while it is closed (use F10 in game).", "warn");
                return false;
            }
            try
            {
                var optDirty = items.Where(i => i.File == Src.Options && i.Dirty).ToList();
                string owned = ownedBox != null ? NormalizeOwned(ownedBox.Text) : ownedSaved;
                bool ownedDirty = owned != ownedSaved;
                if (optDirty.Count > 0 || ownedDirty)
                {
                    var ini = IniFile.Load(OptionsPath);
                    Backup(OptionsPath);
                    foreach (var it in optDirty) ini.Set(it.Spec.Key, it.Current);
                    if (ownedDirty) ini.Set("owned", owned);
                    ini.Save();
                }
                var setDirty = items.Where(i => i.File == Src.Settings && i.Dirty).ToList();
                if (setDirty.Count > 0)
                {
                    var ini = IniFile.Load(settingsPath);
                    Backup(settingsPath);
                    foreach (var it in setDirty) ini.Set(it.Spec.Key, it.Current);
                    ini.Save();
                }
                if (gameDirCurrent != gameDirSaved)
                {
                    Backup(GameDirPath);
                    File.WriteAllText(GameDirPath, gameDirCurrent + "\r\n", new UTF8Encoding(true));
                }
                int n = optDirty.Count + setDirty.Count + (ownedDirty ? 1 : 0) + (gameDirCurrent != gameDirSaved ? 1 : 0);
                foreach (var it in items) it.Saved = it.Current;
                ownedSaved = owned;
                gameDirSaved = gameDirCurrent;
                UpdateDirty();
                UpdateKbmNav();
                if (n > 0) SetStatus(n == 1 ? "Saved 1 change." : "Saved " + n + " changes.", "ok");
                return true;
            }
            catch (Exception e)
            {
                SetStatus("Could not save: " + e.Message, "bad");
                return false;
            }
        }

        static string NormalizeOwned(string s)
        {
            var ids = s.Split(new[] { ',', ';', ' ' }, StringSplitOptions.RemoveEmptyEntries).Select(x => x.Trim().ToUpperInvariant());
            return string.Join(", ", ids);
        }

        void Revert()
        {
            LoadAll();
            ApplyValues();
            UpdateDirty();
            SetStatus("Settings read again from disk.", "info");
        }

        // ---- launcher's own preferences (launcher.ini; launch.ps1 refuses unknown keys in options.ini) ----

        void LoadPrefs()
        {
            var p = IniFile.Load(PrefsPath);
            suppress = true;
            bool s = string.Equals(p.Get("console"), "s", StringComparison.OrdinalIgnoreCase);
            seriesS.IsChecked = s; seriesX.IsChecked = !s;
            introSwitch.IsChecked = p.Get("intro") == "1";
            minimizeSwitch.IsChecked = p.Get("minimize") != "0";
            // --play --series-s (the Steam entry for Series S): this start only, launcher.ini keeps its choice.
            if (opts.ForceSeriesS) { seriesS.IsChecked = true; seriesX.IsChecked = false; }
            suppress = false;
            LoadSteamPrefs(p);
        }

        void SavePrefs()
        {
            if (suppress || opts.ForceSeriesS) return;
            try
            {
                var p = IniFile.Load(PrefsPath);
                if (!p.Exists)
                {
                    File.WriteAllText(PrefsPath, "; The launcher's own choices (console, intro video, minimize while playing, Steam).\r\n", new UTF8Encoding(false));
                    p = IniFile.Load(PrefsPath);
                }
                p.Set("console", seriesS.IsChecked == true ? "s" : "x");
                p.Set("intro", introSwitch.IsChecked == true ? "1" : "0");
                p.Set("minimize", minimizeSwitch.IsChecked == true ? "1" : "0");
                p.Save();
            }
            catch { }
        }

        // =====================================================================================
        //  Shell
        // =====================================================================================

        static Brush Brush(string key) { return (Brush)Application.Current.Resources[key]; }
        static Style StyleOf(string key) { return (Style)Application.Current.Resources[key]; }

        static TextBlock Glyph(string g, double size, Brush fg = null)
        {
            var t = new TextBlock { Text = g, FontFamily = new FontFamily("Segoe Fluent Icons, Segoe MDL2 Assets"), FontSize = size, VerticalAlignment = VerticalAlignment.Center };
            if (fg != null) t.Foreground = fg;
            return t;
        }

        static TextBlock Text(string s, double size = 13, Brush fg = null, FontWeight? weight = null)
        {
            var t = new TextBlock { Text = s, FontSize = size, TextWrapping = TextWrapping.Wrap };
            if (fg != null) t.Foreground = fg;
            if (weight.HasValue) t.FontWeight = weight.Value;
            return t;
        }

        static StackPanel IconLabel(string glyph, string label, double gap = 10)
        {
            var sp = new StackPanel { Orientation = Orientation.Horizontal };
            sp.Children.Add(Glyph(glyph, 14));
            var t = new TextBlock { Text = label, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(gap, 0, 0, 0) };
            sp.Children.Add(t);
            return sp;
        }

        Grid shellContent, header;
        Border sideBorder, footerBorder, consoleSeg, navIndicator;
        StackPanel navStack;
        Button sidePlay;
        TextBlock sidePlayLabel;
        bool mica;

        /// The console choice, the intro switch, the pre-compile, the checks and the big Play: made once, shown in
        /// Home's hero (Home.cs).
        void BuildLaunchControls()
        {
            consoleSeg = new Border { Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(8), Padding = new Thickness(3) };
            var segGrid = new UniformGrid { Columns = 2 };
            seriesX = new RadioButton { Content = "Series X", GroupName = "console", Style = StyleOf("Seg"), IsChecked = true, ToolTip = Tip("The game sees an Xbox Series X: its memory, its 3840×2160 output and budgets.") };
            seriesS = new RadioButton { Content = "Series S", GroupName = "console", Style = StyleOf("Seg"), ToolTip = Tip("The game sees an Xbox Series S: less memory and lower budgets. For a card with less memory.") };
            seriesX.Checked += delegate { SavePrefs(); };
            seriesS.Checked += delegate { SavePrefs(); };
            segGrid.Children.Add(seriesX); segGrid.Children.Add(seriesS);
            consoleSeg.Child = segGrid;
            lockable.Add(consoleSeg);

            introSwitch = new CheckBox { Style = StyleOf("Switch"), Margin = new Thickness(0, 0, 0, 0), Content = new TextBlock { Text = "Play the intro video", FontSize = 12.5 }, ToolTip = Tip("Keeps the game's intro video (-Intro). Off: the game skips to its title screen (-skipToIIS).") };
            introSwitch.Checked += delegate { SavePrefs(); };
            introSwitch.Unchecked += delegate { SavePrefs(); };
            lockable.Add(introSwitch);

            // pre-compile
            precompileButton = new Button { Padding = new Thickness(14, 10, 14, 10) };
            precompileButton.Content = PrecompileLabel();
            precompileButton.ToolTip = Tip("Compiles every pipeline the game created in earlier runs into the pipeline cache before you start (warm), so the game's menu passes them over instead of compiling them. Worth it after a new build; when nothing changed it only checks and is quick. The game also does this at its menu if you skip it.");
            precompileButton.Click += delegate { TogglePrecompile(); };
            precompileBar = new ProgressBar { Margin = new Thickness(2, 10, 2, 0), Minimum = 0, Maximum = 1, Value = 0, Visibility = Visibility.Collapsed };
            precompileText = new TextBlock { FontSize = 11.5, Foreground = Brush("Muted"), Margin = new Thickness(4, 7, 4, 0), TextWrapping = TextWrapping.Wrap, Text = "Reading the cache…" };

            // The pre-Play checks: warnings only, never a block.
            checksText = new TextBlock { FontSize = 11.5, Foreground = Brush("Warn"), Margin = new Thickness(4, 14, 4, 0), TextWrapping = TextWrapping.Wrap, LineHeight = 16, Visibility = Visibility.Collapsed };

            playButton = new Button { Style = StyleOf("Primary"), Width = 230, Padding = new Thickness(0) };
            var playContent = new StackPanel { Orientation = Orientation.Horizontal };
            playContent.Children.Add(Glyph("", 16, Brushes.White));
            playLabel = new TextBlock { Text = "PLAY", Margin = new Thickness(12, 0, 0, 1), VerticalAlignment = VerticalAlignment.Center, FontSize = 17, FontWeight = FontWeights.Bold };
            playContent.Children.Add(playLabel);
            playButton.Content = playContent;
            playButton.Click += delegate { Play(false); };

        }

        UIElement BuildShell()
        {
            BuildLaunchControls();
            var grid = new Grid();
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(282) });
            grid.ColumnDefinitions.Add(new ColumnDefinition());

            // ---------- side bar ----------
            sideBorder = new Border { Background = mica ? Brush("SideMica") : Brush("Side"), BorderBrush = Brush("Line"), BorderThickness = new Thickness(0, 0, 1, 0) };
            var dock = new DockPanel { LastChildFill = true };
            sideBorder.Child = dock;

            // brand: the Off Record logo and name
            var brand = new Grid { Margin = new Thickness(22, 22, 22, 16) };
            brand.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            brand.ColumnDefinitions.Add(new ColumnDefinition());
            var logo = new Image { Width = 44, Height = 44, Source = AppIcon(256) };
            RenderOptions.SetBitmapScalingMode(logo, BitmapScalingMode.HighQuality);
            brand.Children.Add(logo);
            var names = new StackPanel { Margin = new Thickness(13, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
            names.Children.Add(new TextBlock { Text = "Off Record", FontSize = 22, FontWeight = FontWeights.Black, Margin = new Thickness(0, -3, 0, 0) });
            names.Children.Add(new TextBlock { Text = "launcher", FontSize = 11.5, Foreground = Brush("Muted") });
            Grid.SetColumn(names, 1);
            brand.Children.Add(names);
            DockPanel.SetDock(brand, Dock.Top);
            dock.Children.Add(brand);

            // bottom: a compact Play (the console is chosen on Home) and the three links
            var launch = new StackPanel { Margin = new Thickness(18, 0, 18, 14) };
            DockPanel.SetDock(launch, Dock.Bottom);
            sidePlay = new Button { Style = StyleOf("Primary"), Height = 46, ToolTip = Tip("Saves, then starts the game with the console chosen on Home.") };
            var spc = new StackPanel { Orientation = Orientation.Horizontal };
            spc.Children.Add(Glyph("\uE768", 14, Brushes.White));
            sidePlayLabel = new TextBlock { Text = "PLAY", Margin = new Thickness(10, 0, 0, 1), VerticalAlignment = VerticalAlignment.Center, FontSize = 15, FontWeight = FontWeights.Bold };
            spc.Children.Add(sidePlayLabel);
            sidePlay.Content = spc;
            sidePlay.Click += delegate { Play(false); };
            launch.Children.Add(sidePlay);
            var links = new UniformGrid { Columns = 3, Margin = new Thickness(0, 12, 0, 0) };
            var openLog = new Button { Style = StyleOf("Link"), Content = IconLabel("", "Log", 7), ToolTip = Tip("Opens logs\\play.log: written anew at each launch (the four runs before it are kept in logs\\runs\\). Hand it on with a problem.") };
            openLog.Click += delegate { OpenPath(LogPath, true); };
            var openFolder = new Button { Style = StyleOf("Link"), Content = IconLabel("", "Folder", 7), ToolTip = Tip("Opens the package's folder.") };
            openFolder.Click += delegate { OpenPath(root, false); };
            var zipLogs = new Button { Style = StyleOf("Link"), Content = IconLabel("", "Zip logs", 7), ToolTip = Tip("Packs the last run's log, the crash notes and your settings files into one zip on this PC, for a bug report. Nothing is sent anywhere.") };
            zipLogs.Click += delegate { ZipLogs(null); };
            links.Children.Add(openLog); links.Children.Add(zipLogs); links.Children.Add(openFolder);
            launch.Children.Add(links);
            dock.Children.Add(launch);

            // navigation: Home, Mods, Settings and Controls with their pages under them, Help and logs;
            // one indicator slides to the chosen page (MoveIndicator, Home.cs)
            var navHost = new Grid { Margin = new Thickness(12, 0, 12, 6) };
            navStack = new StackPanel();
            string group = "";
            foreach (var p in Pages)
            {
                string id = p[0];
                if (p[4] != group)
                {
                    group = p[4];
                    if (group.Length > 0)
                    {
                        var gh = IconLabel(GroupGlyph[group], group.ToUpperInvariant(), 12);
                        gh.Margin = new Thickness(14, 12, 0, 5);
                        foreach (TextBlock t in gh.Children) { t.Foreground = Brush("Dim"); t.FontSize = t == gh.Children[0] ? 12 : 10.5; t.FontWeight = FontWeights.SemiBold; }
                        navStack.Children.Add(gh);
                    }
                }
                bool sub = p[4].Length > 0;
                var navContent = IconLabel(p[2], p[1], 12);
                if (sub) { navContent.Margin = new Thickness(14, -2, 0, -2); ((TextBlock)navContent.Children[0]).FontSize = 12.5; ((TextBlock)navContent.Children[1]).FontSize = 13; }
                if (id == "kbm" || id == "mods")
                {
                    // A dot after the name: a missing tool (kbm), a mod conflict (mods).
                    var badge = new Border { Width = 7, Height = 7, CornerRadius = new CornerRadius(4), Margin = new Thickness(9, 1, 0, 0), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed, Background = Brush("Warn") };
                    navContent.Children.Add(badge);
                    if (id == "kbm") kbmBadge = badge; else modsBadge = badge;
                }
                var rb = new RadioButton { Style = StyleOf("Nav"), GroupName = "nav", Content = navContent, Margin = new Thickness(0, 1, 0, 1) };
                rb.Checked += delegate { SelectPage(id); };
                navButtons[id] = rb;
                navStack.Children.Add(rb);
            }
            navStack.SizeChanged += delegate { if (currentPage != null) MoveIndicator(currentPage); };
            navHost.Children.Add(navStack);
            navIndicator = new Border { Width = 3, Height = 18, CornerRadius = new CornerRadius(2), Background = Brush("AccentGrad"), HorizontalAlignment = HorizontalAlignment.Left, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(2, 0, 0, 0), IsHitTestVisible = false, RenderTransform = new TranslateTransform(), Opacity = 0 };
            navHost.Children.Add(navIndicator);
            var navScroll = new ScrollViewer { Content = navHost, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled };
            dock.Children.Add(navScroll);
            grid.Children.Add(sideBorder);

            // ---------- content ----------
            var content = new Grid { Background = mica ? Brush("ContentMica") : Brushes.Transparent };
            shellContent = content;
            Grid.SetColumn(content, 1);
            content.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            content.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            content.RowDefinitions.Add(new RowDefinition());
            content.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });

            var wash = new Border { Background = Brush("SunsetWash"), Height = 160, VerticalAlignment = VerticalAlignment.Top, IsHitTestVisible = false, Opacity = 0.55 };
            Grid.SetRowSpan(wash, 3);
            content.Children.Add(wash);

            header = new Grid { Margin = new Thickness(40, 30, 40, 14) };
            header.ColumnDefinitions.Add(new ColumnDefinition());
            header.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var titles = new StackPanel();
            pageTitle = new TextBlock { FontSize = 26, FontWeight = FontWeights.SemiBold };
            pageSub = new TextBlock { FontSize = 13, Foreground = Brush("Muted"), Margin = new Thickness(0, 4, 0, 0), TextWrapping = TextWrapping.Wrap };
            titles.Children.Add(pageTitle); titles.Children.Add(pageSub);
            header.Children.Add(titles);
            var chip = new Border { Background = Brush("Card"), BorderBrush = Brush("Line"), BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(14), Padding = new Thickness(12, 5, 12, 5), VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(16, 4, 0, 0) };
            buildText = new TextBlock { FontSize = 11.5, Foreground = Brush("Muted") };
            chip.Child = buildText;
            Grid.SetColumn(chip, 1);
            header.Children.Add(chip);
            content.Children.Add(header);

            runningBanner = new Border { Margin = new Thickness(40, 0, 40, 12), Padding = new Thickness(14, 10, 14, 10), CornerRadius = new CornerRadius(9), Background = new SolidColorBrush(Color.FromArgb(0x22, 0xFF, 0xB5, 0x47)), BorderBrush = new SolidColorBrush(Color.FromArgb(0x55, 0xFF, 0xB5, 0x47)), BorderThickness = new Thickness(1), Visibility = Visibility.Collapsed };
            var bannerRow = new StackPanel { Orientation = Orientation.Horizontal };
            bannerRow.Children.Add(Glyph("", 14, Brush("Warn")));
            runningText = new TextBlock { Margin = new Thickness(10, 0, 0, 0), Foreground = Brush("Warn"), FontSize = 12.5, VerticalAlignment = VerticalAlignment.Center, TextWrapping = TextWrapping.Wrap };
            bannerRow.Children.Add(runningText);
            runningBanner.Child = bannerRow;
            Grid.SetRow(runningBanner, 1);
            content.Children.Add(runningBanner);

            scroller.Padding = new Thickness(40, 2, 32, 24);
            Grid.SetRow(scroller, 2);
            content.Children.Add(scroller);

            // footer
            var footer = footerBorder = new Border { Background = mica ? Brush("SideMica") : Brush("Side"), BorderBrush = Brush("Line"), BorderThickness = new Thickness(0, 1, 0, 0), Padding = new Thickness(40, 12, 32, 12) };
            Grid.SetRow(footer, 3);
            var fg = new Grid();
            fg.ColumnDefinitions.Add(new ColumnDefinition());
            fg.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var status = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            statusDot = new System.Windows.Shapes.Ellipse { Width = 8, Height = 8, Fill = Brush("Good"), VerticalAlignment = VerticalAlignment.Center };
            statusText = new TextBlock { Margin = new Thickness(10, 0, 0, 0), FontSize = 12.5, Foreground = Brush("Muted"), VerticalAlignment = VerticalAlignment.Center, TextTrimming = TextTrimming.CharacterEllipsis };
            status.Children.Add(statusDot); status.Children.Add(statusText);
            fg.Children.Add(status);
            var actions = new StackPanel { Orientation = Orientation.Horizontal };
            revertButton = new Button { Content = IconLabel("", "Revert", 7), Margin = new Thickness(0, 0, 8, 0), ToolTip = Tip("Read the files again and drop unsaved changes.") };
            revertButton.Click += delegate { Revert(); };
            saveButton = new Button { Content = IconLabel("", "Save", 7), ToolTip = Tip("Write the changes into options.ini, the layer's settings.ini and game-dir.txt. Only the changed values are rewritten; every comment stays. Play saves too.") };
            saveButton.Click += delegate { Save(); };
            actions.Children.Add(revertButton); actions.Children.Add(saveButton);
            Grid.SetColumn(actions, 1);
            fg.Children.Add(actions);
            footer.Child = fg;
            content.Children.Add(footer);

            grid.Children.Add(content);
            return grid;
        }

        static TextBlock Caption(string s, Thickness m)
        {
            return new TextBlock { Text = s, FontSize = 10.5, FontWeight = FontWeights.SemiBold, Foreground = Brush("Dim"), Margin = m, Opacity = 1 };
        }

        static object Tip(string s)
        {
            return new TextBlock { Text = s, TextWrapping = TextWrapping.Wrap, MaxWidth = 440, LineHeight = 17 };
        }

        // =====================================================================================
        //  Pages
        // =====================================================================================

        void BuildPages()
        {
            // Game
            var game = new StackPanel();
            game.Children.Add(GroupTitle("Game folder"));
            var gameCard = Card();
            var gdRow = new Grid { Margin = new Thickness(20, 16, 20, 16) };
            gdRow.ColumnDefinitions.Add(new ColumnDefinition());
            gdRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var gdLeft = new StackPanel();
            gdLeft.Children.Add(Text("Folder of the game", 13.5, null, FontWeights.SemiBold));
            gdLeft.Children.Add(Text("Your game folder: the one that holds the game's MicrosoftGame.config and its exe (kept in game-dir.txt).", 12, Brush("Muted")));
            gameDirBox = new TextBox { IsReadOnly = true, Margin = new Thickness(0, 10, 0, 0) };
            gdLeft.Children.Add(gameDirBox);
            gameDirState = new TextBlock { FontSize = 12, Margin = new Thickness(2, 7, 0, 0) };
            gdLeft.Children.Add(gameDirState);
            gdRow.Children.Add(gdLeft);
            var browse = new Button { Content = IconLabel("", "Browse…", 7), VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(14, 50, 0, 0) };
            browse.Click += delegate { BrowseGame(); };
            Grid.SetColumn(browse, 1);
            gdRow.Children.Add(browse);
            lockable.Add(browse);
            ((StackPanel)gameCard.Child).Children.Add(gdRow);
            game.Children.Add(gameCard);

            game.Children.Add(GroupTitle("Add-ons"));
            var ownedCard = Card();
            ownedBox = new TextBox { Width = 300 };
            ownedBox.TextChanged += delegate { if (!suppress) UpdateDirty(); };
            lockable.Add(ownedBox);
            Spec ownedSpec = SpecParser.Parse(optionsIni).FirstOrDefault(s => s.Key == "owned");
            AddRow(ownedCard, "Add-ons you own", "Store ids of add-ons owned on your account, separated by commas. Empty: none.", ownedSpec != null ? string.Join("\n", ownedSpec.Comment) : null, ownedBox, null, "options.ini · owned");
            game.Children.Add(ownedCard);

            game.Children.Add(GroupTitle("Input and files"));
            var filesCard = Card();
            var bindBtn = new Button { Content = IconLabel("", "Edit bindings", 7) };
            bindBtn.Content = IconLabel("", "Keyboard & mouse", 7);
            bindBtn.Click += delegate { SelectPage("kbm"); };
            AddRow(filesCard, "Keyboard and mouse", "Mouse and keyboard as a pad, bound in bindings.ini: its switches, the tools they need and the keys are on their own page.", null, bindBtn, null, "bindings.ini");
            var dataBtn = new Button { Content = IconLabel("", "Open data", 7) };
            dataBtn.Click += delegate { OpenPath(Path.Combine(root, "data"), false); };
            AddRow(filesCard, "Saves and settings", "data\\ holds the game's saves and the layer's settings. Move it over when you set up a newer copy.", null, dataBtn, null, "data\\");
            minimizeSwitch = new CheckBox { Style = StyleOf("Switch") };
            minimizeSwitch.Checked += delegate { SavePrefs(); };
            minimizeSwitch.Unchecked += delegate { SavePrefs(); };
            AddRow(filesCard, "Minimize the launcher while playing", "The launcher comes back when the game closes and reads the settings again (F10 in the game writes them).", null, minimizeSwitch, null, "launcher.ini");
            game.Children.Add(filesCard);
            AddControllerCard(game);   // Switches.cs: impulse triggers
            AddSavesCard(game);
            AddSteamCard(game);
            pageViews["game"] = game;

            // Display, Upscaling, Performance
            var display = KeysPage(new[] { "Output", "Picture" }, new[] { new[] { "@resolution", "@frame_rate", "sync_interval" }, new[] { "scaling_mode", "taa", "gamma", "@hdr", "@hdr_paper_white", "motion_blur", "motion_blur_limit", "motion_blur_scale" } });
            AddPictureSwitchCards(display);   // Switches.cs: screen effects, supersampling, the F9 panel's GPU temperature
            pageViews["display"] = display;
            var upscale = KeysPage(new[] { "Upscaler", "Frame generation" }, new[] { new[] { "upscaler", "upscaler_mode", "upscaler_sharpening" }, new[] { "frame_generation", "frame_generator", "reflex" } });
            AddRrCard(upscale);   // Switches.cs: DLSS Ray Reconstruction
            AddPresetsCard(upscale);
            pageViews["upscale"] = upscale;
            var perf = KeysPage(new[] { "Memory" }, new[] { PerfKeys });
            perf.Children.Add(GroupTitle("Shader and pipeline cache"));
            var cacheCard = Card();
            var cc = new Grid { Margin = new Thickness(20, 16, 20, 16) };
            cc.ColumnDefinitions.Add(new ColumnDefinition());
            cc.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var ccLeft = new StackPanel();
            cacheLine = Text("Reading the cache…", 13.5, null, FontWeights.SemiBold);
            cacheDetail = Text("", 12, Brush("Muted"));
            cacheDetail.Margin = new Thickness(0, 3, 0, 0);
            ccLeft.Children.Add(cacheLine); ccLeft.Children.Add(cacheDetail);
            ccLeft.Children.Add(Text("cache\\ holds the translated shaders and the compiled pipelines the game made; the first runs fill it and are slow to load. It is kept between packages: never delete it by hand. The clean-up below removes only compiled pipelines no recent run used.", 12, Brush("Dim")));
            ((TextBlock)ccLeft.Children[2]).Margin = new Thickness(0, 8, 0, 0);
            // Builds.cs: old compiled pipelines from earlier larp builds, freed after a confirm.
            var cleanRow = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 12, 0, 0) };
            cleanButton = new Button { Visibility = Visibility.Collapsed, Margin = new Thickness(0, 0, 12, 0), VerticalAlignment = VerticalAlignment.Top, ToolTip = Tip("Deletes compiled pipelines that none of the last 10 runs used and that are older than them (cache\\pipelines\\blobs only). Asks first; it cannot be undone, and the game compiles again any it needs.") };
            cleanButton.Click += delegate { CleanCache(); };
            lockable.Add(cleanButton);
            cleanRow.Children.Add(cleanButton);
            cleanText = Text("Looking for old pipelines…", 12, Brush("Muted"));
            cleanText.MaxWidth = 620;
            cleanText.VerticalAlignment = VerticalAlignment.Center;
            cleanRow.Children.Add(cleanText);
            ccLeft.Children.Add(cleanRow);
            cc.Children.Add(ccLeft);
            var openCache = new Button { Content = IconLabel("", "Open cache", 7), VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(14, 0, 0, 0) };
            openCache.Click += delegate { OpenPath(CacheDir, false); };
            Grid.SetColumn(openCache, 1);
            cc.Children.Add(openCache);
            ((StackPanel)cacheCard.Child).Children.Add(cc);
            perf.Children.Add(cacheCard);
            pageViews["perf"] = perf;

            // Advanced: everything else of the layer's file, with a filter.
            var adv = new StackPanel();
            var filterRow = new Grid { Margin = new Thickness(0, 0, 0, 6) };
            filterRow.ColumnDefinitions.Add(new ColumnDefinition());
            filterRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var fb = new Grid();
            filterBox = new TextBox { Padding = new Thickness(32, 0, 9, 0) };
            fb.Children.Add(filterBox);
            var mag = Glyph("", 12, Brush("Dim"));
            mag.Margin = new Thickness(12, 0, 0, 0); mag.IsHitTestVisible = false;
            fb.Children.Add(mag);
            var hint = new TextBlock { Text = "Filter settings", Foreground = Brush("Dim"), FontSize = 12.5, Margin = new Thickness(35, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center, IsHitTestVisible = false };
            fb.Children.Add(hint);
            filterBox.TextChanged += delegate { hint.Visibility = filterBox.Text.Length == 0 ? Visibility.Visible : Visibility.Collapsed; ApplyFilter(); };
            filterRow.Children.Add(fb);
            var resetUntested = new Button { Content = IconLabel("", "Untested to default", 7), Margin = new Thickness(12, 0, 0, 0), ToolTip = Tip("Sets every untested setting back to default (the game's own value). Save to write it.") };
            resetUntested.Click += delegate { ResetSection("untested"); };
            lockable.Add(resetUntested);
            Grid.SetColumn(resetUntested, 1);
            filterRow.Children.Add(resetUntested);
            adv.Children.Add(filterRow);
            advancedList = new StackPanel();
            adv.Children.Add(advancedList);
            var placed = new HashSet<string>(DisplayKeys.Concat(UpscaleKeys).Concat(PerfKeys), StringComparer.OrdinalIgnoreCase);
            foreach (var group in items.Where(i => i.File == Src.Settings && !placed.Contains(i.Spec.Key)).GroupBy(i => i.Spec.Section))
            {
                string name = group.Key == "untested" ? "Untested — effect on PC unknown" : group.Key == "picture" ? "Picture" : SpecParser.Humanize(group.Key);
                var t = GroupTitle(name);
                advancedList.Children.Add(t);
                var card = Card();
                foreach (var it in group) AddItemRow(card, it);
                advancedList.Children.Add(card);
                card.Tag = t;
            }
            if (!settingsIni.Exists)
            {
                var note = Card();
                ((StackPanel)note.Child).Children.Add(new TextBlock { Text = "The layer writes its settings.ini under data\\ at the game's first start. Start the game once to set these.", Margin = new Thickness(20, 16, 20, 16), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap });
                adv.Children.Add(note);
            }
            pageViews["advanced"] = adv;
            pageViews["kbm"] = BuildKbmPage();
            pageViews["keys"] = BuildKeysPage();
            pageViews["mods"] = BuildModsPage();
            pageViews["help"] = BuildHelpPage();
            pageViews["home"] = BuildHomePage();
        }

        StackPanel KeysPage(string[] groups, string[][] keys)
        {
            var page = new StackPanel();
            for (int g = 0; g < groups.Length; g++)
            {
                var card = Card();
                int n = 0;
                foreach (string k in keys[g])
                {
                    Item it;
                    if (!byKey.TryGetValue(k, out it)) continue;
                    AddItemRow(card, it);
                    n++;
                }
                if (n == 0) continue;
                page.Children.Add(GroupTitle(groups[g]));
                page.Children.Add(card);
            }
            return page;
        }

        static TextBlock GroupTitle(string s)
        {
            return new TextBlock { Text = s.ToUpperInvariant(), FontSize = 11, FontWeight = FontWeights.SemiBold, Foreground = Brush("Dim"), Margin = new Thickness(4, 18, 0, 9) };
        }

        static Border Card()
        {
            return new Border { Background = Brush("Card"), BorderBrush = Brush("CardLine"), BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(12), Child = new StackPanel() };
        }

        void AddItemRow(Border card, Item it)
        {
            var combo = new ComboBox { Width = 236 };
            foreach (string v in it.Spec.Values) combo.Items.Add(new ComboBoxItem { Content = Pretty(it, v), Tag = v });
            combo.SelectionChanged += delegate
            {
                if (suppress) return;
                var sel = combo.SelectedItem as ComboBoxItem;
                if (sel == null) return;
                it.Current = (string)sel.Tag;
                UpdateDirty();
                if (it.File == Src.Settings && it.Spec.Key == "upscaler") UpdateNativeLabel();
            };
            it.Combo = combo;
            lockable.Add(combo);
            string file = it.File == Src.Options ? "options.ini" : "the layer's settings.ini";
            var tip = new StringBuilder();
            if (it.Spec.Comment.Count > 0) tip.Append(string.Join("\n", it.Spec.Comment));
            if (it.File == Src.Options && Shadowed.Contains(it.Spec.Key))
                tip.Append("\n\nWins over the same setting in the layer's settings.ini and the F10 menu: the launcher passes it at each start.");
            if (it.File == Src.Settings && it.Spec.Key == "upscaler_mode" && it.Spec.Values.Contains("native"))
                tip.Append("\n\nNative: the full size, the upscaler's anti-aliasing alone. With the DLSS upscaler that is DLAA, so it reads Native (DLAA) then; it is saved as native either way.");
            string where = file + " · " + it.Spec.Key;
            string about = it.Spec.About ?? "";
            var dot = AddRow(card, it.Spec.Label, about, tip.ToString(), combo, it, where);
            it.Dot = dot;
            it.Search = (it.Spec.Key + " " + it.Spec.Label + " " + about + " " + it.Spec.Notes).ToLowerInvariant();
        }

        /// A row: label and description at the left, the control at the right; a dot marks an unsaved change.
        FrameworkElement AddRow(Border card, string label, string about, string tooltip, FrameworkElement control, Item it, string where)
        {
            var panel = (StackPanel)card.Child;
            if (panel.Children.Count > 0)
                panel.Children.Add(new Border { Height = 1, Background = Brush("CardLine"), Margin = new Thickness(20, 0, 20, 0) });
            var row = new Grid { Margin = new Thickness(20, 14, 20, 14), Background = Brushes.Transparent };
            row.ColumnDefinitions.Add(new ColumnDefinition());
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var left = new StackPanel { Margin = new Thickness(0, 0, 24, 0), VerticalAlignment = VerticalAlignment.Center };
            var head = new StackPanel { Orientation = Orientation.Horizontal };
            head.Children.Add(new TextBlock { Text = label, FontSize = 13.5, FontWeight = FontWeights.SemiBold });
            var dot = new Border { Width = 7, Height = 7, CornerRadius = new CornerRadius(4), Background = Brush("AccentGrad"), Margin = new Thickness(8, 2, 0, 0), VerticalAlignment = VerticalAlignment.Center, Visibility = Visibility.Collapsed, ToolTip = "Changed, not saved yet" };
            head.Children.Add(dot);
            left.Children.Add(head);
            if (!string.IsNullOrEmpty(about))
                left.Children.Add(new TextBlock { Text = about, FontSize = 12, Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 3, 0, 0), LineHeight = 17 });
            row.Children.Add(left);
            control.VerticalAlignment = VerticalAlignment.Center;
            Grid.SetColumn(control, 1);
            row.Children.Add(control);
            var tipText = string.IsNullOrEmpty(tooltip) ? about : tooltip;
            tipText = (tipText ?? "").Trim() + "\n\n" + where;
            row.ToolTip = Tip(tipText.Trim());
            ToolTipService.SetInitialShowDelay(row, 550);
            ToolTipService.SetShowDuration(row, 30000);
            panel.Children.Add(row);
            if (it != null) it.Row = row;
            return dot;
        }

        static string Pretty(Item it, string v)
        {
            string key = it.Spec.Key;
            if (it.File == Src.Options)
            {
                if (key == "frame_rate") return v + " fps";
                if (key == "resolution") return v == "default" ? "Game's own (3840 × 2160)" : v.Replace("x", " × ");
                if (key == "stream_budget") { int n; return int.TryParse(v, out n) ? n.ToString("N0", CultureInfo.InvariantCulture) + " MB" : "Game's own"; }
                if (key == "hdr_paper_white") return v == "default" ? "150 nits (the layer's own)" : v + " nits";
            }
            switch (v)
            {
                case "default": return "Default";
                case "off": return "Off";
                case "on": return "On";
                case "boost": return "On + Boost";
                case "dlss": return key == "frame_generator" ? "NVIDIA DLSS FG" : "NVIDIA DLSS";
                case "fsr": return key == "frame_generator" ? "AMD FSR FG" : "AMD FSR";
            }
            if (key == "frame_generation") return v.Replace("x", "×");
            if (key == "upscaler_mode" || key == "texture_detail") return char.ToUpperInvariant(v[0]) + v.Substring(1);
            if (Regex.IsMatch(v, "^[a-z]")) return char.ToUpperInvariant(v[0]) + v.Substring(1);
            return v;
        }

        /// The Upscaler mode's native choice reads "Native (DLAA)" while the upscaler is DLSS (as Darner e1c54281: the
        /// shown name says DLAA; the saved value stays native), "Native" otherwise.
        void UpdateNativeLabel()
        {
            Item mode, up;
            if (!byKey.TryGetValue("upscaler_mode", out mode) || mode.Combo == null) return;
            bool dlss = byKey.TryGetValue("upscaler", out up) && string.Equals(up.Current, "dlss", StringComparison.OrdinalIgnoreCase);
            foreach (ComboBoxItem ci in mode.Combo.Items)
            {
                if (!string.Equals((string)ci.Tag, "native", StringComparison.OrdinalIgnoreCase)) continue;
                string text = dlss ? "Native (DLAA)" : "Native";
                if (Equals(ci.Content, text)) return;
                ci.Content = text;
                if (mode.Combo.SelectedItem == ci)
                {
                    // The closed box shows the text it had when chosen: choose it again, quietly.
                    bool was = suppress;
                    suppress = true;
                    mode.Combo.SelectedIndex = -1;
                    mode.Combo.SelectedItem = ci;
                    suppress = was;
                }
                return;
            }
        }

        void ApplyValues()
        {
            suppress = true;
            foreach (var it in items)
            {
                if (it.Toggle != null) { it.Toggle.IsChecked = !string.Equals(it.Current, "off", StringComparison.OrdinalIgnoreCase); continue; }
                if (it.Combo == null) continue;
                ComboBoxItem match = null;
                foreach (ComboBoxItem ci in it.Combo.Items)
                    if (string.Equals((string)ci.Tag, it.Current, StringComparison.OrdinalIgnoreCase)) { match = ci; break; }
                if (match == null)
                {
                    // A value the comment does not list: shown as it is, so that saving keeps it.
                    match = new ComboBoxItem { Content = it.Current + "  (not listed)", Tag = it.Current };
                    it.Combo.Items.Add(match);
                }
                it.Combo.SelectedItem = match;
            }
            if (ownedBox != null) ownedBox.Text = ownedSaved;
            suppress = false;
            UpdateNativeLabel();
            UpdateGameDir();
            UpdateKbmRows();
        }

        void ResetSection(string section)
        {
            foreach (var it in items.Where(i => i.Spec.Section == section && i.Combo != null))
            {
                foreach (ComboBoxItem ci in it.Combo.Items)
                    if ((string)ci.Tag == "default") { it.Combo.SelectedItem = ci; break; }
            }
        }

        void ApplyFilter()
        {
            string q = filterBox.Text.Trim().ToLowerInvariant();
            foreach (var child in advancedList.Children.OfType<Border>())
            {
                var panel = (StackPanel)child.Child;
                int shown = 0;
                UIElement lastSep = null;
                foreach (UIElement e in panel.Children)
                {
                    var row = e as Grid;
                    if (row == null) { lastSep = e; continue; }
                    var it = items.FirstOrDefault(i => i.Row == row);
                    bool vis = q.Length == 0 || (it != null && it.Search.Contains(q));
                    row.Visibility = vis ? Visibility.Visible : Visibility.Collapsed;
                    if (lastSep != null) lastSep.Visibility = vis && shown > 0 ? Visibility.Visible : Visibility.Collapsed;
                    if (vis) shown++;
                    lastSep = null;
                }
                child.Visibility = shown > 0 ? Visibility.Visible : Visibility.Collapsed;
                var title = child.Tag as UIElement;
                if (title != null) title.Visibility = child.Visibility;
            }
        }

        string currentPage;

        void SelectPage(string id)
        {
            var p = Pages.First(x => x[0] == id);
            // Checking the nav button runs this again through its Checked handler.
            if (navButtons[id].IsChecked != true) { navButtons[id].IsChecked = true; return; }
            currentPage = id;
            pageTitle.Text = id == "upscale" ? "Upscaling & frame generation" : p[1];
            pageSub.Text = p[3];
            header.Visibility = id == "home" ? Visibility.Collapsed : Visibility.Visible;
            scroller.Padding = id == "home" ? new Thickness(28, 24, 24, 24) : new Thickness(40, 2, 32, 24);
            scroller.Content = pageViews[id];
            scroller.ScrollToTop();
            if (id == "kbm") { FillKeys(); UpdateKbmRows(); }
            if (id == "mods") FillMods();
            if (id == "help") FillRuns();
            if (id == "home") FillHome();
            MoveIndicator(id);
            FadeIn(pageViews[id] as Panel);
        }

        bool AnyDirty()
        {
            return items.Any(i => i.Dirty) || gameDirCurrent != gameDirSaved || (ownedBox != null && NormalizeOwned(ownedBox.Text) != ownedSaved);
        }

        int lastDirty = -1;

        void UpdateDirty()
        {
            int n = 0;
            foreach (var it in items)
            {
                bool d = it.Dirty;
                if (it.Dot != null) it.Dot.Visibility = d ? Visibility.Visible : Visibility.Collapsed;
                if (d) n++;
            }
            if (ownedBox != null && NormalizeOwned(ownedBox.Text) != ownedSaved) n++;
            if (gameDirCurrent != gameDirSaved) n++;
            saveButton.IsEnabled = n > 0 && !gameRunning;
            revertButton.IsEnabled = n > 0;
            if (n == lastDirty) return;
            lastDirty = n;
            if (n > 0) SetStatus(n == 1 ? "1 unsaved change." : n + " unsaved changes.", "info");
            else if (statusText.Text.Contains("unsaved")) SetStatus("Ready.", "ok");
        }

        void UpdateGameDir()
        {
            gameDirBox.Text = gameDirCurrent.Length > 0 ? gameDirCurrent : "Not set";
            bool ok = GameFolderOk(gameDirCurrent);
            gameDirState.Text = gameDirCurrent.Length == 0 ? "✖  No folder yet: choose your game folder to play." : ok ? "✔  The game's config and exe found" : "✖  No game here: choose the folder with the game's MicrosoftGame.config";
            gameDirState.Foreground = ok ? Brush("Good") : Brush("Bad");
        }

        void BrowseGame()
        {
            var dlg = new Microsoft.Win32.OpenFileDialog
            {
                Title = "Choose MicrosoftGame.config in your game folder",
                Filter = "Game config (MicrosoftGame.config)|MicrosoftGame.config",
                CheckFileExists = true,
            };
            if (gameDirCurrent.Length > 0 && Directory.Exists(gameDirCurrent)) dlg.InitialDirectory = gameDirCurrent;
            if (dlg.ShowDialog(this) != true) return;
            if (!GameFolderOk(Path.GetDirectoryName(dlg.FileName)))
            {
                SetStatus("That folder has no game: its MicrosoftGame.config names no exe that is there.", "bad");
                return;
            }
            gameDirCurrent = Path.GetDirectoryName(dlg.FileName);
            UpdateGameDir();
            UpdateDirty();
        }

        // =====================================================================================
        //  Running game, Play
        // =====================================================================================

        static bool IsGameRunning()
        {
            foreach (string name in new[] { "off-record", "larp", "larp-diag" })
            {
                var ps = Process.GetProcessesByName(name);
                bool any = ps.Length > 0;
                foreach (var p in ps) p.Dispose();
                if (any) return true;
            }
            return false;
        }

        void RefreshRunning()
        {
            bool was = gameRunning;
            bool warming = warmProc != null;
            gameRunning = IsGameRunning() && !warming;
            bool busy = gameRunning || launching;
            runningBanner.Visibility = busy ? Visibility.Visible : Visibility.Collapsed;
            runningText.Text = launching && !gameRunning ? "Starting the game…" : "The game is running. Settings are locked while it runs: change them in the game with F10 (they are read here again when it closes).";
            foreach (var c in lockable) c.IsEnabled = !busy && !warming;
            playButton.IsEnabled = sidePlay.IsEnabled = !busy; // during a pre-compile too: Play stops it first
            playLabel.Text = sidePlayLabel.Text = busy ? "RUNNING" : "PLAY";
            if (playNoMods != null) playNoMods.IsEnabled = !busy;
            if (cleanButton != null) cleanButton.IsEnabled = !busy && !warming;
            if (opts.DirectPlay && gameRunning) HideSplash();
            precompileButton.IsEnabled = !busy;
            if (busy && checksText != null) checksText.Visibility = Visibility.Collapsed;
            if (was && !gameRunning && !launching)
            {
                // F10 in the game writes settings.ini: show what it holds now.
                if (!AnyDirty()) { LoadAll(); ApplyValues(); }
                // Tools installed while the game ran: check again.
                ScanToolsAsync();
                // A pre-compile that had to wait for the game to close.
                MaybeAutoWarm();
            }
            UpdateDirty();
            if (gameRunning && !was) SetStatus("Game running.", "info");
        }

        void Play() { Play(opts.NoMods); }

        /// noMods: Play without mods (no shader packs, no key profile) for this start only.
        void Play(bool noMods)
        {
            if (launching || IsGameRunning()) return;
            if (warmProc != null)
            {
                // Play is open during a pre-compile: it stops it, then starts the game once larp warm has ended.
                playAfterWarm = noMods ? 2 : 1;
                TogglePrecompile();
                SetStatus("Stopping the pre-compile to start the game…", "info");
                return;
            }
            if (!GameFolderOk(gameDirCurrent))
            {
                SelectPage("game");
                SetStatus("Choose your game folder first (the one with the game's MicrosoftGame.config).", "bad");
                return;
            }
            if (!Save()) return;
            if (!File.Exists(LarpExePath)) { SetStatus(ExeName + " is missing in bin\\: the package is incomplete.", "bad"); return; }
            // larp keeps only the newest save: copy the saves folder first (Saves.cs).
            string savesNote = BackupSaves("play", false);
            var psi = StartEnvironment();
            // Mods (Mods.cs): the shader packs put together in mods-active\shader-replace, a key profile; never bin\.
            string modsNote;
            try { modsNote = ApplyModsForLaunch(psi, noMods, false); }
            catch (Exception e) { SetStatus("The mods could not be put in place: " + e.Message + ". Try Play without mods.", "bad"); return; }
            bool s = seriesS.IsChecked == true, intro = introSwitch.IsChecked == true;
            var env = EnvOf(psi);
            launchOutput.Clear();
            if (savesNote != null) lock (launchOutput) launchOutput.Add("launcher: " + savesNote);
            lock (launchOutput) launchOutput.Add("launcher: " + AppName + " " + AppVersion + "; " + modsNote);
            ChecksAtPlay();
            launching = true;
            StartRunWatch();
            FillSaveBackups();
            SetStatus("Starting the game as an Xbox Series " + (s ? "S" : "X") + "…", "info");
            RefreshRunning();
            if (minimizeSwitch.IsChecked == true && !opts.PlayAndExit && !opts.DirectPlay)
            {
                var t = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2.5) };
                t.Tick += delegate { t.Stop(); if (launching) WindowState = WindowState.Minimized; };
                t.Start();
            }
            // Start.cs: the environment, then off-record.exe itself; the run is waited for off the window's thread.
            string bin = Bin;
            // launcher.ini gpu_crash_data = on: the layer's device-removed data (LARP_D3D12_DRED), so a graphics-card
            // crash (0x887A0005) names the work the card stopped in. Slower, so only while hunting a crash.
            string prefsPath = PrefsPath;
            IntPtr owner = IntPtr.Zero;
            try { owner = new WindowInteropHelper(this).Handle; } catch { }
            bool crashData = false;
            try { crashData = string.Equals((IniFile.Load(PrefsPath).Get("gpu_crash_data") ?? "").Trim(), "on", StringComparison.OrdinalIgnoreCase); } catch { }
            List<string> gpus = new List<string>();
            // Switches.cs: launcher.ini's switches (Ray Reconstruction needs the card's name).
            var switches = SwitchPrefs();
            if (LarpSwitches.On(switches[LarpSwitches.RrKey], false)) try { gpus = GpuLines(); } catch { }
            Item upscalerItem;
            string upscaler = byKey.TryGetValue("upscaler", out upscalerItem) ? upscalerItem.Current : null;
            Item resolutionItem;
            string resolution = byKey.TryGetValue("@resolution", out resolutionItem) ? resolutionItem.Current : null;
            System.Threading.Tasks.Task.Run(() =>
            {
                int code = 1;
                StartPlan plan = null;
                try
                {
                    plan = LarpStart.Plan(bin, s, intro, false, env);
                    if (plan.Error != null) { Said(plan, "! " + plan.Error); }
                    else
                    {
                        LarpStart.KeepRuns(plan);
                        LarpStart.NvShaderHeap(plan, prefsPath, owner);
                        string switchWarn = LarpSwitches.Apply(plan, switches, false, gpus, upscaler, resolution);
                        if (switchWarn != null) Dispatcher.BeginInvoke(new Action(() => SetStatus(switchWarn, "warn")));
                        if (crashData)
                        {
                            plan.Env["LARP_D3D12_DRED"] = "1";
                            plan.Said.Add("gpu crash data: on (launcher.ini gpu_crash_data; slower, for catching a graphics-card crash)");
                        }
                        plan.Said.Add("game: " + plan.Title + ", as an Xbox Series " + (s ? "S" : "X"));
                        plan.Said.Add("options.ini: " + plan.Opt["frame_rate"] + " frames a second, stream budget " + plan.Opt["stream_budget"]);
                        plan.Said.Add("log:  " + plan.Log);
                        using (var run = LarpStart.StartRun(plan))
                        {
                            LarpStart.KbmAfterStart(plan, run.Id);
                            Said(plan, null);
                            code = run.WaitForExit();
                        }
                        LarpStart.MergeErr(plan);
                        Said(plan, "exit " + code);
                    }
                }
                catch (Exception e)
                {
                    if (plan != null) Said(plan, null);
                    lock (launchOutput) launchOutput.Add("! Could not start the layer: " + e.Message);
                }
                int done = code;
                Dispatcher.BeginInvoke(new Action(() => OnLaunchExited(done)));
            });
        }

        /// What a start's plan printed, into launcher.log's lines (then the extra line, if any).
        void Said(StartPlan plan, string extra)
        {
            lock (launchOutput)
            {
                launchOutput.AddRange(plan.Said);
                if (extra != null) launchOutput.Add(extra);
            }
            plan.Said.Clear();
        }

        /// The environment a start gets: the launcher's own without any LARP_* variable, PATH as Windows has it now.
        ProcessStartInfo StartEnvironment()
        {
            var psi = new ProcessStartInfo(LarpExePath);
            foreach (string k in psi.EnvironmentVariables.Keys.Cast<string>().Where(k => k.StartsWith("LARP_", StringComparison.OrdinalIgnoreCase)).ToList())
                psi.EnvironmentVariables.Remove(k);
            psi.EnvironmentVariables["PATH"] = FreshPath(); // tools installed from the keyboard-and-mouse page since the launcher started
            return psi;
        }

        static Dictionary<string, string> EnvOf(ProcessStartInfo psi)
        {
            var d = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (string k in psi.EnvironmentVariables.Keys) d[k] = psi.EnvironmentVariables[k];
            return d;
        }

        void OnLaunchExited(int realCode)
        {
            int code = opts.FakeExit != int.MinValue ? opts.FakeExit : realCode;
            launching = false;
            StopRunWatch();
            bool hung = hangNoticed;
            string crash = CrashNote(code);
            if (crash != null && lastPlayMods > 0) crash += " Mods were on (" + lastPlayMods + "): try Play without mods.";
            if (WindowState == WindowState.Minimized) WindowState = WindowState.Normal;
            Activate();
            string err;
            lock (launchOutput)
            {
                err = launchOutput.Where(l => l.StartsWith("! ")).Select(l => l.Substring(2).Trim()).FirstOrDefault(l => l.Length > 0 && !l.StartsWith("At ") && !l.StartsWith("+"));
                try { Directory.CreateDirectory(Path.Combine(root, "logs")); File.WriteAllLines(Path.Combine(root, "logs", "launcher.log"), launchOutput); } catch { }
            }
            RefreshRunning();
            if (opts.DirectPlay) { FinishDirectPlay(code, crash); return; }
            if (opts.PlayAndExit)
            {
                if (opts.SummaryResult != null) WriteSummaryResult(LogPath, code, hung, crash);
                Close();
                return;
            }
            if (crash != null) SetStatus(crash + " Zip logs (below Play) packs that run's log for a bug report.", "bad");
            else if (code == 0) SetStatus("The game closed.", "ok");
            else if (err != null) SetStatus("The launch failed: " + err, "bad");
            else SetStatus("The game ended with code " + ExitCodeText(code) + ". The log has the details (Log, below Play).", "warn");
            LoadSessionAsync(code, hung);
            FillSaveBackups();
            ShowChecks(QuickChecks(false));
        }

        /// Tests: the last session's summary (and the crash note) as plain lines.
        void WriteSummaryResult(string log, int? code, bool hung, string crash)
        {
            var sb = new StringBuilder();
            try
            {
                var s = ReadSummary(log, code, hung);
                var ci = CultureInfo.InvariantCulture;
                sb.AppendLine("log = " + log);
                sb.AppendLine("times = " + (s.HasTimes ? s.Start.ToString("yyyy-MM-dd HH:mm:ss", ci) + " .. " + s.End.ToString("yyyy-MM-dd HH:mm:ss", ci) : "none"));
                sb.AppendLine("avg_fps = " + s.AvgFps.ToString("0.00", ci) + " over " + s.FpsSeconds + " s; frame " + s.AvgFrameMs.ToString("0.00", ci) + " ms, preparing " + s.AvgPrepMs.ToString("0.00", ci) + " ms");
                sb.AppendLine("low1_fps = " + s.Low1Fps.ToString("0.00", ci));
                sb.AppendLine("hitches = " + s.Hitches + " of " + s.Windows + " windows; longest " + s.LongestMs.ToString("0.0", ci) + " ms");
                sb.AppendLine("peak_card_mb = " + s.PeakCardMb + " of " + s.BudgetMb);
                sb.AppendLine("settings = cap " + s.TargetFps + ", " + s.Upscaler + " " + s.UpscalerMode + ", textures " + s.TextureDetail);
                sb.AppendLine("stalls = " + s.Stalls);
                sb.AppendLine("ending = " + (s.Crashed ? "crashed: " : "ok: ") + s.Ending);
                foreach (string h in s.Hints) sb.AppendLine("hint = " + h);
                sb.AppendLine("heap = " + s.HeapSamples + " readings, " + s.HeapFirstMb.ToString("0", ci) + " -> " + s.HeapLastMb.ToString("0", ci) + " MB over " + s.HeapMinutes.ToString("0.0", ci) + " min, slope " + s.HeapSlope.ToString("0.0", ci) + " MB/min");
                sb.AppendLine("census = " + s.CensusLines + ", sampler_warns = " + s.SamplerWarns);
                sb.AppendLine("hdr = " + (s.HdrNotTaken ? "not-taken" : s.HdrNoWindows ? "windows-sdr" : s.HdrAskFailed ? "ask-failed" : s.HdrOn ? (s.HdrBasePlane ? "on presented" : "on") : "none"));
                sb.AppendLine("pipelines = made " + s.PipelinesMade + ", listed " + s.PipelinesListed + ", from_cache " + s.FromCache + ", compiled " + s.Compiled);
                sb.AppendLine("end_line = " + (s.EndLine ? "yes" : "no") + ", device_lost = " + (s.DeviceLost ? "yes" : "no") + ", fault = " + (s.FaultLine ? "yes" : "no"));
                var health = HealthOf(s);
                sb.AppendLine("health = " + health[0]);
                sb.AppendLine("health_detail = " + health[1]);
                sb.AppendLine("health_state = " + health[2]);
            }
            catch (Exception e) { sb.AppendLine("summary failed: " + e.Message); }
            sb.AppendLine("crash_note = " + (crash ?? "none"));
            try { File.WriteAllText(opts.SummaryResult, sb.ToString()); } catch { }
        }

        // =====================================================================================
        //  Pre-compile
        // =====================================================================================

        static readonly Regex WarmLine = new Regex(@"^\s*warm\s+(\d+)\s*/\s*(\d+)", RegexOptions.Compiled);
        bool warmUnsupported;

        void TogglePrecompile()
        {
            if (warmProc != null)
            {
                // larp warm itself (a blob is written to a temporary name and renamed, so a cut-off run loses only
                // what was not written yet).
                try { warmProc.Kill(); } catch { }
                warmCancelled = true;
                return;
            }
            if (IsGameRunning()) { SetStatus("Close the game first: it compiles into the same cache.", "warn"); return; }
            if (!File.Exists(LarpExePath)) { SetStatus(ExeName + " is missing in bin\\: the package is incomplete.", "bad"); return; }
            // `larp warm` with the same switches as a run (Start.cs, as launch.ps1 -Warm), so its translations and
            // blobs are the run's; it prints `warm <made>/<of>` lines, then `warm done: ...`; its error output goes to
            // logs\warm.log.
            var envPsi = StartEnvironment();
            // The pre-compile sees the shaders the game will: the enabled shader packs too (Mods.cs).
            try { ApplyModsForLaunch(envPsi, false, true); }
            catch (Exception e) { SetStatus("The mods could not be put in place: " + e.Message, "bad"); return; }
            var plan = LarpStart.Plan(Bin, false, false, true, EnvOf(envPsi));
            if (plan.Error != null) { SetStatus("The pre-compile cannot start: " + plan.Error, "bad"); return; }
            // Switches.cs: those that change larp's translations (Ray Reconstruction, five screen effects), as Play has them.
            {
                var sw = SwitchPrefs();
                var gpus = new List<string>();
                if (LarpSwitches.On(sw[LarpSwitches.RrKey], false)) try { gpus = GpuLines(); } catch { }
                Item up;
                LarpSwitches.Apply(plan, sw, true, gpus, byKey.TryGetValue("upscaler", out up) ? up.Current : null, null);
            }
            var psi = LarpStart.WarmStartInfo(plan);
            var errs = new StringBuilder();
            string doneLine = null;
            warmCancelled = false;
            warmMd5 = Md5Full(LarpExePath);
            try
            {
                var p = new Process { StartInfo = psi, EnableRaisingEvents = true };
                p.OutputDataReceived += (s, e) =>
                {
                    if (e.Data == null) return;
                    if (e.Data.StartsWith("warm done", StringComparison.Ordinal)) { doneLine = e.Data; return; }
                    var m = WarmLine.Match(e.Data);
                    if (!m.Success) return;
                    long made = long.Parse(m.Groups[1].Value), total = long.Parse(m.Groups[2].Value);
                    Dispatcher.BeginInvoke(new Action(() =>
                    {
                        if (warmProc == null) return;
                        precompileBar.Maximum = Math.Max(1, total);
                        precompileBar.Value = made;
                        precompileText.Text = string.Format(CultureInfo.InvariantCulture, "Pipelines: {0:N0} of {1:N0}", made, total);
                    }));
                };
                System.Threading.Tasks.Task<string> errText = null;
                string warmLog = Path.Combine(plan.Here, "logs", "warm.log");
                p.Exited += delegate
                {
                    p.WaitForExit(); // the last output lines too
                    for (int i = 0; errText == null && i < 200; i++) System.Threading.Thread.Sleep(10);
                    string text = "";
                    try { text = errText.Result; } catch { }
                    lock (errs) errs.Append(text);
                    // As launch.ps1's Set-Content -Encoding utf8: a BOM, the text, a line end.
                    try { File.WriteAllText(warmLog, text + "\r\n", new UTF8Encoding(true)); } catch { }
                    Dispatcher.BeginInvoke(new Action(() => OnWarmExited(p, errs.ToString(), doneLine)));
                };
                p.Start();
                errText = p.StandardError.ReadToEndAsync();
                p.BeginOutputReadLine();
                warmProc = p;
                precompileBar.Value = 0;
                precompileBar.Visibility = Visibility.Visible;
                precompileText.Text = "Reading the list and the cache…";
                precompileButton.Content = IconLabel("", "Cancel pre-compile");
                SetStatus("Pre-compiling the game's pipelines…", "info");
                RefreshRunning();
            }
            catch (Exception e)
            {
                SetStatus("Could not start the layer: " + e.Message, "bad");
            }
        }

        bool warmCancelled;
        string warmMd5;
        /// Play pressed during a pre-compile: 1 = Play, 2 = Play without mods, once larp warm has ended.
        int playAfterWarm;

        void OnWarmExited(Process p, string errs, string doneLine)
        {
            p.WaitForExit();
            int code = p.ExitCode;
            p.Dispose();
            warmProc = null;
            precompileButton.Content = IconLabel("", "Pre-compile shaders");
            precompileBar.Visibility = Visibility.Collapsed;
            string log = "";
            try { log = File.ReadAllText(Path.Combine(root, "logs", "warm.log")); } catch { }
            // The one an update started on its own (Updates.cs): its result goes to updates\warm.txt; whatever it
            // was, Play is open again.
            string auto = autoWarmFor;
            autoWarmFor = null;
            const string playAnyway = " Play works, but the first cutscenes may stall.";
            if (warmCancelled)
            {
                SetStatus(auto != null ? "Pre-compile cancelled." + playAnyway : "Pre-compile cancelled; what was compiled is kept.", "warn");
                if (auto != null) RecordAutoWarm(auto, "cancelled");
            }
            else if (code == 0 && doneLine != null)
            {
                lastWarm = doneLine.Substring(doneLine.IndexOf(':') + 1).Trim();
                // Builds.cs: this larp.exe is pre-compiled.
                if (warmMd5 != null) { SetPref("warmed_for", warmMd5); SetPref("warm_declined", ""); }
                SetStatus(auto != null ? "New " + ExeName + " (" + auto + ") ready: pre-compile finished (" + lastWarm + ")." : "Pre-compile finished: " + lastWarm + ".", "ok");
                if (auto != null) RecordAutoWarm(auto, "done: " + lastWarm);
            }
            else if (log.Contains("unrecognized subcommand") || errs.Contains("parameter name 'Warm'"))
            {
                warmUnsupported = true;
                SetStatus("This build has no pre-compile mode yet: the game compiles the listed pipelines itself while its menu shows.", "warn");
                if (auto != null) RecordAutoWarm(auto, "unsupported by this build");
            }
            else if (auto != null)
            {
                SetStatus("Pre-compile failed (code " + code + ")." + playAnyway + " See logs\\warm.log.", "warn");
                RecordAutoWarm(auto, "failed (code " + code + ")");
            }
            else SetStatus("Pre-compile stopped (code " + code + "): logs\\warm.log has the details.", "bad");
            precompileButton.Content = PrecompileLabel();
            RefreshRunning();
            ScanCacheAsync();
            if (heroLine != null) FillHome();
            if (opts.PrecompileResult != null) { WriteWarmResult(); Close(); }
            else if (opts.AutoWarmResult != null) Close();
            else if (playAfterWarm != 0)
            {
                bool nm = playAfterWarm == 2;
                playAfterWarm = 0;
                Play(nm);
            }
        }

        DateTime warmStarted;

        void WriteWarmResult()
        {
            try
            {
                File.WriteAllText(opts.PrecompileResult, "status: " + statusText.Text + Environment.NewLine + "seconds: " + (DateTime.Now - warmStarted).TotalSeconds.ToString("0.0", CultureInfo.InvariantCulture) + Environment.NewLine);
            }
            catch { }
        }

        string lastWarm;

        void ScanCacheAsync()
        {
            string dir = CacheDir;
            ThreadPool.QueueUserWorkItem(delegate
            {
                long blobs = 0, blobBytes = 0, otherBlobs = 0, otherBytes = 0, shaders = 0, shaderBytes = 0, listed = -1;
                string blobFolder = null;
                try
                {
                    // Builds.cs: the current build's folder (larp 1.3's scoped blobs-windows-v1-*, or legacy blobs\),
                    // and what the other folders hold.
                    var dirs = BlobDirs(Path.Combine(dir, "pipelines"));
                    var cur = CurrentBlobDir(dirs);
                    foreach (var d in dirs)
                        if (d == cur) { blobs = d.Files; blobBytes = d.Bytes; blobFolder = d.Dir.Name; }
                        else { otherBlobs += d.Files; otherBytes += d.Bytes; }
                    string s = Path.Combine(dir, "shaders");
                    if (Directory.Exists(s))
                        foreach (var f in new DirectoryInfo(s).EnumerateFiles("*", SearchOption.AllDirectories)) { shaders++; shaderBytes += f.Length; }
                    listed = CountListed(Path.Combine(dir, "pipelines", "created-pipelines.bin"));
                }
                catch { }
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    var ci = CultureInfo.InvariantCulture;
                    ShowShaderStat(blobs, listed);
                    if (blobs == 0 && otherBlobs == 0 && shaders == 0 && listed <= 0)
                    {
                        cacheLine.Text = "The cache is empty";
                        cacheDetail.Text = "The first start translates the shaders and compiles the pipelines: its loading takes minutes.";
                        precompileText.Text = "First start: building shaders for your PC. This takes several minutes, once.";
                        precompileButton.Content = PrecompileLabel();
                        return;
                    }
                    cacheLine.Text = string.Format(ci, "{0:N0} compiled pipelines  ·  {1}", blobs, Size(blobBytes));
                    cacheDetail.Text = string.Format(ci, "{0:N0} pipelines listed from earlier runs  ·  {1:N0} translated shader files ({2})", Math.Max(0, listed), shaders, Size(shaderBytes)) +
                        (otherBlobs > 0 ? string.Format(ci, "  ·  {0:N0} more compiled for other builds, drivers or cards ({1})", otherBlobs, Size(otherBytes)) : "");
                    cacheLine.ToolTip = blobFolder != null ? "cache\\pipelines\\" + blobFolder : null;
                    if (warmProc == null)
                    {
                        precompileText.Text = lastWarm != null ? "Last run: " + lastWarm : warmUnsupported
                            ? "Needs a build with pre-compile (warm)."
                            : string.Format(ci, "{0:N0} pipelines listed, {1:N0} compiled.", Math.Max(0, listed), blobs);
                        // Builds.cs: an off-record.exe not pre-compiled yet.
                        if (PrecompileNeeded() && !warmUnsupported)
                            precompileText.Text = "Pre-compile needed: build " + Short(Md5Full(LarpExePath)) + (PrecompiledOtherBuild() ? " is new since the last pre-compile" : " is not pre-compiled on this PC yet") +
                                (AutoPrecompileOn ? (AutoWarmDue() != null ? "; it runs before Play." : " (you stopped it: press Pre-compile shaders).") : " (run it before the first Play).");
                        precompileButton.Content = PrecompileLabel();
                    }
                    PlanCacheCleanAsync();
                }));
            });
        }

        /// Records in created-pipelines.bin: a tag, then each record behind its u32 length.
        static long CountListed(string path)
        {
            if (!File.Exists(path)) return 0;
            using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
            using (var br = new BinaryReader(fs))
            {
                var tag = br.ReadBytes(8);
                if (tag.Length < 8 || Encoding.ASCII.GetString(tag) != "VICPSOS1") return 0;
                long n = 0, len = fs.Length;
                while (fs.Position + 4 <= len)
                {
                    uint l = br.ReadUInt32();
                    if (fs.Position + l > len) break;
                    fs.Seek(l, SeekOrigin.Current);
                    n++;
                }
                return n;
            }
        }

        internal static string Size(long b)
        {
            var ci = CultureInfo.InvariantCulture;
            if (b >= 1L << 30) return (b / (double)(1L << 30)).ToString("0.0", ci) + " GB";
            if (b >= 1L << 20) return (b / (double)(1L << 20)).ToString("0", ci) + " MB";
            return (b / 1024.0).ToString("0", ci) + " KB";
        }

        // =====================================================================================
        //  Misc
        // =====================================================================================

        void SetStatus(string text, string kind)
        {
            if (splashText != null) splashText.Text = text;
            statusText.Text = text;
            statusText.ToolTip = text;
            statusDot.Fill = Brush(kind == "ok" ? "Good" : kind == "warn" ? "Warn" : kind == "bad" ? "Bad" : "Muted");
            statusText.Foreground = kind == "bad" ? Brush("Bad") : kind == "warn" ? Brush("Warn") : Brush("Muted");
        }

        void OpenPath(string path, bool file)
        {
            try
            {
                if (file && !File.Exists(path)) { SetStatus(Path.GetFileName(path) + " does not exist yet.", "warn"); return; }
                if (!file && !Directory.Exists(path)) Directory.CreateDirectory(path);
                Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
            }
            catch (Exception e) { SetStatus("Could not open " + path + ": " + e.Message, "bad"); }
        }

        void OnClosing(object sender, CancelEventArgs e)
        {
            if (opts.SaveAndExit || opts.PlayAndExit || opts.Screenshot != null || opts.PrecompileResult != null || opts.AutoWarmResult != null) return;
            if (opts.PresetResult != null || opts.RestoreResult != null || opts.ChecksResult != null || opts.SummaryResult != null || opts.ZipLogsResult != null) return;
            if (opts.ModsResult != null || opts.SteamResult != null || opts.ScreenShot != null || opts.DirectPlay) return;
            if (opts.CleanResult != null || opts.BuildFactsResult != null || opts.SwitchResult != null) return;
            if (AnyDirty() && !gameRunning)
            {
                var r = MessageBox.Show(this, "Save your changes before closing?", AppName, MessageBoxButton.YesNoCancel, MessageBoxImage.Question);
                if (r == MessageBoxResult.Cancel) { e.Cancel = true; return; }
                if (r == MessageBoxResult.Yes && !Save()) { e.Cancel = true; return; }
            }
            closingNow = true;
            if (warmProc != null) try { warmProc.Kill(); } catch { }
        }

        void OnFirstRender(object sender, EventArgs e)
        {
            ContentRendered -= OnFirstRender;
            string exe = LarpExePath;
            buildText.Text = File.Exists(exe) ? ExeName + "  ·  built " + File.GetLastWriteTime(exe).ToString("d MMM yyyy, HH:mm", CultureInfo.InvariantCulture) : ExeName + " missing";
            if (!File.Exists(OptionsPath)) SetStatus("First run: pick your settings and press Save or Play.", "info");
            else if (statusText.Text.Length == 0) SetStatus("Ready.", "ok");

            if (opts.Sets.Count > 0)
            {
                string ownedSet = null;
                foreach (var kv in opts.Sets)
                {
                    Item it;
                    if (kv.Key == "game_dir") { gameDirCurrent = kv.Value; UpdateGameDir(); continue; }
                    if (kv.Key == "owned") { ownedSet = kv.Value; continue; }
                    if (!byKey.TryGetValue(kv.Key, out it) && !byKey.TryGetValue("@" + kv.Key, out it)) { Console.Error.WriteLine("no such key: " + kv.Key); continue; }
                    it.Current = kv.Value;
                }
                ApplyValues();
                if (ownedSet != null) ownedBox.Text = ownedSet;
                UpdateDirty();
            }
            // Builds.cs: the exe this launcher meets (larp_seen).
            SeedBuildState();
            if (opts.SaveAndExit) { Save(); Close(); return; }
            if (opts.BuildFactsResult != null) { WriteBuildFacts(opts.BuildFactsResult); Close(); return; }
            if (opts.CleanResult != null) { CacheCleanAndExit(); return; }
            if (opts.ModsResult != null) { RunModsOps(); Close(); return; }
            if (opts.SwitchResult != null) { RunSwitchOps(); Close(); return; }
            if (opts.SteamResult != null) { RunSteamOp(); Close(); return; }
            if (opts.PlayAndExit) { Play(); if (!launching) Close(); return; }
            if (opts.PrecompileResult != null) { warmStarted = DateTime.Now; TogglePrecompile(); if (warmProc == null) { WriteWarmResult(); Close(); } return; }
            if (opts.ZipLogsResult != null) { ZipLogs(opts.ZipLogsResult); Close(); return; }
            if (opts.PresetResult != null)
            {
                var pr = Presets.FirstOrDefault(x => string.Equals(x.Name, opts.PresetName, StringComparison.OrdinalIgnoreCase));
                if (pr != null) ApplyPreset(pr); else SetStatus("no such preset: " + opts.PresetName, "bad");
                try { File.AppendAllText(opts.PresetResult, "status: " + statusText.Text + Environment.NewLine); } catch { }
                Close();
                return;
            }
            if (opts.RestoreResult != null)
            {
                var all = SaveBackups();
                if (opts.RestoreIndex >= 0 && opts.RestoreIndex < all.Count) RestoreSaves(all[opts.RestoreIndex]); else SetStatus("no backup " + opts.RestoreIndex, "bad");
                try { File.AppendAllText(opts.RestoreResult, "status: " + statusText.Text + Environment.NewLine); } catch { }
                Close();
                return;
            }
            if (opts.SummaryResult != null && !opts.PlayAndExit)
            {
                var runs = RunLogs();
                var run = opts.LogRun >= 0 && opts.LogRun < runs.Count ? runs[opts.LogRun] : runs.FirstOrDefault();
                if (run == null) { try { File.WriteAllText(opts.SummaryResult, "no log\r\n"); } catch { } }
                else WriteSummaryResult(run.Path, opts.FakeExit != int.MinValue ? opts.FakeExit : run.Latest ? LastExitCode() : null, false, null);
                Close();
                return;
            }
            if (opts.ChecksResult != null)
            {
                vramCheckedAt = DateTime.MinValue;
                CheckVramAsync();
                var ct = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(200) };
                ct.Tick += delegate
                {
                    if (vramChecking) return;
                    ct.Stop();
                    var all = QuickChecks(false);
                    if (vramWarning != null) all.Add(vramWarning);
                    try { File.WriteAllLines(opts.ChecksResult, all.Count > 0 ? all.ToArray() : new[] { "no warnings" }); } catch { }
                    Close();
                };
                ct.Start();
                return;
            }
            if (opts.AutoWarmResult != null)
            {
                MaybeAutoWarm();
                if (warmProc == null)
                {
                    try { File.AppendAllText(opts.AutoWarmResult, "no-warm" + Environment.NewLine); } catch { }
                    Close();
                    return;
                }
                if (opts.Screenshot != null)
                {
                    var st = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2.5) };
                    st.Tick += delegate { st.Stop(); Snap(this, opts.Screenshot); };
                    st.Start();
                }
                return;
            }
            if (opts.Screenshot == null && opts.ScreenShot == null)
            {
                // A new off-record.exe: pre-compile before Play (Builds.cs).
                MaybeAutoWarm();
                CheckVramAsync();
            }
            LoadSessionAsync(null, false);
            ShowChecks(QuickChecks(false));
            if (opts.ScreenShot != null)
            {
                var t2 = new DispatcherTimer { Interval = TimeSpan.FromSeconds(3) };
                t2.Tick += delegate { t2.Stop(); ScreenSnap(opts.ScreenShot); Close(); };
                t2.Start();
            }
            if (opts.Screenshot != null)
            {
                var t = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2.5) };
                if (opts.Scroll > 0) scroller.ScrollToVerticalOffset(opts.Scroll);
                Window shotOf = this;
                t.Tick += delegate { t.Stop(); Snap(shotOf, opts.Screenshot); Close(); };
                t.Start();
            }
        }

        void Snap(string path) { Snap(this, path); }

        static void Snap(Window w, string path)
        {
            var el = (FrameworkElement)w.Content;
            var src = PresentationSource.FromVisual(w);
            double sx = src != null ? src.CompositionTarget.TransformToDevice.M11 : 1, sy = src != null ? src.CompositionTarget.TransformToDevice.M22 : 1;
            var bmp = new RenderTargetBitmap((int)Math.Ceiling(el.ActualWidth * sx), (int)Math.Ceiling(el.ActualHeight * sy), 96 * sx, 96 * sy, PixelFormats.Pbgra32);
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen())
            {
                dc.DrawRectangle(Brush("Bg"), null, new Rect(0, 0, el.ActualWidth, el.ActualHeight));
                dc.DrawRectangle(new VisualBrush(el), null, new Rect(0, 0, el.ActualWidth, el.ActualHeight));
            }
            bmp.Render(dv);
            var enc = new PngBitmapEncoder();
            enc.Frames.Add(BitmapFrame.Create(bmp));
            using (var fs = File.Create(path)) enc.Save(fs);
        }

        [DllImport("dwmapi.dll")]
        static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

        void DarkTitleBar()
        {
            try
            {
                IntPtr h = new WindowInteropHelper(this).Handle;
                int on = 1;
                DwmSetWindowAttribute(h, 20, ref on, 4);      // immersive dark mode
                int caption = 0x001B1411;                     // COLORREF of #11141B, the side bar's colour
                DwmSetWindowAttribute(h, 35, ref caption, 4); // caption colour (Windows 11)
            }
            catch { }
        }
    }
}
