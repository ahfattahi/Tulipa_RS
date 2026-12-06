use std::fmt;

/// Errors raised by the clustering routines.
///
/// The variants mirror the Julia exception types thrown by TulipaClustering.jl
/// (`DomainError`, `ArgumentError`, `DataValidationException`, `AssertionError`);
/// the contained messages are identical to the Julia messages.
#[derive(Debug)]
pub enum Error {
    /// Equivalent of Julia's `DomainError`.
    Domain(String),
    /// Equivalent of Julia's `ArgumentError`.
    Argument(String),
    /// Equivalent of `TulipaClustering.DataValidationException`.
    DataValidation(Vec<String>),
    /// Equivalent of Julia's `AssertionError`.
    Assertion(String),
    /// Error coming from DuckDB.
    DuckDb(duckdb::Error),
}

impl Error {
    /// The message of the error (for data validation errors, the full report).
    pub fn message(&self) -> String {
        match self {
            Error::Domain(m) | Error::Argument(m) | Error::Assertion(m) => m.clone(),
            Error::DataValidation(_) => self.to_string(),
            Error::DuckDb(e) => e.to_string(),
        }
    }

    /// Error messages of a [`Error::DataValidation`] error (empty otherwise).
    pub fn error_messages(&self) -> &[String] {
        match self {
            Error::DataValidation(m) => m,
            _ => &[],
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Domain(m) => write!(f, "DomainError: {m}"),
            Error::Argument(m) => write!(f, "ArgumentError: {m}"),
            Error::Assertion(m) => write!(f, "AssertionError: {m}"),
            Error::DataValidation(messages) => {
                write!(
                    f,
                    "DataValidationException: The following issues were found in the data:"
                )?;
                for m in messages {
                    write!(f, "\n- {m}")?;
                }
                Ok(())
            }
            Error::DuckDb(e) => write!(f, "DuckDB error: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::DuckDb(e) => Some(e),
            _ => None,
        }
    }
}

impl From<duckdb::Error> for Error {
    fn from(e: duckdb::Error) -> Self {
        Error::DuckDb(e)
    }
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;
