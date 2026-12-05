use duckdb::Connection;
use std::collections::BTreeMap;
use tulipa_energy_model::create_model::compile_model_with_metadata;
use tulipa_energy_model::io::{export_solution_to_csv_files, read_csv_folder_inferred};
use tulipa_energy_model::solve_model::{save_solution, Solution};

fn connection(fixture: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    read_csv_folder_inferred(
        &connection,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(fixture),
    )
    .unwrap();
    connection
}

fn compare_outputs(fixture: &str, reference: &str) {
    let connection = connection(fixture);
    let compiled = compile_model_with_metadata(&connection).unwrap();
    let mut components = BTreeMap::new();
    let mut constants = BTreeMap::new();
    for component in &compiled.objective_components {
        constants.insert(component.name.as_str(), component.constant);
        for &(id, coefficient) in &component.terms {
            *components
                .entry((
                    component.name.as_str(),
                    compiled.model.variables[id.0].name.as_str(),
                ))
                .or_insert(0.0) += coefficient;
        }
    }
    components.retain(|_, coefficient| *coefficient != 0.0);
    let mut attachments = BTreeMap::new();
    for attachment in &compiled.constraint_attachments {
        for (id, &row) in attachment.rows.iter().enumerate() {
            attachments.insert(
                (attachment.table_name, attachment.name, id + 1),
                compiled.model.constraints[row].name.as_str(),
            );
        }
    }
    for line in reference.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "B" => {
                let value = constants.remove(fields[1]).unwrap();
                let expected: f64 = fields[2].parse().unwrap();
                assert!(
                    (value - expected).abs() <= 1e-8 + expected.abs() * 1e-10,
                    "{line}: {value}"
                );
            }
            "O" => {
                let value = components.remove(&(fields[1], fields[2])).unwrap();
                let expected: f64 = fields[3].parse().unwrap();
                assert!(
                    (value - expected).abs() <= 1e-8 + expected.abs() * 1e-10,
                    "{line}: {value}"
                );
            }
            "D" => {
                let name = attachments
                    .remove(&(fields[1], fields[2], fields[3].parse().unwrap()))
                    .unwrap();
                assert_eq!(name, fields[4], "{line}");
            }
            _ => panic!("unknown reference record"),
        }
    }
    assert!(constants.is_empty(), "{constants:?}");
    assert!(components.is_empty(), "{components:?}");
    assert!(attachments.is_empty(), "{attachments:?}");
}

#[test]
fn objective_expressions_and_dual_table_mapping_match_julia() {
    compare_outputs("Tiny", include_str!("fixtures/tiny-outputs.tsv"));
    compare_outputs("Storage", include_str!("fixtures/storage-outputs.tsv"));
    compare_outputs("CVaR", include_str!("fixtures/cvar-outputs.tsv"));
    compare_outputs(
        "UC-ramping",
        include_str!("fixtures/uc-ramping-outputs.tsv"),
    );
}

#[test]
fn persists_breakdown_duals_and_exports_csv_tables() {
    let connection = connection("Tiny");
    let compiled = compile_model_with_metadata(&connection).unwrap();
    let primal: Vec<_> = (0..compiled.model.variables.len())
        .map(|id| id as f64 / 100.0)
        .collect();
    let duals: Vec<_> = (0..compiled.model.constraints.len())
        .map(|id| -(id as f64))
        .collect();
    let solution = Solution {
        objective: 0.0,
        primal_columns: primal.clone(),
        primal_rows: Vec::new(),
        dual_columns: None,
        dual_rows: Some(duals.clone()),
    };
    save_solution(&connection, &compiled, &solution, true).unwrap();
    for component in &compiled.objective_components {
        let value: f64 = connection
            .query_row(
                "SELECT value FROM obj_breakdown WHERE name=?",
                duckdb::params![component.name],
                |row| row.get(0),
            )
            .unwrap();
        let expected = component.constant
            + component
                .terms
                .iter()
                .map(|&(id, c)| primal[id.0] * c)
                .sum::<f64>();
        assert!((value - expected).abs() <= 1e-8 + expected.abs() * 1e-10);
    }
    for attachment in &compiled.constraint_attachments {
        if attachment.rows.is_empty() {
            continue;
        }
        let mut statement = connection
            .prepare(&format!(
                "SELECT dual_{} FROM {} ORDER BY id",
                attachment.name, attachment.table_name
            ))
            .unwrap();
        let saved = statement
            .query_map([], |row| row.get::<_, f64>(0))
            .unwrap()
            .collect::<duckdb::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            saved,
            attachment
                .rows
                .iter()
                .map(|&row| duals[row])
                .collect::<Vec<_>>()
        );
    }
    let folder = tempfile::tempdir().unwrap();
    export_solution_to_csv_files(&connection, folder.path()).unwrap();
    assert!(folder.path().join("obj_breakdown.csv").exists());
    assert!(folder.path().join("var_flow.csv").exists());
    let exported =
        std::fs::read_to_string(folder.path().join("cons_balance_consumer.csv")).unwrap();
    assert!(exported
        .lines()
        .next()
        .unwrap()
        .contains("dual_balance_consumer"));
}

#[test]
fn invalid_constraint_mapping_rolls_back_all_outputs() {
    let connection = connection("Tiny");
    let compiled = compile_model_with_metadata(&connection).unwrap();
    connection
        .execute_batch("DELETE FROM cons_balance_consumer WHERE id=1")
        .unwrap();
    let solution = Solution {
        objective: 0.0,
        primal_columns: vec![1.0; compiled.model.variables.len()],
        primal_rows: Vec::new(),
        dual_columns: None,
        dual_rows: Some(vec![0.0; compiled.model.constraints.len()]),
    };
    let error = save_solution(&connection, &compiled, &solution, true).unwrap_err();
    assert!(error.to_string().contains("no longer matches"));
    let saved: i64 = connection
        .query_row(
            "SELECT count(*) FROM var_flow WHERE solution IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, 0);
    let saved: i64 = connection
        .query_row(
            "SELECT count(*) FROM obj_breakdown WHERE value IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, 0);
}
