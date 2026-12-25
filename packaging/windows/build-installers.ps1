param(
    [Parameter(Mandatory)][string]$Version,
    [ValidateSet('debug','release')][string]$Profile = 'release'
)
$ErrorActionPreference = 'Stop'
$compiler = (Get-Command iscc -ErrorAction SilentlyContinue).Source
if (!$compiler) { $compiler = 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe' }
if (!(Test-Path -LiteralPath $compiler)) {
    if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Install Inno Setup 6 to build the installers.' }
    choco install innosetup -y --no-progress
    if ($LASTEXITCODE) { throw 'Inno Setup installation failed' }
}
$bin = (Resolve-Path "$PSScriptRoot\..\..\target\$Profile").Path
foreach ($script in 'mdfast-ai.iss','mdfast.iss') {
    & $compiler "/DAppVersion=$Version" "/DBinDir=$bin" "$PSScriptRoot\$script"
    if ($LASTEXITCODE) { throw "ISCC failed for $script" }
}
