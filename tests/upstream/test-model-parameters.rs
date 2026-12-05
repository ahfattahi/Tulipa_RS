use duckdb::Connection;
use tulipa_energy_model::model_preparation::{get_model_parameters, ModelParameters};

#[test]
fn reads_model_parameters_and_last_milestone() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE model_parameters (
            discount_rate DOUBLE, discount_year INTEGER,
            risk_aversion_weight_lambda DOUBLE, risk_aversion_confidence_level_alpha DOUBLE
        );
        INSERT INTO model_parameters VALUES (0.03, 2020, 0.1, 0.9);
        CREATE TABLE rep_periods_data (milestone_year INTEGER);
        INSERT INTO rep_periods_data VALUES (2030), (2050), (2040);",
        )
        .unwrap();
    assert_eq!(
        get_model_parameters(&connection).unwrap(),
        ModelParameters {
            social_rate: Some(0.03),
            discount_year: Some(2020),
            end_of_horizon: 2050,
            lambda: Some(0.1),
            alpha: Some(0.9),
        }
    );
    connection
        .execute(
            "INSERT INTO model_parameters SELECT * FROM model_parameters",
            [],
        )
        .unwrap();
    assert!(get_model_parameters(&connection).is_err());
    connection
        .execute("DELETE FROM model_parameters", [])
        .unwrap();
    assert!(get_model_parameters(&connection).is_err());
}
