use std::collections::{BTreeSet, VecDeque};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use patent_analysis_core::{analyses, canonical_v2, contracts, dataset, python_casefold, render};
use serde_json::{Value, json};

use crate::{contracts as envelopes, roots::Roots};
use analyses::RunError;
use envelopes::ToolError;

const TOOL_DESCRIPTORS: &str = include_str!("../../../resources/mcp-tools.json");
const MAX_RENDER_HANDLES: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Capabilities,
    Schema,
    Inspect,
    Validate,
    Analyze,
    Render,
}

impl Tool {
    fn named(name: &str) -> Result<Self, ToolError> {
        match name {
            "patent_analysis.capabilities" => Ok(Self::Capabilities),
            "patent_analysis.schema" => Ok(Self::Schema),
            "patent_analysis.inspect" => Ok(Self::Inspect),
            "patent_analysis.validate_spec" => Ok(Self::Validate),
            "patent_analysis.analyze" => Ok(Self::Analyze),
            "patent_analysis.render" => Ok(Self::Render),
            _ => Err(ToolError::Input),
        }
    }

    fn check_arguments(self, value: &Value) -> Result<(), ToolError> {
        let (required, optional): (&[&str], &[&str]) = match self {
            Self::Capabilities => (&[], &["check_runtime"]),
            Self::Schema => (&["schema_name"], &[]),
            Self::Inspect => (&["input_root_id", "path"], &[]),
            Self::Validate => (&["spec"], &["input_root_id", "path"]),
            Self::Analyze => (&["input_root_id", "path", "spec"], &[]),
            Self::Render => (
                &["output_root_id", "output_path", "analysis_handle", "mark"],
                &["value_labels", "palette"],
            ),
        };
        let keys = value.as_object().ok_or(ToolError::Input)?;
        if required.iter().any(|key| !keys.contains_key(*key))
            || keys
                .keys()
                .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
        {
            return Err(ToolError::Input);
        }
        Ok(())
    }
}

pub fn descriptors() -> Value {
    serde_json::from_str(TOOL_DESCRIPTORS).expect("embedded MCP tool inventory")
}

struct Registry {
    analyses: Vec<Value>,
    marks: Vec<String>,
    schemas: BTreeSet<String>,
}

impl Registry {
    fn load() -> Self {
        let core = contracts::describe_capabilities();
        let analyses: Vec<_> = core["analyses"]
            .as_array()
            .expect("embedded analysis registry")
            .iter()
            .filter(|entry| entry["mcp_public"] == true)
            .cloned()
            .collect();
        let mut marks = Vec::new();
        let mut schemas = BTreeSet::from(["inventor-sidecar-v1.schema.json".to_owned()]);
        for entry in &analyses {
            for mark in entry["render_marks"]
                .as_array()
                .expect("registry mark list")
            {
                let mark = mark.as_str().expect("registry mark name").to_owned();
                if !marks.contains(&mark) {
                    assert!(render::is_mark(&mark), "unknown embedded renderer mark");
                    marks.push(mark);
                }
            }
            for field in ["spec_schema", "result_schema"] {
                if let Some(name) = entry[field]
                    .as_str()
                    .and_then(|path| path.strip_prefix("schemas/"))
                    && !name.contains('/')
                    && contracts::public_schema(name).is_some()
                {
                    schemas.insert(name.to_owned());
                }
            }
        }
        Self {
            analyses,
            marks,
            schemas,
        }
    }

    fn capabilities(&self) -> Value {
        json!({
            "mcp_capability_contract_version": "1.0.0",
            "analyses": self.analyses,
            "render_marks": self.marks,
            "schemas": self.schemas,
        })
    }

    fn definition(&self, id: &str) -> Result<&Value, ToolError> {
        self.analyses
            .iter()
            .find(|entry| entry["analysis_id"] == id)
            .ok_or(ToolError::Analysis)
    }
}

struct Document {
    handle: String,
    analysis: String,
    bytes: Vec<u8>,
}

