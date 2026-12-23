# Has Microsoft Defender look at the programs in a folder, as it does on a user's computer: a new, unsigned one is now
# and then taken for a trojan by mistake (#164), and we want to know that before a release does. Removes nothing, sends
# nothing, and fails when something is found.
#
# By hand: powershell -ExecutionPolicy Bypass -File windows\installer\defender-scan.ps1 <folder>
param([Parameter(Mandatory)][string]$Folder)
$ErrorActionPreference = 'Stop'

# The newest engine is under ProgramData; the one that came with Windows is the fallback.
$engines = Get-ChildItem "$env:ProgramData\Microsoft\Windows Defender\Platform" -Directory -ErrorAction SilentlyContinue |
  Where-Object Name -match '^\d+(\.\d+){3}' | Sort-Object { [version]($_.Name -replace '-.*') } -Descending |
  ForEach-Object { Join-Path $_.FullName 'MpCmdRun.exe' }
$defender = @($engines) + "$env:ProgramFiles\Windows Defender\MpCmdRun.exe" | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $defender) { throw 'Microsoft Defender is not installed here' }

# What it finds in a file. Its exit code is 2 for a threat and for a scan that failed: only the text tells them apart.
function Scan([string]$File) {
  foreach ($try in 1, 2) {
    $said = & $defender -Scan -ScanType 3 -File $File -DisableRemediation 2>&1 | Out-String
    $code = $LASTEXITCODE
    $threats = @([regex]::Matches($said, '(?m)^Threat\s*:\s*(.+?)\s*$') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
    if ($code -eq 0 -or $threats) { break }
    if ($try -eq 1) { Start-Sleep -Seconds 20 }
  }
  [pscustomobject]@{ Code = $code; Threats = $threats; Said = $said }
}

# GitHub's machines have it installed with everything turned off. Not on anybody's own computer: this changes settings,
# and the test file sets off an alarm.
if ($env:GITHUB_ACTIONS) {
  & $defender -SignatureUpdate | Out-Null
  if ($LASTEXITCODE -ne 0) { Write-Host '::warning::The definitions could not be updated; the ones already here are used' }
  # Most of what is taken for a trojan by mistake, Microsoft's servers say, when asked about a file they do not know.
  try { Set-MpPreference -MAPSReporting Advanced -SubmitSamplesConsent NeverSend } catch { Write-Host "::warning::Its servers are not asked: $_" }
  # It has to find the harmless file that every antivirus knows, or finding nothing would mean nothing. The text is put
  # together here, so that this script is not taken for it.
  $check = Join-Path $env:RUNNER_TEMP 'defender-check.txt'
  [IO.File]::WriteAllText($check, 'X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR-STANDARD-' + 'ANTIVIRUS-TEST-FILE!$H+H*')
  $result = Scan $check
  if (-not $result.Threats) { throw "Defender does not find the test file, so finding nothing means nothing:`n$($result.Said)" }
  Write-Host "The test file is found: $($result.Threats -join ', ')"
}
$status = Get-MpComputerStatus
Write-Host "Engine $($status.AMEngineVersion), definitions $($status.AntivirusSignatureVersion) of $($status.AntivirusSignatureLastUpdated)"

$files = @(Get-ChildItem $Folder -Recurse -File | Where-Object { $_.Extension -in '.exe', '.zip' })
if (-not $files) { throw "No programs in $Folder" }
$bad = 0
foreach ($file in $files) {
  $result = Scan $file.FullName
  if ($result.Threats) {
    $bad++
    Write-Host "::error::Defender takes $($file.Name) for $($result.Threats -join ', ')"
  } elseif ($result.Code -ne 0) {
    $bad++
    Write-Host "::error::Defender could not scan $($file.Name) (exit code $($result.Code))"
    Write-Host $result.Said
  } else {
    Write-Host "$($file.FullName): nothing found"
  }
}
exit [int]($bad -gt 0)
