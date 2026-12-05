use duckdb::Connection;

use crate::constraints::unit_commitment_minimum_up_time::{
    index, read_commitment_windows, UpTimeError,
};
use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, VariableId};

pub fn add_minimum_down_time_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    units_on: &[VariableId],
    shut_down: &[VariableId],
    aggregated: &[AffineExpression],
    compact: &[AffineExpression],
) -> Result<Vec<usize>, UpTimeError> {
    let mut result = Vec::new();
    for (table, available_table, availability, compact_method) in [
        (
            "cons_minimum_down_time_aggregated_vintage_method",
            "expr_available_asset_units_aggregated_vintage_method",
            aggregated,
            false,
        ),
        (
            "cons_minimum_down_time_compact_vintage_method",
            "expr_available_asset_units_compact_vintage_method",
            compact,
            true,
        ),
    ] {
        let windows =
            read_commitment_windows(connection, table, "minimum_down_time", "var_shut_down")?;
        let mut pending = Vec::new();
        for row in windows {
            let units = units_on[index(row.units_id, units_on.len(), "var_units_on")?];
            let first = index(row.first, shut_down.len(), "var_shut_down")?;
            let last = index(row.last, shut_down.len(), "var_shut_down")?;
            let mut terms = vec![(units, 1.0)];
            if first <= last {
                terms.extend(
                    shut_down[first..=last]
                        .iter()
                        .map(|&variable| (variable, 1.0)),
                );
            }
            pending.push((
                Constraint {
                    name: format!(
                        "{}[{},{},{},{}:{}]",
                        &table["cons_".len()..],
                        row.asset,
                        row.year,
                        row.period,
                        row.start,
                        row.end
                    ),
                    lower: f64::NEG_INFINITY,
                    upper: 0.0,
                },
                terms,
            ));
        }
        let query = format!(
            "SELECT c.id, e.id FROM {table} c LEFT JOIN {available_table} e
             ON c.asset = e.asset AND c.milestone_year = e.milestone_year ORDER BY c.id, e.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut counts = vec![0; pending.len()];
        while let Some(row) = rows.next()? {
            let row_id: i64 = row.get(0)?;
            let available_id: i64 = row.get(1)?;
            let row_index = index(row_id, pending.len(), table)?;
            counts[row_index] += 1;
            let expression =
                &availability[index(available_id, availability.len(), available_table)?];
            pending[row_index].0.upper += expression.constant;
            pending[row_index].1.extend(
                expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -coefficient)),
            );
        }
        if !compact_method && counts.iter().any(|&count| count != 1) {
            return Err(UpTimeError::InvalidIndex {
                table: available_table,
                id: -1,
            });
        }
        for (row, terms) in pending {
            result.push(model.add_constraint(row, &terms)?);
        }
    }
    Ok(result)
}
