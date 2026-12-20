// Off Record launcher: ini files read and written line by line, so that every comment, blank line,
// line ending and the file's encoding survive an edit; only the value of a changed key is rewritten.
// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;

namespace LarpLauncher
{
    sealed class IniFile
    {
        public readonly string FilePath;
        readonly List<string> lines = new List<string>();
        bool bom;

        static readonly Regex KeyLine = new Regex(@"^\s*([A-Za-z0-9_]+)\s*=", RegexOptions.Compiled);

        IniFile(string path) { FilePath = path; }

        public static IniFile Load(string path)
        {
            var f = new IniFile(path);
            if (!File.Exists(path)) return f;
            byte[] bytes = File.ReadAllBytes(path);
            int start = 0;
            if (bytes.Length >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF) { f.bom = true; start = 3; }
            string text = new UTF8Encoding(false).GetString(bytes, start, bytes.Length - start);
            // Each line keeps its own '\r' if it had one; joining with '\n' gives the file back byte for byte.
            f.lines.AddRange(text.Split('\n'));
            return f;
        }

        public bool Exists { get { return File.Exists(FilePath); } }
        public IList<string> Lines { get { return lines; } }

        public static string KeyOf(string line)
        {
            var m = KeyLine.Match(line);
            return m.Success ? m.Groups[1].Value : null;
        }

        /// The value of a `key = value` line: up to a `;` or `#` comment, trimmed.
        public static string ValueOf(string line)
        {
            int eq = line.IndexOf('=');
            string v = line.Substring(eq + 1);
            int c = v.IndexOfAny(new[] { ';', '#' });
            if (c >= 0) v = v.Substring(0, c);
            return v.Trim();
        }

        /// Takes a key's line out (a key at its default is left out of the file, as F10 does).
        public bool Remove(string key)
        {
            int i = Find(key);
            if (i < 0) return false;
            lines.RemoveAt(i);
            return true;
        }

        int Find(string key)
        {
            for (int i = 0; i < lines.Count; i++)
            {
                string k = KeyOf(lines[i]);
                if (k != null && string.Equals(k, key, StringComparison.OrdinalIgnoreCase)) return i;
            }
            return -1;
        }

        public string Get(string key)
        {
            int i = Find(key);
            return i < 0 ? null : ValueOf(lines[i]);
        }

        /// Puts `value` in place of the key's value, keeping the line's spacing, any trailing comment and
        /// its line ending. A key the file lacks is added at its end. True when the text changed.
        public bool Set(string key, string value)
        {
            int i = Find(key);
            if (i < 0)
            {
                string nl = lines.Count > 0 && lines[0].EndsWith("\r") ? "\r" : "";
                // The text ends with a line ending when its last piece is empty.
                if (lines.Count > 0 && lines[lines.Count - 1].Length == 0)
                {
                    lines.Insert(lines.Count - 1, key + " = " + value + nl);
                }
                else
                {
                    if (lines.Count > 0) lines[lines.Count - 1] = lines[lines.Count - 1].TrimEnd('\r') + nl;
                    lines.Add(key + " = " + value + nl);
                    lines.Add("");
                }
                return true;
            }
            string line = lines[i];
            string cr = line.EndsWith("\r") ? "\r" : "";
            string body = cr.Length > 0 ? line.Substring(0, line.Length - 1) : line;
            int eq = body.IndexOf('=');
            string after = body.Substring(eq + 1);
            int lead = 0;
            while (lead < after.Length && (after[lead] == ' ' || after[lead] == '\t')) lead++;
            int c = after.IndexOfAny(new[] { ';', '#' });
            string tail = "";
            string old = after.Substring(lead);
            if (c >= 0)
            {
                string valuePart = after.Substring(lead, c - lead);
                string trimmed = valuePart.TrimEnd();
                tail = valuePart.Substring(trimmed.Length) + after.Substring(c);
                old = trimmed;
            }
            else
            {
                old = old.TrimEnd();
                tail = after.Substring(lead + old.Length);
            }
            if (old == value) return false;
            string space = lead > 0 ? after.Substring(0, lead) : (value.Length > 0 ? " " : "");
            lines[i] = body.Substring(0, eq + 1) + space + value + tail + cr;
            return true;
        }

