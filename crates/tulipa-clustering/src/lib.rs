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

#![forbid(unsafe_code)]
// Numeric code ported from Julia reads more clearly with explicit index loops.
#![allow(clippy::needless_range_loop)]

pub mod cluster;
pub mod convenience;
pub mod distances;
pub mod error;
pub mod hull;
pub mod io;
pub mod kmeans;
pub mod kmedoids;
pub mod layout;
pub mod linalg;
pub mod matrix;
pub mod rng;
pub mod seeding;
pub mod table;
pub mod validation;
pub mod weight_fitting;

pub use cluster::{
    combine_periods, df_to_matrix_and_keys, find_auxiliary_data, find_period_weights,
    find_representative_periods, matrix_and_keys_to_df, split_into_periods,
    validate_df_and_find_key_columns, validate_initial_representatives, AuxiliaryClusteringData,
    ClusteringMethod, ClusteringParams, ClusteringResult, FindRepresentativePeriodsOptions,
};
pub use convenience::{
    cluster, dummy_cluster, transform_wide_to_long, ClusterOptions, WideToLongOptions,
};
pub use distances::Distance;
pub use error::{Error, Result};
pub use hull::greedy_convex_hull;
pub use io::{
    combine_group_results, read_table, weight_matrix_to_df, write_clustering_result_to_tables,
    write_grouped_clustering_result_to_tables, ColumnTypes, GroupClusteringResult, GroupMetadata,
};
pub use kmeans::{kmeans, KmeansResult};
pub use kmedoids::{kmedoids, KmedoidsResult};
pub use layout::{ProfilesTableLayout, ProfilesTableLayoutBuilder};
pub use matrix::{Matrix, WeightMatrix};
pub use rng::Rng;
pub use seeding::SeedingInit;
pub use table::{Cell, DataTable};
pub use validation::{validate_data, validate_layout, ValidationOptions};
pub use weight_fitting::{
    fit_rep_period_weights, fit_rep_period_weights_for_result, project_onto_nonnegative_orthant,
    project_onto_simplex, project_onto_standard_basis, projected_subgradient_descent,
    SubgradientParams, WeightFittingParams, WeightType,
};
