//! Safe game process spawning, lifecycle state machine, crash detection, and
//! stale-PID recovery (Stage A.5.4).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::PersistentLauncherConfig;
use crate::diagnostics::{CrashReport, DiagnosticsManager};
use crate::discovery::DiscoveredInstallation;
use crate::ipc::{IpcMessage, LauncherIpcServer, ReadinessStage, IPC_ENV_ADDR, IPC_ENV_TOKEN};
use crate::launch_cmd::BuiltLaunchCommand;

const MAX_STDERR_TAIL_LINES: usize = 40;
pub const DEFAULT_READINESS_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameProcessState {
    NotInstalled,
    Ready,
    Starting,
    Running,
    Stopping,
    Exited,
    Crashed,
    Error,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProcessError {
    #[error("game is not installed")]
    NotInstalled,
    #[error("a game process is already active")]
    AlreadyRunning,
    #[error("no active game process")]
    NotRunning,
    #[error("failed to spawn game process: {0}")]
    SpawnFailed(String),
    #[error("invalid launch configuration: {0}")]
    InvalidConfig(String),
}

/// Persisted metadata so a restarted launcher can identify an already-running
/// game process without risking killing an unrelated PID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveProcessRecord {
    pub pid: u32,
    pub exe_path: PathBuf,
    pub started_unix_ms: u128,
}

impl ActiveProcessRecord {
    pub fn load(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)
    }

    pub fn clear(path: &Path) {
        let _ = std::fs::remove_file(path);
    }
}

pub struct GameProcessManager {
    state: GameProcessState,
    launch_generation: u64,
    readiness: Option<ReadinessStage>,
    readiness_timeout: Duration,
    launch_started_at: Option<Instant>,
    stopping_deadline: Option<Instant>,
    readiness_timed_out: bool,
    client_version: Option<String>,
    child: Option<Child>,
    ipc: Option<LauncherIpcServer>,
    last_exit_code: Option<i32>,
    last_crash: Option<CrashReport>,
    last_error: Option<String>,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    active_record_path: Option<PathBuf>,
    stale_recovered_pid: Option<u32>,
}

