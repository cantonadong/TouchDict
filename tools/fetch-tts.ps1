# Downloads the offline English voice (sherpa-onnx + Supertonic 3 int8) into a `tts`
# folder beside TouchDict.exe. The files (~160 MB) are not stored in git.
# The in-app "下载" button (src/tts_download.rs) installs the same files.
param([string]$Target = (Join-Path (Split-Path -Parent $PSScriptRoot) 'artifacts\tts'))
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$engine = 'sherpa-onnx-v2.0.4-win-x64-shared-MT-Release'
$model = 'sherpa-onnx-supertonic-3-tts-int8-2026-05-11'
$base = 'https://github.com/k2-fsa/sherpa-onnx/releases/download'
# Windows' own bsdtar handles .tar.bz2 and drive-letter paths; Git's GNU tar does not.
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
$work = Join-Path $env:TEMP ('touchdict-tts-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
    foreach ($item in @("v2.0.4/$engine", "tts-models/$model")) {
        $name = Split-Path $item -Leaf
        $archive = Join-Path $work "$name.tar.bz2"
        Write-Host "Downloading $name ..."
        try { Invoke-WebRequest "$base/$item.tar.bz2" -OutFile $archive }
        catch { Start-Sleep -Seconds 10; Invoke-WebRequest "$base/$item.tar.bz2" -OutFile $archive }
        & $tar -xjf $archive -C $work
        if ($LASTEXITCODE) { throw "Cannot extract $name" }
    }
    # Must match local_tts::MODEL_FOLDER.
    $voice = Join-Path $Target 'supertonic3'
    New-Item -ItemType Directory -Force -Path $voice | Out-Null
    # The MT build links the C runtime statically, so no VC++ redistributable is needed.
    foreach ($dll in 'sherpa-onnx-c-api.dll', 'onnxruntime.dll', 'onnxruntime_providers_shared.dll') {
        Copy-Item (Join-Path $work "$engine\lib\$dll") $Target -Force
    }
    Copy-Item (Join-Path $work "$engine\LICENSE") (Join-Path $Target 'LICENSE-sherpa-onnx.txt') -Force -ErrorAction SilentlyContinue
    foreach ($f in 'duration_predictor.int8.onnx', 'text_encoder.int8.onnx', 'vector_estimator.int8.onnx', 'vocoder.int8.onnx', 'tts.json', 'unicode_indexer.bin', 'voice.bin', 'LICENSE') {
        Copy-Item (Join-Path $work "$model\$f") $voice -Force
    }
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
$size = (Get-ChildItem $Target -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
Write-Host ("Offline voice ready: {0} ({1:N1} MB)" -f $Target, $size)
