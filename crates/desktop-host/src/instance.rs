use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    HostEvent,
    mailto::{MAX_URI, parse_mailto},
    private_dir,
};

// Handoffs stay inside the user's profile. Publishing by rename prevents partial
// reads; requests survive a primary that exits after election but before delivery.
pub(crate) struct Instance {
    _lock: File,
    inbox: PathBuf,
}

impl Instance {
    pub fn acquire(root: &Path, uri: Option<&str>, automatic: bool) -> io::Result<Option<Self>> {
        let directory = root.join("desktop-host");
        let inbox = directory.join("requests");
        for path in [&directory, &inbox] {
            private_dir(path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let attrs = fs::symlink_metadata(path)?;
                if !attrs.is_dir()
                    || attrs.mode() & 0o077 != 0
                    || attrs.uid() != rustix::process::geteuid().as_raw()
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "The inlark desktop host requires a private profile directory.",
                    ));
                }
            }
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("instance.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self { _lock: lock, inbox })),
            Err(TryLockError::Error(e)) => Err(e),
            Err(TryLockError::WouldBlock) => {
                if uri.is_some() || !automatic {
                    let mut temp = tempfile::NamedTempFile::new_in(&inbox)?;
                    temp.write_all(uri.unwrap_or("").as_bytes())?;
                    temp.as_file().sync_all()?;
                    let stamp = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos();
                    let unique = temp.path().file_name().unwrap().to_string_lossy();
                    let destination = inbox.join(format!("{stamp:032x}-{unique}.launch"));
                    temp.persist_noclobber(destination)?;
                }
                Ok(None)
            }
        }
    }

    pub fn drain(&self, events: &mut Vec<HostEvent>) -> io::Result<()> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&self.inbox)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|x| x == "launch")
                && entry.file_type()?.is_file()
            {
                paths.push(entry.path());
            }
        }
        paths.sort_unstable();
        for path in paths {
            let mut uri = Vec::new();
            File::open(&path)?
                .take(MAX_URI as u64 + 1)
                .read_to_end(&mut uri)?;
            let event = if uri.is_empty() {
                Some(HostEvent::Show)
            } else {
                std::str::from_utf8(&uri)
                    .ok()
                    .and_then(|u| parse_mailto(u).ok())
                    .map(HostEvent::Mailto)
            };
            fs::remove_file(path)?;
            events.extend(event);
        }
        Ok(())
    }
}
