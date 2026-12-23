//! Tier 2 offline multilingual semantic search powered by pure-Rust `tract-onnx`
//! supporting multiple XLM-RoBERTa / GTE int8 quantized embedding models:
//! - `Snowflake/snowflake-arctic-embed-m-v2.0` (Apache-2.0, 768d, CLS pooling, balanced default)
//! - `onnx-community/bge-m3-ONNX` (MIT, 1024d, CLS pooling, maximum Chinese/English precision)
//! - `Xenova/multilingual-e5-small` (MIT, 384d, mean pooling, lightweight & fastest)
//!
//! Features on-demand Hugging Face / mirror download, SentencePiece Unigram tokenization
//! with NFKC fullwidth normalization, parallel corpus vector indexing (`seq=64`), fast
//! query inference (`seq=32`), and z-score calibrated confidence filtering.

use crate::catalog::Catalog;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use toolbox_core::EmojiSemanticModel;
use tract_onnx::prelude::*;

const DEFAULT_HUBS: &[&str] = &["https://huggingface.co", "https://hf-mirror.com"];
const MODEL_FILE: &str = "model_int8.onnx";
const TOKENIZER_FILE: &str = "tokenizer.json";
const CORPUS_INDEX_FILE: &str = "corpus-v2.bin";
const LEGACY_CORPUS_INDEX_FILE: &str = "corpus-v1.bin";
const CORPUS_MAGIC: &[u8; 8] = b"STBEMJ02";
const QUERY_SEQ_LEN: usize = 32;
const PASSAGE_SEQ_LEN: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoolingMode {
    Mean,
    Cls,
}

struct ModelAsset {
    remote_path: &'static str,
    local_name: &'static str,
    expected_bytes: u64,
}

struct ModelSpec {
    dir_name: &'static str,
    repo: &'static str,
    dim: usize,
    pooling: PoolingMode,
    query_prefix: &'static str,
    passage_prefix: &'static str,
    assets: &'static [ModelAsset],
}

const ASSETS_ARCTIC_M_V2: &[ModelAsset] = &[
    ModelAsset {
        remote_path: "onnx/model_int8.onnx",
        local_name: MODEL_FILE,
        expected_bytes: 310_916_060,
    },
    ModelAsset {
        remote_path: "tokenizer.json",
        local_name: TOKENIZER_FILE,
        expected_bytes: 17_083_009,
    },
];

const ASSETS_BGE_M3: &[ModelAsset] = &[
    ModelAsset {
        remote_path: "onnx/model_int8.onnx",
        local_name: MODEL_FILE,
        expected_bytes: 568_479_395,
    },
    ModelAsset {
        remote_path: "tokenizer.json",
        local_name: TOKENIZER_FILE,
        expected_bytes: 17_082_799,
    },
];

const ASSETS_E5_SMALL: &[ModelAsset] = &[
    ModelAsset {
        remote_path: "onnx/model_int8.onnx",
        local_name: MODEL_FILE,
        expected_bytes: 118_054_593,
    },
    ModelAsset {
        remote_path: "tokenizer.json",
        local_name: TOKENIZER_FILE,
        expected_bytes: 17_082_730,
    },
];

fn spec_for(model: EmojiSemanticModel) -> ModelSpec {
    match model {
        EmojiSemanticModel::ArcticEmbedMV2 => ModelSpec {
            dir_name: "snowflake-arctic-embed-m-v2-int8",
            repo: "Snowflake/snowflake-arctic-embed-m-v2.0",
            dim: 768,
            pooling: PoolingMode::Cls,
            query_prefix: "query: ",
            passage_prefix: "",
            assets: ASSETS_ARCTIC_M_V2,
        },
        EmojiSemanticModel::BgeM3 => ModelSpec {
            dir_name: "bge-m3-int8",
            repo: "onnx-community/bge-m3-ONNX",
            dim: 1024,
            pooling: PoolingMode::Cls,
            query_prefix: "",
            passage_prefix: "",
            assets: ASSETS_BGE_M3,
        },
        EmojiSemanticModel::MultilingualE5Small => ModelSpec {
            dir_name: "multilingual-e5-small-int8",
            repo: "Xenova/multilingual-e5-small",
            dim: 384,
            pooling: PoolingMode::Mean,
            query_prefix: "query: ",
            passage_prefix: "passage: ",
            assets: ASSETS_E5_SMALL,
        },
    }
}

pub fn expected_total_bytes(model: EmojiSemanticModel) -> u64 {
    spec_for(model)
        .assets
        .iter()
        .map(|a| a.expected_bytes)
        .sum()
}

