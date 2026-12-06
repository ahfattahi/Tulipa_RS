//! Port of the parts of `src/metrics.jl` of Distances.jl 0.10.12 used by TulipaClustering.

use std::fmt;
use std::str::FromStr;

use crate::error::Error;
use crate::matrix::Matrix;

/// Julia's `max(x, y)` for floats: propagates `NaN`.
pub(crate) fn jmax(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        f64::NAN
    } else {
        x.max(y)
    }
}

/// Julia's `min(x, y)` for floats: propagates `NaN`.
pub(crate) fn jmin(x: f64, y: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        f64::NAN
    } else {
        x.min(y)
    }
}

/// Distance (semi)metrics supported by the clustering methods.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Distance {
    /// Squared Euclidean distance `Σ (aᵢ - bᵢ)²`.
    SqEuclidean,
    /// Euclidean distance `√Σ (aᵢ - bᵢ)²`.
    Euclidean,
    /// Cosine distance `max(1 - a⋅b / (‖a‖‖b‖), 0)`.
    CosineDist,
    /// Correlation distance (cosine distance of the centred vectors).
    CorrDist,
    /// Manhattan distance `Σ |aᵢ - bᵢ|`.
    Cityblock,
    /// Maximum distance `max |aᵢ - bᵢ|`.
    Chebyshev,
    /// Total variation `Σ |aᵢ - bᵢ| / 2`.
    TotalVariation,
    /// Minkowski distance `(Σ |aᵢ - bᵢ|ᵖ)^(1/p)`.
    Minkowski(f64),
}

impl fmt::Display for Distance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Distance::SqEuclidean => write!(f, "SqEuclidean"),
            Distance::Euclidean => write!(f, "Euclidean"),
            Distance::CosineDist => write!(f, "CosineDist"),
            Distance::CorrDist => write!(f, "CorrDist"),
            Distance::Cityblock => write!(f, "Cityblock"),
            Distance::Chebyshev => write!(f, "Chebyshev"),
            Distance::TotalVariation => write!(f, "TotalVariation"),
            Distance::Minkowski(p) => write!(f, "Minkowski({p})"),
        }
    }
}

impl FromStr for Distance {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let norm: String = s
            .chars()
            .filter(|c| !matches!(c, '_' | ' ' | '(' | ')'))
            .collect::<String>()
            .to_ascii_lowercase();
        Ok(match norm.as_str() {
            "sqeuclidean" => Distance::SqEuclidean,
            "euclidean" => Distance::Euclidean,
            "cosinedist" | "cosine" => Distance::CosineDist,
            "corrdist" | "correlation" => Distance::CorrDist,
            "cityblock" | "manhattan" => Distance::Cityblock,
            "chebyshev" => Distance::Chebyshev,
            "totalvariation" => Distance::TotalVariation,
            _ => return Err(Error::Argument(format!("Unsupported distance {s}"))),
        })
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn sum_abs2(a: &[f64]) -> f64 {
    a.iter().map(|x| x * x).sum()
}

fn centralize(a: &[f64]) -> Vec<f64> {
    let m = a.iter().sum::<f64>() / a.len() as f64;
    a.iter().map(|x| x - m).collect()
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let (mut ab, mut a2, mut b2) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += x * y;
        a2 += x * x;
        b2 += y * y;
    }
    jmax(1.0 - ab / (a2.sqrt() * b2.sqrt()), 0.0)
}

