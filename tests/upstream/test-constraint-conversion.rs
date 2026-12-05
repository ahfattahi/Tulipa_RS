use duckdb::Connection;
use tulipa_energy_model::constraints::conversion::{
    add_conversion_constraint, add_conversion_constraints, AffineTerms, ConversionIndex,
};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn conversion_balance_matches_efficiency_times_incoming_equals_outgoing() {
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let variable = |name: &str| Variable {
        name: name.into(),
        lower: 0.0,
        upper: f64::INFINITY,
        objective: 0.0,
        kind: VariableType::Continuous,
    };
    let input = model.add_variable(variable("input")).unwrap();
    let output = model.add_variable(variable("output")).unwrap();
    add_conversion_constraint(
        &mut model,
        &ConversionIndex {
            asset: "electrolyzer",
            milestone_year: 2030,
            rep_period: 1,
            time_block_start: 2,
            time_block_end: 3,
            conversion_efficiency: 0.8,
        },
        &AffineTerms {
            constant: 2.0,
            terms: &[(input, 2.0)],
        },
        &AffineTerms {
            constant: 0.6,
            terms: &[(output, 1.0)],
        },
    )
    .unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.values, [1.6, -1.0]);
    assert_eq!(model.constraints[0].lower, -1.0);
    assert_eq!(model.constraints[0].upper, -1.0);
    assert_eq!(
        model.constraints[0].name,
        "conversion_balance[electrolyzer,2030,1,2:3]"
    );
}

#[test]
fn conversion_uses_overlap_duration_resolution_and_flow_coefficients() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(
        "CREATE TABLE cons_balance_conversion (id INTEGER, asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER);
         INSERT INTO cons_balance_conversion VALUES (1, 'converter', 2030, 1, 1, 3), (2, 'converter', 2030, 1, 4, 6);
         CREATE TABLE asset_commission (asset VARCHAR, commission_year INTEGER, conversion_efficiency DOUBLE);
         INSERT INTO asset_commission VALUES ('converter', 2030, 0.8);
         CREATE TABLE asset (asset VARCHAR, type VARCHAR);
         INSERT INTO asset VALUES ('converter', 'conversion');
         CREATE TABLE rep_periods_data (milestone_year INTEGER, rep_period INTEGER, resolution DOUBLE);
         INSERT INTO rep_periods_data VALUES (2030, 1, 0.5);
         CREATE TABLE var_flow (id INTEGER, from_asset VARCHAR, to_asset VARCHAR, milestone_year INTEGER, rep_period INTEGER, time_block_start INTEGER, time_block_end INTEGER, conversion_coefficient DOUBLE, storage_coefficient DOUBLE);
         INSERT INTO var_flow VALUES
          (1, 'in1', 'converter', 2030, 1, 1, 2, 0.5, 1),
          (2, 'in2', 'converter', 2030, 1, 3, 6, 2.0, 1),
          (3, 'converter', 'out1', 2030, 1, 1, 4, 0.25, 1),
          (4, 'converter', 'out2', 2030, 1, 5, 6, 1.5, 1);"
    ).unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let mut flows = Vec::new();
    for i in 1..=4 {
        flows.push(
            builder
                .add_variable(Variable {
                    name: format!("flow_{i}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap(),
        );
    }
    add_conversion_constraints(&connection, &mut builder, &flows).unwrap();
    let model = builder.build().unwrap();
    assert_eq!(model.column_starts, [0, 1, 3, 5, 6]);
    assert_eq!(model.row_indices, [0, 0, 1, 0, 1, 1]);
    for (actual, expected) in model
        .values
        .iter()
        .zip([0.4, 0.8, 2.4, -0.375, -0.125, -1.5])
    {
        assert!((actual - expected).abs() < 1e-12);
    }
    assert_eq!(
        model.constraints[0].name,
        "conversion_balance[converter,2030,1,1:3]"
    );
    assert!(model
        .constraints
        .iter()
        .all(|row| row.lower == 0.0 && row.upper == 0.0));
}
