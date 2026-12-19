//! Windows clipboard backend.
//!
//! A message-only window receives `WM_CLIPBOARDUPDATE`. Reads cover
//! CF_UNICODETEXT, CF_HTML, PNG/CF_DIB and CF_HDROP; writes set the matching
//! formats plus the `SeanToolbox.ClipOrigin` marker for loop suppression.
//!
//! Files announced by the peer are published as a delayed-rendered `CF_HDROP`:
//! the paste's `GetClipboardData` sends `WM_RENDERFORMAT`, and the window asks
//! the service for the staged files. Queued writes post `WM_APP` so the
//! window thread sleeps in `MsgWaitForMultipleObjects` instead of polling.

use crate::backend::{
    Backend, BackendEvent, Fetcher, ORIGIN_WINDOWS_FORMAT, PASTE_WAIT, ReadContent,
};
use crate::cf_html;
use crate::image_codec::{dib_to_png, png_to_dib};
use crate::model::ClipboardContent;
use crate::protocol::MAX_MANIFEST_ENTRIES;
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc::Sender,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_CLASS_ALREADY_EXISTS, GetLastError, GlobalFree, HGLOBAL, HMODULE, HWND, LPARAM,
        LRESULT, WPARAM,
    },
    System::{
        DataExchange::{
            AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
            IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
            RemoveClipboardFormatListener, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY},
        Threading::{INFINITE, Sleep},
    },
    UI::{
        Shell::{DROPFILES, DragQueryFileW, HDROP},
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_MESSAGE, MSG,
            MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
            RegisterClassW, TranslateMessage, WM_APP, WM_CLIPBOARDUPDATE, WM_RENDERALLFORMATS,
            WM_RENDERFORMAT, WNDCLASSW,
        },
    },
};

const HTML_FORMAT: &str = "HTML Format";
const PNG_FORMAT: &str = "PNG";
const PREFERRED_DROP_EFFECT: &str = "Preferred DropEffect";
const EXCLUDE_FORMAT: &str = "ExcludeClipboardContentFromMonitorProcessing";
const INCLUDE_HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";
const VIEWER_IGNORE_FORMAT: &str = "Clipboard Viewer Ignore";
const CLOUD_UPLOAD_FORMAT: &str = "CanUploadToCloudClipboard";
const WM_WAKE: u32 = WM_APP + 1;
const MAX_CLIPBOARD_READ_BYTES: usize = 128 * 1024 * 1024;

enum PendingAction {
    Write(ClipboardContent),
    OfferFiles(String, Fetcher),
}

thread_local! {
    // `WM_RENDERFORMAT` is sent directly to the clipboard owner's window
    // procedure, so the procedure needs the backend state for this thread.
    static WINDOW_INNER: RefCell<Option<Arc<Inner>>> = const { RefCell::new(None) };
}

pub fn backend() -> Result<Box<dyn Backend>, String> {
    Ok(Box::new(WindowsBackend::new()))
}

pub struct WindowsBackend {
    inner: Arc<Inner>,
    thread: Option<thread::JoinHandle<()>>,
}

struct Inner {
    latest: Mutex<Option<ReadContent>>,
    pending: Mutex<Option<PendingAction>>,
    /// Announced files currently owned on the clipboard.
    files: Mutex<Option<(String, Fetcher)>>,
    events: Mutex<Option<Sender<BackendEvent>>>,
    stop: AtomicBool,
    hwnd: AtomicIsize,
}

impl Inner {
    fn wake(&self) {
        // SeqCst pairs with `hwnd.store(..., SeqCst)` + `stop.load(SeqCst)` in
        // `run()` (Dekker pattern) so `Drop` can never miss `hwnd` while `run()`
        // misses `stop` and sleeps forever in `MsgWaitForMultipleObjects`.
        let hwnd = self.hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            unsafe { PostMessageW(hwnd as HWND, WM_WAKE, 0, 0) };
        }
    }
}

impl WindowsBackend {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                latest: Mutex::new(None),
                pending: Mutex::new(None),
                files: Mutex::new(None),
                events: Mutex::new(None),
                stop: AtomicBool::new(false),
                hwnd: AtomicIsize::new(0),
            }),
            thread: None,
        }
    }
}

