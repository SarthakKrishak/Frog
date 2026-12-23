# Drives a running Frog for testing, without touching the real mouse or keyboard.
# Usage: drive.ps1 "<step>" ...   steps: shot FILE | click X Y | rclick X Y | move X Y | key VK [mods] | type TEXT | wait MS | size W H | close [TITLE*] | list
# Coordinates are window client pixels. Steps act on the popup when prefixed with "p:", on the update toast with "t:".
param([Parameter(Mandatory, Position = 0, ValueFromRemainingArguments)][string[]]$Steps, [Parameter()][int]$ProcessId = 0)
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Text; using System.Drawing; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class D {
  delegate bool E(IntPtr h, IntPtr p);
  [DllImport("user32")] static extern bool EnumWindows(E e, IntPtr p);
  [DllImport("user32")] static extern bool EnumChildWindows(IntPtr h, E e, IntPtr p);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32")] static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32")] static extern bool ClientToScreen(IntPtr h, ref P p);
  public struct R { public int L, T, Rt, B; } public struct P { public int X, Y; }
  public static string Cls(IntPtr h) { var s = new StringBuilder(99); GetClassName(h, s, 99); return s.ToString(); }
  public static string Txt(IntPtr h) { var s = new StringBuilder(300); GetWindowText(h, s, 300); return s.ToString(); }
  public static List<IntPtr> Find(string cls, int pid) { var o = new List<IntPtr>(); EnumWindows((h, p) => { int q; GetWindowThreadProcessId(h, out q); if (Cls(h) == cls && IsWindowVisible(h) && (pid == 0 || q == pid)) o.Add(h); return true; }, IntPtr.Zero); return o; }
  public static IntPtr Edit(IntPtr h) { IntPtr o = IntPtr.Zero; EnumChildWindows(h, (c, p) => { if (Cls(c) == "Edit") o = c; return true; }, IntPtr.Zero); return o; }
  public static string Rect(IntPtr h) { R r; GetWindowRect(h, out r); return r.L + "," + r.T + " " + (r.Rt - r.L) + "x" + (r.B - r.T); }
  static Bitmap Grab(IntPtr h, out R r) { GetWindowRect(h, out r); var b = new Bitmap(Math.Max(1, r.Rt - r.L), Math.Max(1, r.B - r.T)); using (var g = Graphics.FromImage(b)) { var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); } return b; }
  public static void Shot(IntPtr main, IntPtr popup, string file) {
    R r; using (var b = Grab(main, out r)) {
      if (popup != IntPtr.Zero) { R q; using (var p = Grab(popup, out q)) using (var g = Graphics.FromImage(b)) g.DrawImage(p, q.L - r.L, q.T - r.T); }
      b.Save(file, System.Drawing.Imaging.ImageFormat.Png);
    }
  }
}
'@
[void][D]::SetProcessDpiAwarenessContext([IntPtr]-4)
function Get-LParam($x, $y) { [IntPtr](([int]$y -shl 16) -bor ([int]$x -band 0xffff)) }
foreach ($s in $Steps) {
  $main = [D]::Find('FrogWindow', $ProcessId) | Select-Object -First 1
  $popup = @([D]::Find('FrogPopup', $ProcessId)) + @([D]::Find('FrogPeek', $ProcessId)) + @([D]::Find('FrogCard', $ProcessId)) | Select-Object -First 1
  if (-not $main -and $s -notmatch '^(wait|list)') { "no window for: $s"; continue }
  $target = $main
  if ($s.StartsWith('p:')) { for ($i = 0; -not $popup -and $i -lt 40; $i++) { Start-Sleep -Milliseconds 50; $popup = [D]::Find('FrogPopup', $ProcessId) | Select-Object -First 1 }; $target = $popup; $s = $s.Substring(2); if (-not $popup) { "no popup for: $s"; continue } }
  if ($s.StartsWith('t:')) { $target = [D]::Find('FrogToast', $ProcessId) | Select-Object -First 1; $s = $s.Substring(2); if (-not $target) { "no toast for: $s"; continue } }
  $a = $s -split ' ', 3
  switch ($a[0]) {
    'wait' { Start-Sleep -Milliseconds ([int]$a[1]) }
    'shot' { if (-not $popup) { $popup = [D]::Find('FrogToast', $ProcessId) | Select-Object -First 1 }; [D]::Shot($main, $(if ($popup) { $popup } else { [IntPtr]::Zero }), $a[1]) }
    'size' { [void][D]::SetWindowPos($main, [IntPtr]::Zero, 0, 0, [int]$a[1], [int]$a[2], 0x16) }
    'move' { [void][D]::PostMessage($target, 0x200, [IntPtr]0, (Get-LParam $a[1] $a[2])); Start-Sleep -Milliseconds 60 }
    'click' { $p = Get-LParam $a[1] $a[2]; [void][D]::PostMessage($target, 0x200, [IntPtr]0, $p); [void][D]::PostMessage($target, 0x201, [IntPtr]1, $p); [void][D]::PostMessage($target, 0x202, [IntPtr]0, $p); Start-Sleep -Milliseconds 120 }
    'rclick' { [void][D]::PostMessage($target, 0x205, [IntPtr]0, (Get-LParam $a[1] $a[2])); Start-Sleep -Milliseconds 150 }
    'key' { $k = if ($popup) { $e = [D]::Edit($popup); if ($e -ne [IntPtr]::Zero) { $e } else { $popup } } else { $main }; [void][D]::PostMessage($k, 0x100, [IntPtr][int]$a[1], [IntPtr]0); Start-Sleep -Milliseconds 150 }
    'type' { $e = [D]::Edit($popup); foreach ($c in $s.Substring(5).ToCharArray()) { [void][D]::PostMessage($e, 0x102, [IntPtr][int]$c, [IntPtr]0); Start-Sleep -Milliseconds 15 }; Start-Sleep -Milliseconds 200 }
    'close' { if ($a[1]) { $target = [D]::Find('FrogWindow', $ProcessId) | Where-Object { [D]::Txt($_) -like $a[1] } | Select-Object -First 1 }; if ($target) { [void][D]::PostMessage($target, 0x10, [IntPtr]0, [IntPtr]0) } }
    'list' { foreach ($h in ([D]::Find('FrogWindow', $ProcessId) + [D]::Find('FrogPopup', $ProcessId) + [D]::Find('FrogToast', $ProcessId))) { "$([D]::Cls($h)) '$([D]::Txt($h))' $([D]::Rect($h))" } }
  }
}
