//! Native ZIP and JSON backup export/import using `flate2` + `crc32fast`.
//! No extra archive crates are required.

use crate::storage::{
    CreateOutcome, MemoStore, normalize_png_bytes, normalize_tags, text_content_hash,
    validate_image_hash, write_atomic,
};
use crc32fast::Hasher as Crc32;
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::Path,
};
use toolbox_core::memos::{
    MAX_MEMO_IMAGE_BYTES, MAX_MEMO_TEXT_BYTES, MEMO_SCHEMA_VERSION, MemoDraft, MemoItem, MemoKind,
};

const MAX_IMPORT_JSON_BYTES: usize = 32 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub imported: usize,
    pub skipped_duplicates: usize,
    pub skipped_invalid: usize,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct BackupEnvelope {
    schema_version: u32,
    exported_at: u64,
    items: Vec<MemoItem>,
}

/// Export all live (non-deleted) memos to a JSON file.
pub fn export_json(store: &MemoStore, path: &Path, now: u64) -> Result<usize, String> {
    let items: Vec<MemoItem> = store
        .items()
        .values()
        .filter(|i| i.is_live())
        .cloned()
        .collect();
    let count = items.len();
    let envelope = BackupEnvelope {
        schema_version: MEMO_SCHEMA_VERSION,
        exported_at: now,
        items,
    };
    let mut bytes = serde_json::to_vec_pretty(&envelope).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)?;
    Ok(count)
}

/// Export all live memos and their referenced PNG images into a standard ZIP archive.
pub fn export_zip(store: &MemoStore, path: &Path, now: u64) -> Result<usize, String> {
    let items: Vec<MemoItem> = store
        .items()
        .values()
        .filter(|i| i.is_live())
        .cloned()
        .collect();
    let count = items.len();
    let envelope = BackupEnvelope {
        schema_version: MEMO_SCHEMA_VERSION,
        exported_at: now,
        items: items.clone(),
    };
    let json_bytes = serde_json::to_vec_pretty(&envelope).map_err(|e| e.to_string())?;

    let mut entries: Vec<(String, Vec<u8>, bool)> = vec![("memos.json".into(), json_bytes, true)];
    let mut added_images = std::collections::HashSet::new();
    for item in &items {
        if item.kind == MemoKind::Image
            && let Some(hash) = &item.image_hash
            && added_images.insert(hash.clone())
            && let Ok(img_bytes) = store.load_item_image_bytes(item)
        {
            entries.push((format!("images/{hash}.png"), img_bytes, false));
        }
    }

    let zip_bytes = build_zip(&entries)?;
    write_atomic(path, &zip_bytes)?;
    Ok(count)
}

/// Import memos from a `.zip` or `.json` backup file, deduplicating by content hash.
pub fn import_file(store: &mut MemoStore, path: &Path, now: u64) -> Result<ImportSummary, String> {
    let raw = fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let is_zip = raw.len() >= 4 && &raw[..4] == b"PK\x03\x04";
    if is_zip {
        import_zip_bytes(store, &raw, now)
    } else {
        import_json_bytes(store, &raw, &HashMap::new(), now)
    }
}

fn import_zip_bytes(store: &mut MemoStore, raw: &[u8], now: u64) -> Result<ImportSummary, String> {
    let entries = parse_zip(raw)?;
    let json_bytes = entries
        .get("memos.json")
        .ok_or("ZIP archive is missing memos.json")?;
    let mut images = HashMap::new();
    for (name, data) in &entries {
        if let Some(rest) = name.strip_prefix("images/")
            && let Some(hash) = rest.strip_suffix(".png")
            && validate_image_hash(hash).is_ok()
        {
            images.insert(hash.to_owned(), data.clone());
        }
    }
    import_json_bytes(store, json_bytes, &images, now)
}

