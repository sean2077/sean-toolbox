use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

pub const MAX_SKILL_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_FILES: usize = 4096;
const MAX_DEPTH: usize = 20;
pub const MAX_PATH: usize = 512;

pub fn limited(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

pub fn name(value: &str) -> Result<(), String> {
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "clock$")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit());
    if value.is_empty()
        || value.len() > 128
        || value == "."
        || value == ".."
        || value.ends_with(['.', ' '])
        || value
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || device
    {
        return Err(format!(
            "Unsafe or non-portable file name: {}",
            limited(value, 128)
        ));
    }
    Ok(())
}

pub fn relative(value: &str) -> Result<PathBuf, String> {
    if value.len() > MAX_PATH {
        return Err("Skill path is too long".into());
    }
    let mut path = PathBuf::new();
    if value.is_empty() {
        return Ok(path);
    }
    for part in value.split('/') {
        name(part)?;
        if part.eq_ignore_ascii_case(".git") {
            return Err("A skill path cannot enter .git".into());
        }
        path.push(part);
    }
    Ok(path)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_non_link_reparse_kind(kind: std::io::ErrorKind, raw_os_error: Option<i32>) -> bool {
    // Win32 ERROR_NOT_A_REPARSE_POINT (4390) and ERROR_INVALID_REPARSE_DATA (4392)
    // are returned when probing non-symlink/non-junction reparse points such as
    // OneDrive Files On-Demand (IO_REPARSE_TAG_CLOUD_*).
    matches!(
        kind,
        std::io::ErrorKind::InvalidInput | std::io::ErrorKind::Unsupported
    ) || matches!(raw_os_error, Some(4390 | 4392))
}

#[cfg(windows)]
fn probe_windows_link_target(
    path: &Path,
    metadata: &fs::Metadata,
) -> Result<Option<PathBuf>, String> {
    use std::os::windows::fs::MetadataExt;
    if metadata.file_type().is_symlink() {
        return fs::read_link(path)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()));
    }
    if metadata.file_attributes() & 0x400 == 0 {
        return Ok(None);
    }
    match fs::read_link(path) {
        Ok(target) => Ok(Some(target)),
        Err(error) if is_non_link_reparse_kind(error.kind(), error.raw_os_error()) => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

pub fn metadata(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(windows)]
    let link = probe_windows_link_target(path, &metadata)?.is_some();
    #[cfg(not(windows))]
    let link = metadata.file_type().is_symlink();
    if link {
        return Err(format!(
            "Symlinks and reparse points are not managed: {}",
            path.display()
        ));
    }
    if !metadata.is_dir() && !metadata.is_file() {
        return Err(format!(
            "Only regular files and directories are supported: {}",
            path.display()
        ));
    }
    Ok(metadata)
}

/// Check every component below an already canonical, trusted root.
pub fn checked_path(root: &Path, path: &Path, create: bool) -> Result<(), String> {
    let suffix = path
        .strip_prefix(root)
        .map_err(|_| "Path escapes its managed root")?;
    if !metadata(root)?.is_dir() {
        return Err("Managed root is not a directory".into());
    }
    let mut current = root.to_path_buf();
    let components: Vec<_> = suffix.components().collect();
    for component in components.iter() {
        let Component::Normal(part) = component else {
            return Err("Only normal path components are allowed".into());
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(_) => {
                let meta = metadata(&current)?;
                if !meta.is_dir() {
                    return Err(format!("Not a directory: {}", current.display()));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if create {
                    fs::create_dir(&current).map_err(|e| format!("{}: {e}", current.display()))?;
                    metadata(&current)?;
                }
            }
            Err(error) => return Err(format!("{}: {error}", current.display())),
        }
    }
    Ok(())
}

pub fn exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            metadata(path)?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Return the raw link target when `path` is a symlink or redirecting junction.
/// Non-redirecting Windows reparse points (such as OneDrive cloud placeholders)
/// return `Ok(None)`.
pub fn link_target(path: &Path) -> Result<Option<PathBuf>, String> {
    let metadata = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(windows)]
    {
        probe_windows_link_target(path, &metadata)
    }
    #[cfg(not(windows))]
    {
        if metadata.file_type().is_symlink() {
            fs::read_link(path)
                .map(Some)
                .map_err(|e| format!("{}: {e}", path.display()))
        } else {
            Ok(None)
        }
    }
}

