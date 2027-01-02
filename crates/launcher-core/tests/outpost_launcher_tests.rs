use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use outpost_launcher_core::accounts::{OutpostAccountRegistry, OutpostAccountSummary};
use outpost_launcher_core::config::{
    OutpostInstallationConfig, OutpostLauncherConfig, PersistentLauncherConfig,
    OUTPOST_CONFIG_VERSION,
};
use outpost_launcher_core::java_runtime::{
    parse_java_version_output, select_compatible_runtime, validate_java_compatibility,
    JavaRuntimeError, JavaRuntimeInfo,
};
use outpost_launcher_core::launch_cmd::{
    build_minecraft_jvm_command, validate_ram_bounds, validate_user_jvm_args, LaunchBuildError,
    LaunchContext,
};
use outpost_launcher_core::minecraft::{
    evaluate_rules, maven_coord_to_path, validate_official_url, validate_safe_relative_path,
    AssetIndex, MinecraftMetaError, OsRule, Rule, VersionManifest, VersionMetadata,
};
use outpost_launcher_core::mojang_download::{
    sha1_hex, verify_file_sha1, write_bytes_atomic, InstalledVersionPaths,
};
use outpost_launcher_core::{OUTPOST_DISCLAIMER, OUTPOST_PRODUCT_NAME};
use uuid::Uuid;

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("outpost-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create test tempdir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample_version_metadata() -> VersionMetadata {
    let json = r#"{
        "id": "1.21.4",
        "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "assets": "19",
        "assetIndex": {
            "id": "19",
            "sha1": "0123456789abcdef0123456789abcdef01234567",
            "size": 1024,
            "totalSize": 2048,
            "url": "https://piston-meta.mojang.com/v1/packages/0123456789abcdef0123456789abcdef01234567/19.json"
        },
        "javaVersion": {
            "component": "java-runtime-delta",
            "majorVersion": 21
        },
        "downloads": {
            "client": {
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "size": 12345,
                "url": "https://piston-data.mojang.com/v1/objects/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/client.jar"
            }
        },
        "libraries": [
            {
                "name": "com.mojang:brigadier:1.3.10",
                "downloads": {
                    "artifact": {
                        "path": "com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar",
                        "sha1": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                        "size": 500,
                        "url": "https://libraries.minecraft.net/com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"
                    }
                }
            }
        ],
        "arguments": {
            "jvm": [
                "-Djava.library.path=${natives_directory}",
                "-cp",
                "${classpath}"
            ],
            "game": [
                "--username", "${auth_player_name}",
                "--version", "${version_name}",
                "--gameDir", "${game_directory}",
                "--assetsDir", "${assets_directory}",
                "--assetIndex", "${assets_index_name}",
                "--uuid", "${auth_uuid}",
                "--accessToken", "${auth_access_token}",
                "--userType", "${user_type}"
            ]
        }
    }"#;
    VersionMetadata::parse_json(json).expect("sample version metadata must parse")
}

#[test]
fn branding_and_disclaimer_are_outpost() {
    assert_eq!(OUTPOST_PRODUCT_NAME, "OUTPOST Launcher");
    assert!(OUTPOST_DISCLAIMER.contains("independent"));
    assert!(OUTPOST_DISCLAIMER.contains("Mojang"));
    assert!(OUTPOST_DISCLAIMER.contains("Microsoft"));
    assert!(!OUTPOST_PRODUCT_NAME
        .to_ascii_lowercase()
        .contains(concat!("rust", "craft")));
}

#[test]
fn config_migrates_from_legacy_launcher_config() {
    let dir = TestTempDir::new();
    let legacy_path = dir.path().join("launcher_config.json");
    let outpost_path = dir.path().join("outpost_config.json");

    let legacy = PersistentLauncherConfig::default();
    legacy.save(&legacy_path).expect("save legacy");

    let (migrated, notice) =
        OutpostLauncherConfig::load_or_migrate(&outpost_path, Some(&legacy_path));
    assert_eq!(migrated.config_version, OUTPOST_CONFIG_VERSION);
    assert!(notice.is_some());
    assert!(!migrated.installations.is_empty());
    assert!(outpost_path.exists());
    assert!(legacy_path.exists());
    assert!(legacy_path.with_extension("json.bak").exists());

    // Repeat-safe: second load reads outpost_path cleanly without overwriting
    let (reloaded, notice2) =
        OutpostLauncherConfig::load_or_migrate(&outpost_path, Some(&legacy_path));
    assert!(notice2.is_none());
    assert_eq!(reloaded.config_version, OUTPOST_CONFIG_VERSION);
}

#[test]
fn manifest_and_metadata_parse_and_reject_untrusted_urls() {
    let valid_manifest = r#"{
        "latest": { "release": "1.21.4", "snapshot": "25w02a" },
        "versions": [
            {
                "id": "1.21.4",
                "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/abc/1.21.4.json",
                "sha1": "0123456789abcdef0123456789abcdef01234567",
                "releaseTime": "2024-12-03T10:00:00+00:00"
            },
            {
                "id": "25w02a",
                "type": "snapshot",
                "url": "https://piston-meta.mojang.com/v1/packages/def/25w02a.json"
            }
        ]
    }"#;
    let parsed = VersionManifest::parse_json(valid_manifest).expect("valid manifest");
    assert_eq!(parsed.latest.release, "1.21.4");
    assert_eq!(parsed.filtered(false).len(), 1);
    assert_eq!(parsed.filtered(true).len(), 2);

    let untrusted = valid_manifest.replace("piston-meta.mojang.com", "evil.example.com");
    assert!(matches!(
        VersionManifest::parse_json(&untrusted),
        Err(MinecraftMetaError::UntrustedUrl(_))
    ));
    assert!(validate_official_url("http://piston-meta.mojang.com/a.json").is_err());
    assert!(validate_official_url("https://libraries.minecraft.net/com/foo.jar").is_ok());

    let asset_json = r#"{
        "objects": {
            "minecraft/sounds/ambient/cave/cave1.ogg": {
                "hash": "0123456789abcdef0123456789abcdef01234567",
                "size": 42
            }
        }
    }"#;
    let assets = AssetIndex::parse_json(asset_json).expect("valid asset index");
    assert_eq!(assets.objects.len(), 1);
}

