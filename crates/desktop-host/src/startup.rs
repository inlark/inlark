use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::private_dir;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as platform;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupStatus {
    pub supported: bool,
    pub enabled: bool,
    pub start_minimized: bool,
    pub requires_approval: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Preferences {
    enabled: bool,
    start_minimized: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: false,
            start_minimized: true,
        }
    }
}

#[derive(Clone)]
pub struct Startup(Arc<Config>);

struct Config {
    profile: PathBuf,
    supported: bool,
    platform: io::Result<platform::Registration>,
    writes: Mutex<()>,
}

impl Startup {
    pub(crate) fn new(profile: &Path, special_mode: bool) -> Self {
        let packaged = !cfg!(debug_assertions) && option_env!("INLARK_PACKAGED") == Some("1");
        Self(Arc::new(Config {
            profile: profile.into(),
            supported: packaged && !special_mode && platform::supported(),
            platform: env::current_exe().and_then(platform::Registration::new),
            writes: Mutex::new(()),
        }))
    }

    fn registration(&self) -> io::Result<&platform::Registration> {
        self.0.platform.as_ref().map_err(|error| {
            io::Error::new(
                error.kind(),
                "Could not locate the installed application or its startup settings.",
            )
        })
    }

    fn path(&self) -> PathBuf {
        self.0.profile.join("desktop-host/startup.json")
    }

    fn preferences(&self) -> io::Result<Preferences> {
        match fs::read(self.path()) {
            Ok(data) => return Ok(serde_json::from_slice(&data)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        #[derive(Deserialize)]
        struct Legacy {
            version: u32,
            data: Preferences,
        }
        match fs::read(self.0.profile.join("mail/startup.json")) {
            Ok(data) => {
                let legacy: Legacy = serde_json::from_slice(&data)?;
                if legacy.version != 1 {
                    return Err(io::Error::other("Unknown startup settings version."));
                }
                Ok(legacy.data)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Preferences::default()),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn minimized(&self) -> bool {
        self.preferences().is_ok_and(|prefs| prefs.start_minimized)
    }

    pub fn status(&self) -> io::Result<StartupStatus> {
        let _guard = self
            .0
            .writes
            .lock()
            .map_err(|_| io::Error::other("Startup settings unavailable."))?;
        Ok(self.current_status())
    }

    fn current_status(&self) -> StartupStatus {
        let (prefs, mut error) = match self.preferences() {
            Ok(prefs) => (prefs, None),
            Err(_) => (
                Preferences::default(),
                Some(
                    "Could not read startup preferences. Choose your startup settings again."
                        .into(),
                ),
            ),
        };
        let (enabled, requires_approval) = if self.0.supported {
            self.registration()
                .and_then(|registration| registration.status(prefs.enabled))
                .unwrap_or_else(|_| {
                    error = Some("Could not read your operating system’s startup settings.".into());
                    (false, false)
                })
        } else {
            (false, false)
        };
        StartupStatus {
            supported: self.0.supported,
            enabled,
            start_minimized: prefs.start_minimized,
            requires_approval,
            error,
        }
    }

    pub fn set(
        &self,
        enabled: Option<bool>,
        start_minimized: Option<bool>,
    ) -> io::Result<StartupStatus> {
        if !self.0.supported {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Startup is available in the installed desktop app.",
            ));
        }
        let _guard = self
            .0
            .writes
            .lock()
            .map_err(|_| io::Error::other("Startup settings unavailable."))?;
        let mut prefs = self.preferences().unwrap_or_default();
        if let Some(value) = start_minimized {
            prefs.start_minimized = value;
        }
        if let Some(value) = enabled {
            self.registration()?.set(value)?;
            prefs.enabled = value;
        }
        atomic_write(&self.path(), &serde_json::to_vec(&prefs)?)?;
        let status = self.current_status();
        if enabled == Some(true) && !status.enabled {
            return Err(io::Error::other(
                "Could not enable startup. Check your operating system’s login item settings.",
            ));
        }
        Ok(status)
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing settings directory."))?;
    private_dir(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

pub(crate) fn opened_at_login() -> bool {
    #[cfg(target_os = "macos")]
    return macos::opened_at_login();
    #[cfg(not(target_os = "macos"))]
    false
}
