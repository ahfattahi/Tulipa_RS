//! Port of upstream `test/test-inflows.jl`.
//!
//! Upstream builds the inputs with TulipaBuilder, copies the inflows profile of
//! `storageA` to `storageB` and runs `TulipaClustering.dummy_cluster!`. Those
//! input tables (everything before `populate_with_defaults!`) are snapshotted by
//! `tests/reference/storage-balance-min-max-inflows-inputs.jl` into
//! `tests/fixtures/upstream-storage-tests/inflows-shared-profile.sql`.

use std::collections::BTreeMap;

use duckdb::Connection;
use tulipa_energy_model::create_model::{compile_model_with_metadata, CompiledModel};

// --- Port of the `CommonSetup` helpers used by this file (test/utils.jl) ---

struct EnergyProblem {
    connection: Connection,
    compiled: CompiledModel,
    rows: Vec<BTreeMap<usize, f64>>,
}

/// `populate_with_defaults!` + `EnergyProblem` + `create_model!`.
fn create_energy_problem(input_sql: &str) -> EnergyProblem {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(input_sql).unwrap();
    let compiled = compile_model_with_metadata(&connection).unwrap();
    let model = &compiled.model;
    let mut rows = vec![BTreeMap::new(); model.constraints.len()];
    for column in 0..model.variables.len() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            *rows[model.row_indices[offset]].entry(column).or_insert(0.0) += model.values[offset];
        }
    }
    EnergyProblem {
        connection,
        compiled,
        rows,
    }
}

impl EnergyProblem {
    /// `energy_problem.variables[name].container[id]`
    fn variable(&self, table_name: &str, id: i64) -> Expression {
        let table = self
            .compiled
            .variable_tables
            .iter()
            .find(|table| table.table_name == table_name)
            .unwrap();
        Expression::variable(table.variables[usize::try_from(id - 1).unwrap()].0)
    }

    /// `_get_cons_object(energy_problem.model, name)`
    fn get_cons_object(&self, name: &str) -> Vec<ConstraintObject> {
        let attachment = self
            .compiled
            .constraint_attachments
            .iter()
            .find(|attachment| attachment.name == name)
            .unwrap();
        attachment
            .rows
            .iter()
            .map(|&row| {
                let constraint = &self.compiled.model.constraints[row];
                let (sense, rhs) = if constraint.lower == constraint.upper {
                    (Sense::EqualTo, constraint.lower)
                } else if constraint.lower == f64::NEG_INFINITY {
                    (Sense::LessThan, constraint.upper)
                } else if constraint.upper == f64::INFINITY {
                    (Sense::GreaterThan, constraint.lower)
                } else {
                    panic!("ranged constraint {}", constraint.name)
                };
                ConstraintObject {
                    terms: self.rows[row].clone(),
                    sense,
                    rhs,
                }
            })
            .collect()
    }

