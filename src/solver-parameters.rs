use std::fmt;
use std::fs;
use std::path::Path;

use toml::{Table, Value};

pub fn default_parameters(optimizer: &str) -> Table {
    let mut parameters = Table::new();
    match optimizer {
        "HiGHS" => {
            parameters.insert("output_flag".into(), Value::Boolean(false));
        }
        "Cbc" => {
            parameters.insert("logLevel".into(), Value::Integer(0));
        }
        "GLPK" => {
            parameters.insert("msg_lev".into(), Value::Integer(0));
        }
        _ => {}
    }
    parameters
}

#[derive(Debug)]
pub enum ReadParametersError {
    Io(std::io::Error),
    Parse(toml::de::Error),
}

impl fmt::Display for ReadParametersError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not read solver parameters: {error}"),
            Self::Parse(error) => write!(f, "could not parse solver parameters as TOML: {error}"),
        }
    }
}

impl std::error::Error for ReadParametersError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Parse(error) => Some(error),
        }
    }
}

pub fn read_parameters_from_file(path: impl AsRef<Path>) -> Result<Table, ReadParametersError> {
    let contents = fs::read_to_string(path).map_err(ReadParametersError::Io)?;
    toml::from_str(&contents).map_err(ReadParametersError::Parse)
}
