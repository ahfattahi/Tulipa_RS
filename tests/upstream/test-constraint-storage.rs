use duckdb::Connection;
use tulipa_energy_model::constraints::capacity::{
    add_aggregated_capacity_constraints, CapacityDirection,
};
use tulipa_energy_model::constraints::create::compute_constraints_indices;
use tulipa_energy_model::constraints::storage::{
    add_accumulated_storage_balances, add_accumulated_storage_extrema_bounds,
    add_inter_period_storage_balances, add_inter_period_storage_level_bounds,
    add_intra_period_storage_balances, add_intra_period_storage_level_bounds,
    add_storage_cycling_constraints, StorageLevelBound,
};
use tulipa_energy_model::data_preparation::{
    calculate_stochastic_scenario_probabilities, create_highest_resolution_table,
    create_lowest_resolution_table, create_merged_tables, create_unrolled_partition_tables,
    populate_with_defaults,
};
use tulipa_energy_model::expressions::multi_year::AffineExpression;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::expressions::storage::add_storage_expressions;
use tulipa_energy_model::io::{create_empty_unless_exists, read_csv_folder};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};
use tulipa_energy_model::variables::create::compute_variables_indices;
use tulipa_energy_model::variables::decommission::add_decommission_variables;
use tulipa_energy_model::variables::flows::add_flow_variables;
use tulipa_energy_model::variables::investments::add_investment_variables;
use tulipa_energy_model::variables::storage::add_storage_variables;

#[test]
fn intra_period_rows_match_julia_storage_fixture() {
    compare_storage_fixture(include_str!("../fixtures/storage-reference.tsv"), false);
}

#[test]
fn storage_rows_match_julia_with_profiles_and_initial_levels() {
    compare_storage_fixture(
        include_str!("../fixtures/storage-reference-stress.tsv"),
        true,
    );
}

