//! Runtime loading of commercial solver libraries. Nothing is linked at build
//! time, so one executable works with whichever solver version is installed.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use libloading::Library;
use toml::Value;

use crate::matrix::{SparseModel, VariableType};

#[derive(Debug)]
pub struct NativeSolverError(pub String);

impl fmt::Display for NativeSolverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for NativeSolverError {}

pub(crate) fn failure(message: impl Into<String>) -> Box<dyn Error> {
    Box::new(NativeSolverError(message.into()))
}

/// The solver library that was found and its reported version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeLibraryInfo {
    pub path: PathBuf,
    pub version: String,
}

pub(crate) struct LibrarySearch {
    pub solver: &'static str,
    /// Environment variable holding the full path of the library to use.
    pub override_variable: &'static str,
    /// Directories to search, most preferred first. The library search path
    /// (`PATH`, `LD_LIBRARY_PATH` or `DYLD_LIBRARY_PATH`) is searched after them.
    pub directories: Vec<PathBuf>,
    /// Returns a version key when a file name is this solver's library.
    pub file_version: fn(&str) -> Option<Vec<u32>>,
}

pub(crate) fn find_library(search: &LibrarySearch) -> Result<PathBuf, Box<dyn Error>> {
    if let Some(path) = env::var_os(search.override_variable) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(failure(format!(
                "{} is set to {}, which is not a file",
                search.override_variable,
                path.display()
            )))
        };
    }
    for directory in search.directories.iter().cloned().chain(library_path()) {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        let best = entries
            .flatten()
            .filter_map(|entry| {
                let version = (search.file_version)(entry.file_name().to_str()?)?;
                Some((version, entry.path()))
            })
            .max_by(|a, b| a.0.cmp(&b.0));
        if let Some((_, path)) = best {
            return Ok(path);
        }
    }
    Err(failure(format!(
        "could not find the {} library; install {} or set {} to the full path of its library",
        search.solver, search.solver, search.override_variable
    )))
}

fn library_path() -> Vec<PathBuf> {
    let variables: &[&str] = if cfg!(windows) {
        &["PATH"]
    } else if cfg!(target_os = "macos") {
        &["DYLD_LIBRARY_PATH", "DYLD_FALLBACK_LIBRARY_PATH"]
    } else {
        &["LD_LIBRARY_PATH"]
    };
    variables
        .iter()
        .filter_map(env::var_os)
        .flat_map(|value| env::split_paths(&value).collect::<Vec<_>>())
        .collect()
}

/// Subdirectories of `parent` whose names start with `prefix` (ignoring case),
/// newest version first, each joined with `suffix`.
pub(crate) fn versioned_directories(parent: &Path, prefix: &str, suffix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let prefix = prefix.to_ascii_lowercase();
    let mut found: Vec<(u64, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_ascii_lowercase();
            let rest = name.strip_prefix(&prefix)?;
            let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
            Some((digits.parse().unwrap_or(0), entry.path().join(suffix)))
        })
        .collect();
    found.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    found.into_iter().map(|(_, path)| path).collect()
}

/// Matches `<prefix><digits><extension>` and returns the digits.
pub(crate) fn numbered_file<'a>(name: &'a str, prefix: &str, extension: &str) -> Option<&'a str> {
    let digits = name.strip_prefix(prefix)?.strip_suffix(extension)?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

pub(crate) fn shared_library_extension() -> &'static str {
    if cfg!(windows) {
        ".dll"
    } else if cfg!(target_os = "macos") {
        ".dylib"
    } else {
        ".so"
    }
}

pub(crate) fn shared_library_prefix() -> &'static str {
    if cfg!(windows) {
        ""
    } else {
        "lib"
    }
}

/// Loads a library once per process. Solver libraries start worker threads and
/// keep global state, so they are never unloaded.
pub(crate) fn load_library(path: &Path) -> Result<&'static Library, Box<dyn Error>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, &'static Library>>> = OnceLock::new();
    let path = std::path::absolute(path)?;
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| failure("solver library cache is poisoned"))?;
    if let Some(library) = cache.get(&path) {
        return Ok(library);
    }
    let library = open(&path)
        .map_err(|error| failure(format!("could not load {}: {error}", path.display())))?;
    let library: &'static Library = Box::leak(Box::new(library));
    cache.insert(path, library);
    Ok(library)
}

