use duckdb::Connection;
use tulipa_energy_model::constraints::transport::{
    add_capacity_limits_transport_flows, add_minimum_transport_flow_constraints,
};
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn transport_limits_use_profiled_export_and_import_availability() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/multi-year.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids: Vec<_> = (0..13)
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
    let expr = create_multi_year_expressions(
        &connection,
        &MultiYearVariables {
            assets_investment: &ids[0..4],
            assets_decommission: &ids[4..7],
            assets_investment_energy: &ids[7..8],
            assets_decommission_energy: &ids[8..9],
            flows_investment: &ids[9..11],
            flows_decommission: &ids[11..12],
        },
    )
    .unwrap();
    add_capacity_limits_transport_flows(
        &connection,
        &mut model,
        &ids[12..13],
        &expr.flow_export_aggregated,
        &expr.flow_import_aggregated,
    )
    .unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.constraints[0].upper, 20.0);
    assert_eq!(model.constraints[1].lower, -30.0);
    let coefficient = |var: usize, row: usize| {
        (model.column_starts[var]..model.column_starts[var + 1])
            .find(|&index| model.row_indices[index] == row)
            .map(|index| model.values[index])
            .unwrap_or(0.0)
    };
    assert_eq!(
        [coefficient(12, 0), coefficient(9, 0), coefficient(11, 0)],
        [1.0, -10.0, 10.0]
    );
    assert_eq!(
        [coefficient(12, 1), coefficient(9, 1), coefficient(11, 1)],
        [1.0, 10.0, -10.0]
    );
}

#[test]
fn minimum_transport_flows_match_julia_across_directions_and_vintages() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/transport-minimum.sql"))
        .unwrap();
    let mut builder = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..5)
        .map(|i| {
            builder
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: f64::NEG_INFINITY,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    add_minimum_transport_flow_constraints(&connection, &mut builder, &vars[..3], &vars[3..])
        .unwrap();
    let model = builder.build().unwrap();
    assert_eq!(model.constraints.len(), 3);
    for row in &model.constraints {
        assert_eq!((row.lower, row.upper), (0.0, f64::INFINITY));
    }
    let mut coefficients = [[0.0; 5]; 3];
    for column in 0..5 {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            coefficients[model.row_indices[offset]][column] = model.values[offset];
        }
    }
    assert_eq!(
        coefficients,
        [
            [1., 0.5, 0., 0., 0.],
            [0., 0., 0., 1., 0.],
            [1., 0., 2., 0., 0.]
        ]
    );
}
