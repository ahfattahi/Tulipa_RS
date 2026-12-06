# Tulipa Energy Model for Rust

This is a solver-neutral Rust reimplementation of
[TulipaEnergyModel.jl](https://github.com/TulipaEnergy/TulipaEnergyModel.jl),
based on upstream commit `c5c1b11bb409f74ddcfcdb8d9e41438f5ed66df4`.
It includes input validation, model compilation, solving, solution tables,
CSV export and rolling-horizon execution. The entire sparse formulation is
differentially tested against Julia on all 14 upstream input datasets, including
bids, power flow, variable resolution and both stochastic indexing layouts.
This is mathematical/data compatibility, not a Rust implementation of JuMP's
symbolic API, and finite tests are not a proof for every possible input.

See [Comparison](Comparison/README.md) for Rust vs Julia model-building benchmarks.

The [upstream file mapping](upstream-file-map.csv) records the source revision,
Git blob ID, planned destination and current status for Julia source and test
files, input fixtures, and the model's SQL and input schema. `copied_not_integrated` means an
unchanged upstream asset is present but is not yet used by a working pipeline.
`copied` indicates a byte-identical input fixture; `implemented` identifies an integrated Rust source file, not proof of every edge
case. The remaining upstream test files now have individually mapped Rust
counterparts in `tests/upstream/`, registered by the `upstream-port-g1` through
`upstream-port-g5` harnesses. `partial_tests` marks reference checks that cannot
yet run identically; it must not be read as complete test parity.
Compare the mapping with another upstream revision using
`python tools\check_upstream.py <upstream-checkout> --revision <commit>`.
The command reports added, deleted and changed files and returns a nonzero
status when changes are found. It does not update the port automatically.

The library provides input schema and CSV loading, schema-driven
default population, basic DuckDB table creation and grouping, partition
unrolling and resolution merging, and solver parameter
defaults and TOML loading. The sparse compiler implements upstream's variable,
objective and constraint families, including investment/decommissioning,
compact vintages, storage, commitment/ramping, transport, DC power flow and CVaR.
`create_model::compile_model` normalizes and validates the input before building
the model. Missing schema fails fast; domain validation errors are aggregated
in `DataValidationError`. The solver-neutral interface provides optional native
HiGHS and Gurobi 13 backends.

Enable the native HiGHS binding with `--features highs-solver`; building it
requires CMake, a C/C++ toolchain and libclang. Enable Gurobi 13 with
`--features gurobi-solver`, set `GUROBI_HOME` to its installation, and provide
an appropriate Gurobi license. Implement `solve_model::Solver` for other
backends. Both return termination status and any feasible primal solution; row
and column duals are returned only when the solver has them. Mixed-integer
solutions have no direct duals; `fixed_integer_duals` obtains duals by fixing
the incumbent integer values and re-solving the resulting LP.

`compile_model_with_metadata` retains variable and constraint attachment mappings.
`save_solution` writes primals, named objective expressions and optional duals
transactionally; `save_variable_solution` remains a primal-only API.
`run_scenario::run_scenario` handles solving, fixed-integer dual recovery,
persistence and optional CSV export. Do not modify input or index tables between
compilation and saving. Upstream objective breakdowns are raw expressions, not
risk-weighted contributions; use `ObjectiveComponent.weight` to reconstruct the
total when CVaR is active.

## Workspace layout

The repository is a Cargo workspace. Each part can be built and tested on its own:

| Path | Crate | Purpose |
| --- | --- | --- |
| `.` | `tulipa-energy-model` | The model: input loading, compilation, solving and result tables (this README). |
| [`crates/tulipa-clustering`](crates/tulipa-clustering/README.md) | `tulipa-clustering` | Port of TulipaClustering.jl: representative periods (k-medoids, k-means, hulls) and weight fitting. |
| [`crates/tulipa-ui`](crates/tulipa-ui/README.md) | `tulipa-ui` | Native Windows desktop app for choosing inputs, a solver, solve settings and the output folder, then running and reviewing models. |

## Upstream packages

Every ported Julia package has a file map that lists each upstream file, the
pinned commit and Git blob, the Rust file(s) that port it and a status. Rust
files keep the Julia file names (for example `src/create-model.jl` →
`src/create-model.rs`, `test/test-cluster.jl` →
`crates/tulipa-clustering/tests/upstream/test-cluster.rs`), so an upstream
change maps directly to the Rust file to update. The packages are registered in
[upstream-packages.csv](upstream-packages.csv):

| Package | Pinned version | Map |
| --- | --- | --- |
| TulipaEnergyModel.jl | `c5c1b11` | [upstream-file-map.csv](upstream-file-map.csv) |
| TulipaClustering.jl | v0.5.3 | [crates/tulipa-clustering/upstream-file-map.csv](crates/tulipa-clustering/upstream-file-map.csv) |
| Clustering.jl (k-means, k-medoids, seeding) | v0.15.8 | [crates/tulipa-clustering/upstream-clustering-jl-map.csv](crates/tulipa-clustering/upstream-clustering-jl-map.csv) |
| Distances.jl (metrics) | v0.10.12 | [crates/tulipa-clustering/upstream-distances-jl-map.csv](crates/tulipa-clustering/upstream-distances-jl-map.csv) |
| TulipaUI.jl (in the NEST repository) | `d3f98ff` | [crates/tulipa-ui/upstream-file-map.csv](crates/tulipa-ui/upstream-file-map.csv) |

To see what changed upstream, clone or pull the package and run:

```powershell
python tools\check_upstream.py <checkout> --package TulipaClustering.jl [--revision <tag or commit>]
```

It lists added, deleted and changed upstream files (default: the checkout's
`HEAD`) and exits with 1 when there are changes. Port the changes into the
mapped Rust files, then regenerate the map rows with the new commit and blobs.
`--package` defaults to TulipaEnergyModel.jl.

## Desktop app

```powershell
cargo run --release -p tulipa-ui
```

`tulipa-ui` opens a native window (WebView2), so no command prompt is needed.
It finds HiGHS (bundled) and installed Gurobi, CPLEX and Xpress libraries.
See [crates/tulipa-ui/README.md](crates/tulipa-ui/README.md) for the
features, solver detection and how to share the app with users who do not have Rust.

## Running

```powershell
cargo run --release -- tests\fixtures\Tiny
cargo run --release --features highs-solver -- tests\fixtures\Tiny --solve --output results
cargo run --release --features gurobi-solver -- tests\fixtures\Tiny --solve --solver gurobi
```

The CLI compiles only unless `--solve` is explicitly passed. It supports
`--parameters`, `--mps`, `--no-duals` and `--show-log none|minimal|detailed`.
JSON results go to stdout and optional progress logging goes to stderr.
The Gurobi benchmark performs model loading only, without optimization.

`rolling_horizon::run_rolling_horizon` wraps profiles periodically, carries
storage state forward, saves committed prefixes and optional debug/dual tables,
and stops explicitly on infeasible windows. It rebuilds solver-neutral sparse
windows rather than retaining JuMP/POI parameter objects. The original input
tables remain unchanged. Inputs must satisfy upstream rolling requirements:
positive compatible window sizes, uniform partitions, one representative period
per year, and initial levels for storage.

## Verification

Run `cargo test --all-features` with installed solver dependencies. The final
suite has 196 regular passing tests. Four external-HiGHS tests and nine
opt-in tutorial/benchmark tests also pass with their executable/runtime and
`TULIPA_UPSTREAM_DIR` configured. All test targets compile without solver
features, and formatting passes. Clippy completes with existing warnings and
`-A clippy::approx_constant` for reference input literals.

Integration tests compare all upstream datasets and
variants with compact profiles, compact efficiencies, binary storage, commitment
and ramping,
including variable bounds/types, objective coefficients/constants, and every
constraint bound and nonzero, against Julia (absolute tolerance `1e-8`, relative
tolerance `1e-10`). Twelve invalid-input cases compare complete diagnostic
message sets. Objective expression and dual-attachment references cover Tiny,
Storage, CVaR and UC-ramping. Rolling tests compare window objectives, committed
boundary storage and thermal energy, and test wrapping, partial final windows
and infeasibility. Degenerate optimal dispatch and duals can differ between
solver versions; identical nonunique point solutions are not guaranteed.

Regenerate all input-model references with
`julia --project=<matched-environment> tests\reference\all-models.jl
<upstream-checkout>\test\inputs`. Validation and rolling references use
`tests\reference\validation.jl` and `tests\reference\rolling.jl`.
Regenerate the Tiny reference
fixture with `julia --project=<upstream-checkout> tests\reference\tiny-model.jl
tests\fixtures\Tiny tests\fixtures\tiny-reference.tsv`, or substitute `Storage`
and `storage-full-reference.tsv` for the Storage reference. Optional ignored
tests export these models to MPS and solve them using an external HiGHS executable.
The CVaR reference uses `--infer-schema` to match upstream's loading method.
The binary-storage reference uses the Storage fixture with the optional mutation
argument `tests\fixtures\binary-storage-stress.sql` and output
`tests\fixtures\binary-storage-reference.tsv`.
For the Tiny variants, use `compact-profile`, `compact-efficiency`, `commitment`,
`ramping`, or `commitment-ramping` in the reference and mutation filenames.
Storage tests compare the implemented rows with Julia for the Storage fixture and
a variant with weighted representative periods, profiles and initial levels.
Regenerate them with `julia --project=<upstream-checkout>
tests\reference\storage-model.jl tests\fixtures\Storage
tests\fixtures\storage-reference.tsv` and the same command using
`tests\fixtures\storage-reference-stress.tsv tests\fixtures\storage-reference-stress.sql`
as the output and optional mutation arguments.
The Rust dependency is pinned to DuckDB 1.4.4. Use
`Comparison\scripts\pin_duckdb.jl` to pin DuckDB.jl 1.4.4 and DuckDB_jll 1.4.4+0
in an isolated Julia environment. Both benchmark runners check the actual engine
with `SELECT version()`, rather than relying on wrapper version numbers.
Tutorials that build input data with TulipaClustering depend on that separate
Julia package, which is outside the TulipaEnergyModel port. The clustering-free
tutorial and EU benchmark tests can be run with `TULIPA_UPSTREAM_DIR` pointing
to the pinned upstream checkout. Exact rolling-window objective references
can differ when a solver chooses another equally optimal storage trajectory;
the full model and rolling state have independent checks.
Database-generated internal IDs can also vary with DuckDB query ordering.
Compare mathematical models and output records by their domain keys, not by
physical row order.
The five remaining opt-in exclusions are the three external-clustering
tutorials, the exact nonunique rolling-window reference, and the nested
lint-runner test (formatting and Clippy are run directly instead).
Use `read_csv_folder_inferred` when input tables omit schema columns; then
`compile_model` fills defaults. The default `read_csv_folder` applies the schema
to the CSV reader and requires its columns.
For the conversion-balance and flow-variable reference fixtures, install the
pinned Julia upstream project's dependencies and run
`julia --project=<upstream-checkout> tests\reference\conversion.jl` and
`julia --project=<upstream-checkout> tests\reference\flow-variables.jl` on Windows.
For default population, run `julia --project=<upstream-checkout>
tests\reference\defaults.jl tests\fixtures\Tiny`.
The partition reference can similarly be run with
`julia --project=<upstream-checkout> tests\reference\partitions.jl tests\fixtures\Tiny`.
The investment-variable reference is `tests\reference\investments.jl`.
The Tiny index reference is `tests\reference\tiny-indices.jl tests\fixtures\Tiny`.
The consumer-balance reference is `tests\reference\consumer.jl`.
The commitment and power-flow variable reference is `tests\reference\unit-commitment.jl`.
The decommission variable reference is `tests\reference\decommission.jl`.
The CVaR variable reference is `tests\reference\cvar.jl`.
The storage-variable reference is `tests\reference\storage-variables.jl`.
The objective-discount reference is `tests\reference\objective-discounts.jl tests\fixtures\Tiny`.
The investment-cost reference is `tests\reference\investment-costs.jl`.
The scenario operational-cost reference is `tests\reference\operational-costs.jl`.
The CVaR objective reference is `tests\reference\objective-cvar.jl`.
The unit-commitment-logic reference is `tests\reference\unit-commitment-logic.jl`.
The up/down-time reference is `tests\reference\unit-commitment-up-time.jl`;
minimum-output and energy references are `tests\reference\min-output-flow.jl`
and `tests\reference\energy.jl`.
The vintage-flow constraint reference is `tests\reference\vintage-flow-constraint.jl`.
The flow-relationships reference is `tests\reference\flow-relationships.jl`.
The DC power-flow reference is `tests\reference\power-flow.jl`.
The multi-year availability reference is `tests\reference\multi-year.jl`.
The Tiny capacity reference is `tests\reference\tiny-capacity.jl tests\fixtures\Tiny`.
For whole-model comparisons, `tests\reference\export-mps.jl` accepts an
upstream CSV input folder and an output MPS filename.

The copied schema, SQL and upstream test fixtures originate from TulipaEnergyModel.jl and are
distributed under the [Apache License 2.0](LICENSE).

`mps::write_mps` exports the sparse model using stable synthetic row and column
names (`R0`, `X0`, etc.); the corresponding original names remain in the sparse
model's ordered metadata. The optional ignored HiGHS smoke test requires a
HiGHS executable and its runtime libraries on `PATH`, plus
`TULIPA_HIGHS_EXECUTABLE` pointing to that executable.
