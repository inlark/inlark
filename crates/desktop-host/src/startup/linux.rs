use super::*;

pub(super) fn supported() -> bool {
    true
}

pub(super) struct Registration {
    entry: PathBuf,
    system_configs: Vec<PathBuf>,
    executable: PathBuf,
    flatpak: bool,
}

impl Registration {
    pub fn new(executable: PathBuf) -> io::Result<Self> {
        let config = dirs::config_dir()
            .ok_or_else(|| io::Error::other("No user configuration directory."))?;
        let appimage = env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute());
        let executable = appimage.unwrap_or_else(|| {
            if executable.starts_with("/nix/store") {
                "inlark".into()
            } else {
                executable
            }
        });
        let config_dirs = env::var_os("XDG_CONFIG_DIRS")
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        Ok(Self {
            entry: config.join("autostart/inlark.desktop"),
            system_configs: env::split_paths(&config_dirs)
                .filter(|p| p.is_absolute())
                .collect(),
            executable,
            flatpak: env::var_os("FLATPAK_ID").is_some(),
        })
    }

    pub fn status(&self, saved: bool) -> io::Result<(bool, bool)> {
        if self.flatpak {
            return Ok((saved, false));
        }
        for path in std::iter::once(self.entry.clone()).chain(
            self.system_configs
                .iter()
                .map(|p| p.join("autostart/inlark.desktop")),
        ) {
            match fs::read_to_string(path) {
                Ok(data) => return Ok((entry_enabled(&data), false)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok((false, false))
    }

    pub fn set(&self, enabled: bool) -> io::Result<()> {
        if self.flatpak {
            return crate::portal::autostart(enabled);
        }
        let command = if enabled {
            format!(
                "Exec={} --autostart\nTerminal=false\n",
                desktop_exec(&self.executable)?
            )
        } else {
            // A hidden per-user override also disables a system-wide entry.
            "Hidden=true\n".into()
        };
        atomic_write(
            &self.entry,
            format!("[Desktop Entry]\nType=Application\nName=inlark\n{command}").as_bytes(),
        )
    }
}

fn desktop_exec(path: &Path) -> io::Result<String> {
    let text = path
        .to_str()
        .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control() || c == '='))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "This application path cannot be used for startup.",
            )
        })?;
    let mut result = String::from("\"");
    for c in text.chars() {
        // Desktop Entry string escaping is applied before the Exec tokenizer.
        match c {
            '%' => result.push_str("%%"),
            '\\' => result.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                result.push_str(r"\\");
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result.push('"');
    Ok(result)
}

fn entry_enabled(data: &str) -> bool {
    let mut active = false;
    let mut exec = false;
    for line in data.lines().map(str::trim) {
        if line.starts_with('[') {
            active = line == "[Desktop Entry]";
            continue;
        }
        if !active {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Exec" => exec = !value.trim().is_empty(),
            "Hidden" if value.trim().eq_ignore_ascii_case("true") => return false,
            "X-GNOME-Autostart-enabled" if value.trim().eq_ignore_ascii_case("false") => {
                return false;
            }
            _ => {}
        }
    }
    exec
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safely_quotes_paths_for_both_desktop_entry_parsers() {
        assert_eq!(
            desktop_exec(Path::new("/tmp/100% \"m\" $v`a`\\x")).unwrap(),
            r#""/tmp/100%% \\"m\\" \\$v\\`a\\`\\\\x""#
        );
        assert!(desktop_exec(Path::new("x\nExec=other")).is_err());
    }
    #[test]
    fn explicit_preferences_preserve_os_changes_and_native_overrides() {
        let f = tempfile::tempdir().unwrap();
        let profile = f.path().join("profile");
        let entry = f.path().join("config/autostart/inlark.desktop");
        let settings = || {
            Startup(Arc::new(Config {
                profile: profile.clone(),
                supported: true,
                platform: Ok(Registration {
                    entry: entry.clone(),
                    system_configs: Vec::new(),
                    executable: "/opt/inlark".into(),
                    flatpak: false,
                }),
                writes: Mutex::new(()),
            }))
        };
        let original =
            br#"{"version":1,"data":{"initialized":true,"enabled":true,"startMinimized":false}}"#;
        atomic_write(&profile.join("mail/startup.json"), original).unwrap();
        let initial = settings().status().unwrap();
        assert!(initial.supported && !initial.enabled && !initial.start_minimized);
        assert!(!entry.exists());
        assert!(settings().set(Some(true), None).unwrap().enabled);
        fs::write(&entry, "[Desktop Entry]\nExec=x\nHidden=true\n").unwrap();
        assert!(!settings().set(None, Some(true)).unwrap().enabled);
        assert!(settings().status().unwrap().start_minimized);
        assert_eq!(
            fs::read(profile.join("mail/startup.json")).unwrap(),
            original
        );
    }
    #[test]
    fn reads_os_changes_and_masks_system_entry() {
        let root = tempfile::tempdir().unwrap();
        let sys = root.path().join("etc");
        let reg = Registration {
            entry: root.path().join("user/autostart/inlark.desktop"),
            system_configs: vec![sys.clone()],
            executable: "/opt/inlark".into(),
            flatpak: false,
        };
        atomic_write(
            &sys.join("autostart/inlark.desktop"),
            b"[Desktop Entry]\nExec=inlark --autostart\n",
        )
        .unwrap();
        assert!(reg.status(false).unwrap().0);
        reg.set(false).unwrap();
        assert!(!reg.status(true).unwrap().0);
        reg.set(true).unwrap();
        assert!(
            fs::read_to_string(&reg.entry)
                .unwrap()
                .contains("Exec=\"/opt/inlark\" --autostart")
        );
        fs::write(
            &reg.entry,
            "[Desktop Entry]\nExec=x\nX-GNOME-Autostart-enabled=false\n",
        )
        .unwrap();
        assert!(!reg.status(true).unwrap().0);
    }
}
