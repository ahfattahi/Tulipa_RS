use crate::expressions::operational_costs::ScenarioCost;
use crate::matrix::{ModelBuilder, ModelError};
use crate::objectives::create::add_expected_operational_cost;

pub fn add_start_up_shut_down_operational_cost(
    model: &mut ModelBuilder,
    scenarios: &[ScenarioCost],
    lambda: f64,
) -> Result<(), ModelError> {
    add_expected_operational_cost(model, scenarios, lambda)
}
