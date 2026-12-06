//! Gurobi backend. The Gurobi library is loaded at run time, so any installed
//! Gurobi version from 9.0 onward works without rebuilding.
#![allow(unsafe_code)]

use std::error::Error;
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Instant;

use toml::Table;

use super::native::{
    self, failure, find_library, float_parameter, has_integers, integer_parameter, load_library,
    read_c_string, row_activity, string_parameter, symbol, LibrarySearch, NativeLibraryInfo,
};
use crate::matrix::{ObjectiveSense, SparseModel, VariableType};
use crate::mps::validate_model;
use crate::solve_model::{Solution, SolveResult, Solver, TerminationStatus};

const INFINITY: f64 = 1e100;
const OPTIMAL: c_int = 2;

#[derive(Debug, Default)]
pub struct GurobiSolver {
    pub parameters: Table,
}

/// Wall-clock seconds spent in each stage of a Gurobi solve.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GurobiTimings {
    /// Loading the library, creating the environment and checking the license.
    pub environment: f64,
    /// Building the Gurobi arrays and passing the model to Gurobi.
    pub load: f64,
    /// `GRBoptimize`.
    pub optimize: f64,
    /// Reading primal and dual values back from Gurobi.
    pub extract: f64,
    /// Barrier iterations reported by Gurobi.
    pub barrier_iterations: i32,
}

/// Size of a model after it has been loaded into Gurobi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GurobiModelSize {
    pub variables: i32,
    pub constraints: i32,
    pub nonzeros: i64,
}

type Env = *mut c_void;
type Model = *mut c_void;

struct Api {
    emptyenv: unsafe extern "system" fn(*mut Env) -> c_int,
    startenv: unsafe extern "system" fn(Env) -> c_int,
    freeenv: unsafe extern "system" fn(Env),
    geterrormsg: unsafe extern "system" fn(Env) -> *const c_char,
    getparamtype: unsafe extern "system" fn(Env, *const c_char) -> c_int,
    setintparam: unsafe extern "system" fn(Env, *const c_char, c_int) -> c_int,
    setdblparam: unsafe extern "system" fn(Env, *const c_char, f64) -> c_int,
    setstrparam: unsafe extern "system" fn(Env, *const c_char, *const c_char) -> c_int,
    #[allow(clippy::type_complexity)]
    xloadmodel: unsafe extern "system" fn(
        Env,
        *mut Model,
        *const c_char,
        c_int,
        c_int,
        c_int,
        f64,
        *const f64,
        *const c_char,
        *const f64,
        *const usize,
        *const c_int,
        *const c_int,
        *const f64,
        *const f64,
        *const f64,
        *const c_char,
        *const *const c_char,
        *const *const c_char,
    ) -> c_int,
    optimize: unsafe extern "system" fn(Model) -> c_int,
    freemodel: unsafe extern "system" fn(Model) -> c_int,
    getenv: unsafe extern "system" fn(Model) -> Env,
    getintattr: unsafe extern "system" fn(Model, *const c_char, *mut c_int) -> c_int,
    getdblattr: unsafe extern "system" fn(Model, *const c_char, *mut f64) -> c_int,
    getdblattrarray:
        unsafe extern "system" fn(Model, *const c_char, c_int, c_int, *mut f64) -> c_int,
    version: unsafe extern "system" fn(*mut c_int, *mut c_int, *mut c_int),
}

fn search() -> LibrarySearch {
    let mut directories = Vec::new();
    if let Some(home) = std::env::var_os("GUROBI_HOME") {
        let home = PathBuf::from(home);
        directories.push(home.join(if cfg!(windows) { "bin" } else { "lib" }));
    }
    if cfg!(windows) {
        directories.extend(native::versioned_directories(
            Path::new("C:\\"),
            "gurobi",
            "win64\\bin",
        ));
    } else if cfg!(target_os = "macos") {
        directories.extend(native::versioned_directories(
            Path::new("/Library"),
            "gurobi",
            "macos_universal2/lib",
        ));
    } else {
        for platform in ["linux64/lib", "armlinux64/lib"] {
            directories.extend(native::versioned_directories(
                Path::new("/opt"),
                "gurobi",
                platform,
            ));
        }
    }
    LibrarySearch {
        solver: "Gurobi",
        override_variable: "TULIPA_GUROBI_LIBRARY",
        directories,
        file_version: |name| {
            let prefix = format!("{}gurobi", native::shared_library_prefix());
            let digits = native::numbered_file(name, &prefix, native::shared_library_extension())?;
            Some(vec![digits.parse().ok()?])
        },
    }
}

