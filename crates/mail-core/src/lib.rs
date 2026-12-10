//! UI-independent account, mailbox and outbox service.
mod accounts;
mod arrival;
mod auth;
mod credentials;
mod drafts;
mod legacy;
mod mail;
mod mutations;
mod outbox;
mod store;

use serde_json::{Value as V, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use store::Store;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::sync::Mutex;

type Res<T = V> = Result<T, String>;
fn uid() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn timestamp(time: OffsetDateTime) -> String {
    time.format(&Rfc3339).expect("current UTC timestamp")
}
fn now() -> String {
    timestamp(OffsetDateTime::now_utc())
}
fn id(v: &V) -> Res<&str> {
    v.as_str()
        .filter(|x| !x.is_empty() && x.len() <= 2048 && !x.chars().any(char::is_control))
        .ok_or_else(|| "A valid identifier is required.".into())
}
fn array(v: &V) -> Res<&Vec<V>> {
    v.as_array().ok_or_else(|| "Expected a list.".into())
}
fn fields(v: &V, names: &[&str]) -> V {
    V::Object(
        names
            .iter()
            .filter_map(|&k| {
                v.get(k)
                    .filter(|v| !v.is_null())
                    .map(|x| (k.into(), x.clone()))
            })
            .collect(),
    )
}
fn merge(v: &mut V, patch: V) {
    if let (Some(a), V::Object(b)) = (v.as_object_mut(), patch) {
        a.extend(b)
    }
}
fn remove(v: &mut V, key: &str) {
    if let Some(o) = v.as_object_mut() {
        o.remove(key);
    }
}
fn defaults() -> V {
    json!({"theme":"dark","remoteImages":true,"notifications":true,"autoCopyAuth":true,"closeToTray":true,
        "systemTitleBar":false,"signatures":{},"undoSendSeconds":5,"messageColors":"dark"})
}

#[derive(Clone)]
pub struct MailService {
    core: Arc<Core>,
    arrival: Arc<arrival::Monitor>,
    auth: Arc<inlark_microsoft::MicrosoftAuth>,
}

struct Core {
    store: Store,
    session: parking_lot::Mutex<BTreeMap<String, V>>,
    staged: parking_lot::Mutex<std::collections::BTreeSet<String>>,
    gates: parking_lot::Mutex<BTreeMap<String, std::sync::Weak<Mutex<()>>>>,
    lifecycle: parking_lot::Mutex<BTreeMap<String, std::sync::Weak<tokio::sync::RwLock<()>>>>,
    events: parking_lot::Mutex<VecDeque<V>>,
    undos: parking_lot::Mutex<BTreeMap<String, Vec<V>>>,
    auth: Arc<inlark_microsoft::MicrosoftAuth>,
    microsoft: parking_lot::Mutex<BTreeMap<String, inlark_microsoft::MicrosoftSession>>,
}
impl MailService {
    pub fn open(profile: PathBuf) -> Res<Self> {
        let store = Store::open(&profile)?;
        let auth = Arc::new(inlark_microsoft::MicrosoftAuth::new()?);
        let core = Core {
            store,
            auth: auth.clone(),
            microsoft: Default::default(),
            staged: Default::default(),
            gates: Default::default(),
            lifecycle: Default::default(),
            session: Default::default(),
            events: Default::default(),
            undos: Default::default(),
        };
        legacy::import(&core, &profile)?;
        core.recover_startup()?;
        Ok(Self {
            core: Arc::new(core),
            auth,
            arrival: Default::default(),
        })
    }

    pub async fn call(&self, method: &str, params: V) -> Res {
        array(&params)?;
        if matches!(method, "ready" | "wakeArrivals") {
            self.arrival.start(&self.core);
            if method == "wakeArrivals" {
                self.arrival.wake();
            }
            return Ok(V::Null);
        }
        match method {
            "startMicrosoftSignIn" => {
                let email = params[0].as_str().unwrap_or("");
                return if params.get(1).and_then(V::as_str) == Some("device") {
                    self.auth.start_device(email).await
                } else {
                    self.auth.start(email).await
                };
            }
            "finishMicrosoftSignIn" => return self.auth.finish(id(&params[0])?).await,
            "cancelMicrosoftSignIn" => {
                self.auth.cancel(id(&params[0])?);
                return Ok(V::Null);
            }
            "discover" => return inlark_assets::discover(id(&params[0])?).await,
            _ => {}
        }
        let core = &self.core;
        let draft_id = match method {
            "holdSend" | "saveDraft" | "syncDraft" | "send" => params[0]["id"].as_str(),
            "deleteDraft" | "sendNow" | "cancelSend" | "reconcile" | "retrySentCopy"
            | "recoverRejected" | "replaceUncertain" | "dismissSubmission" => params[0].as_str(),
            _ => None,
        };
        let _draft_guard = if let Some(key) = draft_id {
            Some(core.gate("draft", key).lock_owned().await)
        } else {
            None
        };
        let aid = match method {
            "syncDraft" | "send" | "setupEncryption" | "transferEncryption" | "folder" => {
                params[0]["accountId"].as_str().map(str::to_owned)
            }
            "mailboxes"
            | "identities"
            | "folderMappings"
            | "setFolderMappings"
            | "conversation"
            | "resumeDraft"
            | "deleteServerDraft"
            | "stageRemoteAttachments"
            | "inlineImage"
            | "attachment"
            | "unsubscribe"
            | "setEncryptionPreference"
            | "encryptionReadiness" => params[0].as_str().map(str::to_owned),
            "sendNow" | "reconcile" | "retrySentCopy" => core
                .store
                .find("journal", id(&params[0])?)?
                .map(|(owner, _)| owner),
            "deleteDraft" => core
                .store
                .find("draft", id(&params[0])?)?
                .map(|(owner, _)| owner),
            _ => None,
        };
        let _account_lease = if let Some(aid) = aid {
            Some(core.account_lease(&aid).await?)
        } else {
            None
        };
        if method == "holdSend" {
            let (held, duration, token) = core.hold(&params[0]).await?;
            let weak = Arc::downgrade(&self.core);
            let draft_id = id(&held["draftId"])?.to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(duration).await;
                if let Some(service) = weak.upgrade() {
                    let core = service;
                    let _guard = core.gate("draft", &draft_id).lock_owned().await;
                    let Ok(Some((owner, _))) = core.store.find("journal", &draft_id) else {
                        return;
                    };
                    let Ok(_lease) = core.account_lease(&owner).await else {
                        return;
                    };
                    if core
                        .store
                        .find("journal", &draft_id)
                        .ok()
                        .flatten()
                        .is_some_and(|(_, j)| j["state"] == "held" && j["token"] == token)
                    {
                        let _ = core.send_held(&draft_id).await;
                    }
                }
            });
            return Ok(held);
        }
        let result = Box::pin(core.dispatch(method, &params)).await;
        if let Ok(value) = &result
            && method == "settings"
        {
            self.arrival.preferences(value);
        }
        self.arrival.after_change(method, &params);
        result
    }
}
impl Core {
    fn gate(&self, kind: &str, id: &str) -> Arc<Mutex<()>> {
        let mut map = self.gates.lock();
        map.retain(|_, g| g.strong_count() > 0);
        let key = format!("{kind}/{id}");
        if let Some(g) = map.get(&key).and_then(|g| g.upgrade()) {
            return g;
        }
        let g = Arc::new(Mutex::new(()));
        map.insert(key, Arc::downgrade(&g));
        g
    }
    fn connection_gate(&self, key: &str) -> Arc<tokio::sync::RwLock<()>> {
        let mut map = self.lifecycle.lock();
        map.retain(|_, g| g.strong_count() > 0);
        if let Some(g) = map.get(key).and_then(|g| g.upgrade()) {
            return g;
        }
        let g = Arc::new(tokio::sync::RwLock::new(()));
        map.insert(key.to_owned(), Arc::downgrade(&g));
        g
    }
    async fn account_lease(&self, aid: &str) -> Res<tokio::sync::OwnedRwLockReadGuard<()>> {
        let a = self.account(aid)?;
        let cid = id(&a["connectionId"])?;
        let guard = self
            .connection_gate(&format!("editing/{cid}"))
            .read_owned()
            .await;
        self.account(aid)?;
        Ok(guard)
    }
    fn settings(&self) -> Res {
        Ok(self
            .store
            .get("meta", "", "settings")?
            .unwrap_or_else(defaults))
    }
    fn accounts(&self) -> Res<Vec<V>> {
        self.store.list("account", None)
    }
    fn account(&self, key: &str) -> Res {
        self.store
            .get("account", key, key)?
            .ok_or_else(|| "This account is no longer connected.".into())
    }
    fn connection(&self, key: &str) -> Res {
        self.store
            .get("connection", "", key)?
            .ok_or_else(|| "This connection is no longer available.".into())
    }
    fn event(&self, event: V) {
        let mut events = self.events.lock();
        if let Some(kind) = event["type"].as_str()
            && matches!(
                kind,
                "changed" | "accounts" | "held" | "submissions" | "unread"
            )
        {
            events.retain(|e| e["type"] != kind || e["accountId"] != event["accountId"]);
        }
        events.push_back(event);
    }
    fn account_event(&self) -> Res<()> {
        self.event(json!({"type":"accounts","accounts":self.accounts()?}));
        Ok(())
    }
    async fn security(&self, method: &str, params: &V) -> Res {
        let tracks_preferences = matches!(
            method,
            "setupEncryption"
                | "setEncryptionPreference"
                | "unlockEncryption"
                | "encryptionStatus"
                | "revokeEncryptionKey"
                | "transferEncryption"
                | "lockEncryption"
        );
        let _guard = if tracks_preferences {
            Some(self.gate("vault-preferences", "").lock_owned().await)
        } else {
            None
        };
        if method == "lockEncryption" {
            let status =
                inlark_security::call(&self.store.dir, "encryptionStatus", &json!([])).await?;
            if status["vault"] == "unlocked" {
                self.remember_identity_protection(&status)?;
            }
        }
        let response = inlark_security::call(&self.store.dir, method, params).await?;
        if response["vault"] == "unlocked"
            && matches!(
                method,
                "setupEncryption"
                    | "setEncryptionPreference"
                    | "unlockEncryption"
                    | "encryptionStatus"
                    | "revokeEncryptionKey"
            )
        {
            self.remember_identity_protection(&response)?;
        }
        Ok(response)
    }
    fn remember_identity_protection(&self, status: &V) -> Res<()> {
        self.store.atomic(|| {
            for identity in array(&status["identities"])? {
                let owner = id(&identity["accountId"])?;
                let key = id(&identity["identityId"])?;
                if self.store.get("account", owner, owner)?.is_none() {
                    continue;
                }
                let enabled = V::Bool(identity["enabled"] == true);
                if self.store.get("identityProtection", owner, key)?.as_ref() != Some(&enabled) {
                    self.store.put("identityProtection", owner, key, &enabled)?;
                }
            }
            Ok(())
        })
    }
    async fn provider(&self, account_id: &str, method: &str, params: V) -> Res {
        let mut account = self.account(account_id)?;
        if account["accessRemoved"] == true {
            return Err("This mailbox is no longer available on the server.".into());
        }
        let cid = id(&account["connectionId"])?;
        let _guard = self.connection_gate(cid).read_owned().await;
        let cid = cid.to_owned();
        account = self.account(account_id)?;
        if account["accessRemoved"] == true {
            return Err("Access to this mailbox was removed.".into());
        }
        let connection = self.connection(&cid)?;
        let secret = self.provider_credentials(&connection).await?;
        account["config"] = connection["config"].clone();
        account["folders"] = connection["folders"].clone();
        account["profileDirectory"] = json!(self.store.dir);
        self.account_call(&account, &connection, &secret, method, &params)
            .await
    }
    async fn dispatch(&self, method: &str, p: &V) -> Res {
        match method {
            "bootstrap" => {
                let mut out = json!({
                    "accounts": self.accounts()?,
                    "settings": self.settings()?,
                    "version": env!("CARGO_PKG_VERSION"),
                    "demo": false,
                    "secureStorage": credentials::available().await
                });
                if let Some(report) = self.store.get("meta", "", "legacyImport")? {
                    out["legacyImport"] = report;
                }
                Ok(out)
            }
            "settings" => self.save_settings(&p[0]),
            "drainEvents" => Ok(V::Array(self.events.lock().drain(..).collect())),
            "connect" | "testConnection" => {
                self.connect(&p[0], method == "testConnection", false).await
            }
            "reconnect" => self.reconnect(id(&p[0])?).await,
            "disconnect" => self.disconnect(id(&p[0])?).await,
            "refresh" => self.refresh().await,
            "connectionSettings" => Ok(fields(
                &self.connection(id(&p[0])?)?,
                &[
                    "connectionId",
                    "config",
                    "name",
                    "remember",
                    "folders",
                    "microsoft",
                ],
            )),
            "updateAccount" | "updateAccountDetails" | "setAliases" => {
                self.edit_account(id(&p[0])?, method, &p[1])
            }
            "mailboxes" | "identities" | "folderMappings" => {
                self.cached_read(id(&p[0])?, method, json!([]), "").await
            }
            "setFolderMappings" | "folder" => self.change_folder(method, p).await,
            "query" => self.query(&p[0], &p[1]).await,
            "conversation" => self.conversation(id(&p[0])?, id(&p[1])?).await,
            "mutate" => self.mutate(&p[0]).await,
            "mutateAll" => self.mutate_all(&p[0], id(&p[1])?).await,
            "undo" => self.undo(id(&p[0])?).await,
            "drafts"
            | "saveDraft"
            | "syncDraft"
            | "resumeDraft"
            | "deleteDraft"
            | "deleteServerDraft"
            | "send"
            | "sendNow"
            | "heldSends"
            | "cancelSend"
            | "submissions"
            | "reconcile"
            | "retrySentCopy"
            | "recoverRejected"
            | "replaceUncertain"
            | "dismissSubmission"
            | "stageAttachments"
            | "stageRemoteAttachments" => self.draft_command(method, p).await,
            "attachment" | "inlineImage" => {
                self.attachment(id(&p[0])?, &p[1], method == "inlineImage")
                    .await
            }
            "remoteImage" => {
                let enabled = self.settings()?["remoteImages"] == true;
                if enabled
                    || (p[1] == true
                        && self.security("encryptionStatus", &json!([])).await?["vault"]
                            == "unlocked")
                {
                    let url = p[0].as_str().ok_or("Missing image URL.")?;
                    inlark_assets::remote_image(url).await.map(V::String)
                } else {
                    Ok(V::Null)
                }
            }
            "unsubscribe" => self.unsubscribe(id(&p[0])?, id(&p[1])?).await,
            "senderAvatar" => {
                if self.settings()?["remoteImages"] != true {
                    return Ok(V::Null);
                }
                Ok(inlark_assets::sender_avatar(id(&p[0])?)
                    .await
                    .ok()
                    .map_or(V::Null, V::String))
            }
            "setupEncryption"
            | "transferEncryption"
            | "setEncryptionPreference"
            | "encryptionReadiness" => self.identity_security_command(method, p).await,
            "completeEncryptionBackup"
            | "encryptionStatus"
            | "lockEncryption"
            | "unlockEncryption"
            | "acceptEncryptionKey"
            | "exportEncryptionKey"
            | "revokeEncryptionKey"
            | "postponeEncryptionBackup"
            | "discoverEncryptionKeys" => self.vault_command(method, p).await,
            "diagnostics" => {
                let accounts = self
                    .accounts()?
                    .iter()
                    .map(|a| fields(a, &["protocol", "status"]))
                    .collect::<Vec<_>>();
                let submissions = self
                    .store
                    .list("journal", None)?
                    .iter()
                    .map(|j| fields(j, &["state", "sentCopy"]))
                    .collect::<Vec<_>>();
                Ok(V::String(
                    json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "platform": std::env::consts::OS,
                        "accounts": accounts,
                        "submissions": submissions
                    })
                    .to_string(),
                ))
            }
            _ => Err("This command is unavailable in the mail service.".into()),
        }
    }

    async fn identity_security_command(&self, method: &str, p: &V) -> Res {
        let (account, identity) = if p[0].is_object() {
            (&p[0]["accountId"], &p[0]["identityId"])
        } else {
            (&p[0], &p[1])
        };
        let aid = id(account)?;
        let resolved = self.identity(aid, id(identity)?).await?;
        if method == "encryptionReadiness" {
            let due = self
                .security("pendingEncryptionHints", &json!([aid, identity, p[2]]))
                .await?;
            for email in array(&due)? {
                if let Ok(hints) = self.provider(aid, "encryptionHints", json!([email])).await {
                    self.security("observeEncryptionHints", &json!([aid, email, hints]))
                        .await?;
                }
            }
        }
        let mut args = array(p)?.clone();
        args.push(resolved);
        self.security(method, &V::Array(args)).await
    }

    async fn vault_command(&self, method: &str, p: &V) -> Res {
        if method == "unlockEncryption" && legacy::has_pending_vault(&self.store)? {
            let native = self.security("encryptionStatus", &json!([])).await?;
            if native["vault"] == "locked" {
                let _ = self.security("unlockEncryption", p).await;
            }
            if let Err(error) = legacy::unlock(self, &p[0]) {
                if native["vault"] == "locked"
                    && self.security("encryptionStatus", &json!([])).await?["vault"] == "unlocked"
                {
                    return Err("The native vault is unlocked. Enter the earlier vault password to finish importing protected mail.".into());
                }
                return Err(error);
            }
        }
        let mut response = self.security(method, p).await?;
        if matches!(method, "encryptionStatus" | "unlockEncryption") {
            response = legacy::status(&self.store, response)?;
        }
        if matches!(method, "lockEncryption" | "unlockEncryption") {
            self.event(json!({"type":"encryption","locked":method=="lockEncryption"}));
        }
        Ok(response)
    }
}

async fn provider_call(account: &V, credentials: &V, method: &str, params: &V) -> Res {
    match account["protocol"].as_str() {
        Some("imap") => Box::pin(inlark_imap::call(account, credentials, method, params)).await,
        Some("jmap") => Box::pin(inlark_jmap::call(account, credentials, method, params)).await,
        _ => Err("Unknown account protocol.".into()),
    }
}

#[cfg(test)]
mod service_tests;
