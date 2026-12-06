//! Port of `src/seeding.jl` of Clustering.jl 0.15.8 (`:kmpp`, `:rand`, `:kmcen`, explicit indices).

use crate::distances::{jmin, Distance};
use crate::error::{Error, Result};
use crate::matrix::Matrix;
use crate::rng::Rng;

/// Initialisation of k-means / k-medoids.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SeedingInit {
    /// k-means++ seeding (`:kmpp`, the Clustering.jl default). Random.
    #[default]
    Kmpp,
    /// Uniformly random distinct seeds (`:rand`). Random.
    Rand,
    /// Centrality-based seeding (`:kmcen`). Deterministic.
    Kmcen,
    /// Explicit 1-based indices of the seed points (deterministic).
    Indices(Vec<usize>),
}

fn check_seeding_args(n: usize, k: usize) -> Result<()> {
    if k < 1 {
        return Err(Error::Argument(format!(
            "The number of seeds ({k}) must be positive."
        )));
    }
    if k > n {
        return Err(Error::Argument(format!(
            "Cannot select more seeds ({k}) than data points ({n})."
        )));
    }
    Ok(())
}

/// Validates explicit seeds; returns 0-based indices.
fn explicit_seeds(iseeds: &[usize], n: usize, k: usize) -> Result<Vec<usize>> {
    if iseeds.len() != k {
        return Err(Error::Argument(format!(
            "The length of seeds vector ({}) differs from the number of seeds requested ({k})",
            iseeds.len()
        )));
    }
    check_seeding_args(n, k)?;
    for (i, &s) in iseeds.iter().enumerate() {
        if !(1..=n).contains(&s) {
            return Err(Error::Argument(format!(
                "Seed #{} refers to an incorrect data point ({s})",
                i + 1
            )));
        }
    }
    Ok(iseeds.iter().map(|s| s - 1).collect())
}

/// `sortperm` (stable, ascending, NaN last).
fn sortperm(v: &[f64]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    idx.sort_by(|&a, &b| match (v[a].is_nan(), v[b].is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        _ => v[a].partial_cmp(&v[b]).expect("not NaN"),
    });
    idx
}

/// `initseeds_by_costs(init, costs, k)`; returns 0-based indices.
pub(crate) fn initseeds_by_costs(
    init: &SeedingInit,
    costs: &Matrix,
    k: usize,
    rng: &mut Rng,
) -> Result<Vec<usize>> {
    let n = costs.nrows();
    match init {
        SeedingInit::Indices(s) => explicit_seeds(s, costs.ncols(), k),
        SeedingInit::Rand => {
            check_seeding_args(costs.ncols(), k)?;
            Ok(rng.sample_without_replacement(costs.ncols(), k))
        }
        SeedingInit::Kmpp => {
            check_seeding_args(n, k)?;
            let mut seeds = Vec::with_capacity(k);
            let mut p = rng.index(n);
            seeds.push(p);
            if k > 1 {
                let mut mincosts: Vec<f64> = costs.col(p).to_vec();
                mincosts[p] = 0.0;
                for _ in 1..k {
                    p = rng.wsample(&mincosts);
                    seeds.push(p);
                    for (m, c) in mincosts.iter_mut().zip(costs.col(p)) {
                        *m = jmin(*m, *c);
                    }
                    mincosts[p] = 0.0;
                }
            }
            Ok(seeds)
        }
        SeedingInit::Kmcen => {
            check_seeding_args(n, k)?;
            let inv_row_sums: Vec<f64> = (0..n)
                .map(|i| 1.0 / (0..costs.ncols()).map(|j| costs.get(i, j)).sum::<f64>())
                .collect();
            let scores: Vec<f64> = (0..costs.ncols())
                .map(|j| {
                    costs
                        .col(j)
                        .iter()
                        .zip(&inv_row_sums)
                        .map(|(c, w)| c * w)
                        .sum()
                })
                .collect();
            Ok(sortperm(&scores).into_iter().take(k).collect())
        }
    }
}

/// `initseeds(init, X, k)` (used by k-means); returns 0-based indices.
pub(crate) fn initseeds(
    init: &SeedingInit,
    x: &Matrix,
    k: usize,
    rng: &mut Rng,
) -> Result<Vec<usize>> {
    let n = x.ncols();
    match init {
        SeedingInit::Indices(s) => explicit_seeds(s, n, k),
        SeedingInit::Rand => {
            check_seeding_args(n, k)?;
            Ok(rng.sample_without_replacement(n, k))
        }
        SeedingInit::Kmcen => {
            initseeds_by_costs(init, &Distance::SqEuclidean.pairwise_self(x), k, rng)
        }
        SeedingInit::Kmpp => {
            check_seeding_args(n, k)?;
            let metric = Distance::SqEuclidean;
            let mut seeds = Vec::with_capacity(k);
            let mut p = rng.index(n);
            seeds.push(p);
            if k > 1 {
                let mut mincosts = metric.colwise(x.col(p), x);
                mincosts[p] = 0.0;
                for _ in 1..k {
                    p = rng.wsample(&mincosts);
                    seeds.push(p);
                    let tmp = metric.colwise(x.col(p), x);
                    for (m, c) in mincosts.iter_mut().zip(&tmp) {
                        *m = jmin(*m, *c);
                    }
                    mincosts[p] = 0.0;
                }
            }
            Ok(seeds)
        }
    }
}
