//! Rust port of [TulipaClustering.jl](https://github.com/TulipaEnergy/TulipaClustering.jl)
//! version 0.5.3: finding representative periods of time series profiles stored
//! in DuckDB.
//!
//! The main entry point is [`cluster`] (Julia `cluster!`), which reads a long
//! profiles table, splits it into periods, finds representative periods per
//! group (k-means, k-medoids or hull methods), fits the weights and writes the
//! tables `profiles_rep_periods`, `rep_periods_mapping`, `rep_periods_data` and
//! `timeframe_data`. The lower-level building blocks are exported as well.
//!
//! The clustering algorithms of Clustering.jl 0.15.8 and the distances of
//! Distances.jl 0.10.12 that TulipaClustering uses are implemented in this crate.
//!
//! Each Julia source file has one Rust file with the same name (see
//! `upstream-file-map.csv`): `src/<file>.jl` of TulipaClustering.jl is
//! `src/<file>.rs`, Clustering.jl's `src/<file>.jl` is `src/clustering-jl/<file>.rs`
//! and Distances.jl's `src/metrics.jl` is `src/distances-jl/metrics.rs`. The
//! remaining modules (`table`, `matrix`, `linalg`, `rng`, `error`) replace
//! DataFrames.jl, LinearAlgebra and Random and have no upstream counterpart.

#![forbid(unsafe_code)]
// Numeric code ported from Julia reads more clearly with explicit index loops.
#![allow(clippy::needless_range_loop)]

// TulipaClustering.jl, in the `include` order of `src/TulipaClustering.jl`.
pub mod cluster;
pub mod convenience;
#[path = "data-validation.rs"]
pub mod data_validation;
#[path = "find-representative-periods.rs"]
pub mod find_representative_periods;
pub mod io;
#[path = "profiles-table-layout.rs"]
pub mod profiles_table_layout;
pub mod structures;
pub mod weight_fitting;

// Clustering.jl and Distances.jl.
#[path = "distances-jl/metrics.rs"]
pub mod distances;
#[path = "clustering-jl/kmeans.rs"]
pub mod kmeans;
#[path = "clustering-jl/kmedoids.rs"]
pub mod kmedoids;
#[path = "clustering-jl/seeding.rs"]
pub mod seeding;

// Rust support code without an upstream file.
pub mod error;
pub mod linalg;
pub mod matrix;
pub mod rng;
pub mod table;

pub use cluster::{
    combine_periods, df_to_matrix_and_keys, find_auxiliary_data, find_period_weights,
    greedy_convex_hull, matrix_and_keys_to_df, split_into_periods,
    validate_df_and_find_key_columns, validate_initial_representatives,
};
pub use convenience::{
    cluster, dummy_cluster, transform_wide_to_long, ClusterOptions, WideToLongOptions,
};
pub use data_validation::{validate_data, validate_layout, ValidationOptions};
pub use distances::Distance;
pub use error::{Error, Result};
pub use find_representative_periods::{
    find_representative_periods, ClusteringMethod, ClusteringParams,
    FindRepresentativePeriodsOptions,
};
pub use io::{
    combine_group_results, read_table, weight_matrix_to_df, write_clustering_result_to_tables,
    write_grouped_clustering_result_to_tables, ColumnTypes, GroupClusteringResult, GroupMetadata,
};
pub use kmeans::{kmeans, KmeansResult};
pub use kmedoids::{kmedoids, KmedoidsResult};
pub use matrix::{Matrix, WeightMatrix};
pub use profiles_table_layout::{ProfilesTableLayout, ProfilesTableLayoutBuilder};
pub use rng::Rng;
pub use seeding::SeedingInit;
pub use structures::{AuxiliaryClusteringData, ClusteringResult};
pub use table::{Cell, DataTable};
pub use weight_fitting::{
    fit_rep_period_weights, fit_rep_period_weights_for_result, project_onto_nonnegative_orthant,
    project_onto_simplex, project_onto_standard_basis, projected_subgradient_descent,
    SubgradientParams, WeightFittingParams, WeightType,
};
