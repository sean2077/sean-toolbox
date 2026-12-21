//! V3 Pin-to-Screen multi-window manager: borderless always-on-top pinned
//! captures with smooth scroll zoom, opacity adjustment, native drag,
//! right-click copy/save/OCR/close, and double-click / Esc dismissal.

use crate::{
    Controller, PinWindow, with_controller,
    worker::{OcrTarget, Work},
};
use slint::{
    ComponentHandle, Rgba8Pixel, SharedPixelBuffer, Timer,
    winit_030::{WinitWindowAccessor, winit},
};
use std::time::Duration;
use toolbox_i18n::messages;
use toolbox_screenshot::OcrOutput;

pub(crate) struct PinInstance {
    pub id: i32,
    pub window: PinWindow,
    pub image: image::RgbaImage,
    pub base_scale: f32,
    pub zoom: f32,
    pub opacity: f32,
}

#[derive(Default)]
pub(crate) struct PinsUiState {
    pub next_id: i32,
    pub pins: Vec<PinInstance>,
}

fn rgba_to_slint_image(img: &image::RgbaImage) -> slint::Image {
    let buffer =
        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    slint::Image::from_rgba8(buffer)
}

impl Controller {
    /// Open a new borderless always-on-top PinWindow displaying `image`.
    pub(crate) fn open_pin_window(
        &self,
        image: image::RgbaImage,
        screen_pos: Option<(i32, i32)>,
        scale_factor: f32,
    ) -> Result<(), String> {
        self.idle_timer.stop();
        let pin_id = {
            let mut state = self.state.borrow_mut();
            state.pins.next_id += 1;
            state.pins.next_id
        };

        let base_scale = scale_factor.max(0.5);
        let lw = ((image.width() as f32) / base_scale).round().max(48.0);
        let lh = ((image.height() as f32) / base_scale).round().max(48.0);

        let pin = PinWindow::new().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        pin.set_platform_font_family("Microsoft YaHei UI".into());
        pin.set_pin_id(pin_id);
        pin.set_target_width(lw);
        pin.set_target_height(lh);
        pin.set_pin_image(rgba_to_slint_image(&image));
        pin.set_pin_opacity(1.0);
        connect_pin_callbacks(&pin);

        if let Some((px, py)) = screen_pos {
            pin.window()
                .set_position(slint::PhysicalPosition::new(px, py));
        }
        pin.window().set_size(slint::LogicalSize::new(lw, lh));
        pin.show().map_err(|e| e.to_string())?;
        let configured = pin
            .window()
            .with_winit_window(|win| {
                win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
                #[cfg(windows)]
                {
                    use winit::platform::windows::WindowExtWindows;
                    win.set_skip_taskbar(true);
                }
                if let Some((px, py)) = screen_pos {
                    win.set_outer_position(winit::dpi::PhysicalPosition::new(px, py));
                }
                win.focus_window();
            })
            .is_some();
        if !configured {
            let weak = pin.as_weak();
            let _ = slint::spawn_local(async move {
                let Some(handle) = weak.upgrade() else {
                    return;
                };
                if let Ok(win) = handle.window().winit_window().await {
                    win.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
                    #[cfg(windows)]
                    {
                        use winit::platform::windows::WindowExtWindows;
                        win.set_skip_taskbar(true);
                    }
                    if let Some((px, py)) = screen_pos {
                        win.set_outer_position(winit::dpi::PhysicalPosition::new(px, py));
                    }
                    win.focus_window();
                }
            });
        }
        pin.window().request_redraw();

        self.state.borrow_mut().pins.pins.push(PinInstance {
            id: pin_id,
            window: pin,
            image,
            base_scale,
            zoom: 1.0,
            opacity: 1.0,
        });
        Ok(())
    }

    pub(crate) fn pin_drag_window(&self, pin_id: i32) {
        if let Some(pin) = self
            .state
            .borrow()
            .pins
            .pins
            .iter()
            .find(|p| p.id == pin_id)
        {
            pin.window.window().with_winit_window(|win| {
                let _ = win.drag_window();
            });
        }
    }

    pub(crate) fn pin_scroll_zoom(&self, pin_id: i32, delta_y: f32, ctrl: bool) {
        let hud = {
            let mut state = self.state.borrow_mut();
            let Some(pin) = state.pins.pins.iter_mut().find(|p| p.id == pin_id) else {
                return;
            };
            if ctrl {
                let step = if delta_y > 0.0 { 0.08 } else { -0.08 };
                pin.opacity = (pin.opacity + step).clamp(0.25, 1.0);
                pin.window.set_pin_opacity(pin.opacity);
                format!("{}%", (pin.opacity * 100.0).round() as i32)
            } else {
                let factor = if delta_y > 0.0 { 1.1 } else { 0.91 };
                pin.zoom = (pin.zoom * factor).clamp(0.25, 4.0);
                let new_w = ((pin.image.width() as f32 / pin.base_scale) * pin.zoom)
                    .round()
                    .max(48.0);
                let new_h = ((pin.image.height() as f32 / pin.base_scale) * pin.zoom)
                    .round()
                    .max(48.0);
                pin.window
                    .window()
                    .set_size(slint::LogicalSize::new(new_w, new_h));
                format!("{}%", (pin.zoom * 100.0).round() as i32)
            }
        };
        self.show_pin_hud(pin_id, hud);
    }

