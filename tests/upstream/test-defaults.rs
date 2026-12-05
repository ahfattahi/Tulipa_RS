//! 1:1 port of upstream `test/test-defaults.jl`.

use std::error::Error;

use duckdb::types::Value;
use duckdb::Connection;
use tulipa_energy_model::constraints::create::compute_constraints_indices;
use tulipa_energy_model::data_preparation::{
    create_internal_tables, populate_with_defaults, DefaultsError,
};
use tulipa_energy_model::data_validation::DataValidationError;
use tulipa_energy_model::input_schemas::schema;
use tulipa_energy_model::io::read_csv_folder;
use tulipa_energy_model::variables::create::compute_variables_indices;

// --- Private ports of the test/utils.jl helpers used by this file ----------

fn read_fixture(folder: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(
        &connection,
        format!("{}/tests/fixtures/{folder}", env!("CARGO_MANIFEST_DIR")),
    )
    .unwrap();
    connection
}

fn tiny_fixture() -> Connection {
    read_fixture("Tiny")
}

fn storage_fixture() -> Connection {
    read_fixture("Storage")
}

/// `TestData.simplest_data` loaded as `_create_connection_from_dict` does.
/// Column types follow the DataFrame element types (`String` -> VARCHAR,
/// `Int` -> BIGINT, `Int32` -> INTEGER).
fn simplest_data_connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "
            -- Basic asset data
            CREATE TABLE asset (asset VARCHAR, type VARCHAR);
            INSERT INTO asset VALUES ('some_producer', 'producer'), ('some_consumer', 'consumer');
            CREATE TABLE asset_both (asset VARCHAR, commission_year BIGINT, milestone_year BIGINT);
            INSERT INTO asset_both VALUES ('some_producer', 2030, 2030), ('some_consumer', 2030, 2030);
            CREATE TABLE asset_commission (asset VARCHAR, commission_year BIGINT);
            INSERT INTO asset_commission VALUES ('some_producer', 2030), ('some_consumer', 2030);
            CREATE TABLE asset_milestone (asset VARCHAR, milestone_year BIGINT);
            INSERT INTO asset_milestone VALUES ('some_producer', 2030), ('some_consumer', 2030);

            -- Basic flow data
            CREATE TABLE flow (from_asset VARCHAR, to_asset VARCHAR);
            INSERT INTO flow VALUES ('some_producer', 'some_consumer');
            CREATE TABLE flow_both (
                from_asset VARCHAR, to_asset VARCHAR, commission_year BIGINT, milestone_year BIGINT
            );
            CREATE TABLE flow_commission (from_asset VARCHAR, to_asset VARCHAR, commission_year BIGINT);
            INSERT INTO flow_commission VALUES ('some_producer', 'some_consumer', 2030);
            CREATE TABLE flow_milestone (from_asset VARCHAR, to_asset VARCHAR, milestone_year BIGINT);
            INSERT INTO flow_milestone VALUES ('some_producer', 'some_consumer', 2030);

            -- Basic time information
            CREATE TABLE rep_periods_data (milestone_year BIGINT, rep_period BIGINT);
            INSERT INTO rep_periods_data VALUES (2030, 1), (2030, 2);
            CREATE TABLE timeframe_data AS
                SELECT 2030::BIGINT AS milestone_year, period::BIGINT AS period
                FROM range(1, 366) AS t(period);
            CREATE TABLE rep_periods_mapping AS
                SELECT 2030::BIGINT AS milestone_year, 1::INTEGER AS scenario,
                       period::BIGINT AS period, ((period - 1) % 2 + 1)::BIGINT AS rep_period
                FROM range(1, 366) AS t(period);
            ",
        )
        .unwrap();
    connection
}

/// `TulipaEnergyModel.EnergyProblem(connection)`: `create_internal_tables!`
/// followed by the variable and constraint index tables.
fn energy_problem(connection: &Connection) -> Result<(), Box<dyn Error>> {
    create_internal_tables(connection, false)?;
    compute_variables_indices(connection)?;
    compute_constraints_indices(connection)?;
    Ok(())
}

