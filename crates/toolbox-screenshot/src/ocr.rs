//! Offline OCR engine supporting multiple PaddleOCR ONNX packs (PP-OCRv6
//! tiny/small/medium and PP-OCRv5 mobile/server), optional shared orientation
//! classifiers (`doc_ori` / `textline_ori`), and platform-native OCR (Windows
//! WinRT / macOS Vision) with on-demand download, progress reporting,
//! cancellation, single-engine RAM caching, and natural reading-order assembly.

use crate::model::RectI;
use crate::ocr_native;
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
use toolbox_core::{OcrModel, Platform};

const DEFAULT_HUBS: &[&str] = &["https://huggingface.co", "https://hf-mirror.com"];

/// Downloadable local ONNX pack identifier. Each pack lives in its own
/// subdirectory under `default_models_root()` and can be installed or deleted
/// independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OcrPackId {
    PpOcrV6Medium,
    PpOcrV6Small,
    PpOcrV6Tiny,
    PpOcrV5Mobile,
    PpOcrV5Server,
    DocOrientation,
    TextlineOrientation,
}

impl OcrPackId {
    pub const ALL: &'static [Self] = &[
        Self::PpOcrV6Medium,
        Self::PpOcrV6Small,
        Self::PpOcrV6Tiny,
        Self::PpOcrV5Mobile,
        Self::PpOcrV5Server,
        Self::DocOrientation,
        Self::TextlineOrientation,
    ];

    pub fn from_model(model: OcrModel) -> Option<Self> {
        match model {
            OcrModel::PpOcrV6Medium => Some(Self::PpOcrV6Medium),
            OcrModel::PpOcrV6Small => Some(Self::PpOcrV6Small),
            OcrModel::PpOcrV6Tiny => Some(Self::PpOcrV6Tiny),
            OcrModel::PpOcrV5Mobile => Some(Self::PpOcrV5Mobile),
            OcrModel::PpOcrV5Server => Some(Self::PpOcrV5Server),
            OcrModel::SystemNative => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::PpOcrV6Medium => "ppocrv6-medium",
            Self::PpOcrV6Small => "ppocrv6-small",
            Self::PpOcrV6Tiny => "ppocrv6-tiny",
            Self::PpOcrV5Mobile => "ppocrv5-mobile",
            Self::PpOcrV5Server => "ppocrv5-server",
            Self::DocOrientation => "doc-ori",
            Self::TextlineOrientation => "textline-ori",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "ppocrv6-medium" => Some(Self::PpOcrV6Medium),
            "ppocrv6-small" => Some(Self::PpOcrV6Small),
            "ppocrv6-tiny" => Some(Self::PpOcrV6Tiny),
            "ppocrv5-mobile" => Some(Self::PpOcrV5Mobile),
            "ppocrv5-server" => Some(Self::PpOcrV5Server),
            "doc-ori" => Some(Self::DocOrientation),
            "textline-ori" => Some(Self::TextlineOrientation),
            _ => None,
        }
    }

    pub fn dir_name(self) -> &'static str {
        self.id()
    }

    fn assets(self) -> &'static [ModelAsset] {
        match self {
            Self::PpOcrV6Medium => ASSETS_V6_MEDIUM,
            Self::PpOcrV6Small => ASSETS_V6_SMALL,
            Self::PpOcrV6Tiny => ASSETS_V6_TINY,
            Self::PpOcrV5Mobile => ASSETS_V5_MOBILE,
            Self::PpOcrV5Server => ASSETS_V5_SERVER,
            Self::DocOrientation => ASSETS_DOC_ORI,
            Self::TextlineOrientation => ASSETS_TEXTLINE_ORI,
        }
    }

    pub fn expected_bytes(self) -> u64 {
        self.assets().iter().map(|a| a.expected_bytes).sum()
    }
}

struct ModelAsset {
    /// Empty string places the file directly under the pack directory (used by
    /// orientation classifiers); `"det"` / `"rec"` places it in a subdirectory.
    subdir: &'static str,
    repo: &'static str,
    file: &'static str,
    expected_bytes: u64,
}

const ASSETS_V6_MEDIUM: &[ModelAsset] = &[
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv6_medium_det_onnx",
        file: "inference.onnx",
        expected_bytes: 65_011_712,
    },
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv6_medium_det_onnx",
        file: "inference.yml",
        expected_bytes: 890,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv6_medium_rec_onnx",
        file: "inference.onnx",
        expected_bytes: 80_320_921,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv6_medium_rec_onnx",
        file: "inference.yml",
        expected_bytes: 150_579,
    },
];

