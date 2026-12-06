//! Port of upstream `test/test-aqua.jl`.
//!
//! Aqua.jl checks Julia package quality. The closest Cargo equivalents are
//! split into a fast manifest check (Aqua's `deps_compat`: every dependency
//! has a version requirement; `project_extras`-like metadata sanity) and an
//! ignored lint run (`cargo fmt --check` and `cargo clippy`), which needs
//! the toolchain components and rebuilds the crate.

use std::path::Path;

#[test]
fn aqua_jl() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let manifest: toml::Table = manifest.parse().unwrap();
    let package = manifest["package"].as_table().unwrap();
    assert_eq!(package["name"].as_str(), Some("tulipa-energy-model"));
    assert_eq!(package["license"].as_str(), Some("Apache-2.0"));
    let workspace_deps = manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml::Value::as_table);
    for section in ["dependencies", "dev-dependencies"] {
        for (name, spec) in manifest[section].as_table().unwrap() {
            // `name = { workspace = true }` inherits the version from `[workspace.dependencies]`.
            let inherited = spec
                .get("workspace")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            let spec = if inherited {
                workspace_deps
                    .and_then(|deps| deps.get(name))
                    .unwrap_or_else(|| panic!("{section}.{name} is not a workspace dependency"))
            } else {
                spec
            };
            let version = match spec {
                toml::Value::String(version) => Some(version.as_str()),
                toml::Value::Table(table) => table.get("version").and_then(toml::Value::as_str),
                _ => None,
            };
            let version = version.unwrap_or_else(|| panic!("{section}.{name} has no version"));
            assert!(
                !version.trim().is_empty() && version.trim() != "*",
                "{section}.{name} has no compat bound"
            );
        }
    }
    // Every optional dependency is reachable through a feature (no stale deps).
    let features = manifest["features"].as_table().unwrap();
    for (name, spec) in manifest["dependencies"].as_table().unwrap() {
        let optional = spec
            .as_table()
            .and_then(|table| table.get("optional"))
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        if optional {
            let enabler = format!("dep:{name}");
            assert!(
                features.values().any(|values| values
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|value| value.as_str() == Some(enabler.as_str()))),
                "optional dependency {name} is not enabled by any feature"
            );
        }
    }
}

#[test]
#[ignore = "runs nested `cargo fmt --check` and `cargo clippy`; run with --ignored"]
fn aqua_jl_lints() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    for args in [
        &["fmt", "--all", "--", "--check"][..],
        &["clippy", "--quiet", "--all-targets"][..],
    ] {
        let status = std::process::Command::new(&cargo)
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .unwrap();
        assert!(status.success(), "cargo {args:?} failed");
    }
}
