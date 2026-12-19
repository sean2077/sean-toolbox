use std::{fs, path::PathBuf};

use toolbox_projects::{
    DiagnosticLevel, OpenOutcome, ProjectKind, ProjectTarget, RecentProjectProvider,
    TargetIdentityPolicy, VsCodePlatformLayout, VsCodeRecentProvider, build_launch_request,
    discover_vscode, parse_recent_value, parse_recent_value_with_policy, search_projects,
    target_key_with_policy,
};
use url::Url;

#[test]
fn provider_reads_database_without_changing_its_contents() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let app = directory.path().join("code");
    fs::create_dir_all(app.join("resources/app")).unwrap();
    fs::write(app.join("code"), b"").unwrap();
    fs::write(app.join("resources/app/product.json"), r#"{"applicationName":"code","nameShort":"Code","version":"1.0.0","sharedDataFolderName":".vscode"}"#).unwrap();
    let database = home.join(".vscode/sharedStorage/state.vscdb");
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    let folder_uri = Url::from_directory_path(directory.path().join("project")).unwrap();
    let recent_value =
        serde_json::json!({"entries": [{"folderUri": folder_uri.as_str()}]}).to_string();
    {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch("CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT);")
            .unwrap();
        connection
            .execute(
                "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
                [toolbox_projects::RECENT_KEY, recent_value.as_str()],
            )
            .unwrap();
    }
    let before = fs::read(&database).unwrap();
    let provider = VsCodeRecentProvider {
        environment: VsCodePlatformLayout::linux(
            home.clone(),
            home.join(".config"),
            home.join(".local/share"),
            vec![app],
            vec![],
        ),
        override_path: None,
    };
    let report = provider.discover();
    assert_eq!(report.value.len(), 1);
    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.level == DiagnosticLevel::Info)
    );
    assert_eq!(fs::read(&database).unwrap(), before);
}

