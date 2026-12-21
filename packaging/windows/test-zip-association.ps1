param([string]$Archive)
$ErrorActionPreference = "Stop"
$root = Join-Path ([IO.Path]::GetTempPath()) ("mdfast-zip-" + [guid]::NewGuid())
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $dir = Join-Path $root "unpacked app"
    if ($Archive) {
        Expand-Archive -LiteralPath $Archive -DestinationPath $dir
    } else {
        New-Item -ItemType Directory -Path $dir | Out-Null
        Copy-Item -LiteralPath "$PSScriptRoot\register-md-association.ps1" -Destination $dir
        New-Item -ItemType File -Path "$dir\mdfast.exe" | Out-Null
    }
    $resolved = & "$dir\register-md-association.ps1" -ResolveOnly
    if ($resolved -ne (Join-Path $dir "mdfast.exe")) {
        throw "Expected the executable next to the unzipped script, got $resolved"
    }
    Write-Output "ZIP executable lookup passed."
} finally {
    $resolvedRoot = (Resolve-Path -LiteralPath $root).Path
    if ($resolvedRoot -eq $root -and (Split-Path -Leaf $resolvedRoot) -like "mdfast-zip-*") {
        Remove-Item -LiteralPath $resolvedRoot -Recurse -Force
    }
}
