# Opens files as Explorer and a terminal do, and looks at the windows DiffCode has for them: one for each file, the same
# one for a file opened again, one with what Codex did to a file, and the main window only once it is asked for, in front of
# the others; and all of them whole on the screen, which is a small one there. The Windows workflow runs it. It moves the
# mouse, and is not for a computer where DiffCode is in use.
#
#   pwsh windows\installer\check-windows.ps1 <DiffCode.exe> [folder for pictures]
param([Parameter(Mandatory)][string]$Program, [string]$Pictures)
$ErrorActionPreference = 'Stop'
$Program = (Resolve-Path $Program).Path
if (Get-Process DiffCode -ErrorAction SilentlyContinue) { throw 'DiffCode is running here' }

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Desktop {
    delegate bool Each(IntPtr window, IntPtr more);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Point { public int X, Y; }
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr more);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int most);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int most);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, IntPtr more);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint action, uint number, out Rect rect, uint notify);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, uint attribute, out Rect rect, int size);

    static string Text(IntPtr window) { var text = new StringBuilder(512); GetWindowTextW(window, text, text.Capacity); return text.ToString(); }
    static List<IntPtr> All() {
        var found = new List<IntPtr>();
        EnumWindows((window, more) => {
            var name = new StringBuilder(64);
            GetClassNameW(window, name, name.Capacity);
            if (name.ToString() == "DiffCodeWindow" && IsWindowVisible(window)) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found;
    }
    static IntPtr Find(string title) { foreach (var window in All()) if (Text(window) == title) return window; return IntPtr.Zero; }

    public static void Start() { SetProcessDPIAware(); }
    public static string[] Titles() { var titles = new List<string>(); foreach (var window in All()) titles.Add(Text(window)); return titles.ToArray(); }
    public static string InFront() { return Text(GetForegroundWindow()); }
    static string Text(Rect rect) { return $"{rect.Right - rect.Left} × {rect.Bottom - rect.Top} at {rect.Left}, {rect.Top}"; }
    // Where a window is that is not whole on the screen, or is under the taskbar in part. Empty for the others.
    public static string CutOff(string title) {
        Rect window, free;
        DwmGetWindowAttribute(Find(title), 9, out window, 16);  // DWMWA_EXTENDED_FRAME_BOUNDS
        SystemParametersInfoW(0x30, 0, out free, 0);  // SPI_GETWORKAREA
        var whole = window.Left >= free.Left && window.Top >= free.Top && window.Right <= free.Right && window.Bottom <= free.Bottom;
        return whole ? "" : $"{Text(window)}, and there is {Text(free)}";
    }
    // A click, by the mouse, that many points from the window's right end and from its top.
    public static bool Click(string title, int right, int top) {
        var window = Find(title);
        Rect rect; GetClientRect(window, out rect);
        var scale = GetDpiForWindow(window) / 96.0;
        var at = new Point { X = rect.Right - (int)(right * scale), Y = (int)(top * scale) };
        if (window == IntPtr.Zero || !ClientToScreen(window, ref at)) return false;
        SetForegroundWindow(window);
        System.Threading.Thread.Sleep(300);
        SetCursorPos(at.X, at.Y);
        System.Threading.Thread.Sleep(300);
        mouse_event(2, 0, 0, 0, IntPtr.Zero);  // MOUSEEVENTF_LEFTDOWN
        mouse_event(4, 0, 0, 0, IntPtr.Zero);  // MOUSEEVENTF_LEFTUP
        return true;
    }
    public static void Close(string title) { PostMessageW(Find(title), 0x10, IntPtr.Zero, IntPtr.Zero); }  // WM_CLOSE
}
'@
[Desktop]::Start()

$work = Join-Path ([IO.Path]::GetTempPath()) "DiffCode-windows-$PID"
foreach ($folder in 'notes', 'many', 'shop\docs', 'site\pages', 'Roaming', 'Local') { New-Item -ItemType Directory -Force "$work\$folder" | Out-Null }
# Settings of its own.
$env:APPDATA = "$work\Roaming"; $env:LOCALAPPDATA = "$work\Local"; $env:GIT_CONFIG_GLOBAL = 'NUL'
$script:failed = 0
function Fail([string]$what) { $script:failed++; Write-Host "  FAILED: $what" }
function Open([string[]]$paths) { Start-Process $Program -ArgumentList ($paths | ForEach-Object { "`"$_`"" }) -PassThru }
# Waits until DiffCode's windows are those named.
function Windows([string[]]$named) {
  $want = ($named | Sort-Object) -join "`n"
  for ($i = 0; $i -lt 150; $i++) {
    $are = ([Desktop]::Titles() | Sort-Object) -join "`n"
    if ($are -ceq $want) {
      foreach ($title in $named) { if ($cut = [Desktop]::CutOff($title)) { Fail "$title is not whole on the screen: $cut" } }
      return
    }
    Start-Sleep -Milliseconds 100
  }
  Fail "the windows are`n$are`nnot`n$want"
}
function InFront([string]$title) {
  for ($i = 0; $i -lt 50 -and [Desktop]::InFront() -cne $title; $i++) { Start-Sleep -Milliseconds 100 }
  if ([Desktop]::InFront() -cne $title) { Fail "in front is `"$([Desktop]::InFront())`", not `"$title`"" }
}
function Picture([string]$name) {
  if (-not $Pictures) { return }
  Start-Sleep -Milliseconds 700
  Add-Type -AssemblyName System.Drawing, System.Windows.Forms
  $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
  $picture = New-Object System.Drawing.Bitmap $screen.Width, $screen.Height
  [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
  New-Item -ItemType Directory -Force $Pictures | Out-Null
  $picture.Save((Join-Path (Resolve-Path $Pictures).Path "$name.png"))
}
function Repository([string]$folder) {
  git init -q -b main $folder
  git -C $folder add -A
  git -C $folder -c user.name='Test Author' -c user.email=test@example.com -c commit.gpgsign=false commit -q -m Start
}
# "Show in Project" is left of the three caption buttons.
function ShowInProject([string]$title) { if (-not [Desktop]::Click($title, 200, 19)) { Fail "there is no window $title" } }

Set-Content "$work\notes\design.md" "# Design`n`nA page of its own."
Set-Content "$work\shop\docs\plan.md" "# Plan`n`nSee the [notes](../../notes/design.md)."
Set-Content "$work\site\pages\index.html" '<h1>Site</h1>'
Repository "$work\shop"; Repository "$work\site"
1..3 | ForEach-Object { Set-Content "$work\many\n$_.conf" "number = $_" }
$notes = 'design.md — notes — DiffCode'; $plan = 'plan.md — docs — DiffCode'; $page = 'index.html — pages — DiffCode'

# Nothing but DiffCode in the pictures.
if ($Pictures) { (New-Object -ComObject Shell.Application).MinimizeAll(); Start-Sleep 1 }

Write-Host 'A file, with DiffCode not running'
Open "$work\notes\design.md" | Out-Null
Windows $notes; Picture '1-file'

Write-Host 'The same file by another way to it'
$again = Open "$work\many\..\NOTES\Design.md"
if (-not $again.WaitForExit(20000)) { Fail 'it did not go to the window there is' }
Windows $notes; InFront $notes

Write-Host 'A file in a repository, and from there to its project'
Open "$work\shop\docs\plan.md" | Out-Null
Windows $notes, $plan; Picture '2-files'
ShowInProject $plan
$main = 'plan.md — shop — DiffCode'
Windows $notes, $plan, $main; InFront $main; Picture '3-project'

Write-Host 'And from another file, with the main window open already'
Open "$work\site\pages\index.html" | Out-Null
Windows $notes, $plan, $page, $main
ShowInProject $page
$main = 'index.html — site — DiffCode'
Windows $notes, $plan, $page, $main; InFront $main; Picture '4-another'

Write-Host 'Three files at once, and two'
$three = 'n1.conf — many — DiffCode', 'n2.conf — many — DiffCode', 'n3.conf — many — DiffCode'
Open "$work\many\n1.conf", "$work\many\n2.conf", "$work\many\n3.conf" | Out-Null
Windows (@($notes, $plan, $page, $main) + $three)
Open "$work\many\n1.conf", "$work\many\n2.conf" | Out-Null
$pair = 'n1.conf ↔ n2.conf — DiffCode'
Windows (@($notes, $plan, $page, $main, $pair) + $three); Picture '5-all'

Write-Host 'What Codex did to a file'
$env:CODEX_HOME = "$work\codex"
New-Item -ItemType Directory -Force "$work\codex\sessions\2026\12\20" | Out-Null
$shop = "$work\shop".Replace('\', '\\')
# One of its sessions, as it writes them down: where it was started, what was asked for, and the change.
Set-Content "$work\codex\sessions\2026\12\20\rollout-2026-12-20T03-00-00-one.jsonl" @"
{"timestamp":"2026-12-20T03:00:00.000Z","type":"session_meta","payload":{"session_id":"one","id":"one","cwd":"$shop"}}
{"timestamp":"2026-12-20T03:00:05.000Z","type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"UserMessage","id":"m1","content":[{"type":"text","text":"Say where the notes are"}]}}}
{"timestamp":"2026-12-20T03:01:00.000Z","type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"FileChange","id":"c1","status":"completed","changes":{"$shop\\docs\\plan.md":{"type":"update","unified_diff":"@@ -1,2 +1,3 @@\n # Plan\n \n+See the [notes](../../notes/design.md).\n"}}}}}
"@
$codex = 'Codex Edit History · plan.md — DiffCode'
Open '--codex-turns', "$work\shop", 'docs/plan.md' | Out-Null
Windows (@($notes, $plan, $page, $main, $pair, $codex) + $three)
$again = Open '--codex-turns', "$work\shop", 'docs/plan.md'
if (-not $again.WaitForExit(20000)) { Fail 'it did not go to the window there is' }
InFront $codex; Picture '6-codex'

Write-Host 'Closed, one after the other'
foreach ($title in @($codex, $pair, $notes, $plan, $page, $main) + $three) { [Desktop]::Close($title) }
Windows @()
for ($i = 0; $i -lt 100 -and (Get-Process DiffCode -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 100 }
if (Get-Process DiffCode -ErrorAction SilentlyContinue) { Fail 'DiffCode is still running'; Stop-Process -Name DiffCode -Force }
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue

if ($script:failed) { exit 1 }
Write-Host 'All as it should be'