struct Outcome {
    content: Value,
    pending: Option<Document>,
}

impl From<Value> for Outcome {
    fn from(content: Value) -> Self {
        Self {
            content,
            pending: None,
        }
    }
}

pub struct Tools {
    roots: Roots,
    registry: Registry,
    documents: VecDeque<Document>,
}

fn required<'a>(value: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or(ToolError::Input)
}

fn choice<'a>(
    arguments: &'a Value,
    key: &str,
    choices: &[&str],
) -> Result<Option<&'a str>, ToolError> {
    if arguments.get(key).is_none() {
        return Ok(None);
    }
    let value = required(arguments, key)?;
    choices
        .contains(&value)
        .then_some(Some(value))
        .ok_or(ToolError::Input)
}

fn project(value: Value) -> Value {
    match value {
        Value::Object(entries) => Value::Object(
            entries
                .into_iter()
                .filter(|(key, _)| key != "receipt" && !python_casefold(key).ends_with("sha256"))
                .map(|(key, item)| (key, project(item)))
                .collect(),
        ),
        Value::Array(entries) => Value::Array(entries.into_iter().map(project).collect()),
        value => value,
    }
}

impl Tools {
    pub fn new(roots: Roots) -> Self {
        Self {
            roots,
            registry: Registry::load(),
            documents: VecDeque::with_capacity(MAX_RENDER_HANDLES),
        }
    }

    pub fn call(&mut self, name: &str, raw: &Value) -> Value {
        match self.checked_call(name, raw) {
            Ok(value) => value,
            Err(error) => envelopes::failure(error),
        }
    }

    fn checked_call(&mut self, name: &str, raw: &Value) -> Result<Value, ToolError> {
        let tool = Tool::named(name)?;
        let arguments = envelopes::arguments(raw)?;
        tool.check_arguments(&arguments)?;
        let outcome = self.dispatch(tool, &arguments)?;
        let response = envelopes::success(outcome.content, tool == Tool::Schema)?;
        // A rejected result has no handle to publish or evict.
        if let Some(document) = outcome.pending {
            if self.documents.len() == MAX_RENDER_HANDLES {
                self.documents.pop_front();
            }
            self.documents.push_back(document);
        }
        Ok(response)
    }

    fn spec(&self, arguments: &Value) -> Result<contracts::ValidatedSpec, ToolError> {
        let spec = &arguments["spec"];
        if !spec.is_object() {
            return Err(ToolError::Input);
        }
        let bytes = canonical_v2::canonical_bytes(spec).map_err(|_| ToolError::Input)?;
        let spec = contracts::validate_spec(&bytes).map_err(|_| ToolError::Input)?;
        self.registry.definition(spec.analysis_id())?;
        Ok(spec)
    }

    fn dispatch(&self, tool: Tool, arguments: &Value) -> Result<Outcome, ToolError> {
        Ok(match tool {
            Tool::Capabilities => {
                let mut value = self.registry.capabilities();
                match arguments.get("check_runtime").map(Value::as_bool) {
                    None | Some(Some(false)) => {}
                    Some(Some(true)) => {
                        value["renderer_runtime"] = render::diagnose(self.roots.node.as_deref())
                    }
                    Some(None) => return Err(ToolError::Input),
                }
                value.into()
            }
            Tool::Schema => {
                let name = required(arguments, "schema_name")?;
                if !self.registry.schemas.contains(name) {
                    return Err(ToolError::Schema);
                }
                let schema = contracts::public_schema(name).ok_or(ToolError::Internal)?;
                json!({"schema_name": name, "schema": schema}).into()
            }
            Tool::Inspect => {
                let input = self.roots.input(
                    required(arguments, "input_root_id")?,
                    required(arguments, "path")?,
                )?;
                let (dataset, resolution) =
                    dataset::inspect_v2(input.relative.as_os_str(), input.root.as_os_str(), true)
                        .map_err(|_| ToolError::Input)?;
                json!({"dataset_contract_version":"2.0.0", "dataset":dataset, "resolution":resolution}).into()
            }
            Tool::Validate => {
                let has_root = arguments.get("input_root_id").is_some();
                let has_path = arguments.get("path").is_some();
                if has_root != has_path {
                    return Err(ToolError::Input);
                }
                let spec = self.spec(arguments)?;
                if has_root {
                    let input = self.roots.input(
                        required(arguments, "input_root_id")?,
                        required(arguments, "path")?,
                    )?;
                    analyses::preflight(input.relative.as_os_str(), input.root.as_os_str(), &spec)
                        .map_err(|_| ToolError::Input)?
                        .into()
                } else {
                    json!({"valid": true, "analysis_id": spec.analysis_id(), "spec_variant": spec.variant()}).into()
                }
            }
            Tool::Analyze => return self.analyze(arguments),
            Tool::Render => self.render(arguments)?.into(),
        })
    }

