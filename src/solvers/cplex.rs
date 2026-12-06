//! CPLEX backend. The CPLEX library is loaded at run time, so any installed
//! CPLEX version from 12.6 onward works without rebuilding.
#![allow(unsafe_code)]

use std::error::Error;
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;

use toml::Table;

use super::native::{
    self, failure, find_library, float_parameter, has_integers, integer_parameter, load_library,
    read_c_string, row_activity, string_parameter, symbol, LibrarySearch, NativeLibraryInfo,
};
use crate::matrix::{ObjectiveSense, SparseModel, VariableType};
use crate::mps::validate_model;
use crate::solve_model::{Solution, SolveResult, Solver, TerminationStatus};

const INFINITY: f64 = 1e20;
const STAT_OPTIMAL: c_int = 1;

#[derive(Debug, Default)]
pub struct CplexSolver {
    /// CPLEX parameters by name (for example `CPXPARAM_Threads` or
    /// `CPX_PARAM_THREADS`) or by parameter number.
    pub parameters: Table,
}

type Env = *mut c_void;
type Lp = *mut c_void;

struct Api {
    open: unsafe extern "system" fn(*mut c_int) -> Env,
    close: unsafe extern "system" fn(*mut Env) -> c_int,
    version: unsafe extern "system" fn(Env) -> *const c_char,
    geterrorstring: unsafe extern "system" fn(Env, c_int, *mut c_char) -> *const c_char,
    getstatstring: unsafe extern "system" fn(Env, c_int, *mut c_char) -> *const c_char,
    getparamnum: unsafe extern "system" fn(Env, *const c_char, *mut c_int) -> c_int,
    getparamtype: unsafe extern "system" fn(Env, c_int, *mut c_int) -> c_int,
    setintparam: unsafe extern "system" fn(Env, c_int, c_int) -> c_int,
    setlongparam: unsafe extern "system" fn(Env, c_int, i64) -> c_int,
    setdblparam: unsafe extern "system" fn(Env, c_int, f64) -> c_int,
    setstrparam: unsafe extern "system" fn(Env, c_int, *const c_char) -> c_int,
    createprob: unsafe extern "system" fn(Env, *mut c_int, *const c_char) -> Lp,
    freeprob: unsafe extern "system" fn(Env, *mut Lp) -> c_int,
    #[allow(clippy::type_complexity)]
    copylp: unsafe extern "system" fn(
        Env,
        Lp,
        c_int,
        c_int,
        c_int,
        *const f64,
        *const f64,
        *const c_char,
        *const c_int,
        *const c_int,
        *const c_int,
        *const f64,
        *const f64,
        *const f64,
        *const f64,
    ) -> c_int,
    copyctype: unsafe extern "system" fn(Env, Lp, *const c_char) -> c_int,
    lpopt: unsafe extern "system" fn(Env, Lp) -> c_int,
    mipopt: unsafe extern "system" fn(Env, Lp) -> c_int,
    getstat: unsafe extern "system" fn(Env, Lp) -> c_int,
    solninfo:
        unsafe extern "system" fn(Env, Lp, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int,
    getobjval: unsafe extern "system" fn(Env, Lp, *mut f64) -> c_int,
    getx: unsafe extern "system" fn(Env, Lp, *mut f64, c_int, c_int) -> c_int,
    getpi: unsafe extern "system" fn(Env, Lp, *mut f64, c_int, c_int) -> c_int,
    getdj: unsafe extern "system" fn(Env, Lp, *mut f64, c_int, c_int) -> c_int,
}

fn platform_directories() -> &'static [&'static str] {
    if cfg!(windows) {
        &["x64_win64"]
    } else if cfg!(target_os = "macos") {
        &["arm64_osx", "x86-64_osx"]
    } else {
        &["x86-64_linux", "arm64_linux", "ppc64le_linux"]
    }
}

