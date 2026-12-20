// Off Record launcher: backups of the game's saves. larp keeps only the newest save (the title's one slot per
// profile, data\<title>\saves\), so the launcher copies that folder before each Play, before each update and
// before a Restore, into backups\saves\<time>-<why>\, and keeps the newest five (at most 2 GB in all). A copy
// that would hold the same files as the newest backup is not made again. Restore asks first, backs up what is
// there now, and only runs while the game is closed.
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
                    long size = DirSize(Path.Combine(d.FullName, "saves"), out files);
                    list.Add(new SaveBackup { Dir = d.FullName, Why = m.Groups[2].Value, When = when, Size = size, Files = files });
                }
            }
            catch { }
            return list.OrderByDescending(b => b.When).ToList();
        }

        /// Copies the saves folder; returns what was done, for the status line (null: nothing to say).
        string BackupSaves(string why, bool force)
        {
            try
            {
                if (!Directory.Exists(SavesDir)) return null;
                int files;
                long size = DirSize(SavesDir, out files);
                if (files == 0) return null;
                if (size > SaveBackupMax) return "Saves not backed up: the folder is " + Size(size) + ", more than the " + Size(SaveBackupMax) + " a backup may take.";
                string sig = Signature(SavesDir);
                var newest = SaveBackups().FirstOrDefault();
                if (!force && newest != null)
                {
                    try { if (Signature(Path.Combine(newest.Dir, "saves")) == sig) return null; } catch { }
                }
                string name = DateTime.Now.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + "-" + why;
                string dest = Path.Combine(SaveBackupsDir, name);
                string tmp = dest + ".part";
                if (Directory.Exists(tmp)) Directory.Delete(tmp, true);
                CopyDir(SavesDir, Path.Combine(tmp, "saves"));
                // Copied as it was? (the game is closed, so nothing should write meanwhile)
                if (Signature(Path.Combine(tmp, "saves")).Split('\n').Length != sig.Split('\n').Length) throw new IOException("the copy is not complete");
                File.WriteAllText(Path.Combine(tmp, "backup.txt"), "Backup of " + SavesDir + "\r\nwhy = " + why + "\r\ntime = " + DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture) + "\r\nfiles = " + files + "\r\nbytes = " + size + "\r\n");
                Directory.Move(tmp, dest);
                PruneSaveBackups();
                return "Saves backed up (" + Size(size) + ").";
            }
            catch (Exception e)
            {
                return "Saves not backed up: " + e.Message;
            }
        }

        void PruneSaveBackups()
        {
            var all = SaveBackups();
            long sum = 0;
            for (int i = 0; i < all.Count; i++)
            {
                sum += all[i].Size;
                if (i >= SaveBackupsKept || (i > 0 && sum > SaveBackupsCap))
                    try { Directory.Delete(all[i].Dir, true); } catch { }
            }
        }

        static void CopyDir(string from, string to)
        {
            Directory.CreateDirectory(to);
            foreach (string d in Directory.GetDirectories(from, "*", SearchOption.AllDirectories))
                Directory.CreateDirectory(Path.Combine(to, d.Substring(from.Length).TrimStart('\\')));
            foreach (string f in Directory.GetFiles(from, "*", SearchOption.AllDirectories))
            {
                string t = Path.Combine(to, f.Substring(from.Length).TrimStart('\\'));
                File.Copy(f, t, true);
                File.SetLastWriteTimeUtc(t, File.GetLastWriteTimeUtc(f));
            }
        }

        void RestoreSaves(SaveBackup b)
        {
            if (IsGameRunning() || launching) { SetStatus("Close the game first: saves are restored only while it is closed.", "warn"); return; }
            var r = opts.RestoreResult != null ? MessageBoxResult.Yes : MessageBox.Show(this,
                "Replace the game's saves with the backup from " + b.When.ToString("d MMM yyyy, HH:mm", CultureInfo.InvariantCulture) + " (" + WhyText(b.Why) + ", " + b.Files + " files, " + Size(b.Size) + ")?\n\n" +
                "The saves there now are backed up first, so you can go back to them from this list.",
                "Restore saves", MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No);
            if (r != MessageBoxResult.Yes) return;
            string before = BackupSaves("before-restore", true);
            if (before != null && before.StartsWith("Saves not backed up", StringComparison.Ordinal))
            {
                SetStatus("Nothing restored: " + before, "bad");
                return;
            }
            string src = Path.Combine(b.Dir, "saves");
            string aside = SavesDir + ".restoring-" + DateTime.Now.ToString("HHmmss", CultureInfo.InvariantCulture);
            try
            {
                if (!Directory.Exists(src)) throw new IOException("the backup has no saves folder");
                if (Directory.Exists(SavesDir)) Directory.Move(SavesDir, aside);
                try { CopyDir(src, SavesDir); }
                catch
                {
                    try { if (Directory.Exists(SavesDir)) Directory.Delete(SavesDir, true); } catch { }
                    if (Directory.Exists(aside)) Directory.Move(aside, SavesDir);
                    throw;
                }
                if (Directory.Exists(aside)) Directory.Delete(aside, true);
                SetStatus("Saves restored from " + b.When.ToString("d MMM, HH:mm", CultureInfo.InvariantCulture) + ". What was there before is the newest backup.", "ok");
            }
            catch (Exception e)
            {
                SetStatus("Restore failed, the saves are as they were: " + e.Message, "bad");
            }
            FillSaveBackups();
        }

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
                SetStatus(r ?? "The newest backup already holds these saves.", r != null && r.StartsWith("Saves not", StringComparison.Ordinal) ? "bad" : "ok");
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
                row.Children.Add(new TextBlock { Text = b.When.ToString("d MMM yyyy, HH:mm", ci) + "   " + WhyText(b.Why) + "  ·  " + b.Files + " files, " + Size(b.Size), FontSize = Fs("TypeCaption"), VerticalAlignment = VerticalAlignment.Center });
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
