//! K-medoids (port of Clustering.jl 0.15.8 `kmedoids`).

use crate::error::{Error, Result};
use crate::matrix::Matrix;
use crate::rng::Rng;
use crate::seeding::{initseeds_by_costs, SeedingInit};

/// Default maximum number of iterations of k-medoids.
pub const KMEDOIDS_DEFAULT_MAXITER: usize = 200;
/// Default tolerance of k-medoids.
pub const KMEDOIDS_DEFAULT_TOL: f64 = 1.0e-8;

/// Result of [`kmedoids`]. Indices are 1-based like in Julia.
#[derive(Debug, Clone, PartialEq)]
pub struct KmedoidsResult {
    pub medoids: Vec<usize>,
    pub assignments: Vec<usize>,
    pub costs: Vec<f64>,
    pub counts: Vec<usize>,
    pub totalcost: f64,
    pub iterations: usize,
    pub converged: bool,
}

/// `kmedoids(dist, k; init, maxiter, tol)` on a square distance matrix.
pub fn kmedoids(
    dist: &Matrix,
    k: usize,
    init: &SeedingInit,
    maxiter: usize,
    tol: f64,
    rng: &mut Rng,
) -> Result<KmedoidsResult> {
    let n = dist.nrows();
    if dist.ncols() != n {
        return Err(Error::Argument(format!(
            "dist must be a square matrix (({}, {}) given).",
            dist.nrows(),
            dist.ncols()
        )));
    }
    if k > n {
        return Err(Error::Argument(format!(
            "Requested number of medoids exceeds n={n} ({k} given)."
        )));
    }
    let mut medoids = initseeds_by_costs(init, dist, k, rng)?;
    kmedoids_from(dist, &mut medoids, maxiter, tol)
}

/// `_kmedoids!` with 0-based initial medoids.
fn kmedoids_from(
    dist: &Matrix,
    medoids: &mut [usize],
    maxiter: usize,
    tol: f64,
) -> Result<KmedoidsResult> {
    let n = dist.nrows();
    let k = medoids.len();
    let mut costs = vec![0.0; n];
    let mut assignments = vec![0usize; n];
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); k];
    let (mut tcost, _) = update_assignments(
        dist,
        medoids,
        &mut assignments,
        &mut groups,
        &mut costs,
        true,
    )?;
    let mut t = 0;
    let mut converged = false;
    while !converged && t < maxiter {
        t += 1;
        for i in 0..k {
            medoids[i] = find_medoid(dist, &groups[i])?;
        }
        let tcost_pre = tcost;
        let (new_cost, ch) = update_assignments(
            dist,
            medoids,
            &mut assignments,
            &mut groups,
            &mut costs,
            false,
        )?;
        tcost = new_cost;
        converged = ch == 0 || (tcost - tcost_pre).abs() < tol;
    }
    Ok(KmedoidsResult {
        medoids: medoids.iter().map(|m| m + 1).collect(),
        assignments: assignments.iter().map(|a| a + 1).collect(),
        costs,
        counts: groups.iter().map(Vec::len).collect(),
        totalcost: tcost,
        iterations: t,
        converged,
    })
}

fn update_assignments(
    dist: &Matrix,
    medoids: &[usize],
    assignments: &mut [usize],
    groups: &mut [Vec<usize>],
    costs: &mut [f64],
    initial: bool,
) -> Result<(f64, usize)> {
    let n = dist.nrows();
    if !initial {
        groups.iter_mut().for_each(Vec::clear);
    }
    let mut tcost = 0.0;
    let mut ch = 0;
    for j in 0..n {
        let mut p = 0;
        let mut mv = dist.get(medoids[0], j);
        for (i, &m) in medoids.iter().enumerate().skip(1) {
            let v = dist.get(m, j);
            if v < mv || m == j {
                // Julia's `@assert v <= mv` also fails when either value is NaN.
                if v.partial_cmp(&mv)
                    .is_none_or(|o| o == std::cmp::Ordering::Greater)
                {
                    return Err(Error::Argument(format!(
                        "sample #{} reassigned from medoid[{}]=#{} (distance={}) to medoid[{}]=#{} (distance={}); check the distance matrix correctness",
                        j + 1,
                        p + 1,
                        medoids[p] + 1,
                        mv,
                        i + 1,
                        m + 1,
                        v
                    )));
                }
                p = i;
                mv = v;
            }
        }
        if !initial && p != assignments[j] {
            ch += 1;
        }
        assignments[j] = p;
        costs[j] = mv;
        tcost += mv;
        groups[p].push(j);
    }
    Ok((tcost, ch))
}

/// Index (first minimum; first `NaN` if any) of the smallest value.
pub(crate) fn julia_argmin(values: &[f64]) -> usize {
    let mut best = 0;
    for (i, &v) in values.iter().enumerate() {
        if v.is_nan() {
            return i;
        }
        if v < values[best] {
            best = i;
        }
    }
    best
}

/// Index (first maximum; first `NaN` if any) of the largest value.
pub(crate) fn julia_argmax(values: &[f64]) -> usize {
    let mut best = 0;
    for (i, &v) in values.iter().enumerate() {
        if v.is_nan() {
            return i;
        }
        if v > values[best] {
            best = i;
        }
    }
    best
}

fn find_medoid(dist: &Matrix, grp: &[usize]) -> Result<usize> {
    if grp.is_empty() {
        return Err(Error::Assertion("!(isempty(grp))".to_string()));
    }
    let sums: Vec<f64> = grp
        .iter()
        .map(|&r| {
            let mut s = 0.0;
            for &c in grp {
                s += dist.get(r, c);
            }
            s
        })
        .collect();
    Ok(grp[julia_argmin(&sums)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kmedoids_with_explicit_init_is_deterministic() {
        let x = Matrix::from_rows(&[vec![0.0, 0.1, 5.0, 5.2, 9.0]]);
        let d = crate::distances::Distance::Euclidean.pairwise_self(&x);
        let mut rng = Rng::new(1);
        let r = kmedoids(
            &d,
            2,
            &SeedingInit::Indices(vec![1, 3]),
            200,
            1e-8,
            &mut rng,
        )
        .unwrap();
        assert_eq!(r.medoids, vec![1, 4]);
        assert_eq!(r.assignments, vec![1, 1, 2, 2, 2]);
    }
}
