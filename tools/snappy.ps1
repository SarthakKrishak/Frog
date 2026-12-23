# Times what a hand feels: moving, resizing, minimising, restoring, maximising and closing Frog's window.
# Usage: snappy.ps1 -Exe PATH [-Urls "a b c"]   Uses a throwaway profile and never touches the real mouse.
param([string]$Exe = "$PSScriptRoot\..\target\release\frog.exe", [string]$Urls = 'frog://settings frog://history frog://bookmarks frog://extensions', [int]$Settle = 6, [int]$Tabs = 60)
Add-Type @'
using System; using System.Text; using System.Diagnostics; using System.Collections.Generic; using System.Linq; using System.Runtime.InteropServices; using System.Threading;
public static class Snap {
  delegate bool E(IntPtr h, IntPtr p);
  [DllImport("user32")] static extern bool EnumWindows(E e, IntPtr p);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32")] static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32")] static extern IntPtr SendMessageTimeout(IntPtr h, uint m, IntPtr w, IntPtr l, uint f, uint ms, out IntPtr r);
  [DllImport("user32")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  public static void Aware() { SetProcessDpiAwarenessContext((IntPtr)(-4)); }
  public static IntPtr Find(int pid) { IntPtr o = IntPtr.Zero; EnumWindows((h, p) => { int q; GetWindowThreadProcessId(h, out q); var s = new StringBuilder(99); GetClassName(h, s, 99); if (q == pid && s.ToString() == "FrogWindow" && IsWindowVisible(h)) o = h; return true; }, IntPtr.Zero); return o; }
  static double Ms(Action a) { var t = Stopwatch.StartNew(); a(); return t.Elapsed.TotalMilliseconds; }
  static void Send(IntPtr h, uint m, int w) { IntPtr r; SendMessageTimeout(h, m, (IntPtr)w, IntPtr.Zero, 0, 10000, out r); }
  static string Sum(List<double> l) { var s = l.OrderBy(x => x).ToList(); return string.Format("median {0,6:n1}   95% {1,6:n1}   worst {2,6:n1} ms", s[s.Count / 2], s[(int)(s.Count * .95)], s[s.Count - 1]); }
  // As in a real drag, the window is told that one begins and ends. Each step waits until the window has dealt with it, including its drawing.
  public static string Move(IntPtr h) { Send(h, 0x231, 0); try { return Moves(h); } finally { Send(h, 0x232, 0); } }
  static string Moves(IntPtr h) { var l = new List<double>(); for (int i = 0; i < 150; i++) { int n = i; l.Add(Ms(() => { SetWindowPos(h, IntPtr.Zero, 60 + n * 2, 30 + n % 40, 0, 0, 0x15); Send(h, 0, 0); })); Thread.Sleep(6); } return Sum(l); }
  public static string Size(IntPtr h) { Send(h, 0x231, 0); try { return Sizes(h); } finally { Send(h, 0x232, 0); } }
  static string Sizes(IntPtr h) { var l = new List<double>(); for (int i = 0; i < 80; i++) { int n = i; l.Add(Ms(() => { SetWindowPos(h, IntPtr.Zero, 0, 0, 1100 + n * 5, 760 + n * 2, 0x16); Send(h, 0x0F, 0); Send(h, 0, 0); })); Thread.Sleep(8); } return Sum(l); }
  static IntPtr At(int x, int y) { return (IntPtr)((y << 16) | (x & 0xffff)); }
  static void SendAt(IntPtr h, uint m, int x, int y) { IntPtr r; SendMessageTimeout(h, m, IntPtr.Zero, At(x, y), 0, 10000, out r); }
  static IntPtr Popup(int pid) { IntPtr o = IntPtr.Zero; EnumWindows((h, p) => { int q; GetWindowThreadProcessId(h, out q); if (q != pid || !IsWindowVisible(h)) return true; var s = new StringBuilder(99); GetClassName(h, s, 99); if (s.ToString() == "FrogPopup") o = h; return true; }, IntPtr.Zero); return o; }
  // Down the tab list, with the redrawing each step causes.
  public static string Hover(IntPtr h) { var l = new List<double>(); for (int i = 0; i < 150; i++) { int n = i; l.Add(Ms(() => { SendAt(h, 0x200, 90, 120 + n * 4 % 600); Send(h, 0x0F, 0); })); Thread.Sleep(4); } return Sum(l); }
  static void Click(IntPtr h, int x, int y) { SendAt(h, 0x200, x, y); SendAt(h, 0x201, x, y); SendAt(h, 0x202, x, y); }
  public static string Menu(IntPtr h, int pid, int x, int y) { var l = new List<double>(); for (int i = 0; i < 8; i++) { l.Add(Ms(() => { Click(h, x, y); var t = Stopwatch.StartNew(); IntPtr p; while ((p = Popup(pid)) == IntPtr.Zero && t.ElapsedMilliseconds < 3000) Thread.Sleep(0); Send(p, 0x0F, 0); })); PostMessage(Popup(pid), 0x100, (IntPtr)27, IntPtr.Zero); Thread.Sleep(250); } return Sum(l); }
  public static string Tab(IntPtr h, int[] ys) { var l = new List<double>(); for (int i = 0; i < 12; i++) { int y = ys[i % ys.Length]; l.Add(Ms(() => { Click(h, 90, y); Send(h, 0x0F, 0); Send(h, 0, 0); })); Thread.Sleep(350); } return Sum(l); }
  public static string Sys(IntPtr h, int cmd) { var l = new List<double>(); l.Add(Ms(() => { Send(h, 0x112, cmd); Send(h, 0, 0); })); return string.Format("{0,6:n1} ms", l[0]); }
  public static string Close(IntPtr h) { return string.Format("{0,6:n1} ms", Ms(() => { PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero); var t = Stopwatch.StartNew(); while (IsWindowVisible(h) && t.ElapsedMilliseconds < 10000) Thread.Sleep(1); })); }
}
'@
[Snap]::Aware()
$dir = Join-Path $env:TEMP "frog-snappy-$PID"; New-Item -ItemType Directory $dir | Out-Null
'{"welcomed":true,"updates":false,"sleep_secs":600}' | Out-File "$dir\settings.json" -Encoding ascii
if ($Tabs) {
  # Tabs from last time, not loaded, as after a restart.
  $saved = 1..$Tabs | ForEach-Object { @{ url = "http://site$_.example/"; title = "Page number $_ of a long afternoon"; profile = 'p1'; used = [DateTimeOffset]::Now.ToUnixTimeSeconds() } }
  @{ windows = @(@{ tabs = @($saved); active = 0; bounds = $null; maximized = $false; groups = @(); profile = 'p1' }) } | ConvertTo-Json -Depth 6 -Compress | Out-File "$dir\session.json" -Encoding ascii
}
$p = Start-Process $Exe (@("--profile-dir=$dir") + $Urls.Split(' ', [StringSplitOptions]::RemoveEmptyEntries)) -PassThru
Start-Sleep $Settle
$h = [Snap]::Find($p.Id)
"hovering    $([Snap]::Hover($h))"
"menu        $([Snap]::Menu($h, $p.Id, 240, 40))"
"tab switch  $([Snap]::Tab($h, @(92, 180, 268)))"
"moving      $([Snap]::Move($h))"
"resizing    $([Snap]::Size($h))"
$two = foreach ($round in 1..3) { $o = [ordered]@{}; $o.minimise = [Snap]::Sys($h, 0xF020); Start-Sleep -Milliseconds 700; $o.restore = [Snap]::Sys($h, 0xF120); Start-Sleep -Milliseconds 700; $o.maximise = [Snap]::Sys($h, 0xF030); Start-Sleep -Milliseconds 700; $o.unmaximise = [Snap]::Sys($h, 0xF120); Start-Sleep -Milliseconds 700; [pscustomobject]$o }
foreach ($k in 'minimise', 'restore', 'maximise', 'unmaximise') { "{0,-11} {1}" -f $k, (($two | ForEach-Object { $_.$k }) -join '  ') }
"closing     $([Snap]::Close($h))"
"gone        {0,6:n0} ms after that" -f (Measure-Command { [void]$p.WaitForExit(10000) }).TotalMilliseconds
if (-not $p.HasExited) { Stop-Process -Id $p.Id }
# Again with two loaded tabs: going back and forth, and to a new tab and back.
Remove-Item "$dir\session.json" -ErrorAction SilentlyContinue
$p = Start-Process $Exe "--profile-dir=$dir", 'frog://settings', 'frog://history' -PassThru; Start-Sleep 5; $h = [Snap]::Find($p.Id)
"to loaded   $([Snap]::Tab($h, @(87, 132)))"
"to new tab  $([Snap]::Tab($h, @(87, 177)))"
Stop-Process -Id $p.Id
Start-Sleep 1; Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
