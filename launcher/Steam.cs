// Off Record launcher: Steam, to stream and play the game on another device (Steam Deck, Mac, phone, TV)
// with Steam's Remote Play.
// - Add to Steam: the launcher as a non-Steam game in each Steam user's userdata\<id>\config\shortcuts.vdf (binary VDF),
//   asked first, only while Steam is closed (Steam rewrites the file), the file backed up before the first write,
//   no duplicates (an entry is found by its exe and launch options). Remove from Steam undoes it.
// - The entries start the launcher with --play (and --series-s): saves, the console's start (Start.cs), a small "starting"
//   window, exit with the game, so a streamed device goes straight into the game.
// - Library art (grid, hero, logo) in userdata\<id>\config\grid\, drawn at run time: the sunset with the
//   Off Record word as the logo; no picture of the game's.
// - The Streaming presets set the output size only; borderless full screen and the controller stay as they are.
// The VDF reader keeps every byte it read (keys and values as raw bytes), so an unchanged file is written back
// byte for byte.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using Microsoft.Win32;

namespace LarpLauncher
{
    /// One entry of a binary VDF: a map (type 0) with children, or a value kept as the bytes it was read as.
    sealed class VdfNode
    {
        public byte Type;
        public byte[] KeyRaw;
        public byte[] Raw;
        public List<VdfNode> Children;

        public string Key { get { return Encoding.UTF8.GetString(KeyRaw); } set { KeyRaw = Encoding.UTF8.GetBytes(value); } }
        public string Text { get { return Type == 1 ? Encoding.UTF8.GetString(Raw) : null; } }
        public int Int { get { return Type == 2 ? BitConverter.ToInt32(Raw, 0) : 0; } }

        public static VdfNode Map(string key) { return new VdfNode { Type = 0, KeyRaw = Encoding.UTF8.GetBytes(key), Children = new List<VdfNode>() }; }
        public static VdfNode Str(string key, string v) { return new VdfNode { Type = 1, KeyRaw = Encoding.UTF8.GetBytes(key), Raw = Encoding.UTF8.GetBytes(v) }; }
        public static VdfNode I32(string key, int v) { return new VdfNode { Type = 2, KeyRaw = Encoding.UTF8.GetBytes(key), Raw = BitConverter.GetBytes(v) }; }

        public VdfNode Child(string key)
        {
            return Children == null ? null : Children.FirstOrDefault(c => string.Equals(c.Key, key, StringComparison.OrdinalIgnoreCase));
        }
    }

    static class Vdf
    {
        /// The file as a root map; trailing bytes after the root's end are kept as they are.
        public static VdfNode Read(byte[] b, out byte[] tail, out bool rootEnded)
        {
            int pos = 0;
            var root = VdfNode.Map("");
            rootEnded = ReadBody(b, ref pos, root.Children);
            tail = b.Skip(pos).ToArray();
            return root;
        }

        static bool ReadBody(byte[] b, ref int pos, List<VdfNode> into)
        {
            while (pos < b.Length)
            {
                byte t = b[pos++];
                if (t == 8) return true;
                var n = new VdfNode { Type = t, KeyRaw = CString(b, ref pos) };
                switch (t)
                {
                    case 0:
                        n.Children = new List<VdfNode>();
                        if (!ReadBody(b, ref pos, n.Children)) throw new InvalidDataException("a map is not closed");
                        break;
                    case 1: n.Raw = CString(b, ref pos); break;
                    case 2: case 3: case 4: case 6: n.Raw = Take(b, ref pos, 4); break;
                    case 7: case 10: n.Raw = Take(b, ref pos, 8); break;
                    default: throw new InvalidDataException("an entry of an unknown type (" + t + ") at byte " + (pos - 1));
                }
                into.Add(n);
            }
            return false;
        }

        static byte[] CString(byte[] b, ref int pos)
        {
            int start = pos;
            while (pos < b.Length && b[pos] != 0) pos++;
            if (pos >= b.Length) throw new InvalidDataException("a string runs past the end");
            var r = new byte[pos - start];
            Array.Copy(b, start, r, 0, r.Length);
            pos++;
            return r;
        }

        static byte[] Take(byte[] b, ref int pos, int n)
        {
            if (pos + n > b.Length) throw new InvalidDataException("a value runs past the end");
            var r = new byte[n];
            Array.Copy(b, pos, r, 0, n);
            pos += n;
            return r;
        }

        public static byte[] Write(VdfNode root, byte[] tail, bool rootEnded)
        {
            var ms = new MemoryStream();
            WriteBody(ms, root.Children);
            if (rootEnded) ms.WriteByte(8);
            if (tail != null) ms.Write(tail, 0, tail.Length);
            return ms.ToArray();
        }

