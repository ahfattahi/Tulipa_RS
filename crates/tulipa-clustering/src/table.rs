//! A minimal column-oriented table used in place of Julia's `DataFrame`.

use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};

use crate::error::{Error, Result};

/// A single table value.
///
/// Equality follows Julia's `isequal` for the supported types: integers and
/// floats compare numerically (`2030 == 2030.0`), `NaN` equals `NaN` and
/// `Null` (Julia's `missing`) equals `Null`.
#[derive(Debug, Clone)]
pub enum Cell {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl Cell {
    /// Integer value if the cell is an integer (or an integral float).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Cell::Int(i) => Some(*i),
            Cell::Bool(b) => Some(i64::from(*b)),
            Cell::Float(f) if f.fract() == 0.0 && f.is_finite() && f.abs() < 9.0e18 => {
                Some(*f as i64)
            }
            _ => None,
        }
    }

    /// Floating point value if the cell is numeric.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Cell::Int(i) => Some(*i as f64),
            Cell::Float(f) => Some(*f),
            Cell::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    /// String value if the cell is text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Cell::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Cell::Null)
    }

    /// Integer representation used by DataFrames' integer-refpool grouping.
    fn grouping_integer(&self) -> Option<i64> {
        match self {
            Cell::Int(i) => Some(*i),
            Cell::Bool(b) => Some(i64::from(*b)),
            Cell::Float(f) => {
                if f.fract() == 0.0 && f.is_finite() && !(*f == 0.0 && f.is_sign_negative()) {
                    if f.abs() < 9.0e18 {
                        Some(*f as i64)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

impl PartialEq for Cell {
    fn eq(&self, other: &Self) -> bool {
        use Cell::*;
        match (self, other) {
            (Null, Null) => true,
            (Text(a), Text(b)) => a == b,
            (Bool(a), Bool(b)) => a == b,
            (Int(a), Int(b)) => a == b,
            (Float(a), Float(b)) => (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits(),
            (Int(a), Float(b)) | (Float(b), Int(a)) => {
                (*a as f64) == *b && b.to_bits() != (-0.0f64).to_bits()
            }
            (Bool(a), Int(b)) | (Int(b), Bool(a)) => i64::from(*a) == *b,
            (Bool(a), Float(b)) | (Float(b), Bool(a)) => {
                (if *a { 1.0 } else { 0.0 }) == *b && b.to_bits() != (-0.0f64).to_bits()
            }
            _ => false,
        }
    }
}

impl Eq for Cell {}

impl Hash for Cell {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Cell::Null => 0u8.hash(state),
            Cell::Text(s) => {
                1u8.hash(state);
                s.hash(state);
            }
            Cell::Bool(_) | Cell::Int(_) | Cell::Float(_) => match self.as_i64() {
                Some(i) => {
                    2u8.hash(state);
                    i.hash(state);
                }
                None => {
                    3u8.hash(state);
                    let f = self.as_f64().unwrap_or(f64::NAN);
                    if f.is_nan() {
                        u64::MAX.hash(state);
                    } else {
                        f.to_bits().hash(state);
                    }
                }
            },
        }
    }
}

impl fmt::Display for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cell::Null => write!(f, "missing"),
            Cell::Bool(b) => write!(f, "{b}"),
            Cell::Int(i) => write!(f, "{i}"),
            Cell::Float(x) => {
                if x.is_finite() && x.fract() == 0.0 && x.abs() < 1e16 {
                    write!(f, "{x:.1}")
                } else {
                    write!(f, "{x}")
                }
            }
            Cell::Text(s) => write!(f, "{s}"),
        }
    }
}

impl From<i64> for Cell {
    fn from(v: i64) -> Self {
        Cell::Int(v)
    }
}
impl From<i32> for Cell {
    fn from(v: i32) -> Self {
        Cell::Int(i64::from(v))
    }
}
impl From<usize> for Cell {
    fn from(v: usize) -> Self {
        Cell::Int(v as i64)
    }
}
impl From<f64> for Cell {
    fn from(v: f64) -> Self {
        Cell::Float(v)
    }
}
impl From<bool> for Cell {
    fn from(v: bool) -> Self {
        Cell::Bool(v)
    }
}
impl From<&str> for Cell {
    fn from(v: &str) -> Self {
        Cell::Text(v.to_string())
    }
}
impl From<String> for Cell {
    fn from(v: String) -> Self {
        Cell::Text(v)
    }
}
impl<T: Into<Cell>> From<Option<T>> for Cell {
    fn from(v: Option<T>) -> Self {
        v.map_or(Cell::Null, Into::into)
    }
}

/// Column-oriented table (the Rust stand-in for a Julia `DataFrame`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataTable {
    names: Vec<String>,
    columns: Vec<Vec<Cell>>,
}

