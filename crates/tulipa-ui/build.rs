//! Windows build steps for the desktop app:
//! - embeds the Tulipa_RS icon (exe icon in Explorer, window and taskbar icon);
//! - with llvm-mingw, links libc++/libunwind statically and delay-loads
//!   `WebView2Loader.dll`, so `Tulipa.exe` starts without any DLL beside it and
//!   loads the loader from its `bin\` folder (see `load_webview2_loader`);
//! - copies `WebView2Loader.dll` next to development builds.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CXX");
    println!("cargo:rerun-if-changed=assets/tulipa-rs.rc");
    println!("cargo:rerun-if-changed=assets/tulipa-rs.ico");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    embed_resource::compile("assets/tulipa-rs.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap();
    if target.contains("msvc") {
        // MSVC links WebView2LoaderStatic.lib and the C++ runtime is the system one.
        return;
    }
    if target.contains("gnullvm") {
        link_cxx_runtime_statically();
        println!("cargo:rustc-link-arg-bins=-static");
        println!("cargo:rustc-link-arg-bins=-Wl,-Xlink=-delayload:WebView2Loader.dll");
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
    match find_loader(arch) {
        Some(dll) => {
            for dir in [profile_dir.clone(), profile_dir.join("deps")] {
                let _ = std::fs::copy(&dll, dir.join("WebView2Loader.dll"));
            }
        }
        None => println!("cargo:warning=WebView2Loader.dll not found; copy it next to tulipa-ui.exe"),
    }
}

/// DuckDB (`-lc++`) and HiGHS (`-lstdc++`) request the C++ runtime after rustc
/// has switched the linker to `-Bdynamic`, which picks `libc++.dll.a`. A search
/// directory that shadows those import-library names with the static
/// `libc++.a` makes both resolve statically (lld reads archives by content).
fn link_cxx_runtime_statically() {
    let cxx = std::env::var("CXX").unwrap_or_else(|_| "clang++".into());
    let Some(archive) = std::process::Command::new(&cxx)
        .arg("-print-file-name=libc++.a")
        .output()
        .ok()
        .map(|out| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
        .filter(|path| path.is_absolute() && path.is_file())
    else {
        println!("cargo:warning=static libc++.a not found; Tulipa.exe will need libc++.dll");
        return;
    };
    let dir = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("static-cxx");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["libc++.dll.a", "libstdc++.dll.a"] {
        std::fs::copy(&archive, dir.join(name)).unwrap();
    }
    println!("cargo:rustc-link-search=native={}", dir.display());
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
