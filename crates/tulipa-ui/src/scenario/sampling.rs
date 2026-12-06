//! Deterministic sampling designs for scenario campaigns.

pub const MAX_SAMPLES: u128 = 100_000;
pub const MORRIS_TRAJECTORIES: usize = 20;
const MORRIS_DELTA: f64 = 2.0 / 3.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Lhs,
    Morris,
    Sobol,
    Factorial,
}

impl Method {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "lhs" => Some(Self::Lhs),
            "morris" => Some(Self::Morris),
            "sobol" => Some(Self::Sobol),
            "factorial" => Some(Self::Factorial),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Range {
    pub label: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl Range {
    fn at(&self, unit: f64) -> f64 {
        self.min + unit * (self.max - self.min)
    }

    /// `min:step:max`, with `max` appended when the step does not land on it.
    pub fn levels(&self) -> Result<Vec<f64>, String> {
        if !(self.step.is_finite() && self.step > 0.0) {
            return Err(format!("Factorial sampling requires a positive Step for {}", self.label));
        }
        let count = ((self.max - self.min) / self.step + 1e-10).floor() as usize + 1;
        let mut levels: Vec<f64> = (0..count).map(|i| self.min + i as f64 * self.step).collect();
        if levels.last().is_some_and(|last| *last < self.max - 1e-12) {
            levels.push(self.max);
        }
        Ok(levels)
    }
}

/// Number of model runs implied by a design, with the formula shown to the user.
pub fn size(method: Method, ranges: &[Range], n: usize) -> Result<(u128, String), String> {
    let d = ranges.len();
    Ok(match method {
        Method::Lhs => (n as u128, format!("N = {n}")),
        Method::Morris => {
            let count = (MORRIS_TRAJECTORIES * (d + 1)) as u128;
            (count, format!("{MORRIS_TRAJECTORIES} × ({d} + 1) = {count}"))
        }
        Method::Sobol => {
            let count = (n * (d + 2)) as u128;
            (count, format!("{n} × ({d} + 2) = {count}"))
        }
        Method::Factorial => {
            let sizes = ranges
                .iter()
                .map(|range| range.levels().map(|levels| levels.len() as u128))
                .collect::<Result<Vec<_>, _>>()?;
            let count = sizes.iter().fold(1u128, |product, size| product.saturating_mul(*size));
            let factors: Vec<String> = sizes.iter().map(u128::to_string).collect();
            (count, format!("{} = {count}", factors.join(" × ")))
        }
    })
}

/// Sample the design: one row per model run, one column per range.
pub fn sample(method: Method, ranges: &[Range], n: usize, seed: u64) -> Result<Vec<Vec<f64>>, String> {
    let (count, _) = size(method, ranges, n)?;
    if count > MAX_SAMPLES {
        return Err(format!("Campaign requires {count} variants; reduce it below 100,000"));
    }
    let d = ranges.len();
    let mut rng = SplitMix64(seed);
    let scale = |unit: &[f64]| -> Vec<f64> { unit.iter().zip(ranges).map(|(u, range)| range.at(*u)).collect() };
    Ok(match method {
        Method::Lhs => {
            let mut rows = vec![vec![0.0; d]; n];
            for (column, range) in ranges.iter().enumerate() {
                let permutation = rng.permutation(n);
                for (row, stratum) in rows.iter_mut().zip(permutation) {
                    row[column] = range.at((stratum as f64 + rng.unit()) / n as f64);
                }
            }
            rows
        }
        Method::Morris => {
            let mut rows = Vec::with_capacity(MORRIS_TRAJECTORIES * (d + 1));
            for _ in 0..MORRIS_TRAJECTORIES {
                let mut point: Vec<f64> = (0..d).map(|_| rng.below(2) as f64 / 3.0).collect();
                let order = rng.permutation(d);
                rows.push(scale(&point));
                for changed in order {
                    point[changed] += if point[changed] + MORRIS_DELTA <= 1.0 + 1e-12 { MORRIS_DELTA } else { -MORRIS_DELTA };
                    rows.push(scale(&point));
                }
            }
            rows
        }
        Method::Sobol => {
            let mut sequence = Sobol::new(2 * d)?;
            sequence.next();
            let mut rows = Vec::with_capacity(n * (d + 2));
            for _ in 0..n {
                let unit = sequence.next();
                let (a, b) = unit.split_at(d);
                rows.push(scale(a));
                rows.push(scale(b));
                for changed in 0..d {
                    let mut mixed = a.to_vec();
                    mixed[changed] = b[changed];
                    rows.push(scale(&mixed));
                }
            }
            rows
        }
        Method::Factorial => {
            let grids = ranges.iter().map(Range::levels).collect::<Result<Vec<_>, _>>()?;
            let mut rows = Vec::with_capacity(count as usize);
            let mut index = vec![0usize; d];
            loop {
                rows.push(index.iter().zip(&grids).map(|(i, grid)| grid[*i]).collect());
                // The first dimension varies fastest, like Julia's `Iterators.product`.
                let Some(column) = (0..d).find(|&column| index[column] + 1 < grids[column].len()) else {
                    break;
                };
                index[column] += 1;
                index[..column].iter_mut().for_each(|i| *i = 0);
            }
            rows
        }
    })
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next()) * n as u128) >> 64) as usize
    }

    fn permutation(&mut self, n: usize) -> Vec<usize> {
        let mut values: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            let j = self.below(i + 1);
            values.swap(i, j);
        }
        values
    }
}