impl Default for WindowsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WindowsBackend {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::SeqCst);
        self.inner.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Backend for WindowsBackend {
    fn watch(&mut self, events: Sender<BackendEvent>) -> Result<(), String> {
        if self.thread.is_some() {
            return Ok(());
        }
        *self.inner.events.lock().unwrap() = Some(events);
        let inner = self.inner.clone();
        let handle = thread::Builder::new()
            .name("toolbox-clipboard-win32".into())
            .spawn(move || {
                if let Err(error) = run(inner.clone()) {
                    eprintln!("Sean Toolbox clipboard (Windows): {error}");
                    if let Some(events) = inner.events.lock().unwrap().as_ref() {
                        let _ = events.send(BackendEvent::Unavailable);
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        self.thread = Some(handle);
        Ok(())
    }

    fn read(&mut self) -> Result<ReadContent, String> {
        self.inner
            .latest
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| "no unread clipboard change".into())
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), String> {
        *self.inner.pending.lock().unwrap() = Some(PendingAction::Write(content.clone()));
        self.inner.wake();
        Ok(())
    }

    fn offer_files(&mut self, id: &str, fetcher: Fetcher) -> Result<(), String> {
        *self.inner.pending.lock().unwrap() =
            Some(PendingAction::OfferFiles(id.to_owned(), fetcher));
        self.inner.wake();
        Ok(())
    }
}

/// Register the process-wide Win32 message-only window class once so rapid
/// backend restarts (`stop()` -> `start()`) never race `RegisterClassW` against
/// `UnregisterClassW`.
fn ensure_window_class(class_name: &[u16], hinstance: HMODULE) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            let window_class = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance as _,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            let atom = unsafe { RegisterClassW(&window_class) };
            if atom == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
                return Err("RegisterClassW failed".into());
            }
            Ok(())
        })
        .clone()
}

fn run(inner: Arc<Inner>) -> Result<(), String> {
    if inner.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let class_name = wide("SeanToolboxClipboard");
    let hinstance =
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
    ensure_window_class(&class_name, hinstance)?;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            hinstance as _,
            std::ptr::null_mut(),
        )
    };
    if hwnd as isize == 0 {
        return Err("CreateWindowExW failed".into());
    }
    WINDOW_INNER.with(|slot| *slot.borrow_mut() = Some(inner.clone()));
    inner.hwnd.store(hwnd as isize, Ordering::SeqCst);
    if inner.stop.load(Ordering::SeqCst) {
        inner.hwnd.store(0, Ordering::SeqCst);
        WINDOW_INNER.with(|slot| *slot.borrow_mut() = None);
        unsafe { DestroyWindow(hwnd) };
        return Ok(());
    }
    if unsafe { AddClipboardFormatListener(hwnd) } == 0 {
        inner.hwnd.store(0, Ordering::SeqCst);
        WINDOW_INNER.with(|slot| *slot.borrow_mut() = None);
        unsafe { DestroyWindow(hwnd) };
        return Err("AddClipboardFormatListener failed".into());
    }
    while !inner.stop.load(Ordering::SeqCst) {
        while let Some(action) = inner.pending.lock().unwrap().take() {
            match action {
                PendingAction::OfferFiles(id, fetcher) => {
                    if let Err(error) = write_files(hwnd, id, fetcher, &inner) {
                        eprintln!("Sean Toolbox clipboard file entry: {error}");
                        write_failed(&inner);
                    }
                }
                PendingAction::Write(content) => {
                    if let Err(error) = write_clipboard(hwnd, &content, &inner) {
                        eprintln!("Sean Toolbox clipboard write: {error}");
                        write_failed(&inner);
                    }
                }
            }
        }
        let mut message: MSG = unsafe { std::mem::zeroed() };
        while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            if message.message == WM_CLIPBOARDUPDATE {
                read_clipboard(hwnd, &inner);
            } else {
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
        // Re-check stop and pending AFTER draining PeekMessageW so a WM_WAKE
        // consumed during PeekMessageW can never leave a write or stop stranded.
        if inner.stop.load(Ordering::SeqCst) || inner.pending.lock().unwrap().is_some() {
            continue;
        }
        // Sleep until a message arrives: clipboard updates, WM_RENDERFORMAT
        // sent by a paste, or WM_WAKE posted for a queued write or stop.
        unsafe {
            MsgWaitForMultipleObjects(0, std::ptr::null(), 0, INFINITE, QS_ALLINPUT);
        }
    }
    inner.hwnd.store(0, Ordering::SeqCst);
    WINDOW_INNER.with(|slot| *slot.borrow_mut() = None);
    cleanup(hwnd);
    Ok(())
}

