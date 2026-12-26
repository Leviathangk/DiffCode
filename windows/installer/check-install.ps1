# Installs DiffCode with its Setup for the current user, looks at what Explorer's Open with lists and what a double click
# opens for the file types it registers, installs it again as an update does, and takes it off. What a double click opens
# may not change. The Windows workflow runs it; it is not for a computer that has DiffCode.
#
#   pwsh windows\installer\check-install.ps1 <DiffCode-Setup-x64.exe>
param([Parameter(Mandatory)][string]$Setup, [string]$Name = 'DiffCode', [string]$Script = "$PSScriptRoot\DiffCode.iss", [string[]]$Options = @())
$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path $Setup).Path

Add-Type -TypeDefinition @'
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Explorer {
    [ComImport, Guid("F04061AC-1659-4a3f-A954-775AA57FC083"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAssocHandler {
        void GetName([MarshalAs(UnmanagedType.LPWStr)] out string name);
        void GetUIName([MarshalAs(UnmanagedType.LPWStr)] out string name);
    }
    [ComImport, Guid("973810ae-9599-4b88-9e4d-6ee98c9552da"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IEnumAssocHandlers {
        [PreserveSig] int Next(int count, [MarshalAs(UnmanagedType.Interface)] out IAssocHandler handler, out int fetched);
    }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)]
    static extern void SHAssocEnumHandlers(string extension, int filter, out IEnumAssocHandlers handlers);
    [DllImport("shlwapi.dll", CharSet = CharSet.Unicode)]
    static extern int AssocQueryStringW(int flags, int what, string of, string verb, StringBuilder answer, ref int length);

    // The programs Open with lists for an extension: their paths, and their names there, which take a while.
    public static string[] OpenWith(string extension, bool named) {
        var found = new List<string>();
        IEnumAssocHandlers handlers;
        SHAssocEnumHandlers(extension, 1, out handlers);  // ASSOC_FILTER_RECOMMENDED
        IAssocHandler handler;
        int fetched;
        while (handlers.Next(1, out handler, out fetched) == 0 && fetched == 1) {
            string path, name = null;
            handler.GetName(out path);
            if (named) handler.GetUIName(out name);
            found.Add(named ? name + " (" + path + ")" : path);
        }
        return found.ToArray();
    }

    // What a double click on a file with that extension goes by: the type's name and command.
    public static string DoubleClick(string extension) {
        return Ask(0, 20, extension) + " " + Ask(0, 1, extension);  // ASSOCSTR_PROGID, ASSOCSTR_COMMAND
    }

    // The command a program chosen in Open with runs.
    public static string Command(string program) {
        return Ask(2, 1, program);  // ASSOCF_OPEN_BYEXENAME
    }

    static string Ask(int flags, int what, string of) {
        var answer = new StringBuilder(2048);
        int length = answer.Capacity;
        return AssocQueryStringW(flags, what, of, null, answer, ref length) == 0 ? answer.ToString() : "-";
    }
}
'@

$folder = "$env:LOCALAPPDATA\Programs\$Name"
$program = "$folder\$Name.exe"
$key = "HKCU:\Software\Classes\Applications\$Name.exe"
if ((Test-Path $program) -or (Test-Path $key)) { throw "$Name is installed here already" }
$classes = 'HKCU:\Software\Classes'
$types = @(Select-String -Path $Script -Pattern '^#define FileTypes FileTypes \+ "(.+) "$' |
  ForEach-Object { $_.Matches[0].Groups[1].Value -split ' ' } | ForEach-Object { ".$_" })
if ($types.Count -lt 100) { throw "Only $($types.Count) file types in $Script" }
$script:failed = 0
# Asked of the registry itself: Test-Path takes half a second for a key.
function HasKey([string]$path) {
  $found = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Software\Classes\$path")
  if ($found) { $found.Close() }
  [bool]$found
}
function Fail([string]$what) { $script:failed++; Write-Host "FAILED: $what" }
function Listed([string]$type) { [Explorer]::OpenWith($type, $false) -contains $program }
function Run([string]$exe, [string[]]$arguments) {
  $process = Start-Process $exe -ArgumentList $arguments -Wait -PassThru
  if ($process.ExitCode) { throw "$exe ended with $($process.ExitCode)" }
}
function Look([string]$when, [string[]]$asked) {
  $missing = @($asked | Where-Object { -not (Listed $_) })
  if ($missing) { Fail "$when`: Open with does not list $Name for $missing" }
  $changed = @($types | Where-Object { [Explorer]::DoubleClick($_) -ne $before[$_] })
  if ($changed) { Fail "$when`: a double click does something else for $changed, such as $([Explorer]::DoubleClick($changed[0]))" }
  foreach ($type in '.png', '.zip', '.exe') { if (Listed $type) { Fail "$when`: Open with lists $Name for $type" } }
  $command = [Explorer]::Command("$Name.exe")
  if ($command -ne "`"$program`" `"%1`"") { Fail "$when`: Open with runs $command" }
}

# Another program's own type, the only one two of the types have: that is what opens them, and stays it.
$other = $types | Where-Object { -not (Test-Path "Registry::HKEY_CLASSES_ROOT\$_") } | Select-Object -First 2
New-Item "$classes\DiffCodeCheck.File\shell\open\command" -Force -Value '"C:\Windows\System32\notepad.exe" "%1"' | Out-Null
foreach ($type in $other) {
  New-Item "$classes\$type\OpenWithProgids" -Force | Out-Null
  New-ItemProperty "$classes\$type\OpenWithProgids" -Name 'DiffCodeCheck.File' -Value '' | Out-Null
}

# Explorer is asked about every type once, and then about some of them: it takes a while to answer.
$some = @(0..($types.Count - 1) | Where-Object { $_ % 12 -eq 0 } | ForEach-Object { $types[$_] })
$before = @{}
foreach ($type in $types) { $before[$type] = [Explorer]::DoubleClick($type) }
$had = @($types | Where-Object { HasKey $_ })
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
$install = $quiet + '/CURRENTUSER' + $Options
Run $Setup $install
Look 'Installed' $types
Write-Host "Two types only another program had: $other, opened by $([Explorer]::DoubleClick($other[0]))"
foreach ($type in $other[0], '.txt', '.md') { Write-Host "Open with for $type`: $([Explorer]::OpenWith($type, $true) -join ', ')" }

# A type an earlier version registered and this one no longer does.
New-ItemProperty "$key\SupportedTypes" -Name '.gone' -Value '' | Out-Null
Run $Setup $install
Look 'Installed again' $some
if ((Get-Item "$key\SupportedTypes").Property -contains '.gone') { Fail 'a type no longer registered is still there' }

Run "$folder\unins000.exe" $quiet
for ($i = 0; $i -lt 40 -and (Test-Path $program); $i++) { Start-Sleep -Milliseconds 500 }
if (Test-Path $program) { Fail 'the program is still there' }
if (Test-Path $key) { Fail 'the registration is still there' }
$left = @($some | Where-Object { Listed $_ })
if ($left) { Fail "Open with still lists $Name for $left" }
$changed = @($types | Where-Object { [Explorer]::DoubleClick($_) -ne $before[$_] })
if ($changed) { Fail "uninstalled, a double click does something else for $changed" }
$stray = @($types | Where-Object { ((HasKey $_) -and $_ -notin $had) -or (HasKey "$_\OpenWithList\$Name.exe") })
if ($stray) { Fail "uninstalled, there are keys left for $stray" }
$lost = @($had | Where-Object { -not (HasKey $_) })
if ($lost) { Fail "uninstalled, the keys that were there before are gone for $lost" }
foreach ($type in $other) { Remove-Item "$classes\$type" -Recurse }
Remove-Item "$classes\DiffCodeCheck.File" -Recurse

if ($script:failed) { exit 1 }
Write-Host "$($types.Count) file types, all as they should be"
