// A stand-in off-record.exe for the tests. Writes what it was started with (command line, folder, environment,
// sorted) to <package>\fake-game.txt (or FAKE_DUMP), then acts:
//   warm: progress lines, an error line (warm.log), exit FAKE_EXIT or 0.
//   run:  a header line on its output (play.log), the file named in <package>\fake-log-src.txt copied to its output,
//         one line on its error output (play.log.err), FAKE_SECONDS (default 1) seconds, <package>\fake-crash.txt
//         -> a crashes.log line, exit FAKE_EXIT, else <package>\fake-exit.txt, else 0.
using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;

static class FakeGame
{
    static int Main(string[] args)
    {
        string here = Path.GetDirectoryName(Path.GetDirectoryName(Path.GetFullPath(System.Reflection.Assembly.GetExecutingAssembly().Location)));
        bool warm = args.Length > 0 && args[0] == "warm";
        var sb = new StringBuilder();
        sb.Append("cmdline=").Append(Environment.CommandLine).Append('\n');
        sb.Append("cwd=").Append(Environment.CurrentDirectory).Append('\n');
        var env = Environment.GetEnvironmentVariables();
        foreach (var k in env.Keys.Cast<string>().OrderBy(k => k.ToUpperInvariant(), StringComparer.Ordinal))
            sb.Append("env ").Append(k).Append('=').Append(env[k]).Append('\n');
        string dump = Environment.GetEnvironmentVariable("FAKE_DUMP");
        File.WriteAllText(string.IsNullOrEmpty(dump) ? Path.Combine(here, "fake-game.txt") : dump, sb.ToString(), new UTF8Encoding(false));
        try { File.AppendAllText(Path.Combine(here, "launch-calls.txt"), DateTime.Now.ToString("s") + " warm=" + (warm ? "True" : "False") + "\r\n"); } catch { }
        int code = 0;
        string fe = Environment.GetEnvironmentVariable("FAKE_EXIT");
        if (!string.IsNullOrEmpty(fe)) code = int.Parse(fe);
        else if (File.Exists(Path.Combine(here, "fake-exit.txt"))) code = int.Parse(File.ReadAllText(Path.Combine(here, "fake-exit.txt")).Trim());
        if (warm)
        {
            Console.Out.WriteLine("warm 1/2"); Console.Out.Flush();
            Console.Out.WriteLine("warm 2/2"); Console.Out.Flush();
            Console.Out.WriteLine("warm done: 2 compiled, 0 failed, 0.1 s"); Console.Out.Flush();
            Console.Error.WriteLine("fake warm: the log line"); Console.Error.Flush();
            return code;
        }
        Console.Out.WriteLine("fake game: " + string.Join(" ", args));
        string src = Path.Combine(here, "fake-log-src.txt");
        if (File.Exists(src))
        {
            string from = File.ReadAllLines(src).FirstOrDefault(l => l.Trim().Length > 0);
            if (from != null)
                using (var o = Console.OpenStandardOutput())
                using (var i = File.OpenRead(from.Trim()))
                    i.CopyTo(o);
        }
        Console.Out.Flush();
        Console.Error.WriteLine("fake game: the run's log line"); Console.Error.Flush();
        string secs = Environment.GetEnvironmentVariable("FAKE_SECONDS");
        Thread.Sleep((int)(1000 * (string.IsNullOrEmpty(secs) ? 1.0 : double.Parse(secs, System.Globalization.CultureInfo.InvariantCulture))));
        if (File.Exists(Path.Combine(here, "fake-crash.txt")))
        {
            string cl = Path.Combine(here, "data", "7952987A", "crashes.log");
            Directory.CreateDirectory(Path.GetDirectoryName(cl));
            File.AppendAllText(cl, "off-record: unhandled exception (fake)\r\n");
        }
        return code;
    }
}
