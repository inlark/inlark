//! Import the authenticated Electron v1 vault. Mail-core owns the pending
//! source snapshot and SQLite transaction. Only newly sealed rows leave here.
use super::*;
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use sequoia_openpgp::Cert;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use zeroize::Zeroize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<'a> {
    nonce: &'a str,
    tag: &'a str,
    data: &'a str,
}
#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
enum Protection<'a> {
    Os {
        key: &'a str,
    },
    Password {
        salt: &'a str,
        #[serde(borrow)]
        key: Record<'a>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ElectronVault<'a> {
    version: u8,
    id: &'a str,
    #[serde(borrow)]
    protection: Protection<'a>,
    #[serde(borrow)]
    records: BTreeMap<&'a str, Record<'a>>,
}

fn open(
    key: &vault::Key,
    id: &str,
    name: &str,
    record: &Record<'_>,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        record.nonce.len() == 16
            && record.tag.len() == 24
            && record.data.len() <= limit.div_ceil(3) * 4,
        "Invalid earlier vault record."
    );
    let nonce: [u8; 12] = B64
        .decode(record.nonce)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid earlier vault nonce."))?;
    let tag: [u8; 16] = B64
        .decode(record.tag)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Invalid earlier vault tag."))?;
    let mut cipher = decode(record.data, limit)?;
    cipher.extend_from_slice(&tag);
    let aad = serde_json::to_vec(&json!(["inlark-vault", 1, id, name]))?;
    let output = Aes256Gcm::new(key.as_ref().into()).decrypt(Nonce::from_slice(&nonce),Payload{msg:&cipher,aad:&aad})
        .map_err(|_|anyhow::anyhow!("Incorrect earlier vault password or damaged vault. Original files have been preserved."))?;
    Ok(Zeroizing::new(output))
}
fn unwrap_key(
    v: &ElectronVault<'_>,
    password: Option<&str>,
    os_key: Option<&str>,
) -> Result<vault::Key> {
    let bytes = match &v.protection {
        Protection::Os { key } => {
            ensure!(!key.is_empty(), "Missing OS-wrapped vault key.");
            Zeroizing::new(decode(
                os_key.context("Unlock the operating system keyring used by the earlier app.")?,
                32,
            )?)
        }
        Protection::Password { salt, key } => {
            let wrapping = vault::derive(
                password.context("Enter the earlier vault password.")?,
                &decode(salt, 32)?,
            )?;
            open(&wrapping, v.id, "vault-key", key, 32)?
        }
    };
    Ok(Zeroizing::new(
        bytes
            .as_slice()
            .try_into()
            .context("Invalid earlier vault key.")?,
    ))
}
fn checked_id(value: &str) -> Result<&str> {
    ensure!(
        !value.is_empty() && value.len() <= 1024 && !value.chars().any(|c| c.is_control()),
        "Invalid identifier in the earlier vault."
    );
    Ok(value)
}
struct LegacyPrivate {
    cert: Cert,
    revocation: Option<String>,
}
#[derive(Default)]
struct Documents {
    private: BTreeMap<String, LegacyPrivate>,
    drafts: Vec<(Value, Zeroizing<Vec<u8>>)>,
    stages: Vec<(String, Zeroizing<Vec<u8>>)>,
}
fn unpack(v: &ElectronVault<'_>, key: &vault::Key) -> Result<Documents> {
    let check = v
        .records
        .get("check")
        .context("Missing earlier vault authentication record.")?;
    ensure!(
        open(key, v.id, "check", check, 32)?.as_slice() == b"inlark vault",
        "Invalid earlier vault check."
    );
    let mut drafts = Vec::new();
    let mut stages = Vec::new();
    let mut private = BTreeMap::new();
    for (&name, record) in &v.records {
        if name == "check" {
            continue;
        }
        let (kind, id) = name
            .split_once(':')
            .context("Unrecognized earlier vault record.")?;
        checked_id(id)?;
        let limit = match kind {
            "private" => 4 * MAX_KEY,
            "attachment-meta" => MAX_KEY,
            "attachment" => 135_000_000,
            "draft" => MAX_MESSAGE,
            _ => bail!(
                "The earlier vault contains an unsupported record. Original files were preserved."
            ),
        };
        let raw = open(key, v.id, name, record, limit)?;
        match kind {
            "private" => {
                let mut value: Value = serde_json::from_slice(&raw)
                    .context("Invalid private key in earlier vault.")?;
                let key_text = value["privateKey"].take();
                let Value::String(key_text) = key_text else {
                    bail!("Missing earlier private key.")
                };
                let key_text = Zeroizing::new(key_text);
                let cert = pgp::parse(key_text.as_bytes())?;
                ensure!(
                    cert.is_tsk()
                        && cert
                            .keys()
                            .secret()
                            .all(|k| k.key().has_unencrypted_secret())
                        && pgp::fingerprint(&cert) == id
                        && field(&value, "fingerprint")? == id,
                    "Earlier private key fingerprint mismatch."
                );
                let public = pgp::parse(field(&value, "publicKey")?.as_bytes())?;
                ensure!(
                    !public.is_tsk() && pgp::fingerprint(&public) == id,
                    "Earlier public and private keys differ."
                );
                let revocation = value["revocationCertificate"].as_str().map(str::to_owned);
                ensure!(
                    revocation.as_ref().is_none_or(|s| s.len() <= MAX_KEY),
                    "Earlier revocation certificate exceeds the key size limit."
                );
                private.insert(
                    id.into(),
                    LegacyPrivate {
                        cert: cert.merge_public(public)?,
                        revocation,
                    },
                );
            }
            "draft" => {
                let mut d: Value = serde_json::from_slice(&raw)
                    .context("Invalid protected draft in earlier vault.")?;
                ensure!(
                    d["id"] == id && d["encryption"] == "encrypt",
                    "Earlier draft identifier or encryption mode differs from its record."
                );
                for k in ["accountId", "identityId", "status", "updatedAt"] {
                    checked_id(field(&d, k)?)?;
                }
                let imap = serde_json::from_str::<Value>(field(&d, "accountId")?)
                    .is_ok_and(|v| v.as_array().is_some_and(|a| a.len() == 2 && a[1] == "imap"));
                let independent_copy = imap && d["serverId"].is_string();
                if independent_copy {
                    let obj = d.as_object_mut().context("Invalid protected draft.")?;
                    obj.remove("serverId");
                    obj.remove("serverFingerprint");
                    if matches!(d["status"].as_str(), Some("synced" | "saving")) {
                        d["status"] = json!("local");
                    }
                }
                for a in d["attachments"]
                    .as_array_mut()
                    .context("Invalid earlier draft attachments.")?
                {
                    if a["blobId"]
                        .as_str()
                        .is_some_and(|v| v.starts_with("vault:"))
                    {
                        a.as_object_mut()
                            .context("Invalid draft attachment.")?
                            .remove("blobId");
                    }
                }
                let mut stub = json!({"id":id,"subject":"","html":"","text":"","to":[],"cc":[],"bcc":[],"attachments":[]});
                for k in [
                    "accountId",
                    "identityId",
                    "status",
                    "updatedAt",
                    "encryption",
                    "encryptionRequired",
                    "serverId",
                ] {
                    if let Some(value) = d.get(k) {
                        stub[k] = value.clone();
                    }
                }
                stub["attachmentIds"] = json!(
                    arr(&d["attachments"])?
                        .iter()
                        .map(|a| checked_id(field(a, "id")?))
                        .collect::<Result<Vec<_>>>()?
                );
                if independent_copy {
                    stub["earlierServerCopy"] = json!(true);
                }
                drafts.push((stub, Zeroizing::new(serde_json::to_vec(&d)?)));
            }
            "attachment" => {
                ensure!(
                    v.records
                        .contains_key(format!("attachment-meta:{id}").as_str()),
                    "Protected attachment metadata is missing."
                );
            }
            "attachment-meta" => {
                let mut meta: Value = serde_json::from_slice(&raw)
                    .context("Invalid protected attachment metadata.")?;
                ensure!(
                    meta["id"] == id && meta["blobId"] == format!("vault:{id}"),
                    "Earlier attachment identifier mismatch."
                );
                field(&meta, "name")?;
                field(&meta, "type")?;
                let data_id = format!("attachment:{id}");
                let payload = v
                    .records
                    .get(data_id.as_str())
                    .context("Protected attachment data is missing.")?;
                let bytes = open(key, v.id, &data_id, payload, 135_000_000)?;
                ensure!(
                    meta["size"].as_u64() == Some(bytes.len() as u64),
                    "Earlier protected attachment size differs from its data."
                );
                meta.as_object_mut()
                    .context("Invalid attachment metadata.")?
                    .retain(|k, _| matches!(k.as_str(), "id" | "name" | "type" | "size" | "cid"));
                meta["data"] = json!(B64.encode(&bytes));
                let serialized = Zeroizing::new(serde_json::to_vec(&meta)?);
                if let Value::String(mut encoded) = meta["data"].take() {
                    encoded.zeroize();
                }
                ensure!(
                    serialized.len() <= MAX_STAGE_RECORD,
                    "Earlier protected attachment exceeds the native record limit."
                );
                stages.push((id.into(), serialized));
            }
            _ => unreachable!(),
        }
    }
    Ok(Documents {
        private,
        drafts,
        stages,
    })
}

