use duckdb::Connection;
use tulipa_energy_model::constraints::investment_group::add_investment_group_constraints;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn groups_handle_investment_and_available_unit_methods() {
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
    add_investment_group_constraints(
        &connection,
        &mut model,
        &ids[0..4],
        &expr.assets_aggregated,
        &expr.assets_compact,
    )
    .unwrap();
    let model = model.build().unwrap();
    assert_eq!(
        (model.constraints[0].lower, model.constraints[0].upper),
        (9.0, 9.0)
    );
    assert_eq!(model.constraints[1].upper, 12.0);
    let coefficient = |var: usize, row: usize| {
        (model.column_starts[var]..model.column_starts[var + 1])
            .find(|&index| model.row_indices[index] == row)
            .map(|index| model.values[index])
            .unwrap_or(0.0)
    };
    assert_eq!(
        (0..7).map(|i| coefficient(i, 0)).collect::<Vec<_>>(),
        [2.0, 0.0, -3.0, 0.0, 0.0, 0.0, 0.0]
    );
    assert_eq!(
        (0..7).map(|i| coefficient(i, 1)).collect::<Vec<_>>(),
        [0.5, 0.0, 2.0, 1.0, -0.5, 0.0, -2.0]
    );
}
