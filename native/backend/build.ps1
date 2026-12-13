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
    if ($LASTEXITCODE -ne 0) { throw 'Backend build failed.' }
    $metadata = & cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    New-Item -ItemType Directory -Force -Path 'bin' | Out-Null
    $source = Join-Path $metadata.target_directory 'release/autorecord-backend.exe'
    $destination = Join-Path $PSScriptRoot 'bin/autorecord-backend.exe'
    if (-not (Test-Path -LiteralPath $destination) -or (Get-BuildHash $source) -ne (Get-BuildHash $destination)) {
        try { Copy-Item -LiteralPath $source -Destination $destination -Force }
        catch {
            # Windows permits renaming a running image while preserving its current process.
            $previous = Join-Path $PSScriptRoot ('bin/backend-previous-' + [guid]::NewGuid().ToString('N') + '.exe')
            Move-Item -LiteralPath $destination -Destination $previous
            try { Copy-Item -LiteralPath $source -Destination $destination -Force }
            catch { Move-Item -LiteralPath $previous -Destination $destination; throw }
        }
    }
} finally { Pop-Location }