const ASSETS_V6_SMALL: &[ModelAsset] = &[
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

const ASSETS_V6_TINY: &[ModelAsset] = &[
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv6_tiny_det_onnx",
        file: "inference.onnx",
        expected_bytes: 1_887_437,
    },
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv6_tiny_det_onnx",
        file: "inference.yml",
        expected_bytes: 885,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv6_tiny_rec_onnx",
        file: "inference.onnx",
        expected_bytes: 4_718_592,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv6_tiny_rec_onnx",
        file: "inference.yml",
        expected_bytes: 57_344,
    },
];

const ASSETS_V5_MOBILE: &[ModelAsset] = &[
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv5_mobile_det_onnx",
        file: "inference.onnx",
        expected_bytes: 5_033_165,
    },
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv5_mobile_det_onnx",
        file: "inference.yml",
        expected_bytes: 885,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv5_mobile_rec_onnx",
        file: "inference.onnx",
        expected_bytes: 17_301_504,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv5_mobile_rec_onnx",
        file: "inference.yml",
        expected_bytes: 148_000,
    },
];

const ASSETS_V5_SERVER: &[ModelAsset] = &[
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv5_server_det_onnx",
        file: "inference.onnx",
        expected_bytes: 92_379_546,
    },
    ModelAsset {
        subdir: "det",
        repo: "PaddlePaddle/PP-OCRv5_server_det_onnx",
        file: "inference.yml",
        expected_bytes: 885,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv5_server_rec_onnx",
        file: "inference.onnx",
        expected_bytes: 88_604_672,
    },
    ModelAsset {
        subdir: "rec",
        repo: "PaddlePaddle/PP-OCRv5_server_rec_onnx",
        file: "inference.yml",
        expected_bytes: 148_000,
    },
];

const ASSETS_DOC_ORI: &[ModelAsset] = &[
    ModelAsset {
        subdir: "",
        repo: "PaddlePaddle/PP-LCNet_x1_0_doc_ori_onnx",
        file: "inference.onnx",
        expected_bytes: 6_815_744,
    },
    ModelAsset {
        subdir: "",
        repo: "PaddlePaddle/PP-LCNet_x1_0_doc_ori_onnx",
        file: "inference.yml",
        expected_bytes: 800,
    },
];

const ASSETS_TEXTLINE_ORI: &[ModelAsset] = &[
    ModelAsset {
        subdir: "",
        repo: "PaddlePaddle/PP-LCNet_x0_25_textline_ori_onnx",
        file: "inference.onnx",
        expected_bytes: 943_718,
    },
    ModelAsset {
        subdir: "",
        repo: "PaddlePaddle/PP-LCNet_x0_25_textline_ori_onnx",
        file: "inference.yml",
        expected_bytes: 800,
    },
];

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

pub fn pack_dir(models_root: &Path, pack: OcrPackId) -> PathBuf {
    models_root.join(pack.dir_name())
}

fn asset_path(pack_root: &Path, asset: &ModelAsset) -> PathBuf {
    if asset.subdir.is_empty() {
        pack_root.join(asset.file)
    } else {
        pack_root.join(asset.subdir).join(asset.file)
    }
}