impl GameProcessManager {
    pub fn new(installed: bool, config_dir: Option<&Path>) -> Self {
        let active_record_path = config_dir.map(|d| d.join("active_game.json"));
        let stale_recovered_pid = active_record_path.as_ref().and_then(|p| {
            let rec = ActiveProcessRecord::load(p)?;
            ActiveProcessRecord::clear(p);
            Some(rec.pid)
        });
        Self {
            state: if installed {
                GameProcessState::Ready
            } else {
                GameProcessState::NotInstalled
            },
            launch_generation: 0,
            readiness: None,
            readiness_timeout: DEFAULT_READINESS_TIMEOUT,
            launch_started_at: None,
            stopping_deadline: None,
            readiness_timed_out: false,
            client_version: None,
            child: None,
            ipc: None,
            last_exit_code: None,
            last_crash: None,
            last_error: None,
            stderr_tail: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_STDERR_TAIL_LINES))),
            active_record_path,
            stale_recovered_pid,
        }
    }

    pub fn launch_generation(&self) -> u64 {
        self.launch_generation
    }

    pub fn set_readiness_timeout(&mut self, timeout: Duration) {
        self.readiness_timeout = timeout.max(Duration::from_millis(50));
    }

    pub fn readiness_timed_out(&self) -> bool {
        self.readiness_timed_out
    }

    pub fn state(&self) -> GameProcessState {
        self.state
    }

    pub fn readiness(&self) -> Option<ReadinessStage> {
        self.readiness
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.id())
    }

    pub fn last_exit_code(&self) -> Option<i32> {
        self.last_exit_code
    }

    pub fn last_crash(&self) -> Option<&CrashReport> {
        self.last_crash.as_ref()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn stale_recovered_pid(&self) -> Option<u32> {
        self.stale_recovered_pid
    }

    pub fn set_installed(&mut self, installed: bool) {
        if !matches!(
            self.state,
            GameProcessState::Starting | GameProcessState::Running | GameProcessState::Stopping
        ) {
            self.state = if installed {
                GameProcessState::Ready
            } else {
                GameProcessState::NotInstalled
            };
        }
    }

    /// Launches `install.client_exe` directly without invoking a shell.
    /// Spawns the official Minecraft: Java Edition JVM process cleanly without exposing tokens.
    pub fn launch_official_minecraft(
        &mut self,
        cmd: &BuiltLaunchCommand,
        game_dir: &Path,
        version_id: &str,
        diagnostics: Option<&Arc<DiagnosticsManager>>,
    ) -> Result<u32, ProcessError> {
        if matches!(
            self.state,
            GameProcessState::Starting | GameProcessState::Running | GameProcessState::Stopping
        ) {
            return Err(ProcessError::AlreadyRunning);
        }
        if !cmd.program.is_file() {
            return Err(ProcessError::InvalidConfig(format!(
                "Java runtime not found at {}",
                cmd.program.display()
            )));
        }
        std::fs::create_dir_all(game_dir)
            .map_err(|e| ProcessError::InvalidConfig(e.to_string()))?;

        let mut command = Command::new(&cmd.program);
        command
            .args(&cmd.args)
            .current_dir(game_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(d) = diagnostics {
            d.log_launcher(
                "INFO",
                &format!(
                    "Launching Minecraft {} via {} (args redacted: {})",
                    version_id,
                    cmd.program.display(),
                    cmd.redacted_args.join(" ")
                ),
            );
        }

        let mut child = command
            .spawn()
            .map_err(|e| ProcessError::SpawnFailed(e.to_string()))?;
        let pid = child.id();

        if let Ok(mut guard) = self.stderr_tail.lock() {
            guard.clear();
        }
        if let Some(stderr) = child.stderr.take() {
            let tail = Arc::clone(&self.stderr_tail);
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(mut guard) = tail.lock() {
                        if guard.len() >= MAX_STDERR_TAIL_LINES {
                            guard.pop_front();
                        }
                        guard.push_back(line);
                    }
                }
            });
        }

        self.launch_generation = self.launch_generation.saturating_add(1);
        self.state = GameProcessState::Running;
        self.readiness = None;
        self.launch_started_at = Some(Instant::now());
        self.stopping_deadline = None;
        self.readiness_timed_out = false;
        self.client_version = Some(version_id.to_owned());
        self.last_exit_code = None;
        self.last_crash = None;
        self.last_error = None;
        self.child = Some(child);

        if let Some(ref p) = self.active_record_path {
            let now_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let _ = ActiveProcessRecord {
                pid,
                exe_path: cmd.program.clone(),
                started_unix_ms: now_ms,
            }
            .save(p);
        }

        Ok(pid)
    }

    pub fn launch(
        &mut self,
        install: &DiscoveredInstallation,
        config: &PersistentLauncherConfig,
        diagnostics: Option<&Arc<DiagnosticsManager>>,
    ) -> Result<u32, ProcessError> {
        if matches!(
            self.state,
            GameProcessState::Starting | GameProcessState::Running | GameProcessState::Stopping
        ) {
            return Err(ProcessError::AlreadyRunning);
        }
        if self.state == GameProcessState::NotInstalled {
            return Err(ProcessError::NotInstalled);
        }

        let args = config
            .build_launch_args()
            .map_err(|e| ProcessError::InvalidConfig(e.to_string()))?;

        let ipc = LauncherIpcServer::start().map_err(|e| {
            self.state = GameProcessState::Error;
            self.last_error = Some(e.to_string());
            ProcessError::SpawnFailed(e.to_string())
        })?;

        let mut cmd = Command::new(&install.client_exe);
        cmd.args(&args)
            .current_dir(&install.root_dir)
            .env(IPC_ENV_ADDR, ipc.addr().to_string())
            .env(IPC_ENV_TOKEN, ipc.token())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                self.state = GameProcessState::Error;
                self.last_error = Some(err.to_string());
                if let Some(diag) = diagnostics {
                    diag.log_launcher("ERROR", &format!("Failed to spawn client: {err}"));
                }
                return Err(ProcessError::SpawnFailed(err.to_string()));
            }
        };

        let pid = child.id();
        self.launch_generation = self.launch_generation.saturating_add(1);
        self.last_exit_code = None;
        self.last_crash = None;
        self.last_error = None;
        self.readiness_timed_out = false;
        self.stopping_deadline = None;
        self.launch_started_at = Some(Instant::now());
        self.client_version = Some(install.version.clone());
        self.stderr_tail.lock().unwrap().clear();
        self.readiness = Some(ReadinessStage::ProcessCreated);
        self.state = GameProcessState::Starting;

        if let Some(ref rec_path) = self.active_record_path {
            let started_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let _ = ActiveProcessRecord {
                pid,
                exe_path: install.client_exe.clone(),
                started_unix_ms,
            }
            .save(rec_path);
        }

        if let Some(stdout) = child.stdout.take() {
            let diag = diagnostics.cloned();
            std::thread::Builder::new()
                .name("outpost-game-stdout".into())
                .spawn(move || {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        if let Some(ref d) = diag {
                            d.log_game("STDOUT", &line);
                        }
                    }
                })
                .ok();
        }
        if let Some(stderr) = child.stderr.take() {
            let diag = diagnostics.cloned();
            let tail = Arc::clone(&self.stderr_tail);
            std::thread::Builder::new()
                .name("outpost-game-stderr".into())
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        if let Some(ref d) = diag {
                            d.log_game("STDERR", &line);
                        }
                        let mut g = tail.lock().unwrap();
                        if g.len() >= MAX_STDERR_TAIL_LINES {
                            g.pop_front();
                        }
                        g.push_back(line);
                    }
                })
                .ok();
        }

        if let Some(diag) = diagnostics {
            diag.log_launcher(
                "INFO",
                &format!(
                    "Launched {} (pid={pid}, args={args:?})",
                    install.client_exe.display()
                ),
            );
        }

        self.child = Some(child);
        self.ipc = Some(ipc);
        Ok(pid)
    }

    /// Polls IPC readiness messages and process exit status without blocking.
    pub fn poll(&mut self, diagnostics: Option<&Arc<DiagnosticsManager>>) {
        while let Some(msg_res) = self.ipc.as_ref().and_then(|s| s.try_recv()) {
            match msg_res {
                Ok(IpcMessage::Hello { version, .. }) => {
                    self.client_version = Some(version);
                    if self.state == GameProcessState::Starting {
                        self.state = GameProcessState::Running;
                    }
                }
                Ok(IpcMessage::ReadinessUpdate { stage, .. }) => {
                    if self.readiness.is_none_or(|prev| stage > prev) {
                        self.readiness = Some(stage);
                        self.readiness_timed_out = false;
                        if stage >= ReadinessStage::ProcessInitialized
                            && self.state == GameProcessState::Starting
                        {
                            self.state = GameProcessState::Running;
                        }
                    } else if let Some(diag) = diagnostics {
                        diag.log_launcher(
                            "IPC",
                            &format!(
                                "Ignored duplicate or out-of-order readiness stage: {stage:?}"
                            ),
                        );
                    }
                }
                Ok(IpcMessage::ErrorReport { message, .. }) => {
                    self.last_error = Some(message);
                }
                Ok(IpcMessage::ShutdownAck { .. }) => {
                    self.state = GameProcessState::Stopping;
                }
                Ok(IpcMessage::StatusUpdate { .. }) | Ok(IpcMessage::ShutdownRequest { .. }) => {}
                Err(err) => {
                    if let Some(diag) = diagnostics {
                        diag.log_launcher("IPC", &format!("IPC channel ended: {err}"));
                    }
                    break;
                }
            }
        }

        if self.state == GameProcessState::Starting && !self.readiness_timed_out {
            if let Some(started) = self.launch_started_at {
                if started.elapsed() >= self.readiness_timeout {
                    self.readiness_timed_out = true;
                    let msg = "Game process did not complete IPC readiness handshake in time";
                    self.last_error = Some(msg.to_owned());
                    if let Some(diag) = diagnostics {
                        diag.log_launcher("WARN", msg);
                    }
                }
            }
        }

        if self.state == GameProcessState::Stopping {
            if let Some(deadline) = self.stopping_deadline {
                if Instant::now() >= deadline {
                    let _ = self.force_kill(diagnostics);
                    return;
                }
            }
        }

        let Some(ref mut child) = self.child else {
            return;
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                let prev_state = format!("{:?}", self.state);
                let prev_stage = self.readiness.map(|s| s.label().to_owned());
                let code = status.code();
                self.last_exit_code = code;
                self.child = None;
                self.ipc = None;
                self.stopping_deadline = None;
                self.launch_started_at = None;
                if let Some(ref rec_path) = self.active_record_path {
                    ActiveProcessRecord::clear(rec_path);
                }
                if status.success() {
                    self.state = GameProcessState::Exited;
                    if let Some(diag) = diagnostics {
                        diag.log_launcher("INFO", "Game exited cleanly (code=0)");
                    }
                } else {
                    self.state = GameProcessState::Crashed;
                    let tail: Vec<String> =
                        self.stderr_tail.lock().unwrap().iter().cloned().collect();
                    let report = diagnostics.map(|d| {
                        d.record_crash(
                            self.client_version.as_deref(),
                            &prev_state,
                            prev_stage.as_deref(),
                            code,
                            &tail,
                        )
                    });
                    self.last_error =
                        Some(format!("Game exited abnormally (exit code {:?})", code));
                    self.last_crash = report;
                }
            }
            Ok(None) => {}
            Err(err) => {
                self.state = GameProcessState::Error;
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Initiates a non-blocking graceful shutdown via authenticated IPC.
    /// `poll()` enforces `grace_timeout` and falls back to `force_kill()` if needed.
    pub fn begin_graceful_shutdown(
        &mut self,
        grace_timeout: Duration,
        diagnostics: Option<&Arc<DiagnosticsManager>>,
    ) -> Result<(), ProcessError> {
        if self.child.is_none() {
            return Err(ProcessError::NotRunning);
        }
        if self.state == GameProcessState::Stopping {
            return Ok(());
        }
        self.state = GameProcessState::Stopping;
        self.stopping_deadline = Some(Instant::now() + grace_timeout);
        if let Some(ref ipc) = self.ipc {
            let _ = ipc.send_shutdown_request();
        }
        if let Some(diag) = diagnostics {
            diag.log_launcher("INFO", "Requested graceful game shutdown via IPC");
        }
        Ok(())
    }

    /// Requests graceful shutdown via authenticated IPC (blocking helper for CLI/tests).
    pub fn request_graceful_shutdown(
        &mut self,
        grace_timeout: Duration,
        diagnostics: Option<&Arc<DiagnosticsManager>>,
    ) -> Result<(), ProcessError> {
        self.begin_graceful_shutdown(grace_timeout, diagnostics)?;
        while self.child.is_some() {
            self.poll(diagnostics);
            if self.child.is_none() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// Controlled fallback termination of the owned `Child` handle (never arbitrary PIDs).
    pub fn force_kill(
        &mut self,
        diagnostics: Option<&Arc<DiagnosticsManager>>,
    ) -> Result<(), ProcessError> {
        let Some(ref mut child) = self.child else {
            return Err(ProcessError::NotRunning);
        };
        let _ = child.kill();
        let _ = child.wait();
        self.child = None;
        self.ipc = None;
        self.stopping_deadline = None;
        self.launch_started_at = None;
        if let Some(ref rec_path) = self.active_record_path {
            ActiveProcessRecord::clear(rec_path);
        }
        self.state = GameProcessState::Exited;
        if let Some(diag) = diagnostics {
            diag.log_launcher("WARN", "Force-terminated owned game child process");
        }
        Ok(())
    }
}
