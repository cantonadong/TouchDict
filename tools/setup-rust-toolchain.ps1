$ErrorActionPreference = 'Stop'
# Shared llvm-mingw; no separate copy is downloaded.
$bin = if ($env:LLVM_MINGW_BIN) { $env:LLVM_MINGW_BIN } else { 'D:\Program\llvm-mingw\bin' }
if (!(Test-Path -LiteralPath (Join-Path $bin 'clang.exe'))) { throw "llvm-mingw not found at $bin (set LLVM_MINGW_BIN)." }
rustup toolchain install stable-x86_64-pc-windows-gnu
if ($LASTEXITCODE -ne 0) { throw 'Rust GNU toolchain installation failed.' }
Write-Output "Rust Windows toolchain ready: $bin"
