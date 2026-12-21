param(
    [string]$ExePath = "",
    [switch]$Uninstall,
    [switch]$ResolveOnly
)

$ErrorActionPreference = "Stop"
$classes = "HKCU:\Software\Classes"

if ($Uninstall) {
    Remove-Item "$classes\mdfast.Markdown" -Recurse -Force -ErrorAction SilentlyContinue
    foreach ($ext in @(".md", ".markdown")) {
        Remove-ItemProperty -Path "$classes\$ext\OpenWithProgids" -Name "mdfast.Markdown" -ErrorAction SilentlyContinue
    }
    Remove-Item "$classes\SystemFileAssociations\.md\shell\OpenWithMdfast" -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item "$classes\SystemFileAssociations\.markdown\shell\OpenWithMdfast" -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item "$classes\*\shell\OpenWithMdfast" -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "Removed mdfast file association and context menu entries for current user."
    exit 0
}

if ([string]::IsNullOrWhiteSpace($ExePath)) {
    $ExePath = Join-Path $PSScriptRoot "mdfast.exe"
    if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
        $ExePath = Join-Path $PSScriptRoot "..\..\target\release\mdfast.exe"
    }
}

if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
    throw "Binary not found at: $ExePath. Run 'cargo build --release -p md-app' first."
}
$ExePath = (Resolve-Path -LiteralPath $ExePath).Path
if ($ResolveOnly) {
    return $ExePath
}

New-Item -Path "$classes\mdfast.Markdown\DefaultIcon" -Force | Out-Null
New-Item -Path "$classes\mdfast.Markdown\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "$classes\mdfast.Markdown" -Name "(Default)" -Value "Markdown Document"
Set-ItemProperty -Path "$classes\mdfast.Markdown\DefaultIcon" -Name "(Default)" -Value "`"$ExePath`",0"
Set-ItemProperty -Path "$classes\mdfast.Markdown\shell\open\command" -Name "(Default)" -Value "`"$ExePath`" `"%1`""

# Register .md / .markdown OpenWithProgids cleanly without hijacking defaults forcibly.
foreach ($ext in @(".md", ".markdown")) {
    New-Item -Path "$classes\$ext\OpenWithProgids" -Force | Out-Null
    Set-ItemProperty -Path "$classes\$ext\OpenWithProgids" -Name "mdfast.Markdown" -Value ""
}

# Explorer context menu entry ("Open with mdfast") for .md and .markdown files.
foreach ($ext in @(".md", ".markdown")) {
    New-Item -Path "$classes\SystemFileAssociations\$ext\shell\OpenWithMdfast\command" -Force | Out-Null
    Set-ItemProperty -Path "$classes\SystemFileAssociations\$ext\shell\OpenWithMdfast" -Name "(Default)" -Value "Open with mdfast"
    Set-ItemProperty -Path "$classes\SystemFileAssociations\$ext\shell\OpenWithMdfast" -Name "Icon" -Value "`"$ExePath`",0"
    Set-ItemProperty -Path "$classes\SystemFileAssociations\$ext\shell\OpenWithMdfast\command" -Name "(Default)" -Value "`"$ExePath`" `"%1`""
}

Write-Host "Registered mdfast for .md / .markdown Open-With and Explorer context menu (HKCU)."
