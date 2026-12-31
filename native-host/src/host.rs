//! Message dispatch: forward to the running app's bridge; if that fails,
//! launch the Goliath app (detached), wait up to 15 s for `bridge.json` plus a
//! healthy `/v1/health`, then retry forwarding exactly once.
//!
//! Launching is abstracted behind [`Launcher`] so the whole flow is unit
//! testable without starting real processes.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::bridge::{check_health, data_dir, forward_request, read_bridge_info, APP_DIR_NAME};
use crate::frame::error_frame;
use crate::http::Timeouts;

/// Environment variable that overrides the app executable location.
pub const APP_EXE_ENV: &str = "GOLIATH_APP_EXE";
/// Base name of the desktop app binary.
pub const APP_EXE_BASE_NAME: &str = "goliath-download-manager";
/// Error code returned when the app cannot be reached even after launching.
pub const ERROR_APP_UNAVAILABLE: &str = "app_unavailable";
/// Error code returned if the app sent an unusable response (defensive).
pub const ERROR_INVALID_RESPONSE: &str = "invalid_response";

/// Default maximum time to wait for the app bridge after launching.
pub const BRIDGE_WAIT_TIMEOUT: Duration = Duration::from_secs(15);
/// Default interval between bridge/health polls while waiting.
pub const BRIDGE_POLL_INTERVAL: Duration = Duration::from_millis(150);
/// Soft cap for one whole dispatch (initial try + launch wait + retry).
pub const BRIDGE_TOTAL_BUDGET: Duration = Duration::from_secs(20);

/// Outcome of a launch attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The app process was spawned.
    Launched,
    /// No app executable was found in any candidate location.
    NotFound,
    /// An executable was found but spawning it failed.
    SpawnFailed,
}

/// Launches the desktop app. Returns whether a process was spawned.
pub type Launcher = Box<dyn FnMut() -> LaunchOutcome + Send>;

/// Tunable configuration for [`Host`].
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// Directory containing `bridge.json`.
    pub data_dir: PathBuf,
    /// Timeouts for forwarded `/v1/bridge` requests (3 s connect / 30 s I/O).
    pub timeouts: Timeouts,
    /// Timeouts for `/v1/health` probes while polling (short, so a dead port
    /// does not stall the poll loop).
    pub health_timeouts: Timeouts,
    /// Maximum time to wait for the bridge after launching.
    pub wait_timeout: Duration,
    /// Delay between bridge/health polls.
    pub poll_interval: Duration,
    /// Soft cap for one whole dispatch (initial try + launch wait + retry).
    /// The post-launch wait is shortened when the initial attempt already used
    /// part of this budget so the total stays near 20 s.
    pub total_budget: Duration,
}

impl HostConfig {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            timeouts: Timeouts::default(),
            health_timeouts: Timeouts::new(
                Duration::from_millis(500),
                Duration::from_secs(1),
                Duration::from_secs(1),
            ),
            wait_timeout: BRIDGE_WAIT_TIMEOUT,
            poll_interval: BRIDGE_POLL_INTERVAL,
            total_budget: BRIDGE_TOTAL_BUDGET,
        }
    }
}

/// Bridge dispatcher + app launcher.
pub struct Host {
    cfg: HostConfig,
    launcher: Launcher,
}

impl Host {
    pub fn new(cfg: HostConfig, launcher: Launcher) -> Self {
        Self { cfg, launcher }
    }

    /// Build a host from the process environment and the real app launcher.
    pub fn from_env() -> Self {
        let data_dir = data_dir().unwrap_or_else(|| PathBuf::from(APP_DIR_NAME));
        let env_override = std::env::var_os(APP_EXE_ENV).map(PathBuf::from);
        let current_exe = std::env::current_exe().ok();
        let candidates = app_exe_candidates(env_override.as_deref(), current_exe.as_deref());
        let launcher: Launcher = Box::new(move || launch_first_existing(&candidates));
        Self::new(HostConfig::new(data_dir), launcher)
    }

