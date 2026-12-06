//! Port of `src/kmeans.jl` of Clustering.jl 0.15.8 (unweighted `kmeans`).

use crate::distances::{jmin, Distance};
use crate::error::{Error, Result};
use crate::matrix::Matrix;
use crate::rng::Rng;
use crate::seeding::{initseeds, SeedingInit};

/// Default maximum number of iterations of k-means.
pub const KMEANS_DEFAULT_MAXITER: usize = 100;
/// Default tolerance of k-means.
pub const KMEANS_DEFAULT_TOL: f64 = 1.0e-6;

/// Result of [`kmeans`]. Assignments are 1-based like in Julia.
#[derive(Debug, Clone, PartialEq)]
pub struct KmeansResult {
    pub centers: Matrix,
    pub assignments: Vec<usize>,
    pub costs: Vec<f64>,
    pub counts: Vec<usize>,
    pub totalcost: f64,
    pub iterations: usize,
    pub converged: bool,
}

/// `kmeans(X, k; init, maxiter, tol, distance, rng)`.
pub fn kmeans(
    x: &Matrix,
    k: usize,
    init: &SeedingInit,
    maxiter: usize,
    tol: f64,
    distance: Distance,
    rng: &mut Rng,
) -> Result<KmeansResult> {
    let n = x.ncols();
    if !(1..=n).contains(&k) {
        return Err(Error::Argument(format!(
            "k must be from 1:n (n={n}), k={k} given."
        )));
    }
    let seeds = initseeds(init, x, k, rng)?;
    let mut centers = x.select_columns(&seeds);
    if k == n {
        return Ok(KmeansResult {
            centers: x.clone(),
            assignments: (1..=k).collect(),
            costs: vec![0.0; k],
            counts: vec![1; k],
            totalcost: 0.0,
            iterations: 0,
            converged: true,
        });
    }
    if k == 1 {
        let mean = x.row_means();
        centers.col_mut(0).copy_from_slice(&mean);
    }
    run_kmeans(x, &mut centers, maxiter, tol, distance, rng)
}

fn run_kmeans(
    x: &Matrix,
    centers: &mut Matrix,
    maxiter: usize,
    tol: f64,
    distance: Distance,
    rng: &mut Rng,
) -> Result<KmeansResult> {
    let (d, n) = (x.nrows(), x.ncols());
    let k = centers.ncols();
    let mut to_update = vec![false; k];
    let mut unused: Vec<usize> = Vec::new();
    let mut num_affected = k;
    let mut assignments = vec![0usize; n];
    let mut counts = vec![0usize; k];
    let mut wcounts = vec![0usize; k];
    let mut costs = vec![0.0; n];
    let mut dmat = distance.pairwise(centers, x);
    update_assignments(
        &dmat,
        true,
        &mut assignments,
        &mut costs,
        &mut counts,
        &mut to_update,
        &mut unused,
    );
    let mut objv: f64 = costs.iter().sum();
    let mut t = 0;
    let mut converged = false;
    while !converged && t < maxiter {
        t += 1;
        // update_centers!
        for (j, w) in wcounts.iter_mut().enumerate() {
            if to_update[j] {
                *w = 0;
            }
        }
        for j in 0..n {
            let cj = assignments[j];
            if to_update[cj] {
                if wcounts[cj] > 0 {
                    for i in 0..d {
                        let v = centers.get(i, cj) + x.get(i, j);
                        centers.set(i, cj, v);
                    }
                } else {
                    for i in 0..d {
                        centers.set(i, cj, x.get(i, j));
                    }
                }
                wcounts[cj] += 1;
            }
        }
        for j in 0..k {
            if to_update[j] {
                let cj = wcounts[j] as f64;
                for i in 0..d {
                    let v = centers.get(i, j) / cj;
                    centers.set(i, j, v);
                }
            }
        }
        if !unused.is_empty() {
            repick_unused_centers(centers, &unused, x, &costs, distance, rng);
            for &u in &unused {
                to_update[u] = true;
            }
        }
        if t == 1 || num_affected as f64 > 0.75 * k as f64 {
            dmat = distance.pairwise(centers, x);
        } else {
            let affected: Vec<usize> = (0..k).filter(|&i| to_update[i]).collect();
            let sub = distance.pairwise(&centers.select_columns(&affected), x);
            for (r, &i) in affected.iter().enumerate() {
                for j in 0..n {
                    dmat.set(i, j, sub.get(r, j));
                }
            }
        }
        update_assignments(
            &dmat,
            false,
            &mut assignments,
            &mut costs,
            &mut counts,
            &mut to_update,
            &mut unused,
        );
        num_affected = to_update.iter().filter(|&&b| b).count() + unused.len();
        let prev_objv = objv;
        objv = costs.iter().sum();
        let objv_change = objv - prev_objv;
        if objv_change > tol {
            // Julia emits a warning ("The clustering cost increased") and continues.
        } else if k == 1 || objv_change.abs() < tol {
            converged = true;
        }
    }
    Ok(KmeansResult {
        centers: centers.clone(),
        assignments: assignments.iter().map(|a| a + 1).collect(),
        costs,
        counts,
        totalcost: objv,
        iterations: t,
        converged,
    })
}

/// `findmin` over a column: first minimum, or first `NaN`.
fn findmin_col(dmat: &Matrix, j: usize) -> (f64, usize) {
    let col: Vec<f64> = (0..dmat.nrows()).map(|i| dmat.get(i, j)).collect();
    let a = crate::kmedoids::julia_argmin(&col);
    (col[a], a)
}

fn update_assignments(
    dmat: &Matrix,
    is_init: bool,
    assignments: &mut [usize],
    costs: &mut [f64],
    counts: &mut [usize],
    to_update: &mut [bool],
    unused: &mut Vec<usize>,
) {
    let (k, n) = (dmat.nrows(), dmat.ncols());
    counts.iter_mut().for_each(|c| *c = 0);
    if is_init {
        to_update.iter_mut().for_each(|b| *b = true);
    } else {
        to_update.iter_mut().for_each(|b| *b = false);
        unused.clear();
    }
    for j in 0..n {
        let (c, a) = findmin_col(dmat, j);
        if is_init {
            assignments[j] = a;
        } else {
            let pa = assignments[j];
            if pa != a {
                assignments[j] = a;
                to_update[a] = true;
                to_update[pa] = true;
            }
        }
        costs[j] = c;
        counts[a] += 1;
    }
    for i in 0..k {
        if counts[i] == 0 {
            unused.push(i);
            to_update[i] = false;
        }
    }
}

fn repick_unused_centers(
    centers: &mut Matrix,
    unused: &[usize],
    x: &Matrix,
    costs: &[f64],
    distance: Distance,
    rng: &mut Rng,
) {
    let mut tcosts = costs.to_vec();
    for &i in unused {
        let j = rng.wsample(&tcosts);
        centers.col_mut(i).copy_from_slice(x.col(j));
        let mut ds = distance.colwise(x.col(j), x);
        ds[j] = 0.0;
        for (t, d) in tcosts.iter_mut().zip(&ds) {
            *t = jmin(*t, *d);
        }
    }
}
