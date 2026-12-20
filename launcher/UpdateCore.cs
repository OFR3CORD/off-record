// Off Record launcher: the update core, with no window in it (Updates.cs is the window side; tests\UpdaterTests.cs
// tests this file on its own).
//
// A release on GitHub carries two assets: OffRecord-<version>.zip and OffRecord-<version>.zip.sig. The .sig file is a
// short text statement signed with the project's Ed25519 release key:
//     off-record-update 1
//     version 0.2.0
//     file OffRecord-0.2.0.zip
//     size 123456789
//     sha256 <64 hex>
//     signature <base64 of the 64-byte Ed25519 signature over the lines above, each ending in LF>
// Only the public half of the key is in the launcher (ReleaseKey). Before anything is written, the launcher checks
// the signature, that the zip's size and SHA-256 match the statement, that the statement names the release's own
// version and zip, and that the version is newer than the installed one. Then the zip is unpacked into a staging
// folder, refusing any entry that would land outside the install folder or that is not one of our files (the
// launcher, bin\, the top-level notices). The helper (Apply) moves the old files into updates\previous\, copies
// the new ones in, starts the new launcher and waits for it to report that its window is up; if it does not, the
// old files are put back. Player files (options, bindings, data\, cache\, logs\, mods\, backups\) are never written.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Numerics;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;

namespace LarpLauncher
{
    /// Ed25519 signature check (RFC 8032, section 5.1.7), verification only. Big-integer arithmetic: slow next to
    /// a native library, but one check of a few hundred bytes takes milliseconds, and it needs nothing outside .NET 4.8.
    static class Ed25519
    {
        static readonly BigInteger P = BigInteger.Pow(2, 255) - 19;
        static readonly BigInteger L = BigInteger.Pow(2, 252) + BigInteger.Parse("27742317777372353535851937790883648493", CultureInfo.InvariantCulture);
        static readonly BigInteger D = Mod(-121665 * Inv(121666));
        static readonly BigInteger SqrtM1 = BigInteger.ModPow(2, (P - 1) / 4, P);
        static readonly BigInteger[] G = MakeBase();

        static BigInteger Mod(BigInteger a) { var r = a % P; return r.Sign < 0 ? r + P : r; }
        static BigInteger Inv(BigInteger a) { return BigInteger.ModPow(Mod(a), P - 2, P); }

        static BigInteger[] MakeBase()
        {
            var y = Mod(4 * Inv(5));
            var x = RecoverX(y, 0);
            return new[] { x, y, BigInteger.One, Mod(x * y) };
        }

        /// The little-endian unsigned integer of these bytes.
        internal static BigInteger FromLE(byte[] b, int offset, int count)
        {
            var t = new byte[count + 1];
            Array.Copy(b, offset, t, 0, count);
            return new BigInteger(t);
        }

        internal static byte[] ToLE(BigInteger v, int count)
        {
            var b = v.ToByteArray();
            var r = new byte[count];
            Array.Copy(b, r, Math.Min(count, b.Length));
            return r;
        }

        static BigInteger RecoverX(BigInteger y, int sign)
        {
            if (y >= P) return -1;
            var x2 = Mod((y * y - 1) * Inv(D * y * y + 1));
            if (x2.IsZero) return sign != 0 ? -1 : BigInteger.Zero;
            var x = BigInteger.ModPow(x2, (P + 3) / 8, P);
            if (!Mod(x * x - x2).IsZero) x = Mod(x * SqrtM1);
            if (!Mod(x * x - x2).IsZero) return -1;
            if ((int)(x & 1) != sign) x = P - x;
            return x;
        }

        internal static BigInteger[] Add(BigInteger[] p, BigInteger[] q)
        {
            var a = Mod((p[1] - p[0]) * (q[1] - q[0]));
            var b = Mod((p[1] + p[0]) * (q[1] + q[0]));
            var c = Mod(2 * p[3] * q[3] * D);
            var d = Mod(2 * p[2] * q[2]);
            BigInteger e = b - a, f = d - c, g = d + c, h = b + a;
            return new[] { Mod(e * f), Mod(g * h), Mod(f * g), Mod(e * h) };
        }

