//! V2 Offline OCR engine powered by `pure-onnx-ocr` (PaddleOCR PP-OCRv6 small
//! ONNX models) with on-demand download, progress reporting, cancellation, and
//! natural reading-order text assembly.

use crate::model::RectI;
use pure_onnx_ocr::{OcrEngine, OcrEngineBuilder};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const MODEL_PACK_DIR: &str = "ppocrv6-small";
const DEFAULT_HUBS: &[&str] = &["https://huggingface.co", "https://hf-mirror.com"];

struct ModelAsset {
    subdir: &'static str,
    repo: &'static str,
    file: &'static str,
    expected_bytes: u64,
}

const ASSETS: &[ModelAsset] = &[
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv6_small_det_onnx",
        file: "inference.onnx",
        expected_bytes: 9_880_512,
    },
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv6_small_det_onnx",
        file: "inference.yml",
        expected_bytes: 885,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv6_small_rec_onnx",
        file: "inference.onnx",
        expected_bytes: 21_159_378,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv6_small_rec_onnx",
        file: "inference.yml",
        expected_bytes: 150_579,
    },
];

pub fn expected_total_bytes() -> u64 {
    ASSETS.iter().map(|a| a.expected_bytes).sum()
}

/// Resolve the application-managed directory where offline OCR models live.
pub fn default_models_root() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return local.join("SeanToolbox").join("ocr");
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
                .join("ocr");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return xdg.join("sean-toolbox").join("ocr");
        }
        if let Some(home) = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            return home
                .join(".local")
                .join("share")
                .join("sean-toolbox")
                .join("ocr");
        }
    }
    std::env::temp_dir().join("sean-toolbox-ocr")
}