fn merge_state(
    native: &mut State,
    src: &Value,
    secret: BTreeMap<String, LegacyPrivate>,
) -> Result<()> {
    use crate::state::{ContactKey, Identity, Peer, Private};

    let mut identities = Vec::new();
    if !src.is_null() {
        for entry in src["identities"]
            .as_object()
            .context("Malformed earlier encryption identities.")?
            .values()
        {
            let mut identity: Identity = serde_json::from_value(entry.clone())
                .context("Malformed earlier encryption identity.")?;
            checked_id(&identity.account_id)?;
            checked_id(&identity.identity_id)?;
            identity.email = address(&identity.email)?;
            ensure!(
                secret.contains_key(&identity.fingerprint),
                "An earlier identity is missing its private key."
            );
            ensure!(
                !identities
                    .iter()
                    .any(|i: &Identity| i.account_id == identity.account_id
                        && i.identity_id == identity.identity_id),
                "Duplicate earlier identity."
            );
            identities.push(identity);
        }
    }
    let previous: BTreeSet<_> = native.keys.iter().map(|k| k.email.clone()).collect();
    if !src.is_null() {
        for entry in arr(&src["keys"])? {
            let email = address(field(entry, "email")?)?;
            let cert = pgp::parse(field(entry, "publicKey")?.as_bytes())?;
            let fp = pgp::fingerprint(&cert);
            ensure!(
                !cert.is_tsk() && field(entry, "fingerprint")? == fp,
                "Earlier contact certificate fingerprint mismatch."
            );
            // Expired or revoked certificates remain available for historical mail.
            // A mere user ID never authorizes outgoing encryption or verification.
            ensure!(
                cert.userids().any(|u| u
                    .userid()
                    .email_normalized()
                    .ok()
                    .flatten()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&email))),
                "Earlier contact certificate does not contain its recorded address."
            );
            let accepted = entry["accepted"] == true
                && src["accepted"][&email] == fp
                && entry["retired"] != true;
            let mut sources = BTreeSet::new();
            for s in arr(&entry["sources"])? {
                let name = s.as_str().context("Malformed earlier key source.")?;
                ensure!(
                    matches!(name, "own" | "import" | "wkd" | "autocrypt" | "gossip"),
                    "Unrecognized earlier key source."
                );
                sources.insert(name.to_owned());
            }
            if let Some(key) = native
                .keys
                .iter_mut()
                .find(|k| k.email == email && k.fingerprint == fp)
            {
                key.public_key = pgp::public_armor(&key.cert()?.merge_public(cert)?)?;
                key.sources.extend(sources);
                continue;
            }
            let backup = entry["backup"]
                .as_str()
                .filter(|s| matches!(*s, "needed" | "postponed" | "done"))
                .map(str::to_owned);
            let accepted = accepted && !previous.contains(&email);
            // Retain a contact's explicit fingerprint decision only when the old
            // acceptance map and the certificate's valid self-certification agree.
            let confirmed =
                accepted && entry["confirmed"] == true && pgp::problem(&cert, &email).is_none();
            native.keys.push(ContactKey {
                email,
                fingerprint: fp,
                sources,
                public_key: pgp::public_armor(&cert)?,
                confirmed,
                accepted,
                retired: entry["retired"] == true,
                backup,
            });
        }
    }
    for (fp, LegacyPrivate { cert, revocation }) in secret {
        let mut owners = BTreeSet::new();
        let emails = cert
            .userids()
            .filter_map(|u| u.userid().email_normalized().ok().flatten())
            .filter(|email| pgp::historical_email(&cert, email))
            .collect::<BTreeSet<_>>();
        for i in &identities {
            if i.fingerprint == fp {
                ensure!(
                    emails.iter().any(|e| e.eq_ignore_ascii_case(&i.email)),
                    "Earlier identity and key email differ."
                );
                owners.insert(i.account_id.clone());
            } else if emails.iter().any(|e| e.eq_ignore_ascii_case(&i.email)) {
                // Older keys were scoped by address in Electron.
                owners.insert(i.account_id.clone());
            }
        }
        let public = pgp::public_armor(&cert)?;
        for e in &emails {
            let Ok(email) = address(e) else { continue };
            if !native
                .keys
                .iter()
                .any(|k| k.email == email && k.fingerprint == fp)
            {
                native.keys.push(ContactKey {
                    email,
                    fingerprint: fp.clone(),
                    public_key: public.clone(),
                    sources: BTreeSet::from(["import".into()]),
                    confirmed: false,
                    accepted: false,
                    retired: true,
                    backup: Some("needed".into()),
                });
            }
        }
        let record = native.secrets.entry(fp.clone()).or_insert_with(|| Private {
            armor: String::new(),
            revocation: None,
            accounts: BTreeSet::new(),
        });
        let mut merged = if record.armor.is_empty() {
            cert
        } else {
            pgp::parse(record.armor.as_bytes())?.merge_public_and_secret(cert)?
        };
        // Electron kept revocations on the public certificate, separately from
        // the original private certificate retained for historical decryption.
        for key in native.keys.iter().filter(|k| k.fingerprint == fp) {
            merged = merged.merge_public(key.cert()?)?;
        }
        record.armor.zeroize();
        record.armor = pgp::secret_armor(&merged)?;
        record.accounts.extend(owners);
        if record.revocation.is_none() {
            record.revocation = revocation;
        }
    }
    for mut identity in identities {
        if native
            .identity(&identity.account_id, &identity.identity_id)
            .is_some()
        {
            continue;
        }
        let key = native.key(&identity.email, &identity.fingerprint)?;
        identity.enabled &=
            key.problem().is_none() && pgp::signer(&native.private(&identity.fingerprint)?).is_ok();
        identity.prefer &= identity.enabled;
        native.identities.push(identity);
    }
    if let Some(peers) = src["peers"].as_object() {
        for (addr, entry) in peers {
            let email = address(addr)?;
            let timestamp = |key: &str| {
                entry[key]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map_or(0, |t| t.timestamp())
            };
            let fp = entry["fingerprint"].as_str().unwrap_or("");
            native.peers.entry(email).or_insert(Peer {
                last_seen: timestamp("lastSeen"),
                advertised: timestamp("autocryptAt"),
                gossip: timestamp("gossipAt"),
                fingerprint: fp.into(),
                mutual: entry["mutual"] == true && !fp.is_empty(),
            });
        }
    }
    native.dirty = true;
    Ok(())
}

