# Run against a local build in an isolated profile. No real client is registered.
param([ValidateSet('debug','release')][string]$Profile = 'debug')
$ErrorActionPreference = 'Stop'
$bin = (Resolve-Path "$PSScriptRoot\..\..\target\$Profile").Path
$identity = "mdfast-test-$([guid]::NewGuid().ToString('N'))"
$profileDir = Join-Path ([IO.Path]::GetTempPath()) $identity
$folder = Join-Path $profileDir 'mdfast\ai'
New-Item -ItemType Directory -Path $folder -Force | Out-Null
Set-Content -LiteralPath "$folder\preferences.json" -Value '{"review":true}' -Encoding utf8NoBOM
$previousUser = $env:USERNAME
$previousData = $env:APPDATA
$editor = $null
$agent = $null
function Send-AgentRequest([int]$Id,[string]$Method,[hashtable]$Parameters) {
    $request = @{jsonrpc='2.0';id=$Id;method=$Method;params=$Parameters}
    $agent.StandardInput.WriteLine(($request | ConvertTo-Json -Compress -Depth 8))
    $task = $agent.StandardOutput.ReadLineAsync()
    if (!$task.Wait(20000)) { throw "Timeout for $Method" }
    $reply = $task.Result | ConvertFrom-Json
    if ($reply.id -ne $Id -or $reply.error) { throw "RPC error for $Method" }
    return $reply.result
}

try {
    $env:USERNAME = $identity
    $env:APPDATA = $profileDir
    $editor = Start-Process -FilePath "$bin\mdfast.exe" -WindowStyle Hidden -PassThru
    if ($editor.WaitForExit(1800)) {throw "Editor exited before connecting"}
    $start = [Diagnostics.ProcessStartInfo]::new("$bin\mdfast-mcp.exe")
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
    $agent = [Diagnostics.Process]::Start($start)
    $null = Send-AgentRequest 1 initialize @{clientInfo=@{name='Test'};protocolVersion='2025-11-25'}
    $agent.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    $params = @{name='mdfast_open_markdown';arguments=@{title='Plan.md';kind='implementation_plan';content="# Zażółć"}}
    $result = Send-AgentRequest 2 'tools/call' $params
    if ($result.isError) {throw $result.content[0].text}
    $doc = $result.content[0].text | ConvertFrom-Json
    if (!$doc.document_id -or $doc.review.status -ne 'pending') {throw 'Expected a pending review'}
    $argsForDoc = @{document_id=$doc.document_id}
    $read = Send-AgentRequest 3 'tools/call' @{name='mdfast_get_document';arguments=$argsForDoc}
    if (!$read.isError) {throw 'Read access without a shared snapshot'}
    $file = Join-Path $profileDir 'Second plan.md'
    Set-Content -LiteralPath $file -Value '# File'
    $open = @{name='mdfast_open_file';arguments=@{path=$file}}
    $first = Send-AgentRequest 4 'tools/call' $open
    $second = Send-AgentRequest 5 'tools/call' $open
    if ($first.isError -or $first.content[0].text -ne $second.content[0].text) {throw 'File tab was not reused'}
    $result = Send-AgentRequest 6 'tools/call' @{name='mdfast_detach_document';arguments=$argsForDoc}
    if ($result.isError -or $editor.HasExited) {throw 'Editor disconnected'}
    Write-Output 'MCP and native editor smoke test passed.'
} finally {
    $env:USERNAME = $previousUser
    $env:APPDATA = $previousData
    if ($agent) { $agent.StandardInput.Close(); if (!$agent.WaitForExit(3000)) { $agent.Kill() } }
    if ($editor -and !$editor.HasExited) { $editor.Kill(); $editor.WaitForExit() }
    if ((Resolve-Path -LiteralPath $profileDir).Path -eq $profileDir -and (Split-Path -Leaf $profileDir) -eq $identity) {
        Remove-Item -LiteralPath $profileDir -Recurse -Force
    }
}