pub fn pack_dir(models_root: &Path) -> PathBuf {
    models_root.join(MODEL_PACK_DIR)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrModelInfo {
    pub installed: bool,
    pub disk_bytes: u64,
    pub expected_bytes: u64,
    pub path: String,
}

/// Inspect whether the offline OCR model pack is completely installed on disk.
pub fn model_status(models_root: &Path) -> OcrModelInfo {
    let dir = pack_dir(models_root);
    let mut installed = true;
    let mut disk_bytes = 0u64;
    for asset in ASSETS {
        let p = dir.join(asset.subdir).join(asset.file);
        match fs::metadata(&p) {
            Ok(meta) if meta.is_file() && meta.len() >= 64 => {
                disk_bytes += meta.len();
            }
            _ => {
                installed = false;
            }
        }
    }
    OcrModelInfo {
        installed,
        disk_bytes,
        expected_bytes: expected_total_bytes(),
        path: dir.display().to_string(),
    }
}

/// Delete downloaded offline OCR models to reclaim disk space.
pub fn delete_models(models_root: &Path) -> Result<(), String> {
    let dir = pack_dir(models_root);
    if dir.exists() {
        fs::remove_dir_all(&dir)
            .map_err(|e| format!("Cannot remove OCR models at {}: {e}", dir.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub current_file: String,
}

/// Download all PP-OCRv6 small ONNX model files on demand using `curl` with
/// automatic mirror fallback, atomic replacement, and cancellation support.
pub fn download_models(
    models_root: &Path,
    mirror_override: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<OcrModelInfo, String> {
    let dir = pack_dir(models_root);
    let total_bytes = expected_total_bytes();
    let mut completed_bytes = 0u64;

    let mut hubs: Vec<String> = Vec::new();
    if let Some(custom) = mirror_override.map(str::trim).filter(|s| !s.is_empty()) {
        hubs.push(custom.trim_end_matches('/').to_owned());
    }
    for default_hub in DEFAULT_HUBS {
        if !hubs.iter().any(|h| h == default_hub) {
            hubs.push((*default_hub).to_owned());
        }
    }

    for asset in ASSETS {
        if cancel.load(Ordering::Acquire) {
            return Err("OCR model download cancelled".into());
        }
        let target_dir = dir.join(asset.subdir);
        fs::create_dir_all(&target_dir)
            .map_err(|e| format!("Cannot create {}: {e}", target_dir.display()))?;
        let target_path = target_dir.join(asset.file);
        if fs::metadata(&target_path).is_ok_and(|m| m.is_file() && m.len() >= 64) {
            completed_bytes += fs::metadata(&target_path).map_or(asset.expected_bytes, |m| m.len());
            on_progress(DownloadProgress {
                downloaded_bytes: completed_bytes.min(total_bytes),
                total_bytes,
                current_file: format!("{}/{}", asset.subdir, asset.file),
            });
            continue;
        }

        let part_path = target_dir.join(format!("{}.part", asset.file));
        let mut last_err = String::new();
        let mut ok = false;

        for hub in &hubs {
            if cancel.load(Ordering::Acquire) {
                let _ = fs::remove_file(&part_path);
                return Err("OCR model download cancelled".into());
            }
            let _ = fs::remove_file(&part_path);
            let url = format!("{hub}/{}/resolve/main/{}", asset.repo, asset.file);
            match download_file_with_curl(
                &url,
                &part_path,
                cancel,
                completed_bytes,
                total_bytes,
                &format!("{}/{}", asset.subdir, asset.file),
                &mut on_progress,
            ) {
                Ok(size) if size >= 64 => {
                    fs::rename(&part_path, &target_path).map_err(|e| {
                        format!("Cannot finalize OCR model {}: {e}", target_path.display())
                    })?;
                    completed_bytes += size;
                    on_progress(DownloadProgress {
                        downloaded_bytes: completed_bytes.min(total_bytes),
                        total_bytes,
                        current_file: format!("{}/{}", asset.subdir, asset.file),
                    });
                    ok = true;
                    break;
                }
                Ok(_) => {
                    let _ = fs::remove_file(&part_path);
                    last_err = format!("Downloaded empty file from {url}");
                }
                Err(err) => {
                    let _ = fs::remove_file(&part_path);
                    if cancel.load(Ordering::Acquire) {
                        return Err("OCR model download cancelled".into());
                    }
                    last_err = err;
                }
            }
        }
        if !ok {
            return Err(format!(
                "Failed to download {}/{}: {last_err}",
                asset.subdir, asset.file
            ));
        }
    }

    Ok(model_status(models_root))
}

fn download_file_with_curl(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    base_bytes: u64,
    total_bytes: u64,
    label: &str,
    on_progress: &mut impl FnMut(DownloadProgress),
) -> Result<u64, String> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args([
        "-fSL",
        "--connect-timeout",
        "15",
        "--max-time",
        "300",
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
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Cannot launch curl to download OCR model: {e}"))?;

    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("OCR model download cancelled".into());
        }
        if let Ok(meta) = fs::metadata(dest) {
            on_progress(DownloadProgress {
                downloaded_bytes: (base_bytes + meta.len()).min(total_bytes),
                total_bytes,
                current_file: label.to_owned(),
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    let size = fs::metadata(dest).map_or(0, |m| m.len());
                    return Ok(size);
                }
                let mut stderr_text = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    use std::io::Read;
                    let _ = stderr.read_to_string(&mut stderr_text);
                }
                return Err(format!(
                    "curl exited with {}: {}",
                    status,
                    stderr_text.trim()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(120)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrTextBlock {
    pub text: String,
    pub confidence: f32,
    pub rect: RectI,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OcrOutput {
    pub full_text: String,
    pub blocks: Vec<OcrTextBlock>,
}

/// Cached lazy-loaded OCR engine safe to hold in a worker thread.
pub struct OcrRunner {
    models_root: PathBuf,
    engine: Mutex<Option<OcrEngine>>,
}

impl OcrRunner {
    pub fn new(models_root: PathBuf) -> Self {
        Self {
            models_root,
            engine: Mutex::new(None),
        }
    }

    pub fn models_root(&self) -> &Path {
        &self.models_root
    }

    pub fn unload(&self) {
        if let Ok(mut guard) = self.engine.lock() {
            *guard = None;
        }
    }

    pub fn recognize(&self, image: &image::RgbaImage) -> Result<OcrOutput, String> {
        let info = model_status(&self.models_root);
        if !info.installed {
            return Err("OCR model is not installed".into());
        }
        let mut guard = self
            .engine
            .lock()
            .map_err(|_| "OCR engine mutex poisoned".to_owned())?;
        if guard.is_none() {
            let dir = pack_dir(&self.models_root);
            let engine = OcrEngineBuilder::new()
                .det_model_dir(dir.join("det"))
                .rec_model_dir(dir.join("rec"))
                .det_limit_side_len(1280)
                .build()
                .map_err(|e| format!("Failed to initialize OCR engine: {e}"))?;
            *guard = Some(engine);
        }
        let engine = guard.as_ref().expect("engine initialized above");
        let dyn_img = image::DynamicImage::ImageRgba8(image.clone());
        let raw_results = engine
            .run_from_image(&dyn_img)
            .map_err(|e| format!("OCR recognition failed: {e}"))?;

        let mut blocks: Vec<OcrTextBlock> = raw_results
            .into_iter()
            .filter_map(|res| {
                let text = res.text.trim().to_owned();
                if text.is_empty() {
                    return None;
                }
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for coord in res.bounding_box.exterior().coords() {
                    min_x = min_x.min(coord.x);
                    min_y = min_y.min(coord.y);
                    max_x = max_x.max(coord.x);
                    max_y = max_y.max(coord.y);
                }
                let rect = if min_x.is_finite() && min_y.is_finite() {
                    RectI::from_points(
                        min_x.floor() as i32,
                        min_y.floor() as i32,
                        max_x.ceil() as i32,
                        max_y.ceil() as i32,
                    )
                } else {
                    RectI::default()
                };
                Some(OcrTextBlock {
                    text,
                    confidence: res.confidence,
                    rect,
                })
            })
            .collect();

        let full_text = assemble_reading_order(&mut blocks);
        Ok(OcrOutput { full_text, blocks })
    }
}

/// Sort OCR blocks into natural top-to-bottom, left-to-right reading order and
/// join items sharing the same horizontal line with a space.
pub fn assemble_reading_order(blocks: &mut [OcrTextBlock]) -> String {
    if blocks.is_empty() {
        return String::new();
    }
    blocks.sort_by_key(|b| (b.rect.y, b.rect.x));

    let mut lines: Vec<Vec<usize>> = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
        let cy = block.rect.y + (block.rect.height as i32) / 2;
        if let Some(last_line) = lines.last_mut() {
            let first = &blocks[last_line[0]];
            let ref_cy = first.rect.y + (first.rect.height as i32) / 2;
            let tol = ((first.rect.height.max(block.rect.height)) as i32 * 55) / 100;
            if (cy - ref_cy).abs() <= tol.max(8) {
                last_line.push(idx);
                continue;
            }
        }
        lines.push(vec![idx]);
    }

    let mut ordered_indices = Vec::with_capacity(blocks.len());
    let mut joined_lines = Vec::with_capacity(lines.len());
    for mut line in lines {
        line.sort_by_key(|&i| blocks[i].rect.x);
        let text = line
            .iter()
            .map(|&i| blocks[i].text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        joined_lines.push(text);
        ordered_indices.extend(line);
    }

    // Reorder blocks slice in place to match final reading order.
    let reordered: Vec<OcrTextBlock> = ordered_indices
        .into_iter()
        .map(|i| blocks[i].clone())
        .collect();
    blocks.clone_from_slice(&reordered);

    joined_lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_order_groups_same_line_boxes_and_orders_lines() {
        let mut blocks = vec![
            OcrTextBlock {
                text: "World".into(),
                confidence: 0.99,
                rect: RectI::new(120, 12, 60, 20),
            },
            OcrTextBlock {
                text: "Line 2".into(),
                confidence: 0.98,
                rect: RectI::new(10, 50, 70, 20),
            },
            OcrTextBlock {
                text: "Hello".into(),
                confidence: 0.99,
                rect: RectI::new(10, 10, 60, 20),
            },
        ];
        let text = assemble_reading_order(&mut blocks);
        assert_eq!(text, "Hello World\nLine 2");
        assert_eq!(blocks[0].text, "Hello");
        assert_eq!(blocks[1].text, "World");
        assert_eq!(blocks[2].text, "Line 2");
    }

    #[test]
    fn model_status_reports_not_installed_in_empty_dir() {
        let dir = tempfile::tempdir().unwrap();
        let status = model_status(dir.path());
        assert!(!status.installed);
        assert_eq!(status.disk_bytes, 0);
        assert!(status.expected_bytes > 20_000_000);
    }
}
