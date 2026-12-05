use std::collections::HashMap;
use std::fmt;

use duckdb::Connection;

use crate::matrix::VariableId;

#[derive(Debug)]
pub enum ProfileError {
    Database(duckdb::Error),
    InvalidBlock {
        profile: String,
        start: i32,
        end: i32,
    },
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::InvalidBlock {
                profile,
                start,
                end,
            } => {
                write!(
                    f,
                    "profile '{profile}' does not cover time block {start}:{end}"
                )
            }
        }
    }
}

impl std::error::Error for ProfileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::InvalidBlock { .. } => None,
        }
    }
}

impl From<duckdb::Error> for ProfileError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

pub struct RepPeriodProfiles {
    profiles: HashMap<(String, i32, i32), Vec<f64>>,
}

impl RepPeriodProfiles {
    pub fn load(connection: &Connection) -> Result<Self, ProfileError> {
        let mut profiles: HashMap<(String, i32, i32), Vec<f64>> = HashMap::new();
        let mut statement = connection.prepare(
            "SELECT profile_name, milestone_year, rep_period, value FROM profiles_rep_periods
             ORDER BY profile_name, milestone_year, rep_period, timestep",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let key = (row.get(0)?, row.get(1)?, row.get(2)?);
            profiles.entry(key).or_default().push(row.get(3)?);
        }
        Ok(Self { profiles })
    }

    pub(crate) fn load_timeframe(connection: &Connection) -> Result<Self, ProfileError> {
        let mut profiles: HashMap<(String, i32, i32), Vec<f64>> = HashMap::new();
        let mut statement = connection.prepare(
            "SELECT p.profile_name, p.milestone_year, a.scenario, p.value
             FROM profiles_timeframe p JOIN assets_timeframe_profiles a
               ON p.profile_name = a.profile_name AND p.milestone_year = a.milestone_year
             ORDER BY p.profile_name, p.milestone_year, a.scenario, p.period",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            profiles
                .entry((row.get(0)?, row.get(1)?, row.get(2)?))
                .or_default()
                .push(row.get(3)?);
        }
        Ok(Self { profiles })
    }

    fn values(
        &self,
        name: Option<&str>,
        year: i32,
        period: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<&[f64]>, ProfileError> {
        let Some((name, values)) = name.and_then(|name| {
            self.profiles
                .get(&(name.to_owned(), year, period))
                .map(|values| (name, values))
        }) else {
            return Ok(None);
        };
        let begin = start.checked_sub(1).and_then(|n| usize::try_from(n).ok());
        let finish = usize::try_from(end).ok();
        let values = begin
            .zip(finish)
            .and_then(|(begin, finish)| values.get(begin..finish))
            .filter(|values| !values.is_empty())
            .ok_or_else(|| ProfileError::InvalidBlock {
                profile: name.to_owned(),
                start,
                end,
            })?;
        Ok(Some(values))
    }

    pub fn mean_or_default(
        &self,
        name: Option<&str>,
        year: i32,
        period: i32,
        start: i32,
        end: i32,
        default: f64,
    ) -> Result<f64, ProfileError> {
        Ok(match self.values(name, year, period, start, end)? {
            Some(values) => values.iter().sum::<f64>() / values.len() as f64,
            None => default,
        })
    }

    pub fn sum_or_default(
        &self,
        name: Option<&str>,
        year: i32,
        period: i32,
        start: i32,
        end: i32,
        default: f64,
    ) -> Result<f64, ProfileError> {
        Ok(match self.values(name, year, period, start, end)? {
            Some(values) => values.iter().sum(),
            None => default * (i64::from(end) - i64::from(start) + 1).max(0) as f64,
        })
    }

    pub(crate) fn extremum_or_default(
        &self,
        name: Option<&str>,
        year: i32,
        period: i32,
        start: i32,
        end: i32,
        default: f64,
        maximum: bool,
    ) -> Result<f64, ProfileError> {
        Ok(match self.values(name, year, period, start, end)? {
            Some(values) if values.iter().any(|value| !value.is_finite()) => f64::NAN,
            Some(values) if maximum => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            Some(values) => values.iter().copied().fold(f64::INFINITY, f64::min),
            None => default,
        })
    }
}

#[derive(Debug)]
pub enum FlowExpressionError {
    Database(duckdb::Error),
    InvalidIndex { table: &'static str, id: i64 },
    NonFiniteCoefficient,
}

impl fmt::Display for FlowExpressionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::InvalidIndex { table, id } => write!(f, "invalid {table} index {id}"),
            Self::NonFiniteCoefficient => write!(f, "flow coefficient must be finite"),
        }
    }
}

