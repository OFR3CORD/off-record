// Off Record launcher: backups of the game's saves. larp keeps only the newest save (the title's one slot per
// profile, data\<title>\saves\), so the launcher copies that folder before each Play, before each update and
// before a Restore, into backups\saves\<time>-<why>\, and keeps the newest five (at most 2 GB in all). A copy
// that would hold the same files as the newest backup is not made again. Restore asks first, backs up what is
// there now, and only runs while the game is closed. The copy that is asked for is never cleared away for that.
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
    sealed partial class MainWindow
    {
        const int SaveBackupsKept = 5;
        const long SaveBackupsCap = 2L << 30;      // all backups together
        const long SaveBackupMax = 500L << 20;     // one backup; a bigger saves folder is not copied (and said so)
        static readonly Regex BackupName = new Regex(@"^(\d{8}-\d{6})-([a-z-]+)$", RegexOptions.Compiled);

        string SavesDir { get { return Path.Combine(root, "data", TitleId(), "saves"); } }
        string SaveBackupsDir { get { return Path.Combine(root, "backups", "saves"); } }

        sealed class SaveBackup
        {
            public string Dir, Why;
            public bool Unsteady;   // a program wrote to the saves all the while: the copy may be mixed of two moments
            public DateTime When;
            public long Size;
            public int Files;
        }

        static long DirSize(string dir, out int files)
        {
            long n = 0; files = 0;
            foreach (var f in new DirectoryInfo(dir).EnumerateFiles("*", SearchOption.AllDirectories)) { n += f.Length; files++; }
            return n;
        }

        /// What a folder holds, to tell a copy that would change nothing: each file's path, size and time.
        static string Signature(string dir)
        {
            var sb = new StringBuilder();
            foreach (var f in new DirectoryInfo(dir).EnumerateFiles("*", SearchOption.AllDirectories).OrderBy(f => f.FullName, StringComparer.OrdinalIgnoreCase))
                sb.Append(f.FullName.Substring(dir.Length)).Append('|').Append(f.Length).Append('|').Append(f.LastWriteTimeUtc.Ticks).Append('\n');
            return sb.ToString();
        }

        List<SaveBackup> SaveBackups()
        {
            var list = new List<SaveBackup>();
            try
            {
                if (!Directory.Exists(SaveBackupsDir)) return list;
                foreach (var d in new DirectoryInfo(SaveBackupsDir).GetDirectories())
                {
                    var m = BackupName.Match(d.Name);
                    if (!m.Success) continue;
                    DateTime when;
                    if (!DateTime.TryParseExact(m.Groups[1].Value, "yyyyMMdd-HHmmss", CultureInfo.InvariantCulture, DateTimeStyles.None, out when)) continue;
                    int files;
                    long size;
                    try { size = DirSize(Path.Combine(d.FullName, "saves"), out files); }
                    catch { continue; }     // one that cannot be read hides none of the others
                    list.Add(new SaveBackup { Dir = d.FullName, Why = m.Groups[2].Value.Replace(Mixed, ""), Unsteady = m.Groups[2].Value.EndsWith(Mixed, StringComparison.Ordinal), When = when, Size = size, Files = files });
                }
            }
            catch { }
            return list.OrderByDescending(b => b.When).ToList();
        }

        const string NotBackedUp = "Saves not backed up: ";
        const string Mixed = "-mixed";      // ends the name of a copy that did not come out the same three times
        const int MixedKept = 1;

        /// Whether BackupSaves' words speak of a copy that stands (or of nothing to copy): the only ones with a tick.
        static bool GoodCopy(string said) { return said == null || said.StartsWith("Saves backed up (", StringComparison.Ordinal); }

        /// Copies the saves folder; returns what was done, for the status line (null: nothing to say).
        string BackupSaves(string why, bool force)
        {
            string tmp = null;
            RecoverSaves();
            try
            {
                if (!Directory.Exists(SavesDir)) return null;
                int files;
                long size = DirSize(SavesDir, out files);
                if (files == 0) return null;
                if (size > SaveBackupMax) return NotBackedUp + "the folder is " + Size(size) + ", more than the " + Size(SaveBackupMax) + " a backup may take.";
                string sig = Signature(SavesDir);
                var newest = SaveBackups().FirstOrDefault(b => !b.Unsteady);
                if (!force && newest != null)
                {
                    try { if (Signature(Path.Combine(newest.Dir, "saves")) == sig) return null; } catch { }
                }
                string name = DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + "-" + why;
                string dest = Path.Combine(SaveBackupsDir, name);
                while (Directory.Exists(dest) || Directory.Exists(dest + Mixed))      // two within a second: the name says when, so this one waits
                {
                    System.Threading.Thread.Sleep(200);
                    name = DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + "-" + why;
                    dest = Path.Combine(SaveBackupsDir, name);
                }
                tmp = dest + ".part";
                if (Directory.Exists(tmp)) Directory.Delete(tmp, true);
                // Copied as it was? The game is closed, so nothing should write meanwhile. When something does, it is copied again,
                // and at last kept as it came out, marked and apart from the good ones: better than none. Only a restore, which replaces the saves, insists on more.
                bool mixed = false;
                var until = DateTime.UtcNow.AddSeconds(3);
                for (int i = 1; ; i++)
                {
                    bool last = i >= 3 && DateTime.UtcNow >= until;
                    string into = Path.Combine(tmp, "saves");
                    try
                    {
                        if (Directory.Exists(into)) Directory.Delete(into, true);
                        CopyDir(SavesDir, into);
                        if (SameAndStill(SavesDir, into)) break;
                    }
                    catch (IOException e) { if (last || !Passing(e)) throw; }
                    if (last)
                    {
                        if (why == "before-restore") throw new IOException("something writes to them just now");
                        if (Directory.GetFiles(into, "*", SearchOption.AllDirectories).Length < files) throw new IOException("the copy is not complete");
                        mixed = true;
                        break;
                    }
                    System.Threading.Thread.Sleep(300);
                }
                File.WriteAllText(Path.Combine(tmp, "backup.txt"), "Backup of " + SavesDir + "\r\nwhy = " + why + "\r\ntime = " + DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + "\r\nfiles = " + files + "\r\nbytes = " + size + "\r\n");
                if (mixed) { name += Mixed; dest += Mixed; }
                Directory.Move(tmp, dest);
                PruneSaveBackups();
                return (mixed ? "The newest copy of your saves may be incomplete: another program was writing to them all the while. The good copies stay in the list." : "Saves backed up (" + Size(size) + ").");
            }
            catch (Exception e)
            {
                if (tmp != null) Gone(tmp);
                return NotBackedUp + e.Message;
            }
        }

        /// A copy goes as a whole or not at all: first out of the list (that name is none of a copy), then off the disk. One that a
        /// program holds open stays, whole, until the next time.
        static void ClearAway(string dir)
        {
            string gone = dir + ".gone";
            try
            {
                if (Directory.Exists(gone)) Directory.Delete(gone, true);
                Directory.Move(dir, gone);
            }
            catch { return; }
            try { Directory.Delete(gone, true); } catch { }
        }

        /// While somebody goes back to a copy, none is cleared away: the oldest may be the one he wants.
        bool keepAllCopies;

        /// kept: copies that stay whatever their age, and do not count.
        void PruneSaveBackups(params string[] kept)
        {
            if (keepAllCopies) return;
            try { if (Directory.Exists(SaveBackupsDir)) foreach (string d in Directory.GetDirectories(SaveBackupsDir, "*.gone")) try { Directory.Delete(d, true); } catch { } } catch { }
            foreach (var old in SaveBackups().Where(b => b.Unsteady && !kept.Contains(b.Dir, StringComparer.OrdinalIgnoreCase)).Skip(MixedKept)) ClearAway(old.Dir);     // apart, so they push no good one out
            var all = SaveBackups().Where(b => !b.Unsteady && !kept.Contains(b.Dir, StringComparer.OrdinalIgnoreCase)).ToList();
            long sum = 0;
            for (int i = 0; i < all.Count; i++)
            {
                sum += all[i].Size;
                if (i >= SaveBackupsKept || (i > 0 && sum > SaveBackupsCap))
                    ClearAway(all[i].Dir);
            }
        }

        /// Tests (--full-after <n>): the disk is full in the middle of file n+1 that is copied, and stays so. -1: never.
        internal static int FullAfter = -1;

        /// To read, also while another program has it open for writing, as Windows' own copy does.
        static FileStream Open(string file) { return new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete, 1 << 16); }

        static int Fill(Stream s, byte[] b)
        {
            int n = 0, r;
            while (n < b.Length && (r = s.Read(b, n, b.Length - n)) > 0) n += r;
            return n;
        }

        static void CopyFile(string from, string to)
        {
            using (var i = Open(from))
            using (var o = new FileStream(to, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16))
            {
                if (FullAfter == 0)
                {
                    var half = new byte[i.Length / 2];
                    o.Write(half, 0, i.Read(half, 0, half.Length));
                    throw new IOException("There is not enough space on the disk.");
                }
                if (FullAfter > 0) FullAfter--;
                i.CopyTo(o);
                o.Flush(true);      // on the disk before anything depends on it
            }
            File.SetLastWriteTimeUtc(to, File.GetLastWriteTimeUtc(from));
        }

        static void CopyDir(string from, string to)
        {
            Directory.CreateDirectory(to);
            foreach (string d in Directory.GetDirectories(from, "*", SearchOption.AllDirectories))
                Directory.CreateDirectory(Path.Combine(to, d.Substring(from.Length).TrimStart('\\')));
            foreach (string f in Directory.GetFiles(from, "*", SearchOption.AllDirectories))
                CopyFile(f, Path.Combine(to, f.Substring(from.Length).TrimStart('\\')));
        }

        /// Whether two folders hold the same files, byte for byte.
        static bool SameFiles(string a, string b)
        {
            Func<string, List<string>> names = d => Directory.GetFiles(d, "*", SearchOption.AllDirectories).Select(f => f.Substring(d.Length).TrimStart('\\')).OrderBy(f => f, StringComparer.OrdinalIgnoreCase).ToList();
            var x = names(a);
            if (!x.SequenceEqual(names(b), StringComparer.OrdinalIgnoreCase)) return false;
            byte[] p = new byte[1 << 16], q = new byte[1 << 16];
            foreach (string f in x)
                using (var i = Open(Path.Combine(a, f)))
                using (var j = Open(Path.Combine(b, f)))
                    while (true)
                    {
                        int n = Fill(i, p);
                        if (n != Fill(j, q)) return false;
                        for (int k = 0; k < n; k++) if (p[k] != q[k]) return false;
                        if (n < p.Length) break;
                    }
            return true;
        }

        /// As SameFiles, and while it is compared no program has one of a's files open for writing: a save that is half written looks
        /// the same for the moment too.
        static bool SameAndStill(string a, string b)
        {
            var held = new List<FileStream>();
            try
            {
                foreach (string f in Directory.GetFiles(a, "*", SearchOption.AllDirectories))
                    held.Add(new FileStream(f, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete));
                return SameFiles(a, b);
            }
            catch (IOException) { return false; }
            finally { foreach (var h in held) h.Dispose(); }
        }

        /// A file that another program holds, or that has just got another name (145: a folder that is not empty yet): it may be over in a moment.
        static bool Passing(IOException e)
        {
            int c = e.HResult & 0xFFFF;
            return c == 32 || c == 33 || c == 145 || e is FileNotFoundException || e is DirectoryNotFoundException;
        }

        /// A folder of the launcher's own that has done its work. One that cannot be deleted is at least no "saves" any more.
        static void Gone(string dir)
        {
            try { if (Directory.Exists(dir)) Directory.Delete(dir, true); } catch { }
            try { if (Directory.Exists(dir)) Directory.Move(dir, dir + ".leftover"); } catch { }
        }

        /// The launcher was ended in the middle of a restore. Between its two renames: the saves lie beside their place, and go back to
        /// it. Before them: the copy that was to come in goes.
        void RecoverSaves()
        {
            try
            {
                if (keepAllCopies) return;      // one is under way
                string parent = Path.GetDirectoryName(SavesDir);
                if (Directory.Exists(parent)) foreach (string d in Directory.GetDirectories(parent, Path.GetFileName(SavesDir) + ".new-*")) Gone(d);
                if (Directory.Exists(SavesDir) || !Directory.Exists(parent) || IsGameRunning() || launching) return;
                string name = Path.GetFileName(SavesDir);
                var aside = Directory.GetDirectories(parent).Where(d => Regex.IsMatch(Path.GetFileName(d), "^" + name + @"\.(old|restoring)-[\d-]+$")).OrderByDescending(d => new DirectoryInfo(d).LastWriteTimeUtc).FirstOrDefault();
                if (aside != null) Directory.Move(aside, SavesDir);
            }
            catch { }
        }

        void RestoreSaves(SaveBackup b)
        {
            if (IsGameRunning() || launching) { SetStatus("Close the game first: saves are restored only while it is closed.", "warn"); return; }
            var r = opts.RestoreResult != null ? MessageBoxResult.Yes : MessageBox.Show(this,
                "Replace the game's saves with the backup from " + b.When.ToString("d MMM yyyy, HH:mm", CultureInfo.InvariantCulture) + " (" + WhyText(b.Why) + ", " + b.Files + " files, " + Size(b.Size) + ")?\n\n" +
                "The saves there now are backed up first, so you can go back to them from this list.",
                "Restore saves", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No);
            if (r != MessageBoxResult.Yes) return;
            bool ok;
            string said = PutBack(b, out ok);
            SetStatus(said, ok ? "ok" : "bad");
            FillSaveBackups();
        }

        /// The chosen copy in the place of the saves; returns what the player reads. Until the last step both are as they were:
        /// first the chosen copy is laid beside the saves, whole and compared; then the present saves are backed up, and no copy
        /// is cleared away for that; then two folders change their names. Only after that the list is thinned, and the chosen
        /// copy stays in it.
        string PutBack(SaveBackup b, out bool ok)
        {
            ok = false;
            const string AsBefore = "Your saves are as they were. ";
            string src = Path.Combine(b.Dir, "saves"), stamp = DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture);
            string fresh = SavesDir + ".new-" + stamp, aside = SavesDir + ".old-" + stamp;
            try
            {
                if (!Directory.Exists(src) || !Directory.EnumerateFiles(src, "*", SearchOption.AllDirectories).Any()) throw new IOException("it holds no saves");
                Gone(fresh);
                CopyDir(src, fresh);
                if (!SameFiles(src, fresh)) throw new IOException("the copy did not come out the same");
            }
            catch (Exception e)
            {
                Gone(fresh);
                return AsBefore + "This backup could not be put back: " + Sentence(e.Message);
            }
            string before = null, twin = null;
            try
            {
                // One of the copies holds these very saves already (a second try, say): another would only push an old one out.
                if (Directory.Exists(SavesDir)) twin = SaveBackups().Where(c => !c.Unsteady && Signature(Path.Combine(c.Dir, "saves")) == Signature(SavesDir) && SameFiles(Path.Combine(c.Dir, "saves"), SavesDir)).Select(c => c.Dir).FirstOrDefault();
            }
            catch { }
            if (twin == null)
            {
                keepAllCopies = true;
                try { before = BackupSaves("before-restore", true); }
                finally { keepAllCopies = false; }
            }
            if (before != null && before.StartsWith(NotBackedUp, StringComparison.Ordinal))
            {
                Gone(fresh);
                return AsBefore + "They could not be backed up first, so nothing was put back: " + Sentence(before.Substring(NotBackedUp.Length));
            }
            bool moved = false;
            try
            {
                if (Directory.Exists(SavesDir)) { Directory.Move(SavesDir, aside); moved = true; }
                Directory.Move(fresh, SavesDir);
            }
            catch (Exception e)
            {
                try { if (moved && !Directory.Exists(SavesDir)) { Directory.Move(aside, SavesDir); moved = false; } } catch { }
                Gone(fresh);
                return (moved ? "Not restored, and your saves lie in " + aside + " now (the newest backup holds them too). " : AsBefore) + "The backup could not be put in their place: " + Sentence(e.Message);
            }
            if (moved) Gone(aside);
            PruneSaveBackups(b.Dir, twin);
            ok = true;
            return "Saves restored from " + b.When.ToString("d MMM, HH:mm", CultureInfo.InvariantCulture) + ". " + (before != null ? "What was there before is the newest backup." : twin != null ? "What was there before is in the list already (" + Path.GetFileName(twin) + ")." : "There were no saves before.");
        }

        static string Sentence(string s) { s = s.Trim().TrimEnd('.'); return (s.Length > 1 ? char.ToUpperInvariant(s[0]) + s.Substring(1) : s) + "."; }

        static string WhyText(string why)
        {
            switch (why)
            {
                case "play": return "before a Play";
                case "update": return "before an update";
                case "before-restore": return "before a restore";
                case "rollback": return "before going back a version";
                case "manual": return "made by hand";
                default: return why;
            }
        }

        StackPanel saveList;
        readonly List<FrameworkElement> restoreButtons = new List<FrameworkElement>();
        TextBlock saveNote;

        void AddSavesCard(StackPanel page)
        {
            page.Children.Add(GroupTitle("Save backups"));
            var card = Card();
            var body = new StackPanel { Margin = new Thickness(20, 16, 20, 16) };
            var top = new Grid();
            top.ColumnDefinitions.Add(new ColumnDefinition());
            top.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var left = new StackPanel();
            left.Children.Add(Text("Copies of your saves", 13.5, null, FontWeights.SemiBold));
            saveNote = Text("The layer keeps only the newest save, so the launcher copies the saves folder before each Play, and keeps the last " + SaveBackupsKept + " (backups\\saves\\). Restore puts one back while the game is closed.", Fs("TypeCaption"), Brush("Muted"));
            saveNote.Margin = new Thickness(0, 3, 0, 0);
            saveNote.LineHeight = 17;
            left.Children.Add(saveNote);
            top.Children.Add(left);
            var buttons = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(16, 0, 0, 0) };
            var now = new Button { Content = IconLabel("", "Back up now", 7), Margin = new Thickness(0, 0, 8, 0) };
            now.Click += delegate
            {
                if (IsGameRunning()) { SetStatus("Close the game first: the saves are copied while it is closed.", "warn"); return; }
                string r = BackupSaves("manual", false);
                SetStatus(r ?? "The newest backup already holds these saves.", GoodCopy(r) ? "ok" : r.StartsWith(NotBackedUp, StringComparison.Ordinal) ? "bad" : "warn");
                FillSaveBackups();
            };
            lockable.Add(now);
            var open = new Button { Content = IconLabel("", "Open", 7) };
            open.Click += delegate { Directory.CreateDirectory(SaveBackupsDir); OpenPath(SaveBackupsDir, false); };
            buttons.Children.Add(now); buttons.Children.Add(open);
            Grid.SetColumn(buttons, 1);
            top.Children.Add(buttons);
            body.Children.Add(top);
            saveList = new StackPanel { Margin = new Thickness(0, 12, 0, 0) };
            body.Children.Add(saveList);
            ((StackPanel)card.Child).Children.Add(body);
            page.Children.Add(card);
            FillSaveBackups();
        }

        void FillSaveBackups()
        {
            RecoverSaves();
            if (saveList == null) return;
            saveList.Children.Clear();
            foreach (var old in restoreButtons) lockable.Remove(old);
            restoreButtons.Clear();
            var all = SaveBackups();
            if (all.Count == 0)
            {
                saveList.Children.Add(Text(Directory.Exists(SavesDir) ? "No backups yet: the first is made at the next Play." : "No saves yet: the game makes them as you play.", Fs("TypeCaption"), Brush("Dim")));
                return;
            }
            var ci = CultureInfo.InvariantCulture;
            foreach (var b in all)
            {
                var row = new Grid { Margin = new Thickness(0, 3, 0, 3) };
                row.ColumnDefinitions.Add(new ColumnDefinition());
                row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                row.Children.Add(new TextBlock { Text = b.When.ToString("d MMM yyyy, HH:mm", ci) + "   " + WhyText(b.Why) + (b.Unsteady ? ", may be incomplete" : "") + "  ·  " + b.Files + " files, " + Size(b.Size), FontSize = Fs("TypeCaption"), VerticalAlignment = VerticalAlignment.Center });
                var restore = new Button { Content = IconLabel("", "Restore", 6), Padding = new Thickness(10, 4, 10, 4) };
                var bb = b;
                restore.Click += delegate { RestoreSaves(bb); };
                lockable.Add(restore);
                restoreButtons.Add(restore);
                restore.IsEnabled = !gameRunning && !launching;
                Grid.SetColumn(restore, 1);
                row.Children.Add(restore);
                saveList.Children.Add(row);
            }
        }
    }
}
