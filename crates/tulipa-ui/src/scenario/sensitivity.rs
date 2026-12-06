//! Sensitivity analysis and scenario discovery over a campaign's sampled
//! parameters and objective values. The regression indices follow
//! GlobalSensitivity.jl's `RegressionGSA(true)`, Morris elementary effects and
//! Saltelli/Jansen Sobol indices are added for designs sampled with those methods.

use serde_json::{json, Map, Value};

use super::sampling::{Method, MORRIS_TRAJECTORIES};

/// Share of the worst objectives that forms the scenario discovery box.
const TAIL: f64 = 0.25;

fn finite(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn sample_variance(values: &[f64]) -> f64 {
    let average = mean(values);
    values.iter().map(|v| (v - average).powi(2)).sum::<f64>() / (values.len() as f64 - 1.0)
}

/// Correlation matrix of the given variables.
fn correlation(variables: &[&[f64]]) -> Vec<Vec<f64>> {
    let centered: Vec<Vec<f64>> = variables
        .iter()
        .map(|values| {
            let average = mean(values);
            values.iter().map(|v| v - average).collect()
        })
        .collect();
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    centered
        .iter()
        .map(|a| centered.iter().map(|b| dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()).collect())
        .collect()
}

/// Moore–Penrose pseudo-inverse of a symmetric matrix via Jacobi eigenvalue iteration.
fn pseudo_inverse(matrix: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let n = matrix.len();
    let mut a = matrix.to_vec();
    let mut v: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect()).collect();
    for _ in 0..100 {
        let off: f64 = (0..n).flat_map(|i| (0..n).filter(move |&j| j != i).map(move |j| (i, j))).map(|(i, j)| a[i][j].powi(2)).sum();
        if off < 1e-30 {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                if a[p][q] == 0.0 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                let rotate = |x: f64, y: f64| (c * x - s * y, s * x + c * y);
                for k in 0..n {
                    (a[k][p], a[k][q]) = rotate(a[k][p], a[k][q]);
                }
                for k in 0..n {
                    (a[p][k], a[q][k]) = rotate(a[p][k], a[q][k]);
                    (v[k][p], v[k][q]) = rotate(v[k][p], v[k][q]);
                }
            }
        }
    }
    let largest = (0..n).map(|k| a[k][k].abs()).fold(0.0, f64::max);
    let tolerance = largest * n as f64 * f64::EPSILON;
    (0..n)
        .map(|i| {
            (0..n)
                .map(|j| (0..n).filter(|&k| a[k][k].abs() > tolerance).map(|k| v[i][k] * v[j][k] / a[k][k]).sum())
                .collect()
        })
        .collect()
}

/// Pearson correlation, standardised regression and partial correlation
/// coefficients of `y` on each column.
fn linear(columns: &[Vec<f64>], y: &[f64]) -> [Vec<f64>; 3] {
    let p = columns.len();
    let mut variables: Vec<&[f64]> = columns.iter().map(Vec::as_slice).collect();
    variables.push(y);
    let r = correlation(&variables);
    if r.iter().flatten().any(|value| !value.is_finite()) {
        return [vec![0.0; p], vec![0.0; p], vec![0.0; p]];
    }
    let pearson = (0..p).map(|i| r[i][p]).collect();
    let inverse_xx = pseudo_inverse(&r[..p].iter().map(|row| row[..p].to_vec()).collect::<Vec<_>>());
    let standard_regression = (0..p).map(|i| finite((0..p).map(|j| inverse_xx[i][j] * r[j][p]).sum())).collect();
    let precision = pseudo_inverse(&r);
    let partial = (0..p).map(|i| finite(-precision[i][p] / (precision[i][i] * precision[p][p]).sqrt())).collect();
    [pearson, standard_regression, partial]
}

/// 1-based ranks; ties get their average rank.
fn ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut ranks = vec![0.0; values.len()];
    let mut start = 0;
    while start < order.len() {
        let end = (start..order.len()).find(|&i| values[order[i]] != values[order[start]]).unwrap_or(order.len());
        let rank = (start + end + 1) as f64 / 2.0;
        order[start..end].iter().for_each(|&i| ranks[i] = rank);
        start = end;
    }
    ranks
}

