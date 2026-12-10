//! Shell entry points are `Composer::new`, `Composer::request_close`, and `DraftList::new`.
//! A compose seed is { mode, accountId, settings, message?, draft? }. Request a safe close
//! before replacing the entity. Back is emitted after the latest local save completes.
//! The shell owns held-send notifications, cancelSend, and sendFinished after leaving this page.
mod document;
mod drafts;
mod recipients;
mod view;
pub use drafts::DraftList;
use recipients::Recipients;

use crate::ui::{Client, ScreenEvent};
use document::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Close,
    Send,
    Delete,
}
const FIELDS: [&str; 5] = ["to", "cc", "bcc", "subject", "body"];
pub struct Composer {
    client: Client,
    settings: Value,
    accounts: Vec<Value>,
    identities: BTreeMap<String, Vec<Value>>,
    draft: Value,
    document: Document,
    fields: Vec<Entity<InputState>>,
    recipients: [Recipients; 3],
    suggesting: Option<usize>,
    suggestion_index: usize,
    release_action: Option<(String, Intent)>,
    link: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    password: Entity<InputState>,
    need_reload: bool,
    unlock_for: Option<String>,
    focus: FocusHandle,
    mode: String,
    seed: Value,
    initialized: bool,
    picker: bool,
    expanded: bool,
    identity_menu: bool,
    show_cc: bool,
    show_quote: bool,
    preview: bool,
    link_selection: Option<std::ops::Range<usize>>,
    protection_menu: bool,
    downgrade: Option<String>,
    discard_prompt: bool,
    revision: u64,
    saved: u64,
    persisted: bool,
    busy: bool,
    intent: Option<Intent>,
    status: String,
    error: String,
    readiness: Value,
    readiness_key: Value,
    vault: Value,
    user_protection: bool,
    pending_forward: Vec<Value>,
    timer: Option<Task<()>>,
    sync_timer: Option<Task<()>>,
    chords: Vec<String>,
    chord_at: Option<std::time::Instant>,
}

impl EventEmitter<ScreenEvent> for Composer {}

