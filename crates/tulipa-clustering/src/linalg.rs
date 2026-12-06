//! Moore-Penrose pseudo-inverse via a one-sided Jacobi SVD.

use crate::matrix::Matrix;

/// `pinv(A)` with Julia's default tolerance `eps() * min(m, n) * σ_max`.
pub fn pinv(a: &Matrix) -> Matrix {
    let (m, n) = (a.nrows(), a.ncols());
    if m == 0 || n == 0 {
        return Matrix::zeros(n, m);
    }
    if m < n {
        return transpose(&pinv(&transpose(a)));
    }
    // One-sided Jacobi on the columns of A (m >= n): A V = U Σ.
    let mut u: Vec<Vec<f64>> = (0..n).map(|j| a.col(j).to_vec()).collect();
    let mut v: Vec<Vec<f64>> = (0..n)
        .map(|j| {
            let mut e = vec![0.0; n];
            e[j] = 1.0;
            e
        })
        .collect();
    let eps = f64::EPSILON;
    for _sweep in 0..100 {
        let mut rotated = false;
        for p in 0..n {
            for q in (p + 1)..n {
                let alpha: f64 = u[p].iter().map(|x| x * x).sum();
                let beta: f64 = u[q].iter().map(|x| x * x).sum();
                let gamma: f64 = u[p].iter().zip(&u[q]).map(|(x, y)| x * y).sum();
                if gamma == 0.0 || gamma.abs() <= eps * (alpha * beta).sqrt() {
                    continue;
                }
                rotated = true;
                let zeta = (beta - alpha) / (2.0 * gamma);
                let t = zeta.signum() / (zeta.abs() + (1.0 + zeta * zeta).sqrt());
                let t = if zeta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let s = c * t;
                for k in 0..m {
                    let (x, y) = (u[p][k], u[q][k]);
                    u[p][k] = c * x - s * y;
                    u[q][k] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (v[p][k], v[q][k]);
                    v[p][k] = c * x - s * y;
                    v[q][k] = s * x + c * y;
                }
            }
        }
        if !rotated {
            break;
        }
    }
    let sigma: Vec<f64> = u
        .iter()
        .map(|c| c.iter().map(|x| x * x).sum::<f64>().sqrt())
        .collect();
    let smax = sigma.iter().cloned().fold(0.0, f64::max);
    let tol = eps * (m.min(n) as f64) * smax;
    // pinv = V Σ⁺ Uᵀ, with U_j = u_j / σ_j.
    let mut out = Matrix::zeros(n, m);
    for j in 0..n {
        if sigma[j] > tol {
            let s2 = sigma[j] * sigma[j];
            for i in 0..n {
                let vij = v[j][i] / s2;
                if vij == 0.0 {
                    continue;
                }
                for k in 0..m {
                    let val = out.get(i, k) + vij * u[j][k];
                    out.set(i, k, val);
                }
            }
        }
    }
    out
}

fn transpose(a: &Matrix) -> Matrix {
    let mut t = Matrix::zeros(a.ncols(), a.nrows());
    for j in 0..a.ncols() {
        for i in 0..a.nrows() {
            t.set(j, i, a.get(i, j));
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinv_of_full_rank_tall_matrix() {
        let a = Matrix::from_rows(&[vec![1.0, 2.0], vec![3.0, 4.0], vec![5.0, 6.0]]);
        let p = pinv(&a);
        // Julia: pinv([1 2; 3 4; 5 6])
        let expected = [
            [
                -1.3333333333333333,
                -0.33333333333333337,
                0.6666666666666666,
            ],
            [
                1.0833333333333333,
                0.33333333333333337,
                -0.41666666666666663,
            ],
        ];
        for i in 0..2 {
            for k in 0..3 {
                assert!((p.get(i, k) - expected[i][k]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn pinv_of_rank_deficient_matrix() {
        let a = Matrix::from_rows(&[vec![1.0, 1.0], vec![1.0, 1.0]]);
        let p = pinv(&a);
        for i in 0..2 {
            for k in 0..2 {
                assert!((p.get(i, k) - 0.25).abs() < 1e-12);
            }
        }
    }
}
