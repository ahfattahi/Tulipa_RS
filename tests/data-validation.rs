use duckdb::Connection;
use tulipa_energy_model::create_model::compile_model;
use tulipa_energy_model::data_validation::{validate_data, DataValidationError};
use tulipa_energy_model::io::read_csv_folder;

fn normalized() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder(
        &connection,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("Tiny"),
    )
    .unwrap();
    compile_model(&connection).unwrap();
    connection
}

#[test]
fn missing_schema_fails_fast_without_running_dependent_queries() {
    let connection = normalized();
    connection.execute_batch("DROP TABLE asset").unwrap();
    let error = validate_data(&connection).unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<DataValidationError>()
            .unwrap()
            .error_messages,
        ["Table 'asset' expected but not found"]
    );
}

#[test]
fn aggregates_duplicate_schema_domain_and_parameter_errors() {
    let connection = normalized();
    connection
        .execute_batch(
            "INSERT INTO asset SELECT * FROM asset WHERE asset='wind';
         UPDATE asset SET type='badtype', capacity=-1 WHERE asset='ccgt';
         UPDATE flow_milestone SET investable=true;
         UPDATE stochastic_scenario SET probability=0.5;
         UPDATE model_parameters SET discount_year=9999",
        )
        .unwrap();
    let error = validate_data(&connection).unwrap_err();
    let messages = &error
        .downcast_ref::<DataValidationError>()
        .unwrap()
        .error_messages;
    for expected in [
        "duplicate entries",
        "badtype",
        "out-of-range",
        "not a transport flow",
        "Sum of probabilities",
        "earliest milestone year",
    ] {
        assert!(
            messages.iter().any(|message| message.contains(expected)),
            "{expected}: {messages:?}"
        );
    }
}

#[test]
fn checks_integer_limits_and_rejects_invalid_data_before_indices() {
    let connection = normalized();
    connection.execute_batch(
        "UPDATE asset SET investment_integer=true, capacity=10 WHERE asset='wind';
         UPDATE asset_commission SET investment_min_limit=11, investment_max_limit=19 WHERE asset='wind'",
    ).unwrap();
    let error = compile_model(&connection).unwrap_err();
    assert!(
        error.to_string().contains("No integer investment units"),
        "{error}"
    );
}

#[test]
fn bids_and_empty_model_parameters_are_checked() {
    let connection = normalized();
    connection.execute_batch("UPDATE asset SET unit_commitment='basic' WHERE asset='demand'; DELETE FROM model_parameters").unwrap();
    let error = validate_data(&connection).unwrap_err();
    let messages = &error
        .downcast_ref::<DataValidationError>()
        .unwrap()
        .error_messages;
    assert!(messages.iter().any(|m| m.contains("is a bid")));
    assert!(messages
        .iter()
        .any(|m| m == "Table 'model_parameters' must have exactly one row"));
}

#[test]
fn validation_diagnostics_match_pinned_julia() {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/validation-cases.json")).unwrap();
    let reference: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("validation-reference.json"),
        )
        .unwrap(),
    )
    .unwrap();
    for case in cases.as_array().unwrap() {
        let connection = Connection::open_in_memory().unwrap();
        tulipa_energy_model::io::read_csv_folder_inferred(
            &connection,
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(case["fixture"].as_str().unwrap()),
        )
        .unwrap();
        compile_model(&connection).unwrap();
        connection
            .execute_batch(case["sql"].as_str().unwrap())
            .unwrap();
        let error = validate_data(&connection).unwrap_err();
        let mut messages = error
            .downcast_ref::<DataValidationError>()
            .unwrap()
            .error_messages
            .clone();
        messages.sort();
        assert_eq!(
            serde_json::json!(messages),
            reference[case["id"].as_str().unwrap()],
            "{}",
            case["id"]
        );
    }
}