/// Morris elementary effects per parameter: (μ, μ*, σ, number of effects).
fn morris(rows: &[Option<(Vec<f64>, f64)>], widths: &[f64]) -> Vec<(f64, f64, f64, usize)> {
    let d = widths.len();
    let mut effects = vec![Vec::new(); d];
    for trajectory in rows.chunks(d + 1) {
        for pair in trajectory.windows(2) {
            let (Some((x0, y0)), Some((x1, y1))) = (&pair[0], &pair[1]) else { continue };
            let Some(changed) = (0..d).filter(|&j| widths[j] > 0.0).max_by(|&a, &b| {
                ((x1[a] - x0[a]) / widths[a]).abs().total_cmp(&((x1[b] - x0[b]) / widths[b]).abs())
            }) else {
                continue;
            };
            let step = (x1[changed] - x0[changed]) / widths[changed];
            if step != 0.0 {
                effects[changed].push((y1 - y0) / step);
            }
        }
    }
    effects
        .iter()
        .map(|values| match values.len() {
            0 => (0.0, 0.0, 0.0, 0),
            n => {
                let absolute: Vec<f64> = values.iter().map(|v| v.abs()).collect();
                let sigma = if n > 1 { sample_variance(values).sqrt() } else { 0.0 };
                (mean(values), mean(&absolute), sigma, n)
            }
        })
        .collect()
}

