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
fn catalog_keeps_old_marks_and_lists_public_analyses() {
    let f = Fixture::new();
    let catalog = json_success(&f.run(&["capabilities", "--json"]));
    let items = catalog["analyses"].as_array().unwrap();
    assert_eq!(items.len(), 36);
    assert_eq!(
        items
            .iter()
            .flat_map(|item| item["render_marks"].as_array().unwrap())
            .collect::<std::collections::HashSet<_>>()
            .len(),
        28
    );
    for name in [
        "rta",
        "portfolio-diversity",
        "family-footprint",
        "text-keywords",
        "text-cooccurrence",
        "representative-patents",
        "whitespace",
    ] {
        for kind in ["parameters", "result"] {
            let filename = format!("{name}-{kind}-v1.schema.json");
            let schema = json_success(&f.run(&["schema", &filename, "--json"]));
            assert!(!schema.is_null());
        }
    }
}

#[test]
fn manifests_are_canonical_relative_and_do_not_change_stdout() {
    use patent_analysis_core::provenance::hash;

    let f = Fixture::new();
    f.write("one.csv", b"Id,Applicant\nA,X\n");
    f.write("two.json", br#"[{"Id":"B","Applicant":"Y"}]"#);
    let inspect = [
        "inspect",
        "one.csv",
        "--profile",
        "column-alias.v2",
        "--json",
    ];
    let before = f.run(&inspect);
    let mut with = inspect.to_vec();
    with.extend_from_slice(&["--manifest", "inspect.json"]);
    assert_eq!(f.run(&with).stdout, before.stdout);
    let evidence = fs::read(f.0.join("inspect.json")).unwrap();
    let record: Value = serde_json::from_slice(&evidence).unwrap();
    assert_eq!(record["command"], "inspect");
    assert_eq!(record["provenance_contract_version"], "1.0.0");
    assert_eq!(
        record["public_lineage"]["inputs"][0],
        json!({
            "path":"one.csv","row_count":1,"sha256":hash(b"Id,Applicant\nA,X\n")
        })
    );
    assert_eq!(
        record["public_lineage"]["output"]["sha256"],
        hash(&before.stdout)
    );
    assert_eq!(
        record["public_lineage"]["column_bindings"]["applicant"],
        json!(["Applicant"])
    );
    assert_eq!(f.run(&with).status.code(), Some(6));
    assert_eq!(fs::read(f.0.join("inspect.json")).unwrap(), evidence);
    *with.last_mut().unwrap() = "replica.json";
    assert_eq!(f.run(&with).stdout, before.stdout);
    assert_eq!(fs::read(f.0.join("replica.json")).unwrap(), evidence);
    let collision = f.run(&[
        "merge",
        "one.csv",
        "two.json",
        "--output",
        "should-not-exist.csv",
        "--manifest",
        "inspect.json",
        "--json",
    ]);
    assert_eq!(collision.status.code(), Some(6));
    assert!(!f.0.join("should-not-exist.csv").exists());

    let merged = json_success(&f.run(&[
        "merge",
        "one.csv",
        "two.json",
        "--output",
        "merged.csv",
        "--dedupe-key",
        "Id",
        "--manifest",
        "merge.json",
        "--json",
    ]));
    let record: Value = serde_json::from_slice(&fs::read(f.0.join("merge.json")).unwrap()).unwrap();
    assert_eq!(record["public_lineage"]["inputs"], merged["inputs"]);
    assert_eq!(
        record["public_lineage"]["output"]["sha256"],
        hash(&fs::read(f.0.join("merged.csv")).unwrap())
    );
    assert_eq!(
        record["reproducibility_params"]["options"]["dedupe_policy"],
        "first"
    );

    let failure = f.run(&[
        "inspect",
        "missing.csv",
        "--manifest",
        "failed.json",
        "--json",
    ]);
    assert_eq!(failure.status.code(), Some(3));
    assert!(!f.0.join("failed.json").exists());
    for target in ["../out.json", "out.csv", "CON.json", "out.json:stream"] {
        assert_eq!(
            f.run(&["inspect", "one.csv", "--manifest", target, "--json"])
                .status
                .code(),
            Some(3)
        );
    }
}

#[test]
fn analysis_manifest_records_resolved_columns_and_exact_table_bytes() {
    use patent_analysis_core::provenance::hash;

    let f = Fixture::new();
    f.write("data.csv", "Year,Applicant\n2024,X\n2025,Y\n");
    let mut spec = f.spec(
        "timeline.v1",
        json!({"year":"Year","applicant":"Applicant"}),
        json!({"date_role":"year","series_role":"applicant","top_n":2}),
        json!([]),
    );
    spec["population"]["filters"] = json!([{
        "role":"applicant", "effect":"exclude", "match":"exact", "value": f.0.to_string_lossy(),
    }]);
    f.write("spec.json", serde_json::to_vec(&spec).unwrap());
    let no_manifest = f.analyze(&["--as-of-date", "2026-04-30", "--format", "csv"]);
    let with_manifest = f.analyze(&[
        "--as-of-date",
        "2026-04-30",
        "--format",
        "csv",
        "--manifest",
        "analysis.json",
    ]);
    assert_eq!(with_manifest.status.code(), Some(0));
    assert_eq!(with_manifest.stdout, no_manifest.stdout);
    let evidence = fs::read(f.0.join("analysis.json")).unwrap();
    let record: Value = serde_json::from_slice(&evidence).unwrap();
    let lineage = &record["public_lineage"];
    assert_eq!(
        lineage["column_bindings"],
        json!({"applicant":"Applicant","year":"Year"})
    );
    assert_eq!(lineage["output"]["sha256"], hash(&no_manifest.stdout));
    assert_eq!(
        lineage["year_range"],
        json!({"start_year":2024,"end_year":2025})
    );
    assert_eq!(
        lineage["publication_lag"][0]["affected_years"],
        json!([2024, 2025])
    );
    assert_eq!(lineage["inputs"][1]["path"], "spec.json");
    assert_eq!(
        lineage["inputs"][1]["sha256"],
        hash(&fs::read(f.0.join("spec.json")).unwrap())
    );
    assert_eq!(
        record["reproducibility_params"]["spec"]["population"]["filters"][0]["value"],
        "[redacted-path]"
    );

    let stdin_args = [
        "analyze",
        "data.csv",
        "--spec",
        "-",
        "--manifest",
        "stdin.json",
        "--json",
    ];
    let mut proc = Command::new(env!("CARGO_BIN_EXE_patent-analysis"))
        .current_dir(&f.0)
        .env("PATENT_ANALYSIS_ALLOWED_ROOT", &f.0)
        .args(stdin_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let raw = fs::read(f.0.join("spec.json")).unwrap();
    proc.stdin.take().unwrap().write_all(&raw).unwrap();
    assert!(proc.wait_with_output().unwrap().status.success());
    let record: Value = serde_json::from_slice(&fs::read(f.0.join("stdin.json")).unwrap()).unwrap();
    assert_eq!(record["public_lineage"]["inputs"][1]["path"], Value::Null);
    assert_eq!(record["public_lineage"]["inputs"][1]["sha256"], hash(&raw));
}

#[test]
fn report_accepts_pointers_dot_paths_rounding_exemptions_and_dataset_quotes() {
    let f = Fixture::new();
    f.write("one.json", br#"{"analysis_id":"rta.v1","data":{"share":0.24651,"name":"Alpha","a/b":12.349,"~key":true}}"#);
    f.write("two.json", br#"{"analysis_id":"rta","data":{"m":99}}"#);
    f.write(
        "three.json",
        br#"{"analysis_id":"ranking.v2","data":{"count":400}}"#,
    );
    f.write("data.csv", "Id,Title\nA1,熱交換器の実施例12\nA2,別の要約\n");
    f.write(
        "report.md",
        concat!(
            "# 1. 根拠\n",
            "{{rta.v1:/data/a~1b=12.35}} と {{rta.v1.data.name}} と {{rta.v1:/data/~0key=true}}\n",
            "**24.7%** <!-- ref: rta.v1:/data/share -->\n",
            "{{ranking.v2:/data/count=400}} と {{rta.data.m}}\n",
            "検証対象は2024年、2024-05-15公開。分類A01B 33/00、資料US 2024/0123456 A1。\n",
            "`sample 765` と https://example.test/916 。公開上限66 <!-- allow-number: 66 -->\n",
            "~~~text\n787 {{ignored:/pointer}}\n~~~\n",
            "> [A1:Title] 「実施例12」\n",
            "> [A1:Title] \"熱交換器\"\n",
            "\n    indented 12345\n",
        ),
    );
    let result = json_success(&f.run(&[
        "verify-report",
        "report.md",
        "--analyses",
        "one.json",
        "two.json",
        "--analyses=three.json",
        "--strict",
        "--dataset",
        "data.csv",
        "--key-column",
        "Id",
        "--json",
    ]));
    assert_eq!(result["verified"], true);
    assert_eq!(result["findings"], json!([]));
}

#[test]
fn report_returns_findings_and_distinguishes_access_from_contract_errors() {
    let f = Fixture::new();
    f.write(
        "analysis.json",
        br#"{"analysis_id":"composition.v1","data":{"x":10.25}}"#,
    );
    f.write("bad.json", b"{broken");
    f.write("data.csv", "Id,Title\nA1,Alpha\n");
    f.write(
        "report.md",
        concat!(
            "{{composition.v1:/data/x=8.25}}\n",
            "| 99 | {{composition.v1:/missing}} |\n",
            "> [A1:Title] 「Beta」\n",
            "4 <!-- allow-number: 4 --> 4\n",
        ),
    );
    let args = [
        "verify-report",
        "report.md",
        "--analyses",
        "analysis.json",
        "--json",
        "--strict",
        "--dataset",
        "data.csv",
        "--key-column",
        "Id",
    ];
    let result = f.run(&args);
    assert_eq!(result.status.code(), Some(3));
    let output: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(output["verified"], false);
    let findings = output["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["line"].as_u64().unwrap(), f["code"].as_str().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(
        findings,
        [
            (1, "value_mismatch"),
            (2, "invalid_reference"),
            (2, "unbacked_number"),
            (3, "excerpt_mismatch"),
            (4, "unbacked_number")
        ]
    );
    for (extra, code) in [
        (vec!["--analyses", "analysis.json", "analysis.json"], 2),
        (vec!["--analyses", "bad.json"], 2),
        (vec!["--analyses", "analysis.json", "--strict"], 2),
        (vec!["--analyses", "../analysis.json"], 3),
        (vec!["--analyses"], 4),
    ] {
        let mut args = vec!["verify-report", "report.md", "--json"];
        args.extend(extra);
        assert_eq!(f.run(&args).status.code(), Some(code));
    }
}

#[test]
fn diff_uses_first_keys_and_is_deterministic_for_multivalued_columns() {
    let f = Fixture::new();
    f.write("baseline.csv", "Id,Applicant,Class,Status\nA,Alice|Bob;Alice,C02;A01,Pending\nA,Ignore,Z99,Closed\nB,Leaving,A01,Closed\n,,A01,Open\n");
    f.write("current.json", br#"[{"Id":"A","Applicant":"Alice","Class":"C02","Status":"Granted"},{"Id":"C","Applicant":"Joining|Bob","Class":"B05","Status":"Pending"}]"#);
    let args = [
        "diff",
        "baseline.csv",
        "current.json",
        "--key",
        "Id",
        "--applicant-col",
        "Applicant",
        "--class-col",
        "Class",
        "--status-col",
        "Status",
        "--top-n",
        "3",
    ];
    let result = json_success(&f.run(&args));
    assert_eq!(result["added_keys"], json!(["C"]));
    assert_eq!(result["removed_keys"], json!(["B"]));
    assert_eq!(result["summary"]["baseline"]["duplicate_key_rows"], 1);
    assert_eq!(result["summary"]["baseline"]["empty_key_rows"], 1);
    assert_eq!(result["summary"]["continuing_count"], 1);
    assert_eq!(result["applicants"]["entrants"][0]["label"], "Joining");
    assert_eq!(result["applicants"]["exits"][0]["label"], "Leaving");
    assert_eq!(
        result["classifications"]["increases"][0],
        json!({"label":"B05","baseline_count":0,"current_count":1,"delta":1,"change_rate":null})
    );
    assert_eq!(result["classifications"]["decreases"][0]["delta"], -2);
    assert_eq!(
        result["status_transitions"],
        json!([{"from":"Pending","to":"Granted","count":1}])
    );
    let mut md = args.to_vec();
    md.extend_from_slice(&["--format", "markdown"]);
    let output = f.run(&md);
    assert!(text(&output).contains("# スナップショット比較"));
    assert!(text(&output).contains("| Pending | Granted | 1 |"));
    assert_eq!(
        f.run(&["diff", "baseline.csv", "../current.json", "--key", "Id"])
            .status
            .code(),
        Some(3)
    );
}

#[test]
fn diff_truncates_sorted_keys_without_losing_summary_counts() {
    let f = Fixture::new();
    f.write("baseline.csv", "Id\n");
    let mut many = String::from("Id\n");
    for i in (0..1002).rev() {
        many.push_str(&format!("K{i:04}\n"));
    }
    f.write("many.csv", many);
    let result =
        json_success(&f.run(&["diff", "baseline.csv", "many.csv", "--key", "Id", "--json"]));
    assert_eq!(result["summary"]["added_count"], 1002);
    assert_eq!(result["truncated"], true);
    assert_eq!(result["added_keys"].as_array().unwrap().len(), 1000);
    assert_eq!(result["added_keys"][0], "K0000");
    assert_eq!(result["added_keys"][999], "K0999");
    let help = f.run(&["--help"]);
    assert!(
        ["render", "merge", "verify-report", "diff"]
            .into_iter()
            .all(|command| text(&help).contains(command))
    );
}

fn read_fixture_json(f: &Fixture, name: &str) -> Value {
    serde_json::from_slice(&fs::read(f.0.join(name)).unwrap()).unwrap()
}

#[test]
fn keywords_use_global_document_frequency_and_keep_repeated_segments() {
    let f = Fixture::new();
    f.write("data.csv", "Text,Other,Group,Period\nalpha;alpha,pump,A,20240509\nalpha,optics,B,2025/1/2\nthe,invention,A,2020\n");
    let group = json!({"text":"Text","other":"Other","group":"Group"});
    let base =
        json!({"text_roles":["text","other"],"group_role":"group","min_df":1,"max_df_ratio":1});
    f.spec("text-keywords.v1", group.clone(), base.clone(), json!([]));
    let result = json_success(&f.analyze(&["--json"]));
    let data = &result["data"];
    assert_eq!(data["document_count"], 2);
    assert_eq!(data["vocabulary_size"], 3);
    assert_eq!(data["overall"][0]["term"], "alpha");
    assert_eq!(data["overall"][0]["doc_freq"], 2);
    assert_eq!(data["overall"][0]["term_freq"], 3);
    near(&data["overall"][0]["score"], 7.0 / 6.0);
    near(
        &data["overall"][1]["score"],
        ((3.0_f64 / 2.0).ln() + 1.0) / 2.0,
    );
    assert_eq!(data["groups"][0]["document_count"], 1);
    let alpha = data["groups"][0]["terms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["term"] == "alpha")
        .unwrap();
    near(&alpha["score"], 2.0 / 3.0);
    let csv = f.analyze(&["--format", "csv"]);
    assert!(text(&csv).contains("text-keywords.v1,group_terms,alpha,"));
    let rendered_table = f.analyze(&["--format", "text"]);
    assert!(text(&rendered_table).contains("[group_terms]"));

    let mut bm25 = base.clone();
    bm25["weighting"] = json!("bm25");
    bm25["bm25_k1"] = json!(0);
    f.spec("text-keywords.v1", group.clone(), bm25, json!([]));
    let result = json_success(&f.analyze(&["--json"]));
    assert_eq!(result["data"]["overall"][0]["term"], "optics");
    assert_eq!(result["data"]["overall"][1]["term"], "pump");
    near(
        &result["data"]["overall"][0]["score"],
        std::f64::consts::LN_2,
    );
    near(&result["data"]["overall"][2]["score"], 2.0 * (1.2_f64).ln());

    let mut filtered = base;
    filtered["min_df"] = json!(2);
    filtered["max_df_ratio"] = json!(0.95);
    f.spec("text-keywords.v1", group, filtered, json!([]));
    let result = json_success(&f.analyze(&["--json"]));
    assert_eq!(result["data"]["overall"], json!([]));
    assert_eq!(result["data"]["groups"][0]["document_count"], 1);

    let mut year =
        json!({"text_roles":["text","other"],"date_role":"observed","min_df":1,"max_df_ratio":1});
    let bindings = json!({"text":"Text","other":"Other","observed":"Period"});
    f.spec(
        "text-keywords.v1",
        bindings.clone(),
        year.clone(),
        json!(["date.auto.v1"]),
    );
    let dated = json_success(&f.analyze(&["--json", "--manifest", "keywords.json"]));
    assert_eq!(dated["data"]["groups"][0]["group"], "2024");
    assert_eq!(dated["data"]["groups"][1]["group"], "2025");
    let manifest = read_fixture_json(&f, "keywords.json");
    assert_eq!(
        manifest["public_lineage"]["year_range"],
        json!({"start_year":2024,"end_year":2025})
    );
    assert_eq!(
        manifest["public_lineage"]["column_bindings"]["observed"],
        "Period"
    );
    year["group_role"] = json!("observed");
    f.spec("text-keywords.v1", bindings, year, json!([]));
    assert_eq!(f.analyze(&["--json"]).status.code(), Some(2));
}

#[test]
fn text_cooccurrence_projects_top_edges_and_relabels_communities() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Text\nalpha beta gamma\nalpha beta\nbeta delta\ngamma\n",
    );
    f.spec(
        "text-cooccurrence.v1",
        json!({"body":"Text"}),
        json!({"text_roles":["body"],"min_df":1,"min_cooccurrence":1,"max_edges":2}),
        json!([]),
    );
    let result = json_success(&f.analyze(&["--json", "--manifest", "network.json"]));
    let data = &result["data"];
    assert_eq!(data["document_count"], 4);
    assert_eq!(data["edges"][0]["source"], "alpha");
    assert_eq!(data["edges"][0]["target"], "beta");
    assert_eq!(data["edges"][0]["cooccurrence"], 2);
    near(&data["edges"][0]["weight"], 2.0 / 3.0);
    assert_eq!(data["edges"][1]["source"], "alpha");
    assert_eq!(data["edges"][1]["target"], "gamma");
    assert_eq!(data["edges"].as_array().unwrap().len(), 2);
    assert_eq!(data["nodes"][0]["degree"], 2);
    near(&data["nodes"][0]["weighted_degree"], 1.0);
    assert_eq!(data["nodes"][2]["degree"], 0);
    assert_eq!(
        data["communities"][0],
        json!({"community_id":0,"size":2,"top_terms":["beta","gamma"]})
    );
    assert!(text(&f.analyze(&["--format", "text"])).contains("[communities]"));
    assert_eq!(
        read_fixture_json(&f, "network.json")["public_lineage"]["output"]["analysis_id"],
        "text-cooccurrence.v1"
    );
}

#[test]
fn representatives_use_cosines_and_reject_empty_or_ambiguous_targets() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Id,Text,Title\nB,alpha,Repeated\nA,alpha,First\nC,beta,Different\nD,the invention,Empty\n",
    );
    let bindings = json!({"patent":"Id","text":"Text","title":"Title"});
    let params = json!({"id_role":"patent","text_roles":["text"],"title_role":"title","top_k":3,
        "mmr_lambda":0.5,"target_id":"A"});
    f.spec(
        "representative-patents.v1",
        bindings.clone(),
        params.clone(),
        json!([]),
    );
    let result = json_success(&f.analyze(&["--json", "--manifest", "representatives.json"]));
    let data = &result["data"];
    assert_eq!(data["document_count"], 3);
    assert_eq!(data["representatives"][0]["id"], "A");
    assert_eq!(data["representatives"][1]["id"], "C");
    assert_eq!(data["representatives"][2]["id"], "B");
    near(
        &data["representatives"][0]["centroid_similarity"],
        2.0 / 5.0_f64.sqrt(),
    );
    near(
        &data["representatives"][1]["mmr_score"],
        0.5 / 5.0_f64.sqrt(),
    );
    assert_eq!(data["target_similar"][0]["id"], "B");
    near(&data["target_similar"][0]["similarity"], 1.0);
    near(&data["target_similar"][1]["similarity"], 0.0);
    assert_eq!(
        read_fixture_json(&f, "representatives.json")["reproducibility_params"]["spec"]["parameters"]
            ["target_id"],
        "A"
    );
    for target in ["D", "UNKNOWN"] {
        let mut bad = params.clone();
        bad["target_id"] = json!(target);
        f.spec(
            "representative-patents.v1",
            bindings.clone(),
            bad,
            json!([]),
        );
        assert_eq!(f.analyze(&["--json"]).status.code(), Some(2));
    }
    let mut no_target = params;
    no_target.as_object_mut().unwrap().remove("target_id");
    f.spec("representative-patents.v1", bindings, no_target, json!([]));
    assert_eq!(
        json_success(&f.analyze(&["--json"]))["data"]["target_similar"],
        Value::Null
    );
    assert!(text(&f.analyze(&["--format", "text"])).contains("[target_similar]"));
    f.write(
        "data.csv",
        "Id,Text,Title\nA,pump,First\nA,optics,Duplicate\n",
    );
    assert_eq!(f.analyze(&["--json"]).status.code(), Some(2));
}

#[test]
fn whitespace_scores_the_projected_matrix_and_preserves_empty_cells() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Row,Column,Company\nA,X,P\nA,X,P\nA|A,Y,Q\nB,Y,Q\n",
    );
    let params =
        json!({"row_role":"row","col_role":"col","applicant_role":"applicant","top_incumbents":2});
    f.spec(
        "whitespace.v1",
        json!({"row":"Row","col":"Column","applicant":"Company"}),
        params,
        json!([]),
    );
    let result = json_success(&f.analyze(&["--json", "--manifest", "whitespace.json"]));
    let data = &result["data"];
    assert_eq!(data["total_contributions"], 4);
    assert_eq!(data["row_count"], 2);
    assert_eq!(data["col_count"], 2);
    assert_eq!(data["incumbents"], json!(["P", "Q"]));
    let best = &data["opportunities"][0];
    assert_eq!(best["row"], "B");
    assert_eq!(best["col"], "X");
    assert_eq!(best["count"], 0);
    near(&best["neighborhood_density"], 2.0 / 3.0);
    near(&best["scarcity_score"], 1.0);
    near(&best["incumbent_absence"], 1.0);
    near(&best["whitespace_score"], 0.85);
    assert_eq!(data["opportunities"][1]["incumbents_present"], json!(["Q"]));
    assert_eq!(
        read_fixture_json(&f, "whitespace.json")["public_lineage"]["column_bindings"]["col"],
        "Column"
    );
    assert!(text(&f.analyze(&["--format", "csv"])).contains("whitespace.v1,opportunities,B,X,0,"));

    f.spec(
        "whitespace.v1",
        json!({"row":"Row","col":"Column"}),
        json!({"row_role":"row","col_role":"col"}),
        json!([]),
    );
    let without = json_success(&f.analyze(&["--json"]));
    let best = &without["data"]["opportunities"][0];
    assert_eq!(best["incumbent_absence"], Value::Null);
    near(&best["whitespace_score"], 0.55 * (2.0 / 3.0) + 0.45);
    f.write("data.csv", "Row,Column,Company\n,X,P\n");
    let empty = json_success(&f.analyze(&["--json"]));
    assert_eq!(empty["data"]["opportunities"], json!([]));
    assert_eq!(empty["data"]["total_contributions"], 0);
}