impl DataTable {
    /// Creates an empty table without columns.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a table from `(name, values)` pairs.
    pub fn from_columns<S, I>(columns: I) -> Result<Self>
    where
        S: Into<String>,
        I: IntoIterator<Item = (S, Vec<Cell>)>,
    {
        let mut table = DataTable::new();
        for (name, values) in columns {
            table.push_column(name, values)?;
        }
        Ok(table)
    }

    /// Appends a column at the end.
    pub fn push_column(&mut self, name: impl Into<String>, values: Vec<Cell>) -> Result<()> {
        let name = name.into();
        if self.column_index(&name).is_some() {
            return Err(Error::Argument(format!("Duplicate column name :{name}")));
        }
        if !self.columns.is_empty() && values.len() != self.nrows() {
            return Err(Error::Argument(format!(
                "New column :{name} must have length {}, got {}",
                self.nrows(),
                values.len()
            )));
        }
        self.names.push(name);
        self.columns.push(values);
        Ok(())
    }

    /// Inserts a column at `position` (0-based).
    pub fn insert_column(
        &mut self,
        position: usize,
        name: impl Into<String>,
        values: Vec<Cell>,
    ) -> Result<()> {
        self.push_column(name, values)?;
        let name = self.names.pop().expect("column was pushed");
        let col = self.columns.pop().expect("column was pushed");
        self.names.insert(position, name);
        self.columns.insert(position, col);
        Ok(())
    }

    /// Replaces the values of an existing column or appends a new one.
    pub fn set_column(&mut self, name: &str, values: Vec<Cell>) -> Result<()> {
        match self.column_index(name) {
            Some(i) => {
                if self.columns.len() > 1 && values.len() != self.nrows() {
                    return Err(Error::Argument(format!(
                        "New column :{name} must have length {}, got {}",
                        self.nrows(),
                        values.len()
                    )));
                }
                self.columns[i] = values;
                Ok(())
            }
            None => self.push_column(name, values),
        }
    }

    /// Removes a column if present and returns its values.
    pub fn remove_column(&mut self, name: &str) -> Option<Vec<Cell>> {
        let i = self.column_index(name)?;
        self.names.remove(i);
        Some(self.columns.remove(i))
    }

