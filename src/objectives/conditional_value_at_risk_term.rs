use duckdb::Connection;

use crate::matrix::{ModelBuilder, ModelError};
use crate::objectives::create::ObjectiveError;
use crate::variables::conditional_value_at_risk::RiskVariables;

pub fn add_conditional_value_at_risk_term(
    connection: &Connection,
    model: &mut ModelBuilder,
    variables: &RiskVariables,
    lambda: f64,
    alpha: f64,
) -> Result<(), ObjectiveError> {
    let scenario_count: i64 =
        connection.query_row("SELECT COUNT(*) FROM stochastic_scenario", [], |row| {
            row.get(0)
        })?;
    if !lambda.is_finite() {
        return Err(ModelError::NonFiniteCoefficient.into());
    }
    if lambda <= 0.0 || scenario_count <= 1 {
        return Ok(());
    }
    if !alpha.is_finite() || !(0.0..1.0).contains(&alpha) {
        return Err(ObjectiveError::InvalidRiskParameters);
    }
    if variables.threshold.len() != 1 {
        return Err(ObjectiveError::CountMismatch {
            expected: 1,
            actual: variables.threshold.len(),
        });
    }
    let mut statement =
        connection.prepare("SELECT id, probability FROM var_tail_excess_slack_xi ORDER BY id")?;
    let mut rows = statement.query([])?;
    let mut costs = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if usize::try_from(id).ok() != Some(costs.len() + 1) {
            return Err(ObjectiveError::InvalidIndex(id));
        }
        let probability: f64 = row.get(1)?;
        let cost = lambda * probability / (1.0 - alpha);
        if !cost.is_finite() {
            return Err(ModelError::NonFiniteCoefficient.into());
        }
        costs.push(cost);
    }
    if costs.len() != variables.tail_excess.len() {
        return Err(ObjectiveError::CountMismatch {
            expected: variables.tail_excess.len(),
            actual: costs.len(),
        });
    }
    model.add_objective_coefficient(variables.threshold[0], lambda)?;
    for (&variable, cost) in variables.tail_excess.iter().zip(costs) {
        model.add_objective_coefficient(variable, cost)?;
    }
    Ok(())
}
