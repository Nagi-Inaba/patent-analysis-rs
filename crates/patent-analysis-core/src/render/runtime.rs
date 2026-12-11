use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::resources::{self, Family, NODE_VERSION, Resources};
use super::{MAX_SVG_BYTES, RenderError, canonical, hash};

const MAX_STDOUT: usize = 12 * 1024 * 1024;
const MAX_STDERR: usize = 64 * 1024;
pub(super) const MAX_MODEL: usize = 2 * 1024 * 1024;
pub(super) const MAX_SPEC: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PROBE: &str = concat!(
    "process.stdin.resume();process.stdin.on('end',()=>process.stdout.write(",
    "JSON.stringify({version:process.versions.node,arch:process.arch})));"
);

pub(super) fn supported() -> bool {
    cfg!(any(
        all(windows, target_arch = "x86_64"),
        all(
            target_os = "macos",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))
}

fn default_executable() -> Option<PathBuf> {
    let extensions = std::env::var("PATHEXT")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD;.VBS;.JS;.WS;.MSC".to_owned());
    let names: Vec<_> = extensions
        .split(';')
        .map(|ext| format!("node{ext}"))
        .collect();
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
        .find(|candidate| candidate.is_file())
}

fn resolve(path: Option<&OsStr>) -> Result<(PathBuf, std::fs::File), RenderError> {
    let argument = path
        .map(OsString::from)
        .or_else(|| default_executable().map(PathBuf::into_os_string))
        .ok_or(RenderError::Unavailable)?;
    crate::access::locked_local_file(&argument).map_err(|_| RenderError::Unavailable)
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None) | Err(_)) {
            let _ = self.0.kill();
        }
    }
}

enum Pipe {
    Input(io::Result<()>),
    Output(io::Result<Vec<u8>>),
    Error(io::Result<Vec<u8>>),
}

fn read_pipe(reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("renderer output limit"));
    }
    Ok(bytes)
}

fn launch(
    path: &Path,
    bootstrap: &str,
    input: Vec<u8>,
    limit: usize,
) -> Result<Vec<u8>, RenderError> {
    // Windows command discovery may append an extension or invoke a shell
    // for batch files. Launch only the verified file directly.
    if path.extension().is_none_or(|extension| {
        extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
    }) {
        return Err(RenderError::Unavailable);
    }
    let deadline = Instant::now() + TIMEOUT;
    let mut command = Command::new(path);
    command
        .args([
            "--permission",
            "--max-old-space-size=192",
            "--disable-proto=throw",
            "--eval",
            bootstrap,
        ])
        .env_clear()
        .envs([("TZ", "UTC"), ("LANG", "ja-JP"), ("LC_ALL", "ja-JP")])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(root) = std::env::var_os("SystemRoot").filter(|root| !root.is_empty()) {
        command.env("SystemRoot", root);
    }
    let mut child = ChildGuard(command.spawn().map_err(|_| RenderError::Unavailable)?);
    let mut stdin = child.0.stdin.take().ok_or(RenderError::Unavailable)?;
    let stdout = child.0.stdout.take().ok_or(RenderError::Unavailable)?;
    let stderr = child.0.stderr.take().ok_or(RenderError::Unavailable)?;
    let (send, receive) = mpsc::channel();
    let writer = send.clone();
    thread::Builder::new()
        .spawn(move || {
            let written = stdin.write_all(&input);
            drop(stdin);
            let _ = writer.send(Pipe::Input(written));
        })
        .map_err(|_| RenderError::Unavailable)?;
    let reader = send.clone();
    thread::Builder::new()
        .spawn(move || {
            let _ = reader.send(Pipe::Output(read_pipe(stdout, limit)));
        })
        .map_err(|_| RenderError::Unavailable)?;
    thread::Builder::new()
        .spawn(move || {
            let _ = send.send(Pipe::Error(read_pipe(stderr, MAX_STDERR)));
        })
        .map_err(|_| RenderError::Unavailable)?;
    let mut result = None;
    for _ in 0..3 {
        match receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| RenderError::Unavailable)?
        {
            Pipe::Input(Ok(())) | Pipe::Error(Ok(_)) => {}
            Pipe::Output(Ok(output)) => result = Some(output),

            _ => return Err(RenderError::Unavailable),
        }
    }
    loop {
        match child.0.try_wait().map_err(|_| RenderError::Unavailable)? {
            Some(status) if status.success() => return result.ok_or(RenderError::Unavailable),
            Some(_) => return Err(RenderError::Unavailable),
            None if Instant::now() >= deadline => return Err(RenderError::Unavailable),
            None => thread::sleep(Duration::from_millis(1)),
        }
    }
}

