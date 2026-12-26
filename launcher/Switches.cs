// Off Record launcher: the layer's switches, ported from Darner (tyr0nsur / trustno1-coder and contributors,
// GPL-3.0-or-later), kept in launcher.ini (launch.ps1 refuses unknown keys in options.ini) and handed to larp as LARP_*
// variables at Play. Every one of them is taken out of the start's environment first (Start.cs already clears every
// inherited LARP_*), so a switch at its default hands larp nothing and larp's own default (or its F1 menu) holds.
//   rr = on|off (off)                        -> LARP_RR=1: DLSS Ray Reconstruction, NVIDIA and the DLSS upscaler only
//   rr_preset = auto|d|e (auto)              -> LARP_RR_PRESET=D|E (auto: unset, NGX's own)
//   fx_dof, fx_vignette, fx_screen_overlay, fx_screen_edges, fx_heat_haze, fx_aim_vignette, fx_lens_flare = on|off
//                                            (on: the effect shows) -> off sets LARP_NO_DOF, LARP_NO_VIGNETTE,
//                                            LARP_NO_SCREEN_OVERLAY, LARP_NO_SCREEN_GRADIENT, LARP_NO_HEAT_HAZE,
//                                            LARP_NO_AIM_VIGNETTE, LARP_NO_LENS_FLARE = 1
//   supersampling = off|1.25|1.5|2 (off)     -> LARP_SUPERSAMPLING
//   panel_gpu_temp = on|off (off)            -> LARP_PANEL_GPU_TEMP=1
//   impulse_triggers = on|off (on)           -> off: LARP_IMPULSE_TRIGGERS=0
//   compile_speed = normal|fast|max (normal) -> LARP_COMPILE_SPEED=fast|max (normal: unset, so the layer's F10 choice holds)
//   kept_textures = default|256|512|1024 (default) -> LARP_KEPT_MIPS_MB (default: unset, the layer's own 128 MB)
// LARP_RR and the first five screen effects change larp's shader translations (they are in its pipeline cache's
// identity), so the pre-compile gets them too, and the first start after a change translates those shaders again.
// The others are runtime-only in larp and go to Play only.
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

namespace LarpLauncher
{
    /// The switches and what a start gets from them (no window: the start and the tests use it).
    static class LarpSwitches
    {
        public sealed class Fx
        {
            public string Key, Label, About, Env;
            public bool Retranslates;   // a shader translation switch in larp (the pipeline cache's identity)
        }

        public static readonly Fx[] Effects =
        {
            new Fx { Key = "fx_dof", Label = "Depth of field", Env = "LARP_NO_DOF", Retranslates = true, About = "The blur in front of and behind what the camera looks at (cutscenes, aiming, the phone)." },
            new Fx { Key = "fx_vignette", Label = "Vignette", Env = "LARP_NO_VIGNETTE", Retranslates = true, About = "The darkened corners of the picture." },
            new Fx { Key = "fx_screen_overlay", Label = "Screen overlay", Env = "LARP_NO_SCREEN_OVERLAY", Retranslates = true, About = "The full-screen tint and texture the title lays over the picture (dirt, grain)." },
            new Fx { Key = "fx_screen_edges", Label = "Dark screen edges", Env = "LARP_NO_SCREEN_GRADIENT", Retranslates = true, About = "The dark gradient along the top and bottom edges of the screen." },
            new Fx { Key = "fx_heat_haze", Label = "Heat haze", Env = "LARP_NO_HEAT_HAZE", Retranslates = true, About = "The shimmer above hot roads, engines and fires." },
            new Fx { Key = "fx_aim_vignette", Label = "Aim and speed vignette", Env = "LARP_NO_AIM_VIGNETTE", Retranslates = false, About = "The vignette that closes in while aiming or moving fast." },
            new Fx { Key = "fx_lens_flare", Label = "Lens flare", Env = "LARP_NO_LENS_FLARE", Retranslates = false, About = "The streaks and rings from the sun and bright lights." },
        };

        public const string RrKey = "rr", RrPresetKey = "rr_preset", SupersamplingKey = "supersampling", GpuTempKey = "panel_gpu_temp", ImpulseKey = "impulse_triggers";
        public const string CompileSpeedKey = "compile_speed";
        public static readonly string[] Speeds = { "normal", "fast", "max" };
        public const string KeptTexturesKey = "kept_textures";
        public static readonly string[] KeptSizes = { "default", "256", "512", "1024" };
        public static readonly string[] RrPresets = { "auto", "d", "e" };
        public static readonly string[] Factors = { "off", "1.25", "1.5", "2" };

