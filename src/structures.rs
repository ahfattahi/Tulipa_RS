use crate::expressions::multi_year::AffineExpression;
use crate::matrix::{ObjectiveComponent, SparseModel, VariableId};

#[derive(Debug)]
pub struct VariableTable {
    pub table_name: &'static str,
    pub variables: Vec<VariableId>,
}

#[derive(Debug)]
pub struct CompiledModel {
    pub model: SparseModel,
    pub variable_tables: Vec<VariableTable>,
    pub objective_components: Vec<ObjectiveComponent>,
    pub constraint_attachments: Vec<ConstraintAttachment>,
    pub energy_capacity: Vec<AffineExpression>,
}

#[derive(Debug)]
pub struct ConstraintAttachment {
    pub table_name: &'static str,
    pub name: &'static str,
    pub rows: Vec<usize>,
}
