use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::{
    canonical_v2::{self, ascii_escape, python_json},
    errors::AnalysisContractError,
    unicode16::{control_or_format, py_isspace},
};

const MAX_TABLE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TableFormat {
    Csv,
    Text,
}

const MOBILITY_TABLES: [(&str, &str); 5] = [
    (
        "candidates",
        "candidate_id person_key canonical_inventor_id identity_status from_ids to_ids removed_ids added_ids retained_ids preceding_episode_id following_episode_id preceding_observation_count following_observation_count preceding_dates following_dates period_start period_end possible_period_start possible_period_end missing_calendar_years gap_year_distance observed_status candidate_status employment_status corporate_status interpretations reason_codes supporting_signals corporate_matches evidence reviews conflicts corporate_conflicts record_ids source_ids default_flow_adoption",
    ),
    (
        "associations",
        "person_key record_id observed_date applicant_ids identity_status source_ids group_relations entity_aliases",
    ),
    (
        "episodes",
        "episode_id person_key start end record_ids applicant_ids unknown_applicants parallel_association observations",
    ),
    (
        "unbound_reviews",
        "review_id inventor_id claim status reason reviewed_date evidence_ids event_ids record_ids source_ids supersedes_review_id active",
    ),
    (
        "corporate_changes",
        "change_id person_key type entity_ids record_ids from_relations to_relations event_matches employment_confirmation",
    ),
];
const NATIVE_IDENTITY_TABLE: (&str, &str) = (
    "identity_evidence",
    "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
);