        public string Text { get { return string.Join("\n", lines); } }

        /// Writes the file whole through a temporary name, in its own encoding (UTF-8, with a BOM if it had one).
        public void Save()
        {
            var enc = new UTF8Encoding(bom);
            string tmp = FilePath + ".launcher-tmp";
            File.WriteAllText(tmp, Text, enc);
            if (File.Exists(FilePath)) File.Replace(tmp, FilePath, null);
            else File.Move(tmp, FilePath);
        }
    }

    /// One key with what its comment block says: the label and description (first line), the allowed
    /// values (the `Values:` line) and the rest (when it takes effect, the environment variable that wins).
    sealed class Spec
    {
        public string Key, Section, Label, About, Notes, Env;
        public readonly List<string> Values = new List<string>();
        public readonly List<string> Comment = new List<string>();
        public bool Free { get { return Values.Count == 0; } }
    }

    static class SpecParser
    {
        static readonly Regex Range = new Regex(@"^(-?\d+)\s+to\s+(-?\d+)$");
        static readonly Regex EnvRx = new Regex(@"(LARP_[A-Z0-9_]+) wins over it");

        /// Every key of the file in order, with the comment block right above it (lines starting with
        /// `;` or `#` up to the key, with no blank line between).
        public static List<Spec> Parse(IniFile ini)
        {
            var specs = new List<Spec>();
            var block = new List<string>();
            string section = "";
            foreach (string raw in ini.Lines)
            {
                string t = raw.Trim();
                if (t.Length == 0) { block.Clear(); continue; }
                if (t[0] == ';' || t[0] == '#') { block.Add(t.Substring(1).Trim()); continue; }
                if (t[0] == '[') { section = t.Trim('[', ']').Trim(); block.Clear(); continue; }
                string key = IniFile.KeyOf(raw);
                if (key == null) { block.Clear(); continue; }
                var s = new Spec { Key = key, Section = section };
                s.Comment.AddRange(block);
                Describe(s, block);
                specs.Add(s);
                block.Clear();
            }
            return specs;
        }

        static void Describe(Spec s, List<string> block)
        {
            var notes = new List<string>();
            for (int i = 0; i < block.Count; i++)
            {
                string line = block[i];
                if (line.StartsWith("Values:", StringComparison.OrdinalIgnoreCase))
                {
                    string rest = line.Substring(7).Trim();
                    string vals = rest, after = "";
                    int end = rest.IndexOf(". ", StringComparison.Ordinal);
                    if (end >= 0) { vals = rest.Substring(0, end); after = rest.Substring(end + 2).Trim(); }
                    else vals = rest.TrimEnd('.');
                    foreach (string v0 in vals.Split(','))
                    {
                        string v = v0.Trim();
                        if (v.Length == 0) continue;
                        var m = Range.Match(v);
                        if (m.Success)
                        {
                            int a = int.Parse(m.Groups[1].Value), b = int.Parse(m.Groups[2].Value);
                            for (int n = a; n <= b; n++) s.Values.Add(n.ToString());
                        }
                        else s.Values.Add(v);
                    }
                    if (after.Length > 0) notes.Add(after);
                }
                else if (i == 0 && s.Label == null && LooksLikeTitle(line))
                {
                    int dot = line.IndexOf(". ", StringComparison.Ordinal);
                    s.Label = line.Substring(0, dot);
                    s.About = line.Substring(dot + 2).Trim();
                }
                else notes.Add(line);
            }
            s.Notes = string.Join(" ", notes);
            var em = EnvRx.Match(s.Notes);
            if (em.Success) s.Env = em.Groups[1].Value;
            if (s.Label == null)
            {
                s.Label = Humanize(s.Key);
                if (s.About == null && notes.Count > 0) { s.About = s.Notes; s.Notes = ""; }
            }
        }

        // "Upscaler mode. Render size while ..." : a short name, a full stop, then the description.
        static bool LooksLikeTitle(string line)
        {
            int dot = line.IndexOf(". ", StringComparison.Ordinal);
            return dot > 0 && dot <= 48;
        }

        public static string Humanize(string key)
        {
            string s = key.Replace('_', ' ');
            return s.Length == 0 ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);
        }
    }
}