/// Joe–Kuo `new-joe-kuo-6.21201` primitive polynomials (degree `s`, coefficients `a`)
/// and initial direction numbers `m` for dimensions 2 to 53.
const DIRECTIONS: &[(u32, u32, &[u32])] = &[
    (1, 0, &[1]),
    (2, 1, &[1, 3]),
    (3, 1, &[1, 3, 1]),
    (3, 2, &[1, 1, 1]),
    (4, 1, &[1, 1, 3, 3]),
    (4, 4, &[1, 3, 5, 13]),
    (5, 2, &[1, 1, 5, 5, 17]),
    (5, 4, &[1, 1, 5, 5, 5]),
    (5, 7, &[1, 1, 7, 11, 19]),
    (5, 11, &[1, 1, 5, 1, 1]),
    (5, 13, &[1, 1, 1, 3, 11]),
    (5, 14, &[1, 3, 5, 5, 31]),
    (6, 1, &[1, 3, 3, 9, 7, 49]),
    (6, 13, &[1, 1, 1, 15, 21, 21]),
    (6, 16, &[1, 3, 1, 13, 27, 49]),
    (6, 19, &[1, 1, 1, 15, 7, 5]),
    (6, 22, &[1, 3, 1, 15, 13, 25]),
    (6, 25, &[1, 1, 5, 5, 19, 61]),
    (7, 1, &[1, 3, 7, 11, 23, 15, 103]),
    (7, 4, &[1, 3, 7, 13, 13, 15, 69]),
    (7, 7, &[1, 1, 3, 13, 7, 35, 63]),
    (7, 8, &[1, 3, 5, 9, 1, 25, 53]),
    (7, 14, &[1, 3, 1, 13, 9, 35, 107]),
    (7, 19, &[1, 3, 1, 5, 27, 61, 31]),
    (7, 21, &[1, 1, 5, 11, 19, 41, 61]),
    (7, 28, &[1, 3, 5, 3, 3, 13, 69]),
    (7, 31, &[1, 1, 7, 13, 1, 19, 1]),
    (7, 32, &[1, 3, 7, 5, 13, 19, 59]),
    (7, 37, &[1, 1, 3, 9, 25, 29, 41]),
    (7, 41, &[1, 3, 5, 13, 23, 1, 55]),
    (7, 42, &[1, 3, 7, 3, 13, 59, 17]),
    (7, 50, &[1, 3, 1, 3, 5, 53, 69]),
    (7, 55, &[1, 1, 5, 5, 23, 33, 13]),
    (7, 56, &[1, 1, 7, 7, 1, 61, 123]),
    (7, 59, &[1, 1, 7, 9, 13, 61, 49]),
    (7, 62, &[1, 3, 3, 5, 3, 55, 33]),
    (8, 14, &[1, 3, 1, 15, 31, 13, 49, 245]),
    (8, 21, &[1, 3, 5, 15, 31, 59, 63, 97]),
    (8, 22, &[1, 3, 1, 11, 11, 11, 77, 249]),
    (8, 38, &[1, 3, 1, 11, 27, 43, 71, 9]),
    (8, 47, &[1, 1, 7, 15, 21, 11, 81, 45]),
    (8, 49, &[1, 3, 7, 3, 25, 31, 65, 79]),
    (8, 50, &[1, 3, 1, 1, 19, 11, 3, 205]),
    (8, 52, &[1, 1, 5, 9, 19, 21, 29, 157]),
    (8, 56, &[1, 3, 7, 11, 1, 33, 89, 185]),
    (8, 67, &[1, 3, 3, 3, 15, 9, 79, 71]),
    (8, 70, &[1, 3, 7, 11, 15, 39, 119, 27]),
    (8, 84, &[1, 1, 3, 1, 11, 31, 97, 225]),
    (8, 97, &[1, 1, 1, 3, 23, 43, 57, 177]),
    (8, 103, &[1, 3, 7, 7, 17, 17, 37, 71]),
    (8, 115, &[1, 3, 1, 5, 27, 63, 123, 213]),
    (8, 122, &[1, 1, 3, 5, 11, 43, 53, 133]),
];

