# Builds the desktop app (stripped `app` profile) and puts it in the repository
# root as Tulipa.exe, with WebView2Loader.dll in bin\, so users can pull the
# repository and double-click Tulipa.exe. They do not need Rust, Julia or a
# command prompt. Commit the updated files afterwards. -Zip also writes
# target\dist\Tulipa.zip.
param([switch]$NoBuild, [switch]$Zip)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$built = Join-Path $root 'target\app'

if (-not $NoBuild) {
    Push-Location $root
    # Cargo reports progress on stderr, which Windows PowerShell turns into errors under 'Stop'.
    $ErrorActionPreference = 'Continue'
    try { cargo build --profile app -p tulipa-ui } finally { Pop-Location; $ErrorActionPreference = 'Stop' }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
}

$exe = Join-Path $built 'tulipa-ui.exe'
if (-not (Test-Path $exe)) { throw "$exe not found; build first." }
$bin = Join-Path $root 'bin'
New-Item -ItemType Directory -Force -Path $bin | Out-Null
Copy-Item $exe (Join-Path $root 'Tulipa.exe') -Force
Copy-Item (Join-Path $built 'WebView2Loader.dll') $bin -Force
# Older packages kept these DLLs in the root; the C++ runtime is now linked statically.
foreach ($old in 'WebView2Loader.dll', 'libc++.dll', 'libunwind.dll') {
    Remove-Item (Join-Path $root $old) -Force -ErrorAction SilentlyContinue
}
Write-Host "Updated $root\Tulipa.exe and $bin\WebView2Loader.dll"

if ($Zip) {
    $dist = Join-Path $root 'target\dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $zipPath = Join-Path $dist 'Tulipa.zip'
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    Compress-Archive -Path (Join-Path $root 'Tulipa.exe'), $bin -DestinationPath $zipPath
    Write-Host "Zip: $zipPath"
}
