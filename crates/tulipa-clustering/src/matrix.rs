//! Dense column-major matrices and the representative-period weight matrix.

/// Dense column-major `f64` matrix (columns are periods, like in Julia).
#[derive(Debug, Clone, PartialEq)]
pub struct Matrix {
    nrows: usize,
    ncols: usize,
    data: Vec<f64>,
}

impl Matrix {
    pub fn zeros(nrows: usize, ncols: usize) -> Self {
        Matrix {
            nrows,
            ncols,
            data: vec![0.0; nrows * ncols],
        }
    }

    /// Builds a matrix from column-major data.
    ///
    /// # Panics
    /// Panics if `data.len() != nrows * ncols`.
    pub fn from_col_major(nrows: usize, ncols: usize, data: Vec<f64>) -> Self {
        assert_eq!(data.len(), nrows * ncols, "dimension mismatch");
        Matrix { nrows, ncols, data }
    }

    /// Builds a matrix from a list of rows.
    ///
    /// # Panics
    /// Panics if the rows have different lengths.
    pub fn from_rows(rows: &[Vec<f64>]) -> Self {
        let nrows = rows.len();
        let ncols = rows.first().map_or(0, Vec::len);
        let mut m = Matrix::zeros(nrows, ncols);
        for (i, r) in rows.iter().enumerate() {
            assert_eq!(r.len(), ncols, "rows must have equal length");
            for (j, v) in r.iter().enumerate() {
                m.set(i, j, *v);
            }
        }
        m
    }

    /// Builds a matrix from a list of columns.
    pub fn from_columns(columns: &[Vec<f64>]) -> Self {
        let ncols = columns.len();
        let nrows = columns.first().map_or(0, Vec::len);
        let mut data = Vec::with_capacity(nrows * ncols);
        for c in columns {
            assert_eq!(c.len(), nrows, "columns must have equal length");
            data.extend_from_slice(c);
        }
        Matrix { nrows, ncols, data }
    }

    pub fn nrows(&self) -> usize {
        self.nrows
    }
    pub fn ncols(&self) -> usize {
        self.ncols
    }
    pub fn get(&self, i: usize, j: usize) -> f64 {
        self.data[j * self.nrows + i]
    }
    pub fn set(&mut self, i: usize, j: usize, v: f64) {
        self.data[j * self.nrows + i] = v;
    }
    pub fn col(&self, j: usize) -> &[f64] {
        &self.data[j * self.nrows..(j + 1) * self.nrows]
    }
    pub fn col_mut(&mut self, j: usize) -> &mut [f64] {
        &mut self.data[j * self.nrows..(j + 1) * self.nrows]
    }
    pub fn as_slice(&self) -> &[f64] {
        &self.data
    }

    /// Row `i` as a vector.
    pub fn row(&self, i: usize) -> Vec<f64> {
        (0..self.ncols).map(|j| self.get(i, j)).collect()
    }

    /// New matrix with the given (0-based) columns.
    pub fn select_columns(&self, cols: &[usize]) -> Matrix {
        let mut data = Vec::with_capacity(self.nrows * cols.len());
        for &c in cols {
            data.extend_from_slice(self.col(c));
        }
        Matrix {
            nrows: self.nrows,
            ncols: cols.len(),
            data,
        }
    }

    /// `self * x`.
    pub(crate) fn mul_vec(&self, x: &[f64]) -> Vec<f64> {
        let mut out = vec![0.0; self.nrows];
        for (j, xj) in x.iter().enumerate() {
            for (o, a) in out.iter_mut().zip(self.col(j)) {
                *o += a * xj;
            }
        }
        out
    }

    /// `selfᵀ * y`.
    pub(crate) fn tmul_vec(&self, y: &[f64]) -> Vec<f64> {
        (0..self.ncols)
            .map(|j| self.col(j).iter().zip(y).map(|(a, b)| a * b).sum())
            .collect()
    }

