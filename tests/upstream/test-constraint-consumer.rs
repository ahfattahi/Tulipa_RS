use duckdb::Connection;
use tulipa_energy_model::constraints::consumer::add_consumer_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

fn fixture() -> (
    Connection,
    ModelBuilder,
    Vec<tulipa_energy_model::matrix::VariableId>,
) {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE cons_balance_consumer (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO cons_balance_consumer VALUES
          (1, 'a', 2030, 1, 1, 2), (2, 'b', 2030, 1, 1, 2),
          (3, 'c', 2030, 1, 1, 2), (4, 'loop', 2030, 1, 1, 2);
         CREATE TABLE asset (asset VARCHAR, type VARCHAR, consumer_balance_sense VARCHAR);
         INSERT INTO asset VALUES ('a', 'consumer', '=='), ('b', 'consumer', '>='), ('c', 'consumer', '<='), ('loop', 'consumer', '==');
         CREATE TABLE asset_milestone (asset VARCHAR, milestone_year INTEGER, peak_demand DOUBLE);
         INSERT INTO asset_milestone VALUES ('a', 2030, 20), ('b', 2030, 5), ('c', 2030, 6), ('loop', 2030, 4);
         CREATE TABLE assets_profiles (asset VARCHAR, commission_year INTEGER, profile_type VARCHAR, profile_name VARCHAR);
         INSERT INTO assets_profiles VALUES ('a', 2030, 'demand', 'pa'), ('loop', 2030, 'demand', 'pa');
         CREATE TABLE profiles_rep_periods (profile_name VARCHAR, milestone_year INTEGER, rep_period INTEGER, timestep INTEGER, value DOUBLE);
         INSERT INTO profiles_rep_periods VALUES ('pa', 2030, 1, 1, 0.5), ('pa', 2030, 1, 2, 1.5);
         CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, resolution DOUBLE);
         INSERT INTO rep_periods_data VALUES (2030, 1, 1);
         CREATE TABLE var_flow (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, conversion_coefficient DOUBLE DEFAULT 1, storage_coefficient DOUBLE DEFAULT 1);
         INSERT INTO var_flow (id, from_asset, to_asset, milestone_year, rep_period, time_block_start, time_block_end) VALUES
          (1, 'source', 'a', 2030, 1, 1, 1), (2, 'c', 'sink', 2030, 1, 2, 2),
          (3, 'loop', 'loop', 2030, 1, 1, 2);"
    ).unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let flows = (1..=3)
        .map(|id| {
            model
                .add_variable(Variable {
                    name: format!("flow_{id}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    (connection, model, flows)
}

#[test]
fn consumer_balances_use_profiles_senses_and_loop_demand() {
    let (connection, mut builder, flows) = fixture();
    add_consumer_constraints(&connection, &mut builder, &flows).unwrap();
    let model = builder.build().unwrap();
    let bounds = model
        .constraints
        .iter()
        .map(|row| (row.lower, row.upper))
        .collect::<Vec<_>>();
    assert_eq!(
        bounds,
        [
            (20.0, 20.0),
            (5.0, f64::INFINITY),
            (f64::NEG_INFINITY, 6.0),
            (0.0, 0.0)
        ]
    );
    assert_eq!(model.column_starts, [0, 1, 2, 3]);
    assert_eq!(model.row_indices, [0, 2, 3]);
    assert_eq!(model.values, [1.0, -1.0, -4.0]);
    assert_eq!(model.constraints[0].name, "consumer_balance[a,2030,1,1:2]");
}

#[test]
fn reports_invalid_profile_block() {
    let (connection, mut builder, flows) = fixture();
    connection
        .execute_batch("DELETE FROM profiles_rep_periods WHERE timestep = 2")
        .unwrap();
    let error = add_consumer_constraints(&connection, &mut builder, &flows).unwrap_err();
    assert!(error.to_string().contains("profile 'pa'"));
    assert!(builder.build().unwrap().constraints.is_empty());
}
