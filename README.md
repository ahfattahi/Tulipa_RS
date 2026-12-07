<div align="center">

<img src="docs/assets/tulipa-rs-logo.png" alt="Tulipa_RS logo" width="140">

# Tulipa Energy Model — Rust

**Build and solve energy-system models from CSV files. One double-click, no Julia, no command prompt.**

![Windows](https://img.shields.io/badge/Windows-desktop%20app-0078D6?logo=windows)
![Rust](https://img.shields.io/badge/built%20with-Rust-B7410E?logo=rust)
![Solvers](https://img.shields.io/badge/solvers-HiGHS%20%7C%20Gurobi%20%7C%20CPLEX%20%7C%20Xpress-2E8B57)
![License](https://img.shields.io/badge/license-Apache%202.0-blue)

<img src="docs/assets/benchmark-highlights.svg" alt="Huge multi-year benchmark: 17.8x faster model building (6.5 min vs 1.9 h), 13.3x faster end to end with Gurobi (12.3 min vs 2.7 h), 57% less peak RAM (32.7 vs 75.8 GB)." width="900">

<sub>EU model · 2030, 2040, 2050 · 365 representative days per year · 17.6 M variables · 18.7 M constraints · 41.9 M nonzeros · end to end with Gurobi 13 ·
<a href="Comparison/README.md#end-to-end-comparison-with-gurobi">methodology</a></sub>

</div>

## 🚀 Quick start

1. **Download** this repository (green *Code* button → *Download ZIP*, or `git clone`).
2. **Double-click `Tulipa.exe`** in the root folder.
3. **Pick** an input folder, a solver and an output folder → **Run model**.

> Keep `Tulipa.exe` next to the `bin` folder. Requires Microsoft Edge WebView2 (preinstalled on Windows 10/11).

## ✨ What you get

| | |
| --- | --- |
| ⚡ **Fast** | 9–18× faster model building than TulipaEnergyModel.jl; 5–13× faster end to end with Gurobi |
| 💾 **Lean** | 64–77% less peak memory when building the model; 57–72% less for the full run with Gurobi |
| 🔍 **Solver detection** | HiGHS built in; installed Gurobi, CPLEX and Xpress found automatically |
| 🗂️ **Simple I/O** | CSV inputs in → `results.duckdb` and CSV exports out |
| 🧩 **Full model** | Investment, storage, unit commitment, power flow, rolling horizon, clustering |
| ✅ **Verified** | Matches Julia reference results on all 14 upstream datasets |

## 📁 What is where

```text
Tulipa_RS/
├── Tulipa.exe                 ▶ double-click to start the desktop app
├── bin/                       runtime file the app needs (WebView2Loader.dll)
├── src/                       energy model (port of TulipaEnergyModel.jl)
├── crates/
│   ├── tulipa-clustering/     representative periods (port of TulipaClustering.jl)
│   └── tulipa-ui/             desktop app: Rust backend, web UI, logo and icon
├── tests/                     tests against the Julia reference results
├── docs/                      developer guide, logo and README images
├── Comparison/                Rust vs Julia benchmarks, results and slides
├── tools/                     packaging and upstream-sync scripts
├── upstream-packages.csv      Julia packages and versions this port follows
├── upstream-file-map.csv      file-by-file map to the Julia sources
└── Cargo.toml, build.rs       Rust build files (developers only)
```

## 📚 More

[Desktop app](crates/tulipa-ui/README.md) · [Clustering](crates/tulipa-clustering/README.md) · [Developer guide](docs/development.md) · [Benchmarks](Comparison/README.md) · [Apache 2.0 License](LICENSE)