    /// Row-wise mean (`vec(mean(matrix; dims = 2))`).
    pub(crate) fn row_means(&self) -> Vec<f64> {
        let mut out = vec![0.0; self.nrows];
        for j in 0..self.ncols {
            for (o, a) in out.iter_mut().zip(self.col(j)) {
                *o += a;
            }
        }
        let n = self.ncols as f64;
        out.iter_mut().for_each(|v| *v /= n);
        out
    }
}

/// Weight matrix of size `(periods × representative periods)`.
///
/// Mimics Julia's `SparseMatrixCSC{Float64}` semantics that matter for the
/// output: entries that were ever assigned through a sparse row assignment stay
/// *stored* even when their value becomes `0.0`, and such explicit zeros are
/// written to `rep_periods_mapping`. A dense matrix (`sparse = false`) only
/// reports its nonzero entries, like `sparse(dense_matrix)`.
#[derive(Debug, Clone, PartialEq)]
pub struct WeightMatrix {
    nrows: usize,
    ncols: usize,
    values: Vec<f64>,
    stored: Vec<bool>,
    sparse: bool,
}

impl WeightMatrix {
    /// `spzeros(nrows, ncols)`.
    pub fn sparse_zeros(nrows: usize, ncols: usize) -> Self {
        WeightMatrix {
            nrows,
            ncols,
            values: vec![0.0; nrows * ncols],
            stored: vec![false; nrows * ncols],
            sparse: true,
        }
    }

    /// A dense weight matrix (Julia `Matrix{Float64}`).
    pub fn dense(matrix: &Matrix) -> Self {
        WeightMatrix {
            nrows: matrix.nrows(),
            ncols: matrix.ncols(),
            values: matrix.as_slice().to_vec(),
            stored: vec![true; matrix.nrows() * matrix.ncols()],
            sparse: false,
        }
    }

    pub fn nrows(&self) -> usize {
        self.nrows
    }
    pub fn ncols(&self) -> usize {
        self.ncols
    }
    pub fn is_sparse(&self) -> bool {
        self.sparse
    }
    pub fn get(&self, i: usize, j: usize) -> f64 {
        self.values[j * self.nrows + i]
    }

    /// Scalar assignment `W[i, j] = v` (0-based).
    pub fn set(&mut self, i: usize, j: usize, v: f64) {
        let k = j * self.nrows + i;
        if self.sparse && !self.stored[k] && v == 0.0 {
            return;
        }
        self.values[k] = v;
        self.stored[k] = true;
    }

    /// Row assignment `W[i, 1:length(x)] = sparse(x)` (0-based row).
    pub fn set_row_prefix(&mut self, i: usize, x: &[f64]) {
        for (j, v) in x.iter().enumerate() {
            let k = j * self.nrows + i;
            self.values[k] = *v;
            if *v != 0.0 {
                self.stored[k] = true;
            }
        }
    }

    /// Whether the entry is structurally stored (always true for nonzeros).
    pub fn is_stored(&self, i: usize, j: usize) -> bool {
        let k = j * self.nrows + i;
        if self.sparse {
            self.stored[k]
        } else {
            self.values[k] != 0.0
        }
    }

    /// Stored entries as `(row, column, value)` (0-based), sorted by row then column
    /// (`findnz` followed by `sort!(..., [:period, :rep_period])`).
    pub fn entries(&self) -> Vec<(usize, usize, f64)> {
        let mut out = Vec::new();
        for i in 0..self.nrows {
            for j in 0..self.ncols {
                if self.is_stored(i, j) {
                    out.push((i, j, self.get(i, j)));
                }
            }
        }
        out
    }

    /// Dense copy of the values.
    pub fn to_dense(&self) -> Matrix {
        Matrix::from_col_major(self.nrows, self.ncols, self.values.clone())
    }

    /// Sum of row `i`.
    pub fn row_sum(&self, i: usize) -> f64 {
        (0..self.ncols).map(|j| self.get(i, j)).sum()
    }
}
