use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::InspectError;

use super::{
    corporate::{self, MAX_COMPARISONS, RowBudget, bounded, stable_id, strings},
    identity::{Identity, PersonKey, eligible},
    mobility_evidence,
    models::{Day, Observation, ObservationDate},
    sidecars::{Snapshot, TABLES},
};

type Context<'a> = BTreeMap<&'a str, Vec<Value>>;
type Statuses = BTreeMap<PersonKey, BTreeSet<&'static str>>;

const DISCLAIMERS: [&str; 4] = [
    "patent_applicant_association_is_not_employment",
    "candidate_period_is_not_guaranteed_employment_interval",
    "calendar_gaps_are_not_proof_of_absence_or_retirement",
    "corporate_completion_does_not_confirm_personal_employment_move",
];

fn identity_facts(row: &Observation) -> BTreeSet<impl Ord + '_> {
    fn facts(p: &Identity) -> impl Ord + '_ {
        (
            &p.key,
            p.status,
            &p.display,
            &p.sources,
            &p.candidates,
            &p.caveats,
        )
    }
    row.inventors.iter().map(facts).collect()
}

fn prepare<'a>(
    rows: &[&'a Observation],
    snapshot: Option<&Snapshot>,
) -> Result<(Vec<&'a Observation>, Statuses), InspectError> {
    let mut records = BTreeMap::new();
    for &row in rows {
        let prior: &Observation = records.entry(row.record_id.as_str()).or_insert(row);
        if !prior.same_evidence(row) || identity_facts(prior) != identity_facts(row) {
            return Err(InspectError::Invalid);
        }
    }
    let rows = records.into_values().collect::<Vec<_>>();
    let mut kinds = BTreeSet::new();
    let mut statuses = Statuses::new();
    let mut association_count = 0;
    for row in &rows {
        if row.date.start.is_some() {
            kinds.insert(row.date.kind.as_str());
        }
        association_count += row.inventor_keys().len();
        for identity in &row.inventors {
            statuses
                .entry(identity.key.clone())
                .or_default()
                .insert(identity.status);
        }
    }
    if kinds.len() > 1 || statuses.len() > 200 || association_count > 5000 {
        return Err(InspectError::Invalid);
    }
    if let Some(snapshot) = snapshot {
        let reviews = snapshot.rows("reviews");
        let corporate_checks = rows.iter().map(|o| o.applicant_ids.len()).sum::<usize>()
            * (snapshot.rows("groups").len() + snapshot.rows("entity_aliases").len());
        let evidence_checks = association_count
            * (2 * (snapshot.rows("events").len() + snapshot.rows("sources").len())
                + snapshot.rows("personal_evidence").len()
                + 3 * reviews.len()
                + reviews
                    .iter()
                    .map(|review| {
                        ["evidence_ids", "event_ids", "record_ids"]
                            .iter()
                            .map(|field| strings(&review[*field]).count())
                            .sum::<usize>()
                    })
                    .sum::<usize>());
        if corporate_checks + evidence_checks > MAX_COMPARISONS
            || TABLES
                .iter()
                .map(|(name, _)| snapshot.rows(name).len())
                .sum::<usize>()
                > 5000
        {
            return Err(InspectError::Invalid);
        }
        let people = statuses
            .keys()
            .filter(|(kind, _)| *kind == "id")
            .map(|(_, value)| value.clone())
            .collect::<BTreeSet<_>>();
        snapshot.validate_observations(rows.iter().copied(), &people)?;
    }
    Ok((rows, statuses))
}

fn contexts<'a>(
    observations: &[&'a Observation],
    snapshot: Option<&Snapshot>,
) -> Result<(Context<'a>, Context<'a>), InspectError> {
    let mut relations = BTreeMap::new();
    let mut aliases = BTreeMap::new();
    let mut budget = RowBudget::default();
    for &row in observations {
        let mut row_relations = Vec::new();
        let mut row_aliases = Vec::new();
        for applicant in &row.applicant_ids {
            row_relations.extend(corporate::relations(snapshot, applicant, &row.date)?);
            row_aliases.extend(corporate::aliases(snapshot, applicant, &row.date)?);
        }
        let mut relation = Value::Array(row_relations);
        let mut alias = Value::Array(row_aliases);
        budget.spend(&relation)?;
        budget.spend(&alias)?;
        relations.insert(
            row.record_id.as_str(),
            std::mem::take(relation.as_array_mut().unwrap()),
        );
        aliases.insert(
            row.record_id.as_str(),
            std::mem::take(alias.as_array_mut().unwrap()),
        );
    }
    Ok((relations, aliases))
}

