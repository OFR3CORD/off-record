// Off Record launcher: Mods, one place for them before they are common.
// A mod is a folder mods\<id>\ with a mod.json:
//   { "id": "sunset-grade", "name": "Sunset grade", "version": "1.0", "author": "someone",
//     "description": "...", "kind": "shader-pack" | "bindings" | "settings" | "game-files" | "plugin",
//     "larp_min": "2026.12.07-0351", "files": ["0873f80dd84a3c5c.compute.dxil", ...],
//     "values": { "upscaler_mode": "quality" },             (settings only)
//     "dll": "input.dll", "input": "owns" }               (plug-ins only; input optional)
// What each kind does today:
// - shader-pack: its files go into a launcher-owned mods-active\shader-replace (bin\shader-replace first, then the
//   enabled packs in load order, a later one winning a file two give), which the start (Start.cs) hands to larp
//   (MODS_SHADER_REPLACE -> LARP_SHADER_REPLACE). bin\ is never changed.
// - bindings: a bindings.ini profile for the keyboard-and-mouse add-on, used instead of the package's own
//   (MODS_MNK_BINDINGS -> LARP_MNK_BINDINGS); the package's bindings.ini is not touched.
// - settings: values for options.ini / the layer's settings.ini, listed before they are applied and saved.
// - game-files: needs a file overlay in larp; listed as "needs larp support", cannot be turned on.
// - plugin: a DLL larp maps into the game like the game's own DLLs (MODS_PLUGINS -> LARP_TITLE_PLUGINS), from the
//   mod's folder; the game folder is not touched. "input": "owns": it owns keyboard and mouse, so while it
//   is on it takes priority over larp's own and the kbm add-on (MODS_INPUT_MOD -> LARP_CONTROLS=native, no
//   LARP_MNK_BINDINGS, Xbox prompts, no AHK, Start.cs); options.ini is not changed, so off brings back exactly what
//   the player had. Two plug-ins that own the input: the later in the order wins (both show "conflict").
// The order and on/off live in mods\order.txt. Install = a .zip, checked before anything is unpacked (no "..",
// no absolute paths, at most 4,000 files and 512 MB), unpacked into mods\.staging\, read, then moved in.
// Remove = moved to backups\removed-mods\ (nothing is deleted). Mods never leave this PC.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Web.Script.Serialization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Shapes;

namespace LarpLauncher
{
    sealed class Mod
    {
        public string Id, Name, Version, Author, Description, Kind, LarpMin, Dir, Error;
        public string Dll, Input;   // plug-ins: the DLL in its folder; "owns" when it owns keyboard and mouse
        public readonly List<string> Files = new List<string>();
        public readonly List<KeyValuePair<string, string>> Values = new List<KeyValuePair<string, string>>();
        public bool Enabled;
        // worked out by MainWindow.ModStatuses
        public string Status = "works", Note;
        public bool Usable { get { return Status == "works" || Status == "conflict"; } }
        public bool AtPlay { get { return Kind == "shader-pack" || Kind == "bindings" || Kind == "plugin"; } }
        /// A plug-in that owns keyboard and mouse: larp's own stand aside while it is on.
        public bool OwnsInput { get { return Kind == "plugin" && string.Equals(Input, "owns", StringComparison.OrdinalIgnoreCase); } }
        public string KindName
        {
            get
            {
                switch (Kind)
                {
                    case "shader-pack": return "Shader pack";
                    case "bindings": return "Key profile";
                    case "settings": return "Settings preset";
                    case "game-files": return "Game files";
                    case "plugin": return "Plug-in";
                    default: return Kind ?? "?";
                }
            }
        }
    }

    sealed partial class MainWindow
    {
        string ModsDir { get { return System.IO.Path.Combine(root, "mods"); } }
        string ModsOrderPath { get { return System.IO.Path.Combine(ModsDir, "order.txt"); } }
        string ModsActiveDir { get { return System.IO.Path.Combine(root, "mods-active"); } }
        string RemovedModsDir { get { return System.IO.Path.Combine(root, "backups", "removed-mods"); } }

        const long ModSizeCap = 512L << 20;
        const int ModFileCap = 4000;
        static readonly Regex ModId = new Regex(@"^[a-z0-9][a-z0-9._-]{0,47}$", RegexOptions.Compiled);

        List<Mod> mods = new List<Mod>();
        int lastPlayMods;

        // =====================================================================================
        //  Reading
        // =====================================================================================

        static string NormKind(string k)
        {
            k = (k ?? "").Trim().ToLowerInvariant().Replace('_', '-').Replace(' ', '-');
            if (k == "shader-pack" || k == "shaders" || k == "shader") return "shader-pack";
            if (k == "bindings" || k == "key-profile" || k == "keys") return "bindings";
            if (k == "settings" || k == "settings-preset" || k == "preset") return "settings";
            if (k == "game-files" || k == "files" || k == "game") return "game-files";
            if (k == "plugin" || k == "plug-in" || k == "dll") return "plugin";
            return k.Length == 0 ? "?" : k;
        }

        /// A path inside a mod: relative, forward or back slashes, no "..", no drive, no control characters.
        internal static bool SafeRel(string p)
        {
            if (string.IsNullOrEmpty(p) || p.Length > 240) return false;
            if (p.IndexOf(':') >= 0 || p.StartsWith("/") || p.StartsWith("\\")) return false;
            if (p.Any(c => c < 32 || "<>\"|?*".IndexOf(c) >= 0)) return false;
            foreach (string seg in p.Split('/', '\\'))
                if (seg.Length == 0 || seg == "." || seg == ".." || seg.EndsWith(".") || seg.EndsWith(" ")) return false;
            return true;
        }

        static string Str(Dictionary<string, object> o, string k)
        {
            object v;
            return o.TryGetValue(k, out v) && v != null ? Convert.ToString(v, CultureInfo.InvariantCulture) : null;
        }