/// First-order (Saltelli 2010) and total (Jansen) Sobol indices from complete
/// Saltelli blocks `A, B, AB_1 … AB_d`.
fn sobol(rows: &[Option<(Vec<f64>, f64)>], d: usize) -> Option<(Vec<f64>, Vec<f64>, usize)> {
    let blocks: Vec<Vec<f64>> = rows
        .chunks(d + 2)
        .filter(|block| block.len() == d + 2)
        .filter_map(|block| block.iter().map(|row| row.as_ref().map(|(_, y)| *y)).collect())
        .collect();
    if blocks.len() < 2 {
        return None;
    }
    let ab: Vec<f64> = blocks.iter().flat_map(|block| [block[0], block[1]]).collect();
    let variance = sample_variance(&ab);
    if !(variance > 0.0) {
        return None;
    }
    let n = blocks.len() as f64;
    let first = (0..d).map(|i| blocks.iter().map(|b| b[1] * (b[2 + i] - b[0])).sum::<f64>() / n / variance).collect();
    let total = (0..d).map(|i| blocks.iter().map(|b| (b[0] - b[2 + i]).powi(2)).sum::<f64>() / (2.0 * n) / variance).collect();
    Some((first, total, blocks.len()))
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

/// The `/api/campaigns/{id}/sensitivity` payload.
pub fn payload(campaign: &Value) -> Value {
    let dimensions = campaign["dimensions"].as_array().cloned().unwrap_or_default();
    let keys: Vec<String> = dimensions.iter().map(|d| text(d, "key")).collect();
    let labels: Vec<String> = dimensions
        .iter()
        .map(|d| Some(text(d, "label")).filter(|l| !l.is_empty()).unwrap_or_else(|| text(d, "key")))
        .collect();
    let values = |variant: &Value| -> Option<Vec<f64>> {
        keys.iter().map(|key| variant["parameterValues"].get(key)?.as_f64()).collect()
    };
    let variants = campaign["variants"].as_array().cloned().unwrap_or_default();
    let completed: Vec<&Value> = variants
        .iter()
        .filter(|v| v["status"] == "completed" && v["objective"].is_number())
        .collect();
    let mut payload = json!({
        "campaignId": campaign["id"],
        "parameters": keys.iter().zip(&labels).map(|(key, label)| json!({ "key": key, "label": label })).collect::<Vec<_>>(),
        "samples": completed.len(),
        "available": false,
        "indices": [],
        "discovery": [],
        "response": [],
        "message": "",
    });
    if keys.is_empty() || completed.len() < 3 {
        payload["message"] = json!("Sensitivity analysis needs at least three completed variants.");
        return payload;
    }
    let Some(design) = completed.iter().map(|v| values(v)).collect::<Option<Vec<Vec<f64>>>>() else {
        payload["message"] = json!("Some variants are missing sampled parameter values.");
        return payload;
    };
    let objectives: Vec<f64> = completed.iter().filter_map(|v| v["objective"].as_f64()).collect();
    let column = |row: usize| -> Vec<f64> { design.iter().map(|values| values[row]).collect() };
    let extent = |values: &[f64]| values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    let varying: Vec<usize> = (0..keys.len())
        .filter(|&row| {
            let (lo, hi) = extent(&column(row));
            hi > lo
        })
        .collect();
    if varying.is_empty() {
        payload["message"] = json!("Every sampled parameter is constant across the completed variants.");
        return payload;
    }

    let columns: Vec<Vec<f64>> = varying.iter().map(|&row| column(row)).collect();
    let [pearson, standard, partial] = linear(&columns, &objectives);
    let ranked: Vec<Vec<f64>> = columns.iter().map(|c| ranks(c)).collect();
    let [_, standard_rank, partial_rank] = linear(&ranked, &ranks(&objectives));
    payload["indices"] = varying
        .iter()
        .enumerate()
        .map(|(position, &row)| {
            json!({
                "key": keys[row],
                "label": labels[row],
                "standardRegression": standard[position],
                "pearson": pearson[position],
                "partialCorrelation": partial[position],
                "standardRankRegression": standard_rank[position],
                "partialRankCorrelation": partial_rank[position],
            })
        })
        .collect();

    let mut order: Vec<usize> = (0..objectives.len()).collect();
    order.sort_by(|&a, &b| objectives[b].total_cmp(&objectives[a]));
    let box_size = ((TAIL * order.len() as f64).ceil() as usize).max(2);
    let in_box = &order[..box_size];
    payload["discovery"] = varying
        .iter()
        .map(|&row| {
            let values = column(row);
            let (full_low, full_high) = extent(&values);
            let (box_low, box_high) = extent(&in_box.iter().map(|&i| values[i]).collect::<Vec<_>>());
            let span = full_high - full_low;
            json!({
                "key": keys[row],
                "label": labels[row],
                "sampledMin": full_low,
                "sampledMax": full_high,
                "boxMin": box_low,
                "boxMax": box_high,
                "coverage": if span > 0.0 { (box_high - box_low) / span } else { 1.0 },
            })
        })
        .collect();
    payload["response"] = completed
        .iter()
        .enumerate()
        .map(|(index, variant)| {
            let values: Map<String, Value> = keys.iter().cloned().zip(design[index].iter().map(|v| json!(v))).collect();
            json!({
                "variant": variant["variant"],
                "objective": objectives[index],
                "outputId": variant["outputId"],
                "inBox": in_box.contains(&index),
                "values": values,
            })
        })
        .collect();
    payload["boxSize"] = json!(box_size);
    payload["boxThreshold"] = json!(objectives[order[box_size - 1]]);
    payload["available"] = json!(true);

    // Design-specific estimators need each variant at its position in the design.
    let total = campaign["total"].as_u64().unwrap_or(0) as usize;
    let mut rows: Vec<Option<(Vec<f64>, f64)>> = vec![None; total];
    for (variant, values) in completed.iter().zip(design) {
        if let Some(slot) = variant["variant"].as_u64().and_then(|n| rows.get_mut((n as usize).wrapping_sub(1))) {
            *slot = Some((values, variant["objective"].as_f64().unwrap_or(f64::NAN)));
        }
    }
    let method = Method::parse(campaign["config"]["samplingMethod"].as_str().unwrap_or("lhs"));
    if method == Some(Method::Morris) && total == MORRIS_TRAJECTORIES * (keys.len() + 1) {
        let widths: Vec<f64> = dimensions
            .iter()
            .map(|d| d["max"].as_f64().unwrap_or(0.0) - d["min"].as_f64().unwrap_or(0.0))
            .collect();
        payload["elementaryEffects"] = morris(&rows, &widths)
            .into_iter()
            .enumerate()
            .map(|(row, (mu, mu_star, sigma, count))| {
                json!({ "key": keys[row], "label": labels[row], "mu": mu, "muStar": mu_star, "sigma": sigma, "effects": count })
            })
            .collect();
    }
    if method == Some(Method::Sobol) {
        if let Some((first, total, blocks)) = sobol(&rows, keys.len()) {
            payload["sobolBaseSamples"] = json!(blocks);
            payload["sobolIndices"] = (0..keys.len())
                .map(|row| json!({ "key": keys[row], "label": labels[row], "firstOrder": finite(first[row]), "totalOrder": finite(total[row]) }))
                .collect();
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn regression_indices_recover_a_linear_model() {
        let x1: Vec<f64> = (0..40).map(|i| ((i * 7) % 40) as f64 / 40.0).collect();
        let x2: Vec<f64> = (0..40).map(|i| ((i * 13 + 5) % 40) as f64 / 40.0).collect();
        let y: Vec<f64> = (0..40).map(|i| 10.0 * x1[i] + 0.1 * x2[i] + 0.01 * (i as f64).sin()).collect();
        let [pearson, standard, partial] = linear(&[x1.clone(), x2.clone()], &y);
        assert!(pearson[0] > 0.99 && standard[0] > 0.99 && partial[0] > 0.99);
        assert!(standard[1].abs() < 0.05 && partial[1] > 0.5);
        assert_eq!(ranks(&[3.0, 1.0, 3.0, 2.0]), vec![3.5, 1.0, 3.5, 2.0]);
        let [zero, ..] = linear(&[x1], &vec![1.0; 40]);
        assert_eq!(zero, vec![0.0]);
    }

    #[test]
    fn pseudo_inverse_inverts_and_handles_singular_matrices() {
        let matrix = vec![vec![2.0, 1.0, 0.0], vec![1.0, 3.0, 1.0], vec![0.0, 1.0, 4.0]];
        let inverse = pseudo_inverse(&matrix);
        for i in 0..3 {
            for j in 0..3 {
                let product: f64 = (0..3).map(|k| matrix[i][k] * inverse[k][j]).sum();
                assert!(close(product, f64::from(u8::from(i == j))));
            }
        }
        let singular = pseudo_inverse(&[vec![1.0, 1.0], vec![1.0, 1.0]]);
        assert!(singular.iter().flatten().all(|v| close(*v, 0.25)));
    }

    #[test]
    fn design_estimators_match_additive_models() {
        // y = 4 x0 + x1 on unit ranges: Morris effects are the slopes.
        let f = |x: &[f64]| 4.0 * x[0] + x[1];
        let rows: Vec<Option<(Vec<f64>, f64)>> = [[0.0, 0.0], [2.0 / 3.0, 0.0], [2.0 / 3.0, 2.0 / 3.0], [1.0 / 3.0, 1.0], [1.0 / 3.0, 1.0 / 3.0], [1.0, 1.0 / 3.0]]
            .iter()
            .map(|x| Some((x.to_vec(), f(x))))
            .collect();
        let effects = morris(&rows, &[1.0, 1.0]);
        assert!(close(effects[0].1, 4.0) && close(effects[1].1, 1.0) && close(effects[0].2, 0.0));

        let ranges: Vec<_> = (0..2).map(|i| super::super::sampling::Range { label: i.to_string(), min: 0.0, max: 1.0, step: 0.1 }).collect();
        let design = super::super::sampling::sample(Method::Sobol, &ranges, 1024, 0).unwrap();
        let rows: Vec<_> = design.iter().map(|x| Some((x.clone(), f(x)))).collect();
        let (first, total, blocks) = sobol(&rows, 2).unwrap();
        assert_eq!(blocks, 1024);
        // Analytic indices: 16/17 and 1/17.
        assert!((first[0] - 16.0 / 17.0).abs() < 0.03 && (total[1] - 1.0 / 17.0).abs() < 0.03);
    }

    #[test]
    fn payload_reports_indices_and_discovery_box() {
        let variants: Vec<Value> = (1..=8)
            .map(|i| {
                let a = i as f64;
                let b = ((i * 5) % 8) as f64;
                json!({ "variant": i, "status": "completed", "objective": 3.0 * a + 0.5 * b + 0.01 * ((i * 3) % 5) as f64, "outputId": format!("c/variant-{i:04}"), "parameterValues": { "a": a, "b": b, "c": 1.0 } })
            })
            .collect();
        let campaign = json!({
            "id": "c", "total": 8, "config": { "samplingMethod": "lhs" }, "variants": variants,
            "dimensions": [{ "key": "a", "label": "A" }, { "key": "b", "label": "" }, { "key": "c", "label": "C" }],
        });
        let payload = payload(&campaign);
        assert_eq!(payload["available"], true);
        assert_eq!(payload["indices"].as_array().unwrap().len(), 2);
        assert_eq!(payload["indices"][1]["label"], "b");
        assert_eq!(payload["boxSize"], 2);
        assert!(close(payload["boxThreshold"].as_f64().unwrap(), 22.51));
        assert_eq!(payload["discovery"][0]["boxMin"], 7.0);
        assert!(payload["indices"][0]["partialCorrelation"].as_f64().unwrap() > 0.99);
    }
}
