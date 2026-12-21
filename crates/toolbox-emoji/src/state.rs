//! Persistent personal emoji state (`emoji/state.json`) isolated from `config.json`.
//!
//! Stores usage frecency, pinned favorites, and user-defined custom aliases so
//! everyday emoji picks never churn `config.json` or trigger dotfiles drift.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

const STATE_SCHEMA_VERSION: u32 = 1;
const MAX_STATE_BYTES: u64 = 1024 * 1024;
const MAX_HISTORY_ENTRIES: usize = 512;
const MAX_FAVORITES: usize = 128;
const MAX_CUSTOM_ALIAS_EMOJIS: usize = 512;
const MAX_ALIASES_PER_EMOJI: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageEntry {
    pub count: u32,
    pub last_used_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmojiState {
    pub schema_version: u32,
    pub usage: HashMap<String, UsageEntry>,
    pub favorites: Vec<String>,
    pub custom_aliases: HashMap<String, Vec<String>>,
}

impl Default for EmojiState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            usage: HashMap::new(),
            favorites: Vec::new(),
            custom_aliases: HashMap::new(),
        }
    }
}

/// Resolve the default `emoji/state.json` path beside the active `config.json`.
/// Respects `SEAN_TOOLBOX_CONFIG` automatically so desktop tests stay isolated.
pub fn default_state_path() -> PathBuf {
    let dir = toolbox_core::storage::default_config_path()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    dir.join("emoji").join("state.json")
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl EmojiState {
    pub fn load(path: &Path) -> Result<Self, String> {
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("Cannot stat emoji state {}: {e}", path.display())),
        };
        if meta.len() > MAX_STATE_BYTES {
            return Err(format!(
                "Emoji state {} exceeds {} bytes",
                path.display(),
                MAX_STATE_BYTES
            ));
        }
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Cannot read emoji state {}: {e}", path.display()))?;
        let mut state: Self = serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid emoji state {}: {e}", path.display()))?;
        if state.schema_version == 0 {
            state.schema_version = STATE_SCHEMA_VERSION;
        }
        state.normalize();
        Ok(state)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or_else(|| format!("Invalid emoji state path {}", path.display()))?;
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        let payload = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Cannot serialize emoji state: {e}"))?;
        let mut tmp = NamedTempFile::new_in(parent)
            .map_err(|e| format!("Cannot create temporary emoji state: {e}"))?;
        tmp.write_all(payload.as_bytes())
            .and_then(|_| tmp.flush())
            .map_err(|e| format!("Cannot write emoji state: {e}"))?;
        tmp.persist(path)
            .map_err(|e| format!("Cannot persist emoji state {}: {}", path.display(), e.error))?;
        Ok(())
    }

    pub fn record_use(&mut self, id: &str, now: u64) {
        let entry = self.usage.entry(id.to_owned()).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.last_used_epoch = now;
        if self.usage.len() > MAX_HISTORY_ENTRIES {
            let mut ranked: Vec<(String, f32)> = self
                .usage
                .iter()
                .map(|(k, v)| (k.clone(), frecency_for(v, now)))
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
            ranked.truncate(MAX_HISTORY_ENTRIES);
            let keep: std::collections::HashSet<String> =
                ranked.into_iter().map(|(k, _)| k).collect();
            self.usage.retain(|k, _| keep.contains(k));
        }
    }

    pub fn clear_history(&mut self) {
        self.usage.clear();
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|fav| fav == id)
    }

    /// Toggle favorite status; returns the new favorite state (`true` if now pinned).
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        if let Some(pos) = self.favorites.iter().position(|fav| fav == id) {
            self.favorites.remove(pos);
            false
        } else {
            if self.favorites.len() >= MAX_FAVORITES {
                self.favorites.pop();
            }
            self.favorites.insert(0, id.to_owned());
            true
        }
    }

    pub fn aliases_for(&self, id: &str) -> &[String] {
        self.custom_aliases
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Replace custom aliases for `id` (deduplicated, trimmed). Removes the key if empty.
    pub fn set_custom_aliases(&mut self, id: &str, aliases: Vec<String>) {
        let mut clean = Vec::new();
        for alias in aliases {
            let trimmed = alias.trim();
            if trimmed.is_empty() || trimmed.len() > 64 {
                continue;
            }
            if !clean
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
            {
                clean.push(trimmed.to_owned());
            }
            if clean.len() >= MAX_ALIASES_PER_EMOJI {
                break;
            }
        }
        if clean.is_empty() {
            self.custom_aliases.remove(id);
        } else {
            if !self.custom_aliases.contains_key(id)
                && self.custom_aliases.len() >= MAX_CUSTOM_ALIAS_EMOJIS
            {
                return;
            }
            self.custom_aliases.insert(id.to_owned(), clean);
        }
    }

    pub fn add_custom_alias(&mut self, id: &str, alias: &str) {
        let mut current = self.aliases_for(id).to_vec();
        current.push(alias.to_owned());
        self.set_custom_aliases(id, current);
    }

    pub fn remove_custom_aliases(&mut self, id: &str) {
        self.custom_aliases.remove(id);
    }

    pub fn frecency(&self, id: &str, now: u64) -> f32 {
        self.usage
            .get(id)
            .map(|u| frecency_for(u, now))
            .unwrap_or(0.0)
    }

    fn normalize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.favorites
            .retain(|id| !id.is_empty() && seen.insert(id.clone()));
        self.favorites.truncate(MAX_FAVORITES);
        self.custom_aliases.retain(|id, aliases| {
            aliases.retain(|a| !a.trim().is_empty() && a.len() <= 64);
            !id.is_empty() && !aliases.is_empty()
        });
    }
}

/// Exponential-decay frecency score balancing use count and recency (half-life ~14 days).
pub fn frecency_for(entry: &UsageEntry, now: u64) -> f32 {
    if entry.count == 0 {
        return 0.0;
    }
    let age_days = now.saturating_sub(entry.last_used_epoch) as f32 / 86_400.0;
    let decay = 0.5_f32.powf(age_days / 14.0);
    (1.0 + (entry.count as f32).ln()) * (0.25 + 0.75 * decay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_and_tracks_frecency_favorites_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("emoji").join("state.json");

        let mut state = EmojiState::load(&path).unwrap();
        assert!(state.usage.is_empty());

        let now = 1_750_000_000;
        state.record_use("1f680", now - 86_400 * 30);
        state.record_use("1f602", now - 60);
        assert!(state.frecency("1f602", now) > state.frecency("1f680", now));

        assert!(state.toggle_favorite("1f680"));
        assert!(state.is_favorite("1f680"));
        state.add_custom_alias("1f921", "小丑竟是我自己");
        state.add_custom_alias("1f921", "  小丑竟是我自己 ");
        assert_eq!(state.aliases_for("1f921"), &["小丑竟是我自己"]);

        state.save(&path).unwrap();
        let reloaded = EmojiState::load(&path).unwrap();
        assert_eq!(reloaded, state);
    }
}