fn api() -> Result<(Api, PathBuf), Box<dyn Error>> {
    let path = find_library(&search())?;
    let library = load_library(&path)?;
    let api = Api {
        emptyenv: symbol(library, "GRBemptyenv")?,
        startenv: symbol(library, "GRBstartenv")?,
        freeenv: symbol(library, "GRBfreeenv")?,
        geterrormsg: symbol(library, "GRBgeterrormsg")?,
        getparamtype: symbol(library, "GRBgetparamtype")?,
        setintparam: symbol(library, "GRBsetintparam")?,
        setdblparam: symbol(library, "GRBsetdblparam")?,
        setstrparam: symbol(library, "GRBsetstrparam")?,
        xloadmodel: symbol(library, "GRBXloadmodel")?,
        optimize: symbol(library, "GRBoptimize")?,
        freemodel: symbol(library, "GRBfreemodel")?,
        getenv: symbol(library, "GRBgetenv")?,
        getintattr: symbol(library, "GRBgetintattr")?,
        getdblattr: symbol(library, "GRBgetdblattr")?,
        getdblattrarray: symbol(library, "GRBgetdblattrarray")?,
        version: symbol(library, "GRBversion")?,
    };
    Ok((api, path))
}

/// Locates the Gurobi library that `GurobiSolver` will use and reports its version.
pub fn library_info() -> Result<NativeLibraryInfo, Box<dyn Error>> {
    let (api, path) = api()?;
    let (mut major, mut minor, mut technical) = (0, 0, 0);
    unsafe { (api.version)(&mut major, &mut minor, &mut technical) };
    Ok(NativeLibraryInfo {
        path,
        version: format!("{major}.{minor}.{technical}"),
    })
}

struct Environment<'a> {
    api: &'a Api,
    env: Env,
}

impl Environment<'_> {
    fn check(&self, code: c_int) -> Result<(), Box<dyn Error>> {
        if code == 0 {
            return Ok(());
        }
        let message = unsafe { read_c_string((self.api.geterrormsg)(self.env)) };
        Err(failure(format!("Gurobi error {code}: {message}")))
    }
}

impl Drop for Environment<'_> {
    fn drop(&mut self) {
        if !self.env.is_null() {
            unsafe { (self.api.freeenv)(self.env) };
        }
    }
}

struct LoadedModel<'a> {
    api: &'a Api,
    model: Model,
}

impl LoadedModel<'_> {
    fn check(&self, code: c_int) -> Result<(), Box<dyn Error>> {
        if code == 0 {
            return Ok(());
        }
        let message =
            unsafe { read_c_string((self.api.geterrormsg)((self.api.getenv)(self.model))) };
        Err(failure(format!("Gurobi error {code}: {message}")))
    }

    fn int_attribute(&self, name: &str) -> Result<c_int, Box<dyn Error>> {
        let name = native::c_string(name)?;
        let mut value = 0;
        self.check(unsafe { (self.api.getintattr)(self.model, name.as_ptr(), &mut value) })?;
        Ok(value)
    }

    fn double_attribute(&self, name: &str) -> Result<f64, Box<dyn Error>> {
        let name = native::c_string(name)?;
        let mut value = 0.0;
        self.check(unsafe { (self.api.getdblattr)(self.model, name.as_ptr(), &mut value) })?;
        Ok(value)
    }

    fn double_array(&self, name: &str, length: usize) -> Result<Vec<f64>, Box<dyn Error>> {
        let mut values = vec![0.0; length];
        if length > 0 {
            let name = native::c_string(name)?;
            let length = native::int(length, "values")?;
            self.check(unsafe {
                (self.api.getdblattrarray)(
                    self.model,
                    name.as_ptr(),
                    0,
                    length,
                    values.as_mut_ptr(),
                )
            })?;
        }
        Ok(values)
    }
}

impl Drop for LoadedModel<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.freemodel)(self.model) };
    }
}

