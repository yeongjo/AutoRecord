param([switch]$Publish)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$config = Get-Content (Join-Path $PSScriptRoot 'src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json
$version = $config.version
$repo = 'yeongjo/AutoRecord'
$key = Join-Path $root '.release-keys/updater.key'
if (-not (Test-Path -LiteralPath $key)) { throw 'Missing updater signing key. Restore the original key; do not generate a replacement for existing users.' }
$env:TAURI_SIGNING_PRIVATE_KEY = $key
Push-Location $PSScriptRoot
try {
    & npm.cmd run tauri -- build --bundles nsis
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    $metadata = & cargo metadata --manifest-path src-tauri/Cargo.toml --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed.' }
    $installer = Join-Path $metadata.target_directory "release/bundle/nsis/AutoRecord_${version}_x64-setup.exe"
    if (-not (Test-Path -LiteralPath "$installer.sig")) { throw 'Signed installer missing.' }
    $release = Join-Path $root 'release'
    New-Item -ItemType Directory -Force $release | Out-Null
    $name = Split-Path $installer -Leaf
    $manifest = @{ version = $version; notes = "AutoRecord $version"; pub_date = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'); platforms = @{ 'windows-x86_64' = @{ signature = (Get-Content "$installer.sig" -Raw).Trim(); url = "https://github.com/$repo/releases/download/v$version/$name" } } }
    $manifestPath = Join-Path $release 'latest.json'
    [IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding($false)))
    if ($Publish) {
        & gh release create "v$version" $installer "$installer.sig" $manifestPath --repo $repo --title "AutoRecord $version" --notes-file (Join-Path $PSScriptRoot 'release-notes.md') --latest
        if ($LASTEXITCODE -ne 0) { throw 'GitHub release upload failed.' }
    }
} finally { Pop-Location; Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY -ErrorAction SilentlyContinue }
