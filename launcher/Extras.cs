// Off Record launcher: the graphics presets (Upscaling page) and the in-game keys page.
// Presets (Ultra Performance to Ultra) set the upscaler's mode, the texture detail and the title's untested graphics
// settings together, and one is suggested for the PC; ray tracing and frame generation are left as they are (a preset
// never turns frame generation on). The dialog lists the changes before anything is written.
// The keys are larp's own, as its source has them: crates\larp-hle\src\modules\gameinput.rs (F9, F10, the menu's
// keys, the keyboard's stand-in pad, F7/F8 in the diagnostics build), larp-gpu\src\host.rs (Alt+Enter).
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Media;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        sealed class Preset
        {
            public string Name, Mode, Texture, Level, Distance, About;
        }

        // Five presets, lightest first. Each sets the upscaler's mode, the texture detail and the title's own
        // graphics settings that are still untested on PC (settings.ini [untested]): Balanced puts those back to
        // the console's own values ("default"); the others move them all down or up together. Not touched by any
        // preset: ray tracing (bvh_quality, rt_*: our RT path has its own open issues), the switches that turn whole
        // features on or off (async compute, transfer queues, damage models, VRS, map MSAA, tree tessellation),
        // settings no reader was found for, the per-class texture distances and limits, and frame generation.
        static readonly Preset[] Presets =
        {
            new Preset { Name = "Ultra Performance", Mode = "ultra performance", Texture = "2 levels down", Level = "low", Distance = "0.5",
                About = "Renders at a third of the output size, textures two levels coarser, the title's effects low and detail at half distance. For a card well under the game's needs." },
            new Preset { Name = "Performance", Mode = "performance", Texture = "1 level down", Level = "medium", Distance = "0.75",
                About = "Renders at half the output size, textures one level coarser, effects medium and detail at three quarters of the distance." },
            new Preset { Name = "Balanced", Mode = "balanced", Texture = "full", Level = "default", Distance = "default",
                About = "Renders at 0.58 of the output size, full textures, and the title's effects as the console has them." },
            new Preset { Name = "High", Mode = "quality", Texture = "full", Level = "high", Distance = "default",
                About = "Renders at 0.667 of the output size, full textures, effects high." },
            new Preset { Name = "Ultra", Mode = "quality", Texture = "full", Level = "ultra", Distance = "1.5",
                About = "Renders at 0.667 of the output size, effects ultra and detail half again as far. For the fastest cards." },
        };

        /// The title's untested settings a preset moves with its level (low, medium, high, ultra, or default).
        static readonly string[] PresetLevelKeys =
        {
            "directional_shadow_quality", "global_illumination_quality", "lighting_quality", "local_shadow_quality", "mirror_quality",
            "particle_quality", "reflection_quality", "subsurface_scatter_quality", "tessellation", "volumetrics_quality", "water_quality",
            "alpha_transmission", "decal_quality", "deepsurface_quality", "fur_display_quality", "hair_simulation_quality",
            "texture_streaming_quality", "pom_quality", "shadow_alpha_shadow_quality", "shadow_grass_shadows", "shadow_soft_shadows",
            "tree_quality", "imposter_quality", "volumetrics_lighting_quality", "water_lighting_quality", "water_simulation_quality",
            "water_surface_wave_sim_quality", "water_tessellation_quality", "timecycle_quality",
        };

        /// The untested distance scales a preset sets with its distance (0.5 to 1.5, or default).
        static readonly string[] PresetDistanceKeys = { "object_detail_distance", "texture_distance_all", "grass_lod" };

        // ---- this PC's suggested preset ----

        /// The preset suggested for this PC (an index into Presets) and why, from its biggest graphics card (name and
        /// memory), its processor threads and its memory. Only a suggestion: nothing is set until a preset is pressed.
        static int SuggestedPreset(out string why)
        {
            string gpu = null; double vram = 0;
            foreach (var line in GpuLines())
            {
                double gb = 0;
                var m = System.Text.RegularExpressions.Regex.Match(line, @", (\d+) GB");
                if (m.Success) double.TryParse(m.Groups[1].Value, System.Globalization.NumberStyles.Number, System.Globalization.CultureInfo.InvariantCulture, out gb);
                if (gpu == null || gb > vram) { gpu = line.Split(',')[0].Trim(); vram = gb; }
            }
            double ram = 0;
            var ms = new MemoryStatusEx();
            if (GlobalMemoryStatusEx(ms)) ram = ms.ullTotalPhys / (double)(1L << 30);
            int threads = Environment.ProcessorCount;
            int tier = CardTier(gpu ?? "", vram);
            var notes = new List<string>();
            if (ram > 0 && ram < 15) { tier--; notes.Add("under 16 GB of memory"); }
            if (threads < 8) { tier--; notes.Add(threads + " processor threads"); }
            tier = Math.Max(0, Math.Min(Presets.Length - 1, tier));
            why = (gpu ?? "no graphics card found") + (vram > 0 ? ", " + vram.ToString("0", System.Globalization.CultureInfo.InvariantCulture) + " GB" : "") +
                "; " + threads + " threads; " + ram.ToString("0", System.Globalization.CultureInfo.InvariantCulture) + " GB memory" +
                (notes.Count > 0 ? " (one step lower for " + string.Join(" and ", notes) + ")" : "");
            return tier;
        }

        /// 0 Ultra Performance to 4 Ultra, by the card. The game is heavy: a 4080 SUPER holds about 35 fps at the
        /// console's settings and a 4070 is at its limit there, so only the fastest cards get High or Ultra.
        static int CardTier(string name, double vram)
        {
            string n = name.ToUpperInvariant();
            Func<string[], bool> any = ws => ws.Any(w => n.Contains(w));
            if (any(new[] { "RTX 5090", "RTX 4090" })) return 4;
            if (any(new[] { "RTX 5080", "RTX 4080", "RX 7900 XTX" })) return 3;
            if (any(new[] { "RTX 5070", "RTX 4070", "RTX 3090", "RTX 3080", "RX 7900", "RX 9070", "RX 7800", "RX 6950", "RX 6900", "RX 6800" })) return 2;
            if (any(new[] { "RTX 5060", "RTX 4060", "RTX 3070", "RTX 3060", "RX 7700", "RX 7600", "RX 6750", "RX 6700", "RX 6650", "RX 6600", "ARC A7", "ARC B5" })) return 1;
            if (any(new[] { "INTEL(R) UHD", "INTEL(R) IRIS", "RADEON(TM) GRAPHICS", "RADEON GRAPHICS" })) return 0;
            // An unknown card: by its memory.
            if (vram >= 20) return 3;
            if (vram >= 12) return 2;
            if (vram >= 8) return 1;
            return 0;
        }

        void AddPresetsCard(StackPanel page)
        {
            var title = GroupTitle("Presets");
            var card = Card();
            var body = new StackPanel { Margin = new Thickness(20, 16, 20, 16) };
            body.Children.Add(Text("One click sets the upscaler's mode, the texture detail and the game's own graphics settings that are still untested on PC (Advanced page), together; the window lists the changes before they are saved. Ray tracing and frame generation stay as they are.", 12, Brush("Muted")));
            string why;
            int suggested = -1;
            try { suggested = SuggestedPreset(out why); } catch { why = null; }
            if (suggested >= 0)
            {
                var s = Text("Suggested for this PC: " + Presets[suggested].Name + ". " + why + ".", 12, Brush("Text"));
                s.Margin = new Thickness(0, 10, 0, 0);
                body.Children.Add(s);
            }
            var grid = new UniformGrid { Columns = Presets.Length, Margin = new Thickness(0, 12, 0, 0) };
            for (int i = 0; i < Presets.Length; i++)
            {
                var pp = Presets[i];
                var cell = new StackPanel { Margin = new Thickness(0, 0, 10, 0) };
                var b = new Button { Content = IconLabel(i == suggested ? "" : "", pp.Name, 7), HorizontalContentAlignment = HorizontalAlignment.Center };
                if (i == suggested) b.ToolTip = Tip("Suggested for this PC");
                b.Click += delegate { ApplyPreset(pp); };
                lockable.Add(b);
                cell.Children.Add(b);
                var t = Text((i == suggested ? "Suggested. " : "") + pp.About, 11.5, Brush("Dim"));
                t.Margin = new Thickness(2, 7, 0, 0);
                t.LineHeight = 16;
                cell.Children.Add(t);
                grid.Children.Add(cell);
            }
            body.Children.Add(grid);
            ((StackPanel)card.Child).Children.Add(body);
            page.Children.Insert(0, card);
            page.Children.Insert(0, title);
        }

        static string Pretty(string key, string v) { return v.Length == 0 ? v : char.ToUpperInvariant(v[0]) + v.Substring(1); }

        void ApplyPreset(Preset p)
        {
            if (IsGameRunning() || launching) { SetStatus("The game is running: use F10 in the game, or set a preset once it has closed.", "warn"); return; }
            if (!byKey.ContainsKey("upscaler_mode") || !byKey.ContainsKey("texture_detail"))
            {
                SetStatus("No preset set: the layer's settings.ini has no upscaler_mode or texture_detail yet. Start the game once and it writes them.", "bad");
                return;
            }
            var changes = new List<KeyValuePair<Item, string>>();
            var untested = new List<KeyValuePair<Item, string>>();
            Action<string, string, List<KeyValuePair<Item, string>>> want = (key, value, into) =>
            {
                Item it;
                if (!byKey.TryGetValue(key, out it) || !it.Spec.Values.Contains(value)) return;
                if (!string.Equals(it.Current, value, StringComparison.OrdinalIgnoreCase)) into.Add(new KeyValuePair<Item, string>(it, value));
            };
            Item up;
            if (byKey.TryGetValue("upscaler", out up) && (up.Current == "off" || up.Current == "default"))
            {
                // A mode needs an upscaler: DLSS on an NVIDIA card, FSR on any other.
                bool nvidia = false;
                try { nvidia = GpuLines().Any(g => g.IndexOf("NVIDIA", StringComparison.OrdinalIgnoreCase) >= 0); } catch { }
                want("upscaler", nvidia ? "dlss" : "fsr", changes);
            }
            want("upscaler_mode", p.Mode, changes);
            want("texture_detail", p.Texture, changes);
            foreach (var k in PresetLevelKeys) want(k, p.Level, untested);
            foreach (var k in PresetDistanceKeys) want(k, p.Distance, untested);
            if (changes.Count + untested.Count == 0) { SetStatus("The " + p.Name + " preset is what is set already.", "ok"); return; }
            Item fg;
            string fgNow = byKey.TryGetValue("frame_generation", out fg) ? PrettyValue(fg, fg.Current) : null;
            string level = p.Level == "default" ? "the console's own values (default)" : p.Level;
            var msg = "The " + p.Name + " preset changes:\n\n" + string.Join("\n", changes.Select(c => "  " + c.Key.Spec.Label + ":  " + PrettyValue(c.Key, c.Key.Current) + "  →  " + PrettyValue(c.Key, c.Value))) +
                (untested.Count > 0 ? (changes.Count > 0 ? "\n" : "") + "  " + untested.Count + " of the game's untested graphics settings  →  " + level +
                    (p.Distance != "default" ? ", detail distances " + p.Distance : p.Level == "default" ? "" : ", detail distances default") +
                    "\n\nUntested means their effect on PC is not known yet: if the picture or the game misbehaves, the Balanced preset or \"Untested to default\" (Advanced) puts them back." : "") +
                (fgNow != null ? "\n\nRay tracing stays as it is; frame generation stays " + fgNow + "." : "") + "\n\nSave these now?";
            if (opts.PresetResult != null) { try { File.AppendAllText(opts.PresetResult, msg + Environment.NewLine); } catch { } } // tests: the dialog's text, answered yes
            else if (MessageBox.Show(this, msg, "Preset: " + p.Name, MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.Yes) != MessageBoxResult.Yes) return;
            int n = changes.Count + untested.Count;
            foreach (var c in changes.Concat(untested)) c.Key.Current = c.Value;
            ApplyValues();
            UpdateDirty();
            if (Save()) SetStatus("Preset " + p.Name + " saved (" + n + (n == 1 ? " change)." : " changes)."), "ok");
        }

        static string PrettyValue(Item it, string v) { return Pretty(it, v); }

        // =====================================================================================
        //  In-game keys
        // =====================================================================================

        static Border GameKeyCap(string k)
        {
            return new Border
            {
                Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1, 1, 1, 2), CornerRadius = new CornerRadius(5),
                Padding = new Thickness(8, 2, 8, 3), Margin = new Thickness(0, 0, 5, 0), VerticalAlignment = VerticalAlignment.Center,
                Child = new TextBlock { Text = k, FontSize = 12, FontWeight = FontWeights.SemiBold, FontFamily = new FontFamily("Cascadia Mono, Consolas") },
            };
        }

        static void KeyRow(Border card, string[] keys, string what, string detail)
        {
            var panel = (StackPanel)card.Child;
            if (panel.Children.Count > 0) panel.Children.Add(new Border { Height = 1, Background = Brush("CardLine"), Margin = new Thickness(20, 0, 20, 0) });
            var row = new Grid { Margin = new Thickness(20, 11, 20, 11) };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(190) });
            row.ColumnDefinitions.Add(new ColumnDefinition());
            var caps = new WrapPanel { VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(0, 1, 0, 0) };
            foreach (string k in keys) caps.Children.Add(GameKeyCap(k));
            row.Children.Add(caps);
            var right = new StackPanel();
            right.Children.Add(new TextBlock { Text = what, FontSize = 13, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap });
            if (detail != null) right.Children.Add(new TextBlock { Text = detail, FontSize = 12, Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 2, 0, 0), LineHeight = 17 });
            Grid.SetColumn(right, 1);
            row.Children.Add(right);
            panel.Children.Add(row);
        }

        StackPanel BuildKeysPage()
        {
            var page = new StackPanel();
            page.Children.Add(GroupTitle("The layer's keys"));
            var main = Card();
            KeyRow(main, new[] { "F10" }, "Settings menu over the game", "The layer's settings, as on these pages; changes work at once and are written to the layer's settings.ini. While it is open the game gets no input.");
            KeyRow(main, new[] { "↑", "↓" }, "In the menu: move", "Also the d-pad or the left stick. Held, it repeats.");
            KeyRow(main, new[] { "Tab", "PgUp", "PgDn" }, "In the menu: next or previous page", "Also the shoulder buttons.");
            KeyRow(main, new[] { "←", "→", "Enter" }, "In the menu: change the setting", "Also the d-pad and A.");
            KeyRow(main, new[] { "Esc" }, "In the menu: close", "Also B. F10 hides it too.");
            KeyRow(main, new[] { "F9" }, "Performance panel", "Top left: frame rate and frame times, the slowest hundredth and thousandth of the last minute, how busy the card is, the process's and the card's memory (the VRAM row), and pipelines being made.");
            KeyRow(main, new[] { "Alt", "Enter" }, "Window or borderless full screen", "Switches the game's window between how it was and a borderless window over its monitor.");
            KeyRow(main, new[] { "Alt", "F4" }, "Close the game", "As the window's close button.");
            page.Children.Add(main);

            page.Children.Add(GroupTitle("The keyboard as a controller"));
            var pad = Card();
            ((StackPanel)pad.Child).Children.Add(new TextBlock { Text = "Without the keyboard-and-mouse add-on (no bindings.ini) and while no controller is in use, these keys stand in for a controller. The add-on's keys are on the Keyboard & mouse page.", FontSize = 12, Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(20, 14, 20, 4), LineHeight = 17 });
            KeyRow(pad, new[] { "W", "A", "S", "D" }, "Left stick", null);
            KeyRow(pad, new[] { "I", "J", "K", "L" }, "Right stick", null);
            KeyRow(pad, new[] { "Z", "C" }, "Left and right trigger", null);
            KeyRow(pad, new[] { "Q", "E" }, "Left and right shoulder", null);
            KeyRow(pad, new[] { "Enter", "Bksp", "X", "Y" }, "A, B, X, Y", null);
            KeyRow(pad, new[] { "F", "H" }, "Left and right stick click", null);
            KeyRow(pad, new[] { "↑", "↓", "←", "→" }, "D-pad", null);
            KeyRow(pad, new[] { "Esc", "Tab" }, "Menu and View", null);
            page.Children.Add(pad);

            page.Children.Add(GroupTitle("Diagnostics build only"));
            var diag = Card();
            KeyRow(diag, new[] { "F7" }, "Capture the next frame", "With its targets, into logs\\capture (diagnostics build only).");
            KeyRow(diag, new[] { "F8" }, "Pass recorder: start or stop", "Only while the recorder is on.");
            page.Children.Add(diag);
            return page;
        }
    }
}
