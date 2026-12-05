use std::collections::BTreeMap;

use duckdb::Connection;
use tulipa_energy_model::create_model::compile_model;
use tulipa_energy_model::io::read_csv_folder;
use tulipa_energy_model::matrix::VariableType;

fn connection(fixture: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(fixture);
    read_csv_folder(&connection, path).unwrap();
    connection
}

fn compare(fixture: &str, reference: &str, mutation: Option<&str>) {
    let connection = connection(fixture);
    compare_connection(connection, reference, mutation);
}

fn compare_connection(connection: Connection, reference: &str, mutation: Option<&str>) {
    if let Some(sql) = mutation {
        connection.execute_batch(sql).unwrap();
    }
    let model = compile_model(&connection).unwrap();
    let variables: BTreeMap<_, _> = model
        .variables
        .iter()
        .map(|variable| (variable.name.as_str(), variable))
        .collect();
    assert_eq!(
        variables.len(),
        model.variables.len(),
        "duplicate variable names"
    );
    let mut coefficients = vec![BTreeMap::new(); model.constraints.len()];
    for (column, variable) in model.variables.iter().enumerate() {
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            coefficients[model.row_indices[offset]]
                .insert(variable.name.as_str(), model.values[offset]);
        }
    }
    let number = |value: &str| match value {
        "Inf" => f64::INFINITY,
        "-Inf" => f64::NEG_INFINITY,
        _ => value.parse::<f64>().unwrap(),
    };
    let close = |a: f64, b: f64| a == b || (a - b).abs() <= 1e-8 + 1e-10 * b.abs();
    let mut n_vars = 0;
    let mut reference_rows: Vec<(&str, f64, f64, BTreeMap<&str, f64>)> = Vec::new();
    for line in reference.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "C" => assert!(close(model.objective_constant, number(fields[1]))),
            "V" => {
                let var = variables[fields[1]];
                assert!(close(var.lower, number(fields[2])), "{} lower", fields[1]);
                assert!(close(var.upper, number(fields[3])), "{} upper", fields[1]);
                assert_eq!(
                    var.kind == VariableType::Integer,
                    fields[4] == "true",
                    "{} integrality",
                    fields[1]
                );
                assert!(
                    close(var.objective, number(fields[5])),
                    "{} objective {} != {}",
                    fields[1],
                    var.objective,
                    fields[5]
                );
                n_vars += 1;
            }
            "R" => {
                reference_rows.push((
                    fields[1],
                    number(fields[2]),
                    number(fields[3]),
                    BTreeMap::new(),
                ));
            }
            "A" => {
                let row = reference_rows.last_mut().unwrap();
                assert_eq!(row.0, fields[1]);
                assert!(row.3.insert(fields[2], number(fields[3])).is_none());
            }
            tag => panic!("unknown reference record {tag}"),
        }
    }
    assert_eq!(n_vars, variables.len());
    assert_eq!(reference_rows.len(), model.constraints.len());
    let mut rows_by_name: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (id, row) in model.constraints.iter().enumerate() {
        rows_by_name.entry(&row.name).or_default().push(id);
    }
    // Upstream uses duplicate names for distinct flow relationships.
    for (name, lower, upper, terms) in reference_rows {
        let candidates = rows_by_name.get_mut(name).unwrap();
        let match_index = candidates.iter().position(|&id| {
            let row = &model.constraints[id];
            close(row.lower, lower)
                && close(row.upper, upper)
                && coefficients[id].len() == terms.len()
                && terms.iter().all(|(variable, &value)| {
                    coefficients[id]
                        .get(variable)
                        .is_some_and(|&actual| close(actual, value))
                })
        });
        assert!(
            match_index.is_some(),
            "No matching row {name}: [{lower}, {upper}], {terms:?}"
        );
        candidates.swap_remove(match_index.unwrap());
    }
    assert!(rows_by_name.values().all(Vec::is_empty));
}

#[test]
fn guarded_compiler_matches_julia_tiny_model() {
    compare("Tiny", include_str!("../fixtures/tiny-reference.tsv"), None);
}

#[test]
fn all_upstream_input_models_match_julia() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("upstream-models");
    let mut references: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    references.sort();
    assert_eq!(references.len(), 14);
    for reference in references {
        let fixture = reference.file_stem().unwrap().to_str().unwrap();
        eprintln!("Comparing upstream {fixture}");
        let connection = Connection::open_in_memory().unwrap();
        tulipa_energy_model::io::read_csv_folder_inferred(
            &connection,
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(fixture),
        )
        .unwrap();
        compare_connection(
            connection,
            &std::fs::read_to_string(&reference).unwrap(),
            None,
        );
    }
}