/// Strip the Win32 verbatim prefix (`\\?\` / `\\?\UNC\`) for standard-length
/// paths so NTFS symlinks and persisted paths stay compatible with external
/// Windows tools (Node.js, Python, Git Bash, PowerShell).
pub fn strip_windows_verbatim(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        let normal = format!(r"\\{rest}");
        if normal.len() < 248 {
            return normal;
        }
    } else if let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.len() < 248
    {
        return rest.to_owned();
    }
    text.to_owned()
}

pub fn link_target_path(target: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = target.to_str() {
            return PathBuf::from(strip_windows_verbatim(text));
        }
    }
    target.to_path_buf()
}

/// Create a directory symlink. Windows requires Developer Mode or the
/// SeCreateSymbolicLinkPrivilege.
pub fn link_dir(target: &Path, link: &Path) -> Result<(), String> {
    let target = link_target_path(target);
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(&target, link);
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_dir(&target, link);
    result.map_err(|error| {
        format!(
            "Cannot create link {} -> {}: {error} (on Windows, enable Developer Mode or grant symlink permission)",
            link.display(),
            target.display()
        )
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_is_dir_attr(file_attributes: u32) -> bool {
    // Win32 FILE_ATTRIBUTE_DIRECTORY (0x10) is set on directory symlinks and
    // NTFS junctions, whereas Rust's `FileType::is_dir()` is false on symlinks.
    file_attributes & 0x10 != 0
}

pub fn remove_link(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    let result = fs::remove_file(path);
    #[cfg(windows)]
    let result = {
        use std::os::windows::fs::MetadataExt;
        if fs::symlink_metadata(path).is_ok_and(|meta| windows_is_dir_attr(meta.file_attributes()))
        {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    };
    result.map_err(|e| format!("Cannot remove link {}: {e}", path.display()))
}

/// Remove a managed directory tree, clearing read-only attributes without
/// following symlinks so read-only files imported on Windows do not block
/// cleanup or transaction recovery.
pub fn remove_dir_all_writable(path: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            make_tree_writable(path);
            fs::remove_dir_all(path)
        }
        Err(error) => Err(error),
    }
}

fn make_tree_writable(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // Never descend through NTFS directory junctions or unreadable
            // reparse points outside the managed directory tree.
            if meta.file_attributes() & 0x400 != 0
                && !matches!(probe_windows_link_target(&path, &meta), Ok(None))
            {
                continue;
            }
        }
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(&path, perms);
        }
        if meta.is_dir()
            && let Ok(entries) = fs::read_dir(&path)
        {
            for entry in entries.flatten() {
                stack.push(entry.path());
            }
        }
    }
}

/// True when `path` is a link that resolves to `target`.
pub fn links_to(path: &Path, target: &Path) -> Result<bool, String> {
    if link_target(path)?.is_none() {
        return Ok(false);
    }
    let actual = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let target = target
        .canonicalize()
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(actual == target)
}

pub fn sorted_entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let mut entries = fs::read_dir(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    entries.sort_by_key(|entry| entry.file_name());
    Ok(entries)
}

#[derive(Default)]
struct Budget {
    files: usize,
    bytes: u64,
}

impl Budget {
    fn add(&mut self, size: u64, depth: usize) -> Result<(), String> {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(size);
        if self.files > MAX_FILES
            || self.bytes > MAX_SKILL_BYTES
            || size > MAX_FILE_BYTES
            || depth > MAX_DEPTH
        {
            return Err(
                "Skill exceeds limits (32 MiB total, 8 MiB per file, 4096 entries, 20 levels)"
                    .into(),
            );
        }
        Ok(())
    }
}

fn is_ephemeral_cache(file_name: &str, is_dir: bool) -> bool {
    if is_dir {
        file_name.eq_ignore_ascii_case("__pycache__")
    } else {
        let lower = file_name.to_ascii_lowercase();
        lower.ends_with(".pyc") || lower.ends_with(".pyo")
    }
}

