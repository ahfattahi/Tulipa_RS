# Rust vs Julia: matched-release, validated comparison

Both implementations use **DuckDB engine v1.4.4**, with **input validation
enabled**, **one DuckDB thread**, and the pinned TulipaEnergyModel.jl commit
`c5c1b11bb409f74ddcfcdb8d9e41438f5ed66df4`. Julia runs in a fresh process
without application warm-up. Its runtime startup, imports and JIT compilation
are included and itemized, not hidden.

These final measurements replace the earlier comparisons that omitted Rust
validation, used different DuckDB releases, or overlapped another session's
builds. All final samples ran sequentially after implementation and testing
stopped. Source/executable fingerprints were checked before and after the cohort.

## Summary

Small and big results are medians of **two fresh-process samples per
implementation and case**. Huge results are **one fresh-process observation
per implementation**, measured in a later cohort on the same machine.
Memory is the peak working set/RSS through construction in decimal GB.

| Case | Implementation | CSV load + validated build | Startup + imports + load + build | Full process wall time | Memory through build |
|---|---|---:|---:|---:|---:|
| Small | Rust, 1 worker | 6.347 s | **6.596 s** | 7.316 s | 0.630 GB |
| Small | Rust, 8 workers | 4.002 s | **4.019 s** | 4.174 s | 0.664 GB |
| Small | Julia | 36.107 s | **39.234 s** | 49.979 s | 2.993 GB |
| Big | Rust, 1 worker | 70.039 s | **70.055 s** | 81.747 s | 7.260 GB |
| Big | Rust, 8 workers | 55.396 s | **55.413 s** | 58.348 s | 7.464 GB |
| Big | Julia | 794.593 s | **797.807 s** | 874.095 s | 23.297 GB |
| Huge | Rust, 1 worker | 151.592 s | **151.612 s** | 181.250 s | 14.590 GB |
| Huge | Rust, 8 workers | 130.116 s | **130.136 s** | 143.292 s | 14.786 GB |
| Huge | Julia | 2,912.026 s | **2,915.182 s** | 3,147.654 s | 41.560 GB |

The startup-inclusive pipeline is approximately **5.9x faster** in serial Rust
and **9.8x faster** with eight Rust workers on the small case; **11.4x** and
**14.4x**, respectively, on the big case. These ratios are specific to these
cases and configurations, not universal scaling or solver-performance claims.
On the huge case, the observed startup-inclusive ratios are **19.2x** and
**22.4x**, respectively. Julia's full process took approximately **52.5 minutes**.
One observation per implementation is not enough to estimate variance.

The startup-inclusive subtotal includes runtime initialization, package imports,
CSV loading and every build phase, including JIT compilation triggered there.
It excludes diagnostic auditing, Gurobi loading, process teardown and untimed
bookkeeping. The full-process column includes all of those costs.
Rust serial samples include a Gurobi load-only check; parallel Rust samples
do not. Julia includes a model audit. Therefore full-process ratios alone are
not clean compiler speedups.

| Case | Variables | Integer variables | Structural constraints | Nonzeros |
|---|---:|---:|---:|---:|
| EU-small-30rp | 497,395 | 0 | 547,025 | 1,310,127 |
| EU-big-x4 | 6,471,820 | 0 | 6,952,580 | 15,955,720 |
| EU-huge-x8 | 12,943,640 | 0 | 13,905,160 | 31,911,440 |

All samples for each case have identical counts. The small case is below
one million variables; the big case exceeds six million. The huge case has
more than **12 million variables and 12 million constraints**, as requested.

| Case | Rust serial load + build samples | Rust parallel samples | Julia samples |
|---|---|---|---|
| Small | 6.555 / 6.139 s | 4.036 / 3.968 s | 36.462 / 35.752 s |
| Big | 71.883 / 68.194 s | 54.050 / 56.741 s | 798.350 / 790.835 s |
| Huge | 151.592 s | 130.116 s | 2,912.026 s |

## Chart-ready phase timings

Use the combined unrounded [wide CSV](results/timings-wide.csv) or
[long CSV](results/timings-long.csv) to create stacked bars across all three sizes.
The wide CSV has **15 sample rows**; the long CSV has **285 stage rows**,
including parallel Rust. They retain the original 12 small/big observations
and add three huge observations, without replacing or averaging raw samples.
Each sample's disjoint stages sum to its externally
measured process wall time, verified within `1e-9` seconds.

Below are stage medians for serial Rust and Julia, in seconds.

