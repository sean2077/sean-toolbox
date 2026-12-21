//! Tier 2 offline multilingual semantic search powered by pure-Rust `tract-onnx`
//! (`Xenova/multilingual-e5-small` int8 quantized) with on-demand Hugging Face / mirror
//! download, SentencePiece Unigram tokenization, and cached corpus embeddings.

use crate::catalog::Catalog;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tract_onnx::prelude::*;

const MODEL_PACK_DIR: &str = "multilingual-e5-small-int8";
const DEFAULT_HUBS: &[&str] = &["https://huggingface.co", "https://hf-mirror.com"];
const MODEL_REPO: &str = "Xenova/multilingual-e5-small";
const MODEL_FILE: &str = "model_int8.onnx";
const TOKENIZER_FILE: &str = "tokenizer.json";
const CORPUS_INDEX_FILE: &str = "corpus-v1.bin";
const CORPUS_MAGIC: &[u8; 8] = b"STBEMJ01";
const EMBEDDING_DIM: usize = 384;
const MAX_SEQ_LEN: usize = 32;

struct ModelAsset {
    remote_path: &'static str,
    local_name: &'static str,
    expected_bytes: u64,
}

const ASSETS: &[ModelAsset] = &[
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

pub fn expected_total_bytes() -> u64 {
    ASSETS.iter().map(|a| a.expected_bytes).sum()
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

pub fn pack_dir(models_root: &Path) -> PathBuf {
    models_root.join(MODEL_PACK_DIR)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticModelInfo {
    pub installed: bool,
    pub indexed: bool,
    pub disk_bytes: u64,
    pub expected_bytes: u64,
    pub path: String,
}

/// Inspect whether the offline semantic model pack (and corpus vector cache) is installed.
pub fn model_status(models_root: &Path) -> SemanticModelInfo {
    let dir = pack_dir(models_root);
    let mut installed = true;
    let mut disk_bytes = 0u64;
    for asset in ASSETS {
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
        installed,
        indexed,
        disk_bytes,
        expected_bytes: expected_total_bytes(),
        path: dir.to_string_lossy().into_owned(),
    }
}

/// Delete the downloaded semantic model pack and vector cache to reclaim disk space.
pub fn delete_models(models_root: &Path) -> Result<(), String> {
    let dir = pack_dir(models_root);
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

/// Download the semantic model pack and immediately build the cached corpus vector index.
pub fn download_and_index<F>(
    models_root: &Path,
    custom_mirror: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<SemanticModelInfo, String>
where
    F: FnMut(DownloadProgress),
{
    let dir = pack_dir(models_root);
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

    let total_bytes = expected_total_bytes();
    let mut completed_before = 0u64;

    for asset in ASSETS {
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
            let url = format!("{hub}/{MODEL_REPO}/resolve/main/{}", asset.remote_path);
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

    // Build and cache the corpus vector matrix (85% -> 100%).
    on_progress(DownloadProgress {
        downloaded_bytes: total_bytes,
        total_bytes,
        current_file: "indexing".into(),
        percent: 86,
    });
    let catalog = Catalog::global();
    let mut engine = SemanticEngine::load_model_only(&dir)?;
    engine.build_and_save_index(catalog, &dir, cancel, |done, total| {
        let pct = 86 + ((done.saturating_mul(14)) / total.max(1)).min(14) as u8;
        on_progress(DownloadProgress {
            downloaded_bytes: total_bytes,
            total_bytes,
            current_file: format!("index {done}/{total}"),
            percent: pct,
        });
    })?;

    Ok(model_status(models_root))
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
        "600",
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
        for (idx, (piece, score)) in raw.model.vocab.into_iter().enumerate() {
            max_piece_bytes = max_piece_bytes.max(piece.len());
            vocab.insert(piece, (idx as i64, score));
        }
        let bos_id = vocab.get("<s>").map(|v| v.0).unwrap_or(0);
        let pad_id = vocab.get("<pad>").map(|v| v.0).unwrap_or(1);
        let eos_id = vocab.get("</s>").map(|v| v.0).unwrap_or(2);
        let unk_id = raw
            .model
            .unk_id
            .map(|id| id as i64)
            .or_else(|| vocab.get("<unk>").map(|v| v.0))
            .unwrap_or(3);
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
        // Metaspace normalization: collapse runs of whitespace to single `▁` (\u{2581})
        // and prepend `▁`.
        let mut normalized = String::with_capacity(text.len() + 8);
        let mut prev_space = true;
        for ch in text.trim().chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    normalized.push('\u{2581}');
                    prev_space = true;
                }
            } else {
                if prev_space {
                    normalized.push('\u{2581}');
                    prev_space = false;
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

type RunnableOnnx = std::sync::Arc<TypedRunnableModel>;

/// Loaded pure-Rust ONNX semantic search engine + in-memory corpus vector matrix.
pub struct SemanticEngine {
    tokenizer: UnigramTokenizer,
    model: RunnableOnnx,
    input_count: usize,
    /// Flattened `catalog.len() * EMBEDDING_DIM` L2-normalized vectors.
    corpus: Vec<f32>,
    dim: usize,
}

impl SemanticEngine {
    /// Load both the ONNX model and the cached corpus embeddings (building the cache if missing
    /// or stale for the current catalog fingerprint).
    pub fn load(models_root: &Path, catalog: &Catalog) -> Result<Self, String> {
        let dir = pack_dir(models_root);
        let mut engine = Self::load_model_only(&dir)?;
        let index_path = dir.join(CORPUS_INDEX_FILE);
        if let Ok(corpus) =
            load_corpus_index(&index_path, catalog.fingerprint(), catalog.entries().len())
        {
            engine.corpus = corpus;
        } else {
            let never = AtomicBool::new(false);
            engine.build_and_save_index(catalog, &dir, &never, |_, _| {})?;
        }
        Ok(engine)
    }

    fn load_model_only(pack_dir: &Path) -> Result<Self, String> {
        let model_path = pack_dir.join(MODEL_FILE);
        let tokenizer_path = pack_dir.join(TOKENIZER_FILE);
        if !model_path.is_file() || !tokenizer_path.is_file() {
            return Err("Offline semantic model is not installed".into());
        }

        let tokenizer = UnigramTokenizer::from_file(&tokenizer_path)?;

        let mut proto = tract_onnx::onnx()
            .with_ignore_output_shapes(true)
            .with_ignore_value_info(true)
            .model_for_path(&model_path)
            .map_err(|e| format!("Failed to parse ONNX model: {e}"))?;

        let input_count = proto.input_outlets().map(|o| o.len()).unwrap_or(2);
        for i in 0..input_count {
            proto
                .set_input_fact(
                    i,
                    InferenceFact::dt_shape(i64::datum_type(), tvec![1, MAX_SEQ_LEN]),
                )
                .map_err(|e| format!("Failed to set ONNX input fact {i}: {e}"))?;
        }

        let runnable = proto
            .into_optimized()
            .map_err(|e| format!("Failed to optimize ONNX model: {e:?}"))?
            .into_runnable()
            .map_err(|e| format!("Failed to build runnable ONNX plan: {e}"))?;

        Ok(Self {
            tokenizer,
            model: runnable,
            input_count,
            corpus: Vec::new(),
            dim: EMBEDDING_DIM,
        })
    }

    fn build_and_save_index<F>(
        &mut self,
        catalog: &Catalog,
        pack_dir: &Path,
        cancel: &AtomicBool,
        mut on_step: F,
    ) -> Result<(), String>
    where
        F: FnMut(usize, usize),
    {
        let entries = catalog.entries();
        let total = entries.len();
        let mut flat = Vec::with_capacity(total * self.dim);

        for (i, entry) in entries.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err("Indexing cancelled".into());
            }
            let passage = entry.semantic_passage();
            let vec = self.embed_text(&passage)?;
            if vec.len() != self.dim {
                return Err(format!(
                    "Unexpected embedding dimension {}, expected {}",
                    vec.len(),
                    self.dim
                ));
            }
            flat.extend_from_slice(&vec);
            if (i + 1) % 25 == 0 || i + 1 == total {
                on_step(i + 1, total);
            }
        }

        let index_path = pack_dir.join(CORPUS_INDEX_FILE);
        save_corpus_index(&index_path, catalog.fingerprint(), total, self.dim, &flat)?;
        self.corpus = flat;
        Ok(())
    }

    /// Encode a single string into an L2-normalized embedding vector.
    pub fn embed_text(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut ids = self.tokenizer.encode(text, MAX_SEQ_LEN);
        let active_len = ids.len().min(MAX_SEQ_LEN);
        ids.truncate(MAX_SEQ_LEN);
        let mut mask: Vec<i64> = vec![1; active_len];
        while ids.len() < MAX_SEQ_LEN {
            ids.push(self.tokenizer.pad_id);
            mask.push(0);
        }
        let token_types: Vec<i64> = vec![0; MAX_SEQ_LEN];

        let ids_tensor = Tensor::from_shape(&[1, MAX_SEQ_LEN], &ids)
            .map_err(|e| format!("input_ids tensor error: {e}"))?;
        let mask_tensor = Tensor::from_shape(&[1, MAX_SEQ_LEN], &mask)
            .map_err(|e| format!("attention_mask tensor error: {e}"))?;

        let mut inputs = tvec![ids_tensor.into(), mask_tensor.into()];
        if self.input_count >= 3 {
            let tt_tensor = Tensor::from_shape(&[1, MAX_SEQ_LEN], &token_types)
                .map_err(|e| format!("token_type_ids tensor error: {e}"))?;
            inputs.push(tt_tensor.into());
        }

        let outputs = self
            .model
            .run(inputs)
            .map_err(|e| format!("ONNX inference error: {e}"))?;
        let hidden = outputs[0]
            .to_plain_array_view::<f32>()
            .map_err(|e| format!("Unexpected ONNX output dtype: {e}"))?;

        // Output shape is [1, seq_len, hidden_dim]; masked mean-pool across active tokens.
        let shape = hidden.shape();
        if shape.len() != 3 || shape[0] != 1 || shape[1] < active_len || active_len == 0 {
            return Err(format!("Unexpected ONNX output shape: {shape:?}"));
        }
        let dim = shape[2];
        let mut pooled = vec![0.0_f32; dim];
        for t in 0..active_len {
            for (d, slot) in pooled.iter_mut().enumerate() {
                *slot += hidden[[0, t, d]];
            }
        }
        let inv_t = 1.0 / (active_len as f32);
        let mut norm_sq = 0.0_f32;
        for v in &mut pooled {
            *v *= inv_t;
            norm_sq += *v * *v;
        }
        let norm = norm_sq.sqrt().max(1e-12);
        for v in &mut pooled {
            *v /= norm;
        }
        Ok(pooled)
    }

    /// Rank catalog entries by cosine similarity against `"query: {query}"`.
    pub fn search(&self, query: &str, top_k: usize) -> Result<Vec<(usize, f32)>, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() || self.corpus.is_empty() {
            return Ok(Vec::new());
        }
        let prefixed = format!("query: {trimmed}");
        let qvec = self.embed_text(&prefixed)?;
        if qvec.len() != self.dim {
            return Err("Query embedding dimension mismatch".into());
        }

        let count = self.corpus.len() / self.dim;
        let mut scored: Vec<(usize, f32)> = Vec::with_capacity(count);
        for idx in 0..count {
            let base = idx * self.dim;
            let row = &self.corpus[base..base + self.dim];
            let dot: f32 = qvec.iter().zip(row.iter()).map(|(a, b)| a * b).sum();
            scored.push((idx, dot));
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(top_k);
        Ok(scored)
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
    if fp != expected_fingerprint || count != expected_count || dim != EMBEDDING_DIM {
        return Err("Corpus index is stale for current catalog".into());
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
        let status = model_status(dir.path());
        assert!(!status.installed);
        assert!(!status.indexed);
        assert_eq!(status.disk_bytes, 0);
        assert_eq!(status.expected_bytes, expected_total_bytes());
    }

    #[test]
    fn corpus_index_round_trips_and_rejects_stale_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corpus.bin");
        let flat = vec![0.25_f32; 2 * EMBEDDING_DIM];
        save_corpus_index(&path, 0x1234, 2, EMBEDDING_DIM, &flat).unwrap();
        let loaded = load_corpus_index(&path, 0x1234, 2).unwrap();
        assert_eq!(loaded, flat);
        assert!(load_corpus_index(&path, 0x9999, 2).is_err());
    }

    #[test]
    #[ignore = "downloads ~135MB model from Hugging Face to verify tract-onnx compatibility"]
    fn live_multilingual_e5_small_download_and_query_smoke() {
        let root = std::env::var_os("SEAN_EMOJI_TEST_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(default_models_root);
        let cancel = AtomicBool::new(false);
        let info = download_and_index(&root, None, &cancel, |p| {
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
        let engine = SemanticEngine::load(&root, catalog).expect("SemanticEngine::load");
        for q in ["加班到崩溃", "礼貌拒绝", "celebrate shipping a new release"] {
            let hits = engine.search(q, 5).expect("search");
            let glyphs: Vec<String> = hits
                .iter()
                .map(|(idx, s)| format!("{} ({:.3})", catalog.get(*idx).unwrap().glyph, s))
                .collect();
            eprintln!("Query `{q}` -> {}", glyphs.join(", "));
            assert!(!hits.is_empty());
        }
    }
}
