use duckdb::Connection;
use tulipa_energy_model::io::{create_empty_unless_exists, get_schema, read_csv_folder};
use tulipa_energy_model::utils::check_if_table_exists;

#[test]
fn creates_missing_table_with_upstream_schema_without_replacing_existing_data() {
    let connection = Connection::open_in_memory().unwrap();
    assert!(!check_if_table_exists(&connection, "asset").unwrap());
    create_empty_unless_exists(&connection, "asset").unwrap();
    assert!(check_if_table_exists(&connection, "asset").unwrap());

    let schema = get_schema("asset").unwrap();
    let mut stmt = connection.prepare("DESCRIBE asset").unwrap();
    let actual = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let expected = schema
        .iter()
        .map(|(name, ty)| (name.clone(), ty.as_str().unwrap().to_owned()))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);

    connection
        .execute("INSERT INTO asset (asset) VALUES ('generator')", [])
        .unwrap();
    create_empty_unless_exists(&connection, "asset").unwrap();
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM asset", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn reports_unknown_table_and_treats_name_as_a_value() {
    let connection = Connection::open_in_memory().unwrap();
    assert!(get_schema("missing").is_err());
    assert!(create_empty_unless_exists(&connection, "missing").is_err());
    assert!(!check_if_table_exists(&connection, "asset' OR true --").unwrap());
}

#[test]
fn reads_csv_files_with_tulipa_table_names_and_types() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("stochastic-scenario.csv"),
        "scenario,probability,description\n1,0.5,baseline\n2,0.5,other\n",
    )
    .unwrap();
    std::fs::write(directory.path().join("extra.csv"), "name,value\nx,3\n").unwrap();
    std::fs::write(directory.path().join("ignore.txt"), "not a CSV file").unwrap();
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(&connection, directory.path()).unwrap();
    let probability: f64 = connection
        .query_row(
            "SELECT sum(probability) FROM stochastic_scenario",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(probability, 1.0);
    assert!(check_if_table_exists(&connection, "extra").unwrap());
    assert!(!check_if_table_exists(&connection, "ignore").unwrap());
}

#[test]
fn csv_reader_reports_missing_folder() {
    let directory = tempfile::tempdir().unwrap();
    let connection = Connection::open_in_memory().unwrap();
    assert!(read_csv_folder(&connection, directory.path().join("missing")).is_err());
}

#[test]
fn loads_upstream_tiny_fixture() {
    let connection = Connection::open_in_memory().unwrap();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("Tiny");
    read_csv_folder(&connection, folder).unwrap();
    for (table, expected) in [
        ("asset", 6),
        ("flow", 5),
        ("profiles_rep_periods", 216),
        ("rep_periods_mapping", 366),
    ] {
        let actual: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(actual, expected, "{table}");
    }
}
