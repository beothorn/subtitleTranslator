//! Small web server (the ZimaOS version of the app).
//! It serves one page where the user types the folder to analyse and an
//! optional OpenAI key, starts a scan+translation in a background thread and
//! shows the log and the final result. Without a key it uses the offline
//! engine. Only one job runs at a time.

use anyhow::{anyhow, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use subtra_core::scan::scan;
use subtra_core::translate::{
    local::{LocalTranslator, ENGINES},
    openai::OpenAiTranslator,
    process_file, Translator,
};
use tiny_http::{Header, Response, Server};
use tracing::{error, info, trace};

/// The single web page.
const INDEX_HTML: &str = include_str!("index.html");

/// Maximum number of log lines kept in memory.
const MAX_LOG_LINES: usize = 20_000;

/// Largest request body we accept (the page only sends a path and a key).
const MAX_BODY_BYTES: u64 = 16 * 1024;

/// Log lines kept for the page. `offset` counts lines already dropped or
/// cleared, so a browser can ask "give me everything after line N" and keep
/// working even after the buffer was cleared for a new job.
#[derive(Default)]
pub struct LogBuffer {
    lines: Vec<String>,
    offset: usize,
}

impl LogBuffer {
    /// Add one line, dropping the oldest ones when the buffer is full.
    fn push(&mut self, line: String) {
        self.lines.push(line);
        if self.lines.len() > MAX_LOG_LINES {
            let extra = self.lines.len() - MAX_LOG_LINES;
            self.lines.drain(..extra);
            self.offset += extra;
        }
    }

    /// Forget all lines (a new job starts) but keep the counter growing.
    fn clear(&mut self) {
        self.offset += self.lines.len();
        self.lines.clear();
    }

    /// Lines after absolute position `since`, and the position to ask next.
    fn since(&self, since: usize) -> (Vec<String>, usize) {
        let start = since.saturating_sub(self.offset).min(self.lines.len());
        (self.lines[start..].to_vec(), self.offset + self.lines.len())
    }
}

/// Shared handle to the log, usable as the `tracing` output.
#[derive(Clone, Default)]
pub struct SharedLog(Arc<Mutex<LogBuffer>>);

impl SharedLog {
    /// Lock the buffer, ignoring poisoning (a panicking job must not kill the UI).
    fn lock(&self) -> MutexGuard<'_, LogBuffer> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Write for SharedLog {
    /// Copies what `tracing` writes to stdout (for `docker logs`) and also
    /// stores each line for the web page.
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::stdout().write_all(buf)?;
        let text = String::from_utf8_lossy(buf);
        let mut log = self.lock();
        text.lines().for_each(|line| log.push(line.to_string()));
        Ok(buf.len())
    }

    /// Nothing is buffered here, so there is nothing to flush.
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

/// What the current (or last) job is doing.
#[derive(Default)]
struct JobState {
    running: bool,
    failed: bool,
    result: String,
}

/// Fixed settings of the server, decided at startup.
pub struct Settings {
    /// Only folders inside this one can be analysed.
    pub root: PathBuf,
    pub cache: PathBuf,
    pub batch_size: usize,
    pub jobs: usize,
    /// (user, password) for HTTP Basic authentication; `None` means no login.
    pub auth: Option<(String, String)>,
}

/// Everything the request handlers share.
pub struct AppState {
    root: PathBuf,
    cache: PathBuf,
    batch_size: usize,
    jobs: usize,
    auth: Option<(String, String)>,
    log: SharedLog,
    job: Mutex<JobState>,
}

impl AppState {
    /// Create the shared state from the startup settings.
    pub fn new(settings: Settings, log: SharedLog) -> Arc<Self> {
        Arc::new(Self {
            root: settings.root,
            cache: settings.cache,
            batch_size: settings.batch_size,
            jobs: settings.jobs,
            auth: settings.auth,
            log,
            job: Mutex::new(JobState::default()),
        })
    }

    /// Lock the job state, ignoring poisoning.
    fn job(&self) -> MutexGuard<'_, JobState> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Read the login from `SUBTRA_USER` and `SUBTRA_PASSWORD` (set in the compose
/// file). Both set: login required. Both missing: no login (with a warning).
/// Only one set is a configuration mistake, so we refuse to start.
pub fn auth_from_env() -> Result<Option<(String, String)>> {
    trace!("auth_from_env");
    let user = std::env::var("SUBTRA_USER").ok().filter(|v| !v.is_empty());
    let password = std::env::var("SUBTRA_PASSWORD")
        .ok()
        .filter(|v| !v.is_empty());
    match (user, password) {
        (Some(user), Some(password)) => {
            if password == "change-me" {
                tracing::warn!("SUBTRA_PASSWORD is still the example value 'change-me', please change it in the compose file");
            }
            Ok(Some((user, password)))
        }
        (None, None) => {
            tracing::warn!("SUBTRA_USER/SUBTRA_PASSWORD not set: the web page has NO login");
            Ok(None)
        }
        _ => Err(anyhow!(
            "set both SUBTRA_USER and SUBTRA_PASSWORD, or neither"
        )),
    }
}

/// Compare two strings without stopping at the first difference, so the time
/// taken does not reveal how much of a guess was right.
fn same_secret(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    a.len() == b.len() && diff == 0
}

/// Check an `Authorization: Basic ...` header against the configured login.
/// With no login configured every request is allowed.
fn authorized(state: &AppState, header: Option<&str>) -> bool {
    trace!("authorized: checking credentials");
    let Some((user, password)) = &state.auth else {
        return true;
    };
    let decoded = header
        .and_then(|h| h.strip_prefix("Basic "))
        .and_then(|b64| {
            base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .ok()
        })
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let Some((given_user, given_password)) = decoded.as_deref().and_then(|d| d.split_once(':'))
    else {
        return false;
    };
    // Evaluate both so a wrong user takes as long as a wrong password.
    let user_ok = same_secret(given_user, user);
    let password_ok = same_secret(given_password, password);
    user_ok && password_ok
}

/// An HTTP answer, independent of the server library so it can be tested.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

/// Build a JSON reply.
fn json_reply(status: u16, value: Value) -> Reply {
    Reply {
        status,
        content_type: "application/json",
        body: value.to_string(),
    }
}

/// Build a JSON error reply: {"error": message}.
fn error_reply(status: u16, message: &str) -> Reply {
    json_reply(status, json!({ "error": message }))
}

/// Run the web server forever on `port`.
pub fn run(state: Arc<AppState>, port: u16) -> Result<()> {
    trace!("server::run port={port}");
    let server = Server::http(("0.0.0.0", port)).map_err(|e| anyhow!("cannot listen: {e}"))?;
    info!(
        "web interface listening on port {port}, analysing only inside {}",
        state.root.display()
    );
    for mut request in server.incoming_requests() {
        let method = request.method().to_string();
        let url = request.url().to_string();
        let mut body = String::new();
        let read = request
            .as_reader()
            .take(MAX_BODY_BYTES)
            .read_to_string(&mut body);
        let authorization = request
            .headers()
            .iter()
            .find(|h| h.field.equiv("Authorization"))
            .map(|h| h.value.as_str().to_string());
        let reply = match read {
            Ok(_) => handle(&state, &method, &url, &body, authorization.as_deref()),
            Err(e) => error_reply(400, &format!("bad request body: {e}")),
        };
        let mut response = Response::from_string(reply.body).with_status_code(reply.status);
        let mut headers = vec![
            ("Content-Type", reply.content_type),
            ("Cache-Control", "no-store"),
        ];
        if reply.status == 401 {
            headers.push(("WWW-Authenticate", "Basic realm=\"Subtitle Translator\""));
        }
        for (name, value) in headers {
            response.add_header(Header::from_bytes(name, value).expect("static header"));
        }
        if let Err(e) = request.respond(response) {
            error!("could not answer {method} {url}: {e}");
        }
    }
    Ok(())
}

/// Answer one request: first the login check, then the real routing.
/// Pay attention: the check happens for EVERY path, including the page itself.
fn handle(
    state: &Arc<AppState>,
    method: &str,
    url: &str,
    body: &str,
    authorization: Option<&str>,
) -> Reply {
    trace!("handle {method} {url}");
    if !authorized(state, authorization) {
        return error_reply(401, "Login required");
    }
    route(state, method, url, body)
}

/// Decide what to answer to one request: the page, the status or "start".
fn route(state: &Arc<AppState>, method: &str, url: &str, body: &str) -> Reply {
    trace!("route {method} {url}");
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    match (method, path) {
        ("GET", "/") => Reply {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: INDEX_HTML.to_string(),
        },
        ("GET", "/status") => status_reply(state, query),
        ("POST", "/start") => start_reply(state, body),
        _ => error_reply(404, "not found"),
    }
}

/// Answer /status: job state plus the log lines after `since=N`.
fn status_reply(state: &Arc<AppState>, query: &str) -> Reply {
    let since = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("since="))
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let (lines, next) = state.log.lock().since(since);
    let job = state.job();
    json_reply(
        200,
        json!({
            "running": job.running,
            "failed": job.failed,
            "result": job.result,
            "root": state.root.display().to_string(),
            "lines": lines,
            "next": next,
        }),
    )
}

/// Answer /start: validate the request and launch the background job.
fn start_reply(state: &Arc<AppState>, body: &str) -> Reply {
    let request: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let path = request["path"].as_str().unwrap_or("");
    let key = request["api_key"].as_str().unwrap_or("").trim().to_string();
    let engine = request["engine"].as_str().unwrap_or("").to_string();
    if !engine.is_empty() && !ENGINES.contains(&engine.as_str()) {
        return error_reply(400, &format!("Unknown engine: {engine}"));
    }
    let dir = match validate_path(&state.root, path) {
        Ok(dir) => dir,
        Err((status, message)) => return error_reply(status, &message),
    };
    {
        let mut job = state.job();
        if job.running {
            return error_reply(409, "A job is already running");
        }
        *job = JobState {
            running: true,
            ..JobState::default()
        };
        state.log.lock().clear();
    }
    let mode = mode_name(&key);
    let worker_state = Arc::clone(state);
    std::thread::spawn(move || run_job(worker_state, dir, key, engine));
    json_reply(200, json!({ "started": true, "mode": mode }))
}

/// "openai" when a key was typed, otherwise "offline".
fn mode_name(key: &str) -> &'static str {
    if key.trim().is_empty() {
        "offline"
    } else {
        "openai"
    }
}

