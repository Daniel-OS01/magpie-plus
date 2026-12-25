param([string]$Package)

$ErrorActionPreference = 'Stop'
# A runtime-only install has dotnet but no SDK, so it cannot verify packages
if (!(Get-Command dotnet -ErrorAction SilentlyContinue) -or !(dotnet --list-sdks)) {
    throw 'Install the .NET SDK for NuGet signature verification, then run dotnet --info.'
}
$repo = Split-Path -Parent $PSScriptRoot
$stage = Join-Path $repo 'src-tauri/lib/windows-x64'
function Confirm-RuntimePackage([string]$Path) {
    if ((Get-FileHash -Algorithm SHA512 -LiteralPath $Path).Hash -ne '27B6AB4E7FBB9EB59D67E3C5D9297D68D5B5FC16B90C2B75CB0677AF99772CAAB38F7C3CA02EC297FB9A806DD7A758AFB98258400312B9EC3479FFFBE1FED70B') {
        throw 'Unexpected Microsoft ONNX Runtime package hash'
    }
    dotnet nuget verify --all --certificate-fingerprint 9A1B131BEE0605433056A4EA3815478A8E177961A968C6C0027C1093D1FEB630 $Path | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'ONNX Runtime signature verification failed' }
}

if ($Package) {
    Confirm-RuntimePackage $Package
} else {
    $Package = Join-Path ([IO.Path]::GetTempPath()) 'microsoft.ml.onnxruntime.1.31.0.nupkg'
    $cached = $false
    if (Test-Path -LiteralPath $Package) {
        try {
            Confirm-RuntimePackage $Package
            $cached = $true
        } catch {
            # A bad cache stays until a verified download replaces it
            Write-Warning "Cached ONNX Runtime package failed verification: $($_.Exception.Message). Downloading a fresh copy."
        }
    }
    if (!$cached) {
        $download = "$Package.$([guid]::NewGuid().ToString('N')).partial.nupkg"
        try {
            Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.31.0/microsoft.ml.onnxruntime.1.31.0.nupkg' -OutFile $download
            Confirm-RuntimePackage $download
            Move-Item -LiteralPath $download -Destination $Package -Force
        } finally {
            if (Test-Path -LiteralPath $download) { Remove-Item -LiteralPath $download }
        }
    }
}

New-Item -ItemType Directory -Path $stage -Force | Out-Null
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $Package).Path)
try {
    foreach ($name in 'runtimes/win-x64/native/onnxruntime.dll', 'LICENSE', 'ThirdPartyNotices.txt') {
        $entry = $zip.GetEntry($name)
        if (!$entry) { throw "Missing package entry $name" }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $stage $entry.Name), $true)
    }
} finally {
    $zip.Dispose()
}
Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination (Join-Path $stage 'Magpie-LICENSE.txt')