| Stage | Small Rust | Small Julia | Big Rust | Big Julia |
|---|---:|---:|---:|---:|
| Runtime startup | 0.250 | 0.199 | 0.016 | 0.203 |
| Package imports, excluding measured JIT | 0.000 | 2.773 | 0.000 | 2.850 |
| Application warm-up | 0.000 | 0.000 | 0.000 | 0.000 |
| Measured JIT compilation | 0.000 | 18.266 | 0.000 | 17.798 |
| CSV loading, excluding measured JIT | 0.344 | 0.753 | 0.759 | 1.599 |
| Defaults | 0.105 | 0.124 | 0.188 | 0.237 |
| Optional tables and scenarios | 0.030 | 0.030 | 0.029 | 0.031 |
| Data validation | 0.112 | 0.556 | 0.182 | 0.640 |
| Partitions | 0.337 | 0.386 | 4.689 | 4.149 |
| Merged tables | 0.329 | 0.575 | 6.186 | 8.165 |
| Lowest resolution | 0.273 | 0.716 | 4.891 | 9.828 |
| Highest resolution | 0.552 | 0.763 | 12.251 | 13.514 |
| Variable indices | 0.118 | 0.197 | 1.544 | 1.865 |
| Constraint indices | 0.170 | 0.314 | 1.767 | 2.195 |
| Profiles and model assembly | 3.976 | 14.438 | 37.545 | 735.677 |
| Diagnostic audit | 0.000 | 3.352 | 0.000 | 62.897 |
| Gurobi model loading only | 0.581 | 0.000 | 9.642 | 0.000 |
| Optimization | 0.000 | 0.000 | 0.000 | 0.000 |
| Other process overhead | 0.139 | 6.537 | 2.058 | 12.445 |

### Huge case: measured phase times

These are single observations in seconds, not medians.

| Stage | Rust, 1 worker | Rust, 8 workers | Julia |
|---|---:|---:|---:|
| Runtime startup | 0.020 | 0.020 | 0.183 |
| Package imports, excluding measured JIT | 0.000 | 0.000 | 2.814 |
| Application warm-up | 0.000 | 0.000 | 0.000 |
| Measured JIT compilation | 0.000 | 0.000 | 18.997 |
| CSV loading, excluding measured JIT | 1.077 | 0.947 | 1.801 |
| Defaults | 0.260 | 0.260 | 0.337 |
| Optional tables and scenarios | 0.028 | 0.030 | 0.030 |
| Data validation | 0.219 | 0.222 | 0.735 |
| Partitions | 10.247 | 9.002 | 10.335 |
| Merged tables | 15.676 | 12.856 | 16.983 |
| Lowest resolution | 9.726 | 9.195 | 21.026 |
| Highest resolution | 24.693 | 25.996 | 31.242 |
| Variable indices | 2.574 | 3.209 | 4.714 |
| Constraint indices | 3.210 | 3.741 | 4.775 |
| Profiles and model assembly | 83.866 | 64.642 | 2,802.195 |
| Diagnostic audit | 0.000 | 0.000 | 199.303 |
| Gurobi model loading only | 22.607 | 0.000 | 0.000 |
| Optimization | 0.000 | 0.000 | 0.000 |
| Other process overhead | 7.047 | 13.173 | 32.183 |

The huge cohort's raw JSON/logs and separate timing exports are in
[final-huge-cold](results/final-huge-cold). The runner's own processes did not
overlap. This is a shared Windows machine: a short additional Julia process
was observed late in the long Julia measurement. These single-sample timings
must not be presented as a controlled, noise-free performance experiment.

### Accounting details

- **Runtime startup** is measured externally, from process launch to the first
  timestamp in the executable/script.
- Julia's `Base.cumulative_compile_timing` measures compilation triggered inside
  imports, loading, build phases and auditing. Those deltas are subtracted from
  their parent phases and collected into **JIT compilation**, avoiding double
  counting. Raw JSON retains the inclusive phase times and `jit/<phase>` deltas.
  Compilation outside those instrumented sections remains in other overhead.
- No `Tiny` warm-up is performed. Installed/precompiled packages and OS file
  caches are retained: these are cold application processes, not cold-disk
  tests. No shared-machine caches were flushed.
- Julia prepares profiles eagerly; Rust accesses them during assembly.
  **Profiles and model assembly** is the comparable combined stage.
- Raw Rust JSON also reports variable, constraint-family and objective
  subphases. These are nested timings: **do not add them to their parent stages**.
  In parallel mode, summed family times may exceed elapsed assembly time.
- **Other process overhead** is the measured residual: argument/script setup,
  connection creation, GC, destruction, output and untimed bookkeeping.
