# Builds the Windows installers (NSIS .exe and MSI .msi) for ALLMOUNT Desktop.
# Installers are written to target\release\bundle\{nsis,msi}.
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

& "$PSScriptRoot\setup-tdlib.ps1"

$frontendDir = Join-Path $root "apps\desktop\frontend"
if (-not (Test-Path (Join-Path $frontendDir "node_modules"))) {
    Push-Location $frontendDir
    npm ci
    Pop-Location
}

$vsCandidates = @(
    "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
    "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat"
)
$vcvars = $vsCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1

if (Test-Path "C:\Program Files\LLVM\bin\libclang.dll") {
    $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
}

$tauri = Join-Path $frontendDir "node_modules\.bin\tauri.cmd"
if (-not (Test-Path $tauri)) {
    throw "Tauri CLI not found. Run 'npm ci' in apps\desktop\frontend first."
}

# The Tauri configuration lives in apps\desktop\src-tauri, so run the CLI there.
Push-Location (Join-Path $root "apps\desktop")
if ($vcvars) {
    cmd /c "call `"$vcvars`" && `"$tauri`" build"
} else {
    & $tauri build
}
Pop-Location
