use super::*;
type Key = (i64, String);
fn applicants(v: &Value) -> R<String> {
    let text = strings(v)?.join(" / ");
    require(super::super::text::safe(&text) && text.nfc().eq(text.chars()))?;
    let mut output = String::new();
    let mut length = 0;
    for (idx, c) in super::super::text::clusters(&text).into_iter().enumerate() {
        if idx >= 27 || length + c.chars().count() > 256 {
            return Ok(output + "…");
        }
        output.push_str(c);
        length += c.chars().count();
    }
    Ok(output)
}
pub(super) fn project(data: &Value) -> R<Value> {
    let observations = arr(&data["observations"])?;
    let keys = observations
        .iter()
        .map(|o| Ok((i(&o["year"])?, s(&o["inventor"])?.to_owned())))
        .collect::<R<Vec<_>>>()?;
    let sorted: Vec<_> = keys
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    require(keys == sorted)?;
    let names: Vec<_> = keys
        .iter()
        .map(|(_, n)| n.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let years: Vec<_> = keys
        .iter()
        .map(|(y, _)| *y)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    require(
        arr(&data["years"])?.iter().all(|y| y.as_i64().is_some())
            && names.len() <= 20
            && (years.is_empty() || years[years.len() - 1] - years[0] < 12)
            && json!(years) == data["years"],
    )?;
    let indexed: BTreeMap<_, _> = keys.iter().cloned().zip(observations).collect();
    let mut summary = vec![];
    for name in &names {
        let relevant: Vec<_> = indexed.iter().filter(|((_, n), _)| n == name).collect();
        let count = relevant
            .iter()
            .map(|(_, o)| i(&o["count"]))
            .collect::<R<Vec<_>>>()?
            .into_iter()
            .sum::<i64>();
        summary.push(json!({"inventor":name,"count":count,"first_year":relevant.first().ok_or(RenderError::Invalid)?.0.0,"last_year":relevant.last().ok_or(RenderError::Invalid)?.0.0}));
    }
    require(equal(&json!(summary), &data["inventors"]))?;
    let mut associations: BTreeMap<Key, Vec<String>> = BTreeMap::new();
    let mut occupied = BTreeSet::new();
    let mut affiliation_total = 0i128;
    for a in arr(&data["affiliations"])? {
        let key = (i(&a["year"])?, s(&a["inventor"])?.to_owned());
        let o = *indexed.get(&key).ok_or(RenderError::Invalid)?;
        let name = s(&a["applicant"])?;
        let count = i(&a["count"])?;
        require(
            occupied.insert((key.clone(), name.to_owned()))
                && count >= 1
                && count <= i(&o["count"])? - i(&o["missing_applicant_rows"])?,
        )?;
        associations.entry(key).or_default().push(name.to_owned());
        affiliation_total += i128::from(count);
    }
    let total = observations
        .iter()
        .map(|o| i(&o["count"]).map(i128::from))
        .collect::<R<Vec<_>>>()?
        .into_iter()
        .sum::<i128>();
    let visible = i(&data["population"]["visible_rows"])?;
    require((visible != 0) == !observations.is_empty() && total >= i128::from(visible))?;
    for (key, o) in &indexed {
        let count = i(&o["count"])?;
        let missing = i(&o["missing_applicant_rows"])?;
        let mut expected = associations.get(key).cloned().unwrap_or_default();
        expected.sort();
        require(
            count <= visible
                && missing >= 0
                && missing <= count
                && json!(expected) == o["applicants"]
                && truth(&o["applicants"]) == (missing < count),
        )?;
    }
    let mut edges = BTreeSet::new();
    let mut edge_total = 0i128;
    for e in arr(&data["co_inventions"])? {
        let y = i(&e["year"])?;
        let a = s(&e["source"])?;
        let b = s(&e["target"])?;
        let first = *indexed
            .get(&(y, a.to_owned()))
            .ok_or(RenderError::Invalid)?;
        let second = *indexed
            .get(&(y, b.to_owned()))
            .ok_or(RenderError::Invalid)?;
        let c = i(&e["count"])?;
        require(
            a < b
                && edges.insert((y, a.to_owned(), b.to_owned()))
                && c >= 1
                && c <= i(&first["count"])?.min(i(&second["count"])?),
        )?;
        edge_total += i128::from(c);
    }
    require(i128::from(i(&data["contributions"])?) == total + edge_total + affiliation_total)?;
    let mut clusters = vec![];
    let mut membership: BTreeMap<Key, String> = BTreeMap::new();
    for year in &years {
        let mut remaining: BTreeSet<_> = keys
            .iter()
            .filter(|(y, _)| y == year)
            .map(|(_, n)| n.clone())
            .collect();
        let mut adjacency: BTreeMap<String, BTreeSet<String>> = remaining
            .iter()
            .cloned()
            .map(|n| (n, BTreeSet::new()))
            .collect();
        for (y, a, b) in &edges {
            if y == year {
                adjacency
                    .get_mut(a)
                    .ok_or(RenderError::Invalid)?
                    .insert(b.clone());
                adjacency
                    .get_mut(b)
                    .ok_or(RenderError::Invalid)?
                    .insert(a.clone());
            }
        }
        let mut cluster = 0;
        while let Some(first) = remaining.first().cloned() {
            let mut pending = vec![first];
            let mut members = BTreeSet::new();
            while let Some(name) = pending.pop() {
                if members.insert(name.clone()) {
                    pending.extend(
                        adjacency[&name]
                            .iter()
                            .filter(|n| !members.contains(*n))
                            .cloned(),
                    );
                }
            }
            for name in &members {
                remaining.remove(name);
            }
            cluster += 1;
            let id = format!("{year}:{cluster}");
            clusters.push(json!({"cluster_id":id,"year":year,"members":members}));
            for name in members {
                membership.insert((*year, name), id.clone());
            }
        }
    }
    let mut flows: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for ((year, name), source) in &membership {
        if let Some(target) = membership.get(&(year + 1, name.clone())) {
            flows
                .entry((source.clone(), target.clone()))
                .or_default()
                .push(name.clone());
        }
    }
    let mut outgoing: BTreeMap<&str, usize> = BTreeMap::new();
    let mut incoming = outgoing.clone();
    for (a, b) in flows.keys() {
        *outgoing.entry(a).or_default() += 1;
        *incoming.entry(b).or_default() += 1;
    }
    let mut links = vec![];
    for ((a, b), mut names) in flows.clone() {
        names.sort();
        links.push(json!({"source":a,"target":b,"inventors":names,"count":names.len(),"split":outgoing[a.as_str()]>1,"merge":incoming[b.as_str()]>1}));
    }
    let mut changes = vec![];
    let mut previous: BTreeMap<&str, (&Key, &Value)> = BTreeMap::new();
    for (key, o) in &indexed {
        if let Some((before_key, before)) = previous.get(key.1.as_str()) {
            let known =
                i(&before["missing_applicant_rows"])? == 0 && i(&o["missing_applicant_rows"])? == 0;
            let a = strings(&before["applicants"])?
                .into_iter()
                .collect::<BTreeSet<_>>();
            let b = strings(&o["applicants"])?
                .into_iter()
                .collect::<BTreeSet<_>>();
            let added = if known {
                b.difference(&a).cloned().collect::<Vec<_>>()
            } else {
                vec![]
            };
            let removed = if known {
                a.difference(&b).cloned().collect::<Vec<_>>()
            } else {
                vec![]
            };
            let status = if !known {
                "unknown"
            } else if !added.is_empty() || !removed.is_empty() {
                "changed"
            } else {
                "unchanged"
            };
            changes.push(json!({"inventor":key.1,"from_year":before_key.0,"to_year":key.0,"gap_years":key.0-before_key.0-1,"from_cluster":membership[*before_key],"to_cluster":membership[key],"status":status,"added_applicants":added,"removed_applicants":removed}));
        }
        previous.insert(&key.1, (key, *o));
    }
    require(
        equal(&json!(clusters), &data["clusters"])
            && equal(&json!(links), &data["cluster_links"])
            && equal(&json!(changes), &data["affiliation_changes"]),
    )?;
    for (key, o) in &indexed {
        require(o["cluster_id"] == membership[key])?;
    }
    let calendar = if years.is_empty() {
        vec![]
    } else {
        (years[0]..=years[years.len() - 1]).collect::<Vec<_>>()
    };
    let positions = indexed
        .keys()
        .enumerate()
        .map(|(idx, k)| (k.clone(), idx))
        .collect::<BTreeMap<_, _>>();
    let statuses = changes
        .iter()
        .map(|c| {
            Ok((
                (i(&c["to_year"])?, s(&c["inventor"])?.to_owned()),
                s(&c["status"])?,
            ))
        })
        .collect::<R<BTreeMap<_, _>>>()?;
    let mut nodes = vec![];
    for ((year, name), o) in &indexed {
        let key = (*year, name.clone());
        let cluster = s(&o["cluster_id"])?
            .split_once(':')
            .ok_or(RenderError::Invalid)?
            .1
            .parse::<usize>()
            .map_err(|_| RenderError::Invalid)?;
        require(cluster > 0)?;
        nodes.push(json!({"x":calendar.iter().position(|y|y==year).ok_or(RenderError::Invalid)?,"y":names.iter().position(|n|n==name).ok_or(RenderError::Invalid)?,"cluster":cluster-1,"count":o["count"],"applicants":applicants(&o["applicants"] )?,"changed":statuses.get(&key)==Some(&"changed"),"unknown":truth(&o["missing_applicant_rows"])||statuses.get(&key)==Some(&"unknown")}));
    }
    let mut projected_links = vec![];
    for c in changes {
        let name = s(&c["inventor"])?;
        projected_links.push(json!({"source":positions[&(i(&c["from_year"])?,name.to_owned())],"target":positions[&(i(&c["to_year"])?,name.to_owned())],"gap":i(&c["gap_years"])? >0}));
    }
    Ok(
        json!({"kind":"tracking","years":calendar,"inventors":names,"nodes":nodes,"links":projected_links,"context":"色とC番号: 同一年の共発明クラスタ / ◇: 出願人の変化 / 白抜き: 比較不明 / 破線: 未観測年あり"}),
    )
}