fn tables(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "ranking.v1" => &[("rows", "row_kind label value count share")],
        "ranking.v2" => &[("rows", "row_kind label value count share")],
        "matrix.v1" => &[("cells", "x_index y_index x_label y_label value row_count")],
        "timeline.v1" => &[("series", "label is_other year value row_count")],
        "composition.v1" => &[("items", "label is_other value row_count share share_basis")],
        "growth.v1" => &[(
            "series",
            "label is_other year value row_count growth_rate growth_state",
        )],
        "concentration.v1" => &[(
            "series",
            "label is_other year value row_count contribution_count classification",
        )],
        "lifecycle.v1" => &[("points", "label x y size stage")],
        "growth-quadrant.v1" => &[(
            "points",
            "label total_count quadrant long.previous long.recent long.rate_percent long.state short.previous short.recent short.rate_percent short.state",
        )],
        "text-keywords.v1" => &[
            ("overall", "term score doc_freq term_freq"),
            ("groups", "group document_count"),
            ("group_terms", "group term score doc_freq term_freq"),
        ],
        "text-cooccurrence.v1" => &[
            ("nodes", "term doc_freq degree weighted_degree community_id"),
            ("edges", "source target cooccurrence weight"),
            ("communities", "community_id size top_terms"),
        ],
        "representative-patents.v1" => &[
            (
                "representatives",
                "rank id title centroid_similarity mmr_score",
            ),
            ("target_similar", "rank id title similarity"),
        ],
        "whitespace.v1" => &[(
            "opportunities",
            "row col count whitespace_score neighborhood_density scarcity_score incumbent_absence incumbents_present",
        )],
        "rta.v1" => &[
            (
                "cells",
                "applicant classification count applicant_share classification_share rta",
            ),
            (
                "top_pairs",
                "applicant classification count applicant_share classification_share rta",
            ),
        ],
        "portfolio-diversity.v1" => &[(
            "metrics",
            "group total_count category_count hhi hhi_10000 shannon_entropy evenness gini cr4 start_count end_count cagr",
        )],
        "family-footprint.v1" => &[
            (
                "summary",
                "family_count families_with_known_country multi_country_families multi_country_share missing_country_rows",
            ),
            ("size_distribution", "size family_count"),
            ("matrix", "applicant country record_count family_count"),
        ],
        "entry-exit.v1" => &[("points", "label count first_year last_year active_recent")],
        "citation.v1" => &[("points", "point_id label year citation_value")],
        "matrix-composition.v1" => &[("items", "label count share")],
        "new-entrants.v1" => &[
            (
                "applicants",
                "label first_year row_count classification_memberships",
            ),
            ("cells", "applicant classification count share"),
        ],
        "compara.v1" => &[("cells", "x y a_count b_count difference")],
        "cooccurrence.v1" => &[
            ("label_counts", "label count"),
            ("pairs", "source target count"),
            ("cells", "x y count"),
        ],
        "collaboration-network.v1" => &[("nodes", "label count"), ("edges", "source target count")],
        "inventor-tracking.v1" => &[
            ("inventors", "inventor count first_year last_year"),
            (
                "observations",
                "year inventor cluster_id count missing_applicant_rows applicants",
            ),
            ("co_inventions", "year source target count"),
            ("affiliations", "year inventor applicant count"),
            ("clusters", "cluster_id year members"),
            ("cluster_links", "source target count split merge inventors"),
            (
                "affiliation_changes",
                "inventor from_year to_year gap_years from_cluster to_cluster status added_applicants removed_applicants",
            ),
        ],
        "uniqueness.v1" => &[(
            "groups",
            "group record_count total_item_count unique_item_count uniqueness_rate items_truncated unique_items",
        )],
        "shared-involvement.v1" => &[(
            "groups",
            "group record_count total_item_count shared_item_count shared_rate involvement_record_count items_truncated shared_items",
        )],
        "inventor-network.v1" => &[
            (
                "nodes",
                "person_key inventor_id display_name identity_status caveats candidate_ids source_ids activity degree strength betweenness_unweighted betweenness_weighted pagerank community_id",
            ),
            (
                "edges",
                "source target weight unit_ids record_ids first_observation last_observation missing_date_records classifications",
            ),
            (
                "unplottable",
                "person_key inventor_id display_name identity_status caveats candidate_ids source_ids activity reason",
            ),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
        ],
        "inventor-technology.v1" => &[
            (
                "profiles",
                "person_key inventor_id display_name identity_status candidate_ids source_ids activity classification_total entropy hhi predominant_classification undefined_reason",
            ),
            (
                "cells",
                "person_token classification count unit_count share relative_specialization",
            ),
            ("classifications", "classification count reference_share"),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
        ],
        "inventor-activity.v1" => &[
            (
                "people",
                "person_key inventor_id identity_status cumulative_unit_activity cumulative_unique_units annual_unit_presences missing_date_unit_ids",
            ),
            ("calendar", "year observed record_count unit_count"),
            (
                "observations",
                "person_token year observed unit_count unit_ids record_ids activity classifications partners added_partners continued_partners not_observed_partners community_id",
            ),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
        ],
        "inventor-cluster-flow.v1" => &[
            ("nodes", "node_id year kind members size split merge"),
            (
                "links",
                "source target source_year target_year members width kind",
            ),
            (
                "unplottable",
                "person_key inventor_id identity_status candidate_ids source_ids reasons",
            ),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
        ],
        "inventor-similarity.v1" => &[
            (
                "features",
                "person_key inventor_id identity_status values undefined_reason",
            ),
            (
                "similarities",
                "source target cosine undefined_reason shared_classifications",
            ),
            ("co_inventor_edges", "source target weight"),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
        ],
        "inventor-impact.v1" => &[
            (
                "people",
                "person_key inventor_id identity_status activity known_citation_activity raw_sum raw_mean adjusted_sum adjusted_mean recent_activity partial_citation_coverage unplottable_reasons",
            ),
            (
                "units",
                "unit_id record_ids citation_count filing_year adjusted_value undefined_reasons",
            ),
            (
                "cohorts",
                "filing_year classification distinct_units reference_weight raw_mean undefined_reason",
            ),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
            (
                "citation_evidence",
                "record_id snapshot_date entry_state citation_count citing_ids citation_ids source_ids",
            ),
        ],
        "inventor-ego-network.v1" => &[
            (
                "nodes",
                "person_key inventor_id display_name identity_status caveats candidate_ids source_ids activity degree strength betweenness_unweighted betweenness_weighted pagerank community_id",
            ),
            (
                "edges",
                "source target weight unit_ids record_ids first_observation last_observation missing_date_records classifications",
            ),
            (
                "unplottable",
                "person_key inventor_id display_name identity_status caveats candidate_ids source_ids activity reason",
            ),
            ("hop_membership", "person_token hop"),
            (
                "partners",
                "person_token weight unit_ids record_ids first_observation last_observation missing_date_records classifications",
            ),
            (
                "identity_evidence",
                "person_key person_token inventor_id display_name identity_status caveats candidate_ids source_ids",
            ),
        ],
        "inventor-mobility.v1" | "inventor-mobility-evidence.v1" => &[
            MOBILITY_TABLES[0],
            MOBILITY_TABLES[1],
            MOBILITY_TABLES[2],
            MOBILITY_TABLES[3],
            MOBILITY_TABLES[4],
            NATIVE_IDENTITY_TABLE,
        ],
        "inventor-mobility-flow.v1" => &[
            MOBILITY_TABLES[0],
            MOBILITY_TABLES[1],
            MOBILITY_TABLES[2],
            MOBILITY_TABLES[3],
            MOBILITY_TABLES[4],
            (
                "flows",
                "flow_id from_id to_id layer status employment_status corporate_status reason_codes unique_inventors transition_events inventor_ids candidate_ids axis mode allocation weight_basis flow_weight event_mass record_ids source_ids evidence_ids review_ids event_ids",
            ),
            (
                "unallocated",
                "candidate_id reason layer status axis mode allocation weight_basis employment_status corporate_status reason_codes event_mass from_legal_id to_legal_id from_id to_id",
            ),
            NATIVE_IDENTITY_TABLE,
        ],
        _ => unreachable!("only migrated definitions are formatted"),
    }
}

