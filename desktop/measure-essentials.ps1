$ErrorActionPreference = 'Stop'
$stage = Join-Path $PSScriptRoot '../.setup-temp/ffmpeg-essentials'
New-Item -ItemType Directory -Force -Path $stage | Out-Null
$archive = Join-Path $stage 'essentials.zip'
$url = 'https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip'
$checksum = (Invoke-WebRequest "$url.sha256" -UseBasicParsing).Content.Trim().Split(' ')[0]
if (-not (Test-Path -LiteralPath $archive)) { Invoke-WebRequest $url -OutFile $archive -UseBasicParsing }
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $checksum.ToLowerInvariant()) { throw 'FFmpeg checksum mismatch' }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $bin = Join-Path $stage 'bin'
    New-Item -ItemType Directory -Force -Path $bin | Out-Null
    foreach ($entry in $zip.Entries) {
        if ($entry.Name -in @('ffmpeg.exe', 'ffprobe.exe', 'LICENSE', 'README.txt')) {
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $bin $entry.Name), $true)
        }
    }
} finally { $zip.Dispose() }
@{ url=$url; sha256=$checksum; archive_bytes=(Get-Item $archive).Length;
   binaries=@(Get-ChildItem -LiteralPath $bin -Filter '*.exe' | Select-Object Name,Length) } |
    ConvertTo-Json -Depth 4 | Set-Content (Join-Path $stage 'measurement.json') -Encoding UTF8
Get-Content (Join-Path $stage 'measurement.json')