        /// Every variable these switches hand larp: all taken out before a start is given its own.
        public static readonly string[] Managed =
        {
            "LARP_RR", "LARP_RR_PRESET", "LARP_NO_DOF", "LARP_NO_VIGNETTE", "LARP_NO_SCREEN_OVERLAY", "LARP_NO_SCREEN_GRADIENT",
            "LARP_NO_HEAT_HAZE", "LARP_NO_AIM_VIGNETTE", "LARP_NO_LENS_FLARE", "LARP_SUPERSAMPLING", "LARP_PANEL_GPU_TEMP", "LARP_IMPULSE_TRIGGERS",
            "LARP_COMPILE_SPEED", "LARP_KEPT_MIPS_MB",
        };

        /// The launcher.ini keys of these switches.
        public static IEnumerable<string> Keys
        {
            get { return new[] { RrKey, RrPresetKey }.Concat(Effects.Select(f => f.Key)).Concat(new[] { SupersamplingKey, GpuTempKey, ImpulseKey, CompileSpeedKey, KeptTexturesKey }); }
        }

        public static bool Default(string key)
        {
            return key == ImpulseKey || key.StartsWith("fx_", StringComparison.Ordinal);
        }

        public static bool On(string value, bool dflt)
        {
            string v = (value ?? "").Trim().ToLowerInvariant();
            if (v == "on" || v == "1" || v == "true" || v == "yes") return true;
            if (v == "off" || v == "0" || v == "false" || v == "no") return false;
            return dflt;
        }

        /// A supersampling factor as larp takes it (1.25, 1.5, 2), or "off".
        public static string Factor(string value)
        {
            string v = (value ?? "").Trim().ToLowerInvariant().TrimEnd('x').Trim();
            double d;
            if (!double.TryParse(v, NumberStyles.Float, CultureInfo.InvariantCulture, out d)) return "off";
            if (Math.Abs(d - 1.25) < 1e-6) return "1.25";
            if (Math.Abs(d - 1.5) < 1e-6) return "1.5";
            if (Math.Abs(d - 2) < 1e-6) return "2";
            return "off";
        }

        /// The layer's shader compile speed (normal, fast, max): anything else is normal.
        public static string CompileSpeed(string value)
        {
            string v = (value ?? "").Trim().ToLowerInvariant();
            return v == "fast" || v == "max" ? v : "normal";
        }

        /// How many MB of textures the layer keeps after the game let go of them (256, 512, 1024): anything else is default.
        public static string KeptTextures(string value)
        {
            string v = (value ?? "").Trim().ToLowerInvariant();
            if (v.EndsWith("mb", StringComparison.Ordinal)) v = v.Substring(0, v.Length - 2).Trim();
            return v == "256" || v == "512" || v == "1024" ? v : "default";
        }

        public static string RrPreset(string value)
        {
            string v = (value ?? "").Trim().ToLowerInvariant();
            return v == "d" || v == "e" ? v : "auto";
        }

        /// A switch's value as launcher.ini keeps it (on/off, a factor, a model).
        public static string Normal(string key, string value)
        {
            if (key == SupersamplingKey) return Factor(value);
            if (key == RrPresetKey) return RrPreset(value);
            if (key == CompileSpeedKey) return CompileSpeed(value);
            if (key == KeptTexturesKey) return KeptTextures(value);
            return On(value, Default(key)) ? "on" : "off";
        }

        /// The switches as launcher.ini has them now (each key, normalised; a key it lacks has its default).
        public static Dictionary<string, string> Read(string prefsPath)
        {
            IniFile ini = null;
            try { ini = IniFile.Load(prefsPath); } catch { }
            var d = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (string k in Keys) d[k] = Normal(k, ini != null ? ini.Get(k) : null);
            return d;
        }

        static string Get(IDictionary<string, string> prefs, string key)
        {
            string v;
            return prefs != null && prefs.TryGetValue(key, out v) ? v : null;
        }

