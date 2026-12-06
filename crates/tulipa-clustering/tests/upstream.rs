//! Port of the upstream `test/runtests.jl` (TulipaClustering.jl 0.5.3): one
//! module per upstream test file in `tests/upstream/`.

#[path = "upstream/utils.rs"]
mod utils;

#[path = "upstream/test-cluster.rs"]
mod test_cluster;
#[path = "upstream/test-convenience.rs"]
mod test_convenience;
#[path = "upstream/test-data-validation.rs"]
mod test_data_validation;
#[path = "upstream/test-io.rs"]
mod test_io;
#[path = "upstream/test-profiles-table-layout.rs"]
mod test_profiles_table_layout;
#[path = "upstream/test-weight-fitting.rs"]
mod test_weight_fitting;
