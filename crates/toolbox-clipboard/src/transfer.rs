//! File manifests, receiver staging and path safety.

use crate::model::{FileEntry, Manifest};
use crate::protocol::{MAX_MANIFEST_ENTRIES, validate_transfer_id};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::{self, File},
    io::{Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

const MAX_DIR_DEPTH: usize = 64;

#[derive(Debug)]
pub enum TransferError {
    Io(std::io::Error),
    TooLarge(u64),
    UnsafePath(String),
    Invalid(String),
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O: {error}"),
            Self::TooLarge(size) => write!(f, "transfer too large: {size} bytes"),
            Self::UnsafePath(path) => write!(f, "unsafe path: {path}"),
            Self::Invalid(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for TransferError {}

impl From<std::io::Error> for TransferError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

pub(crate) fn is_redirecting_link(path: &Path, metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Skip NTFS directory junctions / mount points (which return `false`
        // for `is_symlink()`) without skipping OneDrive cloud-filter entries.
        if metadata.file_attributes() & 0x400 != 0 && fs::read_link(path).is_ok() {
            return true;
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    false
}

/// Expand the selected files and directories without following symlinks or
/// NTFS directory junctions. Enforces `max_bytes`, `MAX_MANIFEST_ENTRIES`, and
/// `MAX_DIR_DEPTH` incrementally during traversal.
pub fn collect_manifest(paths: &[PathBuf], max_bytes: u64) -> Result<Manifest, TransferError> {
    collect_manifest_with_roots(paths, max_bytes).map(|(manifest, _)| manifest)
}

/// Same as [`collect_manifest`], also returning the validated `root_name -> path`
/// mapping with symlinks/junctions excluded and duplicate top-level basenames
/// rejected so the sender never reads through a shadowing symlink.
pub fn collect_manifest_with_roots(
    paths: &[PathBuf],
    max_bytes: u64,
) -> Result<(Manifest, HashMap<String, PathBuf>), TransferError> {
    if paths.is_empty() {
        return Err(TransferError::Invalid("no files selected".into()));
    }
    let mut entries = Vec::new();
    let mut roots = HashMap::new();
    let mut seen_roots = HashSet::new();
    let mut total = 0u64;
    for path in paths {
        let metadata = fs::symlink_metadata(path)?;
        if is_redirecting_link(path, &metadata) {
            continue;
        }
        let root_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| TransferError::UnsafePath(path.display().to_string()))?;
        if !metadata.is_file() && !metadata.is_dir() {
            continue;
        }
        if !seen_roots.insert(root_name.to_lowercase()) {
            return Err(TransferError::Invalid(format!(
                "duplicate top-level file name: {root_name}"
            )));
        }
        let entries_before = entries.len();
        if metadata.is_file() {
            if entries.len() >= MAX_MANIFEST_ENTRIES {
                return Err(TransferError::Invalid(format!(
                    "too many files (max {MAX_MANIFEST_ENTRIES})"
                )));
            }
            total = checked_add(total, metadata.len())?;
            if total > max_bytes {
                return Err(TransferError::TooLarge(total));
            }
            entries.push(FileEntry {
                path: root_name.to_owned(),
                size: metadata.len(),
            });
        } else if metadata.is_dir() {
            collect_dir(
                path,
                Path::new(root_name),
                &mut entries,
                &mut total,
                max_bytes,
                1,
            )?;
        }
        if entries.len() > entries_before {
            roots.insert(root_name.to_owned(), path.clone());
        }
    }
    if entries.is_empty() {
        return Err(TransferError::Invalid("no regular files selected".into()));
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = Manifest {
        entries,
        total_size: total,
    };
    manifest.validate().map_err(TransferError::Invalid)?;
    Ok((manifest, roots))
}

/// Safely open a regular file below `base` for `FileSender`, verifying that
/// `base`, every intermediate directory component, and the final file are not
/// symlinks or Windows directory junctions, and using `O_NOFOLLOW` on Unix to
/// close the TOCTOU swap window.
pub(crate) fn open_regular_file_nofollow(
    base: &Path,
    relative_parts: &[&str],
) -> Result<(PathBuf, File), String> {
    let base_meta =
        fs::symlink_metadata(base).map_err(|error| format!("stat {}: {error}", base.display()))?;
    if is_redirecting_link(base, &base_meta) {
        return Err(format!("refusing to follow link: {}", base.display()));
    }
    let mut current = base.to_path_buf();
    if relative_parts.is_empty() {
        if !base_meta.is_file() {
            return Err(format!("not a regular file: {}", base.display()));
        }
    } else {
        if !base_meta.is_dir() {
            return Err(format!("not a directory: {}", base.display()));
        }
        for (idx, part) in relative_parts.iter().enumerate() {
            if part.is_empty() || *part == "." || *part == ".." {
                return Err(format!("unsafe path component: {part}"));
            }
            current.push(part);
            let meta = fs::symlink_metadata(&current)
                .map_err(|error| format!("stat {}: {error}", current.display()))?;
            if is_redirecting_link(&current, &meta) {
                return Err(format!("refusing to follow link: {}", current.display()));
            }
            let is_last = idx + 1 == relative_parts.len();
            if is_last {
                if !meta.is_file() {
                    return Err(format!("not a regular file: {}", current.display()));
                }
            } else if !meta.is_dir() {
                return Err(format!("not a directory: {}", current.display()));
            }
        }
    }
    let file = open_nofollow_regular(&current)?;
    Ok((current, file))
}

fn open_nofollow_regular(path: &Path) -> Result<File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0x0100;
        options.custom_flags(O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .map_err(|error| format!("open {}: {error}", path.display()))?;
    let meta = file.metadata().map_err(|error| error.to_string())?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    #[cfg(windows)]
    {
        let post = fs::symlink_metadata(path)
            .map_err(|error| format!("stat {}: {error}", path.display()))?;
        if is_redirecting_link(path, &post) || !post.is_file() {
            return Err(format!("refusing to follow link: {}", path.display()));
        }
    }
    Ok(file)
}

fn collect_dir(
    directory: &Path,
    relative: &Path,
    entries: &mut Vec<FileEntry>,
    total: &mut u64,
    max_bytes: u64,
    depth: usize,
) -> Result<(), TransferError> {
    if depth > MAX_DIR_DEPTH {
        return Err(TransferError::Invalid(format!(
            "directory nesting exceeds {MAX_DIR_DEPTH} levels"
        )));
    }
    let mut children = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let child_path = child.path();
        let metadata = fs::symlink_metadata(&child_path)?;
        if is_redirecting_link(&child_path, &metadata) {
            continue;
        }
        let name = child
            .file_name()
            .into_string()
            .map_err(|_| TransferError::UnsafePath(child_path.display().to_string()))?;
        let next = relative.join(name);
        if metadata.is_dir() {
            collect_dir(&child_path, &next, entries, total, max_bytes, depth + 1)?;
        } else if metadata.is_file() {
            if entries.len() >= MAX_MANIFEST_ENTRIES {
                return Err(TransferError::Invalid(format!(
                    "too many files (max {MAX_MANIFEST_ENTRIES})"
                )));
            }
            *total = checked_add(*total, metadata.len())?;
            if *total > max_bytes {
                return Err(TransferError::TooLarge(*total));
            }
            entries.push(FileEntry {
                path: wire_path(&next),
                size: metadata.len(),
            });
        }
    }
    Ok(())
}

fn wire_path(path: &Path) -> String {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(value) => Some(value.to_string_lossy()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn checked_add(left: u64, right: u64) -> Result<u64, TransferError> {
    left.checked_add(right)
        .ok_or(TransferError::TooLarge(u64::MAX))
}

/// Resolve a wire path below `root`, rejecting traversal, absolute paths,
/// drive letters, UNC paths, reserved names and Windows-invalid characters.
pub fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, TransferError> {
    if relative.is_empty() || relative.starts_with('/') || relative.starts_with("//") {
        return Err(TransferError::UnsafePath(relative.into()));
    }
    if relative.contains('\\')
        || relative.contains('\0')
        || relative.chars().any(|c| c.is_control())
        || relative.contains(':')
        || relative.contains('<')
        || relative.contains('>')
        || relative.contains('"')
        || relative.contains('|')
        || relative.contains('?')
        || relative.contains('*')
    {
        return Err(TransferError::UnsafePath(relative.into()));
    }
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(TransferError::UnsafePath(relative.into()));
        }
        if part.ends_with(' ') || part.ends_with('.') || is_reserved(part) {
            return Err(TransferError::UnsafePath(relative.into()));
        }
        path.push(part);
    }
    Ok(path)
}

fn is_reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

/// Return an unused path, adding `.1`, `.2`, ... before the extension.
pub fn unique_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().into_owned());
    for index in 1..=10_000 {
        let name = match &extension {
            Some(extension) => format!("{stem}.{index}.{extension}"),
            None => format!("{stem}.{index}"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}.{}", std::process::id()))
}

#[cfg(unix)]
fn current_euid() -> u32 {
    #[cfg(target_os = "linux")]
    {
        unsafe { libc::geteuid() }
    }
    #[cfg(not(target_os = "linux"))]
    {
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        unsafe { geteuid() }
    }
}

fn absolute_path(value: Option<OsString>) -> Option<PathBuf> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    path.is_absolute().then_some(path)
}

fn resolve_cache_root(
    local_app_data: Option<OsString>,
    xdg_cache_home: Option<OsString>,
    home: Option<OsString>,
    temp_dir: PathBuf,
    unix_uid: Option<u32>,
) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = absolute_path(local_app_data) {
            return local.join("sean-toolbox").join("clipboard");
        }
    }
    #[cfg(not(windows))]
    let _ = local_app_data;

    if let Some(cache) = absolute_path(xdg_cache_home) {
        return cache.join("sean-toolbox").join("clipboard");
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = absolute_path(home) {
            return home.join("Library/Caches/sean-toolbox/clipboard");
        }
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(home) = absolute_path(home) {
        return home.join(".cache/sean-toolbox/clipboard");
    }
    match unix_uid {
        Some(uid) => temp_dir.join(format!("sean-toolbox-clipboard-{uid}")),
        None => temp_dir.join("sean-toolbox-clipboard"),
    }
}

pub fn cache_root() -> PathBuf {
    #[cfg(unix)]
    let uid = Some(current_euid());
    #[cfg(not(unix))]
    let uid = None;
    resolve_cache_root(
        std::env::var_os("LOCALAPPDATA"),
        std::env::var_os("XDG_CACHE_HOME"),
        std::env::var_os("HOME"),
        std::env::temp_dir(),
        uid,
    )
}

/// Ensure `path` exists as a private, non-symlink directory owned by the
/// current user (`0o700` on Unix). Refuses symlinks, non-directories, or
/// foreign-owned directories so local users cannot intercept received files.
pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), TransferError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_redirecting_link(path, &meta) || !meta.is_dir() {
                return Err(TransferError::UnsafePath(format!(
                    "cache directory is a link or not a directory: {}",
                    path.display()
                )));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(path)?;
        }
        Err(error) => return Err(TransferError::Io(error)),
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(TransferError::UnsafePath(format!(
                "cache directory is a link or not a directory: {}",
                path.display()
            )));
        }
        if meta.uid() != current_euid() {
            return Err(TransferError::UnsafePath(format!(
                "cache directory is not owned by current user: {}",
                path.display()
            )));
        }
        if meta.mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            let verified = fs::symlink_metadata(path)?;
            if verified.file_type().is_symlink()
                || !verified.is_dir()
                || verified.uid() != current_euid()
                || verified.mode() & 0o077 != 0
            {
                return Err(TransferError::UnsafePath(format!(
                    "cannot enforce 0700 permissions on {}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Verify an existing `cache_root` before running cleanup/clear deletions so a
/// symlinked or foreign-owned cache root is never traversed or deleted through.
fn is_safe_existing_cache_root(root: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return false;
    };
    if is_redirecting_link(root, &meta) || !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != current_euid() {
            return false;
        }
    }
    true
}

fn create_private_subdir(base: &Path, dir: &Path) -> Result<(), TransferError> {
    let relative = dir
        .strip_prefix(base)
        .map_err(|_| TransferError::UnsafePath(dir.display().to_string()))?;
    let mut current = base.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(TransferError::UnsafePath(dir.display().to_string()));
        };
        current.push(part);
        ensure_private_dir(&current)?;
    }
    Ok(())
}

