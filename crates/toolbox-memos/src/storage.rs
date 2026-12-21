//! Atomic local & synced storage for memo items, images, usage stats and locks.

use crate::search::UsageMap;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use toolbox_core::memos::{
    MAX_MEMO_IMAGE_BYTES, MAX_MEMO_TAG_CHARS, MAX_MEMO_TAGS, MAX_MEMO_TEXT_BYTES,
    MAX_MEMO_TITLE_CHARS, MEMO_SCHEMA_VERSION, MemoDraft, MemoItem, MemoKind,
};
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RepoMeta {
    pub schema_version: u32,
}

impl Default for RepoMeta {
    fn default() -> Self {
        Self {
            schema_version: MEMO_SCHEMA_VERSION,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MemoCatalog {
    pub items: Vec<MemoItem>,
    pub usage: UsageMap,
}

#[derive(Debug, Clone)]
pub enum CreateOutcome {
    Created(MemoItem),
    Duplicate(MemoItem),
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn text_content_hash(content: &str) -> String {
    sha256_hex(content.as_bytes())
}

pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in tags {
        let trimmed = raw.trim().trim_start_matches('#').trim();
        if trimmed.is_empty() {
            continue;
        }
        let clipped: String = trimmed.chars().take(MAX_MEMO_TAG_CHARS).collect();
        let key = clipped.to_lowercase();
        if seen.insert(key) {
            out.push(clipped);
            if out.len() >= MAX_MEMO_TAGS {
                break;
            }
        }
    }
    out
}

pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("Invalid memo id: {id}"));
    }
    Ok(())
}

pub fn validate_image_hash(hash: &str) -> Result<(), String> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("Invalid image hash: {hash}"));
    }
    Ok(())
}

