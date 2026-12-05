use std::io::{self, Write};

use crate::matrix::{ObjectiveSense, SparseModel, VariableType};

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(crate) fn validate_model(model: &SparseModel) -> io::Result<()> {
    let columns = model.variables.len();
    let rows = model.constraints.len();
    if model.column_starts.len() != columns + 1
        || model.column_starts.first() != Some(&0)
        || model.column_starts.last() != Some(&model.values.len())
        || model.row_indices.len() != model.values.len()
        || model.column_starts.windows(2).any(|w| w[0] > w[1])
        || !model.objective_constant.is_finite()
    {
        return Err(invalid("invalid sparse model structure"));
    }
    for (column, variable) in model.variables.iter().enumerate() {
        if variable.lower.is_nan()
            || variable.upper.is_nan()
            || variable.lower > variable.upper
            || variable.lower == f64::INFINITY
            || variable.upper == f64::NEG_INFINITY
            || !variable.objective.is_finite()
        {
            return Err(invalid("invalid variable bounds or objective"));
        }
        let start = model.column_starts[column];
        let end = model.column_starts[column + 1];
        if end > model.values.len()
            || model.row_indices[start..end].iter().any(|&r| r >= rows)
            || model.row_indices[start..end]
                .windows(2)
                .any(|w| w[0] >= w[1])
            || model.values[start..end]
                .iter()
                .any(|value| !value.is_finite())
        {
            return Err(invalid("invalid sparse column"));
        }
    }
    for constraint in &model.constraints {
        if constraint.lower.is_nan()
            || constraint.upper.is_nan()
            || constraint.lower > constraint.upper
            || constraint.lower == f64::INFINITY
            || constraint.upper == f64::NEG_INFINITY
            || (constraint.lower.is_finite()
                && constraint.upper.is_finite()
                && !(constraint.upper - constraint.lower).is_finite())
        {
            return Err(invalid("invalid constraint bounds or range"));
        }
    }

    Ok(())
}

pub fn write_mps(model: &SparseModel, mut out: impl Write) -> io::Result<()> {
    validate_model(model)?;
    writeln!(out, "NAME TULIPA")?;
    writeln!(out, "OBJSENSE")?;
    writeln!(
        out,
        " {}",
        match model.sense {
            ObjectiveSense::Minimize => "MIN",
            ObjectiveSense::Maximize => "MAX",
        }
    )?;
    writeln!(out, "ROWS\n N OBJ")?;
    for (row, constraint) in model.constraints.iter().enumerate() {
        let kind = if constraint.lower == constraint.upper {
            "E"
        } else if constraint.upper.is_finite() {
            "L"
        } else if constraint.lower.is_finite() {
            "G"
        } else {
            "N"
        };
        writeln!(out, " {kind} R{row}")?;
    }
    writeln!(out, "COLUMNS")?;
    let mut integer = false;
    let mut marker = 0;
    for (column, variable) in model.variables.iter().enumerate() {
        let next_integer = variable.kind == VariableType::Integer;
        if next_integer != integer {
            let directive = if next_integer { "INTORG" } else { "INTEND" };
            writeln!(out, " MARK{marker} 'MARKER' '{directive}'")?;
            marker += 1;
            integer = next_integer;
        }
        writeln!(out, " X{column} OBJ {:.17e}", variable.objective)?;
        for offset in model.column_starts[column]..model.column_starts[column + 1] {
            writeln!(
                out,
                " X{column} R{} {:.17e}",
                model.row_indices[offset], model.values[offset]
            )?;
        }
    }
    if integer {
        writeln!(out, " MARK{marker} 'MARKER' 'INTEND'")?;
    }
    writeln!(out, "RHS")?;
    if model.objective_constant != 0.0 {
        writeln!(out, " RHS1 OBJ {:.17e}", -model.objective_constant)?;
    }
    for (row, constraint) in model.constraints.iter().enumerate() {
        let rhs = if constraint.upper.is_finite() {
            constraint.upper
        } else {
            constraint.lower
        };
        if rhs.is_finite() {
            writeln!(out, " RHS1 R{row} {rhs:.17e}")?;
        }
    }
    if model
        .constraints
        .iter()
        .any(|row| row.lower.is_finite() && row.upper.is_finite() && row.lower != row.upper)
    {
        writeln!(out, "RANGES")?;
        for (row, constraint) in model.constraints.iter().enumerate() {
            if constraint.lower.is_finite()
                && constraint.upper.is_finite()
                && constraint.lower != constraint.upper
            {
                writeln!(
                    out,
                    " RNG1 R{row} {:.17e}",
                    constraint.upper - constraint.lower
                )?;
            }
        }
    }
    writeln!(out, "BOUNDS")?;
    for (column, variable) in model.variables.iter().enumerate() {
        if variable.lower == f64::NEG_INFINITY && variable.upper == f64::INFINITY {
            writeln!(out, " FR BND1 X{column}")?;
        } else if variable.lower == variable.upper {
            writeln!(out, " FX BND1 X{column} {:.17e}", variable.lower)?;
        } else {
            if variable.lower == f64::NEG_INFINITY {
                writeln!(out, " MI BND1 X{column}")?;
            } else {
                writeln!(out, " LO BND1 X{column} {:.17e}", variable.lower)?;
            }
            if variable.upper == f64::INFINITY {
                writeln!(out, " PL BND1 X{column}")?;
            } else {
                writeln!(out, " UP BND1 X{column} {:.17e}", variable.upper)?;
            }
        }
    }
    writeln!(out, "ENDATA")
}
