use super::*;
type Associations<'a> = BTreeMap<(String, String), &'a Value>;
type Indexed<'a> = BTreeMap<String, &'a Value>;
fn set(v: &Value) -> R<BTreeSet<String>> {
    Ok(strings(v)?.into_iter().collect())
}
fn confirmed(c: &Value) -> R<()> {
    if c["employment_status"] != "confirmed" {
        return Ok(());
    }
    let removed = set(&c["removed_ids"])?;
    let added = set(&c["added_ids"])?;
    let mut direct = BTreeSet::new();
    for e in arr(&c["evidence"])? {
        if e["inventor_id"] == c["canonical_inventor_id"]
            && e["type"] == "employment_move"
            && e["claim_status"] == "reported"
            && truth(&e["direct_employment_support"])
            && truth(&e["matching_entities"])
            && e["from_entity_id"]
                .as_str()
                .is_some_and(|id| removed.contains(id))
            && e["to_entity_id"]
                .as_str()
                .is_some_and(|id| added.contains(id))
            && truth(&e["valid_from"]["start"])
            && truth(&e["valid_to"]["end"])
            && s(&e["valid_from"]["start"])? <= s(&c["possible_period_end"])?
            && s(&e["valid_to"]["end"])? >= s(&c["possible_period_start"])?
        {
            direct.insert(s(&e["evidence_id"])?.to_owned());
        }
    }
    let mut accepted = false;
    for r in arr(&c["reviews"])? {
        if truth(&r["active"])
            && r["inventor_id"] == c["canonical_inventor_id"]
            && r["claim"] == "employment_move"
            && r["status"] == "accepted"
            && !direct.is_disjoint(&set(&r["evidence_ids"])?)
        {
            accepted = true;
        }
    }
    require(truth(&c["canonical_inventor_id"]) && accepted && !truth(&c["conflicts"]))
}
fn operands(stats: &Value) -> R<(Associations<'_>, Indexed<'_>, Indexed<'_>)> {
    let mut associations = BTreeMap::new();
    for a in arr(&stats["associations"])? {
        let key = (token(&a["person_key"])?, s(&a["record_id"])?.to_owned());
        let d = &a["observed_date"];
        require(
            associations.insert(key, a).is_none() && d["start"].is_null() == d["end"].is_null(),
        )?;
        if truth(&d["start"]) {
            require(s(&d["start"])? <= s(&d["end"])?)?;
        }
    }
    let mut episodes = BTreeMap::new();
    for e in arr(&stats["episodes"])? {
        require(
            episodes
                .insert(s(&e["episode_id"])?.to_owned(), e)
                .is_none(),
        )?;
        let p = token(&e["person_key"])?;
        let observed = arr(&e["observations"])?;
        require(!observed.is_empty())?;
        let records = observed
            .iter()
            .map(|o| Ok(s(&o["record_id"])?.to_owned()))
            .collect::<R<BTreeSet<_>>>()?
            .into_iter()
            .collect::<Vec<_>>();
        require(e["record_ids"] == json!(records))?;
        let mut starts = vec![];
        let mut ends = vec![];
        let mut applicants = BTreeSet::new();
        for o in observed {
            let a = *associations
                .get(&(p.clone(), s(&o["record_id"])?.to_owned()))
                .ok_or(RenderError::Invalid)?;
            require(
                a["observed_date"] == o["observed_date"]
                    && a["applicant_ids"] == o["applicant_ids"]
                    && truth(&o["observed_date"]["start"]),
            )?;
            starts.push(s(&o["observed_date"]["start"])?);
            ends.push(s(&o["observed_date"]["end"])?);
            applicants.extend(strings(&o["applicant_ids"])?);
        }
        require(
            e["start"] == *starts.iter().min().ok_or(RenderError::Invalid)?
                && e["end"] == *ends.iter().max().ok_or(RenderError::Invalid)?
                && e["applicant_ids"] == json!(applicants),
        )?;
    }
    let mut candidates = BTreeMap::new();
    for c in arr(&stats["candidates"])? {
        confirmed(c)?;
        require(
            candidates
                .insert(s(&c["candidate_id"])?.to_owned(), c)
                .is_none(),
        )?;
        let a = *episodes
            .get(s(&c["preceding_episode_id"])?)
            .ok_or(RenderError::Invalid)?;
        let b = *episodes
            .get(s(&c["following_episode_id"])?)
            .ok_or(RenderError::Invalid)?;
        let from = set(&c["from_ids"])?;
        let to = set(&c["to_ids"])?;
        let removed: Vec<_> = from.difference(&to).cloned().collect();
        let added: Vec<_> = to.difference(&from).cloned().collect();
        require(
            a["person_key"] == c["person_key"]
                && b["person_key"] == c["person_key"]
                && s(&a["end"])? < s(&b["start"])?
                && c["period_start"] == a["end"]
                && c["period_end"] == b["start"]
                && c["from_ids"] == a["applicant_ids"]
                && c["to_ids"] == b["applicant_ids"]
                && c["removed_ids"] == json!(removed)
                && c["added_ids"] == json!(added),
        )?;
    }
    Ok((associations, episodes, candidates))
}
fn date_position(text: &str) -> R<f64> {
    let parts = text.split('-').collect::<Vec<_>>();
    require(parts.len() == 3)?;
    let year = parts[0].parse::<i64>().map_err(|_| RenderError::Invalid)?;
    let month = parts[1]
        .parse::<usize>()
        .map_err(|_| RenderError::Invalid)?;
    let day = parts[2].parse::<i64>().map_err(|_| RenderError::Invalid)?;
    require((1..9999).contains(&year) && (1..=12).contains(&month))?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let lengths = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    require(day >= 1 && day <= lengths[month - 1])?;
    let ordinal = lengths[..month - 1].iter().sum::<i64>() + day - 1;
    Ok(year as f64 + ordinal as f64 / if leap { 366.0 } else { 365.0 })
}
pub(super) fn timeline(stats: &Value) -> R<Value> {
    let (associations, episodes, candidates) = operands(stats)?;
    let selected: Vec<_> = associations
        .keys()
        .map(|(p, _)| p.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(12)
        .collect();
    let lanes = index(&selected)?;
    let dated = associations
        .values()
        .filter(|a| truth(&a["observed_date"]["start"]))
        .collect::<Vec<_>>();
    let years = if dated.is_empty() {
        vec![]
    } else {
        let first = dated
            .iter()
            .map(|a| {
                s(&a["observed_date"]["start"])
                    .and_then(|s| s.get(..4).ok_or(RenderError::Invalid))
                    .and_then(|s| s.parse::<i64>().map_err(|_| RenderError::Invalid))
            })
            .collect::<R<Vec<_>>>()?
            .into_iter()
            .min()
            .ok_or(RenderError::Invalid)?;
        let last = dated
            .iter()
            .map(|a| {
                s(&a["observed_date"]["end"])
                    .and_then(|s| s.get(..4).ok_or(RenderError::Invalid))
                    .and_then(|s| s.parse::<i64>().map_err(|_| RenderError::Invalid))
            })
            .collect::<R<Vec<_>>>()?
            .into_iter()
            .max()
            .ok_or(RenderError::Invalid)?;
        require(last - first < 30)?;
        (first..=last).collect::<Vec<_>>()
    };
    let mut nodes = vec![];
    let mut links = vec![];
    let mut endpoints = BTreeMap::new();
    // Dict insertion order in the frozen implementation is association row order.
    for a in arr(&stats["associations"])? {
        let p = token(&a["person_key"])?;
        let record = s(&a["record_id"])?;
        let d = &a["observed_date"];
        let Some(lane) = lanes.get(&p) else {
            continue;
        };
        if !truth(&d["start"]) || nodes.len() + 2 > 40 {
            continue;
        }
        let first = nodes.len();
        for endpoint in ["start", "end"] {
            endpoints.insert((p.clone(), record.to_owned(), endpoint), nodes.len());
            let pair = token(&json!([p, record]))?;
            nodes.push(json!({"id":view(&format!("{pair}:{endpoint}")),"x":date_position(s(&d[endpoint])?)?,"y":lane,"size":1,"category":0,"label":label(&format!("{} ({}) 出願人 {}",python(&d["raw"]),python(&d["precision"]),{let ids=strings(&a["applicant_ids"])?.join(",");if ids.is_empty(){"不明".to_owned()}else{ids}}))?,"state":if truth(&a["applicant_ids"])&&["id","name"].contains(&s(&a["person_key"][0])?){"observed"}else{"unknown"}}));
        }
        if d["start"] != d["end"] {
            links.push(json!({"source":first,"target":first+1,"gap":false,"state":"observed"}));
        }
    }
    for c in arr(&stats["candidates"])? {
        if !["id", "name"].contains(&s(&c["person_key"][0])?)
            || !truth(&c["from_ids"])
            || !truth(&c["to_ids"])
            || strings(&c["reason_codes"])?
                .iter()
                .any(|r| r == "unknown_applicants")
        {
            continue;
        }
        let a = episodes[s(&c["preceding_episode_id"])?];
        let b = episodes[s(&c["following_episode_id"])?];
        let old = arr(&a["observations"])?
            .iter()
            .max_by_key(|o| o["observed_date"]["end"].as_str())
            .ok_or(RenderError::Invalid)?;
        // Python max keeps the first item at equal dates.
        let old_end = s(&old["observed_date"]["end"])?;
        let old = arr(&a["observations"])?
            .iter()
            .find(|o| o["observed_date"]["end"] == old_end)
            .ok_or(RenderError::Invalid)?;
        let new = arr(&b["observations"])?
            .iter()
            .min_by_key(|o| o["observed_date"]["start"].as_str())
            .ok_or(RenderError::Invalid)?;
        let p = token(&c["person_key"])?;
        let (Some(source), Some(target)) = (
            endpoints.get(&(p.clone(), s(&old["record_id"])?.to_owned(), "end")),
            endpoints.get(&(p, s(&new["record_id"])?.to_owned(), "start")),
        ) else {
            continue;
        };
        let status = s(&c["employment_status"])?;
        let state = if status == "confirmed" {
            "confirmed"
        } else if ["rejected", "conflicting", "pending", "withdrawn"].contains(&status)
            || c["candidate_status"] == "unknown"
        {
            "observed"
        } else {
            "inferred"
        };
        links.push(json!({"source":source,"target":target,"gap":i(&c["missing_calendar_years"])? >0,"state":state}));
        let previous = s(&nodes[*target]["label"])?;
        nodes[*target]["label"] = json!(label(&format!(
            "{status} 証拠{}/review{} {previous}",
            arr(&c["evidence"])?.len(),
            arr(&c["reviews"])?.len()
        ))?);
    }
    let mut events: Vec<Value> = vec![];
    let mut event_positions = BTreeMap::new();
    let mut matches = vec![];
    for c in arr(&stats["corporate_changes"])? {
        matches.extend(arr(&c["event_matches"])?);
    }
    for c in arr(&stats["candidates"])? {
        matches.extend(arr(&c["corporate_matches"])?);
    }
    for event in matches {
        let fields = [
            "event_id",
            "type",
            "status",
            "scope",
            "entity_ids",
            "record_ids",
            "source_ids",
            "announcement_date",
            "effective_date",
        ];
        let fact = Value::Object(
            fields
                .into_iter()
                .map(|k| (k.to_owned(), event[k].clone()))
                .collect(),
        );
        let id = s(&event["event_id"])?;
        if let Some(&idx) = event_positions.get(id) {
            require(events[idx] == fact)?;
        } else {
            event_positions.insert(id, events.len());
            events.push(fact);
        }
    }
    let mut bands = vec![];
    for event in &events {
        let d = if truth(&event["effective_date"]["start"]) {
            &event["effective_date"]
        } else {
            &event["announcement_date"]
        };
        let kind = match s(&event["type"])? {
            "patent_rights_transfer" => "rights_transfer",
            "business_transfer" => "organizational_transfer",
            v => v,
        };
        if !truth(&d["start"])
            || !["announced", "completed"].contains(&s(&event["status"])?)
            || kind == "minority_investment"
            || years.is_empty()
            || bands.len() >= 6
        {
            continue;
        }
        let start = date_position(s(&d["start"])?)?;
        let end = date_position(s(&d["end"])?)?;
        if start < years[0] as f64 || end > (years[years.len() - 1] + 1) as f64 {
            continue;
        }
        bands.push(json!({"id":view(s(&event["event_id"])?),"start":start,"end":end,"label":label(&format!("{} ({}) 企業事実・在籍未確認",python(&d["raw"]),python(&d["precision"])))?,"kind":kind,"status":event["status"]}));
    }
    let labels = selected
        .iter()
        .map(|p| {
            let key: Value = serde_json::from_str(p).map_err(|_| RenderError::Invalid)?;
            label(s(&key[1])?)
        })
        .collect::<R<Vec<_>>>()?;
    Ok(
        json!({"kind":"inventor-timeline","lanes":labels,"years":years,"nodes":nodes,"links":links,"bands":bands,"context":format!("表示 {}/{} 特許関係観測、候補 {} 件、企業帯 {}/{}、日付欠損 {}。省略は表示のみ。区間は元の日付精度の不確実範囲、在籍期間ではない。推定リンクは雇用移動候補、独立の証拠・レビューのみ雇用確認。企業事実・M&Aの確認は個人雇用の確認ではない。欠損日付は補完しない。氏名一致のみは本人確認や移動証拠ではない。空白は退職を意味せず、複数出願人は特許共記載であり兼務確認ではない。",nodes.len()/2,associations.len(),candidates.len(),bands.len(),events.len(),python(&stats["coverage"]["missing_dates"]))}),
    )
}
type Weights = BTreeMap<(String, String), BigRational>;
fn fractional(
    associations: &Associations<'_>,
    episodes: &Indexed<'_>,
    candidates: &Indexed<'_>,
    axis: &str,
) -> R<BTreeMap<String, Weights>> {
    let mut boundary: BTreeMap<(String, String), Option<String>> = BTreeMap::new();
    if axis == "group" {
        let mut records: BTreeMap<&str, &Value> = BTreeMap::new();
        for ((_, record), association) in associations {
            let relations = &association["group_relations"];
            if let Some(before) = records.insert(record, relations) {
                require(before == relations)?;
            }
        }
        for (id, e) in episodes {
            for legal in strings(&e["applicant_ids"])? {
                let mut parents = BTreeSet::new();
                for record in strings(&e["record_ids"])? {
                    let relations = *records.get(record.as_str()).ok_or(RenderError::Invalid)?;
                    let rows = arr(relations)?
                        .iter()
                        .filter(|r| r["child_id"] == legal && truth(&r["controlling"]))
                        .collect::<Vec<_>>();
                    if rows.len() != 1 || rows[0]["strength"] != "definite" {
                        parents.clear();
                        break;
                    }
                    parents.insert(s(&rows[0]["parent_id"])?.to_owned());
                }
                boundary.insert(
                    (id.clone(), legal),
                    if parents.len() == 1 {
                        parents.into_iter().next()
                    } else {
                        None
                    },
                );
            }
        }
    }
    let mut expected = BTreeMap::new();
    for (id, c) in candidates {
        let mut weights = Weights::new();
        let removed = strings(&c["removed_ids"])?;
        let added = strings(&c["added_ids"])?;
        if !c["canonical_inventor_id"].is_null() && !removed.is_empty() && !added.is_empty() {
            let mass = BigRational::new(BigInt::from(1), BigInt::from(removed.len() * added.len()));
            for a in &removed {
                for b in &added {
                    let source = if axis == "group" {
                        boundary
                            .get(&(s(&c["preceding_episode_id"])?.to_owned(), a.clone()))
                            .ok_or(RenderError::Invalid)?
                            .clone()
                    } else {
                        Some(a.clone())
                    };
                    let target = if axis == "group" {
                        boundary
                            .get(&(s(&c["following_episode_id"])?.to_owned(), b.clone()))
                            .ok_or(RenderError::Invalid)?
                            .clone()
                    } else {
                        Some(b.clone())
                    };
                    if let (Some(a), Some(b)) = (source, target)
                        && a != b
                    {
                        *weights.entry((a, b)).or_default() += &mass;
                    }
                }
            }
        }
        expected.insert(id.clone(), weights);
    }
    Ok(expected)
}
pub(super) fn flow(stats: &Value) -> R<Value> {
    let (associations, episodes, candidates) = operands(stats)?;
    let ids = arr(&stats["nodes"])?
        .iter()
        .map(|n| Ok(s(&n["entity_id"])?.to_owned()))
        .collect::<R<Vec<_>>>()?;
    require(unique(&ids))?;
    let fractional_allocation = stats["provenance"]["allocation"] == "fractional_flows";
    let axis = s(&stats["provenance"]["axis"])?;
    let expected = if fractional_allocation {
        fractional(&associations, &episodes, &candidates, axis)?
    } else {
        BTreeMap::new()
    };
    let layer = s(&stats["provenance"]["layer"])?;
    let mut seen = BTreeSet::new();
    let mut buckets: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut masses = Weights::new();
    let mut allocated = BigRational::zero();
    for f in arr(&stats["flows"])? {
        let a = s(&f["from_id"])?;
        let b = s(&f["to_id"])?;
        let inventors = set(&f["inventor_ids"])?;
        let candidate_ids = set(&f["candidate_ids"])?;
        require(
            seen.insert(s(&f["flow_id"])?)
                && ids.iter().any(|id| id == a)
                && ids.iter().any(|id| id == b)
                && a != b
                && i(&f["unique_inventors"])? == inventors.len() as i64
                && i(&f["transition_events"])? == candidate_ids.len() as i64
                && f["layer"] == layer,
        )?;
        for id in &candidate_ids {
            let c = *candidates.get(id).ok_or(RenderError::Invalid)?;
            require(
                (layer != "confirmed_employment_move" || c["employment_status"] == "confirmed")
                    && c["canonical_inventor_id"]
                        .as_str()
                        .is_some_and(|id| inventors.contains(id))
                    && truth(&c["from_ids"])
                    && truth(&c["to_ids"]),
            )?;
        }
        let pair = (a.to_owned(), b.to_owned());
        buckets.entry(pair.clone()).or_default().extend(inventors);
        if fractional_allocation {
            let weight = exact(&f["flow_weight"])?;
            let event = exact(&f["event_mass"])?;
            require(weight == event)?;
            let mut expected_mass = BigRational::zero();
            for id in strings(&f["candidate_ids"])? {
                expected_mass += expected
                    .get(&id)
                    .ok_or(RenderError::Invalid)?
                    .get(&pair)
                    .cloned()
                    .unwrap_or_default();
            }
            require(!expected_mass.is_zero() && weight == expected_mass)?;
            *masses.entry(pair).or_default() += weight;
        }
        if stats.get("allocation_summary").is_some() {
            allocated += exact(&f["event_mass"])?;
        }
    }
    let mut unallocated = BigRational::zero();
    if let Some(summary) = stats.get("allocation_summary") {
        for u in arr(&stats["unallocated"])? {
            unallocated += exact(&u["event_mass"])?;
        }
        let eligible = candidates
            .values()
            .filter(|c| !c["canonical_inventor_id"].is_null())
            .count();
        let total = BigRational::from_integer(BigInt::from(eligible));
        require(
            i(&summary["eligible_events"])? == eligible as i64
                && exact(&summary["allocated_event_mass"])? == allocated
                && exact(&summary["unallocated_event_mass"])? == unallocated
                && exact(&summary["total_event_mass"])? == total
                && &allocated + &unallocated == total,
        )?;
    }
    let mut selected = ids.clone();
    selected.sort();
    selected.truncate(40);
    let positions = index(&selected)?;
    let mut nodes = vec![];
    for (idx, key) in selected.iter().enumerate() {
        let angle = 2.0 * std::f64::consts::PI * idx as f64 / selected.len() as f64;
        let value = buckets
            .iter()
            .filter(|((a, b), _)| key == a || key == b)
            .flat_map(|(_, members)| members.iter())
            .collect::<BTreeSet<_>>()
            .len();
        nodes.push(json!({"id":view(key),"label":label(key)?,"x":rounded(angle.cos())?,"y":rounded(angle.sin())?,"value":value,"group":idx,"hop":null}));
    }
    let state = match layer {
        "observed_association_change" => "observed",
        "individual_move_candidate" => "inferred",
        "confirmed_employment_move" => "confirmed",
        "organizational_transfer_candidate" => "corporate",
        _ => return Err(RenderError::Invalid),
    };
    let mut edges = vec![];
    for ((a, b), members) in &buckets {
        if let (Some(source), Some(target)) = (positions.get(a), positions.get(b))
            && edges.len() < 300
        {
            edges.push(json!({"source":source,"target":target,"value":if fractional_allocation{json!(number(masses.get(&(a.clone(),b.clone())).ok_or(RenderError::Invalid)?)?)}else{json!(members.len())},"directed":true,"state":state}));
        }
    }
    let mut allocation_caption = format!(
        "axis={axis}、allocation={}。",
        stats["provenance"]["allocation"]
            .as_str()
            .unwrap_or("unique_inventors")
    );
    if stats.get("allocation_summary").is_some() {
        allocation_caption.push_str(&format!(
            "未配分質量 {}/{}。",
            unallocated.numer(),
            unallocated.denom()
        ));
    }
    let weight_caption = if fractional_allocation {
        "線幅は按分イベント質量（人数ではない）、同ペアの状態bucketを質量和へ統合。"
    } else {
        "線幅は同ペアの全状態bucketに属するcanonical人物和集合、反復イベント件数ではない。"
    };
    Ok(
        json!({"kind":"inventor-network","nodes":nodes,"edges":edges,"focus":null,"context":format!("表示 {}/{} 法人・{}/{} 有向ペア。採用層={layer}、未配分 {} 行。{allocation_caption}省略は表示のみ。線は観測出願人の集合変化。{weight_caption}円面積は関与canonical人物の和集合。候補・企業事実と個人雇用確認は独立。特許の企業間変化を雇用移動やM&Aの証明としない。固定円周配置の距離に分析的意味はない。",nodes.len(),ids.len(),edges.len(),buckets.len(),arr(&stats["unallocated"])?.len())}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_fraction_retains_leap_day() {
        assert_eq!(date_position("2024-03-01").unwrap(), 2024.0 + 60.0 / 366.0);
        assert!(date_position("2023-02-29").is_err());
        assert!(date_position("9999-01-01").is_err());
    }
}