fn frame(model: &[u8], spec: &[u8], resources: &Resources) -> Result<Vec<u8>, RenderError> {
    if model.len() > MAX_MODEL || spec.len() > MAX_SPEC {
        return Err(RenderError::Unavailable);
    }
    let request = canonical(&json!({
        "protocol_version": "1.0.0",
        "chart_model_b64": STANDARD.encode(model),
        "chart_model_sha256": hash(model),
        "render_spec_b64": STANDARD.encode(spec),
        "render_spec_sha256": hash(spec),
    }));
    let size = 20 + resources.bundle.len() + request.len();
    if request.len() > 3 * 1024 * 1024 || size > 7 * 1024 * 1024 {
        return Err(RenderError::Unavailable);
    }
    let mut frame = Vec::with_capacity(size);
    frame.extend(b"PARSVG01");
    frame.extend(1_u32.to_be_bytes());
    frame.extend((resources.bundle.len() as u32).to_be_bytes());
    frame.extend((request.len() as u32).to_be_bytes());
    frame.extend(resources.bundle.as_ref());
    frame.extend(request);
    Ok(frame)
}

fn response(raw: &[u8], runtime: &Value) -> Result<Vec<u8>, RenderError> {
    let line = raw
        .strip_suffix(b"\n")
        .filter(|line| line.is_ascii() && !line.contains(&b'\n') && !line.contains(&b'\r'))
        .ok_or(RenderError::Unavailable)?;
    let parsed: Value = serde_json::from_slice(line).map_err(|_| RenderError::Unavailable)?;
    if parsed["protocol_version"] != "1.0.0" || &parsed["runtime"] != runtime {
        return Err(RenderError::Unavailable);
    }
    let ok = parsed["ok"].as_bool().ok_or(RenderError::Unavailable)?;
    let mut expected = json!({"protocol_version": "1.0.0", "ok": ok, "runtime": runtime});
    if ok {
        expected["svg_b64"] = parsed["svg_b64"].clone();
    } else {
        expected["error"] = json!({
            "code": parsed["error"]["code"],
            "message": parsed["error"]["message"],
        });
    }
    if serde_json::to_vec(&expected).map_err(|_| RenderError::Unavailable)? != line {
        return Err(RenderError::Unavailable);
    }
    if !ok {
        let code = parsed["error"]["code"].as_str();
        let message = parsed["error"]["message"].as_str();
        return Err(match (code, message) {
            (Some("schema.invalid"), Some("Renderer input was rejected")) => RenderError::Invalid,
            (Some("protocol.invalid"), Some("Renderer protocol is invalid"))
            | (Some("payload.too_large"), Some("Renderer payload is too large"))
            | (Some("digest.mismatch"), Some("Renderer payload digest does not match"))
            | (Some("runtime.mismatch"), Some("Renderer runtime does not match"))
            | (Some("render.failed"), Some("Renderer failed")) => RenderError::Unavailable,
            _ => RenderError::Unavailable,
        });
    }
    let text = parsed["svg_b64"].as_str().ok_or(RenderError::Unavailable)?;
    if text.len() > 11_184_812 {
        return Err(RenderError::Unavailable);
    }
    let svg = STANDARD
        .decode(text)
        .map_err(|_| RenderError::Unavailable)?;
    if svg.is_empty() || svg.len() > MAX_SVG_BYTES || STANDARD.encode(&svg) != text {
        return Err(RenderError::Unavailable);
    }
    Ok(svg)
}

pub(super) fn draw(
    family: Family,
    node: Option<&OsStr>,
    model: &[u8],
    spec: &[u8],
) -> Result<(Vec<u8>, String), RenderError> {
    let (path, _open) = resolve(node)?;
    let resources = resources::verified(family)?;
    let input = frame(model, spec, &resources)?;
    let output = launch(&path, resources.bootstrap, input, MAX_STDOUT)?;
    let svg = response(&output, &resources.runtime)?;
    Ok((svg, resources.build_digest))
}

fn check(component: &str, code: &'static str) -> Value {
    json!({"component": component, "ok": code == "ok", "code": code})
}