/// Sampled parameters supported by the Saltelli design, which uses two Sobol
/// dimensions per parameter.
pub const SOBOL_MAX_PARAMETERS: usize = (DIRECTIONS.len() + 1) / 2;

/// Unscrambled Sobol sequence in Gray-code order, starting after the origin.
struct Sobol {
    directions: Vec<[u32; 32]>,
    state: Vec<u32>,
    index: u32,
}

impl Sobol {
    fn new(dimensions: usize) -> Result<Self, String> {
        if dimensions > DIRECTIONS.len() + 1 {
            return Err(format!("Sobol sampling supports at most {SOBOL_MAX_PARAMETERS} sampled parameters"));
        }
        let mut directions = vec![std::array::from_fn(|bit| 1u32 << (31 - bit))];
        for &(s, a, m) in &DIRECTIONS[..dimensions.saturating_sub(1)] {
            let s = s as usize;
            let mut v = [0u32; 32];
            for bit in 0..32 {
                v[bit] = if bit < s {
                    m[bit] << (31 - bit)
                } else {
                    (1..s)
                        .filter(|k| (a >> (s - 1 - k)) & 1 == 1)
                        .fold(v[bit - s] ^ (v[bit - s] >> s), |value, k| value ^ v[bit - k])
                };
            }
            directions.push(v);
        }
        directions.truncate(dimensions);
        Ok(Self { state: vec![0; directions.len()], directions, index: 0 })
    }