#[test]
fn windows_override_resolves_code_cmd_to_real_exe_or_rejects_it() {
    let directory = tempfile::tempdir().unwrap();
    let app = directory.path().join("app");
    fs::create_dir_all(app.join("bin")).unwrap();
    fs::create_dir_all(app.join("resources/app")).unwrap();
    let script = app.join("bin/code.cmd");
    fs::write(&script, b"@echo off").unwrap();
    fs::write(app.join("resources/app/product.json"), r#"{"applicationName":"code","nameShort":"Code","version":"1.0.0","sharedDataFolderName":".vscode"}"#).unwrap();
    let layout = VsCodePlatformLayout::windows(
        directory.path().to_owned(),
        directory.path().to_owned(),
        directory.path().to_owned(),
        vec![],
        vec![],
    );
    let error = discover_vscode(&layout, Some(&script)).unwrap_err();
    assert!(error.to_string().contains("batch scripts"));
    let executable = app.join("Code.exe");
    fs::write(&executable, b"").unwrap();
    assert_eq!(
        discover_vscode(&layout, Some(&script)).unwrap().code_exe,
        executable
    );
}

#[test]
fn remote_uri_with_shell_punctuation_remains_one_argument() {
    let projects = parse_recent_value(r#"{"entries":[{"workspace":{"configPath":"vscode-remote://ssh-remote+dev/work/team%20%26%20project.code-workspace"}}]}"#).unwrap();
    assert_eq!(projects[0].kind, ProjectKind::Workspace);
    let ProjectTarget::Uri(uri) = &projects[0].target else {
        panic!("remote target lost");
    };
    let request = build_launch_request(PathBuf::from("Code.exe"), &projects[0], &[]).unwrap();
    assert_eq!(request.args.len(), 3);
    assert_eq!(request.args[1], "--file-uri");
    assert_eq!(request.args[2], uri.as_str());
}

#[test]
fn ignores_unrelated_url_schemes_and_preserves_target_identity_when_label_changes() {
    let directory = tempfile::tempdir().unwrap();
    let folder_uri = Url::from_directory_path(directory.path().join("project")).unwrap();
    let first = parse_recent_value(
        &serde_json::json!({"entries": [
            {"folderUri": "https://example.com"},
            {"folderUri": folder_uri.as_str(), "label": "Old name"}
        ]})
        .to_string(),
    )
    .unwrap();
    let second = parse_recent_value(
        &serde_json::json!({"entries": [{"folderUri": folder_uri.as_str(), "label": "New name"}]})
            .to_string(),
    )
    .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id, second[0].id);
    assert_ne!(first[0].name, second[0].name);
}

#[test]
fn uri_components_preserve_project_names_with_reserved_characters() {
    let directory = tempfile::tempdir().unwrap();
    let first_path = directory.path().join("C# notes%2F25");
    let second_path = directory.path().join("C# drafts%2F25");
    let component = |path: &std::path::Path| {
        serde_json::json!({"folderUri": {
            "scheme": "file",
            "path": path.to_string_lossy().replace('\\', "/")
        }})
    };
    let projects = parse_recent_value(
        &serde_json::json!({"entries": [component(&first_path), component(&second_path)]})
            .to_string(),
    )
    .unwrap();
    assert_eq!(projects.len(), 2, "distinct names must not collapse at '#'");
    assert_eq!(
        projects[0].target,
        ProjectTarget::LocalPath(first_path.clone())
    );
    assert_eq!(projects[1].target, ProjectTarget::LocalPath(second_path));
    assert_eq!(projects[0].name, "C# notes%2F25");
    let expected_uri = Url::from_directory_path(&first_path).unwrap();
    let request = build_launch_request(PathBuf::from("code"), &projects[0], &[]).unwrap();
    assert_eq!(request.args[2], expected_uri.as_str());

    let string_form = parse_recent_value(
        &serde_json::json!({"entries": [{"folderUri": expected_uri.as_str()}]}).to_string(),
    )
    .unwrap();
    assert_eq!(projects[0].id, string_form[0].id);
}

#[test]
fn remote_names_are_readable_without_changing_the_launch_uri() {
    let projects = parse_recent_value(
        &serde_json::json!({"entries": [{"folderUri": {
            "scheme": "vscode-remote",
            "authority": "ssh-remote+dev",
            "path": "/work/项目 + C#%2F?",
            "query": "window=1",
            "fragment": "recent"
        }}]})
        .to_string(),
    )
    .unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "项目 + C#%2F?");
    let uri =
        "vscode-remote://ssh-remote+dev/work/%E9%A1%B9%E7%9B%AE%20+%20C%23%252F%3F?window=1#recent";
    assert_eq!(projects[0].target, ProjectTarget::Uri(uri.into()));
    let request = build_launch_request(PathBuf::from("code"), &projects[0], &[]).unwrap();
    assert_eq!(request.args[2], uri);
}

#[cfg(unix)]
#[test]
fn uri_component_backslashes_are_literal_unix_filename_characters() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project\\notes");
    let projects = parse_recent_value(
        &serde_json::json!({"entries": [{"folderUri": {
            "scheme": "file",
            "path": path.to_string_lossy()
        }}]})
        .to_string(),
    )
    .unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].target, ProjectTarget::LocalPath(path));
    assert_eq!(projects[0].name, "project\\notes");
}

#[test]
fn root_and_remote_trailing_slash_folders_remain_searchable() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().ancestors().last().unwrap();
    let root_uri = Url::from_directory_path(root).unwrap();
    let projects = parse_recent_value(
        &serde_json::json!({"entries": [
            {"folderUri": root_uri.as_str()},
            {"folderUri": "vscode-remote://ssh-remote+dev/"},
            {"folderUri": "vscode-remote://ssh-remote+dev/work/team%20project/"}
        ]})
        .to_string(),
    )
    .unwrap();
    assert_eq!(projects.len(), 3);
    assert_eq!(projects[0].name, root.to_string_lossy());
    assert_eq!(projects[1].name, "ssh-remote+dev");
    assert_eq!(projects[2].name, "team project");
    assert_eq!(
        toolbox_projects::search_projects(&projects, "team project").len(),
        1
    );
}

