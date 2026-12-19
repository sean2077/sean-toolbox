# toolbox-screenshot

Cross-platform screenshot capture, smart region detection, vector annotation rendering, local QR code decoding, and pure-Rust offline OCR for Sean Toolbox.

## Modules

- `capture`: Multi-monitor virtual desktop capture and visible top-level window discovery.
  - Windows: Win32 GDI virtual desktop capture (`BitBlt` with `CAPTUREBLT`), `EnumDisplayMonitors`, and `EnumWindows` / DWM extended frame bounds.
  - Linux Wayland (KDE Plasma): `org.kde.KWin.ScreenShot2.CaptureWorkspace` over session D-Bus (when authorized via the installed desktop entry), with automatic fallback to `spectacle -f -b -n` and `grim`. Consumes fresh KWin window geometry snapshots written by `toolbox-host`.
  - Linux X11: `x11rb` root `get_image` and `_NET_CLIENT_LIST_STACKING`.
  - macOS: `screencapture -x -t png`.
- `smart_detect`: Two-tier region detection combining OS top-level windows with a fast visual content-block border detector on the frozen image.
- `model`: Geometry primitives and an editable vector annotation document (`Rect`, `Ellipse`, `Arrow`, `Brush`, `Highlighter`, `Text`, `Mosaic`, `GaussianBlur`, `StepNumber`) with hit-testing, move/recolor/delete, and undo/redo.
- `render`: Software compositor using `tiny-skia` and `ab_glyph`/`fontdb` for CJK-capable text rendering, pixelation mosaic, 3-pass separable box blur, selection handles, and a zoomed pixel loupe with color sampling.
- `io`: Clipboard image/text copy (`arboard` with Linux `wl-copy` fallback), PNG/JPEG encoding, and timestamped Quick Save.
- `qr`: Local QR code detection and decoding using `rqrr`.
- `ocr`: On-demand downloadable offline PaddleOCR (`PP-OCRv6_small`) inference via `pure-onnx-ocr` (`tract-onnx`), with automatic mirror fallback (`huggingface.co` -> `hf-mirror.com`), progress reporting, cancellation, and natural reading-order text assembly.