pub fn fingerprint(path: &Path) -> Result<String, String> {
    let meta = metadata(path)?;
    if !meta.is_dir() {
        return Err(format!("Skill is not a directory: {}", path.display()));
    }
    let mut hash = Sha256::new();
    hash_tree(
        path,
        Path::new(""),
        &meta,
        &mut hash,
        &mut Budget::default(),
        0,
    )?;
    Ok(format!("{:x}", hash.finalize()))
}

fn hash_tree(
    root: &Path,
    relative: &Path,
    meta: &fs::Metadata,
    hash: &mut Sha256,
    budget: &mut Budget,
    depth: usize,
) -> Result<(), String> {
    let path = root.join(relative);
    let text = relative
        .to_str()
        .ok_or("Non-Unicode skill path")?
        .replace('\\', "/");
    if text.len() > MAX_PATH {
        return Err("Skill path is too long".into());
    }
    hash.update((text.len() as u64).to_le_bytes());
    hash.update(text.as_bytes());
    // The package root is not one of the entries users count against the
    // documented 4096-entry budget; copy_inner also counts children only.
    if depth > 0 {
        budget.add(if meta.is_file() { meta.len() } else { 0 }, depth)?;
    }
    if meta.is_dir() {
        hash.update([0]);
        let mut names = HashSet::new();
        for entry in sorted_entries(&path)? {
            let file_name = entry.file_name();
            let file_name = file_name.to_str().ok_or("Non-Unicode skill file name")?;
            name(file_name)?;
            let child_relative = relative.join(file_name);
            let child_meta = metadata(&root.join(&child_relative))?;
            // Skip runtime Python bytecode caches after metadata validation so
            // symlinks/reparse points with those names are still rejected.
            if is_ephemeral_cache(file_name, child_meta.is_dir()) {
                continue;
            }
            if !names.insert(file_name.to_lowercase()) {
                return Err("Skill contains file names that collide on Windows".into());
            }
            hash_tree(root, &child_relative, &child_meta, hash, budget, depth + 1)?;
        }
    } else {
        hash.update([1]);
        hash.update(meta.len().to_le_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            hash.update([u8::from(meta.permissions().mode() & 0o111 != 0)]);
        }
        let mut file = fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut buffer = [0; 16 * 1024];
        let mut length = 0;
        loop {
            let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            length += read as u64;
            if length > MAX_FILE_BYTES {
                return Err("Skill file grew beyond its size limit".into());
            }
            hash.update(&buffer[..read]);
        }
        if length != meta.len() {
            return Err("Skill changed while being read; try again".into());
        }
    }
    Ok(())
}

/// Copy a skill tree into `target` and return its SHA-256 tree fingerprint in a
/// single pass, validating portable paths, case-insensitive collisions, size
/// limits, and normalized permissions.
pub fn copy_tree(source: &Path, target: &Path) -> Result<String, String> {
    if !metadata(source)?.is_dir() {
        return Err("Skill source is not a directory".into());
    }
    let mut hash = Sha256::new();
    // Match `hash_tree`'s root encoding: relative = "", kind = dir (0).
    hash.update(0u64.to_le_bytes());
    hash.update([0]);
    copy_inner(
        source,
        target,
        Path::new(""),
        &mut hash,
        &mut Budget::default(),
        0,
    )?;
    Ok(format!("{:x}", hash.finalize()))
}

