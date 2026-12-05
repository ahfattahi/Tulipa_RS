use std::{io, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowLog {
    None,
    Minimal,
    Detailed,
}

impl FromStr for ShowLog {
    type Err = io::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "none" => Ok(Self::None),
            "minimal" => Ok(Self::Minimal),
            "detailed" => Ok(Self::Detailed),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Unsupported show_log value `{value}`. Use one of none, minimal, detailed."
                ),
            )),
        }
    }
}

pub fn log_minimal(level: ShowLog, message: impl std::fmt::Display) {
    if level != ShowLog::None {
        eprintln!("{message}");
    }
}

pub fn log_detailed(level: ShowLog, message: impl std::fmt::Display) {
    if level == ShowLog::Detailed {
        eprintln!("{message}");
    }
}
