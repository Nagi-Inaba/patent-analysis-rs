//! Pure full-graph metrics; vertex indices follow ascending PersonKey order.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, ToPrimitive, Zero};
use serde_json::{Value, json};

use super::numeric::{checked, fsum, round_float};
use crate::InspectError;

pub(crate) type Adjacency = Vec<BTreeMap<usize, BigRational>>;

pub(crate) fn betweenness(
    adjacency: &Adjacency,
    weighted: bool,
) -> Result<Vec<BigRational>, InspectError> {
    let n = adjacency.len();
    let mut totals = vec![BigRational::zero(); n];
    for source in 0..n {
        let mut predecessors = vec![Vec::new(); n];
        let mut sigma = vec![BigInt::zero(); n];
        sigma[source] = BigInt::one();
        let mut distance = vec![None; n];
        distance[source] = Some(BigRational::zero());
        let mut stack = Vec::new();
        let mut queue = BinaryHeap::from([Reverse((BigRational::zero(), source))]);
        let mut settled = vec![false; n];
        while let Some(Reverse((current_distance, node))) = queue.pop() {
            if settled[node] {
                continue;
            }
            settled[node] = true;
            stack.push(node);
            for (&neighbor, strength) in &adjacency[node] {
                if neighbor >= n || (weighted && strength.is_zero()) {
                    return Err(InspectError::Invalid);
                }
                let cost = if weighted {
                    strength.recip()
                } else {
                    BigRational::one()
                };
                let candidate = checked(&current_distance + cost)?;
                if distance[neighbor]
                    .as_ref()
                    .is_none_or(|prior| &candidate < prior)
                {
                    distance[neighbor] = Some(candidate.clone());
                    sigma[neighbor] = sigma[node].clone();
                    predecessors[neighbor] = vec![node];
                    queue.push(Reverse((candidate, neighbor)));
                } else if distance[neighbor].as_ref() == Some(&candidate) {
                    let paths = sigma[node].clone();
                    sigma[neighbor] += paths;
                    predecessors[neighbor].push(node);
                }
            }
        }
        let mut dependency = vec![BigRational::zero(); n];
        for node in stack.into_iter().rev() {
            for &parent in &predecessors[node] {
                let share = BigRational::new(sigma[parent].clone(), sigma[node].clone());
                dependency[parent] = checked(
                    &dependency[parent] + share * (BigRational::one() + &dependency[node]),
                )?;
            }
            if node != source {
                totals[node] = checked(&totals[node] + &dependency[node])?;
            }
        }
    }
    if n <= 2 {
        return Ok(vec![BigRational::zero(); n]);
    }
    let denominator = BigRational::from_integer(BigInt::from((n - 1) * (n - 2)));
    totals
        .into_iter()
        .map(|value| checked(value / &denominator))
        .collect()
}

pub(crate) fn page_rank(
    adjacency: &Adjacency,
    max_iterations: usize,
) -> Result<(Vec<f64>, Value), InspectError> {
    let n = adjacency.len();
    if n == 0 {
        return Ok((Vec::new(), json!({"iterations": 0, "residual": 0.0})));
    }
    // These sums and transition quotients intentionally have no extra 128-bit
    // checks: Python applies the graph strength boundary before this kernel.
    let strengths: Vec<BigRational> = adjacency
        .iter()
        .map(|neighbors| neighbors.values().cloned().sum())
        .collect();
    let mut transitions = Vec::with_capacity(n);
    for (index, neighbors) in adjacency.iter().enumerate() {
        let mut row = Vec::new();
        for (&target, weight) in neighbors {
            if target >= n || strengths[index].is_zero() {
                return Err(InspectError::Invalid);
            }
            let probability = (weight / &strengths[index])
                .to_f64()
                .filter(|value| value.is_finite())
                .ok_or(InspectError::Invalid)?;
            row.push((target, probability));
        }
        transitions.push(row);
    }
    let mut values = vec![1.0 / n as f64; n];
    for iteration in 1..=max_iterations {
        let dangling = fsum(
            values
                .iter()
                .enumerate()
                .filter(|(index, _)| strengths[*index].is_zero())
                .map(|(_, &value)| value),
        )?;
        let base = (0.15 + 0.85 * dangling) / n as f64;
        let mut next = vec![base; n];
        for source in 0..n {
            for &(target, probability) in &transitions[source] {
                next[target] += 0.85 * values[source] * probability;
            }
        }
        let residual = fsum(
            next.iter()
                .zip(&values)
                .map(|(next, previous)| (next - previous).abs()),
        )?;
        if next.iter().any(|value| !value.is_finite() || *value < 0.0)
            || (fsum(next.iter().copied())? - 1.0).abs() > 1e-12
        {
            return Err(InspectError::Invalid);
        }
        if residual <= 1e-12 {
            // Deliberately return the previous iterate, exactly as the oracle.
            return Ok((
                values,
                json!({"iterations": iteration, "residual": round_float(residual)?}),
            ));
        }
        values = next;
    }
    Err(InspectError::Invalid)
}

pub(crate) fn components(adjacency: &Adjacency) -> Vec<Vec<usize>> {
    let mut remaining = vec![true; adjacency.len()];
    let mut groups = Vec::new();
    while let Some(first) = remaining.iter().position(|&value| value) {
        let mut pending = vec![first];
        let mut found = vec![false; adjacency.len()];
        while let Some(node) = pending.pop() {
            if !found[node] {
                found[node] = true;
                pending.extend(
                    adjacency[node]
                        .keys()
                        .copied()
                        .filter(|&neighbor| !found[neighbor]),
                );
            }
        }
        let group: Vec<_> = found
            .into_iter()
            .enumerate()
            .filter_map(|(index, present)| {
                if present {
                    remaining[index] = false;
                    Some(index)
                } else {
                    None
                }
            })
            .collect();
        groups.push(group);
    }
    groups.sort_unstable();
    groups
}

