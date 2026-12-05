use std::collections::BTreeMap;
use std::fmt;

use rayon::slice::ParallelSliceMut;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VariableType {
    Continuous,
    Integer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectiveSense {
    Minimize,
    Maximize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VariableId(pub usize);

#[derive(Debug)]
pub enum ModelError {
    InvalidBounds,
    NonFiniteCoefficient,
    UnknownVariable(VariableId),
    InvalidConstraintBlock,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBounds => write!(f, "invalid or reversed bounds"),
            Self::NonFiniteCoefficient => write!(f, "model coefficients must be finite"),
            Self::UnknownVariable(id) => write!(f, "unknown variable {}", id.0),
            Self::InvalidConstraintBlock => {
                write!(
                    f,
                    "constraint block does not match the model it is merged into"
                )
            }
        }
    }
}

impl std::error::Error for ModelError {}

#[derive(Clone, Debug)]
pub struct Variable {
    pub name: String,
    pub lower: f64,
    pub upper: f64,
    pub objective: f64,
    pub kind: VariableType,
}

#[derive(Clone, Debug)]
pub struct Constraint {
    pub name: String,
    pub lower: f64,
    pub upper: f64,
}

#[derive(Clone, Debug)]
pub struct SparseModel {
    pub sense: ObjectiveSense,
    pub objective_constant: f64,
    pub variables: Vec<Variable>,
    pub constraints: Vec<Constraint>,
    pub column_starts: Vec<usize>,
    pub row_indices: Vec<usize>,
    pub values: Vec<f64>,
}

pub struct ModelBuilder {
    sense: ObjectiveSense,
    objective_constant: f64,
    variables: Vec<Variable>,
    constraints: Vec<Constraint>,
    entries: Vec<(usize, usize, f64)>,
    objective_components: Vec<ObjectiveComponent>,
    active_component: Option<usize>,
    /// Number of variables owned by the parent model; non-zero only for
    /// constraint blocks created by [`ModelBuilder::constraint_block`].
    base_variables: usize,
}

#[derive(Debug)]
pub struct ObjectiveComponent {
    pub name: String,
    pub constant: f64,
    pub terms: Vec<(VariableId, f64)>,
    pub weight: f64,
}

fn validate_bounds(lower: f64, upper: f64) -> Result<(), ModelError> {
    if lower.is_nan()
        || upper.is_nan()
        || lower > upper
        || lower == f64::INFINITY
        || upper == f64::NEG_INFINITY
    {
        Err(ModelError::InvalidBounds)
    } else {
        Ok(())
    }
}

impl ModelBuilder {
    pub(crate) fn begin_objective_component(&mut self, name: &str, weight: f64) {
        self.objective_components.push(ObjectiveComponent {
            name: name.into(),
            constant: 0.0,
            terms: Vec::new(),
            weight,
        });
        self.active_component = Some(self.objective_components.len() - 1);
    }

    pub(crate) fn record_objective_component(&mut self, component: ObjectiveComponent) {
        self.active_component = None;
        self.objective_components.push(component);
    }

    pub(crate) fn take_objective_components(&mut self) -> Vec<ObjectiveComponent> {
        self.active_component = None;
        std::mem::take(&mut self.objective_components)
    }

    pub fn new(sense: ObjectiveSense, objective_constant: f64) -> Result<Self, ModelError> {
        if !objective_constant.is_finite() {
            return Err(ModelError::NonFiniteCoefficient);
        }
        Ok(Self {
            sense,
            objective_constant,
            variables: Vec::new(),
            constraints: Vec::new(),
            entries: Vec::new(),
            objective_components: Vec::new(),
            active_component: None,
            base_variables: 0,
        })
    }

    /// Number of variables that constraints in this builder can refer to.
    pub fn variable_count(&self) -> usize {
        self.base_variables + self.variables.len()
    }

    /// An empty builder for constraints over this model's current variables.
    /// Blocks can be filled on other threads and merged back with
    /// [`ModelBuilder::append_constraint_block`]. Blocks only hold constraints:
    /// they cannot be built, and blocks with variables or objective terms are
    /// rejected when merged.
    pub fn constraint_block(&self) -> Self {
        Self {
            sense: self.sense,
            objective_constant: 0.0,
            variables: Vec::new(),
            constraints: Vec::new(),
            entries: Vec::new(),
            objective_components: Vec::new(),
            active_component: None,
            base_variables: self.variable_count(),
        }
    }

    /// Append the rows of a constraint block after this model's rows and
    /// return the offset to add to row indices reported by the block.
    pub fn append_constraint_block(&mut self, block: Self) -> Result<usize, ModelError> {
        if block.base_variables == 0
            || block.base_variables != self.variable_count()
            || !block.variables.is_empty()
            || !block.objective_components.is_empty()
            || block.objective_constant != 0.0
        {
            return Err(ModelError::InvalidConstraintBlock);
        }
        let offset = self.constraints.len();
        self.constraints.extend(block.constraints);
        self.entries.extend(
            block
                .entries
                .into_iter()
                .map(|(column, row, value)| (column, row + offset, value)),
        );
        Ok(offset)
    }

