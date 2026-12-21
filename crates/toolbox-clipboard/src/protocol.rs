//! Wire protocol carried inside the Noise transport.

use crate::frame::{Frame, FrameError};
use crate::model::{BlobMeta, Manifest};
use serde::{Deserialize, Serialize};

pub const PROTO_VERSION: u16 = 4;
pub const MAX_MANIFEST_ENTRIES: usize = 4096;
pub const MAX_PATH_BYTES: usize = 1024;
pub const MAX_ID_BYTES: usize = 64;

/// Validate a peer-supplied offer/transfer identifier before using it in cache
/// paths or clipboard metadata. Rejects path traversal, separators, dots, and
/// control characters.
pub fn validate_transfer_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err("invalid transfer id length".into());
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("unsafe transfer id: {id}"));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlobKind {
    Text,
    Html,
    Image,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    Hello {
        proto_version: u16,
        device_id: String,
        host_name: String,
    },
    /// Text, HTML and/or an image. `Chunk`/`End` frames with the same id
    /// follow immediately.
    Offer {
        id: String,
        text: Option<BlobMeta>,
        html: Option<BlobMeta>,
        image: Option<BlobMeta>,
    },
    /// Files copied on the sender. Only the manifest travels; the receiver
    /// sends `Fetch` when an application pastes.
    FileOffer {
        id: String,
        files: Manifest,
    },
    /// Ask the sender for the files of a `FileOffer`.
    Fetch {
        id: String,
    },
    /// The sender cannot serve a fetch (newer copy, source files changed, …).
    FetchFailed {
        id: String,
        message: String,
    },
    /// A binary chunk follows in the frame payload. `offset` is the absolute
    /// offset in the concatenated payload for this kind; for files it is the
    /// offset in the concatenation described by the manifest.
    Chunk {
        id: String,
        kind: BlobKind,
        offset: u64,
    },
    End {
        id: String,
        kind: BlobKind,
    },
    Cancel {
        id: String,
    },
    /// Sent every heartbeat; any inbound frame keeps the connection alive.
    Ping,
}

impl Message {
    pub fn frame(&self) -> Result<Frame, FrameError> {
        Frame::control(self)
    }

    pub fn chunk_frame(&self, data: Vec<u8>) -> Result<Frame, FrameError> {
        Frame::with_data(self, data)
    }

    pub fn from_frame(frame: &Frame) -> Result<Self, FrameError> {
        frame.json()
    }
}

impl Manifest {
    pub fn validate(&self) -> Result<(), String> {
        if self.entries.is_empty() {
            return Err("manifest contains no files".into());
        }
        if self.entries.len() > MAX_MANIFEST_ENTRIES {
            return Err(format!(
                "too many files: {} (max {MAX_MANIFEST_ENTRIES})",
                self.entries.len()
            ));
        }
        let mut total = 0u64;
        let mut seen = std::collections::HashSet::new();
        let mut dir_prefixes = std::collections::HashSet::new();
        for entry in &self.entries {
            if entry.path.is_empty() || entry.path.len() > MAX_PATH_BYTES {
                return Err("invalid file path length".into());
            }
            if entry.path.starts_with('/')
                || entry.path.contains('\\')
                || entry.path.contains('\0')
                || entry
                    .path
                    .chars()
                    .any(|c| c.is_control() || "<>:\"|?*".contains(c))
            {
                return Err(format!("unsafe file path: {}", entry.path));
            }
            let parts: Vec<&str> = entry.path.split('/').collect();
            if parts.iter().any(|part| {
                part.is_empty() || *part == "." || *part == ".." || part.ends_with([' ', '.'])
            }) {
                return Err(format!("unsafe file path: {}", entry.path));
            }
            // Reject case-insensitive collisions so Linux -> Windows transfers
            // never overwrite two distinct files into one NTFS entry.
            let lower = entry.path.to_lowercase();
            if !seen.insert(lower) {
                return Err(format!("duplicate or colliding file path: {}", entry.path));
            }
            let mut prefix = String::new();
            for part in &parts[..parts.len() - 1] {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(&part.to_lowercase());
                dir_prefixes.insert(prefix.clone());
            }
            total = total
                .checked_add(entry.size)
                .ok_or_else(|| "file size overflow".to_string())?;
        }
        for entry in &self.entries {
            if dir_prefixes.contains(&entry.path.to_lowercase()) {
                return Err(format!(
                    "file path collides with directory prefix: {}",
                    entry.path
                ));
            }
        }
        if total != self.total_size {
            return Err("manifest total does not match entries".into());
        }
        Ok(())
    }