    pub(crate) fn pin_reset_zoom(&self, pin_id: i32) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(pin) = state.pins.pins.iter_mut().find(|p| p.id == pin_id) {
                pin.zoom = 1.0;
                pin.opacity = 1.0;
                pin.window.set_pin_opacity(1.0);
                let lw = (pin.image.width() as f32 / pin.base_scale)
                    .round()
                    .max(48.0);
                let lh = (pin.image.height() as f32 / pin.base_scale)
                    .round()
                    .max(48.0);
                pin.window
                    .window()
                    .set_size(slint::LogicalSize::new(lw, lh));
            }
        }
        self.show_pin_hud(pin_id, "100%".into());
    }

    pub(crate) fn pin_set_opacity(&self, pin_id: i32, opacity: f32) {
        let clamped = opacity.clamp(0.25, 1.0);
        {
            let mut state = self.state.borrow_mut();
            if let Some(pin) = state.pins.pins.iter_mut().find(|p| p.id == pin_id) {
                pin.opacity = clamped;
                pin.window.set_pin_opacity(clamped);
            }
        }
        self.show_pin_hud(pin_id, format!("{}%", (clamped * 100.0).round() as i32));
    }

    pub(crate) fn pin_copy_image(&self, pin_id: i32) {
        let img = self
            .state
            .borrow()
            .pins
            .pins
            .iter()
            .find(|p| p.id == pin_id)
            .map(|p| p.image.clone());
        if let Some(img) = img {
            match toolbox_screenshot::copy_image_to_clipboard(&img) {
                Ok(()) => {
                    self.show_pin_hud(pin_id, messages::screenshot_copied().render(self.locale()))
                }
                Err(err) => self.show_pin_hud(pin_id, err),
            }
        }
    }

    pub(crate) fn pin_save_to_memo(&self, pin_id: i32) {
        let img = self
            .state
            .borrow()
            .pins
            .pins
            .iter()
            .find(|p| p.id == pin_id)
            .map(|p| p.image.clone());
        if let Some(img) = img {
            let title = format!("Pin {}", toolbox_screenshot::io::local_timestamp_compact());
            let tag = if matches!(self.locale(), toolbox_i18n::Locale::ZhCn) {
                "贴图".to_owned()
            } else {
                "pin".to_owned()
            };
            match self.save_rgba_to_memo(&img, title, vec![tag]) {
                Ok(()) => {
                    let msg = if matches!(self.locale(), toolbox_i18n::Locale::ZhCn) {
                        "已存入备忘快贴".into()
                    } else {
                        "Saved to memos".into()
                    };
                    self.show_pin_hud(pin_id, msg);
                }
                Err(err) => self.show_pin_hud(pin_id, err),
            }
        }
    }

    pub(crate) fn pin_save_image(&self, pin_id: i32) {
        let img = self
            .state
            .borrow()
            .pins
            .pins
            .iter()
            .find(|p| p.id == pin_id)
            .map(|p| p.image.clone());
        let Some(img) = img else {
            return;
        };
        let default_name = format!(
            "Pin_{}.png",
            toolbox_screenshot::io::local_timestamp_compact()
        );
        self.state.borrow_mut().dialog_open = true;
        let spawned = slint::spawn_local(async move {
            let handle = rfd::AsyncFileDialog::new()
                .add_filter("PNG", &["png"])
                .add_filter("JPEG", &["jpg", "jpeg"])
                .set_file_name(&default_name)
                .save_file()
                .await;
            with_controller(|controller| {
                controller.state.borrow_mut().dialog_open = false;
                if let Some(file) = handle {
                    match toolbox_screenshot::save_image_to_path(&img, file.path()) {
                        Ok(path) => controller.show_pin_hud(
                            pin_id,
                            messages::screenshot_saved(path.display()).render(controller.locale()),
                        ),
                        Err(err) => controller.show_pin_hud(pin_id, err),
                    }
                }
                controller.schedule_unload();
            });
        });
        if spawned.is_err() {
            self.state.borrow_mut().dialog_open = false;
            self.schedule_unload();
        }
    }

    pub(crate) fn pin_run_ocr(&self, pin_id: i32) {
        let img = self
            .state
            .borrow()
            .pins
            .pins
            .iter()
            .find(|p| p.id == pin_id)
            .map(|p| p.image.clone());
        let Some(img) = img else {
            return;
        };

        let qr_results = toolbox_screenshot::decode_qr_codes(&img);
        let root = toolbox_screenshot::default_models_root();
        let status = toolbox_screenshot::model_status(&root);

        if !status.installed {
            if let Some(first_qr) = qr_results.first() {
                if let Some(pin) = self
                    .state
                    .borrow()
                    .pins
                    .pins
                    .iter()
                    .find(|p| p.id == pin_id)
                {
                    pin.window.set_ocr_text(first_qr.content.clone().into());
                    pin.window.set_ocr_visible(true);
                }
            } else {
                self.show_pin_hud(pin_id, messages::ocr_model_required().render(self.locale()));
            }
            return;
        }

        self.show_pin_hud(pin_id, messages::ocr_running().render(self.locale()));
        let req_id = {
            let mut state = self.state.borrow_mut();
            state.screenshot.ocr_next_request_id += 1;
            state.screenshot.ocr_next_request_id
        };
        self.send(Work::RunOcr {
            request_id: req_id,
            target: OcrTarget::Pin(pin_id),
            image: img,
        });
    }

    pub(crate) fn receive_pin_ocr_result(&self, pin_id: i32, result: Result<OcrOutput, String>) {
        match result {
            Ok(output) => {
                let text = if output.full_text.is_empty() {
                    messages::ocr_no_text_found().render(self.locale())
                } else {
                    output.full_text
                };
                if let Some(pin) = self
                    .state
                    .borrow()
                    .pins
                    .pins
                    .iter()
                    .find(|p| p.id == pin_id)
                {
                    pin.window.set_ocr_text(text.into());
                    pin.window.set_ocr_visible(true);
                    pin.window.set_hud_text("".into());
                }
            }
            Err(err) => self.show_pin_hud(pin_id, err),
        }
    }

    pub(crate) fn pin_copy_ocr(&self, pin_id: i32, text: String) {
        match toolbox_screenshot::copy_text_to_clipboard(&text) {
            Ok(()) => self.show_pin_hud(
                pin_id,
                messages::screenshot_text_copied().render(self.locale()),
            ),
            Err(err) => self.show_pin_hud(pin_id, err),
        }
    }

    pub(crate) fn close_pin(&self, pin_id: i32) {
        let removed = {
            let mut state = self.state.borrow_mut();
            if let Some(pos) = state.pins.pins.iter().position(|p| p.id == pin_id) {
                Some(state.pins.pins.remove(pos))
            } else {
                None
            }
        };
        if let Some(pin) = removed {
            let _ = pin.window.hide();
        }
        self.schedule_unload();
    }

    fn show_pin_hud(&self, pin_id: i32, text: String) {
        if let Some(pin) = self
            .state
            .borrow()
            .pins
            .pins
            .iter()
            .find(|p| p.id == pin_id)
        {
            pin.window.set_hud_text(text.into());
        }
        Timer::single_shot(Duration::from_millis(1600), move || {
            with_controller(|controller| {
                if let Some(pin) = controller
                    .state
                    .borrow()
                    .pins
                    .pins
                    .iter()
                    .find(|p| p.id == pin_id)
                {
                    pin.window.set_hud_text("".into());
                }
            });
        });
    }
}

