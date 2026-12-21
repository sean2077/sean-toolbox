//! Platform-native OCR backends: Windows WinRT (`Windows.Media.Ocr`) and
//! macOS Vision (`VNRecognizeTextRequest`). Linux returns an explicit error so
//! callers can fall back to an offline PaddleOCR model.

#[cfg(any(windows, target_os = "macos"))]
use crate::model::RectI;
use crate::ocr::OcrTextBlock;
#[cfg(any(windows, target_os = "macos"))]
use crate::ocr::assemble_reading_order;
use serde::{Deserialize, Serialize};

/// A system-installed OCR language option (populated on Windows when WinRT OCR
/// language packs are present).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemOcrLanguage {
    pub tag: String,
    pub display_name: String,
}

/// Enumerate selectable system OCR language packs on the current OS.
/// Returns an empty list on macOS (Vision auto-detects languages) and Linux.
pub fn available_system_languages() -> Vec<SystemOcrLanguage> {
    #[cfg(windows)]
    {
        windows_impl::available_languages()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Run OS-native text recognition on an RGBA image.
pub fn recognize_native(
    image: &image::RgbaImage,
    language_override: Option<&str>,
) -> Result<(String, Vec<OcrTextBlock>), String> {
    #[cfg(windows)]
    {
        windows_impl::recognize(image, language_override)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = language_override;
        macos_impl::recognize(image)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (image, language_override);
        Err("System native OCR is not supported on this platform".into())
    }
}

/// Join WinRT OCR words on a single line without inserting artificial spaces
/// between adjacent CJK characters.
#[allow(dead_code)]
pub(crate) fn join_ocr_words(words: &[String]) -> String {
    let mut out = String::new();
    for word in words {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let (Some(prev_char), Some(next_char)) = (out.chars().last(), trimmed.chars().next())
            && !is_cjk_char(prev_char)
            && !is_cjk_char(next_char)
        {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

#[allow(dead_code)]
fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x2FFF
            | 0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use image::imageops::FilterType;
    use windows::{
        Globalization::Language,
        Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Storage::Streams::DataWriter,
        core::HSTRING,
    };

    pub fn available_languages() -> Vec<SystemOcrLanguage> {
        let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for lang in list {
            if let (Ok(tag), Ok(name)) = (lang.LanguageTag(), lang.DisplayName()) {
                let tag_str = tag.to_string();
                let name_str = name.to_string();
                if !tag_str.is_empty() {
                    out.push(SystemOcrLanguage {
                        tag: tag_str,
                        display_name: name_str,
                    });
                }
            }
        }
        out
    }

    pub fn recognize(
        image: &image::RgbaImage,
        language_override: Option<&str>,
    ) -> Result<(String, Vec<OcrTextBlock>), String> {
        let engine = match language_override.map(str::trim).filter(|s| !s.is_empty()) {
            Some(tag) => {
                let htag = HSTRING::from(tag);
                let lang = Language::CreateLanguage(&htag)
                    .map_err(|e| format!("Invalid Windows OCR language '{tag}': {e}"))?;
                OcrEngine::TryCreateFromLanguage(&lang).map_err(|e| {
                    format!("Windows OCR language '{tag}' is not installed or unavailable: {e}")
                })?
            }
            None => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| {
                format!("Failed to initialize Windows OCR from user profile languages: {e}")
            })?,
        };

        let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(256);
        let (src_w, src_h) = (image.width().max(1), image.height().max(1));
        let scale = if src_w > max_dim || src_h > max_dim {
            f64::from(max_dim) / f64::from(src_w.max(src_h))
        } else {
            1.0
        };
        let resized;
        let working = if scale < 1.0 {
            let nw = ((f64::from(src_w) * scale).round() as u32).max(1);
            let nh = ((f64::from(src_h) * scale).round() as u32).max(1);
            resized = image::imageops::resize(image, nw, nh, FilterType::Triangle);
            &resized
        } else {
            image
        };

        let w = working.width();
        let h = working.height();
        let mut bgra = Vec::with_capacity((w as usize) * (h as usize) * 4);
        for px in working.pixels() {
            let [r, g, b, a] = px.0;
            bgra.extend_from_slice(&[b, g, r, a]);
        }

        let writer = DataWriter::new().map_err(|e| format!("Windows OCR DataWriter error: {e}"))?;
        writer
            .WriteBytes(&bgra)
            .map_err(|e| format!("Windows OCR buffer write error: {e}"))?;
        let buffer = writer
            .DetachBuffer()
            .map_err(|e| format!("Windows OCR detach buffer error: {e}"))?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            w as i32,
            h as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .map_err(|e| format!("Windows OCR SoftwareBitmap error: {e}"))?;

        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| format!("Windows OCR RecognizeAsync error: {e}"))?
            .join()
            .map_err(|e| format!("Windows OCR recognition failed: {e}"))?;

        let inv_scale = 1.0 / scale;
        let mut blocks = Vec::new();
        let lines = result
            .Lines()
            .map_err(|e| format!("Windows OCR lines error: {e}"))?;
        for line in lines {
            let Ok(words_view) = line.Words() else {
                continue;
            };
            let mut word_texts = Vec::new();
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;

            for word in words_view {
                if let Ok(text) = word.Text() {
                    let s = text.to_string();
                    if !s.trim().is_empty() {
                        word_texts.push(s);
                    }
                }
                if let Ok(r) = word.BoundingRect() {
                    let x1 = f64::from(r.X) * inv_scale;
                    let y1 = f64::from(r.Y) * inv_scale;
                    let x2 = f64::from(r.X + r.Width) * inv_scale;
                    let y2 = f64::from(r.Y + r.Height) * inv_scale;
                    min_x = min_x.min(x1);
                    min_y = min_y.min(y1);
                    max_x = max_x.max(x2);
                    max_y = max_y.max(y2);
                }
            }

            let text = if word_texts.is_empty() {
                line.Text().map(|s| s.to_string()).unwrap_or_default()
            } else {
                join_ocr_words(&word_texts)
            };
            let trimmed = text.trim().to_owned();
            if trimmed.is_empty() {
                continue;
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
            blocks.push(OcrTextBlock {
                text: trimmed,
                confidence: 1.0,
                rect,
            });
        }

        let full_text = assemble_reading_order(&mut blocks);
        Ok((full_text, blocks))
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::*;
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;

    type Obj = *mut c_void;
    type Ref = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: Ref);
        fn CFDataCreate(allocator: Ref, bytes: *const u8, length: isize) -> Ref;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> Ref;
        fn CGDataProviderCreateWithCFData(data: Ref) -> Ref;
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: Ref,
            bitmap_info: u32,
            provider: Ref,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> Ref;
    }

    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "Vision", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Obj;
        fn sel_registerName(name: *const c_char) -> Obj;
        fn objc_msgSend();
        #[cfg(target_arch = "x86_64")]
        fn objc_msgSend_stret();
    }

    unsafe fn cls(name: &CStr) -> Obj {
        unsafe { objc_getClass(name.as_ptr()) }
    }

    unsafe fn sel(name: &CStr) -> Obj {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    unsafe fn msg0(obj: Obj, s: Obj) -> Obj {
        let f: unsafe extern "C" fn(Obj, Obj) -> Obj =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    unsafe fn msg1_obj(obj: Obj, s: Obj, a1: Obj) -> Obj {
        let f: unsafe extern "C" fn(Obj, Obj, Obj) -> Obj =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) }
    }

    unsafe fn msg1_usize(obj: Obj, s: Obj, a1: usize) -> Obj {
        let f: unsafe extern "C" fn(Obj, Obj, usize) -> Obj =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) }
    }

    unsafe fn msg1_bool(obj: Obj, s: Obj, a1: u8) {
        let f: unsafe extern "C" fn(Obj, Obj, u8) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) };
    }

    unsafe fn msg1_isize(obj: Obj, s: Obj, a1: isize) {
        let f: unsafe extern "C" fn(Obj, Obj, isize) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) };
    }

    unsafe fn msg0_usize(obj: Obj, s: Obj) -> usize {
        let f: unsafe extern "C" fn(Obj, Obj) -> usize =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    unsafe fn msg0_f32(obj: Obj, s: Obj) -> f32 {
        let f: unsafe extern "C" fn(Obj, Obj) -> f32 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    unsafe fn msg0_cstr(obj: Obj, s: Obj) -> *const c_char {
        let f: unsafe extern "C" fn(Obj, Obj) -> *const c_char =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    unsafe fn msg1_responds(obj: Obj, s: Obj, target_sel: Obj) -> bool {
        let f: unsafe extern "C" fn(Obj, Obj, Obj) -> u8 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, target_sel) != 0 }
    }

    unsafe fn msg2_obj_err(obj: Obj, s: Obj, a1: Obj, err: *mut Obj) -> bool {
        let f: unsafe extern "C" fn(Obj, Obj, Obj, *mut Obj) -> u8 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1, err) != 0 }
    }

    unsafe fn msg2_cgimg_dict(obj: Obj, s: Obj, img: Ref, dict: Obj) -> Obj {
        let f: unsafe extern "C" fn(Obj, Obj, Ref, Obj) -> Obj =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, img, dict) }
    }

    unsafe fn msg0_cgrect(obj: Obj, s: Obj) -> CGRect {
        #[cfg(target_arch = "x86_64")]
        {
            let f: unsafe extern "C" fn(*mut CGRect, Obj, Obj) =
                unsafe { std::mem::transmute(objc_msgSend_stret as *const ()) };
            let mut out = CGRect::default();
            unsafe { f(&mut out, obj, s) };
            out
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let f: unsafe extern "C" fn(Obj, Obj) -> CGRect =
                unsafe { std::mem::transmute(objc_msgSend as *const ()) };
            unsafe { f(obj, s) }
        }
    }

    unsafe fn nsstring(s: &CStr) -> Obj {
        let f: unsafe extern "C" fn(Obj, Obj, *const c_char) -> Obj =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(cls(c"NSString"), sel(c"stringWithUTF8String:"), s.as_ptr()) }
    }

    pub fn recognize(image: &image::RgbaImage) -> Result<(String, Vec<OcrTextBlock>), String> {
        let w = image.width() as usize;
        let h = image.height() as usize;
        if w == 0 || h == 0 {
            return Ok((String::new(), Vec::new()));
        }

        unsafe {
            let pool = msg0(msg0(cls(c"NSAutoreleasePool"), sel(c"alloc")), sel(c"init"));
            let result = recognize_inner(image, w, h);
            let _: Obj = msg0(pool, sel(c"drain"));
            result
        }
    }

    unsafe fn recognize_inner(
        image: &image::RgbaImage,
        w: usize,
        h: usize,
    ) -> Result<(String, Vec<OcrTextBlock>), String> {
        // kCGBitmapByteOrder32Big (4 << 12) | kCGImageAlphaPremultipliedLast (1)
        const BITMAP_INFO: u32 = (4 << 12) | 1;
        let raw = image.as_raw();
        let cf_data = unsafe { CFDataCreate(ptr::null(), raw.as_ptr(), raw.len() as isize) };
        if cf_data.is_null() {
            return Err("macOS Vision: failed to allocate CFData".into());
        }
        let provider = unsafe { CGDataProviderCreateWithCFData(cf_data) };
        unsafe { CFRelease(cf_data) };
        if provider.is_null() {
            return Err("macOS Vision: failed to create CGDataProvider".into());
        }
        let color_space = unsafe { CGColorSpaceCreateDeviceRGB() };
        if color_space.is_null() {
            unsafe { CFRelease(provider) };
            return Err("macOS Vision: failed to create CGColorSpace".into());
        }
        let cg_image = unsafe {
            CGImageCreate(
                w,
                h,
                8,
                32,
                w * 4,
                color_space,
                BITMAP_INFO,
                provider,
                ptr::null(),
                false,
                0,
            )
        };
        unsafe {
            CFRelease(color_space);
            CFRelease(provider);
        }
        if cg_image.is_null() {
            return Err("macOS Vision: failed to create CGImage".into());
        }

        let req_cls = unsafe { cls(c"VNRecognizeTextRequest") };
        let handler_cls = unsafe { cls(c"VNImageRequestHandler") };
        if req_cls.is_null() || handler_cls.is_null() {
            unsafe { CFRelease(cg_image) };
            return Err("macOS Vision framework classes are unavailable".into());
        }

        let request = unsafe { msg0(req_cls, sel(c"new")) };
        if request.is_null() {
            unsafe { CFRelease(cg_image) };
            return Err("macOS Vision: failed to create VNRecognizeTextRequest".into());
        }

        // VNRequestTextRecognitionLevelAccurate == 0
        unsafe {
            msg1_isize(request, sel(c"setRecognitionLevel:"), 0);
            msg1_bool(request, sel(c"setUsesLanguageCorrection:"), 1);
            let auto_sel = sel(c"setAutomaticallyDetectsLanguage:");
            if msg1_responds(request, sel(c"respondsToSelector:"), auto_sel) {
                msg1_bool(request, auto_sel, 1);
            } else {
                let langs = msg0(cls(c"NSMutableArray"), sel(c"array"));
                for tag in [c"zh-Hans", c"zh-Hant", c"en-US", c"ja-JP"] {
                    let s = nsstring(tag);
                    let _ = msg1_obj(langs, sel(c"addObject:"), s);
                }
                let _ = msg1_obj(request, sel(c"setRecognitionLanguages:"), langs);
            }
        }

        let empty_dict = unsafe { msg0(cls(c"NSDictionary"), sel(c"dictionary")) };
        let handler = unsafe {
            let alloc = msg0(handler_cls, sel(c"alloc"));
            msg2_cgimg_dict(
                alloc,
                sel(c"initWithCGImage:options:"),
                cg_image,
                empty_dict,
            )
        };
        unsafe { CFRelease(cg_image) };
        if handler.is_null() {
            unsafe {
                let _ = msg0(request, sel(c"release"));
            };
            return Err("macOS Vision: failed to create VNImageRequestHandler".into());
        }

        let requests = unsafe { msg1_obj(cls(c"NSArray"), sel(c"arrayWithObject:"), request) };
        let mut ns_err: Obj = ptr::null_mut();
        let ok = unsafe {
            msg2_obj_err(
                handler,
                sel(c"performRequests:error:"),
                requests,
                &mut ns_err,
            )
        };
        if !ok {
            let detail = if !ns_err.is_null() {
                let desc = unsafe { msg0(ns_err, sel(c"localizedDescription")) };
                let cptr = if !desc.is_null() {
                    unsafe { msg0_cstr(desc, sel(c"UTF8String")) }
                } else {
                    ptr::null()
                };
                if !cptr.is_null() {
                    unsafe { CStr::from_ptr(cptr) }
                        .to_string_lossy()
                        .into_owned()
                } else {
                    "unknown error".into()
                }
            } else {
                "unknown error".into()
            };
            unsafe {
                let _ = msg0(handler, sel(c"release"));
                let _ = msg0(request, sel(c"release"));
            }
            return Err(format!("macOS Vision OCR failed: {detail}"));
        }

        let mut blocks = Vec::new();
        let observations = unsafe { msg0(request, sel(c"results")) };
        if !observations.is_null() {
            let count = unsafe { msg0_usize(observations, sel(c"count")) };
            let fw = w as f64;
            let fh = h as f64;
            for i in 0..count {
                let obs = unsafe { msg1_usize(observations, sel(c"objectAtIndex:"), i) };
                if obs.is_null() {
                    continue;
                }
                let candidates = unsafe { msg1_usize(obs, sel(c"topCandidates:"), 1) };
                if candidates.is_null() || unsafe { msg0_usize(candidates, sel(c"count")) } == 0 {
                    continue;
                }
                let cand = unsafe { msg1_usize(candidates, sel(c"objectAtIndex:"), 0) };
                if cand.is_null() {
                    continue;
                }
                let ns_str = unsafe { msg0(cand, sel(c"string")) };
                if ns_str.is_null() {
                    continue;
                }
                let cptr = unsafe { msg0_cstr(ns_str, sel(c"UTF8String")) };
                if cptr.is_null() {
                    continue;
                }
                let text = unsafe { CStr::from_ptr(cptr) }
                    .to_string_lossy()
                    .trim()
                    .to_owned();
                if text.is_empty() {
                    continue;
                }
                let confidence = unsafe { msg0_f32(cand, sel(c"confidence")) };
                let bbox = unsafe { msg0_cgrect(obs, sel(c"boundingBox")) };
                // Vision boundingBox uses normalized [0..1] coordinates with bottom-left origin.
                let x1 = (bbox.origin.x * fw).floor() as i32;
                let x2 = ((bbox.origin.x + bbox.size.width) * fw).ceil() as i32;
                let y1 = ((1.0 - (bbox.origin.y + bbox.size.height)) * fh).floor() as i32;
                let y2 = ((1.0 - bbox.origin.y) * fh).ceil() as i32;
                blocks.push(OcrTextBlock {
                    text,
                    confidence,
                    rect: RectI::from_points(x1, y1, x2, y2),
                });
            }
        }

        unsafe {
            let _ = msg0(handler, sel(c"release"));
            let _ = msg0(request, sel(c"release"));
        }

        let full_text = assemble_reading_order(&mut blocks);
        Ok((full_text, blocks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_ocr_words_drops_cjk_gaps_and_preserves_latin_spaces() {
        let words = vec![
            "你".into(),
            "好".into(),
            "Hello".into(),
            "World".into(),
            "测".into(),
            "试".into(),
            "123".into(),
        ];
        assert_eq!(join_ocr_words(&words), "你好Hello World测试123");
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn linux_reports_native_ocr_unavailable() {
        assert!(available_system_languages().is_empty());
        let img = image::RgbaImage::new(16, 16);
        assert!(recognize_native(&img, None).is_err());
    }
}
