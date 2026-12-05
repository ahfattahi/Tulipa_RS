fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
    {
        // DuckDB uses the Windows Restart Manager API; MinGW ignores MSVC link pragmas.
        println!("cargo:rustc-link-lib=rstrtmgr");
    }
}