impl GurobiSolver {
    /// Load the model into a Gurobi environment without optimizing it. This
    /// checks the native connection and license, and reports the model size
    /// seen by Gurobi after ranged rows have been split.
    pub fn load_without_optimizing(
        &self,
        sparse: &SparseModel,
    ) -> Result<GurobiModelSize, Box<dyn Error>> {
        let (api, _) = api()?;
        let env = self.environment(&api)?;
        let (model, _) = load(&env, sparse)?;
        Ok(GurobiModelSize {
            variables: model.int_attribute("NumVars")?,
            constraints: model.int_attribute("NumConstrs")?,
            nonzeros: model.double_attribute("DNumNZs")? as i64,
        })
    }

    /// Solve the model and report how long each Gurobi stage took.
    pub fn solve_with_timings(
        &self,
        sparse: &SparseModel,
    ) -> Result<(SolveResult, GurobiTimings), Box<dyn Error>> {
        let mut timings = GurobiTimings::default();
        let started = Instant::now();
        let (api, _) = api()?;
        let env = self.environment(&api)?;
        timings.environment = started.elapsed().as_secs_f64();
        let started = Instant::now();
        let (model, row_mapping) = load(&env, sparse)?;
        timings.load = started.elapsed().as_secs_f64();
        let started = Instant::now();
        model.check(unsafe { (api.optimize)(model.model) })?;
        timings.optimize = started.elapsed().as_secs_f64();
        let started = Instant::now();
        timings.barrier_iterations = model.int_attribute("BarIterCount").unwrap_or(0);
        let result = extract(&model, sparse, &row_mapping)?;
        timings.extract = started.elapsed().as_secs_f64();
        Ok((result, timings))
    }

    fn environment<'a>(&self, api: &'a Api) -> Result<Environment<'a>, Box<dyn Error>> {
        let mut env = Environment {
            api,
            env: ptr::null_mut(),
        };
        let code = unsafe { (api.emptyenv)(&mut env.env) };
        env.check(code)?;
        for (name, value) in &self.parameters {
            let c_name = native::c_string(name)?;
            let code = match unsafe { (api.getparamtype)(env.env, c_name.as_ptr()) } {
                1 => {
                    let value = c_int::try_from(integer_parameter(name, value)?)
                        .map_err(|_| failure(format!("Gurobi option {name} is out of range")))?;
                    unsafe { (api.setintparam)(env.env, c_name.as_ptr(), value) }
                }
                2 => unsafe {
                    (api.setdblparam)(env.env, c_name.as_ptr(), float_parameter(name, value)?)
                },
                3 => {
                    let value = string_parameter(name, value)?;
                    unsafe { (api.setstrparam)(env.env, c_name.as_ptr(), value.as_ptr()) }
                }
                _ => return Err(failure(format!("unknown Gurobi parameter {name}"))),
            };
            env.check(code)?;
        }
        env.check(unsafe { (api.startenv)(env.env) })?;
        Ok(env)
    }
}

/// Gurobi rows that belong to each original row.
type RowMapping = Vec<Vec<usize>>;