fn cleanup(hwnd: HWND) {
    unsafe {
        RemoveClipboardFormatListener(hwnd);
        DestroyWindow(hwnd);
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_RENDERFORMAT || message == WM_RENDERALLFORMATS {
        let inner = WINDOW_INNER.with(|slot| slot.borrow().clone());
        if let Some(inner) = inner {
            // WM_RENDERALLFORMATS only arrives when the host exits while it
            // still owns a deferred entry. Fetching everything then would
            // stall shutdown; the unrendered entry simply disappears.
            if message == WM_RENDERFORMAT && wparam as u32 == CF_HDROP as u32 {
                render_files(&inner);
            }
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn write_failed(inner: &Arc<Inner>) {
    if let Some(events) = inner.events.lock().unwrap().as_ref() {
        let _ = events.send(BackendEvent::WriteFailed);
    }
}

fn notify(inner: &Arc<Inner>) {
    if let Some(events) = inner.events.lock().unwrap().as_ref() {
        let _ = events.send(BackendEvent::Changed);
    }
}

fn publish_latest(inner: &Arc<Inner>, read: ReadContent) {
    *inner.latest.lock().unwrap() = Some(read);
    notify(inner);
}

fn open_clipboard(hwnd: HWND, stop: &AtomicBool) -> bool {
    for _ in 0..10 {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        if unsafe { OpenClipboard(hwnd) } != 0 {
            return true;
        }
        unsafe { Sleep(25) };
    }
    false
}

fn read_clipboard(hwnd: HWND, inner: &Arc<Inner>) {
    if !open_clipboard(hwnd, &inner.stop) {
        if !inner.stop.load(Ordering::Acquire) {
            eprintln!("Sean Toolbox clipboard: OpenClipboard stayed busy after 10 retries");
        }
        return;
    }
    let read = read_locked();
    unsafe { CloseClipboard() };
    if let Some(read) = read {
        if !read.remote_origin {
            *inner.files.lock().unwrap() = None;
        }
        publish_latest(inner, read);
    }
}

fn read_locked() -> Option<ReadContent> {
    let origin = register(ORIGIN_WINDOWS_FORMAT);
    if origin != 0 && unsafe { IsClipboardFormatAvailable(origin) } != 0 {
        return Some(ReadContent {
            content: ClipboardContent::default(),
            remote_origin: true,
            sensitive: false,
        });
    }
    if is_sensitive() {
        return Some(ReadContent {
            content: ClipboardContent::default(),
            remote_origin: false,
            sensitive: true,
        });
    }
    let mut content = ClipboardContent::default();
    if let Some(bytes) = clipboard_bytes(CF_UNICODETEXT as u32) {
        content.text = decode_utf16(&bytes);
    }
    let html_format = register(HTML_FORMAT);
    if html_format != 0
        && let Some(bytes) = clipboard_bytes(html_format)
    {
        content.html = cf_html::parse(&bytes);
    }
    let png_format = register(PNG_FORMAT);
    if png_format != 0
        && let Some(bytes) = clipboard_bytes(png_format)
        && !bytes.is_empty()
    {
        content.image = Some(bytes);
    } else if let Some(png) = clipboard_bytes(CF_DIBV5 as u32)
        .and_then(|bytes| dib_to_png(&bytes))
        .or_else(|| clipboard_bytes(CF_DIB as u32).and_then(|bytes| dib_to_png(&bytes)))
    {
        content.image = Some(png);
    }
    content.files = read_files();
    Some(ReadContent {
        content,
        remote_origin: false,
        sensitive: false,
    })
}

fn is_sensitive() -> bool {
    let exclude = register(EXCLUDE_FORMAT);
    if exclude != 0 && unsafe { IsClipboardFormatAvailable(exclude) } != 0 {
        return true;
    }
    let ignore = register(VIEWER_IGNORE_FORMAT);
    if ignore != 0 && unsafe { IsClipboardFormatAvailable(ignore) } != 0 {
        return true;
    }
    let history = register(INCLUDE_HISTORY_FORMAT);
    if history != 0
        && unsafe { IsClipboardFormatAvailable(history) } != 0
        && let Some(bytes) = clipboard_bytes(history)
        && bytes.len() >= 4
        && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0
    {
        return true;
    }
    false
}

fn write_clipboard(
    hwnd: HWND,
    content: &ClipboardContent,
    inner: &Arc<Inner>,
) -> Result<(), String> {
    if !open_clipboard(hwnd, &inner.stop) {
        return Err("OpenClipboard failed after 10 retries".into());
    }
    let result = write_locked(content);
    unsafe { CloseClipboard() };
    if result.is_ok() {
        *inner.files.lock().unwrap() = None;
        *inner.latest.lock().unwrap() = None;
    }
    result
}

fn write_locked(content: &ClipboardContent) -> Result<(), String> {
    if unsafe { EmptyClipboard() } == 0 {
        return Err("EmptyClipboard failed".into());
    }
    // Set the origin marker FIRST so even a partial write failure never leaves
    // unmarked content on the clipboard that could echo back to the peer.
    let origin = register(ORIGIN_WINDOWS_FORMAT);
    if origin != 0 {
        set_bytes(origin, &utf16_bytes(&content.fingerprint()))?;
    }
    if let Some(text) = &content.text {
        set_bytes(CF_UNICODETEXT as u32, &utf16_bytes(text))?;
    }
    if let Some(html) = &content.html {
        let format = register(HTML_FORMAT);
        if format == 0 {
            return Err("cannot register HTML Format".into());
        }
        set_bytes(format, &cf_html::build(html))?;
    }
    if let Some(image) = &content.image {
        let format = register(PNG_FORMAT);
        if format != 0 {
            set_bytes(format, image)?;
        }
        if let Some(dib) = png_to_dib(image) {
            set_bytes(CF_DIB as u32, &dib)?;
        }
    }
    Ok(())
}

fn set_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    let handle = global_from_bytes(bytes)?;
    if unsafe { SetClipboardData(format, handle) } as isize == 0 {
        unsafe { GlobalFree(handle) };
        return Err("SetClipboardData failed".into());
    }
    Ok(())
}

/// Publish announced files as a delayed-rendered `CF_HDROP`.
fn write_files(hwnd: HWND, id: String, fetcher: Fetcher, inner: &Arc<Inner>) -> Result<(), String> {
    if !open_clipboard(hwnd, &inner.stop) {
        return Err("OpenClipboard failed after 10 retries".into());
    }
    let result = (|| -> Result<(), String> {
        if unsafe { EmptyClipboard() } == 0 {
            return Err("EmptyClipboard failed".into());
        }
        // A NULL handle means delayed rendering; the call returns NULL then.
        unsafe { SetClipboardData(CF_HDROP as u32, std::ptr::null_mut()) };
        let format = register(PREFERRED_DROP_EFFECT);
        if format != 0 {
            set_bytes(format, &DROPEFFECT_COPY.to_le_bytes())?;
        }
        let origin = register(ORIGIN_WINDOWS_FORMAT);
        if origin != 0 {
            set_bytes(origin, &utf16_bytes(&id))?;
        }
        // Keep Win+V history and the cloud clipboard from rendering the entry
        // (and starting the transfer) right after the copy.
        for name in [INCLUDE_HISTORY_FORMAT, CLOUD_UPLOAD_FORMAT] {
            let format = register(name);
            if format != 0 {
                set_bytes(format, &0u32.to_le_bytes())?;
            }
        }
        Ok(())
    })();
    unsafe { CloseClipboard() };
    if result.is_ok() {
        *inner.files.lock().unwrap() = Some((id, fetcher));
        *inner.latest.lock().unwrap() = None;
    }
    result
}

/// Answer `WM_RENDERFORMAT` for `CF_HDROP`. If the files are not staged within
/// [`PASTE_WAIT`] nothing is rendered: the paste gets no data, the format stays
/// delayed and the next paste asks again.
fn render_files(inner: &Arc<Inner>) {
    let Some((id, fetcher)) = inner.files.lock().unwrap().clone() else {
        return;
    };
    match fetcher.fetch(&id, PASTE_WAIT) {
        Ok(paths) => {
            if let Err(error) =
                dropfiles(&paths).and_then(|bytes| set_bytes(CF_HDROP as u32, &bytes))
            {
                eprintln!("Sean Toolbox clipboard: render files: {error}");
            }
        }
        Err(error) => eprintln!("Sean Toolbox clipboard: files not ready: {error}"),
    }
}

fn utf16_bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() * 2 + 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes
}

fn global_from_bytes(bytes: &[u8]) -> Result<HGLOBAL, String> {
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
    if handle as isize == 0 {
        return Err("GlobalAlloc failed".into());
    }
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        unsafe { GlobalFree(handle) };
        return Err("GlobalLock failed".into());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast(), bytes.len());
        GlobalUnlock(handle);
    }
    Ok(handle)
}

