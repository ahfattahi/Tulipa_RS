// Upstream test files ported 1:1 (group 1). See the header of each file for
// the corresponding upstream `test/*.jl` file.
#[macro_use]
#[path = "upstream/utils.rs"]
mod utils;

#[path = "upstream/test-aqua.rs"]
mod test_aqua;
#[path = "upstream/test-benchmarks.rs"]
mod test_benchmarks;
#[path = "upstream/test-bids.rs"]
mod test_bids;
#[path = "upstream/test-case-studies.rs"]
mod test_case_studies;
#[path = "upstream/test-pipeline.rs"]
mod test_pipeline;
#[path = "upstream/test-tutorial-files.rs"]
mod test_tutorial_files;