struct Episode<'a> {
    id: String,
    start: Day,
    end: Day,
    records: Vec<&'a str>,
    applicants: BTreeSet<&'a str>,
    unknown: bool,
    rows: Vec<&'a Observation>,
    observations: Vec<Value>,
}

impl<'a> Episode<'a> {
    fn from_rows(key: &PersonKey, rows: Vec<&'a Observation>) -> Self {
        let start = rows[0].date.start.unwrap();
        let end = rows.iter().map(|row| row.date.end.unwrap()).max().unwrap();
        let mut by_id = rows.clone();
        by_id.sort_unstable_by_key(|row| row.record_id.as_str());
        let records = by_id
            .iter()
            .map(|row| row.record_id.as_str())
            .collect::<Vec<_>>();
        let id = stable_id("ep_", &json!([key, records]));
        let applicants = rows
            .iter()
            .flat_map(|row| row.applicant_ids.iter().map(String::as_str))
            .collect();
        let unknown = rows.iter().any(|row| row.applicant_ids.is_empty());
        let observations = by_id.iter().map(|row| json!({
            "record_id":row.record_id,"observed_date":row.date.json(),"applicant_ids":row.applicant_ids,
        })).collect();
        Self {
            id,
            start,
            end,
            records,
            applicants,
            unknown,
            rows,
            observations,
        }
    }

    fn json(&self, key: &PersonKey) -> Value {
        json!({"episode_id":self.id, "person_key":key, "start":self.start.iso(), "end":self.end.iso(),
            "record_ids":self.records, "applicant_ids":self.applicants,
            "observations":self.observations, "unknown_applicants":self.unknown,
            "parallel_association":self.applicants.len() > 1, "unordered":true})
    }
}

fn episodes<'a>(key: &PersonKey, mut rows: Vec<&'a Observation>) -> Vec<Episode<'a>> {
    rows.sort_unstable_by_key(|row| (row.date.start, row.date.end, row.record_id.as_str()));
    let mut output = Vec::new();
    let mut group = Vec::new();
    let mut end = None;
    for row in rows {
        if end.is_some() && row.date.start > end {
            output.push(Episode::from_rows(key, std::mem::take(&mut group)));
            end = None;
        }
        end = end.max(row.date.end);
        group.push(row);
    }
    if !group.is_empty() {
        output.push(Episode::from_rows(key, group));
    }
    output
}

fn run_counts<'a>(ordered: impl Iterator<Item = &'a Episode<'a>>, gap: u16) -> Vec<usize> {
    let mut counts = Vec::new();
    let mut previous: Option<&Episode<'a>> = None;
    for episode in ordered {
        let mut count = if episode.unknown {
            0
        } else {
            episode.rows.len()
        };
        if previous.is_some_and(|prior| {
            !episode.unknown
                && !prior.unknown
                && prior.applicants == episode.applicants
                && prior.start.year.abs_diff(episode.start.year) <= gap
        }) {
            count += counts.last().copied().unwrap();
        }
        counts.push(count);
        previous = Some(episode);
    }
    counts
}

fn change_event(key: &PersonKey, event: &Value, records: &[&str]) -> Value {
    json!({
        "change_id":stable_id("cc_", &json!([key,event["event_id"]])),
        "person_key":key, "type":event["type"], "entity_ids":event["entity_ids"],
        "record_ids":records, "from_relations":[], "to_relations":[],
        "event_matches":[event], "employment_confirmation":false,
    })
}

fn same_relations(
    key: &PersonKey,
    old: &Episode<'_>,
    new: &Episode<'_>,
    history: &Context<'_>,
) -> Vec<Value> {
    let records = combined_records(old, new);
    let mut changes = Vec::new();
    for entity in &old.applicants {
        let controlling = |episode: &Episode<'_>| {
            episode
                .rows
                .iter()
                .flat_map(|row| &history[row.record_id.as_str()])
                .filter(|relation| {
                    relation["child_id"] == *entity && relation["controlling"] == true
                })
                .collect::<Vec<_>>()
        };
        let before = controlling(old);
        let after = controlling(new);
        let parents = |data: &[&Value]| {
            data.iter()
                .map(|r| r["parent_id"].as_str().unwrap().to_owned())
                .collect::<BTreeSet<_>>()
        };
        if parents(&before) != parents(&after) {
            changes.push(json!({
                "change_id":stable_id("cc_", &json!([key,entity,old.id,new.id])),
                "person_key":key, "type":"group_change", "entity_ids":[entity],
                "record_ids":records, "from_relations":before, "to_relations":after,
                "event_matches":[], "employment_confirmation":false,
            }));
        }
    }
    changes
}

