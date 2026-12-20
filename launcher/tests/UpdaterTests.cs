// Tests of UpdateCore.cs (the updater's checks, unpack, apply and roll back), with no window and no network.
// Built and run by tests\updater-tests.ps1. Exit code 0 when every test passes.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Numerics;
using System.Security.Cryptography;
using System.Text;

namespace LarpLauncher
{
    static class UpdaterTests
    {
        static int failed, passed;
        static string tmp;

        static void Check(bool ok, string what)
        {
            if (ok) { passed++; Console.WriteLine("ok    " + what); }
            else { failed++; Console.WriteLine("FAIL  " + what); }
        }

        static byte[] Hex(string h) { return Enumerable.Range(0, h.Length / 2).Select(i => Convert.ToByte(h.Substring(i * 2, 2), 16)).ToArray(); }
        static string HexOf(byte[] b) { return BitConverter.ToString(b).Replace("-", "").ToLowerInvariant(); }

        /// RFC 8032 signing, for the tests only (the launcher only verifies).
        static byte[] PublicOf(byte[] seed) { return Ed25519.Compress(Ed25519.Mul(Clamp(seed), Ed25519.Base)); }
        static BigInteger Clamp(byte[] seed)
        {
            var h = SHA512.Create().ComputeHash(seed);
            h[0] &= 248; h[31] &= 127; h[31] |= 64;
            return Ed25519.FromLE(h, 0, 32);
        }
        static byte[] Sign(byte[] seed, byte[] msg)
        {
            var sha = SHA512.Create();
            var h = sha.ComputeHash(seed);
            var a = Clamp(seed);
            var pub = Ed25519.Compress(Ed25519.Mul(a, Ed25519.Base));
            var r = Ed25519.FromLE(sha.ComputeHash(h.Skip(32).Concat(msg).ToArray()), 0, 64) % Ed25519.Order;
            var R = Ed25519.Compress(Ed25519.Mul(r, Ed25519.Base));
            var k = Ed25519.FromLE(sha.ComputeHash(R.Concat(pub).Concat(msg).ToArray()), 0, 64) % Ed25519.Order;
            var s = (r + k * a) % Ed25519.Order;
            return R.Concat(Ed25519.ToLE(s, 32)).ToArray();
        }

        static string Statement(string version, string file, long size, string sha)
        {
            return "off-record-update 1\nversion " + version + "\nfile " + file + "\nsize " + size + "\nsha256 " + sha + "\n";
        }
        static string SigFile(byte[] seed, string statement)
        {
            return statement + "signature " + Convert.ToBase64String(Sign(seed, Encoding.UTF8.GetBytes(statement))) + "\n";
        }

        static string MakeZip(string name, IEnumerable<KeyValuePair<string, string>> entries)
        {
            string path = Path.Combine(tmp, name);
            if (File.Exists(path)) File.Delete(path);
            using (var z = ZipFile.Open(path, ZipArchiveMode.Create))
                foreach (var e in entries)
                    using (var w = new StreamWriter(z.CreateEntry(e.Key).Open())) w.Write(e.Value);
            return path;
        }
        static KeyValuePair<string, string> E(string k, string v) { return new KeyValuePair<string, string>(k, v); }

        static bool Throws(Action a, string contains)
        {
            try { a(); return false; }
            catch (Exception e) { return contains == null || e.Message.IndexOf(contains, StringComparison.OrdinalIgnoreCase) >= 0; }
        }

        static string Tree(string dir)
        {
            if (!Directory.Exists(dir)) return "";
            var sb = new StringBuilder();
            foreach (var f in Directory.GetFiles(dir, "*", SearchOption.AllDirectories).OrderBy(x => x, StringComparer.OrdinalIgnoreCase))
                sb.Append(f.Substring(dir.Length + 1)).Append('=').Append(UpdateCore.Sha256Of(f)).Append('\n');
            return sb.ToString();
        }