    pub fn add_variable(&mut self, variable: Variable) -> Result<VariableId, ModelError> {
        validate_bounds(variable.lower, variable.upper)?;
        if !variable.objective.is_finite() {
            return Err(ModelError::NonFiniteCoefficient);
        }
        let id = VariableId(self.variables.len());
        self.variables.push(variable);
        Ok(id)
    }

    pub fn add_objective_coefficient(
        &mut self,
        variable: VariableId,
        coefficient: f64,
    ) -> Result<(), ModelError> {
        if !coefficient.is_finite() {
            return Err(ModelError::NonFiniteCoefficient);
        }
        let variable_id = variable;
        let variable = self
            .variables
            .get_mut(variable.0)
            .ok_or(ModelError::UnknownVariable(variable))?;
        let sum = variable.objective + coefficient;
        if !sum.is_finite() {
            return Err(ModelError::NonFiniteCoefficient);
        }
        variable.objective = sum;
        if let Some(index) = self.active_component {
            let component = &mut self.objective_components[index];
            component
                .terms
                .push((variable_id, coefficient / component.weight));
        }
        Ok(())
    }

    pub fn add_objective_terms(
        &mut self,
        constant: f64,
        terms: &[(VariableId, f64)],
    ) -> Result<(), ModelError> {
        let total_constant = self.objective_constant + constant;
        if !constant.is_finite() || !total_constant.is_finite() {
            return Err(ModelError::NonFiniteCoefficient);
        }
        let mut totals = BTreeMap::new();
        for &(variable, coefficient) in terms {
            if !coefficient.is_finite() {
                return Err(ModelError::NonFiniteCoefficient);
            }
            let current = self
                .variables
                .get(variable.0)
                .ok_or(ModelError::UnknownVariable(variable))?
                .objective;
            let total = totals.entry(variable.0).or_insert(current);
            *total += coefficient;
            if !total.is_finite() {
                return Err(ModelError::NonFiniteCoefficient);
            }
        }
        self.objective_constant = total_constant;
        for (index, total) in totals {
            self.variables[index].objective = total;
        }
        if let Some(index) = self.active_component {
            let component = &mut self.objective_components[index];
            component.constant += constant / component.weight;
            component.terms.extend(
                terms
                    .iter()
                    .map(|&(id, value)| (id, value / component.weight)),
            );
        }
        Ok(())
    }

    pub fn add_constraint(
        &mut self,
        constraint: Constraint,
        terms: &[(VariableId, f64)],
    ) -> Result<usize, ModelError> {
        validate_bounds(constraint.lower, constraint.upper)?;
        let variable_count = self.variable_count();
        for &(variable, coefficient) in terms {
            if variable.0 >= variable_count {
                return Err(ModelError::UnknownVariable(variable));
            }
            if !coefficient.is_finite() {
                return Err(ModelError::NonFiniteCoefficient);
            }
        }
        let row = self.constraints.len();
        self.constraints.push(constraint);
        self.entries.extend(
            terms
                .iter()
                .map(|(variable, coefficient)| (variable.0, row, *coefficient)),
        );
        Ok(row)
    }

    /// Sort and compress the coefficients. The sort runs on the current rayon
    /// thread pool; it is stable, so duplicate entries are summed in insertion
    /// order and the result does not depend on the number of threads.
    pub fn build(mut self) -> Result<SparseModel, ModelError> {
        if self.base_variables != 0 {
            return Err(ModelError::InvalidConstraintBlock);
        }
        self.entries
            .par_sort_by_key(|&(column, row, _)| (column, row));
        let mut column_starts = Vec::with_capacity(self.variables.len() + 1);
        let mut row_indices = Vec::new();
        let mut values = Vec::new();
        let mut entries = self.entries.into_iter().peekable();
        for column in 0..self.variables.len() {
            column_starts.push(values.len());
            while entries.peek().is_some_and(|entry| entry.0 == column) {
                let (_, row, mut value) = entries.next().expect("entry was just checked");
                while entries
                    .peek()
                    .is_some_and(|entry| entry.0 == column && entry.1 == row)
                {
                    value += entries.next().expect("entry was just checked").2;
                }
                if !value.is_finite() {
                    return Err(ModelError::NonFiniteCoefficient);
                }
                if value != 0.0 {
                    row_indices.push(row);
                    values.push(value);
                }
            }
        }
        column_starts.push(values.len());
        Ok(SparseModel {
            sense: self.sense,
            objective_constant: self.objective_constant,
            variables: self.variables,
            constraints: self.constraints,
            column_starts,
            row_indices,
            values,
        })
    }
}