fn search() -> LibrarySearch {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("CPLEX_HOME") {
        roots.push(home.into());
    }
    // The CPLEX installer sets CPLEX_STUDIO_DIR<version> for each installation.
    let mut studios: Vec<(u64, PathBuf)> = std::env::vars_os()
        .filter_map(|(name, value)| {
            let version = name.to_str()?.strip_prefix("CPLEX_STUDIO_DIR")?;
            Some((version.parse().unwrap_or(0), PathBuf::from(value)))
        })
        .collect();
    studios.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    roots.extend(studios.into_iter().map(|(_, path)| path));
    let parent = if cfg!(windows) {
        "C:\\Program Files\\IBM\\ILOG"
    } else if cfg!(target_os = "macos") {
        "/Applications"
    } else {
        "/opt/ibm/ILOG"
    };
    roots.extend(native::versioned_directories(
        Path::new(parent),
        "CPLEX_Studio",
        "",
    ));
    let mut directories = Vec::new();
    for root in roots {
        for platform in platform_directories() {
            directories.push(root.join("cplex").join("bin").join(platform));
            directories.push(root.join("bin").join(platform));
        }
    }
    LibrarySearch {
        solver: "CPLEX",
        override_variable: "TULIPA_CPLEX_LIBRARY",
        directories,
        file_version: |name| {
            let prefix = format!("{}cplex", native::shared_library_prefix());
            let digits = native::numbered_file(name, &prefix, native::shared_library_extension())?;
            version_key(digits)
        },
    }
}

/// CPLEX library names encode the version as `1263` (12.6.3), `12100`
/// (12.10.0) or `2211` (22.1.1).
fn version_key(digits: &str) -> Option<Vec<u32>> {
    if digits.len() < 3 {
        return None;
    }
    let (major, rest) = digits.split_at(2);
    let (minor, fix) = if major == "12" && rest.len() == 3 {
        rest.split_at(2)
    } else {
        rest.split_at(1)
    };
    Some(vec![
        major.parse().ok()?,
        minor.parse().ok()?,
        fix.parse().unwrap_or(0),
    ])
}

fn api() -> Result<(Api, PathBuf), Box<dyn Error>> {
    let path = find_library(&search())?;
    let library = load_library(&path)?;
    let api = Api {
        open: symbol(library, "CPXopenCPLEX")?,
        close: symbol(library, "CPXcloseCPLEX")?,
        version: symbol(library, "CPXversion")?,
        geterrorstring: symbol(library, "CPXgeterrorstring")?,
        getstatstring: symbol(library, "CPXgetstatstring")?,
        getparamnum: symbol(library, "CPXgetparamnum")?,
        getparamtype: symbol(library, "CPXgetparamtype")?,
        setintparam: symbol(library, "CPXsetintparam")?,
        setlongparam: symbol(library, "CPXsetlongparam")?,
        setdblparam: symbol(library, "CPXsetdblparam")?,
        setstrparam: symbol(library, "CPXsetstrparam")?,
        createprob: symbol(library, "CPXcreateprob")?,
        freeprob: symbol(library, "CPXfreeprob")?,
        copylp: symbol(library, "CPXcopylp")?,
        copyctype: symbol(library, "CPXcopyctype")?,
        lpopt: symbol(library, "CPXlpopt")?,
        mipopt: symbol(library, "CPXmipopt")?,
        getstat: symbol(library, "CPXgetstat")?,
        solninfo: symbol(library, "CPXsolninfo")?,
        getobjval: symbol(library, "CPXgetobjval")?,
        getx: symbol(library, "CPXgetx")?,
        getpi: symbol(library, "CPXgetpi")?,
        getdj: symbol(library, "CPXgetdj")?,
    };
    Ok((api, path))
}

/// Locates the CPLEX library that `CplexSolver` will use and reports its version.
pub fn library_info() -> Result<NativeLibraryInfo, Box<dyn Error>> {
    let (api, path) = api()?;
    let env = Environment::open(&api)?;
    let version = unsafe { read_c_string((api.version)(env.env)) };
    Ok(NativeLibraryInfo { path, version })
}

struct Environment<'a> {
    api: &'a Api,
    env: Env,
    lp: Lp,
}