        internal static BigInteger[] Mul(BigInteger s, BigInteger[] p)
        {
            var q = new[] { BigInteger.Zero, BigInteger.One, BigInteger.One, BigInteger.Zero };
            while (s.Sign > 0)
            {
                if (!s.IsEven) q = Add(q, p);
                p = Add(p, p);
                s >>= 1;
            }
            return q;
        }

        static bool Equal(BigInteger[] p, BigInteger[] q)
        {
            return Mod(p[0] * q[2] - q[0] * p[2]).IsZero && Mod(p[1] * q[2] - q[1] * p[2]).IsZero;
        }

        static BigInteger[] Decompress(byte[] s, int offset)
        {
            var b = new byte[32];
            Array.Copy(s, offset, b, 0, 32);
            int sign = b[31] >> 7;
            b[31] &= 0x7F;
            var y = FromLE(b, 0, 32);
            var x = RecoverX(y, sign);
            if (x.Sign < 0) return null;
            return new[] { x, y, BigInteger.One, Mod(x * y) };
        }

        internal static byte[] Compress(BigInteger[] p)
        {
            var zi = Inv(p[2]);
            var x = Mod(p[0] * zi);
            var y = Mod(p[1] * zi);
            var b = ToLE(y, 32);
            b[31] |= (byte)((int)(x & 1) << 7);
            return b;
        }

        internal static BigInteger[] Base { get { return G; } }
        internal static BigInteger Order { get { return L; } }

        /// True only when sig (64 bytes) is publicKey's (32 bytes) signature of message.
        public static bool Verify(byte[] publicKey, byte[] message, byte[] sig)
        {
            if (publicKey == null || publicKey.Length != 32 || sig == null || sig.Length != 64 || message == null) return false;
            var a = Decompress(publicKey, 0);
            if (a == null) return false;
            var r = Decompress(sig, 0);
            if (r == null) return false;
            var s = FromLE(sig, 32, 32);
            if (s >= L) return false;
            byte[] h;
            using (var sha = SHA512.Create())
            {
                var buf = new byte[64 + message.Length];
                Array.Copy(sig, 0, buf, 0, 32);
                Array.Copy(publicKey, 0, buf, 32, 32);
                Array.Copy(message, 0, buf, 64, message.Length);
                h = sha.ComputeHash(buf);
            }
            var k = FromLE(h, 0, 64) % L;
            return Equal(Mul(s, G), Add(r, Mul(k, a)));
        }
    }

    /// Release versions: dotted numbers with an optional "-suffix" (0.2.0, 0.2.0-test1) and an optional leading "v".
    /// A suffix sorts before the plain version (0.2.0-test1 < 0.2.0).
    static class ReleaseVersion
    {
        static readonly Regex Shape = new Regex(@"^v?(\d{1,9}(?:\.\d{1,9}){0,3})(?:-([0-9A-Za-z.]{1,32}))?$");

        public static bool IsValid(string v) { return v != null && Shape.IsMatch(v.Trim()); }

        public static string Clean(string v)
        {
            if (!IsValid(v)) return null;
            v = v.Trim();
            return v.StartsWith("v", StringComparison.Ordinal) ? v.Substring(1) : v;
        }