pub(crate) fn communities(
    adjacency: &Adjacency,
    method: &str,
) -> Result<Vec<Vec<usize>>, InspectError> {
    if method == "connected_components" {
        return Ok(components(adjacency));
    }
    if method != "greedy_modularity" {
        return Err(InspectError::Invalid);
    }
    let mut groups: BTreeMap<_, _> = (0..adjacency.len())
        .map(|index| (index, vec![index]))
        .collect();
    let mut degree: Vec<BigRational> = adjacency
        .iter()
        .map(|neighbors| neighbors.values().cloned().sum())
        .collect();
    let two = BigRational::from_integer(2.into());
    let mass: BigRational = degree.iter().cloned().sum::<BigRational>() / &two;
    let mut cross: BTreeMap<_, _> = adjacency
        .iter()
        .enumerate()
        .flat_map(|(source, neighbors)| {
            neighbors
                .iter()
                .filter(move |(target, _)| source < **target)
                .map(move |(&target, weight)| ((source, target), weight.clone()))
        })
        .collect();
    if !mass.is_zero() {
        while !cross.is_empty() {
            let mut best: Option<(BigRational, usize, usize)> = None;
            for (&(p, q), weight) in &cross {
                let gain =
                    checked(weight / &mass - &degree[p] * &degree[q] / (&two * &mass * &mass))?;
                let replace = best.as_ref().is_none_or(|(previous, a, b)| {
                    gain > *previous
                        || (gain == *previous
                            && (&groups[&p], &groups[&q]) < (&groups[a], &groups[b]))
                });
                if replace {
                    best = Some((gain, p, q));
                }
            }
            let (gain, p, q) = best.expect("nonempty cross edges");
            if gain <= BigRational::zero() {
                break;
            }
            let removed = groups.remove(&q).ok_or(InspectError::Invalid)?;
            let joined = groups.get_mut(&p).ok_or(InspectError::Invalid)?;
            joined.extend(removed);
            joined.sort_unstable();
            let old_degree = std::mem::replace(&mut degree[q], BigRational::zero());
            degree[p] += old_degree;
            cross.remove(&(p, q));
            let mut updated: BTreeMap<(usize, usize), BigRational> = BTreeMap::new();
            for ((a, b), weight) in cross {
                let a = if a == q { p } else { a };
                let b = if b == q { p } else { b };
                let pair = if a < b { (a, b) } else { (b, a) };
                *updated.entry(pair).or_default() += weight;
            }
            cross = updated;
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_unstable();
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(n: usize, edges: &[(usize, usize, i64)]) -> Adjacency {
        let mut adjacency = vec![BTreeMap::new(); n];
        for &(a, b, weight) in edges {
            adjacency[a].insert(b, BigRational::from_integer(weight.into()));
            adjacency[b].insert(a, BigRational::from_integer(weight.into()));
        }
        adjacency
    }

    #[test]
    fn reciprocal_strength_brandes_matches_exact_oracle() {
        let triangle = graph(3, &[(0, 1, 10), (1, 2, 10), (0, 2, 1)]);
        assert_eq!(
            betweenness(&triangle, false).unwrap(),
            vec![BigRational::zero(); 3]
        );
        assert_eq!(
            betweenness(&triangle, true).unwrap(),
            vec![BigRational::zero(), BigRational::one(), BigRational::zero()]
        );
        let chain = graph(4, &[(0, 1, 1), (1, 2, 1)]);
        assert_eq!(
            betweenness(&chain, false).unwrap()[1],
            BigRational::new(1.into(), 3.into())
        );
    }

    #[test]
    fn pagerank_returns_previous_iterate_with_cpython_bits() {
        let chain = graph(4, &[(0, 1, 1), (1, 2, 1)]);
        let (values, convergence) = page_rank(&chain, 1000).unwrap();
        assert_eq!(convergence, json!({"iterations": 165, "residual": 1e-12}));
        assert_eq!(
            values
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            vec![
                0x3fcf_4cc4_5d92_05fd,
                0x3fdd_a70a_df61_c93d,
                0x3fcf_4cc4_5d92_05fd,
                0x3fa8_6186_1861_8618
            ]
        );
        assert!(page_rank(&chain, 1).is_err());
        assert_eq!(
            page_rank(&Vec::new(), 1000).unwrap(),
            (Vec::new(), json!({"iterations": 0, "residual": 0.0}))
        );
    }

    #[test]
    fn deterministic_components_and_exact_modularity_ties() {
        let cycle = graph(4, &[(0, 1, 1), (0, 2, 1), (1, 3, 1), (2, 3, 1)]);
        assert_eq!(
            communities(&cycle, "greedy_modularity").unwrap(),
            vec![vec![0, 1], vec![2, 3]]
        );
        let chain = graph(4, &[(0, 1, 1), (1, 2, 1)]);
        assert_eq!(components(&chain), vec![vec![0, 1, 2], vec![3]]);
        assert_eq!(
            communities(&chain, "greedy_modularity").unwrap(),
            vec![vec![0, 1, 2], vec![3]]
        );
        assert!(communities(&chain, "unknown").is_err());
    }
}