impl std::error::Error for FlowExpressionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for FlowExpressionError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

pub(crate) enum FlowExpressionMode {
    Consumer,
    Conversion,
    Storage,
    AccumulatedStorage,
}

pub(crate) struct FlowExpressions {
    pub incoming: Vec<Vec<(VariableId, f64)>>,
    pub outgoing: Vec<Vec<(VariableId, f64)>>,
}

pub(crate) fn highest_resolution_flow_terms(
    connection: &Connection,
    table: &'static str,
    variable_table: &'static str,
    variables: &[VariableId],
    constraint_count: usize,
    edge: &'static str,
    vintage: bool,
) -> Result<Vec<Vec<(VariableId, f64)>>, FlowExpressionError> {
    let vintage_join = if vintage {
        "AND c.commission_year = v.commission_year"
    } else {
        ""
    };
    let query = format!(
        "SELECT c.id, v.id, v.capacity_coefficient
         FROM {table} c JOIN {variable_table} v
           ON c.asset = v.{edge} AND c.milestone_year = v.milestone_year AND c.rep_period = v.rep_period
           {vintage_join}
           AND c.time_block_start <= v.time_block_end AND v.time_block_start <= c.time_block_end
         ORDER BY c.id, v.id"
    );
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([])?;
    let mut result = vec![Vec::new(); constraint_count];
    while let Some(row) = rows.next()? {
        let cons_id: i64 = row.get(0)?;
        let var_id: i64 = row.get(1)?;
        let coefficient: f64 = row.get(2)?;
        if !coefficient.is_finite() {
            return Err(FlowExpressionError::NonFiniteCoefficient);
        }
        let row_index = cons_id
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n < constraint_count)
            .ok_or(FlowExpressionError::InvalidIndex { table, id: cons_id })?;
        let var_index = var_id
            .checked_sub(1)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n < variables.len())
            .ok_or(FlowExpressionError::InvalidIndex {
                table: variable_table,
                id: var_id,
            })?;
        result[row_index].push((variables[var_index], coefficient));
    }
    Ok(result)
}

