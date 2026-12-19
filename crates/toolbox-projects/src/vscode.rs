use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, ErrorCode, OpenFlags, types::ValueRef};
use serde_json::Value;
use url::Url;

use crate::{
    DiagnosticLevel, ProjectId, ProjectKind, ProjectTarget, ProviderDiagnostic, ProviderId,
    ProviderReport, RecentProject, RecentProjectProvider, TargetIdentityPolicy,
    deduplicate_with_policy, target_key_with_policy,
};

pub const RECENT_KEY: &str = "history.recentlyOpenedPathsList";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformKind {
    Windows,
    Linux,
    MacOs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VsCodePlatformLayout {
    platform: PlatformKind,
    home: PathBuf,
    config_root: PathBuf,
    data_root: PathBuf,
    application_roots: Vec<PathBuf>,
    executable_path: Vec<PathBuf>,
}

pub type DiscoveryEnvironment = VsCodePlatformLayout;

impl VsCodePlatformLayout {
    pub fn current() -> Self {
        let path = env::var_os("PATH")
            .map(|value| env::split_paths(&value).collect())
            .unwrap_or_default();

        #[cfg(target_os = "windows")]
        {
            let value = |name: &str| non_empty_env_path(name).unwrap_or_default();
            let home = value("USERPROFILE");
            let roaming_data = value("APPDATA");
            let local_data = value("LOCALAPPDATA");
            let mut application_roots = Vec::new();
            for (root, suffix) in [
                (&local_data, "Programs/Microsoft VS Code"),
                (&value("ProgramFiles"), "Microsoft VS Code"),
                (&value("ProgramFiles(x86)"), "Microsoft VS Code"),
            ] {
                if !root.as_os_str().is_empty() {
                    application_roots.push(root.join(suffix));
                }
            }
            return Self::windows(home, roaming_data, local_data, application_roots, path);
        }

        #[cfg(target_os = "linux")]
        {
            let home = non_empty_env_path("HOME").unwrap_or_default();
            let config_root = resolve_xdg_root(env::var_os("XDG_CONFIG_HOME"), &home, ".config");
            let data_root = resolve_xdg_root(env::var_os("XDG_DATA_HOME"), &home, ".local/share");
            let mut application_roots = vec![
                PathBuf::from("/usr/share/code"),
                PathBuf::from("/usr/lib/code"),
                PathBuf::from("/opt/visual-studio-code"),
            ];
            if !data_root.as_os_str().is_empty() {
                application_roots.push(data_root.join("code"));
            }
            if !home.as_os_str().is_empty() {
                application_roots.push(home.join("snap/code/current/usr/share/code"));
            }
            return Self::linux(home, config_root, data_root, application_roots, path);
        }

        #[cfg(target_os = "macos")]
        {
            let home = non_empty_env_path("HOME").unwrap_or_default();
            let application_support = if home.as_os_str().is_empty() {
                PathBuf::new()
            } else {
                home.join("Library/Application Support")
            };
            let mut application_roots = vec![PathBuf::from("/Applications/Visual Studio Code.app")];
            if !home.as_os_str().is_empty() {
                application_roots.push(home.join("Applications/Visual Studio Code.app"));
            }
            return Self::macos(home, application_support, application_roots, path);
        }

        #[allow(unreachable_code)]
        Self::linux(
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            Vec::new(),
            path,
        )
    }

    pub fn windows(
        home: PathBuf,
        roaming_data: PathBuf,
        local_data: PathBuf,
        application_roots: Vec<PathBuf>,
        executable_path: Vec<PathBuf>,
    ) -> Self {
        Self {
            platform: PlatformKind::Windows,
            home,
            config_root: roaming_data,
            data_root: local_data,
            application_roots,
            executable_path,
        }
    }

    pub fn linux(
        home: PathBuf,
        config_root: PathBuf,
        data_root: PathBuf,
        application_roots: Vec<PathBuf>,
        executable_path: Vec<PathBuf>,
    ) -> Self {
        Self {
            platform: PlatformKind::Linux,
            home,
            config_root,
            data_root,
            application_roots,
            executable_path,
        }
    }

    pub fn macos(
        home: PathBuf,
        application_support: PathBuf,
        application_roots: Vec<PathBuf>,
        executable_path: Vec<PathBuf>,
    ) -> Self {
        Self {
            platform: PlatformKind::MacOs,
            home,
            config_root: application_support.clone(),
            data_root: application_support,
            application_roots,
            executable_path,
        }
    }

    pub const fn platform(&self) -> PlatformKind {
        self.platform
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn config_root(&self) -> &Path {
        &self.config_root
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub const fn target_identity_policy(&self) -> TargetIdentityPolicy {
        match self.platform {
            PlatformKind::Windows => TargetIdentityPolicy::CaseInsensitiveAscii,
            PlatformKind::Linux | PlatformKind::MacOs => TargetIdentityPolicy::CaseSensitive,
        }
    }

    fn executable_candidates(&self) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for directory in &self.executable_path {
            match self.platform {
                PlatformKind::Windows => {
                    candidates.push(directory.join("Code.exe"));
                    candidates.push(directory.join("code.exe"));
                    if directory
                        .file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
                        && let Some(parent) = directory.parent()
                    {
                        candidates.push(parent.join("Code.exe"));
                    }
                }
                PlatformKind::Linux | PlatformKind::MacOs => {
                    candidates.push(directory.join("code"));
                }
            }
        }
        for root in &self.application_roots {
            match self.platform {
                PlatformKind::Windows => candidates.push(root.join("Code.exe")),
                PlatformKind::Linux => {
                    candidates.push(root.join("code"));
                    candidates.push(root.join("bin/code"));
                }
                PlatformKind::MacOs => {
                    candidates.push(root.join("Contents/Resources/app/bin/code"));
                }
            }
        }
        unique_paths(candidates, self.target_identity_policy())
    }

    fn normalize_executable_candidate(&self, path: &Path) -> PathBuf {
        if path.is_dir() {
            return match self.platform {
                PlatformKind::Windows => path.join("Code.exe"),
                PlatformKind::Linux => {
                    let direct = path.join("code");
                    if direct.is_file() {
                        direct
                    } else {
                        path.join("bin/code")
                    }
                }
                PlatformKind::MacOs => {
                    if path.extension().is_some_and(|extension| extension == "app") {
                        path.join("Contents/Resources/app/bin/code")
                    } else {
                        path.join("code")
                    }
                }
            };
        }
        if self.platform == PlatformKind::Windows
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("code.cmd"))
            && path
                .parent()
                .and_then(Path::parent)
                .is_some_and(|parent| parent.join("Code.exe").is_file())
        {
            return path.parent().unwrap().parent().unwrap().join("Code.exe");
        }
        path.to_owned()
    }

    fn product_candidates(&self, executable: &Path) -> Vec<PathBuf> {
        let mut products = Vec::new();
        let mut executable_forms = vec![executable.to_owned()];
        if let Ok(canonical) = fs::canonicalize(executable) {
            executable_forms.push(canonical);
        }
        for executable in executable_forms {
            let Some(directory) = executable.parent() else {
                continue;
            };
            match self.platform {
                PlatformKind::Windows => {
                    products.push(directory.join("resources/app/product.json"));
                    products.extend(versioned_product_candidates(directory));
                }
                PlatformKind::Linux => {
                    products.push(directory.join("resources/app/product.json"));
                    if let Some(parent) = directory.parent() {
                        products.push(parent.join("resources/app/product.json"));
                    }
                }
                PlatformKind::MacOs => {
                    if let Some(app) = directory.parent() {
                        products.push(app.join("product.json"));
                    }
                }
            }
        }
        unique_paths(products, self.target_identity_policy())
    }

    fn legacy_storage_roots(&self, name_short: &str) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if !self.config_root.as_os_str().is_empty() {
            roots.push(self.config_root.join(name_short));
        }
        if self.platform == PlatformKind::Linux && !self.home.as_os_str().is_empty() {
            roots.push(self.home.join("snap/code/current/.config").join(name_short));
            roots.push(
                self.home
                    .join(".var/app/com.visualstudio.code/config")
                    .join(name_short),
            );
        }
        unique_paths(roots, self.target_identity_policy())
    }
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Per the XDG Base Directory Specification, empty or relative `XDG_*` values
/// must be ignored and fall back to `$HOME/<fallback>`.
#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) fn resolve_xdg_root(
    xdg_value: Option<std::ffi::OsString>,
    home: &Path,
    fallback: &str,
) -> PathBuf {
    if let Some(value) = xdg_value
        && !value.is_empty()
    {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return path;
        }
    }
    if home.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        home.join(fallback)
    }
}