impl<'a> Environment<'a> {
    fn open(api: &'a Api) -> Result<Self, Box<dyn Error>> {
        let mut status = 0;
        let env = unsafe { (api.open)(&mut status) };
        let environment = Self {
            api,
            env,
            lp: ptr::null_mut(),
        };
        if env.is_null() || status != 0 {
            environment.check(status)?;
            return Err(failure("CPLEX could not be started"));
        }
        Ok(environment)
    }

    fn check(&self, code: c_int) -> Result<(), Box<dyn Error>> {
        if code == 0 {
            return Ok(());
        }
        let mut buffer = [0 as c_char; 1024];
        let message = unsafe {
            read_c_string((self.api.geterrorstring)(
                self.env,
                code,
                buffer.as_mut_ptr(),
            ))
        };
        Err(failure(if message.is_empty() {
            format!("CPLEX error {code}")
        } else {
            message
        }))
    }

    fn set_parameter(&self, name: &str, value: &toml::Value) -> Result<(), Box<dyn Error>> {
        let number = match name.parse::<c_int>() {
            Ok(number) => number,
            Err(_) => {
                let c_name = native::c_string(name)?;
                let mut number = 0;
                if unsafe { (self.api.getparamnum)(self.env, c_name.as_ptr(), &mut number) } != 0 {
                    return Err(failure(format!("unknown CPLEX parameter {name}")));
                }
                number
            }
        };
        let mut kind = 0;
        if unsafe { (self.api.getparamtype)(self.env, number, &mut kind) } != 0 {
            return Err(failure(format!("unknown CPLEX parameter {name}")));
        }
        let code = match kind {
            1 => {
                let value = c_int::try_from(integer_parameter(name, value)?)
                    .map_err(|_| failure(format!("CPLEX option {name} is out of range")))?;
                unsafe { (self.api.setintparam)(self.env, number, value) }
            }
            2 => unsafe { (self.api.setdblparam)(self.env, number, float_parameter(name, value)?) },
            3 => {
                let value = string_parameter(name, value)?;
                unsafe { (self.api.setstrparam)(self.env, number, value.as_ptr()) }
            }
            4 => unsafe {
                (self.api.setlongparam)(self.env, number, integer_parameter(name, value)?)
            },
            _ => return Err(failure(format!("unsupported CPLEX parameter {name}"))),
        };
        self.check(code)
    }

    fn values(
        &self,
        getter: unsafe extern "system" fn(Env, Lp, *mut f64, c_int, c_int) -> c_int,
        length: usize,
    ) -> Result<Vec<f64>, Box<dyn Error>> {
        let mut values = vec![0.0; length];
        if length > 0 {
            let end = native::int(length - 1, "values")?;
            self.check(unsafe { getter(self.env, self.lp, values.as_mut_ptr(), 0, end) })?;
        }
        Ok(values)
    }
}

impl Drop for Environment<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.lp.is_null() {
                (self.api.freeprob)(self.env, &mut self.lp);
            }
            if !self.env.is_null() {
                (self.api.close)(&mut self.env);
            }
        }
    }
}