fn escape_json(encoded: &str, separator: bool) -> String {
    let mut result = String::new();
    for character in encoded.chars() {
        if (separator && character == '|')
            || control_or_format(character)
            || matches!(character, '\u{2028}' | '\u{2029}')
        {
            ascii_escape(character, &mut result);
        } else {
            result.push(character);
        }
    }
    result
}

fn cell(value: &Value, csv: bool) -> String {
    if value.is_null() {
        return if csv {
            String::new()
        } else {
            "null".to_owned()
        };
    }
    if let Some(value) = value.as_str() {
        let mut readable = String::new();
        for character in value.chars() {
            if control_or_format(character) && !matches!(character, '\t' | '\n' | '\r') {
                write!(readable, "\\u{:04x}", character as u32).unwrap();
            } else {
                readable.push(character);
            }
        }
        if !csv {
            let quoted = serde_json::to_string(&readable).expect("strings serialize");
            return quoted[1..quoted.len() - 1]
                .replace('|', "\\|")
                .replace('\u{2028}', "\\u2028")
                .replace('\u{2029}', "\\u2029");
        }
        if readable
            .trim_start_matches(py_isspace)
            .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠'])
            || readable.starts_with(['\t', '\r', '\n'])
        {
            readable.insert(0, '\'');
        }
        return readable;
    }
    escape_json(&python_json(value, false, false), !csv)
}

struct Output {
    text: String,
    csv: bool,
}

impl Output {
    fn append(&mut self, text: &str) -> Result<(), AnalysisContractError> {
        if self.text.len() + text.len() > MAX_TABLE_BYTES {
            return Err(AnalysisContractError(
                "table output exceeds published limits",
            ));
        }
        self.text.push_str(text);
        Ok(())
    }

    fn row(&mut self, fields: &[String]) -> Result<(), AnalysisContractError> {
        if !self.csv {
            self.append(&fields.join(" | "))?;
        } else {
            for (index, field) in fields.iter().enumerate() {
                if index != 0 {
                    self.append(",")?;
                }
                if field.contains([',', '"', '\r', '\n']) {
                    self.append("\"")?;
                    self.append(&field.replace('"', "\"\""))?;
                    self.append("\"")?;
                } else {
                    self.append(field)?;
                }
            }
        }
        self.append("\n")
    }
}

fn series_row(series: &Value, year: &Value, index: usize) -> Value {
    let mut row = json!({
        "label": series["label"], "is_other": series["is_other"], "year": year,
        "value": series["values"][index], "row_count": series["row_counts"][index],
    });
    for field in ["growth_rate", "growth_state"] {
        if let Some(item) = series.get(field) {
            row[field] = item.clone();
        }
    }
    for (array, field) in [
        ("contribution_counts", "contribution_count"),
        ("classifications", "classification"),
    ] {
        if let Some(items) = series.get(array) {
            row[field] = items[index].clone();
        }
    }
    row
}

