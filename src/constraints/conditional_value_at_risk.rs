use std::fmt;

use duckdb::Connection;

use crate::expressions::operational_costs::ScenarioCost;
use crate::matrix::{Constraint, ModelBuilder, ModelError};
use crate::variables::conditional_value_at_risk::RiskVariables;

#[derive(Debug)]
pub enum RiskConstraintError {
    Database(duckdb::Error),
    Model(ModelError),
    InconsistentScenarios,
}

impl fmt::Display for RiskConstraintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::Model(error) => write!(f, "model error: {error}"),
            Self::InconsistentScenarios => write!(
                f,
                "inconsistent risk variable, constraint, or cost scenarios"
            ),
        }
    }
}

impl std::error::Error for RiskConstraintError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::Model(error) => Some(error),
            Self::InconsistentScenarios => None,
        }
    }
}

impl From<duckdb::Error> for RiskConstraintError {
    fn from(error: duckdb::Error) -> Self {
        Self::Database(error)
    }
}

impl From<ModelError> for RiskConstraintError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub fn add_scenario_tail_excess_constraints(
    connection: &Connection,
    model: &mut ModelBuilder,
    variables: &RiskVariables,
    costs: &[ScenarioCost],
) -> Result<Vec<usize>, RiskConstraintError> {
    // Upstream creates this table in `add_scenario_tail_excess_expressions!`,
    // which shares this step's inputs.
    connection.execute_batch(
        "CREATE OR REPLACE TABLE expr_scenario_tail_excess AS
         SELECT * FROM var_tail_excess_slack_xi ORDER BY id",
    )?;
    if variables.tail_excess.is_empty() {
        return Ok(Vec::new());
    }
    if variables.threshold.len() != 1 || variables.tail_excess.len() != costs.len() {
        return Err(RiskConstraintError::InconsistentScenarios);
    }
    let mut statement = connection.prepare(
        "SELECT c.id, c.scenario, v.scenario
         FROM cons_scenario_tail_excess c
         LEFT JOIN var_tail_excess_slack_xi v ON c.id = v.id
         ORDER BY c.id",
    )?;
    let mut rows = statement.query([])?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let scenario: i32 = row.get(1)?;
        let variable_scenario: Option<i32> = row.get(2)?;
        let i = pending.len();
        if usize::try_from(id).ok() != Some(i + 1)
            || costs.get(i).map(|cost| cost.scenario) != Some(scenario)
            || variable_scenario != Some(scenario)
        {
            return Err(RiskConstraintError::InconsistentScenarios);
        }
        let mut terms = vec![
            (variables.tail_excess[i], 1.0),
            (variables.threshold[0], 1.0),
        ];
        terms.extend(
            costs[i]
                .terms
                .iter()
                .map(|&(variable, cost)| (variable, -cost)),
        );
        pending.push((
            Constraint {
                name: format!("scenario_tail_excess[{scenario}]"),
                lower: 0.0,
                upper: f64::INFINITY,
            },
            terms,
        ));
    }
    if pending.len() != costs.len() {
        return Err(RiskConstraintError::InconsistentScenarios);
    }
    pending
        .into_iter()
        .map(|(constraint, terms)| model.add_constraint(constraint, &terms).map_err(Into::into))
        .collect()
}
