use duckdb::Connection;
use tulipa_energy_model::constraints::unit_commitment_logic::add_uc_logic_constraints;
use tulipa_energy_model::matrix::{ModelBuilder, ObjectiveSense, Variable, VariableType};

#[test]
fn commitment_transitions_match_reference_and_keep_initial_placeholder() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../fixtures/unit-commitment-logic.sql"))
        .unwrap();
    let mut model = ModelBuilder::new(ObjectiveSense::Minimize, 0.0).unwrap();
    let vars: Vec<_> = (0..6)
        .map(|i| {
            model
                .add_variable(Variable {
                    name: format!("x{i}"),
                    lower: 0.0,
                    upper: f64::INFINITY,
                    objective: 0.0,
                    kind: VariableType::Continuous,
                })
                .unwrap()
        })
        .collect();
    add_uc_logic_constraints(
        &connection,
        &mut model,
        &vars[0..2],
        &vars[2..4],
        &vars[4..6],
    )
    .unwrap();
    let model = model.build().unwrap();
    assert_eq!(model.constraints.len(), 2);
    assert_eq!(model.constraints[0].lower, 0.0);
    assert_eq!(model.constraints[0].upper, 0.0);
    assert_eq!(
        model.constraints[1].name,
        "unit_commitment_logic[a,2030,1,2:3]"
    );
    for (i, expected) in [-1.0, 1.0, 0.0, -1.0, 0.0, 1.0].iter().enumerate() {
        let start = model.column_starts[i];
        let end = model.column_starts[i + 1];
        if *expected == 0.0 {
            assert_eq!(start, end);
        } else {
            assert_eq!(&model.row_indices[start..end], &[1]);
            assert_eq!(&model.values[start..end], &[*expected]);
        }
    }
}
