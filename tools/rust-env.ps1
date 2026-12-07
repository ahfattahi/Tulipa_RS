param(
    [Parameter(Mandatory=$true)][string]$ToolchainRoot
)
$env:RUSTUP_HOME = Join-Path $ToolchainRoot 'rustup'
$env:CARGO_HOME = Join-Path $ToolchainRoot 'cargo'
$llvm = Join-Path $ToolchainRoot 'llvm-mingw-20261202-ucrt-x86_64\bin'
# Keep an explicit GUROBI_HOME; otherwise use the newest C:\gurobiNNNN install (e.g. Gurobi 14).
if (-not $env:GUROBI_HOME -or -not (Test-Path $env:GUROBI_HOME)) {
    $newest = Get-ChildItem 'C:\' -Directory -Filter 'gurobi*' -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^gurobi\d+$' -and (Test-Path (Join-Path $_.FullName 'win64\bin')) } |
        Sort-Object { [int]($_.Name -replace '\D', '') } -Descending | Select-Object -First 1
    if ($newest) { $env:GUROBI_HOME = Join-Path $newest.FullName 'win64' }
}
$gurobiBin = if ($env:GUROBI_HOME) { Join-Path $env:GUROBI_HOME 'bin' } else { '' }
$env:PATH = "$env:CARGO_HOME\bin;$llvm;$ToolchainRoot\llvm-mingw-20261202-ucrt-x86_64\x86_64-w64-mingw32\bin;$ToolchainRoot\native-build-tools\cmake\data\bin;$ToolchainRoot\native-build-tools\bin;$gurobiBin;$env:PATH"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = "$llvm\clang.exe"
$env:CC = "$llvm\clang.exe"
$env:CXX = "$llvm\clang++.exe"
$env:AR = "$llvm\llvm-ar.exe"
$env:LIBCLANG_PATH = "$ToolchainRoot\native-build-tools\clang\native"
$env:CMAKE_GENERATOR = 'Ninja'
# The host default may be MSVC; this toolchain links with llvm-mingw.
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnullvm'
