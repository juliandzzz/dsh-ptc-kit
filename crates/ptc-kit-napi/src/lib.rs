//! Node transport for the stateless Rust engine.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use napi::bindgen_prelude::{AsyncTask, Env, Error, Result, Status, ToNapiValue, Unknown};
use napi::ScopedTask;
use napi_derive::napi;
use ptc_kit::{
    ast_grep, cancel, diag, fs_ops, lang::Language, model::OutlineOptions, patch, search,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

#[napi]
#[derive(Default)]
pub struct Cancellation {
    flag: Arc<AtomicBool>,
}

#[napi]
impl Cancellation {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn abort(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }
}

#[napi]
pub fn execute(input: Value, cwd: String, cancellation: &Cancellation) -> AsyncTask<EngineTask> {
    AsyncTask::new(EngineTask {
        input,
        cwd: cwd.into(),
        cancelled: Arc::clone(&cancellation.flag),
    })
}

pub struct EngineTask {
    input: Value,
    cwd: PathBuf,
    cancelled: Arc<AtomicBool>,
}

impl<'task> ScopedTask<'task> for EngineTask {
    type Output = Value;
    type JsValue = Unknown<'task>;

    fn compute(&mut self) -> Result<Value> {
        self.check_cancelled()?;
        let request = decode_request(std::mem::take(&mut self.input))?;
        let response = cancel::scope(Arc::clone(&self.cancelled), || request.execute(&self.cwd));
        self.check_cancelled()?;
        response
    }

    fn resolve(&mut self, env: &'task Env, output: Value) -> Result<Self::JsValue> {
        self.check_cancelled()?;
        output.into_unknown(env)
    }
}

impl EngineTask {
    fn check_cancelled(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(Error::new(Status::Cancelled, "aborted"));
        }
        Ok(())
    }
}

fn decode_request(mut input: Value) -> Result<Request> {
    if let Some(fields) = input.get_mut("request").and_then(Value::as_object_mut) {
        for value in fields.values_mut().filter(|value| value.is_f64()) {
            // napi-rs represents JS numbers above u32::MAX as floats; usize fields accept exact JS integers.
            let n = value.as_f64().expect("float");
            if n.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&n) {
                *value = Value::from(n as u64);
            }
        }
    }
    serde_json::from_value(input).map_err(|error| Error::new(Status::InvalidArg, error.to_string()))
}

#[derive(Deserialize)]
#[serde(tag = "operation", content = "request", rename_all = "camelCase")]
enum Request {
    Read(ReadRequest),
    Glob(search::GlobRequest),
    Grep(search::GrepRequest),
    AstGrep(ast_grep::AstGrepRequest),
    Outline(OutlineRequest),
    StagePatch(patch::StageRequest),
    Diag(diag::DiagRequest),
}

impl Request {
    fn execute(self, cwd: &Path) -> Result<Value> {
        match self {
            Self::Read(req) => {
                require_absolute(&req.path)?;
                response(fs_ops::read_file_range(
                    &req.path,
                    &req.display,
                    req.start,
                    req.end,
                ))
            }
            Self::Glob(req) => {
                require_absolute(cwd)?;
                response(search::glob_files_at(&req, Some(cwd)))
            }
            Self::Grep(req) => {
                require_absolute(cwd)?;
                response(search::grep_lines_at(&req, Some(cwd)))
            }
            Self::AstGrep(req) => {
                require_absolute(cwd)?;
                response(ast_grep::ast_grep_at(&req, Some(cwd)))
            }
            Self::Outline(req) => {
                let opts = OutlineOptions {
                    max_depth: req.depth,
                    public_only: req.public,
                    include_fields: req.fields,
                };
                let file = match req.text {
                    Some(text) => match Language::from_path(&req.path) {
                        Some(lang) => {
                            ptc_kit::outline_source(&req.path.to_string_lossy(), lang, &text, &opts)
                        }
                        None => Ok(ptc_kit::model::FileOutline::unsupported(
                            req.path.to_string_lossy().into_owned(),
                        )),
                    },
                    None => {
                        require_absolute(&req.path)?;
                        ptc_kit::outline_file(&req.path, &opts)
                    }
                };
                response(file.map_err(Error::from_reason)?)
            }
            Self::StagePatch(req) => {
                if req
                    .files
                    .iter()
                    .any(|file| file.text.is_none() || file.disk_path.is_some())
                {
                    return Err(Error::new(
                        Status::InvalidArg,
                        "patch staging requires in-memory file contents",
                    ));
                }
                response(patch::stage_patch(&req))
            }
            Self::Diag(req) => response(diag::analyze(&req)),
        }
    }
}

#[derive(Deserialize)]
struct ReadRequest {
    path: PathBuf,
    display: String,
    start: Option<usize>,
    end: Option<usize>,
}

#[derive(Deserialize)]
struct OutlineRequest {
    path: PathBuf,
    text: Option<String>,
    depth: Option<usize>,
    #[serde(default)]
    public: bool,
    #[serde(default)]
    fields: bool,
}

fn require_absolute(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(Error::new(
            Status::InvalidArg,
            "native filesystem paths must be absolute",
        ));
    }
    Ok(())
}

fn response(value: impl Serialize) -> Result<Value> {
    // Keep the former IPC size ceiling without allocating or transferring a JSON string.
    let mut budget = ResponseBudget(MAX_RESPONSE_BYTES);
    serde_json::to_writer(&mut budget, &value)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    serde_json::to_value(value).map_err(|error| Error::from_reason(error.to_string()))
}

struct ResponseBudget(usize);

impl Write for ResponseBudget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or_else(|| {
            io::Error::other(format!(
                "ptc-kit output exceeded {MAX_RESPONSE_BYTES} bytes"
            ))
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
