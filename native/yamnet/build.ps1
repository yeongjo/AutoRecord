$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed.' }
    $metadata = & cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    New-Item -ItemType Directory -Force -Path 'bin' | Out-Null
    Copy-Item -LiteralPath (Join-Path $metadata.target_directory 'release/autorecord-yamnet.exe') -Destination 'bin/autorecord-yamnet.exe'
    Get-ChildItem -LiteralPath (Join-Path $metadata.target_directory 'release') -Filter 'onnxruntime*.dll' | Copy-Item -Destination 'bin'
} finally {
    Pop-Location
}
