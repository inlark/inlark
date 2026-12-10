use super::demo::Demo;
use gpui::{Context, Window};
use inlark_core::MailService;
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{runtime::Handle, sync::OnceCell, task::JoinHandle};

pub type Reply = Result<Value, String>;

enum Backend {
    Mail {
        profile: PathBuf,
        service: OnceCell<Arc<MailService>>,
    },
    Demo(Mutex<Demo>),
}

struct Preferences {
    path: PathBuf,
    revision: AtomicU64,
    writer: Mutex<()>,
}

#[derive(Clone)]
pub struct Client {
    prefs: Option<Arc<Preferences>>,
    backend: Arc<Backend>,
    runtime: Handle,
    startup: crate::host::Startup,
}

impl Client {
    pub fn new(
        runtime: Handle,
        profile: PathBuf,
        demo: bool,
        startup: crate::host::Startup,
    ) -> Self {
        let prefs = (!demo).then(|| {
            Arc::new(Preferences {
                path: profile.join("native-v1").join("mailbox-ui.json"),
                revision: AtomicU64::new(0),
                writer: Mutex::new(()),
            })
        });
        let backend = if demo {
            Backend::Demo(Mutex::new(Demo::new()))
        } else {
            Backend::Mail {
                profile,
                service: OnceCell::new(),
            }
        };
        Self {
            backend: Arc::new(backend),
            prefs,
            runtime,
            startup,
        }
    }

    pub fn save_preferences(&self, value: Value) {
        let Some(prefs) = self.prefs.clone() else {
            return;
        };
        let revision = prefs.revision.fetch_add(1, Ordering::SeqCst) + 1;
        self.runtime.spawn_blocking(move || {
            let Ok(_writer) = prefs.writer.lock() else {
                return;
            };
            if prefs.revision.load(Ordering::SeqCst) != revision {
                return;
            }
            let write = || -> std::io::Result<()> {
                let mut file = tempfile::NamedTempFile::new_in(prefs.path.parent().unwrap())?;
                serde_json::to_writer(&mut file, &value)?;
                file.persist(&prefs.path)?;
                Ok(())
            };
            if let Err(e) = write() {
                eprintln!("Could not save mailbox preferences: {e}");
            }
        });
    }

    pub fn show_notification(
        &self,
        title: String,
        body: String,
        activate: impl FnOnce() + Send + 'static,
    ) {
        self.runtime
            .spawn_blocking(move || crate::host::notify_with_activation(&title, &body, activate));
    }

    pub fn is_demo(&self) -> bool {
        matches!(*self.backend, Backend::Demo(_))
    }

    pub(crate) fn request(&self, method: &'static str, params: Value) -> JoinHandle<Reply> {
        if !self.is_demo() && matches!(method, "startupStatus" | "setStartup") {
            let startup = self.startup.clone();
            return self.runtime.spawn_blocking(move || {
                let status = if method == "startupStatus" {
                    startup.status()
                } else {
                    startup.set(
                        params[0]["enabled"].as_bool(),
                        params[0]["startMinimized"].as_bool(),
                    )
                }
                .map_err(|e| e.to_string())?;
                serde_json::to_value(status).map_err(|e| e.to_string())
            });
        }
        let backend = self.backend.clone();
        self.runtime.spawn(async move {
            match backend.as_ref() {
                Backend::Mail { profile, service } => {
                    let service = service
                        .get_or_try_init(|| async {
                            let path = profile.clone();
                            tokio::task::spawn_blocking(move || MailService::open(path))
                                .await
                                .map_err(|_| "Could not open the mail profile.".to_owned())?
                                .map(Arc::new)
                        })
                        .await?;
                    let mut reply = service.call(method, params).await?;
                    if method == "bootstrap" {
                        let path = profile.join("native-v1").join("mailbox-ui.json");
                        reply["uiPreferences"] = tokio::task::spawn_blocking(move || {
                            std::fs::read(path)
                                .ok()
                                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                                .unwrap_or_default()
                        })
                        .await
                        .unwrap_or_default();
                    }
                    Ok(reply)
                }
                Backend::Demo(demo) => demo
                    .lock()
                    .map_err(|_| "Demo session stopped.".to_string())?
                    .call(method, params),
            }
        })
    }

    pub fn call<T: 'static>(
        &self,
        cx: &mut Context<T>,
        method: &'static str,
        params: Value,
        done: impl FnOnce(&mut T, Reply, &mut Context<T>) + 'static,
    ) {
        if method == "openExternal" {
            let result = launch_external(&params, cx);
            let entity = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = entity.update(cx, |view, cx| done(view, result, cx));
            });
            return;
        }
        let task = self.request(method, params);
        cx.spawn(async move |entity, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("The mail service stopped unexpectedly.".into()));
            let _ = entity.update(cx, |view, cx| done(view, result, cx));
        })
        .detach();
    }

    pub fn call_in<T: 'static>(
        &self,
        window: &mut Window,
        cx: &mut Context<T>,
        method: &'static str,
        params: Value,
        done: impl FnOnce(&mut T, Reply, &mut Window, &mut Context<T>) + 'static,
    ) {
        if method == "openExternal" {
            let result = launch_external(&params, cx);
            cx.defer_in(window, move |view, window, cx| {
                done(view, result, window, cx)
            });
            return;
        }
        let task = self.request(method, params);
        cx.spawn_in(window, async move |entity, cx| {
            let result = task
                .await
                .unwrap_or_else(|_| Err("The mail service stopped unexpectedly.".into()));
            let _ = entity.update_in(cx, |view, window, cx| done(view, result, window, cx));
        })
        .detach();
    }
}

fn launch_external(params: &Value, cx: &gpui::App) -> Reply {
    let raw = params[0].as_str().ok_or("Missing link.")?;
    let url = url::Url::parse(raw).map_err(|_| "Invalid link.".to_owned())?;
    if raw.chars().any(char::is_control) || !matches!(url.scheme(), "https" | "http" | "mailto") {
        return Err("This type of link cannot be opened.".into());
    }
    cx.open_url(url.as_str());
    Ok(Value::Null)
}