        /// Negative when a is older than b, 0 when the same, positive when newer. Throws on a malformed version.
        public static int Compare(string a, string b)
        {
            var ma = Shape.Match((a ?? "").Trim());
            var mb = Shape.Match((b ?? "").Trim());
            if (!ma.Success) throw new FormatException("not a release version: " + a);
            if (!mb.Success) throw new FormatException("not a release version: " + b);
            var na = ma.Groups[1].Value.Split('.').Select(s => long.Parse(s, CultureInfo.InvariantCulture)).ToList();
            var nb = mb.Groups[1].Value.Split('.').Select(s => long.Parse(s, CultureInfo.InvariantCulture)).ToList();
            while (na.Count < 4) na.Add(0);
            while (nb.Count < 4) nb.Add(0);
            for (int i = 0; i < 4; i++) if (na[i] != nb[i]) return na[i] < nb[i] ? -1 : 1;
            string sa = ma.Groups[2].Success ? ma.Groups[2].Value : null, sb = mb.Groups[2].Success ? mb.Groups[2].Value : null;
            if (sa == null && sb == null) return 0;
            if (sa == null) return 1;
            if (sb == null) return -1;
            return Math.Sign(string.CompareOrdinal(sa, sb));
        }
    }

    /// The signed statement (.sig asset).
    sealed class UpdateStatement
    {
        public string Version, File, Sha256;
        public long Size;
        public byte[] Signed, Signature;

        public static UpdateStatement Parse(string text)
        {
            if (text == null || text.Length > 4096) throw new InvalidDataException("the signature file is missing or too long");
            var lines = text.Replace("\r\n", "\n").Split('\n');
            var st = new UpdateStatement();
            var signed = new StringBuilder();
            bool head = false;
            foreach (var raw in lines)
            {
                if (raw.Length == 0) continue;
                int sp = raw.IndexOf(' ');
                string key = sp < 0 ? raw : raw.Substring(0, sp), val = sp < 0 ? "" : raw.Substring(sp + 1);
                if (st.Signature != null) throw new InvalidDataException("text after the signature line");
                if (key == "signature")
                {
                    try { st.Signature = Convert.FromBase64String(val); } catch (FormatException) { throw new InvalidDataException("the signature is not base64"); }
                    continue;
                }
                signed.Append(raw).Append('\n');
                if (!head) { if (raw != "off-record-update 1") throw new InvalidDataException("not an Off Record update signature (format line)"); head = true; continue; }
                if (key == "version") st.Version = val;
                else if (key == "file") st.File = val;
                else if (key == "sha256") st.Sha256 = val.ToLowerInvariant();
                else if (key == "size") { long n; if (!long.TryParse(val, NumberStyles.None, CultureInfo.InvariantCulture, out n)) throw new InvalidDataException("bad size"); st.Size = n; }
                else throw new InvalidDataException("unknown line in the signature file: " + key);
            }
            if (!head || st.Signature == null || st.Signature.Length != 64) throw new InvalidDataException("the signature file has no valid signature line");
            if (!ReleaseVersion.IsValid(st.Version)) throw new InvalidDataException("the signature file has no valid version");
            if (st.File == null || !Regex.IsMatch(st.File, @"^[A-Za-z0-9._-]{1,128}\.zip$")) throw new InvalidDataException("the signature file names no valid zip");
            if (st.Sha256 == null || !Regex.IsMatch(st.Sha256, "^[0-9a-f]{64}$")) throw new InvalidDataException("the signature file has no valid SHA-256");
            if (st.Size <= 0) throw new InvalidDataException("the signature file has no valid size");
            st.Signed = Encoding.UTF8.GetBytes(signed.ToString());
            return st;
        }
    }

    /// One release as GitHub's API describes it (releases/latest), cut down to what the launcher uses.
    sealed class ReleaseInfo
    {
        public string Tag, Name, Notes, Published, PageUrl;
        public string ZipName, ZipUrl, SigUrl;
        public long ZipSize;

        public string Version { get { return ReleaseVersion.Clean(Tag); } }

