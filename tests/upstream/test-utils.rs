use std::collections::HashMap;

use duckdb::Connection;
use tulipa_energy_model::utils::create_group_table_if_not_exist;

#[test]
fn groups_in_order_and_leaves_existing_table_unchanged() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE data (id INTEGER, asset VARCHAR, year INTEGER);
             INSERT INTO data VALUES (2, 'a', 2000), (1, 'a', 1900), (3, 'b', 1900);",
        )
        .unwrap();
    let names = HashMap::from([("asset".to_owned(), "name".to_owned())]);
    create_group_table_if_not_exist(
        &connection,
        "data",
        "grouped",
        &["asset"],
        &["id", "year"],
        &names,
        "id",
    )
    .unwrap();
    let result: String = connection
        .query_row(
            "SELECT CAST(id AS VARCHAR) || ':' || CAST(year AS VARCHAR) FROM grouped WHERE name = 'a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(result, "[1, 2]:[1900, 2000]");
    create_group_table_if_not_exist(
        &connection,
        "missing_source",
        "grouped",
        &[],
        &[],
        &HashMap::new(),
        "id",
    )
    .unwrap();
}

#[test]
fn group_requires_group_and_aggregate_columns() {
    let connection = Connection::open_in_memory().unwrap();
    let names = HashMap::new();
    assert!(
        create_group_table_if_not_exist(&connection, "data", "g", &[], &["id"], &names, "id")
            .is_err()
    );
    assert!(create_group_table_if_not_exist(
        &connection,
        "data",
        "g",
        &["asset"],
        &[],
        &names,
        "id"
    )
    .is_err());
}