#[test]
fn path_traversal_and_maven_coords_are_validated() {
    assert!(validate_safe_relative_path("../../Windows/System32/cmd.exe").is_err());
    assert!(validate_safe_relative_path("/etc/passwd").is_err());
    assert!(validate_safe_relative_path("C:\\Windows\\system.ini").is_err());
    assert!(validate_safe_relative_path("").is_err());
    assert_eq!(
        validate_safe_relative_path("com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar")
            .expect("safe rel"),
        PathBuf::from("com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar")
    );
    assert_eq!(
        maven_coord_to_path("com.mojang:brigadier:1.3.10"),
        Ok(PathBuf::from(
            "com/mojang/brigadier/1.3.10/brigadier-1.3.10.jar"
        ))
    );
}

#[test]
fn rules_evaluate_os_and_features() {
    let rules = vec![
        Rule {
            action: "allow".to_owned(),
            os: Some(OsRule {
                name: Some("windows".to_owned()),
                arch: None,
            }),
            features: None,
        },
        Rule {
            action: "disallow".to_owned(),
            os: None,
            features: Some(BTreeMap::from([("is_demo_user".to_owned(), true)])),
        },
    ];
    let empty_features = HashSet::new();
    assert!(evaluate_rules(
        Some(&rules),
        "windows",
        "x86_64",
        &empty_features
    ));
    assert!(!evaluate_rules(
        Some(&rules),
        "linux",
        "x86_64",
        &empty_features
    ));
}

#[test]
fn sha1_and_atomic_write_detect_corruption() {
    let dir = TestTempDir::new();
    let file = dir.path().join("client.jar");
    let bytes = b"official-minecraft-bytes";
    let expected = sha1_hex(bytes);

    write_bytes_atomic(&file, bytes).expect("atomic write");
    assert!(verify_file_sha1(&file, &expected).expect("verify ok"));
    assert!(
        !verify_file_sha1(&file, "0000000000000000000000000000000000000000").expect("verify bad")
    );
    assert!(!verify_file_sha1(&dir.path().join("missing.jar"), &expected).expect("missing"));
}

#[test]
fn java_version_parsing_and_compatibility_checks() {
    assert_eq!(
        parse_java_version_output("openjdk version \"21.0.5\" 2024-10-15"),
        Some(21)
    );
    assert_eq!(
        parse_java_version_output("java version \"17.0.10\" 2024-01-16 LTS"),
        Some(17)
    );
    assert_eq!(
        parse_java_version_output("java version \"1.8.0_401\""),
        Some(8)
    );

    let java17 = JavaRuntimeInfo {
        path: PathBuf::from("C:\\Java\\jdk-17\\bin\\javaw.exe"),
        major_version: 17,
        raw_version: "17.0.10".to_owned(),
        ..Default::default()
    };
    let java21 = JavaRuntimeInfo {
        path: PathBuf::from("C:\\Program Files\\Eclipse Adoptium\\jdk-21\\bin\\javaw.exe"),
        major_version: 21,
        raw_version: "21.0.5".to_owned(),
        ..Default::default()
    };

    assert!(matches!(
        validate_java_compatibility(&java17, 21),
        Err(JavaRuntimeError::IncompatibleVersion {
            found: 17,
            required: 21
        })
    ));
    assert!(validate_java_compatibility(&java21, 21).is_ok());
}

#[test]
fn launch_command_builds_valid_args_and_redacts_token() {
    let dir = TestTempDir::new();
    let game_dir = dir.path().join("My Game Dir With Spaces");
    let client_jar = dir
        .path()
        .join("versions")
        .join("1.21.4")
        .join("1.21.4.jar");
    let lib_jar = dir
        .path()
        .join("libraries")
        .join("com")
        .join("mojang")
        .join("brigadier")
        .join("1.3.10")
        .join("brigadier-1.3.10.jar");
    let natives_dir = dir.path().join("natives");
    let assets_dir = dir.path().join("assets");

    write_bytes_atomic(&client_jar, b"jar").expect("write client");
    write_bytes_atomic(&lib_jar, b"lib").expect("write lib");

    let meta = sample_version_metadata();
    let paths = InstalledVersionPaths {
        root_dir: dir.path().to_path_buf(),
        version_id: "1.21.4".to_owned(),
        version_json: dir.path().join("versions/1.21.4/1.21.4.json"),
        client_jar: client_jar.clone(),
        libraries_dir: dir.path().join("libraries"),
        natives_dir: natives_dir.clone(),
        assets_dir: assets_dir.clone(),
        classpath: vec![lib_jar.clone()],
    };
    let java21 = JavaRuntimeInfo {
        path: PathBuf::from("C:\\Program Files\\Java\\jdk-21\\bin\\javaw.exe"),
        major_version: 21,
        raw_version: "21.0.5".to_owned(),
        ..Default::default()
    };

    let secret_token = "eyJ_SUPER_SECRET_MC_ACCESS_TOKEN_12345";
    let built = build_minecraft_jvm_command(&LaunchContext {
        meta: &meta,
        paths: &paths,
        java: &java21,
        game_dir: game_dir.clone(),
        min_ram_mb: 1024,
        max_ram_mb: 4096,
        resolution: Some((1280, 720)),
        extra_jvm_args: vec!["-XX:+UseG1GC".to_owned()],
        username: "Alex".to_owned(),
        uuid: Uuid::nil(),
        access_token: secret_token.to_owned(),
        user_type: "msa".to_owned(),
        client_id: "test-client-id".to_owned(),
    })
    .expect("build launch command");

    assert!(built.args.contains(&"-Xms1024M".to_owned()));
    assert!(built.args.contains(&"-Xmx4096M".to_owned()));
    assert!(built
        .args
        .contains(&"net.minecraft.client.main.Main".to_owned()));
    assert!(built.args.contains(&game_dir.display().to_string()));
    assert!(built.args.contains(&secret_token.to_owned()));

    // Redacted args must NEVER contain the actual token
    let joined_redacted = built.redacted_args.join(" ");
    assert!(!joined_redacted.contains(secret_token));
    assert!(joined_redacted.contains("[REDACTED]"));

    // Missing library must fail safely
    std::fs::remove_file(&lib_jar).expect("remove lib");
    let err = build_minecraft_jvm_command(&LaunchContext {
        meta: &meta,
        paths: &paths,
        java: &java21,
        game_dir,
        min_ram_mb: 1024,
        max_ram_mb: 4096,
        resolution: None,
        extra_jvm_args: vec![],
        username: "Alex".to_owned(),
        uuid: Uuid::nil(),
        access_token: secret_token.to_owned(),
        user_type: "msa".to_owned(),
        client_id: "test-client-id".to_owned(),
    })
    .expect_err("missing library must error");
    assert!(matches!(err, LaunchBuildError::MissingLibrary(_)));
}

