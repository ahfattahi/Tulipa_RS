# tulipa-clustering

A Rust port of [TulipaClustering.jl](https://github.com/TulipaEnergy/TulipaClustering.jl) **v0.5.3**.
It finds representative periods of energy time series stored in a DuckDB database.

The crate is self-contained and uses no `unsafe` code. It needs only `duckdb` and `toml`. It ports
the parts of Clustering.jl 0.15.8 and Distances.jl 0.10.12 that TulipaClustering uses.

## File map

Each Julia file has one Rust file with the same name, so an upstream change points straight at the
Rust file to update. The maps pin the ported upstream commit and blob of every file:

| Upstream | Rust | Map |
|----------|------|-----|
| TulipaClustering.jl `src/<name>.jl` (v0.5.3) | `src/<name>.rs` (`TulipaClustering.jl` → `lib.rs`) | `upstream-file-map.csv` |
| TulipaClustering.jl `test/<name>.jl` | `tests/upstream/<name>.rs` (`runtests.jl` → `tests/upstream.rs`) | `upstream-file-map.csv` |
| TulipaClustering.jl `test/inputs/` | `tests/inputs/` | `upstream-file-map.csv` |
| Clustering.jl `src/{kmeans,kmedoids,seeding}.jl` (v0.15.8) | `src/clustering-jl/<name>.rs` | `upstream-clustering-jl-map.csv` |
| Distances.jl `src/metrics.jl` (v0.10.12) | `src/distances-jl/metrics.rs` | `upstream-distances-jl-map.csv` |

File names with hyphens are kept and loaded with `#[path = "..."]`, so the module names are
`profiles_table_layout`, `data_validation` and `find_representative_periods`. The modules `table`,
`matrix`, `linalg`, `rng` and `error` replace DataFrames.jl, LinearAlgebra and Random and have no
upstream file. To list what changed upstream since the port, run from the repository root:

```powershell
python tools\check_upstream.py <TulipaClustering.jl checkout> --package TulipaClustering.jl
```

## Public API

| Julia | Rust |
|-------|------|
| `ProfilesTableLayout(; kwargs...)` / `ProfilesTableLayout(path; kwargs...)` | `ProfilesTableLayout::default()`, `ProfilesTableLayout::builder()…build()`, `ProfilesTableLayout::from_file(path)`, `ProfilesTableLayout::builder_from_file(path)` |
| `cluster!(connection, period_duration, num_rps; kwargs...)` | `cluster(&Connection, period_duration: i64, num_rps: usize, &ClusterOptions) -> Result<Vec<GroupClusteringResult>>` |
| `dummy_cluster!(connection; kwargs...)` | `dummy_cluster(&Connection, &ClusterOptions) -> Result<Vec<GroupClusteringResult>>` |
| `transform_wide_to_long!(connection, wide, long; kwargs...)` | `transform_wide_to_long(&Connection, wide, long, &WideToLongOptions) -> Result<()>` |
| `split_into_periods!(df; period_duration, layout)` | `split_into_periods(&mut DataTable, Option<i64>, &ProfilesTableLayout) -> Result<()>` |
| `combine_periods!(df; layout)` | `combine_periods(&mut DataTable, &ProfilesTableLayout) -> Result<()>` |
| `find_auxiliary_data`, `validate_df_and_find_key_columns`, `validate_initial_representatives` | functions with the same names |
| `find_representative_periods(df, n_rp; kwargs...)` | `find_representative_periods(&DataTable, n_rp: usize, &FindRepresentativePeriodsOptions) -> Result<ClusteringResult>` |
| `fit_rep_period_weights!(weight_matrix, clustering_matrix, rp_matrix; kwargs...)` | `fit_rep_period_weights(&mut WeightMatrix, &Matrix, &Matrix, WeightType, tol, &WeightFittingParams) -> Result<()>` |
| `fit_rep_period_weights!(clustering_result; kwargs...)` | `fit_rep_period_weights_for_result(&mut ClusteringResult, WeightType, tol, &WeightFittingParams) -> Result<()>` |
| `write_clustering_result_to_tables(connection, result; database_schema)` | `write_clustering_result_to_tables(&Connection, &ClusteringResult, schema)` |
| `write_clustering_result_to_tables(connection, results_per_group, …)` | `write_grouped_clustering_result_to_tables(&Connection, &[GroupClusteringResult], n_rp, schema, &layout)` |
| `validate_data!(connection; kwargs...)` | `validate_data(&Connection, &ValidationOptions) -> Result<()>` (also `validate_layout`, `data_validation::validate_required_tables_and_columns`) |
| `weight_matrix_to_df`, `greedy_convex_hull`, `project_onto_*`, `projected_subgradient_descent!` | functions with the same names |
| `DataFrame` | `DataTable` / `Cell`, a small column-oriented table (`read_table` loads one from DuckDB) |

`ClusterOptions` has the defaults of `cluster!`:

| Field | Default |
|-------|---------|
| `input_profile_table_name` | `"profiles"` |
| `method` | `KMedoids` |
| `distance` | `Euclidean` |
| `weight_type` | `Dirac` |
| `tol` | `1e-2` |

`ClusterOptions` also has these fields:
- The input and output schemas.
- `drop_incomplete_last_period`.
- `initial_representatives` (a `DataTable`).
- `layout`.
- `clustering_params`: `init`, `max_iter`, `tol`, `seed`, `niters`, `learning_rate`, `adaptive_grad`, `heuristic_distance`.
- `weight_fitting_params`: `niters`, `learning_rate`, `adaptive_grad`.

`FindRepresentativePeriodsOptions` defaults to `KMeans` / `SqEuclidean`, like Julia.

For deterministic k-medoids (as used by the Tulipa UI), set
`clustering_params.init = Some(SeedingInit::Indices(vec![…]))` with **1-based** period indices.

The output tables match Julia in names, column order and types:
- `profiles_rep_periods`
- `rep_periods_mapping`
- `rep_periods_data`
- `timeframe_data`

These tables include the group-by and cross-by columns.

## Ported algorithms

- **Distances** (`distances`): `SqEuclidean`, `Euclidean`, `Cityblock`, `Chebyshev`,
  `Minkowski(p)`, `TotalVariation`, `CosineDist`, `CorrDist`. Each has a pairwise variant and a column-wise variant.
- **k-medoids** (`kmedoids`): Clustering.jl's alternating algorithm. Defaults are maxiter 200 and tol 1e-8. It
  reproduces Julia's tie-breaking for `argmin`/`argmax`.
- **k-means** (`kmeans`): Clustering.jl's Lloyd iterations. Defaults are maxiter 100 and tol 1e-6. It
  repicks empty clusters and updates the distance matrix incrementally.
- **Seeding** (`seeding`): `:kmpp`, `:rand`, `:kmcen` and explicit indices, for both the
  data-based variant (k-means) and the cost-matrix variant (k-medoids).
- **Greedy convex/conical hull** (`cluster::greedy_convex_hull`). It uses a Moore–Penrose pseudo-inverse (`linalg::pinv`,
  one-sided Jacobi SVD) as the starting point.
- **Weight fitting** (`weight_fitting`): projected (Ada)subgradient descent, with these projections:
  - simplex (Duchi et al.),
  - non-negative orthant,
  - standard basis.

  Weight types: Dirac, convex, conical and bounded conical.

## Tests

- `tests/upstream.rs` (`runtests.jl`) with `tests/upstream/test-*.rs`: ports of the upstream test
  files `test-cluster.jl`, `test-convenience.jl`, `test-data-validation.jl`,
  `test-profiles-table-layout.jl`, `test-io.jl` and `test-weight-fitting.jl`, one Rust file each.
  The weight-fitting tests use the committed EU subset instead of the 18 MB EU profiles file.
- `tests/julia_reference.rs` compares the four output tables of `cluster` with
  TulipaClustering.jl 0.5.3 outputs. Values must agree within 1e-8, and column names, order and DuckDB
  types must match. The cases are:
  - k-medoids with explicit init (Euclidean and cosine);
  - forced initial representatives;
  - cross-by scenario;
  - k-means with `:kmcen`;
  - the three hull methods with convex, conical and bounded-conical weights.

To regenerate the reference fixtures, run these commands from `tests/reference`. The Julia environment
must have TulipaClustering 0.5.3, DuckDB, DataFrames, CSV and Distances.

```powershell
python make_inputs.py <path to TulipaClustering test/inputs/EU/profiles.csv>   # input subsets
julia --project=<env> generate_fixtures.jl                                     # fixtures/<case>/*.csv
```

## Intentional divergences from Julia

- **Random numbers.** The RNG is xoshiro256++ with `ClusteringParams::seed` (default 42), not
  Julia's MersenneTwister. As a result, the default k-means++ seeding and `:rand` seeding do not
  produce the same results as Julia. Explicit initial indices and `:kmcen` are deterministic and
  match Julia exactly.
- **Group order** follows the order of first appearance (DataFrames' `groupby`). Julia iterates a `Dict`,
  so its order follows hashing. The written tables are the same up to row order.
- **Pivoted period columns** are sorted by period number. They are therefore stable even when the
  input rows are not sorted.
- **`rp_matrix` rows** of forced initial representatives are aligned to the key order of the
  clustering data. Julia relies on the rows being in the same order.
- **`dummy_cluster`** reads the period duration from the configured input schema/table. Julia
  always reads `profiles`.
- **Value columns** are always written as `DOUBLE`. `timestep`, `period`, `rep_period` and
  `num_timesteps` are written as `BIGINT`. Other columns keep the DuckDB type of the input
  table, except that integers are widened to `BIGINT`.
- **Stricter input checks.** These cases raise an `Error` where Julia fails obscurely or misbehaves:
  - missing or duplicate values when pivoting;
  - non-integer or < 1 periods;
  - hull methods with initial representatives but no remaining periods;
  - writing a table with no columns.
- **Floating point**: summation order differs in a few places, which can cause differences of about 1e-15.
- `display`/`show_progress` options are not ported (nothing is printed).

## Caveat

The key columns of `initial_representatives` must be in the same column order as the clustering data,
as in Julia. If they differ, the call fails with "Key columns of initial represenatives do not match
clustering data".