/// Resolve the application-managed directory where offline emoji semantic models live.
pub fn default_models_root() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return local.join("SeanToolbox").join("emoji-models");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return home
                .join("Library")
                .join("Application Support")
                .join("SeanToolbox")
                .join("emoji-models");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return xdg.join("sean-toolbox").join("emoji-models");
        }
        if let Some(home) = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return home
                .join(".local")
                .join("share")
                .join("sean-toolbox")
                .join("emoji-models");
        }
    }
    std::env::temp_dir().join("sean-toolbox-emoji-models")
}

pub fn pack_dir(models_root: &Path, model: EmojiSemanticModel) -> PathBuf {
    models_root.join(spec_for(model).dir_name)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticModelInfo {
    pub model: EmojiSemanticModel,
    pub installed: bool,
    pub indexed: bool,
    pub disk_bytes: u64,
    pub expected_bytes: u64,
    pub path: String,
}

/// Inspect whether a specific offline semantic model pack (and v2 corpus vector cache) is installed.
pub fn model_status(models_root: &Path, model: EmojiSemanticModel) -> SemanticModelInfo {
    let spec = spec_for(model);
    let dir = pack_dir(models_root, model);
    let mut installed = true;
    let mut disk_bytes = 0u64;
    for asset in spec.assets {
        let path = dir.join(asset.local_name);
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() >= asset.expected_bytes / 2 => {
                disk_bytes += meta.len();
            }
            _ => {
                installed = false;
            }
        }
    }
    let index_path = dir.join(CORPUS_INDEX_FILE);
    let indexed = match fs::metadata(&index_path) {
        Ok(meta) if meta.is_file() && meta.len() > 32 => {
            disk_bytes += meta.len();
            true
        }
        _ => false,
    };
    SemanticModelInfo {
        model,
        installed,
        indexed,
        disk_bytes,
        expected_bytes: expected_total_bytes(model),
        path: dir.to_string_lossy().into_owned(),
    }
}

/// Inspect all supported semantic models in display order.
pub fn all_model_statuses(models_root: &Path) -> Vec<SemanticModelInfo> {
    EmojiSemanticModel::ALL
        .iter()
        .map(|&m| model_status(models_root, m))
        .collect()
}

/// Resolve the active installed model: prefers `configured`, falling back to the highest-precision
/// installed model so upgrading users who already downloaded a previous pack keep working seamlessly.
pub fn resolve_installed_model(
    models_root: &Path,
    configured: EmojiSemanticModel,
) -> Option<EmojiSemanticModel> {
    if model_status(models_root, configured).installed {
        return Some(configured);
    }
    const FALLBACK_PRIORITY: &[EmojiSemanticModel] = &[
        EmojiSemanticModel::BgeM3,
        EmojiSemanticModel::ArcticEmbedMV2,
        EmojiSemanticModel::MultilingualE5Small,
    ];
    FALLBACK_PRIORITY
        .iter()
        .copied()
        .find(|&m| m != configured && model_status(models_root, m).installed)
}

