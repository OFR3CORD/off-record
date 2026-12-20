// Off Record launcher: the keyboard-and-mouse page (the kbm add-on in kbm\, when the package has it): its switches in
// options.ini, the tools the vehicle keys need (Python, AutoHotkey v2) with an install button each, and the keys of
// bindings.ini.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Microsoft.Win32;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        string KbmDir { get { return Path.Combine(root, "kbm"); } }
        bool HasKbm { get { return File.Exists(Path.Combine(KbmDir, "before-start.ps1")); } }
        string BindingsPath { get { return Path.Combine(root, "bindings.ini"); } }

        static readonly HashSet<string> KbmSwitches = new HashSet<string>(StringComparer.OrdinalIgnoreCase) { "keyboard_mouse", "vehicle_keys" };

        TextBlock pyState, ahkState;
        Button pyInstall, ahkInstall;
        StackPanel keyList;
        TextBlock keyNotes;
        bool toolsOk, pyOk, ahkOk;
        int toolScan;

        void CreateKbmItems(Dictionary<string, Spec> comments)
        {
            if (!HasKbm) return;
            AddOption(comments, "keyboard_mouse", "Keyboard and mouse", "Keys and mouse play the game as a controller, with the keys of bindings.ini. Off: everything on this page is off and the game takes a controller only.", new[] { "on", "off" });
            AddOption(comments, "vehicle_keys", "Automatic vehicle keys", "W / S are gas and brake in any vehicle; in an aircraft Shift / Ctrl are throttle and Q / E the rudder. Switched by themselves as you get in and out. Needs AutoHotkey v2 and Python.", new[] { "on", "off" });
        }

        void AddToggleRow(Border card, Item it)
        {
            var sw = new CheckBox { Style = StyleOf("Switch") };
            RoutedEventHandler changed = delegate
            {
                if (suppress) return;
                it.Current = sw.IsChecked == true ? "on" : "off";
                UpdateDirty();
                UpdateKbmRows();
            };
            sw.Checked += changed;
            sw.Unchecked += changed;
            it.Toggle = sw;
            lockable.Add(sw);
            string tip = it.Spec.About + "\n\nChanges take effect at the next start of the game.";
            it.Dot = AddRow(card, it.Spec.Label, it.Spec.About, tip, sw, it, "options.ini · " + it.Spec.Key);
            it.Search = (it.Spec.Key + " " + it.Spec.Label + " " + it.Spec.About).ToLowerInvariant();
        }

        TextBlock kbmModNote;

        /// The vehicle-key row dims while keyboard and mouse as a whole is off; both, with a note, while a
        /// plug-in mod that owns keyboard and mouse is on. The switches keep their values for when it is off.
        void UpdateKbmRows()
        {
            var owner = InputOwner();
            if (kbmModNote != null)
            {
                kbmModNote.Text = owner == null ? "" : owner.Name + " is on (Mods page): it has keyboard and mouse, so these switches, bindings.ini and the key profiles wait until it is off. Nothing here is changed.";
                kbmModNote.Visibility = owner == null ? Visibility.Collapsed : Visibility.Visible;
            }
            Item all, veh;
            if (!byKey.TryGetValue("@keyboard_mouse", out all)) return;
            bool on = !string.Equals(all.Current, "off", StringComparison.OrdinalIgnoreCase) && owner == null;
            if (all.Row != null) all.Row.Opacity = owner == null ? 1 : 0.45;
            if (byKey.TryGetValue("@vehicle_keys", out veh) && veh.Row != null) veh.Row.Opacity = on ? 1 : 0.45;
        }

        StackPanel BuildKbmPage()
        {
            var page = new StackPanel();
            kbmModNote = new TextBlock { FontSize = Fs("TypeCaption"), Foreground = Brush("Warn"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 6, 0, 4), Visibility = Visibility.Collapsed };
            page.Children.Add(kbmModNote);
            // For everyone, add-on or not: F10's own input settings (menu_style.ini, controls.ini).
            foreach (var g in new[] { new[] { "Input", "menu:controls", "menu:prompts" }, new[] { "Mouse", "ctl:sensitivity", "ctl:invert_y", "ctl:wheel_invert" }, new[] { "Controller", "ctl:vibration_strength", "ctl:trigger_vibration_strength", "ctl:vehicle_auto_center" } })
            {
                var card = Card();
                for (int i = 1; i < g.Length; i++) { Item it; if (byKey.TryGetValue(g[i], out it)) AddItemRow(card, it); }
                page.Children.Add(GroupTitle(g[0]));
                page.Children.Add(card);
            }
            if (!HasKbm)
            {
                var none = Card();
                ((StackPanel)none.Child).Children.Add(new TextBlock { Text = "The keyboard-and-mouse add-on is not in this package (kbm\\before-start.ps1). Keys and mouse still work with bindings.ini; the automatic vehicle keys need the add-on.", Margin = new Thickness(20, 16, 20, 16), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap });
                page.Children.Add(none);
                page.Children.Add(GroupTitle("Keys"));
                page.Children.Add(BuildKeyCard());
                return page;
            }

            page.Children.Add(GroupTitle("Parts"));
            var parts = Card();
            foreach (string k in new[] { "@keyboard_mouse", "@vehicle_keys" })
            {
                Item it;
                if (byKey.TryGetValue(k, out it)) AddToggleRow(parts, it);
            }
            page.Children.Add(parts);

            page.Children.Add(GroupTitle("What it needs on this PC"));
            var tools = Card();
            pyState = StateText(); ahkState = StateText();
            pyInstall = InstallButton("Python 3", delegate { InstallTool("python"); });
            ahkInstall = InstallButton("AutoHotkey v2", delegate { InstallTool("ahk"); });
            AddRow(tools, "Python 3", "Finds out whether you are on foot, in a vehicle or in an aircraft (it reads the game's memory, never writes). The \"py\" launcher of python.org.", null, ToolCell(pyState, pyInstall), null, "py -3");
            AddRow(tools, "AutoHotkey v2", "Presses the vehicle and aircraft keys while the game is the window in front. Ends with the game.", null, ToolCell(ahkState, ahkInstall), null, "%LOCALAPPDATA%\\Programs\\AutoHotkey\\v2 or %ProgramFiles%\\AutoHotkey\\v2");
            page.Children.Add(tools);

            page.Children.Add(GroupTitle("Keys"));
            page.Children.Add(BuildKeyCard());
            return page;
        }

        static TextBlock StateText()
        {
            return new TextBlock { FontSize = Fs("TypeCaption"), VerticalAlignment = VerticalAlignment.Center, Foreground = Brush("Muted"), Text = "Checking…", TextAlignment = TextAlignment.Right, MaxWidth = 260, TextWrapping = TextWrapping.Wrap };
        }

        Button InstallButton(string what, RoutedEventHandler click)
        {
            var b = new Button { Content = IconLabel("", "Install", 7), Margin = new Thickness(12, 0, 0, 0), Visibility = Visibility.Collapsed, ToolTip = Tip("Installs " + what + " after you say yes. A window shows the progress.") };
            b.Click += click;
            lockable.Add(b);
            return b;
        }

        static FrameworkElement ToolCell(TextBlock state, Button button)
        {
            var sp = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            sp.Children.Add(state);
            sp.Children.Add(button);
            return sp;
        }

        // ---- tools: Python (py -3), AutoHotkey v2 ----

        /// PATH as Windows has it now (machine + user), so that tools installed while the launcher runs are found
        /// by the processes it starts (its own PATH is the one it started with).
        static string FreshPath()
        {
            try
            {
                string m = (string)Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Session Manager\Environment").GetValue("Path", "", RegistryValueOptions.None);
                var uk = Registry.CurrentUser.OpenSubKey("Environment");
                string u = uk != null ? (string)uk.GetValue("Path", "", RegistryValueOptions.None) : "";
                // Windows' PATH first, then whatever else this process was started with.
                var parts = new List<string>();
                foreach (string d in ((m ?? "") + ";" + (u ?? "") + ";" + (Environment.GetEnvironmentVariable("PATH") ?? "")).Split(';'))
                    if (d.Trim().Length > 0 && !parts.Contains(d.Trim(), StringComparer.OrdinalIgnoreCase)) parts.Add(d.Trim());
                return string.Join(";", parts);
            }
            catch { return Environment.GetEnvironmentVariable("PATH"); }
        }

        static string FindPy()
        {
            foreach (string dir in FreshPath().Split(';'))
            {
                if (dir.Trim().Length == 0) continue;
                try
                {
                    string p = Path.Combine(dir.Trim().Trim('"'), "py.exe");
                    if (File.Exists(p)) return p;
                }
                catch { }
            }
            foreach (string p in new[] { Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), @"Programs\Python\Launcher\py.exe"), Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "py.exe") })
                if (File.Exists(p)) return p;
            return null;
        }

        static string FindAhk()
        {
            foreach (string p in new[] { Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), @"Programs\AutoHotkey\v2\AutoHotkey64.exe"), Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), @"AutoHotkey\v2\AutoHotkey64.exe") })
                if (File.Exists(p)) return p;
            return null;
        }

        /// Runs a program hidden and returns its output (stdout then stderr), or null if it could not start or timed out.
        static string RunQuiet(string exe, string args, int ms, out int code)
        {
            code = -1;
            try
            {
                var psi = new ProcessStartInfo(exe, args) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true };
                psi.EnvironmentVariables["PATH"] = FreshPath();
                using (var p = Process.Start(psi))
                {
                    var err = p.StandardError.ReadToEndAsync();
                    string o = p.StandardOutput.ReadToEnd();
                    if (!p.WaitForExit(ms)) { try { p.Kill(); } catch { } return null; }
                    code = p.ExitCode;
                    return (o + err.Result).Trim();
                }
            }
            catch { return null; }
        }

        void ScanToolsAsync()
        {
            if (pyState == null) return;
            int scan = ++toolScan;
            foreach (var t in new[] { pyState, ahkState }) { t.Text = "Checking…"; t.Foreground = Brush("Muted"); }
            ThreadPool.QueueUserWorkItem(delegate
            {
                int code;
                string py = FindPy(), pyVer = null;
                if (py != null)
                {
                    string v = RunQuiet(py, "-3 --version", 20000, out code);
                    if (code == 0 && v != null && v.StartsWith("Python 3")) pyVer = v.Substring(7).Trim();
                }
                string ahk = FindAhk(), ahkVer = null;
                if (ahk != null) { try { ahkVer = FileVersionInfo.GetVersionInfo(ahk).ProductVersion; } catch { ahkVer = "v2"; } }
                Dispatcher.BeginInvoke(new Action(() =>
                {
                    if (scan != toolScan) return;
                    pyOk = pyVer != null; ahkOk = ahk != null;
                    SetTool(pyState, pyInstall, pyOk, pyOk ? "Python " + pyVer : py == null ? "Not installed" : "No Python 3 behind py");
                    SetTool(ahkState, ahkInstall, ahkOk, ahkOk ? "AutoHotkey " + ahkVer : "Not installed");
                    toolsOk = pyOk && ahkOk;
                    UpdateKbmNav();
                }));
            });
        }

        void SetTool(TextBlock state, Button install, bool ok, string text)
        {
            state.Text = (ok ? "✔  " : "✖  ") + text;
            state.Foreground = ok ? Brush("Good") : Brush("Warn");
            install.Visibility = ok ? Visibility.Collapsed : Visibility.Visible;
        }

        /// The page's nav entry gets a warning dot when a part that is on misses a tool.
        void UpdateKbmNav()
        {
            if (kbmBadge == null) return;
            Item all, veh;
            bool on = byKey.TryGetValue("@keyboard_mouse", out all) && !string.Equals(all.Saved, "off", StringComparison.OrdinalIgnoreCase);
            bool vehOn = on && byKey.TryGetValue("@vehicle_keys", out veh) && !string.Equals(veh.Saved, "off", StringComparison.OrdinalIgnoreCase);
            bool missing = vehOn && !(ahkOk && pyOk);
            kbmBadge.Visibility = missing ? Visibility.Visible : Visibility.Collapsed;
        }

        void InstallTool(string which)
        {
            if (gameRunning || launching) { SetStatus("Close the game first.", "warn"); return; }
            string what, cmd, note;
            switch (which)
            {
                case "python":
                    what = "Python 3.12 (python.org's, with the py launcher)";
                    cmd = "winget install -e --id Python.Python.3.12 --accept-package-agreements --accept-source-agreements";
                    note = "with winget, Windows' package manager";
                    break;
                case "pillow":
                    string py = FindPy();
                    if (py == null) { SetStatus("Install Python first.", "warn"); return; }
                    what = "Pillow (Python's image library) for your user";
                    cmd = "\"" + py + "\" -3 -m pip install --user pillow";
                    note = "with pip, Python's package installer";
                    break;
                default:
                    what = "AutoHotkey v2";
                    cmd = "winget install -e --id AutoHotkey.AutoHotkey --accept-package-agreements --accept-source-agreements";
                    note = "with winget, Windows' package manager";
                    break;
            }
            var r = MessageBox.Show(this, "Install " + what + " " + note + "?\n\nIt downloads from the internet. A window shows the progress, and Windows may ask for permission. Run:\n\n" + cmd, AppName, MessageBoxButton.YesNo, MessageBoxImage.Question);
            if (r != MessageBoxResult.Yes) return;
            try
            {
                // A visible console that stays until a key is pressed, so its result can be read.
                var psi = new ProcessStartInfo("cmd.exe", "/c \"" + cmd + " & echo. & pause\"") { UseShellExecute = false, CreateNoWindow = false };
                psi.EnvironmentVariables["PATH"] = FreshPath();
                var p = new Process { StartInfo = psi, EnableRaisingEvents = true };
                p.Exited += delegate { Dispatcher.BeginInvoke(new Action(() => { SetStatus("Install window closed: checking the tools again.", "info"); ScanToolsAsync(); })); };
                p.Start();
                SetStatus("Installing " + what + " in its own window…", "info");
            }
            catch (Exception e)
            {
                SetStatus("Could not start the install: " + e.Message, "bad");
            }
        }

        // ---- the keys of bindings.ini ----

        static readonly string[][] KeyActions =
        {
            new[] { "Move", "MoveUp", "MoveLeft", "MoveDown", "MoveRight" },
            new[] { "Sprint", "Sprint" },
            new[] { "Shoot, attack · RT", "RT" },
            new[] { "Aim · LT", "LT" },
            new[] { "Jump, climb · A", "A" },
            new[] { "Crouch, cancel · B", "B" },
            new[] { "Interact · X", "X" },
            new[] { "Enter vehicle · Y", "Y" },
            new[] { "Weapon wheel · LB", "LB" },
            new[] { "Cover · RB", "RB" },
            new[] { "Left stick click · LS", "LS" },
            new[] { "Right stick click · RS", "RS" },
            new[] { "Pause · Menu", "Menu" },
            new[] { "Camera · View", "View" },
            new[] { "D-pad", "DpadUp", "DpadLeft", "DpadDown", "DpadRight" },
            new[] { "Look (keys)", "LookUp", "LookLeft", "LookDown", "LookRight" },
            new[] { "Trigger strength up", "TriggerStrengthUp" },
            new[] { "Trigger strength down", "TriggerStrengthDown" },
        };

        /// Shown even while unbound (larp binds them to nothing by default): the step keys of the triggers' key press
        /// strength, which larp reads from bindings.ini's TriggerStrengthUp / TriggerStrengthDown lines (mnk.rs).
        static bool IsStrengthAction(string[] a) { return a[1].StartsWith("TriggerStrength", StringComparison.OrdinalIgnoreCase); }

        const string StrengthTip = "Raises or lowers how hard the keys and mouse buttons bound to LT and RT press them, by the step, while playing; a note at the top of the screen says the new values. The strengths and the step are in F10 > Controls > Key press strength (controls.ini: lt_strength, rt_strength, strength_step). Bind them in bindings.ini (Edit bindings), as a key, a mouse button or a virtual-key code, e.g. TriggerStrengthUp = 0x21 (Page Up) and TriggerStrengthDown = 0x22 (Page Down); a name the layer does not know turns the whole file off. Unbound by default.";

        Border BuildKeyCard()
        {
            var card = Card();
            var panel = (StackPanel)card.Child;
            var head = new Grid { Margin = new Thickness(20, 14, 20, 4) };
            head.ColumnDefinitions.Add(new ColumnDefinition());
            head.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            keyNotes = new TextBlock { FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 16, 0) };
            head.Children.Add(keyNotes);
            var buttons = new StackPanel { Orientation = Orientation.Horizontal };
            var edit = new Button { Content = IconLabel("", "Edit bindings", 7), ToolTip = Tip("Opens bindings.ini. Save it while the game is closed; the keys are read at each start.") };
            edit.Click += delegate { OpenPath(BindingsPath, true); };
            var reread = new Button { Content = IconLabel("", "Read again", 7), Margin = new Thickness(8, 0, 0, 0) };
            reread.Click += delegate { FillKeys(); };
            buttons.Children.Add(edit); buttons.Children.Add(reread);
            if (HasKbm)
            {
                var readme = new Button { Content = IconLabel("", "Read me", 7), Margin = new Thickness(8, 0, 0, 0), ToolTip = Tip("kbm\\README-keyboard-mouse.txt: the whole add-on.") };
                readme.Click += delegate { OpenPath(Path.Combine(KbmDir, "README-keyboard-mouse.txt"), true); };
                buttons.Children.Add(readme);
            }
            Grid.SetColumn(buttons, 1);
            head.Children.Add(buttons);
            panel.Children.Add(head);
            keyList = new StackPanel { Margin = new Thickness(20, 6, 20, 16) };
            panel.Children.Add(keyList);
            FillKeys();
            return card;
        }

        static Dictionary<string, string> ReadBindings(string path)
        {
            var d = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            if (!File.Exists(path)) return d;
            foreach (string raw in File.ReadAllLines(path))
            {
                string l = raw.Trim();
                if (l.Length == 0 || l[0] == '#' || l[0] == ';') continue;
                int eq = l.IndexOf('=');
                if (eq <= 0) continue;
                d[l.Substring(0, eq).Trim()] = l.Substring(eq + 1).Trim();
            }
            return d;
        }

        /// A key as the add-on's README names it; the spare keys the vehicle script presses (F13, F14, F17, F18) are left out.
        static string KeyName(string k)
        {
            switch (k.Trim().ToLowerInvariant())
            {
                case "mouse1": return "Left mouse";
                case "mouse2": return "Right mouse";
                case "mouse3": return "Middle mouse";
                case "mouse4": return "Mouse 4";
                case "mouse5": return "Mouse 5";
                case "wheelup": return "Wheel up";
                case "wheeldown": return "Wheel down";
                case "up": return "↑";
                case "down": return "↓";
                case "left": return "←";
                case "right": return "→";
                case "0x21": return "PgUp";
                case "0x22": return "PgDn";
                case "0x7c": case "0x7d": case "0x80": case "0x81": case "f13": case "f14": case "f17": case "f18": return null;
            }
            return k.Trim();
        }

        void FillKeys()
        {
            if (keyList == null) return;
            keyList.Children.Clear();
            var b = ReadBindings(BindingsPath);
            if (b.Count == 0)
            {
                keyNotes.Text = "No bindings.ini in the package folder: the game takes a controller only.";
                return;
            }
            var grid = new Grid();
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            int n = 0;
            foreach (var a in KeyActions)
            {
                var keys = new List<string>();
                for (int i = 1; i < a.Length; i++)
                {
                    string v;
                    if (!b.TryGetValue(a[i], out v)) continue;
                    foreach (string k in v.Split(',')) { string name = k.Trim().Length > 0 ? KeyName(k) : null; if (name != null && !keys.Contains(name)) keys.Add(name); }
                }
                bool strength = IsStrengthAction(a);
                if (keys.Count == 0 && !strength) continue;
                var row = new DockPanel { Margin = new Thickness(0, 4, 18, 4), Background = Brushes.Transparent };
                if (strength) row.ToolTip = Tip(StrengthTip + "\n\nbindings.ini · " + a[1]);
                var label = new TextBlock { Text = a[0], Width = 160, FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), VerticalAlignment = VerticalAlignment.Center };
                row.Children.Add(label);
                var caps = new WrapPanel();
                foreach (string k in keys) caps.Children.Add(KeyCap(k));
                if (keys.Count == 0) caps.Children.Add(new TextBlock { Text = "Unbound", FontSize = Fs("TypeCaption"), Foreground = Brush("Dim"), VerticalAlignment = VerticalAlignment.Center });
                row.Children.Add(caps);
                if (n / 2 >= grid.RowDefinitions.Count) grid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
                Grid.SetRow(row, n / 2);
                Grid.SetColumn(row, n % 2);
                grid.Children.Add(row);
                n++;
            }
            keyList.Children.Add(grid);

            var extra = new StackPanel { Margin = new Thickness(0, 12, 0, 0) };
            extra.Children.Add(KeyLine("In a vehicle", new[] { "W gas", "S brake / reverse" }));
            extra.Children.Add(KeyLine("In an aircraft", new[] { "Shift throttle up", "Ctrl throttle down", "Q rudder left", "E rudder right" }));
            keyList.Children.Add(extra);

            var notes = new List<string>();
            string s;
            bool native = b.TryGetValue("NativeAim", out s) && s == "1";
            notes.Add(native ? "1:1 mouse aim" : "mouse as the right stick");
            if (native && b.TryGetValue("AimSensitivity", out s)) notes.Add("aim sensitivity " + s);
            else if (!native && b.TryGetValue("Sensitivity", out s)) notes.Add("sensitivity " + s);
            if (b.TryGetValue("InvertY", out s) && s == "1") notes.Add("inverted Y");
            if (b.TryGetValue("MenuMouse", out s)) notes.Add(s == "1" ? "mouse cursor on menus and the map" : "no menu cursor");
            if (b.TryGetValue("SprintMode", out s)) notes.Add("sprint: " + s);
            keyNotes.Text = "bindings.ini: " + string.Join("  ·  ", notes) + ".";
        }

        static FrameworkElement KeyCap(string k)
        {
            return new Border
            {
                Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1, 1, 1, 2), CornerRadius = Rad("RadiusSmall"),
                Padding = new Thickness(7, 1, 7, 2), Margin = new Thickness(0, 1, 5, 1),
                Child = new TextBlock { Text = k, FontSize = Fs("TypeLabel"), FontWeight = FontWeights.SemiBold },
            };
        }

        static FrameworkElement KeyLine(string label, string[] parts)
        {
            var row = new DockPanel { Margin = new Thickness(0, 3, 0, 3) };
            row.Children.Add(new TextBlock { Text = label, Width = 160, FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), VerticalAlignment = VerticalAlignment.Center });
            var caps = new WrapPanel();
            foreach (string p in parts)
            {
                int sp = p.IndexOf(' ');
                var sp2 = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 0, 12, 0) };
                sp2.Children.Add(KeyCap(p.Substring(0, sp)));
                sp2.Children.Add(new TextBlock { Text = p.Substring(sp + 1), FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), VerticalAlignment = VerticalAlignment.Center });
                caps.Children.Add(sp2);
            }
            row.Children.Add(caps);
            return row;
        }
    }
}