    fn ids(&self, sql: &str) -> Vec<i64> {
        let mut statement = self.connection.prepare(sql).unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

/// A JuMP affine expression.
#[derive(Clone, Debug, Default)]
struct Expression {
    constant: f64,
    terms: BTreeMap<usize, f64>,
}

impl Expression {
    fn constant(value: f64) -> Self {
        Self {
            constant: value,
            terms: BTreeMap::new(),
        }
    }

    fn variable(column: usize) -> Self {
        Self {
            constant: 0.0,
            terms: BTreeMap::from([(column, 1.0)]),
        }
    }

    /// `JuMP.add_to_expression!(self, other, factor)`
    fn add(mut self, other: &Expression, factor: f64) -> Self {
        self.constant += factor * other.constant;
        for (&column, &coefficient) in &other.terms {
            *self.terms.entry(column).or_insert(0.0) += factor * coefficient;
        }
        self
    }
}

#[derive(Debug, PartialEq)]
enum Sense {
    LessThan,
    EqualTo,
    GreaterThan,
}

#[derive(Debug)]
struct ConstraintObject {
    terms: BTreeMap<usize, f64>,
    sense: Sense,
    rhs: f64,
}

/// `JuMP.@build_constraint(lhs <sense> rhs)`
fn build_constraint(lhs: Expression, sense: Sense, rhs: Expression) -> ConstraintObject {
    let function = lhs.add(&rhs, -1.0);
    ConstraintObject {
        terms: function.terms,
        sense,
        rhs: -function.constant,
    }
}

fn isapprox(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= f64::EPSILON.sqrt() * a.abs().max(b.abs())
}

/// Port of `_is_constraint_equal` / `_is_constraint_equal_kernel`.
fn is_constraint_equal(left: &ConstraintObject, right: &ConstraintObject) -> bool {
    let result = left.terms.keys().eq(right.terms.keys())
        && left
            .terms
            .iter()
            .all(|(column, &value)| isapprox(value, right.terms[column]))
        && left.sense == right.sense
        && isapprox(left.rhs, right.rhs);
    if !result {
        eprintln!("LEFT  {left:?}\nRIGHT {right:?}");
    }
    result
}

#[test]
fn test_two_assets_can_share_inflows_profile_with_different_storage_inflows_value() {
    // The issue happens if the inflows profile is saved in the profiles
    // structure using specific asset value (in this case, storage_inflows)
    let storage_inflows = BTreeMap::from([("storageA", 2.5), ("storageB", 5.5)]);
    let inflows_profile = [0.5, 0.25, 0.125];
    let num_time_blocks = inflows_profile.len() as i64;

    // Inputs: TulipaBuilder problem, the profile of storageA reused for
    // storageB, and `TC.dummy_cluster!`.
    let energy_problem = create_energy_problem(include_str!(
        "../fixtures/upstream-storage-tests/inflows-shared-profile.sql"
    ));

    let storage_level_intra =
        |id| energy_problem.variable("var_accumulated_storage_level_intra_rep_period", id);
    let flow = |id| energy_problem.variable("var_flow", id);
    let cons_name = "accumulated_storage_intra_period";

    for storage_asset in ["storageA", "storageB"] {
        let storage_level_ids = energy_problem.ids(&format!(
            "SELECT id
             FROM var_accumulated_storage_level_intra_rep_period
             WHERE asset = '{storage_asset}'"
        ));
        for tb in 1..=num_time_blocks {
            let incoming_flow_ids = energy_problem.ids(&format!(
                "SELECT id
                 FROM var_flow
                 WHERE to_asset = '{storage_asset}'
                    AND time_block_start = {tb}"
            ));
            let outgoing_flow_ids = energy_problem.ids(&format!(
                "SELECT id
                 FROM var_flow
                 WHERE from_asset = '{storage_asset}'
                    AND time_block_start = {tb}"
            ));
            assert!(!incoming_flow_ids.is_empty() && !outgoing_flow_ids.is_empty());

            let incoming = incoming_flow_ids
                .iter()
                .fold(Expression::default(), |sum, &id| sum.add(&flow(id), 1.0));
            let outgoing = outgoing_flow_ids
                .iter()
                .fold(Expression::default(), |sum, &id| sum.add(&flow(id), 1.0));
            let rhs =
                inflows_profile[usize::try_from(tb - 1).unwrap()] * storage_inflows[storage_asset];

            let tb_index = usize::try_from(tb - 1).unwrap();
            let expected_cons = if tb == 1 {
                build_constraint(
                    storage_level_intra(storage_level_ids[0])
                        .add(&incoming, -1.0)
                        .add(&outgoing, 1.0),
                    Sense::EqualTo,
                    Expression::constant(rhs),
                )
            } else {
                build_constraint(
                    storage_level_intra(storage_level_ids[tb_index])
                        .add(&storage_level_intra(storage_level_ids[tb_index - 1]), -1.0)
                        .add(&incoming, -1.0)
                        .add(&outgoing, 1.0),
                    Sense::EqualTo,
                    Expression::constant(rhs),
                )
            };

            let cons_ids = energy_problem.ids(&format!(
                "SELECT id
                FROM cons_{cons_name}
                WHERE asset = '{storage_asset}'
                    AND time_block_start = {tb}"
            ));
            assert_eq!(
                cons_ids.len(),
                1,
                "`only` expects exactly one constraint id"
            );
            let cons_id = cons_ids[0];

            let observed_cons =
                &energy_problem.get_cons_object(cons_name)[usize::try_from(cons_id - 1).unwrap()];

            assert!(is_constraint_equal(&expected_cons, observed_cons));
        }
    }
}