fn probe_version(output: &[u8]) -> Option<(String, String)> {
    let value: Value = serde_json::from_slice(output).ok()?;
    let version = value["version"].as_str()?;
    let arch = value["arch"].as_str()?;
    let pieces: Vec<_> = version.split('.').collect();
    if pieces.len() != 3
        || pieces.iter().any(|part| {
            !(1..=3).contains(&part.len()) || !part.bytes().all(|byte| byte.is_ascii_digit())
        })
        || !matches!(arch, "x64" | "arm64" | "ia32" | "arm" | "ppc64" | "s390x")
    {
        return None;
    }
    Some((version.to_owned(), arch.to_owned()))
}

pub fn diagnose(node: Option<&OsStr>) -> Value {
    diagnose_runtime(node, Probe::Version)
}

pub fn diagnose_for_doctor(node: Option<&OsStr>, root_valid: bool) -> Value {
    let probe = if root_valid {
        Probe::Signed
    } else {
        Probe::Skip
    };
    diagnose_runtime(node, probe)
}

#[derive(Clone, Copy)]
enum Probe {
    Skip,
    Signed,
    Version,
}

fn diagnose_runtime(node: Option<&OsStr>, probe: Probe) -> Value {
    let platform = supported();
    let mut checks = vec![check(
        "platform",
        if platform {
            "ok"
        } else {
            "platform.unsupported"
        },
    )];
    for family in Family::ALL {
        let ready = resources::verified(family).is_ok();
        checks.push(check(
            &format!("resources.{}", family.name()),
            if ready { "ok" } else { "resources.invalid" },
        ));
    }
    let mut detected = None;
    if platform && matches!(probe, Probe::Skip) {
        checks.push(check("node", "node.skipped"));
    } else if platform {
        match resolve(node) {
            Ok((path, open)) => {
                let trusted = if matches!(probe, Probe::Signed) {
                    let ok = super::signature::trusted_node(&path, &open);
                    checks.push(check(
                        "node.signature",
                        if ok { "ok" } else { "node.signature_untrusted" },
                    ));
                    ok
                } else {
                    true
                };
                let probe = trusted
                    .then(|| launch(&path, PROBE, Vec::new(), 1024))
                    .and_then(Result::ok)
                    .and_then(|bytes| probe_version(&bytes));
                if let Some((version, arch)) = probe {
                    checks.push(check(
                        "node.version",
                        if version == NODE_VERSION {
                            "ok"
                        } else {
                            "node.version_mismatch"
                        },
                    ));
                    let expected = if cfg!(target_arch = "aarch64") {
                        "arm64"
                    } else {
                        "x64"
                    };
                    checks.push(check(
                        "node.architecture",
                        if arch == expected {
                            "ok"
                        } else {
                            "node.architecture_mismatch"
                        },
                    ));
                    detected = Some(version);
                } else if trusted {
                    checks.push(check("node", "node.probe_failed"));
                }
            }
            Err(_) => checks.push(check("node", "node.unavailable")),
        }
    }
    json!({
        "runtime_diagnostics_version": "1.0.0",
        "available": detected.is_some() && checks.iter().all(|entry| entry["ok"] == true),
        "required_node_version": NODE_VERSION,
        "detected_node_version": detected,
        "checks": checks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_response_rejects_unbound_and_noncanonical_wire_objects() {
        let resources = resources::verified(Family::Ranking).unwrap();
        let mut value = json!({
            "protocol_version": "1.0.0", "ok": true, "runtime": resources.runtime,
            "svg_b64": STANDARD.encode(b"<svg></svg>"),
        });
        let wire = |value: &Value| {
            let mut wire = serde_json::to_vec(value).unwrap();
            wire.push(b'\n');
            wire
        };
        let raw = wire(&value);
        assert_eq!(response(&raw, &resources.runtime).unwrap(), b"<svg></svg>");
        assert!(response(&raw[..raw.len() - 1], &resources.runtime).is_err());
        value["extra"] = Value::Null;
        assert!(response(&wire(&value), &resources.runtime).is_err());
        let error = json!({
            "protocol_version": "1.0.0", "ok": false, "runtime": resources.runtime,
            "error": {"code": "schema.invalid", "message": "Renderer input was rejected"},
        });
        assert_eq!(
            response(&wire(&error), &resources.runtime),
            Err(RenderError::Invalid)
        );
        let mut changed = error;
        changed["error"]["message"] = json!("unexpected");
        assert_eq!(
            response(&wire(&changed), &resources.runtime),
            Err(RenderError::Unavailable)
        );
    }
}