        static void WriteBody(MemoryStream ms, List<VdfNode> nodes)
        {
            foreach (var n in nodes)
            {
                ms.WriteByte(n.Type);
                ms.Write(n.KeyRaw, 0, n.KeyRaw.Length);
                ms.WriteByte(0);
                if (n.Type == 0) { WriteBody(ms, n.Children); ms.WriteByte(8); }
                else
                {
                    ms.Write(n.Raw, 0, n.Raw.Length);
                    if (n.Type == 1) ms.WriteByte(0);
                }
            }
        }

        static uint[] crcTable;

        public static uint Crc32(byte[] data)
        {
            if (crcTable == null)
            {
                var t = new uint[256];
                for (uint i = 0; i < 256; i++)
                {
                    uint c = i;
                    for (int k = 0; k < 8; k++) c = (c & 1) != 0 ? 0xEDB88320u ^ (c >> 1) : c >> 1;
                    t[i] = c;
                }
                crcTable = t;
            }
            uint crc = 0xFFFFFFFFu;
            foreach (byte x in data) crc = crcTable[(crc ^ x) & 0xFF] ^ (crc >> 8);
            return crc ^ 0xFFFFFFFFu;
        }
    }

    sealed partial class MainWindow
    {
        // =====================================================================================
        //  Where Steam is
        // =====================================================================================

        string SteamDir()
        {
            if (opts.SteamRoot != null) return opts.SteamRoot;
            try
            {
                using (var k = Registry.CurrentUser.OpenSubKey(@"Software\Valve\Steam"))
                {
                    string p = k == null ? null : k.GetValue("SteamPath") as string;
                    if (!string.IsNullOrEmpty(p) && Directory.Exists(p)) return System.IO.Path.GetFullPath(p.Replace('/', '\\'));
                }
            }
            catch { }
            return null;
        }

        /// The Steam users on this PC: userdata\<number>\config\.
        List<string> SteamUsers(string steam)
        {
            var r = new List<string>();
            try
            {
                string ud = System.IO.Path.Combine(steam, "userdata");
                if (Directory.Exists(ud))
                    foreach (string d in Directory.GetDirectories(ud))
                    {
                        string id = System.IO.Path.GetFileName(d);
                        if (Regex.IsMatch(id, @"^[1-9][0-9]{0,10}$") && Directory.Exists(System.IO.Path.Combine(d, "config"))) r.Add(d);
                    }
            }
            catch { }
            return r;
        }

        static string PersonaName(string userDir)
        {
            try
            {
                string p = System.IO.Path.Combine(userDir, "config", "localconfig.vdf");
                if (!File.Exists(p)) return null;
                using (var sr = new StreamReader(p))
                {
                    var buf = new char[64 * 1024];
                    int n = sr.Read(buf, 0, buf.Length);
                    var m = Regex.Match(new string(buf, 0, n), "\"PersonaName\"\\s+\"([^\"]*)\"");
                    return m.Success ? m.Groups[1].Value : null;
                }
            }
            catch { return null; }
        }

        static bool SteamRunning()
        {
            var ps = Process.GetProcessesByName("steam");
            bool any = ps.Length > 0;
            foreach (var p in ps) p.Dispose();
            return any;
        }

        // =====================================================================================
        //  The entries
        // =====================================================================================

        sealed class SteamEntry { public string Name, Options; }

        static readonly SteamEntry[] SteamEntries =
        {
            new SteamEntry { Name = "Off Record", Options = "--play" },
            new SteamEntry { Name = "Off Record (Series S)", Options = "--play --series-s" },
        };

        string ExeQuoted { get { return "\"" + OwnExe + "\""; } }

        /// Steam's id for a non-Steam game: CRC-32 of the quoted exe and the name, top bit set. The grid pictures
        /// are named by it; Remote Play and steam://rungameid use ((ulong)id << 32) | 0x02000000.
        uint SteamAppId(string name) { return Vdf.Crc32(Encoding.UTF8.GetBytes(ExeQuoted + name)) | 0x80000000u; }

        static string Unquote(string s) { return (s ?? "").Trim().Trim('"'); }

        bool IsOurs(VdfNode e, SteamEntry want)
        {
            var exe = e.Child("exe");
            var lo = e.Child("LaunchOptions");
            if (exe == null || exe.Type != 1) return false;
            if (!string.Equals(Unquote(exe.Text), OwnExe, StringComparison.OrdinalIgnoreCase)) return false;
            if (want == null) return true;
            bool s = lo != null && lo.Type == 1 && lo.Text.Contains("--series-s");
            return s == want.Options.Contains("--series-s");
        }

