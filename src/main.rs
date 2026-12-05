use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use duckdb::Connection;
use serde_json::json;
use tulipa_energy_model::create_model::{compile_model_with_options, CompileOptions};
use tulipa_energy_model::io::read_csv_folder_inferred;
use tulipa_energy_model::logging::{log_detailed, log_minimal, ShowLog};
use tulipa_energy_model::mps::write_mps;
use tulipa_energy_model::run_scenario::run_scenario_with_options;
use tulipa_energy_model::solve_model::Solver;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn make_solver(name: &str, parameters: Option<&str>) -> Result<Box<dyn Solver>, Box<dyn Error>> {
    #[cfg(any(feature = "highs-solver", feature = "gurobi-solver"))]
    let settings = match parameters {
        Some(path) => tulipa_energy_model::read_parameters_from_file(path)?,
        None => tulipa_energy_model::default_parameters(match name {
            "highs" => "HiGHS",
            "gurobi" => "Gurobi",
            _ => return Err(invalid("unknown solver").into()),
        }),
    };
    #[cfg(not(any(feature = "highs-solver", feature = "gurobi-solver")))]
    let _ = parameters;
    match name {
        #[cfg(feature = "highs-solver")]
        "highs" => Ok(Box::new(
            tulipa_energy_model::solve_model::highs::HighsSolver {
                parameters: settings,
            },
        )),
        #[cfg(feature = "gurobi-solver")]
        "gurobi" => Ok(Box::new(
            tulipa_energy_model::solve_model::gurobi::GurobiSolver {
                parameters: settings,
            },
        )),
        _ => {
            Err(invalid("unknown or disabled solver; enable highs-solver or gurobi-solver").into())
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().ok_or_else(|| invalid(
        "usage: tulipa-energy-model <input folder> [--solve] [--solver highs|gurobi] [--parameters file] [--output folder] [--mps file] [--no-duals] [--threads N] [--show-log none|minimal|detailed]",
    ))?;
    let mut solve = false;
    let mut solver_name = "highs".to_owned();
    let mut output: Option<PathBuf> = None;
    let mut mps: Option<PathBuf> = None;
    let mut parameters = None;
    let mut duals = true;
    let mut show_log = ShowLog::None;
    let mut options = CompileOptions::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--solve" => solve = true,
            "--no-duals" => duals = false,
            "--threads" => {
                options.threads = args
                    .next()
                    .ok_or_else(|| invalid("--threads needs a value"))?
                    .parse()?;
                if options.threads == 0 {
                    return Err(invalid("--threads must be at least 1").into());
                }
            }
            "--show-log" => {
                show_log = args
                    .next()
                    .ok_or_else(|| invalid("--show-log needs a value"))?
                    .parse()?
            }
            "--solver" => {
                solver_name = args
                    .next()
                    .ok_or_else(|| invalid("--solver needs a value"))?
            }
            "--parameters" => {
                parameters = Some(
                    args.next()
                        .ok_or_else(|| invalid("--parameters needs a file"))?,
                )
            }
            "--output" => {
                output = Some(PathBuf::from(
                    args.next()
                        .ok_or_else(|| invalid("--output needs a folder"))?,
                ))
            }
            "--mps" => {
                mps = Some(PathBuf::from(
                    args.next().ok_or_else(|| invalid("--mps needs a file"))?,
                ))
            }
            _ => return Err(invalid(&format!("unknown argument: {arg}")).into()),
        }
    }
    if output.is_some() && !solve {
        return Err(invalid("--output requires --solve").into());
    }
    let connection = Connection::open_in_memory()?;
    log_minimal(show_log, "Loading input data");
    let start = Instant::now();
    read_csv_folder_inferred(&connection, Path::new(&folder))?;
    let load_seconds = start.elapsed().as_secs_f64();
    log_minimal(show_log, "Validating and compiling the model");
    let (compiled, timings, result) = if solve {
        let solver = make_solver(&solver_name, parameters.as_deref())?;
        let scenario = run_scenario_with_options(
            &connection,
            solver.as_ref(),
            output.as_deref(),
            duals,
            &options,
        )?;
        let result = json!({
            "status": scenario.result.solver_status,
            "objective": scenario.result.solution.as_ref().map(|s| s.objective),
        });
        (scenario.compiled, scenario.timings, result)
    } else {
        if parameters.is_some() || solver_name != "highs" || !duals {
            return Err(invalid("solver options require --solve").into());
        }
        let (compiled, timings) = compile_model_with_options(&connection, &options)?;
        (compiled, timings, json!(null))
    };
    if let Some(path) = mps {
        write_mps(&compiled.model, std::fs::File::create(path)?)?;
    }
    for (phase, seconds) in &timings {
        log_detailed(show_log, format_args!("{phase}: {seconds:.6} seconds"));
    }
    log_minimal(show_log, "Model pipeline finished");
    println!(
        "{}",
        json!({
            "input": folder, "variables": compiled.model.variables.len(),
            "constraints": compiled.model.constraints.len(), "nonzeros": compiled.model.values.len(),
            "load_seconds": load_seconds, "phase_seconds": timings, "solve": result,
        })
    );
    Ok(())
}