        static int Main(string[] args)
        {
            tmp = Path.Combine(Path.GetTempPath(), "or-updater-tests-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(tmp);
            try { Run(args); }
            catch (Exception e) { failed++; Console.WriteLine("FAIL  unexpected: " + e); }
            finally { try { Directory.Delete(tmp, true); } catch { } }
            Console.WriteLine(passed + " passed, " + failed + " failed");
            return failed == 0 ? 0 : 1;
        }

        static void Run(string[] args)
        {
            // ---- versions
            Check(ReleaseVersion.Compare("0.1.0", "0.1.1") < 0, "0.1.0 < 0.1.1");
            Check(ReleaseVersion.Compare("0.2.0", "0.10.0") < 0, "0.2.0 < 0.10.0 (numbers, not text)");
            Check(ReleaseVersion.Compare("v0.2.0", "0.2.0") == 0, "v0.2.0 == 0.2.0");
            Check(ReleaseVersion.Compare("1.0", "1.0.0") == 0, "1.0 == 1.0.0");
            Check(ReleaseVersion.Compare("0.2.0-test1", "0.2.0") < 0, "0.2.0-test1 < 0.2.0");
            Check(ReleaseVersion.Compare("0.2.0-test2", "0.2.0-test1") > 0, "0.2.0-test2 > 0.2.0-test1");
            Check(ReleaseVersion.Compare("0", "0.1.0") < 0, "no release.txt (0) < 0.1.0");
            Check(Throws(() => ReleaseVersion.Compare("latest", "0.1.0"), null), "a malformed version throws");
            Check(ReleaseVersion.Clean("2026.12.20-0600") != null && ReleaseVersion.Clean("../1") == null, "Clean accepts versions, refuses paths");

            // ---- Ed25519: RFC 8032 test 1, our signer against it, tampering
            var seed1 = Hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
            var pub1 = Hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
            var sig1 = Hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b");
            Check(HexOf(PublicOf(seed1)) == HexOf(pub1), "RFC 8032 test 1: public key from the seed");
            Check(HexOf(Sign(seed1, new byte[0])) == HexOf(sig1), "RFC 8032 test 1: signature");
            Check(Ed25519.Verify(pub1, new byte[0], sig1), "RFC 8032 test 1 verifies");
            Check(!Ed25519.Verify(pub1, new byte[] { 0 }, sig1), "another message fails");
            var bad = (byte[])sig1.Clone(); bad[5] ^= 1;
            Check(!Ed25519.Verify(pub1, new byte[0], bad), "a flipped bit in R fails");
            bad = (byte[])sig1.Clone(); bad[40] ^= 1;
            Check(!Ed25519.Verify(pub1, new byte[0], bad), "a flipped bit in S fails");
            bad = (byte[])sig1.Clone();
            var sPlusL = Ed25519.ToLE(Ed25519.FromLE(sig1, 32, 32) + Ed25519.Order, 32);
            Array.Copy(sPlusL, 0, bad, 32, 32);
            Check(!Ed25519.Verify(pub1, new byte[0], bad), "S + L (malleated) fails");
            var seed2 = new byte[32]; new Random(7).NextBytes(seed2);
            var msg = Encoding.UTF8.GetBytes("off-record-update 1\n");
            Check(Ed25519.Verify(PublicOf(seed2), msg, Sign(seed2, msg)), "a random key signs and verifies");
            Check(!Ed25519.Verify(pub1, msg, Sign(seed2, msg)), "another key's signature fails");

            // OpenSSL's signature (made by updater-tests.ps1 with the RFC seed) verifies here.
            if (args.Length >= 2 && File.Exists(args[0]))
            {
                var m = File.ReadAllBytes(args[0]);
                var s = Convert.FromBase64String(File.ReadAllText(args[1]).Trim());
                Check(Ed25519.Verify(pub1, m, s), "OpenSSL's Ed25519 signature verifies");
                Check(HexOf(Sign(seed1, m)) == HexOf(s), "our test signer matches OpenSSL byte for byte");
            }
            else Console.WriteLine("skip  OpenSSL interop (no fixture)");
            Check(Convert.FromBase64String(UpdateCore.ReleaseKey).Length == 32, "the release key is 32 bytes");

            // ---- the download checks
            var good = MakeZip("OffRecord-0.2.0.zip", new[] { E("OffRecord-0.2.0/off-record-launcher.exe", "launcher B"), E("OffRecord-0.2.0/bin/off-record.exe", "layer B") });
            string sha = UpdateCore.Sha256Of(good);
            long size = new FileInfo(good).Length;
            var pub2 = PublicOf(seed2);
            var st = UpdateStatement.Parse(SigFile(seed2, Statement("0.2.0", "OffRecord-0.2.0.zip", size, sha)));
            Check(UpdateCore.CheckDownload(st, pub2, good, "OffRecord-0.2.0.zip", "0.2.0", "0.1.0") == null, "a good signed download passes");
            Check(UpdateCore.CheckDownload(st, pub1, good, "OffRecord-0.2.0.zip", "0.2.0", "0.1.0") != null, "refused: wrong key");
            Check((UpdateCore.CheckDownload(st, pub2, good, "OffRecord-0.2.0.zip", "0.2.0", "0.2.0") ?? "").Contains("not newer"), "refused: same version");
            Check((UpdateCore.CheckDownload(st, pub2, good, "OffRecord-0.2.0.zip", "0.2.0", "0.3.0") ?? "").Contains("not newer"), "refused: downgrade");
            Check(UpdateCore.CheckDownload(st, pub2, good, "OffRecord-0.2.0.zip", "0.3.0", "0.1.0") != null, "refused: statement for another version than the release's");
            Check(UpdateCore.CheckDownload(st, pub2, good, "OffRecord-0.3.0.zip", "0.2.0", "0.1.0") != null, "refused: statement for another zip");
            var tampered = Path.Combine(tmp, "OffRecord-0.2.0-t.zip");
            var bytes = File.ReadAllBytes(good); bytes[bytes.Length / 2] ^= 0x20; File.WriteAllBytes(tampered, bytes);
            Check((UpdateCore.CheckDownload(st, pub2, tampered, "OffRecord-0.2.0.zip", "0.2.0", "0.1.0") ?? "").Contains("SHA-256"), "refused: tampered zip (one byte)");
            File.WriteAllBytes(tampered, File.ReadAllBytes(good).Concat(new byte[] { 0 }).ToArray());
            Check((UpdateCore.CheckDownload(st, pub2, tampered, "OffRecord-0.2.0.zip", "0.2.0", "0.1.0") ?? "").Contains("bytes"), "refused: zip with a byte added");
            var forged = SigFile(seed2, Statement("0.2.0", "OffRecord-0.2.0.zip", size, sha)).Replace("version 0.2.0", "version 9.9.9");
            var stf = UpdateStatement.Parse(forged);
            Check(UpdateCore.CheckDownload(stf, pub2, good, "OffRecord-0.2.0.zip", "9.9.9", "0.1.0") != null, "refused: statement edited after signing");
            Check(Throws(() => UpdateStatement.Parse("off-record-update 1\nversion 0.2.0\n"), "signature"), "refused: statement with no signature");
            Check(Throws(() => UpdateStatement.Parse(SigFile(seed2, Statement("0.2.0", "../x.zip", size, sha))), null), "refused: statement naming a path");

            // ---- unpack: zip-slip and files that are not ours
            string stage = Path.Combine(tmp, "stage");
            var outside = Path.Combine(tmp, "evil.txt");
            var cases = new[]
            {
                new[] { "OffRecord-0.2.0/../evil.txt", "zip-slip ../" },
                new[] { "OffRecord-0.2.0/bin/../../evil.txt", "zip-slip bin/../../" },
                new[] { "OffRecord-0.2.0/C:/evil.txt", "drive path" },
                new[] { "OffRecord-0.2.0//evil.txt", "empty segment (absolute)" },
                new[] { "OffRecord-0.2.0/bin\\..\\..\\evil.txt", "backslashes" },
                new[] { "OffRecord-0.2.0/bin/x.exe:evil", "alternate data stream" },
                new[] { "evil.txt", "entry outside the top folder" },
                new[] { "Other/bin/x.dll", "a second top folder" },
                new[] { "OffRecord-0.2.0/options.ini", "a player file (options.ini)" },
                new[] { "OffRecord-0.2.0/bindings.ini", "a player file (bindings.ini)" },
                new[] { "OffRecord-0.2.0/data/7952987A/settings.ini", "a player file (data\\)" },
                new[] { "OffRecord-0.2.0/mods/x.txt", "mods\\" },
                new[] { "OffRecord-0.2.0/cache/x.bin", "cache\\" },
                new[] { "OffRecord-0.2.0/bin/dlss/nvngx_other.dll", "a DLSS file the release does not ship" },
                new[] { "OffRecord-0.2.0/game.rpf", "game data" },
                new[] { "OffRecord-0.2.0/random.exe", "an unknown top-level file" },
            };
            foreach (var c in cases)
            {
                var z = MakeZip("case.zip", new[] { E("OffRecord-0.2.0/off-record-launcher.exe", "B"), E(c[0], "x") });
                bool refused = Throws(() => UpdateCore.Unpack(z, stage, 1 << 30), null);
                Check(refused && !File.Exists(outside) && !Directory.Exists(stage), "unpack refuses " + c[1] + ", nothing written");
            }
            var nolauncher = MakeZip("case.zip", new[] { E("OffRecord-0.2.0/bin/off-record.exe", "B") });
            Check(Throws(() => UpdateCore.Unpack(nolauncher, stage, 1 << 30), "no launcher"), "unpack refuses a zip with no launcher");
            var big = MakeZip("case.zip", new[] { E("OffRecord-0.2.0/off-record-launcher.exe", new string('x', 5000)) });
            Check(Throws(() => UpdateCore.Unpack(big, stage, 1000), "MiB"), "unpack refuses a zip larger than the limit");
            var written = UpdateCore.Unpack(good, stage, 1 << 30);
            Check(written.Count == 2 && File.ReadAllText(Path.Combine(stage, "bin", "off-record.exe")) == "layer B", "a good zip unpacks without its top folder");

            // ---- apply, keep the old version, roll back
            string root = Path.Combine(tmp, "install");
            Action<string, string> put = (rel, text) => { var p = Path.Combine(root, rel); Directory.CreateDirectory(Path.GetDirectoryName(p)); File.WriteAllText(p, text); };
            put("off-record-launcher.exe", "launcher A");
            put("bin\\off-record.exe", "layer A");
            put("bin\\shader-replace\\old.pixel.dxil", "dropped in B");
            put("release.txt", "0.1.0\n");
            put("SHA256SUMS.txt", string.Join("\n", new[] { "off-record-launcher.exe", "bin/off-record.exe", "bin/shader-replace/old.pixel.dxil" }.Select(r => new string('0', 64) + "  " + r)) + "\n");
            put("options.ini", "player options");
            put("bindings.ini", "player keys");
            put("data\\7952987A\\settings.ini", "player settings");
            put("mods\\pack\\a.txt", "player mod");
            put("cache\\pipelines.bin", "player cache");
            string players = string.Join("|", new[] { "options.ini", "bindings.ini", "data\\7952987A\\settings.ini", "mods\\pack\\a.txt", "cache\\pipelines.bin" }.Select(r => UpdateCore.Sha256Of(Path.Combine(root, r))));
            string before = Tree(root);
            Check(UpdateCore.InstalledVersion(root) == "0.1.0", "installed version from release.txt");

            UpdateCore.Unpack(good, stage, 1 << 30);
            string r1 = UpdateCore.Apply(root, stage, "0.1.0", "0.2.0", () => true, Console.WriteLine);
            Check(r1 == null, "apply succeeds (" + (r1 ?? "ok") + ")");
            Check(File.ReadAllText(Path.Combine(root, "off-record-launcher.exe")) == "launcher B" && File.ReadAllText(Path.Combine(root, "bin\\off-record.exe")) == "layer B", "the new files are in place");
            Check(UpdateCore.InstalledVersion(root) == "0.2.0", "release.txt says 0.2.0");
            Check(!File.Exists(Path.Combine(root, "bin\\shader-replace\\old.pixel.dxil")), "a file the new release dropped is moved out");
            Check(File.ReadAllText(Path.Combine(root, "updates\\previous\\off-record-launcher.exe")) == "launcher A", "the old launcher is kept in updates\\previous");
            string playersAfter = string.Join("|", new[] { "options.ini", "bindings.ini", "data\\7952987A\\settings.ini", "mods\\pack\\a.txt", "cache\\pipelines.bin" }.Select(r => UpdateCore.Sha256Of(Path.Combine(root, r))));
            Check(players == playersAfter, "player files untouched by the update");

            string rb = UpdateCore.Rollback(root);
            string afterRb = Tree(root);
            Func<string, string> noUpdates = t => string.Join("\n", t.Split('\n').Where(l => !l.StartsWith("updates\\", StringComparison.OrdinalIgnoreCase)));
            Check(rb == null && noUpdates(afterRb) == noUpdates(before), "roll back restores the old install exactly (" + (rb ?? "ok") + ")");

            // A new launcher that does not start: rolled back by Apply itself.
            UpdateCore.Unpack(good, stage, 1 << 30);
            string r2 = UpdateCore.Apply(root, stage, "0.1.0", "0.2.0", () => false, Console.WriteLine);
            Check(r2 != null && r2.Contains("did not start") && noUpdates(Tree(root)) == noUpdates(before), "a launcher that fails to start is rolled back (" + (r2 ?? "no message") + ")");
            UpdateCore.Unpack(good, stage, 1 << 30);
            string r3 = UpdateCore.Apply(root, stage, "0.1.0", "0.2.0", () => { throw new InvalidOperationException("boom"); }, Console.WriteLine);
            Check(r3 != null && noUpdates(Tree(root)) == noUpdates(before), "a start that throws is rolled back");

            // A file in use (the game running): nothing changes.
            UpdateCore.Unpack(good, stage, 1 << 30);
            using (new FileStream(Path.Combine(root, "bin\\off-record.exe"), FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                string r4 = UpdateCore.Apply(root, stage, "0.1.0", "0.2.0", () => true, Console.WriteLine);
                Check(r4 != null && r4.Contains("in use") && noUpdates(Tree(root)) == noUpdates(before), "a file in use stops the update before anything moves");
            }
            Check(players == string.Join("|", new[] { "options.ini", "bindings.ini", "data\\7952987A\\settings.ini", "mods\\pack\\a.txt", "cache\\pipelines.bin" }.Select(r => UpdateCore.Sha256Of(Path.Combine(root, r)))), "player files untouched after every case");

            // ---- the GitHub release JSON
            var json = "{\"tag_name\":\"v0.2.0\",\"name\":\"Off Record 0.2.0\",\"draft\":false,\"prerelease\":false,\"body\":\"## Fixes\\r\\n- **Faster** start\\r\\n- [notes](https://x)\",\"assets\":[" +
                "{\"name\":\"OffRecord-0.2.0.zip\",\"size\":123,\"browser_download_url\":\"https://github.com/a/b/releases/download/v0.2.0/OffRecord-0.2.0.zip\"}," +
                "{\"name\":\"OffRecord-0.2.0.zip.sig\",\"size\":300,\"browser_download_url\":\"https://github.com/a/b/releases/download/v0.2.0/OffRecord-0.2.0.zip.sig\"}]}";
            var ri = ReleaseInfo.Parse(json);
            Check(ri.Version == "0.2.0" && ri.ZipSize == 123 && ri.ZipUrl.EndsWith("OffRecord-0.2.0.zip") && ri.SigUrl.EndsWith(".sig"), "release JSON: version and both assets");
            Check(ri.PlainNotes(10) == "Fixes\n•  Faster start\n•  notes", "release notes as plain text");
            Check(Throws(() => ReleaseInfo.Parse(json.Replace("\"prerelease\":false", "\"prerelease\":true")), "pre-release"), "a pre-release is not offered");
            Check(ReleaseInfo.Parse(json.Replace("OffRecord-0.2.0.zip.sig", "other.sig")).SigUrl == null, "a release without its .sig has no signature URL");
        }
    }
}