        VdfNode NewEntry(string index, SteamEntry e, bool overlay)
        {
            var m = VdfNode.Map(index);
            string dir = root.TrimEnd('\\');
            m.Children.Add(VdfNode.I32("appid", unchecked((int)SteamAppId(e.Name))));
            m.Children.Add(VdfNode.Str("AppName", e.Name));
            m.Children.Add(VdfNode.Str("Exe", ExeQuoted));
            m.Children.Add(VdfNode.Str("StartDir", "\"" + dir + "\""));
            m.Children.Add(VdfNode.Str("icon", OwnExe));
            m.Children.Add(VdfNode.Str("ShortcutPath", ""));
            m.Children.Add(VdfNode.Str("LaunchOptions", e.Options));
            m.Children.Add(VdfNode.I32("IsHidden", 0));
            m.Children.Add(VdfNode.I32("AllowDesktopConfig", 1));
            m.Children.Add(VdfNode.I32("AllowOverlay", overlay ? 1 : 0));
            m.Children.Add(VdfNode.I32("OpenVR", 0));
            m.Children.Add(VdfNode.I32("Devkit", 0));
            m.Children.Add(VdfNode.Str("DevkitGameID", ""));
            m.Children.Add(VdfNode.I32("DevkitOverrideAppID", 0));
            m.Children.Add(VdfNode.I32("LastPlayTime", 0));
            m.Children.Add(VdfNode.Str("FlatpakAppID", ""));
            m.Children.Add(VdfNode.Map("tags"));
            return m;
        }

        static void SetInt(VdfNode map, string key, int v)
        {
            var n = map.Child(key);
            if (n == null) map.Children.Add(VdfNode.I32(key, v));
            else if (n.Type == 2 && n.Int != v) n.Raw = BitConverter.GetBytes(v);
        }

        /// shortcuts.vdf of a user, read; an absent file is an empty list.
        static VdfNode ReadShortcuts(string path, out byte[] tail, out bool ended, out byte[] bytes)
        {
            bytes = File.Exists(path) ? File.ReadAllBytes(path) : new byte[0];
            if (bytes.Length == 0)
            {
                tail = new byte[0];
                ended = true;
                var r = VdfNode.Map("");
                r.Children.Add(VdfNode.Map("shortcuts"));
                return r;
            }
            var root = Vdf.Read(bytes, out tail, out ended);
            var sc = root.Child("shortcuts");
            if (sc == null || sc.Type != 0) throw new InvalidDataException("no shortcuts list in " + path);
            return root;
        }

        /// The first write to a user's file keeps a copy beside it (shortcuts.vdf.before-offrecord-<time>).
        static string BackupOnce(string path)
        {
            if (!File.Exists(path)) return null;
            string dir = System.IO.Path.GetDirectoryName(path);
            var had = Directory.GetFiles(dir, "shortcuts.vdf.before-offrecord-*");
            if (had.Length > 0) return null;
            string to = path + ".before-offrecord-" + DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
            File.Copy(path, to);
            return to;
        }

        static void WriteFileSafely(string path, byte[] bytes)
        {
            string tmp = path + ".offrecord-tmp";
            File.WriteAllBytes(tmp, bytes);
            if (File.Exists(path)) File.Replace(tmp, path, null);
            else File.Move(tmp, path);
        }

        bool steamOverlay = true;

        void LoadSteamPrefs(IniFile p)
        {
            steamOverlay = p.Get("steam_overlay") != "0";
            if (overlaySwitch != null) { suppress = true; overlaySwitch.IsChecked = steamOverlay; suppress = false; }
        }

        void SaveSteamPref()
        {
            try
            {
                var p = IniFile.Load(PrefsPath);
                if (!p.Exists) { SavePrefs(); p = IniFile.Load(PrefsPath); }
                p.Set("steam_overlay", steamOverlay ? "1" : "0");
                p.Save();
            }
            catch { }
        }

