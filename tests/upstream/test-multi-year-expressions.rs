use duckdb::Connection;
use tulipa_energy_model::expressions::multi_year::{
    create_multi_year_expressions, AffineExpression, MultiYearVariables,
};
use tulipa_energy_model::matrix::VariableId;

fn expression<'a>(
    connection: &Connection,
    rows: &'a [AffineExpression],
    table: &str,
    asset: &str,
    year: i32,
) -> &'a AffineExpression {
    let id: i64 = connection
        .query_row(
            &format!("SELECT id FROM {table} WHERE asset = ? AND milestone_year = ?"),
            [
                duckdb::types::Value::Text(asset.to_owned()),
                duckdb::types::Value::Int(year),
            ],
            |row| row.get(0),
        )
        .unwrap();
    &rows[usize::try_from(id - 1).unwrap()]
}

fn check(expr: &AffineExpression, constant: f64, expected: &[(VariableId, f64)]) {
    assert_eq!(expr.constant, constant);
    let mut actual = expr.terms.clone();
    actual.sort_by_key(|(id, _)| id.0);
    assert_eq!(actual, expected);
}

#[test]
fn multi_year_availability_accounts_for_lifetimes_and_decommissions() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/multi-year.sql"))
        .unwrap();
    let expressions = create_multi_year_expressions(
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
    let aggregated = "expr_available_asset_units_aggregated_vintage_method";
    let compact = "expr_available_asset_units_compact_vintage_method";
    let energy = "expr_available_energy_units_aggregated_vintage_method";
    check(
        expression(
            &connection,
            &expressions.assets_aggregated,
            aggregated,
            "a",
            2030,
        ),
        10.0,
        &[(VariableId(0), 1.0), (VariableId(4), -1.0)],
    );
    check(
        expression(
            &connection,
            &expressions.assets_aggregated,
            aggregated,
            "a",
            2040,
        ),
        8.0,
        &[
            (VariableId(1), 1.0),
            (VariableId(4), -1.0),
            (VariableId(5), -1.0),
        ],
    );
    check(
        expression(&connection, &expressions.assets_compact, compact, "c", 2030),
        4.0,
        &[(VariableId(2), 1.0), (VariableId(6), -1.0)],
    );
    check(
        expression(&connection, &expressions.assets_compact, compact, "c", 2040),
        3.0,
        &[(VariableId(6), -1.0)],
    );
    check(
        expression(
            &connection,
            &expressions.energy_aggregated,
            energy,
            "s",
            2030,
        ),
        7.0,
        &[(VariableId(7), 1.0), (VariableId(8), -1.0)],
    );
    let flow_id: i64 = connection.query_row("SELECT id FROM expr_available_flow_units_aggregated_vintage_method WHERE milestone_year = 2040", [], |row| row.get(0)).unwrap();
    let i = usize::try_from(flow_id - 1).unwrap();
    check(
        &expressions.flow_export_aggregated[i],
        4.0,
        &[(VariableId(10), 1.0), (VariableId(11), -1.0)],
    );
    check(
        &expressions.flow_import_aggregated[i],
        5.0,
        &[(VariableId(10), 1.0), (VariableId(11), -1.0)],
    );
}