#[test]
fn security_rejects_ram_out_of_bounds_and_arg_injection() {
    assert!(validate_ram_bounds(256, 2048).is_err());
    assert!(validate_ram_bounds(4096, 2048).is_err());
    assert!(validate_ram_bounds(1024, 4096).is_ok());

    assert!(validate_user_jvm_args(&["-XX:+UseG1GC;calc.exe".to_owned()]).is_err());
    assert!(validate_user_jvm_args(&["-cp".to_owned()]).is_err());
    assert!(validate_user_jvm_args(&["not-a-flag".to_owned()]).is_err());
    assert!(validate_user_jvm_args(&["-XX:+UseG1GC".to_owned()]).is_ok());
}

#[test]
fn account_registry_never_serializes_tokens() {
    let dir = TestTempDir::new();
    let path = dir.path().join("accounts.json");

    let mut reg = OutpostAccountRegistry::default();
    reg.upsert(OutpostAccountSummary {
        account_key: "ms-123".to_owned(),
        username: "Builder".to_owned(),
        uuid: Uuid::nil(),
        owns_java_edition: true,
        expires_at_unix: 1_900_000_000,
    });
    reg.save(&path).expect("save accounts");

    let raw = std::fs::read_to_string(&path).expect("read accounts");
    assert!(!raw.contains("access_token"));
    assert!(!raw.contains("refresh_token"));

    let reloaded = OutpostAccountRegistry::load_or_default(&path);
    assert_eq!(
        reloaded.active().map(|a| a.username.as_str()),
        Some("Builder")
    );
}

#[test]
fn installation_config_defaults_are_valid() {
    let inst = OutpostInstallationConfig::default_installation("1.21.4");
    assert!(!inst.name.is_empty());
    assert!(validate_ram_bounds(inst.min_ram_mb, inst.max_ram_mb).is_ok());
}

#[test]
fn version_specific_java_compatibility_across_minecraft_releases() {
    let make_meta = |id: &str, java_block: &str| -> VersionMetadata {
        let json = format!(
            r#"{{
                "id": "{id}",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "assets": "19",
                "assetIndex": {{
                    "id": "19",
                    "sha1": "0123456789abcdef0123456789abcdef01234567",
                    "size": 100,
                    "url": "https://piston-meta.mojang.com/v1/packages/0123456789abcdef0123456789abcdef01234567/19.json"
                }},
                {java_block}
                "downloads": {{
                    "client": {{
                        "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "size": 100,
                        "url": "https://piston-data.mojang.com/v1/objects/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/client.jar"
                    }}
                }},
                "libraries": []
            }}"#
        );
        VersionMetadata::parse_json(&json).expect("valid version metadata")
    };

    let mc_legacy = make_meta("1.12.2", "");
    let mc_1_20_4 = make_meta(
        "1.20.4",
        r#""javaVersion": { "component": "java-runtime-gamma", "majorVersion": 17 },"#,
    );
    let mc_1_21_4 = make_meta(
        "1.21.4",
        r#""javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },"#,
    );
    let mc_26_1 = make_meta(
        "26.1",
        r#""javaVersion": { "component": "java-runtime-epsilon", "majorVersion": 25 },"#,
    );

    assert_eq!(mc_legacy.required_java_major(), 8);
    assert_eq!(mc_1_20_4.required_java_major(), 17);
    assert_eq!(mc_1_21_4.required_java_major(), 21);
    assert_eq!(mc_26_1.required_java_major(), 25);

    let runtimes = vec![
        JavaRuntimeInfo {
            path: PathBuf::from("C:\\Java\\jdk-8\\bin\\javaw.exe"),
            major_version: 8,
            raw_version: "1.8.0_401".to_owned(),
            ..Default::default()
        },
        JavaRuntimeInfo {
            path: PathBuf::from("C:\\Java\\jdk-17\\bin\\javaw.exe"),
            major_version: 17,
            raw_version: "17.0.10".to_owned(),
            ..Default::default()
        },
        JavaRuntimeInfo {
            path: PathBuf::from("C:\\Java\\jdk-21\\bin\\javaw.exe"),
            major_version: 21,
            raw_version: "21.0.5".to_owned(),
            ..Default::default()
        },
    ];

    assert_eq!(
        select_compatible_runtime(&runtimes, mc_legacy.required_java_major())
            .map(|r| r.major_version),
        Some(8)
    );
    assert_eq!(
        select_compatible_runtime(&runtimes, mc_1_20_4.required_java_major())
            .map(|r| r.major_version),
        Some(17)
    );
    assert_eq!(
        select_compatible_runtime(&runtimes, mc_1_21_4.required_java_major())
            .map(|r| r.major_version),
        Some(21)
    );
    assert!(select_compatible_runtime(&runtimes, mc_26_1.required_java_major()).is_none());
}

