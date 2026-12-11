use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde_json::{Value, json};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "analysis-workflow-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, file: &str, bytes: impl AsRef<[u8]>) {
        File::create(self.0.join(file))
            .unwrap()
            .write_all(bytes.as_ref())
            .unwrap();
    }

    fn run(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_patent-analysis"))
            .env("PATENT_ANALYSIS_ALLOWED_ROOT", &self.0)
            .current_dir(&self.0)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn spec(&self, id: &str, bindings: Value, parameters: Value, profiles: Value) -> Value {
        let spec = json!({
            "analysis_contract_version": "2.0.0",
            "analysis_id": id,
            "resolution": {"bindings": bindings},
            "normalization": {"profiles": profiles},
            "population": {"filters":[],"selection_sets":[],"family_mode":"records"},
            "parameters": parameters,
        });
        self.write("spec.json", serde_json::to_vec(&spec).unwrap());
        spec
    }

    fn analyze(&self, extra: &[&str]) -> Output {
        let mut args = vec!["analyze", "data.csv", "--spec", "spec.json"];
        args.extend_from_slice(extra);
        self.run(&args)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn json_success(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn text(output: &Output) -> &str {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::str::from_utf8(&output.stdout).unwrap()
}

fn near(observed: &Value, expected: f64) {
    assert!(
        (observed.as_f64().unwrap() - expected).abs() < 1e-12,
        "{observed} versus {expected}"
    );
}

#[test]
fn merge_keeps_header_order_quotes_and_first_or_last_original_positions() {
    let f = Fixture::new();
    f.write(
        "one.csv",
        "Id,Label\n1,\"A,B\"\n2,\"line\r\nquote\"\"end\"\n,空欄\n",
    );
    f.write(
        "two.json",
        r#"[{"Zone":"JP","Id":"2","Label":"updated"},{"Id":"3","Zone":"EP"},{"Zone":"US"}]"#,
    );
    let base = [
        "merge",
        "one.csv",
        "two.json",
        "--output",
        "joined.csv",
        "--dedupe-key",
        "Id",
        "--json",
    ];
    let receipt = json_success(&f.run(&base));
    assert_eq!(receipt["inputs"][0]["path"], "one.csv");
    assert_eq!(receipt["inputs"][1]["path"], "two.json");
    assert_eq!(receipt["inputs"][0]["row_count"], 3);
    assert_eq!(receipt["inputs"][1]["row_count"], 3);
    assert_eq!(receipt["inputs"][0]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(receipt["duplicate_rows_removed"], 1);
    assert_eq!(receipt["output"]["row_count"], 5);
    let path = f.0.join("joined.csv");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "Id,Label,Zone\n1,\"A,B\",\n2,\"line\r\nquote\"\"end\",\n,空欄,\n3,,EP\n,,US\n"
    );
    assert_eq!(f.run(&base).status.code(), Some(6));
    let mut last = base.to_vec();
    last.extend_from_slice(&["--overwrite", "--dedupe-policy", "last"]);
    let last_receipt = json_success(&f.run(&last));
    assert_ne!(
        receipt["output"]["sha256"],
        last_receipt["output"]["sha256"]
    );
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "Id,Label,Zone\n1,\"A,B\",\n,空欄,\n2,updated,JP\n3,,EP\n,,US\n"
    );
}

#[test]
fn merge_rejects_unsafe_paths_and_never_replaces_output_after_input_failure() {
    let f = Fixture::new();
    f.write("one.csv", "Id,Label\n1,A\n");
    f.write("bad.csv", "Id,Label\n2,\"unclosed");
    f.write("out.csv", "unchanged");
    for args in [
        vec![
            "merge",
            "one.csv",
            "bad.csv",
            "--output",
            "out.csv",
            "--overwrite",
            "--json",
        ],
        vec![
            "merge",
            "one.csv",
            "../one.csv",
            "--output",
            "out.csv",
            "--overwrite",
            "--json",
        ],
        vec![
            "merge",
            "one.csv",
            "one.csv",
            "--output",
            "../out.csv",
            "--json",
        ],
        vec![
            "merge",
            "one.csv",
            "one.csv",
            "--output",
            "out.csv:stream.csv",
            "--json",
        ],
        vec![
            "merge", "one.csv", "one.csv", "--output", "CON.csv", "--json",
        ],
        vec![
            "merge",
            "one.csv",
            "one.csv",
            "--output",
            "other.csv",
            "--dedupe-key",
            "Absent",
            "--json",
        ],
    ] {
        let output = f.run(&args);
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["error"]["code"],
            "input.invalid"
        );
        assert_eq!(
            fs::read_to_string(f.0.join("out.csv")).unwrap(),
            "unchanged"
        );
    }
    assert!(!f.0.join("other.csv").exists());
    assert_eq!(fs::read_dir(&f.0).unwrap().count(), 3);
}

#[test]
fn rta_uses_independent_margins_and_stable_specialization_order() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Applicant,Class\nAcme AG,A01\nAcme,A01\nAcme,B02\nBeta,B02\nOrphan,\n,C03\n",
    );
    f.spec(
        "rta.v1",
        json!({"applicant":"Applicant","classification":"Class"}),
        json!({"applicant_role":"applicant","classification_role":"classification","top_n":2}),
        json!(["applicant.extended.v1"]),
    );
    let result = json_success(&f.analyze(&["--json"]));
    let data = &result["data"];
    assert_eq!(data["total_contributions"], 4);
    assert_eq!(data["cells"].as_array().unwrap().len(), 9);
    near(&data["cells"][0]["rta"], 4.0 / 3.0);
    near(&data["cells"][0]["applicant_share"], 2.0 / 3.0);
    assert_eq!(data["cells"][2]["rta"], Value::Null);
    assert_eq!(data["cells"][6]["rta"], Value::Null);
    assert_eq!(data["top_pairs"][0]["applicant"], "Beta");
    assert_eq!(data["top_pairs"][1]["applicant"], "Acme");
    assert!(text(&f.analyze(&["--format", "csv"])).contains("rta.v1,top_pairs,Beta,B02,1,"));
    assert!(text(&f.analyze(&["--format", "text", "--include-context"])).contains("[context]"));
    assert_eq!(
        json_success(&f.run(&["validate-spec", "spec.json", "--dataset", "data.csv"]))["checks_passed"],
        true
    );
}

