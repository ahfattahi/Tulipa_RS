//! FICO Xpress backend. The Xpress library is loaded at run time, so any
//! installed Xpress version from 8.4 onward works without rebuilding.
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
/// XPRSinit returns this when it starts with a community licence.
const COMMUNITY_LICENSE: c_int = 32;

#[derive(Debug, Default)]
pub struct XpressSolver {
    /// Xpress controls by name, for example `THREADS` or `DEFAULTALG`.
    pub parameters: Table,
}

type Prob = *mut c_void;

struct Api {
    init: unsafe extern "system" fn(*const c_char) -> c_int,
    free: unsafe extern "system" fn() -> c_int,
    getlicerrmsg: unsafe extern "system" fn(*mut c_char, c_int) -> c_int,
    getversion: unsafe extern "system" fn(*mut c_char) -> c_int,
    createprob: unsafe extern "system" fn(*mut Prob) -> c_int,
    destroyprob: unsafe extern "system" fn(Prob) -> c_int,
    getlasterror: unsafe extern "system" fn(Prob, *mut c_char) -> c_int,
    getcontrolinfo: unsafe extern "system" fn(Prob, *const c_char, *mut c_int, *mut c_int) -> c_int,
    getattribinfo: unsafe extern "system" fn(Prob, *const c_char, *mut c_int, *mut c_int) -> c_int,
    setintcontrol: unsafe extern "system" fn(Prob, c_int, c_int) -> c_int,
    setintcontrol64: unsafe extern "system" fn(Prob, c_int, i64) -> c_int,
    setdblcontrol: unsafe extern "system" fn(Prob, c_int, f64) -> c_int,
    setstrcontrol: unsafe extern "system" fn(Prob, c_int, *const c_char) -> c_int,
    #[allow(clippy::type_complexity)]
    loadlp: unsafe extern "system" fn(
        Prob,
        *const c_char,
        c_int,
        c_int,
        *const c_char,
        *const f64,
        *const f64,
        *const f64,
        *const c_int,
        *const c_int,
        *const c_int,
        *const f64,
        *const f64,
        *const f64,
    ) -> c_int,
    chgcoltype: unsafe extern "system" fn(Prob, c_int, *const c_int, *const c_char) -> c_int,
    chgobjsense: unsafe extern "system" fn(Prob, c_int) -> c_int,
    lpoptimize: unsafe extern "system" fn(Prob, *const c_char) -> c_int,
    mipoptimize: unsafe extern "system" fn(Prob, *const c_char) -> c_int,
    getintattrib: unsafe extern "system" fn(Prob, c_int, *mut c_int) -> c_int,
    getdblattrib: unsafe extern "system" fn(Prob, c_int, *mut f64) -> c_int,
    getlpsol: unsafe extern "system" fn(Prob, *mut f64, *mut f64, *mut f64, *mut f64) -> c_int,
    getmipsol: unsafe extern "system" fn(Prob, *mut f64, *mut f64) -> c_int,
}

fn search() -> LibrarySearch {
    let subdirectory = if cfg!(windows) { "bin" } else { "lib" };
    let mut directories = Vec::new();
    if let Some(home) = std::env::var_os("XPRESSDIR") {
        directories.push(PathBuf::from(home).join(subdirectory));
    }
    let defaults: &[&str] = if cfg!(windows) {
        &[
            "C:\\xpressmp",
            "C:\\FICO\\xpressmp",
            "C:\\Program Files\\FICO Xpress\\xpressmp",
        ]
    } else if cfg!(target_os = "macos") {
        &["/Applications/FICO Xpress/xpressmp", "/opt/xpressmp"]
    } else {
        &["/opt/xpressmp", "/opt/fico/xpressmp"]
    };
    directories.extend(
        defaults
            .iter()
            .map(|root| Path::new(root).join(subdirectory)),
    );
    LibrarySearch {
        solver: "Xpress",
        override_variable: "TULIPA_XPRESS_LIBRARY",
        directories,
        file_version: |name| {
            let expected = format!(
                "{}xprs{}",
                native::shared_library_prefix(),
                native::shared_library_extension()
            );
            (name == expected).then(Vec::new)
        },
    }
}

