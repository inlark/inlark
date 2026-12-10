use super::*;
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
// Electron's default startup value name on Windows is the AppUserModelID.
const NAME: &str = crate::APP_ID;

pub(super) fn supported() -> bool {
    true
}

pub(super) struct Registration {
    command: String,
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Registration {
    pub fn new(executable: PathBuf) -> io::Result<Self> {
        let path = executable
            .to_str()
            .ok_or_else(|| io::Error::other("Unsupported application path."))?;
        Ok(Self {
            command: format!("\"{path}\" --autostart"),
        })
    }

    pub fn status(&self, _: bool) -> io::Result<(bool, bool)> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let command: Option<String> =
            optional(user.open_subkey(RUN).and_then(|key| key.get_value(NAME)))?;
        let approval = optional(
            user.open_subkey(APPROVED)
                .and_then(|key| key.get_raw_value(NAME)),
        )?;
        let disabled = approval.is_some_and(|v| v.bytes.first().is_some_and(|b| b % 2 == 1));
        Ok((
            !disabled && command.is_some_and(|c| c.eq_ignore_ascii_case(&self.command)),
            false,
        ))
    }

    pub fn set(&self, enabled: bool) -> io::Result<()> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        if enabled {
            user.create_subkey(RUN)?.0.set_value(NAME, &self.command)?;
            // Only a user's explicit enable clears a previous Task Manager disable.
            optional(
                user.open_subkey_with_flags(APPROVED, KEY_SET_VALUE)
                    .and_then(|key| key.delete_value(NAME)),
            )?;
        } else {
            optional(
                user.open_subkey_with_flags(RUN, KEY_SET_VALUE)
                    .and_then(|key| key.delete_value(NAME)),
            )?;
        }
        Ok(())
    }
}