fn assert_data_validation_exception(result: Result<(), Box<dyn Error>>) {
    match result {
        Err(error) => assert!(
            error.downcast_ref::<DataValidationError>().is_some(),
            "expected DataValidationError, got {error}"
        ),
        Ok(()) => panic!("expected DataValidationError"),
    }
}

fn get_single_element_from_query_and_ensure_its_only_one(
    connection: &Connection,
    query: &str,
) -> Value {
    let mut statement = connection.prepare(query).unwrap();
    let rows: Vec<Value> = statement
        .query_map([], |row| row.get::<_, Value>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(statement.column_count(), 1, "expected one column");
    assert_eq!(rows.len(), 1, "expected one row");
    rows[0].clone()
}

fn asset_capacities(connection: &Connection) -> Vec<(String, Option<f64>)> {
    let mut statement = connection
        .prepare("SELECT asset.asset, asset.capacity FROM asset")
        .unwrap();
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows
}

fn unique_capacity(connection: &Connection) -> Vec<Option<f64>> {
    let mut unique: Vec<Option<f64>> = Vec::new();
    let mut statement = connection.prepare("SELECT capacity FROM asset").unwrap();
    for capacity in statement
        .query_map([], |row| row.get::<_, Option<f64>>(0))
        .unwrap()
    {
        let capacity = capacity.unwrap();
        if !unique.contains(&capacity) {
            unique.push(capacity);
        }
    }
    unique
}

// --- Test items -------------------------------------------------------------

#[test]
fn test_populate_with_defaults_from_basic_data() {
    // Most basic version of data
    let connection = simplest_data_connection();

    // Test that it fails
    assert_data_validation_exception(energy_problem(&connection));

    // Fix missing columns
    populate_with_defaults(&connection).unwrap();

    // Test that it doesn't fail
    energy_problem(&connection).unwrap();
}

#[test]
fn test_inter_period_storage_level_bounds_default() {
    let connection = tiny_fixture();
    connection
        .execute_batch("ALTER TABLE asset DROP COLUMN inter_period_storage_level_bounds")
        .unwrap();

    populate_with_defaults(&connection).unwrap();

    let mut statement = connection
        .prepare("SELECT DISTINCT inter_period_storage_level_bounds FROM asset")
        .unwrap();
    let values: Vec<String> = statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(values, ["inter_period_only"]);
}

#[test]
fn test_tiny_fixture_has_all_defaults_and_populate_doesnt_break_it() {
    let connection = tiny_fixture();

    let asset_capacity: std::collections::HashMap<_, _> =
        asset_capacities(&connection).into_iter().collect();

    // Test that it doesn't fail
    energy_problem(&connection).unwrap();

    // This should not change anything
    populate_with_defaults(&connection).unwrap();

    for (asset, capacity) in asset_capacities(&connection) {
        assert_eq!(capacity, asset_capacity[&asset]);
    }
}

#[test]
fn test_populate_with_defaults_preserves_extra_columns() {
    let connection = tiny_fixture();

    connection
        .execute_batch("ALTER TABLE asset ADD COLUMN extra INTEGER")
        .unwrap();

    populate_with_defaults(&connection).unwrap();

    // Make sure that there is one (and only one) column `extra` in `asset`
    assert_eq!(
        get_single_element_from_query_and_ensure_its_only_one(
            &connection,
            "SELECT COUNT(*) FROM duckdb_columns() WHERE table_name = 'asset' AND column_name = 'extra'",
        ),
        Value::BigInt(1)
    );
}

#[test]
fn test_populate_with_defaults_adds_investment_and_available_units_limits() {
    let connection = tiny_fixture();
    connection
        .execute_batch(
            "
            ALTER TABLE asset_commission DROP COLUMN investment_min_limit;
            ALTER TABLE asset_commission DROP COLUMN investment_min_limit_storage_energy;
            ALTER TABLE asset_milestone DROP COLUMN min_available_units;
            ALTER TABLE asset_milestone DROP COLUMN max_available_units;
            ",
        )
        .unwrap();

    populate_with_defaults(&connection).unwrap();

    let column = |query: &str| -> Vec<Option<f64>> {
        let mut statement = connection.prepare(query).unwrap();
        let values = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        values
    };
    assert!(column("SELECT investment_min_limit FROM asset_commission")
        .iter()
        .all(|&value| value == Some(0.0)));
    assert!(
        column("SELECT investment_min_limit_storage_energy FROM asset_commission")
            .iter()
            .all(|&value| value == Some(0.0))
    );
    let mut statement = connection
        .prepare("SELECT min_available_units, max_available_units FROM asset_milestone")
        .unwrap();
    assert!(statement
        .query_map([], |row| {
            Ok((row.get::<_, Option<f64>>(0)?, row.get::<_, Option<f64>>(1)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .all(|(min, max)| min.is_none() && max.is_none()));
}

#[test]
fn test_populate_with_defaults_fixes_missing_columns() {
    let connection = tiny_fixture();

    // Remove a column from asset
    connection
        .execute_batch(
            "ALTER TABLE asset
            DROP COLUMN capacity
            ",
        )
        .unwrap();

    // Test that it fails
    assert_data_validation_exception(energy_problem(&connection));

    // Fix missing columns
    populate_with_defaults(&connection).unwrap();

    let default = schema().unwrap()["asset"]["capacity"]["default"]
        .as_f64()
        .unwrap();
    for (_, capacity) in asset_capacities(&connection) {
        assert_eq!(capacity, Some(default));
    }

    // Test that it doesn't fail
    energy_problem(&connection).unwrap();
}

#[test]
fn test_populate_with_defaults_fixes_column_type() {
    let connection = storage_fixture();

    // Drop partition with correct type
    connection
        .execute_batch(
            "ALTER TABLE assets_rep_periods_partitions
            DROP COLUMN partition
            ",
        )
        .unwrap();

    // Add partition column with integer type
    connection
        .execute_batch(
            "ALTER TABLE assets_rep_periods_partitions
            ADD COLUMN partition INTEGER DEFAULT 1
            ",
        )
        .unwrap();

    // Fix columns
    populate_with_defaults(&connection).unwrap();

    let type_of_partition_column = get_single_element_from_query_and_ensure_its_only_one(
        &connection,
        "SELECT data_type
        FROM duckdb_columns()
        WHERE table_name = 'assets_rep_periods_partitions'
            AND column_name = 'partition'
        ",
    );
    assert_eq!(type_of_partition_column, Value::Text("VARCHAR".into()));
}

#[test]
fn test_populate_with_defaults_fills_null_values_with_defaults() {
    let connection = tiny_fixture();

    // Drop column capacity
    connection
        .execute_batch(
            "ALTER TABLE asset
            DROP COLUMN capacity
            ",
        )
        .unwrap();

    // Add capacity back with some missing values (don't inform a default)
    connection
        .execute_batch(
            "ALTER TABLE asset
            ADD COLUMN capacity DOUBLE
            ",
        )
        .unwrap();
    // Fill some values of capacity with non-default values
    connection
        .execute_batch("UPDATE asset SET capacity = if(len(asset) > 4, 5.0, NULL)")
        .unwrap();

    let unique = unique_capacity(&connection);
    assert!(unique.contains(&None)); // One element is missing
    assert!(unique.contains(&Some(5.0))); // One element is a 5.0
    assert_eq!(unique.len(), 2); // Two elements in total

    populate_with_defaults(&connection).unwrap();

    let unique = unique_capacity(&connection);
    assert!(unique.contains(&Some(0.0))); // One element is 0.0
    assert!(unique.contains(&Some(5.0))); // One element is a 5.0
    assert_eq!(unique.len(), 2); // Two elements in total
}

#[test]
fn test_populate_with_defaults_fails_on_missing_required_columns() {
    let connection = tiny_fixture();

    // Remove a primary key from asset
    connection
        .execute_batch(
            "ALTER TABLE asset_milestone
            DROP COLUMN milestone_year
            ",
        )
        .unwrap();

    // Test that it fails
    assert_data_validation_exception(energy_problem(&connection));

    // Fail to fix missing columns (upstream throws DataValidationException;
    // the Rust port reports the same condition as `MissingRequiredColumn`)
    assert!(matches!(
        populate_with_defaults(&connection),
        Err(DefaultsError::MissingRequiredColumn { .. })
    ));
}