fn combined_records<'a>(old: &Episode<'a>, new: &Episode<'a>) -> Vec<&'a str> {
    let mut records = old
        .records
        .iter()
        .chain(&new.records)
        .copied()
        .collect::<Vec<_>>();
    records.sort_unstable();
    records
}

struct CandidatePolicy {
    minimum: usize,
    gap: u16,
}

fn candidate(
    key: &PersonKey,
    statuses: &BTreeSet<&'static str>,
    old: &Episode<'_>,
    new: &Episode<'_>,
    counts: (usize, usize),
    policy: &CandidatePolicy,
) -> Value {
    let year_distance = new.start.year - old.end.year;
    let mut reasons = Vec::new();
    if key.0 == "name" {
        reasons.push("name_match_is_not_person_confirmation");
    }
    if old.unknown || new.unknown {
        reasons.push("unknown_applicants");
    }
    if counts.0.min(counts.1) < policy.minimum {
        reasons.push("insufficient_observations");
    }
    if year_distance > policy.gap {
        reasons.push("gap_exceeds_threshold");
    }
    let mut interpretations = vec![
        "individual_move_candidate",
        "unexplained_association_change",
    ];
    if old.applicants.len() > 1 || new.applicants.len() > 1 {
        interpretations.push("parallel_association");
    }
    let technologies = |episode: &Episode<'_>| {
        episode
            .rows
            .iter()
            .flat_map(|row| row.classifications.iter().cloned())
            .collect::<BTreeSet<_>>()
    };
    let persons = |episode: &Episode<'_>| {
        episode
            .rows
            .iter()
            .flat_map(|row| row.inventor_keys())
            .collect::<BTreeSet<_>>()
    };
    let old_technologies = technologies(old);
    let new_technologies = technologies(new);
    let old_people = persons(old);
    let new_people = persons(new);
    let sources = old
        .rows
        .iter()
        .chain(&new.rows)
        .flat_map(|row| &row.source_ids)
        .collect::<BTreeSet<_>>();
    json!({
        "candidate_id":stable_id("mc_", &json!([key,old.observations,new.observations])),
        "person_key":key,"canonical_inventor_id":(key.0=="id").then_some(&key.1),
        "identity_status":statuses, "from_ids":old.applicants, "to_ids":new.applicants,
        "removed_ids":old.applicants.difference(&new.applicants).collect::<Vec<_>>(),
        "added_ids":new.applicants.difference(&old.applicants).collect::<Vec<_>>(),
        "retained_ids":old.applicants.intersection(&new.applicants).collect::<Vec<_>>(),
        "preceding_episode_id":old.id,"following_episode_id":new.id,
        "preceding_observation_count":counts.0,"following_observation_count":counts.1,
        "preceding_dates":old.rows.iter().map(|row|row.date.json()).collect::<Vec<_>>(),
        "following_dates":new.rows.iter().map(|row|row.date.json()).collect::<Vec<_>>(),
        "period_start":old.end.iso(),"period_end":new.start.iso(),
        "possible_period_start":old.start.iso(),"possible_period_end":new.end.iso(),
        "missing_calendar_years":year_distance.saturating_sub(1),"gap_year_distance":year_distance,
        "record_ids":combined_records(old,new),"source_ids":sources,
        "observed_status":"observed","candidate_status":if reasons.is_empty() {"candidate"} else {"unknown"},
        "employment_status":"unknown","corporate_status":"unknown","interpretations":interpretations,"reason_codes":reasons,
        "supporting_signals":{
            "shared_technologies":old_technologies.intersection(&new_technologies).collect::<Vec<_>>(),
            "shared_coinventor_keys":old_people.intersection(&new_people)
                .filter(|other| other.0=="id" && *other!=key).collect::<Vec<_>>(),
            "simultaneous_canonical_persons":0,
        },
        "corporate_matches":[],"evidence":[],"reviews":[],"conflicts":[],"corporate_conflicts":[],
    })
}