#[test]
fn diagnostics_classify_known_failures_mark_unknown_uncertain_and_redact_secrets() {
    use outpost_launcher_core::analyze_crash_log;
    use outpost_launcher_core::diagnostics::redact_secrets;

    assert_eq!(
        analyze_crash_log("java.lang.UnsupportedClassVersionError: compiled by a more recent version of the Java Runtime").category,
        "Incompatible Java Version"
    );
    assert_eq!(
        analyze_crash_log("No Java runtime executable found").category,
        "Missing Java Runtime"
    );
    assert_eq!(
        analyze_crash_log("java.lang.OutOfMemoryError: Java heap space").category,
        "Out of Memory"
    );
    assert_eq!(
        analyze_crash_log("java.lang.ClassNotFoundException: net.minecraft.client.main.Main")
            .category,
        "Missing Minecraft Library"
    );
    assert_eq!(
        analyze_crash_log("java.lang.UnsatisfiedLinkError: no lwjgl in java.library.path").category,
        "Native Library Loading Failure"
    );
    assert_eq!(
        analyze_crash_log("SHA-1 hash mismatch for client.jar").category,
        "Corrupted Game File"
    );
    assert_eq!(
        analyze_crash_log("Your Microsoft account was authenticated, but it does not have a valid Minecraft: Java Edition entitlement.").category,
        "Missing Minecraft Entitlement"
    );
    assert_eq!(
        analyze_crash_log("GLFW error 65542: WGL: The driver does not appear to support OpenGL")
            .category,
        "Graphics Initialization Failure"
    );
    assert_eq!(
        analyze_crash_log("Connection timed out while fetching version manifest").category,
        "Network Connectivity Failure"
    );

    let unknown = analyze_crash_log("Process exited with code 1\nSome completely unfamiliar line");
    assert_eq!(unknown.category, "Unclassified Runtime Failure");
    assert_eq!(unknown.confidence, "Uncertain");

    for sensitive in [
        "access_token=eyJabc123",
        "refresh_token=M.R3_BAY",
        "id_token=eyJxyz",
        "code_verifier=secret-verifier",
        "GET /?code=M.C512_secret&state=123",
        "Authorization: Bearer secret-bearer",
        "OUTPOST_MS_CLIENT_ID=00000000",
    ] {
        assert_eq!(
            redact_secrets(sensitive),
            "[REDACTED SENSITIVE CREDENTIAL LINE]"
        );
    }
    assert_eq!(
        redact_secrets("Normal INFO log line"),
        "Normal INFO log line"
    );
}

#[test]
fn version_catalogue_supports_all_categories_and_safe_deletion_preserves_shared_files() {
    use outpost_launcher_core::java_runtime::{
        estimate_required_java_major, remove_managed_runtime, JavaRuntimeError,
    };
    use outpost_launcher_core::minecraft::{
        LatestVersions, VersionCategoryFilter, VersionKind, VersionManifest, VersionSummary,
    };
    use outpost_launcher_core::mojang_download::delete_version_files_safely;

    let mut versions = Vec::new();
    for i in 0..45 {
        versions.push(VersionSummary {
            id: format!("1.21.{i}"),
            kind: VersionKind::Release,
            url: format!("https://piston-meta.mojang.com/v1/{i}.json"),
            sha1: None,
            release_time: "2024-06-13T00:00:00+00:00".into(),
        });
    }
    versions.push(VersionSummary {
        id: "24w14a".into(),
        kind: VersionKind::Snapshot,
        url: "https://piston-meta.mojang.com/v1/24w14a.json".into(),
        sha1: None,
        release_time: "2024-04-03T00:00:00+00:00".into(),
    });
    versions.push(VersionSummary {
        id: "b1.7.3".into(),
        kind: VersionKind::OldBeta,
        url: "https://piston-meta.mojang.com/v1/b1.7.3.json".into(),
        sha1: None,
        release_time: "2011-07-08T00:00:00+00:00".into(),
    });
    versions.push(VersionSummary {
        id: "a1.2.6".into(),
        kind: VersionKind::OldAlpha,
        url: "https://piston-meta.mojang.com/v1/a1.2.6.json".into(),
        sha1: None,
        release_time: "2010-12-03T00:00:00+00:00".into(),
    });

    let manifest = VersionManifest {
        latest: LatestVersions {
            release: "1.21.44".into(),
            snapshot: "24w14a".into(),
        },
        versions,
    };

    assert_eq!(
        manifest
            .filtered_by_category(VersionCategoryFilter::Releases)
            .len(),
        45
    );
    assert_eq!(
        manifest
            .filtered_by_category(VersionCategoryFilter::Snapshots)
            .len(),
        1
    );
    assert_eq!(
        manifest
            .filtered_by_category(VersionCategoryFilter::OldBeta)
            .len(),
        1
    );
    assert_eq!(
        manifest
            .filtered_by_category(VersionCategoryFilter::OldAlpha)
            .len(),
        1
    );
    assert_eq!(
        manifest
            .filtered_by_category(VersionCategoryFilter::All)
            .len(),
        48
    );

    assert_eq!(estimate_required_java_major("1.8.9"), 8);
    assert_eq!(estimate_required_java_major("1.20.4"), 17);
    assert_eq!(estimate_required_java_major("1.21.4"), 21);
    assert_eq!(estimate_required_java_major("24w14a"), 21);

    let dir = TestTempDir::new();
    let ver_a = dir
        .path()
        .join("versions")
        .join("1.21.4")
        .join("1.21.4.jar");
    let ver_b = dir
        .path()
        .join("versions")
        .join("1.20.4")
        .join("1.20.4.jar");
    let shared_lib = dir.path().join("libraries").join("shared.jar");
    write_bytes_atomic(&ver_a, b"a").unwrap();
    write_bytes_atomic(&ver_b, b"b").unwrap();
    write_bytes_atomic(&shared_lib, b"lib").unwrap();

    delete_version_files_safely(dir.path(), "1.21.4").unwrap();
    assert!(!ver_a.exists());
    assert!(ver_b.exists());
    assert!(shared_lib.exists());

    // Refuses to delete external unmanaged runtime
    let managed = dir.path().join("managed");
    let external = dir.path().join("external").join("bin").join("javaw.exe");
    std::fs::create_dir_all(&managed).unwrap();
    write_bytes_atomic(&external, b"exe").unwrap();
    assert!(matches!(
        remove_managed_runtime(&managed, &external),
        Err(JavaRuntimeError::NotManagedRuntime(_))
    ));
}

