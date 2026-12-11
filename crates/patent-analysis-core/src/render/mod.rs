mod accessibility;
mod advanced;
mod models;
mod output;
mod ranking;
mod resources;
mod runtime;
mod signature;
mod text;

use std::ffi::OsStr;

use resources::Family;
pub use runtime::{diagnose, diagnose_for_doctor};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const MAX_ANALYSIS_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_OVERLAY_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SVG_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderError {
    Invalid,
    Input,
    Usage,
    Unavailable,
    Conflict,
}

impl RenderError {
    pub fn exit(self) -> u8 {
        match self {
            Self::Invalid => 2,
            Self::Input => 3,
            Self::Usage => 4,
            Self::Unavailable => 5,
            Self::Conflict => 6,
        }
    }

    pub fn payload(self) -> Value {
        let (code, message) = match self {
            Self::Invalid => ("render.invalid", "Render input was rejected"),
            Self::Input => ("input.invalid", "Render input could not be read or parsed"),
            Self::Usage => ("usage.invalid", "Invalid patent-analysis render arguments"),
            Self::Unavailable => (
                "renderer.unavailable",
                "Trusted local renderer is unavailable",
            ),
            Self::Conflict => (
                "output.conflict",
                "Render output conflicts with an existing artifact",
            ),
        };
        json!({
            "render_contract_version": "1.0.0",
            "ok": false,
            "error": {"code": code, "message": message, "retryable": false, "details": {}}
        })
    }
}

fn canonical(value: &Value) -> Vec<u8> {
    crate::canonical_v2::python_json(value, false, true).into_bytes()
}

fn hash(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}

const CORE_MARKS: [&str; 8] = [
    "ranking-svg.v1",
    "matrix-bubble-svg.v1",
    "matrix-heatmap-svg.v1",
    "series-line-svg.v1",
    "series-stacked-bar-svg.v1",
    "composition-bar-svg.v1",
    "composition-pie-svg.v1",
    "points-bubble-svg.v1",
];

const ADVANCED_MARKS: [(&str, &str); 20] = [
    ("growth-quadrant.v1", "growth-quadrant-svg.v1"),
    ("entry-exit.v1", "entry-exit-svg.v1"),
    ("citation.v1", "citation-svg.v1"),
    ("matrix-composition.v1", "matrix-composition-svg.v1"),
    ("new-entrants.v1", "new-entrants-svg.v1"),
    ("compara.v1", "compara-svg.v1"),
    ("cooccurrence.v1", "cooccurrence-svg.v1"),
    ("collaboration-network.v1", "collaboration-network-svg.v1"),
    ("uniqueness.v1", "uniqueness-svg.v1"),
    ("shared-involvement.v1", "shared-involvement-svg.v1"),
    ("inventor-tracking.v1", "inventor-tracking-svg.v1"),
    ("inventor-network.v1", "inventor-network-svg.v1"),
    ("inventor-ego-network.v1", "inventor-ego-network-svg.v1"),
    ("inventor-technology.v1", "inventor-technology-svg.v1"),
    ("inventor-activity.v1", "inventor-activity-svg.v1"),
    ("inventor-cluster-flow.v1", "inventor-cluster-flow-svg.v1"),
    ("inventor-similarity.v1", "inventor-similarity-svg.v1"),
    ("inventor-impact.v1", "inventor-impact-svg.v1"),
    ("inventor-mobility.v1", "inventor-mobility-svg.v1"),
    ("inventor-mobility-flow.v1", "inventor-mobility-flow-svg.v1"),
];

pub fn marks() -> impl Iterator<Item = &'static str> {
    CORE_MARKS
        .into_iter()
        .chain(ADVANCED_MARKS.into_iter().map(|(_, mark)| mark))
}

pub fn is_mark(mark: &str) -> bool {
    marks().any(|known| known == mark)
}

fn canonical_values(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().all(canonical_values),
        Value::Object(items) => items.values().all(canonical_values),
        Value::Number(number) if number.is_f64() => number
            .as_f64()
            .is_some_and(|value| value.is_finite() && !(value == 0.0 && value.is_sign_negative())),
        _ => true,
    }
}

pub struct Options<'a> {
    pub output: &'a OsStr,
    pub node: Option<&'a OsStr>,
    pub mark: Option<&'a str>,
    pub palette: Option<&'a str>,
    pub value_labels: Option<&'a str>,
}