fn open_private_write_file(path: &Path) -> Result<File, TransferError> {
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

/// Keep the newest `keep` transfer directories and remove anything older than
/// `max_age`. Called at startup and after a completed receive.
/// Receive cache limits. Files only pass through the cache on their way to the
/// paste target, but a path pasted into a terminal or Claude Code may be read
/// later, so items live for a day unless the total grows past the cap.
pub const CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Apply the cache limits and return the bytes left in `root`.
///
/// * Interrupted staging directories (`*.tmp`) are removed, except `active`.
/// * Items older than `max_age` are removed, except `keep` (the item on the
///   clipboard right now).
/// * The oldest items are removed while the total exceeds `max_bytes`; `keep`
///   is removed last and only if it alone exceeds the cap.
pub fn cleanup_cache(
    root: &Path,
    max_bytes: u64,
    max_age: Duration,
    keep: Option<&Path>,
    active: Option<&Path>,
) -> u64 {
    let now = SystemTime::now();
    let mut items = Vec::new();
    let mut active_bytes = 0;
    for (path, modified) in cache_entries(root) {
        if Some(path.as_path()) == active {
            active_bytes = tree_size(&path);
            continue;
        }
        let is_temp = path.extension().is_some_and(|extension| extension == "tmp");
        let kept = Some(path.as_path()) == keep;
        let expired = now.duration_since(modified).unwrap_or_default() > max_age;
        if is_temp || (expired && !kept) {
            let _ = fs::remove_dir_all(&path);
            continue;
        }
        items.push((kept, modified, tree_size(&path), path));
    }
    // Oldest first, the kept item last.
    items.sort_by_key(|(kept, modified, _, _)| (*kept, *modified));
    let mut total = active_bytes + items.iter().map(|(_, _, size, _)| size).sum::<u64>();
    for (_, _, size, path) in &items {
        if total <= max_bytes {
            break;
        }
        if fs::remove_dir_all(path).is_ok() {
            total -= size;
        }
    }
    total
}

/// Remove every cached item except the one still being received.
pub fn clear_cache(root: &Path, active: Option<&Path>) -> u64 {
    let mut left = 0;
    for (path, _) in cache_entries(root) {
        if Some(path.as_path()) == active {
            left += tree_size(&path);
        } else {
            let _ = fs::remove_dir_all(&path);
        }
    }
    left
}

fn cache_entries(root: &Path) -> Vec<(PathBuf, SystemTime)> {
    if !is_safe_existing_cache_root(root) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| {
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or_else(|_| SystemTime::now());
            (entry.path(), modified)
        })
        .collect()
}

