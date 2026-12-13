$ErrorActionPreference = 'Stop'
$runtime = Join-Path $PSScriptRoot '../native/speech/runtime'
New-Item -ItemType Directory -Force -Path $runtime | Out-Null
$files = @('whisper-cli.exe', 'whisper.dll', 'ggml.dll', 'ggml-base.dll', 'ggml-cpu.dll')
$missing = @($files | Where-Object { -not (Test-Path -LiteralPath (Join-Path $runtime "Release/$_")) })
if ($missing.Count -gt 0) {
    $archive = Join-Path $runtime 'whisper.zip'
    Invoke-WebRequest 'https://github.com/ggml-org/whisper.cpp/releases/download/v1.8.3/whisper-bin-x64.zip' -OutFile $archive
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne 'D824B1E37599F882B396E73F1EE0BFD5D0529F700314C48311DCBD00B803321D') { throw 'Speech runtime checksum mismatch.' }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    New-Item -ItemType Directory -Force -Path (Join-Path $runtime 'Release') | Out-Null
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        foreach ($name in $files) {
            $entry = $zip.GetEntry("Release/$name")
            if (-not $entry) { throw "Missing speech runtime file: $name" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $runtime "Release/$name"), $true)
        }
    } finally { $zip.Dispose() }
    Remove-Item -LiteralPath $archive
}
if (-not (Test-Path -LiteralPath (Join-Path $runtime 'LICENSE-model.txt'))) {
    Invoke-WebRequest 'https://raw.githubusercontent.com/openai/whisper/main/LICENSE' -OutFile (Join-Path $runtime 'LICENSE-model.txt')
}
foreach ($asset in @(
    @{ Name = 'ggml-small.bin'; Repo = 'ggerganov/whisper.cpp'; Hash = '1BE3A9B2063867B937E64E2EC7483364A79917E157FA98C5D94B5C1FFFEA987B' },
    @{ Name = 'ggml-silero-v6.2.0.bin'; Repo = 'ggml-org/whisper-vad'; Hash = '2AA269B785EEB53A82983A20501DDF7C1D9C48E33AB63A41391AC6C9F7FB6987' }
)) {
    $model = Join-Path $runtime $asset.Name
    if (-not (Test-Path -LiteralPath $model) -or (Get-FileHash -LiteralPath $model -Algorithm SHA256).Hash -ne $asset.Hash) {
        Invoke-WebRequest "https://huggingface.co/$($asset.Repo)/resolve/main/$($asset.Name)" -OutFile "$model.download"
        if ((Get-FileHash -LiteralPath "$model.download" -Algorithm SHA256).Hash -ne $asset.Hash) { throw "Speech model checksum mismatch: $($asset.Name)" }
        Move-Item -LiteralPath "$model.download" -Destination $model -Force
    }
}
if (-not (Test-Path -LiteralPath (Join-Path $runtime 'LICENSE-whisper.txt'))) {
    Invoke-WebRequest 'https://raw.githubusercontent.com/ggml-org/whisper.cpp/v1.8.3/LICENSE' -OutFile (Join-Path $runtime 'LICENSE-whisper.txt')
}
if (-not (Test-Path -LiteralPath (Join-Path $runtime 'LICENSE-vad.txt'))) {
    Invoke-WebRequest 'https://raw.githubusercontent.com/snakers4/silero-vad/master/LICENSE' -OutFile (Join-Path $runtime 'LICENSE-vad.txt')
}
