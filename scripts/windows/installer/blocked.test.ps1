$ErrorActionPreference = "Stop"
$windows = Split-Path -Parent $PSScriptRoot
. (Join-Path $windows "inno-compiler.ps1")

$folder = Join-Path $env:LOCALAPPDATA "Programs\Ardia"
$entry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{47A92F18-32B0-4548-A1EF-72C217FE1836}_is1"
if ((Test-Path -LiteralPath $folder) -or (Test-Path -LiteralPath $entry)) { throw "Ardia is already installed for this user" }

function Edit-Once([string]$text, [string]$from, [string]$to) {
  if ($text.Split($from).Count -ne 2) { throw "Ardia.iss doesn't have '$from' exactly once" }
  return $text.Replace($from, $to)
}

function Invoke-Compiler([string[]]$arguments) {
  & $iscc @arguments
  if ($LASTEXITCODE -ne 0) { throw "ISCC exited with $LASTEXITCODE" }
}

$scratch = Join-Path ([System.IO.Path]::GetTempPath()) ("ardia-blocked-" + [guid]::NewGuid().ToString("N"))
$source = Join-Path $scratch "source"
New-Item -ItemType Directory -Force -Path $source | Out-Null
try {
  $iscc = Find-InnoCompiler (Get-InnoCandidates (Join-Path $scratch "inno")) { param($candidate) Test-InnoCompiler $candidate $scratch }
  if (-not $iscc) { throw "no Inno Setup 6.3 or later was found" }

  $probe = Join-Path $scratch "probe.iss"
  [System.IO.File]::WriteAllText($probe, @"
[Setup]
AppName=Ardia reopen probe
AppVersion=1
DefaultDirName={tmp}
PrivilegesRequired=lowest
OutputDir=.
OutputBaseFilename=probe
[Code]
function InitializeSetup: Boolean;
begin
  SaveStringToFile(ExpandConstant('{src}\reopened.txt'), 'yes', False);
  Result := False;
end;
"@)
  Invoke-Compiler "/Q", $probe
  $program = Join-Path $scratch "probe.exe"
  Copy-Item -LiteralPath $program -Destination (Join-Path $source "Ardia.exe")
  foreach ($name in "ArdiaApp.dll", "chrome_elf.dll", "chrome.dll") { [System.IO.File]::WriteAllText((Join-Path $source $name), "new") }

  $script = [System.IO.File]::ReadAllText((Join-Path $PSScriptRoot "Ardia.iss"))
  $open = "CreateFile(Path, `$A0000000, 1, 0, 3,"
  $cases = @(
    @{ Name = "a file Windows won't map"; Code = 193; Script = $script },
    @{ Name = "a file Windows won't open"; Code = 80; Script = (Edit-Once $script $open $open.Replace("0, 3,", "0, 1,")) },
    @{ Name = "a file setup can't unpack"; Code = -1; Script = (Edit-Once $script "'ArdiaApp.dll', 'chrome_elf.dll'" "'missing.dll', 'chrome_elf.dll'") },
    @{ Name = "a block while Windows shuts down"; Code = 193; Script = (Edit-Once $script 'GetSystemMetrics($2000)' 'GetSystemMetrics(0)'); StaysClosed = $true }
  )
  foreach ($case in $cases) {
    $variant = Join-Path $scratch "blocked-$($case.Code).iss"
    [System.IO.File]::WriteAllText($variant, (Edit-Once $case.Script "1260, 4551," "1260, $($case.Code),"))
    Invoke-Compiler "/Q", "/DSource=$source", "/DOut=$scratch", "/DCpu=$($case.Code)", "/DAllowed=x64compatible", "/DVersion=2", "/DIcon=$(Join-Path $windows "engine\inputs\Ardia.ico")", "/DCompressionLevel=none", "/DSolidCompressionMode=no", "/DNoLzmaThreads", $variant
    $setup = Join-Path $scratch "Ardia-Setup-$($case.Code).exe"

    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    Copy-Item -LiteralPath $program -Destination (Join-Path $folder "Ardia.exe")
    [System.IO.File]::WriteAllText((Join-Path $folder "ArdiaApp.dll"), "old")
    Remove-Item -LiteralPath "$setup.blocked" -Force -ErrorAction SilentlyContinue
    $run = Start-Process -FilePath $setup -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/relaunch=1" -Wait -PassThru
    if ($run.ExitCode -ne 7) { throw "$($case.Name): setup exited with $($run.ExitCode), not 7" }
    $note = [System.IO.File]::ReadAllText("$setup.blocked")
    if ($note -ne "$($case.Code)") { throw "$($case.Name): the note says '$note'" }
    $reopened = Join-Path $folder "reopened.txt"
    $deadline = (Get-Date).AddSeconds($(if ($case.StaysClosed) { 3 } else { 30 }))
    while (-not (Test-Path -LiteralPath $reopened) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100 }
    $left = (Get-ChildItem -LiteralPath $folder -Force | Sort-Object Name | ForEach-Object { $_.Name }) -join ", "
    $expected = if ($case.StaysClosed) { "Ardia.exe, ArdiaApp.dll" } else { "Ardia.exe, ArdiaApp.dll, reopened.txt" }
    if ($left -ne $expected) { throw "$($case.Name): $folder has $left" }
    if ([System.IO.File]::ReadAllText((Join-Path $folder "ArdiaApp.dll")) -ne "old") { throw "$($case.Name): the old version was replaced" }
    if (Test-Path -LiteralPath $entry) { throw "$($case.Name): setup registered an install" }
    $deadline = (Get-Date).AddSeconds(30)
    while (Test-Path -LiteralPath $folder) {
      try { Remove-Item -LiteralPath $folder -Recurse -Force } catch {
        if ((Get-Date) -ge $deadline) { throw }
        Start-Sleep -Milliseconds 100
      }
    }
    Write-Host "blocked installer: $($case.Name) leaves the old version as it was"
  }
} finally {
  $uninstaller = Join-Path $folder "unins000.exe"
  if (Test-Path -LiteralPath $uninstaller) { Start-Process -FilePath $uninstaller -ArgumentList "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART" -Wait }
  Remove-Item -LiteralPath $folder, $scratch -Recurse -Force -ErrorAction SilentlyContinue
}