        public static ReleaseInfo Parse(string json)
        {
            var o = new System.Web.Script.Serialization.JavaScriptSerializer { MaxJsonLength = 8 << 20 }.DeserializeObject(json) as Dictionary<string, object>;
            if (o == null) throw new InvalidDataException("the release is not a JSON object");
            var r = new ReleaseInfo { Tag = Str(o, "tag_name"), Name = Str(o, "name"), Notes = Str(o, "body") ?? "", Published = Str(o, "published_at") ?? "", PageUrl = Str(o, "html_url") };
            if (o.ContainsKey("draft") && true.Equals(o["draft"])) throw new InvalidDataException("the release is a draft");
            if (o.ContainsKey("prerelease") && true.Equals(o["prerelease"])) throw new InvalidDataException("the release is a pre-release");
            if (r.Version == null) throw new InvalidDataException("the release's tag is not a version: " + r.Tag);
            var assets = o.ContainsKey("assets") ? o["assets"] as object[] : null;
            var list = assets == null ? new List<Dictionary<string, object>>() : assets.OfType<Dictionary<string, object>>().ToList();
            // The zip is the one named for this version; its signature is the asset of the same name plus ".sig".
            string want = "OffRecord-" + r.Version + ".zip";
            foreach (var a in list)
            {
                string n = Str(a, "name");
                if (n == want) { r.ZipName = n; r.ZipUrl = Str(a, "browser_download_url"); long s; long.TryParse(Str(a, "size"), NumberStyles.None, CultureInfo.InvariantCulture, out s); r.ZipSize = s; }
                else if (n == want + ".sig") r.SigUrl = Str(a, "browser_download_url");
            }
            return r;
        }

        static string Str(Dictionary<string, object> o, string k) { object v; return o.TryGetValue(k, out v) && v != null ? Convert.ToString(v, CultureInfo.InvariantCulture) : null; }

        /// The release notes as plain text: Markdown marks taken out, at most maxLines lines.
        public string PlainNotes(int maxLines)
        {
            var outp = new List<string>();
            foreach (var raw in (Notes ?? "").Replace("\r\n", "\n").Split('\n'))
            {
                string l = raw.TrimEnd();
                l = Regex.Replace(l, @"^#{1,6}\s*", "");
                l = Regex.Replace(l, @"^\s*[-*+]\s+", "•  ");
                l = Regex.Replace(l, @"\[([^\]]*)\]\([^)]*\)", "$1");
                l = l.Replace("**", "").Replace("__", "").Replace("`", "");
                if (l.Length == 0 && (outp.Count == 0 || outp[outp.Count - 1].Length == 0)) continue;
                outp.Add(l);
                if (outp.Count >= maxLines) { outp.Add("…"); break; }
            }
            return string.Join("\n", outp).Trim();
        }
    }

    static class UpdateCore
    {
        /// The public half of the Off Record release signing key (Ed25519, raw 32 bytes, base64). The private half
        /// never leaves the machine that packs releases.
        public const string ReleaseKey = "wG8+jXjSPmeKpAqR/0ApAz0dRXHbay7cBapweU0Ts2A=";

        public static string Sha256Of(string path)
        {
            using (var h = SHA256.Create())
            using (var f = File.OpenRead(path))
                return BitConverter.ToString(h.ComputeHash(f)).Replace("-", "").ToLowerInvariant();
        }

        /// Everything that must hold before a downloaded zip is unpacked. Returns null when it may be, else why not.
        public static string CheckDownload(UpdateStatement st, byte[] publicKey, string zipPath, string zipName, string releaseVersion, string installedVersion)
        {
            if (!Ed25519.Verify(publicKey, st.Signed, st.Signature)) return "the signature does not match the Off Record release key";
            if (st.File != zipName) return "the signature is for " + st.File + ", not " + zipName;
            if (ReleaseVersion.Compare(st.Version, releaseVersion) != 0) return "the signature is for version " + st.Version + ", not " + releaseVersion;
            if (installedVersion != null && ReleaseVersion.Compare(st.Version, installedVersion) <= 0) return "version " + st.Version + " is not newer than the installed " + installedVersion;
            var len = new FileInfo(zipPath).Length;
            if (len != st.Size) return "the download is " + len + " bytes, the signature says " + st.Size;
            if (Sha256Of(zipPath) != st.Sha256) return "the download's SHA-256 does not match the signature";
            return null;
        }

