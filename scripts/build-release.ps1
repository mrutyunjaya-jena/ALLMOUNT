# Builds the standalone Windows release binary of ALLMOUNT Desktop (with embedded frontend)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

& "$PSScriptRoot\setup-tdlib.ps1"

$frontendDir = Join-Path $root "apps\desktop\frontend"
Push-Location $frontendDir
if (-not (Test-Path (Join-Path $frontendDir "node_modules"))) {
    npm install
}
npm run build
Pop-Location

$vsCandidates = @(
    "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat"
)
$vcvars = $vsCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1

if (Test-Path "C:\Program Files\LLVM\bin\libclang.dll") {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

Push-Location $root
if ($vcvars) {
    cmd /c "call `"$vcvars`" && cargo build --release -p allmount-desktop --features custom-protocol"
} else {
    cargo build --release -p allmount-desktop --features custom-protocol
}
Pop-Location