fn import_json_bytes(
    store: &mut MemoStore,
    json_bytes: &[u8],
    images: &HashMap<String, Vec<u8>>,
    now: u64,
) -> Result<ImportSummary, String> {
    if json_bytes.len() > MAX_IMPORT_JSON_BYTES {
        return Err("Backup JSON exceeds 32 MiB limit".into());
    }
    let items: Vec<MemoItem> = if let Ok(env) = serde_json::from_slice::<BackupEnvelope>(json_bytes)
    {
        env.items
    } else {
        serde_json::from_slice::<Vec<MemoItem>>(json_bytes)
            .map_err(|e| format!("Invalid memo backup JSON: {e}"))?
    };

    let mut summary = ImportSummary::default();
    for item in items {
        if !item.is_live() {
            continue;
        }
        match item.kind {
            MemoKind::Text | MemoKind::Code => {
                if item.content.is_empty() || item.content.len() > MAX_MEMO_TEXT_BYTES {
                    summary.skipped_invalid += 1;
                    continue;
                }
                let draft = MemoDraft {
                    kind: item.kind,
                    title: item.title,
                    content: item.content,
                    image_path: None,
                    language: item.language,
                    tags: normalize_tags(&item.tags),
                    pinned: item.pinned,
                    sensitive: item.sensitive,
                    local_only: item.local_only,
                    expand_template: item.expand_template,
                    dedup: true,
                };
                match store.create(draft, now) {
                    Ok(CreateOutcome::Created(_)) => summary.imported += 1,
                    Ok(CreateOutcome::Duplicate(_)) => summary.skipped_duplicates += 1,
                    Err(_) => summary.skipped_invalid += 1,
                }
            }
            MemoKind::Image => {
                let Some(hash) = item.image_hash.as_deref() else {
                    summary.skipped_invalid += 1;
                    continue;
                };
                let Some(img_raw) = images.get(hash) else {
                    summary.skipped_invalid += 1;
                    continue;
                };
                let Ok((png, actual_hash, w, h)) = normalize_png_bytes(img_raw) else {
                    summary.skipped_invalid += 1;
                    continue;
                };
                if store
                    .find_live_duplicate(MemoKind::Image, &actual_hash)
                    .is_some()
                {
                    summary.skipped_duplicates += 1;
                    continue;
                }
                let new_item = MemoItem {
                    id: uuid::Uuid::new_v4().to_string(),
                    kind: MemoKind::Image,
                    title: item.title,
                    content: String::new(),
                    language: None,
                    image_hash: Some(actual_hash.clone()),
                    image_width: Some(w),
                    image_height: Some(h),
                    tags: normalize_tags(&item.tags),
                    pinned: item.pinned,
                    sensitive: item.sensitive,
                    local_only: item.local_only,
                    expand_template: false,
                    created_at: now,
                    updated_at: now,
                    deleted_at: None,
                    purged: false,
                    content_hash: actual_hash,
                };
                if store.insert_synced_item(new_item, Some(&png)).is_ok() {
                    summary.imported += 1;
                } else {
                    summary.skipped_invalid += 1;
                }
            }
        }
    }
    let _ = text_content_hash;
    Ok(summary)
}

// --- Minimal standard ZIP reader/writer (store + deflate, 32-bit PKZIP) ---

struct CentralEntry {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    local_offset: u32,
}

fn build_zip(entries: &[(String, Vec<u8>, bool)]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data, compress) in entries {
        let name_bytes = name.as_bytes();
        let mut crc_hasher = Crc32::new();
        crc_hasher.update(data);
        let crc = crc_hasher.finalize();

        let (method, payload) = if *compress {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
            encoder
                .write_all(data)
                .and_then(|()| encoder.finish())
                .map_err(|e| format!("ZIP compress error: {e}"))?;
            // Re-run cleanly into owned vec.
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(data).map_err(|e| e.to_string())?;
            let compressed = enc.finish().map_err(|e| e.to_string())?;
            (8u16, compressed)
        } else {
            (0u16, data.clone())
        };

        let local_offset = u32::try_from(out.len()).map_err(|_| "ZIP exceeds 4 GiB")?;
        let comp_len = u32::try_from(payload.len()).map_err(|_| "ZIP entry too large")?;
        let uncomp_len = u32::try_from(data.len()).map_err(|_| "ZIP entry too large")?;
        let name_len = u16::try_from(name_bytes.len()).map_err(|_| "ZIP entry name too long")?;

        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&payload);

        central.push(CentralEntry {
            name: name_bytes.to_vec(),
            method,
            crc,
            compressed_size: comp_len,
            uncompressed_size: uncomp_len,
            local_offset,
        });
    }

    let cd_offset = u32::try_from(out.len()).map_err(|_| "ZIP exceeds 4 GiB")?;
    for entry in &central {
        out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version made by
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&entry.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&entry.crc.to_le_bytes());
        out.extend_from_slice(&entry.compressed_size.to_le_bytes());
        out.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
        out.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(&0u16.to_le_bytes()); // comment
        out.extend_from_slice(&0u16.to_le_bytes()); // disk start
        out.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        out.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        out.extend_from_slice(&entry.local_offset.to_le_bytes());
        out.extend_from_slice(&entry.name);
    }
    let cd_size = u32::try_from(out.len()).map_err(|_| "ZIP exceeds 4 GiB")? - cd_offset;
    let total_entries = u16::try_from(central.len()).map_err(|_| "Too many ZIP entries")?;

    // End of central directory
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&total_entries.to_le_bytes());
    out.extend_from_slice(&total_entries.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    Ok(out)
}