fn completed_context(
    candidates: &mut [Value],
    snapshot: Option<&Snapshot>,
    budget: &mut RowBudget,
) -> Result<(), InspectError> {
    let signature = |item: &Value| {
        ["from_ids", "to_ids", "period_start", "period_end"]
            .map(|key| crate::canonical_v2::python_json(&item[key], false, false))
    };
    let mut simultaneous = BTreeMap::<_, BTreeSet<_>>::new();
    for item in candidates.iter() {
        if let Some(id) = item["canonical_inventor_id"].as_str() {
            simultaneous
                .entry(signature(item))
                .or_default()
                .insert(id.to_owned());
        }
    }
    for item in candidates {
        item["supporting_signals"]["simultaneous_canonical_persons"] =
            json!(simultaneous.get(&signature(item)).map_or(0, BTreeSet::len));
        let date = |field: &str| {
            ObservationDate::parse(item[field].as_str(), "observation")
                .expect("generated episode boundary is a date")
                .start
                .unwrap()
        };
        let matches = corporate::matches(
            snapshot,
            &strings(&item["removed_ids"]).collect::<Vec<_>>(),
            &strings(&item["added_ids"]).collect::<Vec<_>>(),
            &strings(&item["record_ids"]).collect::<Vec<_>>(),
            date("possible_period_start"),
            date("possible_period_end"),
        )?;
        let mut matches = Value::Array(matches);
        budget.spend(&matches)?;
        let events = matches.as_array_mut().unwrap();
        if events
            .iter()
            .any(|event| event["corporate_status"] == "confirmed")
        {
            item["corporate_status"] = json!("confirmed");
        }
        let interpretations = item["interpretations"].as_array_mut().unwrap();
        if events
            .iter()
            .any(|event| event["organizational_transfer_support"] == true)
        {
            interpretations.push(json!("organizational_transfer_candidate"));
        }
        if events.iter().any(rights_transfer) {
            interpretations.push(json!("patent_rights_transfer"));
        }
        interpretations.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        item["source_ids"] = json!(
            strings(&item["source_ids"])
                .chain(
                    events
                        .iter()
                        .flat_map(|event| strings(&event["source_ids"]))
                )
                .collect::<BTreeSet<_>>()
        );
        item["corporate_matches"] = matches;
    }
    Ok(())
}

fn rights_transfer(event: &Value) -> bool {
    event["type"] == "patent_rights_transfer" || event["scope"] == "patents_only"
}

