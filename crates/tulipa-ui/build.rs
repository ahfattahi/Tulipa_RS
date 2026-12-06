//! Copies the run-time DLLs that Windows GNU builds need next to the
//! executable: `WebView2Loader.dll` (loaded instead of linked statically) and,
//! for llvm-mingw toolchains, `libc++.dll` and `libunwind.dll` used by the
//! bundled C++ libraries (DuckDB, HiGHS). With these files beside it the
//! program runs on machines without a Rust or C++ toolchain.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CXX");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") || target.contains("msvc") {
        return;
    }
    let arch = if target.starts_with("x86_64") {
        "x64"
    } else if target.starts_with("aarch64") {
        "arm64"
    } else {
        "x86"
    };
    // OUT_DIR is <target>/<profile>/build/<pkg>[/<hash>]-.../out; the profile
    // directory is the parent of `build`.
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let Some(profile_dir) = out_dir
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
    else {
        return;
    };
    let copy = |dll: &Path| {
        let name = dll.file_name().unwrap();
        for dir in [profile_dir.clone(), profile_dir.join("deps")] {
            let _ = std::fs::copy(dll, dir.join(name));
        }
    };
    match find_loader(arch) {
        Some(dll) => copy(&dll),
        None => println!("cargo:warning=WebView2Loader.dll not found; copy it next to tulipa-ui.exe"),
    }
    if target.contains("gnullvm") {
        for name in ["libc++.dll", "libunwind.dll"] {
            match find_toolchain_dll(name) {
                Some(dll) => copy(&dll),
                None => println!("cargo:warning={name} not found; copy it next to tulipa-ui.exe"),
            }
        }
    }
}

fn find_loader(arch: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| Path::new(&p).join(".cargo")))?;
    let registry = home.join("registry").join("src");
    let mut found: Vec<PathBuf> = std::fs::read_dir(registry)
        .ok()?
        .flatten()
        .flat_map(|index| std::fs::read_dir(index.path()).into_iter().flatten().flatten())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("webview2-com-sys-"))
        .map(|entry| entry.path().join(arch).join("WebView2Loader.dll"))
        .filter(|path| path.is_file())
        .collect();
    found.sort();
    found.pop()
}

/// Look next to the C++ compiler first, then on `PATH`.
fn find_toolchain_dll(name: &str) -> Option<PathBuf> {
    let compiler_dir = std::env::var_os("CXX")
        .map(PathBuf::from)
        .and_then(|cxx| cxx.parent().map(Path::to_path_buf));
    let path_dirs = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    compiler_dir
        .into_iter()
        .chain(path_dirs)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}
