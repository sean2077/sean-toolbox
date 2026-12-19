//! Small desktop-notification abstraction used for transfer limits and files.
//!
//! Notifications are dispatched asynchronously over a bounded channel so a
//! slow or unavailable desktop notification daemon can never stall the
//! clipboard worker thread.

use std::sync::{
    Arc, OnceLock,
    mpsc::{self, SyncSender},
};
use std::thread;

const NOTIFICATION_QUEUE: usize = 8;

pub trait Notifier: Send + Sync {
    fn notify(&self, summary: &str, body: &str);
}

pub struct NoopNotifier;

impl Notifier for NoopNotifier {
    fn notify(&self, _summary: &str, _body: &str) {}
}

pub struct DesktopNotifier;

impl Notifier for DesktopNotifier {
    fn notify(&self, summary: &str, body: &str) {
        static SENDER: OnceLock<SyncSender<(String, String)>> = OnceLock::new();
        let sender = SENDER.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<(String, String)>(NOTIFICATION_QUEUE);
            let _ = thread::Builder::new()
                .name("toolbox-clipboard-notify".into())
                .spawn(move || run_notifier(rx));
            tx
        });
        let _ = sender.try_send((summary.to_owned(), body.to_owned()));
    }
}

#[cfg(target_os = "linux")]
fn run_notifier(rx: mpsc::Receiver<(String, String)>) {
    use zbus::blocking::{Connection, Proxy};

    let mut connection: Option<Connection> = None;
    while let Ok((summary, body)) = rx.recv() {
        let mut sent = false;
        for _ in 0..2 {
            let conn = match &connection {
                Some(conn) => conn,
                None => match Connection::session() {
                    Ok(conn) => connection.insert(conn),
                    Err(_) => break,
                },
            };
            let Ok(proxy) = Proxy::new(
                conn,
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
            ) else {
                connection = None;
                continue;
            };
            let hints = std::collections::HashMap::<String, zbus::zvariant::Value<'static>>::new();
            if proxy
                .call::<_, _, u32>(
                    "Notify",
                    &(
                        "Sean Toolbox",
                        0u32,
                        "sean-toolbox",
                        summary.as_str(),
                        body.as_str(),
                        Vec::<&str>::new(),
                        hints,
                        5000i32,
                    ),
                )
                .is_ok()
            {
                sent = true;
                break;
            }
            // Drop stale D-Bus session and retry once on a fresh connection.
            connection = None;
        }
        let _ = sent;
    }
}

#[cfg(windows)]
fn run_notifier(rx: mpsc::Receiver<(String, String)>) {
    while let Ok((summary, body)) = rx.recv() {
        let _ = notify_rust::Notification::new()
            .summary(&summary)
            .body(&body)
            .show();
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn run_notifier(rx: mpsc::Receiver<(String, String)>) {
    while let Ok((summary, body)) = rx.recv() {
        eprintln!("Sean Toolbox notification: {summary}: {body}");
    }
}

pub fn desktop_notifier() -> Arc<dyn Notifier> {
    Arc::new(DesktopNotifier)
}