#[test]
fn resolve_ms_client_id_rejects_placeholders_and_accepts_valid_guid() {
    use outpost_authentication::microsoft_device::AuthError;
    use outpost_launcher_core::accounts::resolve_ms_client_id_with_sources;

    let user_guid = "11111111-1111-4111-8111-111111111111";
    let env_guid = "22222222-2222-4222-8222-222222222222";
    let legacy_guid = "33333333-3333-4333-8333-333333333333";
    let compiled_guid = "44444444-4444-4444-8444-444444444444";

    // Reject all placeholders / invalid / nil GUIDs across every source
    assert_eq!(
        resolve_ms_client_id_with_sources(
            Some("YOUR_MICROSOFT_CLIENT_ID"),
            Some("PLACEHOLDER"),
            Some("00000000-0000-0000-0000-000000000000"),
            Some("YOUR_MICROSOFT_CLIENT_ID"),
        ),
        Err(AuthError::NotConfigured)
    );
    assert_eq!(
        resolve_ms_client_id_with_sources(Some("not-a-guid"), Some(""), None, Some("   ")),
        Err(AuthError::NotConfigured)
    );

    // Precedence 1: Valid user-configured overrides runtime and compiled-in
    assert_eq!(
        resolve_ms_client_id_with_sources(
            Some(user_guid),
            Some(env_guid),
            Some(legacy_guid),
            Some(compiled_guid),
        )
        .unwrap(),
        user_guid
    );

    // Precedence 2: Valid runtime OUTPOST_MS_CLIENT_ID overrides legacy and compiled-in
    assert_eq!(
        resolve_ms_client_id_with_sources(
            Some("YOUR_MICROSOFT_CLIENT_ID"),
            Some(env_guid),
            Some(legacy_guid),
            Some(compiled_guid),
        )
        .unwrap(),
        env_guid
    );

    // Precedence 3: Valid legacy OUTPOST_MS_CLIENT_ID overrides compiled-in
    assert_eq!(
        resolve_ms_client_id_with_sources(
            None,
            Some("YOUR_MICROSOFT_CLIENT_ID"),
            Some(legacy_guid),
            Some(compiled_guid),
        )
        .unwrap(),
        legacy_guid
    );

    // Precedence 4: Valid compiled-in fallback when higher sources are absent or placeholder
    assert_eq!(
        resolve_ms_client_id_with_sources(
            None,
            Some("YOUR_MICROSOFT_CLIENT_ID"),
            None,
            Some(compiled_guid),
        )
        .unwrap(),
        compiled_guid
    );

    // Compile-time placeholder is rejected when no other valid source is provided
    assert_eq!(
        resolve_ms_client_id_with_sources(None, None, None, Some("YOUR_MICROSOFT_CLIENT_ID")),
        Err(AuthError::NotConfigured)
    );

    // Official release mode: ONLY compiled-in OUTPOST_MS_CLIENT_ID is accepted;
    // user config, runtime OUTPOST_MS_CLIENT_ID, and legacy OUTPOST_MS_CLIENT_ID cannot override.
    use outpost_launcher_core::accounts::resolve_ms_client_id_for_build;
    assert_eq!(
        resolve_ms_client_id_for_build(
            true,
            Some(user_guid),
            Some(env_guid),
            Some(legacy_guid),
            Some(compiled_guid),
        )
        .unwrap(),
        compiled_guid
    );
    assert_eq!(
        resolve_ms_client_id_for_build(
            true,
            Some(user_guid),
            Some(env_guid),
            Some(legacy_guid),
            None
        ),
        Err(AuthError::NotConfigured)
    );
    assert_eq!(
        resolve_ms_client_id_for_build(
            true,
            Some(user_guid),
            Some(env_guid),
            Some(legacy_guid),
            Some("YOUR_MICROSOFT_CLIENT_ID"),
        ),
        Err(AuthError::NotConfigured)
    );
}