    /// Map a concatenated offset to `(entry index, offset within entry)`.
    pub fn locate(&self, offset: u64) -> Option<(usize, u64)> {
        let mut start = 0u64;
        for (index, entry) in self.entries.iter().enumerate() {
            let end = start.checked_add(entry.size)?;
            if offset < end {
                return Some((index, offset - start));
            }
            start = end;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileEntry;

    #[test]
    fn every_message_round_trips_through_a_frame() {
        let messages = [
            Message::Hello {
                proto_version: PROTO_VERSION,
                device_id: "u26".into(),
                host_name: "u26".into(),
            },
            Message::Offer {
                id: "abc".into(),
                text: Some(BlobMeta {
                    size: 3,
                    hash: "00".into(),
                }),
                html: None,
                image: None,
            },
            Message::FileOffer {
                id: "def".into(),
                files: Manifest {
                    entries: vec![FileEntry {
                        path: "a".into(),
                        size: 1,
                    }],
                    total_size: 1,
                },
            },
            Message::Fetch { id: "def".into() },
            Message::FetchFailed {
                id: "def".into(),
                message: "source is offline".into(),
            },
            Message::Chunk {
                id: "abc".into(),
                kind: BlobKind::Text,
                offset: 0,
            },
            Message::End {
                id: "abc".into(),
                kind: BlobKind::Text,
            },
            Message::Cancel { id: "abc".into() },
            Message::Ping,
        ];
        for message in messages {
            let frame = message.frame().unwrap();
            assert_eq!(Message::from_frame(&frame).unwrap(), message);
        }
    }

    #[test]
    fn manifest_locate_maps_concatenated_offsets() {
        let manifest = Manifest {
            entries: vec![
                FileEntry {
                    path: "a".into(),
                    size: 3,
                },
                FileEntry {
                    path: "b/c".into(),
                    size: 2,
                },
            ],
            total_size: 5,
        };
        assert_eq!(manifest.locate(0), Some((0, 0)));
        assert_eq!(manifest.locate(2), Some((0, 2)));
        assert_eq!(manifest.locate(3), Some((1, 0)));
        assert_eq!(manifest.locate(5), None);
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn manifest_rejects_parent_and_absolute_paths() {
        for path in ["../x", "/etc/passwd", "a\\b", "a//b", "", "a/./b", "a\nb"] {
            let manifest = Manifest {
                entries: vec![FileEntry {
                    path: path.into(),
                    size: 1,
                }],
                total_size: 1,
            };
            assert!(manifest.validate().is_err(), "{path}");
        }
    }

    #[test]
    fn manifest_rejects_empty_case_collisions_and_prefix_collisions() {
        assert!(Manifest::default().validate().is_err());

        let case_collision = Manifest {
            entries: vec![
                FileEntry {
                    path: "dir/Readme.md".into(),
                    size: 1,
                },
                FileEntry {
                    path: "dir/readme.md".into(),
                    size: 2,
                },
            ],
            total_size: 3,
        };
        assert!(case_collision.validate().is_err());

        let prefix_collision = Manifest {
            entries: vec![
                FileEntry {
                    path: "dir/item".into(),
                    size: 1,
                },
                FileEntry {
                    path: "dir/ITEM/child.txt".into(),
                    size: 2,
                },
            ],
            total_size: 3,
        };
        assert!(prefix_collision.validate().is_err());
    }

    #[test]
    fn transfer_id_validation_rejects_traversal_and_absolute_paths() {
        assert!(validate_transfer_id("0123456789abcdef").is_ok());
        assert!(validate_transfer_id("offer_1-a").is_ok());
        for bad in [
            "",
            "..",
            "../escape",
            "/etc/passwd",
            "C:/Windows",
            "a/b",
            "a\\b",
            "id.tmp",
            "a\0b",
        ] {
            assert!(validate_transfer_id(bad).is_err(), "{bad}");
        }
    }
}
