# tulipa-ui

Native Windows desktop app for the Rust Tulipa Energy Model. Users pick the
input data, the solver, solve settings and the output folder in a window, so
they never need a command prompt. The interface is adapted from the Tulipa-Opt
`TulipaUI.jl` web UI; the backend is Rust instead of a Julia HTTP server.

[upstream-file-map.csv](upstream-file-map.csv) maps every TulipaUI.jl file
(NEST repository, commit `d3f98ff`) to its Rust counterpart: `ui/*` keeps the
same paths, `src/TulipaUI.jl` is `src/main.rs`, `src/results.jl` is
`src/results.rs` with `src/results/`, and `src/server.jl` is split over the
other modules in `src/`. Check for upstream UI changes with
`python tools\check_upstream.py <NEST checkout> --package TulipaUI.jl`.

## What it does

- **Input data**: built-in example datasets, or any folder of Tulipa CSV files
  (*Add input folder…*). Folders are remembered between sessions.
- **Temporal setup**: use the periods defined in the input, solve full-hourly,
  or cluster chronological profiles into representative periods with
  [`tulipa-clustering`](../tulipa-clustering/README.md) (k-medoids or k-means,
  Euclidean or cosine distance, seeded, with optional extreme periods).
- **Solver**: HiGHS is bundled. Gurobi, CPLEX and Xpress are detected on the
  computer and used when present; unavailable solvers are disabled in the list
  and the solver panel shows which library was found.
- **Solve settings**: time limit, threads, tolerances, method and the advanced
  Gurobi parameters.
- **Outputs**: each run is written to `<output folder>/<run name>/` with
  `results.duckdb` (all solution tables plus `run_summary`, `timing_summary`,
  `solver_settings` and the solver log), `solver.log`, the run configuration
  and, optionally, CSV files and duals.
- **Results, input review and scenario space**: browse previous runs, compare
  them, review inputs, and run scenario campaigns (factorial, Latin hypercube,
  Sobol and Morris designs with sensitivity indices).

Each solve runs in a separate worker process (the same executable started with
`--run-job <config>`), so a run can be cancelled and a solver crash cannot
close the window.

## Solver detection

The app first uses the override variable when it is set, then looks for each
commercial solver's shared library in these locations:

| Solver | Override variable | Searched locations |
| --- | --- | --- |
| Gurobi | `TULIPA_GUROBI_LIBRARY` | `%GUROBI_HOME%\bin`, `C:\gurobi*\win64\bin` (newest first), `PATH` |
| CPLEX | `TULIPA_CPLEX_LIBRARY` | `%CPLEX_HOME%`, `%CPLEX_STUDIO_DIR*%`, `C:\Program Files\IBM\ILOG\CPLEX_Studio*`, `PATH` |
| Xpress | `TULIPA_XPRESS_LIBRARY` | `%XPRESSDIR%`, `C:\xpressmp`, `C:\FICO\xpressmp`, `PATH` |

A standard Gurobi installation is found without any configuration. A valid
solver licence is still required to solve.

## Building

```powershell
cargo build --release -p tulipa-ui
```

The build needs the same toolchain as the model with the `highs-solver`
feature (CMake, a C/C++ compiler and libclang). On Windows the build script
embeds the Tulipa_RS icon (`assets/tulipa-rs.ico`). With llvm-mingw it also
links libc++ statically and delay-loads `WebView2Loader.dll`, and it copies that
DLL next to `target\release\tulipa-ui.exe` for development runs.

## Sharing with users

Users do not need Rust: the built app is committed in the repository root as
`Tulipa.exe`, so they pull the repository and double-click it.
`tools\package-ui.ps1` refreshes it (stripped `app` profile; `-Zip` also writes
`target\dist\Tulipa.zip`). The app is these two items, which must stay together:

```
Tulipa.exe
bin\WebView2Loader.dll
```

At start-up the app loads `WebView2Loader.dll` from `bin\` (or from beside the
exe) and shows a message if it is missing.

The Microsoft Edge WebView2 runtime is part of Windows 10 and 11. Commercial
solvers are not bundled; users install their own and the app detects them.

## Files and settings

- Settings, remembered input folders, extracted examples and the WebView2 cache
  are stored in `%APPDATA%\Tulipa` (override with `TULIPA_UI_DATA_DIR`), never
  next to the exe.
- The default output folder is `Documents\Tulipa\runs`; change it in the app.