#[test]
fn provider_reads_wal_mode_database_and_falls_back_from_corrupt_or_empty_primary() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let config = home.join(".config");
    let app = directory.path().join("code");
    fs::create_dir_all(app.join("resources/app")).unwrap();
    fs::write(app.join("code"), b"").unwrap();
    fs::write(
        app.join("resources/app/product.json"),
        r#"{"applicationName":"code","nameShort":"Code","version":"1.99.0","sharedDataFolderName":".vscode-shared"}"#,
    )
    .unwrap();

    // Candidate 0 is corrupt; candidate 1 is a live WAL-mode database.
    let shared_db = home.join(".vscode-shared/sharedStorage/state.vscdb");
    fs::create_dir_all(shared_db.parent().unwrap()).unwrap();
    fs::write(&shared_db, b"corrupted primary").unwrap();

    let legacy_db = config.join("Code/User/globalStorage/state.vscdb");
    fs::create_dir_all(legacy_db.parent().unwrap()).unwrap();
    let folder_uri = Url::from_directory_path(directory.path().join("wal-project")).unwrap();
    let recent_value =
        serde_json::json!({"entries": [{"folderUri": folder_uri.as_str()}]}).to_string();
    let writer = rusqlite::Connection::open(&legacy_db).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT);",
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            [toolbox_projects::RECENT_KEY, recent_value.as_str()],
        )
        .unwrap();

    let provider = VsCodeRecentProvider {
        environment: VsCodePlatformLayout::linux(
            home.clone(),
            config.clone(),
            home.join(".local/share"),
            vec![app.clone()],
            vec![],
        ),
        override_path: None,
    };
    let report = provider.discover();
    assert_eq!(report.value.len(), 1);
    assert_eq!(report.value[0].name, "wal-project");

    // Candidate 0 with empty entries (`[]`) also falls back to candidate 1.
    fs::remove_file(&shared_db).unwrap();
    {
        let conn = rusqlite::Connection::open(&shared_db).unwrap();
        conn.execute_batch("CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT);")
            .unwrap();
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            [toolbox_projects::RECENT_KEY, r#"{"entries":[]}"#],
        )
        .unwrap();
    }
    let report = provider.discover();
    assert_eq!(report.value.len(), 1);
    assert_eq!(report.value[0].name, "wal-project");

    // Candidate 0 without ItemTable (freshly initialized empty SQLite) also falls back cleanly.
    fs::remove_file(&shared_db).unwrap();
    {
        let _conn = rusqlite::Connection::open(&shared_db).unwrap();
    }
    let report = provider.discover();
    assert_eq!(report.value.len(), 1);
    assert_eq!(report.value[0].name, "wal-project");
    drop(writer);
}

#[test]
fn discovers_older_vscode_product_json_without_shared_data_folder_name() {
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("home");
    let config = home.join(".config");
    let app = directory.path().join("code");
    fs::create_dir_all(app.join("resources/app")).unwrap();
    fs::write(app.join("code"), b"").unwrap();
    // Pre-sharedStorage VS Code product.json had no `sharedDataFolderName`.
    fs::write(
        app.join("resources/app/product.json"),
        r#"{"applicationName":"code","nameShort":"Code","version":"1.95.0","dataFolderName":".vscode"}"#,
    )
    .unwrap();
    let storage = config.join("Code/User/globalStorage/storage.json");
    fs::create_dir_all(storage.parent().unwrap()).unwrap();
    let folder_uri = Url::from_directory_path(directory.path().join("legacy-proj")).unwrap();
    fs::write(
        &storage,
        serde_json::json!({"openedPathsList": {"entries": [{"folderUri": folder_uri.as_str()}]}})
            .to_string(),
    )
    .unwrap();

    let layout = VsCodePlatformLayout::linux(
        home.clone(),
        config,
        home.join(".local/share"),
        vec![app],
        vec![],
    );
    let installation = discover_vscode(&layout, None).unwrap();
    assert!(installation.shared_data_folder_name.is_empty());

    let provider = VsCodeRecentProvider {
        environment: layout,
        override_path: None,
    };
    let report = provider.discover();
    assert_eq!(report.value.len(), 1);
    assert_eq!(report.value[0].name, "legacy-proj");
}