/// Trim and expand leading `~`, `%NAME%`, and `${NAME}` in a user-supplied
/// `vscode_path` override in a single pass.
pub(crate) fn expand_override_path(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string_lossy().into_owned());
    let expanded = expand_override_with(trimmed, home.as_deref(), |key| env::var(key).ok());
    (!expanded.trim().is_empty()).then(|| PathBuf::from(expanded))
}

fn expand_override_with(
    value: &str,
    home: Option<&str>,
    lookup: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(value.len());
    let rest = if (value == "~" || value.starts_with("~/") || value.starts_with("~\\"))
        && let Some(home) = home
    {
        out.push_str(home);
        &value[1..]
    } else {
        value
    };
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(rel_end) = rest[i + 1..].find('%')
        {
            let key = &rest[i + 1..i + 1 + rel_end];
            if !key.is_empty()
                && !key.contains(['/', '\\', '\0'])
                && let Some(resolved) = lookup(key)
            {
                out.push_str(&resolved);
                i += rel_end + 2;
                continue;
            }
        } else if bytes[i] == b'$'
            && bytes.get(i + 1) == Some(&b'{')
            && let Some(rel_end) = rest[i + 2..].find('}')
        {
            let key = &rest[i + 2..i + 2 + rel_end];
            if !key.is_empty()
                && !key.contains(['{', '$', '/', '\\', '\0'])
                && let Some(resolved) = lookup(key)
            {
                out.push_str(&resolved);
                i += rel_end + 3;
                continue;
            }
        }
        let ch = rest[i..].chars().next().expect("valid UTF-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn versioned_product_candidates(directory: &Path) -> Vec<PathBuf> {
    let mut products = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let product = entry.path().join("resources/app/product.json");
            product.is_file().then(|| {
                let modified = entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .ok();
                (modified, product)
            })
        })
        .collect::<Vec<_>>();
    products.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    products.into_iter().map(|(_, product)| product).collect()
}