fn asset_label(pack: OcrPackId, asset: &ModelAsset) -> String {
    if asset.subdir.is_empty() {
        format!("{}/{}", pack.dir_name(), asset.file)
    } else {
        format!("{}/{}/{}", pack.dir_name(), asset.subdir, asset.file)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OcrPackStatus {
    pub pack: OcrPackId,
    pub installed: bool,
    pub disk_bytes: u64,
    pub expected_bytes: u64,
    pub path: String,
}

/// Inspect whether a specific offline OCR pack is completely installed on disk.
pub fn pack_status(models_root: &Path, pack: OcrPackId) -> OcrPackStatus {
    let dir = pack_dir(models_root, pack);
    let mut installed = true;
    let mut disk_bytes = 0u64;
    for asset in pack.assets() {
        let p = asset_path(&dir, asset);
        match fs::metadata(&p) {
            Ok(meta) if meta.is_file() && meta.len() >= 64 => {
                disk_bytes += meta.len();
            }
            _ => {
                installed = false;
            }
        }
    }
    OcrPackStatus {
        pack,
        installed,
        disk_bytes,
        expected_bytes: pack.expected_bytes(),
        path: dir.display().to_string(),
    }
}

/// Inspect status of all downloadable OCR packs on disk.
pub fn all_pack_statuses(models_root: &Path) -> Vec<OcrPackStatus> {
    OcrPackId::ALL
        .iter()
        .map(|&pack| pack_status(models_root, pack))
        .collect()
}

/// Return the list of local packs required to run `model` with the requested
/// orientation classifiers on `platform` (taking Linux fallback into account).
pub fn required_packs(
    model: OcrModel,
    doc_orientation: bool,
    textline_orientation: bool,
    platform: Platform,
) -> Vec<OcrPackId> {
    let (effective, _) = model.resolve_for(platform);
    let Some(base) = OcrPackId::from_model(effective) else {
        return Vec::new();
    };
    let mut packs = vec![base];
    if doc_orientation {
        packs.push(OcrPackId::DocOrientation);
    }
    if textline_orientation {
        packs.push(OcrPackId::TextlineOrientation);
    }
    packs
}

/// Return the subset of required packs that are not yet installed on disk.
pub fn missing_packs(
    models_root: &Path,
    model: OcrModel,
    doc_orientation: bool,
    textline_orientation: bool,
    platform: Platform,
) -> Vec<OcrPackId> {
    required_packs(model, doc_orientation, textline_orientation, platform)
        .into_iter()
        .filter(|&pack| !pack_status(models_root, pack).installed)
        .collect()
}

/// Delete a single downloaded OCR pack to reclaim disk space.
pub fn delete_pack(models_root: &Path, pack: OcrPackId) -> Result<(), String> {
    let dir = pack_dir(models_root, pack);
    if dir.exists() {
        fs::remove_dir_all(&dir)
            .map_err(|e| format!("Cannot remove OCR pack at {}: {e}", dir.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub current_file: String,
    pub current_pack: OcrPackId,
}

/// Download one or more OCR packs on demand using `curl` with automatic mirror
/// fallback, atomic replacement, and cancellation support.
pub fn download_packs(
    models_root: &Path,
    packs: &[OcrPackId],
    mirror_override: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<Vec<OcrPackStatus>, String> {
    let total_bytes: u64 = packs.iter().map(|p| p.expected_bytes()).sum::<u64>().max(1);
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

    for &pack in packs {
        let dir = pack_dir(models_root, pack);
        for asset in pack.assets() {
            if cancel.load(Ordering::Acquire) {
                return Err("OCR model download cancelled".into());
            }
            let target_path = asset_path(&dir, asset);
            let target_dir = target_path.parent().unwrap_or(&dir);
            fs::create_dir_all(target_dir)
                .map_err(|e| format!("Cannot create {}: {e}", target_dir.display()))?;
            let label = asset_label(pack, asset);
            if fs::metadata(&target_path).is_ok_and(|m| m.is_file() && m.len() >= 64) {
                completed_bytes +=
                    fs::metadata(&target_path).map_or(asset.expected_bytes, |m| m.len());
                on_progress(DownloadProgress {
                    downloaded_bytes: completed_bytes.min(total_bytes),
                    total_bytes,
                    current_file: label,
                    current_pack: pack,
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
                    pack,
                    &label,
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
                            current_file: label.clone(),
                            current_pack: pack,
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
                return Err(format!("Failed to download {label}: {last_err}"));
            }
        }
    }

    Ok(packs
        .iter()
        .map(|&pack| pack_status(models_root, pack))
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn download_file_with_curl(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    base_bytes: u64,
    total_bytes: u64,
    pack: OcrPackId,
    label: &str,
    on_progress: &mut impl FnMut(DownloadProgress),
) -> Result<u64, String> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args([
        "-fSL",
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
                current_pack: pack,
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
    /// The actual model that produced this output.
    pub used_model: OcrModel,
    /// Set when the requested model was unavailable on this OS and fell back.
    pub fell_back_from: Option<OcrModel>,
}

/// Parameters controlling a single OCR invocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OcrRunOptions {
    pub model: OcrModel,
    pub doc_orientation: bool,
    pub textline_orientation: bool,
    pub system_language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PaddleEngineKey {
    pack: OcrPackId,
    doc_orientation: bool,
    textline_orientation: bool,
}

/// Cached lazy-loaded OCR engine safe to hold in a worker thread.
/// Keeps at most one PaddleOCR engine resident in memory at a time.
pub struct OcrRunner {
    models_root: PathBuf,
    engine: Mutex<Option<(PaddleEngineKey, OcrEngine)>>,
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

    /// Release the cached PaddleOCR engine if it depends on `pack`.
    pub fn unload_if_pack(&self, pack: OcrPackId) {
        if let Ok(mut guard) = self.engine.lock()
            && let Some((key, _)) = guard.as_ref()
            && (key.pack == pack
                || (pack == OcrPackId::DocOrientation && key.doc_orientation)
                || (pack == OcrPackId::TextlineOrientation && key.textline_orientation))
        {
            *guard = None;
        }
    }

    pub fn recognize(
        &self,
        image: &image::RgbaImage,
        options: &OcrRunOptions,
    ) -> Result<OcrOutput, String> {
        let (effective_model, fell_back) = options.model.resolve_for(Platform::current());
        let fell_back_from = fell_back.then_some(options.model);

        if effective_model == OcrModel::SystemNative {
            let (full_text, blocks) =
                ocr_native::recognize_native(image, options.system_language.as_deref())?;
            return Ok(OcrOutput {
                full_text,
                blocks,
                used_model: effective_model,
                fell_back_from,
            });
        }

        let pack = OcrPackId::from_model(effective_model)
            .ok_or_else(|| "Unsupported offline OCR model".to_owned())?;
        let missing = missing_packs(
            &self.models_root,
            effective_model,
            options.doc_orientation,
            options.textline_orientation,
            Platform::current(),
        );
        if !missing.is_empty() {
            return Err("OCR model is not installed".into());
        }

        let key = PaddleEngineKey {
            pack,
            doc_orientation: options.doc_orientation,
            textline_orientation: options.textline_orientation,
        };
        let mut guard = self
            .engine
            .lock()
            .map_err(|_| "OCR engine mutex poisoned".to_owned())?;
        if guard.as_ref().is_none_or(|(cached, _)| *cached != key) {
            // Free the previous engine before allocating the next one.
            *guard = None;
            let dir = pack_dir(&self.models_root, pack);
            let mut builder = OcrEngineBuilder::new()
                .det_model_dir(dir.join("det"))
                .rec_model_dir(dir.join("rec"))
                .det_limit_side_len(1280);
            if options.doc_orientation {
                builder = builder.doc_orientation_model_dir(pack_dir(
                    &self.models_root,
                    OcrPackId::DocOrientation,
                ));
            }
            if options.textline_orientation {
                builder = builder.textline_orientation_model_dir(pack_dir(
                    &self.models_root,
                    OcrPackId::TextlineOrientation,
                ));
            }
            let engine = builder
                .build()
                .map_err(|e| format!("Failed to initialize OCR engine: {e}"))?;
            *guard = Some((key, engine));
        }
        let (_, engine) = guard.as_ref().expect("engine initialized above");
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
        Ok(OcrOutput {
            full_text,
            blocks,
            used_model: effective_model,
            fell_back_from,
        })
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
    fn pack_status_and_required_packs_reflect_installed_files_and_orientation_flags() {
        let dir = tempfile::tempdir().unwrap();
        for &pack in OcrPackId::ALL {
            let status = pack_status(dir.path(), pack);
            assert!(!status.installed);
            assert_eq!(status.disk_bytes, 0);
            assert!(status.expected_bytes > 500_000);
            assert_eq!(OcrPackId::from_id(pack.id()), Some(pack));
        }

        // System native needs no local packs on Windows/macOS, but resolves to
        // PP-OCRv6 Medium on Linux.
        assert!(required_packs(OcrModel::SystemNative, true, true, Platform::Windows).is_empty());
        assert_eq!(
            required_packs(OcrModel::SystemNative, false, false, Platform::Linux),
            vec![OcrPackId::PpOcrV6Medium]
        );
        assert_eq!(
            required_packs(OcrModel::PpOcrV6Small, true, true, Platform::Linux),
            vec![
                OcrPackId::PpOcrV6Small,
                OcrPackId::DocOrientation,
                OcrPackId::TextlineOrientation
            ]
        );

        // Creating all required files marks a single pack installed without affecting others.
        let small_dir = pack_dir(dir.path(), OcrPackId::PpOcrV6Small);
        fs::create_dir_all(small_dir.join("det")).unwrap();
        fs::create_dir_all(small_dir.join("rec")).unwrap();
        let dummy = vec![b'x'; 128];
        fs::write(small_dir.join("det/inference.onnx"), &dummy).unwrap();
        fs::write(small_dir.join("det/inference.yml"), &dummy).unwrap();
        fs::write(small_dir.join("rec/inference.onnx"), &dummy).unwrap();
        fs::write(small_dir.join("rec/inference.yml"), &dummy).unwrap();

        assert!(pack_status(dir.path(), OcrPackId::PpOcrV6Small).installed);
        assert!(!pack_status(dir.path(), OcrPackId::PpOcrV6Medium).installed);
        assert_eq!(
            missing_packs(
                dir.path(),
                OcrModel::PpOcrV6Small,
                true,
                false,
                Platform::Linux
            ),
            vec![OcrPackId::DocOrientation]
        );

        delete_pack(dir.path(), OcrPackId::PpOcrV6Small).unwrap();
        assert!(!pack_status(dir.path(), OcrPackId::PpOcrV6Small).installed);
    }
}
