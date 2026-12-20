// Off Record launcher: the graphics presets (Upscaling page) and the in-game keys page.
// Presets (Ultra Performance to Ultra) set the upscaler's mode, the texture detail and the title's untested graphics
// settings together, and one is suggested for the PC; ray tracing and frame generation are left as they are (a preset
// never turns frame generation on). Two ray-tracing presets (PS5 Pro, Ultra + RT) turn the RT shadows on instead and
// leave the upscaler, its mode, frame generation, the frame cap and textures alone; they turn Ray Reconstruction off
// and offer to set NVIDIA's shader heap. The dialog lists the changes before anything is written.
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
using System.Windows.Interop;
using System.Windows.Media;

namespace LarpLauncher
{
    sealed partial class MainWindow
    {
        sealed class Preset
        {
            public string Name, Mode, Texture, Level, Distance, About;
            /// Keys set to their own values ("key=value"), after the level and the distances. Null fields are not touched.
            public string[] Set;
            /// A ray-tracing preset: leaves the upscaler alone, turns Ray Reconstruction off, checks NVIDIA's shader heap.
            public bool Rt;
            /// What ray tracing costs, in plain words (RT presets).
            public string Cost;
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
            // Ray tracing: both ran the whole benchmark route with no crash, frame generation off (rt-shadow-1220).
            // PS5 Pro is the console's Pro deltas over the player's own settings (datamine, low confidence) plus
            // rt_dynamic_shadows, which the test had on. Ultra + RT writes Ultra's keys one by one:
            // graphics_quality_preset has no reader in the layer. Ray Reconstruction stays off: with it the RT
            // shadows skip their denoiser.
            new Preset { Name = "PS5 Pro", Rt = true,
                Set = new[] { "rt_directional_shadows=high", "rt_local_shadows=high", "rt_dynamic_shadows=on", "rt_lod_light_shadows=on", "bvh_quality=ultra",
                    "global_illumination_quality=high", "shadow_alpha_shadow_quality=high", "directional_shadow_quality=low", "local_shadow_quality=low" },
                About = "Your settings plus the PS5 Pro's ray-traced shadows (sun, local lights, moving things, distant lights); the drawn sun and local shadows go to low.",
                Cost = "Costs about 6 fps (45.6 against 51.3 without ray tracing on an RTX 4080 SUPER, 1440p, DLSS Quality)." },
            new Preset { Name = "Ultra + RT", Level = "ultra", Distance = "1.5", Rt = true,
                Set = new[] { "rt_directional_shadows=high", "rt_local_shadows=high", "rt_dynamic_shadows=on", "rt_lod_light_shadows=on" },
                About = "Ultra's effects and distances with ray-traced shadows on top; your upscaler and textures stay as they are.",
                Cost = "Ray tracing costs about 5 fps (47.2 against 51.7 without it on an RTX 4080 SUPER, 1440p, DLSS Quality)." },
        };