impl Distance {
    /// Evaluates the distance between two vectors.
    pub fn evaluate(&self, a: &[f64], b: &[f64]) -> f64 {
        assert_eq!(a.len(), b.len(), "dimension mismatch");
        match self {
            Distance::SqEuclidean => a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum(),
            Distance::Euclidean => a
                .iter()
                .zip(b)
                .map(|(x, y)| (x - y) * (x - y))
                .sum::<f64>()
                .sqrt(),
            Distance::CosineDist => cosine(a, b),
            Distance::CorrDist => cosine(&centralize(a), &centralize(b)),
            Distance::Cityblock => a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum(),
            Distance::Chebyshev => a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, jmax),
            Distance::TotalVariation => {
                a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f64>() / 2.0
            }
            Distance::Minkowski(p) => a
                .iter()
                .zip(b)
                .map(|(x, y)| (x - y).abs().powf(*p))
                .sum::<f64>()
                .powf(1.0 / p),
        }
    }

    /// `pairwise(distance, a, b; dims = 2)`: matrix of size `(ncols(a), ncols(b))`.
    pub fn pairwise(&self, a: &Matrix, b: &Matrix) -> Matrix {
        let (na, nb) = (a.ncols(), b.ncols());
        let mut r = Matrix::zeros(na, nb);
        match self {
            Distance::SqEuclidean | Distance::Euclidean => {
                let sa2: Vec<f64> = (0..na).map(|i| sum_abs2(a.col(i))).collect();
                let sb2: Vec<f64> = (0..nb).map(|j| sum_abs2(b.col(j))).collect();
                for j in 0..nb {
                    for i in 0..na {
                        let v = jmax(sa2[i] + sb2[j] - 2.0 * dot(a.col(i), b.col(j)), 0.0);
                        r.set(i, j, self.eval_end(v));
                    }
                }
            }
            Distance::CosineDist => cosine_pairwise(a, b, &mut r),
            Distance::CorrDist => {
                let ca = centralize_columns(a);
                let cb = centralize_columns(b);
                cosine_pairwise(&ca, &cb, &mut r);
            }
            _ => {
                for j in 0..nb {
                    for i in 0..na {
                        r.set(i, j, self.evaluate(a.col(i), b.col(j)));
                    }
                }
            }
        }
        r
    }

    /// `pairwise(distance, a; dims = 2)`: symmetric matrix with a zero diagonal.
    pub fn pairwise_self(&self, a: &Matrix) -> Matrix {
        let n = a.ncols();
        let mut r = Matrix::zeros(n, n);
        let centred;
        let a_eff = if matches!(self, Distance::CorrDist) {
            centred = centralize_columns(a);
            &centred
        } else {
            a
        };
        let norms: Vec<f64> = match self {
            Distance::SqEuclidean | Distance::Euclidean => {
                (0..n).map(|i| sum_abs2(a_eff.col(i))).collect()
            }
            Distance::CosineDist | Distance::CorrDist => {
                (0..n).map(|i| sum_abs2(a_eff.col(i)).sqrt()).collect()
            }
            _ => vec![],
        };
        for j in 0..n {
            for i in 0..j {
                let v = r.get(j, i);
                r.set(i, j, v);
            }
            r.set(j, j, 0.0);
            for i in (j + 1)..n {
                let v = match self {
                    Distance::SqEuclidean | Distance::Euclidean => self.eval_end(jmax(
                        norms[i] + norms[j] - 2.0 * dot(a_eff.col(i), a_eff.col(j)),
                        0.0,
                    )),
                    Distance::CosineDist | Distance::CorrDist => jmax(
                        1.0 - dot(a_eff.col(i), a_eff.col(j)) / (norms[i] * norms[j]),
                        0.0,
                    ),
                    _ => self.evaluate(a.col(i), a.col(j)),
                };
                r.set(i, j, v);
            }
        }
        r
    }

    /// `colwise(distance, v, x)`: distance from `v` to every column of `x`.
    pub fn colwise(&self, v: &[f64], x: &Matrix) -> Vec<f64> {
        (0..x.ncols()).map(|j| self.evaluate(v, x.col(j))).collect()
    }

    fn eval_end(&self, v: f64) -> f64 {
        match self {
            Distance::Euclidean => v.sqrt(),
            _ => v,
        }
    }
}

fn centralize_columns(a: &Matrix) -> Matrix {
    let cols: Vec<Vec<f64>> = (0..a.ncols()).map(|j| centralize(a.col(j))).collect();
    if cols.is_empty() {
        return Matrix::zeros(a.nrows(), 0);
    }
    Matrix::from_columns(&cols)
}

fn cosine_pairwise(a: &Matrix, b: &Matrix, r: &mut Matrix) {
    let ra: Vec<f64> = (0..a.ncols()).map(|i| sum_abs2(a.col(i)).sqrt()).collect();
    let rb: Vec<f64> = (0..b.ncols()).map(|j| sum_abs2(b.col(j)).sqrt()).collect();
    for j in 0..b.ncols() {
        for i in 0..a.ncols() {
            let v = jmax(1.0 - dot(a.col(i), b.col(j)) / (ra[i] * rb[j]), 0.0);
            r.set(i, j, v);
        }
    }
}