fn compare_storage_fixture(reference: &str, stress: bool) {
    let connection = Connection::open_in_memory().unwrap();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("Storage");
    read_csv_folder(&connection, folder).unwrap();
    if stress {
        connection
            .execute_batch(include_str!("../fixtures/storage-reference-stress.sql"))
            .unwrap();
    }
    populate_with_defaults(&connection).unwrap();
    for table in [
        "assets_rep_periods_partitions",
        "flows_rep_periods_partitions",
        "assets_timeframe_partitions",
        "flows_relationships",
        "stochastic_scenario",
        "investment_group_asset",
        "investment_group_asset_membership",
        "assets_profiles",
        "assets_timeframe_profiles",
        "flows_profiles",
        "profiles_rep_periods",
        "profiles_timeframe",
    ] {
        create_empty_unless_exists(&connection, table).unwrap();
    }
    create_unrolled_partition_tables(&connection).unwrap();
    calculate_stochastic_scenario_probabilities(&connection).unwrap();
    create_merged_tables(&connection).unwrap();
    create_lowest_resolution_table(&connection).unwrap();
    create_highest_resolution_table(&connection).unwrap();
    compute_variables_indices(&connection).unwrap();
    compute_constraints_indices(&connection).unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let flows = add_flow_variables(&connection, &mut model).unwrap();
    let investments = add_investment_variables(&connection, &mut model).unwrap();
    let decommissions = add_decommission_variables(&connection, &mut model).unwrap();
    let storage = add_storage_variables(&connection, &mut model).unwrap();
    let availability = create_multi_year_expressions(
        &connection,
        &MultiYearVariables {
            assets_investment: &investments.assets,
            assets_decommission: &decommissions.assets,
            assets_investment_energy: &investments.assets_energy,
            assets_decommission_energy: &decommissions.assets_energy,
            flows_investment: &investments.flows,
            flows_decommission: &decommissions.flows,
        },
    )
    .unwrap();
    let capacity = add_storage_expressions(&connection, &availability).unwrap();
    for direction in [CapacityDirection::Incoming, CapacityDirection::Outgoing] {
        add_aggregated_capacity_constraints(
            &connection,
            &mut model,
            &flows,
            &availability.assets_aggregated,
            direction,
        )
        .unwrap();
    }
    add_intra_period_storage_balances(&connection, &mut model, &storage.intra, &flows, &capacity)
        .unwrap();
    add_accumulated_storage_balances(&connection, &mut model, &storage.accumulated, &flows)
        .unwrap();
    add_accumulated_storage_extrema_bounds(
        &connection,
        &mut model,
        &storage.accumulated,
        &storage.max_increase,
        &storage.max_decrease,
    )
    .unwrap();
    add_inter_period_storage_balances(
        &connection,
        &mut model,
        &storage.inter,
        &storage.accumulated,
        &capacity,
    )
    .unwrap();
    add_inter_period_storage_level_bounds(
        &connection,
        &mut model,
        &storage.inter,
        &storage.max_increase,
        &capacity,
        StorageLevelBound::Maximum,
    )
    .unwrap();
    add_inter_period_storage_level_bounds(
        &connection,
        &mut model,
        &storage.inter,
        &storage.max_decrease,
        &capacity,
        StorageLevelBound::Minimum,
    )
    .unwrap();
    add_storage_cycling_constraints(
        &connection,
        &mut model,
        &storage.intra,
        &storage.inter,
        &capacity,
    )
    .unwrap();
    for bound in [StorageLevelBound::Minimum, StorageLevelBound::Maximum] {
        add_intra_period_storage_level_bounds(
            &connection,
            &mut model,
            &storage.intra,
            &capacity,
            bound,
        )
        .unwrap();
    }
    let model = model.build().unwrap();
    let rows: std::collections::BTreeMap<_, _> = model
        .constraints
        .iter()
        .map(|row| (row.name.as_str(), row))
        .collect();
    let mut coefficients = std::collections::BTreeMap::new();
    for (column, variable) in model.variables.iter().enumerate() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            coefficients.insert(
                (
                    model.constraints[model.row_indices[offset]].name.as_str(),
                    variable.name.as_str(),
                ),
                model.values[offset],
            );
        }
    }
    let number = |value: &str| match value {
        "Inf" => f64::INFINITY,
        "-Inf" => f64::NEG_INFINITY,
        _ => value.parse::<f64>().unwrap(),
    };
    let close = |a: f64, b: f64| a == b || (a - b).abs() <= 1e-8 + 1e-10 * b.abs();
    let mut row_count = 0;
    let mut coefficient_count = 0;
    for line in reference.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "R" => {
                let row = rows[fields[1]];
                assert!(
                    close(row.lower, number(fields[2])),
                    "{} lower {} != {}",
                    fields[1],
                    row.lower,
                    fields[2]
                );
                assert!(
                    close(row.upper, number(fields[3])),
                    "{} upper {} != {}",
                    fields[1],
                    row.upper,
                    fields[3]
                );
                row_count += 1;
            }
            "A" => {
                let actual = coefficients[&(fields[1], fields[2])];
                assert!(
                    close(actual, number(fields[3])),
                    "{} / {}: {} != {}",
                    fields[1],
                    fields[2],
                    actual,
                    fields[3]
                );
                coefficient_count += 1;
            }
            tag => panic!("unexpected storage reference record {tag}"),
        }
    }
    assert_eq!(row_count, rows.len());
    assert_eq!(coefficient_count, coefficients.len());
    assert_eq!(row_count, if stress { 1549 } else { 1548 });
}