- Memory includes runtime/package/compiler memory through construction.
  Later Gurobi/audit peaks are available separately in raw JSON.
- The initial export mislabeled parallel samples as `rust`. Their labels were
  corrected to `rust-parallel` after measurement and the CSVs regenerated;
  no measured times, compiler source, executable or measurement fingerprints
  were changed. The runner now preserves variant labels directly.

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

Gurobi 13 loaded all three benchmark sizes successfully in the serial samples.
Its variable, row and nonzero counts exactly matched the Rust model.
**Neither benchmark model was optimized with Gurobi or HiGHS.**
Matching large-case counts is a structural sanity check, not a full six- or
twelve-million-variable coefficient comparison.

## Cases and reproduction

The cases derive from upstream `benchmark/EU`:

- **EU-small-30rp:** retain 30 representative periods; remap removed periods
  modulo 30 and aggregate mapping weights.
- **EU-big-x4:** four independent copies of the full network, with suffixed asset
  names and shared profiles. These are independent networks, not scenarios.
- **EU-huge-x8:** eight independent copies of the full network, using the same
  asset-name suffix and shared-profile scheme as the big case.

Generated input folders remain outside the repository. Recreate them using
absolute local paths for the placeholders below:

```powershell
git clone https://github.com/TulipaEnergy/TulipaEnergyModel.jl.git <upstream>
git -C <upstream> checkout c5c1b11bb409f74ddcfcdb8d9e41438f5ed66df4
julia Comparison\scripts\pin_duckdb.jl <environment> <upstream>
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-small-30rp --rep-periods 30
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-big-x4 --copies 4
python Comparison\scripts\make_cases.py <upstream>\benchmark\EU <cases>\EU-huge-x8 --copies 8
cargo build --release --all-features --example benchmark
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\new-run --samples 2
python Comparison\scripts\run_benchmarks.py --rust target\release\examples\benchmark.exe --julia <julia.exe> --project <environment> --cases <cases> --output Comparison\results\new-huge-run --case EU-huge-x8 --samples 1
```

Without `--case`, the runner retains its original small/big selection.
Repeat `--case` to select several sizes. The huge size guard checks both
variable and constraint counts against 12 million; three focused Python tests
cover the threshold, cross-implementation count mismatch and missing samples.

The runner measures all variants sequentially, checks actual engine/thread
settings, equal counts, required size thresholds and stable fingerprints.
Keep other builds/tests stopped until the cohort finishes. Configure native
solver DLL search paths and a Gurobi license before running.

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
| Gurobi | 13, model loading only |

Older results remain in [results](results) for traceability;
[final-cold](results/final-cold) supplies the small/big data and
[final-huge-cold](results/final-huge-cold) supplies the huge data.

## Comparison presentation

The updated [slide deck](rust-vs-julia.pdf) uses these latest cohorts. The main
section shows model sizes (variables, constraints, nonzeros), a Rust 8-worker
versus Julia headline table (times also in minutes for big/huge), per-size
stacked stage charts with a definition of every legend group, RAM, a pros and
cons slide, the conclusion and a thank-you slide. Reserved slides after the
thank-you slide hold the measurement checks, method, the Rust 1 versus 8 worker
comparison and all 19 stages. Main slides are in `slides/comparison.tex`;
reserved slides are in `slides/reserved.tex`.

Comparison bars use the end-to-end run time **excluding two benchmark-only
checks**: the Gurobi load-only connectivity check (run only in the serial Rust
samples) and Julia's post-build JuMP counting audit. Both remain in the raw
data, appendix tables and `run_excluding_diagnostics` versus stage rows of the
chart CSV. Every Julia sample is a new `julia.exe` process without warm-up; its
measured JIT is about 18-19 s at every size, because compilation depends on the
code paths exercised rather than model size.
Small/big use medians of two samples; huge uses one observation, with its
shared-machine caveat shown on the slide.

Editable sources are in [slides](slides); the grouped numeric chart values are
in [slide-chart-data.csv](results/slide-chart-data.csv). Regenerate with
`python Comparison\scripts\build_slides.py` after installing LuaLaTeX and
placing the existing TNO template (including its locally licensed fonts) in
`TNO-Slide-Template`. The generator checks matched engine/thread settings,
model counts, one-to-one stage grouping and wall-time accounting, and rejects
LaTeX overflow/missing glyphs. It exports the PDF here and updates the original
template-folder deck. The local TNO template checkout and its font files remain
excluded from this repository.

## End-to-end comparison with Gurobi