fn api() -> Result<(Api, PathBuf), Box<dyn Error>> {
    let path = find_library(&search())?;
    let library = load_library(&path)?;
    let api = Api {
        init: symbol(library, "XPRSinit")?,
        free: symbol(library, "XPRSfree")?,
        getlicerrmsg: symbol(library, "XPRSgetlicerrmsg")?,
        getversion: symbol(library, "XPRSgetversion")?,
        createprob: symbol(library, "XPRScreateprob")?,
        destroyprob: symbol(library, "XPRSdestroyprob")?,
        getlasterror: symbol(library, "XPRSgetlasterror")?,
        getcontrolinfo: symbol(library, "XPRSgetcontrolinfo")?,
        getattribinfo: symbol(library, "XPRSgetattribinfo")?,
        setintcontrol: symbol(library, "XPRSsetintcontrol")?,
        setintcontrol64: symbol(library, "XPRSsetintcontrol64")?,
        setdblcontrol: symbol(library, "XPRSsetdblcontrol")?,
        setstrcontrol: symbol(library, "XPRSsetstrcontrol")?,
        loadlp: symbol(library, "XPRSloadlp")?,
        chgcoltype: symbol(library, "XPRSchgcoltype")?,
        chgobjsense: symbol(library, "XPRSchgobjsense")?,
        lpoptimize: symbol(library, "XPRSlpoptimize")?,
        mipoptimize: symbol(library, "XPRSmipoptimize")?,
        getintattrib: symbol(library, "XPRSgetintattrib")?,
        getdblattrib: symbol(library, "XPRSgetdblattrib")?,
        getlpsol: symbol(library, "XPRSgetlpsol")?,
        getmipsol: symbol(library, "XPRSgetmipsol")?,
    };
    Ok((api, path))
}

/// Locates the Xpress library that `XpressSolver` will use and reports its version.
pub fn library_info() -> Result<NativeLibraryInfo, Box<dyn Error>> {
    let (api, path) = api()?;
    let _session = Session::start(&api, &path)?;
    let mut buffer = [0 as c_char; 64];
    unsafe { (api.getversion)(buffer.as_mut_ptr()) };
    let version = unsafe { read_c_string(buffer.as_ptr()) };
    Ok(NativeLibraryInfo { path, version })
}

/// An initialized Xpress library. Xpress counts XPRSinit calls, so every
/// successful start is paired with XPRSfree.
struct Session<'a> {
    api: &'a Api,
}

impl<'a> Session<'a> {
    fn start(api: &'a Api, library: &Path) -> Result<Self, Box<dyn Error>> {
        let started = |code: c_int| code == 0 || code == COMMUNITY_LICENSE;
        if started(unsafe { (api.init)(ptr::null()) }) {
            return Ok(Self { api });
        }
        // Fall back to a licence file installed next to the library.
        if let Some(directory) = library.parent() {
            for file in ["xpauth.xpr", "community-xpauth.xpr"] {
                let candidate = directory.join(file);
                if !candidate.is_file() {
                    continue;
                }
                let candidate = native::c_string(&candidate.to_string_lossy())?;
                if started(unsafe { (api.init)(candidate.as_ptr()) }) {
                    return Ok(Self { api });
                }
            }
        }
        let mut buffer = [0 as c_char; 512];
        unsafe { (api.getlicerrmsg)(buffer.as_mut_ptr(), buffer.len() as c_int) };
        let message = unsafe { read_c_string(buffer.as_ptr()) };
        Err(failure(format!("Xpress licence error: {message}")))
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.free)() };
    }
}

struct Problem<'a> {
    api: &'a Api,
    prob: Prob,
}

impl<'a> Problem<'a> {
    fn create(api: &'a Api) -> Result<Self, Box<dyn Error>> {
        let mut prob = ptr::null_mut();
        let code = unsafe { (api.createprob)(&mut prob) };
        let problem = Self { api, prob };
        if code != 0 || prob.is_null() {
            return Err(failure(format!(
                "Xpress could not create a problem (error {code})"
            )));
        }
        Ok(problem)
    }

    fn check(&self, code: c_int) -> Result<(), Box<dyn Error>> {
        if code == 0 {
            return Ok(());
        }
        let mut buffer = [0 as c_char; 512];
        unsafe { (self.api.getlasterror)(self.prob, buffer.as_mut_ptr()) };
        let message = unsafe { read_c_string(buffer.as_ptr()) };
        Err(failure(format!("Xpress error {code}: {message}")))
    }