        /// Adds (or brings up to date) both entries for every Steam user, with their library pictures.
        string AddToSteam(bool ask)
        {
            string steam = SteamDir();
            if (steam == null) return "refused: Steam is not installed (no SteamPath in the registry)";
            var users = SteamUsers(steam);
            if (users.Count == 0) return "refused: Steam has no users on this PC yet: sign in to Steam once";
            if (SteamRunning()) return "refused: Steam is running; close it (Steam > Exit) first, as it rewrites the file when it closes";
            if (ask)
            {
                string who = string.Join(", ", users.Select(u => (PersonaName(u) ?? "user") + " (" + System.IO.Path.GetFileName(u) + ")"));
                var r = MessageBox.Show(this,
                    "Add Off Record to Steam for " + who + "?\n\n" +
                    "Two non-Steam games appear in the library: \"Off Record\" (the console chosen in Off Record) and \"Off Record (Series S)\". They start the game straight away, with only a small \"starting\" window, so Steam's Remote Play can stream it to a Steam Deck, a Mac, a phone or a TV.\n\n" +
                    "Their library pictures are drawn by the launcher. Each user's shortcuts.vdf is backed up first (shortcuts.vdf.before-offrecord-…). The Steam overlay is " + (steamOverlay ? "on" : "off") + " for them.",
                    AppName, MessageBoxButton.YesNo, MessageBoxImage.Question);
                if (r != MessageBoxResult.Yes) return "not added";
            }
            var said = new List<string>();
            foreach (string u in users)
            {
                string cfg = System.IO.Path.Combine(u, "config");
                string path = System.IO.Path.Combine(cfg, "shortcuts.vdf");
                byte[] tail, before;
                bool ended;
                var rootNode = ReadShortcuts(path, out tail, out ended, out before);
                var list = rootNode.Child("shortcuts").Children;
                int added = 0, kept = 0;
                foreach (var e in SteamEntries)
                {
                    var have = list.FirstOrDefault(x => x.Type == 0 && IsOurs(x, e));
                    if (have != null) { SetInt(have, "AllowOverlay", steamOverlay ? 1 : 0); kept++; continue; }
                    list.Add(NewEntry(list.Count.ToString(CultureInfo.InvariantCulture), e, steamOverlay));
                    added++;
                }
                var after = Vdf.Write(rootNode, tail, ended);
                string backup = null;
                if (!after.SequenceEqual(before))
                {
                    if (SteamRunning()) return "refused: Steam started meanwhile; nothing more was written";
                    backup = BackupOnce(path);
                    WriteFileSafely(path, after);
                }
                string art = SteamArt(cfg);
                said.Add(System.IO.Path.GetFileName(u) + ": " + (added > 0 ? "added " + added : "") + (added > 0 && kept > 0 ? ", " : "") + (kept > 0 ? "already there " + kept : "") + (backup != null ? ", backup " + System.IO.Path.GetFileName(backup) : "") + "; " + art);
            }
            FillSteam();
            return "in Steam: " + string.Join(" | ", said);
        }

