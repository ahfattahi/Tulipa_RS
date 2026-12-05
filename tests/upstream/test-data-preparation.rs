use duckdb::Connection;
use tulipa_energy_model::constraints::capacity::{
    add_aggregated_capacity_constraints, CapacityDirection,
};
use tulipa_energy_model::constraints::consumer::add_consumer_constraints;
use tulipa_energy_model::constraints::create::compute_constraints_indices;
use tulipa_energy_model::data_preparation::{
    calculate_stochastic_scenario_probabilities, compute_durations,
    create_highest_resolution_table, create_lowest_resolution_table, create_merged_tables,
    create_unrolled_partition_tables, populate_with_defaults,
};
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::expressions::operational_costs::{
    flow_operational_costs, other_operational_costs, OtherOperationalCost,
};
use tulipa_energy_model::io::{create_empty_unless_exists, read_csv_folder};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, SparseModel, VariableType};
use tulipa_energy_model::model_preparation::get_model_parameters;
use tulipa_energy_model::objectives::{
    assets_fixed_cost_aggregated_vintage_method::add_assets_fixed_cost_aggregated_vintage_method,
    assets_fixed_cost_compact_vintage_method::add_assets_fixed_cost_compact_vintage_method,
    assets_investment_cost::add_assets_investment_cost, create::prepare_objective_tables,
    flows_fixed_cost::add_flows_fixed_cost, flows_investment_cost::add_flows_investment_cost,
    flows_operational_cost::add_flows_operational_cost,
    start_up_shut_down_operational_cost::add_start_up_shut_down_operational_cost,
    storage_assets_energy_fixed_cost::add_storage_assets_energy_fixed_cost,
    storage_assets_energy_investment_cost::add_storage_assets_energy_investment_cost,
    units_on_operational_cost::add_units_on_operational_cost,
    vintage_flows_operational_cost::add_vintage_flows_operational_cost,
};
use tulipa_energy_model::variables::conditional_value_at_risk::add_conditional_value_at_risk_variables;
use tulipa_energy_model::variables::create::compute_variables_indices;
use tulipa_energy_model::variables::decommission::add_decommission_variables;
use tulipa_energy_model::variables::flows::add_flow_variables;
use tulipa_energy_model::variables::flows::add_vintage_flow_variables;
use tulipa_energy_model::variables::investments::add_investment_variables;
use tulipa_energy_model::variables::power_flow::add_power_flow_variables;
use tulipa_energy_model::variables::storage::add_storage_variables;
use tulipa_energy_model::variables::unit_commitment::{
    add_start_up_and_shut_down_variables, add_unit_commitment_variables,
};

fn tiny() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("Tiny");
    read_csv_folder(&connection, folder).unwrap();
    connection
}

