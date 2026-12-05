# Launches ALLMOUNT Desktop in Tauri development mode on Windows
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

& "$PSScriptRoot\setup-tdlib.ps1"

$vsCandidates = @(
    "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat"
)
$vcvars = $vsCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1

if (Test-Path "C:\Program Files\LLVM\bin\libclang.dll") {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

$desktopDir = Join-Path $root "apps\desktop"
$frontendDir = Join-Path $desktopDir "frontend"
if (-not (Test-Path (Join-Path $frontendDir "node_modules"))) {
    Push-Location $frontendDir
    npm install
    Pop-Location
}

$tauriCmd = Join-Path $frontendDir "node_modules\.bin\tauri.cmd"

Push-Location $desktopDir
if ($vcvars) {
    cmd /c "call `"$vcvars`" && `"$tauriCmd`" dev"
} else {
    & $tauriCmd dev
}
Pop-Location