        // ---------------------------------------------------------------- what an update may write

        // bin\dlss\ holds only the DLSS files the release ships (NVIDIA's redistributable models and their licence).
        static readonly Regex DlssFiles = new Regex(@"^bin/dlss/(nvngx_dlss\.dll|nvngx_dlssd\.dll|nvngx_dlssg\.dll|nvngx_dlss\.license\.txt)$", RegexOptions.IgnoreCase);
        static readonly Regex TopFiles = new Regex(@"^(off-record-launcher\.exe|off-record-launcher\.exe\.config|LICENSE|NOTICES\.md|README\.md|CREDITS\.md|SHA256SUMS\.txt|release\.txt)$", RegexOptions.IgnoreCase);
        static readonly Regex Refused = new Regex(@"(\.ini$|\.key$|(^|/)(cache|pipelines|logs?|saves?|data|mods|backups|updates|storage)(/|$)|\.(rpf|xvc|msixvc|pdb)$)", RegexOptions.IgnoreCase);

        /// Why an entry (relative path with '/') may not be written, or null when it may: only the launcher, bin\
        /// and the top-level notices; never a player file, game data, a DLSS file the release does not ship, and
        /// nothing outside.
        public static string RefuseEntry(string rel)
        {
            if (string.IsNullOrEmpty(rel)) return "an empty name";
            if (rel.Length > 240) return "a name too long: " + rel;
            if (rel.IndexOf('\\') >= 0) return "a backslash in " + rel;
            if (rel.IndexOf(':') >= 0 || rel.StartsWith("/", StringComparison.Ordinal)) return "an absolute path or stream: " + rel;
            if (rel.Split('/').Any(s => s.Length == 0 || s == "." || s == ".." || s.Trim() != s || s.EndsWith(".", StringComparison.Ordinal))) return "a path that leaves its folder: " + rel;
            if (rel.IndexOfAny(Path.GetInvalidPathChars()) >= 0 || rel.Any(c => c < 32 || "<>\"|?*".IndexOf(c) >= 0)) return "a character Windows refuses: " + rel;
            if (Refused.IsMatch(rel)) return "not one of the launcher's own files: " + rel;
            if (rel.IndexOf('/') < 0) return TopFiles.IsMatch(rel) ? null : "not one of the launcher's own files: " + rel;
            if (rel.StartsWith("bin/dlss/", StringComparison.OrdinalIgnoreCase) && !DlssFiles.IsMatch(rel)) return "not one of the DLSS files a release ships: " + rel;
            return rel.StartsWith("bin/", StringComparison.OrdinalIgnoreCase) ? null : "not one of the launcher's own files: " + rel;
        }

        /// The full path of rel under root, or null when it would land anywhere else.
        public static string Inside(string root, string rel)
        {
            string r = Path.GetFullPath(root).TrimEnd('\\') + "\\";
            string full = Path.GetFullPath(Path.Combine(r, rel.Replace('/', '\\')));
            return full.StartsWith(r, StringComparison.OrdinalIgnoreCase) && full.Length > r.Length ? full : null;
        }