#[test]
fn fills_missing_and_null_defaults_preserves_extra_columns_and_existing_values() {
    let connection = tiny();
    connection
        .execute_batch(
            "ALTER TABLE asset DROP COLUMN capacity;
         ALTER TABLE asset ADD COLUMN capacity DOUBLE;
         UPDATE asset SET capacity = CASE WHEN length(asset) > 4 THEN 5 ELSE NULL END;
         ALTER TABLE asset DROP COLUMN inter_period_storage_level_bounds;
         ALTER TABLE asset ADD COLUMN extra VARCHAR DEFAULT 'kept';
         UPDATE asset SET extra = NULL;",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let actual: (i64, i64, i64, i64) = connection
        .query_row(
            "SELECT count(*) FILTER (WHERE capacity = 0),
                    count(*) FILTER (WHERE capacity = 5),
                    count(*) FILTER (WHERE inter_period_storage_level_bounds = 'inter_period_only'),
                    count(*) FILTER (WHERE extra = 'kept') FROM asset",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(actual, (4, 2, 6, 6));
    let years: (Option<i32>, Option<i32>) = connection
        .query_row(
            "SELECT (SELECT discount_year FROM model_parameters),
                    (SELECT MIN(milestone_year) FROM rep_periods_data)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(years.0, years.1);
    assert!(years.0.is_some());
    populate_with_defaults(&connection).unwrap();
}

#[test]
fn reports_missing_required_column() {
    let connection = tiny();
    connection
        .execute_batch("ALTER TABLE asset_milestone DROP COLUMN milestone_year")
        .unwrap();
    let error = populate_with_defaults(&connection).unwrap_err();
    assert!(error.to_string().contains("milestone_year"));
}

#[test]
fn preserves_explicit_discount_year() {
    let connection = tiny();
    connection
        .execute_batch(
            "DROP TABLE model_parameters;
             CREATE TABLE model_parameters (discount_year INTEGER);
             INSERT INTO model_parameters VALUES (1999)",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let year: i32 = connection
        .query_row("SELECT discount_year FROM model_parameters", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(year, 1999);
}

#[test]
fn creates_missing_model_parameters_and_populates_null_defaults() {
    let connection = tiny();
    connection
        .execute_batch(
            "DROP TABLE model_parameters;
         ALTER TABLE asset_commission DROP COLUMN investment_min_limit;
         ALTER TABLE asset_milestone DROP COLUMN min_available_units;",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let values: (i64, i64, i32) = connection.query_row(
        "SELECT
            (SELECT count(*) FROM asset_commission WHERE investment_min_limit != 0 OR investment_min_limit IS NULL),
            (SELECT count(*) FROM asset_milestone WHERE min_available_units IS NOT NULL),
            (SELECT discount_year FROM model_parameters)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    let earliest: i32 = connection
        .query_row(
            "SELECT MIN(milestone_year) FROM rep_periods_data",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(values, (0, 0, earliest));
}

#[test]
fn rebuilds_views_and_corrects_column_types() {
    let connection = tiny();
    create_empty_unless_exists(&connection, "assets_rep_periods_partitions").unwrap();
    connection
        .execute_batch(
            "ALTER TABLE asset RENAME TO asset_source;
             CREATE VIEW asset AS SELECT * FROM asset_source;
             ALTER TABLE assets_rep_periods_partitions DROP COLUMN partition;
             ALTER TABLE assets_rep_periods_partitions ADD COLUMN partition INTEGER DEFAULT 1;",
        )
        .unwrap();
    populate_with_defaults(&connection).unwrap();
    let column_type: String = connection
        .query_row(
            "SELECT data_type FROM duckdb_columns()
             WHERE table_name = 'assets_rep_periods_partitions' AND column_name = 'partition'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let table_exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM duckdb_tables() WHERE table_name = 'asset')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(column_type, "VARCHAR");
    assert!(table_exists);
}

#[test]
fn failed_cast_does_not_leave_rebuild_table_behind() {
    let connection = tiny();
    connection
        .execute_batch(
            "ALTER TABLE asset DROP COLUMN capacity;
             ALTER TABLE asset ADD COLUMN capacity VARCHAR;
             UPDATE asset SET capacity = 'not a number';",
        )
        .unwrap();
    assert!(populate_with_defaults(&connection).is_err());
    let temporary_exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM duckdb_tables() WHERE table_name = 't_new_asset')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!temporary_exists);
    connection
        .execute_batch("UPDATE asset SET capacity = '5'")
        .unwrap();
    populate_with_defaults(&connection).unwrap();
}

#[test]
fn unrolls_tiny_partitions_like_upstream() {
    let connection = tiny();
    populate_with_defaults(&connection).unwrap();
    for table in [
        "assets_rep_periods_partitions",
        "flows_rep_periods_partitions",
        "assets_timeframe_partitions",
    ] {
        create_empty_unless_exists(&connection, table).unwrap();
    }

    connection.execute_batch(
        "UPDATE asset SET use_inter_period_constraints = true WHERE asset = 'ccgt';
         INSERT INTO assets_rep_periods_partitions (asset, milestone_year, rep_period, specification, partition)
            VALUES ('ccgt', 2030, 1, 'explicit', '2;3;19');
         INSERT INTO flows_rep_periods_partitions (from_asset, to_asset, milestone_year, rep_period, specification, partition)
            VALUES ('ccgt', 'demand', 2030, 1, 'math', '2x3+3x6');
         INSERT INTO assets_timeframe_partitions (asset, milestone_year, specification, partition)
            VALUES ('ccgt', 2030, 'uniform', '100');
         INSERT INTO rep_periods_mapping SELECT * REPLACE (2 AS scenario) FROM rep_periods_mapping WHERE scenario = 1;",
    ).unwrap();
    create_unrolled_partition_tables(&connection).unwrap();
    let blocks = |query: &str| {
        connection
            .prepare(query)
            .unwrap()
            .query_map([], |row| Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?)))
            .unwrap()
            .collect::<duckdb::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(
        blocks("SELECT time_block_start, time_block_end FROM asset_time_resolution_rep_period WHERE asset = 'ccgt' AND rep_period = 1 ORDER BY time_block_start"),
        vec![(1, 2), (3, 5), (6, 24)]
    );
    assert_eq!(
        blocks("SELECT time_block_start, time_block_end FROM flow_time_resolution_rep_period WHERE from_asset = 'ccgt' AND to_asset = 'demand' AND rep_period = 1 ORDER BY time_block_start"),
        vec![(1, 3), (4, 6), (7, 12), (13, 18), (19, 24)]
    );
    assert_eq!(
        blocks("SELECT period_block_start, period_block_end FROM asset_time_resolution_inter_period WHERE asset = 'ccgt' AND scenario = 1 ORDER BY period_block_start"),
        vec![(1, 100), (101, 200), (201, 300)]
    );
    assert_eq!(
        blocks("SELECT period_block_start, period_block_end FROM asset_time_resolution_inter_period WHERE asset = 'ccgt' AND scenario = 2 ORDER BY period_block_start"),
        vec![(1, 100), (101, 200), (201, 300)]
    );
    let counts: (i64, i64) = connection
        .query_row(
            "SELECT (SELECT count(*) FROM asset_time_resolution_rep_period),
                (SELECT count(*) FROM flow_time_resolution_rep_period)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (411, 341));
    let mismatched_coefficients: i64 = connection
        .query_row(
            "SELECT count(*) FROM flow_time_resolution_rep_period AS blocks
         LEFT JOIN flow_commission AS commission
           ON blocks.from_asset = commission.from_asset AND blocks.to_asset = commission.to_asset
          AND blocks.milestone_year = commission.commission_year
         WHERE blocks.capacity_coefficient IS DISTINCT FROM commission.capacity_coefficient
            OR blocks.conversion_coefficient IS DISTINCT FROM commission.conversion_coefficient
            OR blocks.storage_coefficient IS DISTINCT FROM commission.storage_coefficient",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(mismatched_coefficients, 0);
}

#[test]
fn merges_lowest_and_highest_resolution_time_blocks() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE merged_all_flows
            (asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO merged_all_flows VALUES
            ('example', 2030, 1, 1, 3), ('example', 2030, 1, 1, 2),
            ('example', 2030, 1, 3, 7), ('example', 2030, 1, 4, 6),
            ('example', 2030, 1, 7, 9), ('example', 2030, 1, 8, 8),
            ('example', 2030, 1, 9, 11), ('example', 2030, 1, 10, 12),
            ('example', 2030, 1, 12, 12), ('other', 2030, 1, 1, 12);
         CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, num_timesteps INTEGER);
         INSERT INTO rep_periods_data VALUES (2030, 1, 12);
         CREATE TABLE merged_flows_relationship AS SELECT * FROM merged_all_flows WHERE false;
         CREATE TABLE merged_flows_conversion_balance AS SELECT * FROM merged_all_flows WHERE false;
         CREATE TABLE merged_storage_balance AS SELECT * FROM merged_all_flows WHERE false;
         CREATE TABLE merged_in_flows AS SELECT * FROM merged_all_flows WHERE false;
         CREATE TABLE merged_out_flows AS SELECT * FROM merged_all_flows WHERE false;
         CREATE TABLE merged_assets_and_out_flows AS SELECT * FROM merged_all_flows WHERE false;
         CREATE TABLE merged_flows_and_connecting_assets AS SELECT * FROM merged_all_flows WHERE false;",
    ).unwrap();
    create_lowest_resolution_table(&connection).unwrap();
    create_highest_resolution_table(&connection).unwrap();
    let blocks = |table: &str| {
        connection.prepare(&format!("SELECT time_block_start, time_block_end FROM {table} WHERE asset = 'example' ORDER BY time_block_start")).unwrap()
            .query_map([], |row| Ok((row.get::<_, i32>(0)?, row.get::<_, i32>(1)?)))
            .unwrap().collect::<duckdb::Result<Vec<_>>>().unwrap()
    };
    assert_eq!(
        blocks("t_lowest_all_flows"),
        vec![(1, 3), (4, 7), (8, 9), (10, 12)]
    );
    assert_eq!(
        blocks("t_highest_all_flows"),
        vec![
            (1, 2),
            (3, 3),
            (4, 6),
            (7, 7),
            (8, 8),
            (9, 9),
            (10, 11),
            (12, 12)
        ]
    );
    let other: (i32, i32) = connection
        .query_row(
            "SELECT time_block_start, time_block_end FROM t_lowest_all_flows WHERE asset = 'other'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(other, (1, 12));
}

fn build_and_compare_tiny() -> SparseModel {
    let connection = tiny();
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
    for (table, expected) in [
        ("asset_time_resolution_inter_period", 0_i64),
        ("merged_all_flows", 432),
        ("t_lowest_all_flows", 432),
        ("t_highest_all_flows", 432),
        ("t_lowest_flows_conversion_balance", 0),
    ] {
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, expected, "{table}");
    }
    compute_variables_indices(&connection).unwrap();
    compute_constraints_indices(&connection).unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let flows = add_flow_variables(&connection, &mut model).unwrap();
    let investments = add_investment_variables(&connection, &mut model).unwrap();
    let vintage_flows = add_vintage_flow_variables(&connection, &mut model).unwrap();
    let decommissions = add_decommission_variables(&connection, &mut model).unwrap();
    let units_on = add_unit_commitment_variables(&connection, &mut model).unwrap();
    let transitions = add_start_up_and_shut_down_variables(&connection, &mut model).unwrap();
    add_power_flow_variables(&connection, &mut model).unwrap();
    add_storage_variables(&connection, &mut model).unwrap();
    add_conditional_value_at_risk_variables(&connection, &mut model).unwrap();
    let balances = add_consumer_constraints(&connection, &mut model, &flows).unwrap();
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
    let capacities = add_aggregated_capacity_constraints(
        &connection,
        &mut model,
        &flows,
        &availability.assets_aggregated,
        CapacityDirection::Outgoing,
    )
    .unwrap();
    assert_eq!(capacities.len(), 360);
    let parameters = get_model_parameters(&connection).unwrap();
    prepare_objective_tables(&connection, &parameters).unwrap();
    add_assets_investment_cost(&connection, &mut model, &investments.assets).unwrap();
    add_flows_investment_cost(&connection, &mut model, &investments.flows).unwrap();
    add_storage_assets_energy_investment_cost(&connection, &mut model, &investments.assets_energy)
        .unwrap();
    add_assets_fixed_cost_aggregated_vintage_method(
        &connection,
        &mut model,
        &availability.assets_aggregated,
    )
    .unwrap();
    add_assets_fixed_cost_compact_vintage_method(
        &connection,
        &mut model,
        &availability.assets_compact,
    )
    .unwrap();
    add_storage_assets_energy_fixed_cost(&connection, &mut model, &availability.energy_aggregated)
        .unwrap();
    add_flows_fixed_cost(
        &connection,
        &mut model,
        &availability.flow_export_aggregated,
        &availability.flow_import_aggregated,
    )
    .unwrap();
    let lambda = parameters.lambda.unwrap();
    let cost = flow_operational_costs(&connection, &flows).unwrap();
    add_flows_operational_cost(&mut model, &cost, lambda).unwrap();
    let cost = other_operational_costs(
        &connection,
        &vintage_flows,
        OtherOperationalCost::VintageFlow,
    )
    .unwrap();
    add_vintage_flows_operational_cost(&mut model, &cost, lambda).unwrap();
    let cost =
        other_operational_costs(&connection, &units_on, OtherOperationalCost::UnitsOn).unwrap();
    add_units_on_operational_cost(&mut model, &cost, lambda).unwrap();
    let cost = other_operational_costs(&connection, &transitions.0, OtherOperationalCost::StartUp)
        .unwrap();
    add_start_up_shut_down_operational_cost(&mut model, &cost, lambda).unwrap();
    let cost = other_operational_costs(&connection, &transitions.1, OtherOperationalCost::ShutDown)
        .unwrap();
    add_start_up_shut_down_operational_cost(&mut model, &cost, lambda).unwrap();
    assert_eq!(balances.len(), 72);
    assert_eq!(flows.len(), 360);
    assert_eq!(investments.flows.len(), 0);
    assert_eq!(investments.assets.len(), 4);
    assert_eq!(investments.assets_energy.len(), 0);
    let consumer_balances: i64 = connection
        .query_row("SELECT count(*) FROM cons_balance_consumer", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(consumer_balances, 72);
    let built = model.build().unwrap();
    assert_eq!(built.variables.len(), 364);
    let variable_map: std::collections::BTreeMap<_, _> = built
        .variables
        .iter()
        .map(|variable| (variable.name.as_str(), variable))
        .collect();
    let row_map: std::collections::BTreeMap<_, _> = built
        .constraints
        .iter()
        .map(|row| (row.name.as_str(), row))
        .collect();
    let mut coefficients = std::collections::BTreeMap::new();
    for (column, variable) in built.variables.iter().enumerate() {
        for offset in built.column_starts[column]..built.column_starts[column + 1] {
            coefficients.insert(
                (
                    built.constraints[built.row_indices[offset]].name.as_str(),
                    variable.name.as_str(),
                ),
                built.values[offset],
            );
        }
    }
    let mut expected_variables = 0;
    let mut expected_rows = 0;
    let mut expected_coefficients = 0;
    let number = |value: &str| match value {
        "Inf" => f64::INFINITY,
        "-Inf" => f64::NEG_INFINITY,
        _ => value.parse::<f64>().unwrap(),
    };
    let close = |actual: f64, expected: f64| {
        actual == expected || (actual - expected).abs() <= 1e-8 + 1e-10 * expected.abs()
    };
    for line in include_str!("../fixtures/tiny-reference.tsv").lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "C" => assert!(close(built.objective_constant, number(fields[1]))),
            "V" => {
                let variable = variable_map[fields[1]];
                assert!(
                    close(variable.lower, number(fields[2])),
                    "{} lower",
                    fields[1]
                );
                assert!(
                    close(variable.upper, number(fields[3])),
                    "{} upper",
                    fields[1]
                );
                assert_eq!(
                    variable.kind == VariableType::Integer,
                    fields[4] == "true",
                    "{} integrality",
                    fields[1]
                );
                assert!(
                    close(variable.objective, number(fields[5])),
                    "{} objective: {} vs {}",
                    fields[1],
                    variable.objective,
                    fields[5]
                );
                expected_variables += 1;
            }
            "R" => {
                let row = row_map[fields[1]];
                assert!(close(row.lower, number(fields[2])), "{} lower", fields[1]);
                assert!(close(row.upper, number(fields[3])), "{} upper", fields[1]);
                expected_rows += 1;
            }
            "A" => {
                let actual = coefficients[&(fields[1], fields[2])];
                assert!(
                    close(actual, number(fields[3])),
                    "{} / {}: {} vs {}",
                    fields[1],
                    fields[2],
                    actual,
                    fields[3]
                );
                expected_coefficients += 1;
            }
            tag => panic!("unexpected Tiny reference record {tag}"),
        }
    }
    assert_eq!(variable_map.len(), built.variables.len());
    assert_eq!(row_map.len(), built.constraints.len());
    assert_eq!(expected_variables, variable_map.len());
    assert_eq!(expected_rows, row_map.len());
    assert_eq!(expected_coefficients, coefficients.len());
    for (asset, expected_upper, expected_terms) in [
        (
            "ccgt",
            0.0,
            vec![
                ("flow[(ccgt,demand),2030,1,1:1]", 1.0),
                ("assets_investment[2030,ccgt]", -400.0),
            ],
        ),
        ("solar", 0.0, vec![("flow[(solar,demand),2030,1,1:1]", 1.0)]),
        ("ens", 1115.0, vec![("flow[(ens,demand),2030,1,1:1]", 1.0)]),
    ] {
        let name = format!("max_output_flows_limit_aggregated_vintage_method[{asset},2030,1,1:1]");
        let row = built
            .constraints
            .iter()
            .position(|row| row.name == name)
            .unwrap();
        assert!((built.constraints[row].upper - expected_upper).abs() < 1e-10);
        let terms: std::collections::BTreeMap<_, _> = built
            .variables
            .iter()
            .enumerate()
            .filter_map(|(column, variable)| {
                (built.column_starts[column]..built.column_starts[column + 1])
                    .find(|&offset| built.row_indices[offset] == row)
                    .map(|offset| (variable.name.as_str(), built.values[offset]))
            })
            .collect();
        assert_eq!(terms, expected_terms.into_iter().collect());
    }
    let first = built
        .constraints
        .iter()
        .position(|row| row.name == "consumer_balance[demand,2030,1,1:1]")
        .unwrap();
    assert!((built.constraints[first].lower - 949.999999755).abs() < 1e-8);
    assert_eq!(
        built.constraints[first].lower,
        built.constraints[first].upper
    );
    let terms = built
        .variables
        .iter()
        .enumerate()
        .filter_map(|(column, variable)| {
            (built.column_starts[column]..built.column_starts[column + 1])
                .find(|&offset| built.row_indices[offset] == first)
                .map(|offset| (variable.name.as_str(), built.values[offset]))
        })
        .collect::<Vec<_>>();
    assert_eq!(terms.len(), 5);
    for (name, value) in terms {
        assert!(name.starts_with("flow[(") && name.ends_with(",demand),2030,1,1:1]"));
        assert_eq!(value, 1.0);
    }
    let mut actual = investments
        .assets
        .iter()
        .map(|id| {
            let variable = &built.variables[id.0];
            (
                variable.name.as_str(),
                variable.lower,
                variable.upper,
                variable.kind,
            )
        })
        .collect::<Vec<_>>();
    actual.sort_by_key(|row| row.0);
    assert_eq!(
        actual,
        vec![
            (
                "assets_investment[2030,ccgt]",
                0.0,
                25.0,
                VariableType::Integer
            ),
            (
                "assets_investment[2030,ocgt]",
                0.0,
                f64::INFINITY,
                VariableType::Integer
            ),
            (
                "assets_investment[2030,solar]",
                0.0,
                f64::INFINITY,
                VariableType::Integer
            ),
            (
                "assets_investment[2030,wind]",
                0.0,
                f64::INFINITY,
                VariableType::Integer
            ),
        ]
    );
    built
}

#[test]
fn prepares_tiny_partition_and_resolution_tables() {
    build_and_compare_tiny();
}

#[test]
#[ignore = "requires TULIPA_HIGHS_EXECUTABLE and its runtime libraries on PATH"]
fn solves_tiny_with_highs() {
    let model = build_and_compare_tiny();
    let directory = tempfile::tempdir().unwrap();
    let model_path = directory.path().join("tiny.mps");
    let solution_path = directory.path().join("solution.txt");
    let options_path = directory.path().join("options.txt");
    let mut file = std::fs::File::create(&model_path).unwrap();
    tulipa_energy_model::mps::write_mps(&model, &mut file).unwrap();
    drop(file);
    std::fs::write(&options_path, "write_solution_to_file = true\n").unwrap();
    let executable =
        std::env::var_os("TULIPA_HIGHS_EXECUTABLE").expect("set TULIPA_HIGHS_EXECUTABLE");
    let result = std::process::Command::new(executable)
        .arg(&model_path)
        .arg("--options_file")
        .arg(options_path)
        .arg("--solution_file")
        .arg(&solution_path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "HiGHS failed: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let solution = std::fs::read_to_string(solution_path).unwrap();
    assert!(solution.contains("Optimal"), "{solution}");
    let objective: f64 = solution
        .lines()
        .find_map(|line| line.strip_prefix("Objective "))
        .expect("solution objective")
        .parse()
        .unwrap();
    assert!(
        (objective - 278067.19298455375).abs() < 0.01,
        "objective: {objective}"
    );
}

#[test]
fn computes_upstream_partition_formats() {
    assert_eq!(
        compute_durations("uniform", "4", Some(12)).unwrap(),
        vec![4, 4, 4]
    );
    assert_eq!(
        compute_durations("uniform", "4", Some(14)).unwrap(),
        vec![4, 4, 4]
    );
    assert_eq!(
        compute_durations("explicit", "4;3;4;7", None).unwrap(),
        vec![4, 3, 4, 7]
    );
    assert_eq!(
        compute_durations("math", "4x3+3x4", None).unwrap(),
        vec![3, 3, 3, 3, 4, 4, 4]
    );
    assert!(compute_durations("uniform", "4", None).is_err());
    assert!(compute_durations("uniform", "0", Some(12)).is_err());
    assert!(compute_durations("math", "2x3x4", None).is_err());
    assert!(compute_durations("bad", "", None).is_err());
}

#[test]
fn creates_merged_tables_using_upstream_sql() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE flow_time_resolution_rep_period
           (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO flow_time_resolution_rep_period VALUES ('source', 'sink', 2030, 1, 1, 2);
         CREATE TABLE asset_time_resolution_rep_period
           (asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO asset_time_resolution_rep_period VALUES ('source', 2030, 1, 1, 1);
         CREATE TABLE asset (asset VARCHAR, type VARCHAR);
         INSERT INTO asset VALUES ('source', 'producer'), ('sink', 'consumer');
         CREATE TABLE flow_commission (from_asset VARCHAR, to_asset VARCHAR, commission_year INTEGER, conversion_coefficient DOUBLE, storage_coefficient DOUBLE);
         CREATE TABLE flow_milestone (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, dc_opf BOOLEAN);
         CREATE TABLE flows_relationships (flow_1_from_asset VARCHAR, flow_1_to_asset VARCHAR, flow_2_from_asset VARCHAR, flow_2_to_asset VARCHAR, milestone_year INTEGER);",
    ).unwrap();
    create_merged_tables(&connection).unwrap();
    let incoming: String = connection
        .query_row("SELECT asset FROM merged_in_flows", [], |row| row.get(0))
        .unwrap();
    let outgoing: String = connection
        .query_row("SELECT asset FROM merged_out_flows", [], |row| row.get(0))
        .unwrap();
    assert_eq!(incoming, "sink");
    assert_eq!(outgoing, "source");
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM merged_assets_and_out_flows",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn creates_uniform_scenario_probabilities_without_overwriting_existing_data() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE stochastic_scenario (scenario INTEGER, probability DOUBLE, description VARCHAR);
             CREATE TABLE rep_periods_mapping (scenario INTEGER);
             INSERT INTO rep_periods_mapping VALUES (2), (1), (2);",
        )
        .unwrap();
    calculate_stochastic_scenario_probabilities(&connection).unwrap();
    let result: (i64, f64) = connection
        .query_row(
            "SELECT count(*), sum(probability) FROM stochastic_scenario",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(result, (2, 1.0));
    connection
        .execute("UPDATE stochastic_scenario SET probability = 0.25", [])
        .unwrap();
    calculate_stochastic_scenario_probabilities(&connection).unwrap();
    let sum: f64 = connection
        .query_row(
            "SELECT sum(probability) FROM stochastic_scenario",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sum, 0.5);
}
