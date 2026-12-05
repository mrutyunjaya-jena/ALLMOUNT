# Downloads prebuilt TDLib (v1.8.61) for Windows x86_64 into .tdlib/windows-x86_64
$ErrorActionPreference = "Stop"
$dest = Join-Path $PSScriptRoot "..\.tdlib\windows-x86_64"
if (Test-Path (Join-Path $dest "lib\tdjson.lib")) {
    Write-Host "TDLib already present at $dest"
    exit 0
}
New-Item -ItemType Directory -Force -Path $dest | Out-Null
$zipPath = Join-Path $env:TEMP "tdlib-1.8.61-windows-x86_64.zip"
$url = "https://github.com/FedericoBruzzone/tdlib-rs/releases/download/v1.4.0/tdlib-1.8.61-windows-x86_64.zip"
Write-Host "Downloading $url ..."
Invoke-WebRequest -Uri $url -OutFile $zipPath
$tmpExtract = Join-Path $env:TEMP "tdlib-extract"
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmpExtract
Expand-Archive -Path $zipPath -DestinationPath $tmpExtract -Force
Copy-Item -Recurse -Force (Join-Path $tmpExtract "tdlib\*") $dest
Remove-Item -Force -ErrorAction SilentlyContinue $zipPath
Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmpExtract
Write-Host "TDLib installed to $dest"
