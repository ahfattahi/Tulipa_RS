//! Port of `src/profiles-table-layout.jl` of TulipaClustering.jl 0.5.3 (`ProfilesTableLayout`).

use std::path::Path;

use crate::error::{Error, Result};

/// Describes the column names of a long-format profiles table.
///
/// Defaults (same as Julia):
/// `value = "value"`, `timestep = "timestep"`, `period = "period"`,
/// `profile_name = "profile_name"`, `year = "year"`, `scenario = "scenario"`,
/// `cols_to_groupby = [year]`, `cols_to_crossby = []`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilesTableLayout {
    pub value: String,
    pub timestep: String,
    pub period: String,
    pub profile_name: String,
    pub year: String,
    pub scenario: String,
    pub cols_to_groupby: Vec<String>,
    pub cols_to_crossby: Vec<String>,
}

impl Default for ProfilesTableLayout {
    fn default() -> Self {
        ProfilesTableLayoutBuilder::default().build()
    }
}

impl ProfilesTableLayout {
    /// Starts a builder with all defaults.
    pub fn builder() -> ProfilesTableLayoutBuilder {
        ProfilesTableLayoutBuilder::default()
    }

    /// Reads a layout from a TOML file (equivalent of `ProfilesTableLayout(path)`).
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::builder_from_file(path)?.build())
    }

    /// Builder pre-filled from a TOML file; explicit builder calls take precedence
    /// (equivalent of `ProfilesTableLayout(path; kwargs...)`).
    pub fn builder_from_file(path: impl AsRef<Path>) -> Result<ProfilesTableLayoutBuilder> {
        let path = path.as_ref();
        let path_str = path.to_string_lossy();
        if path_str.is_empty() {
            return Err(Error::Argument(
                "Argument cannot be an empty string".to_string(),
            ));
        }
        if !path.is_file() {
            return Err(Error::Argument(format!(
                "Path '{path_str}' does not contain a file"
            )));
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Argument(format!("Could not read '{path_str}': {e}")))?;
        let table: toml::Table = text
            .parse()
            .map_err(|e| Error::Argument(format!("Could not parse '{path_str}': {e}")))?;
        let mut builder = Self::builder();
        for (key, value) in table {
            let as_string = || -> Result<String> {
                value.as_str().map(str::to_string).ok_or_else(|| {
                    Error::Argument(format!("Layout field '{key}' must be a string"))
                })
            };
            let as_list = || -> Result<Vec<String>> {
                value
                    .as_array()
                    .and_then(|a| {
                        a.iter()
                            .map(|v| v.as_str().map(str::to_string))
                            .collect::<Option<Vec<_>>>()
                    })
                    .ok_or_else(|| {
                        Error::Argument(format!("Layout field '{key}' must be an array of strings"))
                    })
            };
            builder = match key.as_str() {
                "value" => builder.value(as_string()?),
                "timestep" => builder.timestep(as_string()?),
                "period" => builder.period(as_string()?),
                "profile_name" => builder.profile_name(as_string()?),
                "year" => builder.year(as_string()?),
                "scenario" => builder.scenario(as_string()?),
                "cols_to_groupby" => builder.cols_to_groupby(as_list()?),
                "cols_to_crossby" => builder.cols_to_crossby(as_list()?),
                other => {
                    return Err(Error::Argument(format!(
                        "Unknown ProfilesTableLayout field '{other}'"
                    )))
                }
            };
        }
        Ok(builder)
    }

    /// Values of all fields, as used by layout validation.
    pub(crate) fn field_values(&self) -> Vec<&str> {
        vec![
            &self.value,
            &self.timestep,
            &self.period,
            &self.profile_name,
            &self.year,
            &self.scenario,
        ]
    }
}

/// Builder for [`ProfilesTableLayout`]. Unset `cols_to_groupby` defaults to
/// `[year]` using the (possibly customised) year column, like Julia's `@kwdef`.
#[derive(Debug, Clone, Default)]
pub struct ProfilesTableLayoutBuilder {
    value: Option<String>,
    timestep: Option<String>,
    period: Option<String>,
    profile_name: Option<String>,
    year: Option<String>,
    scenario: Option<String>,
    cols_to_groupby: Option<Vec<String>>,
    cols_to_crossby: Option<Vec<String>>,
}

macro_rules! setter {
    ($name:ident) => {
        pub fn $name(mut self, v: impl Into<String>) -> Self {
            self.$name = Some(v.into());
            self
        }
    };
}

impl ProfilesTableLayoutBuilder {
    setter!(value);
    setter!(timestep);
    setter!(period);
    setter!(profile_name);
    setter!(year);
    setter!(scenario);

    pub fn cols_to_groupby<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.cols_to_groupby = Some(cols.into_iter().map(Into::into).collect());
        self
    }

    pub fn cols_to_crossby<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.cols_to_crossby = Some(cols.into_iter().map(Into::into).collect());
        self
    }

    pub fn build(self) -> ProfilesTableLayout {
        let year = self.year.unwrap_or_else(|| "year".to_string());
        ProfilesTableLayout {
            value: self.value.unwrap_or_else(|| "value".to_string()),
            timestep: self.timestep.unwrap_or_else(|| "timestep".to_string()),
            period: self.period.unwrap_or_else(|| "period".to_string()),
            profile_name: self
                .profile_name
                .unwrap_or_else(|| "profile_name".to_string()),
            scenario: self.scenario.unwrap_or_else(|| "scenario".to_string()),
            cols_to_groupby: self.cols_to_groupby.unwrap_or_else(|| vec![year.clone()]),
            cols_to_crossby: self.cols_to_crossby.unwrap_or_default(),
            year,
        }
    }
}