#[test]
fn portfolio_metrics_cover_grouped_growth_and_undefined_cases() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Category,Group,Period\nA,X,20240515\nA,X,2025/5/15\nA,Y,2025-05-15\nB,Y,2025\n",
    );
    let binding = json!({"category":"Category","group":"Group","when":"Period"});
    let params = json!({"category_role":"category","group_role":"group","date_role":"when","start_year":2024,"end_year":2025});
    f.spec(
        "portfolio-diversity.v1",
        binding.clone(),
        params.clone(),
        json!(["date.auto.v1"]),
    );
    let result = json_success(&f.analyze(&["--json"]));
    let metrics = &result["data"]["metrics"];
    near(&metrics[0]["hhi"], 0.625);
    near(&metrics[0]["hhi_10000"], 6250.0);
    near(
        &metrics[0]["shannon_entropy"],
        -0.75 * 0.75_f64.ln() - 0.25 * 0.25_f64.ln(),
    );
    near(
        &metrics[0]["evenness"],
        metrics[0]["shannon_entropy"].as_f64().unwrap() / std::f64::consts::LN_2,
    );
    near(&metrics[0]["gini"], 0.25);
    near(&metrics[0]["cr4"], 1.0);
    near(&metrics[0]["cagr"], 2.0);
    assert_eq!(metrics[1]["evenness"], Value::Null);
    assert_eq!(metrics[2]["group"], "Y");
    assert_eq!(metrics[2]["cagr"], Value::Null);
    let mut same = params;
    same["end_year"] = json!(2024);
    f.spec(
        "portfolio-diversity.v1",
        binding,
        same,
        json!(["date.auto.v1"]),
    );
    assert_eq!(
        json_success(&f.analyze(&["--json"]))["data"]["metrics"][0]["cagr"],
        Value::Null
    );
    assert!(text(&f.analyze(&["--format", "text"])).contains("[metrics]"));
}

#[test]
fn family_distribution_counts_records_and_distinct_families_by_country() {
    let f = Fixture::new();
    let mut csv = String::from(
        "Family,Applicant,Country\nf1,A,JP\nf1,A,jp\nf1,A,US\nf2,A,JP\nf3,B,\n,B,EP\n",
    );
    for (n, size) in [(4, 2), (5, 6), (6, 11)] {
        for _ in 0..size {
            csv.push_str(&format!("f{n},B,\n"));
        }
    }
    f.write("data.csv", csv);
    f.spec(
        "family-footprint.v1",
        json!({"family":"Family","applicant":"Applicant","country":"Country"}),
        json!({"family_role":"family","applicant_role":"applicant","country_role":"country"}),
        json!([]),
    );
    let result = json_success(&f.analyze(&["--json"]));
    let data = &result["data"];
    assert_eq!(data["family_count"], 6);
    assert_eq!(data["families_with_known_country"], 2);
    near(&data["multi_country_share"], 0.5);
    assert_eq!(
        data["size_distribution"],
        json!([{"size":"1","family_count":2},{"size":"2","family_count":1},{"size":"3-5","family_count":1},{"size":"6-10","family_count":1},{"size":"11+","family_count":1}])
    );
    assert_eq!(
        data["matrix"][0],
        json!({"applicant":"A","country":"JP","record_count":3,"family_count":2})
    );
    assert!(text(&f.analyze(&["--format", "text"])).contains("[summary]"));
}