fn copy_inner(
    source: &Path,
    target: &Path,
    relative: &Path,
    hash: &mut Sha256,
    budget: &mut Budget,
    depth: usize,
) -> Result<(), String> {
    if !metadata(source)?.is_dir() {
        return Err("Skill source is not a directory".into());
    }
    let mut names = HashSet::new();
    for entry in sorted_entries(source)? {
        let file_name = entry.file_name();
        let text = file_name.to_str().ok_or("Non-Unicode skill file name")?;
        name(text)?;
        // A local repository may itself be a skill; never copy its Git database.
        if text.eq_ignore_ascii_case(".git") {
            continue;
        }
        let path = entry.path();
        let meta = metadata(&path)?;
        // Skip runtime Python bytecode caches after metadata validation so
        // symlinks/reparse points with those names are still rejected.
        if is_ephemeral_cache(text, meta.is_dir()) {
            continue;
        }
        if !names.insert(text.to_lowercase()) {
            return Err("Skill contains file names that collide on Windows".into());
        }
        let child_relative = relative.join(text);
        let rel_text = child_relative
            .to_str()
            .ok_or("Non-Unicode skill path")?
            .replace('\\', "/");
        if rel_text.len() > MAX_PATH {
            return Err("Skill path is too long".into());
        }
        budget.add(if meta.is_file() { meta.len() } else { 0 }, depth + 1)?;
        hash.update((rel_text.len() as u64).to_le_bytes());
        hash.update(rel_text.as_bytes());
        let destination = target.join(&file_name);
        if meta.is_dir() {
            hash.update([0]);
            fs::create_dir(&destination).map_err(|e| e.to_string())?;
            copy_inner(
                &path,
                &destination,
                &child_relative,
                hash,
                budget,
                depth + 1,
            )?;
        } else {
            hash.update([1]);
            hash.update(meta.len().to_le_bytes());
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                let executable = meta.permissions().mode() & 0o111 != 0;
                hash.update([u8::from(executable)]);
                executable
            };
            let mut input = fs::File::open(&path).map_err(|e| e.to_string())?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
                .map_err(|e| e.to_string())?;
            let mut buffer = [0u8; 16 * 1024];
            let mut length = 0u64;
            loop {
                let read = input.read(&mut buffer).map_err(|e| e.to_string())?;
                if read == 0 {
                    break;
                }
                length += read as u64;
                if length > MAX_FILE_BYTES {
                    return Err("Skill changed while being copied; try again".into());
                }
                output
                    .write_all(&buffer[..read])
                    .map_err(|e| e.to_string())?;
                hash.update(&buffer[..read]);
            }
            if length != meta.len() {
                return Err("Skill changed while being copied; try again".into());
            }
            output.flush().map_err(|e| e.to_string())?;
            // Normalize permissions: on Unix preserve only the executable bit
            // (never setuid/setgid/world-writable/000); on Windows keep files
            // writable so read-only source files never break later cleanup.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    &destination,
                    fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }),
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

pub fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    if !metadata(path)?.is_file() {
        return Err(format!("Not a regular file: {}", path.display()));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("File exceeds {max} bytes: {}", path.display()));
    }
    Ok(bytes)
}

/// Reads at most `max` bytes from the start of a regular file.
pub fn read_prefix(path: &Path, max: u64) -> Result<(Vec<u8>, bool), String> {
    if !metadata(path)?.is_file() {
        return Err(format!("Not a regular file: {}", path.display()));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let truncated = bytes.len() as u64 > max;
    bytes.truncate(max as usize);
    Ok((bytes, truncated))
}

pub fn descriptor(directory: &Path, fallback: &str) -> Result<(String, String), String> {
    // Only the frontmatter is needed; long reference bodies must not hide a skill.
    let (bytes, truncated) = read_prefix(&directory.join("SKILL.md"), 64 * 1024)?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        // A truncated read may split a multi-byte character at the end.
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return Err("SKILL.md must be UTF-8".into()),
    };
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Err("SKILL.md is empty".into());
    }
    let mut title = fallback.to_owned();
    let mut description = String::new();
    let mut in_frontmatter = false;
    let mut block_description = false;
    for (index, line) in text.lines().enumerate() {
        // Frontmatter delimiters start at column 0. An indented `---` inside a
        // block scalar is content, not the end of the header.
        if index == 0 && line.trim_end() == "---" {
            in_frontmatter = true;
            continue;
        }
        if !in_frontmatter || line.trim_end() == "---" {
            break;
        }
        if block_description && (line.starts_with(' ') || line.starts_with('\t')) {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(line.trim());
            continue;
        }
        block_description = false;
        if let Some(value) = line.strip_prefix("name:") {
            let value = value.trim().trim_matches(['\'', '"']);
            if !value.is_empty() {
                title = value.into();
            }
        }
        if let Some(value) = line.strip_prefix("description:") {
            let value = value.trim().trim_matches(['\'', '"']);
            if matches!(value, ">" | ">-" | "|" | "|-") {
                block_description = true;
            } else {
                description = value.into();
            }
        }
    }
    Ok((limited(&title, 80), limited(&description, 240)))
}