    fn analyze(&self, arguments: &Value) -> Result<Outcome, ToolError> {
        let input = self.roots.input(
            required(arguments, "input_root_id")?,
            required(arguments, "path")?,
        )?;
        let spec = self.spec(arguments)?;
        let id = spec.analysis_id();
        let document = analyses::analyze(input.relative.as_os_str(), input.root.as_os_str(), &spec)
            .map_err(|error| match error {
                RunError::Internal => ToolError::Internal,
                RunError::Input(_) | RunError::Contract(_) => ToolError::Input,
            })?;
        let bytes = canonical_v2::canonical_bytes(&document).map_err(|_| ToolError::Internal)?;
        let mut content = project(document);
        let has_marks = self.registry.definition(id)?["render_marks"]
            .as_array()
            .is_some_and(|marks| !marks.is_empty());
        if !has_marks {
            return Ok(content.into());
        }
        let mut entropy = [0; 32];
        let handle = loop {
            getrandom::fill(&mut entropy).map_err(|_| ToolError::Internal)?;
            let token = URL_SAFE_NO_PAD.encode(entropy);
            if self
                .documents
                .iter()
                .all(|document| document.handle != token)
            {
                break token;
            }
        };
        content["render_handle"] = json!(handle);
        Ok(Outcome {
            content,
            pending: Some(Document {
                handle,
                analysis: id.to_owned(),
                bytes,
            }),
        })
    }

    fn render(&self, arguments: &Value) -> Result<Value, ToolError> {
        let root_id = required(arguments, "output_root_id")?;
        let path = required(arguments, "output_path")?;
        let handle = required(arguments, "analysis_handle")?;
        let mark = required(arguments, "mark")?;
        if !self.registry.marks.iter().any(|known| known == mark) {
            return Err(ToolError::Analysis);
        }
        let document = self
            .documents
            .iter()
            .find(|value| value.handle == handle)
            .ok_or(ToolError::Analysis)?;
        let marks = self.registry.definition(&document.analysis)?["render_marks"]
            .as_array()
            .ok_or(ToolError::Internal)?;
        if !marks.iter().any(|value| value == mark) {
            return Err(ToolError::Analysis);
        }
        let value_labels = choice(arguments, "value_labels", &["hidden", "shown"])?;
        let palette = choice(
            arguments,
            "palette",
            &["standard", "colorblind", "monochrome", "high-contrast"],
        )?;
        let output = self.roots.output(root_id, path)?;
        render::render(
            &document.bytes,
            None,
            render::Options {
                output: output.path().as_os_str(),
                node: self.roots.node.as_deref(),
                mark: Some(mark),
                palette,
                value_labels,
            },
        )
        .map_err(|error| match error {
            render::RenderError::Unavailable => ToolError::Renderer,
            render::RenderError::Conflict => ToolError::Conflict,
            render::RenderError::Invalid | render::RenderError::Input => ToolError::Input,
            render::RenderError::Usage => ToolError::Internal,
        })
    }
}