A second deck, [rust-vs-julia-gurobi.pdf](rust-vs-julia-gurobi.pdf), repeats the
comparison with the model solved by Gurobi. The model-building deck above is
unchanged. Each run measures everything from process start to exit: startup and
imports, JIT, CSV loading, validation, model building, creating the Gurobi
environment and loading the model into it, barrier optimisation, reading back
primal and dual values and saving them in DuckDB (`save_solution`), and CSV
export of the solution.

Settings: Gurobi 13.0.3 in both (Tulipa_RS loads the Gurobi.jl artifact via
`GUROBI_HOME`), Method = barrier, Threads = 8, Crossover = 0; one DuckDB
thread; Tulipa_RS uses 8 build workers. One fresh process per variant; the runs
were executed in parallel (`--parallel`), so treat times as indicative.

| Case | Variables / constraints / nonzeros | Tulipa_RS | Tulipa.jl | Speedup | Gurobi solve RS / jl | Peak RAM RS / jl |
|---|---|---:|---:|---:|---:|---:|
| Small, `EU-small-15x2rd` | 0.50M / 0.55M / 1.3M | 9.5 s | 75.5 s | 7.9x | 4 / 5 s | 1.0 / 3.7 GB |
| Big, `EU-400rd` | 6.4M / 6.8M / 15.8M | 14.0 min | 37.5 min | 2.7x | 732 / 677 s | 11.9 / 29.8 GB |
| Huge, `EU-800rd` | 12.8M / 13.6M / 31.5M | 24.4 min | 98.6 min | 4.0x | 1,186 / 1,283 s | 23.9 / 56.1 GB |

Times exclude Julia's JuMP counting audit. All runs reach status optimal.
Barrier without crossover stops at a convergence tolerance and the two
implementations order rows differently, so objectives agree only approximately
(relative difference at most 4.3e-5; the runner accepts up to 1e-4).

### EU-800rd: model preparation versus full run

The README leads with the **18.6x model-preparation speedup**, alongside
**4.0x faster end-to-end execution when solve time is included**. Both use
the **same EU-800rd measurements**:

| Timing scope | Rust | Julia | Julia / Rust |
|---|---:|---:|---:|
| Model preparation (startup, input loading and validated construction) | 3.2 min | 59.2 min | **18.6x** |
| End-to-end, including Gurobi solve time | 24.4 min | 98.6 min | **4.0x** |
| Gurobi optimization only (part of the full run) | 19.8 min | 21.4 min | 1.1x |

Model preparation is the sum of measured runtime startup, package imports,
CSV loading and validated construction: **191.010 s for Rust** and
**3,549.439 s for Julia**. It excludes the Gurobi environment, model transfer,
optimization, solution saving, CSV export and other process overhead. This
is a phase subtotal from the solved runs, not a separate run without a solver.
Use the raw `runtime_startup`, `using_seconds`, `warmup_seconds`,
`load_seconds[0]` and `build_seconds[0]` fields to reproduce it; the last field
already excludes Gurobi environment creation in Julia.

The full run is `wall_seconds - stages.audit`: **1,463.356 s for Rust** and
**5,913.240 s for Julia**. The optimization-only row uses `stages.solver`.
Ratios use unrounded seconds, not the rounded minutes above. Full-run peak
working set is **23.9 GB versus 56.1 GB**, or **57% less** for Rust.

These are single observations from concurrent runs. The solver-only ratio
is not a general claim that Rust accelerates Gurobi; the settings match, but
model ordering and the chosen barrier trajectory can differ.

Cases are built with `make_cases.py` from the 100-day EU case:

- Big and huge: `--rep-day-factor 4` and `8`. Each new day is the hourly average
  of a real day and a donor day; mapping weights are split, so the year keeps its
  total weight. No copying of the energy system.
- Small: `--select-rep-periods 15 --rep-day-factor 2`. Weighted k-medoids keeps
  15 typical real days (other days are mapped to the closest kept day), then the
  same blending is applied.

Blending smooths extreme hours, so these three costs (5.43M, 5.26M, 4.60M) are
comparable with each other but below the original 100-day EU case (11.8M). The
earlier small case `EU-small-30rp` (first 30 days with modulo remapping) costs
17.2M; its Gurobi results remain in `results/gurobi-cold` for traceability.

Julia JIT now includes compilation outside the timed phases (`run_once` and
top-level code); in the model-only cohorts part of it (about 6 s) was reported
as "other". Results: [gurobi-cold](results/gurobi-cold) (big, huge) and
[gurobi-small-15x2](results/gurobi-small-15x2) (small); chart values in
[gurobi-chart-data.csv](results/gurobi-chart-data.csv). Solution files are
written to the git-ignored `solutions` folders.