pub fn ensure_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("Cannot create {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("Missing parent directory for {}", path.display()))?;
    ensure_private_dir(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Cannot create temp file in {}: {e}", parent.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    tmp.write_all(bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    tmp.persist(path)
        .map_err(|e| format!("Cannot replace {}: {}", path.display(), e.error))?;
    Ok(())
}

/// Normalize image bytes into lossless PNG, enforcing [`MAX_MEMO_IMAGE_BYTES`].
pub fn normalize_png_bytes(raw: &[u8]) -> Result<(Vec<u8>, String, u32, u32), String> {
    if raw.is_empty() {
        return Err("Image data is empty".into());
    }
    if raw.len() > MAX_MEMO_IMAGE_BYTES {
        return Err(format!(
            "Image exceeds {} MiB limit",
            MAX_MEMO_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let decoded = image::load_from_memory(raw).map_err(|e| format!("Invalid image data: {e}"))?;
    let width = decoded.width();
    let height = decoded.height();
    let is_png = raw.len() >= 8 && &raw[..8] == b"\x89PNG\r\n\x1a\n";
    let png_bytes = if is_png {
        raw.to_vec()
    } else {
        let mut buf = Cursor::new(Vec::new());
        decoded
            .write_to(&mut buf, image::ImageFormat::Png)
            .map_err(|e| format!("Cannot encode PNG: {e}"))?;
        let out = buf.into_inner();
        if out.len() > MAX_MEMO_IMAGE_BYTES {
            return Err(format!(
                "Encoded PNG exceeds {} MiB limit",
                MAX_MEMO_IMAGE_BYTES / (1024 * 1024)
            ));
        }
        out
    };
    let hash = sha256_hex(&png_bytes);
    Ok((png_bytes, hash, width, height))
}

pub fn repo_dir(root: &Path) -> PathBuf {
    root.join("repo")
}

pub fn local_dir(root: &Path) -> PathBuf {
    root.join("local")
}

pub fn repo_items_dir(root: &Path) -> PathBuf {
    repo_dir(root).join("items")
}

pub fn repo_images_dir(root: &Path) -> PathBuf {
    repo_dir(root).join("images")
}

pub fn local_items_dir(root: &Path) -> PathBuf {
    local_dir(root).join("local_items")
}

pub fn local_images_dir(root: &Path) -> PathBuf {
    local_dir(root).join("local_images")
}

pub fn usage_path(root: &Path) -> PathBuf {
    local_dir(root).join("usage.json")
}

pub fn resolve_image_path(root: &Path, hash: &str, local_only: bool) -> Option<PathBuf> {
    if validate_image_hash(hash).is_err() {
        return None;
    }
    let name = format!("{hash}.png");
    let primary = if local_only {
        local_images_dir(root).join(&name)
    } else {
        repo_images_dir(root).join(&name)
    };
    if primary.is_file() {
        return Some(primary);
    }
    let fallback = if local_only {
        repo_images_dir(root).join(&name)
    } else {
        local_images_dir(root).join(&name)
    };
    fallback.is_file().then_some(fallback)
}

/// Read-only snapshot loader for UI processes.
pub fn read_catalog(root: &Path) -> Result<MemoCatalog, String> {
    let mut map: BTreeMap<String, MemoItem> = BTreeMap::new();
    load_items_from_dir(&repo_items_dir(root), false, &mut map)?;
    load_items_from_dir(&local_items_dir(root), true, &mut map)?;
    let usage = read_usage(&usage_path(root))?;
    let items = map.into_values().filter(|item| !item.purged).collect();
    Ok(MemoCatalog { items, usage })
}

pub fn load_items_from_dir(
    dir: &Path,
    local_only: bool,
    out: &mut BTreeMap<String, MemoItem>,
) -> Result<(), String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("Cannot read {}: {err}", dir.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(mut item) = serde_json::from_slice::<MemoItem>(&bytes) else {
            continue;
        };
        if validate_id(&item.id).is_err() {
            continue;
        }
        item.local_only = local_only;
        if item.content_hash.is_empty() && !item.purged {
            item.content_hash = match item.kind {
                MemoKind::Image => item.image_hash.clone().unwrap_or_default(),
                MemoKind::Text | MemoKind::Code => text_content_hash(&item.content),
            };
        }
        out.insert(item.id.clone(), item);
    }
    Ok(())
}

fn read_usage(path: &Path) -> Result<UsageMap, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(UsageMap::new()),
        Err(err) => Err(format!("Cannot read {}: {err}", path.display())),
    }
}

struct StoreLock(fs::File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Single-writer memo store owned by `toolbox-host`.
pub struct MemoStore {
    root: PathBuf,
    _lock: StoreLock,
    items: BTreeMap<String, MemoItem>,
    usage: UsageMap,
    generation: u64,
}

impl MemoStore {
    pub fn open(root: PathBuf) -> Result<Self, String> {
        ensure_private_dir(&root)?;
        ensure_private_dir(&repo_items_dir(&root))?;
        ensure_private_dir(&repo_images_dir(&root))?;
        ensure_private_dir(&local_items_dir(&root))?;
        ensure_private_dir(&local_images_dir(&root))?;

        let lock_path = local_dir(&root).join("memos.lock");
        let lock_file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| format!("Cannot open memo lock {}: {e}", lock_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = lock_file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        lock_file
            .try_lock()
            .map_err(|e| format!("Another process holds the memo store lock: {e}"))?;

        let meta_path = repo_dir(&root).join("meta.json");
        if !meta_path.exists() {
            let bytes =
                serde_json::to_vec_pretty(&RepoMeta::default()).map_err(|e| e.to_string())?;
            write_atomic(&meta_path, &bytes)?;
        }

        let mut store = Self {
            root,
            _lock: StoreLock(lock_file),
            items: BTreeMap::new(),
            usage: UsageMap::new(),
            generation: 1,
        };
        store.reload()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn items(&self) -> &BTreeMap<String, MemoItem> {
        &self.items
    }

    pub fn usage(&self) -> &UsageMap {
        &self.usage
    }

    pub fn live_count(&self) -> usize {
        self.items.values().filter(|i| i.is_live()).count()
    }

    pub fn trash_count(&self) -> usize {
        self.items.values().filter(|i| i.is_trashed()).count()
    }

    pub fn get(&self, id: &str) -> Option<&MemoItem> {
        self.items.get(id)
    }

    pub fn reload(&mut self) -> Result<(), String> {
        let mut map = BTreeMap::new();
        load_items_from_dir(&repo_items_dir(&self.root), false, &mut map)?;
        load_items_from_dir(&local_items_dir(&self.root), true, &mut map)?;
        self.items = map;
        self.usage = read_usage(&usage_path(&self.root))?;
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(())
    }

    pub fn create(&mut self, draft: MemoDraft, now: u64) -> Result<CreateOutcome, String> {
        let title = sanitize_title(&draft.title);
        let tags = normalize_tags(&draft.tags);
        let (content, language, image_png, image_hash, image_width, image_height, content_hash) =
            prepare_draft_payload(&draft, None)?;

        if draft.dedup
            && let Some(existing_id) = self.find_live_duplicate(draft.kind, &content_hash)
        {
            self.record_use(&existing_id, now)?;
            let existing = self.items.get(&existing_id).cloned().unwrap();
            return Ok(CreateOutcome::Duplicate(existing));
        }

        let id = Uuid::new_v4().to_string();
        let item = MemoItem {
            id: id.clone(),
            kind: draft.kind,
            title,
            content,
            language,
            image_hash: image_hash.clone(),
            image_width,
            image_height,
            tags,
            pinned: draft.pinned,
            sensitive: draft.sensitive,
            local_only: draft.local_only,
            expand_template: draft.expand_template,
            created_at: now,
            updated_at: now,
            deleted_at: None,
            purged: false,
            content_hash,
        };

        if let (Some(bytes), Some(hash)) = (image_png, &image_hash) {
            self.write_image_bytes(hash, &bytes, item.local_only)?;
        }
        self.write_item(&item)?;
        self.items.insert(id, item.clone());
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(CreateOutcome::Created(item))
    }

    pub fn update(&mut self, id: &str, draft: MemoDraft, now: u64) -> Result<MemoItem, String> {
        validate_id(id)?;
        let prev = self
            .items
            .get(id)
            .filter(|i| !i.purged)
            .cloned()
            .ok_or_else(|| format!("Memo not found: {id}"))?;

        let title = sanitize_title(&draft.title);
        let tags = normalize_tags(&draft.tags);
        let (content, language, image_png, image_hash, image_width, image_height, content_hash) =
            prepare_draft_payload(&draft, Some(&prev))?;

        let mut updated = MemoItem {
            id: prev.id.clone(),
            kind: draft.kind,
            title,
            content,
            language,
            image_hash: image_hash.clone(),
            image_width,
            image_height,
            tags,
            pinned: draft.pinned,
            sensitive: draft.sensitive,
            local_only: draft.local_only,
            expand_template: draft.expand_template,
            created_at: prev.created_at,
            updated_at: now.max(prev.updated_at.saturating_add(1)),
            deleted_at: prev.deleted_at,
            purged: false,
            content_hash,
        };

        if let (Some(bytes), Some(hash)) = (image_png, &image_hash) {
            self.write_image_bytes(hash, &bytes, updated.local_only)?;
        } else if let Some(hash) = &image_hash {
            // If local_only flipped, copy existing image into the destination bucket.
            if prev.local_only != updated.local_only
                && let Some(src) = resolve_image_path(&self.root, hash, prev.local_only)
                && let Ok(bytes) = fs::read(&src)
            {
                self.write_image_bytes(hash, &bytes, updated.local_only)?;
            }
        }

        if prev.local_only && !updated.local_only {
            let _ = fs::remove_file(local_items_dir(&self.root).join(format!("{id}.json")));
        } else if !prev.local_only && updated.local_only {
            // Leave a purged tombstone in repo/ so remote machines remove it on sync.
            let tombstone = MemoItem {
                id: prev.id.clone(),
                created_at: prev.created_at,
                updated_at: updated.updated_at,
                deleted_at: Some(now),
                purged: true,
                local_only: false,
                ..Default::default()
            };
            self.write_item_to_dir(&repo_items_dir(&self.root), &tombstone)?;
        }

        updated.local_only = draft.local_only;
        self.write_item(&updated)?;
        self.items.insert(id.to_owned(), updated.clone());
        self.gc_orphan_images();
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(updated)
    }

    pub fn soft_delete(&mut self, id: &str, now: u64) -> Result<MemoItem, String> {
        validate_id(id)?;
        let Some(item) = self.items.get_mut(id) else {
            return Err(format!("Memo not found: {id}"));
        };
        if item.purged {
            return Err(format!("Memo already purged: {id}"));
        }
        item.deleted_at = Some(now);
        item.updated_at = now.max(item.updated_at.saturating_add(1));
        let cloned = item.clone();
        self.write_item(&cloned)?;
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(cloned)
    }

    pub fn restore(&mut self, id: &str, now: u64) -> Result<MemoItem, String> {
        validate_id(id)?;
        let Some(item) = self.items.get_mut(id) else {
            return Err(format!("Memo not found: {id}"));
        };
        if item.purged {
            return Err(format!("Memo cannot be restored after purge: {id}"));
        }
        item.deleted_at = None;
        item.updated_at = now.max(item.updated_at.saturating_add(1));
        let cloned = item.clone();
        self.write_item(&cloned)?;
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(cloned)
    }

    pub fn purge(&mut self, id: &str, now: u64) -> Result<(), String> {
        validate_id(id)?;
        let prev = self
            .items
            .get(id)
            .cloned()
            .ok_or_else(|| format!("Memo not found: {id}"))?;
        if prev.local_only {
            let _ = fs::remove_file(local_items_dir(&self.root).join(format!("{id}.json")));
            self.items.remove(id);
        } else {
            let tombstone = MemoItem {
                id: prev.id.clone(),
                created_at: prev.created_at,
                updated_at: now.max(prev.updated_at.saturating_add(1)),
                deleted_at: prev.deleted_at.or(Some(now)),
                purged: true,
                local_only: false,
                ..Default::default()
            };
            self.write_item(&tombstone)?;
            self.items.insert(id.to_owned(), tombstone);
        }
        self.usage.remove(id);
        self.save_usage()?;
        self.gc_orphan_images();
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(())
    }

    pub fn empty_trash(&mut self, now: u64) -> Result<usize, String> {
        let trashed_ids: Vec<String> = self
            .items
            .values()
            .filter(|i| i.is_trashed())
            .map(|i| i.id.clone())
            .collect();
        let count = trashed_ids.len();
        for id in trashed_ids {
            self.purge(&id, now)?;
        }
        Ok(count)
    }

    pub fn toggle_pin(&mut self, id: &str, now: u64) -> Result<MemoItem, String> {
        validate_id(id)?;
        let Some(item) = self.items.get_mut(id) else {
            return Err(format!("Memo not found: {id}"));
        };
        if !item.is_live() {
            return Err(format!("Cannot pin deleted memo: {id}"));
        }
        item.pinned = !item.pinned;
        item.updated_at = now.max(item.updated_at.saturating_add(1));
        let cloned = item.clone();
        self.write_item(&cloned)?;
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(cloned)
    }

    pub fn record_use(&mut self, id: &str, now: u64) -> Result<(), String> {
        let entry = self.usage.entry(id.to_owned()).or_default();
        entry.use_count = entry.use_count.saturating_add(1);
        entry.last_used_at = now;
        self.save_usage()?;
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(())
    }

    pub fn find_live_duplicate(&self, kind: MemoKind, content_hash: &str) -> Option<String> {
        if content_hash.is_empty() {
            return None;
        }
        self.items
            .values()
            .find(|item| {
                if !item.is_live() || item.content_hash != content_hash {
                    return false;
                }
                matches!(
                    (item.kind, kind),
                    (MemoKind::Image, MemoKind::Image)
                        | (
                            MemoKind::Text | MemoKind::Code,
                            MemoKind::Text | MemoKind::Code
                        )
                )
            })
            .map(|item| item.id.clone())
    }

    pub fn insert_synced_item(
        &mut self,
        item: MemoItem,
        image_bytes: Option<&[u8]>,
    ) -> Result<(), String> {
        validate_id(&item.id)?;
        if let (Some(bytes), Some(hash)) = (image_bytes, &item.image_hash) {
            self.write_image_bytes(hash, bytes, item.local_only)?;
        }
        self.write_item(&item)?;
        self.items.insert(item.id.clone(), item);
        self.generation = self.generation.wrapping_add(1).max(1);
        Ok(())
    }

    pub fn load_item_image_bytes(&self, item: &MemoItem) -> Result<Vec<u8>, String> {
        let hash = item
            .image_hash
            .as_deref()
            .ok_or("Memo does not reference an image")?;
        let path = resolve_image_path(&self.root, hash, item.local_only)
            .ok_or_else(|| format!("Image asset missing: {hash}"))?;
        fs::read(&path).map_err(|e| format!("Cannot read image {}: {e}", path.display()))
    }

    pub fn write_image_bytes(
        &self,
        hash: &str,
        bytes: &[u8],
        local_only: bool,
    ) -> Result<(), String> {
        validate_image_hash(hash)?;
        let dir = if local_only {
            local_images_dir(&self.root)
        } else {
            repo_images_dir(&self.root)
        };
        let path = dir.join(format!("{hash}.png"));
        if !path.exists() {
            write_atomic(&path, bytes)?;
        }
        Ok(())
    }

    fn write_item(&self, item: &MemoItem) -> Result<(), String> {
        let dir = if item.local_only {
            local_items_dir(&self.root)
        } else {
            repo_items_dir(&self.root)
        };
        self.write_item_to_dir(&dir, item)
    }

    fn write_item_to_dir(&self, dir: &Path, item: &MemoItem) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(item).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_atomic(&dir.join(format!("{}.json", item.id)), &bytes)
    }

    fn save_usage(&self) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(&self.usage).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        write_atomic(&usage_path(&self.root), &bytes)
    }

    pub fn gc_orphan_images(&self) {
        let mut repo_refs = HashSet::new();
        let mut local_refs = HashSet::new();
        for item in self.items.values() {
            if item.purged {
                continue;
            }
            if let Some(hash) = &item.image_hash {
                if item.local_only {
                    local_refs.insert(hash.as_str());
                } else {
                    repo_refs.insert(hash.as_str());
                }
            }
        }
        prune_unreferenced_images(&repo_images_dir(&self.root), &repo_refs);
        prune_unreferenced_images(&local_images_dir(&self.root), &local_refs);
    }
}

fn prune_unreferenced_images(dir: &Path, referenced: &HashSet<&str>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("png") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && !referenced.contains(stem)
        {
            let _ = fs::remove_file(path);
        }
    }
}

fn sanitize_title(title: &str) -> String {
    title.trim().chars().take(MAX_MEMO_TITLE_CHARS).collect()
}

type PreparedPayload = (
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<String>,
    Option<u32>,
    Option<u32>,
    String,
);

fn prepare_draft_payload(
    draft: &MemoDraft,
    previous: Option<&MemoItem>,
) -> Result<PreparedPayload, String> {
    match draft.kind {
        MemoKind::Text | MemoKind::Code => {
            if draft.content.is_empty() {
                return Err("Memo content cannot be empty".into());
            }
            if draft.content.len() > MAX_MEMO_TEXT_BYTES {
                return Err(format!(
                    "Memo text exceeds {} KiB limit",
                    MAX_MEMO_TEXT_BYTES / 1024
                ));
            }
            let language = if draft.kind == MemoKind::Code {
                draft
                    .language
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(32).collect())
                    .or_else(|| Some("plain".into()))
            } else {
                None
            };
            let hash = text_content_hash(&draft.content);
            Ok((
                draft.content.clone(),
                language,
                None,
                None,
                None,
                None,
                hash,
            ))
        }
        MemoKind::Image => {
            if let Some(path) = draft.image_path.as_deref().filter(|p| !p.trim().is_empty()) {
                let raw =
                    fs::read(path).map_err(|e| format!("Cannot read image file {path}: {e}"))?;
                let (png, hash, w, h) = normalize_png_bytes(&raw)?;
                Ok((
                    String::new(),
                    None,
                    Some(png),
                    Some(hash.clone()),
                    Some(w),
                    Some(h),
                    hash,
                ))
            } else if let Some(prev) = previous
                && prev.kind == MemoKind::Image
                && let Some(hash) = &prev.image_hash
            {
                Ok((
                    String::new(),
                    None,
                    None,
                    Some(hash.clone()),
                    prev.image_width,
                    prev.image_height,
                    hash.clone(),
                ))
            } else {
                Err("Image memo requires an image file".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]));
        let mut cursor = Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        cursor.into_inner()
    }

    #[test]
    fn crud_dedup_trash_and_local_only_transition() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = MemoStore::open(dir.path().to_path_buf()).unwrap();

        let draft = MemoDraft {
            kind: MemoKind::Text,
            title: "My Email".into(),
            content: "sean@example.com".into(),
            tags: vec!["#Work".into(), "work".into(), "contact".into()],
            dedup: true,
            ..Default::default()
        };
        let created = match store.create(draft.clone(), 100).unwrap() {
            CreateOutcome::Created(item) => item,
            CreateOutcome::Duplicate(_) => panic!("expected create"),
        };
        assert_eq!(created.tags, vec!["Work", "contact"]);
        assert_eq!(store.live_count(), 1);

        // Duplicate insert updates usage instead of duplicating.
        let dup = store.create(draft, 200).unwrap();
        assert!(matches!(dup, CreateOutcome::Duplicate(ref i) if i.id == created.id));
        assert_eq!(store.live_count(), 1);
        assert_eq!(store.usage().get(&created.id).unwrap().use_count, 1);

        // Soft delete -> trash -> restore -> purge.
        store.soft_delete(&created.id, 300).unwrap();
        assert_eq!(store.live_count(), 0);
        assert_eq!(store.trash_count(), 1);

        store.restore(&created.id, 400).unwrap();
        assert_eq!(store.live_count(), 1);

        // Flip synced -> local_only creates tombstone in repo/ and moves item to local/.
        let updated = store
            .update(
                &created.id,
                MemoDraft {
                    kind: MemoKind::Text,
                    title: "Secret".into(),
                    content: "sean@example.com".into(),
                    local_only: true,
                    ..Default::default()
                },
                500,
            )
            .unwrap();
        assert!(updated.local_only);
        assert!(
            local_items_dir(dir.path())
                .join(format!("{}.json", created.id))
                .exists()
        );
        let repo_tomb: MemoItem = serde_json::from_slice(
            &fs::read(repo_items_dir(dir.path()).join(format!("{}.json", created.id))).unwrap(),
        )
        .unwrap();
        assert!(repo_tomb.purged);
    }

    #[test]
    fn enforces_text_and_image_size_limits_and_gc() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = MemoStore::open(dir.path().to_path_buf()).unwrap();
        let too_big = MemoDraft {
            kind: MemoKind::Text,
            content: "a".repeat(MAX_MEMO_TEXT_BYTES + 1),
            ..Default::default()
        };
        assert!(store.create(too_big, 100).is_err());

        let img_path = dir.path().join("sample.png");
        fs::write(&img_path, sample_png()).unwrap();
        let created = match store
            .create(
                MemoDraft {
                    kind: MemoKind::Image,
                    title: "QR".into(),
                    image_path: Some(img_path.to_string_lossy().into_owned()),
                    ..Default::default()
                },
                100,
            )
            .unwrap()
        {
            CreateOutcome::Created(item) => item,
            _ => panic!("expected created"),
        };
        let hash = created.image_hash.clone().unwrap();
        assert!(
            repo_images_dir(dir.path())
                .join(format!("{hash}.png"))
                .exists()
        );

        store.purge(&created.id, 200).unwrap();
        assert!(
            !repo_images_dir(dir.path())
                .join(format!("{hash}.png"))
                .exists()
        );
    }
}
