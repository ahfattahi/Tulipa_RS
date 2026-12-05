use crate::expressions::operational_costs::ScenarioCost;

#[derive(Debug)]
pub struct ScenarioMismatch;

impl std::fmt::Display for ScenarioMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "operational cost families have inconsistent scenarios")
    }
}

impl std::error::Error for ScenarioMismatch {}

pub fn total_operational_cost_per_scenario(
    families: [&[ScenarioCost]; 5],
) -> Result<Vec<ScenarioCost>, ScenarioMismatch> {
    let first = families[0];
    if families.iter().any(|family| {
        family.len() != first.len()
            || family
                .iter()
                .zip(first)
                .any(|(a, b)| a.scenario != b.scenario || a.probability != b.probability)
    }) {
        return Err(ScenarioMismatch);
    }
    Ok(first
        .iter()
        .enumerate()
        .map(|(i, scenario)| ScenarioCost {
            scenario: scenario.scenario,
            probability: scenario.probability,
            terms: families
                .iter()
                .flat_map(|family| family[i].terms.iter().copied())
                .collect(),
        })
        .collect())
}
