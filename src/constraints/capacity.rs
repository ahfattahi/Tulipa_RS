use std::fmt;

use duckdb::Connection;

use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{Constraint, ModelBuilder, ModelError, VariableId};
use crate::model_preparation::{
    highest_resolution_flow_terms, FlowExpressionError, ProfileError, RepPeriodProfiles,
};

#[derive(Debug)]
pub enum CapacityError {
    Database(duckdb::Error),
    Model(ModelError),
    Profile(ProfileError),
    FlowExpression(FlowExpressionError),
    InvalidIndex { table: &'static str, id: i64 },
    MissingInvestmentLimit { asset: String, year: i32 },
}
impl fmt::Display for CapacityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::Profile(error) => write!(f, "{error}"),
            Self::FlowExpression(error) => write!(f, "{error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::MissingInvestmentLimit { asset, year } => write!(
                f,
                "missing investment_max_limit for binary storage asset {asset} in {year}"
            ),
        }
    }
}
impl std::error::Error for CapacityError {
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
impl From<duckdb::Error> for CapacityError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}
impl From<ModelError> for CapacityError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
impl From<ProfileError> for CapacityError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}
impl From<FlowExpressionError> for CapacityError {
    fn from(error: FlowExpressionError) -> Self {
        Self::FlowExpression(error)
    }
}
fn index(id: i64, length: usize, table: &'static str) -> Result<usize, CapacityError> {
    id.checked_sub(1)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n < length)
        .ok_or(CapacityError::InvalidIndex { table, id })
}

#[derive(Clone, Copy)]
pub enum CapacityDirection {
    Incoming,
    Outgoing,
}

