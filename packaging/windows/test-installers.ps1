param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Only run the installation lifecycle test on an isolated GitHub-hosted Windows runner.'
}
$root = Join-Path $env:RUNNER_TEMP ("mdfast install " + [guid]::NewGuid())
$dist = "$PSScriptRoot\..\..\target\installer"
$base = "$dist\mdfast-$Version-setup-x64.exe"
$addon = "$dist\mdfast-ai-$Version-setup-x64.exe"
$exe = Join-Path $root 'mdfast.exe'
$bridge = Join-Path $root 'mdfast-mcp.exe'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$baseKey = "$uninstall\{8F9F4A54-7D1B-49A1-9E2E-1B0D1D8D3001}_is1"
$aiKey = "$uninstall\{AA9E7520-65F2-4560-B837-0528F8CF3B0E}_is1"

function Invoke-SetupTest([string]$File, [string]$Options = '') {
    $proc = Start-Process -FilePath $File -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART $Options" -Wait -PassThru -WindowStyle Hidden
    if ($proc.ExitCode -ne 0) { throw "$File failed with $($proc.ExitCode)" }
}

function Assert-Installation([bool]$Editor, [bool]$BridgeInstalled) {
    if ((Test-Path $exe) -ne $Editor -or (Test-Path $baseKey) -ne $Editor) { throw 'Unexpected editor installation state' }
    if ((Test-Path $bridge) -ne $BridgeInstalled -or (Test-Path $aiKey) -ne $BridgeInstalled) { throw 'Unexpected AI installation state' }
}

$destination = '/DIR="' + $root + '"'
Invoke-SetupTest $base $destination
Assert-Installation $true $false
$hash = (Get-FileHash $exe).Hash
Invoke-SetupTest $addon
Assert-Installation $true $true
Invoke-SetupTest "$root\ai-uninstall\unins000.exe"
Assert-Installation $true $false
if ((Get-FileHash $exe).Hash -ne $hash) { throw 'The AI installer modified the editor' }
Invoke-SetupTest $base "$destination /TASKS=ai"
Assert-Installation $true $true
Invoke-SetupTest "$root\unins000.exe"
Assert-Installation $false $true
Invoke-SetupTest "$root\ai-uninstall\unins000.exe"
Assert-Installation $false $false
