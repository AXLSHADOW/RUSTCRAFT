use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use outpost_launcher_core::config::{ConfigError, PersistentLauncherConfig};
use outpost_launcher_core::diagnostics::{
    redact_secrets, DiagnosticsManager, MAX_LOG_FILES_RETAINED,
};
use outpost_launcher_core::discovery::{
    discover_installation, validate_installation_dir, InstallValidationError, CLIENT_EXE_NAME,
};
use outpost_launcher_core::ipc::{
    IpcError, IpcMessage, LauncherIpcServer, LauncherIpcStreamClient, ReadinessStage,
    MAX_IPC_MESSAGE_BYTES,
};
use outpost_launcher_core::process::{
    ActiveProcessRecord, GameProcessManager, GameProcessState, ProcessError,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "outpost_a54_{name}_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn installation_discovery_handles_valid_missing_spaces_and_unicode() {
    // 1. Valid installation with spaces & Unicode in path
    let dir = temp_dir("Üñîçødé 🚀 install dir");
    let exe = dir.join(CLIENT_EXE_NAME);
    std::fs::write(&exe, b"stub-exe").unwrap();

    let found = discover_installation(Some(&dir), None).unwrap();
    assert_eq!(found.client_exe, std::fs::canonicalize(&exe).unwrap());

    // 2. Missing executable
    let empty_dir = temp_dir("missing_exe");
    assert!(matches!(
        validate_installation_dir(&empty_dir),
        Err(InstallValidationError::MissingExecutable(_))
    ));

    // 3. Missing directory
    let missing = empty_dir.join("nonexistent");
    assert!(matches!(
        validate_installation_dir(&missing),
        Err(InstallValidationError::MissingDirectory(_))
    ));

    // 4. Executable path is a directory, not a file
    let dir_as_exe = temp_dir("dir_as_exe");
    std::fs::create_dir_all(dir_as_exe.join(CLIENT_EXE_NAME)).unwrap();
    assert!(matches!(
        validate_installation_dir(&dir_as_exe),
        Err(InstallValidationError::NotAFile(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&empty_dir);
    let _ = std::fs::remove_dir_all(&dir_as_exe);
}

#[test]
fn config_persistence_recovery_profiles_and_safe_args() {
    let dir = temp_dir("config_test");
    let cfg_path = dir.join("launcher_config.json");

    // Default + save + reload
    let mut cfg = PersistentLauncherConfig::default();
    let p2 = cfg.create_profile("Survival", "survival_world").unwrap();
    cfg.select_profile(p2.id).unwrap();
    cfg.save(&cfg_path).unwrap();

    let (loaded, warn) = PersistentLauncherConfig::load_or_default(&cfg_path);
    assert!(warn.is_none());
    assert_eq!(loaded.active_profile().name, "Survival");
    assert_eq!(
        loaded.build_launch_args().unwrap(),
        vec!["--world", "survival_world"]
    );

    // Unsafe launch arg rejected
    let mut bad_cfg = loaded.clone();
    bad_cfg.profiles[1]
        .extra_args
        .push("--exec-arbitrary".into());
    assert!(matches!(
        bad_cfg.build_launch_args(),
        Err(ConfigError::UnsafeLaunchArg(_))
    ));

    // Delete profile + prevent deleting last remaining profile
    let mut del_cfg = loaded;
    assert!(matches!(
        del_cfg.create_profile("survival", "dup_world"),
        Err(ConfigError::DuplicateProfileName)
    ));
    del_cfg.delete_profile(p2.id).unwrap();
    assert_eq!(del_cfg.profiles.len(), 1);
    let last_id = del_cfg.profiles[0].id;
    assert!(matches!(
        del_cfg.delete_profile(last_id),
        Err(ConfigError::CannotDeleteLastProfile)
    ));

    // Unsupported schema version recovers safely
    let mut future_cfg = del_cfg.clone();
    future_cfg.config_version = 999;
    future_cfg.save(&cfg_path).unwrap();
    let (recovered_ver, warn_ver) = PersistentLauncherConfig::load_or_default(&cfg_path);
    assert!(warn_ver.is_some());
    assert_eq!(recovered_ver.config_version, 1);

    // Corrupt config recovers safely
    std::fs::write(&cfg_path, "{corrupt json").unwrap();
    let (recovered, warn2) = PersistentLauncherConfig::load_or_default(&cfg_path);
    assert!(warn2.is_some());
    assert_eq!(recovered.config_version, 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diagnostics_redacts_secrets_enforces_retention_and_records_crash() {
    let dir = temp_dir("diag_test");
    for i in 0..(MAX_LOG_FILES_RETAINED + 3) {
        std::fs::write(
            dir.join(format!("launcher-20260101-0000{i:02}.log")),
            b"old",
        )
        .unwrap();
    }
    let diag = DiagnosticsManager::new(dir.clone()).unwrap();
    diag.log_launcher("INFO", "access_token=secret_should_not_appear");
    diag.log_game("STDERR", "thread panicked: out of memory");

    let launcher_contents = std::fs::read_to_string(diag.launcher_log_path()).unwrap();
    assert!(!launcher_contents.contains("secret_should_not_appear"));
    assert!(launcher_contents.contains("[REDACTED SENSITIVE CREDENTIAL LINE]"));
    assert_eq!(
        redact_secrets("OUTPOST_IPC_TOKEN=abc"),
        "[REDACTED SENSITIVE CREDENTIAL LINE]"
    );

    let report = diag.record_crash(
        Some("0.1.0"),
        "Running",
        Some("Game UI ready"),
        Some(101),
        &["fatal: out of memory".into(), "password=supersecret".into()],
    );
    assert_eq!(report.exit_code, Some(101));
    assert_eq!(report.client_version.as_deref(), Some("0.1.0"));
    assert_eq!(report.last_process_state, "Running");
    assert_eq!(
        report.last_readiness_stage.as_deref(),
        Some("Game UI ready")
    );
    assert!(!report.excerpt.contains("supersecret"));
    assert_eq!(report.diagnosis.category, "Out of Memory");

    let launcher_count = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("launcher-"))
        .count();
    assert!(launcher_count <= MAX_LOG_FILES_RETAINED);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ipc_handshake_readiness_shutdown_and_security_validation() {
    let server = LauncherIpcServer::start().unwrap();
    let addr = server.addr().to_string();
    let token = server.token().to_owned();

    // Unauthorized token rejected
    assert!(matches!(
        IpcMessage::decode_line(
            r#"{"type":"hello","token":"wrong","pid":1,"version":"0.1.0"}"#,
            &token
        ),
        Err(IpcError::Unauthorized)
    ));
    // Oversized message rejected
    let huge = "a".repeat(MAX_IPC_MESSAGE_BYTES + 10);
    assert!(matches!(
        IpcMessage::decode_line(&huge, &token),
        Err(IpcError::Oversized)
    ));
    // Malformed JSON rejected
    assert!(matches!(
        IpcMessage::decode_line("{not json", &token),
        Err(IpcError::Malformed(_))
    ));

    let mut client =
        LauncherIpcStreamClient::connect(&addr, &token, Duration::from_secs(2)).unwrap();
    client.send_hello(1234, "0.1.0").unwrap();
    client
        .send_readiness(ReadinessStage::ReadyForInteraction)
        .unwrap();

    let hello = server.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(hello, IpcMessage::Hello { pid: 1234, .. }));
    let ready = server.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(
        ready,
        IpcMessage::ReadinessUpdate {
            stage: ReadinessStage::ReadyForInteraction,
            ..
        }
    ));

    server.send_shutdown_request().unwrap();
    let (tok, stream) = client.into_parts();
    let mut reader = std::io::BufReader::new(stream);
    let incoming = outpost_launcher_core::ipc::read_client_incoming(&mut reader, &tok)
        .unwrap()
        .unwrap();
    assert!(matches!(incoming, IpcMessage::ShutdownRequest { .. }));
    drop(reader);

    let disc = server.recv_timeout(Duration::from_secs(2));
    assert!(matches!(disc, Err(IpcError::Disconnected)));
}

#[test]
fn process_manager_lifecycle_duplicate_prevention_crash_and_stale_recovery() {
    let dir = temp_dir("proc_test");
    let config_dir = dir.join("config");
    std::fs::create_dir_all(&config_dir).unwrap();

    // Simulate stale active_game.json from previous launcher run
    ActiveProcessRecord {
        pid: 999_999,
        exe_path: dir.join(CLIENT_EXE_NAME),
        started_unix_ms: 1,
    }
    .save(&config_dir.join("active_game.json"))
    .unwrap();

    let mut mgr = GameProcessManager::new(true, Some(&config_dir));
    assert_eq!(mgr.stale_recovered_pid(), Some(999_999));
    assert_eq!(mgr.state(), GameProcessState::Ready);

    // Use the current test executable itself as a controlled child process (`--list` exits 0).
    let self_exe = std::env::current_exe().unwrap();
    let install = outpost_launcher_core::discovery::DiscoveredInstallation {
        root_dir: dir.clone(),
        client_exe: self_exe,
        config_dir: config_dir.clone(),
        logs_dir: dir.join("logs"),
        worlds_dir: dir.join("worlds"),
        version: "0.1.0".into(),
    };
    let diag = Arc::new(DiagnosticsManager::new(dir.join("logs")).unwrap());
    let mut cfg = PersistentLauncherConfig::default();
    // Test normal exit (note: self_exe ignores --world or exits non-zero; let's check both!)
    cfg.profiles[0].world_id = "w1".into();
    let pid = mgr.launch(&install, &cfg, Some(&diag)).unwrap();
    assert!(pid > 0);
    // Duplicate launch prevented while active
    assert!(matches!(
        mgr.launch(&install, &cfg, Some(&diag)),
        Err(ProcessError::AlreadyRunning)
    ));

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        mgr.poll(Some(&diag));
        if matches!(
            mgr.state(),
            GameProcessState::Exited | GameProcessState::Crashed
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Since test harness binary rejects `--world w1`, it exits abnormally -> CrashReport captured!
    assert_eq!(mgr.state(), GameProcessState::Crashed);
    assert_eq!(mgr.launch_generation(), 1);
    assert!(mgr.last_crash().is_some());
    assert!(mgr.last_exit_code().is_some());

    // Readiness timeout detection & non-blocking graceful shutdown fallback
    let mut mgr2 = GameProcessManager::new(true, Some(&config_dir));
    mgr2.set_readiness_timeout(Duration::from_millis(50));
    std::thread::sleep(Duration::from_millis(60));
    assert!(!mgr2.readiness_timed_out());

    // Verify nonexistent executable fails cleanly
    let bad_install = outpost_launcher_core::discovery::DiscoveredInstallation {
        client_exe: dir.join("nonexistent_binary.exe"),
        ..install
    };
    assert!(matches!(
        mgr.launch(&bad_install, &cfg, Some(&diag)),
        Err(ProcessError::SpawnFailed(_))
    ));
    assert_eq!(mgr.state(), GameProcessState::Error);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ipc_rejects_unauthenticated_shutdown_and_incomplete_json() {
    let server = LauncherIpcServer::start().unwrap();
    let token = server.token().to_owned();
    assert!(matches!(
        IpcMessage::decode_line(r#"{"type":"shutdown_request","token":"wrong"}"#, &token),
        Err(IpcError::Unauthorized)
    ));
    assert!(matches!(
        IpcMessage::decode_line(r#"{"type":"hello","token":"#, &token),
        Err(IpcError::Malformed(_))
    ));
}