fn load(env: &mut Environment, sparse: &SparseModel) -> Result<(), Box<dyn Error>> {
    validate_model(sparse)?;
    let bound = |value| native::bound(value, INFINITY, "CPLEX");
    let rows = sparse.constraints.len();
    let mut senses = Vec::with_capacity(rows);
    let mut rhs = Vec::with_capacity(rows);
    let mut ranges = Vec::with_capacity(rows);
    for row in &sparse.constraints {
        let (sense, value, range) = match (row.lower.is_finite(), row.upper.is_finite()) {
            _ if row.lower == row.upper => (b'E', bound(row.lower)?, 0.0),
            (true, true) => (b'R', bound(row.lower)?, row.upper - row.lower),
            (true, false) => (b'G', bound(row.lower)?, 0.0),
            (false, true) => (b'L', bound(row.upper)?, 0.0),
            (false, false) => (b'L', INFINITY, 0.0),
        };
        senses.push(sense as c_char);
        rhs.push(value);
        ranges.push(range);
    }
    let (starts, indices) = native::int_columns(sparse)?;
    let lengths: Vec<c_int> = starts.windows(2).map(|w| w[1] - w[0]).collect();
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
    let name = native::c_string("tulipa")?;
    let mut status = 0;
    env.lp = unsafe { (env.api.createprob)(env.env, &mut status, name.as_ptr()) };
    if env.lp.is_null() {
        env.check(status)?;
        return Err(failure("CPLEX could not create the problem"));
    }
    env.check(unsafe {
        (env.api.copylp)(
            env.env,
            env.lp,
            native::int(sparse.variables.len(), "variables")?,
            native::int(rows, "constraints")?,
            match sparse.sense {
                ObjectiveSense::Minimize => 1,
                ObjectiveSense::Maximize => -1,
            },
            objective.as_ptr(),
            rhs.as_ptr(),
            senses.as_ptr(),
            starts.as_ptr(),
            lengths.as_ptr(),
            indices.as_ptr(),
            sparse.values.as_ptr(),
            lower.as_ptr(),
            upper.as_ptr(),
            ranges.as_ptr(),
        )
    })?;
    if has_integers(sparse) {
        let kinds: Vec<c_char> = sparse
            .variables
            .iter()
            .map(|v| match v.kind {
                VariableType::Continuous => b'C' as c_char,
                VariableType::Integer => b'I' as c_char,
            })
            .collect();
        env.check(unsafe { (env.api.copyctype)(env.env, env.lp, kinds.as_ptr()) })?;
    }
    Ok(())
}

impl Solver for CplexSolver {
    fn solve(&self, sparse: &SparseModel) -> Result<SolveResult, Box<dyn Error>> {
        let (api, _) = api()?;
        let mut env = Environment::open(&api)?;
        for (name, value) in &self.parameters {
            env.set_parameter(name, value)?;
        }
        load(&mut env, sparse)?;
        let mip = has_integers(sparse);
        env.check(unsafe {
            if mip {
                (api.mipopt)(env.env, env.lp)
            } else {
                (api.lpopt)(env.env, env.lp)
            }
        })?;
        let status = unsafe { (api.getstat)(env.env, env.lp) };
        let mut buffer = [0 as c_char; 512];
        let mut solver_status =
            unsafe { read_c_string((api.getstatstring)(env.env, status, buffer.as_mut_ptr())) };
        if solver_status.is_empty() {
            solver_status = format!("status {status}");
        }
        let termination = match status {
            1 | 101 | 102 => TerminationStatus::Optimal,
            3 | 103 => TerminationStatus::Infeasible,
            2 | 118 => TerminationStatus::Unbounded,
            4 | 119 => TerminationStatus::InfeasibleOrUnbounded,
            10..=13 | 25 | 104..=108 | 111..=114 | 131 | 132 => TerminationStatus::Limit,
            _ => TerminationStatus::Other(solver_status.clone()),
        };
        let (mut method, mut kind, mut primal_feasible, mut dual_feasible) = (0, 0, 0, 0);
        env.check(unsafe {
            (api.solninfo)(
                env.env,
                env.lp,
                &mut method,
                &mut kind,
                &mut primal_feasible,
                &mut dual_feasible,
            )
        })?;
        let solution = if kind != 0 && primal_feasible != 0 {
            let primal_columns = env.values(api.getx, sparse.variables.len())?;
            let primal_rows = row_activity(sparse, &primal_columns);
            // Duals exist for basic (1) and nonbasic barrier (2) LP solutions.
            let duals = !mip && status == STAT_OPTIMAL && (kind == 1 || kind == 2);
            let (dual_columns, dual_rows) = if duals {
                (
                    Some(env.values(api.getdj, sparse.variables.len())?),
                    Some(env.values(api.getpi, sparse.constraints.len())?),
                )
            } else {
                (None, None)
            };
            let mut objective = 0.0;
            env.check(unsafe { (api.getobjval)(env.env, env.lp, &mut objective) })?;
            Some(Solution {
                objective: objective + sparse.objective_constant,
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
            solver_status,
            solution,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::version_key;

    #[test]
    fn orders_library_versions() {
        let mut names = ["1263", "12100", "1290", "2010", "2211", "2220"];
        names.sort_by_key(|name| version_key(name));
        assert_eq!(names, ["1263", "1290", "12100", "2010", "2211", "2220"]);
    }
}