fn flow_adoption(c: &Value) -> Value {
    let allocatable = !c["canonical_inventor_id"].is_null()
        && ["from_ids", "to_ids", "removed_ids", "added_ids"]
            .iter()
            .all(|key| strings(&c[*key]).count() == 1)
        && !strings(&c["reason_codes"]).any(|code| code == "unknown_applicants");
    let matches = c["corporate_matches"].as_array().unwrap();
    let direct = c["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|evidence| evidence["direct_employment_support"] == true);
    let only_rights = !matches.is_empty() && matches.iter().all(rights_transfer);
    let personal = (!only_rights || direct)
        && !matches!(
            c["employment_status"].as_str(),
            Some("rejected" | "conflicting" | "pending" | "withdrawn")
        );
    json!({
        "observed_association_change":allocatable,
        "individual_move_candidate":allocatable && personal && c["candidate_status"]=="candidate",
        "confirmed_employment_move":allocatable && c["employment_status"]=="confirmed",
        "organizational_transfer_candidate":allocatable
            && strings(&c["interpretations"]).any(|value|value=="organizational_transfer_candidate")
            && matches!(c["corporate_status"].as_str(),Some("unknown"|"confirmed")),
    })
}

pub(super) fn compute(
    rows: &[&Observation],
    params: &Value,
    snapshot: Option<&Snapshot>,
) -> Result<Value, InspectError> {
    let policy = CandidatePolicy {
        minimum: params["minimum_observations"].as_u64().unwrap_or(1) as usize,
        gap: params["maximum_gap_years"].as_u64().unwrap_or(5) as u16,
    };
    let (rows, statuses) = prepare(rows, snapshot)?;
    let (relations, aliases) = contexts(&rows, snapshot)?;
    let mut budget = RowBudget::default();
    let mut associations = Vec::new();
    let mut people = BTreeMap::<PersonKey, Vec<&Observation>>::new();
    for &row in &rows {
        for key in row.inventor_keys() {
            budget.push(&mut associations,json!({
                "person_key":key,"record_id":row.record_id,"observed_date":row.date.json(),
                "applicant_ids":row.applicant_ids,"source_ids":row.source_ids,
                "identity_status":statuses[&key], "group_relations":relations[row.record_id.as_str()],
                "entity_aliases":aliases[row.record_id.as_str()],
            }))?;
            if row.date.start.is_some() && eligible(&key) {
                people.entry(key).or_default().push(row);
            }
        }
    }
    associations.sort_unstable_by(|a, b| {
        let order = |value: &Value| {
            (
                value["person_key"][0].as_str().unwrap().to_owned(),
                value["person_key"][1].as_str().unwrap().to_owned(),
                value["record_id"].as_str().unwrap().to_owned(),
            )
        };
        order(a).cmp(&order(b))
    });
    let mut observations_by_episode = Vec::new();
    let mut candidates = Vec::new();
    let mut changes = Vec::new();
    for (key, person_rows) in people {
        let episodes = episodes(&key, person_rows);
        let mut seen_events = BTreeSet::new();
        for episode in &episodes {
            budget.push(&mut observations_by_episode, episode.json(&key))?;
            let applicants = episode.applicants.iter().copied().collect::<Vec<_>>();
            for event in corporate::matches(
                snapshot,
                &applicants,
                &applicants,
                &episode.records,
                episode.start,
                episode.end,
            )? {
                if seen_events.insert(event["event_id"].as_str().unwrap().to_owned()) {
                    budget.push(&mut changes, change_event(&key, &event, &episode.records))?;
                }
            }
        }
        let left = run_counts(episodes.iter(), policy.gap);
        let right = run_counts(episodes.iter().rev(), policy.gap);
        for (index, pair) in episodes.windows(2).enumerate() {
            let old = &pair[0];
            let new = &pair[1];
            if old.applicants == new.applicants {
                for item in same_relations(&key, old, new, &relations) {
                    budget.push(&mut changes, item)?;
                }
                let applicants = old.applicants.iter().copied().collect::<Vec<_>>();
                let records = combined_records(old, new);
                for event in corporate::matches(
                    snapshot,
                    &applicants,
                    &applicants,
                    &records,
                    old.start,
                    new.end,
                )? {
                    if matches!(
                        event["type"].as_str(),
                        Some("name_change" | "group_change" | "patent_rights_transfer")
                    ) && seen_events.insert(event["event_id"].as_str().unwrap().to_owned())
                    {
                        budget.push(&mut changes, change_event(&key, &event, &records))?;
                    }
                }
            } else {
                budget.push(
                    &mut candidates,
                    candidate(
                        &key,
                        &statuses[&key],
                        old,
                        new,
                        (left[index], right[episodes.len() - index - 2]),
                        &policy,
                    ),
                )?;
            }
        }
    }
    completed_context(&mut candidates, snapshot, &mut budget)?;
    let unbound = mobility_evidence::apply(
        &mut candidates,
        snapshot,
        params.get("review_bindings"),
        &mut budget,
    )?;
    for item in &mut candidates {
        item["default_flow_adoption"] = flow_adoption(item);
    }
    bounded(json!({
        "associations":associations,"episodes":observations_by_episode,"candidates":candidates,
        "corporate_changes":changes,"unbound_reviews":unbound,
        "coverage":{
            "observations":rows.len(),"persons":statuses.keys().filter(|key|eligible(key)).count(),
            "canonical_persons":statuses.keys().filter(|key|key.0=="id").count(),
            "missing_inventors":rows.iter().filter(|row|row.inventors.is_empty()).count(),
            "name_only_associations":rows.iter().flat_map(|row|row.inventor_keys()).filter(|key|key.0=="name").count(),
            "missing_dates":rows.iter().filter(|row|row.date.start.is_none()).count(),
            "missing_applicants":rows.iter().filter(|row|row.applicant_ids.is_empty()).count(),
            "ambiguous_associations":rows.iter().flat_map(|row|row.inventor_keys()).filter(|key|!eligible(key)).count(),
            "sidecar":if snapshot.is_some() {"provided"} else {"input_not_provided"},
        },
        "provenance":{
            "kernel_version":"mobility.1","minimum_observations":policy.minimum,"maximum_gap_years":policy.gap,
            "date_basis":"input_observation_kind","candidate_period_basis":"preceding_end_to_following_start",
            "gap_threshold_basis":"calendar_boundary_year_distance","matching_period_basis":"boundary_episode_uncertainty_envelope",
            "review_binding_basis":if params.get("review_bindings").is_some() {"explicit_candidate_ids"} else {"unambiguous_exact_scope"},
        },
        "disclaimers":DISCLAIMERS,
    }))
}