fn unique_paths(paths: Vec<PathBuf>, identity_policy: TargetIdentityPolicy) -> Vec<PathBuf> {
    let mut seen = HashSet::with_capacity(paths.len());
    paths
        .into_iter()
        .filter(|path| seen.insert(path_key(path, identity_policy)))
        .collect()
}

fn path_key(path: &Path, identity_policy: TargetIdentityPolicy) -> String {
    let mut value = path.to_string_lossy().replace('\\', "/");
    if matches!(identity_policy, TargetIdentityPolicy::CaseInsensitiveAscii) {
        value.make_ascii_lowercase();
    }
    value
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VsCodeInstallation {
    pub code_exe: PathBuf,
    pub product_json: PathBuf,
    pub version: String,
    pub name_short: String,
    pub shared_data_folder_name: String,
}

#[derive(Debug, thiserror::Error)]
pub enum VsCodeError {
    #[error("VS Code stable installation was not found")]
    NotFound,
    #[error("invalid VS Code product metadata: {0}")]
    InvalidProduct(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum RecentFormatError {
    #[error("recent value is invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("recent value has an unsupported root shape")]
    UnsupportedRoot,
}

pub fn discover_vscode(
    environment: &VsCodePlatformLayout,
    override_path: Option<&Path>,
) -> Result<VsCodeInstallation, VsCodeError> {
    if let Some(override_path) = override_path {
        let executable = environment.normalize_executable_candidate(override_path);
        return installation_from_executable(environment, &executable);
    }

    let mut seen = HashSet::new();
    for candidate in environment.executable_candidates() {
        let key = path_key(&candidate, environment.target_identity_policy());
        if !seen.insert(key) || !candidate.is_file() {
            continue;
        }
        if let Ok(installation) = installation_from_executable(environment, &candidate) {
            return Ok(installation);
        }
    }
    Err(VsCodeError::NotFound)
}

pub fn database_candidates(
    installation: &VsCodeInstallation,
    environment: &VsCodePlatformLayout,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if !environment.home.as_os_str().is_empty() && !installation.shared_data_folder_name.is_empty()
    {
        candidates.push(
            environment
                .home
                .join(&installation.shared_data_folder_name)
                .join("sharedStorage/state.vscdb"),
        );
    }
    candidates.extend(
        environment
            .legacy_storage_roots(&installation.name_short)
            .into_iter()
            .map(|root| root.join("User/globalStorage/state.vscdb")),
    );
    unique_paths(candidates, environment.target_identity_policy())
}

/// Order `storage.json` candidates so the root matching `installation.code_exe`
/// (Snap/Flatpak/native) comes first.
pub(crate) fn prioritized_window_state_candidates(
    installation: &VsCodeInstallation,
    environment: &VsCodePlatformLayout,
) -> Vec<PathBuf> {
    let mut candidates = window_state_candidates(installation, environment);
    if environment.platform == PlatformKind::Linux && candidates.len() > 1 {
        let exe = fs::canonicalize(&installation.code_exe)
            .unwrap_or_else(|_| installation.code_exe.clone());
        let exe_str = exe.to_string_lossy();
        let preferred_fragment = if exe_str.contains("/snap/code/") {
            Some("/snap/code/")
        } else if exe_str.contains("com.visualstudio.code") {
            Some("com.visualstudio.code")
        } else {
            None
        };
        if let Some(fragment) = preferred_fragment
            && let Some(pos) = candidates
                .iter()
                .position(|path| path.to_string_lossy().contains(fragment))
        {
            let preferred = candidates.remove(pos);
            candidates.insert(0, preferred);
        }
    }
    candidates
}

pub fn window_state_candidates(
    installation: &VsCodeInstallation,
    environment: &VsCodePlatformLayout,
) -> Vec<PathBuf> {
    unique_paths(
        environment
            .legacy_storage_roots(&installation.name_short)
            .into_iter()
            .map(|root| root.join("User/globalStorage/storage.json"))
            .collect(),
        environment.target_identity_policy(),
    )
}

pub fn parse_recent_value(value: &str) -> Result<Vec<RecentProject>, RecentFormatError> {
    parse_recent_value_with_policy(value, TargetIdentityPolicy::current())
}

pub fn parse_recent_value_with_policy(
    value: &str,
    policy: TargetIdentityPolicy,
) -> Result<Vec<RecentProject>, RecentFormatError> {
    let parsed: Value = serde_json::from_str(value)?;
    let entries = match &parsed {
        Value::Object(object) => object
            .get("entries")
            .and_then(Value::as_array)
            .ok_or(RecentFormatError::UnsupportedRoot)?,
        Value::Array(entries) => entries,
        _ => return Err(RecentFormatError::UnsupportedRoot),
    };

    let projects = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| recent_project(entry, index as u32, policy))
        .collect();
    Ok(deduplicate_with_policy(projects, policy))
}

pub struct VsCodeRecentProvider {
    pub environment: DiscoveryEnvironment,
    pub override_path: Option<PathBuf>,
}

impl RecentProjectProvider for VsCodeRecentProvider {
    fn discover(&self) -> ProviderReport<Vec<RecentProject>> {
        let installation = match discover_vscode(&self.environment, self.override_path.as_deref()) {
            Ok(installation) => installation,
            Err(error) => {
                return ProviderReport {
                    value: Vec::new(),
                    diagnostics: vec![ProviderDiagnostic {
                        level: DiagnosticLevel::Error,
                        code: "vscode_not_found",
                        message: error.to_string(),
                    }],
                };
            }
        };
        let candidates = database_candidates(&installation, &self.environment);
        let policy = self.environment.target_identity_policy();
        let mut diagnostics = Vec::new();
        let mut saw_empty_valid = false;
        for database in &candidates {
            if !database.is_file() {
                continue;
            }
            match read_recent_value(database) {
                Ok(Some(value)) => match parse_recent_value_with_policy(&value, policy) {
                    Ok(projects) if !projects.is_empty() => {
                        diagnostics.push(ProviderDiagnostic {
                            level: DiagnosticLevel::Info,
                            code: "vscode_recent_loaded",
                            message: format!(
                                "loaded {} projects from db#{}",
                                projects.len(),
                                path_fingerprint(database)
                            ),
                        });
                        return ProviderReport {
                            value: projects,
                            diagnostics,
                        };
                    }
                    Ok(_) => {
                        // Continue checking fallback databases (e.g. legacy
                        // User/globalStorage/state.vscdb) when an earlier DB
                        // has an empty entries list.
                        saw_empty_valid = true;
                        diagnostics.push(ProviderDiagnostic {
                            level: DiagnosticLevel::Info,
                            code: "vscode_recent_empty",
                            message: format!(
                                "db#{} has no recent entries",
                                path_fingerprint(database)
                            ),
                        });
                    }
                    Err(error) => {
                        diagnostics.push(ProviderDiagnostic {
                            level: DiagnosticLevel::Error,
                            code: "vscode_recent_format_changed",
                            message: format!("db#{}: {error}", path_fingerprint(database)),
                        });
                    }
                },
                Ok(None) => diagnostics.push(ProviderDiagnostic {
                    level: DiagnosticLevel::Info,
                    code: "vscode_recent_key_missing",
                    message: format!("db#{} has no recent key", path_fingerprint(database)),
                }),
                Err(error) => {
                    diagnostics.push(ProviderDiagnostic {
                        level: DiagnosticLevel::Error,
                        code: "vscode_database_read_failed",
                        message: format!("db#{}: {error}", path_fingerprint(database)),
                    });
                }
            }
        }
        // Fallback to legacy `storage.json` (`openedPathsList`) if no SQLite DB
        // produced projects.
        for storage in prioritized_window_state_candidates(&installation, &self.environment) {
            if !storage.is_file() {
                continue;
            }
            if let Some(projects) = read_legacy_storage_recent(&storage, policy)
                && !projects.is_empty()
            {
                diagnostics.push(ProviderDiagnostic {
                    level: DiagnosticLevel::Info,
                    code: "vscode_recent_loaded_storage_json",
                    message: format!(
                        "loaded {} projects from storage#{}",
                        projects.len(),
                        path_fingerprint(&storage)
                    ),
                });
                return ProviderReport {
                    value: projects,
                    diagnostics,
                };
            }
        }
        if diagnostics.is_empty() && !saw_empty_valid {
            diagnostics.push(ProviderDiagnostic {
                level: DiagnosticLevel::Warning,
                code: "vscode_database_not_found",
                message: "no VS Code recent database was found".to_owned(),
            });
        }
        ProviderReport {
            value: Vec::new(),
            diagnostics,
        }
    }
}

fn installation_from_executable(
    layout: &VsCodePlatformLayout,
    executable: &Path,
) -> Result<VsCodeInstallation, VsCodeError> {
    if !executable.is_file() {
        return Err(VsCodeError::NotFound);
    }
    if layout.platform == PlatformKind::Windows
        && !executable
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Err(VsCodeError::InvalidProduct(
            "choose Code.exe; Windows batch scripts are not launched".to_owned(),
        ));
    }
    for product_json in layout.product_candidates(executable) {
        if !product_json.is_file() {
            continue;
        }
        let value: Value = serde_json::from_slice(&fs::read(&product_json)?)?;
        let application_name = value
            .get("applicationName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if application_name != "code" {
            continue;
        }
        let required = |name: &str| {
            value
                .get(name)
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| VsCodeError::InvalidProduct(format!("missing {name}")))
        };
        return Ok(VsCodeInstallation {
            code_exe: executable.to_owned(),
            product_json,
            version: required("version")?,
            name_short: required("nameShort")?,
            // Older VS Code Stable builds predate `sharedDataFolderName` and
            // store history solely under `User/globalStorage/state.vscdb`.
            shared_data_folder_name: value
                .get("sharedDataFolderName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        });
    }
    Err(VsCodeError::InvalidProduct(
        "stable product.json was not found for the executable".to_owned(),
    ))
}

fn read_recent_value(database: &Path) -> Result<Option<String>, String> {
    let mut last_error = None;
    for attempt in 0..3 {
        match read_recent_value_once(database) {
            Ok(value) => return Ok(value),
            Err(error) if is_busy_error(&error) && attempt < 2 => {
                last_error = Some(error.to_string());
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(last_error.unwrap_or_else(|| "database is locked".to_owned()))
}

fn is_busy_error(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

fn read_recent_value_once(database: &Path) -> Result<Option<String>, rusqlite::Error> {
    let connection = Connection::open_with_flags(
        database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Live VS Code opens `state.vscdb` in WAL mode; checkpoints on large
    // extension databases can hold locks longer than 100 ms.
    connection.busy_timeout(Duration::from_millis(1000))?;
    match connection.query_row(
        "SELECT value FROM ItemTable WHERE key = ?1",
        [RECENT_KEY],
        |row| match row.get_ref(0)? {
            ValueRef::Text(value) | ValueRef::Blob(value) => {
                Ok(String::from_utf8_lossy(value).into_owned())
            }
            _ => Err(rusqlite::Error::InvalidColumnType(
                0,
                "value".to_owned(),
                row.get_ref(0)?.data_type(),
            )),
        },
    ) {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(rusqlite::Error::SqliteFailure(_, Some(ref msg)))
            if msg.to_ascii_lowercase().contains("no such table") =>
        {
            // A freshly created/empty SQLite file without ItemTable has no key.
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn read_legacy_storage_recent(
    storage_json: &Path,
    policy: TargetIdentityPolicy,
) -> Option<Vec<RecentProject>> {
    let bytes = fs::read(storage_json).ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    let opened = root.get("openedPathsList")?;
    if let Some(entries) = opened.get("entries").and_then(Value::as_array) {
        let projects = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| recent_project(entry, index as u32, policy))
            .collect();
        return Some(deduplicate_with_policy(projects, policy));
    }
    let mut projects = Vec::new();
    if let Some(workspaces) = opened.get("workspaces3").and_then(Value::as_array) {
        for (index, item) in workspaces.iter().enumerate() {
            let entry = if let Some(s) = item.as_str() {
                if is_workspace_target(s) {
                    serde_json::json!({ "workspaceUri": s })
                } else {
                    serde_json::json!({ "folderUri": s })
                }
            } else {
                item.clone()
            };
            if let Some(project) = recent_project(&entry, index as u32, policy) {
                projects.push(project);
            }
        }
    }
    (!projects.is_empty()).then(|| deduplicate_with_policy(projects, policy))
}

fn recent_project(
    entry: &Value,
    recent_index: u32,
    identity_policy: TargetIdentityPolicy,
) -> Option<RecentProject> {
    let object = entry.as_object()?;
    let label = object.get("label").and_then(Value::as_str);
    let (kind, raw_target) = if let Some(folder) = object.get("folderUri") {
        (ProjectKind::Folder, uri_from_value(folder)?)
    } else if let Some(workspace) = object.get("workspace") {
        let target = workspace
            .get("configPath")
            .and_then(uri_from_value)
            .or_else(|| workspace.get("uri").and_then(uri_from_value))
            .or_else(|| uri_from_value(workspace))?;
        (ProjectKind::Workspace, target)
    } else if let Some(workspace) = object.get("workspaceUri") {
        (ProjectKind::Workspace, uri_from_value(workspace)?)
    } else {
        let file = object.get("fileUri")?;
        let target = uri_from_value(file)?;
        if !is_workspace_target(&target) {
            return None;
        }
        (ProjectKind::Workspace, target)
    };

    let target = project_target_with_policy(&raw_target, identity_policy)?;
    let fallback_name = target_name(kind, &target)?;
    let name = label
        .filter(|label| !label.trim().is_empty())
        .unwrap_or(&fallback_name)
        .to_owned();
    let detail = match &target {
        ProjectTarget::LocalPath(path) => path.to_string_lossy().into_owned(),
        ProjectTarget::Uri(uri) => decode_uri_for_display(uri),
    };
    let key = target_key_with_policy(&target, identity_policy);
    Some(RecentProject {
        id: ProjectId(format!("vscode:{:016x}", fnv1a(key.as_bytes()))),
        provider: ProviderId("vscode".to_owned()),
        kind,
        target,
        name,
        detail,
        recent_index,
    })
}

fn is_workspace_target(value: &str) -> bool {
    Url::parse(value)
        .ok()
        .map(|url| url.path().to_lowercase().ends_with(".code-workspace"))
        .unwrap_or_else(|| value.to_lowercase().ends_with(".code-workspace"))
}

fn uri_from_value(value: &Value) -> Option<String> {
    if let Some(value) = value.as_str() {
        return Some(value.to_owned());
    }
    let object = value.as_object()?;
    if let Some(external) = object.get("external").and_then(Value::as_str) {
        return Some(external.to_owned());
    }
    let scheme = object.get("scheme").and_then(Value::as_str)?;
    let authority = object
        .get("authority")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let path = object
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            object.get("fsPath").and_then(Value::as_str).map(|path| {
                if cfg!(windows) {
                    path.replace('\\', "/")
                } else {
                    path.to_owned()
                }
            })
        })
        .unwrap_or_default();
    // URI components contain decoded authority and path values. Percent-encode
    // authority too so WSL/remote names with spaces, colons, brackets, or
    // reserved chars parse safely.
    let encoded_authority = encode_authority(scheme, authority);
    let mut uri = Url::parse(&format!("{scheme}://{encoded_authority}/")).ok()?;
    uri.set_path(&path.replace('%', "%25").replace('\\', "%5C"));
    let component = |name| {
        object
            .get(name)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(|value| value.replace('%', "%25"))
    };
    uri.set_query(component("query").as_deref());
    uri.set_fragment(component("fragment").as_deref());
    Some(uri.into())
}

fn encode_authority(scheme: &str, authority: &str) -> String {
    let is_file = scheme.eq_ignore_ascii_case("file");
    let mut out = String::with_capacity(authority.len());
    for byte in authority.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+')
            || (is_file && matches!(byte, b':' | b'[' | b']'));
        if keep {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn project_target_with_policy(value: &str, policy: TargetIdentityPolicy) -> Option<ProjectTarget> {
    if let Ok(url) = Url::parse(value) {
        if url.scheme() == "file" {
            let has_remote_host = url
                .host_str()
                .is_some_and(|host| !host.eq_ignore_ascii_case("localhost"));
            if has_remote_host {
                // On Windows (and Windows-policy parsing), allow SMB/UNC and
                // `file://wsl.localhost/...` paths. Unix file URLs reject remote hosts.
                if matches!(policy, TargetIdentityPolicy::CaseInsensitiveAscii) {
                    if let Ok(path) = url.to_file_path() {
                        return Some(ProjectTarget::LocalPath(path));
                    }
                    return windows_unc_from_file_url(&url).map(ProjectTarget::LocalPath);
                }
                return None;
            }
            return url.to_file_path().ok().map(ProjectTarget::LocalPath);
        }
        if matches!(url.scheme(), "vscode-remote" | "vscode" | "vscode-vfs") {
            return Some(ProjectTarget::Uri(url.into()));
        }
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(ProjectTarget::LocalPath(path))
}

fn windows_unc_from_file_url(url: &Url) -> Option<PathBuf> {
    let host = url.host_str().filter(|h| !h.is_empty())?;
    let mut unc = format!(r"\\{host}");
    let mut has_segment = false;
    for segment in url.path_segments()? {
        if segment.is_empty() {
            continue;
        }
        has_segment = true;
        unc.push('\\');
        unc.push_str(&decode_path_segment(segment));
    }
    has_segment.then(|| PathBuf::from(unc))
}

/// Produce a readable display string for a remote URI (decoding percent-encoded
/// authority and path segments) so non-ASCII and space-containing paths match
/// search queries cleanly without mutating the launch `ProjectTarget::Uri`.
fn decode_uri_for_display(uri: &str) -> String {
    let Ok(url) = Url::parse(uri) else {
        return uri.to_owned();
    };
    let mut out = format!("{}://", url.scheme());
    if !url.username().is_empty() {
        out.push_str(&decode_path_segment(url.username()));
        if let Some(password) = url.password() {
            out.push(':');
            out.push_str(&decode_path_segment(password));
        }
        out.push('@');
    }
    if let Some(host) = url.host_str() {
        out.push_str(&decode_path_segment(host));
    }
    if let Some(port) = url.port() {
        use std::fmt::Write;
        let _ = write!(out, ":{port}");
    }
    if let Some(segments) = url.path_segments() {
        for segment in segments {
            out.push('/');
            out.push_str(&decode_path_segment(segment));
        }
    } else {
        out.push_str(&decode_path_segment(url.path()));
    }
    out
}

fn target_name(kind: ProjectKind, target: &ProjectTarget) -> Option<String> {
    let name = match target {
        ProjectTarget::LocalPath(path) => match kind {
            ProjectKind::Folder => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            ProjectKind::Workspace => path.file_stem()?.to_string_lossy().into_owned(),
        },
        ProjectTarget::Uri(value) => {
            let url = Url::parse(value).ok()?;
            let segment = url
                .path_segments()?
                .rfind(|segment| !segment.is_empty())
                .map(decode_path_segment)
                .unwrap_or_else(|| url.host_str().unwrap_or("/").to_owned());
            match kind {
                ProjectKind::Folder => segment,
                ProjectKind::Workspace => strip_workspace_suffix(&segment).to_owned(),
            }
        }
    };
    (!name.is_empty()).then_some(name)
}

fn strip_workspace_suffix(segment: &str) -> &str {
    const SUFFIX: &str = ".code-workspace";
    let bytes = segment.as_bytes();
    if bytes.len() >= SUFFIX.len()
        && bytes[bytes.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX.as_bytes())
    {
        &segment[..segment.len() - SUFFIX.len()]
    } else {
        segment
    }
}

// Decode names for presentation only. Launch targets and their identity retain
// the original URI; '+' is a literal path character, not a form-encoded space.
fn decode_path_segment(segment: &str) -> String {
    let mut bytes = segment.bytes();
    let mut decoded = Vec::with_capacity(segment.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut next = bytes.clone();
            if let Some(high) = next.next().and_then(|b| (b as char).to_digit(16))
                && let Some(low) = next.next().and_then(|b| (b as char).to_digit(16))
            {
                decoded.push((high * 16 + low) as u8);
                bytes = next;
                continue;
            }
        }
        decoded.push(byte);
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn path_fingerprint(path: &Path) -> String {
    format!("{:016x}", fnv1a(path.to_string_lossy().as_bytes()))
}

fn fnv1a(value: &[u8]) -> u64 {
    value.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::ffi::OsString;

    use super::*;

    #[test]
    #[cfg(unix)]
    fn resolve_xdg_root_ignores_empty_and_relative_values() {
        let home = Path::new("/home/sean");
        assert_eq!(
            resolve_xdg_root(Some(OsString::from("")), home, ".config"),
            PathBuf::from("/home/sean/.config")
        );
        assert_eq!(
            resolve_xdg_root(Some(OsString::from("relative/dir")), home, ".config"),
            PathBuf::from("/home/sean/.config")
        );
        assert_eq!(
            resolve_xdg_root(Some(OsString::from("/custom/config")), home, ".config"),
            PathBuf::from("/custom/config")
        );
        assert_eq!(
            resolve_xdg_root(None, Path::new(""), ".config"),
            PathBuf::new()
        );
    }

    #[test]
    fn expand_override_supports_tilde_and_single_pass_env_vars() {
        let lookup = |key: &str| match key.to_ascii_lowercase().as_str() {
            "localappdata" => Some(r"C:\Users\me\AppData\Local".to_owned()),
            "nested" => Some("%LOCALAPPDATA%".to_owned()),
            _ => None,
        };
        assert_eq!(
            expand_override_with(
                r"%localappdata%\Programs\Microsoft VS Code\Code.exe",
                None,
                lookup
            ),
            r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe"
        );
        assert_eq!(
            expand_override_with(
                "~/Applications/Visual Studio Code.app",
                Some("/Users/sean"),
                lookup
            ),
            "/Users/sean/Applications/Visual Studio Code.app"
        );
        // Single-pass prevents cascading expansion.
        assert_eq!(
            expand_override_with("${NESTED}/Code.exe", None, lookup),
            "%LOCALAPPDATA%/Code.exe"
        );
    }

    #[test]
    fn strip_workspace_suffix_handles_non_ascii_without_panicking() {
        // Byte length 25: `25 - 15 = 10` falls mid-char in UTF-8.
        assert_eq!(
            strip_workspace_suffix("a我的前端工作空间"),
            "a我的前端工作空间"
        );
        assert_eq!(
            strip_workspace_suffix("前端项目.CODE-WORKSPACE"),
            "前端项目"
        );
        assert_eq!(strip_workspace_suffix("team.code-workspace"), "team");
    }
}
