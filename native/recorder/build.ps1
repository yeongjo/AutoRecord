$ErrorActionPreference = 'Stop'
function Get-BuildHash([string]$Path) {
    $stream = [System.IO.File]::OpenRead($Path)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try { [Convert]::ToBase64String($sha.ComputeHash($stream)) }
    finally { $stream.Dispose(); $sha.Dispose() }
}
Push-Location $PSScriptRoot
try {
    & cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Recorder build failed.' }
    $metadata = & cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    New-Item -ItemType Directory -Force -Path 'bin' | Out-Null
    $source = Join-Path $metadata.target_directory 'release/autorecord-recorder.exe'
    $destination = Join-Path $PSScriptRoot 'bin/autorecord-recorder.exe'
    if (-not (Test-Path -LiteralPath $destination) -or (Get-BuildHash $source) -ne (Get-BuildHash $destination)) {
        Copy-Item -LiteralPath $source -Destination $destination -Force
    }
} finally { Pop-Location }