        /// After Start.cs's plan (Play, or the pre-compile with warm): every switch's variable taken out, then set as
        /// launcher.ini asks. The pre-compile gets only those that change larp's translations. upscaler: settings.ini's
        /// upscaler as it will be saved; resolution: options.ini's. Returns a warning for the status line (Ray
        /// Reconstruction on without its model file in bin\dlss), or null.
        public static string Apply(StartPlan p, IDictionary<string, string> prefs, bool warm, IList<string> gpuLines, string upscaler, string resolution)
        {
            string warning = null;
            foreach (string k in Managed) p.Env.Remove(k);
            // DLSS Ray Reconstruction: NVIDIA cards and the DLSS upscaler only (with FSR it would only re-translate shaders).
            if (On(Get(prefs, RrKey), false))
            {
                string why = !MainWindow.HasNvidia(gpuLines ?? new string[0]) ? "it needs an NVIDIA graphics card"
                    : !string.Equals(upscaler, "dlss", StringComparison.OrdinalIgnoreCase) ? "it runs only with the DLSS upscaler (the upscaler is " + (string.IsNullOrEmpty(upscaler) ? "not set" : upscaler) + "; Upscaling page)"
                    : null;
                if (why != null) { if (!warm) p.Said.Add("Ray Reconstruction: not used: " + why); }
                else
                {
                    p.Env["LARP_RR"] = "1";
                    string preset = RrPreset(Get(prefs, RrPresetKey));
                    if (!warm)
                    {
                        if (preset != "auto") p.Env["LARP_RR_PRESET"] = preset.ToUpperInvariant();
                        bool dlssd = HasRrModel(p.BinDir);
                        p.Said.Add("Ray Reconstruction: on, model " + (preset == "auto" ? "auto (NGX's own)" : preset.ToUpperInvariant())
                            + (dlssd ? "" : "; no " + RrModelFile + " in bin\\dlss, so NGX takes the driver's own (older) copy"));
                        if (!dlssd) warning = "Ray Reconstruction is on, but bin\\dlss has no " + RrModelFile + ": the layer falls back to the driver's older copy. A full copy of the package has it.";
                    }
                }
            }
            var off = new List<string>();
            foreach (var fx in Effects)
            {
                if (On(Get(prefs, fx.Key), true)) continue;
                if (warm && !fx.Retranslates) continue;
                p.Env[fx.Env] = "1";
                off.Add(fx.Label.ToLowerInvariant());
            }
            if (warm) return warning;
            if (off.Count > 0) p.Said.Add("screen effects off: " + string.Join(", ", off) + " (launcher.ini)");
            string f = Factor(Get(prefs, SupersamplingKey));
            if (f != "off")
            {
                p.Env["LARP_SUPERSAMPLING"] = f;
                string note = "";
                string fg;
                // larp leaves supersampling out under Streamline's frame generation (it generates from the window-sized
                // back buffer); its own frame generation supersamples, so this start goes without Streamline's.
                if (p.Env.TryGetValue("LARP_FG_BACKEND", out fg) && string.Equals(fg, "streamline", StringComparison.OrdinalIgnoreCase))
                {
                    p.Env.Remove("LARP_FG_BACKEND");
                    note += "; frame generation through the layer's own, not Streamline, for this start (the layer leaves supersampling out with Streamline's)";
                }
                if (string.IsNullOrEmpty(resolution) || resolution == "default") note += "; it needs a Resolution (Display page, or F1 in the game), else the layer leaves it out";
                p.Said.Add("supersampling: " + f + "x" + note);
            }
            if (On(Get(prefs, GpuTempKey), false)) { p.Env["LARP_PANEL_GPU_TEMP"] = "1"; p.Said.Add("F9 panel: GPU temperature on (launcher.ini panel_gpu_temp)"); }
            if (!On(Get(prefs, ImpulseKey), true)) { p.Env["LARP_IMPULSE_TRIGGERS"] = "0"; p.Said.Add("impulse triggers: off (launcher.ini impulse_triggers)"); }
            // Play only: `warm` (the pre-compile) already uses every thread.
            string speed = CompileSpeed(Get(prefs, CompileSpeedKey));
            if (speed != "normal") { p.Env["LARP_COMPILE_SPEED"] = speed; p.Said.Add("shader compile speed: " + speed + " (launcher.ini compile_speed)"); }
            string kept = KeptTextures(Get(prefs, KeptTexturesKey));
            if (kept != "default") { p.Env["LARP_KEPT_MIPS_MB"] = kept; p.Said.Add("used textures kept: up to " + kept + " MB (launcher.ini kept_textures)"); }
            return warning;
        }