/// Import a caller-staged Electron snapshot after a successful password or OS
/// unlock. This is a trusted core-only operation. The result contains opaque
/// draft/stage ciphertext and identifiers for its SQLite transaction.
pub fn import_legacy(
    profile: &Path,
    vault: &Value,
    state: &Value,
    password: Option<&str>,
    os_key_base64: Option<&str>,
) -> std::result::Result<Value, String> {
    import(profile, vault, state, password, os_key_base64).map_err(|e| e.to_string())
}

fn read_source(
    snapshot: &Value,
    old_state: &Value,
    password: Option<&str>,
    os_key: Option<&str>,
) -> Result<(String, Documents)> {
    if snapshot.is_null() {
        let identities = old_state["identities"]
            .as_object()
            .context("Malformed earlier public encryption state.")?;
        let keys = arr(&old_state["keys"])?;
        ensure!(
            identities.is_empty()
                && keys.iter().all(|key| key["backup"].is_null()
                    && !key["sources"]
                        .as_array()
                        .is_some_and(|sources| sources.iter().any(|s| s == "own"))),
            "Private keys are referenced by the earlier profile. Restore its original encryption vault."
        );
        return Ok(("electron-public-key-state-v1".into(), Documents::default()));
    }
    let source = ElectronVault::deserialize(snapshot)
        .context("Invalid earlier encryption vault. Original files have been preserved.")?;
    ensure!(
        source.version == 1 && Uuid::parse_str(source.id).is_ok(),
        "Unsupported earlier vault version or identifier."
    );
    let mut total = 0usize;
    for (name, record) in &source.records {
        ensure!(
            name.len() <= 4096,
            "Invalid earlier vault record identifier."
        );
        total = total
            .saturating_add(record.data.len() + record.nonce.len() + record.tag.len() + name.len());
        ensure!(
            total <= 256 << 20,
            "The earlier vault exceeds its size limit."
        );
    }
    let key = unwrap_key(&source, password, os_key)?;
    Ok((source.id.to_owned(), unpack(&source, &key)?))
}

