//! Port of the upstream `test/test-profiles-table-layout.jl` (TulipaClustering.jl 0.5.3).

use super::utils::*;

use tulipa_clustering::{Error, ProfilesTableLayout};

#[test]
fn layout_defaults_and_overrides() {
    let layout = ProfilesTableLayout::default();
    assert_eq!(layout.value, "value");
    assert_eq!(layout.timestep, "timestep");
    assert_eq!(layout.period, "period");
    assert_eq!(layout.profile_name, "profile_name");
    assert_eq!(layout.year, "year");
    assert_eq!(layout.scenario, "scenario");
    assert_eq!(layout.cols_to_groupby, vec!["year"]);
    assert!(layout.cols_to_crossby.is_empty());

    let layout = ProfilesTableLayout::builder()
        .value("val")
        .timestep("ts")
        .period("per")
        .profile_name("name")
        .year("yr")
        .scenario("scen")
        .cols_to_groupby(["year", "scenario"])
        .build();
    assert_eq!(
        (
            layout.value.as_str(),
            layout.timestep.as_str(),
            layout.period.as_str(),
            layout.profile_name.as_str(),
            layout.year.as_str(),
            layout.scenario.as_str()
        ),
        ("val", "ts", "per", "name", "yr", "scen")
    );
    assert_eq!(layout.cols_to_groupby, vec!["year", "scenario"]);
}

#[test]
fn layout_from_file() {
    let path = inputs_dir()
        .join("inputs")
        .join("dataframe-layout-example.toml");
    let layout = ProfilesTableLayout::from_file(&path).unwrap();
    assert_eq!(layout.value, "energy");
    assert_eq!(layout.timestep, "time_index");
    assert_eq!(layout.period, "scenario_period");

    let layout = ProfilesTableLayout::builder_from_file(&path)
        .unwrap()
        .value("override_value")
        .build();
    assert_eq!(layout.value, "override_value");
    assert_eq!(layout.timestep, "time_index");
    assert_eq!(layout.period, "scenario_period");

    assert!(matches!(
        ProfilesTableLayout::from_file(""),
        Err(Error::Argument(_))
    ));
    assert!(matches!(
        ProfilesTableLayout::from_file("nonexistent.toml"),
        Err(Error::Argument(_))
    ));
}
