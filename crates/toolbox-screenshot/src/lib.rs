//! Cross-platform screenshot capture, two-tier smart region detection,
//! vector annotation compositing, QR code decoding, and offline PaddleOCR
//! inference for Sean Toolbox.

pub mod capture;
pub mod io;
pub mod model;
pub mod ocr;
pub mod ocr_native;
pub mod qr;
pub mod render;
pub mod smart_detect;

pub use capture::{
    DesktopLayout, WaylandWindowSnapshot, capture_desktop, query_desktop_layout,
    read_fresh_wayland_window_snapshot, read_wayland_snapshot_parts, wayland_windows_snapshot_path,
    write_wayland_window_snapshot,
};
pub use io::{
    ImageFormat, copy_image_to_clipboard, copy_text_to_clipboard, default_quick_save_dir,
    encode_image, quick_save_image, save_image_to_path,
};
pub use model::{
    Annotation, AnnotationDoc, AnnotationKind, CapturedScreen, MonitorInfo, MosaicKind, PointF,
    RectI, RgbaColor, ToolKind, WindowRect,
};
pub use ocr::{
    DownloadProgress, OcrOutput, OcrPackId, OcrPackStatus, OcrRunOptions, OcrRunner, OcrTextBlock,
    all_pack_statuses, default_models_root, delete_pack, download_packs, missing_packs, pack_dir,
    pack_status, required_packs,
};
pub use ocr_native::{SystemOcrLanguage, available_system_languages};
pub use qr::{QrCodeResult, decode_qr_codes};
pub use render::{
    OverlayRenderState, render_annotations_layer, render_export, render_overlay_frame,
};
pub use smart_detect::{RegionSource, SmartRegion, detect_region_at};