#[test]
fn oversized_text_is_a_sanitized_contract_error() {
    let f = Fixture::new();
    f.write(
        "data.csv",
        "Text\n".to_owned() + &"sampletoken ".repeat(8193),
    );
    f.spec(
        "text-keywords.v1",
        json!({"text":"Text"}),
        json!({"text_roles":["text"]}),
        json!([]),
    );
    let result = f.analyze(&["--json", "--manifest", "should-not-exist.json"]);
    assert_eq!(result.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&result.stdout).contains("sampletoken"));
    assert!(!f.0.join("should-not-exist.json").exists());
}

#[test]
fn doctor_reports_redacted_environment_and_prioritizes_the_root_boundary() {
    let f = Fixture::new();
    f.write("unsigned.exe", "not an executable");
    let unavailable = f.run(&["doctor", "--node", "absent.exe", "--json"]);
    assert_eq!(unavailable.status.code(), Some(5));
    let report: Value = serde_json::from_slice(&unavailable.stdout).unwrap();
    assert_eq!(report["binary_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(report["analysis_count"], 36);
    assert_eq!(report["mark_count"], 28);
    assert_eq!(report["root"]["status"], "ok");
    let checks = report["runtime"]["checks"].as_array().unwrap();
    assert_eq!(
        checks
            .iter()
            .filter(|item| {
                item["component"]
                    .as_str()
                    .unwrap()
                    .starts_with("resources.")
                    && item["ok"] == true
            })
            .count(),
        5
    );
    let node = f.0.join("unsigned.exe");
    let rejected = f.run(&["doctor", "--node", node.to_str().unwrap(), "--json"]);
    assert_eq!(rejected.status.code(), Some(5));
    let diagnostic = String::from_utf8(rejected.stdout).unwrap();
    assert!(diagnostic.contains("node.signature_untrusted"));
    assert!(!diagnostic.contains("unsigned.exe"));
    assert!(!diagnostic.contains("node.probe_failed"));

    let invalid = f.run(&[
        "doctor",
        "--root",
        "outside-marker",
        "--node",
        node.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(invalid.status.code(), Some(4));
    let diagnostic = String::from_utf8(invalid.stdout).unwrap();
    assert!(diagnostic.contains("root.invalid"));
    assert!(diagnostic.contains("node.skipped"));
    assert!(!diagnostic.contains("outside-marker"));
    assert!(!diagnostic.contains("unsigned.exe"));
    assert_eq!(
        f.run(&["doctor", "--root", "--json"]).status.code(),
        Some(4)
    );
}

#[test]
fn skills_install_matches_the_catalog_and_leaves_collisions_intact() {
    use patent_analysis_core::provenance;
    let f = Fixture::new();
    let catalog = json_success(&f.run(&["skills", "list", "--json"]));
    let arguments = [
        "skills",
        "install",
        "--target",
        "dir",
        "--dest",
        "nested/package",
        "--json",
    ];
    let installed = json_success(&f.run(&arguments));
    assert_eq!(installed, catalog);
    let directory = f.0.join("nested/package");
    for name in ["SKILL.md", "references/commands.md"] {
        let file = &catalog["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["path"] == name)
            .unwrap();
        let bytes = fs::read(directory.join(name)).unwrap();
        assert_eq!(file["bytes"], bytes.len());
        assert_eq!(file["sha256"], provenance::hash(&bytes));
        assert_eq!(file.as_object().unwrap().len(), 3);
    }
    fs::write(directory.join("SKILL.md"), "existing user file").unwrap();
    assert_eq!(f.run(&arguments).status.code(), Some(6));
    assert_eq!(
        fs::read_to_string(directory.join("SKILL.md")).unwrap(),
        "existing user file"
    );
    let mut overwrite = Vec::from(arguments);
    overwrite.push("--overwrite");
    assert_eq!(json_success(&f.run(&overwrite)), catalog);
    assert_eq!(
        provenance::hash(&fs::read(directory.join("SKILL.md")).unwrap()),
        catalog["files"][0]["sha256"]
    );

    f.write("blocked-file", b"");
    for invalid in [
        "../escape-marker",
        "blocked-file",
        "nested/CON",
        "nested/trailing.",
    ] {
        let failed = f.run(&[
            "skills", "install", "--target", "dir", "--dest", invalid, "--json",
        ]);
        assert_eq!(failed.status.code(), Some(4), "{invalid}");
        assert!(!String::from_utf8(failed.stdout).unwrap().contains(invalid));
    }
    assert_eq!(
        f.run(&["skills", "install", "--target", "dir"])
            .status
            .code(),
        Some(4)
    );
}

#[test]
fn integrated_mcp_runs_ndjson_with_the_existing_startup_contract() {
    let f = Fixture::new();
    let input = f.0.join("mcp input");
    let output = f.0.join("mcp output");
    fs::create_dir(&input).unwrap();
    fs::create_dir(&output).unwrap();
    f.write("requests.jsonl", concat!(
        "{\"jsonrpc\":\"2.0\",\"method\":\"initialize\",\"id\":1,\"params\":{\"protocolVersion\":\"2025-11-25\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"1\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"tools/list\",\"id\":2,\"params\":{}}\n",
    ));
    let child = Command::new(env!("CARGO_BIN_EXE_patent-analysis"))
        .args([
            "mcp",
            "--input-root",
            &format!("data={}", input.display()),
            "--output-root",
            &format!("svg={}", output.display()),
        ])
        .stdin(File::open(f.0.join("requests.jsonl")).unwrap())
        .output()
        .unwrap();
    assert!(child.status.success());
    assert!(child.stderr.is_empty());
    let lines: Vec<Value> = std::str::from_utf8(&child.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines[0]["result"]["serverInfo"]["name"],
        "patent-analysis-cli"
    );
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 6);
    let other = f.run(&["mcp", "--input-root", "private=path"]);
    assert_eq!(other.status.code(), Some(2));
    assert_eq!(other.stderr, b"MCP startup configuration is invalid\r\n");
}