        string RemoveFromSteam(bool ask)
        {
            string steam = SteamDir();
            if (steam == null) return "refused: Steam is not installed";
            if (SteamRunning()) return "refused: Steam is running; close it first";
            var users = SteamUsers(steam);
            if (ask && MessageBox.Show(this, "Remove Off Record's entries from Steam (and the library pictures Off Record made for them)?", AppName, MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return "kept";
            var said = new List<string>();
            foreach (string u in users)
            {
                string cfg = System.IO.Path.Combine(u, "config");
                string path = System.IO.Path.Combine(cfg, "shortcuts.vdf");
                if (!File.Exists(path)) continue;
                byte[] tail, before;
                bool ended;
                var rootNode = ReadShortcuts(path, out tail, out ended, out before);
                var list = rootNode.Child("shortcuts").Children;
                int n = list.RemoveAll(x => x.Type == 0 && IsOurs(x, null));
                for (int i = 0; i < list.Count; i++) list[i].Key = i.ToString(CultureInfo.InvariantCulture); // Steam numbers them 0, 1, 2...
                int pics = 0;
                foreach (var e in SteamEntries)
                {
                    string id = SteamAppId(e.Name).ToString(CultureInfo.InvariantCulture);
                    foreach (string f in new[] { id + "p.png", id + ".png", id + "_hero.png", id + "_logo.png" })
                    {
                        string fp = System.IO.Path.Combine(cfg, "grid", f);
                        if (File.Exists(fp)) { File.Delete(fp); pics++; }
                    }
                }
                bool madeByVice = Directory.GetFiles(cfg, "shortcuts.vdf.before-offrecord-*").Length == 0; // Add found no file here
                if (n > 0 && list.Count == 0 && madeByVice) File.Delete(path); // the file the launcher made: gone again
                else if (n > 0)
                {
                    BackupOnce(path);
                    WriteFileSafely(path, Vdf.Write(rootNode, tail, ended));
                }
                string gridDir = System.IO.Path.Combine(cfg, "grid");
                try { if (Directory.Exists(gridDir) && Directory.GetFileSystemEntries(gridDir).Length == 0) Directory.Delete(gridDir); } catch { }
                said.Add(System.IO.Path.GetFileName(u) + ": removed " + n + (pics > 0 ? ", " + pics + " pictures" : ""));
            }
            FillSteam();
            return said.Count > 0 ? string.Join(" | ", said) : "nothing to remove";
        }

        /// Is the launcher in Steam: for each user, the entries found.
        string SteamState()
        {
            string steam = SteamDir();
            if (steam == null) return "Steam is not installed on this PC.";
            var users = SteamUsers(steam);
            if (users.Count == 0) return "Steam has no users on this PC yet: sign in to Steam once.";
            int ours = 0;
            foreach (string u in users)
            {
                try
                {
                    byte[] tail, bytes;
                    bool ended;
                    var r = ReadShortcuts(System.IO.Path.Combine(u, "config", "shortcuts.vdf"), out tail, out ended, out bytes);
                    ours += r.Child("shortcuts").Children.Count(x => x.Type == 0 && IsOurs(x, null));
                }
                catch { }
            }
            return (ours > 0 ? "Off Record is in Steam (" + ours + (ours == 1 ? " entry" : " entries") + ")" : "Off Record is not in Steam yet") + " · " + users.Count + (users.Count == 1 ? " Steam user" : " Steam users") + (SteamRunning() ? " · Steam is running: close it to add or remove" : " · Steam is closed");
        }

        // =====================================================================================
        //  Library pictures: the sunset and the Off Record word
        // =====================================================================================

        string SteamArt(string cfg)
        {
            // The sunset with the Off Record word as the logo (no picture of the game's).
            BitmapSource splash = null;
            var logo = Wordmark(900, 300);
            string grid = System.IO.Path.Combine(cfg, "grid");
            Directory.CreateDirectory(grid);
            int n = 0;
            foreach (var e in SteamEntries)
            {
                string id = SteamAppId(e.Name).ToString(CultureInfo.InvariantCulture);
                string tag = e.Options.Contains("--series-s") ? "Series S" : null;
                RenderArt(System.IO.Path.Combine(grid, id + "p.png"), 600, 900, splash, logo, true, tag);
                RenderArt(System.IO.Path.Combine(grid, id + ".png"), 920, 430, splash, logo, true, tag);
                RenderArt(System.IO.Path.Combine(grid, id + "_hero.png"), 1920, 620, splash, null, false, null);
                SavePng(logo, System.IO.Path.Combine(grid, id + "_logo.png"));
                n += 4;
            }
            return n + " library pictures";
        }

        /// "Off Record" in white with a dark edge on a clear background: the library's logo.
        static BitmapSource Wordmark(int w, int h)
        {
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen())
            {
                var ft = new FormattedText("Off Record", CultureInfo.InvariantCulture, FlowDirection.LeftToRight, new Typeface(new FontFamily("Segoe UI Black, Arial Black"), FontStyles.Normal, FontWeights.Black, FontStretches.Normal), h * 0.82, Brushes.White, 1.0);
                var geo = ft.BuildGeometry(new Point(0, 0));
                var b = geo.Bounds;
                double k = Math.Min((w * 0.94) / b.Width, (h * 0.86) / b.Height);
                var tg = new TransformGroup();
                tg.Children.Add(new TranslateTransform(-b.X - b.Width / 2, -b.Y - b.Height / 2));
                tg.Children.Add(new ScaleTransform(k, k));
                tg.Children.Add(new TranslateTransform(w / 2.0, h / 2.0));
                geo.Transform = tg;
                dc.DrawGeometry(null, new Pen(new SolidColorBrush(Color.FromRgb(0x1A, 0x0B, 0x2E)), h * 0.06) { LineJoin = PenLineJoin.Round }, geo);
                dc.DrawGeometry(Brushes.White, null, geo);
            }
            var bmp = new RenderTargetBitmap(w, h, 96, 96, PixelFormats.Pbgra32);
            bmp.Render(dv);
            return bmp;
        }

        static void RenderArt(string path, int w, int h, BitmapSource splash, BitmapSource logo, bool withLogo, string tag)
        {
            var dv = new DrawingVisual();
            var all = new Rect(0, 0, w, h);
            using (var dc = dv.RenderOpen())
            {
                dc.DrawRectangle(Brush("Sunset"), null, all);
                if (splash != null)
                {
                    double s = Math.Max(w / (double)splash.PixelWidth, h / (double)splash.PixelHeight);
                    double dw = splash.PixelWidth * s, dh = splash.PixelHeight * s;
                    dc.DrawImage(splash, new Rect((w - dw) / 2, (h - dh) / 2, dw, dh));
                }
                if (withLogo)
                {
                    var shade = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(0, 1) };
                    shade.GradientStops.Add(new GradientStop(Color.FromArgb(0, 0, 0, 0), 0.66));
                    shade.GradientStops.Add(new GradientStop(Color.FromArgb(0xD0, 0x0B, 0x0D, 0x12), 1));
                    dc.DrawRectangle(shade, null, all);
                    if (logo != null)
                    {
                        // A small word at the foot, below the splash's own title (which sits mid-picture).
                        double maxW = w * 0.46, maxH = h * 0.13;
                        double k = Math.Min(maxW / logo.PixelWidth, maxH / logo.PixelHeight);
                        double lw = logo.PixelWidth * k, lh = logo.PixelHeight * k;
                        dc.DrawImage(logo, new Rect((w - lw) / 2, h * 0.915 - lh / 2, lw, lh));
                    }
                    if (tag != null)
                    {
                        var ft = new FormattedText(tag.ToUpperInvariant(), CultureInfo.InvariantCulture, FlowDirection.LeftToRight, new Typeface(new FontFamily("Segoe UI"), FontStyles.Normal, FontWeights.Bold, FontStretches.Normal), Math.Max(18, h * 0.045), Brushes.White, 1.0);
                        double px = 14, py = 8;
                        var box = new Rect(w - ft.Width - 2 * px - 20, 20, ft.Width + 2 * px, ft.Height + 2 * py);
                        dc.DrawRoundedRectangle(Brush("AccentGrad"), null, box, 10, 10);
                        dc.DrawText(ft, new Point(box.X + px, box.Y + py));
                    }
                }
            }
            var bmp = new RenderTargetBitmap(w, h, 96, 96, PixelFormats.Pbgra32);
            bmp.Render(dv);
            SavePng(bmp, path);
        }