    /// Handle one decoded message object and produce the response object.
    ///
    /// Tries to forward the message as-is. On any failure (missing/invalid
    /// `bridge.json`, connection refused, non-200, malformed response) the app
    /// is launched, the bridge is polled for up to `wait_timeout`, and the
    /// forward is retried once. If that still fails the response is
    /// `{ id, ok: false, error: "app_unavailable" }`.
    ///
    /// `ping`, `download`, `suggest` and unknown types all take the same path:
    /// the app is launched whenever the bridge is unavailable.
    pub fn dispatch(&mut self, message: &Value, log: &mut dyn FnMut(&str)) -> Value {
        let started = Instant::now();
        let id = message.get("id").cloned().unwrap_or(Value::Null);

        match forward_request(&self.cfg.data_dir, message, self.cfg.timeouts) {
            Ok(response) => return finalize_response(response, id),
            Err(err) => {
                log(&format!(
                    "bridge unavailable ({}); launching Goliath app",
                    err.code()
                ));
            }
        }

        match (self.launcher)() {
            LaunchOutcome::Launched => {}
            LaunchOutcome::NotFound => {
                log("app executable not found; cannot launch Goliath");
                return error_frame(id, ERROR_APP_UNAVAILABLE);
            }
            LaunchOutcome::SpawnFailed => {
                log("failed to launch Goliath app");
                return error_frame(id, ERROR_APP_UNAVAILABLE);
            }
        }

        // Wait up to `wait_timeout` for the bridge, but never let the wait eat
        // into the reserve kept for one final health probe overshoot and the
        // retry attempt, so a dispatch stays near `total_budget` overall.
        let launch_deadline = Instant::now() + self.cfg.wait_timeout;
        let overall_deadline = started + self.cfg.total_budget;
        let deadline = match overall_deadline.checked_sub(self.retry_reserve()) {
            Some(budget_deadline) => launch_deadline.min(budget_deadline),
            None => launch_deadline,
        };
        if !self.wait_for_bridge(deadline) {
            log("timed out waiting for Goliath bridge after launch");
            return error_frame(id, ERROR_APP_UNAVAILABLE);
        }

        match forward_request(&self.cfg.data_dir, message, self.cfg.timeouts) {
            Ok(response) => {
                log("connected to Goliath bridge after launch");
                finalize_response(response, id)
            }
            Err(err) => {
                log(&format!(
                    "bridge still unavailable after launch ({})",
                    err.code()
                ));
                error_frame(id, ERROR_APP_UNAVAILABLE)
            }
        }
    }

    /// Time held back from the post-launch wait for a health probe that may be
    /// in flight at the deadline plus the single retry's connect attempt.
    fn retry_reserve(&self) -> Duration {
        self.cfg.timeouts.connect
            + self.cfg.health_timeouts.connect
            + self.cfg.health_timeouts.read
            + Duration::from_millis(250)
    }

    /// Poll `bridge.json` + `/v1/health` until healthy or `deadline` passes.
    fn wait_for_bridge(&self, deadline: Instant) -> bool {
        loop {
            if Instant::now() >= deadline {
                return false;
            }
            if let Ok(info) = read_bridge_info(&self.cfg.data_dir) {
                if check_health(&info, self.cfg.health_timeouts) {
                    return true;
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            thread::sleep(self.cfg.poll_interval.min(deadline - now));
        }
    }
}

/// Keep the app's JSON response but guarantee the `id` matches the request.
/// (The bridge already echoes `id`; overwriting makes that a hard guarantee
/// even if the app omitted it or replied with `null`.)
fn finalize_response(mut response: Value, id: Value) -> Value {
    match response.as_object_mut() {
        Some(map) if map.get("ok").is_some_and(Value::is_boolean) => {
            map.insert("id".to_string(), id);
            response
        }
        _ => error_frame(id, ERROR_INVALID_RESPONSE),
    }
}

/// Names the app executable may have on this platform.
pub fn app_exe_names() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["goliath-download-manager.exe"]
    }
    #[cfg(not(windows))]
    {
        // Unix installs use the extension-less binary; portable unix builds or
        // wine-style layouts may still carry an `.exe`.
        &["goliath-download-manager", "goliath-download-manager.exe"]
    }
}