        /// DLSS Ray Reconstruction's model, beside nvngx_dlss.dll in bin\dlss (larp's LARP_DLSS_PATH). Updates bring it
        /// like every file of the release (bin/dlss/** in the manifest, checked by SHA-256).
        public const string RrModelFile = "nvngx_dlssd.dll";

        public static bool HasRrModel(string bin)
        {
            try { return File.Exists(Path.Combine(bin ?? "", "dlss", RrModelFile)); } catch { return false; }
        }
    }

    sealed partial class MainWindow
    {
        Dictionary<string, string> SwitchPrefs() { return LarpSwitches.Read(PrefsPath); }

        void SaveSwitch(string key, string value)
        {
            try
            {
                var p = IniFile.Load(PrefsPath);
                if (!p.Exists) { SavePrefs(); p = IniFile.Load(PrefsPath); }
                if (!p.Exists)
                {
                    File.WriteAllText(PrefsPath, "; The launcher's own choices (console, intro video, minimize while playing, Steam).\r\n", new UTF8Encoding(false));
                    p = IniFile.Load(PrefsPath);
                }
                if (p.Set(key, LarpSwitches.Normal(key, value))) p.Save();
            }
            catch (Exception e) { SetStatus("Could not write launcher.ini: " + e.Message, "bad"); }
        }

        CheckBox SwitchBox(string key, Dictionary<string, string> now, string onText, string offText)
        {
            var sw = new CheckBox { Style = StyleOf("Switch"), IsChecked = LarpSwitches.On(now[key], LarpSwitches.Default(key)) };
            sw.Checked += delegate { if (suppress) return; SaveSwitch(key, "on"); if (onText != null) SetStatus(onText, "info"); };
            sw.Unchecked += delegate { if (suppress) return; SaveSwitch(key, "off"); if (offText != null) SetStatus(offText, "info"); };
            lockable.Add(sw);
            return sw;
        }

        ComboBox SwitchCombo(string key, Dictionary<string, string> now, string[] values, Func<string, string> label, string changedText)
        {
            var combo = new ComboBox { Width = 236 };
            foreach (string v in values) combo.Items.Add(new ComboBoxItem { Content = label(v), Tag = v });
            combo.SelectedItem = combo.Items.Cast<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == now[key]) ?? combo.Items[0];
            combo.SelectionChanged += delegate
            {
                if (suppress) return;
                var sel = combo.SelectedItem as ComboBoxItem;
                if (sel == null) return;
                SaveSwitch(key, (string)sel.Tag);
                if (changedText != null) SetStatus(changedText, "info");
            };
            lockable.Add(combo);
            return combo;
        }

