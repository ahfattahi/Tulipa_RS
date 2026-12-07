# Development guide

[Back to the README](../README.md)

This page contains implementation, build, upstream-mapping and verification
details. Run all commands from the repository root. Building from source
requires Rust; building the desktop app or HiGHS backend also requires CMake,
a C/C++ toolchain and libclang. These tools are not needed to use the prebuilt app.

## Overview

Tulipa_RS is a solver-neutral Rust reimplementation of
[TulipaEnergyModel.jl](https://github.com/TulipaEnergy/TulipaEnergyModel.jl),
based on upstream commit
[`c5c1b11`](https://github.com/TulipaEnergy/TulipaEnergyModel.jl/commit/c5c1b11bb409f74ddcfcdb8d9e41438f5ed66df4).
It validates inputs, builds and solves sparse optimization models, stores
solution tables, exports CSV, and supports rolling-horizon execution.

The formulation is tested against Julia on all 14 upstream input datasets.
This targets mathematical and data compatibility; it is not a Rust
implementation of JuMP's symbolic API, and finite tests cannot prove
correctness for every possible input.

See [Comparison](../Comparison/README.md) for Rust vs Julia model-building benchmarks.

## How it works

The Rust model can be used as a CLI, library, or through the desktop app. It
has no Julia runtime dependency.

1. **Load and validate inputs.** CSV files are loaded into DuckDB, normalized
   using the upstream schema and checked for domain errors.
2. **Build the sparse model.** SQL generates model indices; Rust builds
   variables, objectives and constraints directly into a sparse matrix.
   Independent constraint families and DuckDB queries run in parallel.
3. **Solve.** The matrix is passed to the selected solver or exported to MPS.
4. **Save results.** Primal values, duals and objective components are stored
   in DuckDB tables and can be exported to CSV.

## Solver support

HiGHS is compiled into the app and can be enabled for CLI builds with the
`highs-solver` feature. Gurobi, CPLEX and FICO Xpress are loaded dynamically
from their installed shared libraries, so they do not need to be present at
build time. Users provide their own commercial solver installations and
licenses. Tested versions include Gurobi 11–14, CPLEX 22.2 and Xpress 10.

The library exposes a solver-neutral `solve_model::Solver` interface. It also
supports MPS export for other solvers. Mixed-integer duals are computed by
fixing integer values and re-solving the resulting LP.

The CLI searches for solver libraries automatically. For a nonstandard
installation, set the relevant environment variable to the full library path.
The desktop app's search locations are documented in
[crates/tulipa-ui/README.md](../crates/tulipa-ui/README.md).

### CLI solver library search paths and parameters

| Solver | Override | Then searched |
| --- | --- | --- |
| Gurobi | `TULIPA_GUROBI_LIBRARY` | `GUROBI_HOME`, `C:\gurobi*\win64` (newest first), `/opt/gurobi*/linux64`, `/Library/gurobi*/macos_universal2`, then `PATH`/`LD_LIBRARY_PATH` |
| CPLEX | `TULIPA_CPLEX_LIBRARY` | `CPLEX_HOME`, `CPLEX_STUDIO_DIR*`, default IBM ILOG install folders, then `PATH`/`LD_LIBRARY_PATH` |
| Xpress | `TULIPA_XPRESS_LIBRARY` | `XPRESSDIR`, default FICO install folders, then `PATH`/`LD_LIBRARY_PATH` |

Use `--parameters` to set solver-specific options; unrecognized parameter
names are errors. The `gurobi-solver`, `cplex-solver` and `xpress-solver`
features enable tests that require those installed solvers.

## Model capabilities

The sparse compiler covers investment and decommissioning, compact vintages,
storage, commitment and ramping, transport, DC power flow, and CVaR.
`create_model::compile_model` normalizes and validates inputs before building
the model. `compile_model_with_metadata` retains variable and constraint
attachments; `run_scenario::run_scenario` handles solving, persistence and
optional CSV export. Do not modify input or index tables between compilation
and saving. With CVaR, objective components are raw expressions; use
`ObjectiveComponent.weight` to reconstruct the weighted total.

## Workspace layout

The repository is a Cargo workspace. Each crate can be built and tested on its own:

| Path | Crate | Purpose |
| --- | --- | --- |
| `.` | `tulipa-energy-model` | The model: input loading, compilation, solving and result tables. |
| [`crates/tulipa-clustering`](../crates/tulipa-clustering/README.md) | `tulipa-clustering` | Port of TulipaClustering.jl: representative periods (k-medoids, k-means, hulls) and weight fitting. |
| [`crates/tulipa-ui`](../crates/tulipa-ui/README.md) | `tulipa-ui` | Native Windows desktop app for choosing inputs, a solver, solve settings and the output folder, then running and reviewing models. |

## Upstream mappings

Every ported Julia package has a file map that lists each upstream file, the
pinned commit and Git blob, the Rust file(s) that port it and a status. Rust
files keep the Julia file names (for example `src/create-model.jl` →
`src/create-model.rs`, `test/test-cluster.jl` →
`crates/tulipa-clustering/tests/upstream/test-cluster.rs`), so an upstream
change maps directly to the Rust file to update. The packages are registered in
[upstream-packages.csv](../upstream-packages.csv):

The maps track source revisions and file-level port status; a status of
`implemented` is not a guarantee of complete edge-case parity.

| Package | Pinned version | Map |
| --- | --- | --- |
| TulipaEnergyModel.jl | `c5c1b11` | [upstream-file-map.csv](../upstream-file-map.csv) |
| TulipaClustering.jl | v0.5.3 | [crates/tulipa-clustering/upstream-file-map.csv](../crates/tulipa-clustering/upstream-file-map.csv) |
| Clustering.jl (k-means, k-medoids, seeding) | v0.15.8 | [crates/tulipa-clustering/upstream-clustering-jl-map.csv](../crates/tulipa-clustering/upstream-clustering-jl-map.csv) |
| Distances.jl (metrics) | v0.10.12 | [crates/tulipa-clustering/upstream-distances-jl-map.csv](../crates/tulipa-clustering/upstream-distances-jl-map.csv) |
| TulipaUI.jl (in the NEST repository) | `d3f98ff` | [crates/tulipa-ui/upstream-file-map.csv](../crates/tulipa-ui/upstream-file-map.csv) |

To check a local upstream checkout for changes:

```powershell
python tools\check_upstream.py <checkout> --package TulipaClustering.jl [--revision <tag or commit>]
```

It lists added, deleted and changed upstream files (default: the checkout's
`HEAD`) and exits with 1 when there are changes. Port the changes into the
mapped Rust files, then regenerate the map rows with the new commit and blobs.
`--package` defaults to TulipaEnergyModel.jl.

## Desktop app

`Tulipa.exe` in the repository root is the prebuilt app (see
[Quick start](../README.md#quick-start)). To run it from source instead:

```powershell
cargo run --release -p tulipa-ui
```

After changing the model, clustering or UI code, refresh the committed app and
commit `Tulipa.exe` and `bin\WebView2Loader.dll`:

```powershell
.\tools\package-ui.ps1          # builds the stripped `app` profile and copies it to the root
.\tools\package-ui.ps1 -Zip     # also writes target\dist\Tulipa.zip
```

The app opens a native window (WebView2), so no command prompt is needed.
It finds HiGHS (bundled) and installed Gurobi, CPLEX and Xpress libraries.
See [crates/tulipa-ui/README.md](../crates/tulipa-ui/README.md) for the
features and solver detection.

## Run from the command line

```powershell
cargo run --release -- tests\fixtures\Tiny
cargo run --release --features highs-solver -- tests\fixtures\Tiny --solve --output results
cargo run --release -- tests\fixtures\Tiny --solve --solver gurobi   # or cplex, xpress
```

The CLI compiles only unless `--solve` is passed. It also supports
`--parameters`, `--mps`, `--no-duals` and `--show-log none|minimal|detailed`.
JSON results go to stdout; optional progress logs go to stderr.

`rolling_horizon::run_rolling_horizon` wraps profiles periodically, carries
storage state forward, saves committed prefixes and optional debug/dual tables,
and stops explicitly on infeasible windows. It rebuilds solver-neutral sparse
windows rather than retaining JuMP/POI parameter objects. The original input
tables remain unchanged. Inputs must meet upstream rolling requirements,
including compatible positive window sizes, uniform partitions, one
representative period per year and initial storage levels.

## Verification

Run the workspace tests and formatting check with:

```powershell
cargo test --workspace
cargo fmt --all -- --check
```

The model's integration tests compare sparse formulations against Julia
references across the upstream datasets and key feature variants. Some
reference-generation scripts require the pinned Julia upstream checkout and
solver or HiGHS installations. See the contributor notes below for details.

### Reference generation and test details

Integration tests compare variable bounds and types, objective coefficients
and constants, constraint bounds and coefficients, and invalid-input
diagnostics. Objective and dual-attachment references cover Tiny, Storage,
CVaR and UC-ramping. Rolling tests cover objectives, committed storage state,
wrapping, partial final windows and infeasibility. Degenerate optimal
dispatches and duals may differ across solver versions; compare mathematical
models and output records by domain keys, not physical row order.

Regenerate all input-model references with
`julia --project=<matched-environment> tests\reference\all-models.jl
<upstream-checkout>\test\inputs`. Validation and rolling references use
`tests\reference\validation.jl` and `tests\reference\rolling.jl`.

The Tiny reference uses
`julia --project=<upstream-checkout> tests\reference\tiny-model.jl
tests\fixtures\Tiny tests\fixtures\tiny-reference.tsv`. For Storage, use
`tests\reference\storage-model.jl` with
`tests\fixtures\Storage tests\fixtures\storage-reference.tsv`. Storage stress
references use `tests\fixtures\storage-reference-stress.tsv` and
`tests\fixtures\storage-reference-stress.sql`. The binary-storage reference
uses `tests\fixtures\binary-storage-stress.sql` and
`tests\fixtures\binary-storage-reference.tsv`. Tiny variants are named
`compact-profile`, `compact-efficiency`, `commitment`, `ramping` and
`commitment-ramping` in their reference and mutation filenames. Optional
ignored tests export models to MPS and solve them with external HiGHS.

Other individual reference scripts live in `tests\reference\`: `conversion.jl`,
`flow-variables.jl`, `defaults.jl`, `partitions.jl`, `investments.jl`,
`tiny-indices.jl`, `consumer.jl`, `unit-commitment.jl`, `decommission.jl`,
`cvar.jl`, `storage-variables.jl`, `objective-discounts.jl`,
`investment-costs.jl`, `operational-costs.jl`, `objective-cvar.jl`,
`unit-commitment-logic.jl`, `unit-commitment-up-time.jl`, `min-output-flow.jl`,
`energy.jl`, `vintage-flow-constraint.jl`, `flow-relationships.jl`,
`power-flow.jl`, `multi-year.jl` and `tiny-capacity.jl`. `export-mps.jl`
exports a whole model from an upstream CSV input folder.

The Rust dependency is pinned to DuckDB 1.4.4. Use
`Comparison\scripts\pin_duckdb.jl` to pin DuckDB.jl 1.4.4 and DuckDB_jll
1.4.4+0 in an isolated Julia environment. Both benchmark runners check the
actual engine with `SELECT version()`. Tutorials that prepare inputs with
TulipaClustering require that separate Julia package; the clustering-free
tutorial and EU benchmark tests can run with `TULIPA_UPSTREAM_DIR` set to the
pinned checkout. The CVaR reference uses `--infer-schema`. Use
`read_csv_folder_inferred` when input tables omit schema columns;
`read_csv_folder` requires columns from the schema.

The optional external-HiGHS smoke test needs a HiGHS executable and runtime
libraries on `PATH`, and `TULIPA_HIGHS_EXECUTABLE` set to that executable.
The copied schema, SQL and upstream test fixtures originate from
TulipaEnergyModel.jl and are distributed under the
[Apache License 2.0](../LICENSE).