        /// The presets without ray tracing come first: the suggestion picks only among them.
        static int PlainPresets { get { return Presets.Count(x => !x.Rt); } }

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
            tier = Math.Max(0, Math.Min(PlainPresets - 1, tier));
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
            body.Children.Add(Text("One click sets the upscaler's mode, the texture detail and the game's own graphics settings that are still untested on PC (Advanced page), together; the window lists the changes before they are saved. The first five leave ray tracing and frame generation as they are. The two RT presets turn ray-traced shadows on and leave the upscaler, frame generation, the frame cap and textures as they are.", Fs("TypeCaption"), Brush("Muted")));
            string why;
            int suggested = -1;
            try { suggested = SuggestedPreset(out why); } catch { why = null; }
            if (suggested >= 0)
            {
                var s = Text("Suggested for this PC: " + Presets[suggested].Name + ". " + why + ".", Fs("TypeCaption"), Brush("Text"));
                s.Margin = new Thickness(0, 10, 0, 0);
                body.Children.Add(s);
            }
            // Four to a row: seven presets make two rows (the RT two end the second), and a narrow window keeps them readable.
            var grid = new UniformGrid { Columns = Math.Min(4, Presets.Length), Margin = new Thickness(0, 12, -10, 0) };
            for (int i = 0; i < Presets.Length; i++)
            {
                var pp = Presets[i];
                var cell = new StackPanel { Margin = new Thickness(0, 0, 10, 14) };
                var b = new Button { Content = IconLabel(i == suggested ? "" : "", pp.Name, 7), HorizontalContentAlignment = HorizontalAlignment.Center };
                if (i == suggested) b.ToolTip = Tip("Suggested for this PC");
                b.Click += delegate { ApplyPreset(pp); };
                lockable.Add(b);
                cell.Children.Add(b);
                var t = Text((i == suggested ? "Suggested. " : "") + pp.About + (pp.Cost != null ? " " + pp.Cost : ""), Fs("TypeLabel"), Brush("Dim"));
                t.Margin = new Thickness(2, 7, 0, 0);
                t.LineHeight = 16;
                cell.Children.Add(t);
                grid.Children.Add(cell);
            }
            body.Children.Add(grid);
            var rtNote = Text("RT presets need NVIDIA's shader heap at 2048 MB: every ray-tracing crash in testing (0x887A0005) ran on the driver's default 512 MB. Play asks Windows once for permission to set it. They also turn Ray Reconstruction off: with it on, the ray-traced shadows skip their denoiser.", Fs("TypeCaption"), Brush("Muted"));
            body.Children.Add(rtNote);
            // Setting the heap was declined (or switched off) in launcher.ini: offer it here.
            heapOffer = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 10, 0, 0), Visibility = Visibility.Collapsed };
            var heapBtn = new Button { Content = IconLabel("\uEA18", "Set the shader heap to 2048 MB", 7) };
            heapBtn.Click += delegate { SetNvHeapNow(); };
            lockable.Add(heapBtn);
            heapOffer.Children.Add(heapBtn);
            var heapWhy = Text("Setting it was declined on this PC. Windows asks for administrator permission.", Fs("TypeCaption"), Brush("Warn"));
            heapWhy.Margin = new Thickness(12, 0, 0, 0);
            heapWhy.VerticalAlignment = VerticalAlignment.Center;
            heapOffer.Children.Add(heapWhy);
            body.Children.Add(heapOffer);
            FillHeapOffer();
            ((StackPanel)card.Child).Children.Add(body);
            page.Children.Insert(0, card);
            page.Children.Insert(0, title);
        }

        StackPanel heapOffer;

        /// launcher.ini nv_shader_heap = declined (or off): the prompt was answered No, so Play will not ask again.
        bool HeapDeclined()
        {
            string m = "";
            try { m = (IniFile.Load(PrefsPath).Get("nv_shader_heap") ?? "").Trim().ToLowerInvariant(); } catch { }
            return m == "declined" || m == "off";
        }

        bool HasNvidiaCard()
        {
            try { return HasNvidia(GpuLines()); } catch { return false; }
        }

        /// The offer under the presets: an NVIDIA card and the heap declined.
        void FillHeapOffer()
        {
            if (heapOffer == null) return;
            heapOffer.Visibility = HasNvidiaCard() && HeapDeclined() ? Visibility.Visible : Visibility.Collapsed;
        }

        /// What nv-profile reads and sets: the layer's exe in bin.
        StartPlan HeapPlan()
        {
            return new StartPlan { BinDir = Bin, Here = Path.GetDirectoryName(Bin), Exe = Path.Combine(Bin, ExeName) };
        }

        /// For an RT preset's dialog: NVIDIA's shader heap in words, and whether to offer setting it (below 1024 MiB).
        string RtHeapNote(out bool offer)
        {
            offer = false;
            if (!HasNvidiaCard()) return null;
            string why;
            int heap = LarpStart.NvHeapMb(HeapPlan(), out why);
            if (heap >= 1024) return "NVIDIA shader heap: " + heap + " MB, as ray tracing needs.";
            const string need = "Ray tracing needs NVIDIA's shader heap at 2048 MB: every ray-tracing crash in testing (0x887A0005) ran on the driver's default 512 MB.";
            if (heap == 0) return need + " It could not be checked here (" + why + ").";
            offer = true;
            return need + " This PC has 512 MB" + (HeapDeclined() ? " (setting it was declined)" : "") + ": after saving, the launcher offers to set it (Windows asks for administrator permission).";
        }

        /// Sets NVIDIA's shader heap to 2048 MiB now, as Play does (Start.cs NvShaderHeap: Windows asks for
        /// administrator permission). launcher.ini nv_shader_heap goes back to ask first, so an earlier No does not stop it.
        void SetNvHeapNow()
        {
            if (IsGameRunning() || launching) { SetStatus("The game is running: set the shader heap once it has closed.", "warn"); return; }
            try { var ini = IniFile.Load(PrefsPath); ini.Set("nv_shader_heap", "ask"); ini.Save(); } catch { }
            var plan = HeapPlan();
            string prefs = PrefsPath;
            IntPtr owner = IntPtr.Zero;
            try { owner = new WindowInteropHelper(this).Handle; } catch { }
            SetStatus("NVIDIA shader heap: asking Windows for administrator permission…", "info");
            System.Threading.Tasks.Task.Run(() =>
            {
                try { LarpStart.NvShaderHeap(plan, prefs, owner, true); }
                catch (Exception e) { plan.Said.Add("NVIDIA shader heap: could not be set (" + e.Message + ")"); }
                string last = plan.Said.Count > 0 ? plan.Said[plan.Said.Count - 1] : "NVIDIA shader heap: no answer";
                bool ok = last.Contains(" set to ") || last.Contains("nothing to change");
                Dispatcher.BeginInvoke(new Action(() => { SetStatus(last, ok ? "ok" : "warn"); FillHeapOffer(); }));
            });
        }

        /// After an RT preset is saved: ask whether to set the heap now.
        void OfferHeap()
        {
            if (MessageBox.Show(this, "Set NVIDIA's shader heap to 2048 MB now?\n\nRay tracing on the driver's default 512 MB crashed the graphics card in testing (0x887A0005). Windows asks for administrator permission.",
                "NVIDIA shader heap", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.Yes) == MessageBoxResult.Yes) SetNvHeapNow();
        }

        static string Pretty(string key, string v) { return v.Length == 0 ? v : char.ToUpperInvariant(v[0]) + v.Substring(1); }

        void ApplyPreset(Preset p)
        {
            if (IsGameRunning() || launching) { SetStatus("The game is running: use F10 in the game, or set a preset once it has closed.", "warn"); return; }
            bool written = p.Rt ? byKey.ContainsKey("rt_directional_shadows") : byKey.ContainsKey("upscaler_mode") && byKey.ContainsKey("texture_detail");
            if (!written)
            {
                SetStatus("No preset set: the layer's settings.ini has no " + (p.Rt ? "rt_directional_shadows yet. Start the game once and it writes it." : "upscaler_mode or texture_detail yet. Start the game once and it writes them."), "bad");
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
            if (!p.Rt && byKey.TryGetValue("upscaler", out up) && (up.Current == "off" || up.Current == "default"))
            {
                // A mode needs an upscaler: DLSS on an NVIDIA card, FSR on any other.
                bool nvidia = false;
                try { nvidia = GpuLines().Any(g => g.IndexOf("NVIDIA", StringComparison.OrdinalIgnoreCase) >= 0); } catch { }
                want("upscaler", nvidia ? "dlss" : "fsr", changes);
            }
            if (p.Mode != null) want("upscaler_mode", p.Mode, changes);
            if (p.Texture != null) want("texture_detail", p.Texture, changes);
            if (p.Level != null) foreach (var k in PresetLevelKeys) want(k, p.Level, untested);
            if (p.Distance != null) foreach (var k in PresetDistanceKeys) want(k, p.Distance, untested);
            if (p.Set != null)
                foreach (var kv in p.Set)
                {
                    int eq = kv.IndexOf('=');
                    string key = kv.Substring(0, eq);
                    untested.RemoveAll(u => string.Equals(u.Key.Spec.Key, key, StringComparison.OrdinalIgnoreCase));   // its own value wins over the level
                    want(key, kv.Substring(eq + 1), changes);
                }
            // RT presets: Ray Reconstruction off (with it the RT shadows skip their denoiser); the heap as it stands.
            bool rrOff = p.Rt && LarpSwitches.On(SwitchPrefs()[LarpSwitches.RrKey], LarpSwitches.Default(LarpSwitches.RrKey));
            bool offerHeap = false;
            string heapNote = p.Rt ? RtHeapNote(out offerHeap) : null;
            if (changes.Count + untested.Count == 0 && !rrOff)
            {
                SetStatus("The " + p.Name + " preset is what is set already.", "ok");
                if (offerHeap) { if (opts.PresetResult != null) { try { File.AppendAllText(opts.PresetResult, "heap: " + heapNote + Environment.NewLine); } catch { } } else OfferHeap(); }
                return;
            }
            Item fg;
            string fgNow = byKey.TryGetValue("frame_generation", out fg) ? PrettyValue(fg, fg.Current) : null;
            string level = p.Level == "default" ? "the console's own values (default)" : p.Level;
            var msg = "The " + p.Name + " preset changes:\n\n" + string.Join("\n", changes.Select(c => "  " + c.Key.Spec.Label + ":  " + PrettyValue(c.Key, c.Key.Current) + "  →  " + PrettyValue(c.Key, c.Value))) +
                (rrOff ? (changes.Count > 0 ? "\n" : "") + "  Ray Reconstruction:  On  →  Off" : "") +
                (untested.Count > 0 ? (changes.Count > 0 || rrOff ? "\n" : "") + "  " + untested.Count + " of the game's untested graphics settings  →  " + level +
                    (p.Distance != "default" ? ", detail distances " + p.Distance : p.Level == "default" ? "" : ", detail distances default") : "") +
                (p.Rt ? "\n\nThe ray-traced shadows are among the game's untested settings: if the picture or the game misbehaves, \"Untested to default\" (Advanced) puts them all back."
                      : untested.Count > 0 ? "\n\nUntested means their effect on PC is not known yet: if the picture or the game misbehaves, the Balanced preset or \"Untested to default\" (Advanced) puts them back." : "") +
                (p.Rt ? "\n\n" + p.Cost + (rrOff ? " Ray Reconstruction goes off: with it on, the ray-traced shadows skip their denoiser." : "") +
                        (heapNote != null ? "\n\n" + heapNote : "") +
                        "\n\nThe upscaler, its mode, the frame cap and textures stay as they are" + (fgNow != null ? "; frame generation stays " + fgNow : "") + "."
                      : fgNow != null ? "\n\nRay tracing stays as it is; frame generation stays " + fgNow + "." : "") + "\n\nSave these now?";
            if (opts.PresetResult != null) { try { File.AppendAllText(opts.PresetResult, msg + Environment.NewLine); } catch { } } // tests: the dialog's text, answered yes
            else if (MessageBox.Show(this, msg, "Preset: " + p.Name, MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.Yes) != MessageBoxResult.Yes) return;
            int n = changes.Count + untested.Count + (rrOff ? 1 : 0);
            foreach (var c in changes.Concat(untested)) c.Key.Current = c.Value;
            if (rrOff)
            {
                SaveSwitch(LarpSwitches.RrKey, "off");
                if (rrSwitch != null) { bool was = suppress; suppress = true; rrSwitch.IsChecked = false; suppress = was; FillRr(); }
            }
            ApplyValues();
            UpdateDirty();
            if (Save())
            {
                SetStatus("Preset " + p.Name + " saved (" + n + (n == 1 ? " change)." : " changes)."), "ok");
                if (offerHeap)
                {
                    if (opts.PresetResult != null) { try { File.AppendAllText(opts.PresetResult, "heap offer: Set NVIDIA's shader heap to 2048 MB now? (not asked in a test)" + Environment.NewLine); } catch { } }
                    else OfferHeap();
                }
            }
        }

        static string PrettyValue(Item it, string v) { return Pretty(it, v); }

        // =====================================================================================
        //  In-game keys
        // =====================================================================================

        static Border GameKeyCap(string k)
        {
            return new Border
            {
                Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1, 1, 1, 2), CornerRadius = Rad("RadiusSmall"),
                Padding = new Thickness(8, 2, 8, 3), Margin = new Thickness(0, 0, 5, 0), VerticalAlignment = VerticalAlignment.Center,
                Child = new TextBlock { Text = k, FontSize = Fs("TypeCaption"), FontWeight = FontWeights.SemiBold, FontFamily = Family("FontMono") },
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
            right.Children.Add(new TextBlock { Text = what, FontSize = Fs("TypeBody"), FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap });
            if (detail != null) right.Children.Add(new TextBlock { Text = detail, FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 2, 0, 0), LineHeight = 17 });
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
            ((StackPanel)pad.Child).Children.Add(new TextBlock { Text = "Without the keyboard-and-mouse add-on (no bindings.ini) and while no controller is in use, these keys stand in for a controller. The add-on's keys are on the Keyboard & mouse page.", FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(20, 14, 20, 4), LineHeight = 17 });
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