#[test]
fn publication_lag_is_opt_in_and_spec_matches_cli_switch() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Year,Name\n2024,山 田 太 郎\n2025,山田　太郎\n2026,Jane Doe\n2027,Jane Doe\n",
    );
    let mut spec = f.spec(
        "timeline.v1",
        json!({"year":"Year","person":"Name"}),
        json!({"date_role":"year","series_role":"person"}),
        json!(["name.cjk-compact.v1"]),
    );
    let baseline = json_success(&f.analyze(&["--json"]));
    assert_eq!(baseline["warnings"], json!([]));
    assert!(
        baseline["data"]["series"]
            .as_array()
            .unwrap()
            .iter()
            .any(|series| series["label"] == "山田太郎")
    );
    let annotated = json_success(&f.analyze(&["--as-of-date", "2026-08-31", "--json"]));
    assert_eq!(annotated["data"], baseline["data"]);
    assert_eq!(
        annotated["warnings"],
        json!([{"code":"publication_lag_window","as_of_date":"2026-08-31","cutoff_date":"2025-02-28","affected_years":[2025,2026]}])
    );
    spec["as_of_date"] = json!("2026-08-31");
    f.write("spec.json", serde_json::to_vec(&spec).unwrap());
    assert_eq!(json_success(&f.analyze(&["--json"])), annotated);
    assert_eq!(
        f.analyze(&["--as-of-date", "2026-09-01", "--json"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        f.analyze(&["--as-of-date", "2026-02-30", "--json"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn publication_lag_uses_each_analysis_period_without_changing_its_data() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Year,Category\n2020,A\n2024,A\n2025,A\n2026,A\n2027,A\n",
    );
    for (id, params, expected) in [
        (
            "growth.v1",
            json!({"date_role":"year","series_role":"category","start_year":2022,"end_year":2025}),
            json!([2025]),
        ),
        (
            "growth-quadrant.v1",
            json!({"date_role":"year","category_role":"category","long_start_year":2020,"long_end_year":2024,"short_start_year":2026,"short_end_year":2027}),
            json!([2026]),
        ),
        (
            "lifecycle.v1",
            json!({"date_role":"year","category_role":"category"}),
            json!([2025, 2026]),
        ),
        (
            "entry-exit.v1",
            json!({"date_role":"year","category_role":"category"}),
            json!([2025, 2026]),
        ),
    ] {
        f.spec(
            id,
            json!({"year":"Year","category":"Category"}),
            params,
            json!([]),
        );
        let plain = json_success(&f.analyze(&["--json"]));
        let annotated = json_success(&f.analyze(&["--json", "--as-of-date=2026-08-31"]));
        assert_eq!(plain["data"], annotated["data"], "{id}");
        assert_eq!(plain["warnings"], json!([]), "{id}");
        assert_eq!(annotated["warnings"][0]["affected_years"], expected, "{id}");
    }
}

#[test]
fn merge_applies_the_combined_column_limit_before_publication() {
    let f = Fixture::new();
    let header = (0..1000)
        .map(|index| format!("column{index}"))
        .collect::<Vec<_>>()
        .join(",");
    f.write("wide.csv", header);
    f.write("other.csv", "extra\nvalue\n");
    let result = f.run(&[
        "merge",
        "wide.csv",
        "other.csv",
        "--output",
        "output.csv",
        "--json",
    ]);
    assert_eq!(result.status.code(), Some(3));
    assert!(!f.0.join("output.csv").exists());
}

#[test]
fn catalog_keeps_old_marks_and_adds_three_public_analyses() {
    let f = Fixture::new();
    let catalog = json_success(&f.run(&["capabilities", "--json"]));
    let items = catalog["analyses"].as_array().unwrap();
    assert_eq!(items.len(), 32);
    assert_eq!(
        items
            .iter()
            .flat_map(|item| item["render_marks"].as_array().unwrap())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        28
    );
    for name in ["rta", "portfolio-diversity", "family-footprint"] {
        for kind in ["parameters", "result"] {
            let filename = format!("{name}-{kind}-v1.schema.json");
            let schema = json_success(&f.run(&["schema", &filename, "--json"]));
            assert!(!schema.is_null());
        }
    }
}