#[test]
fn guarded_compiler_matches_julia_storage_model() {
    compare(
        "Storage",
        include_str!("../fixtures/storage-full-reference.tsv"),
        None,
    );
}

#[test]
fn guarded_compiler_matches_julia_binary_storage_model() {
    compare(
        "Storage",
        include_str!("../fixtures/binary-storage-reference.tsv"),
        Some(include_str!("../fixtures/binary-storage-stress.sql")),
    );
}

#[test]
fn binary_storage_investment_requires_maximum_limit() {
    let connection = connection("Storage");
    connection.execute_batch("UPDATE asset SET use_binary_storage_method = 'binary' WHERE asset = 'phs'; UPDATE asset_milestone SET investable = true WHERE asset = 'phs'; UPDATE asset_commission SET investment_max_limit = NULL WHERE asset = 'phs'").unwrap();
    let error = compile_model(&connection).unwrap_err();
    assert!(
        error.to_string().contains(
            "Incorrect investment_max_limit = missing for investable storage asset 'phs'"
        ),
        "{error}"
    );
}

#[test]
fn guarded_compiler_matches_julia_compact_profile_model() {
    compare(
        "Tiny",
        include_str!("../fixtures/compact-profile-reference.tsv"),
        Some(include_str!("../fixtures/compact-profile-stress.sql")),
    );
}

#[test]
fn guarded_compiler_matches_julia_compact_efficiency_model() {
    compare(
        "Tiny",
        include_str!("../fixtures/compact-efficiency-reference.tsv"),
        Some(include_str!("../fixtures/compact-efficiency-stress.sql")),
    );
}

#[test]
fn guarded_compiler_matches_julia_commitment_model() {
    compare(
        "Tiny",
        include_str!("../fixtures/commitment-reference.tsv"),
        Some(include_str!("../fixtures/commitment-stress.sql")),
    );
}

#[test]
fn guarded_compiler_matches_julia_ramping_model() {
    compare(
        "Tiny",
        include_str!("../fixtures/ramping-reference.tsv"),
        Some(include_str!("../fixtures/ramping-stress.sql")),
    );
}

#[test]
fn guarded_compiler_matches_julia_commitment_ramping_model() {
    compare(
        "Tiny",
        include_str!("../fixtures/commitment-ramping-reference.tsv"),
        Some(include_str!("../fixtures/commitment-ramping-stress.sql")),
    );
}

#[test]
fn compiler_matches_julia_upstream_uc_ramping_model() {
    compare(
        "UC-ramping",
        include_str!("../fixtures/uc-ramping-reference.tsv"),
        None,
    );
}

#[test]
fn compiler_matches_julia_upstream_multi_year_model() {
    compare(
        "Multi-year Investments",
        include_str!("../fixtures/multi-year-reference.tsv"),
        None,
    );
}

#[test]
fn compiler_matches_julia_upstream_cvar_model() {
    let connection = Connection::open_in_memory().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("CVaR");
    tulipa_energy_model::io::read_csv_folder_inferred(&connection, path).unwrap();
    compare_connection(
        connection,
        include_str!("../fixtures/cvar-full-reference.tsv"),
        None,
    );
}

#[cfg(feature = "highs-solver")]
#[test]
fn native_highs_solves_cvar_and_binary_storage_models() {
    use tulipa_energy_model::solve_model::{highs::HighsSolver, Solver, TerminationStatus};
    let solver = HighsSolver {
        parameters: tulipa_energy_model::default_parameters("HiGHS"),
    };
    let cvar = Connection::open_in_memory().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("CVaR");
    tulipa_energy_model::io::read_csv_folder_inferred(&cvar, path).unwrap();
    let storage = connection("Storage");
    storage
        .execute_batch(include_str!("../fixtures/binary-storage-stress.sql"))
        .unwrap();
    for (connection, expected) in [(cvar, 31050.0), (storage, 4602.7990247504895)] {
        let model = compile_model(&connection).unwrap();
        let result = solver.solve(&model).unwrap();
        assert_eq!(
            result.status,
            TerminationStatus::Optimal,
            "{}",
            result.solver_status
        );
        let solution = result.solution.unwrap();
        assert!(
            (solution.objective - expected).abs() < 0.01,
            "{}",
            solution.objective
        );
        assert_eq!(solution.primal_columns.len(), model.variables.len());
        assert_eq!(solution.primal_rows.len(), model.constraints.len());
    }
}

