//! Native desktop services for the inlark profile. Process election precedes opening mail storage.
mod instance;
mod mailto;
mod notification;
#[cfg(target_os = "linux")]
mod portal;
pub use notification::{notify, notify_with_activation};
mod startup;
mod tray;

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub use mailto::{Address, MailtoDraft, parse_mailto};
pub use startup::{Startup, StartupStatus};

pub const APP_ID: &str = "app.inlark.com";
pub const PROFILE_NAME: &str = "Inlark";

/// Identifier matching the installed desktop entry on Wayland or the native application bundle.
pub fn window_app_id() -> &'static str {
    #[cfg(target_os = "linux")]
    return if env::var_os("FLATPAK_ID").is_some() {
        "com.inlark.Inlark"
    } else {
        "inlark"
    };
    #[cfg(not(target_os = "linux"))]
    APP_ID
}

pub fn user_data_dir() -> io::Result<PathBuf> {
    if let Some(dir) = env::var_os("INLARK_DATA_DIR").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    dirs::config_dir()
        .map(|dir| dir.join(PROFILE_NAME))
        .ok_or_else(|| io::Error::other("No user profile directory."))
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(path)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    Show,
    Refresh,
    Quit,
    Mailto(MailtoDraft),
}

pub struct DesktopHost {
    instance: instance::Instance,
    pending: Vec<HostEvent>,
    launched_with_mailto: bool,
    automatic: bool,
    special_mode: bool,
    startup: Startup,
    tray: Option<tray::Tray>,
    unread: usize,
}

