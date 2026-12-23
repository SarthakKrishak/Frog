# Compares CPU time and memory with other browsers on the same pages, using default settings and
# throwaway profiles. Browsers run one after another so they don't compete with each other, for
# about two minutes each: background tabs need time to load and then to be put to sleep.
# Everything a browser starts is counted through a Windows job object, including processes that
# have already exited, and only those processes are stopped at the end.
# Usage: powershell -File tools/bench.ps1 [-Browsers frog,brave,chrome] [-Out results.json]
param(
    [string[]]$Browsers = @('frog', 'brave', 'chrome'),
    [string[]]$Urls = @('https://www.theverge.com/', 'https://www.theguardian.com/international', 'https://edition.cnn.com/', 'https://weather.com/', 'https://en.wikipedia.org/wiki/Frog'),
    [int]$Rounds = 1,
    [string]$Out
)
$ErrorActionPreference = 'Stop'
if ($Browsers.Count -eq 1) { $Browsers = $Browsers[0] -split ',' }
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Diagnostics;
public class Job {
    [StructLayout(LayoutKind.Sequential)] struct Acct { public long User, Kernel, PUser, PKernel; public int Faults, Total, Active, Terminated; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct SI { public int cb; public string r, d, t; public int x, y, w, h, cx, cy, fill, flags; public short show, r2; public IntPtr r3, i, o, e; }
    [StructLayout(LayoutKind.Sequential)] struct PI { public IntPtr p, t; public int pid, tid; }
    [DllImport("kernel32", CharSet = CharSet.Unicode)] static extern IntPtr CreateJobObject(IntPtr a, string n);
    [DllImport("kernel32", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr j, IntPtr p);
    [DllImport("kernel32")] static extern bool TerminateJobObject(IntPtr j, uint c);
    [DllImport("kernel32")] static extern bool QueryInformationJobObject(IntPtr j, int c, out Acct a, int n, IntPtr r);
    [DllImport("kernel32")] static extern bool QueryInformationJobObject(IntPtr j, int c, IntPtr a, int n, IntPtr r);
    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)] static extern bool CreateProcess(string a, string c, IntPtr x, IntPtr y, bool i, int f, IntPtr e, string d, ref SI s, out PI p);
    [DllImport("kernel32")] static extern int ResumeThread(IntPtr t);
    IntPtr job = CreateJobObject(IntPtr.Zero, null);
    public Job(string command) {
        SI s = new SI(); s.cb = Marshal.SizeOf(s); PI p;
        if (!CreateProcess(null, command, IntPtr.Zero, IntPtr.Zero, false, 4, IntPtr.Zero, null, ref s, out p)) throw new System.ComponentModel.Win32Exception();
        if (!AssignProcessToJobObject(job, p.p)) throw new System.ComponentModel.Win32Exception();
        ResumeThread(p.t);
    }
    public double Cpu() { Acct a; QueryInformationJobObject(job, 1, out a, Marshal.SizeOf(typeof(Acct)), IntPtr.Zero); return (a.User + a.Kernel) / 1e7; }
    public int[] Pids() {
        int size = 8 + IntPtr.Size * 512; IntPtr b = Marshal.AllocHGlobal(size);
        QueryInformationJobObject(job, 3, b, size, IntPtr.Zero);
        int[] ids = new int[Marshal.ReadInt32(b, 4)];
        for (int i = 0; i < ids.Length; i++) ids[i] = (int)Marshal.ReadIntPtr(b, 8 + i * IntPtr.Size);
        Marshal.FreeHGlobal(b); return ids;
    }
    public double PrivateMB() { double t = 0; foreach (int id in Pids()) try { t += Process.GetProcessById(id).PrivateMemorySize64 / 1048576.0; } catch (ArgumentException) {} return t; }
    public void Kill() { TerminateJobObject(job, 0); }
}
'@
$paths = @{
    frog   = Join-Path $PSScriptRoot '..\target\release\frog.exe'
    chrome = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe"
    brave  = "$env:ProgramFiles\BraveSoftware\Brave-Browser\Application\brave.exe"
}
# CPU seconds so far of each running process, and what kind of process it is.
function Get-Busy($job) {
    $ids = $job.Pids(); $busy = @{}
    Get-CimInstance Win32_Process | Where-Object { $ids -contains $_.ProcessId } | ForEach-Object {
        $kind = if ($_.CommandLine -match '--type=(\S+)') { $matches[1] } else { $_.Name }
        $busy[[int]$_.ProcessId] = @($kind, (($_.UserModeTime + $_.KernelModeTime) / 1e7))
    }
    $busy
}
$order = for ($r = 0; $r -lt $Rounds; $r++) { if ($r % 2) { $Browsers[($Browsers.Count - 1)..0] } else { $Browsers } }
$results = foreach ($name in $order) {
    $exe = (Resolve-Path $paths[$name]).Path
    $dir = Join-Path ([IO.Path]::GetTempPath()) "frog-bench-$name-$PID"
    $flags = if ($name -eq 'frog') { "`"--profile-dir=$dir`"" } else { "`"--user-data-dir=$dir`" --no-first-run --no-default-browser-check --window-size=1280,800" }
    # First run, unmeasured: creates the profile and lets once-a-day downloads finish.
    $job = [Job]::new("`"$exe`" $flags about:blank"); Start-Sleep 45; $job.Kill(); Start-Sleep 2
    $job = [Job]::new("`"$exe`" $flags $($Urls[0])")
    try {
        Start-Sleep 4
        # Later pages are handed to the running browser, as when clicking links in another app.
        foreach ($u in $Urls | Select-Object -Skip 1) { Start-Process $exe "$flags $u"; Start-Sleep 3 }
        Start-Sleep 6; $load = $job.Cpu()
        Start-Sleep 28; $was = Get-Busy $job; $a = $job.Cpu(); Start-Sleep 10; $b = $job.Cpu(); $now = Get-Busy $job
        $top = $now.GetEnumerator() | ForEach-Object { $old = if ($was[$_.Key]) { $was[$_.Key][1] } else { 0 }; [pscustomobject]@{ kind = $_.Value[0]; pct = ($_.Value[1] - $old) * 10 } } |
            Sort-Object pct -Descending | Select-Object -First 3 | ForEach-Object { '{0} {1:N1}' -f $_.kind, $_.pct }
        [pscustomobject]@{ browser = $name; load_cpu_s = [math]::Round($load, 1); to_60s_cpu_s = [math]::Round($b, 1)
            idle_cpu_pct_of_one_core = [math]::Round(($b - $a) * 10, 2); private_mb = [int]$job.PrivateMB(); processes = $job.Pids().Count; busiest = $top -join ', ' }
    } finally {
        $job.Kill()
        for ($i = 0; $i -lt 20 -and (Test-Path $dir); $i++) { Start-Sleep -Milliseconds 500; Remove-Item $dir -Recurse -Force -Confirm:$false -ErrorAction SilentlyContinue }
    }
}
$results | Format-Table -AutoSize | Out-String -Width 220
if ($Out) { ConvertTo-Json @($results) | Set-Content $Out -Encoding utf8 }