        static void SavePng(BitmapSource b, string path)
        {
            var enc = new PngBitmapEncoder();
            enc.Frames.Add(BitmapFrame.Create(b));
            using (var fs = File.Create(path)) enc.Save(fs);
        }

        // =====================================================================================
        //  The card (Settings > Game)
        // =====================================================================================

        TextBlock steamStateText;
        Button steamAdd, steamRemove;
        CheckBox overlaySwitch;

        void AddSteamCard(StackPanel page)
        {
            page.Children.Add(GroupTitle("Steam and streaming"));
            var card = Card();
            var p = (StackPanel)card.Child;
            steamStateText = new TextBlock { FontSize = 12, Foreground = Brush("Muted"), Margin = new Thickness(20, 14, 20, 0), TextWrapping = TextWrapping.Wrap };
            p.Children.Add(steamStateText);
            var buttons = new StackPanel { Orientation = Orientation.Horizontal };
            steamAdd = new Button { Content = IconLabel("\uE710", "Add to Steam", 7), Margin = new Thickness(0, 0, 8, 0) };
            steamAdd.Click += delegate { string r = AddToSteam(true); SetStatus(r + ".", r.StartsWith("in Steam") ? "ok" : r.StartsWith("refused") ? "bad" : "info"); };
            steamRemove = new Button { Content = IconLabel("\uE738", "Remove", 7) };
            steamRemove.Click += delegate { string r = RemoveFromSteam(true); SetStatus("Steam: " + r + ".", r.StartsWith("refused") ? "bad" : "ok"); };
            buttons.Children.Add(steamAdd);
            buttons.Children.Add(steamRemove);
            AddRow(card, "Off Record in your Steam library", "A non-Steam game that starts the game straight away (off-record-launcher.exe --play), plus one for Series S. Steam's Remote Play then streams it to a Steam Deck, a Mac, a phone or a TV. Asked first; Steam must be closed.", null, buttons, null, "Steam userdata\\<id>\\config\\shortcuts.vdf");
            overlaySwitch = new CheckBox { Style = StyleOf("Switch"), IsChecked = steamOverlay };
            overlaySwitch.Checked += delegate { if (suppress) return; steamOverlay = true; SaveSteamPref(); SetStatus("Steam overlay on: Add to Steam again to update the entries.", "info"); };
            overlaySwitch.Unchecked += delegate { if (suppress) return; steamOverlay = false; SaveSteamPref(); SetStatus("Steam overlay off: Add to Steam again to update the entries.", "info"); };
            AddRow(card, "Steam overlay in the game", "Steam's overlay (Shift+Tab) in the game started from Steam. Turn it off if the game does not start from Steam: the overlay hooks the same graphics calls as DLSS and frame generation.", null, overlaySwitch, null, "shortcuts.vdf · AllowOverlay");
            var presets = new StackPanel { Orientation = Orientation.Horizontal };
            var p720 = new Button { Content = IconLabel("\uE7F4", "720p", 7), Margin = new Thickness(0, 0, 8, 0), ToolTip = Tip("Output 1280×720: a Steam Deck's 1280×800 screen shows it with thin bars, and it streams lightest.") };
            p720.Click += delegate { ApplyStreaming("1280x720"); };
            var p1080 = new Button { Content = IconLabel("\uE7F4", "1080p", 7), ToolTip = Tip("Output 1920×1080: for a Mac, a TV or a fast network.") };
            p1080.Click += delegate { ApplyStreaming("1920x1080"); };
            lockable.Add(p720);
            lockable.Add(p1080);
            presets.Children.Add(p720);
            presets.Children.Add(p1080);
            AddRow(card, "Streaming preset", "Sets only the output size for streaming; the window stays borderless full screen and the controller stays on. Lists the change before it is saved. Back to your own size on the Display page.", null, presets, null, "options.ini · resolution");
            var notes = new TextBlock { FontSize = 12, Foreground = Brush("Dim"), TextWrapping = TextWrapping.Wrap, LineHeight = 18, Margin = new Thickness(20, 4, 20, 16) };
            notes.Text = "Remote Play needs Steam on both ends, signed in to the same account, and this PC awake and unlocked while you play. It works for non-Steam games like Off Record on your own devices (Steam Link app on a phone, TV or Mac; the Deck's Library > Remote Play). Remote Play Together, for friends, is for Steam games only and does not apply.";
            p.Children.Add(notes);
            page.Children.Add(card);
            FillSteam();
        }

