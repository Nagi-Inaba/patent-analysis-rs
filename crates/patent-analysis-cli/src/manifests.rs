use std::{
    borrow::Cow,
    ffi::OsStr,
    io::{self, Write},
};

use patent_analysis_core::{
    analyses::{Lineage, TableFormat},
    contracts::ValidatedSpec,
    merge::DedupePolicy,
    provenance::{self, Manifest, ManifestError, assumption, reproducibility},
};

use serde_json::{Map, Value, json};

use crate::{NEWLINE, analysis_failure, write_json, write_value};

pub enum Printed<'a> {
    Json(Cow<'a, Value>),
    Line(String),
    Table(String),
}

impl Printed<'_> {
    fn write_to(&self, output: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Json(value) => {
                write_value(value, output)?;
                output.write_all(NEWLINE.as_bytes())
            }
            Self::Line(line) => write!(output, "{line}{NEWLINE}"),
            Self::Table(table) => output.write_all(table.as_bytes()),
        }
    }

    pub fn print(&self) -> io::Result<()> {
        if let Self::Json(value) = self {
            return write_json(value);
        }
        self.write_to(&mut io::stdout().lock())
    }

    fn digest(&self) -> Result<Value, ManifestError> {
        provenance::hash_output(|mut sink| self.write_to(&mut sink))
            .map(Value::String)
            .map_err(|_| ManifestError::Contract)
    }
}

pub fn prepare(
    root: Option<&OsStr>,
    target: Option<&OsStr>,
) -> Result<Option<Manifest>, ManifestError> {
    target
        .map(|target| Manifest::prepare(root, target))
        .transpose()
}

pub fn fail(json: bool, error: ManifestError) -> u8 {
    let (code, message, status) = match error {
        ManifestError::Access => ("input.invalid", "Manifest path is not permitted", 3),
        ManifestError::Conflict => (
            "output.conflict",
            "Manifest output could not be published",
            6,
        ),
        ManifestError::Contract => (
            "analysis.invalid",
            "Manifest could not be serialized within its limits",
            2,
        ),
    };
    analysis_failure(json, "1.0.0", code, message, status)
}

