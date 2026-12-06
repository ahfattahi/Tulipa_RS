# Builds the desktop app (stripped `app` profile) and puts it in the repository
# root as Tulipa.exe with the DLLs it needs, so users can pull the repository and
# double-click Tulipa.exe. They do not need Rust, Julia or a command prompt.
# Commit the updated files afterwards. -Zip also writes target\dist\Tulipa.zip.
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
$app = @(Join-Path $root 'Tulipa.exe')
Copy-Item $exe $app[0] -Force
# libc++/libunwind exist only for the llvm-mingw toolchain.
foreach ($dll in 'WebView2Loader.dll', 'libc++.dll', 'libunwind.dll') {
    $source = Join-Path $built $dll
    if (Test-Path $source) {
        Copy-Item $source $root -Force
        $app += Join-Path $root $dll
    }
}
Write-Host "Updated in $root`: $((($app | ForEach-Object { Split-Path -Leaf $_ }) -join ', '))"

if ($Zip) {
    $dist = Join-Path $root 'target\dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $zipPath = Join-Path $dist 'Tulipa.zip'
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    Compress-Archive -Path $app -DestinationPath $zipPath
    Write-Host "Zip: $zipPath"
}
