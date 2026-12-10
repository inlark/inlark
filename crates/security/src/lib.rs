//! Native OpenPGP and local vault boundary. Persistent state is authenticated as a
//! single snapshot. Only the caller's validated account can open its attachments.
mod discovery;
mod legacy;
mod mail;
pub use legacy::import_legacy;
mod pgp;
mod state;
mod vault;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use mail_builder::MessageBuilder;
use mail_parser::{MessageParser, MimeHeaders};
use rand::{Rng, rngs::OsRng};
use serde_json::{Value, json};
use state::State;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};
use vault::{Session, Vault};
use zeroize::Zeroizing;

const MAX_MESSAGE: usize = 64 << 20;
// A staged file includes base64 and JSON metadata, independently of MIME's limit.
const MAX_STAGE_RECORD: usize = 192 << 20;
const MAX_KEY: usize = 1 << 20;
type Sessions = Mutex<HashMap<PathBuf, Arc<Mutex<Session>>>>;
static SESSIONS: LazyLock<Sessions> = LazyLock::new(Default::default);

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().with_context(|| format!("Missing {key}."))
}
fn arr(v: &Value) -> Result<&Vec<Value>> {
    v.as_array().context("Expected an array.")
}
fn string(values: &[Value], i: usize) -> Result<&str> {
    values
        .get(i)
        .and_then(Value::as_str)
        .context("Expected a text parameter.")
}
fn boolean(values: &[Value], i: usize) -> Result<bool> {
    values
        .get(i)
        .and_then(Value::as_bool)
        .context("Expected a boolean parameter.")
}
fn address(raw: &str) -> Result<String> {
    let email = raw.trim();
    let (local, domain) = email
        .split_once('@')
        .context("Enter a valid email address.")?;
    ensure!(
        !local.is_empty()
            && local.len() <= 64
            && !domain.is_empty()
            && email.len() <= 254
            && !local.starts_with('.')
            && !local.ends_with('.')
            && !local.contains("..")
            && local
                .chars()
                .all(|c| c.is_alphanumeric() || "!#$%&'*+-/=?^_`{|}~.".contains(c))
            && domain.split('.').all(|label| !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_alphanumeric() || c == '-')),
        "Invalid email address."
    );
    Ok(email.to_ascii_lowercase())
}
fn decode(s: &str, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        s.len() <= limit.div_ceil(3) * 4,
        "Data exceeds the configured size limit."
    );
    let v = B64.decode(s).context("Invalid base64 data.")?;
    ensure!(v.len() <= limit, "Data exceeds the configured size limit.");
    Ok(v)
}
fn status(state: &State, vault: Option<&Vault>, unlocked: bool) -> Value {
    let mut v =
        json!({"vault":"absent","identities":state.identities,"keys":state.summaries(None)});
    if let Some(doc) = vault {
        v["vault"] = json!(if unlocked { "unlocked" } else { "locked" });
        v["protection"] = json!(doc.mode());
    }
    v
}

