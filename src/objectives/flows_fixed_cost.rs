use crate::expressions::multi_year::AffineExpression;
use crate::matrix::ModelBuilder;
use crate::objectives::create::{add_expression_costs, ObjectiveError};
use duckdb::Connection;

pub fn add_flows_fixed_cost(
    connection: &Connection,
    model: &mut ModelBuilder,
    export: &[AffineExpression],
    import: &[AffineExpression],
) -> Result<(), ObjectiveError> {
    add_expression_costs(connection, model, &[export, import],
        "SELECT expr.id, obj.weight_for_operation_discounts * commission.fixed_cost / 2 * obj.capacity
         FROM expr_available_flow_units_aggregated_vintage_method expr
         LEFT JOIN flow_commission commission ON expr.from_asset = commission.from_asset AND expr.to_asset = commission.to_asset AND expr.commission_year = commission.commission_year
         LEFT JOIN t_objective_flows obj ON expr.from_asset = obj.from_asset AND expr.to_asset = obj.to_asset AND expr.milestone_year = obj.milestone_year
         ORDER BY expr.id")
}
