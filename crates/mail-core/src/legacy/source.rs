use super::{Report, V};
use std::fs::{File, Metadata, symlink_metadata};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

const MAX_JSON: u64 = 256 << 20;
pub(super) const MAX_ATTACHMENT: u64 = 100_000_000;

pub(super) struct Source {
    mail: PathBuf,
}

fn link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points can also redirect reads.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(super) fn regular(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, ()> {
    let meta = match symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if link(&meta) || !meta.is_file() || meta.len() > limit {
        return Err(());
    }
    let file = File::open(path).map_err(|_| ())?;
    let opened = file.metadata().map_err(|_| ())?;
    if !opened.is_file() || opened.len() > limit {
        return Err(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
            return Err(());
        }
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > limit {
        return Err(());
    }
    Ok(Some(bytes))
}

impl Source {
    pub fn new(root: &Path) -> Self {
        Self {
            mail: root.join("mail"),
        }
    }

    fn directory(path: &Path) -> Result<bool, ()> {
        match symlink_metadata(path) {
            Ok(meta) if !link(&meta) && meta.is_dir() => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            _ => Err(()),
        }
    }

    pub fn vault(&self, report: &mut Report) -> Option<(V, V)> {
        if Self::directory(&self.mail) != Ok(true) {
            return None;
        }
        let parsed = match regular(&self.mail.join("encryption-vault.json"), MAX_JSON) {
            Ok(Some(bytes)) => Some(serde_json::from_slice::<V>(&bytes).ok()),
            Ok(None) => None,
            Err(_) => {
                report.problem("The earlier encryption vault could not be opened safely. Your original files were preserved.");
                return None;
            }
        };
        let ciphertext = |v: &V| {
            v.as_str().is_some_and(|s| {
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            })
        };
        let sealed = |v: &V| {
            v.as_object().is_some_and(|o| o.len() == 3)
                && ["nonce", "tag", "data"].iter().all(|k| ciphertext(&v[k]))
        };
        let vault = if let Some(parsed) = parsed {
            let Some(vault) = parsed.filter(|v| {
                v.as_object().is_some_and(|o| o.len() == 4)
                    && v["version"] == 1
                    && v["id"]
                        .as_str()
                        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok())
                    && match v["protection"]["mode"].as_str() {
                        Some("os") => {
                            v["protection"].as_object().is_some_and(|o| o.len() == 2)
                                && ciphertext(&v["protection"]["key"])
                        }
                        Some("password") => {
                            v["protection"].as_object().is_some_and(|o| o.len() == 3)
                                && ciphertext(&v["protection"]["salt"])
                                && sealed(&v["protection"]["key"])
                        }
                        _ => false,
                    }
                    && v["records"]
                        .as_object()
                        .is_some_and(|r| r.contains_key("check") && r.values().all(sealed))
            }) else {
                report.problem("The earlier encryption vault is damaged or uses an unsupported version. Protected drafts are preserved for recovery.");
                return None;
            };
            vault
        } else {
            V::Null
        };
        let state = match regular(&self.mail.join("encryption-state.json"), MAX_JSON) {
            Ok(None) => V::Null,
            Ok(Some(bytes)) => {
                let envelope = serde_json::from_slice::<V>(&bytes).ok();
                let Some(mut envelope) =
                    envelope.filter(|v| v["version"] == 1 && v["data"].is_object())
                else {
                    report.problem("Earlier encryption-state.json is unreadable or uses an unsupported version. Vault import will retry.");
                    return None;
                };
                let mut state = envelope["data"].take();
                // Only public material used by the native translator crosses over.
                // In particular, never persist extra fields from a malformed key record.
                let Some(keys) = state["keys"].as_array_mut() else {
                    report
                        .problem("Earlier encryption settings contain an invalid public key list.");
                    return None;
                };
                for key in keys {
                    let Some(armor) = key["publicKey"].as_str() else {
                        report.problem("An earlier public key could not be read.");
                        return None;
                    };
                    if !armor
                        .trim()
                        .starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----")
                        || !armor.trim().ends_with("-----END PGP PUBLIC KEY BLOCK-----")
                        || armor.contains("PRIVATE KEY")
                    {
                        report.problem("An earlier public key could not be imported safely.");
                        return None;
                    }
                    *key = super::fields(
                        key,
                        &[
                            "email",
                            "fingerprint",
                            "publicKey",
                            "sources",
                            "accepted",
                            "confirmed",
                            "retired",
                            "backup",
                        ],
                    );
                }
                let Some(identities) = state["identities"].as_object_mut() else {
                    report.problem("Earlier encryption settings contain an invalid identity list.");
                    return None;
                };
                for identity in identities.values_mut() {
                    *identity = super::fields(
                        identity,
                        &[
                            "accountId",
                            "identityId",
                            "email",
                            "fingerprint",
                            "enabled",
                            "prefer",
                        ],
                    );
                }
                if let Some(peers) = state["peers"].as_object_mut() {
                    for peer in peers.values_mut() {
                        *peer = super::fields(
                            peer,
                            &[
                                "lastSeen",
                                "autocryptAt",
                                "gossipAt",
                                "fingerprint",
                                "gossipFingerprint",
                                "mutual",
                            ],
                        );
                    }
                }
                super::fields(&state, &["identities", "keys", "accepted", "peers"])
            }
            Err(_) => {
                report.problem("Earlier encryption-state.json could not be read safely. Vault import will retry.");
                return None;
            }
        };
        if vault.is_null() {
            let needs_private = state["keys"].as_array().into_iter().flatten().any(|k| {
                !k["backup"].is_null()
                    || k["sources"]
                        .as_array()
                        .is_some_and(|sources| sources.iter().any(|s| s == "own"))
            });
            if needs_private
                || state["identities"]
                    .as_object()
                    .is_some_and(|m| !m.is_empty())
            {
                report.problem("Earlier encryption identities refer to a missing vault. Restore encryption-vault.json and restart to recover their private keys.");
                return None;
            }
            if state["keys"].as_array().is_none_or(Vec::is_empty)
                && state["peers"].as_object().is_none_or(|m| m.is_empty())
            {
                return None;
            }
        }
        Some((vault, state))
    }
    pub fn attachment(&self, id: &str, size: u64) -> Result<Vec<u8>, ()> {
        // Electron assigned randomUUID() file names. Reject arbitrary path components.
        if !uuid::Uuid::try_parse_ascii(id.as_bytes())
            .is_ok_and(|v| v.hyphenated().to_string() == id)
            || size > MAX_ATTACHMENT
        {
            return Err(());
        }
        let dir = self.mail.join("attachments");
        if !Self::directory(&self.mail)? || !Self::directory(&dir)? {
            return Err(());
        }
        regular(&dir.join(id), size)?
            .filter(|b| b.len() as u64 == size)
            .ok_or(())
    }
}

type Document = Option<(u64, V)>;

#[derive(Default)]
pub(super) struct Documents {
    pub present: bool,
    pub connections: Document,
    pub settings: Document,
    pub drafts: Document,
    pub staging: Document,
    pub submissions: Document,
    pub journal_unreadable: bool,
    pub drafts_unreadable: bool,
}

impl Documents {
    pub fn load(source: &Source, credentials_only: bool, report: &mut Report) -> Self {
        let mut docs = Self::default();
        match Source::directory(&source.mail) {
            Ok(false) => return docs,
            Err(_) => {
                report.problem("The earlier mail directory could not be opened safely. Your files were preserved.");
                return docs;
            }
            Ok(true) => {}
        }
        if !credentials_only
            && ["encryption-vault.json", "encryption-state.json"]
                .iter()
                .any(|name| symlink_metadata(source.mail.join(name)).is_ok())
        {
            docs.present = true;
        }
        for (name, destination, max_version) in [
            ("connections", &mut docs.connections, 2),
            ("settings", &mut docs.settings, 1),
            ("drafts", &mut docs.drafts, 1),
            ("staging", &mut docs.staging, 1),
            ("submissions", &mut docs.submissions, 1),
        ] {
            if credentials_only && name != "connections" {
                continue;
            }
            let path = source.mail.join(format!("{name}.json"));
            let parsed = match regular(&path, MAX_JSON) {
                Ok(None) => continue,
                Ok(Some(bytes)) => serde_json::from_slice::<V>(&bytes).ok(),
                Err(()) => None,
            };
            docs.present = true;
            if let Some(mut envelope) = parsed
                && let Some(version) = envelope["version"].as_u64()
                && (1..=max_version).contains(&version)
                && let Some(data) = envelope.get_mut("data")
                && (if name == "settings" {
                    data.is_object()
                } else {
                    data.is_array()
                })
            {
                *destination = Some((version, data.take()));
            } else {
                report.problem(format!("Earlier {name}.json is unreadable or uses an unsupported version. The original file was preserved."));
                if name == "submissions" {
                    docs.journal_unreadable = true;
                }
                if name == "drafts" {
                    docs.drafts_unreadable = true;
                }
            }
        }
        docs
    }
}