        /// Unpacks the zip into stage (emptied first) without the zip's top folder. Throws, with nothing left in
        /// stage, on the first entry that may not be written. Returns the entries written (relative, with '/').
        public static List<string> Unpack(string zipPath, string stage, long maxBytes)
        {
            if (Directory.Exists(stage)) Directory.Delete(stage, true);
            Directory.CreateDirectory(stage);
            var written = new List<string>();
            try
            {
                using (var z = ZipFile.OpenRead(zipPath))
                {
                    string top = null;
                    long total = 0;
                    var entries = new List<KeyValuePair<string, ZipArchiveEntry>>();
                    foreach (var e in z.Entries)
                    {
                        string name = e.FullName;
                        if (name.IndexOf('\\') >= 0) throw new InvalidDataException("a backslash in " + name);
                        int slash = name.IndexOf('/');
                        if (slash <= 0) throw new InvalidDataException("an entry outside the zip's top folder: " + name);
                        string t = name.Substring(0, slash);
                        if (top == null) top = t;
                        else if (t != top) throw new InvalidDataException("more than one top folder: " + top + ", " + t);
                        string rel = name.Substring(slash + 1);
                        if (rel.Length == 0 || name.EndsWith("/", StringComparison.Ordinal)) continue;   // a folder
                        string why = RefuseEntry(rel);
                        if (why != null) throw new InvalidDataException(why);
                        if (Inside(stage, rel) == null) throw new InvalidDataException("a path outside the folder: " + rel);
                        total += e.Length;
                        if (e.Length < 0 || total > maxBytes) throw new InvalidDataException("the zip unpacks to more than " + (maxBytes >> 20) + " MiB");
                        entries.Add(new KeyValuePair<string, ZipArchiveEntry>(rel, e));
                    }
                    if (!entries.Any(kv => string.Equals(kv.Key, "off-record-launcher.exe", StringComparison.OrdinalIgnoreCase))) throw new InvalidDataException("the zip has no launcher");
                    if (entries.Select(kv => kv.Key.ToLowerInvariant()).Distinct().Count() != entries.Count) throw new InvalidDataException("the zip names a file twice");
                    foreach (var kv in entries)
                    {
                        string to = Inside(stage, kv.Key);
                        Directory.CreateDirectory(Path.GetDirectoryName(to));
                        using (var src = kv.Value.Open())
                        using (var dst = new FileStream(to, FileMode.CreateNew, FileAccess.Write))
                        {
                            var buf = new byte[1 << 16];
                            long left = kv.Value.Length;
                            int n;
                            while ((n = src.Read(buf, 0, buf.Length)) > 0)
                            {
                                left -= n;
                                if (left < 0) throw new InvalidDataException("an entry larger than it says: " + kv.Key);
                                dst.Write(buf, 0, n);
                            }
                        }
                        written.Add(kv.Key);
                    }
                }
            }
            catch
            {
                try { Directory.Delete(stage, true); } catch { }
                throw;
            }
            return written;
        }

        // ---------------------------------------------------------------- apply and roll back

        /// The release installed in root: release.txt, else "0" (a copy from before the updater: older than any).
        public static string InstalledVersion(string root)
        {
            try
            {
                string f = Path.Combine(root, "release.txt");
                if (File.Exists(f)) { string v = ReleaseVersion.Clean(File.ReadAllText(f).Trim()); if (v != null) return v; }
            }
            catch { }
            return "0";
        }

        /// The files our last release installed (its SHA256SUMS.txt), relative with '/'.
        static List<string> OurFiles(string root)
        {
            var l = new List<string>();
            string f = Path.Combine(root, "SHA256SUMS.txt");
            if (!File.Exists(f)) return l;
            foreach (var line in File.ReadAllLines(f))
            {
                var m = Regex.Match(line, @"^[0-9a-f]{64}  (.+)$");
                if (m.Success && RefuseEntry(m.Groups[1].Value) == null) l.Add(m.Groups[1].Value);
            }
            return l;
        }