/// Loads the model, splitting ranged rows into two inequalities. Returns the
/// Gurobi rows that belong to each original row (`RowMapping`).
fn load<'a>(
    env: &Environment<'a>,
    sparse: &SparseModel,
) -> Result<(LoadedModel<'a>, RowMapping), Box<dyn Error>> {
    validate_model(sparse)?;
    let bound = |value| native::bound(value, INFINITY, "Gurobi");
    let mut senses = Vec::new();
    let mut rhs = Vec::new();
    let mut row_mapping: Vec<Vec<usize>> = Vec::with_capacity(sparse.constraints.len());
    for row in &sparse.constraints {
        let mut ids = Vec::with_capacity(2);
        if row.lower == row.upper {
            ids.push(senses.len());
            senses.push(b'=' as c_char);
            rhs.push(bound(row.lower)?);
        } else {
            if row.lower.is_finite() {
                ids.push(senses.len());
                senses.push(b'>' as c_char);
                rhs.push(bound(row.lower)?);
            }
            if row.upper.is_finite() {
                ids.push(senses.len());
                senses.push(b'<' as c_char);
                rhs.push(bound(row.upper)?);
            }
        }
        row_mapping.push(ids);
    }
    let columns = sparse.variables.len();
    let mut starts = Vec::with_capacity(columns);
    let mut lengths = Vec::with_capacity(columns);
    let mut indices = Vec::with_capacity(sparse.row_indices.len());
    let mut values = Vec::with_capacity(sparse.values.len());
    for column in 0..columns {
        starts.push(indices.len());
        for offset in sparse.column_starts[column]..sparse.column_starts[column + 1] {
            for &row in &row_mapping[sparse.row_indices[offset]] {
                indices.push(native::int(row, "constraints")?);
                values.push(sparse.values[offset]);
            }
        }
        lengths.push(native::int(indices.len() - starts[column], "nonzeros")?);
    }
    let objective: Vec<_> = sparse.variables.iter().map(|v| v.objective).collect();
    let lower = sparse
        .variables
        .iter()
        .map(|v| bound(v.lower))
        .collect::<Result<Vec<_>, _>>()?;
    let upper = sparse
        .variables
        .iter()
        .map(|v| bound(v.upper))
        .collect::<Result<Vec<_>, _>>()?;
    let kinds: Vec<c_char> = sparse
        .variables
        .iter()
        .map(|v| match v.kind {
            VariableType::Continuous => b'C' as c_char,
            VariableType::Integer => b'I' as c_char,
        })
        .collect();
    let name = native::c_string("tulipa")?;
    let mut model = LoadedModel {
        api: env.api,
        model: ptr::null_mut(),
    };
    let code = unsafe {
        (env.api.xloadmodel)(
            env.env,
            &mut model.model,
            name.as_ptr(),
            native::int(columns, "variables")?,
            native::int(senses.len(), "constraints")?,
            match sparse.sense {
                ObjectiveSense::Minimize => 1,
                ObjectiveSense::Maximize => -1,
            },
            sparse.objective_constant,
            objective.as_ptr(),
            senses.as_ptr(),
            rhs.as_ptr(),
            starts.as_ptr(),
            lengths.as_ptr(),
            indices.as_ptr(),
            values.as_ptr(),
            lower.as_ptr(),
            upper.as_ptr(),
            kinds.as_ptr(),
            ptr::null(),
            ptr::null(),
        )
    };
    if model.model.is_null() {
        env.check(code)?;
        return Err(failure(format!(
            "Gurobi error {code}: model was not created"
        )));
    }
    model.check(code)?;
    Ok((model, row_mapping))
}

fn status_name(status: c_int) -> String {
    match status {
        1 => "Loaded",
        2 => "Optimal",
        3 => "Infeasible",
        4 => "InfOrUnbd",
        5 => "Unbounded",
        6 => "CutOff",
        7 => "IterationLimit",
        8 => "NodeLimit",
        9 => "TimeLimit",
        10 => "SolutionLimit",
        11 => "Interrupted",
        12 => "Numeric",
        13 => "SubOptimal",
        14 => "InProgress",
        15 => "UserObjLimit",
        16 => "WorkLimit",
        17 => "MemLimit",
        other => return format!("Status{other}"),
    }
    .to_owned()
}

impl Solver for GurobiSolver {
    fn solve(&self, sparse: &SparseModel) -> Result<SolveResult, Box<dyn Error>> {
        self.solve_with_timings(sparse).map(|(result, _)| result)
    }
}

fn extract(
    model: &LoadedModel,
    sparse: &SparseModel,
    row_mapping: &[Vec<usize>],
) -> Result<SolveResult, Box<dyn Error>> {
    let status = model.int_attribute("Status")?;
    let termination = match status {
        2 => TerminationStatus::Optimal,
        3 => TerminationStatus::Infeasible,
        5 => TerminationStatus::Unbounded,
        4 => TerminationStatus::InfeasibleOrUnbounded,
        7..=11 | 15..=17 => TerminationStatus::Limit,
        other => TerminationStatus::Other(status_name(other)),
    };
    let solution = if model.int_attribute("SolCount")? > 0 {
        let primal_columns = model.double_array("X", sparse.variables.len())?;
        let primal_rows = row_activity(sparse, &primal_columns);
        let (dual_columns, dual_rows) = if status == OPTIMAL && !has_integers(sparse) {
            let columns = model.double_array("RC", sparse.variables.len())?;
            let gurobi_rows = model.double_array("Pi", row_mapping.iter().map(Vec::len).sum())?;
            let rows = row_mapping
                .iter()
                .map(|mapping| mapping.iter().map(|&id| gurobi_rows[id]).sum())
                .collect();
            (Some(columns), Some(rows))
        } else {
            (None, None)
        };
        Some(Solution {
            objective: model.double_attribute("ObjVal")?,
            primal_columns,
            primal_rows,
            dual_columns,
            dual_rows,
        })
    } else {
        None
    };
    Ok(SolveResult {
        status: termination,
        solver_status: status_name(status),
        solution,
    })
}