/// Candidate app executable paths in launch-priority order:
/// 1. `GOLIATH_APP_EXE` environment override (when non-empty),
/// 2. `goliath-download-manager[.exe]` next to the native host executable,
/// 3. `goliath-download-manager[.exe]` in the parent directory.
///
/// Candidates are returned even if they do not exist; callers filter with
/// `is_file()`.
pub fn app_exe_candidates(env_override: Option<&Path>, current_exe: Option<&Path>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = env_override {
        if !path.as_os_str().is_empty() {
            candidates.push(path.to_path_buf());
        }
    }
    if let Some(exe) = current_exe {
        if let Some(dir) = exe.parent() {
            for name in app_exe_names() {
                candidates.push(dir.join(name));
            }
            if let Some(parent) = dir.parent() {
                for name in app_exe_names() {
                    candidates.push(parent.join(name));
                }
            }
        }
    }
    let mut unique = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    unique
}

/// First existing candidate file, in launch-priority order.
pub fn find_app_exe(env_override: Option<&Path>, current_exe: Option<&Path>) -> Option<PathBuf> {
    app_exe_candidates(env_override, current_exe)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

/// Try each candidate in order; launch the first that exists as a file.
pub fn launch_first_existing(candidates: &[PathBuf]) -> LaunchOutcome {
    match candidates.iter().find(|candidate| candidate.is_file()) {
        Some(path) => match spawn_detached(path) {
            Ok(()) => LaunchOutcome::Launched,
            Err(_) => LaunchOutcome::SpawnFailed,
        },
        None => LaunchOutcome::NotFound,
    }
}

/// Spawn the app fully detached and without a console window.
///
/// stdin/stdout/stderr are all null so the app never touches the native
/// messaging pipes, and the app starts in its own directory rather than
/// whatever working directory the browser handed us.
///
/// On Windows the child is created with `CREATE_NO_WINDOW |
/// CREATE_NEW_PROCESS_GROUP` (the Tauri app is a GUI binary, so this only
/// matters for wrappers/launchers) and, when the surrounding job object allows
/// it, `CREATE_BREAKAWAY_FROM_JOB` so a browser job that kills child processes
/// on close cannot take the app down with it. If breakaway is denied the spawn
/// is retried inside the job.
pub fn spawn_detached(path: &Path) -> std::io::Result<()> {
    let make_command = || {
        let mut command = Command::new(path);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                command.current_dir(dir);
            }
        }
        command
    };

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const ERROR_ACCESS_DENIED: i32 = 5;
        let base_flags = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;

        let mut breakaway = make_command();
        breakaway.creation_flags(base_flags | CREATE_BREAKAWAY_FROM_JOB);
        match breakaway.spawn() {
            // Dropping the Child handle leaves the app running independently.
            Ok(_child) => return Ok(()),
            Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
                // Surrounding job does not permit breakaway; fall through and
                // launch inside it instead.
            }
            Err(err) => return Err(err),
        }

        let mut command = make_command();
        command.creation_flags(base_flags);
        let _child = command.spawn()?;
        Ok(())
    }

    #[cfg(not(windows))]
    {
        // Dropping the Child handle leaves the app running independently
        // (reparented to init once the short-lived host exits).
        let _child = make_command().spawn()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        echo_bridge_responder, http_json, temp_dir, write_bridge_file, MockServer,
    };
    use serde_json::json;
    use std::fs;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn fast_config(data_dir: PathBuf) -> HostConfig {
        let mut cfg = HostConfig::new(data_dir);
        cfg.timeouts = Timeouts::new(
            Duration::from_millis(500),
            Duration::from_secs(2),
            Duration::from_secs(2),
        );
        cfg.health_timeouts = Timeouts::new(
            Duration::from_millis(200),
            Duration::from_millis(500),
            Duration::from_millis(500),
        );
        cfg.wait_timeout = Duration::from_millis(300);
        cfg.poll_interval = Duration::from_millis(10);
        cfg
    }

    fn counting_launcher(outcome: LaunchOutcome) -> (Arc<AtomicUsize>, Launcher) {
        let count = Arc::new(AtomicUsize::new(0));
        let count_clone = Arc::clone(&count);
        let launcher: Launcher = Box::new(move || {
            count_clone.fetch_add(1, Ordering::SeqCst);
            outcome
        });
        (count, launcher)
    }

    fn dead_port() -> u16 {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        port
    }

    #[test]
    fn dispatch_forwards_ping_and_preserves_request_id_and_body() {
        let server = MockServer::start(echo_bridge_responder());
        let dir = temp_dir("dispatch-ping");
        write_bridge_file(&dir, server.port, "ping-token");

        let (launches, launcher) = counting_launcher(LaunchOutcome::NotFound);
        let mut host = Host::new(fast_config(dir.clone()), launcher);
        let mut logs = Vec::new();
        let message = json!({"id": "abc-123", "type": "ping", "payload": {}});
        let response = host.dispatch(&message, &mut |line| logs.push(line.to_string()));

        assert_eq!(
            response,
            json!({"id": "abc-123", "ok": true, "data": {"echoType": "ping", "app": "goliath"}})
        );
        assert_eq!(launches.load(Ordering::SeqCst), 0, "no launch when bridge works");
        assert!(logs.is_empty());

        let posts = server.requests_to("/v1/bridge");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].method, "POST");
        assert_eq!(posts[0].header("authorization"), Some("Bearer ping-token"));
        assert_eq!(posts[0].json(), message);
        assert_eq!(server.requests_to("/v1/health").len(), 0);

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dispatch_forwards_download_suggest_and_unknown_types_verbatim() {
        let server = MockServer::start(echo_bridge_responder());
        let dir = temp_dir("dispatch-types");
        write_bridge_file(&dir, server.port, "tok");
        let (launches, launcher) = counting_launcher(LaunchOutcome::NotFound);
        let mut host = Host::new(fast_config(dir.clone()), launcher);

        let messages = [
            json!({"id": "d1", "type": "download", "payload": {"url": "https://example.com/a.zip", "cookies": "sid=1", "filename": "a.zip"}}),
            json!({"id": "s1", "type": "suggest", "payload": {"url": "https://example.com/b.pdf", "mimeType": "application/pdf", "size": 10}}),
            json!({"id": "u1", "type": "mystery", "payload": {"anything": [1, 2, 3]}}),
            json!({"id": 42, "type": "ping"}),
        ];
        for message in &messages {
            let response = host.dispatch(message, &mut |_| {});
            assert_eq!(response["ok"], true);
            assert_eq!(response["id"], message["id"]);
            assert_eq!(response["data"]["echoType"], message["type"]);
        }
        assert_eq!(launches.load(Ordering::SeqCst), 0);
        let posts = server.requests_to("/v1/bridge");
        assert_eq!(posts.len(), messages.len());
        for (post, message) in posts.iter().zip(messages.iter()) {
            assert_eq!(&post.json(), message, "message must be forwarded verbatim");
        }

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dispatch_overwrites_backend_id_with_request_id() {
        let server = MockServer::start(|_, _| {
            Some(http_json(200, &json!({"ok": true, "data": {"x": 1}})))
        });
        let dir = temp_dir("dispatch-id");
        write_bridge_file(&dir, server.port, "tok");
        let (_, launcher) = counting_launcher(LaunchOutcome::NotFound);
        let mut host = Host::new(fast_config(dir.clone()), launcher);

        let response = host.dispatch(&json!({"id": "req-9", "type": "ping"}), &mut |_| {});
        assert_eq!(response, json!({"id": "req-9", "ok": true, "data": {"x": 1}}));

        // ok:false responses pass through with error code intact.
        let server2 = MockServer::start(|_, _| {
            Some(http_json(
                200,
                &json!({"id": "wrong", "ok": false, "error": "capture_disabled"}),
            ))
        });
        write_bridge_file(&dir, server2.port, "tok");
        let response = host.dispatch(&json!({"id": "req-10", "type": "download"}), &mut |_| {});
        assert_eq!(
            response,
            json!({"id": "req-10", "ok": false, "error": "capture_disabled"})
        );

        drop(server);
        drop(server2);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_bridge_with_no_app_returns_app_unavailable_quickly() {
        let dir = temp_dir("dispatch-missing");
        let (launches, launcher) = counting_launcher(LaunchOutcome::NotFound);
        let mut host = Host::new(fast_config(dir.clone()), launcher);
        let mut logs = Vec::new();

        let started = Instant::now();
        let response = host.dispatch(
            &json!({"id": "x1", "type": "ping", "payload": {}}),
            &mut |line| logs.push(line.to_string()),
        );
        assert_eq!(response, json!({"id": "x1", "ok": false, "error": "app_unavailable"}));
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < Duration::from_secs(1), "must not wait when nothing was launched");
        assert_eq!(logs.len(), 2);
        assert!(logs[0].contains("bridge_file_missing"));
        assert!(logs[1].contains("not found"));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn launch_outcomes_not_found_and_spawn_failed_return_app_unavailable() {
        for outcome in [LaunchOutcome::NotFound, LaunchOutcome::SpawnFailed] {
            let dir = temp_dir("dispatch-launch-fail");
            let (_, launcher) = counting_launcher(outcome);
            let mut host = Host::new(fast_config(dir.clone()), launcher);
            let response = host.dispatch(&json!({"id": 7, "type": "download", "payload": {}}), &mut |_| {});
            assert_eq!(response, json!({"id": 7, "ok": false, "error": "app_unavailable"}));
            fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn dispatch_launches_app_and_forwards_after_bridge_becomes_healthy() {
        let dir = temp_dir("dispatch-launch-ok");
        let slot: Arc<Mutex<Option<MockServer>>> = Arc::new(Mutex::new(None));
        let slot_for_launcher = Arc::clone(&slot);
        let dir_for_launcher = dir.clone();
        let launches = Arc::new(AtomicUsize::new(0));
        let launches_for_launcher = Arc::clone(&launches);
        let launcher: Launcher = Box::new(move || {
            launches_for_launcher.fetch_add(1, Ordering::SeqCst);
            let server = MockServer::start(echo_bridge_responder());
            write_bridge_file(&dir_for_launcher, server.port, "fresh-token");
            *slot_for_launcher.lock().unwrap() = Some(server);
            LaunchOutcome::Launched
        });

        let mut cfg = fast_config(dir.clone());
        cfg.wait_timeout = Duration::from_secs(5);
        let mut host = Host::new(cfg, launcher);
        let mut logs = Vec::new();
        let message = json!({"id": "p1", "type": "ping", "payload": {}});
        let response = host.dispatch(&message, &mut |line| logs.push(line.to_string()));

        assert_eq!(
            response,
            json!({"id": "p1", "ok": true, "data": {"echoType": "ping", "app": "goliath"}})
        );
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(logs.iter().any(|line| line.contains("connected")));

        let guard = slot.lock().unwrap();
        let server = guard.as_ref().unwrap();
        assert!(!server.requests_to("/v1/health").is_empty(), "health polled before retry");
        let posts = server.requests_to("/v1/bridge");
        assert_eq!(posts.len(), 1, "forward retried exactly once");
        assert_eq!(posts[0].header("authorization"), Some("Bearer fresh-token"));
        assert_eq!(posts[0].json(), message);
        drop(guard);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dispatch_polls_while_launched_app_is_still_starting() {
        let dir = temp_dir("dispatch-slow-launch");
        let slot: Arc<Mutex<Option<MockServer>>> = Arc::new(Mutex::new(None));
        let slot_for_launcher = Arc::clone(&slot);
        let dir_for_launcher = dir.clone();
        let launcher: Launcher = Box::new(move || {
            // Simulate an app that needs ~150 ms before its bridge is up.
            let slot = Arc::clone(&slot_for_launcher);
            let dir = dir_for_launcher.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(150));
                let server = MockServer::start(echo_bridge_responder());
                write_bridge_file(&dir, server.port, "slow-token");
                *slot.lock().unwrap() = Some(server);
            });
            LaunchOutcome::Launched
        });

        let mut cfg = fast_config(dir.clone());
        cfg.wait_timeout = Duration::from_secs(5);
        cfg.poll_interval = Duration::from_millis(15);
        let mut host = Host::new(cfg, launcher);
        let started = Instant::now();
        let response = host.dispatch(&json!({"id": "slow", "type": "download", "payload": {}}), &mut |_| {});
        let elapsed = started.elapsed();

        assert_eq!(response["ok"], true);
        assert_eq!(response["id"], "slow");
        assert!(elapsed >= Duration::from_millis(140), "should have waited for the bridge: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(4), "should not wait for the full timeout: {elapsed:?}");

        let guard = slot.lock().unwrap();
        let server = guard.as_ref().unwrap();
        assert!(!server.requests_to("/v1/health").is_empty());
        assert_eq!(server.requests_to("/v1/bridge").len(), 1);
        drop(guard);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn dispatch_times_out_when_app_never_opens_bridge() {
        let dir = temp_dir("dispatch-timeout");
        let (launches, launcher) = counting_launcher(LaunchOutcome::Launched);
        let mut cfg = fast_config(dir.clone());
        cfg.wait_timeout = Duration::from_millis(150);
        cfg.poll_interval = Duration::from_millis(10);
        let mut host = Host::new(cfg, launcher);
        let mut logs = Vec::new();

        let started = Instant::now();
        let response = host.dispatch(
            &json!({"id": "t1", "type": "ping", "payload": {}}),
            &mut |line| logs.push(line.to_string()),
        );
        let elapsed = started.elapsed();

        assert_eq!(response, json!({"id": "t1", "ok": false, "error": "app_unavailable"}));
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(elapsed >= Duration::from_millis(140), "waited less than timeout: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "waited far too long: {elapsed:?}");
        assert!(logs.iter().any(|line| line.contains("timed out")));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn total_budget_clamps_bridge_wait_and_keeps_dispatch_bounded() {
        let dir = temp_dir("dispatch-budget");
        let (launches, launcher) = counting_launcher(LaunchOutcome::Launched);
        let mut cfg = fast_config(dir.clone());
        // Without clamping this would wait 5 s. The budget leaves
        // 1800 ms - reserve(500+200+500+250 = 1450 ms) = 350 ms of waiting.
        cfg.wait_timeout = Duration::from_secs(5);
        cfg.total_budget = Duration::from_millis(1800);
        cfg.poll_interval = Duration::from_millis(10);
        let mut host = Host::new(cfg, launcher);

        let started = Instant::now();
        let response = host.dispatch(&json!({"id": "b1", "type": "ping", "payload": {}}), &mut |_| {});
        let elapsed = started.elapsed();

        assert_eq!(response, json!({"id": "b1", "ok": false, "error": "app_unavailable"}));
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(elapsed >= Duration::from_millis(280), "returned before the clamped deadline: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(1500), "budget clamp was not applied: {elapsed:?}");

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stale_bridge_file_is_replaced_by_launched_app() {
        let dir = temp_dir("dispatch-stale");
        // Stale bridge.json points at a port nobody is listening on.
        write_bridge_file(&dir, dead_port(), "old-token");

        let slot: Arc<Mutex<Option<MockServer>>> = Arc::new(Mutex::new(None));
        let slot_for_launcher = Arc::clone(&slot);
        let dir_for_launcher = dir.clone();
        let launcher: Launcher = Box::new(move || {
            let server = MockServer::start(echo_bridge_responder());
            // App overwrites the stale file with its new port + token.
            write_bridge_file(&dir_for_launcher, server.port, "new-token");
            *slot_for_launcher.lock().unwrap() = Some(server);
            LaunchOutcome::Launched
        });

        let mut cfg = fast_config(dir.clone());
        cfg.wait_timeout = Duration::from_secs(5);
        let mut host = Host::new(cfg, launcher);
        let response = host.dispatch(&json!({"id": "stale", "type": "suggest", "payload": {"url": "https://example.com/x"}}), &mut |_| {});
        assert_eq!(response["ok"], true);
        assert_eq!(response["id"], "stale");

        let guard = slot.lock().unwrap();
        let server = guard.as_ref().unwrap();
        let posts = server.requests_to("/v1/bridge");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].header("authorization"), Some("Bearer new-token"));
        assert!(!server.requests_to("/v1/health").is_empty());
        drop(guard);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unauthorized_response_triggers_launch_and_single_retry_then_succeeds() {
        let posts = Arc::new(AtomicUsize::new(0));
        let posts_for_server = Arc::clone(&posts);
        let server = MockServer::start(move |request, _idx| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/v1/health") => Some(http_json(
                200,
                &json!({"ok": true, "app": "goliath", "version": "1.0.0"}),
            )),
            ("POST", "/v1/bridge") => {
                let call = posts_for_server.fetch_add(1, Ordering::SeqCst);
                if call == 0 {
                    Some(http_json(401, &json!({"ok": false, "error": "unauthorized"})))
                } else {
                    let body = request.json();
                    Some(http_json(200, &json!({"id": body["id"], "ok": true, "data": {"retried": true}})))
                }
            }
            _ => Some(http_json(404, &json!({"ok": false}))),
        });
        let dir = temp_dir("dispatch-401");
        write_bridge_file(&dir, server.port, "token");
        let (launches, launcher) = counting_launcher(LaunchOutcome::Launched);
        let mut host = Host::new(fast_config(dir.clone()), launcher);
        let mut logs = Vec::new();

        let response = host.dispatch(&json!({"id": "auth", "type": "ping", "payload": {}}), &mut |line| logs.push(line.to_string()));
        assert_eq!(response, json!({"id": "auth", "ok": true, "data": {"retried": true}}));
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert_eq!(posts.load(Ordering::SeqCst), 2, "one initial try + one retry");
        assert!(logs[0].contains("unauthorized"), "logs: {logs:?}");

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn persistent_unauthorized_retries_exactly_once_then_returns_app_unavailable() {
        let posts = Arc::new(AtomicUsize::new(0));
        let posts_for_server = Arc::clone(&posts);
        let server = MockServer::start(move |request, _idx| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/v1/health") => Some(http_json(200, &json!({"ok": true}))),
            ("POST", "/v1/bridge") => {
                posts_for_server.fetch_add(1, Ordering::SeqCst);
                Some(http_json(401, &json!({"ok": false, "error": "unauthorized"})))
            }
            _ => Some(http_json(404, &json!({"ok": false}))),
        });
        let dir = temp_dir("dispatch-401-persistent");
        write_bridge_file(&dir, server.port, "stale-token");
        let (launches, launcher) = counting_launcher(LaunchOutcome::Launched);
        let mut host = Host::new(fast_config(dir.clone()), launcher);

        let response = host.dispatch(&json!({"id": "auth2", "type": "ping"}), &mut |_| {});
        assert_eq!(response, json!({"id": "auth2", "ok": false, "error": "app_unavailable"}));
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert_eq!(posts.load(Ordering::SeqCst), 2, "must retry only once");

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn malformed_bridge_responses_are_treated_as_unavailable() {
        let server = MockServer::start(|request, _idx| {
            if request.path == "/v1/health" {
                Some(http_json(200, &json!({"ok": true})))
            } else {
                Some(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec())
            }
        });
        let dir = temp_dir("dispatch-malformed");
        write_bridge_file(&dir, server.port, "tok");
        let (launches, launcher) = counting_launcher(LaunchOutcome::NotFound);
        let mut host = Host::new(fast_config(dir.clone()), launcher);

        let response = host.dispatch(&json!({"id": "m1", "type": "ping"}), &mut |_| {});
        assert_eq!(response, json!({"id": "m1", "ok": false, "error": "app_unavailable"}));
        assert_eq!(launches.load(Ordering::SeqCst), 1);

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn logs_never_contain_tokens_or_message_payloads() {
        let server = MockServer::start(|_, _| Some(http_json(500, &json!({"ok": false}))));
        let dir = temp_dir("dispatch-secrets");
        write_bridge_file(&dir, server.port, "SUPER_SECRET_TOKEN_123");
        let (_, launcher) = counting_launcher(LaunchOutcome::NotFound);
        let mut host = Host::new(fast_config(dir.clone()), launcher);
        let mut logs = Vec::new();
        let message = json!({
            "id": "sec",
            "type": "download",
            "payload": {"url": "https://example.com/private", "cookies": "session=COOKIE_SECRET_456"}
        });
        let response = host.dispatch(&message, &mut |line| logs.push(line.to_string()));
        assert_eq!(response["error"], "app_unavailable");
        assert!(!logs.is_empty());
        for line in &logs {
            assert!(!line.contains("SUPER_SECRET_TOKEN_123"), "token leaked: {line}");
            assert!(!line.contains("COOKIE_SECRET_456"), "cookie leaked: {line}");
            assert!(!line.contains("example.com/private"), "payload leaked: {line}");
        }

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn app_exe_candidates_follow_override_sibling_parent_order() {
        let base = temp_dir("exe-order");
        let install_dir = base.join("install");
        fs::create_dir_all(&install_dir).unwrap();
        let current_exe = install_dir.join("goliath-native-host.exe");
        let env_exe = base.join("custom").join("goliath-download-manager.exe");
        let exe_name = app_exe_names()[0];

        let candidates = app_exe_candidates(Some(&env_exe), Some(&current_exe));
        assert_eq!(candidates[0], env_exe);
        assert_eq!(candidates[1], install_dir.join(exe_name));
        assert_eq!(
            candidates.iter().filter(|c| **c == install_dir.parent().unwrap().join(exe_name)).count(),
            1
        );

        // Without env override and without current exe, nothing to try.
        assert!(app_exe_candidates(None, None).is_empty());
        assert!(app_exe_candidates(Some(Path::new("")), None).is_empty());

        // find_app_exe returns None when no candidate exists.
        assert_eq!(find_app_exe(Some(&env_exe), Some(&current_exe)), None);

        // Parent directory match is found when sibling is missing.
        let parent_exe = install_dir.parent().unwrap().join(exe_name);
        fs::write(&parent_exe, b"dummy").unwrap();
        assert_eq!(
            find_app_exe(Some(&env_exe), Some(&current_exe)),
            Some(parent_exe.clone())
        );

        // Sibling match (next to native host) wins over the parent match.
        let sibling_exe = install_dir.join(exe_name);
        fs::write(&sibling_exe, b"dummy").unwrap();
        assert_eq!(
            find_app_exe(Some(&env_exe), Some(&current_exe)),
            Some(sibling_exe.clone())
        );

        // Env override wins over both when it exists as a file.
        fs::create_dir_all(env_exe.parent().unwrap()).unwrap();
        fs::write(&env_exe, b"dummy").unwrap();
        assert_eq!(
            find_app_exe(Some(&env_exe), Some(&current_exe)),
            Some(env_exe.clone())
        );

        // A directory at the env override location is ignored (must be a file).
        fs::remove_file(&env_exe).unwrap();
        fs::create_dir_all(&env_exe).unwrap();
        assert_eq!(
            find_app_exe(Some(&env_exe), Some(&current_exe)),
            Some(sibling_exe)
        );

        fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn spawn_detached_reports_missing_binary_without_panicking() {
        let dir = temp_dir("spawn-missing");
        let missing = dir.join("does-not-exist.exe");
        assert!(spawn_detached(&missing).is_err());
        // Missing files are skipped by the candidate scan.
        assert_eq!(launch_first_existing(std::slice::from_ref(&missing)), LaunchOutcome::NotFound);

        // An existing file that is not a runnable executable fails to spawn.
        let dummy = dir.join("dummy.exe");
        fs::write(&dummy, b"not a real executable").unwrap();
        assert_eq!(launch_first_existing(std::slice::from_ref(&dummy)), LaunchOutcome::SpawnFailed);

        // First existing candidate wins: the missing path is skipped, the
        // dummy is attempted and fails.
        let candidates = vec![missing, dummy];
        assert_eq!(launch_first_existing(&candidates), LaunchOutcome::SpawnFailed);
        assert_eq!(launch_first_existing(&[]), LaunchOutcome::NotFound);
        fs::remove_dir_all(&dir).ok();
    }
}