        /// mod.json of a folder; Error says why it cannot be used.
        static Mod ReadMod(string dir)
        {
            var m = new Mod { Dir = dir, Id = System.IO.Path.GetFileName(dir) };
            try
            {
                string json = File.ReadAllText(System.IO.Path.Combine(dir, "mod.json"), Encoding.UTF8);
                var o = new JavaScriptSerializer { MaxJsonLength = 1 << 20 }.DeserializeObject(json) as Dictionary<string, object>;
                if (o == null) throw new InvalidDataException("mod.json is not a JSON object");
                m.Id = Str(o, "id") ?? m.Id;
                m.Name = Str(o, "name") ?? m.Id;
                m.Version = Str(o, "version") ?? "?";
                m.Author = Str(o, "author") ?? "unknown";
                m.Description = Str(o, "description") ?? "";
                m.Kind = NormKind(Str(o, "kind"));
                m.LarpMin = Str(o, "larp_min");
                m.Dll = Str(o, "dll");
                m.Input = Str(o, "input");
                object files;
                if (o.TryGetValue("files", out files) && files is object[])
                    foreach (object f in (object[])files) m.Files.Add(Convert.ToString(f, CultureInfo.InvariantCulture).Replace('\\', '/'));
                object values;
                if (o.TryGetValue("values", out values) && values is Dictionary<string, object>)
                    foreach (var kv in (Dictionary<string, object>)values) m.Values.Add(new KeyValuePair<string, string>(kv.Key, Convert.ToString(kv.Value, CultureInfo.InvariantCulture)));
                if (!ModId.IsMatch(m.Id)) throw new InvalidDataException("its id \"" + m.Id + "\" is not lower-case letters, digits, '.', '_' or '-'");
                if (!string.Equals(m.Id, System.IO.Path.GetFileName(dir), StringComparison.Ordinal)) throw new InvalidDataException("its id is " + m.Id + " but its folder is " + System.IO.Path.GetFileName(dir));
                foreach (string f in m.Files) if (!SafeRel(f)) throw new InvalidDataException("it names a file outside its folder: " + f);
                if (m.Kind == "shader-pack" && m.Files.Count == 0)
                {
                    // No list: every file of the folder but mod.json and read-me files.
                    foreach (string f in Directory.GetFiles(dir, "*", SearchOption.AllDirectories))
                    {
                        string rel = f.Substring(dir.Length).TrimStart('\\').Replace('\\', '/');
                        if (rel.Equals("mod.json", StringComparison.OrdinalIgnoreCase) || Regex.IsMatch(System.IO.Path.GetFileName(rel), @"^(readme|license|licence)", RegexOptions.IgnoreCase)) continue;
                        m.Files.Add(rel);
                    }
                }
                if (m.Kind == "bindings" && m.Files.Count == 0) m.Files.Add("bindings.ini");
                if (m.Kind == "plugin")
                {
                    if (m.Dll == null) throw new InvalidDataException("a plug-in that names no dll");
                    m.Dll = m.Dll.Replace('\\', '/');
                    if (!SafeRel(m.Dll) || !m.Dll.EndsWith(".dll", StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("its dll \"" + m.Dll + "\" is not a .dll inside its folder");
                    if (!m.Files.Contains(m.Dll, StringComparer.OrdinalIgnoreCase)) m.Files.Add(m.Dll);
                }
                foreach (string f in m.Files)
                    if ((m.Kind == "shader-pack" || m.Kind == "bindings" || m.Kind == "plugin") && !File.Exists(System.IO.Path.Combine(dir, f.Replace('/', '\\')))) throw new InvalidDataException("it lists " + f + ", which is not in its folder");
                if (m.Kind == "settings" && m.Values.Count == 0) throw new InvalidDataException("a settings preset with no values");
            }
            catch (Exception e)
            {
                m.Error = e is InvalidDataException ? e.Message : "mod.json could not be read (" + e.Message + ")";
                if (m.Name == null) m.Name = m.Id;
                if (m.Kind == null) m.Kind = "?";
            }
            return m;
        }

        void LoadMods()
        {
            var list = new List<Mod>();
            var order = new List<KeyValuePair<string, bool>>();
            try
            {
                if (File.Exists(ModsOrderPath))
                    foreach (string line in File.ReadAllLines(ModsOrderPath))
                    {
                        var m = Regex.Match(line, @"^\s*([^\s#]+)\s+(on|off)\s*$");
                        if (m.Success) order.Add(new KeyValuePair<string, bool>(m.Groups[1].Value, m.Groups[2].Value == "on"));
                    }
                if (Directory.Exists(ModsDir))
                {
                    var found = Directory.GetDirectories(ModsDir)
                        .Where(d => !System.IO.Path.GetFileName(d).StartsWith(".") && !System.IO.Path.GetFileName(d).StartsWith("_") && File.Exists(System.IO.Path.Combine(d, "mod.json")))
                        .ToDictionary(d => System.IO.Path.GetFileName(d), StringComparer.Ordinal);
                    foreach (var kv in order)
                    {
                        string d;
                        if (!found.TryGetValue(kv.Key, out d)) continue;
                        var m = ReadMod(d);
                        m.Enabled = kv.Value;
                        list.Add(m);
                        found.Remove(kv.Key);
                    }
                    foreach (var d in found.Values.OrderBy(x => x, StringComparer.OrdinalIgnoreCase)) list.Add(ReadMod(d)); // new ones, off, at the end
                }
            }
            catch { }
            mods = list;
            ModStatuses();
        }

        void SaveModOrder()
        {
            Directory.CreateDirectory(ModsDir);
            var sb = new StringBuilder("# The mods: the load order (first line first; where two give the same file, the later one wins) and on/off.\r\n");
            foreach (var m in mods) sb.Append(System.IO.Path.GetFileName(m.Dir)).Append(m.Enabled ? " on" : " off").Append("\r\n");
            File.WriteAllText(ModsOrderPath, sb.ToString(), new UTF8Encoding(false));
        }

        /// "2026.12.07-0351" -> "202612070351"; null when it is no release name.
        static string ReleaseKey(string v)
        {
            if (v == null) return null;
            var m = Regex.Match(v, @"(\d{4})\.(\d{2})\.(\d{2})(?:-(\d{4}))?");
            return m.Success ? m.Groups[1].Value + m.Groups[2].Value + m.Groups[3].Value + (m.Groups[4].Success ? m.Groups[4].Value : "0000") : null;
        }


        /// Each mod's pill: broken, later (game files), needs newer larp, conflict, works.
        void ModStatuses()
        {
            string have = ReleaseKey(AppVersion);
            foreach (var m in mods)
            {
                m.Note = null;
                if (m.Error != null) { m.Status = "broken"; m.Note = "Cannot be used: " + m.Error + "."; continue; }
                if (m.Kind == "game-files") { m.Status = "later"; m.Note = "Needs support in the layer: it cannot lay files over the game's yet. Kept here for when it can."; continue; }
                if (m.Kind != "shader-pack" && m.Kind != "bindings" && m.Kind != "settings" && m.Kind != "plugin") { m.Status = "later"; m.Note = "A kind Off Record does not know (" + m.Kind + ")."; continue; }
                string need = ReleaseKey(m.LarpMin);
                if (need != null && have != null && string.CompareOrdinal(have, need) < 0) { m.Status = "newer"; m.Note = "Needs version " + m.LarpMin + " or newer; this is " + AppVersion + " (newer ones: GitHub releases, on Home)."; continue; }
                m.Status = "works";
                if (m.OwnsInput) m.Note = "Takes over keyboard and mouse from the layer's own: while it is on, the layer's keyboard and mouse, the kbm add-on (vehicle keys) and key profiles are off. Turning it off brings them back as they were.";
            }
            // Conflicts: two enabled mods giving the same file; the later in the order wins.
            var owners = new Dictionary<string, List<Mod>>(StringComparer.OrdinalIgnoreCase);
            foreach (var m in mods.Where(x => x.Enabled && x.Usable && x.AtPlay))
                foreach (string f in ConflictKeys(m))
                {
                    List<Mod> l;
                    if (!owners.TryGetValue(f, out l)) owners[f] = l = new List<Mod>();
                    l.Add(m);
                }
            foreach (var m in mods.Where(x => x.Enabled && x.Usable && x.AtPlay))
            {
                var notes = new List<string>();
                foreach (var other in mods.Where(x => x != m && x.Enabled && x.Usable && x.AtPlay))
                {
                    int shared = owners.Count(kv => kv.Value.Contains(m) && kv.Value.Contains(other));
                    if (shared == 0) continue;
                    bool wins = mods.IndexOf(m) > mods.IndexOf(other);
                    string what = m.Kind == "bindings" ? "Both are key profiles" : m.OwnsInput && other.OwnsInput ? "Both own keyboard and mouse" : m.Kind == "plugin" ? "Both are plug-ins called " + System.IO.Path.GetFileName(m.Dll) : "Shares " + shared + (shared == 1 ? " file" : " files");
                    notes.Add(what + " with " + other.Name + ": " + (wins ? "this one is later in the order and wins." : other.Name + " is later in the order and wins."));
                }
                if (notes.Count > 0) { m.Status = "conflict"; m.Note = string.Join(" ", notes); }
            }
            if (modsBadge != null) modsBadge.Visibility = mods.Any(x => x.Status == "conflict") ? Visibility.Visible : Visibility.Collapsed;
        }

        /// What two enabled mods must not both give: a file (shader packs), the key profile, a plug-in's DLL name (larp
        /// maps one DLL of a name), keyboard and mouse (plug-ins that own the input).
        static IEnumerable<string> ConflictKeys(Mod m)
        {
            if (m.Kind == "bindings") return new[] { "<bindings>" };
            if (m.Kind == "plugin")
            {
                var keys = new List<string> { "<dll>" + System.IO.Path.GetFileName(m.Dll).ToLowerInvariant() };
                if (m.OwnsInput) keys.Add("<input>");
                return keys;
            }
            return m.Files.ToArray();
        }

        int EnabledModCount() { return mods.Count(m => m.Enabled && m.Usable && m.AtPlay); }

        /// The plug-in that owns keyboard and mouse at the next Play (the later in the order when two are on), or null.
        Mod InputOwner() { return mods.LastOrDefault(m => m.Enabled && m.Usable && m.OwnsInput); }

        string ModsSummaryLine()
        {
            if (mods.Count == 0) return "No mods installed. Shader packs, key profiles and setting presets go on the Mods page.";
            var on = mods.Where(m => m.Enabled && m.Usable && m.AtPlay).ToList();
            int conflicts = on.Count(m => m.Status == "conflict");
            return on.Count + " of " + mods.Count + (mods.Count == 1 ? " mod on" : " mods on") + (on.Count > 0 ? ": " + string.Join(", ", on.Select(m => m.Name)) : "") + "." + (conflicts > 0 ? " " + conflicts + " in conflict (the later one wins)." : "");
        }

        /// Zip logs' line: the mods on now, and what the last Play had.
        string ModsFact()
        {
            var on = mods.Where(m => m.Enabled && m.Usable && m.AtPlay).Select(m => m.Id + " " + m.Version + " (" + m.KindName.ToLowerInvariant() + ")").ToList();
            string last = null;
            try { string p = System.IO.Path.Combine(root, "logs", "mods-at-play.txt"); if (File.Exists(p)) last = File.ReadAllLines(p).FirstOrDefault(); } catch { }
            return (on.Count > 0 ? string.Join(", ", on) : "none on") + (last != null ? "; last Play: " + last : "");
        }

        // =====================================================================================
        //  At Play and the pre-compile
        // =====================================================================================

        /// Puts the enabled mods in place for a start (Play, or the pre-compile with warm) and tells the start (Start.cs):
        /// MODS_SHADER_REPLACE (mods-active\shader-replace), MODS_MNK_BINDINGS (a key profile), MODS_PLUGINS (the
        /// plug-in DLLs, ';'-joined, in load order; not for the pre-compile, which runs no game code) and MODS_INPUT_MOD
        /// (the plug-in that owns keyboard and mouse; for the pre-compile too, so its switches match the run's), or MODS_NONE
        /// (Play without mods: the layer loads none of the .asi and .dll files in its mods folders either; not for the pre-compile).
        /// Returns the line for launcher.log.
        string ApplyModsForLaunch(ProcessStartInfo psi, bool noMods, bool warm)
        {
            psi.EnvironmentVariables.Remove("MODS_SHADER_REPLACE");
            psi.EnvironmentVariables.Remove("MODS_MNK_BINDINGS");
            psi.EnvironmentVariables.Remove("MODS_PLUGINS");
            psi.EnvironmentVariables.Remove("MODS_INPUT_MOD");
            psi.EnvironmentVariables.Remove("MODS_NONE");
            if (noMods && !warm) psi.EnvironmentVariables["MODS_NONE"] = "1";
            LoadMods();
            var on = mods.Where(m => m.Enabled && m.Usable && m.AtPlay).ToList();
            string line;
            if (noMods) line = on.Count > 0 ? "played without mods (" + on.Count + " on)" : "played without mods";
            else if (on.Count == 0) line = "no mods";
            else
            {
                var packs = on.Where(m => m.Kind == "shader-pack").ToList();
                if (packs.Count > 0)
                {
                    string dir = BuildShaderDir(packs);
                    psi.EnvironmentVariables["MODS_SHADER_REPLACE"] = dir;
                }
                var keys = on.LastOrDefault(m => m.Kind == "bindings");
                if (keys != null) psi.EnvironmentVariables["MODS_MNK_BINDINGS"] = System.IO.Path.Combine(keys.Dir, keys.Files[0].Replace('/', '\\'));
                var owner = on.LastOrDefault(m => m.OwnsInput);
                // Of two that own keyboard and mouse only the later is loaded; other plug-ins all are, in load order.
                var plugins = on.Where(m => m.Kind == "plugin" && (!m.OwnsInput || m == owner)).ToList();
                if (plugins.Count > 0 && !warm) psi.EnvironmentVariables["MODS_PLUGINS"] = string.Join(";", plugins.Select(m => System.IO.Path.Combine(m.Dir, m.Dll.Replace('/', '\\'))));
                if (owner != null) psi.EnvironmentVariables["MODS_INPUT_MOD"] = owner.Id;
                line = string.Join(", ", on.Select(m => m.Id + " " + m.Version + (keys != null && m.Kind == "bindings" && m != keys ? " (not used: a later key profile wins)"
                    : owner != null && m.Kind == "bindings" ? " (not used: " + owner.Id + " owns keyboard and mouse)"
                    : owner != null && m.OwnsInput && m != owner ? " (not used: " + owner.Id + " is later and owns keyboard and mouse)"
                    : owner == m ? " (owns keyboard and mouse: the layer's own and the kbm add-on are off)" : "")));
            }
            if (!warm)
            {
                lastPlayMods = noMods ? 0 : on.Count;
                try
                {
                    Directory.CreateDirectory(System.IO.Path.Combine(root, "logs"));
                    File.WriteAllText(System.IO.Path.Combine(root, "logs", "mods-at-play.txt"), line + "\r\n", new UTF8Encoding(false));
                }
                catch { }
            }
            return "mods: " + line;
        }

        /// mods-active\shader-replace, the launcher's own: emptied, then bin\shader-replace, then each pack in order (a later
        /// one overwrites). from.txt says which mod gave which file.
        string BuildShaderDir(List<Mod> packs)
        {
            string active = ModsActiveDir;
            string dir = System.IO.Path.Combine(active, "shader-replace");
            if (!System.IO.Path.GetFullPath(dir).StartsWith(System.IO.Path.GetFullPath(root), StringComparison.OrdinalIgnoreCase)) throw new InvalidOperationException("mods-active is outside the launcher's folder");
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
            Directory.CreateDirectory(dir);
            var from = new StringBuilder("# mods-active\\shader-replace, made by Off Record at " + DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + ": shader-replace, then the shader packs in load order.\r\n");
            string baseDir = System.IO.Path.Combine(Bin, "shader-replace");
            int baseCount = 0;
            if (Directory.Exists(baseDir))
                foreach (string f in Directory.GetFiles(baseDir, "*", SearchOption.AllDirectories))
                {
                    string rel = f.Substring(baseDir.Length).TrimStart('\\');
                    string to = System.IO.Path.Combine(dir, rel);
                    Directory.CreateDirectory(System.IO.Path.GetDirectoryName(to));
                    File.Copy(f, to, true);
                    baseCount++;
                }
            from.Append("base ").Append(baseCount).Append(" files\r\n");
            foreach (var m in packs)
                foreach (string rel in m.Files)
                {
                    string to = System.IO.Path.Combine(dir, rel.Replace('/', '\\'));
                    Directory.CreateDirectory(System.IO.Path.GetDirectoryName(to));
                    File.Copy(System.IO.Path.Combine(m.Dir, rel.Replace('/', '\\')), to, true);
                    from.Append(rel).Append(" <- ").Append(m.Id).Append(' ').Append(m.Version).Append("\r\n");
                }
            File.WriteAllText(System.IO.Path.Combine(active, "from.txt"), from.ToString(), new UTF8Encoding(false));
            return dir;
        }

        // =====================================================================================
        //  Install, order, on/off, remove
        // =====================================================================================

        bool ModsLocked()
        {
            if (!IsGameRunning() && !launching && warmProc == null) return false;
            SetStatus("Close the game first: mods change only while it and the pre-compile are not running.", "warn");
            return true;
        }

        /// Checks every name and the sizes before anything is unpacked, unpacks into mods\.staging\, reads mod.json,
        /// then moves the folder in (off, at the end of the order). An existing mod with that id is moved to
        /// updates\removed-mods\ first, after asking. Returns what happened, for the status line.
        string InstallModZip(string zipPath, bool ask)
        {
            if (!File.Exists(zipPath)) return "refused: no such file " + zipPath;
            string staging = null;
            try
            {
                using (var fs = File.OpenRead(zipPath))
                using (var zip = new ZipArchive(fs, ZipArchiveMode.Read))
                {
                    var entries = zip.Entries.Where(e => !(e.FullName.EndsWith("/") || e.FullName.EndsWith("\\")) || e.Length > 0).ToList();
                    if (entries.Count == 0) return "refused: the zip is empty";
                    if (entries.Count > ModFileCap) return "refused: more than " + ModFileCap + " files";
                    long total = 0;
                    foreach (var e in entries)
                    {
                        string n = e.FullName.Replace('\\', '/');
                        if (!SafeRel(n)) return "refused: the zip holds a file with an unsafe name (" + e.FullName + "): nothing was unpacked";
                        total += e.Length;
                    }
                    if (total > ModSizeCap) return "refused: it unpacks to " + Size(total) + ", more than " + Size(ModSizeCap);
                    // mod.json at the top, or in the zip's one top folder
                    string prefix;
                    if (entries.Any(e => e.FullName.Replace('\\', '/').Equals("mod.json", StringComparison.OrdinalIgnoreCase))) prefix = "";
                    else
                    {
                        var tops = entries.Select(e => e.FullName.Replace('\\', '/').Split('/')[0]).Distinct(StringComparer.Ordinal).ToList();
                        if (tops.Count != 1 || !entries.Any(e => e.FullName.Replace('\\', '/').Equals(tops[0] + "/mod.json", StringComparison.OrdinalIgnoreCase))) return "refused: no mod.json at the top of the zip";
                        prefix = tops[0] + "/";
                    }
                    staging = System.IO.Path.Combine(ModsDir, ".staging", Guid.NewGuid().ToString("N"));
                    Directory.CreateDirectory(staging);
                    long written = 0;
                    foreach (var e in entries)
                    {
                        string n = e.FullName.Replace('\\', '/');
                        if (!n.StartsWith(prefix, StringComparison.Ordinal)) continue;
                        string rel = n.Substring(prefix.Length);
                        if (rel.Length == 0) continue;
                        string to = System.IO.Path.GetFullPath(System.IO.Path.Combine(staging, rel.Replace('/', '\\')));
                        if (!to.StartsWith(staging + "\\", StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("unsafe name " + e.FullName);
                        Directory.CreateDirectory(System.IO.Path.GetDirectoryName(to));
                        using (var src = e.Open())
                        using (var dst = File.Create(to))
                        {
                            var buf = new byte[81920];
                            int r;
                            while ((r = src.Read(buf, 0, buf.Length)) > 0)
                            {
                                written += r;
                                if (written > ModSizeCap) throw new InvalidDataException("it unpacks to more than " + Size(ModSizeCap));
                                dst.Write(buf, 0, r);
                            }
                        }
                    }
                }
                // read it where it is, under its own id
                var probe = ReadMod(staging);
                string id = probe.Id;
                if (id == null || !ModId.IsMatch(id)) return "refused: " + (probe.Error ?? "mod.json has no valid id");
                string named = System.IO.Path.Combine(ModsDir, ".staging", id);
                if (Directory.Exists(named)) Directory.Delete(named, true);
                Directory.Move(staging, named);
                staging = named;
                var m = ReadMod(staging);
                if (m.Error != null) return "refused: " + m.Error;
                string dest = System.IO.Path.Combine(ModsDir, id);
                string replaced = null;
                if (Directory.Exists(dest))
                {
                    var old = mods.FirstOrDefault(x => System.IO.Path.GetFileName(x.Dir) == id);
                    if (ask && MessageBox.Show(this, (old != null ? old.Name + " " + old.Version : id) + " is installed already.\n\nReplace it with " + m.Name + " " + m.Version + "? The one there now is moved to backups\\removed-mods\\.", AppName, MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes)
                        return "kept the installed " + id;
                    replaced = MoveToRemoved(dest, id);
                }
                Directory.Move(staging, dest);
                staging = null;
                LoadMods();
                var now = mods.FirstOrDefault(x => System.IO.Path.GetFileName(x.Dir) == id);
                if (now != null && replaced == null) { now.Enabled = false; }
                SaveModOrder();
                ModStatuses();
                return "installed " + m.Name + " " + m.Version + " (" + m.KindName.ToLowerInvariant() + ")" + (replaced != null ? ", the old one kept in backups\\removed-mods\\" + System.IO.Path.GetFileName(replaced) : ", off: turn it on to use it");
            }
            catch (InvalidDataException e) { return "refused: " + e.Message; }
            catch (Exception e) { return "failed: " + e.Message; }
            finally
            {
                // only the staging folder made here
                try { if (staging != null && Directory.Exists(staging)) Directory.Delete(staging, true); } catch { }
            }
        }

        string MoveToRemoved(string dir, string id)
        {
            Directory.CreateDirectory(RemovedModsDir);
            string to = System.IO.Path.Combine(RemovedModsDir, id + "-" + DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture));
            int n = 1;
            while (Directory.Exists(to)) to = System.IO.Path.Combine(RemovedModsDir, id + "-" + DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + "-" + n++);
            Directory.Move(dir, to);
            return to;
        }

        string SetModEnabled(string id, bool on)
        {
            var m = mods.FirstOrDefault(x => x.Id == id);
            if (m == null) return "no such mod " + id;
            if (on && !m.Usable) return "cannot turn on " + id + ": " + (m.Note ?? m.Status);
            if (on && !m.AtPlay) return id + " is a settings preset: Apply it instead";
            m.Enabled = on;
            SaveModOrder();
            ModStatuses();
            return (on ? "on " : "off ") + id;
        }

        string MoveMod(string id, int index)
        {
            var m = mods.FirstOrDefault(x => x.Id == id);
            if (m == null) return "no such mod " + id;
            index = Math.Max(0, Math.Min(index, mods.Count - 1));
            mods.Remove(m);
            mods.Insert(index, m);
            SaveModOrder();
            ModStatuses();
            return "moved " + id + " to " + index;
        }

        string RemoveMod(string id, bool ask)
        {
            var m = mods.FirstOrDefault(x => x.Id == id || System.IO.Path.GetFileName(x.Dir) == id);
            if (m == null) return "no such mod " + id;
            if (ask && MessageBox.Show(this, "Remove " + m.Name + " " + m.Version + "?\n\nIts folder is moved to backups\\removed-mods\\ (nothing is deleted): put it back in mods\\ to have it again.", AppName, MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return "kept " + id;
            string to = MoveToRemoved(m.Dir, System.IO.Path.GetFileName(m.Dir));
            mods.Remove(m);
            SaveModOrder();
            ModStatuses();
            return "removed " + id + " to backups\\removed-mods\\" + System.IO.Path.GetFileName(to);
        }

        /// A settings preset: every value it sets, as it is and as it would be, before anything is saved.
        string ApplyModPreset(string id, bool ask)
        {
            var m = mods.FirstOrDefault(x => x.Id == id);
            if (m == null || m.Kind != "settings") return "no settings preset " + id;
            if (!m.Usable) return "cannot apply " + id + ": " + m.Note;
            var changes = new List<KeyValuePair<Item, string>>();
            var skipped = new List<string>();
            foreach (var kv in m.Values)
            {
                Item it;
                if (!byKey.TryGetValue(kv.Key, out it) && !byKey.TryGetValue("@" + kv.Key, out it)) { skipped.Add(kv.Key + " (no such setting here)"); continue; }
                string v = it.Spec.Values.FirstOrDefault(x => string.Equals(x, kv.Value, StringComparison.OrdinalIgnoreCase));
                if (v == null) { skipped.Add(kv.Key + " = " + kv.Value + " (not a value it takes)"); continue; }
                if (!string.Equals(it.Current, v, StringComparison.OrdinalIgnoreCase)) changes.Add(new KeyValuePair<Item, string>(it, v));
            }
            string msg = m.Name + " " + m.Version + " (" + m.Author + ") " + (changes.Count == 0 ? "changes nothing: every value is set already." : "changes:\n\n" + string.Join("\n", changes.Select(c => "  " + c.Key.Spec.Label + ":  " + Pretty(c.Key, c.Key.Current) + "  →  " + Pretty(c.Key, c.Value))))
                + (skipped.Count > 0 ? "\n\nLeft out: " + string.Join("; ", skipped) + "." : "") + (changes.Count > 0 ? "\n\nSave these now?" : "");
            if (changes.Count == 0) { if (ask) MessageBox.Show(this, msg, AppName, MessageBoxButton.OK, MessageBoxImage.Information); return msg.Replace("\n", " "); }
            if (ask && MessageBox.Show(this, msg, "Settings preset: " + m.Name, MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return "not applied";
            foreach (var c in changes) c.Key.Current = c.Value;
            ApplyValues();
            UpdateDirty();
            return (Save() ? "saved " : "not saved ") + changes.Count + (changes.Count == 1 ? " change" : " changes") + " :: " + msg.Replace("\n", " ");
        }

        // =====================================================================================
        //  The page
        // =====================================================================================

        StackPanel modsList;
        TextBlock modsCount;
        Border dropZone;

        StackPanel BuildModsPage()
        {
            var page = new StackPanel();

            // drop zone (a dashed edge), Browse
            var dz = new Grid { Margin = new Thickness(0, 6, 0, 0), MinHeight = 132, AllowDrop = true, Background = Brushes.Transparent };
            var dash = new Rectangle { RadiusX = 14, RadiusY = 14, Stroke = Brush("Dim"), StrokeThickness = 1.4, StrokeDashArray = new DoubleCollection { 5, 4 }, Fill = Brush("Glass") };
            dz.Children.Add(dash);
            var dzBody = new StackPanel { HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(20, 18, 20, 18) };
            var up = Glyph("", Fs("IconLarge"), Brush("Muted"));
            up.HorizontalAlignment = HorizontalAlignment.Center;
            dzBody.Children.Add(up);
            var dzLine = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center, Margin = new Thickness(0, 10, 0, 0) };
            dzLine.Children.Add(new TextBlock { Text = "Drop a mod's .zip here, or", FontSize = Fs("TypeBody"), FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center });
            var browse = new Button { Content = IconLabel("", "Browse…", 7), Margin = new Thickness(10, 0, 0, 0) };
            browse.Click += delegate { BrowseMod(); };
            dzLine.Children.Add(browse);
            dzBody.Children.Add(dzLine);
            dzBody.Children.Add(new TextBlock { Text = "Checked before anything is unpacked: no file may point outside the mod, at most " + ModFileCap.ToString("N0", CultureInfo.InvariantCulture) + " files and " + Size(ModSizeCap) + ", and a mod.json at its top. A new mod comes in turned off.", FontSize = Fs("TypeLabel"), Foreground = Brush("Dim"), TextWrapping = TextWrapping.Wrap, TextAlignment = TextAlignment.Center, MaxWidth = 560, Margin = new Thickness(0, 9, 0, 0) });
            dz.Children.Add(dzBody);
            dz.DragEnter += (s, e) => { e.Effects = ZipsIn(e) != null ? DragDropEffects.Copy : DragDropEffects.None; dash.Stroke = e.Effects == DragDropEffects.Copy ? Brush("Accent") : Brush("Dim"); e.Handled = true; };
            dz.DragOver += (s, e) => { e.Effects = ZipsIn(e) != null ? DragDropEffects.Copy : DragDropEffects.None; e.Handled = true; };
            dz.DragLeave += delegate { dash.Stroke = Brush("Dim"); };
            dz.Drop += (s, e) =>
            {
                dash.Stroke = Brush("Dim");
                var zips = ZipsIn(e);
                if (zips == null) return;
                foreach (string z in zips) InstallAndSay(z);
            };
            dropZone = new Border { Child = dz };
            page.Children.Add(dropZone);

            // tools
            var bar = new Grid { Margin = new Thickness(0, 14, 0, 0) };
            bar.ColumnDefinitions.Add(new ColumnDefinition());
            bar.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            modsCount = Text("", Fs("TypeCaption"), Brush("Muted"));
            modsCount.VerticalAlignment = VerticalAlignment.Center;
            bar.Children.Add(modsCount);
            var tools = new StackPanel { Orientation = Orientation.Horizontal };
            var noMods = new Button { Content = IconLabel("", "Play without mods", 7), Margin = new Thickness(0, 0, 8, 0), ToolTip = Tip("Starts the game as it comes, this time only: no shader packs, no key profile. Your mods stay as they are set.") };
            noMods.Click += delegate { Play(true); };
            lockable.Add(noMods);
            tools.Children.Add(noMods);
            var openMods = new Button { Content = IconLabel("", "Mods folder", 7) };
            openMods.Click += delegate { OpenPath(ModsDir, false); };
            tools.Children.Add(openMods);
            Grid.SetColumn(tools, 1);
            bar.Children.Add(tools);
            page.Children.Add(bar);

            page.Children.Add(GroupTitle("Installed, in load order"));
            var listCard = Card();
            modsList = new StackPanel();
            ((StackPanel)listCard.Child).Children.Add(modsList);
            page.Children.Add(listCard);

            page.Children.Add(GroupTitle("Making a mod"));
            var how = Card();
            var hb = new StackPanel { Margin = new Thickness(20, 16, 20, 16) };
            hb.Children.Add(Text("A mod is a .zip with a mod.json at its top (or in its one top folder) and its files. What each kind does:", Fs("TypeCaption"), Brush("Muted")));
            foreach (var line in new[]
            {
                new[] { "Shader pack", "Files for the layer's shader-replace folder. At Play, the launcher puts bin\\shader-replace and the packs that are on (in load order) in its own mods-active\\shader-replace and points the layer there; bin\\ is never changed." },
                new[] { "Key profile", "A bindings.ini for the keyboard-and-mouse add-on, used instead of the package's own while it is on." },
                new[] { "Settings preset", "Values for the settings on these pages. Apply lists every change before anything is saved." },
                new[] { "Game files", "Files laid over the game's. Needs support in the layer: listed, but cannot be turned on yet." },
                new[] { "Plug-in", "A DLL (\"dll\") the layer loads into the game from the mod's folder, like the game's own DLLs; the game folder is not changed. With \"input\": \"owns\" it takes over keyboard and mouse: the layer's own, the kbm add-on and key profiles are off while it is on." },
            })
            {
                var r = new Grid { Margin = new Thickness(0, 9, 0, 0) };
                r.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(130) });
                r.ColumnDefinitions.Add(new ColumnDefinition());
                r.Children.Add(Text(line[0], 12.5, null, FontWeights.SemiBold));
                var t = Text(line[1], Fs("TypeCaption"), Brush("Muted"));
                Grid.SetColumn(t, 1);
                r.Children.Add(t);
                hb.Children.Add(r);
            }
            var sample = new TextBlock
            {
                Text = "{\n  \"id\": \"sunset-grade\",            lower case, the folder's name\n  \"name\": \"Sunset grade\",  \"version\": \"1.0\",  \"author\": \"you\",\n  \"description\": \"Warmer evenings.\",\n  \"kind\": \"shader-pack\",           shader-pack | bindings | settings | game-files | plugin\n  \"larp_min\": \"2026.12.07-0351\",    the oldest the layer release it works with (optional)\n  \"files\": [\"0873f80dd84a3c5c.compute.dxil\"],\n  \"values\": { \"upscaler_mode\": \"quality\" }     settings presets only\n  \"dll\": \"input.dll\",  \"input\": \"owns\"     plug-ins only\n}",
                FontFamily = Family("FontMono"), FontSize = Fs("TypeLabel"), Foreground = Brush("Muted"), Margin = new Thickness(0, 14, 0, 0),
            };
            var sb = new Border { Background = Brush("Field"), BorderBrush = Brush("FieldLine"), BorderThickness = new Thickness(1), CornerRadius = Rad("RadiusControl"), Padding = new Thickness(14, 2, 14, 14), Margin = new Thickness(0, 12, 0, 0), Child = sample };
            hb.Children.Add(sb);
            hb.Children.Add(Text("Mods stay on this PC: the launcher never sends them anywhere. Zip logs names the ones you had on.", Fs("TypeCaption"), Brush("Dim")));
            ((TextBlock)hb.Children[hb.Children.Count - 1]).Margin = new Thickness(0, 12, 0, 0);
            ((StackPanel)how.Child).Children.Add(hb);
            page.Children.Add(how);
            return page;
        }

        static string[] ZipsIn(DragEventArgs e)
        {
            if (!e.Data.GetDataPresent(DataFormats.FileDrop)) return null;
            var files = e.Data.GetData(DataFormats.FileDrop) as string[];
            if (files == null) return null;
            var zips = files.Where(f => f.EndsWith(".zip", StringComparison.OrdinalIgnoreCase)).ToArray();
            return zips.Length > 0 ? zips : null;
        }

        void BrowseMod()
        {
            var dlg = new Microsoft.Win32.OpenFileDialog { Title = "Install a mod", Filter = "Mod (*.zip)|*.zip", Multiselect = true };
            if (dlg.ShowDialog(this) != true) return;
            foreach (string f in dlg.FileNames) InstallAndSay(f);
        }

        void InstallAndSay(string zip)
        {
            if (ModsLocked()) return;
            string r = InstallModZip(zip, true);
            SetStatus(System.IO.Path.GetFileName(zip) + ": " + r + ".", r.StartsWith("installed") ? "ok" : r.StartsWith("kept") ? "info" : "bad");
            FillMods();
        }

        void FillMods()
        {
            if (modsList == null) return;
            LoadMods();
            modsList.Children.Clear();
            int on = EnabledModCount();
            modsCount.Text = mods.Count == 0 ? "" : mods.Count + (mods.Count == 1 ? " mod" : " mods") + ", " + on + " on at Play. Drag a mod by its handle (or use the arrows) to change the order: where two give the same file, the later one wins.";
            if (mods.Count == 0)
            {
                modsList.Children.Add(new TextBlock { Text = "No mods yet. Drop a .zip above; the mod lands here, turned off.", Margin = new Thickness(20, 18, 20, 18), Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap });
                return;
            }
            for (int i = 0; i < mods.Count; i++)
            {
                if (i > 0) modsList.Children.Add(new Border { Height = 1, Background = Brush("CardLine"), Margin = new Thickness(20, 0, 20, 0) });
                modsList.Children.Add(ModRow(mods[i], i));
            }
            if (currentPage == "home") FillHome();
        }

        FrameworkElement ModRow(Mod m, int index)
        {
            string id = m.Id;
            var row = new Grid { Margin = new Thickness(10, 12, 16, 12), Background = Brushes.Transparent, AllowDrop = true, Tag = id };
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(26) });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            row.ColumnDefinitions.Add(new ColumnDefinition());
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var grip = Glyph("", Fs("IconBody"), Brush("Dim"));
            grip.Cursor = Cursors.SizeNS;
            grip.Background = Brushes.Transparent;
            grip.HorizontalAlignment = HorizontalAlignment.Center;
            grip.ToolTip = "Drag to change the load order";
            grip.MouseLeftButtonDown += (s, e) =>
            {
                if (ModsLocked()) return;
                DragDrop.DoDragDrop(row, new DataObject("OffRecord.Mod", id), DragDropEffects.Move);
            };
            row.Children.Add(grip);
            row.DragOver += (s, e) => { e.Effects = e.Data.GetDataPresent("OffRecord.Mod") ? DragDropEffects.Move : DragDropEffects.None; e.Handled = true; };
            row.Drop += (s, e) =>
            {
                if (!e.Data.GetDataPresent("OffRecord.Mod")) return;
                string moving = (string)e.Data.GetData("OffRecord.Mod");
                if (moving == id) return;
                SetStatus(MoveMod(moving, mods.FindIndex(x => x.Id == id)) + ".", "ok");
                FillMods();
            };

            var tile = new Border { Width = 40, Height = 40, CornerRadius = Rad("RadiusCard"), Background = Brush("Brand"), Opacity = m.Usable ? 1 : 0.45, Margin = new Thickness(4, 0, 14, 0), VerticalAlignment = VerticalAlignment.Top };
            string glyph = m.Kind == "shader-pack" ? "" : m.Kind == "bindings" ? "" : m.Kind == "settings" ? "" : "";
            tile.Child = new TextBlock { Text = glyph, FontFamily = Family("FontIcons"), FontSize = Fs("TypeTitle"), Foreground = Brushes.White, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
            Grid.SetColumn(tile, 1);
            row.Children.Add(tile);

            var text = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 18, 0) };
            var head = new StackPanel { Orientation = Orientation.Horizontal };
            head.Children.Add(new TextBlock { Text = (index + 1) + ".  " + m.Name, FontSize = Fs("TypeBody"), FontWeight = FontWeights.SemiBold });
            string pillText = m.Status == "works" ? "works" : m.Status == "conflict" ? "conflict" : m.Status == "newer" ? "needs a newer version" : m.Status == "later" ? "later" : "broken";
            var pill = Pill(pillText, m.Status == "works" ? "ok" : m.Status == "conflict" || m.Status == "newer" ? "warn" : m.Status == "later" ? "info" : "bad");
            pill.Margin = new Thickness(10, 0, 0, 0);
            head.Children.Add(pill);
            text.Children.Add(head);
            text.Children.Add(new TextBlock { Text = m.KindName + "  ·  v" + m.Version + "  ·  by " + m.Author + (m.LarpMin != null ? "  ·  for " + m.LarpMin + "+" : ""), FontSize = Fs("TypeCaption"), Foreground = Brush("Muted"), Margin = new Thickness(0, 3, 0, 0) });
            if (!string.IsNullOrEmpty(m.Description)) text.Children.Add(new TextBlock { Text = m.Description, FontSize = Fs("TypeCaption"), Foreground = Brush("Dim"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 3, 0, 0), LineHeight = 17 });
            if (m.Note != null) text.Children.Add(new TextBlock { Text = m.Note, FontSize = Fs("TypeCaption"), Foreground = m.Status == "broken" ? Brush("Bad") : m.Status == "later" || m.Status == "works" ? Brush("Muted") : Brush("Warn"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 4, 0, 0), LineHeight = 17 });
            Grid.SetColumn(text, 2);
            row.Children.Add(text);

            var ctl = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            var upB = new Button { Style = StyleOf("Link"), Content = Glyph("", Fs("IconSmall")), IsEnabled = index > 0, ToolTip = "Earlier in the order" };
            upB.Click += delegate { if (ModsLocked()) return; MoveMod(id, index - 1); FillMods(); };
            var downB = new Button { Style = StyleOf("Link"), Content = Glyph("", Fs("IconSmall")), IsEnabled = index < mods.Count - 1, ToolTip = "Later in the order (wins a shared file)" };
            downB.Click += delegate { if (ModsLocked()) return; MoveMod(id, index + 1); FillMods(); };
            ctl.Children.Add(upB);
            ctl.Children.Add(downB);
            if (m.Kind == "settings")
            {
                var apply = new Button { Content = IconLabel("", "Apply…", 7), Margin = new Thickness(10, 0, 0, 0), IsEnabled = m.Usable, ToolTip = Tip("Lists every value it sets, as it is now and as it would be, before anything is saved.") };
                apply.Click += delegate { if (ModsLocked()) return; string r = ApplyModPreset(id, true); if (r.StartsWith("saved")) SetStatus(m.Name + ": " + r.Substring(0, r.IndexOf(" ::")) + ".", "ok"); };
                ctl.Children.Add(apply);
            }
            else
            {
                var sw = new CheckBox { Style = StyleOf("Switch"), IsChecked = m.Enabled, IsEnabled = m.Usable || m.Enabled, Margin = new Thickness(12, 0, 0, 0), ToolTip = m.Usable ? (object)"On: used at the next Play" : m.Note };
                sw.Click += delegate
                {
                    if (ModsLocked()) { sw.IsChecked = m.Enabled; return; }
                    string r = SetModEnabled(id, sw.IsChecked == true);
                    SetStatus(m.Name + (sw.IsChecked == true ? " is on: used at the next Play." : " is off."), r.StartsWith("cannot") ? "bad" : "ok");
                    FillMods();
                };
                ctl.Children.Add(sw);
            }
            var rm = new Button { Style = StyleOf("Link"), Content = Glyph("", Fs("IconSmall")), Margin = new Thickness(8, 0, 0, 0), ToolTip = "Remove: moved to backups\\removed-mods\\, not deleted" };
            rm.Click += delegate { if (ModsLocked()) return; string r = RemoveMod(id, true); SetStatus(r + ".", r.StartsWith("removed") ? "ok" : "info"); FillMods(); };
            ctl.Children.Add(rm);
            Grid.SetColumn(ctl, 3);
            row.Children.Add(ctl);
            return row;
        }

        // =====================================================================================
        //  Tests: --mods-and-exit <file> --mods-op <op> ...
        // =====================================================================================

        void RunModsOps()
        {
            var sb = new StringBuilder();
            foreach (string op in opts.ModsOps)
            {
                string r;
                int c = op.IndexOf(':');
                string verb = c < 0 ? op : op.Substring(0, c), arg = c < 0 ? "" : op.Substring(c + 1);
                try
                {
                    switch (verb)
                    {
                        case "install": r = InstallModZip(arg, false); break;
                        case "enable": r = SetModEnabled(arg, true); break;
                        case "disable": r = SetModEnabled(arg, false); break;
                        case "move": { int k = arg.LastIndexOf(':'); r = MoveMod(arg.Substring(0, k), int.Parse(arg.Substring(k + 1), CultureInfo.InvariantCulture)); break; }
                        case "remove": r = RemoveMod(arg, false); break;
                        case "preset": r = ApplyModPreset(arg, false); break;
                        case "plan":
                            {
                                var psi = new ProcessStartInfo("cmd.exe");
                                // plan:play is a Play's (plug-ins too; it notes logs\mods-at-play.txt), else the pre-compile's
                                string line = ApplyModsForLaunch(psi, arg == "no-mods", arg != "play");
                                r = line + " | MODS_SHADER_REPLACE=" + (psi.EnvironmentVariables["MODS_SHADER_REPLACE"] ?? "") + " | MODS_MNK_BINDINGS=" + (psi.EnvironmentVariables["MODS_MNK_BINDINGS"] ?? "")
                                    + " | MODS_PLUGINS=" + (psi.EnvironmentVariables["MODS_PLUGINS"] ?? "") + " | MODS_INPUT_MOD=" + (psi.EnvironmentVariables["MODS_INPUT_MOD"] ?? "")
                                    + " | MODS_NONE=" + (psi.EnvironmentVariables["MODS_NONE"] ?? "");
                                break;
                            }
                        case "list":
                            LoadMods();
                            r = "list" + (mods.Count == 0 ? " (none)" : "");
                            for (int i = 0; i < mods.Count; i++) r += Environment.NewLine + "  " + i + " " + mods[i].Id + " " + (mods[i].Enabled ? "on" : "off") + " " + mods[i].Status + (mods[i].Note != null ? " :: " + mods[i].Note : "");
                            break;
                        case "fact": r = "fact " + ModsFact(); break;
                        default: r = "unknown op"; break;
                    }
                }
                catch (Exception e) { r = "error: " + e.Message; }
                sb.Append(op).Append(" -> ").Append(r).Append(Environment.NewLine);
            }
            try { File.WriteAllText(opts.ModsResult, sb.ToString(), new UTF8Encoding(false)); } catch { }
        }
    }
}