fn import(
    profile: &Path,
    snapshot: &Value,
    old_state: &Value,
    password: Option<&str>,
    os_key: Option<&str>,
) -> Result<Value> {
    let (profile, mutex) = profile_session(profile)?;
    let mut session = mutex
        .lock()
        .map_err(|_| anyhow::anyhow!("Encryption session unavailable."))?;
    let _guard = vault::lock_file(&profile)?;
    // Authenticate every prior record before creating or replacing native state.
    let (source_id, records) = read_source(snapshot, old_state, password, os_key)?;
    let mut doc = Vault::load(&profile)?;
    vault::check_session(doc.as_ref(), &mut session)?;
    let mut state = if let Some(doc) = &doc {
        doc.unlock(&profile, &mut session, password)?;
        doc.state(&session)?
    } else {
        State::default()
    };
    if state.imported_vaults.insert(source_id) {
        merge_state(&mut state, old_state, records.private)?;
    }
    let vault = match doc.as_mut() {
        Some(doc) => {
            if state.dirty {
                doc.save(&profile, &session, &state, false)?;
            }
            doc
        }
        None => doc.insert(Vault::create(&profile, &mut session, password, &state)?),
    };
    let mut drafts = Vec::new();
    let mut stages = Vec::new();
    for (mut stub, raw) in records.drafts {
        stub["sealed"] = json!(vault.seal(&session, "draft", &raw)?);
        drafts.push(stub);
    }
    for (id, raw) in records.stages {
        stages.push(json!({"id":id,"sealed":vault.seal(&session,"attachment",&raw)?}));
    }
    Ok(json!({"drafts":drafts,"stages":stages}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    // Produced by packages/crypto/src/vault.ts using the public Alice test key.
    const SOURCE: &str = include_str!("../tests/fixtures/electron-password-v1.json");
    const PASS: &str = "synthetic legacy password";
    fn public_state() -> Value {
        let cert = pgp::parse(include_bytes!(
            "../../../tests/fixtures/openpgp/alice-public.asc"
        ))
        .unwrap();
        let fp = pgp::fingerprint(&cert);
        let account = serde_json::to_string(&["fixture-connection", "imap"]).unwrap();
        let email = "alice@encryption.test";
        json!({"identities":{"legacy": {"accountId":account,"identityId":"sender","email":email,
            "fingerprint":fp,"enabled":true,"prefer":true}},
            "keys":[{"email":email,"fingerprint":fp,"publicKey":pgp::public_armor(&cert).unwrap(),"confirmed":true,
                "accepted":true,"retired":false,"backup":"done","sources":["own"]}],
            "accepted":{(email):fp},"peers":{},"refreshed":{}})
    }
    #[test]
    fn imports_actual_electron_vault_and_retries_without_overwriting_native_changes() {
        let profile = tempdir().unwrap();
        let path = profile.path();
        let src: Value = serde_json::from_str(SOURCE).unwrap();
        let old = public_state();
        let mut damaged = src.clone();
        damaged["records"]["attachment:fd1287c9-6756-4f20-a953-423667caec14"]["tag"] =
            json!(B64.encode([42; 16]));
        assert!(import_legacy(path, &damaged, &old, Some(PASS), None).is_err());
        assert!(import_legacy(path, &src, &old, Some("incorrect password"), None).is_err());
        assert_eq!(
            dispatch(path, "encryptionStatus", &json!([])).unwrap()["vault"],
            "absent"
        );
        let records = import_legacy(path, &src, &old, Some(PASS), None).unwrap();
        let stub = &records["drafts"][0];
        let stage = &records["stages"][0];
        assert_eq!(stub["earlierServerCopy"], true);
        assert!(stub["serverId"].is_null());
        for marker in [
            "protected legacy draft marker",
            "private legacy subject",
            "legacy-private.txt",
            "PRIVATE KEY BLOCK",
        ] {
            assert!(!records.to_string().contains(marker));
            assert!(
                !std::fs::read_to_string(path.join("security-v1.vault"))
                    .unwrap()
                    .contains(marker)
            );
        }
        let d = dispatch(path, "openDraft", &json!([stub["sealed"]])).unwrap();
        assert_eq!(d["text"], "protected legacy draft marker");
        assert_eq!(d["status"], "local");
        assert!(d.get("serverFingerprint").is_none());
        assert_eq!(d["attachments"][0]["id"], stage["id"]);
        let a = dispatch(path, "openAttachment", &json!([stage["sealed"]])).unwrap();
        let meta: Value =
            serde_json::from_slice(&B64.decode(a.as_str().unwrap()).unwrap()).unwrap();
        assert_eq!(meta["name"], "legacy-private.txt");
        assert_eq!(
            meta["data"],
            B64.encode("protected legacy attachment marker")
        );
        let keys = dispatch(path, "encryptionStatus", &json!([])).unwrap();
        assert_eq!(keys["identities"][0]["prefer"], true);
        assert_eq!(keys["keys"][0]["backup"], "done");
        let account = &stub["accountId"];
        let ident = json!({"id":"sender","accountId":account,"email":"alice@encryption.test","name":"Alice"});
        dispatch(
            path,
            "setEncryptionPreference",
            &json!([account, "sender", false, false, ident]),
        )
        .unwrap();
        dispatch(path, "lockEncryption", &json!([])).unwrap();
        assert!(dispatch(path, "openDraft", &json!([stub["sealed"]])).is_err());
        let again = import_legacy(path, &src, &old, Some(PASS), None).unwrap();
        assert_eq!(
            dispatch(path, "openDraft", &json!([again["drafts"][0]["sealed"]])).unwrap(),
            d
        );
        assert_eq!(
            dispatch(path, "encryptionStatus", &json!([])).unwrap()["identities"][0]["enabled"],
            false
        );
        let msg =
            json!({"accountId":account,"from":[{"email":"alice@encryption.test"}],"to":[],"cc":[]});
        let raw = B64.encode(include_bytes!(
            "../../../tests/fixtures/openpgp/encrypted-signed.eml"
        ));
        let opened = dispatch(path, "readMessage", &json!([account, msg, raw])).unwrap();
        assert_eq!(opened["security"]["state"], "decrypted");
        assert_eq!(opened["security"]["signature"], "valid");
    }
    #[test]
    fn imports_public_only_profiles_without_inventing_private_keys() {
        let profile = tempdir().unwrap();
        let path = profile.path();
        let mut state = public_state();
        assert!(import_legacy(path, &Value::Null, &state, Some(PASS), None).is_err());
        assert_eq!(
            dispatch(path, "encryptionStatus", &json!([])).unwrap()["vault"],
            "absent"
        );
        state["identities"] = json!({});
        state["keys"][0]["sources"] = json!(["autocrypt"]);
        state["keys"][0].as_object_mut().unwrap().remove("backup");
        let fp = state["keys"][0]["fingerprint"].clone();
        let rows = import_legacy(path, &Value::Null, &state, Some(PASS), None).unwrap();
        assert_eq!(rows, json!({"drafts":[],"stages":[]}));
        let restored = dispatch(path, "encryptionStatus", &json!([])).unwrap();
        assert_eq!(restored["keys"][0]["confirmed"], true);
        assert!(restored["identities"].as_array().unwrap().is_empty());
        assert!(
            dispatch(
                path,
                "exportEncryptionKey",
                &json!([fp, "backup", "long enough password"])
            )
            .is_err()
        );
        dispatch(
            path,
            "acceptEncryptionKey",
            &json!(["alice@encryption.test", fp, false]),
        )
        .unwrap();
        import_legacy(path, &Value::Null, &state, Some(PASS), None).unwrap();
        assert_eq!(
            dispatch(path, "encryptionStatus", &json!([])).unwrap()["keys"][0]["confirmed"],
            false
        );
    }
    #[test]
    fn os_bridge_key_must_authenticate_all_records() {
        let profile = tempdir().unwrap();
        let mut src: Value = serde_json::from_str(SOURCE).unwrap();
        // Substitute only the outer key wrapper, as safeStorage would on another desktop.
        let key = unwrap_key(&ElectronVault::deserialize(&src).unwrap(), Some(PASS), None).unwrap();
        src["protection"] =
            json!({"mode":"os","key":B64.encode("synthetic opaque OS key wrapper")});
        let old = public_state();
        assert!(import_legacy(profile.path(), &src, &old, Some(PASS), None).is_err());
        assert!(
            import_legacy(
                profile.path(),
                &src,
                &old,
                Some(PASS),
                Some(&B64.encode([0; 32]))
            )
            .is_err()
        );
        let rows = import_legacy(
            profile.path(),
            &src,
            &old,
            Some(PASS),
            Some(&B64.encode(key.as_ref())),
        )
        .unwrap();
        assert_eq!(rows["drafts"].as_array().unwrap().len(), 1);
    }
}