#[cfg(feature = "gurobi-solver")]
#[test]
fn native_gurobi_solves_cvar_and_binary_storage_models() {
    use tulipa_energy_model::solve_model::{gurobi::GurobiSolver, Solver, TerminationStatus};
    let mut parameters = toml::Table::new();
    parameters.insert("OutputFlag".into(), toml::Value::Integer(0));
    let solver = GurobiSolver { parameters };
    let cvar = Connection::open_in_memory().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("CVaR");
    tulipa_energy_model::io::read_csv_folder_inferred(&cvar, path).unwrap();
    let storage = connection("Storage");
    storage
        .execute_batch(include_str!("../fixtures/binary-storage-stress.sql"))
        .unwrap();
    for (connection, expected) in [(cvar, 31050.0), (storage, 4602.7990247504895)] {
        let model = compile_model(&connection).unwrap();
        let result = solver.solve(&model).unwrap();
        assert_eq!(
            result.status,
            TerminationStatus::Optimal,
            "{}",
            result.solver_status
        );
        let solution = result.solution.unwrap();
        assert!(
            (solution.objective - expected).abs() < 0.01,
            "{}",
            solution.objective
        );
        assert_eq!(solution.primal_columns.len(), model.variables.len());
        assert_eq!(solution.primal_rows.len(), model.constraints.len());
    }
}

#[cfg(feature = "highs-solver")]
#[test]
fn native_solution_populates_variable_tables_and_rejects_stale_indices() {
    use tulipa_energy_model::create_model::compile_model_with_metadata;
    use tulipa_energy_model::solve_model::{highs::HighsSolver, save_variable_solution, Solver};

    let connection = connection("Tiny");
    let compiled = compile_model_with_metadata(&connection).unwrap();
    let solver = HighsSolver {
        parameters: tulipa_energy_model::default_parameters("HiGHS"),
    };
    let solution = solver.solve(&compiled.model).unwrap().solution.unwrap();
    save_variable_solution(&connection, &compiled, &solution).unwrap();
    for table in &compiled.variable_tables {
        let query = format!(
            "SELECT id, solution FROM \"{}\" ORDER BY id",
            table.table_name
        );
        let mut statement = connection.prepare(&query).unwrap();
        let mut rows = statement.query([]).unwrap();
        let mut count = 0;
        while let Some(row) = rows.next().unwrap() {
            let id: i64 = row.get(0).unwrap();
            let value: f64 = row.get(1).unwrap();
            assert!(
                (value - solution.primal_columns[table.variables[(id - 1) as usize].0]).abs()
                    < 1e-8
            );
            count += 1;
        }
        assert_eq!(count, table.variables.len());
    }
    connection.execute_batch("UPDATE var_flow SET solution = -123 WHERE id = 1; DELETE FROM var_assets_investment WHERE id = 1").unwrap();
    assert!(save_variable_solution(&connection, &compiled, &solution)
        .unwrap_err()
        .to_string()
        .contains("no longer matches compiled indices"));
    let unchanged: f64 = connection
        .query_row("SELECT solution FROM var_flow WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unchanged, -123.0);
}

#[test]
#[ignore = "requires TULIPA_HIGHS_EXECUTABLE and its runtime libraries on PATH"]
fn solves_compiled_storage_with_highs() {
    assert_storage_objective(None, 4498.4006581934045);
}

#[test]
#[ignore = "requires TULIPA_HIGHS_EXECUTABLE and its runtime libraries on PATH"]
fn solves_compiled_binary_storage_with_highs() {
    assert_storage_objective(
        Some(include_str!("../fixtures/binary-storage-stress.sql")),
        4602.7990247504895,
    );
}

fn assert_storage_objective(mutation: Option<&str>, expected: f64) {
    let connection = connection("Storage");
    if let Some(sql) = mutation {
        connection.execute_batch(sql).unwrap();
    }
    let model = compile_model(&connection).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let mps = directory.path().join("storage.mps");
    let solution = directory.path().join("solution.txt");
    let options = directory.path().join("options.txt");
    let mut file = std::fs::File::create(&mps).unwrap();
    tulipa_energy_model::mps::write_mps(&model, &mut file).unwrap();
    drop(file);
    std::fs::write(&options, "write_solution_to_file = true\n").unwrap();
    let executable =
        std::env::var_os("TULIPA_HIGHS_EXECUTABLE").expect("set TULIPA_HIGHS_EXECUTABLE");
    let output = std::process::Command::new(executable)
        .arg(&mps)
        .arg("--options_file")
        .arg(options)
        .arg("--solution_file")
        .arg(&solution)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "HiGHS failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let solution = std::fs::read_to_string(solution).unwrap();
    assert!(solution.contains("Optimal"), "{solution}");
    let objective: f64 = solution
        .lines()
        .find_map(|line| line.strip_prefix("Objective "))
        .expect("solution objective")
        .parse()
        .unwrap();
    assert!(
        (objective - expected).abs() < 0.01,
        "objective: {objective}"
    );
}
