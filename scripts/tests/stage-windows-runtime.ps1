# Offline checks for scripts/stage-windows-runtime.ps1. The network, dotnet
# and the package hash are stubbed; the cache handling and extraction are real.
# Each run works in its own directory under target/, which Git ignores.
$ErrorActionPreference = 'Stop'
$scripts = Split-Path -Parent $PSScriptRoot
$source = Join-Path $scripts 'stage-windows-runtime.ps1'
$pinned = [regex]::Match((Get-Content -Raw -LiteralPath $source), "'([0-9A-F]{128})'").Groups[1].Value
if (!$pinned) { throw 'No pinned SHA-512 in the staging script' }

$sandbox = Join-Path (Split-Path -Parent $scripts) "target/stage-test/$([guid]::NewGuid().ToString('N'))"
$temp = Join-Path $sandbox 'temp'
$script = Join-Path $sandbox 'repo/scripts/stage-windows-runtime.ps1'
$stage = Join-Path $sandbox 'repo/src-tauri/lib/windows-x64'
$good = Join-Path $sandbox 'good.nupkg'
$cacheName = 'microsoft.ml.onnxruntime.1.31.0.nupkg'
$cache = Join-Path $temp $cacheName
$saved = $env:TMP, $env:TEMP, $env:PATH

$state = @{ Network = 'good'; Downloads = 0; Sdks = '8.0.100 [C:\sdk]'; VerifyExit = 0 }
function Invoke-WebRequest([string]$Uri, [string]$OutFile) {
    $state.Downloads++
    if ($state.Network -eq 'good') { Copy-Item -LiteralPath $good -Destination $OutFile; return }
    Set-Content -LiteralPath $OutFile -Value 'partial'
    throw 'connection lost'
}
function Get-FileHash([string]$Algorithm, [string]$LiteralPath) {
    $real = Microsoft.PowerShell.Utility\Get-FileHash -LiteralPath $LiteralPath
    $match = $real.Hash -eq (Microsoft.PowerShell.Utility\Get-FileHash -LiteralPath $good).Hash
    @{ Hash = if ($match) { $pinned } else { 'mismatch' } }
}
function dotnet {
    if ($args[0] -eq '--list-sdks') { $global:LASTEXITCODE = 0; return $state.Sdks }
    $global:LASTEXITCODE = $state.VerifyExit
}

function Assert([bool]$Condition, [string]$What) { if (!$Condition) { throw "FAILED: $What" } }
function Assert-Throws([string]$Pattern, [hashtable]$Arguments = @{}) {
    $message = $null
    try { & $script @Arguments 3>$null } catch { $message = $_.Exception.Message }
    Assert ($message -match $Pattern) "expected an error matching '$Pattern', got '$message'"
}
function Get-TempNames { @(Get-ChildItem -LiteralPath $temp | ForEach-Object Name) -join ',' }

try {
    New-Item -ItemType Directory -Path $temp, (Split-Path -Parent $script) | Out-Null
    Copy-Item -LiteralPath $source -Destination $script
    Set-Content -LiteralPath (Join-Path $sandbox 'repo/LICENSE') -Value 'license'
    $zip = [IO.Compression.ZipFile]::Open($good, 'Create')
    foreach ($entry in 'runtimes/win-x64/native/onnxruntime.dll', 'LICENSE', 'ThirdPartyNotices.txt') {
        $writer = [IO.StreamWriter]::new($zip.CreateEntry($entry).Open())
        $writer.Write($entry)
        $writer.Dispose()
    }
    $zip.Dispose()
    $env:TMP = $env:TEMP = $temp

    # An interrupted download leaves nothing behind, and the next run recovers.
    $state.Network = 'interrupted'
    Assert-Throws 'connection lost'
    Assert ((Get-TempNames) -eq '') "interrupted download left: $(Get-TempNames)"
    $state.Network = 'good'
    & $script
    Assert (Test-Path -LiteralPath (Join-Path $stage 'onnxruntime.dll')) 'the retry did not stage the DLL'
    Assert ((Get-TempNames) -eq $cacheName) "after the retry: $(Get-TempNames)"

    # A verified cache is used without the network.
    $state.Downloads = 0
    & $script
    Assert ($state.Downloads -eq 0) 'a valid cache was downloaded again'

    # A truncated cache survives a failed download and yields to a good one.
    Set-Content -LiteralPath $cache -Value 'truncated'
    $state.Network = 'interrupted'
    Assert-Throws 'connection lost'
    Assert ((Get-Content -LiteralPath $cache) -eq 'truncated') 'the old cache was lost'
    Assert ((Get-TempNames) -eq $cacheName) "failed replacement left: $(Get-TempNames)"
    $state.Network = 'good'
    & $script 3>$null
    Assert ((Get-FileHash -LiteralPath $cache).Hash -eq $pinned) 'the truncated cache was not replaced'

    # A supplied package that fails verification is fatal, with no fallback.
    $bad = Join-Path $sandbox 'bad.nupkg'
    Set-Content -LiteralPath $bad -Value 'bad'
    $state.Downloads = 0
    Assert-Throws 'Unexpected Microsoft ONNX Runtime package hash' @{ Package = $bad }
    Assert ($state.Downloads -eq 0) 'a bad supplied package fell back to a download'

    # A package with the right hash but a rejected signature is never accepted.
    Remove-Item -LiteralPath $cache
    $state.VerifyExit = 1
    Assert-Throws 'signature verification failed'
    Assert ((Get-TempNames) -eq '') "a rejected signature left: $(Get-TempNames)"
    Assert-Throws 'signature verification failed' @{ Package = $good }
    $state.VerifyExit = 0

    # A runtime without an SDK is reported before any download.
    $state.Downloads = 0
    $state.Sdks = $null
    Assert-Throws 'Install the \.NET SDK'
    Assert ($state.Downloads -eq 0) 'downloaded with only the .NET runtime'

    # A missing dotnet is reported before any download.
    Remove-Item -LiteralPath Function:\dotnet
    $env:PATH = ''
    Assert-Throws 'Install the \.NET SDK'
    Assert ($state.Downloads -eq 0) 'downloaded without the .NET SDK'
    Write-Host 'stage-windows-runtime: all checks passed'
} finally {
    $env:TMP, $env:TEMP, $env:PATH = $saved
}
