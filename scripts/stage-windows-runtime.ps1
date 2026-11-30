param([string]$Package)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$stage = Join-Path $repo 'src-tauri/lib/windows-x64'
if (!$Package) {
    $Package = Join-Path ([IO.Path]::GetTempPath()) 'microsoft.ml.onnxruntime.1.28.0.nupkg'
    if (!(Test-Path -LiteralPath $Package)) {
        Invoke-WebRequest 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.28.0/microsoft.ml.onnxruntime.1.28.0.nupkg' -OutFile $Package
    }
}
if ((Get-FileHash -LiteralPath $Package).Hash -ne '769D1D3EA8AB6CD69F737C9DD4D4462AA4AD0CCFA106EAF506EFC40D7BEAD5DB') {
    throw 'Unexpected Microsoft ONNX Runtime package hash'
}
dotnet nuget verify --all --certificate-fingerprint 566A31882BE208BE4422F7CFD66ED09F5D4524A5994F50CCC8B05EC0528C1353 $Package | Out-Host
if ($LASTEXITCODE -ne 0) { throw 'ONNX Runtime signature verification failed' }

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
