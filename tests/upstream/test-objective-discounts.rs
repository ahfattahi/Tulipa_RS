use duckdb::Connection;
use tulipa_energy_model::data_preparation::populate_with_defaults;
use tulipa_energy_model::io::read_csv_folder;
use tulipa_energy_model::model_preparation::ModelParameters;
use tulipa_energy_model::objectives::create::prepare_objective_tables;

#[test]
fn objective_preparation_matches_multiyear_julia_discounts() {
    let connection = Connection::open_in_memory().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("Tiny");
    read_csv_folder(&connection, path).unwrap();
    populate_with_defaults(&connection).unwrap();
    connection.execute_batch(
        "INSERT INTO asset_milestone SELECT * REPLACE (2035 AS milestone_year) FROM asset_milestone WHERE asset = 'ccgt';
         INSERT INTO asset_commission SELECT * REPLACE (2035 AS commission_year) FROM asset_commission WHERE asset = 'ccgt';
         CREATE TABLE var_vintage_flow (from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, commission_year INTEGER);"
    ).unwrap();
    let params = ModelParameters {
        social_rate: Some(0.05),
        discount_year: Some(2030),
        end_of_horizon: 2035,
        lambda: Some(0.0),
        alpha: Some(0.95),
    };
    prepare_objective_tables(&connection, &params).unwrap();
    let mut statement = connection.prepare(
        "SELECT milestone_year, weight_for_asset_investment_discount, weight_for_operation_discounts
         FROM t_objective_assets WHERE asset='ccgt' ORDER BY milestone_year"
    ).unwrap();
    let actual = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, f64>(2)?,
            ))
        })
        .unwrap()
        .collect::<duckdb::Result<Vec<_>>>()
        .unwrap();
    let expected = [
        (2030, 1.05, 4.54595050416236),
        (2035, 0.822702474791882, 0.783526166468459),
    ];
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.0, expected.0);
        assert!((actual.1 - expected.1).abs() < 1e-12);
        assert!((actual.2 - expected.2).abs() < 1e-12);
    }
    let cost: f64 = connection
        .query_row(
            "SELECT total_variable_cost FROM t_objective_flows WHERE from_asset='ccgt'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!((cost - 0.05).abs() < 1e-12);
}
