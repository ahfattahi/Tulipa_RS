use duckdb::Connection;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};
use tulipa_energy_model::objectives::{
    assets_fixed_cost_aggregated_vintage_method::add_assets_fixed_cost_aggregated_vintage_method,
    assets_fixed_cost_compact_vintage_method::add_assets_fixed_cost_compact_vintage_method,
    flows_fixed_cost::add_flows_fixed_cost,
    storage_assets_energy_fixed_cost::add_storage_assets_energy_fixed_cost,
};

#[test]
fn fixed_costs_include_available_units_and_initial_capacity_constants() {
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
    add_assets_fixed_cost_aggregated_vintage_method(
        &connection,
        &mut model,
        &expressions.assets_aggregated,
    )
    .unwrap();
    add_assets_fixed_cost_compact_vintage_method(
        &connection,
        &mut model,
        &expressions.assets_compact,
    )
    .unwrap();
    add_storage_assets_energy_fixed_cost(&connection, &mut model, &expressions.energy_aggregated)
        .unwrap();
    add_flows_fixed_cost(
        &connection,
        &mut model,
        &expressions.flow_export_aggregated,
        &expressions.flow_import_aggregated,
    )
    .unwrap();
    let model = model.build().unwrap();
    assert!((model.objective_constant - 346.0).abs() < 1e-12);
    for (variable, expected) in model.variables.iter().zip([
        10.0, 7.5, 4.0, 7.5, -17.5, -7.5, -6.0, 12.0, -12.0, 8.0, 5.0, -13.0,
    ]) {
        assert!((variable.objective - expected).abs() < 1e-12);
    }
}
