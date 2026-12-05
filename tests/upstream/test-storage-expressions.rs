use duckdb::Connection;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, MultiYearVariables,
};
use tulipa_energy_model::expressions::storage::add_storage_expressions;
use tulipa_energy_model::matrix::VariableId;

#[test]
fn storage_energy_capacity_matches_all_upstream_methods() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/multi-year.sql"))
        .unwrap();
    let availability = create_multi_year_expressions(
        &connection,
        &MultiYearVariables {
            assets_investment: &[VariableId(0), VariableId(1), VariableId(2), VariableId(3)],
            assets_decommission: &[VariableId(4), VariableId(5), VariableId(6)],
            assets_investment_energy: &[VariableId(7)],
            assets_decommission_energy: &[VariableId(8)],
            flows_investment: &[VariableId(9), VariableId(10)],
            flows_decommission: &[VariableId(11)],
        },
    )
    .unwrap();
    for (method, expected) in [
        (
            "optimize_storage_capacity",
            vec![(VariableId(7), 4.0), (VariableId(8), -4.0)],
        ),
        (
            "use_fixed_energy_to_power_ratio",
            vec![(VariableId(3), 6.0)],
        ),
        ("none", vec![]),
    ] {
        connection
            .execute(
                "UPDATE asset SET storage_method_energy = ? WHERE asset = 's'",
                [method],
            )
            .unwrap();
        let expr = add_storage_expressions(&connection, &availability).unwrap();
        assert_eq!(expr.len(), 1);
        assert_eq!(expr[0].constant, 28.0);
        assert_eq!(expr[0].terms, expected);
    }
}