fn connect_pin_callbacks(pin: &PinWindow) {
    pin.on_drag_window(|id| with_controller(|c| c.pin_drag_window(id)));
    pin.on_scroll_zoom(|id, delta, ctrl| with_controller(|c| c.pin_scroll_zoom(id, delta, ctrl)));
    pin.on_copy_pin(|id| with_controller(|c| c.pin_copy_image(id)));
    pin.on_save_pin(|id| with_controller(|c| c.pin_save_image(id)));
    pin.on_save_pin_to_memo(|id| with_controller(|c| c.pin_save_to_memo(id)));
    pin.on_ocr_pin(|id| with_controller(|c| c.pin_run_ocr(id)));
    pin.on_reset_zoom(|id| with_controller(|c| c.pin_reset_zoom(id)));
    pin.on_set_opacity(|id, op| with_controller(|c| c.pin_set_opacity(id, op)));
    pin.on_copy_ocr(|id, text| with_controller(|c| c.pin_copy_ocr(id, text.into())));
    pin.on_close_pin(|id| with_controller(|c| c.close_pin(id)));
    let close_id = pin.get_pin_id();
    pin.window().on_close_requested(move || {
        with_controller(|c| c.close_pin(close_id));
        slint::CloseRequestResponse::HideWindow
    });
}
