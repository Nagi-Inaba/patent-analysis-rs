use super::*;
fn point(id: String, p: &Value, x: Value, y: Value, size: Value, category: Value) -> Value {
    json!({"id":id,"label":p["label"],"x":x,"y":y,"size":size,"category":category})
}
fn quadrant_total(data: &Value, p: &Value) -> R<()> {
    let mut periods = vec![];
    for side in ["long", "short"] {
        let span = &data[format!("{side}_span")];
        let start = i(&span["start_year"])?;
        let end = i(&span["end_year"])?;
        require(start < end)?;
        let middle = (start + end).div_euclid(2) + 1;
        periods.extend([
            (start, middle, i(&p[side]["previous"])?),
            (middle, end + 1, i(&p[side]["recent"])?),
        ])
    }
    let bounds: Vec<_> = periods
        .iter()
        .flat_map(|(a, b, _)| [*a, *b])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let position: BTreeMap<_, _> = bounds.iter().enumerate().map(|(i, y)| (*y, i)).collect();
    let mut edges = vec![];
    for (a, b, c) in periods.iter().copied().chain(std::iter::once((
        bounds[0],
        bounds[bounds.len() - 1],
        i(&p["total_count"])?,
    ))) {
        edges.extend([
            (position[&a], position[&b], c),
            (position[&b], position[&a], -c),
        ]);
    }
    for (idx, w) in bounds.windows(2).enumerate() {
        edges.push((idx + 1, idx, 0));
        if !periods.iter().any(|(a, b, _)| *a <= w[0] && w[1] <= *b) {
            edges.push((idx, idx + 1, 0));
        }
    }
    let mut prefix = vec![0i128; bounds.len()];
    for _ in &bounds {
        let mut changed = false;
        for &(a, b, c) in &edges {
            if prefix[b] > prefix[a] + i128::from(c) {
                prefix[b] = prefix[a] + i128::from(c);
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
    }
    Err(RenderError::Invalid)
}
pub(super) fn project(id: &str, d: &Value) -> R<Value> {
    match id {
        "growth-quadrant.v1" => {
            for side in ["long", "short"] {
                require(
                    i(&d[format!("{side}_span")]["start_year"])?
                        < i(&d[format!("{side}_span")]["end_year"])?,
                )?;
            }
            let mut points = vec![];
            let mut omitted = vec![];
            for (idx, p) in arr(&d["points"])?.iter().enumerate() {
                for side in ["long", "short"] {
                    let c = &p[side];
                    let a = n(&c["previous"])?;
                    let b = n(&c["recent"])?;
                    let rate = if a != 0.0 {
                        Some((b - a) / a * 100.0)
                    } else if b != 0.0 {
                        None
                    } else {
                        Some(0.0)
                    };
                    require(if let Some(r) = rate {
                        n(&c["rate_percent"])? == r
                    } else {
                        c["rate_percent"].is_null()
                    })?;
                    require(
                        c["state"]
                            == if a != 0.0 {
                                "measured"
                            } else if b != 0.0 {
                                "new"
                            } else {
                                "empty"
                            },
                    )?;
                }
                quadrant_total(d, p)?;
                let x = &p["long"]["rate_percent"];
                let y = &p["short"]["rate_percent"];
                let category = if x.is_null() || y.is_null() {
                    "new"
                } else {
                    let (x, y) = (n(x)?, n(y)?);
                    if x >= 0.0 && y >= 0.0 {
                        "sustained_growth"
                    } else if x < 0.0 && y >= 0.0 {
                        "recovery"
                    } else if y < 0.0 && x >= 0.0 {
                        "slowing"
                    } else {
                        "decline"
                    }
                };
                require(p["quadrant"] == category)?;
                if x.is_null() || y.is_null() {
                    omitted.push(json!({"label":p["label"],"long_state":p["long"]["state"],"short_state":p["short"]["state"],"count":p["total_count"]}));
                } else {
                    points.push(point(
                        idx.to_string(),
                        p,
                        x.clone(),
                        y.clone(),
                        p["total_count"].clone(),
                        p["quadrant"].clone(),
                    ));
                }
            }
            Ok(
                json!({"kind":"quadrant","x_label":"長期増減率（%）","y_label":"短期増減率（%）","size_label":"対象期間の件数","points":points,"unplottable":omitted,"context":format!("長期 {}–{} / 短期 {}–{}。期間の前半・後半の件数比較。年率ではありません。",python(&d["long_span"]["start_year"]),python(&d["long_span"]["end_year"]),python(&d["short_span"]["start_year"]),python(&d["short_span"]["end_year"]))}),
            )
        }
        "entry-exit.v1" | "citation.v1" => {
            let entry = id == "entry-exit.v1";
            let mut points = vec![];
            if entry {
                if d["as_of_year"].is_null() {
                    require(d["active_since_year"].is_null() && arr(&d["points"])?.is_empty())?;
                } else {
                    require(i(&d["active_since_year"])? == i(&d["as_of_year"])? - 2)?;
                }
            }
            for (idx, p) in arr(&d["points"])?.iter().enumerate() {
                if entry {
                    let (first, last) = (i(&p["first_year"])?, i(&p["last_year"])?);
                    require(
                        first <= last
                            && last <= i(&d["as_of_year"])?
                            && p["active_recent"].as_bool()
                                == Some(last >= i(&d["active_since_year"])?),
                    )?;
                    points.push(point(
                        idx.to_string(),
                        p,
                        p["first_year"].clone(),
                        p["last_year"].clone(),
                        p["count"].clone(),
                        json!(if p["active_recent"] == true {
                            "active"
                        } else {
                            "inactive"
                        }),
                    ));
                } else {
                    points.push(point(
                        python(&p["point_id"]),
                        p,
                        p["year"].clone(),
                        p["citation_value"].clone(),
                        p["citation_value"].clone(),
                        json!("citation"),
                    ));
                }
            }
            Ok(
                json!({"kind":"scatter","x_label":if entry{"初回観測年"}else{"観測年"},"y_label":if entry{"最終観測年"}else{"被引用件数"},"size_label":if entry{"件数"}else{"被引用件数"},"x_year":true,"y_year":entry,"points":points,"context":if entry{format!("直近活動の基準年: {}。観測範囲の記述であり、市場撤退の判定ではありません。",if d["active_since_year"].is_null(){"対象なし".into()}else{python(&d["active_since_year"])})}else{"レコード単位。同じ表示名でも別レコードとして保持。被引用0件は最小の点で表示。".into()}}),
            )
        }
        "matrix-composition.v1" => {
            let denom = i(&d["category_memberships"])?;
            let rows = i(&d["cell_rows"])?;
            let items = arr(&d["items"])?;
            let mut total = 0i128;
            let mut shares = 0.0;
            let mut projected = vec![];
            for p in items {
                let count = i(&p["count"])?;
                require(count <= rows)?;
                total += i128::from(count);
                shares += n(&p["share"])?;
                projected.push(json!({"label":p["label"],"value":p["count"],"denominator":d["category_memberships"],"share":p["share"],"record_count":d["cell_rows"],"involvement_count":null}));
            }
            require(total <= i128::from(denom) && shares <= 1.0 + 1e-10)?;
            Ok(
                json!({"kind":"bars","value_label":"カテゴリ所属件数","items":projected,"context":format!("選択セル {} × {} / 分母: 全カテゴリ所属 {} 件。上位表示外も分母に含みます。",s(&d["cell"]["x"])?,s(&d["cell"]["y"])?,python(&d["category_memberships"])) }),
            )
        }
        "new-entrants.v1" | "compara.v1" | "cooccurrence.v1" => heatmap(id, d),
        "collaboration-network.v1" => {
            let originals = arr(&d["nodes"])?;
            let labels = originals
                .iter()
                .map(|p| Ok(s(&p["label"])?.to_owned()))
                .collect::<R<Vec<_>>>()?;
            let pos = index(&labels)?;
            let nodes: Vec<_> = originals
                .iter()
                .map(|p| json!({"label":p["label"],"value":p["count"]}))
                .collect();
            let mut edges = vec![];
            let mut occupied = BTreeSet::new();
            for e in arr(&d["edges"])? {
                let a = *pos.get(s(&e["source"])?).ok_or(RenderError::Invalid)?;
                let b = *pos.get(s(&e["target"])?).ok_or(RenderError::Invalid)?;
                require(
                    a != b
                        && occupied.insert((a.min(b), a.max(b)))
                        && i(&e["count"])?
                            <= i(&originals[a]["count"])?.min(i(&originals[b]["count"])?),
                )?;
                edges.push(json!({"source":a,"target":b,"value":e["count"]}));
            }
            Ok(
                json!({"kind":"network","nodes":nodes,"edges":edges,"context":"共同レコードのみを計数。固定円周配置は関係の強弱や距離を表しません。線は共同件数。"}),
            )
        }
        "uniqueness.v1" | "shared-involvement.v1" => {
            let unique = id == "uniqueness.v1";
            let (count, rate) = if unique {
                ("unique_item_count", "uniqueness_rate")
            } else {
                ("shared_item_count", "shared_rate")
            };
            let items:Vec<_>=arr(&d["groups"])?.iter().map(|p|json!({"label":p["group"],"value":p[count],"denominator":p["total_item_count"],"share":p[rate],"record_count":p["record_count"],"involvement_count":p["involvement_record_count"]})).collect();
            Ok(
                json!({"kind":"bars","value_label":if unique{"固有項目数"}else{"共有項目数"},"items":items,"context":if unique{"全母集団で所属を判定。上位表示で所有者・割合の分母は変わりません。".to_owned()}else{format!("{} グループ以上に属する項目。関与件数は同一レコード内で二重計上しません。",python(&d["min_groups"]))}}),
            )
        }
        _ => Err(RenderError::Invalid),
    }
}
fn heatmap(id: &str, d: &Value) -> R<Value> {
    let mut cells = vec![];
    let (xs, ys, context, xlabel, ylabel, signed);
    if id == "new-entrants.v1" {
        xs = strings(&d["classifications"])?;
        ys = arr(&d["applicants"])?
            .iter()
            .map(|p| Ok(s(&p["label"])?.to_owned()))
            .collect::<R<Vec<_>>>()?;
        require(unique(&ys))?;
        let mut totals = BTreeMap::new();
        for a in arr(&d["applicants"])? {
            require(i(&a["first_year"])? >= i(&d["as_of_year"])?)?;
            totals.insert(
                s(&a["label"])?,
                (i(&a["classification_memberships"])?, 0i128),
            );
        }
        for c in arr(&d["cells"])? {
            let (denom, subtotal) = totals
                .get_mut(s(&c["applicant"])?)
                .ok_or(RenderError::Invalid)?;
            let count = i(&c["count"])?;
            let expected = if *denom == 0 {
                0.0
            } else {
                count as f64 / *denom as f64
            };
            *subtotal += i128::from(count);
            require(
                count <= *denom
                    && *subtotal <= i128::from(*denom)
                    && (n(&c["share"])? - expected).abs() <= 1e-10,
            )?;
            cells.push((
                s(&c["classification"])?.to_owned(),
                s(&c["applicant"])?.to_owned(),
                c["count"].clone(),
                c["share"].clone(),
            ));
        }
        context = format!(
            "初回観測年が {} 年以降の出願人。割合の分母は各出願人の全分類所属件数。",
            python(&d["as_of_year"])
        );
        xlabel = "分類";
        ylabel = "出願人";
        signed = false;
    } else if id == "compara.v1" {
        xs = strings(&d["x"])?;
        ys = strings(&d["y"])?;
        for c in arr(&d["cells"])? {
            require(i(&c["difference"])? == i(&c["a_count"])? - i(&c["b_count"])?)?;
            cells.push((
                s(&c["x"])?.to_owned(),
                s(&c["y"])?.to_owned(),
                c["difference"].clone(),
                Value::Null,
            ));
        }
        require(cells.len() == xs.len() * ys.len())?;
        context = format!(
            "差分 = {} − {}。同じレコードが両群に属する場合は各群に1件。",
            s(&d["groups"]["a"])?,
            s(&d["groups"]["b"])?
        );
        xlabel = "横軸カテゴリ";
        ylabel = "縦軸カテゴリ";
        signed = true;
    } else {
        xs = strings(&d["labels"])?;
        ys = xs.clone();
        let mut counts = BTreeMap::new();
        for row in arr(&d["label_counts"])? {
            require(
                counts
                    .insert(s(&row["label"])?.to_owned(), i(&row["count"])?)
                    .is_none(),
            )?;
        }
        require(
            counts.keys().cloned().collect::<BTreeSet<_>>() == xs.iter().cloned().collect()
                && counts.len() == xs.len(),
        )?;
        let mut pairs = BTreeMap::new();
        for p in arr(&d["pairs"])? {
            let a = s(&p["source"])?;
            let b = s(&p["target"])?;
            let ca = *counts.get(a).ok_or(RenderError::Invalid)?;
            let cb = *counts.get(b).ok_or(RenderError::Invalid)?;
            let c = i(&p["count"])?;
            require(
                a != b
                    && c <= ca.min(cb)
                    && pairs
                        .insert((a.min(b).to_owned(), a.max(b).to_owned()), c)
                        .is_none(),
            )?;
        }
        require(arr(&d["cells"])?.len() == xs.len() * xs.len())?;
        for c in arr(&d["cells"])? {
            let a = s(&c["x"])?;
            let b = s(&c["y"])?;
            let ca = *counts.get(a).ok_or(RenderError::Invalid)?;
            let cb = *counts.get(b).ok_or(RenderError::Invalid)?;
            let expected = if a == b {
                0
            } else {
                *pairs
                    .get(&(a.min(b).to_owned(), a.max(b).to_owned()))
                    .unwrap_or(&0)
            };
            require(i(&c["count"])? == expected && expected <= ca.min(cb))?;
            cells.push((a.to_owned(), b.to_owned(), c["count"].clone(), Value::Null));
        }
        context = "同一レコード内の異なる項目の組合せ。対称行列で、対角成分は0です。".to_owned();
        xlabel = "項目";
        ylabel = "項目";
        signed = false;
    }
    let xi = index(&xs)?;
    let yi = index(&ys)?;
    let mut occupied = BTreeSet::new();
    let mut projected = vec![];
    for (x, y, value, share) in cells {
        let a = *xi.get(&x).ok_or(RenderError::Invalid)?;
        let b = *yi.get(&y).ok_or(RenderError::Invalid)?;
        require(occupied.insert((a, b)))?;
        projected.push(json!({"x":a,"y":b,"value":value,"share":share}));
    }
    Ok(
        json!({"kind":"heatmap","x":xs,"y":ys,"x_label":xlabel,"y_label":ylabel,"signed":signed,"cells":projected,"context":context}),
    )
}