fn transfer_export(state: &State, identity: &Value) -> Result<Value> {
    let own = state.own(
        field(identity, "accountId")?,
        field(identity, "id")?,
        field(identity, "email")?,
    )?;
    let code = (0..9)
        .map(|_| format!("{:04}", OsRng.gen_range(0..10000)))
        .collect::<Vec<_>>()
        .join("-");
    let cert = state.private(&own.fingerprint)?;
    let armor = Zeroizing::new(pgp::secret_armor(&cert)?);
    let pos = armor
        .find('\n')
        .context("Could not encode the transfer key.")?;
    let pref = if own.prefer { "mutual" } else { "nopreference" };
    let mut content = Zeroizing::new(armor[..=pos].to_owned());
    content.push_str(&format!("Autocrypt-Prefer-Encrypt: {pref}\n"));
    content.push_str(&armor[pos + 1..]);
    let encrypted = pgp::encrypt_transfer(content.as_bytes(), &code)?;
    let html = format!("<html><body><pre>{encrypted}</pre></body></html>");
    let mime = MessageBuilder::new()
        .from(own.email.clone())
        .to(own.email)
        .subject("Autocrypt Setup Message")
        .text_body("Import this message using the Setup Code from the exporting device.")
        .attachment(
            "application/autocrypt-setup",
            "autocrypt-setup-message.html",
            html.into_bytes(),
        )
        .write_to_vec()?;
    Ok(
        json!({"code":code,"data":format!("Autocrypt-Setup-Message: v1\r\n{}",String::from_utf8(mime)?)}),
    )
}
fn transfer_import(input: &Value) -> Result<(sequoia_openpgp::Cert, bool)> {
    let code = field(input, "code")?.trim();
    ensure!(
        code.len() == 44
            && code
                .split('-')
                .all(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())),
        "Enter the nine groups of four digits from the exporting device."
    );
    let data = field(input, "keyData")?;
    ensure!(
        data.len() <= MAX_KEY,
        "Setup Message exceeds the key size limit."
    );
    let msg = MessageParser::default()
        .parse(data.as_bytes())
        .context("Choose an Autocrypt Setup Message.")?;
    ensure!(
        msg.header_raw("Autocrypt-Setup-Message")
            .is_some_and(|s| s.trim() == "v1"),
        "Invalid Autocrypt Setup Message."
    );
    let mut files = msg
        .attachments()
        .filter(|a| a.is_content_type("application", "autocrypt-setup"));
    let text = std::str::from_utf8(
        files
            .next()
            .context("Missing Setup Message attachment.")?
            .contents(),
    )?;
    ensure!(files.next().is_none(), "Ambiguous Setup Message.");
    let begin = text
        .find("-----BEGIN PGP MESSAGE-----")
        .context("Missing transfer data.")?;
    let end = text[begin..]
        .find("-----END PGP MESSAGE-----")
        .context("Incomplete transfer data.")?;
    let (private, _) = pgp::decrypt(
        &text.as_bytes()[begin..begin + end + "-----END PGP MESSAGE-----".len()],
        &[],
        &[],
        Some(code),
    )
    .map_err(|_| anyhow::anyhow!("Incorrect Setup Code or damaged Setup Message."))?;
    let prefer = std::str::from_utf8(&private)?
        .lines()
        .skip(1)
        .take_while(|s| !s.trim().is_empty())
        .any(|l| {
            l.trim()
                .eq_ignore_ascii_case("Autocrypt-Prefer-Encrypt: mutual")
        });
    Ok((
        pgp::password_keys(pgp::parse(&private)?, code, false)?,
        prefer,
    ))
}

fn setup(state: &mut State, input: &Value, identity: &Value, transfer: bool) -> Result<()> {
    let account = field(input, "accountId")?;
    let id = field(input, "identityId")?;
    ensure!(
        account == field(identity, "accountId")? && id == field(identity, "id")?,
        "Encryption identity does not match the account."
    );
    let email = address(field(identity, "email")?)?;
    let current = state.identity(account, id).cloned();
    let action = field(input, "action")?;
    let (cert, prefer) = if transfer {
        ensure!(action == "import", "Unknown transfer action.");
        let (cert, pref) = transfer_import(input)?;
        ensure!(
            current
                .as_ref()
                .is_none_or(|i| i.fingerprint == pgp::fingerprint(&cert)),
            "A different key is active. Review it before replacing it."
        );
        (cert, Some(pref))
    } else {
        match action {
            "create" => {
                ensure!(
                    current.is_none() && !state.keys.iter().any(|k| k.email == email),
                    "A key already exists for this address. Import it or explicitly replace it."
                );
                discovery::discover(state, &email, true)?;
                ensure!(
                    !state.keys.iter().any(|k| k.email == email),
                    "A published key was found. Import the original private key."
                );
                (
                    pgp::generate(&email, mail::safe_header(field(identity, "name")?)?)?,
                    None,
                )
            }
            "replace" if input["importReplacement"] != true => {
                ensure!(
                    current.is_some(),
                    "Set up encryption before replacing its key."
                );
                (
                    pgp::generate(&email, mail::safe_header(field(identity, "name")?)?)?,
                    None,
                )
            }
            "import" | "replace" | "historical" => {
                ensure!(
                    action != "import" || current.is_none(),
                    "This identity already has a key. Choose replacement explicitly."
                );
                let key = pgp::parse(field(input, "keyData")?.as_bytes())?;
                (
                    pgp::password_keys(key, input["keyPassword"].as_str().unwrap_or(""), false)?,
                    None,
                )
            }
            _ => bail!("Unknown key setup action."),
        }
    };
    state.install(account, id, &email, cert, action == "historical", prefer)
}

/// Dispatch a DesktopMailAPI or trusted mail-core security command. Blocking
/// KDF, keyring, cryptography and filesystem operations run off the async executor.
pub async fn call(
    profile: &Path,
    method: &str,
    params: &Value,
) -> std::result::Result<Value, String> {
    let profile = profile.to_owned();
    let method = method.to_owned();
    let params = params.clone();
    tokio::task::spawn_blocking(move || {
        dispatch(&profile, &method, &params).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "The encryption operation was interrupted.".to_string())?
}

fn profile_session(profile: &Path) -> Result<(PathBuf, Arc<Mutex<Session>>)> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(profile)?;
    let profile = profile.canonicalize()?;
    let mutex = SESSIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("Encryption session unavailable."))?
        .entry(profile.clone())
        .or_default()
        .clone();
    Ok((profile, mutex))
}