/// Check that `path` is an existing folder inside `root`.
/// Pay attention: both are canonicalized first so `..` and symlinks cannot be
/// used to escape the media folder. Errors are (HTTP status, message).
fn validate_path(root: &Path, path: &str) -> Result<PathBuf, (u16, String)> {
    trace!("validate_path path={path}");
    if path.trim().is_empty() {
        return Err((400, "Please type the folder to analyse".into()));
    }
    let root = root.canonicalize().map_err(|e| {
        (
            500,
            format!("root folder {} is not usable: {e}", root.display()),
        )
    })?;
    let dir = Path::new(path.trim())
        .canonicalize()
        .map_err(|_| (400, format!("Folder not found: {path}")))?;
    if !dir.starts_with(&root) {
        return Err((403, format!("The folder must be inside {}", root.display())));
    }
    if !dir.is_dir() {
        return Err((400, format!("Not a folder: {path}")));
    }
    Ok(dir)
}

/// Marks the job as finished even if the worker thread panics.
struct FinishGuard(Arc<AppState>);

impl Drop for FinishGuard {
    /// Clears the running flag so the page does not wait forever.
    fn drop(&mut self) {
        self.0.job().running = false;
    }
}

/// The background job: build the translator, scan the folder and store the
/// final result. The key is only used to build the translator; it is never
/// logged or stored.
fn run_job(state: Arc<AppState>, dir: PathBuf, key: String, engine: String) {
    trace!("run_job dir={}", dir.display());
    let _guard = FinishGuard(Arc::clone(&state));
    // Only the offline mode has an engine to show; the key itself is never logged.
    let engine_text = if key.is_empty() {
        format!(" ({engine})")
    } else {
        String::new()
    };
    info!(
        "starting analysis of {} using {} translation{engine_text}",
        dir.display(),
        mode_name(&key)
    );
    let outcome = translate_folder(&state, &dir, &key, &engine);
    let mut job = state.job();
    match outcome {
        Ok(text) => job.result = text,
        Err(e) => {
            error!("job failed: {e:#}");
            job.failed = true;
            job.result = format!("Failed: {e:#}");
        }
    }
}

