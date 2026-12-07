# Tulipa_RS vs TulipaEnergyModel.jl: multi-year benchmark

Both implementations build the **same model** from the same CSV inputs, using
**DuckDB engine v1.4.4** with **one DuckDB thread**, **input validation enabled**
and the pinned TulipaEnergyModel.jl commit
`c5c1b11bb409f74ddcfcdb8d9e41438f5ed66df4`. Julia runs with one thread in a fresh
process with no warm-up, so runtime start-up, package loading and JIT compilation
are included and reported as separate items. Tulipa_RS runs with 1 and 8 build workers.

## Test design

Each case models the EU network for the milestone years **2030, 2040 and 2050**.
Every year represents its 365 days through a number of representative days. A year
cannot have more than 365 representative days, so the problem grows through
more years and more representative days per year:

| Size | Case | Rep. days per year | Rep. days total | Variables | Constraints | Nonzeros |
|---|---|---:|---:|---:|---:|---:|
| Small | `EU-MY-10rd` | 10 | 30 | 531,705 | 620,115 | 1,499,448 |
| Medium | `EU-MY-30rd` | 30 | 90 | 1,492,185 | 1,641,075 | 3,871,020 |
| Large | `EU-MY-100rd` | 100 | 300 | 4,853,865 | 5,214,435 | 11,966,790 |
| Huge | `EU-MY-365rd` | 365 | 1,095 | 17,580,225 | 18,742,155 | 41,867,319 |

Variable, constraint and nonzero counts are identical in both implementations
for every sample. The runner rejects the cohort if they differ.

## Results: model building, no solve

Times run from process start to the built model: runtime start-up, packages, JIT,
reading and validating CSVs, pre-processing and model assembly. They exclude
Julia's post-build JuMP counting audit. RAM is the peak working set after the
build, in decimal GB. Small to large: medians of two fresh processes. Huge: one
process per implementation.

| Size | TulipaEnergyModel.jl | Tulipa_RS, 1 worker | Tulipa_RS, 8 workers | Speedup 1 / 8 workers | RAM jl / RS (1 worker) | RAM saved |
|---|---:|---:|---:|---:|---:|---:|
| Small | 58.4 s | 7.68 s | 4.70 s | **7.6x / 12.4x** | 3.0 / 0.66 GB | **78%** |
| Medium | 128.5 s | 20.8 s | 14.3 s | **6.2x / 9.0x** | 6.4 / 1.7 GB | **73%** |
| Large | 10.9 min | 59.7 s | 44.7 s | **11.0x / 14.7x** | 16.1 / 5.3 GB | **67%** |
| Huge | 115.2 min | 7.6 min | 6.5 min | **15.1x / 17.8x** | 56.2 / 19.3 GB | **66%** |

With 8 workers, Tulipa_RS needs slightly more RAM: 0.69, 1.78, 5.55 and
20.1 GB.

Where the time goes, in seconds (median, same grouping as the slides):

| Size | Implementation | Start-up, packages | JIT | Read and validate | Pre-processing | Model assembly | Other |
|---|---|---:|---:|---:|---:|---:|---:|
| Small | TulipaEnergyModel.jl | 3.0 | 29.0 | 2.3 | 3.2 | 19.7 | 1.1 |
| Small | Tulipa_RS, 1 worker | 0.0 | - | 0.7 | 1.8 | 4.9 | 0.2 |
| Medium | TulipaEnergyModel.jl | 3.3 | 31.2 | 2.5 | 9.2 | 80.9 | 1.6 |
| Medium | Tulipa_RS, 1 worker | 0.0 | - | 0.9 | 6.4 | 12.9 | 0.5 |
| Large | TulipaEnergyModel.jl | 3.5 | 32.0 | 4.0 | 37.6 | 574.3 | 5.4 |
| Large | Tulipa_RS, 1 worker | 0.0 | - | 1.5 | 21.0 | 35.7 | 1.3 |
| Huge | TulipaEnergyModel.jl | 3.7 | 72.7 | 8.2 | 156.3 | 6,589.8 | 78.7 |
| Huge | Tulipa_RS, 1 worker | 0.0 | - | 4.3 | 110.4 | 318.7 | 22.7 |

Observations:

- **Model assembly** dominates TulipaEnergyModel.jl at every size beyond Small,
  and the gap widens with size. JIT is a near-fixed 29-32 s cost.
- The medium speedup (6.2x) is lower than the small one (7.6x) because Julia's
  fixed JIT cost dominates the small case.
- Tulipa_RS assembly grows faster than linearly from Large to Huge (35.7 s to
  318.7 s for 3.6x more variables). Its pre-processing becomes a large share on
  the Huge case and does not benefit from the 8 workers.
- The huge Julia JIT and "other" times are higher than at other sizes. Another
  user's 16-thread Julia job ran on the same shared machine during part of
  this observation. Treat the huge Julia time as indicative.

## End-to-end comparison with Gurobi