fn dispatch(profile: &Path, method: &str, params: &Value) -> Result<Value> {
    let p = arr(params)?.as_slice();
    let (profile, mutex) = profile_session(profile)?;
    let mut session = mutex
        .lock()
        .map_err(|_| anyhow::anyhow!("Encryption session unavailable."))?;
    if method == "lockEncryption" {
        session.lock();
        return Ok(Value::Null);
    }
    let _guard = vault::lock_file(&profile)?;
    let mut doc = Vault::load(&profile)?;
    vault::check_session(doc.as_ref(), &mut session)?;
    let input = p.first().unwrap_or(&Value::Null);
    let installing = method == "setupEncryption"
        || (method == "transferEncryption" && input["action"] == "import");
    let password = if method == "unlockEncryption" {
        input.as_str()
    } else {
        input["password"].as_str()
    };
    if installing || method == "unlockEncryption" {
        if let Some(doc) = &doc {
            doc.unlock(&profile, &mut session, password)?;
        } else {
            ensure!(installing, "Set up encryption first.");
        }
    }
    let mut state = match &doc {
        Some(doc) if session.unlocked() => doc.state(&session)?,
        _ => State::default(),
    };
    if installing {
        let [input, identity] = p else {
            bail!("Missing resolved encryption identity.")
        };
        setup(&mut state, input, identity, method == "transferEncryption")?;
        if let Some(doc) = &mut doc {
            doc.save(&profile, &session, &state, false)?;
        } else {
            doc = Some(Vault::create(&profile, &mut session, password, &state)?);
        }
        return Ok(if method == "transferEncryption" {
            json!({})
        } else {
            status(&state, doc.as_ref(), true)
        });
    }
    let result = match method {
        "encryptionStatus" | "unlockEncryption" => status(&state, doc.as_ref(), session.unlocked()),
        "discoverEncryptionKeys" => {
            ensure!(
                doc.is_none() || session.unlocked(),
                "Unlock the vault to look up contact keys."
            );
            let email = address(string(p, 0)?)?;
            let refresh = p.get(1).and_then(Value::as_bool).unwrap_or(false);
            if refresh {
                session.hints.retain(|(_, e), _| e != &email);
            }
            discovery::discover(&mut state, &email, refresh)?;
            json!(state.summaries(Some(&email)))
        }
        "pendingEncryptionHints" => {
            let account = string(p, 0)?;
            let id = string(p, 1)?;
            let mut due = std::collections::BTreeSet::new();
            if state.identity(account, id).is_some_and(|i| i.enabled) && session.unlocked() {
                for email in arr(p.get(2).context("Missing recipients.")?)? {
                    let email = address(email.as_str().context("Invalid recipient.")?)?;
                    if session
                        .hints
                        .get(&(account.into(), email.clone()))
                        .is_none_or(|t| t.elapsed().as_secs() >= 120)
                    {
                        due.insert(email);
                    }
                }
            }
            json!(due)
        }
        "observeEncryptionHints" => {
            let account = string(p, 0)?;
            let email = address(string(p, 1)?)?;
            ensure!(
                state
                    .identities
                    .iter()
                    .any(|i| i.account_id == account && i.enabled)
                    && session.unlocked(),
                "Enable and unlock encryption before observing headers."
            );
            let mut hints = arr(p.get(2).context("Missing header observations.")?)?
                .iter()
                .take(40)
                .collect::<Vec<_>>();
            hints.sort_by_key(|h| h["message"]["receivedAt"].as_str().unwrap_or(""));
            for hint in hints {
                let msg = &hint["message"];
                if msg["accountId"] != account
                    || !msg["from"][0]["email"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&email))
                {
                    continue;
                }
                let Some(raw) = hint["headers"]
                    .as_str()
                    .and_then(|s| decode(s, 20 * 1024).ok())
                else {
                    continue;
                };
                if let Some(headers) = MessageParser::default().parse_headers(&raw) {
                    discovery::observe(&mut state, msg, &headers, false);
                }
            }
            session.hints.retain(|_, t| t.elapsed().as_secs() < 120);
            session
                .hints
                .insert((account.into(), email), std::time::Instant::now());
            Value::Null
        }
        "encryptionReadiness" => {
            let [account, id, emails, identity] = p else {
                bail!("Invalid readiness parameters.")
            };
            ensure!(
                account == &identity["accountId"] && id == &identity["id"],
                "Identity does not match the account."
            );
            let own = state
                .identity(string(p, 0)?, string(p, 1)?)
                .filter(|i| {
                    identity["email"]
                        .as_str()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&i.email))
                })
                .cloned();
            let emails = arr(emails)?
                .iter()
                .map(|e| address(e.as_str().context("Invalid recipient.")?))
                .collect::<Result<Vec<_>>>()?;
            mail::readiness(&mut state, own.as_ref(), &emails, session.unlocked())?
        }
        "readMessage" => {
            let [account, msg, raw] = p else {
                bail!("Invalid read parameters.")
            };
            mail::read(
                &mut state,
                &mut session,
                account.as_str().context("Missing message account.")?,
                msg,
                &decode(
                    raw.as_str().context("Missing message source.")?,
                    MAX_MESSAGE,
                )?,
            )?
        }
        "readAttachment" => {
            let (owner, data) = session
                .attachments
                .get(string(p, 1)?)
                .context("Reopen the protected message to access this attachment.")?;
            ensure!(
                owner == string(p, 0)?,
                "Attachment belongs to another account."
            );
            json!(B64.encode(data))
        }
        _ => {
            let doc = doc.as_ref().context("Set up encryption first.")?;
            ensure!(session.unlocked(), "Unlock the encryption vault first.");
            match method {
                "composeMessage" => mail::compose(&mut state, p)?,
                "sealDraft" | "sealAttachment" => {
                    let (label, data) = if method == "sealDraft" {
                        ensure!(
                            input.is_object() && input["encryption"] == "encrypt",
                            "Expected an encrypted draft."
                        );
                        ("draft", Zeroizing::new(serde_json::to_vec(input)?))
                    } else {
                        (
                            "attachment",
                            Zeroizing::new(decode(string(p, 0)?, MAX_STAGE_RECORD)?),
                        )
                    };
                    ensure!(
                        label == "attachment" || data.len() <= MAX_MESSAGE,
                        "Protected draft is too large."
                    );
                    json!(doc.seal(&session, label, &data)?)
                }
                "openDraft" | "openAttachment" => {
                    let label = if method == "openDraft" {
                        "draft"
                    } else {
                        "attachment"
                    };
                    let data =
                        doc.open(&session, label, &serde_json::from_value(input.clone())?)?;
                    if label == "draft" {
                        serde_json::from_slice(&data)?
                    } else {
                        json!(B64.encode(&data))
                    }
                }
                "setEncryptionPreference" => {
                    let account = string(p, 0)?;
                    let id = string(p, 1)?;
                    ensure!(
                        p.get(4)
                            .is_some_and(|v| v["accountId"] == account && v["id"] == id),
                        "Missing resolved identity."
                    );
                    let enabled = boolean(p, 2)?;
                    let prefer = boolean(p, 3)?;
                    let i = state
                        .identities
                        .iter_mut()
                        .find(|i| i.account_id == account && i.identity_id == id)
                        .context("Identity has no key.")?;
                    i.enabled = enabled;
                    i.prefer = enabled && prefer;
                    state.dirty = true;
                    status(&state, Some(doc), true)
                }
                "exportEncryptionKey" => {
                    let fp = string(p, 0)?;
                    match string(p, 1)? {
                        "public" => json!(
                            state
                                .keys
                                .iter()
                                .find(|k| k.fingerprint == fp)
                                .context("Key not found.")?
                                .public_key
                        ),
                        "backup" => {
                            let pass = string(p, 2)?;
                            ensure!(
                                pass.chars().count() >= 10 && pass.len() <= 4096,
                                "Use a backup password of at least 10 characters."
                            );
                            json!(pgp::secret_armor(&pgp::password_keys(
                                state.private(fp)?,
                                pass,
                                true
                            )?)?)
                        }
                        _ => bail!("Unknown key export format."),
                    }
                }
                "postponeEncryptionBackup" | "completeEncryptionBackup" => {
                    state.backup_status(
                        string(p, 0)?,
                        if method == "postponeEncryptionBackup" {
                            "postponed"
                        } else {
                            "done"
                        },
                    )?;
                    status(&state, Some(doc), true)
                }
                "acceptEncryptionKey" => {
                    state.accept(&address(string(p, 0)?)?, string(p, 1)?, boolean(p, 2)?)?;
                    status(&state, Some(doc), true)
                }
                "revokeEncryptionKey" => {
                    state.revoke(string(p, 0)?)?;
                    status(&state, Some(doc), true)
                }
                "transferEncryption" => {
                    let [input, identity] = p else {
                        bail!("Missing resolved transfer identity.")
                    };
                    ensure!(
                        input["action"] == "export"
                            && input["accountId"] == identity["accountId"]
                            && input["identityId"] == identity["id"],
                        "Invalid transfer identity or action."
                    );
                    transfer_export(&state, identity)?
                }
                _ => bail!("Unknown encryption command."),
            }
        }
    };
    if state.dirty {
        if let Some(doc) = &mut doc {
            doc.save(&profile, &session, &state, false)?;
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