    fn set_control(&self, name: &str, value: &toml::Value) -> Result<(), Box<dyn Error>> {
        let c_name = native::c_string(name)?;
        let (mut id, mut kind) = (0, 0);
        let code =
            unsafe { (self.api.getcontrolinfo)(self.prob, c_name.as_ptr(), &mut id, &mut kind) };
        let code = match (code, kind) {
            (0, 1) => {
                let value = c_int::try_from(integer_parameter(name, value)?)
                    .map_err(|_| failure(format!("Xpress control {name} is out of range")))?;
                unsafe { (self.api.setintcontrol)(self.prob, id, value) }
            }
            (0, 2) => unsafe {
                (self.api.setintcontrol64)(self.prob, id, integer_parameter(name, value)?)
            },
            (0, 3) => unsafe {
                (self.api.setdblcontrol)(self.prob, id, float_parameter(name, value)?)
            },
            (0, 4) => {
                let value = string_parameter(name, value)?;
                unsafe { (self.api.setstrcontrol)(self.prob, id, value.as_ptr()) }
            }
            _ => return Err(failure(format!("unknown Xpress control {name}"))),
        };
        self.check(code)
    }

    fn attribute_id(&self, name: &str) -> Result<c_int, Box<dyn Error>> {
        let c_name = native::c_string(name)?;
        let (mut id, mut kind) = (0, 0);
        let code =
            unsafe { (self.api.getattribinfo)(self.prob, c_name.as_ptr(), &mut id, &mut kind) };
        if code != 0 || kind == 0 {
            return Err(failure(format!("unknown Xpress attribute {name}")));
        }
        Ok(id)
    }

    fn int_attribute(&self, name: &str) -> Result<c_int, Box<dyn Error>> {
        let id = self.attribute_id(name)?;
        let mut value = 0;
        self.check(unsafe { (self.api.getintattrib)(self.prob, id, &mut value) })?;
        Ok(value)
    }

    fn double_attribute(&self, name: &str) -> Result<f64, Box<dyn Error>> {
        let id = self.attribute_id(name)?;
        let mut value = 0.0;
        self.check(unsafe { (self.api.getdblattrib)(self.prob, id, &mut value) })?;
        Ok(value)
    }
}

impl Drop for Problem<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.destroyprob)(self.prob) };
    }
}

fn load(problem: &Problem, sparse: &SparseModel) -> Result<(), Box<dyn Error>> {
    validate_model(sparse)?;
    let bound = |value| native::bound(value, INFINITY, "Xpress");
    let rows = sparse.constraints.len();
    let mut kinds = Vec::with_capacity(rows);
    let mut rhs = Vec::with_capacity(rows);
    let mut ranges = Vec::with_capacity(rows);
    for row in &sparse.constraints {
        // Xpress ranged rows are `rhs - range <= a x <= rhs`.
        let (kind, value, range) = match (row.lower.is_finite(), row.upper.is_finite()) {
            _ if row.lower == row.upper => (b'E', bound(row.lower)?, 0.0),
            (true, true) => (b'R', bound(row.upper)?, row.upper - row.lower),
            (true, false) => (b'G', bound(row.lower)?, 0.0),
            (false, true) => (b'L', bound(row.upper)?, 0.0),
            (false, false) => (b'N', 0.0, 0.0),
        };
        kinds.push(kind as c_char);
        rhs.push(value);
        ranges.push(range);
    }
    let (starts, indices) = native::int_columns(sparse)?;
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
    problem.check(unsafe {
        (problem.api.loadlp)(
            problem.prob,
            name.as_ptr(),
            native::int(sparse.variables.len(), "variables")?,
            native::int(rows, "constraints")?,
            kinds.as_ptr(),
            rhs.as_ptr(),
            ranges.as_ptr(),
            objective.as_ptr(),
            starts.as_ptr(),
            ptr::null(),
            indices.as_ptr(),
            sparse.values.as_ptr(),
            lower.as_ptr(),
            upper.as_ptr(),
        )
    })?;
    let integers: Vec<c_int> = sparse
        .variables
        .iter()
        .enumerate()
        .filter(|(_, v)| v.kind == VariableType::Integer)
        .map(|(column, _)| native::int(column, "variables"))
        .collect::<Result<_, _>>()?;
    if !integers.is_empty() {
        let types = vec![b'I' as c_char; integers.len()];
        problem.check(unsafe {
            (problem.api.chgcoltype)(
                problem.prob,
                native::int(integers.len(), "variables")?,
                integers.as_ptr(),
                types.as_ptr(),
            )
        })?;
    }
    problem.check(unsafe {
        (problem.api.chgobjsense)(
            problem.prob,
            match sparse.sense {
                ObjectiveSense::Minimize => 1,
                ObjectiveSense::Maximize => -1,
            },
        )
    })
}