pub fn add_aggregated_capacity_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    availability: &[AffineExpression],
    direction: CapacityDirection,
) -> Result<Vec<usize>, CapacityError> {
    let (table, edge, name) = match direction {
        CapacityDirection::Incoming => (
            "cons_capacity_incoming_aggregated_vintage_method",
            "to_asset",
            "max_input_flows_limit_aggregated_vintage_method",
        ),
        CapacityDirection::Outgoing => (
            "cons_capacity_outgoing_aggregated_vintage_method",
            "from_asset",
            "max_output_flows_limit_aggregated_vintage_method",
        ),
    };
    let profiles = RepPeriodProfiles::load(connection)?;
    let query = format!(
        "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                c.time_block_end, e.id, a.capacity, p.profile_name
         FROM {table} c
         LEFT JOIN asset a ON c.asset = a.asset
         LEFT JOIN asset_commission ac ON c.asset = ac.asset AND c.milestone_year = ac.commission_year
         LEFT JOIN expr_available_asset_units_aggregated_vintage_method e ON c.asset = e.asset AND c.milestone_year = e.milestone_year
         LEFT JOIN assets_profiles p ON c.asset = p.asset AND e.commission_year = p.commission_year AND p.profile_type = 'availability'
         ORDER BY c.id");
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(CapacityError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let avail_id: i64 = row.get(6)?;
        let capacity: f64 = row.get(7)?;
        let profile: Option<String> = row.get(8)?;
        let expression = &availability[index(
            avail_id,
            availability.len(),
            "expr_available_asset_units_aggregated_vintage_method",
        )?];
        let factor = capacity
            * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?;
        let upper = factor * expression.constant;
        if !factor.is_finite() || !upper.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        let terms: Vec<_> = expression
            .terms
            .iter()
            .map(|&(variable, coefficient)| (variable, -factor * coefficient))
            .collect();
        pending.push((
            Constraint {
                name: format!("{name}[{asset},{year},{period},{start}:{end}]"),
                lower: f64::NEG_INFINITY,
                upper,
            },
            terms,
        ));
    }
    let flow_terms = highest_resolution_flow_terms(
        connection,
        table,
        "var_flow",
        flows,
        pending.len(),
        edge,
        false,
    )?;
    for ((_, terms), flow_terms) in pending.iter_mut().zip(flow_terms) {
        terms.extend(flow_terms);
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_limit_decommission_compact_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    availability: &[AffineExpression],
) -> Result<Vec<usize>, CapacityError> {
    let table = "cons_limit_decommission_compact_vintage_method";
    let mut statement = connection.prepare(
        "SELECT c.id, c.asset, c.milestone_year, c.commission_year, e.id
         FROM cons_limit_decommission_compact_vintage_method c
         LEFT JOIN expr_available_asset_units_compact_vintage_method e
           ON c.asset = e.asset AND c.milestone_year = e.milestone_year AND c.commission_year = e.commission_year
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(CapacityError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let commission: i32 = row.get(3)?;
        let available_id: i64 = row.get(4)?;
        let expression = &availability[index(
            available_id,
            availability.len(),
            "expr_available_asset_units_compact_vintage_method",
        )?];
        pending.push((
            Constraint {
                name: format!(
                    "limit_decommission_compact_vintage_method[{asset},{year},{commission}]"
                ),
                lower: -expression.constant,
                upper: f64::INFINITY,
            },
            expression.terms.clone(),
        ));
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_compact_profile_capacity_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    availability: &[AffineExpression],
) -> Result<Vec<usize>, CapacityError> {
    let table = "cons_capacity_outgoing_compact_profiles_vintage_method";
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut statement = connection.prepare(
        "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start,
                c.time_block_end, a.capacity, e.id, p.profile_name
         FROM cons_capacity_outgoing_compact_profiles_vintage_method c
         LEFT JOIN asset a ON c.asset = a.asset
         LEFT JOIN expr_available_asset_units_compact_vintage_method e
           ON c.asset = e.asset AND c.milestone_year = e.milestone_year
         LEFT JOIN assets_profiles p ON c.asset = p.asset AND e.commission_year = p.commission_year AND p.profile_type = 'availability'
         ORDER BY c.id, e.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending: Vec<(Constraint, Vec<(VariableId, f64)>)> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let position = id
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n <= pending.len())
            .ok_or(CapacityError::InvalidIndex { table, id })?;
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let period: i32 = row.get(3)?;
        let start: i32 = row.get(4)?;
        let end: i32 = row.get(5)?;
        let capacity: f64 = row.get(6)?;
        let available_id: i64 = row.get(7)?;
        let profile: Option<String> = row.get(8)?;
        let expression = &availability[index(
            available_id,
            availability.len(),
            "expr_available_asset_units_compact_vintage_method",
        )?];
        let factor = capacity
            * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?;
        if !factor.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        if position == pending.len() {
            pending.push((Constraint { name: format!("max_output_flows_limit_compact_profiles_vintage_method[{asset},{year},{period},{start}:{end}]"), lower: f64::NEG_INFINITY, upper: 0.0 }, Vec::new()));
        }
        pending[position].0.upper += factor * expression.constant;
        pending[position].1.extend(
            expression
                .terms
                .iter()
                .map(|&(variable, coefficient)| (variable, -factor * coefficient)),
        );
    }
    let flow_terms = highest_resolution_flow_terms(
        connection,
        table,
        "var_flow",
        flows,
        pending.len(),
        "from_asset",
        false,
    )?;
    for ((_, terms), flow_terms) in pending.iter_mut().zip(flow_terms) {
        terms.extend(flow_terms);
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_compact_efficiency_capacity_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    availability: &[AffineExpression],
) -> Result<Vec<usize>, CapacityError> {
    let table = "cons_capacity_outgoing_compact_efficiencies_vintage_method";
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut statement = connection.prepare(
        "SELECT c.id, c.asset, c.milestone_year, c.commission_year, c.rep_period,
                c.time_block_start, c.time_block_end, a.capacity, e.id, p.profile_name
         FROM cons_capacity_outgoing_compact_efficiencies_vintage_method c
         LEFT JOIN asset a ON c.asset = a.asset
         LEFT JOIN expr_available_asset_units_compact_vintage_method e
           ON c.asset = e.asset AND c.milestone_year = e.milestone_year AND c.commission_year = e.commission_year
         LEFT JOIN assets_profiles p ON c.asset = p.asset AND e.commission_year = p.commission_year AND p.profile_type = 'availability'
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(pending.len() + 1) {
            return Err(CapacityError::InvalidIndex { table, id });
        }
        let asset: String = row.get(1)?;
        let year: i32 = row.get(2)?;
        let commission: i32 = row.get(3)?;
        let period: i32 = row.get(4)?;
        let start: i32 = row.get(5)?;
        let end: i32 = row.get(6)?;
        let capacity: f64 = row.get(7)?;
        let available_id: i64 = row.get(8)?;
        let profile: Option<String> = row.get(9)?;
        let expression = &availability[index(
            available_id,
            availability.len(),
            "expr_available_asset_units_compact_vintage_method",
        )?];
        let factor = capacity
            * profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?;
        if !factor.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        pending.push((
            Constraint {
                name: format!("max_output_flows_limit_compact_efficiencies_vintage_method[{asset},{year},{commission},{period},{start}:{end}]"),
                lower: f64::NEG_INFINITY,
                upper: factor * expression.constant,
            },
            expression.terms.iter().map(|&(variable, coefficient)| (variable, -factor * coefficient)).collect::<Vec<_>>(),
        ));
    }
    let flow_terms = highest_resolution_flow_terms(
        connection,
        table,
        "var_vintage_flow",
        flows,
        pending.len(),
        "from_asset",
        true,
    )?;
    for ((_, terms), flow_terms) in pending.iter_mut().zip(flow_terms) {
        terms.extend(flow_terms);
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}

pub fn add_binary_storage_capacity_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    flows: &[VariableId],
    charging: &[VariableId],
    availability: &[AffineExpression],
) -> Result<Vec<usize>, CapacityError> {
    let profiles = RepPeriodProfiles::load(connection)?;
    let mut result = Vec::new();
    for (table, prefix, edge, outgoing, investable) in [
        (
            "cons_capacity_incoming_aggregated_vintage_method_non_investable_storage_with_binary",
            "max_input_flows_limit_aggregated_vintage_method_non_investable_storage_with_binary",
            "to_asset",
            false,
            false,
        ),
        (
            "cons_capacity_outgoing_aggregated_vintage_method_non_investable_storage_with_binary",
            "max_output_flows_limit_aggregated_vintage_method_non_investable_storage_with_binary",
            "from_asset",
            true,
            false,
        ),
        (
            "cons_capacity_incoming_aggregated_vintage_method_investable_storage_with_binary",
            "max_input_flows_limit_aggregated_vintage_method_investable_storage_with_binary",
            "to_asset",
            false,
            true,
        ),
        (
            "cons_capacity_outgoing_aggregated_vintage_method_investable_storage_with_binary",
            "max_output_flows_limit_aggregated_vintage_method_investable_storage_with_binary",
            "from_asset",
            true,
            true,
        ),
    ] {
        let query = format!(
            "SELECT c.id, c.asset, c.milestone_year, c.rep_period, c.time_block_start, c.time_block_end,
                    a.capacity, e.id, e.initial_units, ac.investment_max_limit, p.profile_name
             FROM {table} c LEFT JOIN asset a ON c.asset = a.asset
             LEFT JOIN asset_commission ac ON c.asset = ac.asset AND c.milestone_year = ac.commission_year
             LEFT JOIN expr_available_asset_units_aggregated_vintage_method e ON c.asset = e.asset AND c.milestone_year = e.milestone_year
             LEFT JOIN assets_profiles p ON c.asset = p.asset AND e.commission_year = p.commission_year AND p.profile_type = 'availability'
             ORDER BY c.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        let mut pending = Vec::new();
        let mut factors = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if usize::try_from(id).ok() != Some(pending.len() + 1) {
                return Err(CapacityError::InvalidIndex { table, id });
            }
            let asset: String = row.get(1)?;
            let year: i32 = row.get(2)?;
            let period: i32 = row.get(3)?;
            let start: i32 = row.get(4)?;
            let end: i32 = row.get(5)?;
            let capacity: f64 = row.get(6)?;
            let available_id: i64 = row.get(7)?;
            let initial: f64 = row.get(8)?;
            let maximum: Option<f64> = row.get(9)?;
            let profile: Option<String> = row.get(10)?;
            let profile_factor =
                profiles.mean_or_default(profile.as_deref(), year, period, start, end, 1.0)?;
            let factor = profile_factor * capacity;
            let expression = &availability[index(
                available_id,
                availability.len(),
                "expr_available_asset_units_aggregated_vintage_method",
            )?];
            let base = factor * initial;
            if !factor.is_finite() || !base.is_finite() {
                return Err(ModelError::NonFiniteCoefficient.into());
            }
            let suffix = format!("[{asset},{year},{period},{start}:{end}]");
            let mut rows_for_constraint = Vec::new();
            if investable {
                let max = maximum.ok_or_else(|| CapacityError::MissingInvestmentLimit {
                    asset: asset.clone(),
                    year,
                })?;
                let big_m = profile_factor * (capacity * initial + max);
                if !big_m.is_finite() {
                    return Err(ModelError::NonFiniteCoefficient.into());
                }
                let extra = if outgoing { "and_with" } else { "and__with" };
                let terms: Vec<_> = expression
                    .terms
                    .iter()
                    .map(|&(variable, coefficient)| (variable, -factor * coefficient))
                    .collect();
                let upper = factor * expression.constant + if outgoing { base } else { 0.0 };
                rows_for_constraint.push((
                    Constraint {
                        name: format!("{prefix}_{extra}_investment_variable{suffix}"),
                        lower: f64::NEG_INFINITY,
                        upper,
                    },
                    terms,
                    base,
                ));
                rows_for_constraint.push((
                    Constraint {
                        name: format!("{prefix}_{extra}_investment_max_limit{suffix}"),
                        lower: f64::NEG_INFINITY,
                        upper: if outgoing { big_m } else { 0.0 },
                    },
                    Vec::new(),
                    big_m,
                ));
            } else {
                rows_for_constraint.push((
                    Constraint {
                        name: format!("{prefix}{suffix}"),
                        lower: f64::NEG_INFINITY,
                        upper: if outgoing { base } else { 0.0 },
                    },
                    Vec::new(),
                    base,
                ));
            }
            pending.push(rows_for_constraint);
            factors.push(if outgoing { 1.0 } else { -1.0 });
        }
        let flow_terms = highest_resolution_flow_terms(
            connection,
            table,
            "var_flow",
            flows,
            pending.len(),
            edge,
            false,
        )?;
        for (row, terms) in pending.iter_mut().zip(flow_terms) {
            for (_, destination, _) in row {
                destination.extend(terms.iter().copied());
            }
        }
        let query = format!(
            "SELECT c.id, v.id FROM {table} c JOIN var_is_charging v
               ON c.asset = v.asset AND c.milestone_year = v.milestone_year AND c.rep_period = v.rep_period
               AND c.time_block_start <= v.time_block_end AND v.time_block_start <= c.time_block_end
             ORDER BY c.id, v.id"
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let row_id: i64 = row.get(0)?;
            let variable_id: i64 = row.get(1)?;
            let row_index = index(row_id, pending.len(), table)?;
            let variable = charging[index(variable_id, charging.len(), "var_is_charging")?];
            for (_, terms, factor) in &mut pending[row_index] {
                terms.push((variable, factors[row_index] * *factor));
            }
        }
        for row in pending {
            for (constraint, terms, _) in row {
                result.push(model.add_constraint(constraint, &terms)?);
            }
        }
    }
    Ok(result)
}