/// Delete a downloaded semantic model pack and its vector cache to reclaim disk space.
pub fn delete_model(models_root: &Path, model: EmojiSemanticModel) -> Result<(), String> {
    let dir = pack_dir(models_root, model);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("Failed to remove {}: {e}", dir.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub current_file: String,
    pub percent: u8,
}

/// Download a semantic model pack and immediately build its cached v2 corpus vector index.
pub fn download_and_index<F>(
    models_root: &Path,
    model: EmojiSemanticModel,
    custom_mirror: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<SemanticModelInfo, String>
where
    F: FnMut(DownloadProgress),
{
    let spec = spec_for(model);
    let dir = pack_dir(models_root, model);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;

    let mut hubs: Vec<String> = Vec::new();
    if let Some(m) = custom_mirror.map(str::trim).filter(|s| !s.is_empty()) {
        hubs.push(m.trim_end_matches('/').to_owned());
    }
    for &hub in DEFAULT_HUBS {
        if !hubs.iter().any(|h| h == hub) {
            hubs.push(hub.to_owned());
        }
    }

    let total_bytes = expected_total_bytes(model);
    let mut completed_before = 0u64;

    for asset in spec.assets {
        if cancel.load(Ordering::Relaxed) {
            return Err("Download cancelled".into());
        }
        let target = dir.join(asset.local_name);
        if let Ok(meta) = fs::metadata(&target)
            && meta.is_file()
            && meta.len() >= asset.expected_bytes / 2
        {
            completed_before += asset.expected_bytes;
            on_progress(DownloadProgress {
                downloaded_bytes: completed_before,
                total_bytes,
                current_file: asset.local_name.to_owned(),
                percent: ((completed_before.saturating_mul(85)) / total_bytes.max(1)).min(85) as u8,
            });
            continue;
        }

        let tmp = dir.join(format!("{}.part", asset.local_name));
        let mut last_err = String::new();
        let mut downloaded = false;

        for hub in &hubs {
            if cancel.load(Ordering::Relaxed) {
                let _ = fs::remove_file(&tmp);
                return Err("Download cancelled".into());
            }
            let url = format!("{hub}/{}/resolve/main/{}", spec.repo, asset.remote_path);
            let _ = fs::remove_file(&tmp);
            match curl_download(&url, &tmp, cancel, |part_bytes| {
                let done = completed_before + part_bytes.min(asset.expected_bytes);
                let pct = ((done.saturating_mul(85)) / total_bytes.max(1)).min(85) as u8;
                on_progress(DownloadProgress {
                    downloaded_bytes: done,
                    total_bytes,
                    current_file: asset.local_name.to_owned(),
                    percent: pct,
                });
            }) {
                Ok(actual) if actual >= asset.expected_bytes / 2 => {
                    fs::rename(&tmp, &target)
                        .map_err(|e| format!("Failed to finalize {}: {e}", target.display()))?;
                    downloaded = true;
                    break;
                }
                Ok(actual) => {
                    let _ = fs::remove_file(&tmp);
                    last_err = format!(
                        "{hub}: incomplete download for {} ({actual} bytes)",
                        asset.local_name
                    );
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    last_err = format!("{hub}: {e}");
                }
            }
        }

        if !downloaded {
            return Err(format!(
                "Failed to download {}: {last_err}",
                asset.local_name
            ));
        }
        completed_before += asset.expected_bytes;
    }

    if cancel.load(Ordering::Relaxed) {
        return Err("Download cancelled".into());
    }

    // Build and cache the corpus vector matrix (85% -> 100%) using PASSAGE_SEQ_LEN in parallel.
    on_progress(DownloadProgress {
        downloaded_bytes: total_bytes,
        total_bytes,
        current_file: "indexing".into(),
        percent: 86,
    });
    let catalog = Catalog::global();
    let tokenizer = Arc::new(UnigramTokenizer::from_file(&dir.join(TOKENIZER_FILE))?);
    let _ = build_and_save_index(model, &dir, &tokenizer, catalog, cancel, |done, total| {
        let pct = 86 + ((done.saturating_mul(14)) / total.max(1)).min(14) as u8;
        on_progress(DownloadProgress {
            downloaded_bytes: total_bytes,
            total_bytes,
            current_file: format!("index {done}/{total}"),
            percent: pct,
        });
    })?;

    Ok(model_status(models_root, model))
}

fn curl_download<F>(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_bytes: F,
) -> Result<u64, String>
where
    F: FnMut(u64),
{
    let mut cmd = Command::new("curl");
    cmd.args([
        "-fL",
        "--silent",
        "--show-error",
        "--connect-timeout",
        "15",
        "--max-time",
        "900",
        "--retry",
        "1",
        "-o",
    ])
    .arg(dest)
    .arg(url)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to invoke curl: {e}"))?;

    let mut last_size = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Download cancelled".into());
        }
        if let Ok(meta) = fs::metadata(dest) {
            let len = meta.len();
            if len != last_size {
                last_size = len;
                on_bytes(len);
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    let final_len = fs::metadata(dest).map(|m| m.len()).unwrap_or(last_size);
                    on_bytes(final_len);
                    return Ok(final_len);
                }
                let mut err_buf = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err_buf);
                }
                return Err(err_buf.trim().to_owned());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(120)),
            Err(e) => return Err(format!("Failed waiting for curl: {e}")),
        }
    }
}

/// Normalize fullwidth ASCII / CJK punctuation variants (U+FF01..=U+FF5E, U+3000) to ASCII,
/// matching XLM-RoBERTa's SentencePiece Precompiled NFKC normalizer so `，；：！？` don't
/// fall back to `<unk>`.
fn normalize_char(ch: char) -> char {
    match ch {
        '\u{3000}' => ' ',
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
        _ => ch,
    }
}

/// Pure-Rust SentencePiece Unigram tokenizer parsed from Hugging Face `tokenizer.json`.
struct UnigramTokenizer {
    vocab: HashMap<String, (i64, f32)>,
    max_piece_bytes: usize,
    bos_id: i64,
    pad_id: i64,
    eos_id: i64,
    unk_id: i64,
}

#[derive(Deserialize)]
struct RawTokenizerJson {
    model: RawUnigramModel,
}

#[derive(Deserialize)]
struct RawUnigramModel {
    #[serde(default)]
    unk_id: Option<usize>,
    vocab: Vec<(String, f32)>,
}