/// Total size of regular files below `path`, without following symlinks.
pub fn tree_size(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if metadata.is_file() {
        return metadata.len();
    }
    if !metadata.is_dir() {
        return 0;
    }
    fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| tree_size(&entry.path()))
                .sum()
        })
        .unwrap_or(0)
}

/// Top-level names of a manifest: the files and folders the user selected.
pub fn top_level_names(manifest: &Manifest) -> Vec<String> {
    let mut names = Vec::new();
    for entry in &manifest.entries {
        let name = entry.path.split('/').next().unwrap_or_default().to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Writes chunks into a staging directory and renames it into place when the
/// last chunk arrives. Files are opened one at a time, so a large folder does
/// not exhaust file descriptors.
pub struct FileSink {
    temp: PathBuf,
    final_path: PathBuf,
    paths: Vec<PathBuf>,
    written: Vec<u64>,
    received: u64,
    open: Option<(usize, File)>,
}

impl FileSink {
    pub fn create(root: &Path, id: &str, manifest: &Manifest) -> Result<Self, TransferError> {
        validate_transfer_id(id).map_err(TransferError::UnsafePath)?;
        manifest.validate().map_err(TransferError::Invalid)?;
        ensure_private_dir(root)?;
        let final_path = unique_path(&root.join(id));
        let temp = root.join(format!("{id}.tmp"));
        if final_path.parent() != Some(root) || temp.parent() != Some(root) {
            return Err(TransferError::UnsafePath(id.into()));
        }
        if let Ok(meta) = fs::symlink_metadata(&temp) {
            if is_redirecting_link(&temp, &meta) {
                return Err(TransferError::UnsafePath(temp.display().to_string()));
            }
            let _ = fs::remove_dir_all(&temp);
        }
        ensure_private_dir(&temp)?;
        let paths = manifest
            .entries
            .iter()
            .map(|entry| safe_join(&temp, &entry.path))
            .collect::<Result<Vec<_>, _>>()?;
        let written = vec![0u64; paths.len()];
        Ok(Self {
            temp,
            final_path,
            paths,
            written,
            received: 0,
            open: None,
        })
    }

    /// The staging directory, for cache cleanup.
    pub fn temp_dir(&self) -> &Path {
        &self.temp
    }

    pub fn write_chunk(
        &mut self,
        manifest: &Manifest,
        offset: u64,
        data: &[u8],
    ) -> Result<(), TransferError> {
        if offset != self.received {
            return Err(TransferError::Invalid(
                "out-of-order or duplicate file chunk offset".into(),
            ));
        }
        if data.is_empty() {
            return Ok(());
        }
        let (index, within) = manifest
            .locate(offset)
            .ok_or_else(|| TransferError::Invalid("chunk offset outside manifest".into()))?;
        let size = manifest.entries[index].size;
        let end = within
            .checked_add(data.len() as u64)
            .ok_or_else(|| TransferError::Invalid("chunk offset overflow".into()))?;
        if within != self.written[index] || end > size {
            return Err(TransferError::Invalid("chunk exceeds file size".into()));
        }
        if self.open.as_ref().is_none_or(|(open, _)| *open != index) {
            let path = &self.paths[index];
            if let Some(parent) = path.parent() {
                create_private_subdir(&self.temp, parent)?;
            }
            let file = open_private_write_file(path)?;
            self.open = Some((index, file));
        }
        let (_, file) = self.open.as_mut().expect("opened above");
        file.seek(SeekFrom::Start(within))?;
        file.write_all(data)?;
        self.written[index] = end;
        self.received = offset + data.len() as u64;
        Ok(())
    }

    /// Verify every byte described by the manifest arrived, materialize any
    /// declared 0-byte files, then rename the staging directory into place.
    pub fn finish(mut self, manifest: &Manifest) -> Result<Vec<PathBuf>, TransferError> {
        if let Some((_, mut file)) = self.open.take() {
            file.flush()?;
        }
        let complete = self.received == manifest.total_size
            && manifest
                .entries
                .iter()
                .enumerate()
                .all(|(i, entry)| self.written.get(i).copied() == Some(entry.size));
        if !complete {
            let _ = fs::remove_dir_all(&self.temp);
            return Err(TransferError::Invalid(
                "incomplete file transfer: missing bytes".into(),
            ));
        }
        for (index, path) in self.paths.iter().enumerate() {
            if manifest.entries[index].size == 0 && !path.exists() {
                if let Some(parent) = path.parent() {
                    create_private_subdir(&self.temp, parent)?;
                }
                open_private_write_file(path)?;
            }
        }
        fs::rename(&self.temp, &self.final_path)?;
        Ok(top_level_names(manifest)
            .into_iter()
            .map(|name| self.final_path.join(name))
            .collect())
    }

    pub fn cancel(mut self) {
        self.open.take();
        let _ = fs::remove_dir_all(&self.temp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_rejects_traversal_and_windows_escapes() {
        let root = Path::new("/tmp/root");
        for bad in [
            "../x",
            "/etc/passwd",
            "C:/x",
            "//server/share",
            "a\\b",
            "CON",
            "a//b",
            "a/./b",
            ".hidden/..",
            "bad:name",
            "name.",
            "CLOCK$",
            "COM0",
            "LPT0",
            "bad\nname",
        ] {
            assert!(safe_join(root, bad).is_err(), "{bad}");
        }
        assert!(safe_join(root, "dir/中文.txt").is_ok());
    }

    #[test]
    fn manifest_collects_files_and_rejects_large_totals() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/a.txt"), b"abc").unwrap();
        fs::write(dir.path().join("b.txt"), b"de").unwrap();
        let manifest = collect_manifest(&[dir.path().to_path_buf()], 1024).unwrap();
        assert_eq!(manifest.total_size, 5);
        assert_eq!(manifest.entries.len(), 2);
        assert!(collect_manifest(&[dir.path().to_path_buf()], 4).is_err());
    }

    #[test]
    fn sink_writes_and_promotes_files() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = Manifest {
            entries: vec![FileEntry {
                path: "a.txt".into(),
                size: 3,
            }],
            total_size: 3,
        };
        let mut sink = FileSink::create(dir.path(), "id1", &manifest).unwrap();
        sink.write_chunk(&manifest, 0, b"abc").unwrap();
        let paths = sink.finish(&manifest).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(fs::read(&paths[0]).unwrap(), b"abc");
    }

    #[test]
    fn sink_rejects_out_of_range_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = Manifest {
            entries: vec![FileEntry {
                path: "a".into(),
                size: 2,
            }],
            total_size: 2,
        };
        let mut sink = FileSink::create(dir.path(), "id2", &manifest).unwrap();
        assert!(sink.write_chunk(&manifest, 1, b"xx").is_err());
        sink.cancel();
    }

    #[test]
    fn sink_rejects_traversal_ids_and_incomplete_or_duplicate_streams() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = Manifest {
            entries: vec![FileEntry {
                path: "a.txt".into(),
                size: 4,
            }],
            total_size: 4,
        };
        for bad_id in ["../outside", "/tmp/evil", "sub/id", "a\\b", ""] {
            assert!(
                FileSink::create(dir.path(), bad_id, &manifest).is_err(),
                "{bad_id}"
            );
        }

        // Duplicate/skipped offsets are rejected.
        let mut sink = FileSink::create(dir.path(), "dup1", &manifest).unwrap();
        sink.write_chunk(&manifest, 0, b"ab").unwrap();
        assert!(sink.write_chunk(&manifest, 0, b"ab").is_err());
        assert!(sink.write_chunk(&manifest, 3, b"d").is_err());
        // Finishing early without all bytes fails and cleans up temp dir.
        let temp = sink.temp_dir().to_path_buf();
        assert!(sink.finish(&manifest).is_err());
        assert!(!temp.exists());
        assert!(!dir.path().join("dup1").exists());
    }

    #[test]
    fn empty_directory_is_rejected_by_collect_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty_folder");
        fs::create_dir(&empty).unwrap();
        assert!(collect_manifest(&[empty], 1024).is_err());
    }

    #[test]
    fn duplicate_top_level_basenames_are_rejected_and_symlinks_never_shadow_roots() {
        let dir = tempfile::tempdir().unwrap();
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file_a = dir_a.join("secret.txt");
        let file_b = dir_b.join("secret.txt");
        fs::write(&file_a, b"real").unwrap();
        fs::write(&file_b, b"other").unwrap();

        // Two regular files with the same basename are rejected cleanly.
        assert!(collect_manifest_with_roots(&[file_a.clone(), file_b.clone()], 1024).is_err());

        // A symlink with the same basename in a later slot must NOT overwrite `roots`.
        #[cfg(unix)]
        {
            fs::remove_file(&file_b).unwrap();
            let target = dir.path().join("outside.txt");
            fs::write(&target, b"victim-secret").unwrap();
            std::os::unix::fs::symlink(&target, &file_b).unwrap();

            let (manifest, roots) =
                collect_manifest_with_roots(&[file_a.clone(), file_b], 1024).unwrap();
            assert_eq!(manifest.entries.len(), 1);
            assert_eq!(roots.get("secret.txt"), Some(&file_a));
        }
    }

    #[cfg(unix)]
    #[test]
    fn open_regular_file_nofollow_blocks_toctou_symlink_swap() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder");
        let sub = folder.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let real = sub.join("doc.txt");
        fs::write(&real, b"hello").unwrap();
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, b"secret").unwrap();

        // Normal regular file opens cleanly.
        let (_, mut file) = open_regular_file_nofollow(&folder, &["sub", "doc.txt"]).unwrap();
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut buf).unwrap();
        assert_eq!(buf, b"hello");

        // Swapping the final file to a symlink is rejected.
        fs::remove_file(&real).unwrap();
        std::os::unix::fs::symlink(&victim, &real).unwrap();
        assert!(open_regular_file_nofollow(&folder, &["sub", "doc.txt"]).is_err());

        // Swapping an intermediate directory to a symlink is also rejected.
        fs::remove_dir_all(&sub).unwrap();
        let other_dir = dir.path().join("other");
        fs::create_dir(&other_dir).unwrap();
        fs::write(other_dir.join("doc.txt"), b"evil").unwrap();
        std::os::unix::fs::symlink(&other_dir, &sub).unwrap();
        assert!(open_regular_file_nofollow(&folder, &["sub", "doc.txt"]).is_err());
    }

    #[test]
    fn cache_root_ignores_relative_env_vars_and_scopes_unix_temp_by_uid() {
        let fallback = resolve_cache_root(
            Some(OsString::from("relative/local")),
            Some(OsString::from("relative/xdg")),
            Some(OsString::from("relative/home")),
            PathBuf::from("/tmp"),
            Some(1000),
        );
        assert_eq!(fallback, PathBuf::from("/tmp/sean-toolbox-clipboard-1000"));
    }

    #[cfg(unix)]
    #[test]
    fn sink_enforces_private_modes_and_rejects_symlinked_cache_root() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let manifest = Manifest {
            entries: vec![
                FileEntry {
                    path: "nested/secret.txt".into(),
                    size: 4,
                },
                FileEntry {
                    path: "nested/empty.txt".into(),
                    size: 0,
                },
            ],
            total_size: 4,
        };
        let mut sink = FileSink::create(&cache, "priv1", &manifest).unwrap();
        assert_eq!(
            fs::symlink_metadata(&cache).unwrap().permissions().mode() & 0o777,
            0o700
        );
        sink.write_chunk(&manifest, 0, b"data").unwrap();
        let paths = sink.finish(&manifest).unwrap();
        let item_dir = cache.join("priv1");
        assert_eq!(
            fs::symlink_metadata(&item_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::symlink_metadata(&paths[0])
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::symlink_metadata(paths[0].join("secret.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::symlink_metadata(paths[0].join("empty.txt"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        // Pre-existing symlink at cache_root must be rejected.
        let target = dir.path().join("real-target");
        fs::create_dir(&target).unwrap();
        let symlink_root = dir.path().join("linked-cache");
        std::os::unix::fs::symlink(&target, &symlink_root).unwrap();
        assert!(FileSink::create(&symlink_root, "priv2", &manifest).is_err());
    }

    #[test]
    fn unique_path_adds_a_counter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, b"x").unwrap();
        assert_eq!(unique_path(&path), dir.path().join("a.1.txt"));
    }

    #[test]
    fn sink_creates_empty_files_and_returns_top_level_paths() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = Manifest {
            entries: vec![
                FileEntry {
                    path: "目录/a".into(),
                    size: 2,
                },
                FileEntry {
                    path: "目录/empty".into(),
                    size: 0,
                },
                FileEntry {
                    path: "b".into(),
                    size: 1,
                },
            ],
            total_size: 3,
        };
        let mut sink = FileSink::create(dir.path(), "id3", &manifest).unwrap();
        sink.write_chunk(&manifest, 0, b"xy").unwrap();
        sink.write_chunk(&manifest, 2, b"z").unwrap();
        let paths = sink.finish(&manifest).unwrap();
        let root = dir.path().join("id3");
        assert_eq!(paths, vec![root.join("目录"), root.join("b")]);
        assert_eq!(fs::read(root.join("目录/empty")).unwrap(), b"");
    }

    fn item(root: &Path, name: &str, bytes: usize, age: Duration) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("data"), vec![0u8; bytes]).unwrap();
        let time = SystemTime::now() - age;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // A directory handle on Windows needs FILE_FLAG_BACKUP_SEMANTICS and
        // write access to change its timestamps.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.write(true).custom_flags(0x0200_0000);
        }
        options.open(&path).unwrap().set_modified(time).unwrap();
        path
    }

    #[test]
    fn cleanup_enforces_age_and_total_but_keeps_the_current_item() {
        let dir = tempfile::tempdir().unwrap();
        let hour = Duration::from_secs(3600);
        let old = item(dir.path(), "old", 10, 30 * hour);
        let current_old = item(dir.path(), "current", 10, 30 * hour);
        let a = item(dir.path(), "a", 40, 3 * hour);
        let b = item(dir.path(), "b", 40, 2 * hour);
        let c = item(dir.path(), "c", 40, hour);
        let temp = item(dir.path(), "stale.tmp", 5, hour);
        let left = cleanup_cache(dir.path(), 100, 24 * hour, Some(&current_old), None);
        assert!(!old.exists(), "expired item");
        assert!(!temp.exists(), "interrupted staging");
        assert!(current_old.exists(), "the clipboard item is kept");
        assert!(!a.exists(), "oldest item evicted for the cap");
        assert!(b.exists() && c.exists());
        assert_eq!(left, 90);
    }

    #[test]
    fn clear_keeps_only_the_active_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let hour = Duration::from_secs(3600);
        let done = item(dir.path(), "done", 10, hour);
        let active = item(dir.path(), "busy.tmp", 7, Duration::ZERO);
        assert_eq!(clear_cache(dir.path(), Some(&active)), 7);
        assert!(!done.exists() && active.exists());
    }
}