/// Scan `dir` and translate pending videos. Returns the text of the final result.
fn translate_folder(state: &AppState, dir: &Path, key: &str, engine: &str) -> Result<String> {
    trace!("translate_folder dir={}", dir.display());
    let translator: Box<dyn Translator + Sync> = if key.is_empty() {
        Box::new(LocalTranslator::new(None, Some(engine.to_string()))?)
    } else {
        Box::new(OpenAiTranslator::new(Some(key.to_string()), None)?)
    };
    let mut translated = Vec::new();
    let summary = scan(dir, &state.cache, |video| {
        process_file(video, translator.as_ref(), state.batch_size, state.jobs)?;
        translated.push(video.display().to_string());
        Ok(())
    })?;
    let mut text = format!(
        "Finished: {} translated, {} skipped, {} failed (see the log for errors).",
        summary.translated, summary.skipped, summary.failed
    );
    translated
        .iter()
        .for_each(|v| text.push_str(&format!("\n  + {v}")));
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, Instant};
    use tempfile::tempdir;

    /// Builds a state whose root is `root`, with the cache inside `cache_dir`.
    fn state_for(root: &Path, cache_dir: &Path) -> Arc<AppState> {
        AppState::new(
            Settings {
                root: root.to_path_buf(),
                cache: cache_dir.join("cache.json"),
                batch_size: 50,
                jobs: 1,
                auth: None,
            },
            SharedLog::default(),
        )
    }

    /// Posts a start request with the given path and key.
    fn start(state: &Arc<AppState>, path: &str, key: &str) -> Reply {
        let body = json!({ "path": path, "api_key": key }).to_string();
        route(state, "POST", "/start", &body)
    }

    /// Waits (up to 10 s) for the background job to finish.
    fn wait_finished(state: &Arc<AppState>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while state.job().running && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!state.job().running, "job did not finish");
    }

    /// The log buffer returns only new lines, survives clear() and keeps counting.
    #[test]
    fn log_buffer_is_incremental() {
        let mut log = LogBuffer::default();
        log.push("a".into());
        log.push("b".into());
        assert_eq!(log.since(0), (vec!["a".to_string(), "b".to_string()], 2));
        assert_eq!(log.since(1), (vec!["b".to_string()], 2));
        log.clear();
        log.push("c".into());
        // A browser that was at position 2 still gets only the new line.
        assert_eq!(log.since(2), (vec!["c".to_string()], 3));
        // A stale position beyond the end just returns nothing.
        assert_eq!(log.since(99), (Vec::<String>::new(), 3));
    }

    /// The page is served at / and has the controls the user needs.
    #[test]
    fn serves_the_page() {
        let dir = tempdir().unwrap();
        let state = state_for(dir.path(), dir.path());
        let reply = route(&state, "GET", "/", "");
        assert_eq!(reply.status, 200);
        assert!(reply.body.contains("Start translating"));
        assert!(reply.body.contains("Will use offline translation"));
        assert!(reply.body.contains("Will use OpenAI"));
        assert_eq!(route(&state, "GET", "/nope", "").status, 404);
    }

    /// Empty, missing, outside-the-root (also through ..) and non-folder paths
    /// are rejected with a clear message and never start a job.
    #[test]
    fn rejects_bad_paths() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("media");
        fs::create_dir_all(root.join("movies")).unwrap();
        fs::write(root.join("file.txt"), "x").unwrap();
        let state = state_for(&root, dir.path());
        assert_eq!(start(&state, "  ", "").status, 400);
        assert_eq!(
            start(&state, root.join("missing").to_str().unwrap(), "").status,
            400
        );
        assert_eq!(start(&state, dir.path().to_str().unwrap(), "").status, 403);
        let escape = format!("{}/movies/../..", root.display());
        assert_eq!(start(&state, &escape, "").status, 403);
        assert_eq!(
            start(&state, root.join("file.txt").to_str().unwrap(), "").status,
            400
        );
        assert!(!state.job().running);
        assert_eq!(start(&state, "not json at all", "").status, 400);
    }

    /// Real scenario: the user starts a scan of an (empty) folder with no key;
    /// the job runs, finishes and /status shows the final result.
    #[test]
    fn runs_a_job_and_reports_the_result() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("media");
        fs::create_dir_all(&root).unwrap();
        let state = state_for(&root, dir.path());
        let reply = start(&state, root.to_str().unwrap(), "");
        assert_eq!(reply.status, 200);
        assert!(reply.body.contains("\"mode\":\"offline\""));
        wait_finished(&state);
        let status: Value =
            serde_json::from_str(&route(&state, "GET", "/status?since=0", "").body).unwrap();
        assert_eq!(status["running"], false);
        assert_eq!(status["failed"], false);
        assert!(status["result"].as_str().unwrap().contains("0 translated"));
    }

    /// A second start while a job is running is refused with 409.
    #[test]
    fn refuses_second_job_while_running() {
        let dir = tempdir().unwrap();
        let state = state_for(dir.path(), dir.path());
        state.job().running = true;
        assert_eq!(start(&state, dir.path().to_str().unwrap(), "").status, 409);
    }

    /// A video that cannot be processed (a fake file with no subtitle track) is
    /// counted as failed in the final result, and the page can start again afterwards.
    #[test]
    fn failure_is_reported_and_state_recovers() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("media");
        fs::create_dir_all(&root).unwrap();
        // A fake video: extraction fails, so the file counts as failed in the summary.
        fs::write(root.join("a.mkv"), "not a video").unwrap();
        let state = state_for(&root, dir.path());
        assert_eq!(start(&state, root.to_str().unwrap(), "").status, 200);
        wait_finished(&state);
        let result = state.job().result.clone();
        assert!(result.contains("1 failed"), "{result}");
        assert_eq!(start(&state, root.to_str().unwrap(), "").status, 200);
        wait_finished(&state);
    }

    /// The OpenAI key must never appear in the status, the result or the log.
    #[test]
    fn key_is_never_exposed() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("media");
        fs::create_dir_all(&root).unwrap();
        let state = state_for(&root, dir.path());
        let reply = start(&state, root.to_str().unwrap(), "sk-very-secret");
        assert!(reply.body.contains("\"mode\":\"openai\""));
        wait_finished(&state);
        let status = route(&state, "GET", "/status?since=0", "").body;
        assert!(!status.contains("sk-very-secret"));
    }

    /// Builds a state that requires the login admin / secret.
    fn state_with_login(dir: &Path) -> Arc<AppState> {
        AppState::new(
            Settings {
                root: dir.to_path_buf(),
                cache: dir.join("cache.json"),
                batch_size: 50,
                jobs: 1,
                auth: Some(("admin".into(), "secret".into())),
            },
            SharedLog::default(),
        )
    }

    /// Basic auth header value for the given user and password.
    fn basic(user: &str, password: &str) -> String {
        let raw = format!("{user}:{password}");
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(raw)
        )
    }

    /// With a login configured, nothing is served without correct credentials
    /// (not even the page, the status or /start), and the right ones work.
    #[test]
    fn login_is_required_everywhere() {
        let dir = tempdir().unwrap();
        let state = state_with_login(dir.path());
        let body = json!({"path": dir.path().to_str().unwrap()}).to_string();
        for (method, url) in [("GET", "/"), ("GET", "/status"), ("POST", "/start")] {
            assert_eq!(
                handle(&state, method, url, &body, None).status,
                401,
                "{url}"
            );
            let wrong = basic("admin", "nope");
            assert_eq!(handle(&state, method, url, &body, Some(&wrong)).status, 401);
            let wrong_user = basic("root", "secret");
            assert_eq!(
                handle(&state, method, url, &body, Some(&wrong_user)).status,
                401
            );
        }
        assert_eq!(
            handle(&state, "GET", "/", "", Some("Bearer abc")).status,
            401
        );
        assert_eq!(
            handle(&state, "GET", "/", "", Some("Basic !!!notbase64")).status,
            401
        );
        let good = basic("admin", "secret");
        assert_eq!(handle(&state, "GET", "/", "", Some(&good)).status, 200);
        // A password containing ':' must still work (only the first ':' splits).
        let colon = AppState::new(
            Settings {
                auth: Some(("a".into(), "b:c".into())),
                ..settings_for(dir.path())
            },
            SharedLog::default(),
        );
        assert_eq!(
            handle(&colon, "GET", "/", "", Some(&basic("a", "b:c"))).status,
            200
        );
    }

    /// Without any login configured the page is open (a warning is logged at startup).
    #[test]
    fn no_login_configured_means_open() {
        let dir = tempdir().unwrap();
        let state = state_for(dir.path(), dir.path());
        assert_eq!(handle(&state, "GET", "/", "", None).status, 200);
    }

    /// Both variables or none: only one of them is a startup error.
    #[test]
    fn auth_env_rules() {
        std::env::remove_var("SUBTRA_USER");
        std::env::remove_var("SUBTRA_PASSWORD");
        assert_eq!(auth_from_env().unwrap(), None);
        std::env::set_var("SUBTRA_USER", "u");
        assert!(auth_from_env().is_err());
        std::env::set_var("SUBTRA_PASSWORD", "p");
        assert_eq!(auth_from_env().unwrap(), Some(("u".into(), "p".into())));
        std::env::remove_var("SUBTRA_USER");
        std::env::remove_var("SUBTRA_PASSWORD");
    }

    /// An engine that does not exist is refused with 400 and no job starts.
    #[test]
    fn unknown_engine_is_rejected() {
        let dir = tempdir().unwrap();
        let state = state_for(dir.path(), dir.path());
        let body = json!({"path": dir.path().to_str().unwrap(), "engine": "magic"}).to_string();
        assert_eq!(route(&state, "POST", "/start", &body).status, 400);
        assert!(!state.job().running);
    }

    /// Settings with no login, used as a base for tests.
    fn settings_for(dir: &Path) -> Settings {
        Settings {
            root: dir.to_path_buf(),
            cache: dir.join("cache.json"),
            batch_size: 50,
            jobs: 1,
            auth: None,
        }
    }

    /// The mode label rule: any non-blank key means OpenAI.
    #[test]
    fn mode_depends_on_key() {
        assert_eq!(mode_name(""), "offline");
        assert_eq!(mode_name("   "), "offline");
        assert_eq!(mode_name("sk-1"), "openai");
    }
}
