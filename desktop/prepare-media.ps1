$ErrorActionPreference = 'Stop'
$destination = Join-Path $PSScriptRoot 'src-tauri/resources/media'
New-Item -ItemType Directory -Force -Path $destination | Out-Null
$shared = Join-Path $PSScriptRoot '../.setup-temp/ffmpeg-shared/ffmpeg-master-latest-win64-gpl-shared'
if (Test-Path -LiteralPath (Join-Path $shared 'bin/ffmpeg.exe')) {
    $assetPath = Join-Path $PSScriptRoot '../.setup-temp/ffmpeg-asset.json'
    $asset = Get-Content -LiteralPath $assetPath -Raw | ConvertFrom-Json
    $archiveHash = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot '../.setup-temp/ffmpeg-shared.zip') -Algorithm SHA256).Hash.ToLowerInvariant()
    if ("sha256:$archiveHash" -ne $asset.digest) { throw 'FFmpeg archive checksum mismatch.' }
    Get-ChildItem -LiteralPath (Join-Path $shared 'bin') -File | Where-Object { $_.Extension -eq '.dll' -or $_.Name -in @('ffmpeg.exe', 'ffprobe.exe') } | Copy-Item -Destination $destination -Force
    Copy-Item -LiteralPath (Join-Path $shared 'LICENSE.txt') -Destination $destination -Force
    Copy-Item -LiteralPath $assetPath -Destination (Join-Path $destination 'source.json') -Force
} else {
    foreach ($tool in @('ffmpeg', 'ffprobe')) {
        $source = (Get-Command "$tool.exe" -ErrorAction Stop).Source
        [System.IO.File]::Copy($source, (Join-Path $destination "$tool.exe"), $true)
    }
}
foreach ($entry in @(@('-version', 'build-info.txt'), @('-L', 'license-info.txt'))) {
    $settings = New-Object System.Diagnostics.ProcessStartInfo
    $settings.FileName = Join-Path $destination 'ffmpeg.exe'
    $settings.Arguments = "-hide_banner $($entry[0])"
    $settings.UseShellExecute = $false
    $settings.CreateNoWindow = $true
    $settings.RedirectStandardOutput = $true
    $settings.RedirectStandardError = $true
    $running = [System.Diagnostics.Process]::Start($settings)
    $information = $running.StandardOutput.ReadToEnd() + $running.StandardError.ReadToEnd()
    $running.WaitForExit()
    if ($running.ExitCode -ne 0) { throw 'Cannot read FFmpeg build information.' }
    $information | Set-Content -LiteralPath (Join-Path $destination $entry[1]) -Encoding UTF8
    $running.Dispose()
}
Write-Output "Media tools prepared: $destination"