impl UnigramTokenizer {
    fn from_file(path: &Path) -> Result<Self, String> {
        let file = File::open(path)
            .map_err(|e| format!("Cannot open tokenizer {}: {e}", path.display()))?;
        let raw: RawTokenizerJson = serde_json::from_reader(BufReader::new(file))
            .map_err(|e| format!("Cannot parse tokenizer {}: {e}", path.display()))?;
        let mut vocab = HashMap::with_capacity(raw.model.vocab.len());
        let mut max_piece_bytes = 0usize;
        let mut bos_id = 0i64;
        let mut pad_id = 1i64;
        let mut eos_id = 2i64;
        let mut unk_id = raw.model.unk_id.map(|id| id as i64).unwrap_or(3);

        for (idx, (piece, score)) in raw.model.vocab.into_iter().enumerate() {
            let id = idx as i64;
            match piece.as_str() {
                "<s>" => {
                    bos_id = id;
                    continue;
                }
                "<pad>" => {
                    pad_id = id;
                    continue;
                }
                "</s>" => {
                    eos_id = id;
                    continue;
                }
                "<unk>" => {
                    if raw.model.unk_id.is_none() {
                        unk_id = id;
                    }
                    continue;
                }
                "<mask>" => continue,
                _ => {}
            }
            max_piece_bytes = max_piece_bytes.max(piece.len());
            vocab.insert(piece, (id, score));
        }
        Ok(Self {
            vocab,
            max_piece_bytes: max_piece_bytes.min(64),
            bos_id,
            pad_id,
            eos_id,
            unk_id,
        })
    }

    /// Encode `text` into XLM-RoBERTa Unigram token IDs wrapped with `<s> ... </s>`.
    fn encode(&self, text: &str, max_len: usize) -> Vec<i64> {
        // Metaspace normalization: NFKC-fold fullwidth ASCII/punctuation, collapse runs of
        // whitespace to a SINGLE `▁` (\u{2581}), and prepend `▁`.
        let mut normalized = String::with_capacity(text.len() + 8);
        let mut need_space = true;
        for raw_ch in text.trim().chars() {
            let ch = normalize_char(raw_ch);
            if ch.is_whitespace() {
                need_space = true;
            } else {
                if need_space {
                    normalized.push('\u{2581}');
                    need_space = false;
                }
                normalized.push(ch);
            }
        }
        if normalized.is_empty() {
            return vec![self.bos_id, self.eos_id];
        }

        // Viterbi DP over valid UTF-8 character boundaries.
        let boundaries: Vec<usize> = normalized
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(normalized.len()))
            .collect();
        let n = boundaries.len() - 1;
        let mut best_score = vec![f32::NEG_INFINITY; n + 1];
        let mut back_pos = vec![0usize; n + 1];
        let mut back_id = vec![self.unk_id; n + 1];
        best_score[0] = 0.0;

        for i in 0..n {
            if !best_score[i].is_finite() {
                continue;
            }
            let start = boundaries[i];
            let mut matched_any = false;
            for j in (i + 1)..=n {
                let end = boundaries[j];
                if end - start > self.max_piece_bytes {
                    break;
                }
                let slice = &normalized[start..end];
                if let Some(&(id, score)) = self.vocab.get(slice) {
                    matched_any = true;
                    let cand = best_score[i] + score;
                    if cand > best_score[j] {
                        best_score[j] = cand;
                        back_pos[j] = i;
                        back_id[j] = id;
                    }
                }
            }
            if !matched_any {
                // Unknown single character fallback.
                let cand = best_score[i] - 25.0;
                if cand > best_score[i + 1] {
                    best_score[i + 1] = cand;
                    back_pos[i + 1] = i;
                    back_id[i + 1] = self.unk_id;
                }
            }
        }

        let mut pieces = Vec::new();
        let mut cursor = n;
        while cursor > 0 {
            pieces.push(back_id[cursor]);
            cursor = back_pos[cursor];
        }
        pieces.reverse();

        let cap = max_len.saturating_sub(2);
        if pieces.len() > cap {
            pieces.truncate(cap);
        }
        let mut out = Vec::with_capacity(pieces.len() + 2);
        out.push(self.bos_id);
        out.extend(pieces);
        out.push(self.eos_id);
        out
    }
}

type RunnableOnnx = Arc<TypedRunnableModel>;

fn load_onnx_plan(model_path: &Path, seq_len: usize) -> Result<(RunnableOnnx, usize), String> {
    let mut proto = tract_onnx::onnx()
        .with_ignore_output_shapes(true)
        .with_ignore_value_info(true)
        .model_for_path(model_path)
        .map_err(|e| format!("Failed to parse ONNX model: {e}"))?;

    let input_count = proto.input_outlets().map(|o| o.len()).unwrap_or(2);
    for i in 0..input_count {
        proto
            .set_input_fact(
                i,
                InferenceFact::dt_shape(i64::datum_type(), tvec![1, seq_len]),
            )
            .map_err(|e| format!("Failed to set ONNX input fact {i}: {e}"))?;
    }

    let runnable = proto
        .into_optimized()
        .map_err(|e| format!("Failed to optimize ONNX model: {e:?}"))?
        .into_runnable()
        .map_err(|e| format!("Failed to build runnable ONNX plan: {e}"))?;

    Ok((runnable, input_count))
}