fn context_row(
    output: &mut Output,
    id: &str,
    field_count: usize,
    path: &str,
    value: &Value,
) -> Result<(), AnalysisContractError> {
    let placeholder = match value {
        Value::Object(_) => Some("{}"),
        Value::Array(_) => Some("[]"),
        _ => None,
    };
    let encoded = placeholder.map_or_else(|| python_json(value, output.csv, false), str::to_owned);
    let pointer = Value::String(path.to_owned());
    if output.csv {
        let mut fields = vec![id.to_owned(), "context".to_owned()];
        fields.resize(2 + field_count, String::new());
        fields.push(python_json(&pointer, true, false));
        fields.push(encoded);
        output.row(&fields)?;
    } else {
        output.row(&[cell(&pointer, false), escape_json(&encoded, true)])?;
    }
    match value {
        Value::Object(items) => {
            for (key, child) in items {
                let component = key.replace('~', "~0").replace('/', "~1");
                context_row(
                    output,
                    id,
                    field_count,
                    &format!("{path}/{component}"),
                    child,
                )?;
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                context_row(output, id, field_count, &format!("{path}/{index}"), child)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn format_table(
    document: impl std::borrow::Borrow<Value>,
    raw_spec: &[u8],
    format: TableFormat,
    context: bool,
) -> Result<String, AnalysisContractError> {
    let document = document.borrow();
    let csv = format == TableFormat::Csv;
    let id = document["analysis_id"].as_str().unwrap_or("ranking.v1");
    let tables = tables(id);
    let mut columns = Vec::new();
    if csv {
        for (_, names) in tables {
            for name in names.split_ascii_whitespace() {
                if !columns.contains(&name) {
                    columns.push(name);
                }
            }
        }
    }
    let mut output = Output {
        text: String::new(),
        csv,
    };
    if csv {
        let mut fields = vec!["analysis_id".to_owned(), "table".to_owned()];
        fields.extend(columns.iter().map(|name| (*name).to_owned()));
        if context {
            fields.extend(["context_path".to_owned(), "context_value".to_owned()]);
        }
        output.row(&fields)?;
    } else {
        output.append(&format!("{id}\n"))?;
    }
    let data = &document[if id == "ranking.v1" { "result" } else { "data" }];
    for &(table, names) in tables {
        let names = names.split_ascii_whitespace().collect::<Vec<_>>();
        if !csv {
            output.append(&format!("\n[{table}]\n{}\n", names.join(" | ")))?;
        }
        let mut found = false;
        let mut write_row = |row: &Value| -> Result<(), AnalysisContractError> {
            let mut fields = if csv {
                vec![id.to_owned(), table.to_owned()]
            } else {
                Vec::new()
            };
            let selected = if csv { &columns } else { &names };
            fields.extend(selected.iter().map(|column| {
                if csv && !names.contains(column) {
                    return String::new();
                }
                let value = column.split('.').fold(row, |value, key| &value[key]);
                cell(value, csv)
            }));
            if csv && context {
                fields.extend([String::new(), String::new()]);
            }
            found = true;
            output.row(&fields)
        };
        let table_data = if crate::inventor::contract::variant(id).is_some()
            && !matches!(table, "identity_evidence" | "citation_evidence")
        {
            &data["statistics"]
        } else {
            data
        };
        if table == "summary" && id == "family-footprint.v1" {
            write_row(data)?;
            continue;
        }
        if table == "group_terms" && id == "text-keywords.v1" {
            for group in data["groups"].as_array().expect("validated keyword groups") {
                for entry in group["terms"].as_array().expect("validated terms") {
                    let mut row = entry.clone();
                    row["group"] = group["group"].clone();
                    write_row(&row)?;
                }
            }
        }
        let rows = match (id, table) {
            ("text-keywords.v1", "group_terms") => &[][..],
            ("representative-patents.v1", "target_similar") if table_data[table].is_null() => {
                &[][..]
            }
            _ => table_data[table].as_array().expect("validated table rows"),
        };
        for row in rows {
            if table == "series" {
                for (index, year) in data["x"]
                    .as_array()
                    .expect("validated series axis")
                    .iter()
                    .enumerate()
                {
                    write_row(&series_row(row, year, index))?;
                }
            } else {
                write_row(row)?;
            }
        }
        if !csv && !found {
            output.append("(no rows)\n")?;
        }
    }
    if context {
        if !csv {
            output.append("\n[context]\nJSON Pointer | JSON value\n")?;
        }
        let spec = canonical_v2::parse_to_depth(raw_spec, false, 64)
            .map_err(|_| AnalysisContractError("analysis spec is not legacy JSON"))?;
        context_row(
            &mut output,
            id,
            columns.len(),
            "",
            &json!({"spec": spec, "analysis": document}),
        )?;
    }
    Ok(output.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_embedded_carriage_return_with_lf_terminator() {
        let mut output = Output {
            text: String::new(),
            csv: true,
        };
        output
            .row(&["a".to_owned(), "b\rc".to_owned(), "d".to_owned()])
            .unwrap();
        assert_eq!(output.text, "a,\"b\rc\",d\n");
    }
}