#[test]
fn offline_launch_eligibility_enforces_prior_verified_ownership() {
    use outpost_launcher_core::accounts::{
        evaluate_offline_launch_eligibility, LaunchAuthMode, MultiplayerCompatibility,
        OfflineLaunchEligibility,
    };

    // No prior account
    assert_eq!(
        evaluate_offline_launch_eligibility(None),
        OfflineLaunchEligibility::NotEligibleNoPriorAuth
    );

    // Account without ownership verification
    let unowned = OutpostAccountSummary {
        account_key: "k1".into(),
        username: "PlayerOne".into(),
        uuid: Uuid::new_v4(),
        owns_java_edition: false,
        expires_at_unix: 0,
    };
    assert_eq!(
        evaluate_offline_launch_eligibility(Some(&unowned)),
        OfflineLaunchEligibility::NotEligibleMissingOwnership
    );

    // Account with nil UUID or empty username
    let bad_profile = OutpostAccountSummary {
        account_key: "k2".into(),
        username: " ".into(),
        uuid: Uuid::nil(),
        owns_java_edition: true,
        expires_at_unix: 0,
    };
    assert_eq!(
        evaluate_offline_launch_eligibility(Some(&bad_profile)),
        OfflineLaunchEligibility::NotEligibleMissingCachedProfile
    );

    // Legitimately cached verified profile
    let valid_uuid = Uuid::new_v4();
    let valid = OutpostAccountSummary {
        account_key: "k3".into(),
        username: "Builder".into(),
        uuid: valid_uuid,
        owns_java_edition: true,
        expires_at_unix: 0,
    };
    assert_eq!(
        evaluate_offline_launch_eligibility(Some(&valid)),
        OfflineLaunchEligibility::EligibleFromCachedSession {
            username: "Builder".into(),
            uuid: valid_uuid,
        }
    );

    // Multiplayer compatibility strictly separates offline vs online-mode servers
    let offline_mp = MultiplayerCompatibility::for_mode(LaunchAuthMode::OfflineCachedSession);
    assert!(offline_mp.single_player);
    assert!(!offline_mp.online_mode_servers);
    assert!(offline_mp.offline_mode_servers);
    assert!(offline_mp.lan_multiplayer);

    let online_mp = MultiplayerCompatibility::for_mode(LaunchAuthMode::OnlineMicrosoft);
    assert!(online_mp.online_mode_servers);
}

#[test]
fn microsoft_provider_toggle_isolates_auth_and_defaults_disabled() {
    use outpost_authentication::provider::{AuthProviderConfig, AuthProviderStatus};
    use outpost_launcher_core::config::OutpostLauncherConfig;

    let cfg = OutpostLauncherConfig::default();
    assert!(!cfg.microsoft_auth_enabled);
    assert!(cfg.offline_mode_preferred);

    let provider_disabled = AuthProviderConfig::from_setting(false);
    assert_eq!(
        provider_disabled.microsoft_status(false),
        AuthProviderStatus::DisabledByConfig
    );
    assert!(!provider_disabled.allows_automatic_microsoft_auth(true));

    let provider_enabled = AuthProviderConfig::from_setting(true);
    assert_eq!(
        provider_enabled.microsoft_status(true),
        AuthProviderStatus::Enabled
    );
    assert!(provider_enabled.allows_automatic_microsoft_auth(true));
    assert_eq!(
        provider_enabled.microsoft_status(false),
        AuthProviderStatus::Unconfigured
    );
}

#[test]
fn offline_manifest_cache_discovery_inspection_and_safe_delete() {
    use outpost_launcher_core::minecraft::{LatestVersions, VersionKind, VersionSummary};
    use outpost_launcher_core::mojang_download::{
        delete_version_files_safely, discover_installed_versions, inspect_local_installation,
        load_cached_manifest, save_cached_manifest,
    };

    let dir = TestTempDir::new();
    let root = dir.path();

    // 1. Manifest caching roundtrip offline
    let manifest = VersionManifest {
        latest: LatestVersions {
            release: "1.21.4".into(),
            snapshot: "25w02a".into(),
        },
        versions: vec![VersionSummary {
            id: "1.21.4".into(),
            kind: VersionKind::Release,
            url: "https://piston-meta.mojang.com/v1/packages/abc/1.21.4.json".into(),
            sha1: None,
            release_time: "2024-12-03T10:12:57+00:00".into(),
        }],
    };
    save_cached_manifest(root, &manifest).expect("save manifest cache");
    let loaded = load_cached_manifest(root).expect("load manifest cache");
    assert_eq!(loaded.latest.release, "1.21.4");
    assert_eq!(loaded.versions.len(), 1);

    // 2. Write a minimal valid version JSON + client JAR
    let meta = sample_version_metadata();
    let ver_dir = root.join("versions").join("1.21.4");
    let meta_json = serde_json::to_vec(&meta).expect("serialize meta");
    write_bytes_atomic(&ver_dir.join("1.21.4.json"), &meta_json).expect("write meta json");
    write_bytes_atomic(&ver_dir.join("1.21.4.jar"), b"jar-bytes").expect("write client jar");

    // 3. Discovery finds 1.21.4 offline with its required Java major version
    let discovered = discover_installed_versions(root);
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].id, "1.21.4");
    assert!(discovered[0].has_client_jar);
    assert_eq!(discovered[0].required_java_major, Some(21));

    // 4. Inspection flags missing asset index / missing library offline
    let report = inspect_local_installation(root, "1.21.4");
    assert!(report.version_json_present);
    assert!(report.client_jar_present);
    assert!(!report.is_complete_offline());
    assert!(!report.asset_index_present);

    // 5. Safe deletion preserves shared libraries, assets, and user worlds/mods
    let shared_lib = root.join("libraries").join("example.jar");
    let shared_asset = root.join("assets").join("indexes").join("19.json");
    let user_world = root.join("saves").join("MyWorld").join("level.dat");
    let user_mod = root.join("mods").join("example.jar");
    write_bytes_atomic(&shared_lib, b"lib").unwrap();
    write_bytes_atomic(&shared_asset, b"{}").unwrap();
    write_bytes_atomic(&user_world, b"world").unwrap();
    write_bytes_atomic(&user_mod, b"mod").unwrap();

    delete_version_files_safely(root, "1.21.4").expect("safe delete");
    assert!(!ver_dir.exists());
    assert!(shared_lib.is_file());
    assert!(shared_asset.is_file());
    assert!(user_world.is_file());
    assert!(user_mod.is_file());
}