fn spec(built: &models::Built, options: &Options<'_>) -> Result<Value, RenderError> {
    let family = built.family;
    let height = if family == Family::Ranking {
        let rows = built.model["rows"]
            .as_array()
            .ok_or(RenderError::Invalid)?
            .len();
        (160 + 36 * rows).max(675)
    } else {
        675
    };
    let mut spec = json!({
        "render_spec_contract_version": "1.0.0",
        "renderer_kind": built.renderer_kind,
        "locale": "ja-JP",
        "timezone": "UTC",
        "width": 1200,
        "height": height,
        "font_family": "Yu Gothic UI, Yu Gothic, Meiryo, sans-serif",
        "animation": false,
        "axis_label_max_graphemes": 28,
        "echarts_version": "6.1.0",
        "render_profile_id": family.profile(),
    });
    match options.palette {
        None | Some("standard") => {}
        Some(palette @ ("colorblind" | "monochrome" | "high-contrast")) => {
            spec["palette"] = json!(palette);
        }
        _ => return Err(RenderError::Invalid),
    }
    if options.value_labels == Some("shown") {
        spec["value_labels"] = json!("shown");
    }
    let valid = match family {
        Family::Ranking => ranking::schema_valid("render-spec", &spec),
        family => crate::contracts::schemas::named_valid(
            &format!("{}-render-spec-v1.schema.json", family.name()),
            &spec,
        ),
    };
    valid.then_some(spec).ok_or(RenderError::Invalid)
}

fn parse(raw: &[u8], limit: u64) -> Result<(Value, bool), RenderError> {
    if raw.len() as u64 > limit {
        return Err(RenderError::Input);
    }
    crate::canonical_v2::parse_render(raw).map_err(|_| RenderError::Input)
}

pub fn render(
    raw: &[u8],
    overlay: Option<&[u8]>,
    options: Options<'_>,
) -> Result<Value, RenderError> {
    let (analysis, unrepresentable) = parse(raw, MAX_ANALYSIS_BYTES)?;
    let id = analysis["analysis_id"].as_str().unwrap_or_default();
    let variant = analysis["result_variant"].as_str().unwrap_or_default();
    let advanced = ADVANCED_MARKS.iter().find(|(known, _)| *known == id);
    let built = if let Some((_, mark)) = advanced {
        if unrepresentable
            || overlay.is_some()
            || options.value_labels.is_some()
            || options.mark.is_some_and(|requested| *mark != requested)
        {
            return Err(RenderError::Invalid);
        }
        models::Built {
            model: advanced::build(&analysis, id, mark)?,
            family: Family::Advanced,
            mark,
            renderer_kind: "advanced.svg",
        }
    } else {
        if id == "inventor-mobility-evidence.v1"
            || options
                .mark
                .is_some_and(|mark| ADVANCED_MARKS.iter().any(|(_, item)| *item == mark))
        {
            return Err(RenderError::Invalid);
        }
        let ranking = !matches!(variant, "series" | "composition" | "points")
            && !(id == "matrix.v1" && variant == "matrix");
        let overlay = match overlay {
            Some(raw)
                if ranking
                    && options.value_labels.is_none()
                    && matches!(options.mark, None | Some("ranking-svg.v1")) =>
            {
                let (overlay, unrepresentable) = parse(raw, MAX_OVERLAY_BYTES)?;
                if unrepresentable {
                    return Err(RenderError::Invalid);
                }
                Some(overlay)
            }
            Some(_) => return Err(RenderError::Invalid),
            None => None,
        };
        if unrepresentable {
            return Err(RenderError::Invalid);
        }
        models::build(
            &analysis,
            id,
            variant,
            options.mark,
            overlay.as_ref(),
            options.value_labels,
        )?
    };
    let spec = spec(&built, &options)?;
    let model_bytes = canonical(&built.model);
    let spec_bytes = canonical(&spec);
    if built.family == Family::Ranking && model_bytes.len() > runtime::MAX_MODEL {
        return Err(RenderError::Invalid);
    }
    if !runtime::supported() {
        return Err(RenderError::Unavailable);
    }
    let directory = output::Directory::open(options.output)?;
    let (drawing, renderer_build_digest) =
        runtime::draw(built.family, options.node, &model_bytes, &spec_bytes)?;
    let svg = accessibility::add(&drawing, &built.model, &model_bytes)?;
    if svg.len() > MAX_SVG_BYTES {
        return Err(RenderError::Unavailable);
    }
    let svg_sha256 = hash(&svg);
    let artifact_id = hash(&canonical(&json!({
        "chart_model_sha256": hash(&model_bytes),
        "render_spec_sha256": hash(&spec_bytes),
        "renderer_build_digest": renderer_build_digest,
        "svg_sha256": svg_sha256,
    })));
    let stem = built
        .mark
        .strip_suffix(".v1")
        .ok_or(RenderError::Unavailable)?;
    let filename = format!("{stem}-{artifact_id}.svg");
    let status = directory.publish(&filename, &svg)?;
    let mut receipt = json!({
        "render_contract_version": "1.0.0",
        "ok": true,
        "status": status,
        "artifact_id": artifact_id,
        "svg": filename,
        "svg_sha256": svg_sha256,
        "renderer_build_digest": renderer_build_digest,
    });
    if built.family != Family::Ranking {
        receipt["mark"] = json!(built.mark);
    }
    Ok(receipt)
}