fn versions(fields: &[(&str, Value)]) -> Map<String, Value> {
    fields
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn candidate_bindings(resolution: &Value) -> Value {
    let mut bindings = Map::<String, Value>::new();
    for item in resolution["candidates"].as_array().into_iter().flatten() {
        if item["status"] == "active"
            && let Some(role) = item["role"].as_str()
        {
            bindings
                .entry(role.to_owned())
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .unwrap()
                .push(item["raw_header"].clone());
        }
    }
    Value::Object(bindings)
}

pub fn inspect(
    target: &Manifest,
    input: &provenance::Fingerprint,
    rows: &Value,
    resolution: &Value,
    v2: bool,
    printed: &Printed<'_>,
) -> Result<(), ManifestError> {
    let profile = &resolution["profile"];
    let assumptions = if profile.is_null() {
        json!([])
    } else {
        json!([assumption(
            "resolution",
            "profile",
            "Column alias profile",
            profile.clone()
        )])
    };
    target.publish("inspect", json!({
        "inputs": [input.evidence(rows)],
        "output": {"sha256": printed.digest()?, "row_count": rows},
        "column_bindings": candidate_bindings(resolution),
    }), assumptions, reproducibility(
        versions(&[("analysis", json!(if v2 { "2.0.0" } else { "1.0.0" }))]),
        json!({"profile": profile, "format": if matches!(printed, Printed::Json(_)) {"json"} else {"text"}}),
        None,
    ))
}

pub fn merge(
    target: &Manifest,
    receipt: &Value,
    key: Option<&str>,
    policy: DedupePolicy,
    overwrite: bool,
) -> Result<(), ManifestError> {
    let policy = if key.is_some() {
        json!(if policy == DedupePolicy::Last {
            "last"
        } else {
            "first"
        })
    } else {
        Value::Null
    };
    target.publish("merge", json!({
        "inputs": receipt["inputs"],
        "output": receipt["output"],
        "duplicate_rows_removed": receipt["duplicate_rows_removed"],
        "column_bindings": key.map(|key| json!({"dedupe_key":key})).unwrap_or_else(|| json!({})),
    }), json!([
        assumption("deduplication", "dedupe_key", "Exact match column; empty keys retained", json!(key)),
        assumption("deduplication", "dedupe_policy", "Occurrence retained for each key", policy.clone())
    ]), reproducibility(versions(&[("merge", json!("1.0.0"))]),
        json!({"dedupe_key": key, "dedupe_policy": policy, "overwrite": overwrite}), None))
}

fn period(
    id: &str,
    result: &Value,
    spec: &Value,
    projected: Option<(i64, i64)>,
) -> Option<(i64, i64)> {
    let data = &result["data"];
    let span = |object: &Value| {
        object["start_year"]
            .as_i64()
            .zip(object["end_year"].as_i64())
    };
    let axis = || {
        let list = data["x"].as_array()?;
        let year = |datum: &Value| datum.as_i64().or_else(|| datum.as_str()?.parse().ok());
        year(list.first()?).zip(year(list.last()?))
    };
    match id {
        "growth-quadrant.v1" => {
            let (start, end) = span(&data["long_span"])?;
            let (other_start, other_end) = span(&data["short_span"])?;
            Some((start.min(other_start), end.max(other_end)))
        }
        "timeline.v1" => span(&spec["parameters"]).or_else(axis),
        "growth.v1" => span(data),
        "portfolio-diversity.v1" => span(&data["period"]),
        "text-keywords.v1" if spec["parameters"]["date_role"].is_string() => {
            let groups = data["groups"].as_array()?;
            let year = |entry: &Value| entry["group"].as_str()?.parse::<i64>().ok();
            year(groups.first()?).zip(year(groups.last()?))
        }
        "lifecycle.v1" => span(&data["window"]),
        "concentration.v1" => axis(),
        "entry-exit.v1" => projected,
        _ => None,
    }
}

pub struct Analysis<'a> {
    pub spec: &'a ValidatedSpec,
    pub result: &'a Value,
    pub lineage: Lineage,
    pub as_of_date: Option<&'a str>,
    pub format: Option<TableFormat>,
    pub include_context: bool,
}

