# toolbox-screenshot

Cross-platform screenshot capture, smart region detection, vector annotation rendering, local QR code decoding, and pure-Rust offline OCR for Sean Toolbox.

## Modules

- `capture`: Fast non-freezing desktop layout discovery (`query_desktop_layout` for monitor geometry + visible top-level windows) and on-demand multi-monitor virtual desktop pixel capture (`capture_virtual_desktop`).
  - Windows: Win32 GDI virtual desktop capture (`BitBlt` with `CAPTUREBLT`), `EnumDisplayMonitors`, and `EnumWindows` / DWM extended frame bounds.
  - Linux Wayland (KDE Plasma): `org.kde.KWin.ScreenShot2.CaptureWorkspace` over session D-Bus (when authorized via the installed desktop entry), with automatic fallback to `spectacle -f -b -n` and `grim`. Consumes fresh KWin window geometry snapshots written by `toolbox-host`.
  - Linux X11: `x11rb` root `get_image` and `_NET_CLIENT_LIST_STACKING`.
  - macOS: `screencapture -x -t png`.
- `smart_detect`: Top-level OS window snapping (and optional visual content-block border detection when operating on a captured frame).
- `model`: Geometry primitives and an editable vector annotation document (`Rect`, `Ellipse`, `Arrow`, `Brush`, `Highlighter`, `Text`, `Mosaic`, `GaussianBlur`, `StepNumber`) with hit-testing, move/recolor/delete, and undo/redo.
- `render`: Software compositor using `tiny-skia` and `ab_glyph`/`fontdb` for transparent live annotation overlays (`render_annotations_layer`) and final cropped baking (`render_cropped` with CJK-capable text rendering, pixelation mosaic, and 3-pass separable box blur).
- `io`: Clipboard image/text copy (`arboard` with Linux `wl-copy` fallback), PNG/JPEG encoding, and timestamped Quick Save.
- `qr`: Local QR code detection and decoding using `rqrr`.
- `ocr` & `ocr_native`: Multi-model offline OCR supporting downloadable PaddleOCR ONNX packs (`PP-OCRv6` tiny/small/medium, `PP-OCRv5` mobile/server) plus optional shared orientation classifiers (`PP-LCNet` document & text-line orientation) via `pure-onnx-ocr` (`tract-onnx`), as well as platform-native OCR (Windows WinRT `Windows.Media.Ocr` and macOS Vision `VNRecognizeTextRequest`), with automatic mirror fallback (`huggingface.co` -> `hf-mirror.com`), progress reporting, cancellation, single-engine RAM caching, and natural reading-order text assembly.