pub(crate) fn flow_expressions(
    connection: &Connection,
    constraint_count: usize,
    flows: &[VariableId],
    mode: FlowExpressionMode,
) -> Result<FlowExpressions, FlowExpressionError> {
    let table = match mode {
        FlowExpressionMode::Consumer => "cons_balance_consumer",
        FlowExpressionMode::Conversion => "cons_balance_conversion",
        FlowExpressionMode::Storage => "cons_balance_storage_rep_period",
        FlowExpressionMode::AccumulatedStorage => "cons_accumulated_storage_intra_period",
    };
    let mut result = FlowExpressions {
        incoming: vec![Vec::new(); constraint_count],
        outgoing: vec![Vec::new(); constraint_count],
    };
    for (direction, match_asset) in [("incoming", "to_asset"), ("outgoing", "from_asset")] {
        let mut statement = connection.prepare(&format!(
            "SELECT cons.id, var.id, asset.type, var.conversion_coefficient, var.storage_coefficient,
                    rep.resolution,
                    LEAST(cons.time_block_end::BIGINT, var.time_block_end::BIGINT) -
                        GREATEST(cons.time_block_start::BIGINT, var.time_block_start::BIGINT) + 1
             FROM {table} AS cons JOIN var_flow AS var
               ON cons.asset = var.{match_asset} AND cons.milestone_year = var.milestone_year
              AND cons.rep_period = var.rep_period AND cons.time_block_start <= var.time_block_end
              AND var.time_block_start <= cons.time_block_end
             LEFT JOIN asset ON asset.asset = cons.asset
             LEFT JOIN rep_periods_data AS rep
               ON cons.milestone_year = rep.milestone_year AND cons.rep_period = rep.rep_period"
        ))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let cons_id: i64 = row.get(0)?;
            let var_id: i64 = row.get(1)?;
            let cons_index = cons_id
                .checked_sub(1)
                .and_then(|i| usize::try_from(i).ok())
                .filter(|&i| i < constraint_count)
                .ok_or(FlowExpressionError::InvalidIndex { table, id: cons_id })?;
            let var_index = var_id
                .checked_sub(1)
                .and_then(|i| usize::try_from(i).ok())
                .filter(|&i| i < flows.len())
                .ok_or(FlowExpressionError::InvalidIndex {
                    table: "var_flow",
                    id: var_id,
                })?;
            let asset_type: String = row.get(2)?;
            let coefficient = match mode {
                FlowExpressionMode::Consumer => 1.0,
                FlowExpressionMode::Conversion
                | FlowExpressionMode::Storage
                | FlowExpressionMode::AccumulatedStorage => {
                    let factor: f64 = if asset_type == "conversion" {
                        row.get(3)?
                    } else if asset_type == "storage" {
                        row.get(4)?
                    } else {
                        1.0
                    };
                    let resolution: f64 = row.get(5)?;
                    let overlap: i64 = row.get(6)?;
                    factor * resolution * overlap as f64
                }
            };
            if !coefficient.is_finite() {
                return Err(FlowExpressionError::NonFiniteCoefficient);
            }
            let target = if direction == "incoming" {
                &mut result.incoming
            } else {
                &mut result.outgoing
            };
            target[cons_index].push((flows[var_index], coefficient));
        }
    }
    Ok(result)
}

#[derive(Debug, PartialEq)]
pub struct ModelParameters {
    pub social_rate: Option<f64>,
    pub discount_year: Option<i32>,
    pub end_of_horizon: i32,
    pub lambda: Option<f64>,
    pub alpha: Option<f64>,
}

#[derive(Debug)]
pub enum ModelParametersError {
    Database(duckdb::Error),
    ExpectedOneRow,
}

impl fmt::Display for ModelParametersError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::ExpectedOneRow => write!(f, "model_parameters must contain exactly one row"),
        }
    }
}

impl std::error::Error for ModelParametersError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::ExpectedOneRow => None,
        }
    }
}

impl From<duckdb::Error> for ModelParametersError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

pub fn get_model_parameters(
    connection: &Connection,
) -> Result<ModelParameters, ModelParametersError> {
    let mut statement = connection.prepare(
        "SELECT discount_rate, discount_year, risk_aversion_weight_lambda, \
         risk_aversion_confidence_level_alpha FROM model_parameters",
    )?;
    let mut rows = statement.query([])?;
    let row = rows.next()?.ok_or(ModelParametersError::ExpectedOneRow)?;
    let social_rate = row.get(0)?;
    let discount_year = row.get(1)?;
    let lambda = row.get(2)?;
    let alpha = row.get(3)?;
    if rows.next()?.is_some() {
        return Err(ModelParametersError::ExpectedOneRow);
    }
    let end_of_horizon = connection.query_row(
        "SELECT MAX(milestone_year) FROM rep_periods_data",
        [],
        |row| row.get(0),
    )?;
    Ok(ModelParameters {
        social_rate,
        discount_year,
        end_of_horizon,
        lambda,
        alpha,
    })
}