impl Analysis<'_> {
    fn lineage(&self, mut inputs: Vec<Value>, digest: Value) -> Value {
        let spec = self.spec.document();
        let output = self.result;
        let population = if self.spec.variant() == "versionless-ranking" {
            &output["result"]["population"]
        } else {
            &output["population"]
        };
        let aux = &spec["parameters"]["auxiliary"];
        for sidecar in output["data"]["provenance"]["sidecars"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let path = if sidecar["table"] == "bundle" {
                aux["path"].as_str()
            } else {
                sidecar["table"]
                    .as_str()
                    .and_then(|key| aux["tables"][key].as_str())
            };
            if let Some(path) = path {
                inputs.push(json!({"path":path.replace('\\',"/"),"sha256":sidecar["sha256"],"row_count":null}));
            }
        }
        let affected = output["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|warning| warning["code"] == "publication_lag_window")
            .collect::<Vec<_>>();
        let year_range = period(
            self.spec.analysis_id(),
            output,
            spec,
            self.lineage.year_range,
        )
        .map(|(start, end)| json!({"start_year": start, "end_year": end}));
        json!({
            "inputs": inputs, "output": {"sha256": digest, "analysis_id": self.spec.analysis_id()},
            "population": population, "column_bindings": self.lineage.column_bindings,
            "year_range": year_range, "publication_lag": affected,
        })
    }

    pub fn publish(
        &self,
        target: &Manifest,
        evidence: &provenance::Fingerprint,
        spec_input: Value,
        printed: &Printed<'_>,
    ) -> Result<(), ManifestError> {
        let spec = self.spec.document();
        let version = spec["analysis_contract_version"]
            .as_str()
            .unwrap_or("1.0.0");
        let population = self
            .result
            .get("population")
            .unwrap_or(&self.result["result"]["population"]);
        let format = match self.format {
            Some(TableFormat::Csv) => "csv",
            Some(TableFormat::Text) => "text",
            None if matches!(printed, Printed::Json(_)) => "json",
            None => "summary",
        };
        let as_of = self.as_of_date.or_else(|| spec["as_of_date"].as_str());
        let family = spec["population"]["family_mode"]
            .as_str()
            .unwrap_or("records");
        let profiles = spec
            .get("normalization")
            .map(|item| item["profiles"].clone())
            .unwrap_or_else(|| json!([]));
        let mut assumptions = vec![
            assumption(
                "population",
                "family_mode",
                "Record or earliest family representative",
                json!(family),
            ),
            assumption(
                "normalization",
                "profiles",
                "Enabled opt-in normalization profiles",
                profiles,
            ),
        ];
        if matches!(
            self.spec.analysis_id(),
            "text-keywords.v1" | "text-cooccurrence.v1" | "representative-patents.v1"
        ) {
            let params = &spec["parameters"];
            assumptions.push(assumption(
                "text",
                "include_kanji_bigrams",
                "Overlapping Kanji pairs in runs of four or more characters",
                json!(params["include_kanji_bigrams"] == true),
            ));
            assumptions.push(assumption(
                "text",
                "use_default_stopwords",
                "Use the bundled stopword list",
                json!(params["use_default_stopwords"].as_bool().unwrap_or(true)),
            ));
            let data = &self.result["data"];
            for (key, summary) in [
                ("weighting", "Document term weighting"),
                ("metric", "Document co-occurrence weight"),
                (
                    "mmr_lambda",
                    "Weight of centroid similarity in representative selection",
                ),
            ] {
                if let Some(value) = data.get(key) {
                    assumptions.push(assumption("text", key, summary, value.clone()));
                }
            }
        }
        if let Some(top_n) = spec["parameters"]
            .get("top_n")
            .or_else(|| spec.get("top_n"))
        {
            assumptions.push(assumption(
                "selection",
                "top_n",
                "Requested maximum number of ranked entries",
                top_n.clone(),
            ));
        }
        if let Some(date) = as_of {
            assumptions.push(assumption(
                "coverage",
                "as_of_date",
                "Reference date for the 18-month publication lag",
                json!(date),
            ));
        }
        target.publish("analyze",
            self.lineage(vec![evidence.evidence(&population["input_rows"]), spec_input], printed.digest()?),
            json!(assumptions), reproducibility(
                versions(&[("analysis", json!(version)), ("algorithm", json!(self.result["algorithm_version"].as_str().or_else(|| (self.spec.variant() == "versionless-ranking").then_some("1.0.0"))))]),
                json!({"format": format, "include_context": self.include_context, "as_of_date": as_of}),
                Some(spec),
            ),
        )
    }
}

pub fn render(
    target: &Manifest,
    receipt: &Value,
    inputs: Vec<Value>,
    palette: Option<&str>,
    value_labels: Option<&str>,
) -> Result<(), ManifestError> {
    let mark = receipt["mark"].as_str().unwrap_or("ranking-svg.v1");
    let palette = palette.unwrap_or("standard");
    let labels = value_labels.unwrap_or("hidden");
    target.publish("render", json!({
        "inputs": inputs,
        "output": {"sha256":receipt["svg_sha256"], "artifact_id":receipt["artifact_id"]},
    }), json!([
        assumption("drawing", "mark", "SVG chart mark", json!(mark)),
        assumption("drawing", "palette", "SVG colour palette", json!(palette)),
        assumption("drawing", "value_labels", "Matrix cell labels", json!(labels)),
    ]), reproducibility(versions(&[("render", receipt["render_contract_version"].clone())]),
        json!({"mark":mark,"palette":palette,"value_labels":labels,"renderer_build_digest":receipt["renderer_build_digest"]}), None))
}
