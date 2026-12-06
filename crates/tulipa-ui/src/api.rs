//! Request routing for the `tulipa://` protocol.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::state::AppState;
use crate::util::{ApiError, ApiResult};
use crate::{assets, datasets, input_review, jobs, results, scenario, solvers};

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn new(method: &str, path_and_query: &str, body: Vec<u8>) -> Self {
        let (path, query) = path_and_query
            .split_once('?')
            .unwrap_or((path_and_query, ""));
        Self {
            method: method.to_ascii_uppercase(),
            path: percent_decode(path),
            query: parse_query(query),
            body,
        }
    }

    /// A non-empty query parameter.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    pub fn required(&self, name: &str) -> ApiResult<&str> {
        self.param(name)
            .ok_or_else(|| ApiError::bad_request(format!("missing parameter: {name}")))
    }

    pub fn int(&self, name: &str) -> ApiResult<Option<i64>> {
        self.param(name)
            .map(|value| {
                value
                    .parse::<i64>()
                    .map_err(|_| ApiError::bad_request(format!("{name} must be an integer")))
            })
            .transpose()
    }

    pub fn flag(&self, name: &str) -> bool {
        matches!(self.param(name), Some("true" | "1" | "yes"))
    }

    pub fn json(&self) -> ApiResult<Value> {
        if self.body.is_empty() {
            return Ok(json!({}));
        }
        Ok(serde_json::from_slice(&self.body)?)
    }
}

pub enum Reply {
    Json(u16, Value),
    Bytes {
        status: u16,
        mime: &'static str,
        body: Vec<u8>,
    },
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|digit| digit as u8)
}

pub fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => output.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                match (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        output.push(high * 16 + low);
                        index += 2;
                    }
                    _ => output.push(b'%'),
                }
            }
            byte => output.push(byte),
        }
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn ok(value: ApiResult) -> Reply {
    match value {
        Ok(value) => Reply::Json(200, value),
        Err(error) => Reply::Json(error.status, json!({ "error": error.message })),
    }
}

pub fn handle(state: &Arc<AppState>, request: &Request) -> Reply {
    let path = request.path.as_str();
    if !path.starts_with("/api/") {
        return assets::serve(path);
    }
    let method = request.method.as_str();
    let reply = match (method, path) {
        ("GET", "/api/status") => ok(Ok(state.status())),
        ("GET", "/api/health") => ok(Ok(json!({
            "status": "ok",
            "build": env!("CARGO_PKG_VERSION"),
            "version": env!("CARGO_PKG_VERSION"),
            "pid": std::process::id(),
        }))),
        ("GET", "/api/options") => ok(options(state)),
        ("GET", "/api/settings") => ok(Ok(state.settings_json())),
        ("POST", "/api/settings/runs-dir") => ok(datasets::choose_runs_dir(state)),
        ("POST", "/api/datasets/add") => ok(datasets::add_folder(state, request)),
        ("POST", "/api/datasets/remove") => ok(datasets::remove_folder(state, request)),
        ("POST", "/api/open-folder") => ok(datasets::open_in_explorer(state, request)),
        ("POST", "/api/run") => match jobs::start(state, request.json().and_then(|config| {
            jobs::RunConfig::from_json(state, &config)
        })) {
            Ok(job) => Reply::Json(202, json!({ "job": job })),
            Err(error) => Reply::Json(error.status, json!({ "error": error.message })),
        },
        ("GET", "/api/runs") => ok(jobs::runs_index(state)),
        ("DELETE", "/api/runs") => ok(jobs::delete_run(state, request)),
        _ => route_prefixed(state, request),
    };
    reply
}

fn route_prefixed(state: &Arc<AppState>, request: &Request) -> Reply {
    let method = request.method.as_str();
    let path = request.path.as_str();
    if let Some(rest) = path.strip_prefix("/api/jobs/") {
        return match (method, rest.split_once('/')) {
            ("GET", None) => ok(jobs::snapshot(state, rest)),
            ("POST", Some((id, "cancel"))) => ok(jobs::cancel(state, id)),
            _ => not_found(path),
        };
    }
    if let Some(reply) = scenario::handle(state, request) {
        return ok(reply);
    }
    if let Some(reply) = input_review::handle(state, request) {
        return ok(reply);
    }
    if let Some(reply) = results::handle(state, request) {
        return ok(reply);
    }
    not_found(path)
}

fn not_found(path: &str) -> Reply {
    Reply::Json(404, json!({ "error": format!("unknown endpoint: {path}") }))
}

fn options(state: &Arc<AppState>) -> ApiResult {
    Ok(json!({
        "datasets": datasets::options(state),
        "cpuThreads": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "solvers": solvers::options(),
        "samplingMethods": ["lhs", "morris", "sobol", "factorial"],
        "runsDir": state.runs_dir().display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_paths_and_queries() {
        let request = Request::new("get", "/api/dispatch?run=a%20b&hub=x+y&year=", Vec::new());
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/api/dispatch");
        assert_eq!(request.param("run"), Some("a b"));
        assert_eq!(request.param("hub"), Some("x y"));
        assert_eq!(request.param("year"), None);
    }
}
