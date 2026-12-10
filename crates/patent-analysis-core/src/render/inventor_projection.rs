use super::*;
pub(super) fn project(id: &str, data: &Value) -> R<Value> {
    let stats = &data["statistics"];
    match id {
        "inventor-network.v1" => network(stats, false),
        "inventor-ego-network.v1" => network(stats, true),
        "inventor-technology.v1" => technology(stats),
        "inventor-activity.v1" => activity(stats),
        "inventor-cluster-flow.v1" => alluvial(stats),
        "inventor-similarity.v1" => similarity(stats),
        "inventor-impact.v1" => impact(stats),
        "inventor-mobility.v1" => mobility::timeline(stats),
        "inventor-mobility-flow.v1" => mobility::flow(stats),
        _ => Err(RenderError::Invalid),
    }
}
fn network(stats: &Value, ego: bool) -> R<Value> {
    let original = arr(&stats["nodes"])?;
    let identities = people(original)?;
    require(original.len() <= 200)?;
    let mut activity = BTreeMap::new();
    let mut strengths = BTreeMap::new();
    let mut adjacency = BTreeMap::new();
    for node in original {
        let t = s(&node["person_token"])?;
        activity.insert(t, exact(&node["activity"])?);
        exact(&node["strength"])?;
        strengths.insert(t, BigRational::zero());
        adjacency.insert(t, BTreeSet::new());
    }
    let mut occupied = BTreeSet::new();
    let mut weighted = vec![];
    for edge in arr(&stats["edges"])? {
        let a = s(&edge["source"])?;
        let b = s(&edge["target"])?;
        require(
            identities.contains_key(a)
                && identities.contains_key(b)
                && a != b
                && occupied.insert((a.min(b), a.max(b))),
        )?;
        let weight = exact(&edge["weight"])?;
        require(!weight.is_zero())?;
        adjacency.get_mut(a).ok_or(RenderError::Invalid)?.insert(b);
        adjacency.get_mut(b).ok_or(RenderError::Invalid)?.insert(a);
        *strengths.get_mut(a).ok_or(RenderError::Invalid)? += &weight;
        *strengths.get_mut(b).ok_or(RenderError::Invalid)? += &weight;
        weighted.push((edge, weight));
    }
    for node in original {
        let t = s(&node["person_token"])?;
        let degree = i(&node["degree"])?;
        let strength = exact(&node["strength"])?;
        require(if ego {
            degree >= adjacency[t].len() as i64 && strength >= strengths[t]
        } else {
            degree == adjacency[t].len() as i64 && strength == strengths[t]
        })?;
    }
    if !ego && !original.is_empty() {
        require(
            (sum(original
                .iter()
                .map(|r| n(&r["pagerank"]))
                .collect::<R<Vec<_>>>()?)?
                - 1.0)
                .abs()
                <= original.len() as f64 * 0.5e-12 + 1e-12,
        )?;
    }
    let mut hops = BTreeMap::new();
    let focus = if ego {
        Some(token(&stats["focus"])?)
    } else {
        None
    };
    if let Some(focus) = &focus {
        let depth = i(&stats["hops"])?;
        require(identities.contains_key(focus) && [1, 2, 3].contains(&depth))?;
        hops.insert(focus.as_str(), 0i64);
        for d in 1..=depth {
            let previous: Vec<_> = hops
                .iter()
                .filter_map(|(t, h)| (*h == d - 1).then_some(*t))
                .collect();
            for t in previous {
                for partner in &adjacency[t] {
                    hops.entry(*partner).or_insert(d);
                }
            }
        }
        let supplied = arr(&stats["hop_membership"])?;
        let map = supplied
            .iter()
            .map(|h| Ok((s(&h["person_token"])?, i(&h["hop"])?)))
            .collect::<R<BTreeMap<_, _>>>()?;
        require(supplied.len() == hops.len() && hops.len() == identities.len() && map == hops)?;
    }
    let mut ordered: Vec<_> = original.iter().collect();
    ordered.sort_by(|a, b| {
        let ta = a["person_token"].as_str().unwrap_or("");
        let tb = b["person_token"].as_str().unwrap_or("");
        let h = if ego {
            hops[ta].cmp(&hops[tb])
        } else {
            std::cmp::Ordering::Equal
        };
        h.then_with(|| activity[tb].cmp(&activity[ta]))
            .then_with(|| ta.cmp(tb))
    });
    ordered.truncate(40);
    ordered.sort_by_key(|n| n["person_token"].as_str().unwrap_or(""));
    let selected_tokens = ordered
        .iter()
        .map(|n| Ok(s(&n["person_token"])?.to_owned()))
        .collect::<R<Vec<_>>>()?;
    let positions = index(&selected_tokens)?;
    let groups: Vec<_> = original
        .iter()
        .map(|p| s(&p["community_id"]))
        .collect::<R<BTreeSet<_>>>()?
        .into_iter()
        .collect();
    let group_index: BTreeMap<_, _> = groups
        .iter()
        .enumerate()
        .map(|(idx, g)| (*g, idx))
        .collect();
    let mut nodes = vec![];
    for (idx, node) in ordered.iter().enumerate() {
        let t = s(&node["person_token"])?;
        let angle = 2.0 * std::f64::consts::PI * idx as f64 / ordered.len() as f64;
        nodes.push(json!({"id":view(t),"label":label(s(&node["display_name"])?)?,"x":rounded(angle.cos())?,"y":rounded(angle.sin())?,"value":number(&activity[t])?,"group":group_index[s(&node["community_id"]) ?],"hop":if ego{json!(hops[t])}else{Value::Null}}));
    }
    weighted.retain(|(e, _)| {
        e["source"]
            .as_str()
            .is_some_and(|t| positions.contains_key(t))
            && e["target"]
                .as_str()
                .is_some_and(|t| positions.contains_key(t))
    });
    weighted.sort_by(|(a, wa), (b, wb)| {
        wb.cmp(wa)
            .then_with(|| a["source"].as_str().cmp(&b["source"].as_str()))
            .then_with(|| a["target"].as_str().cmp(&b["target"].as_str()))
    });
    weighted.truncate(300);
    let mut edges = vec![];
    for (e, w) in &weighted {
        edges.push(json!({"source":positions[s(&e["source"])?],"target":positions[s(&e["target"])?],"value":number(w)?,"directed":false,"state":"observed"}));
    }
    Ok(
        json!({"kind":"inventor-network","nodes":nodes,"edges":edges,"focus":focus.map(|t|view(&t)),"context":format!("全体指標は表示選別前に算出。表示 {}/{} 人、{}/{} 辺。固定円周配置の距離は類似度・関係の強さを表しません。色はこの図の協働カテゴリで、部署の確認ではありません。大きさは活動寄与、線は観測ペア重み。表示名のみNFC・短縮。",ordered.len(),original.len(),weighted.len(),arr(&stats["edges"])?.len())}),
    )
}
fn technology(stats: &Value) -> R<Value> {
    let profiles = arr(&stats["profiles"])?;
    let people = people(profiles)?;
    let columns = arr(&stats["classifications"])?;
    let mut indexed = BTreeMap::new();
    let mut ordered_codes = vec![];
    for c in columns {
        let code = strings(&c["classification"])?;
        require(indexed.insert(code.clone(), c).is_none())?;
        ordered_codes.push(code);
    }
    let mass = exact(&stats["coverage"]["classification_mass"])?;
    let original = arr(&stats["cells"])?;
    require(original.is_empty() || !mass.is_zero())?;
    let mut totals: BTreeMap<_, _> = ordered_codes
        .iter()
        .cloned()
        .map(|c| (c, BigRational::zero()))
        .collect();
    let mut person_totals: BTreeMap<_, _> = people
        .keys()
        .cloned()
        .map(|p| (p, BigRational::zero()))
        .collect();
    let mut cells = BTreeMap::new();
    for c in original {
        let p = s(&c["person_token"])?;
        let code = strings(&c["classification"])?;
        let person = *people.get(p).ok_or(RenderError::Invalid)?;
        let column = *indexed.get(&code).ok_or(RenderError::Invalid)?;
        let count = exact(&c["count"])?;
        let denominator = exact(&person["classification_total"])?;
        require(
            !denominator.is_zero()
                && !column["reference_share"].is_null()
                && n(&column["reference_share"])? != 0.0,
        )?;
        let reference_count = exact(&column["count"])?;
        require(!reference_count.is_zero())?;
        require(
            n(&c["share"])? == number(&(&count / &denominator))?
                && n(&c["relative_specialization"])?
                    == number(&(&count / &denominator / (&reference_count / &mass)))?
                && cells
                    .insert((p.to_owned(), code.clone()), c["share"].clone())
                    .is_none(),
        )?;
        *totals.get_mut(&code).ok_or(RenderError::Invalid)? += &count;
        *person_totals.get_mut(p).ok_or(RenderError::Invalid)? += count;
    }
    require(totals.values().cloned().sum::<BigRational>() == mass)?;
    for (code, c) in &indexed {
        require(exact(&c["count"])? == totals[code])?;
        if mass.is_zero() {
            require(c["reference_share"].is_null())?;
        } else {
            require(n(&c["reference_share"])? == number(&(&totals[code] / &mass))?)?;
        }
    }
    for (p, row) in &people {
        require(
            exact(&row["classification_total"])? == person_totals[p]
                && truth(&row["undefined_reason"]) == person_totals[p].is_zero(),
        )?;
    }
    let selected: Vec<_> = profiles.iter().take(12).collect();
    let codes: Vec<_> = ordered_codes.iter().take(12).collect();
    let x = codes
        .iter()
        .map(|c| label(&c.join(":")))
        .collect::<R<Vec<_>>>()?;
    let y = selected
        .iter()
        .map(|p| label(s(&p["display_name"])?))
        .collect::<R<Vec<_>>>()?;
    let mut projected = vec![];
    for (y, p) in selected.iter().enumerate() {
        let t = s(&p["person_token"])?;
        for (x, c) in codes.iter().enumerate() {
            let value = if person_totals[t].is_zero() {
                Value::Null
            } else {
                cells
                    .get(&(t.to_owned(), (*c).clone()))
                    .cloned()
                    .unwrap_or(json!(0))
            };
            projected.push(json!({"x":x,"y":y,"value":value}));
        }
    }
    Ok(
        json!({"kind":"inventor-heatmap","x":x,"y":y,"x_label":"技術分野","y_label":"発明者","value_label":"構成比 (0–1)","cells":projected,"context":format!("表示 {}/{} 人・{}/{} 分類。省略は表示のみ。構成比の分母と専門性の参照母集団は全統計。分類なしは不明、分類が既知の人物の非該当セルは0。氏名は本人確認ではない。",selected.len(),people.len(),codes.len(),columns.len())}),
    )
}
fn activity(stats: &Value) -> R<Value> {
    let rows = arr(&stats["people"])?;
    let people = people(rows)?;
    let years = calendar(&stats["calendar"])?;
    let selected: Vec<_> = rows.iter().take(12).collect();
    let lanes = selected
        .iter()
        .enumerate()
        .map(|(idx, p)| Ok((s(&p["person_token"])?, idx)))
        .collect::<R<BTreeMap<_, _>>>()?;
    let observations = arr(&stats["observations"])?;
    let groups = observations
        .iter()
        .filter(|r| !r["community_id"].is_null())
        .map(|r| s(&r["community_id"]))
        .collect::<R<BTreeSet<_>>>()?
        .into_iter()
        .enumerate()
        .map(|(idx, g)| (g, idx))
        .collect::<BTreeMap<_, _>>();
    let mut occupied = BTreeSet::new();
    let mut nodes = vec![];
    for r in observations {
        let t = s(&r["person_token"])?;
        let year = i(&r["year"])?;
        require(people.contains_key(t) && years.contains(&year) && occupied.insert((t, year)))?;
        let observed = r["observed"] == true;
        let size = if observed {
            require(
                i(&r["unit_count"])? == arr(&r["unit_ids"])?.len() as i64
                    && i(&r["unit_count"])? != 0,
            )?;
            json!(number(&exact(&r["activity"])?)?)
        } else {
            require(
                r["activity"].is_null()
                    && r["unit_count"].is_null()
                    && arr(&r["unit_ids"])?.is_empty(),
            )?;
            json!(0)
        };
        if let Some(lane) = lanes.get(t) {
            let displayed_year = python(&r["year"]);
            nodes.push(json!({"id":view(&format!("{t}:{displayed_year}")),"x":r["year"],"y":lane,"size":size,"category":r["community_id"].as_str().and_then(|g|groups.get(g)).copied().unwrap_or(0),"label":label(&if observed{format!("{displayed_year} 観測 {}",python(&r["unit_count"]))}else{format!("{displayed_year} 未観測・活動不明")})?,"state":if observed{"observed"}else{"unknown"}}));
        }
    }
    nodes.truncate(40);
    let mut links = vec![];
    for (a, node) in nodes.iter().enumerate() {
        for (b, other) in nodes.iter().enumerate() {
            if node["y"] == other["y"]
                && i(&other["x"])? == i(&node["x"])? + 1
                && node["state"] == "observed"
                && other["state"] == "observed"
            {
                links.push(json!({"source":a,"target":b,"gap":false,"state":"observed"}));
            }
        }
    }
    let labels = selected
        .iter()
        .map(|p| label(s(&p["display_name"])?))
        .collect::<R<Vec<_>>>()?;
    Ok(
        json!({"kind":"inventor-timeline","lanes":labels,"years":years,"nodes":nodes,"links":links,"bands":[],"context":format!("表示 {}/{} 人・{}/{} 観測。日付欠損 {} 件は年を補完しない。空白・未観測は活動0や退職を意味しない。年度間は観測の接続のみ。年内単位の在席観測と累積の重複なし単位数は異なる。省略は表示のみ。",selected.len(),people.len(),nodes.len(),observations.len(),arr(&stats["missing_date_record_ids"])?.len())}),
    )
}
fn alluvial(stats: &Value) -> R<Value> {
    let years = calendar(&stats["calendar"])?;
    let original = arr(&stats["nodes"])?;
    let original_links = arr(&stats["links"])?;
    let mut indexed = BTreeMap::new();
    let mut members = BTreeMap::new();
    let mut adjacency = BTreeMap::new();
    for node in original {
        let key = s(&node["node_id"])?;
        let m = strings(&node["members"])?
            .into_iter()
            .collect::<BTreeSet<_>>();
        require(
            indexed.insert(key, node).is_none()
                && years.contains(&i(&node["year"])?)
                && i(&node["size"])? == m.len() as i64,
        )?;
        members.insert(key, m);
        adjacency.insert(key, BTreeSet::new());
    }
    let mut incoming: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut outgoing = incoming.clone();
    let mut seen = BTreeSet::new();
    for e in original_links {
        let a = s(&e["source"])?;
        let b = s(&e["target"])?;
        let source = *indexed.get(a).ok_or(RenderError::Invalid)?;
        let target = *indexed.get(b).ok_or(RenderError::Invalid)?;
        require(a != b && seen.insert((a, b)))?;
        let m = strings(&e["members"])?.into_iter().collect::<BTreeSet<_>>();
        require(
            !m.is_empty()
                && i(&e["width"])? == m.len() as i64
                && m.is_subset(&members[a])
                && m.is_subset(&members[b])
                && e["source_year"] == source["year"]
                && e["target_year"] == target["year"]
                && [0, 1].contains(&(i(&e["target_year"])? - i(&e["source_year"])?)),
        )?;
        for (key, table) in [(a, &mut outgoing), (b, &mut incoming)] {
            let entry = table.entry(key).or_default();
            require(entry.is_disjoint(&m))?;
            entry.extend(m.iter().cloned());
        }
        adjacency.get_mut(a).ok_or(RenderError::Invalid)?.insert(b);
        adjacency.get_mut(b).ok_or(RenderError::Invalid)?.insert(a);
    }
    for node in original {
        let k = s(&node["node_id"])?;
        if node["kind"] == "cluster" {
            require(
                incoming.get(k).cloned().unwrap_or_default() == members[k]
                    && outgoing.get(k).cloned().unwrap_or_default() == members[k],
            )?;
        }
    }
    let mut selected = BTreeSet::new();
    let mut visited = BTreeSet::new();
    for node in original {
        let key = s(&node["node_id"])?;
        if visited.contains(key) {
            continue;
        }
        let mut component = BTreeSet::new();
        let mut pending = vec![key];
        while let Some(k) = pending.pop() {
            if component.insert(k) {
                pending.extend(
                    adjacency[k]
                        .iter()
                        .copied()
                        .filter(|k| !component.contains(k)),
                );
            }
        }
        visited.extend(component.iter().copied());
        let proposed = selected.union(&component).copied().collect::<BTreeSet<_>>();
        let count = original_links
            .iter()
            .filter(|e| {
                e["source"].as_str().is_some_and(|a| proposed.contains(a))
                    && e["target"].as_str().is_some_and(|a| proposed.contains(a))
            })
            .count();
        if proposed.len() <= 32 && count <= 60 {
            selected = proposed;
        }
    }
    let shown: Vec<_> = original
        .iter()
        .filter(|node| {
            node["node_id"]
                .as_str()
                .is_some_and(|id| selected.contains(id))
                && node["kind"] != "scope_entry"
                && node["kind"] != "scope_exit"
        })
        .collect();
    let positions = shown
        .iter()
        .enumerate()
        .map(|(idx, node)| Ok((s(&node["node_id"])?, idx)))
        .collect::<R<BTreeMap<_, _>>>()?;
    let mapped = |kind: &str| {
        match kind {
            "scope_entry" => "newly_observed",
            "scope_exit" => "not_observed",
            _ => kind,
        }
        .to_owned()
    };
    let mut nodes = vec![];
    for node in &shown {
        let kind = mapped(s(&node["kind"])?);
        nodes.push(json!({"id":view(s(&node["node_id"])?),"year":node["year"],"members":node["size"],"kind":kind,"label":label(&format!("{} {kind} {}人",python(&node["year"]),python(&node["size"])))?}));
    }
    let mut links = vec![];
    for e in original_links {
        let a = s(&e["source"])?;
        let b = s(&e["target"])?;
        if let (Some(source), Some(target)) = (positions.get(a), positions.get(b)) {
            let mut kind = mapped(s(&e["kind"])?);
            if kind == "shared_members" {
                kind = if indexed[a]["split"] == true {
                    "split"
                } else if indexed[b]["merge"] == true {
                    "merge"
                } else {
                    "continuation"
                }
                .to_owned();
            }
            links.push(json!({"source":source,"target":target,"value":e["width"],"kind":kind}));
        }
    }
    Ok(
        json!({"kind":"inventor-alluvial","years":years,"nodes":nodes,"links":links,"context":format!("表示 {}/{} 節点・{}/{} リンク。省略は表示のみ、完全な連結成分を選別し幅の保存を維持。幅は共通する観測人物数。部署・確率・雇用ではない。同年の範囲境界節点・リンクは表示省略（全統計には保存）。新規/未観測は入社/退職ではない。空年を跨ぐ継続は推測しない。",nodes.len(),original.len(),links.len(),original_links.len())}),
    )
}
fn similarity(stats: &Value) -> R<Value> {
    let features = arr(&stats["features"])?;
    let people = people(features)?;
    let profiles = super::people(arr(&stats["profiles"])?)?;
    require(people.keys().eq(profiles.keys()))?;
    let mut pairs = BTreeSet::new();
    let mut vectors = BTreeMap::new();
    for (p, row) in &people {
        let v = arr(&row["values"])?.iter().map(n).collect::<R<Vec<_>>>()?;
        require(v.len() == arr(&stats["classifications"])?.len())?;
        vectors.insert(p.as_str(), v);
    }
    for e in arr(&stats["similarities"])? {
        let a = s(&e["source"])?;
        let b = s(&e["target"])?;
        require(
            people.contains_key(a) && people.contains_key(b) && pairs.insert((a.min(b), a.max(b))),
        )?;
        let (va, vb) = (&vectors[a], &vectors[b]);
        let na = sum(va.iter().map(|v| v * v))?.sqrt();
        let nb = sum(vb.iter().map(|v| v * v))?.sqrt();
        if truth(&people[a]["undefined_reason"])
            || truth(&people[b]["undefined_reason"])
            || na == 0.0
            || nb == 0.0
        {
            require(e["cosine"].is_null())?;
        } else {
            let cosine =
                rounded((sum(va.iter().zip(vb).map(|(a, b)| a * b))? / (na * nb)).clamp(0.0, 1.0))?;
            let actual = n(&e["cosine"])?;
            let quantum = 1e-12;
            let tolerance = quantum
                + 2.0 * (va.len() as f64).sqrt() * quantum / 2.0 * (1.0 / na + 1.0 / nb)
                + 32.0 * va.len() as f64 * f64::EPSILON;
            require(
                (0.0..=1.0).contains(&actual)
                    && (a != b || actual == 1.0)
                    && (actual - cosine).abs() <= tolerance,
            )?;
        }
    }
    require(pairs.len() == people.len() * (people.len() + 1) / 2)?;
    let layout = mds::project(features)?;
    let plotted: Vec<_> = arr(&layout["points"])?
        .iter()
        .filter(|p| !p["raw_coordinates"].is_null())
        .collect();
    let undefined: Vec<_> = arr(&layout["points"])?
        .iter()
        .filter(|p| p["raw_coordinates"].is_null())
        .collect();
    let selected: Vec<_> = plotted.iter().take(24).copied().collect();
    let positions = selected
        .iter()
        .enumerate()
        .map(|(idx, p)| Ok((s(&p["person_token"])?, idx)))
        .collect::<R<BTreeMap<_, _>>>()?;
    let mut points = vec![];
    for p in &selected {
        let t = s(&p["person_token"])?;
        points.push(json!({"id":view(t),"label":label(s(&people[t]["display_name"])?)?,"x":n(&p["raw_coordinates"][0])?+n(&p["display_offset"][0])?,"y":n(&p["raw_coordinates"][1])?+n(&p["display_offset"][1])?,"size":number(&exact(&profiles[t]["activity"])?)?,"category":"technology"}));
    }
    let mut unplottable = vec![];
    for p in undefined.iter().take(24) {
        let t = s(&p["person_token"])?;
        unplottable.push(json!({"id":view(t),"label":label(s(&people[t]["display_name"])?)?,"reason":label(s(&p["undefined_reason"])?)?}));
    }
    let mut edges = vec![];
    let mut seen = BTreeSet::new();
    for e in arr(&stats["co_inventor_edges"])? {
        let a = s(&e["source"])?;
        let b = s(&e["target"])?;
        require(
            people.contains_key(a)
                && people.contains_key(b)
                && a != b
                && seen.insert((a.min(b), a.max(b))),
        )?;
        let value = number(&exact(&e["weight"])?)?;
        if let (Some(a), Some(b)) = (positions.get(a), positions.get(b))
            && edges.len() < 60
        {
            edges.push(json!({"source":a,"target":b,"value":value}));
        }
    }
    Ok(
        json!({"kind":"inventor-scatter","x_label":"MDS 第1軸","y_label":"MDS 第2軸","size_label":"活動寄与","points":points,"edges":edges,"unplottable":unplottable,"context":format!("表示 {}/{} 有効点・未定義 {}/{} 人・共発明線 {}/{}。省略は表示のみ。MDS=canonical_projector_classical_mds.v1、特徴={}、stress={}、保持エネルギー={}。全特徴からunit-vector chordの2次元近似。同座標のずれは表示のみ、stressと元類似度を変えない。未定義を原点/0へ置かない。本人確認ではない。",points.len(),plotted.len(),unplottable.len(),undefined.len(),edges.len(),arr(&stats["co_inventor_edges"])?.len(),python(&stats["basis"]["feature"]),python(&layout["distortion"]["stress"]),python(&layout["distortion"]["retained_energy"]))}),
    )
}
fn impact(stats: &Value) -> R<Value> {
    let rows = arr(&stats["people"])?;
    people(rows)?;
    let units = arr(&stats["units"])?;
    require(unique(
        &units
            .iter()
            .map(|u| s(&u["unit_id"]))
            .collect::<R<Vec<_>>>()?,
    ))?;
    let known = units
        .iter()
        .filter(|u| !u["citation_count"].is_null())
        .count();
    let zeros = units
        .iter()
        .filter(|u| u["citation_count"].as_i64() == Some(0))
        .count();
    let total = units
        .iter()
        .filter(|u| !u["citation_count"].is_null())
        .map(|u| i(&u["citation_count"]).map(BigInt::from))
        .collect::<R<Vec<_>>>()?
        .into_iter()
        .sum::<BigInt>();
    let coverage = &stats["coverage"];
    require(
        i(&coverage["units"])? == units.len() as i64
            && i(&coverage["known_citation_units"])? == known as i64
            && i(&coverage["missing_citation_units"])? == (units.len() - known) as i64
            && i(&coverage["known_zero_units"])? == zeros as i64
            && exact(&coverage["unit_citation_sum"])? == BigRational::from_integer(total),
    )?;
    let mut valid = vec![];
    let mut missing = vec![];
    for p in rows {
        let activity = exact(&p["activity"])?;
        let denominator = exact(&p["known_citation_activity"])?;
        require(
            denominator <= activity
                && p["partial_citation_coverage"].as_bool() == Some(denominator < activity),
        )?;
        for (sum_key, mean_key, denom) in [
            ("raw_sum", "raw_mean", &denominator),
            ("adjusted_sum", "adjusted_mean", &activity),
        ] {
            let total = &p[sum_key];
            let mean = &p[mean_key];
            require(total.is_null() == mean.is_null())?;
            if !total.is_null() {
                require(!denom.is_zero())?;
                require(exact(mean)? == exact(total)? / denom)?;
            }
        }
        if !p["adjusted_mean"].is_null()
            && !strings(&p["unplottable_reasons"])?
                .iter()
                .any(|r| r == "ambiguous_identity")
        {
            valid.push(p);
        } else {
            missing.push(p);
        }
    }
    let mut points = vec![];
    for p in valid.iter().take(24) {
        points.push(json!({"id":view(s(&p["person_token"])?),"label":label(s(&p["display_name"])?)?,"x":number(&exact(&p["activity"])?)?,"y":number(&exact(&p["adjusted_mean"])?)?,"size":number(&exact(&p["raw_sum"])?)?,"category":if p["partial_citation_coverage"]==true{"partial"}else{"complete"}}));
    }
    let mut unplottable = vec![];
    for p in missing.iter().take(24) {
        let reasons = strings(&p["unplottable_reasons"])?.join(",");
        unplottable.push(json!({"id":view(s(&p["person_token"])?),"label":label(s(&p["display_name"])?)?,"reason":label(if reasons.is_empty(){"undefined_adjustment"}else{&reasons})?}));
    }
    Ok(
        json!({"kind":"inventor-scatter","x_label":"活動寄与（全単位）","y_label":"同一出願年・技術分野の補正引用平均","size_label":"既知の引用合計","points":points,"edges":[],"unplottable":unplottable,"context":format!("引用スナップショット {}、既知 {known}/{} 単位、既知0 {zeros}、欠損 {}。表示 {}/{} 点、未定義 {}/{} 人。省略は表示のみ。同一出願年・技術分野の全参照母集団、最小cohort {} 単位。既知引用平均の分母は既知活動、補正平均は全活動。欠損を0で補完しない。引用は個人能力・採用適性ではない。自己引用情報は不明。",python(&stats["basis"]["snapshot_date"]),units.len(),units.len()-known,points.len(),valid.len(),unplottable.len(),missing.len(),python(&stats["basis"]["min_cohort_units"]))}),
    )
}