        void FillSteam()
        {
            if (steamStateText == null) return;
            steamStateText.Text = SteamState();
            bool have = steamStateText.Text.StartsWith("Off Record is in Steam");
            steamAdd.Content = IconLabel(have ? "\uE72C" : "\uE710", have ? "Update in Steam" : "Add to Steam", 7);
            steamRemove.IsEnabled = have;
        }

        void ApplyStreaming(string size)
        {
            if (IsGameRunning() || launching) { SetStatus("The game is running: set the streaming size once it has closed.", "warn"); return; }
            Item it;
            if (!byKey.TryGetValue("@resolution", out it) && !byKey.TryGetValue("resolution", out it)) { SetStatus("No resolution setting found in options.ini.", "bad"); return; }
            if (!it.Spec.Values.Contains(size)) { SetStatus(size + " is not a size options.ini lists.", "bad"); return; }
            if (string.Equals(it.Current, size, StringComparison.OrdinalIgnoreCase)) { SetStatus("The output is " + Pretty(it, size) + " already.", "ok"); return; }
            string msg = "The streaming preset changes:\n\n  " + it.Spec.Label + ":  " + Pretty(it, it.Current) + "  →  " + Pretty(it, size) + "\n\nThe window stays borderless full screen and the controller stays on. Save this now?";
            if (MessageBox.Show(this, msg, "Streaming preset", MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes) return;
            it.Current = size;
            ApplyValues();
            UpdateDirty();
            if (Save()) SetStatus("Streaming preset saved: output " + Pretty(it, size) + ".", "ok");
        }

        // =====================================================================================
        //  --play: straight into the game (the Steam entries)
        // =====================================================================================

        Window splash;
        TextBlock splashText;

        internal Window DirectPlaySplash()
        {
            splash = new Window
            {
                Title = AppName, Icon = AppIcon(256), Width = 480, Height = 156, WindowStyle = WindowStyle.None, ResizeMode = ResizeMode.NoResize,
                WindowStartupLocation = WindowStartupLocation.CenterScreen, Background = Brush("Bg"), Foreground = Brush("Text"),
                FontFamily = new FontFamily("Segoe UI Variable Text, Segoe UI"), ShowInTaskbar = true,
            };
            var frame = new Border { BorderBrush = Brush("AccentGrad"), BorderThickness = new Thickness(1.5), Padding = new Thickness(24, 20, 24, 18) };
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            g.ColumnDefinitions.Add(new ColumnDefinition());
            var icon = new Image { Source = AppIcon(256), Width = 64, Height = 64, VerticalAlignment = VerticalAlignment.Top };
            RenderOptions.SetBitmapScalingMode(icon, BitmapScalingMode.HighQuality);
            g.Children.Add(icon);
            var right = new StackPanel { Margin = new Thickness(18, 0, 0, 0) };
            right.Children.Add(new TextBlock { Text = "Off Record", FontSize = 22, FontWeight = FontWeights.Black });
            splashText = new TextBlock { Text = "Starting the game as an Xbox Series " + (opts.ForceSeriesS || seriesS.IsChecked == true ? "S" : "X") + "…", FontSize = 13, Foreground = Brush("Muted"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 4, 0, 12) };
            right.Children.Add(splashText);
            right.Children.Add(new ProgressBar { IsIndeterminate = true, Height = 4 });
            Grid.SetColumn(right, 1);
            g.Children.Add(right);
            frame.Child = g;
            splash.Content = frame;
            EventHandler once = null;
            once = delegate
            {
                splash.ContentRendered -= once;
                Dispatcher.BeginInvoke(new Action(DirectPlay), DispatcherPriority.Background);
            };
            splash.ContentRendered += once;
            return splash;
        }

        void DirectPlay()
        {
            Play(opts.NoMods);
            if (launching) return;
            // It did not start: the reason stays readable for a while (on a streamed device too), then exit.
            ExitAfter(TimeSpan.FromSeconds(10), 1);
        }

        void HideSplash()
        {
            if (splash != null && splash.IsVisible) splash.Hide();
        }

        void FinishDirectPlay(int code, string crash)
        {
            if (crash == null) { Application.Current.Shutdown(code); return; }
            splashText.Text = crash + " Open the launcher on this PC and use Zip logs.";
            splashText.Foreground = Brush("Bad");
            if (!splash.IsVisible) splash.Show();
            ExitAfter(TimeSpan.FromSeconds(12), code);
        }

        void ExitAfter(TimeSpan t, int code)
        {
            var timer = new DispatcherTimer { Interval = t };
            timer.Tick += delegate { timer.Stop(); Application.Current.Shutdown(code); };
            timer.Start();
        }

        // =====================================================================================
        //  Tests: --steam-and-exit <file> roundtrip|add|remove|list [--steam-root <dir>]
        // =====================================================================================

        void RunSteamOp()
        {
            var sb = new StringBuilder();
            try
            {
                switch (opts.SteamOp)
                {
                    case "roundtrip":
                        foreach (string u in SteamUsers(SteamDir() ?? ""))
                        {
                            string path = System.IO.Path.Combine(u, "config", "shortcuts.vdf");
                            if (!File.Exists(path)) { sb.AppendLine(System.IO.Path.GetFileName(u) + " no file"); continue; }
                            byte[] tail, bytes;
                            bool ended;
                            var r = ReadShortcuts(path, out tail, out ended, out bytes);
                            var again = Vdf.Write(r, tail, ended);
                            sb.AppendLine(System.IO.Path.GetFileName(u) + " " + bytes.Length + " bytes, " + r.Child("shortcuts").Children.Count + " entries, " + (again.SequenceEqual(bytes) ? "identical" : "DIFFERENT"));
                        }
                        break;
                    case "add": sb.AppendLine(AddToSteam(false)); break;
                    case "remove": sb.AppendLine(RemoveFromSteam(false)); break;
                    case "list":
                        foreach (string u in SteamUsers(SteamDir() ?? ""))
                        {
                            byte[] tail, bytes;
                            bool ended;
                            var r = ReadShortcuts(System.IO.Path.Combine(u, "config", "shortcuts.vdf"), out tail, out ended, out bytes);
                            foreach (var e in r.Child("shortcuts").Children)
                            {
                                Func<string, string> s = k => { var n = e.Child(k); return n == null ? "-" : n.Type == 1 ? n.Text : n.Type == 2 ? n.Int.ToString(CultureInfo.InvariantCulture) : "?"; };
                                var app = e.Child("appid");
                                sb.AppendLine(System.IO.Path.GetFileName(u) + " [" + e.Key + "] " + s("AppName") + " | exe " + s("Exe") + " | options " + s("LaunchOptions") + " | overlay " + s("AllowOverlay") + " | appid " + (app != null && app.Type == 2 ? ((uint)app.Int).ToString(CultureInfo.InvariantCulture) : "-") + (IsOurs(e, null) ? " | ours" : ""));
                            }
                        }
                        break;
                    default: sb.AppendLine("unknown op " + opts.SteamOp); break;
                }
            }
            catch (Exception e) { sb.AppendLine("error: " + e.Message); }
            try { File.WriteAllText(opts.SteamResult, sb.ToString(), new UTF8Encoding(false)); } catch { }
        }
    }
}