fn clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    let handle = unsafe { GetClipboardData(format) };
    if handle as isize == 0 {
        return None;
    }
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        return None;
    }
    let size = unsafe { GlobalSize(handle) };
    if size == 0 || size > MAX_CLIPBOARD_READ_BYTES {
        unsafe { GlobalUnlock(handle) };
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size).to_vec() };
    unsafe { GlobalUnlock(handle) };
    Some(bytes)
}

fn decode_utf16(bytes: &[u8]) -> Option<String> {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect::<Vec<_>>();
    if units.is_empty() {
        None
    } else {
        Some(String::from_utf16_lossy(&units))
    }
}

fn read_files() -> Vec<PathBuf> {
    let handle = unsafe { GetClipboardData(CF_HDROP as u32) };
    if handle as isize == 0 {
        return Vec::new();
    }
    let drop = handle as HDROP;
    let count = unsafe { DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0) };
    // Cap pre-allocation and iteration at MAX_MANIFEST_ENTRIES + 1 so
    // malformed or massive CF_HDROP lists cannot stall or OOM the message loop
    // while still preserving the "too many files" rejection in `collect_manifest`.
    let limit = (count as usize).min(MAX_MANIFEST_ENTRIES + 1);
    let mut files = Vec::with_capacity(limit);
    for index in 0..limit {
        let index = index as u32;
        let length = unsafe { DragQueryFileW(drop, index, std::ptr::null_mut(), 0) };
        if length == 0 {
            continue;
        }
        let mut buffer = vec![0u16; length as usize + 1];
        let written =
            unsafe { DragQueryFileW(drop, index, buffer.as_mut_ptr(), buffer.len() as u32) };
        if written == 0 {
            continue;
        }
        buffer.truncate(written as usize);
        files.push(PathBuf::from(String::from_utf16_lossy(&buffer)));
    }
    files
}

fn dropfiles(files: &[PathBuf]) -> Result<Vec<u8>, String> {
    let mut header: DROPFILES = unsafe { std::mem::zeroed() };
    header.pFiles = std::mem::size_of::<DROPFILES>() as u32;
    header.fWide = 1;
    let mut bytes = unsafe {
        std::slice::from_raw_parts(
            (&header as *const DROPFILES).cast::<u8>(),
            std::mem::size_of::<DROPFILES>(),
        )
    }
    .to_vec();
    for file in files {
        for unit in file.to_string_lossy().encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes.extend_from_slice(&0u16.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    Ok(bytes)
}

fn register(name: &str) -> u32 {
    let wide_name = wide(name);
    unsafe { RegisterClipboardFormatW(wide_name.as_ptr()) }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