#[test]
fn java_catalogue_covers_all_supported_minecraft_majors_and_marks_installed() {
    use outpost_launcher_core::java_runtime::{build_java_catalogue, JAVA_SUPPORTED_MAJORS};

    let installed = vec![JavaRuntimeInfo {
        path: PathBuf::from(r"C:\Java\jdk-21\bin\javaw.exe"),
        major_version: 21,
        raw_version: "21.0.5".into(),
        vendor: "Eclipse Adoptium".into(),
        arch: "x86_64".into(),
        managed_by_outpost: true,
    }];

    let catalogue = build_java_catalogue(&installed);
    assert_eq!(catalogue.len(), JAVA_SUPPORTED_MAJORS.len());
    for expected in [8, 11, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25] {
        assert!(catalogue.iter().any(|e| e.major_version == expected));
    }
    assert!(
        catalogue
            .iter()
            .find(|e| e.major_version == 21)
            .unwrap()
            .installed
    );
    assert!(
        !catalogue
            .iter()
            .find(|e| e.major_version == 17)
            .unwrap()
            .installed
    );
}

#[test]
fn launch_mode_defaults_offline_and_persists_cleanly() {
    use outpost_launcher_core::config::{LaunchMode, OutpostLauncherConfig};

    let dir = TestTempDir::new();
    let cfg_path = dir.path().join("outpost_config.json");

    let mut cfg = OutpostLauncherConfig::default();
    assert_eq!(cfg.launch_mode, LaunchMode::Offline);

    cfg.launch_mode = LaunchMode::Online;
    cfg.save(&cfg_path).expect("save config");

    let (reloaded, warn) = OutpostLauncherConfig::load_or_migrate(&cfg_path, None);
    assert!(warn.is_none());
    assert_eq!(reloaded.launch_mode, LaunchMode::Online);
}

#[test]
fn java_runtime_staged_replacement_preserves_existing_on_failure() {
    use outpost_launcher_core::java_runtime::replace_managed_runtime_dir_safely;

    let dir = TestTempDir::new();
    let root = dir.path();
    let install_dir = root.join("temurin-21");
    let backup_dir = root.join(".backup-temurin-21");
    let missing_staging = root.join(".staging-missing");
    let marker = install_dir.join("marker.txt");

    write_bytes_atomic(&marker, b"working-runtime").expect("write marker");
    assert!(
        replace_managed_runtime_dir_safely(&missing_staging, &install_dir, &backup_dir).is_err()
    );
    assert_eq!(std::fs::read(&marker).unwrap(), b"working-runtime");
    assert!(!backup_dir.exists());

    // Valid staging swap replaces cleanly and removes backup
    let valid_staging = root.join(".staging-temurin-21");
    write_bytes_atomic(&valid_staging.join("marker.txt"), b"new-runtime").unwrap();
    replace_managed_runtime_dir_safely(&valid_staging, &install_dir, &backup_dir)
        .expect("swap should succeed");
    assert_eq!(std::fs::read(&marker).unwrap(), b"new-runtime");
    assert!(!valid_staging.exists());
    assert!(!backup_dir.exists());
}

#[test]
fn java_catalogue_distinguishes_managed_lts_downloads_from_detection_only() {
    use outpost_launcher_core::java_runtime::build_java_catalogue;

    let catalogue = build_java_catalogue(&[]);
    for lts in [8, 11, 17, 21, 25] {
        let entry = catalogue.iter().find(|e| e.major_version == lts).unwrap();
        assert!(entry.is_lts);
        assert!(entry.managed_download_supported);
    }
    for non_lts in [16, 18, 19, 20, 22, 23, 24] {
        let entry = catalogue
            .iter()
            .find(|e| e.major_version == non_lts)
            .unwrap();
        assert!(!entry.is_lts);
        assert!(!entry.managed_download_supported);
    }
}

#[test]
fn recover_interrupted_runtime_backups_restores_missing_install_deterministically() {
    use outpost_launcher_core::java_runtime::recover_interrupted_runtime_backups;

    let dir = TestTempDir::new();
    let root = dir.path();

    // Simulate interruption after moving temurin-21 to backup
    let old_backup = root.join(".backup-temurin-21-100");
    let new_backup = root.join(".backup-temurin-21-200");
    let exe_name = if cfg!(windows) { "javaw.exe" } else { "java" };
    write_bytes_atomic(&old_backup.join("bin").join(exe_name), b"older").unwrap();
    write_bytes_atomic(&new_backup.join("bin").join(exe_name), b"newer").unwrap();

    // Existing valid temurin-17 must NOT be overwritten by a backup
    let existing_17 = root.join("temurin-17");
    let backup_17 = root.join(".backup-temurin-17-100");
    write_bytes_atomic(&existing_17.join("bin").join(exe_name), b"active-17").unwrap();
    write_bytes_atomic(&backup_17.join("bin").join(exe_name), b"old-17").unwrap();

    let recovered = recover_interrupted_runtime_backups(root);
    assert_eq!(recovered, 1);
    assert_eq!(
        std::fs::read(root.join("temurin-21").join("bin").join(exe_name)).unwrap(),
        b"newer"
    );
    // Ambiguous older backup is preserved, not blindly deleted
    assert!(old_backup.exists());
    // Active temurin-17 untouched
    assert_eq!(
        std::fs::read(existing_17.join("bin").join(exe_name)).unwrap(),
        b"active-17"
    );
}