fn projection_edges(edges: &Value, count: usize, directed: bool) -> R<()> {
    let mut pairs = BTreeMap::new();
    let mut ordered = BTreeSet::new();
    for e in arr(edges)? {
        let a = strict_i(&e["source"])?;
        let b = strict_i(&e["target"])?;
        require(a >= 0 && b >= 0 && (a as usize) < count && (b as usize) < count && a != b)?;
        let pair = (a.min(b), a.max(b));
        if directed && e["directed"] == true {
            require(ordered.insert((a, b)) && pairs.get(&pair) != Some(&false))?;
            pairs.insert(pair, true);
        } else {
            require(pairs.insert(pair, false).is_none())?;
        }
    }
    Ok(())
}
fn unique_ids(rows: &Value) -> R<()> {
    let ids = arr(rows)?
        .iter()
        .map(|r| s(&r["id"]))
        .collect::<R<Vec<_>>>()?;
    require(unique(&ids))
}
pub(super) fn validate(id: &str, p: &Value) -> R<()> {
    match s(&p["kind"])? {
        "inventor-network" => {
            unique_ids(&p["nodes"])?;
            let nodes = arr(&p["nodes"])?;
            if !p["focus"].is_null() {
                require(nodes.iter().any(|n| n["id"] == p["focus"]))?;
            }
            if id == "inventor-ego-network.v1" {
                require(!p["focus"].is_null())?;
            }
            if id == "inventor-mobility-flow.v1" {
                require(arr(&p["edges"])?.iter().all(|e| e["directed"] == true))?;
            }
            projection_edges(&p["edges"], nodes.len(), true)?;
        }
        "inventor-timeline" => {
            let years = arr(&p["years"])?.iter().map(i).collect::<R<Vec<_>>>()?;
            require(years.windows(2).all(|w| w[1] == w[0] + 1))?;
            unique_ids(&p["nodes"])?;
            unique_ids(&p["bands"])?;
            let nodes = arr(&p["nodes"])?;
            let bands = arr(&p["bands"])?;
            require(nodes.is_empty() && bands.is_empty() || !years.is_empty())?;
            if !years.is_empty() {
                let first = years[0] as f64;
                let end = (years[years.len() - 1] + 1) as f64;
                for node in nodes {
                    let y = i(&node["y"])?;
                    require(
                        y >= 0
                            && (y as usize) < arr(&p["lanes"])?.len()
                            && n(&node["x"])? >= first
                            && n(&node["x"])? <= end,
                    )?;
                }
                for band in bands {
                    require(
                        first <= n(&band["start"])?
                            && n(&band["start"])? <= n(&band["end"])?
                            && n(&band["end"])? <= end,
                    )?;
                }
            }
            projection_edges(&p["links"], nodes.len(), false)?;
        }
        "inventor-alluvial" => {
            let years = arr(&p["years"])?.iter().map(i).collect::<R<Vec<_>>>()?;
            require(years.windows(2).all(|w| w[1] == w[0] + 1))?;
            unique_ids(&p["nodes"])?;
            let nodes = arr(&p["nodes"])?;
            for node in nodes {
                require(years.contains(&i(&node["year"])?))?;
            }
            projection_edges(&p["links"], nodes.len(), false)?;
            let mut incoming = vec![0i64; nodes.len()];
            let mut outgoing = incoming.clone();
            for e in arr(&p["links"])? {
                let a = i(&e["source"])? as usize;
                let b = i(&e["target"])? as usize;
                let span = i(&nodes[b]["year"])? - i(&nodes[a]["year"])?;
                require(span > 0)?;
                let kind = s(&e["kind"])?;
                if kind == "newly_observed" {
                    require(nodes[a]["kind"] == "newly_observed" && nodes[b]["kind"] == "cluster")?;
                } else if kind == "not_observed" {
                    require(nodes[a]["kind"] == "cluster" && nodes[b]["kind"] == "not_observed")?;
                } else {
                    require(
                        nodes[a]["kind"] == "cluster"
                            && nodes[b]["kind"] == "cluster"
                            && if kind == "gap" { span >= 2 } else { span == 1 },
                    )?;
                }
                let value = i(&e["value"])?;
                outgoing[a] += value;
                incoming[b] += value;
            }
            for (idx, node) in nodes.iter().enumerate() {
                require(
                    incoming[idx] <= i(&node["members"])? && outgoing[idx] <= i(&node["members"])?,
                )?;
            }
        }
        "inventor-scatter" => {
            let ids = arr(&p["points"])?
                .iter()
                .chain(arr(&p["unplottable"])?)
                .map(|r| s(&r["id"]))
                .collect::<R<Vec<_>>>()?;
            require(unique(&ids))?;
            projection_edges(&p["edges"], arr(&p["points"])?.len(), false)?;
        }
        "inventor-heatmap" => {
            let cells = arr(&p["cells"])?;
            let xs = arr(&p["x"])?.len();
            let ys = arr(&p["y"])?.len();
            let mut occupied = BTreeSet::new();
            for c in cells {
                let x = i(&c["x"])?;
                let y = i(&c["y"])?;
                require(
                    x >= 0
                        && y >= 0
                        && (x as usize) < xs
                        && (y as usize) < ys
                        && occupied.insert((x, y)),
                )?;
            }
            require(cells.len() == xs * ys)?;
        }
        _ => return Err(RenderError::Invalid),
    }
    Ok(())
}