All four multi-year cases are also solved end to end: everything from process
start to exit, including building the model, loading it into Gurobi, barrier
optimisation, reading back primal and dual values, saving the solution in DuckDB
and CSV export. Gurobi 13.0.3 runs in both (Tulipa_RS loads the Gurobi.jl
artifact via `GUROBI_HOME`) with Method = barrier, Threads = 8 and Crossover = 0.
Tulipa_RS uses 8 build workers (called Tulipa_Rust in the slides). One fresh
process per variant. The Julia counting audit (630 s on huge) is excluded.

| Size | Variables / constraints / nonzeros | Tulipa_RS | TulipaEnergyModel.jl | Speedup | Gurobi solve RS / jl | Peak RAM RS / jl |
|---|---|---:|---:|---:|---:|---:|
| Small (10 rd/yr) | 531,705 / 620,115 / 1,499,448 | 14.8 s | 94.9 s | 6.4x | 8 / 9 s | 1.1 / 3.9 GB |
| Medium (30 rd/yr) | 1,492,185 / 1,641,075 / 3,871,020 | 45.4 s | 241.6 s | 5.3x | 25 / 24 s | 2.8 / 8.0 GB |
| Large (100 rd/yr) | 4,853,865 / 5,214,435 / 11,966,790 | 151.8 s | 1,096.6 s | 7.2x | 92 / 96 s | 9.1 / 21.8 GB |
| Huge (365 rd/yr) | 17,580,225 / 18,742,155 / 41,867,319 | 736.1 s | 9,772.4 s | 13.3x | 323 / 129 s | 32.7 / 75.8 GB |

All runs reach status optimal. Barrier without crossover stops at a convergence
tolerance and the two implementations order rows differently, so the objectives
agree only approximately (relative difference at most 2.9e-7; the runner accepts
up to 1e-4). Tulipa_RS saves 57-72% of the peak RAM and most of the time spent
around the solver: model assembly and the JuMP-to-Gurobi copy dominate the Julia
runs (huge: 7,235 s and 1,642 s).

Notes:

- Small to large ran with `--parallel 2`: both implementations of a case ran at
  the same time on the 64-core machine.
- Huge: the first Tulipa_RS run overlapped other runs and took 932 s; it is kept
  in [overlapped-first-run](results/multiyear-gurobi-huge/overlapped-first-run).
  The reported 736 s is a rerun with Tulipa_RS alone.
- Huge Gurobi ordering: the presolved model, factor nonzeros (4.7e7), barrier
  iterations (40) and work units (about 105) are identical, but Gurobi's
  ordering step took 195 s inside Tulipa_RS against 8 s inside
  TulipaEnergyModel.jl. Smaller sizes show no difference (0.4-8 s in both). The
  cause is not yet identified.

## Comparison presentation

The slide deck [rust-vs-julia-gurobi.pdf](rust-vs-julia-gurobi.pdf) presents these
results in TNO style. Tulipa_RS with 8 workers is called Tulipa_Rust throughout:

1. the models and their objectives;
2. main comparison: model building (no solve) for the four sizes;
3. main comparison: end to end with Gurobi for the four sizes;
4. stacked "where the time goes" charts per size;
5. peak RAM per size;
6. pros and cons, with advantages in green and disadvantages in red;
7. conclusion.

Reserved slides document the method and the stage definitions per size. The
README infographic [benchmark-highlights.svg](../docs/assets/benchmark-highlights.svg)
is generated from the huge case.

Editable sources are in [slides](slides), and the chart values are in
[gurobi-chart-data.csv](results/gurobi-chart-data.csv). To regenerate the deck,
the CSV and the infographic, run:

```powershell
python Comparison\scripts\build_slides.py
```

This requires LuaLaTeX and the TNO template (with its locally licensed fonts) in
the git-ignored `TNO-Slide-Template` folder. The generator checks:

- matched DuckDB version and thread settings;
- identical model counts;
- one-to-one stage grouping;
- stage times that add up to the wall time;
- that the build runs contain no solver stages;
- an optimal Gurobi status and a small objective spread.

It rejects LaTeX overflow and missing glyphs.

## Accounting details

- **Runtime start-up** is measured externally, from process launch to the first
  timestamp in the executable or script.
- Julia's `Base.cumulative_compile_timing` measures compilation inside the timed
  phases. Those deltas are subtracted from their parent phases and collected into
  **JIT compilation**, so nothing is counted twice. Raw JSON keeps the inclusive
  phase times.
- No warm-up is performed. Installed/precompiled packages and OS file caches are
  kept: these are cold application processes, not cold-disk tests.
- Julia prepares profiles eagerly, while Tulipa_RS accesses them during assembly.
  Use **pre-processing plus model assembly** for a like-for-like comparison of the
  two phases.
- **Other** is the measured residual: argument/script setup, connection creation,
  GC, output and untimed bookkeeping.
- The build cohorts skip the Gurobi load-only check (`--no-gurobi-load`), so
  the Tulipa_RS times contain no solver work.

## Correctness and conversion status

The Rust compiler validates by default using the pinned upstream's rules.
Validation, formulation compilation, solver adapters, objective breakdown,
primal/dual persistence, CSV export, rolling horizon and CLI are implemented.
All **62 mapped upstream source files** have integrated counterparts.

Final verification:

- **196 regular tests pass**, with both native solver features enabled.
- **Four external-HiGHS tests** and **nine opt-in tutorial/benchmark tests**
  pass with their runtime and upstream input paths configured.
- All test targets compile without solver features; formatting passes.
- Clippy completes with warnings and `-A clippy::approx_constant` for literal
  reference values.
- Full sparse differential comparisons cover **all 14 upstream input datasets**:
  bounds, integrality, objective coefficients/constants, row bounds and every
  nonzero. Validation diagnostics, objective expressions, dual attachments,
  persistence and rolling state have additional reference tests.

This establishes mathematical/data compatibility for the stated coverage,
not a Rust implementation of JuMP's symbolic API or a proof for every input.
Five opt-in exclusions remain: three tutorials use the separate, unported
TulipaClustering package; one expects a particular nonunique rolling storage
trajectory; and one launches nested lints, which were run directly instead.
The rolling summary now matches upstream, and the stitched solution has
independent feasibility/objective checks. Nonunique primal/dual solutions and
database row ordering need not be identical between implementations.

## Cases and reproduction

The cases are derived from the upstream `benchmark/EU` case, which has
100 representative days mapped to the 365 days of 2050:

- **Milestone years:** `--milestone-years 2030 2040 2050` repeats the single-year
  data for each milestone year. The EU benchmark has one year of profiles and
  costs, so 2030 and 2040 reuse the 2050 data.
- **Small and medium:** `--select-rep-periods 10` or `30`. Weighted k-medoids keeps
  10 or 30 real representative days, maps the other days to the closest kept
  day and adds the mapping weights, so each year still covers 365 days.
- **Large:** all 100 upstream representative days.
- **Huge:** `--reconstruct-days` turns each of the 365 days into its own
  representative day, rebuilt as the mapping-weight average of the upstream
  representative days. These are not raw hourly data.
- **Earlier one-year Gurobi case:** `--select-rep-periods 15 --rep-day-factor 2`, one year.

Generated input folders stay outside the repository. To recreate them,
replace the placeholders with absolute local paths:

```powershell
git clone https://github.com/TulipaEnergy/TulipaEnergyModel.jl.git <upstream>
git -C <upstream> checkout c5c1b11bb409f74ddcfcdb8d9e41438f5ed66df4
julia Comparison\scripts\pin_duckdb.jl <environment> <upstream>
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-MY-10rd --select-rep-periods 10 --milestone-years 2030 2040 2050
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-MY-30rd --select-rep-periods 30 --milestone-years 2030 2040 2050
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-MY-100rd --milestone-years 2030 2040 2050
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-MY-365rd --reconstruct-days --milestone-years 2030 2040 2050
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-small-15x2rd --select-rep-periods 15 --rep-day-factor 2
cargo build --release --all-features --example benchmark
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\multiyear-final --case EU-MY-10rd --case EU-MY-30rd --case EU-MY-100rd --samples 2 --no-gurobi-load
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\multiyear-huge-final --case EU-MY-365rd --samples 1 --no-gurobi-load
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\gurobi-small-15x2 --case EU-small-15x2rd --gurobi
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\multiyear-gurobi --case EU-MY-10rd --case EU-MY-30rd --case EU-MY-100rd --gurobi --gurobi-home <gurobi> --parallel 2 --samples 1
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\multiyear-gurobi-huge --case EU-MY-365rd --gurobi --gurobi-home <gurobi> --parallel 2 --samples 1
```

The runner measures all variants one after another. It checks:

- the actual DuckDB engine version and thread settings;
- equal model counts;
- stable source and executable fingerprints.

Keep other heavy jobs stopped until the cohort finishes. Before running, add
the native solver DLLs to the search path and configure a Gurobi licence.

| Environment | Version/configuration |
|---|---|
| CPU | AMD Ryzen Threadripper PRO 3995WX, 64 cores / 128 logical processors |
| Installed memory | 512 GB |
| OS | Windows 11 Education, x64 |
| Rust / Cargo | 1.100.1, Windows GNU LLVM toolchain, release build |
| Julia | 1.10.11, one Julia thread, startup file disabled |
| DuckDB engine, both sides | v1.4.4; one DuckDB thread |
| Rust DuckDB crate | 1.4.4, bundled |
| DuckDB.jl / DuckDB_jll | 1.4.4 / 1.4.4+0 |
| JuMP / TulipaIO | 1.32.1 / 0.5.3 |
| Gurobi | 13.0.3, end-to-end runs only |

Raw results:

- [multiyear-final](results/multiyear-final): small to large.
- [multiyear-huge-final](results/multiyear-huge-final): huge.
- [multiyear-gurobi](results/multiyear-gurobi): end to end with Gurobi, small to large.
- [multiyear-gurobi-huge](results/multiyear-gurobi-huge): end to end with Gurobi, huge
  (Tulipa_RS rerun alone; the overlapped first run is in `overlapped-first-run`).
- [gurobi-small-15x2](results/gurobi-small-15x2): earlier one-year Gurobi case.

Older single-year cohorts remain in [results](results) for traceability. Solution
files are written to the git-ignored `solutions` folders.