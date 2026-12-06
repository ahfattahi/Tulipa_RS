param(
    [Parameter(Mandatory=$true)][string]$ToolchainRoot
)
$env:RUSTUP_HOME = Join-Path $ToolchainRoot 'rustup'
$env:CARGO_HOME = Join-Path $ToolchainRoot 'cargo'
$llvm = Join-Path $ToolchainRoot 'llvm-mingw-20261202-ucrt-x86_64\bin'
$env:PATH = "$env:CARGO_HOME\bin;$llvm;$ToolchainRoot\llvm-mingw-20261202-ucrt-x86_64\x86_64-w64-mingw32\bin;$ToolchainRoot\native-build-tools\cmake\data\bin;$ToolchainRoot\native-build-tools\bin;C:\gurobi1300\win64\bin;$env:PATH"
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = "$llvm\clang.exe"
$env:CC = "$llvm\clang.exe"
$env:CXX = "$llvm\clang++.exe"
$env:AR = "$llvm\llvm-ar.exe"
$env:LIBCLANG_PATH = "$ToolchainRoot\native-build-tools\clang\native"
$env:CMAKE_GENERATOR = 'Ninja'
# The host default may be MSVC; this toolchain links with llvm-mingw.
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnullvm'
$env:GUROBI_HOME = 'C:\gurobi1300\win64'
