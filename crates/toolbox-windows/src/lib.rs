//! Native application-window control. A service lives on one worker thread; it
//! does not run a background polling loop when idle.
mod backend;
mod engine;
mod geometry;
mod launch;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub use backend::{Desktop, Window, WindowRect, quake_bounds};
pub use engine::{Engine, EngineOptions};
use toolbox_core::{AppProfile, Platform};

/// Start a profile without touching its windows. A Wayland client cannot
/// enumerate or activate other applications, so the host only launches here and
/// the compositor script owns the toggle.
pub fn launch_profile(profile: &AppProfile) -> Result<(), String> {
    let prepared = launch::prepare_profile(profile)?;
    let mut errors = Vec::new();
    for command in &prepared.launch {
        match launch::spawn(command) {
            Ok(()) => return Ok(()),
            Err(error) => errors.push(error),
        }
    }
    Err(format!(
        "{}：启动失败 / Launch failed\n{}",
        profile.name,
        errors.join("\n")
    ))
}

#[derive(Debug, Clone)]
pub struct WindowCapabilities {
    pub backend: String,
    pub available: bool,
    pub reason: Option<String>,
}

pub struct WindowService {
    engine: Option<Engine<Box<dyn Desktop>>>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl Default for WindowService {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowService {
    pub fn new() -> Self {
        Self {
            engine: None,
            cancel: None,
        }
    }

    pub fn with_cancel(cancel: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            engine: None,
            cancel: Some(cancel),
        }
    }

    fn connect(&mut self) -> Result<&mut Engine<Box<dyn Desktop>>, String> {
        if self.engine.is_none() {
            let backend = backend::connect()?;
            let mut engine = Engine::new(backend);
            if let Some(cancel) = &self.cancel {
                engine = engine.with_cancel(cancel.clone());
            }
            self.engine = Some(engine);
        }
        let engine = self.engine.as_mut().expect("engine initialized above");
        if let Err(first_error) = engine.backend_mut().check_available() {
            // Reconnect once if a persistent desktop connection (such as X11)
            // dropped, preserving pending launch cooldowns across reconnects.
            match backend::connect() {
                Ok(fresh) => {
                    engine.replace_backend(fresh);
                    engine.backend_mut().check_available()?;
                }
                Err(_) => return Err(first_error),
            }
        }
        Ok(engine)
    }

    pub fn capabilities(&mut self) -> WindowCapabilities {
        let reason = self.connect().err();
        WindowCapabilities {
            backend: backend::name().into(),
            available: reason.is_none(),
            reason,
        }
    }

    pub fn toggle(&mut self, profile: &AppProfile) -> Result<String, String> {
        if profile.platform != Platform::current() {
            return Err(
                "This application profile belongs to another platform / 该应用配置属于其他系统"
                    .into(),
            );
        }
        self.connect()?.toggle(profile)
    }

    pub fn reset(&mut self) -> Result<(), String> {
        // Keep launch cooldowns across configuration reloads to prevent a
        // duplicate launch while an already-started application is opening.
        if let Some(engine) = &mut self.engine {
            engine.reset()?;
        }
        Ok(())
    }

    pub fn foreground_changed(&mut self) -> Result<(), String> {
        if let Some(engine) = &mut self.engine {
            engine.foreground_changed()?;
        }
        Ok(())
    }
}