fn embed_with_plan(
    tokenizer: &UnigramTokenizer,
    runnable: &RunnableOnnx,
    input_count: usize,
    pooling: PoolingMode,
    seq_len: usize,
    text: &str,
) -> Result<Vec<f32>, String> {
    let mut ids = tokenizer.encode(text, seq_len);
    let active_len = ids.len().min(seq_len);
    ids.truncate(seq_len);
    let mut mask: Vec<i64> = vec![1; active_len];
    while ids.len() < seq_len {
        ids.push(tokenizer.pad_id);
        mask.push(0);
    }

    let ids_tensor = Tensor::from_shape(&[1, seq_len], &ids)
        .map_err(|e| format!("input_ids tensor error: {e}"))?;
    let mask_tensor = Tensor::from_shape(&[1, seq_len], &mask)
        .map_err(|e| format!("attention_mask tensor error: {e}"))?;

    let mut inputs = tvec![ids_tensor.into(), mask_tensor.into()];
    if input_count >= 3 {
        let token_types: Vec<i64> = vec![0; seq_len];
        let tt_tensor = Tensor::from_shape(&[1, seq_len], &token_types)
            .map_err(|e| format!("token_type_ids tensor error: {e}"))?;
        inputs.push(tt_tensor.into());
    }

    let outputs = runnable
        .run(inputs)
        .map_err(|e| format!("ONNX inference error: {e}"))?;
    let hidden = outputs[0]
        .to_plain_array_view::<f32>()
        .map_err(|e| format!("Unexpected ONNX output dtype: {e}"))?;

    // Output shape is [1, seq_len, hidden_dim].
    let shape = hidden.shape();
    if shape.len() != 3 || shape[0] != 1 || shape[1] < active_len || active_len == 0 {
        return Err(format!("Unexpected ONNX output shape: {shape:?}"));
    }
    let dim = shape[2];
    let mut pooled = vec![0.0_f32; dim];
    match pooling {
        PoolingMode::Cls => {
            for (d, slot) in pooled.iter_mut().enumerate() {
                *slot = hidden[[0, 0, d]];
            }
        }
        PoolingMode::Mean => {
            for t in 0..active_len {
                for (d, slot) in pooled.iter_mut().enumerate() {
                    *slot += hidden[[0, t, d]];
                }
            }
            let inv_t = 1.0 / (active_len as f32);
            for v in &mut pooled {
                *v *= inv_t;
            }
        }
    }

    let norm_sq: f32 = pooled.iter().map(|v| v * v).sum();
    let norm = norm_sq.sqrt().max(1e-12);
    for v in &mut pooled {
        *v /= norm;
    }
    Ok(pooled)
}