#[cfg(windows)]
fn open(path: &Path) -> Result<Library, libloading::Error> {
    use libloading::os::windows::{Library as WindowsLibrary, LOAD_WITH_ALTERED_SEARCH_PATH};
    // Let the library find its companion DLLs in its own folder.
    unsafe { WindowsLibrary::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }.map(Into::into)
}

#[cfg(not(windows))]
fn open(path: &Path) -> Result<Library, libloading::Error> {
    unsafe { Library::new(path) }
}

/// Copies a function pointer out of a library that is never unloaded.
pub(crate) fn symbol<T: Copy>(library: &'static Library, name: &str) -> Result<T, Box<dyn Error>> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    unsafe { library.get::<T>(&bytes) }
        .map(|symbol| *symbol)
        .map_err(|_| {
            failure(format!(
                "{name} is missing from the solver library; the installed version is too old"
            ))
        })
}

pub(crate) fn c_string(value: &str) -> Result<CString, Box<dyn Error>> {
    CString::new(value).map_err(|_| failure(format!("{value:?} contains a NUL byte")))
}

/// Reads a NUL-terminated string from a buffer or pointer filled by a solver.
pub(crate) unsafe fn read_c_string(pointer: *const c_char) -> String {
    if pointer.is_null() {
        String::new()
    } else {
        CStr::from_ptr(pointer).to_string_lossy().trim().to_owned()
    }
}

/// Converts infinite bounds to the solver's infinity and rejects finite
/// values the solver would treat as infinite.
pub(crate) fn bound(value: f64, infinity: f64, solver: &str) -> Result<f64, Box<dyn Error>> {
    if value == f64::INFINITY {
        Ok(infinity)
    } else if value == f64::NEG_INFINITY {
        Ok(-infinity)
    } else if value.abs() >= infinity {
        Err(failure(format!(
            "finite bound {value} exceeds {solver} infinity"
        )))
    } else {
        Ok(value)
    }
}

pub(crate) fn int(value: usize, what: &str) -> Result<i32, Box<dyn Error>> {
    i32::try_from(value).map_err(|_| failure(format!("too many {what} for the solver interface")))
}

pub(crate) fn has_integers(sparse: &SparseModel) -> bool {
    sparse
        .variables
        .iter()
        .any(|variable| variable.kind == VariableType::Integer)
}

/// Row activities `A x`, computed from the column values.
pub(crate) fn row_activity(sparse: &SparseModel, columns: &[f64]) -> Vec<f64> {
    let mut rows = vec![0.0; sparse.constraints.len()];
    for (column, &value) in columns.iter().enumerate() {
        for offset in sparse.column_starts[column]..sparse.column_starts[column + 1] {
            rows[sparse.row_indices[offset]] += sparse.values[offset] * value;
        }
    }
    rows
}

/// Column-wise matrix with 32-bit starts (length `columns + 1`).
pub(crate) fn int_columns(sparse: &SparseModel) -> Result<(Vec<i32>, Vec<i32>), Box<dyn Error>> {
    let starts = sparse
        .column_starts
        .iter()
        .map(|&start| int(start, "nonzeros"))
        .collect::<Result<_, _>>()?;
    let rows = sparse
        .row_indices
        .iter()
        .map(|&row| int(row, "constraints"))
        .collect::<Result<_, _>>()?;
    Ok((starts, rows))
}

pub(crate) fn integer_parameter(name: &str, value: &Value) -> Result<i64, Box<dyn Error>> {
    match value {
        Value::Boolean(value) => Ok(i64::from(*value)),
        Value::Integer(value) => Ok(*value),
        _ => Err(failure(format!(
            "solver option {name} needs an integer value"
        ))),
    }
}

pub(crate) fn float_parameter(name: &str, value: &Value) -> Result<f64, Box<dyn Error>> {
    match value {
        Value::Float(value) => Ok(*value),
        Value::Integer(value) => Ok(*value as f64),
        _ => Err(failure(format!(
            "solver option {name} needs a numeric value"
        ))),
    }
}

pub(crate) fn string_parameter(name: &str, value: &Value) -> Result<CString, Box<dyn Error>> {
    match value {
        Value::String(value) => c_string(value),
        _ => Err(failure(format!(
            "solver option {name} needs a string value"
        ))),
    }
}