fn lp_status_name(status: c_int) -> String {
    match status {
        0 => "LP unstarted",
        1 => "LP optimal",
        2 => "LP infeasible",
        3 => "LP cutoff",
        4 => "LP unfinished",
        5 => "LP unbounded",
        6 => "LP cutoff in dual",
        7 => "LP unsolved",
        8 => "LP nonconvex",
        other => return format!("LP status {other}"),
    }
    .to_owned()
}

fn mip_status_name(status: c_int) -> String {
    match status {
        0 => "MIP not loaded",
        1 => "MIP LP not optimal",
        2 => "MIP LP optimal",
        3 => "MIP no solution found",
        4 => "MIP solution",
        5 => "MIP infeasible",
        6 => "MIP optimal",
        7 => "MIP unbounded",
        other => return format!("MIP status {other}"),
    }
    .to_owned()
}

fn lp_termination(status: c_int) -> TerminationStatus {
    match status {
        1 => TerminationStatus::Optimal,
        2 => TerminationStatus::Infeasible,
        5 => TerminationStatus::Unbounded,
        3 | 4 | 6 => TerminationStatus::Limit,
        other => TerminationStatus::Other(lp_status_name(other)),
    }
}

impl Solver for XpressSolver {
    fn solve(&self, sparse: &SparseModel) -> Result<SolveResult, Box<dyn Error>> {
        let (api, path) = api()?;
        let _session = Session::start(&api, &path)?;
        let problem = Problem::create(&api)?;
        for (name, value) in &self.parameters {
            problem.set_control(name, value)?;
        }
        load(&problem, sparse)?;
        let flags = native::c_string("")?;
        let columns = sparse.variables.len();
        if has_integers(sparse) {
            problem.check(unsafe { (api.mipoptimize)(problem.prob, flags.as_ptr()) })?;
            let status = problem.int_attribute("MIPSTATUS")?;
            let termination = match status {
                6 => TerminationStatus::Optimal,
                5 => TerminationStatus::Infeasible,
                7 => TerminationStatus::Unbounded,
                3 | 4 => TerminationStatus::Limit,
                // The root LP did not solve, so report why.
                1 => lp_termination(problem.int_attribute("LPSTATUS")?),
                other => TerminationStatus::Other(mip_status_name(other)),
            };
            let solution = if status == 4 || status == 6 {
                let mut primal_columns = vec![0.0; columns];
                problem.check(unsafe {
                    (api.getmipsol)(problem.prob, primal_columns.as_mut_ptr(), ptr::null_mut())
                })?;
                Some(Solution {
                    objective: problem.double_attribute("MIPOBJVAL")? + sparse.objective_constant,
                    primal_rows: row_activity(sparse, &primal_columns),
                    primal_columns,
                    dual_columns: None,
                    dual_rows: None,
                })
            } else {
                None
            };
            return Ok(SolveResult {
                status: termination,
                solver_status: mip_status_name(status),
                solution,
            });
        }
        problem.check(unsafe { (api.lpoptimize)(problem.prob, flags.as_ptr()) })?;
        let status = problem.int_attribute("LPSTATUS")?;
        let solution = if status == 1 {
            let mut primal_columns = vec![0.0; columns];
            let mut dual_columns = vec![0.0; columns];
            let mut dual_rows = vec![0.0; sparse.constraints.len()];
            problem.check(unsafe {
                (api.getlpsol)(
                    problem.prob,
                    primal_columns.as_mut_ptr(),
                    ptr::null_mut(),
                    dual_rows.as_mut_ptr(),
                    dual_columns.as_mut_ptr(),
                )
            })?;
            Some(Solution {
                objective: problem.double_attribute("LPOBJVAL")? + sparse.objective_constant,
                primal_rows: row_activity(sparse, &primal_columns),
                primal_columns,
                dual_columns: Some(dual_columns),
                dual_rows: Some(dual_rows),
            })
        } else {
            None
        };
        Ok(SolveResult {
            status: lp_termination(status),
            solver_status: lp_status_name(status),
            solution,
        })
    }
}