fn build_and_save_index<F>(
    model: EmojiSemanticModel,
    pack_dir: &Path,
    tokenizer: &Arc<UnigramTokenizer>,
    catalog: &Catalog,
    cancel: &AtomicBool,
    mut on_step: F,
) -> Result<Vec<f32>, String>
where
    F: FnMut(usize, usize),
{
    let spec = spec_for(model);
    let model_path = pack_dir.join(MODEL_FILE);
    let (runnable, input_count) = load_onnx_plan(&model_path, PASSAGE_SEQ_LEN)?;

    let entries = catalog.entries();
    let total = entries.len();
    let passages: Vec<String> = entries
        .iter()
        .map(|entry| {
            let body = entry.semantic_passage_body();
            if spec.passage_prefix.is_empty() {
                body
            } else {
                format!("{}{}", spec.passage_prefix, body)
            }
        })
        .collect();

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 8)
        .min(total.max(1));

    let next_idx = AtomicUsize::new(0);
    let completed = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let first_err: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let results: std::sync::Mutex<Vec<(usize, Vec<f32>)>> =
        std::sync::Mutex::new(Vec::with_capacity(total));

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let runnable = Arc::clone(&runnable);
            let tokenizer = Arc::clone(tokenizer);
            let passages = &passages;
            let next_idx = &next_idx;
            let completed = &completed;
            let failed = &failed;
            let first_err = &first_err;
            let results = &results;
            handles.push(scope.spawn(move || {
                let mut local: Vec<(usize, Vec<f32>)> = Vec::new();
                loop {
                    if cancel.load(Ordering::Relaxed) || failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next_idx.fetch_add(1, Ordering::Relaxed);
                    if i >= total {
                        break;
                    }
                    match embed_with_plan(
                        &tokenizer,
                        &runnable,
                        input_count,
                        spec.pooling,
                        PASSAGE_SEQ_LEN,
                        &passages[i],
                    ) {
                        Ok(vec) if vec.len() == spec.dim => {
                            local.push((i, vec));
                            completed.fetch_add(1, Ordering::Relaxed);
                        }
                        Ok(vec) => {
                            failed.store(true, Ordering::Relaxed);
                            let mut guard = first_err.lock().unwrap();
                            if guard.is_none() {
                                *guard = Some(format!(
                                    "Unexpected embedding dimension {}, expected {}",
                                    vec.len(),
                                    spec.dim
                                ));
                            }
                            break;
                        }
                        Err(e) => {
                            failed.store(true, Ordering::Relaxed);
                            let mut guard = first_err.lock().unwrap();
                            if guard.is_none() {
                                *guard = Some(e);
                            }
                            break;
                        }
                    }
                }
                if !local.is_empty() {
                    results.lock().unwrap().extend(local);
                }
            }));
        }

        // Report progress smoothly on the caller thread until all workers finish.
        let mut last_reported = 0usize;
        loop {
            let done = completed.load(Ordering::Relaxed);
            if done != last_reported && (done >= last_reported + 20 || done == total) {
                last_reported = done;
                on_step(done, total);
            }
            if done >= total
                || cancel.load(Ordering::Relaxed)
                || failed.load(Ordering::Relaxed)
                || handles.iter().all(|h| h.is_finished())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }

        for h in handles {
            let _ = h.join();
        }
    });

    if cancel.load(Ordering::Relaxed) {
        return Err("Indexing cancelled".into());
    }
    if let Some(err) = first_err.into_inner().unwrap() {
        return Err(err);
    }

    let mut items = results.into_inner().unwrap();
    if items.len() != total {
        return Err(format!(
            "Incomplete corpus index: expected {total} vectors, got {}",
            items.len()
        ));
    }
    items.sort_unstable_by_key(|(i, _)| *i);

    let mut flat = Vec::with_capacity(total * spec.dim);
    for (_, vec) in items {
        flat.extend_from_slice(&vec);
    }

    let index_path = pack_dir.join(CORPUS_INDEX_FILE);
    save_corpus_index(&index_path, catalog.fingerprint(), total, spec.dim, &flat)?;
    let _ = fs::remove_file(pack_dir.join(LEGACY_CORPUS_INDEX_FILE));
    on_step(total, total);
    Ok(flat)
}

/// Loaded pure-Rust ONNX semantic search engine + in-memory corpus vector matrix.
pub struct SemanticEngine {
    model_id: EmojiSemanticModel,
    tokenizer: Arc<UnigramTokenizer>,
    query_model: RunnableOnnx,
    input_count: usize,
    pooling: PoolingMode,
    query_prefix: &'static str,
    /// Flattened `catalog.len() * dim` L2-normalized vectors.
    corpus: Vec<f32>,
    dim: usize,
}

impl SemanticEngine {
    /// Load the ONNX query model (`seq=32`) and cached corpus embeddings (building the v2 cache
    /// with `seq=64` in parallel if missing or stale for the current catalog fingerprint).
    pub fn load(
        models_root: &Path,
        model: EmojiSemanticModel,
        catalog: &Catalog,
    ) -> Result<Self, String> {
        let spec = spec_for(model);
        let dir = pack_dir(models_root, model);
        let model_path = dir.join(MODEL_FILE);
        let tokenizer_path = dir.join(TOKENIZER_FILE);
        if !model_path.is_file() || !tokenizer_path.is_file() {
            return Err("Offline semantic model is not installed".into());
        }

        let tokenizer = Arc::new(UnigramTokenizer::from_file(&tokenizer_path)?);
        let index_path = dir.join(CORPUS_INDEX_FILE);
        let corpus = match load_corpus_index(
            &index_path,
            catalog.fingerprint(),
            catalog.entries().len(),
            spec.dim,
        ) {
            Ok(loaded) => loaded,
            Err(_) => {
                let never = AtomicBool::new(false);
                build_and_save_index(model, &dir, &tokenizer, catalog, &never, |_, _| {})?
            }
        };

        let (query_model, input_count) = load_onnx_plan(&model_path, QUERY_SEQ_LEN)?;
        Ok(Self {
            model_id: model,
            tokenizer,
            query_model,
            input_count,
            pooling: spec.pooling,
            query_prefix: spec.query_prefix,
            corpus,
            dim: spec.dim,
        })
    }

    pub fn model(&self) -> EmojiSemanticModel {
        self.model_id
    }

