//! Unified launcher & game diagnostics, secret redaction, log retention, and crash reports.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Utc;

use outpost_shared::OUTPOST_VERSION;

use crate::{analyze_crash_log, CrashDiagnosis};

pub const MAX_LOG_FILES_RETAINED: usize = 10;
pub const MAX_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    pub launcher_version: String,
    pub client_version: Option<String>,
    pub os_info: String,
    pub last_process_state: String,
    pub last_readiness_stage: Option<String>,
    pub exit_code: Option<i32>,
    pub diagnosis: CrashDiagnosis,
    pub log_path: PathBuf,
    pub excerpt: String,
}

/// Redacts sensitive tokens/secrets from diagnostic log lines.
pub fn redact_secrets(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if lower.contains("access_token")
        || lower.contains("accesstoken")
        || lower.contains("refresh_token")
        || lower.contains("id_token")
        || lower.contains("client_secret")
        || lower.contains("clientid")
        || lower.contains("code_verifier")
        || lower.contains("password")
        || lower.contains("authorization:")
        || lower.contains("bearer ")
        || lower.contains("xbl3.0")
        || lower.contains("outpost_ipc_token")
        || lower.contains("outpost_ms_client_id")
        || lower.contains("\"token\"")
        || lower.contains("token=")
        || lower.contains("?code=")
        || lower.contains("&code=")
        || lower.contains(" code=")
    {
        "[REDACTED SENSITIVE CREDENTIAL LINE]".to_owned()
    } else {
        line.to_owned()
    }
}

/// Safely reads bounded, secret-redacted excerpts from `<game_dir>/logs/latest.log`
/// and the newest file in `<game_dir>/crash-reports/` (if present).
pub fn read_latest_minecraft_crash_context(game_dir: &Path) -> Option<String> {
    let mut parts = Vec::new();
    let latest_log = game_dir.join("logs").join("latest.log");
    if let Ok(raw) = fs::read_to_string(&latest_log) {
        let lines: Vec<String> = raw
            .lines()
            .rev()
            .take(120)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(redact_secrets)
            .collect();
        if !lines.is_empty() {
            parts.push(format!("--- latest.log (tail) ---\n{}", lines.join("\n")));
        }
    }

    let crash_dir = game_dir.join("crash-reports");
    if let Ok(entries) = fs::read_dir(&crash_dir) {
        let mut newest: Option<(std::time::SystemTime, PathBuf)> = None;
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(mtime) = meta.modified() {
                        if newest.as_ref().is_none_or(|(t, _)| mtime > *t) {
                            newest = Some((mtime, p));
                        }
                    }
                }
            }
        }
        if let Some((_, path)) = newest {
            if let Ok(raw) = fs::read_to_string(&path) {
                let lines: Vec<String> = raw.lines().take(120).map(redact_secrets).collect();
                parts.push(format!(
                    "--- {} ---\n{}",
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("crash-report"),
                    lines.join("\n")
                ));
            }
        }
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n\n"))
    }
}

/// Clears archived `.log` files in `logs_dir`, returning the number of files removed.
pub fn clear_safe_diagnostic_history(logs_dir: &Path) -> std::io::Result<usize> {
    let mut removed = 0usize;
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return Ok(0);
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.extension().and_then(|e| e.to_str()) == Some("log")
            && fs::remove_file(&p).is_ok()
        {
            removed += 1;
        }
    }
    Ok(removed)
}

pub struct DiagnosticsManager {
    logs_dir: PathBuf,
    launcher_log_path: PathBuf,
    game_log_path: PathBuf,
    write_lock: Mutex<()>,
}

impl DiagnosticsManager {
    pub fn new(logs_dir: PathBuf) -> std::io::Result<Self> {
        fs::create_dir_all(&logs_dir)?;
        let stamp = Utc::now().format("%Y%m%d-%H%M%S");
        let launcher_log_path = logs_dir.join(format!("launcher-{stamp}.log"));
        let game_log_path = logs_dir.join(format!("game-{stamp}.log"));
        let mgr = Self {
            logs_dir,
            launcher_log_path,
            game_log_path,
            write_lock: Mutex::new(()),
        };
        mgr.enforce_retention("launcher-");
        mgr.enforce_retention("game-");
        Ok(mgr)
    }

    pub fn launcher_log_path(&self) -> &Path {
        &self.launcher_log_path
    }

    pub fn game_log_path(&self) -> &Path {
        &self.game_log_path
    }

    pub fn log_launcher(&self, level: &str, message: &str) {
        self.append_line(&self.launcher_log_path, level, message);
    }

    pub fn log_game(&self, stream: &str, line: &str) {
        self.append_line(&self.game_log_path, stream, line);
    }

    fn append_line(&self, path: &Path, tag: &str, message: &str) {
        let _guard = self.write_lock.lock().unwrap();
        if let Ok(meta) = fs::metadata(path) {
            if meta.len() >= MAX_LOG_FILE_BYTES {
                return;
            }
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let clean = redact_secrets(message);
            let ts = Utc::now().to_rfc3339();
            let _ = writeln!(file, "[{ts}] [{tag}] {clean}");
        }
        let prefix = if path == self.launcher_log_path {
            "launcher-"
        } else {
            "game-"
        };
        self.enforce_retention(prefix);
    }

    pub fn record_crash(
        &self,
        client_version: Option<&str>,
        last_process_state: &str,
        last_readiness_stage: Option<&str>,
        exit_code: Option<i32>,
        tail_lines: &[String],
    ) -> CrashReport {
        let redacted_tail: Vec<String> = tail_lines.iter().map(|l| redact_secrets(l)).collect();
        let excerpt = redacted_tail.join("\n");
        let diagnosis = analyze_crash_log(&excerpt);
        self.log_launcher(
            "CRASH",
            &format!(
                "Game terminated abnormally (exit_code={exit_code:?}, state={last_process_state}, stage={last_readiness_stage:?}, category={})",
                diagnosis.category
            ),
        );
        CrashReport {
            launcher_version: OUTPOST_VERSION.to_owned(),
            client_version: client_version.map(str::to_owned),
            os_info: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
            last_process_state: last_process_state.to_owned(),
            last_readiness_stage: last_readiness_stage.map(str::to_owned),
            exit_code,
            diagnosis,
            log_path: self.game_log_path.clone(),
            excerpt,
        }
    }

    fn enforce_retention(&self, prefix: &str) {
        let Ok(entries) = fs::read_dir(&self.logs_dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".log"))
            })
            .collect();
        files.sort();
        if files.len() > MAX_LOG_FILES_RETAINED {
            let to_remove = files.len() - MAX_LOG_FILES_RETAINED;
            for old in files.into_iter().take(to_remove) {
                let _ = fs::remove_file(old);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::redact_secrets;

    #[test]
    fn redacts_cli_tokens_without_hiding_exit_codes() {
        assert_eq!(
            redact_secrets("--username Steve --accessToken secret_tok"),
            "[REDACTED SENSITIVE CREDENTIAL LINE]"
        );
        assert_eq!(
            redact_secrets("access_token=secret_tok"),
            "[REDACTED SENSITIVE CREDENTIAL LINE]"
        );
        assert_eq!(
            redact_secrets("--clientId 12345678"),
            "[REDACTED SENSITIVE CREDENTIAL LINE]"
        );
        assert_eq!(
            redact_secrets("Game terminated abnormally (exit_code=Some(1))"),
            "Game terminated abnormally (exit_code=Some(1))"
        );
    }
}
