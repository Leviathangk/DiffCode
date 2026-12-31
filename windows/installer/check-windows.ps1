# Opens files as Explorer and a terminal do, and looks at the windows DiffCode has for them: one for each file, the same
# one for a file opened again, one with what Codex did to a file, and the main window only once it is asked for, in front of
# the others; and all of them whole on the screen, which is a small one there; at a menu that opens beside another under
# the resting mouse; at a file dragged out of a window; and at terminals other programs ask for. The Windows workflow runs it. It moves the mouse, and is not for a computer where DiffCode is in
# use.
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
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr window, int how);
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
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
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
    // Part of a window on the screen: its place in the window and its size, in points.
    public static Rect Area(string title, int left, int top, int width, int height) {
        var window = Find(title);
        var scale = GetDpiForWindow(window) / 96.0;
        var at = new Point { X = (int)(left * scale), Y = (int)(top * scale) };
        ClientToScreen(window, ref at);
        return new Rect { Left = at.X, Top = at.Y, Right = at.X + (int)(width * scale), Bottom = at.Y + (int)(height * scale) };
    }
    // The mouse goes to a place in a window, and presses its right button there if told to.
    public static void PointAt(string title, int left, int top, bool press) {
        var at = Area(title, left, top, 0, 0);
        SetForegroundWindow(Find(title));
        System.Threading.Thread.Sleep(300);
        SetCursorPos(at.Left - 3, at.Top);
        System.Threading.Thread.Sleep(50);
        SetCursorPos(at.Left, at.Top);
        if (!press) return;
        System.Threading.Thread.Sleep(300);
        mouse_event(8, 0, 0, 0, IntPtr.Zero);  // MOUSEEVENTF_RIGHTDOWN
        mouse_event(16, 0, 0, 0, IntPtr.Zero);  // MOUSEEVENTF_RIGHTUP
    }
    // A window to a place on the screen, in pixels, in front of the others or in front of all for good.
    public static void Place(string title, int x, int y, int width, int height, bool always) {
        SetWindowPos(Find(title), (IntPtr)(always ? -1 : 0), x, y, width, height, 0x10);  // SWP_NOACTIVATE
    }
    // The mouse drags what is at a place in one window to a place in another, or in the same.
    public static void Drag(string from, int left, int top, string to, int toLeft, int toTop) {
        var a = Area(from, left, top, 0, 0); var b = Area(to, toLeft, toTop, 0, 0);
        SetForegroundWindow(Find(from));
        System.Threading.Thread.Sleep(300);
        SetCursorPos(a.Left - 3, a.Top);
        System.Threading.Thread.Sleep(50);
        SetCursorPos(a.Left, a.Top);
        System.Threading.Thread.Sleep(300);
        mouse_event(2, 0, 0, 0, IntPtr.Zero);  // MOUSEEVENTF_LEFTDOWN
        for (var i = 1; i <= 20; i++) {
            System.Threading.Thread.Sleep(40);
            SetCursorPos(a.Left + (b.Left - a.Left) * i / 20, a.Top + (b.Top - a.Top) * i / 20);
        }
        System.Threading.Thread.Sleep(500);
        mouse_event(4, 0, 0, 0, IntPtr.Zero);  // MOUSEEVENTF_LEFTUP
    }
    public static void Escape(string title) { PostMessageW(Find(title), 0x100, (IntPtr)0x1B, (IntPtr)1); System.Threading.Thread.Sleep(300); }  // WM_KEYDOWN
    public static void Minimize(string title) { ShowWindow(Find(title), 7); System.Threading.Thread.Sleep(500); }  // SW_SHOWMINNOACTIVE
    public static bool IsMinimized(string title) { return IsIconic(Find(title)); }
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
# What is on the screen in a rectangle.
function Look($rect) {
  Add-Type -AssemblyName System.Drawing
  $picture = New-Object System.Drawing.Bitmap ($rect.Right - $rect.Left), ($rect.Bottom - $rect.Top)
  [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen($rect.Left, $rect.Top, 0, 0, $picture.Size)
  $picture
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
Set-Content "$work\site\pages\about.html" '<h1>About</h1>'
Repository "$work\shop"; Repository "$work\site"
1..3 | ForEach-Object { Set-Content "$work\many\n$_.conf" "number = $_" }
# Two scripts, for a menu to have a menu beside it.
New-Item -ItemType Directory -Force "$work\Roaming\DiffCode" | Out-Null
Set-Content "$work\Roaming\DiffCode\settings.ini" "language=en`nglobalScript=One`techo one`nglobalScript=Two`techo two"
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

Write-Host 'A menu beside a menu, under the resting mouse'
# "Run Script" in a project's menu: below that item, there and to its right, something changes once the scripts are listed.
# First the mouse is on the item before it, which has no menu.
[Desktop]::PointAt($main, 120, 53, $true)
Start-Sleep -Milliseconds 500
[Desktop]::PointAt($main, 160, 322, $false)
Start-Sleep -Milliseconds 1000
$below = [Desktop]::Area($main, 160, 364, 500, 40); $before = Look $below
[Desktop]::PointAt($main, 160, 348, $false)
Start-Sleep -Milliseconds 1200
$after = Look $below; Picture '4-menus'
$changed = 0
for ($x = 0; $x -lt $before.Width; $x += 2) { for ($y = 0; $y -lt $before.Height; $y += 2) { if ($before.GetPixel($x, $y) -ne $after.GetPixel($x, $y)) { $changed++ } } }
if ($changed -lt 300) { Fail "the scripts were not listed beside the menu ($changed points changed)" }
[Desktop]::Escape($main); [Desktop]::Escape($main)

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

Write-Host 'A file dragged out of the window: let go in the window itself, and on another one'
# The first file of the changes, in its folder.
Set-Content "$work\site\pages\about.html" '<h1>About the site</h1>'
[Desktop]::Place($main, 0, 0, 900, 600, $false)
[Desktop]::Place($notes, 450, 280, 560, 360, $true)
[Desktop]::PointAt($main, 380, 300, $false)
Start-Sleep -Seconds 4
Picture '7-before'
[Desktop]::Drag($main, 380, 103, $main, 420, 260)
Start-Sleep -Seconds 4
# Pressed, the file is the one that shows.
$main = 'about.html — site — DiffCode'
Windows (@($notes, $plan, $page, $main, $pair, $codex) + $three); Picture '7-same-window'
[Desktop]::Drag($main, 380, 103, $notes, 200, 200)
$about = 'about.html — pages — DiffCode'
Windows (@($notes, $plan, $page, $main, $pair, $codex, $about) + $three); Picture '7-another-window'

Write-Host 'A terminal another program asks for'
$settings = "$work\Roaming\DiffCode\settings.ini"
# What a program got: git writes it down.
$task = 'Fix it & echo made > made; $(x) "q" 100% %PATH% ^ | (y)'
function Terminal([string]$arguments) {
  $asked = Start-Process $Program -ArgumentList "terminal $arguments" -WorkingDirectory "$work\shop" -PassThru -RedirectStandardError "$work\said.txt" -RedirectStandardOutput "$work\help.txt"
  $null = $asked.Handle
  if (-not $asked.WaitForExit(20000)) { Fail "still running: terminal $arguments"; return }
  $script:code = $asked.ExitCode; $script:said = "$(Get-Content -Raw "$work\said.txt" -Encoding utf8)"
}
function Got([string]$file, [string]$value) {
  for ($i = 0; $i -lt 200 -and -not (Test-Path "$work\$file"); $i++) { Start-Sleep -Milliseconds 100 }
  Start-Sleep -Milliseconds 300
  $is = if (Test-Path "$work\$file") { git config --file "$work\$file" test.value } else { 'nothing' }
  if ($is -cne $value) { Fail "it got `"$is`", not `"$value`"" }
}
function Asking([string]$file, [string]$value) { "git config --file `"$work\$file`" test.value `"$($value.Replace('"', '\"'))`"" }
Terminal "-- $(Asking 'never' 'x')"
if ($code -ne 1 -or $said -notmatch 'Allow DiffCode terminal') { Fail "not allowed yet, and it said $code`: $said" }
Terminal '--no-such -- x'
if ($code -ne 2 -or $said -notmatch '--no-such') { Fail "written wrong, and it said $code`: $said" }
Set-Content $settings (@(Get-Content $settings -Encoding utf8 | Where-Object { $_ -notmatch '^terminalFromCommandLine=' }) + 'terminalFromCommandLine=true') -Encoding utf8NoBOM
# Where the window that stays in front of all does not cover it.
[Desktop]::Click($page, 800, 400) | Out-Null; InFront $page
Terminal "--background --title Task -- $(Asking 'one' $task)"
if ($code -ne 0) { Fail "it said $code`: $said" }
Got 'one' $task; InFront $page; Picture '8-background'
[Desktop]::Minimize($main)
Terminal "--background --close -- $(Asking 'two' $task)"
Got 'two' $task
if (-not [Desktop]::IsMinimized($main)) { Fail 'the window came back for a terminal in the background' }
Terminal "--title Task -- $(Asking 'three' $task)"
Got 'three' $task
$main = 'plan.md — shop — DiffCode'
InFront $main; Start-Sleep 1; Windows (@($notes, $plan, $page, $main, $pair, $codex, $about) + $three); Picture '8-terminal'
# One word: a line as typed at the prompt.
Terminal "`"git config --file ../four test.value typed`""
if ($code -ne 2) { Fail "without -- it said $code" }
Terminal "-- `"git config --file ../four test.value typed`""
Got 'four' 'typed'
if ((Test-Path "$work\never") -or (Test-Path "$work\shop\made")) { Fail 'what should not run ran' }

Write-Host 'Closed, one after the other'
foreach ($title in @($about, $codex, $pair, $notes, $plan, $page, $main) + $three) { [Desktop]::Close($title) }
Windows @()
for ($i = 0; $i -lt 100 -and (Get-Process DiffCode -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 100 }
if (Get-Process DiffCode -ErrorAction SilentlyContinue) { Fail 'DiffCode is still running'; Stop-Process -Name DiffCode -Force }

Write-Host 'A terminal in the background, with DiffCode not running'
Open "$work\notes\design.md" | Out-Null
Windows $notes; InFront $notes
$main = 'shop — DiffCode'
Terminal "--background -- $(Asking 'five' $task)"
Got 'five' $task; InFront $notes
if (-not [Desktop]::IsMinimized($main)) { Fail "the main window is not on the taskbar alone: $([Desktop]::Titles() -join ', ')" }
Terminal "-- $(Asking 'six' $task)"
Got 'six' $task; InFront $main; Start-Sleep 1; Windows $notes, $main; Picture '9-not-running'
[Desktop]::Close($notes); [Desktop]::Close($main)
Windows @()
for ($i = 0; $i -lt 100 -and (Get-Process DiffCode -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 100 }
if (Get-Process DiffCode -ErrorAction SilentlyContinue) { Fail 'DiffCode is still running'; Stop-Process -Name DiffCode -Force }
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue

if ($script:failed) { exit 1 }
Write-Host 'All as it should be'