    /// Encode a single query string into an L2-normalized embedding vector (`seq=32`).
    pub fn embed_query(&self, query: &str) -> Result<Vec<f32>, String> {
        let input = if self.query_prefix.is_empty() {
            query.to_owned()
        } else {
            format!("{}{}", self.query_prefix, query)
        };
        embed_with_plan(
            &self.tokenizer,
            &self.query_model,
            self.input_count,
            self.pooling,
            QUERY_SEQ_LEN,
            &input,
        )
    }

    /// Rank catalog entries by cosine similarity and return `(index, confidence)` pairs filtered
    /// by per-query z-score and relative lift above the corpus mean.
    ///
    /// Calibrating against the query's own corpus distribution handles both anisotropic models
    /// (`multilingual-e5-small`, cosines ~0.78–0.93) and isotropic models (`arctic-embed-m-v2` /
    /// `bge-m3`, cosines ~0.05–0.70) uniformly without model-specific magic cosine thresholds.
    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<(usize, f32)>, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() || self.corpus.is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        let qvec = self.embed_query(trimmed)?;
        if qvec.len() != self.dim {
            return Err("Query embedding dimension mismatch".into());
        }

        let count = self.corpus.len() / self.dim;
        let mut raw_scores: Vec<(usize, f32)> = Vec::with_capacity(count);
        let mut sum = 0.0_f64;
        let mut sum_sq = 0.0_f64;

        for idx in 0..count {
            let base = idx * self.dim;
            let row = &self.corpus[base..base + self.dim];
            let dot: f32 = qvec.iter().zip(row.iter()).map(|(a, b)| a * b).sum();
            sum += f64::from(dot);
            sum_sq += f64::from(dot) * f64::from(dot);
            raw_scores.push((idx, dot));
        }

        let n = count as f64;
        let mean = (sum / n) as f32;
        let var = ((sum_sq / n) - (sum / n).powi(2)).max(0.0);
        let std = (var.sqrt() as f32).max(1e-4);

        raw_scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        let top1 = raw_scores.first().map(|x| x.1).unwrap_or(mean);
        let lift = (top1 - mean).max(1e-4);

        let mut out = Vec::with_capacity(top_k);
        for (idx, cos) in raw_scores.into_iter().take(top_k) {
            let z = (cos - mean) / std;
            let rel = (cos - mean) / lift;
            // Always keep the strongest few candidates if z >= 2.0; trim weak tail aggressively.
            let keep = if out.len() < 5 {
                z >= 2.0 && rel >= 0.45
            } else {
                z >= 2.35 && rel >= 0.55
            };
            if !keep {
                break;
            }
            let confidence = ((z - 1.8) / 4.2).clamp(0.15, 1.0);
            out.push((idx, confidence));
        }
        Ok(out)
    }
}

