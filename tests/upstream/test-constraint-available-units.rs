use duckdb::Connection;
use tulipa_energy_model::constraints::available_units::add_available_asset_units_constraints;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn availability_bounds_include_initial_units_and_vintage_variables() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/multi-year.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let ids: Vec<_> = (0..12)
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
    let expressions = create_multi_year_expressions(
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
    add_available_asset_units_constraints(
        &connection,
        &mut model,
        &expressions.assets_aggregated,
        &expressions.assets_compact,
    )
    .unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.constraints[0].upper, 12.0);
    assert_eq!(model.constraints[1].lower, -2.0);
    let coefficient = |var: usize, row: usize| {
        (model.column_starts[var]..model.column_starts[var + 1])
            .find(|&index| model.row_indices[index] == row)
            .map(|index| model.values[index])
            .unwrap_or(0.0)
    };
    assert_eq!(
        [coefficient(1, 0), coefficient(4, 0), coefficient(5, 0)],
        [1.0, -1.0, -1.0]
    );
    assert_eq!([coefficient(2, 1), coefficient(6, 1)], [1.0, -1.0]);
}