fn read_u16(buf: &[u8], off: usize) -> Result<u16, String> {
    let slice = buf.get(off..off + 2).ok_or("Truncated ZIP archive")?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(buf: &[u8], off: usize) -> Result<u32, String> {
    let slice = buf.get(off..off + 4).ok_or("Truncated ZIP archive")?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn parse_zip(buf: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    // Locate EOCD signature scanning backward up to 65 KiB + 22 bytes.
    let min_pos = buf.len().saturating_sub(65_557);
    let mut eocd = None;
    if buf.len() >= 22 {
        for pos in (min_pos..=buf.len() - 22).rev() {
            if &buf[pos..pos + 4] == b"PK\x05\x06" {
                eocd = Some(pos);
                break;
            }
        }
    }
    let eocd = eocd.ok_or("Invalid ZIP: missing end of central directory")?;
    let entry_count = usize::from(read_u16(buf, eocd + 10)?);
    if entry_count > MAX_ZIP_ENTRIES {
        return Err("ZIP contains too many entries".into());
    }
    let cd_offset = read_u32(buf, eocd + 16)? as usize;

    let mut pos = cd_offset;
    let mut out = HashMap::new();
    for _ in 0..entry_count {
        if buf.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err("Invalid ZIP central directory header".into());
        }
        let method = read_u16(buf, pos + 10)?;
        let expected_crc = read_u32(buf, pos + 16)?;
        let comp_size = read_u32(buf, pos + 20)? as usize;
        let uncomp_size = read_u32(buf, pos + 24)? as usize;
        let name_len = usize::from(read_u16(buf, pos + 28)?);
        let extra_len = usize::from(read_u16(buf, pos + 30)?);
        let comment_len = usize::from(read_u16(buf, pos + 32)?);
        let local_off = read_u32(buf, pos + 42)? as usize;
        let name_bytes = buf
            .get(pos + 46..pos + 46 + name_len)
            .ok_or("Truncated ZIP entry name")?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| "ZIP entry name is not valid UTF-8")?
            .to_owned();
        pos = pos + 46 + name_len + extra_len + comment_len;

        if name.starts_with('/') || name.contains("..") || name.contains('\\') {
            return Err(format!("Unsafe ZIP entry path: {name}"));
        }
        let max_size = if name == "memos.json" {
            MAX_IMPORT_JSON_BYTES
        } else {
            MAX_MEMO_IMAGE_BYTES
        };
        if uncomp_size > max_size {
            return Err(format!("ZIP entry exceeds size limit: {name}"));
        }

        if buf.get(local_off..local_off + 4) != Some(b"PK\x03\x04") {
            return Err("Invalid ZIP local header".into());
        }
        let local_name_len = usize::from(read_u16(buf, local_off + 26)?);
        let local_extra_len = usize::from(read_u16(buf, local_off + 28)?);
        let data_start = local_off + 30 + local_name_len + local_extra_len;
        let compressed = buf
            .get(data_start..data_start + comp_size)
            .ok_or("Truncated ZIP entry data")?;

        let data = match method {
            0 => compressed.to_vec(),
            8 => {
                let mut decoder = DeflateDecoder::new(compressed).take((max_size + 1) as u64);
                let mut decoded = Vec::with_capacity(uncomp_size.min(1024 * 1024));
                decoder
                    .read_to_end(&mut decoded)
                    .map_err(|e| format!("ZIP inflate error: {e}"))?;
                if decoded.len() > max_size {
                    return Err(format!(
                        "ZIP entry exceeds size limit after inflate: {name}"
                    ));
                }
                decoded
            }
            _ => return Err(format!("Unsupported ZIP compression method: {method}")),
        };
        let mut crc = Crc32::new();
        crc.update(&data);
        if crc.finalize() != expected_crc {
            return Err(format!("ZIP CRC mismatch for {name}"));
        }
        out.insert(name, data);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(3, 3, image::Rgba([255, 0, 128, 255]));
        let mut cursor = Cursor::new(Vec::new());
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        cursor.into_inner()
    }

    #[test]
    fn round_trips_zip_backup_with_images_and_deduplicates_on_reimport() {
        let src_dir = tempfile::tempdir().unwrap();
        let mut src = MemoStore::open(src_dir.path().to_path_buf()).unwrap();
        src.create(
            MemoDraft {
                kind: MemoKind::Code,
                title: "Git log".into(),
                content: "git log --oneline -n 10".into(),
                language: Some("bash".into()),
                tags: vec!["git".into()],
                ..Default::default()
            },
            100,
        )
        .unwrap();
        let img_file = src_dir.path().join("img.png");
        fs::write(&img_file, sample_png()).unwrap();
        src.create(
            MemoDraft {
                kind: MemoKind::Image,
                title: "Avatar".into(),
                image_path: Some(img_file.to_string_lossy().into_owned()),
                tags: vec!["img".into()],
                ..Default::default()
            },
            101,
        )
        .unwrap();

        let zip_path = src_dir.path().join("backup.zip");
        assert_eq!(export_zip(&src, &zip_path, 200).unwrap(), 2);

        let dst_dir = tempfile::tempdir().unwrap();
        let mut dst = MemoStore::open(dst_dir.path().to_path_buf()).unwrap();
        let first = import_file(&mut dst, &zip_path, 300).unwrap();
        assert_eq!(
            first,
            ImportSummary {
                imported: 2,
                skipped_duplicates: 0,
                skipped_invalid: 0
            }
        );
        assert_eq!(dst.live_count(), 2);

        let second = import_file(&mut dst, &zip_path, 400).unwrap();
        assert_eq!(
            second,
            ImportSummary {
                imported: 0,
                skipped_duplicates: 2,
                skipped_invalid: 0
            }
        );
    }
}
