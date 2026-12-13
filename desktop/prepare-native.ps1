$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'prepare-speech.ps1')
& (Join-Path $PSScriptRoot '../native/backend/build.ps1')
& (Join-Path $PSScriptRoot '../native/recorder/build.ps1')
$models = Join-Path $PSScriptRoot '../native/yamnet/models'
foreach ($name in @('classifier.onnx', 'mel.f32le', 'hann.f32le', 'yamnet_class_map.csv')) {
    if (-not (Test-Path -LiteralPath (Join-Path $models $name))) { throw "Missing model asset: $name. See native/yamnet/README.md." }
}
