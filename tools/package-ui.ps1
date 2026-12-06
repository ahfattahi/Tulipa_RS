# Builds the desktop app in release mode and collects everything a user needs in
# target\dist\TulipaUI (plus TulipaUI.zip). Users unzip it and run tulipa-ui.exe;
# they do not need Rust, Julia or a command prompt.
param([switch]$NoBuild)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$release = Join-Path $root 'target\release'
$dist = Join-Path $root 'target\dist\TulipaUI'

if (-not $NoBuild) {
    Push-Location $root
    # Cargo reports progress on stderr, which Windows PowerShell turns into errors under 'Stop'.
    $ErrorActionPreference = 'Continue'
    try { cargo build --release -p tulipa-ui } finally { Pop-Location; $ErrorActionPreference = 'Stop' }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
}

$files = @('tulipa-ui.exe', 'WebView2Loader.dll', 'libc++.dll', 'libunwind.dll')
if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Path $dist | Out-Null
foreach ($file in $files) {
    $source = Join-Path $release $file
    # libc++/libunwind exist only for the llvm-mingw toolchain.
    if (Test-Path $source) { Copy-Item $source $dist }
    elseif ($file -eq 'tulipa-ui.exe') { throw "$source not found; build first." }
}

$zip = Join-Path $root 'target\dist\TulipaUI.zip'
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $dist '*') -DestinationPath $zip
Write-Host "App folder: $dist"
Write-Host "Zip:        $zip"