#[test]
fn windows_unc_and_wsl_file_urls_and_remote_authority_spaces_are_preserved() {
    let json = serde_json::json!({
        "entries": [
            {"folderUri": "file://fileserver/team/repo"},
            {"folderUri": "file://wsl.localhost/Ubuntu-24.04/home/sean/app"},
            {"folderUri": {
                "scheme": "vscode-remote",
                "authority": "wsl+Ubuntu 22.04",
                "path": "/home/sean/my project"
            }},
            {"folderUri": {
                "scheme": "vscode-remote",
                "authority": "wsl+My:Distro",
                "path": "/home/sean/colon-distro"
            }},
            {"folderUri": {
                "scheme": "vscode-remote",
                "authority": "dev-container+[foo]@host",
                "path": "/workspaces/bracket-app"
            }},
            {"folderUri": "vscode-vfs://github/sean2077/sean-toolbox"}
        ]
    })
    .to_string();
    let projects =
        parse_recent_value_with_policy(&json, TargetIdentityPolicy::CaseInsensitiveAscii).unwrap();
    assert_eq!(projects.len(), 6);
    assert_eq!(
        projects[0].target,
        ProjectTarget::LocalPath(PathBuf::from(r"\\fileserver\team\repo"))
    );
    assert_eq!(
        projects[1].target,
        ProjectTarget::LocalPath(PathBuf::from(r"\\wsl.localhost\Ubuntu-24.04\home\sean\app"))
    );
    assert_eq!(projects[2].name, "my project");
    assert!(matches!(&projects[2].target, ProjectTarget::Uri(u) if u.contains("Ubuntu%2022.04")));
    assert_eq!(projects[3].name, "colon-distro");
    assert!(matches!(&projects[3].target, ProjectTarget::Uri(u) if u.contains("My%3ADistro")));
    assert_eq!(projects[4].name, "bracket-app");
    assert!(matches!(&projects[4].target, ProjectTarget::Uri(u) if u.contains("%5Bfoo%5D%40host")));
    assert_eq!(projects[5].name, "sean-toolbox");
    let vfs_request = build_launch_request(PathBuf::from("code"), &projects[5], &[]).unwrap();
    assert_eq!(
        vfs_request.args[2],
        "vscode-vfs://github/sean2077/sean-toolbox"
    );
}

#[test]
fn remote_uri_percent_encoding_deduplicates_and_matches_open_windows() {
    let json = serde_json::json!({
        "entries": [
            {"folderUri": "vscode-remote://ssh-remote%2Bdev/work/%E5%89%8D%E7%AB%AF/api/"},
            {"folderUri": {
                "scheme": "vscode-remote",
                "authority": "ssh-remote+dev",
                "path": "/work/前端/api"
            }}
        ]
    })
    .to_string();
    let projects = parse_recent_value(&json).unwrap();
    assert_eq!(
        projects.len(),
        1,
        "%2B and + remote authorities must deduplicate"
    );
    // Decoded detail allows searching non-ASCII parent segments while keeping raw launch URI.
    assert!(projects[0].detail.contains("前端"));
    assert_eq!(search_projects(&projects, "前端").len(), 1);
    assert_eq!(search_projects(&projects, "ssh api").len(), 1);

    let open_targets = vec!["vscode-remote://ssh-remote+dev/work/%e5%89%8d%e7%ab%af/api".into()];
    let request = build_launch_request(PathBuf::from("code"), &projects[0], &open_targets).unwrap();
    assert_eq!(request.outcome, OpenOutcome::Focused);
}

#[test]
fn unix_backslash_paths_remain_distinct_from_nested_directories() {
    let slash_path = ProjectTarget::LocalPath(PathBuf::from("/work/a/b"));
    let backslash_path = ProjectTarget::LocalPath(PathBuf::from(r"/work/a\b"));
    assert_ne!(
        target_key_with_policy(&slash_path, TargetIdentityPolicy::CaseSensitive),
        target_key_with_policy(&backslash_path, TargetIdentityPolicy::CaseSensitive),
    );
    assert_eq!(
        target_key_with_policy(&slash_path, TargetIdentityPolicy::CaseInsensitiveAscii),
        target_key_with_policy(&backslash_path, TargetIdentityPolicy::CaseInsensitiveAscii),
    );
    #[cfg(unix)]
    {
        let projects = parse_recent_value_with_policy(
            &serde_json::json!({
                "entries": [
                    {"folderUri": {"scheme": "file", "path": "/work/a/b"}},
                    {"folderUri": {"scheme": "file", "path": r"/work/a\b"}}
                ]
            })
            .to_string(),
            TargetIdentityPolicy::CaseSensitive,
        )
        .unwrap();
        assert_eq!(
            toolbox_projects::deduplicate_with_policy(
                projects,
                TargetIdentityPolicy::CaseSensitive
            )
            .len(),
            2
        );
    }
}
