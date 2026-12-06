//! Port of `src/structures.jl` of TulipaClustering.jl 0.5.3.

use crate::matrix::{Matrix, WeightMatrix};
use crate::table::DataTable;

/// Auxiliary information about the clustering data (`AuxiliaryClusteringData`).
#[derive(Debug, Clone, PartialEq)]
pub struct AuxiliaryClusteringData {
    pub key_columns: Vec<String>,
    pub period_duration: i64,
    pub last_period_duration: i64,
    pub n_periods: usize,
    /// 1-based medoid (or hull) period indices, if the method produces them.
    pub medoids: Option<Vec<usize>>,
}

/// Result of [`find_representative_periods`] (`ClusteringResult`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClusteringResult {
    /// Long-format representative period profiles (`rep_period`, keys..., value).
    pub profiles: DataTable,
    /// Weight matrix: one row per period, one column per representative period.
    pub weight_matrix: WeightMatrix,
    pub clustering_matrix: Option<Matrix>,
    pub rp_matrix: Option<Matrix>,
    pub auxiliary_data: Option<AuxiliaryClusteringData>,
}

impl ClusteringResult {
    /// Result with only profiles and weights (`ClusteringResult(profiles, weights)`).
    pub fn new(profiles: DataTable, weight_matrix: WeightMatrix) -> Self {
        ClusteringResult {
            profiles,
            weight_matrix,
            clustering_matrix: None,
            rp_matrix: None,
            auxiliary_data: None,
        }
    }
}