        /// Upscaling page: DLSS Ray Reconstruction and its model.
        void AddRrCard(StackPanel page)
        {
            var now = SwitchPrefs();
            page.Children.Add(GroupTitle("Ray Reconstruction"));
            var card = Card();
            bool nvidia = false;
            try { nvidia = MainWindow.HasNvidia(GpuLines()); } catch { }
            var sw = SwitchBox(LarpSwitches.RrKey, now, "Ray Reconstruction on from the next Play (with the DLSS upscaler). Its first start translates shaders again: a long load, once.", "Ray Reconstruction off from the next Play.");
            if (!nvidia) { sw.IsChecked = false; sw.IsEnabled = false; lockable.Remove(sw); }
            AddRow(card, "Ray Reconstruction",
                nvidia ? "NVIDIA's DLSS Ray Reconstruction cleans up the ray-traced reflections in place of the title's own filters. With the DLSS upscaler only (Upscaler above). Costs about 4 to 6 fps on an RTX 4080 SUPER at 1440p. The first start after turning it on (or off) translates the game's shaders again once: a long load."
                       : "NVIDIA cards only: no NVIDIA graphics card was found in this PC.",
                null, sw, null, "launcher.ini · rr → LARP_RR=1");
            var model = SwitchCombo(LarpSwitches.RrPresetKey, now, LarpSwitches.RrPresets,
                v => v == "auto" ? "Auto (recommended)" : v == "d" ? "D" : "E (leaves trails)", "Ray Reconstruction's model is set for the next Play.");
            if (!nvidia) { model.IsEnabled = false; lockable.Remove(model); }
            rrSwitch = sw;
            rrState = new TextBlock { FontSize = Fs("TypeCaption"), Foreground = Brush("Warn"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(20, 0, 20, 14), Visibility = Visibility.Collapsed };
            sw.Checked += delegate { FillRr(); };
            sw.Unchecked += delegate { FillRr(); };
            AddRow(card, "Ray Reconstruction model", "Auto lets NGX pick (recommended). D and E are NVIDIA's two models; E leaves trails behind moving things. Changing it does not translate shaders again.", null, model, null, "launcher.ini · rr_preset → LARP_RR_PRESET (auto: unset)");
            ((StackPanel)card.Child).Children.Add(rrState);
            page.Children.Add(card);
            FillRr();
        }

        CheckBox rrSwitch;
        TextBlock rrState;

        /// The warning under Ray Reconstruction: on, and no nvngx_dlssd.dll in bin\dlss.
        void FillRr()
        {
            if (rrState == null || rrSwitch == null) return;
            bool missing = rrSwitch.IsChecked == true && !LarpSwitches.HasRrModel(Bin);
            rrState.Text = missing ? "bin\\dlss has no " + LarpSwitches.RrModelFile + " (Ray Reconstruction's model): the layer falls back to the driver's older copy. A full copy of the package has it." : "";
            rrState.Visibility = missing ? Visibility.Visible : Visibility.Collapsed;
        }

        /// Display page: the screen effects, supersampling and the F9 panel's GPU temperature.
        void AddPictureSwitchCards(StackPanel page)
        {
            var now = SwitchPrefs();
            page.Children.Add(GroupTitle("Screen effects"));
            var fxCard = Card();
            foreach (var fx in LarpSwitches.Effects)
            {
                var f = fx;
                var sw = SwitchBox(f.Key, now, f.Label + " shown from the next Play.", f.Label + " left out from the next Play.");
                string about = f.About + (f.Retranslates ? " Changing it translates the affected shaders again at the next start (once)." : "");
                AddRow(fxCard, f.Label, about, about + "\n\nOn: as the title has it. Off: the layer leaves it out.", sw, null, "launcher.ini · " + f.Key + " (off → " + f.Env + "=1)");
            }
            page.Children.Add(fxCard);

            page.Children.Add(GroupTitle("Supersampling"));
            var ssCard = Card();
            var ss = SwitchCombo(LarpSwitches.SupersamplingKey, now, LarpSwitches.Factors, v => v == "off" ? "Off" : v + "×", "Supersampling is set for the next Play.");
            AddRow(ssCard, "Supersampling",
                "The game renders above the screen's size (1.5× at 1440p is 4K) and the layer filters it down to the window: a sharper, steadier picture for a lot of the card's time (1.5× is about twice the pixels, 2× four times). Needs a Resolution (above) in 16:9. With it on, frame generation goes through the layer's own rather than Streamline's, which the layer cannot supersample with.",
                null, ss, null, "launcher.ini · supersampling → LARP_SUPERSAMPLING (off: unset)");
            page.Children.Add(ssCard);

            page.Children.Add(GroupTitle("HUD and overlay"));
            var hudCard = Card();
            var temp = SwitchBox(LarpSwitches.GpuTempKey, now, "The F9 panel shows the card's temperature from the next Play.", null);
            AddRow(hudCard, "GPU temperature on the F9 panel", "A row with the graphics card's temperature on the layer's performance panel (F9). NVIDIA cards (the driver's NVML); other cards show no row.", null, temp, null, "launcher.ini · panel_gpu_temp → LARP_PANEL_GPU_TEMP=1");
            page.Children.Add(hudCard);
        }

        /// Game page: the controller.
        void AddControllerCard(StackPanel page)
        {
            var now = SwitchPrefs();
            page.Children.Add(GroupTitle("Controller"));
            var card = Card();
            var sw = SwitchBox(LarpSwitches.ImpulseKey, now, "Impulse triggers on from the next Play.", "Impulse triggers off from the next Play.");
            AddRow(card, "Impulse triggers (Xbox)", "The rumble in the triggers of Xbox One and Series controllers, as the title asks for it. Off: the triggers stay still (the body's rumble stays).", null, sw, null, "launcher.ini · impulse_triggers (off → LARP_IMPULSE_TRIGGERS=0)");
            page.Children.Add(card);
        }

        /// Performance page: the layer's shader compile speed (the F10 menu has the same row).
        void AddCompileSpeedCard(StackPanel page)
        {
            var now = SwitchPrefs();
            page.Children.Add(GroupTitle("Shader compiling"));
            var card = Card();
            var speed = SwitchCombo(LarpSwitches.CompileSpeedKey, now, LarpSwitches.Speeds,
                v => v == "fast" ? "Fast" : v == "max" ? "Max" : "Normal", "Shader compile speed is set for the next Play.");
            AddRow(card, "Shader compile speed",
                "How many processor threads compile the game's shaders. Fast and Max keep more of them compiling while you play, so new places and effects are ready sooner, and use more while loading where the PC's memory allows. Max may cost fps while new things compile in the world. Normal leaves it to the F10 menu (Memory > Shader compiling); Fast or Max here wins over it.",
                null, speed, null, "launcher.ini · compile_speed → LARP_COMPILE_SPEED (normal: unset)");
            page.Children.Add(card);
        }

        /// Performance page: how many used textures the layer keeps on the card.
        void AddKeptTexturesCard(StackPanel page)
        {
            var now = SwitchPrefs();
            page.Children.Add(GroupTitle("Texture memory"));
            var card = Card();
            var kept = SwitchCombo(LarpSwitches.KeptTexturesKey, now, LarpSwitches.KeptSizes,
                v => v == "default" ? "Default (128 MB)" : v + " MB", "Used textures kept is set for the next Play.");
            AddRow(card, "Used textures kept",
                "How much graphics memory may hold textures the game has just let go of, in case it wants them back a moment later. More may mean fewer hitches when you turn quickly or go back and forth; it is not proven yet. When graphics memory runs short, these textures are given up first by themselves.",
                null, kept, null, "launcher.ini · kept_textures → LARP_KEPT_MIPS_MB (default: unset)");
            page.Children.Add(card);
        }

        // ---- tests: --switches-and-exit <file> with --switch-op <op> (repeated) ----
        //   set:<key>=<value>    as the page saves it          get              every switch as launcher.ini has it
        //   env:play|env:warm    the variables a start gets (from stale values and LARP_FG_BACKEND=streamline)
        void RunSwitchOps()
        {
            var sb = new StringBuilder();
            foreach (string op in opts.SwitchOps)
            {
                string r;
                int c = op.IndexOf(':');
                string verb = c < 0 ? op : op.Substring(0, c), arg = c < 0 ? "" : op.Substring(c + 1);
                try
                {
                    switch (verb)
                    {
                        case "set":
                            {
                                int eq = arg.IndexOf('=');
                                SaveSwitch(arg.Substring(0, eq).Trim(), arg.Substring(eq + 1).Trim());
                                r = "ok";
                                break;
                            }
                        case "get":
                            r = string.Join(" ", SwitchPrefs().OrderBy(kv => kv.Key, StringComparer.Ordinal).Select(kv => kv.Key + "=" + kv.Value));
                            break;
                        case "env":
                            {
                                var p = new StartPlan { BinDir = Bin, Here = root, Exe = LarpExePath, Env = new SortedDictionary<string, string>(StringComparer.OrdinalIgnoreCase) };
                                p.Env["LARP_FG_BACKEND"] = "streamline";
                                foreach (string k in LarpSwitches.Managed) p.Env[k] = "stale";
                                Item up, res;
                                string warn = LarpSwitches.Apply(p, SwitchPrefs(), arg == "warm", GpuLines(), byKey.TryGetValue("upscaler", out up) ? up.Current : null, byKey.TryGetValue("@resolution", out res) ? res.Current : null);
                                r = string.Join(" ", p.Env.Select(kv => kv.Key + "=" + kv.Value)) + " | " + string.Join(" / ", p.Said) + " | warning: " + (warn ?? "none");
                                break;
                            }
                        default: r = "unknown op"; break;
                    }
                }
                catch (Exception e) { r = "error: " + e.Message; }
                sb.Append(op).Append(" -> ").Append(r).Append("\r\n");
            }
            try { File.WriteAllText(opts.SwitchResult, sb.ToString(), new UTF8Encoding(false)); } catch { }
        }
    }
}