    /// Renames a column.
    pub fn rename_column(&mut self, from: &str, to: &str) -> Result<()> {
        let i = self
            .column_index(from)
            .ok_or_else(|| Error::Argument(format!("Column :{from} not found")))?;
        self.names[i] = to.to_string();
        Ok(())
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn has_column(&self, name: &str) -> bool {
        self.column_index(name).is_some()
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    pub fn column(&self, name: &str) -> Option<&[Cell]> {
        self.column_index(name).map(|i| self.columns[i].as_slice())
    }

    pub fn column_mut(&mut self, name: &str) -> Option<&mut Vec<Cell>> {
        let i = self.column_index(name)?;
        Some(&mut self.columns[i])
    }

    pub fn column_at(&self, i: usize) -> &[Cell] {
        &self.columns[i]
    }

    pub fn nrows(&self) -> usize {
        self.columns.first().map_or(0, Vec::len)
    }

    pub fn ncols(&self) -> usize {
        self.columns.len()
    }

    /// Same as Julia's `isempty(df)`: true if there are no rows or no columns.
    pub fn is_empty(&self) -> bool {
        self.nrows() == 0 || self.ncols() == 0
    }

    /// Values of row `i` in column order.
    pub fn row(&self, i: usize) -> Vec<Cell> {
        self.columns.iter().map(|c| c[i].clone()).collect()
    }

    /// Values of row `i` restricted to the given columns.
    pub fn row_values(&self, i: usize, columns: &[usize]) -> Vec<Cell> {
        columns
            .iter()
            .map(|&c| self.columns[c][i].clone())
            .collect()
    }

    /// New table with the given rows (0-based indices, in that order).
    pub fn take_rows(&self, rows: &[usize]) -> DataTable {
        DataTable {
            names: self.names.clone(),
            columns: self
                .columns
                .iter()
                .map(|c| rows.iter().map(|&r| c[r].clone()).collect())
                .collect(),
        }
    }

    /// New table with the rows where `mask` is true.
    pub fn filter_rows(&self, mask: &[bool]) -> DataTable {
        let rows: Vec<usize> = (0..self.nrows()).filter(|&r| mask[r]).collect();
        self.take_rows(&rows)
    }

    /// New table with the given columns (in that order).
    pub fn select(&self, names: &[&str]) -> Result<DataTable> {
        let mut out = DataTable::new();
        for n in names {
            let col = self
                .column(n)
                .ok_or_else(|| Error::Argument(format!("Column :{n} not found")))?;
            out.push_column(*n, col.to_vec())?;
        }
        Ok(out)
    }

    /// Reorders columns so that `front` comes first (others keep their order).
    pub fn move_to_front(&mut self, front: &[String]) {
        let mut order: Vec<usize> = front.iter().filter_map(|n| self.column_index(n)).collect();
        for i in 0..self.ncols() {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        self.names = order.iter().map(|&i| self.names[i].clone()).collect();
        let mut cols: Vec<Option<Vec<Cell>>> = self.columns.drain(..).map(Some).collect();
        self.columns = order
            .iter()
            .map(|&i| cols[i].take().expect("unique index"))
            .collect();
    }

    /// Appends the rows of `other`, matching columns by name (like `append!`).
    pub fn append(&mut self, other: &DataTable) -> Result<()> {
        if self.ncols() == 0 {
            *self = other.clone();
            return Ok(());
        }
        if other.ncols() != self.ncols() {
            return Err(Error::Argument(
                "Number of columns of data frames to append do not match".to_string(),
            ));
        }
        for (i, name) in self.names.iter().enumerate() {
            let col = other.column(name).ok_or_else(|| {
                Error::Argument(format!(
                    "Column names :{name} were found in only some of the data frames"
                ))
            })?;
            self.columns[i].extend_from_slice(col);
        }
        Ok(())
    }
}

/// A group of rows sharing the same values in the grouping columns.
#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub key: Vec<Cell>,
    pub rows: Vec<usize>,
}

/// Groups rows of `table` by `columns`, reproducing the group order of
/// `DataFrames.groupby(df, cols)` (with the default `sort = nothing`):
///
/// * if all grouping columns are integer-like and their value ranges are small
///   compared to the number of rows, groups are sorted (missing last);
/// * otherwise groups are in order of first appearance.
pub(crate) fn group_rows(table: &DataTable, columns: &[String]) -> Result<Vec<Group>> {
    let n = table.nrows();
    if columns.is_empty() {
        if n == 0 {
            return Ok(vec![]);
        }
        return Ok(vec![Group {
            key: vec![],
            rows: (0..n).collect(),
        }]);
    }
    let idx: Vec<usize> = columns
        .iter()
        .map(|c| {
            table.column_index(c).ok_or_else(|| {
                Error::Argument(format!("column name :{c} not found in the data frame"))
            })
        })
        .collect::<Result<_>>()?;

    let mut map: HashMap<Vec<Cell>, usize> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    for r in 0..n {
        let key = table.row_values(r, &idx);
        match map.get(&key) {
            Some(&g) => groups[g].rows.push(r),
            None => {
                map.insert(key.clone(), groups.len());
                groups.push(Group { key, rows: vec![r] });
            }
        }
    }

    if uses_integer_refpools(table, &idx) {
        groups.sort_by(|a, b| {
            for (x, y) in a.key.iter().zip(&b.key) {
                let ord = match (x.grouping_integer(), y.grouping_integer()) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            std::cmp::Ordering::Equal
        });
    }
    Ok(groups)
}

/// Whether DataFrames would use its integer-refpool (sorted) grouping path.
/// Columns are assumed to allow `missing` (as columns read from DuckDB do).
fn uses_integer_refpools(table: &DataTable, idx: &[usize]) -> bool {
    let n = table.nrows() as i128;
    let mut product: i128 = 1;
    for &c in idx {
        let mut min = i64::MAX;
        let mut max = i64::MIN;
        let mut any = false;
        for v in table.column_at(c) {
            if v.is_null() {
                continue;
            }
            match v.grouping_integer() {
                Some(i) => {
                    any = true;
                    min = min.min(i);
                    max = max.max(i);
                }
                None => return false,
            }
        }
        if !any {
            return false;
        }
        let ngroups = i128::from(max) - i128::from(min) + 1;
        if ngroups + 1 > 2 * n {
            return false;
        }
        product = product.saturating_mul(ngroups + 1);
    }
    product <= 2 * n
}
