use duckdb::Connection;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, VariableType};
use tulipa_energy_model::variables::storage::add_storage_variables;

#[test]
fn storage_variables_have_expected_types_bounds_and_names() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE var_storage_level_intra_rep_period (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO var_storage_level_intra_rep_period VALUES (1, 'battery', 2030, 2, 1, 3);
         CREATE TABLE var_accumulated_storage_level_intra_rep_period AS SELECT * FROM var_storage_level_intra_rep_period;
         CREATE TABLE var_storage_level_inter_period (id INTEGER, asset VARCHAR, milestone_year INTEGER, scenario INTEGER, period_block_start INTEGER, period_block_end INTEGER);
         INSERT INTO var_storage_level_inter_period VALUES (1, 'battery', 2030, 3, 10, 20);
         CREATE TABLE var_max_storage_level_increase_intra_rep_period (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER);
         INSERT INTO var_max_storage_level_increase_intra_rep_period VALUES (1, 'battery', 2030, 2);
         CREATE TABLE var_max_storage_level_decrease_intra_rep_period AS SELECT * FROM var_max_storage_level_increase_intra_rep_period;
         CREATE TABLE var_is_charging (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, use_binary_storage_method VARCHAR);
         INSERT INTO var_is_charging VALUES (1, 'battery', 2030, 2, 1, 3, 'binary'), (2, 'other', 2030, 2, 1, 3, 'relaxed_binary');"
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids = add_storage_variables(&connection, &mut builder).unwrap();
    let model = builder.build().unwrap();
    let cases = [
        (
            ids.intra[0],
            "storage_level_intra_rep_period[battery,2030,2,1:3]",
            0.0,
            f64::INFINITY,
            VariableType::Continuous,
        ),
        (
            ids.inter[0],
            "storage_level_inter_period[battery,2030,3,10:20]",
            0.0,
            f64::INFINITY,
            VariableType::Continuous,
        ),
        (
            ids.accumulated[0],
            "accumulated_storage_level_intra_rep_period[battery,2030,2,1:3]",
            f64::NEG_INFINITY,
            f64::INFINITY,
            VariableType::Continuous,
        ),
        (
            ids.max_increase[0],
            "max_storage_level_increase_intra_rep_period[battery,2030,2]",
            0.0,
            f64::INFINITY,
            VariableType::Continuous,
        ),
        (
            ids.max_decrease[0],
            "max_storage_level_decrease_intra_rep_period[battery,2030,2]",
            0.0,
            f64::INFINITY,
            VariableType::Continuous,
        ),
        (
            ids.is_charging[0],
            "is_charging[battery,2030,2,1:3]",
            0.0,
            1.0,
            VariableType::Integer,
        ),
        (
            ids.is_charging[1],
            "is_charging[other,2030,2,1:3]",
            0.0,
            1.0,
            VariableType::Continuous,
        ),
    ];
    for (id, name, lower, upper, kind) in cases {
        let variable = &model.variables[id.0];
        assert_eq!(
            (
                variable.name.as_str(),
                variable.lower,
                variable.upper,
                variable.kind
            ),
            (name, lower, upper, kind)
        );
    }
}