fn save_corpus_index(
    path: &Path,
    fingerprint: u64,
    count: usize,
    dim: usize,
    flat: &[f32],
) -> Result<(), String> {
    let tmp = path.with_extension("bin.part");
    let file = File::create(&tmp).map_err(|e| format!("Cannot create {}: {e}", tmp.display()))?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(CORPUS_MAGIC)
        .and_then(|_| writer.write_all(&fingerprint.to_le_bytes()))
        .and_then(|_| writer.write_all(&(count as u32).to_le_bytes()))
        .and_then(|_| writer.write_all(&(dim as u32).to_le_bytes()))
        .map_err(|e| format!("Failed to write corpus header: {e}"))?;
    for &v in flat {
        writer
            .write_all(&v.to_le_bytes())
            .map_err(|e| format!("Failed to write corpus vector: {e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("Failed to flush corpus index: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("Failed to finalize {}: {e}", path.display()))?;
    Ok(())
}

fn load_corpus_index(
    path: &Path,
    expected_fingerprint: u64,
    expected_count: usize,
    expected_dim: usize,
) -> Result<Vec<f32>, String> {
    let file = File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut header = [0u8; 24];
    reader
        .read_exact(&mut header)
        .map_err(|e| format!("Invalid corpus header: {e}"))?;
    if &header[0..8] != CORPUS_MAGIC {
        return Err("Corpus index magic mismatch".into());
    }
    let fp = u64::from_le_bytes(header[8..16].try_into().unwrap());
    let count = u32::from_le_bytes(header[16..20].try_into().unwrap()) as usize;
    let dim = u32::from_le_bytes(header[20..24].try_into().unwrap()) as usize;
    if fp != expected_fingerprint || count != expected_count || dim != expected_dim {
        return Err("Corpus index is stale for current catalog or model".into());
    }
    let total_floats = count * dim;
    let mut raw = vec![0u8; total_floats * 4];
    reader
        .read_exact(&mut raw)
        .map_err(|e| format!("Truncated corpus index: {e}"))?;
    let mut out = Vec::with_capacity(total_floats);
    for &chunk in raw.as_chunks::<4>().0 {
        out.push(f32::from_le_bytes(chunk));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_status_reports_not_installed_for_empty_dir() {
        let dir = tempfile::tempdir().unwrap();
        for &model in EmojiSemanticModel::ALL {
            let status = model_status(dir.path(), model);
            assert_eq!(status.model, model);
            assert!(!status.installed);
            assert!(!status.indexed);
            assert_eq!(status.disk_bytes, 0);
            assert_eq!(status.expected_bytes, expected_total_bytes(model));
        }
        assert_eq!(
            resolve_installed_model(dir.path(), EmojiSemanticModel::ArcticEmbedMV2),
            None
        );
    }

    #[test]
    fn resolve_installed_model_falls_back_to_installed_legacy_pack() {
        let dir = tempfile::tempdir().unwrap();
        let e5_dir = pack_dir(dir.path(), EmojiSemanticModel::MultilingualE5Small);
        fs::create_dir_all(&e5_dir).unwrap();
        for asset in spec_for(EmojiSemanticModel::MultilingualE5Small).assets {
            let f = File::create(e5_dir.join(asset.local_name)).unwrap();
            f.set_len(asset.expected_bytes).unwrap();
        }
        assert_eq!(
            resolve_installed_model(dir.path(), EmojiSemanticModel::ArcticEmbedMV2),
            Some(EmojiSemanticModel::MultilingualE5Small)
        );
    }

    #[test]
    fn tokenizer_collapses_spaces_to_single_metaspace_and_folds_fullwidth_punct() {
        let mut vocab = HashMap::new();
        vocab.insert("\u{2581}".to_owned(), (6, -3.9));
        vocab.insert("\u{2581}query".to_owned(), (10, -5.0));
        vocab.insert(":".to_owned(), (12, -4.0));
        vocab.insert(",".to_owned(), (4, -3.5));
        vocab.insert("加班".to_owned(), (20, -6.0));
        vocab.insert("崩溃".to_owned(), (21, -6.0));
        let tok = UnigramTokenizer {
            vocab,
            max_piece_bytes: 16,
            bos_id: 0,
            pad_id: 1,
            eos_id: 2,
            unk_id: 3,
        };
        // Spaces must emit a SINGLE ▁, never ▁▁; fullwidth ， must fold to ASCII ',' (id=4).
        let ids = tok.encode("query:   加班，崩溃", 32);
        assert_eq!(ids, vec![0, 10, 12, 6, 20, 4, 21, 2]);
        assert!(!ids.contains(&3), "fullwidth comma must not map to <unk>");
    }

    #[test]
    fn corpus_index_round_trips_and_rejects_stale_fingerprint_or_dim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corpus.bin");
        let flat = vec![0.25_f32; 2 * 768];
        save_corpus_index(&path, 0x1234, 2, 768, &flat).unwrap();
        let loaded = load_corpus_index(&path, 0x1234, 2, 768).unwrap();
        assert_eq!(loaded, flat);
        assert!(load_corpus_index(&path, 0x9999, 2, 768).is_err());
        assert!(load_corpus_index(&path, 0x1234, 2, 384).is_err());
    }

    #[test]
    #[ignore = "downloads offline semantic model from Hugging Face to verify tract-onnx compatibility"]
    fn live_semantic_model_download_and_query_smoke() {
        let root = std::env::var_os("SEAN_EMOJI_TEST_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(default_models_root);
        let model = std::env::var("SEAN_EMOJI_TEST_MODEL")
            .ok()
            .and_then(|s| EmojiSemanticModel::from_id(&s))
            .unwrap_or(EmojiSemanticModel::ArcticEmbedMV2);
        let cancel = AtomicBool::new(false);
        let info = download_and_index(&root, model, None, &cancel, |p| {
            if p.percent % 10 == 0 || p.percent >= 86 {
                eprintln!(
                    "[{}%] {} ({}/{})",
                    p.percent, p.current_file, p.downloaded_bytes, p.total_bytes
                );
            }
        })
        .expect("download_and_index should succeed");
        assert!(info.installed && info.indexed);
        let catalog = Catalog::global();
        let engine = SemanticEngine::load(&root, model, catalog).expect("SemanticEngine::load");
        for q in [
            "加班到崩溃",
            "礼貌拒绝",
            "下雨了没带伞",
            "celebrate shipping a new release",
        ] {
            let hits = engine.search(q, 5).expect("search");
            let glyphs: Vec<String> = hits
                .iter()
                .map(|(idx, s)| format!("{} ({:.3})", catalog.get(*idx).unwrap().glyph, s))
                .collect();
            eprintln!("[{}] Query `{q}` -> {}", model.id(), glyphs.join(", "));
            assert!(!hits.is_empty());
        }
    }
}