#[test]
fn intra_period_balances_handle_initial_and_cyclic_levels_and_inflows() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE cons_balance_storage_rep_period (id BIGINT, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO cons_balance_storage_rep_period VALUES (1,'a',2030,1,1,2), (2,'a',2030,1,3,4), (3,'b',2030,1,1,2), (4,'b',2030,1,3,4);
         CREATE TABLE asset (asset VARCHAR, type VARCHAR);
         INSERT INTO asset VALUES ('a','storage'), ('b','storage');
         CREATE TABLE asset_commission (asset VARCHAR, commission_year INTEGER, storage_loss_from_stored_energy DOUBLE, storage_charging_efficiency DOUBLE, storage_discharging_efficiency DOUBLE);
         INSERT INTO asset_commission VALUES ('a',2030,0.1,0.8,0.5), ('b',2030,0.1,0.8,0.5);
         CREATE TABLE asset_milestone (asset VARCHAR, milestone_year INTEGER, initial_storage_level DOUBLE, storage_inflows DOUBLE);
         INSERT INTO asset_milestone VALUES ('a',2030,0.5,2), ('b',2030,NULL,0);
         CREATE TABLE expr_available_energy_capacity_aggregated_vintage_method (id BIGINT, asset VARCHAR, milestone_year INTEGER);
         INSERT INTO expr_available_energy_capacity_aggregated_vintage_method VALUES (1,'a',2030), (2,'b',2030);
         CREATE TABLE assets_profiles (asset VARCHAR, commission_year INTEGER, profile_type VARCHAR, profile_name VARCHAR);
         INSERT INTO assets_profiles VALUES ('a',2030,'inflows','in');
         CREATE TABLE profiles_rep_periods (profile_name VARCHAR, milestone_year INTEGER, rep_period INTEGER, timestep INTEGER, value DOUBLE);
         INSERT INTO profiles_rep_periods VALUES ('in',2030,1,1,1), ('in',2030,1,2,2), ('in',2030,1,3,3), ('in',2030,1,4,4);
         CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, resolution DOUBLE);
         INSERT INTO rep_periods_data VALUES (2030,1,0.5);
         CREATE TABLE var_flow (id BIGINT, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, conversion_coefficient DOUBLE, storage_coefficient DOUBLE);
         INSERT INTO var_flow VALUES (1,'source','a',2030,1,2,3,1,2), (2,'a','sink',2030,1,1,4,1,0.5);",
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..7)
        .map(|i| {
            builder
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    let capacity = [
        AffineExpression {
            constant: 28.0,
            terms: vec![(vars[4], 4.0)],
        },
        AffineExpression {
            constant: 0.0,
            terms: vec![],
        },
    ];
    add_intra_period_storage_balances(&connection, &mut builder, &vars[..4], &vars[5..], &capacity)
        .unwrap();
    let model = builder.build().unwrap();
    assert_eq!(
        model
            .constraints
            .iter()
            .map(|row| row.lower)
            .collect::<Vec<_>>(),
        [20.0, 14.0, 0.0, 0.0]
    );
    let mut actual = vec![vec![0.0; 7]; 4];
    for column in 0..7 {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            actual[model.row_indices[offset]][column] = model.values[offset];
        }
    }
    let expected = [
        [1.0, 0.0, 0.0, 0.0, -2.0, -0.8, 1.0],
        [-0.81, 1.0, 0.0, 0.0, 0.0, -0.8, 1.0],
        [0.0, 0.0, 1.0, -0.81, 0.0, 0.0, 0.0],
        [0.0, 0.0, -0.81, 1.0, 0.0, 0.0, 0.0],
    ];
    for (row, expected_row) in actual.iter().zip(expected) {
        for (value, expected_value) in row.iter().zip(expected_row) {
            assert!((value - expected_value).abs() < 1e-12);
        }
    }
}

#[test]
fn intra_period_storage_bounds_apply_profile_to_capacity_expression() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/storage-bounds.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..3)
        .map(|i| {
            model
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    let capacity = [AffineExpression {
        constant: 28.0,
        terms: vec![(vars[1], 4.0), (vars[2], -4.0)],
    }];
    add_intra_period_storage_level_bounds(
        &connection,
        &mut model,
        &vars[..1],
        &capacity,
        StorageLevelBound::Maximum,
    )
    .unwrap();
    add_intra_period_storage_level_bounds(
        &connection,
        &mut model,
        &vars[..1],
        &capacity,
        StorageLevelBound::Minimum,
    )
    .unwrap();
    let model = model.build().unwrap();
    assert!((model.constraints[0].upper - 22.4).abs() < 1e-12);
    assert_eq!(model.constraints[1].lower, 7.0);
    assert_eq!(model.column_starts, [0, 2, 4, 6]);
    for (actual, expected) in model.values.iter().zip([1.0, 1.0, -3.2, -1.0, 3.2, 1.0]) {
        assert!((*actual - expected).abs() < 1e-12);
    }
}