impl Composer {
    pub fn new(
        client: Client,
        accounts: Vec<Value>,
        seed: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = s(&seed, "mode").to_owned();
        let recovered = mode == "draft";
        let immediately_editable = recovered || mode == "new";
        let target = s(&seed["message"], "accountId");
        let account = if !target.is_empty() {
            target
        } else {
            seed["accountId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    accounts
                        .iter()
                        .find(|a| a["id"] == seed["settings"]["defaultAccountId"])
                        .map(|a| s(a, "id"))
                })
                .or_else(|| accounts.first().map(|a| s(a, "id")))
                .unwrap_or("")
        };
        let mut draft = if recovered {
            seed.get("draft").unwrap_or(&seed["message"]).clone()
        } else {
            json!({"id":uuid::Uuid::new_v4().to_string(),"accountId":account,"identityId":"","status":"local",
            "to":[],"cc":[],"bcc":[],"subject":"","html":"","text":"","attachments":[],"updatedAt":now()})
        };
        if !recovered && mode == "new" {
            for key in ["to", "cc", "bcc", "subject", "text"] {
                if let Some(value) = seed.get(key) {
                    draft[key] = value.clone()
                }
            }
        }
        let doc = Document::resume(&draft);
        let recipients = std::array::from_fn(|i| Recipients::resume(array(&draft, FIELDS[i])));
        let mut fields = Vec::new();
        let mut subscriptions = Vec::new();
        for (i, key) in FIELDS.iter().enumerate() {
            let value = match *key {
                "to" | "cc" | "bcc" => String::new(),
                "subject" => s(&draft, key).to_owned(),
                _ => doc.editor_text(),
            };
            let field = cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(i == 4)
                    .default_value(value)
                    .placeholder(
                        [
                            if recipients[0].chips.is_empty() {
                                "Name or email address"
                            } else {
                                ""
                            },
                            "",
                            "",
                            "Subject",
                            "Write your message…",
                        ][i],
                    )
            });
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                move |this: &mut Self, field, event, window, cx| {
                    if i < 3 && matches!(event, InputEvent::Blur) && !this.locked() {
                        this.commit_recipient(i, window, cx);
                    }
                    if matches!(event, InputEvent::Change) && !this.locked() {
                        let value = field.read(cx).value().to_string();
                        this.input_changed(i, value, cx);
                    }
                },
            ));
            fields.push(field);
        }
        // The text editor binds Enter and the root binds Tab before key-down handlers.
        let focus = cx.focus_handle();
        let compose_focus = focus.clone();
        let composer = cx.weak_entity();
        subscriptions.push(cx.intercept_keystrokes(move |event, window, cx| {
            if compose_focus.contains_focused(window, cx) {
                let _ = composer.update(cx, |this, cx| this.shortcut(&event.keystroke, window, cx));
            }
        }));
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com"));
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Vault password")
        });
        let source_mode = doc.source.is_some();
        let status = match s(&draft, "status") {
            "uncertain" => "Delivery unconfirmed",
            "sending" => "Sending…",
            "sent" => "Sent",
            "synced" => "All changes saved",
            _ if recovered => "Saved on this device",
            _ => "Not saved",
        }
        .into();
        let mut view = Self {
            client,
            accounts,
            settings: seed["settings"].clone(),
            identities: Default::default(),
            focus,
            show_cc: !array(&draft, "cc").is_empty() || !array(&draft, "bcc").is_empty(),
            user_protection: draft["encryption"].is_string(),
            need_reload: recovered && draft["encryption"] == "encrypt",
            unlock_for: None,
            password,
            error: s(&draft, "error").into(),
            status,
            draft,
            document: doc,
            fields,
            recipients,
            suggesting: None,
            suggestion_index: 0,
            release_action: None,
            link,
            _subscriptions: subscriptions,
            seed,
            mode,
            initialized: immediately_editable,
            picker: false,
            expanded: false,
            identity_menu: false,
            show_quote: false,
            preview: source_mode,
            link_selection: None,
            protection_menu: false,
            downgrade: None,
            discard_prompt: false,
            revision: 0,
            saved: 0,
            persisted: recovered,
            busy: false,
            intent: None,
            readiness: Value::Null,
            readiness_key: Value::Null,
            vault: Value::Null,
            pending_forward: vec![],
            timer: None,
            sync_timer: None,
            chords: vec![],
            chord_at: None,
        };
        let account_ids: Vec<_> = view
            .accounts
            .iter()
            .map(|a| s(a, "id").to_string())
            .collect();
        for id in account_ids {
            view.load_identities(id, window, cx)
        }
        view.load_vault(cx);
        if recovered {
            view.check_readiness(cx)
        } else if view.mode == "new" && view.has_content() {
            view.changed(cx)
        }
        view.focus_initial(window, cx);
        view
    }
    fn focus_initial(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            self.focus.focus(window);
        } else {
            let index = if array(&self.draft, "to").is_empty() {
                0
            } else if s(&self.draft, "subject").is_empty() || self.preview {
                3
            } else {
                4
            };
            self.fields[index].update(cx, |f, cx| f.focus(window, cx));
        }
    }
    fn load_vault(&mut self, cx: &mut Context<Self>) {
        self.client
            .call(cx, "encryptionStatus", json!([]), |this, r, cx| {
                match r {
                    Ok(v) => {
                        if v["vault"] == "unlocked" {
                            this.need_reload = false
                        }
                        this.vault = v
                    }
                    Err(e) if this.draft["encryption"] == "encrypt" => this.error = e,
                    _ => {}
                }
                cx.notify();
            });
    }
    fn load_identities(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.client.call_in(
            window,
            cx,
            "identities",
            json!([id]),
            move |this, r, window, cx| {
                if !this.accounts.iter().any(|a| a["id"] == id.as_str()) {
                    return;
                }
                let list = match r {
                    Ok(v) => v.as_array().cloned().unwrap_or_default(),
                    Err(e) => {
                        if this.draft["accountId"] == id.as_str() {
                            this.error = e
                        }
                        cx.notify();
                        return;
                    }
                };
                this.identities.insert(id.clone(), list.clone());
                if this.draft["accountId"] == id.as_str()
                    && (!this.initialized
                        || (this.mode == "new" && s(&this.draft, "identityId").is_empty()))
                {
                    if list.is_empty() {
                        this.error = "This account has no permitted sending addresses.".into();
                        cx.notify();
                        return;
                    }
                    let msg = &this.seed["message"];
                    let identity = if matches!(this.mode.as_str(), "reply" | "replyAll" | "forward")
                    {
                        if (msg["security"]["encrypted"] == true || msg["encryptionIntent"] == true)
                            && s(&msg["security"], "state") != "decrypted"
                        {
                            this.error = "Unlock the original message before quoting it.".into();
                            cx.notify();
                            return;
                        }
                        seed_reply(&mut this.draft, &mut this.document, &this.mode, msg, &list)
                    } else {
                        list.first().cloned()
                    };
                    if let Some(i) = identity {
                        this.draft["identityId"] = i["id"].clone();
                        this.document.set_signature(&this.settings, &i);
                    }
                    if this.mode == "forward" {
                        this.pending_forward = array(msg, "attachments").to_vec()
                    }
                    this.initialized = true;
                    this.show_cc = !array(&this.draft, "cc").is_empty()
                        || !array(&this.draft, "bcc").is_empty();
                    for (idx, key) in
                        FIELDS
                            .iter()
                            .enumerate()
                            .take(if this.mode == "new" { 0 } else { 4 })
                    {
                        if idx < 3 {
                            this.reset_recipient(idx, window, cx);
                            continue;
                        }
                        let val = s(&this.draft, key).to_owned();
                        this.fields[idx].update(cx, |f, cx| f.set_value(val, window, cx));
                    }
                    if this.mode != "new" {
                        this.focus_initial(window, cx);
                    }
                    if this.has_content() {
                        this.changed(cx)
                    }
                    if !this.pending_forward.is_empty() {
                        this.stage_forward(cx)
                    }
                    this.check_readiness(cx);
                }
                cx.notify();
            },
        )
    }
    pub fn update_accounts(
        &mut self,
        accounts: Vec<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.accounts == accounts {
            return;
        }
        let was_connected = self.connected();
        let refresh: Vec<_> = accounts
            .iter()
            .filter(|a| {
                let previous = self.accounts.iter().find(|old| old["id"] == a["id"]);
                previous.is_none()
                    || (a["status"] == "connected"
                        && previous.is_some_and(|old| old["status"] != "connected"))
            })
            .map(|a| s(a, "id").to_owned())
            .collect();
        self.accounts = accounts;
        self.identities
            .retain(|id, _| self.accounts.iter().any(|a| a["id"] == id.as_str()));
        for id in refresh {
            self.load_identities(id, window, cx);
        }
        if self.connected() && !was_connected {
            self.readiness_key = Value::Null;
            self.check_readiness(cx);
            if self.has_content() {
                self.defer_sync(cx);
            }
        }
        cx.notify();
    }
    fn connected(&self) -> bool {
        account_connected(&self.accounts, &self.draft["accountId"])
    }
    fn locked(&self) -> bool {
        !self.initialized
            || self.intent.is_some()
            || self.picker
            || matches!(s(&self.draft, "status"), "uncertain" | "sending" | "sent")
            || (self.draft["encryption"] == "encrypt" && self.vault["vault"] != "unlocked")
    }
    fn has_content(&self) -> bool {
        self.persisted
            || !self.document.body.text.trim().is_empty()
            || self.document.source.is_some()
            || !self.document.quote.text.is_empty()
            || !s(&self.draft, "subject").trim().is_empty()
            || ["to", "cc", "bcc", "attachments"]
                .iter()
                .any(|key| !array(&self.draft, key).is_empty())
    }
    fn input_changed(&mut self, i: usize, value: String, cx: &mut Context<Self>) {
        let key = FIELDS[i];
        if i < 3 {
            if self.recipients[i].text == value {
                return;
            }
            self.recipients[i].text = value;
            self.suggesting = Some(i);
            self.suggestion_index = 0;
            self.recipient_changed(i, cx);
            return;
        } else if i == 3 {
            if s(&self.draft, key) == value {
                return;
            }
            self.draft[key] = json!(value)
        } else if let Some(html) = &mut self.document.source {
            if *html == value {
                return;
            }
            *html = value
        } else {
            if self.document.body.text == value {
                return;
            }
            self.document.body.edit(value)
        }
        if i == 4 {
            self.document.original = None
        }
        self.changed(cx);
    }
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        self.draft["status"] = json!("local");
        self.draft["updatedAt"] = json!(now());
        if let Some(obj) = self.draft.as_object_mut() {
            obj.remove("error");
            obj.remove("errorKind");
        }
        self.error.clear();
        self.status = if self.has_content() {
            "Saving…"
        } else {
            "Not saved"
        }
        .into();
        let rev = self.revision;
        self.timer = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.revision == rev {
                    this.save(cx);
                    this.check_readiness(cx)
                }
            });
        }));
        self.defer_sync(cx);
        cx.notify();
    }
    fn defer_sync(&mut self, cx: &mut Context<Self>) {
        let rev = self.revision;
        self.sync_timer = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2200))
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.revision == rev {
                    this.sync(cx)
                }
            });
        }));
    }
    fn snapshot(&self) -> Value {
        let mut draft = self.draft.clone();
        let (html, text) = self.document.snapshot();
        draft["html"] = json!(html);
        draft["text"] = json!(text);
        draft
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.initialized {
            return;
        }
        if self.intent != Some(Intent::Delete) && !self.pending_forward.is_empty() {
            if self.intent.take().is_some() {
                self.error =
                    "Retry the forwarded attachments or choose Continue without files.".into();
                cx.notify()
            }
            return;
        }
        if self.intent == Some(Intent::Delete) || self.revision == self.saved || !self.has_content()
        {
            self.finish_intent(cx);
            return;
        }
        let rev = self.revision;
        self.busy = true;
        self.client.call(
            cx,
            "saveDraft",
            json!([self.snapshot()]),
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.saved = rev;
                        this.persisted = true;
                        if rev == this.revision {
                            this.status = "Saved on this device".into()
                        }
                        if this.revision != rev || this.intent.is_some() {
                            this.save(cx)
                        }
                    }
                    Err(e) => {
                        this.error = e;
                        this.status = "Could not save draft".into();
                        this.intent = None;
                    }
                }
                cx.notify();
            },
        );
    }
    fn sync(&mut self, cx: &mut Context<Self>) {
        if self.locked()
            || !self.pending_forward.is_empty()
            || self.draft["errorKind"] == "conflict"
            || !self.connected()
            || !self.has_content()
            || self.draft["identityId"] == ""
        {
            return;
        }
        if self.busy || self.revision != self.saved {
            self.defer_sync(cx);
            return;
        }
        self.busy = true;
        let rev = self.revision;
        self.client.call(
            cx,
            "syncDraft",
            json!([self.snapshot()]),
            move |this, r, cx| {
                this.busy = false;
                match r {
                    Ok(v) => {
                        for key in ["serverId", "serverFingerprint"] {
                            if !v[key].is_null() {
                                this.draft[key] = v[key].clone()
                            }
                        }
                        if this.revision == rev {
                            for key in ["error", "errorKind", "status"] {
                                if let Some(value) = v.get(key) {
                                    this.draft[key] = value.clone()
                                }
                            }
                            this.error = s(&v, "error").to_owned();
                            this.status = if v["status"] == "synced" {
                                "All changes saved"
                            } else {
                                "Saved on this device"
                            }
                            .into();
                        }
                    }
                    Err(e) => {
                        this.error = e;
                        this.status = "Saved locally · sync failed".into()
                    }
                }
                if this.intent.is_some() || rev != this.revision {
                    this.save(cx)
                }
                cx.notify();
            },
        );
    }
    pub fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.intent.is_some() || self.picker {
            return;
        }
        if !self.initialized || matches!(s(&self.draft, "status"), "sent" | "sending" | "uncertain")
        {
            self.exit(cx);
            return;
        }
        self.intent = Some(Intent::Close);
        self.save(cx);
        cx.notify();
    }
    fn exit(&self, cx: &mut Context<Self>) {
        cx.emit(ScreenEvent::Refresh);
        cx.emit(ScreenEvent::Back)
    }
    fn finish_intent(&mut self, cx: &mut Context<Self>) {
        match self.intent {
            None => {}
            Some(Intent::Close) => self.exit(cx),
            Some(Intent::Send) => self.submit(cx),
            Some(Intent::Delete) if !self.persisted => self.exit(cx),
            Some(Intent::Delete) => {
                self.busy = true;
                self.client.call(
                    cx,
                    "deleteDraft",
                    json!([self.draft["id"]]),
                    |this, r, cx| {
                        this.busy = false;
                        this.intent = None;
                        match r {
                            Ok(_) => this.exit(cx),
                            Err(e) => this.error = e,
                        }
                        cx.notify();
                    },
                );
            }
        }
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        let method = if self.settings["undoSendSeconds"].as_u64().unwrap_or(5) > 0 {
            "holdSend"
        } else {
            "send"
        };
        self.busy = true;
        self.status = if method == "holdSend" {
            "Queuing message…"
        } else {
            "Sending…"
        }
        .into();
        self.client
            .call(cx, method, json!([self.snapshot()]), move |this, r, cx| {
                if method == "holdSend" && r.is_ok() {
                    this.exit(cx);
                    return;
                }
                this.delivery_result(r, cx);
            });
    }
    fn delivery_result(&mut self, r: Result<Value, String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.intent = None;
        match r {
            Ok(v) if matches!(s(&v, "status"), "sent" | "partial") => {
                self.draft["status"] = json!("sent");
                cx.emit(ScreenEvent::Notice(s(&v, "message").into()));
                self.exit(cx);
            }
            Ok(v) => {
                self.draft["status"] = json!("uncertain");
                self.status = "Delivery unconfirmed".into();
                self.error = s(&v, "message").into();
            }
            Err(e) => {
                // After a transport error the service journal is authoritative. Re-read it
                // before making a second send available.
                self.error = e;
                self.busy = true;
                self.intent = Some(Intent::Send);
                self.client.call(cx, "drafts", json!([]), |this, r, cx| {
                    this.busy = false;
                    this.intent = None;
                    let saved = r
                        .as_ref()
                        .ok()
                        .and_then(Value::as_array)
                        .and_then(|a| a.iter().find(|v| v["id"] == this.draft["id"]));
                    match saved {
                        Some(d) if d["status"] == "sent" => {
                            cx.emit(ScreenEvent::Notice("Message sent".into()));
                            this.exit(cx)
                        }
                        Some(d) => {
                            this.draft = d.clone();
                            this.status = match s(d, "status") {
                                "uncertain" => "Delivery unconfirmed",
                                "sending" => "Sending…",
                                _ => "Draft preserved",
                            }
                            .into();
                            if !s(d, "error").is_empty() {
                                this.error = s(d, "error").into()
                            }
                        }
                        None => {
                            this.draft["status"] = json!("uncertain");
                            this.status = "Check delivery before sending again".into()
                        }
                    }
                    cx.notify();
                });
            }
        }
        cx.notify();
    }
    fn send(&mut self, cx: &mut Context<Self>) {
        if self.intent.is_some() || self.picker {
            return;
        }
        if self.draft["status"] == "uncertain" {
            self.intent = Some(Intent::Send);
            self.busy = true;
            self.status = "Checking delivery…".into();
            self.client
                .call(cx, "reconcile", json!([self.draft["id"]]), |this, r, cx| {
                    this.delivery_result(r, cx)
                });
            cx.notify();
            return;
        }
        if self.locked() {
            return;
        }
        let recipients = self.emails();
        let sender = self
            .identities
            .get(s(&self.draft, "accountId"))
            .is_some_and(|ids| ids.iter().any(|i| i["id"] == self.draft["identityId"]));
        let problem = if !self.connected() {
            Some("Reconnect this account before sending.")
        } else if !sender {
            Some("Choose an available sending address.")
        } else if !self.pending_forward.is_empty() {
            Some("Finish attaching the forwarded files first.")
        } else if recipients.is_empty() {
            Some("Add a recipient before sending.")
        } else if recipients.iter().any(|email| !valid_email(email)) {
            Some("Check the email addresses in To, Cc and Bcc.")
        } else if self.draft["encryption"] == "sign"
            && (self.vault["vault"] != "unlocked"
                || !array(&self.vault, "identities").iter().any(|i| {
                    i["accountId"] == self.draft["accountId"]
                        && i["identityId"] == self.draft["identityId"]
                        && i["enabled"] == true
                }))
        {
            Some("Unlock the vault and enable signing for this sending address.")
        } else if self.draft["encryption"] == "encrypt"
            && (self.readiness["senderReady"] != true
                || array(&self.readiness, "recipients").len() != recipients.len()
                || array(&self.readiness, "recipients")
                    .iter()
                    .any(|v| v["status"] != "ready"))
        {
            Some("Review the encryption keys for this sender and its recipients.")
        } else {
            None
        };
        if let Some(e) = problem {
            self.error = e.into();
            self.check_readiness(cx);
            cx.notify();
            return;
        }
        self.intent = Some(Intent::Send);
        self.save(cx);
        cx.notify();
    }
    fn emails(&self) -> Vec<String> {
        let mut emails: Vec<_> = ["to", "cc", "bcc"]
            .into_iter()
            .flat_map(|k| array(&self.draft, k))
            .map(|a| s(a, "email").to_lowercase())
            .collect();
        emails.sort();
        emails.dedup();
        emails
    }
    fn check_readiness(&mut self, cx: &mut Context<Self>) {
        let recipients = self.emails();
        if self.draft["identityId"] == "" || recipients.iter().any(|e| !valid_email(e)) {
            return;
        }
        let key = json!([
            self.draft["accountId"],
            self.draft["identityId"],
            recipients
        ]);
        if key == self.readiness_key {
            return;
        }
        self.readiness_key = key.clone();
        self.readiness = Value::Null;
        self.client.call(
            cx,
            "encryptionReadiness",
            key.clone(),
            move |this, r, cx| {
                if this.readiness_key != key {
                    return;
                }
                match r {
                    Ok(v) => {
                        if v["recommend"] == true && !this.user_protection && !this.locked() {
                            this.draft["encryption"] = json!("encrypt");
                            this.draft["earlierPlaintext"] = json!(this.persisted || this.busy);
                            this.changed(cx);
                        }
                        this.readiness = v;
                    }
                    Err(e) if this.draft["encryption"] == "encrypt" => this.error = e,
                    _ => {}
                }
                cx.notify();
            },
        );
    }
    fn set_protection(&mut self, mode: &str, confirmed: bool, cx: &mut Context<Self>) {
        if self.intent.is_some()
            || self.picker
            || !self.initialized
            || matches!(s(&self.draft, "status"), "sending" | "uncertain" | "sent")
        {
            return;
        }
        if self.draft["encryption"] == "encrypt" && self.vault["vault"] != "unlocked" {
            return;
        }
        self.protection_menu = false;
        self.user_protection = true;
        if mode != "none" && self.vault["vault"] != "unlocked" {
            if self.vault["vault"] == "locked" {
                self.unlock_for = Some(mode.to_owned())
            } else {
                self.error = "Set up encryption for this sending address in Settings first.".into()
            }
            cx.notify();
            return;
        }
        if mode != "encrypt"
            && (self.draft["encryption"] == "encrypt" || self.draft["encryptionRequired"] == true)
            && !confirmed
        {
            self.downgrade = Some(mode.into());
            cx.notify();
            return;
        }
        self.draft["earlierPlaintext"] = json!(
            self.draft["earlierPlaintext"] == true
                || (mode == "encrypt" && (self.persisted || self.busy))
        );
        self.draft["downgradeConfirmed"] = json!(confirmed);
        if confirmed {
            self.draft["encryptionRequired"] = json!(true)
        }
        self.draft["encryption"] = json!(mode);
        self.downgrade = None;
        self.changed(cx);
    }
    fn select_identity(&mut self, i: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy
            || self.locked()
            || (self.draft["accountId"] != i["accountId"]
                && (self.draft["serverId"].is_string()
                    || self.draft["replyThreadId"].is_string()
                    || !array(&self.draft, "attachments").is_empty()
                    || !self.pending_forward.is_empty()))
        {
            return;
        }
        self.draft["identityId"] = i["id"].clone();
        self.draft["accountId"] = i["accountId"].clone();
        self.document.set_signature(&self.settings, i);
        if let Some(html) = &self.document.source {
            self.fields[4].update(cx, |field, cx| field.set_value(html.clone(), window, cx))
        }
        self.identity_menu = false;
        self.changed(cx);
        self.check_readiness(cx);
    }
    fn stage_forward(&mut self, cx: &mut Context<Self>) {
        if self.picker || self.pending_forward.is_empty() {
            return;
        }
        self.picker = true;
        self.client.call(
            cx,
            "stageRemoteAttachments",
            json!([
                self.draft["accountId"],
                self.pending_forward,
                self.draft["encryption"] == "encrypt"
            ]),
            |this, r, cx| {
                this.picker = false;
                match r {
                    Ok(v)
                        if v.as_array()
                            .is_some_and(|files| files.len() == this.pending_forward.len()) =>
                    {
                        this.pending_forward.clear();
                        let mut files = v.as_array().cloned().unwrap_or_default();
                        for f in &mut files {
                            if let Some(o) = f.as_object_mut() {
                                o.remove("cid");
                            }
                        }
                        this.add_files(files, cx)
                    }
                    Ok(_) => this.error = "Could not stage all forwarded attachments.".into(),
                    Err(e) => this.error = e,
                }
                cx.notify();
            },
        );
    }
    fn add_files(&mut self, files: Vec<Value>, cx: &mut Context<Self>) {
        if files.is_empty() {
            return;
        }
        if let Some(a) = self.draft["attachments"].as_array_mut() {
            a.extend(files);
            self.changed(cx)
        }
    }
    fn attach(&mut self, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        self.picker = true;
        cx.notify();
        let available = 100usize.saturating_sub(array(&self.draft, "attachments").len());
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn(async move |entity, cx| {
            let paths = picker.await;
            let _ = entity.update(cx, |this, cx| {
                match paths {
                    Ok(Ok(Some(paths))) if paths.len() <= available => {
                        this.stage_files(paths.into_iter(), cx)
                    }
                    Ok(Ok(Some(_))) => {
                        this.picker = false;
                        this.error = "A draft can have up to 100 attachments.".into()
                    }
                    Ok(Ok(None)) => this.picker = false,
                    Ok(Err(e)) => {
                        this.picker = false;
                        this.error = e.to_string()
                    }
                    Err(_) => {
                        this.picker = false;
                        this.error = "The file picker closed.".into()
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    // Read and stage one file at a time. Already staged files stay in the draft if a
    // later file is unreadable, and a multi-selection never holds all file bytes in RAM.
    fn stage_files(
        &mut self,
        mut paths: std::vec::IntoIter<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.next() else {
            self.picker = false;
            cx.notify();
            return;
        };
        let read = cx
            .background_executor()
            .spawn(async move { read_file(path) });
        cx.spawn(async move |entity, cx| {
            let file = read.await;
            let _ = entity.update(cx, |this, cx| match file {
                Ok(file) => {
                    let params = Value::Array(vec![
                        json!(this.draft["encryption"] == "encrypt"),
                        Value::Array(vec![file]),
                    ]);
                    this.client
                        .call(cx, "stageAttachments", params, move |this, r, cx| {
                            match r {
                                Ok(v) if v.as_array().is_some_and(|a| a.len() == 1) => {
                                    this.add_files(v.as_array().cloned().unwrap_or_default(), cx);
                                    this.stage_files(paths, cx)
                                }
                                Ok(_) => {
                                    this.picker = false;
                                    this.error = "The attachment could not be staged.".into()
                                }
                                Err(e) => {
                                    this.error = e;
                                    this.picker = false
                                }
                            }
                            cx.notify();
                        });
                }
                Err(e) => {
                    this.error = e;
                    this.picker = false;
                    cx.notify()
                }
            });
        })
        .detach();
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn read_file(path: std::path::PathBuf) -> Result<Value, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Read;
    let file = std::fs::File::open(&path).map_err(|e| format!("Could not open attachment: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > 100_000_000 {
        return Err("Choose regular files up to 100 MB each.".into());
    }
    let mut bytes = Vec::new();
    file.take(100_000_001)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 100_000_000 {
        return Err("Files over 100 MB cannot be attached.".into());
    }
    let name = path
        .file_name()
        .ok_or("Choose a named file.")?
        .to_string_lossy();
    Ok(
        json!({"name":name,"type":mime_guess::from_path(&path).first_or_octet_stream().to_string(),"data":STANDARD.encode(bytes)}),
    )
}

fn account_connected(accounts: &[Value], sender: &Value) -> bool {
    accounts
        .iter()
        .any(|a| a["id"] == *sender && a["status"] == "connected")
}

#[cfg(test)]
mod tests {
    use super::account_connected;
    use serde_json::json;
    #[test]
    fn send_availability_tracks_the_selected_accounts_connection() {
        let sender = json!("personal");
        let mut accounts = vec![
            json!({"id":"work","status":"connected"}),
            json!({"id":"personal","status":"offline"}),
        ];
        assert!(!account_connected(&accounts, &sender));
        accounts[1]["status"] = json!("connected");
        assert!(account_connected(&accounts, &sender));
        accounts.remove(1);
        assert!(!account_connected(&accounts, &sender));
    }
}