#[test]
fn zip_entry_path_validation_blocks_traversal_windows_paths_and_devices() {
    use outpost_launcher_core::java_runtime::validate_safe_zip_entry_path;

    for bad in [
        "../outside",
        r"..\outside",
        "root/../../outside",
        r"C:\outside\evil.dll",
        "C:relative",
        r"\\server\share\evil.exe",
        "//server/share/evil.exe",
        r"root/mixed\..\traversal",
        "root/file.txt:stream",
        "root/CON.txt",
        "root/NUL",
        "root/COM1",
        "root/LPT9.log",
    ] {
        assert!(
            validate_safe_zip_entry_path(bad).is_err(),
            "expected unsafe ZIP entry to be rejected: {bad}"
        );
    }

    assert!(validate_safe_zip_entry_path("jdk-21/bin/javaw.exe").is_ok());
}

#[test]
#[cfg(feature = "dev-offline-profiles")]
fn offline_profile_persistence_and_corrupt_recovery() {
    use outpost_launcher_core::offline_profiles::{minecraft_offline_uuid, OfflineProfileRegistry};

    let dir = TestTempDir::new();
    let path = dir.path().join("offline_profiles.json");

    let mut reg = OfflineProfileRegistry::default();
    let p1 = reg.create("AternosPlayer").unwrap();
    reg.save(&path).expect("save offline profiles");

    // Must never contain token fields in JSON
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("access_token"));
    assert!(!raw.contains("refresh_token"));
    assert!(raw.contains("AternosPlayer"));

    let (reloaded, warn) = OfflineProfileRegistry::load_or_default(&path);
    assert!(warn.is_none());
    assert_eq!(reloaded.active().unwrap().id, p1.id);
    assert_eq!(
        reloaded.active().unwrap().uuid,
        minecraft_offline_uuid("AternosPlayer")
    );

    // Corrupted JSON recovers safely to empty registry
    std::fs::write(&path, b"{not valid json").unwrap();
    let (recovered, warn) = OfflineProfileRegistry::load_or_default(&path);
    assert!(warn.is_some());
    assert!(recovered.profiles.is_empty());
}

#[test]
#[cfg(not(feature = "dev-offline-profiles"))]
fn offline_profiles_are_disabled_by_default() {
    use outpost_launcher_core::offline_profiles::{
        dev_offline_profiles_enabled, OfflineProfileError, OfflineProfileRegistry,
    };

    assert!(!dev_offline_profiles_enabled());

    let dir = TestTempDir::new();
    let path = dir.path().join("offline_profiles.json");
    // Even if a pre-existing offline_profiles.json is on disk, default builds must ignore it.
    std::fs::write(
        &path,
        r#"{"active_profile_id":"00000000-0000-0000-0000-000000000001","profiles":[{"id":"00000000-0000-0000-0000-000000000001","username":"OldUser","uuid":"00000000-0000-0000-0000-000000000001","created_at_unix":0,"last_used_unix":0}]}"#,
    )
    .unwrap();

    let (loaded, warn) = OfflineProfileRegistry::load_or_default(&path);
    assert!(warn.is_none());
    assert!(loaded.profiles.is_empty());
    assert!(loaded.active().is_none());

    let mut reg = OfflineProfileRegistry::default();
    assert_eq!(
        reg.create("TestUser"),
        Err(OfflineProfileError::DisabledInBuild)
    );
    assert_eq!(reg.save(&path), Err(OfflineProfileError::DisabledInBuild));
}

#[test]
fn offline_profile_launch_command_uses_legacy_user_type_and_offline_uuid() {
    use outpost_launcher_core::offline_profiles::minecraft_offline_uuid;

    let dir = TestTempDir::new();
    let game_dir = dir.path().join("game");
    let client_jar = dir.path().join("versions/1.21.4/1.21.4.jar");
    let lib_jar = dir.path().join("libraries/brigadier.jar");
    write_bytes_atomic(&client_jar, b"jar").unwrap();
    write_bytes_atomic(&lib_jar, b"lib").unwrap();

    let meta = sample_version_metadata();
    let paths = InstalledVersionPaths {
        root_dir: dir.path().to_path_buf(),
        version_id: "1.21.4".to_owned(),
        version_json: dir.path().join("versions/1.21.4/1.21.4.json"),
        client_jar,
        libraries_dir: dir.path().join("libraries"),
        natives_dir: dir.path().join("natives"),
        assets_dir: dir.path().join("assets"),
        classpath: vec![lib_jar],
    };
    let java21 = JavaRuntimeInfo {
        path: PathBuf::from("C:\\Java\\jdk-21\\bin\\javaw.exe"),
        major_version: 21,
        raw_version: "21.0.5".into(),
        ..Default::default()
    };

    let offline_uuid = minecraft_offline_uuid("Builder_01");
    let built = build_minecraft_jvm_command(&LaunchContext {
        meta: &meta,
        paths: &paths,
        java: &java21,
        game_dir,
        min_ram_mb: 1024,
        max_ram_mb: 4096,
        resolution: Some((1280, 720)),
        extra_jvm_args: vec![],
        username: "Builder_01".to_owned(),
        uuid: offline_uuid,
        access_token: "0".to_owned(),
        user_type: "legacy".to_owned(),
        client_id: String::new(),
    })
    .expect("offline launch command builds cleanly");

    assert!(built.args.contains(&"Builder_01".to_owned()));
    assert!(built.args.contains(&offline_uuid.simple().to_string()));
    assert!(built.args.contains(&"legacy".to_owned()));
    assert!(built.args.contains(&"0".to_owned()));
}
