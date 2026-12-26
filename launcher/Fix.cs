// Off Record launcher: Help and logs' "Fix problems" card. What a player would otherwise do by hand
// in the package's folders, as buttons: every setting back to its default (as unsaved changes, so
// Save keeps them and Revert drops them), the shader cache cleared (asked first: it deletes), the
// package's files checked, and the way to the save backups.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        TextBlock fixCheckText;

        void AddFixCard(StackPanel page)
        {
            page.Children.Add(GroupTitle("Fix problems"));
            var card = Card();

            var reset = new Button { Content = IconLabel("\uE777", "Reset", 7) };
            reset.Click += delegate { ResetToDefaults(); };
            lockable.Add(reset);
            AddRow(card, "Reset every setting to its default", "Puts each setting of every page back to default (the game's own value). Nothing is saved until you press Save; Revert takes it back.", null, reset, null, null);

            var clear = new Button { Content = IconLabel("\uE74D", "Clear cache…", 7) };
            clear.Click += delegate { ClearShaderCache(); };
            lockable.Add(clear);
            AddRow(card, "Clear the shader cache", "For a picture that is wrong after an update, or a game that fails while it loads. The next start builds the shaders again (20-30 minutes on a fast PC, longer on a slower one; once).", null, clear, null, null);

            var check = new Button { Content = IconLabel("\uE9D5", "Check files", 7) };
            check.Click += delegate { CheckInstall(); };
            var checkRow = AddRow(card, "Check the package's files", "Looks for the layer and the folders it needs in bin\\, and for your game folder. Says what is missing and how to get it back.", null, check, null, null);
            fixCheckText = new TextBlock { FontSize = Fs("TypeCaption"), TextWrapping = TextWrapping.Wrap, Visibility = Visibility.Collapsed, Margin = new Thickness(20, 0, 20, 14) };
            ((StackPanel)card.Child).Children.Add(fixCheckText);

            var saves = new Button { Content = IconLabel("\uE81C", "Save backups", 7) };
            saves.Click += delegate { SelectPage("game"); };
            AddRow(card, "Get an older save back", "The launcher copies your saves before every Play. The Game page lists the copies and puts one back with one click.", null, saves, null, null);
            page.Children.Add(card);
        }

        /// Every setting with a "default" value back to it, as unsaved changes.
        void ResetToDefaults()
        {
            if (IsGameRunning() || launching) { SetStatus("The game is running: use F10 in the game, or reset once it has closed.", "warn"); return; }
            int n = 0, kept = 0;
            foreach (var it in items)
            {
                if (it.Spec == null || !it.Spec.Values.Any(v => string.Equals(v, "default", StringComparison.OrdinalIgnoreCase))) { kept++; continue; }
                if (string.Equals(it.Current, "default", StringComparison.OrdinalIgnoreCase)) continue;
                it.Current = "default";
                n++;
            }
            ApplyValues();
            UpdateDirty();
            SetStatus(n == 0 ? "Every setting is at its default already." : n + " setting" + (n == 1 ? "" : "s") + " back to default, not saved yet: Save keeps them, Revert takes them back.", n == 0 ? "ok" : "info");
        }

        void ClearShaderCache()
        {
            if (IsGameRunning() || launching || warmProc != null) { SetStatus("Close the game and let the pre-compile end first: they use the cache.", "warn"); return; }
            if (!Directory.Exists(CacheDir) || !Directory.EnumerateFileSystemEntries(CacheDir).Any()) { SetStatus("The shader cache is empty already.", "ok"); return; }
            long size = 0;
            int files = 0;
            try { size = DirSize(CacheDir, out files); } catch { }
            var r = MessageBox.Show(this, "Delete the shader cache (" + Size(size) + ", " + files + " files in cache\\)?\n\nThe next start builds the shaders again: 20-30 minutes on a fast PC, longer on a slower one; once. Your settings, saves and mods stay.",
                "Clear the shader cache", MessageBoxButton.YesNo, MessageBoxImage.Warning, MessageBoxResult.No);
            if (r != MessageBoxResult.Yes) return;
            int failed = 0;
            foreach (string d in Directory.GetDirectories(CacheDir)) try { Directory.Delete(d, true); } catch { failed++; }
            foreach (string f in Directory.GetFiles(CacheDir)) try { File.Delete(f); } catch { failed++; }
            // The pre-compile follows: a fresh cache wants it again.
            SetPref("warmed_for", "");
            SetPref("warm_declined", "");
            if (precompileButton != null && warmProc == null) precompileButton.Content = PrecompileLabel();
            ScanCacheAsync();
            FillHome();
            SetStatus(failed == 0 ? "Shader cache cleared (" + Size(size) + "). The next start builds the shaders again." : "Shader cache cleared except " + failed + " item(s) in use: close any program using cache\\ and try again.", failed == 0 ? "ok" : "warn");
        }

        /// The package's own files and the game folder; what is missing, in plain words with the fix.
        void CheckInstall()
        {
            var missing = new List<string>();
            if (!File.Exists(LarpExePath)) missing.Add("bin\\" + ExeName + " (the layer itself)");
            foreach (string sub in new[] { "dlss", "streamline", "D3D12" })
            {
                string d = System.IO.Path.Combine(Bin, sub);
                if (!Directory.Exists(d) || !Directory.EnumerateFiles(d, "*", SearchOption.AllDirectories).Any()) missing.Add("bin\\" + sub + "\\");
            }
            bool game = GameFolderOk(gameDirCurrent);
            fixCheckText.Visibility = Visibility.Visible;
            if (missing.Count == 0 && game)
            {
                fixCheckText.Foreground = Brush("Good");
                fixCheckText.Text = "All there: the layer, its folders in bin\\ and your game folder.";
                SetStatus("The package's files are all there.", "ok");
                return;
            }
            var lines = new List<string>();
            if (missing.Count > 0) lines.Add("Missing: " + string.Join(", ", missing) + ". Download the package again and unpack it over this folder: your settings, saves, mods and cache stay. Your antivirus may have moved a file to quarantine; restore it there if so.");
            if (!game) lines.Add("No game folder: choose it on the Game page.");
            fixCheckText.Foreground = Brush("Warn");
            fixCheckText.Text = string.Join("\n", lines);
            SetStatus(missing.Count > 0 ? "Files are missing from the package: see Fix problems on Help and logs." : "Choose your game folder on the Game page.", "warn");
        }
    }
}
