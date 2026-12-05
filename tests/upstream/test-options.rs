use std::fs;

use tulipa_energy_model::{default_parameters, read_parameters_from_file};

#[test]
fn default_solver_parameters_match_upstream() {
    assert_eq!(
        default_parameters("HiGHS").get("output_flag"),
        Some(&toml::Value::Boolean(false))
    );
    assert_eq!(
        default_parameters("Cbc").get("logLevel"),
        Some(&toml::Value::Integer(0))
    );
    assert_eq!(
        default_parameters("GLPK").get("msg_lev"),
        Some(&toml::Value::Integer(0))
    );
    assert!(default_parameters("Gurobi").is_empty());
}

#[test]
fn reads_solver_parameters_and_reports_failures() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("parameters.toml");
    fs::write(
        &path,
        "true_or_false = true\ninteger_number = 5\nreal_number1 = 3.14\nbig_number = 6.66E06\nsmall_number = 1e-8\nstring = \"something\"\n",
    )
    .unwrap();
    let parameters = read_parameters_from_file(&path).unwrap();
    assert_eq!(parameters["true_or_false"].as_bool(), Some(true));
    assert_eq!(parameters["integer_number"].as_integer(), Some(5));
    assert_eq!(parameters["real_number1"].as_float(), Some(3.14));
    assert_eq!(parameters["big_number"].as_float(), Some(6.66e6));
    assert_eq!(parameters["small_number"].as_float(), Some(1.0e-8));
    assert_eq!(parameters["string"].as_str(), Some("something"));

    fs::write(&path, "invalid = [").unwrap();
    assert!(read_parameters_from_file(&path).is_err());
    assert!(read_parameters_from_file(directory.path().join("missing")).is_err());
}