impl DesktopHost {
    pub fn start(profile: &Path, args: &[String]) -> io::Result<Option<Self>> {
        let smoke = args.iter().any(|a| a == "--smoke-test");
        if smoke && env::var_os("INLARK_DATA_DIR").is_none_or(|p| p.is_empty()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Smoke tests require a separate INLARK_DATA_DIR.",
            ));
        }
        let special_mode = smoke || args.iter().any(|a| a == "--demo");
        let automatic = args.iter().any(|a| a == "--autostart");
        let uri = args.iter().find(|arg| {
            arg.get(..7)
                .is_some_and(|s| s.eq_ignore_ascii_case("mailto:"))
        });
        let draft = uri.map(|u| parse_mailto(u)).transpose()?;
        let Some(instance) =
            instance::Instance::acquire(profile, uri.map(String::as_str), automatic)?
        else {
            return Ok(None);
        };
        #[cfg(target_os = "windows")]
        {
            let id: Vec<u16> = APP_ID.encode_utf16().chain([0]).collect();
            // The NUL-terminated ID is valid throughout the synchronous Shell API call.
            let hr = unsafe {
                windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(id.as_ptr())
            };
            if hr < 0 {
                return Err(io::Error::other(
                    "Could not set the inlark application identity.",
                ));
            }
        }
        let startup = Startup::new(profile, special_mode);
        Ok(Some(Self {
            instance,
            launched_with_mailto: draft.is_some(),
            pending: draft.into_iter().map(HostEvent::Mailto).collect(),
            automatic,
            special_mode,
            startup,
            tray: None,
            unread: 0,
        }))
    }

    pub fn startup(&self) -> Startup {
        self.startup.clone()
    }

    /// Call on the running native UI thread. Failure leaves the startup window visible.
    pub fn install_tray(&mut self) -> bool {
        if self.tray.is_none() && !self.special_mode {
            self.tray = tray::Tray::install().ok();
        }
        self.tray_available()
    }

    pub fn tray_available(&self) -> bool {
        self.tray.as_ref().is_some_and(tray::Tray::available)
    }

    pub fn start_hidden(&self) -> bool {
        (self.automatic || startup::opened_at_login())
            && !self.launched_with_mailto
            && self.tray_available()
            && self.startup.minimized()
    }

    pub fn set_unread(&mut self, count: usize) -> io::Result<()> {
        if let Some(tray) = &self.tray
            && self.unread != count
        {
            tray.set_unread(count)?;
            self.unread = count;
        }
        Ok(())
    }

    pub fn drain_events(&mut self) -> io::Result<Vec<HostEvent>> {
        if let Some(tray) = &self.tray {
            tray.drain(&mut self.pending);
        }
        self.instance.drain(&mut self.pending)?;
        Ok(std::mem::take(&mut self.pending))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn start(dir: &Path, args: &[&str]) -> Option<DesktopHost> {
        DesktopHost::start(dir, &args.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn forwards_from_separate_process_and_recovers_lock_on_exit() {
        if let Some(dir) = env::var_os("INLARK_HOST_CHILD_FIXTURE") {
            assert!(
                start(
                    Path::new(&dir),
                    &["--autostart", "MAILTO:reader@example.org?subject=Hello"]
                )
                .is_none()
            );
            return;
        }
        let fixture = tempfile::tempdir().unwrap();
        let profile = fixture.path();
        let mut primary = start(profile, &["--demo", "mailto:first@example.org"]).unwrap();
        assert!(!primary.install_tray());
        assert!(!primary.start_hidden());
        // The only child executable is this test harness using a temporary profile.
        let status = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::forwards_from_separate_process_and_recovers_lock_on_exit",
            ])
            .env("INLARK_HOST_CHILD_FIXTURE", profile)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(start(profile, &["--autostart"]).is_none());
        assert!(start(profile, &[]).is_none());
        let events = primary.drain_events().unwrap();
        assert_eq!(
            events,
            vec![
                HostEvent::Mailto(parse_mailto("mailto:first@example.org").unwrap()),
                HostEvent::Mailto(parse_mailto("mailto:reader@example.org?subject=Hello").unwrap()),
                HostEvent::Show,
            ]
        );
        assert!(primary.drain_events().unwrap().is_empty());
        assert_eq!(
            fs::read_dir(profile.join("desktop-host/requests"))
                .unwrap()
                .count(),
            0
        );
        // Preceding host may close before it has drained the last handoff.
        assert!(start(profile, &["mailto:?subject=pending"]).is_none());
        drop(primary);
        let mut next = start(profile, &[]).unwrap();
        assert_eq!(
            next.drain_events().unwrap(),
            vec![HostEvent::Mailto(
                parse_mailto("mailto:?subject=pending").unwrap()
            )]
        );
    }

    #[test]
    fn concurrent_handoffs_arrive_once_each() {
        let f = tempfile::tempdir().unwrap();
        let profile = f.path();
        let mut primary = start(profile, &["--demo"]).unwrap();
        std::thread::scope(|scope| {
            for i in 0..8 {
                scope.spawn(move || {
                    assert!(start(profile, &[&format!("mailto:?subject={i}")]).is_none())
                });
            }
        });
        let mut subjects: Vec<_> = primary
            .drain_events()
            .unwrap()
            .into_iter()
            .map(|event| match event {
                HostEvent::Mailto(draft) => draft.subject,
                _ => panic!("unexpected handoff"),
            })
            .collect();
        subjects.sort();
        assert_eq!(subjects, ["0", "1", "2", "3", "4", "5", "6", "7"]);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_shared_handoff_directory() {
        use std::os::unix::fs::PermissionsExt;
        let f = tempfile::tempdir().unwrap();
        let host = f.path().join("desktop-host");
        private_dir(&host).unwrap();
        fs::set_permissions(&host, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(DesktopHost::start(f.path(), &[]).is_err());
    }

    #[test]
    fn isolates_profiles_and_filters_arbitrary_cli_arguments() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut host_a = start(a.path(), &["--autostart"]).unwrap();
        let mut host_b = start(b.path(), &[]).unwrap();
        assert!(!host_a.start_hidden());
        assert!(
            start(
                b.path(),
                &["--arg=mailto:hidden", "https://example.org", "inlark:quit"]
            )
            .is_none()
        );
        assert_eq!(host_b.drain_events().unwrap(), vec![HostEvent::Show]);
        assert!(host_a.drain_events().unwrap().is_empty());
    }

    #[test]
    fn honors_legacy_preferences_without_changing_system_or_legacy_profile() {
        let f = tempfile::tempdir().unwrap();
        private_dir(&f.path().join("mail")).unwrap();
        let file = f.path().join("mail/startup.json");
        let legacy =
            br#"{"version":1,"data":{"initialized":true,"enabled":true,"startMinimized":false}}"#;
        fs::write(&file, legacy).unwrap();
        let host = start(f.path(), &["--demo"]).unwrap();
        let settings = host.startup();
        let status = settings.status().unwrap();
        assert!(!status.supported && !status.enabled && !status.start_minimized);
        assert!(settings.set(Some(true), Some(true)).is_err());
        assert_eq!(fs::read(&file).unwrap(), legacy);
        assert!(!f.path().join("desktop-host/startup.json").exists());
    }
}
