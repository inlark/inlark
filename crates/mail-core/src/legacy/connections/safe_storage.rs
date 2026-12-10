//! Electron's OS-backed encryption API is available only in its main process.
//! Run the migration bridge if the distributor provides a trusted standalone
//! Electron binary. Never run code found in an old profile or search the PATH.
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn runtime() -> Option<PathBuf> {
    // A user or the optional migration launcher can select an existing standalone
    // Electron installation for this invocation. Nothing in the source profile
    // can choose an executable.
    let configured = std::env::var_os("INLARK_MIGRATION_ELECTRON")
        .map(PathBuf::from)
        .or_else(|| option_env!("INLARK_MIGRATION_ELECTRON").map(PathBuf::from));
    if let Some(path) = configured {
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    // Some distributions install a standalone Electron runtime alongside inlark.
    // These are package-manager locations, never an old application executable.
    #[cfg(target_os = "linux")]
    for path in [
        "/usr/bin/electron44",
        "/usr/lib/electron44/electron",
        "/usr/lib/electron/electron",
    ] {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

pub(super) fn open(root: &Path, ciphertexts: &Value) -> Option<Value> {
    let binary = runtime()?;
    // The temp directory has private permissions and Electron may modify only this
    // session. The source profile is never handed to an Electron executable.
    let temp = tempfile::Builder::new()
        .prefix("inlark-migration-")
        .tempdir_in(root.join("native-v1"))
        .ok()?;
    let session = temp.path().join("session");
    fs::create_dir(&session).ok()?;
    #[cfg(windows)]
    {
        // Windows stores the app's DPAPI-wrapped safeStorage key in Local State.
        // Transfer only this encrypted field to the disposable Electron session.
        let bytes = super::super::source::regular(&root.join("Local State"), 8 << 20).ok()??;
        let old: Value = serde_json::from_slice(&bytes).ok()?;
        let key = old["os_crypt"]["encrypted_key"].as_str()?;
        let state = serde_json::json!({"os_crypt": {"encrypted_key": key}});
        fs::write(session.join("Local State"), state.to_string()).ok()?;
    }
    fs::write(
        temp.path().join("package.json"),
        br#"{"name":"inlark","productName":"Inlark","main":"bridge.cjs"}"#,
    )
    .ok()?;
    fs::write(
        temp.path().join("bridge.cjs"),
        include_bytes!("safe_storage.cjs"),
    )
    .ok()?;
    let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
    profile_arg.push(&session);
    let mut child = Command::new(binary)
        .arg(profile_arg)
        .arg("--disable-gpu")
        .arg("--disable-background-networking")
        .arg(temp.path())
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .env_remove("ELECTRON_ENABLE_LOGGING")
        .env_remove("ELECTRON_LOG_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = child.stdin.take()?;
    let output = child.stdout.take()?;
    let request = serde_json::to_vec(ciphertexts).ok()?;
    let send = thread::spawn(move || input.write_all(&request));
    let read = thread::spawn(move || {
        let mut bytes = Vec::new();
        output.take(256 * 1024 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() <= 256 * 1024).then_some(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    if !status.is_some_and(|s| s.success()) {
        return None;
    }
    send.join().ok()?.ok()?;
    serde_json::from_slice(&read.join().ok()??).ok()
}
