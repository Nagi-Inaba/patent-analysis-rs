//! Canonical projector classical MDS; no BLAS or optional native runtime.
use super::*;
#[cfg(test)]
#[path = "inventor_mds_oracles.rs"]
mod oracles;
type Matrix = Vec<Vec<f64>>;
fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn norm(a: &[f64]) -> f64 {
    dot(a, a).sqrt()
}
fn zero(n: usize, m: usize) -> Matrix {
    vec![vec![0.0; m]; n]
}
/// Cyclic symmetric Jacobi. Columns of the second return value are eigenvectors.
fn eigen(input: &Matrix) -> R<(Vec<f64>, Matrix)> {
    let n = input.len();
    require(
        input
            .iter()
            .all(|r| r.len() == n && r.iter().all(|x| x.is_finite())),
    )?;
    let mut a = input.clone();
    let mut v = zero(n, n);
    for (k, row) in v.iter_mut().enumerate() {
        row[k] = 1.0;
    }
    if n <= 1 {
        return Ok(((0..n).map(|k| a[k][k]).collect(), v));
    }
    let scale = a.iter().flatten().fold(0.0f64, |x, y| x.max(y.abs()));
    if scale == 0.0 {
        return Ok((vec![0.0; n], v));
    }
    let mut converged = false;
    for sweep in 0..100 {
        let mut maximum = 0.0f64;
        for (p, row) in a.iter().enumerate() {
            for x in row.iter().skip(p + 1) {
                maximum = maximum.max(x.abs());
            }
        }
        if maximum <= scale * f64::EPSILON * 0.05 {
            converged = true;
            break;
        }
        let threshold = if sweep < 4 {
            maximum * 0.1
        } else {
            scale * f64::EPSILON * 0.01
        };
        for p in 0..n - 1 {
            for q in p + 1..n {
                let apq = a[p][q];
                if apq.abs() <= threshold {
                    continue;
                }
                let tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                let t = if tau >= 0.0 {
                    1.0 / (tau + (1.0 + tau * tau).sqrt())
                } else {
                    -1.0 / (-tau + (1.0 + tau * tau).sqrt())
                };
                let c = 1.0 / (1.0 + t * t).sqrt();
                let sn = t * c;
                let app = a[p][p];
                let aqq = a[q][q];
                a[p][p] = app - t * apq;
                a[q][q] = aqq + t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for k in 0..n {
                    if k != p && k != q {
                        let akp = a[k][p];
                        let akq = a[k][q];
                        let x = c * akp - sn * akq;
                        let y = sn * akp + c * akq;
                        a[k][p] = x;
                        a[p][k] = x;
                        a[k][q] = y;
                        a[q][k] = y;
                    }
                    let vkp = v[k][p];
                    let vkq = v[k][q];
                    v[k][p] = c * vkp - sn * vkq;
                    v[k][q] = sn * vkp + c * vkq;
                }
            }
        }
    }
    require(converged)?;
    let values = (0..n).map(|k| a[k][k]).collect::<Vec<_>>();
    require(values.iter().all(|x| x.is_finite()))?;
    Ok((values, v))
}
fn block(gram: &Matrix, vectors: &Matrix, tolerance: f64) -> R<Matrix> {
    let n = gram.len();
    let width = vectors.first().map_or(0, Vec::len);
    let mut projector = zero(n, n);
    for i in 0..n {
        for j in 0..n {
            projector[i][j] = dot(&vectors[i], &vectors[j]);
        }
    }
    let basis_tolerance = 64.0 * n as f64 * f64::EPSILON;
    let mut basis: Vec<Vec<f64>> = vec![];
    for pivot in 0..n {
        let mut residual = (0..n).map(|j| projector[j][pivot]).collect::<Vec<_>>();
        for _ in 0..2 {
            for q in &basis {
                let product = dot(q, &residual);
                for (k, r) in residual.iter_mut().enumerate() {
                    *r -= product * q[k];
                }
            }
        }
        let length = norm(&residual);
        if length <= basis_tolerance {
            continue;
        }
        let sign = if residual[pivot] < 0.0 { -1.0 } else { 1.0 };
        for r in &mut residual {
            *r = *r / length * sign;
        }
        basis.push(residual);
        if basis.len() == width {
            break;
        }
    }
    require(basis.len() == width)?;
    let mut orthogonal_error = 0.0;
    for (a, qa) in basis.iter().enumerate() {
        for (b, qb) in basis.iter().enumerate() {
            orthogonal_error += (dot(qa, qb) - if a == b { 1.0 } else { 0.0 }).powi(2);
        }
    }
    let mut projector_error = 0.0;
    for i in 0..n {
        for j in 0..n {
            projector_error +=
                (basis.iter().map(|q| q[i] * q[j]).sum::<f64>() - projector[i][j]).powi(2);
        }
    }
    require(
        orthogonal_error.sqrt() <= basis_tolerance * 10.0
            && projector_error.sqrt() <= basis_tolerance * 10.0,
    )?;
    let gram_basis = basis
        .iter()
        .map(|q| gram.iter().map(|row| dot(row, q)).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut h = zero(width, width);
    for a in 0..width {
        for b in 0..width {
            h[a][b] = dot(&basis[a], &gram_basis[b]);
        }
    }
    for a in 0..width {
        for b in 0..a {
            let average = (h[a][b] + h[b][a]) / 2.0;
            h[a][b] = average;
            h[b][a] = average;
        }
    }
    let (values, v) = eigen(&h)?;
    require(values.iter().all(|x| *x >= -tolerance))?;
    let mut root = zero(width, width);
    for a in 0..width {
        for b in 0..width {
            root[a][b] = (0..width)
                .map(|k| v[a][k] * values[k].max(0.0).sqrt() * v[b][k])
                .sum();
        }
    }
    let mut output = zero(n, width);
    for i in 0..n {
        for j in 0..width {
            output[i][j] = (0..width).map(|k| basis[k][i] * root[k][j]).sum();
        }
    }
    Ok(output)
}
pub(super) fn project(features: &[Value]) -> R<Value> {
    require(features.len() <= 200)?;
    people(features)?;
    let mut rows = features.iter().collect::<Vec<_>>();
    rows.sort_by(|a, b| {
        a["person_key"][0]
            .as_str()
            .cmp(&b["person_key"][0].as_str())
            .then_with(|| {
                a["person_key"][1]
                    .as_str()
                    .cmp(&b["person_key"][1].as_str())
            })
    });
    let mut widths = BTreeSet::new();
    let mut valid = vec![];
    let mut raw = vec![];
    for row in &rows {
        let values = arr(&row["values"])?.iter().map(n).collect::<R<Vec<_>>>()?;
        require(values.len() <= 128 && values.iter().all(|v| *v >= 0.0))?;
        widths.insert(values.len());
        if !truth(&row["undefined_reason"]) && values.iter().any(|v| *v != 0.0) {
            valid.push(*row);
            raw.push(values);
        }
    }
    require(widths.len() <= 1)?;
    let mut coordinates: BTreeMap<String, [f64; 2]> = BTreeMap::new();
    let mut rank = 0usize;
    let mut tolerance = 0.0;
    let mut stress = None;
    let mut energy = None;
    let mut cut_group = false;
    if !valid.is_empty() {
        let n = valid.len();
        let width = raw[0].len();
        let mut normalized = raw.clone();
        for row in &mut normalized {
            let length = norm(row);
            require(length.is_finite() && length != 0.0)?;
            for x in row {
                *x /= length;
            }
        }
        let mean = (0..width)
            .map(|k| normalized.iter().map(|row| row[k]).sum::<f64>() / n as f64)
            .collect::<Vec<_>>();
        let centered = normalized
            .iter()
            .map(|row| {
                row.iter()
                    .zip(&mean)
                    .map(|(v, m)| v - m)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut gram = zero(n, n);
        for a in 0..n {
            for b in 0..n {
                gram[a][b] = dot(&centered[a], &centered[b]);
            }
        }
        let (values, vectors) = eigen(&gram)?;
        let mut order = (0..n).collect::<Vec<_>>();
        order.sort_by(|a, b| values[*b].total_cmp(&values[*a]));
        let ordered_values = order.iter().map(|k| values[*k]).collect::<Vec<_>>();
        tolerance = 64.0
            * n as f64
            * f64::EPSILON
            * ordered_values.iter().fold(1.0f64, |v, e| v.max(e.abs()));
        require(ordered_values.iter().all(|v| *v >= -tolerance))?;
        rank = ordered_values.iter().filter(|v| **v > tolerance).count();
        let mut full = zero(n, 0);
        let mut first = 0;
        while first < rank {
            let mut end = first + 1;
            while end < rank && ordered_values[first] - ordered_values[end] <= tolerance {
                end += 1;
            }
            let subset = vectors
                .iter()
                .map(|row| {
                    order[first..end]
                        .iter()
                        .map(|k| row[*k])
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let canonical_block = block(&gram, &subset, tolerance)?;
            for (a, row) in full.iter_mut().enumerate() {
                row.extend_from_slice(&canonical_block[a]);
            }
            if first < 2 && 2 < end {
                cut_group = true;
            }
            first = end;
        }
        let mut xy = zero(n, 2);
        for a in 0..n {
            for k in 0..rank.min(2) {
                xy[a][k] = full[a][k];
            }
            coordinates.insert(
                s(&valid[a]["person_token"])?.to_owned(),
                [rounded(xy[a][0])?, rounded(xy[a][1])?],
            );
        }
        let mut numerator = 0.0;
        let mut denominator = 0.0;
        for a in 0..n {
            for b in a + 1..n {
                let target_squared = normalized[a]
                    .iter()
                    .zip(&normalized[b])
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f64>()
                    .max(0.0);
                let projected =
                    ((xy[a][0] - xy[b][0]).powi(2) + (xy[a][1] - xy[b][1]).powi(2)).sqrt();
                denominator += target_squared;
                numerator += (projected - target_squared.sqrt()).powi(2);
            }
        }
        if denominator > tolerance {
            stress = Some(rounded((numerator / denominator).sqrt())?);
        }
        let energy_denominator = ordered_values[..rank].iter().sum::<f64>();
        if energy_denominator > tolerance {
            energy = Some(rounded(
                xy.iter().flatten().map(|v| v * v).sum::<f64>() / energy_denominator,
            )?);
        }
    }
    let mut coincident: BTreeMap<(u64, u64), Vec<String>> = BTreeMap::new();
    for row in &valid {
        let t = s(&row["person_token"])?;
        let xy = coordinates[t];
        coincident
            .entry((xy[0].to_bits(), xy[1].to_bits()))
            .or_default()
            .push(t.to_owned());
    }
    let mut offsets = BTreeMap::new();
    for members in coincident.values() {
        for (idx, t) in members.iter().enumerate() {
            offsets.insert(
                t.clone(),
                [
                    if members.len() > 1 {
                        rounded(0.01 * (idx as f64 - (members.len() - 1) as f64 / 2.0))?
                    } else {
                        0.0
                    },
                    0.0,
                ],
            );
        }
    }
    let mut points = vec![];
    for row in rows {
        let t = s(&row["person_token"])?;
        let reason = if truth(&row["undefined_reason"]) {
            row["undefined_reason"].clone()
        } else if coordinates.contains_key(t) {
            Value::Null
        } else {
            json!("zero_vector")
        };
        points.push(json!({"person_token":t,"raw_coordinates":coordinates.get(t),"display_offset":offsets.get(t),"undefined_reason":reason}));
    }
    Ok(
        json!({"points":points,"distortion":{"stress":stress,"retained_energy":energy,"undefined_reason":if valid.is_empty(){json!("no_nonzero_profiles")}else if stress.is_some()&&energy.is_some(){Value::Null}else{json!("zero_distance_and_energy")}},"basis":{"algorithm":"canonical_projector_classical_mds.v1","rank":rank,"eigenvalue_tolerance":tolerance,"cut_eigenspace":cut_group,"distance":"unit_vector_chord","precision":12,"offset_basis":"coincident_rounded_projection_display_only"}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jacobi_reconstructs_symmetric_matrix() {
        let a = vec![
            vec![2.0, 1.0, 0.0],
            vec![1.0, 3.0, 1.0],
            vec![0.0, 1.0, 4.0],
        ];
        let (w, v) = eigen(&a).unwrap();
        for i in 0..3 {
            for j in 0..3 {
                let restored = (0..3).map(|k| v[i][k] * w[k] * v[j][k]).sum::<f64>();
                assert!((a[i][j] - restored).abs() < 1e-13);
            }
        }
    }
    #[test]
    fn duplicate_profiles_keep_display_offsets_separate() {
        let rows=(0..3).map(|i|json!({"person_key":["id",i.to_string()],"person_token":format!("[\"id\",\"{i}\"]"),"values":[1.0,0.0],"undefined_reason":null})).collect::<Vec<_>>();
        let layout = project(&rows).unwrap();
        assert_eq!(layout["points"][0]["raw_coordinates"], json!([0.0, 0.0]));
        assert_eq!(layout["points"][0]["display_offset"], json!([-0.01, 0.0]));
        assert_eq!(layout["points"][2]["display_offset"], json!([0.01, 0.0]));
        assert!(layout["distortion"]["stress"].is_null());
    }
    #[test]
    #[allow(clippy::approx_constant)] // Frozen twelve-decimal DTO, not a calculation constant.
    fn repeated_eigenspace_uses_projector_pivots() {
        let rows=(0..3).map(|i|{let mut values=vec![0.0;3];values[i]=1.0;json!({"person_key":["id",i.to_string()],"person_token":format!("[\"id\",\"{i}\"]"),"values":values,"undefined_reason":null})}).collect::<Vec<_>>();
        let layout = project(&rows).unwrap();
        assert_eq!(layout["basis"]["rank"], 2);
        assert_eq!(
            layout["points"][0]["raw_coordinates"],
            json!([0.816496580928, 0.0])
        );
        assert_eq!(
            layout["points"][1]["raw_coordinates"],
            json!([-0.408248290464, 0.707106781187])
        );
    }
    #[test]
    fn frozen_numpy_rank_three_fixture() {
        let values = [[1., 2., 3.], [4., 5., 6.], [2., 0., 1.], [0., 0., 1.]];
        let rows = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                json!({
                    "person_key":["id",i.to_string()], "person_token":format!("[\"id\",\"{i}\"]"),
                    "values":v,"undefined_reason":null
                })
            })
            .collect::<Vec<_>>();
        let layout = project(&rows).unwrap();
        let coordinates = arr(&layout["points"])
            .unwrap()
            .iter()
            .map(|p| p["raw_coordinates"].clone())
            .collect::<Vec<_>>();
        assert_eq!(
            coordinates,
            json!([
                [0.188839548513, 0.233749286626],
                [-0.026090873894, 0.301135570942],
                [-0.601476645377, -0.190717023869],
                [0.438727970757, -0.344167833698]
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        assert_eq!(
            layout["distortion"],
            json!({"stress":3.70618e-7,"retained_energy":0.999999817577,"undefined_reason":null})
        );
    }
}