        /// Replaces the install's files with stage's. Old files go to <root>\updates\previous\ first (with a
        /// list of what was added), so Rollback can put them back. Files the last release installed that the new
        /// one no longer has are moved there too. Then started() runs (start the new launcher, wait for it); when
        /// it returns false, everything is rolled back. Returns null on success, else what happened.
        public static string Apply(string root, string stage, string fromVersion, string toVersion, Func<bool> started, Action<string> log)
        {
            root = Path.GetFullPath(root);
            string prev = Path.Combine(root, "updates", "previous");
            // The installed version is the stage's release.txt (written here when the zip has none).
            string stamp = Path.Combine(stage, "release.txt");
            if (!File.Exists(stamp)) File.WriteAllText(stamp, toVersion + "\n");
            var rels = new List<string>();
            foreach (var f in Directory.GetFiles(stage, "*", SearchOption.AllDirectories))
                rels.Add(f.Substring(Path.GetFullPath(stage).TrimEnd('\\').Length + 1).Replace('\\', '/'));
            foreach (var rel in rels) if (RefuseEntry(rel) != null || Inside(root, rel) == null) return "refused: " + RefuseEntry(rel);
            var newSet = new HashSet<string>(rels, StringComparer.OrdinalIgnoreCase);
            var gone = OurFiles(root).Where(r => !newSet.Contains(r) && File.Exists(Inside(root, r))).ToList();

            // Every file to be replaced must be free (a running game or launcher holds its exe).
            foreach (var rel in rels.Concat(gone))
            {
                string t = Inside(root, rel);
                if (!File.Exists(t)) continue;
                try { using (new FileStream(t, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { } }
                catch (IOException) { return "in use: " + rel + " (close the game and the launcher)"; }
                catch (UnauthorizedAccessException) { return "not writable: " + rel; }
            }

            if (Directory.Exists(prev)) Directory.Delete(prev, true);
            Directory.CreateDirectory(prev);
            var added = new List<string>();
            var moved = new List<string>();
            try
            {
                foreach (var rel in rels.Concat(gone))
                {
                    string t = Inside(root, rel);
                    if (File.Exists(t))
                    {
                        string b = Inside(prev, rel);
                        Directory.CreateDirectory(Path.GetDirectoryName(b));
                        File.Move(t, b);
                        moved.Add(rel);
                    }
                    else added.Add(rel);
                }
                File.WriteAllText(Path.Combine(prev, "rollback.txt"), "from " + fromVersion + "\nto " + toVersion + "\n" +
                    string.Concat(moved.Select(r => "old " + r + "\n")) + string.Concat(added.Select(r => "new " + r + "\n")));
                foreach (var rel in rels)
                {
                    string t = Inside(root, rel);
                    Directory.CreateDirectory(Path.GetDirectoryName(t));
                    File.Copy(Inside(stage, rel), t, false);
                }
            }
            catch (Exception e)
            {
                if (log != null) log("copy failed (" + e.Message + "): rolling back");
                string rb = Rollback(root);
                return "the files could not be replaced (" + e.Message + "); " + (rb ?? "the old version was put back");
            }
            bool ok;
            try { ok = started(); } catch (Exception e) { if (log != null) log("start failed: " + e.Message); ok = false; }
            if (ok) return null;
            string r2 = Rollback(root);
            return "the new launcher did not start; " + (r2 ?? "the old version was put back");
        }

        /// Puts back what updates\previous\ holds (after a failed update). Returns null when done, else the trouble.
        public static string Rollback(string root)
        {
            root = Path.GetFullPath(root);
            string prev = Path.Combine(root, "updates", "previous");
            string list = Path.Combine(prev, "rollback.txt");
            if (!File.Exists(list)) return "there is no previous version to go back to";
            var trouble = new List<string>();
            foreach (var line in File.ReadAllLines(list))
            {
                if (line.Length < 5) continue;
                string kind = line.Substring(0, 4), rel = line.Substring(4);
                if (kind != "old " && kind != "new ") continue;
                if (RefuseEntry(rel) != null) { trouble.Add("skipped " + rel); continue; }
                string t = Inside(root, rel);
                try
                {
                    if (File.Exists(t)) File.Delete(t);
                    if (kind == "old ")
                    {
                        Directory.CreateDirectory(Path.GetDirectoryName(t));
                        File.Copy(Inside(prev, rel), t, false);
                    }
                }
                catch (Exception e) { trouble.Add(rel + ": " + e.Message); }
            }
            return trouble.Count == 0 ? null : "some files could not be put back (" + string.Join("; ", trouble.Take(4)) + ")";
        }
    }
}