    fn next(&mut self) -> Vec<f64> {
        let bit = (!self.index).trailing_zeros() as usize;
        self.index += 1;
        self.state
            .iter_mut()
            .zip(&self.directions)
            .map(|(x, v)| {
                *x ^= v[bit];
                f64::from(*x) / 4_294_967_296.0
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(bounds: &[(f64, f64, f64)]) -> Vec<Range> {
        bounds
            .iter()
            .enumerate()
            .map(|(i, &(min, max, step))| Range { label: format!("p{i}"), min, max, step })
            .collect()
    }

    #[test]
    fn sobol_matches_reference_points() {
        // Unscrambled Joe–Kuo points from scipy.stats.qmc.Sobol; its index 0 is the origin.
        let mut sequence = Sobol::new(53).unwrap();
        let points: Vec<Vec<f64>> = (0..127).map(|_| sequence.next()).collect();
        let pick = |point: &Vec<f64>| [0, 1, 2, 9, 25, 40, 52].map(|d| point[d]);
        assert_eq!(pick(&points[0]), [0.5; 7]);
        assert_eq!(pick(&points[1])[..5], [0.75, 0.25, 0.25, 0.75, 0.75]);
        assert_eq!(pick(&points[3])[..5], [0.375, 0.375, 0.625, 0.625, 0.875]);
        assert_eq!(pick(&points[99]), [0.4140625, 0.2578125, 0.7734375, 0.6953125, 0.0078125, 0.7109375, 0.0703125]);
        assert_eq!(pick(&points[126]), [0.0078125, 0.6640625, 0.5546875, 0.5390625, 0.4765625, 0.5546875, 0.4140625]);
        assert!(Sobol::new(54).is_err());
    }

    #[test]
    fn lhs_is_stratified_bounded_and_deterministic() {
        let ranges = ranges(&[(0.8, 1.6, 0.2), (-5.0, 5.0, 1.0)]);
        let rows = sample(Method::Lhs, &ranges, 16, 7).unwrap();
        assert_eq!(rows, sample(Method::Lhs, &ranges, 16, 7).unwrap());
        assert_ne!(rows, sample(Method::Lhs, &ranges, 16, 8).unwrap());
        for (column, range) in ranges.iter().enumerate() {
            let mut strata: Vec<usize> = rows
                .iter()
                .map(|row| ((row[column] - range.min) / (range.max - range.min) * 16.0) as usize)
                .collect();
            strata.sort_unstable();
            assert_eq!(strata, (0..16).collect::<Vec<_>>());
        }
    }

    #[test]
    fn saltelli_design_mixes_a_and_b() {
        let ranges = ranges(&[(0.0, 1.0, 0.1), (10.0, 20.0, 1.0)]);
        let rows = sample(Method::Sobol, &ranges, 4, 0).unwrap();
        assert_eq!(rows.len(), 4 * 4);
        // The first block uses Sobol point 2 = (0.75, 0.25 | 0.25, 0.25), as Sobol.jl after `skip(s, 1)`.
        assert_eq!(rows[..4], [vec![0.75, 12.5], vec![0.25, 12.5], vec![0.25, 12.5], vec![0.75, 12.5]]);
        // The second block uses point 3 = (0.25, 0.75 | 0.75, 0.75).
        assert_eq!(rows[4..8], [vec![0.25, 17.5], vec![0.75, 17.5], vec![0.75, 17.5], vec![0.25, 17.5]]);
    }

    #[test]
    fn morris_trajectories_change_one_parameter_per_step() {
        let ranges = ranges(&[(0.0, 3.0, 1.0), (1.0, 4.0, 1.0), (0.0, 1.0, 1.0)]);
        let rows = sample(Method::Morris, &ranges, 1, 3).unwrap();
        assert_eq!(rows.len(), MORRIS_TRAJECTORIES * 4);
        for trajectory in rows.chunks(4) {
            for pair in trajectory.windows(2) {
                let changed: Vec<usize> = (0..3).filter(|&d| (pair[0][d] - pair[1][d]).abs() > 1e-9).collect();
                assert_eq!(changed.len(), 1);
                let range = &ranges[changed[0]];
                let unit = (pair[1][changed[0]] - pair[0][changed[0]]) / (range.max - range.min);
                assert!((unit.abs() - MORRIS_DELTA).abs() < 1e-9);
            }
            assert!(trajectory.iter().flatten().all(|v| (-1e-9..=4.0 + 1e-9).contains(v)));
        }
    }

    #[test]
    fn factorial_enumerates_levels_first_dimension_fastest() {
        let ranges = ranges(&[(0.0, 1.0, 0.5), (1.0, 2.5, 1.0)]);
        assert_eq!(size(Method::Factorial, &ranges, 1).unwrap(), (9, "3 × 3 = 9".to_owned()));
        let rows = sample(Method::Factorial, &ranges, 1, 0).unwrap();
        assert_eq!(rows.len(), 9);
        assert_eq!(rows[..4], [vec![0.0, 1.0], vec![0.5, 1.0], vec![1.0, 1.0], vec![0.0, 2.0]]);
        assert_eq!(rows[8], vec![1.0, 2.5]);
        assert!(sample(Method::Factorial, &self::ranges(&[(0.0, 1.0, 0.0)]), 1, 0).is_err());
    }
}
