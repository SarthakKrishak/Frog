# Runs a command on a desktop of its own: its windows don't show, don't take the keyboard from whoever
# is using this PC, and don't get their typing. Usage: aside.ps1 node tools/e2e.mjs ...
param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Command)
Add-Type @'
using System; using System.ComponentModel; using System.Runtime.InteropServices;
public static class Aside {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] struct SI { public int cb; public string r, desktop, title; public int x, y, w, h, cx, cy, fill, flags; public short show, r2; public IntPtr r3, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] struct PI { public IntPtr p, t; public int pid, tid; }
  [DllImport("user32", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr CreateDesktop(string n, IntPtr a, IntPtr b, int f, uint access, IntPtr s);
  [DllImport("user32")] static extern bool CloseDesktop(IntPtr h);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool CreateProcess(string a, string c, IntPtr pa, IntPtr ta, bool inherit, uint f, IntPtr env, string dir, ref SI si, out PI pi);
  [DllImport("kernel32")] static extern IntPtr GetStdHandle(int n);
  [DllImport("kernel32")] static extern bool SetHandleInformation(IntPtr h, uint mask, uint f);
  [DllImport("kernel32")] static extern uint WaitForSingleObject(IntPtr h, uint ms);
  [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr h, out int code);
  public static int Run(string command, string dir) {
    string name = "frog-tests-" + System.Diagnostics.Process.GetCurrentProcess().Id;
    IntPtr d = CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, 0x1FF, IntPtr.Zero); if (d == IntPtr.Zero) throw new Win32Exception();
    var si = new SI { desktop = "winsta0\\" + name, flags = 0x100, i = GetStdHandle(-10), o = GetStdHandle(-11), e = GetStdHandle(-12) }; si.cb = Marshal.SizeOf(si);
    foreach (var h in new[] { si.i, si.o, si.e }) SetHandleInformation(h, 1, 1);
    PI pi; if (!CreateProcess(null, command, IntPtr.Zero, IntPtr.Zero, true, 0, IntPtr.Zero, dir, ref si, out pi)) throw new Win32Exception();
    WaitForSingleObject(pi.p, 0xFFFFFFFF); int code; GetExitCodeProcess(pi.p, out code); CloseDesktop(d); return code;
  }
}
'@
exit [Aside]::Run((($Command | ForEach-Object { if ($_ -match '\s|^$') { "`"$_`"" } else { $_ } }) -join ' '), (Get-Location).Path)
