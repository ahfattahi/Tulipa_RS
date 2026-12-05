use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{
    highest_resolution_flow_terms, FlowExpressionError, ProfileError, RepPeriodProfiles,
};

#[derive(Debug)]
pub enum TransportError {
    Database(duckdb::Error),
    Model(ModelError),
    Profile(ProfileError),
    FlowExpression(FlowExpressionError),
    InvalidIndex { table: &'static str, id: i64 },
}
impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::Profile(error) => write!(f, "{error}"),
            Self::FlowExpression(error) => write!(f, "{error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
        }
    }
}
impl std::error::Error for TransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::Profile(error) => Some(error),
            Self::FlowExpression(error) => Some(error),
            _ => None,
        }
    }
}
impl From<duckdb::Error> for TransportError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for TransportError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
impl From<ProfileError> for TransportError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}
impl From<FlowExpressionError> for TransportError {
    fn from(error: FlowExpressionError) -> Self {
        Self::FlowExpression(error)
    }
}
fn index(id: i64, length: usize, table: &'static str) -> Result<usize, TransportError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(TransportError::InvalidIndex { table, id })
}

pub fn add_capacity_limits_transport_flows(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    export: &[AffineExpression],
    import: &[AffineExpression],
) -> Result<(Vec<usize>, Vec<usize>), TransportError> {
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut statement = connection.prepare(
        "SELECT c.id, c.from_asset, c.to_asset, c.milestone_year, c.rep_period,
                c.time_block_start, c.time_block_end, c.var_flow_id, f.capacity, e.id, p.profile_name
         FROM cons_transport_flow_limit_aggregated_vintage_method c
         LEFT JOIN flow f ON c.from_asset = f.from_asset AND c.to_asset = f.to_asset
         LEFT JOIN expr_available_flow_units_aggregated_vintage_method e
           ON c.from_asset = e.from_asset AND c.to_asset = e.to_asset AND c.milestone_year = e.milestone_year
         LEFT JOIN flows_profiles p ON c.from_asset = p.from_asset AND c.to_asset = p.to_asset
           AND c.milestone_year = p.milestone_year AND p.profile_type = 'availability'
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(TransportError::InvalidIndex {
                table: "cons_transport_flow_limit_aggregated_vintage_method",
                id,
            });
        }
        let from: String = row.get(1)?;
        let to: String = row.get(2)?;
        let year: i32 = row.get(3)?;
        let period: i32 = row.get(4)?;
        let start: i32 = row.get(5)?;
        let end: i32 = row.get(6)?;
        let flow_id: i64 = row.get(7)?;
        let capacity: f64 = row.get(8)?;
        let avail_id: i64 = row.get(9)?;
        let profile: Option<String> = row.get(10)?;
        let variable = flows[index(flow_id, flows.len(), "var_flow")?];
        let export = &export[index(
            avail_id,
            export.len(),
            "expr_available_flow_units_aggregated_vintage_method",
        )?];
        let import = &import[index(
            avail_id,
            import.len(),
            "expr_available_flow_units_aggregated_vintage_method",
        )?];
        let factor = capacity
            * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?;
        let upper = factor * export.constant;
        let lower = -factor * import.constant;
        if !factor.is_finite() || !upper.is_finite() || !lower.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let mut max_terms = vec![(variable, 1.0)];
        max_terms.extend(
            export
                .terms
                .iter()
                .map(|&(variable, coefficient)| (variable, -factor * coefficient)),
        );
        let mut min_terms = vec![(variable, 1.0)];
        min_terms.extend(
            import
                .terms
                .iter()
                .map(|&(variable, coefficient)| (variable, factor * coefficient)),
        );
        let suffix = format!("[({from},{to}),{year},{period},{start}:{end}]");
        pending.push((
            (
                Constraint {
                    name: format!("max_transport_flow_limit_aggregated_vintage_method{suffix}"),
                    lower: f64::NEG_INFINITY,
                    upper,
                },
                max_terms,
            ),
            (
                Constraint {
                    name: format!("min_transport_flow_limit_aggregated_vintage_method{suffix}"),
                    lower,
                    upper: f64::INFINITY,
                },
                min_terms,
            ),
        ));
    }
    let mut max_rows = Vec::new();
    let mut min_rows = Vec::new();
    for (max, min) in pending {
        max_rows.push(model.add_constraint(max.0, &max.1)?);
        min_rows.push(model.add_constraint(min.0, &min.1)?);
    }
    Ok((max_rows, min_rows))
}

pub fn add_minimum_transport_flow_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    vintage_flows: &[VariableId],
) -> Result<Vec<usize>, TransportError> {
    let mut result = Vec::new();
    for (table, name, variable_table, variables, edge, vintage) in [
        (
            "cons_min_outgoing_flow_for_transport_flows_without_unit_commitment",
            "min_output_flows_limit_for_transport_flows_without_unit_commitment",
            "var_flow",
            flows,
            "from_asset",
            false,
        ),
        (
            "cons_min_outgoing_flow_for_transport_vintage_flows",
            "min_output_flows_limit_for_transport_vintage_flows",
            "var_vintage_flow",
            vintage_flows,
            "from_asset",
            true,
        ),
        (
            "cons_min_incoming_flow_for_transport_flows",
            "min_input_flows_limit_for_transport_flows",
            "var_flow",
            flows,
            "to_asset",
            false,
        ),
    ] {
        let commission = if vintage {
            "commission_year"
        } else {
            "NULL::INTEGER"
        };
        let query = format!(
            "SELECT id, asset, milestone_year, rep_period, time_block_start, time_block_end, {commission}
             FROM {table} ORDER BY id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if usize::try_from(id).ok() != Some(pending.len() + 1) {
                return Err(TransportError::InvalidIndex { table, id });
            }
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let commission_year: Option<i32> = row.get(6)?;
            let suffix = if let Some(commission_year) = commission_year {
                format!("{asset},{year},{commission_year},{period},{start}:{end}")
            } else {
                format!("{asset},{year},{period},{start}:{end}")
            };
            pending.push((
                Constraint {
                    name: format!("{name}[{suffix}]"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                },
                Vec::new(),
            ));
        }
        let flow_terms = highest_resolution_flow_terms(
            connection,
            table,
            variable_table,
            variables,
            pending.len(),
            edge,
            vintage,
        )?;
        for ((_, terms), flow_terms) in pending.iter_mut().zip(flow_terms) {
            terms.extend(flow_terms);
        }
        for (row, terms) in pending {
            result.push(model.add_constraint(row, &terms)?);
        }
    }
    Ok(result)
}
