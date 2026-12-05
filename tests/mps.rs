use std::io::Read;
use tulipa_energy_model::matrix::{
    Constraint, ModelBuilder, ObjectiveSense, Variable, VariableType,
};
use tulipa_energy_model::mps::write_mps;

fn sample() -> tulipa_energy_model::matrix::SparseModel {
    let mut builder = ModelBuilder::new(ObjectiveSense::Maximize, 5.0).unwrap();
    let x = builder
        .add_variable(Variable {
            name: "integer".into(),
            lower: 0.0,
            upper: 2.7,
            objective: 3.0,
            kind: VariableType::Integer,
        })
        .unwrap();
    let y = builder
        .add_variable(Variable {
            name: "continuous".into(),
            lower: 0.0,
            upper: f64::INFINITY,
            objective: 2.0,
            kind: VariableType::Continuous,
        })
        .unwrap();
    let z = builder
        .add_variable(Variable {
            name: "free".into(),
            lower: f64::NEG_INFINITY,
            upper: f64::INFINITY,
            objective: 0.0,
            kind: VariableType::Continuous,
        })
        .unwrap();
    builder
        .add_variable(Variable {
            name: "fixed".into(),
            lower: -2.0,
            upper: -2.0,
            objective: 0.0,
            kind: VariableType::Continuous,
        })
        .unwrap();
    builder
        .add_variable(Variable {
            name: "upper only".into(),
            lower: f64::NEG_INFINITY,
            upper: 3.0,
            objective: 0.0,
            kind: VariableType::Integer,
        })
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "range".into(),
                lower: 2.0,
                upper: 4.0,
            },
            &[(x, 1.0), (y, 1.0)],
        )
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "equality".into(),
                lower: 0.0,
                upper: 0.0,
            },
            &[(z, 1.0), (y, -1.0)],
        )
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "lower".into(),
                lower: 0.0,
                upper: f64::INFINITY,
            },
            &[(x, 1.0)],
        )
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "upper".into(),
                lower: f64::NEG_INFINITY,
                upper: 4.0,
            },
            &[(y, 1.0)],
        )
        .unwrap();
    builder
        .add_constraint(
            Constraint {
                name: "free row".into(),
                lower: f64::NEG_INFINITY,
                upper: f64::INFINITY,
            },
            &[(x, 2.0)],
        )
        .unwrap();
    builder.build().unwrap()
}

#[test]
fn writes_sparse_mps_with_ranges_and_integrality() {
    let mut bytes = Vec::new();
    write_mps(&sample(), &mut bytes).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.contains("OBJSENSE\n MAX\n"));
    assert!(text.contains(" N R4\n"));
    assert!(text.contains(" 'MARKER' 'INTORG'"));
    assert!(text.contains(" RHS1 OBJ -5.00000000000000000e0\n"));
    assert!(text.contains(" RNG1 R0 2.00000000000000000e0\n"));
    assert!(text.contains(" FR BND1 X2\n"));
    assert!(text.contains(" FX BND1 X3 -2.00000000000000000e0\n"));
    assert!(text.contains(" MI BND1 X4\n"));
}

#[test]
fn rejects_malformed_sparse_models() {
    let mut model = sample();
    model.row_indices[0] = model.constraints.len();
    assert_eq!(
        write_mps(&model, Vec::new()).unwrap_err().kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
#[ignore = "requires TULIPA_HIGHS_EXECUTABLE and its runtime libraries on PATH"]
fn solves_written_mps_with_highs() {
    let executable =
        std::env::var_os("TULIPA_HIGHS_EXECUTABLE").expect("set TULIPA_HIGHS_EXECUTABLE");
    let directory = tempfile::tempdir().unwrap();
    let model_path = directory.path().join("model.mps");
    let solution_path = directory.path().join("solution.txt");
    let options_path = directory.path().join("options.txt");
    let mut file = std::fs::File::create(&model_path).unwrap();
    write_mps(&sample(), &mut file).unwrap();
    drop(file);
    std::fs::write(&options_path, "write_solution_to_file = true\n").unwrap();
    let result = std::process::Command::new(executable)
        .arg(&model_path)
        .arg("--options_file")
        .arg(options_path)
        .arg("--solution_file")
        .arg(&solution_path)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "HiGHS failed: {stdout}\n{stderr}");
    let mut solution = String::new();
    std::fs::File::open(solution_path)
        .unwrap()
        .read_to_string(&mut solution)
        .unwrap();
    assert!(solution.contains("Optimal"), "{solution}");
    assert!(solution.contains("Objective 15"), "{solution}");
    assert!(
        solution.lines().any(|line| line.trim() == "X0 2"),
        "{solution}"
    );
    assert!(
        solution.lines().any(|line| line.trim() == "X1 2"),
        "{solution}"
    );
}
