use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

const MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
const CONFLICT: &str = "This draft changed in another client. Your local copy is safe.";
fn protected(d: &V) -> bool {
    d["encryption"] == "encrypt"
}
pub(super) fn stage_meta(s: &V) -> V {
    fields(s, &["id", "name", "type", "size", "cid"])
}
pub(super) fn draft_fields(input: &V) -> Res {
    let mut d = fields(
        input,
        &[
            "id",
            "accountId",
            "identityId",
            "subject",
            "to",
            "cc",
            "bcc",
            "text",
            "html",
            "attachments",
            "updatedAt",
            "inReplyTo",
            "references",
            "replyThreadId",
            "encryption",
            "encryptionRequired",
            "downgradeConfirmed",
            "earlierPlaintext",
        ],
    );
    for key in ["id", "accountId"] {
        id(&d[key])?;
    }
    if !d["identityId"].is_string() {
        return Err("Missing sending identity.".into());
    }
    if time::OffsetDateTime::parse(id(&d["updatedAt"])?, &Rfc3339).is_err() {
        return Err("Invalid draft edit time.".into());
    }
    for key in ["text", "html", "subject"] {
        let s = d[key].as_str().ok_or("Missing draft content.")?;
        if (key == "subject" && s.len() > 4096) || s.len() > 5_000_000 {
            return Err("Draft content is too large.".into());
        }
    }
    for k in ["to", "cc", "bcc"] {
        let xs = array(&d[k])?;
        if xs.len() > 200 {
            return Err("Too many recipients.".into());
        }
        let mut clean = vec![];
        for x in xs {
            if !x["email"].is_string() || !x["name"].is_string() {
                return Err("Invalid draft address.".into());
            }
            clean.push(fields(x, &["name", "email"]));
        }
        d[k] = json!(clean);
    }
    if array(&d["attachments"])?.len() > 100 {
        return Err("Too many attachments.".into());
    }
    if !d["encryption"].is_null()
        && !matches!(d["encryption"].as_str(), Some("none" | "sign" | "encrypt"))
    {
        return Err("Unknown protection setting.".into());
    }
    Ok(d)
}
pub(super) fn valid_send(d: &V) -> Res<()> {
    let mut count = 0;
    for k in ["to", "cc", "bcc"] {
        for a in array(&d[k])? {
            if !accounts::email_ok(id(&a["email"])?)
                || a["name"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .any(char::is_control)
            {
                return Err("Enter a valid recipient before sending.".into());
            }
            count += 1;
        }
    }
    if count == 0 || d["subject"].as_str().unwrap_or("").contains(['\r', '\n']) {
        return Err("Add recipients and use a single-line subject.".into());
    }
    Ok(())
}
pub(super) fn locked_state(j: &V) -> bool {
    matches!(
        j["state"].as_str(),
        Some("held" | "preparing" | "submitting" | "uncertain" | "partial" | "sent")
    )
}
impl Core {
    pub(super) async fn draft_command(&self, method: &str, p: &V) -> Res {
        match method {
            "drafts" => {
                let mut out = vec![];
                for row in self.store.list("draft", None)? {
                    let mut d = self.visible_draft(&row).await?;
                    if let Some((_, j)) = self.store.find("journal", id(&row["id"])?)? {
                        match j["state"].as_str() {
                            Some("held" | "preparing" | "submitting") => {
                                d["status"] = json!("sending")
                            }
                            Some("uncertain") => d["status"] = json!("uncertain"),
                            Some("partial") => d["status"] = json!("sent"),
                            Some("sent") => continue,
                            Some("rejected") if j["error"].is_string() => {
                                d["status"] = json!("error");
                                merge(&mut d, fields(&j, &["error", "errorKind"]));
                            }
                            _ => (),
                        }
                    }
                    out.push(d);
                }
                out.sort_by(|a, b| b["updatedAt"].as_str().cmp(&a["updatedAt"].as_str()));
                Ok(json!(out))
            }
            "saveDraft" => self.save_draft(&p[0], false).await,
            "syncDraft" => self.sync_draft(&p[0]).await,
            "resumeDraft" => self.resume(id(&p[0])?, id(&p[1])?).await,
            "deleteDraft" => self.delete_draft(id(&p[0])?).await,
            "deleteServerDraft" => {
                let aid = id(&p[0])?;
                let mid = id(&p[1])?;
                self.account(aid)?;
                for d in self.store.list("draft", Some(aid))? {
                    if d["serverId"] == mid {
                        return self.delete_draft(id(&d["id"])?).await;
                    }
                }
                self.delete_remote(aid, mid, None).await?;
                Ok(V::Null)
            }
            "stageAttachments" => self.stage_files("", &p[1], p[0] == true).await,
            "stageRemoteAttachments" => self.stage_remote(id(&p[0])?, &p[1], p[2] == true).await,
            _ => self.outbox_command(method, p).await,
        }
    }
    async fn stage_files(&self, aid: &str, items: &V, seal: bool) -> Res {
        let mut stored = vec![];
        for file in array(items)? {
            let data = file["data"]
                .as_str()
                .filter(|s| s.len() <= 133_333_336)
                .ok_or("Attachment must be smaller than 100 MB.")?;
            let bytes = STANDARD
                .decode(data)
                .map_err(|_| "Invalid attachment bytes.")?;
            if bytes.len() > 100_000_000 {
                return Err("Files over 100 MB cannot be attached.".into());
            }
            let name = id(&file["name"])?;
            if name.contains(['/', '\\']) || name == "." || name == ".." {
                return Err("Invalid attachment name.".into());
            }
            let mut item = json!({"id":uid(),"name":name,"type":file["type"].as_str().unwrap_or("application/octet-stream"),"size":bytes.len(),"data":data});
            if let Some(cid) = file["cid"].as_str() {
                item["cid"] = json!(cid);
            }
            let meta = stage_meta(&item);
            if seal {
                item = self.seal_stage(&item).await?;
            }
            stored.push((meta, item));
        }
        self.store.atomic(|| {
            for (meta, item) in &stored {
                self.store.put("stage", aid, id(&meta["id"])?, item)?;
                self.staged.lock().insert(id(&meta["id"])?.into());
            }
            Ok(())
        })?;
        Ok(json!(
            stored.into_iter().map(|(m, _)| m).collect::<Vec<_>>()
        ))
    }
    async fn stage_remote(&self, aid: &str, items: &V, seal: bool) -> Res {
        self.account(aid)?;
        let mut files = vec![];
        for a in array(items)? {
            let mut f = fields(a, &["name", "type", "cid"]);
            f["data"] = self.attachment(aid, a, false).await?;
            files.push(f);
        }
        self.stage_files(aid, &json!(files), seal).await
    }
    pub(super) async fn encrypt_value(&self, v: &V) -> Res {
        self.security("sealAttachment", &json!([STANDARD.encode(v.to_string())]))
            .await
    }
    pub(super) async fn decrypt_value(&self, v: &V) -> Res {
        let data = self.security("openAttachment", &json!([v])).await?;
        let bytes = STANDARD
            .decode(data.as_str().ok_or("Could not unlock protected data.")?)
            .map_err(|_| "Invalid protected data.")?;
        serde_json::from_slice(&bytes).map_err(|_| "Invalid protected data.".into())
    }
    async fn seal_stage(&self, s: &V) -> Res {
        Ok(json!({"id":s["id"],"sealed":self.encrypt_value(s).await?}))
    }
    async fn stage(&self, aid: &str, k: &str) -> Res<(String, V, V)> {
        let (owner, row) = self
            .store
            .find("stage", k)?
            .ok_or("This attachment is no longer staged.")?;
        if !owner.is_empty() && owner != aid {
            return Err("The attachment belongs to another account.".into());
        }
        let data = if row["sealed"].is_null() {
            row.clone()
        } else {
            self.decrypt_value(&row["sealed"]).await?
        };
        Ok((owner, row, data))
    }
    pub(super) async fn visible_draft(&self, row: &V) -> Res {
        match self.unpack_draft(row).await {
            Err(_) if !row["sealed"].is_null() || row["legacyLocked"] == true => {
                let mut stub = row.clone();
                remove(&mut stub, "sealed");
                remove(&mut stub, "stageIds");
                stub["error"] = json!("Unlock the encryption vault to resume this draft.");
                Ok(stub)
            }
            result => result,
        }
    }
    pub(super) async fn unpack_draft(&self, row: &V) -> Res {
        if row["legacyLocked"] == true {
            return Err("Unlock the earlier encryption vault before editing this draft.".into());
        }
        if row["sealed"].is_null() {
            return Ok(row.clone());
        }
        let mut d = self.security("openDraft", &json!([row["sealed"]])).await?;
        if d["id"] != row["id"] || d["accountId"] != row["accountId"] {
            return Err("Protected draft identifier mismatch.".into());
        }
        d["status"] = row["status"].clone();
        Ok(d)
    }
    pub(super) async fn draft(&self, key: &str) -> Res {
        let (owner, row) = self
            .store
            .find("draft", key)?
            .ok_or("Draft no longer exists.")?;
        self.account(&owner)?;
        self.unpack_draft(&row).await
    }
    pub(super) async fn pack_draft(&self, d: &V) -> Res {
        if !protected(d) {
            return Ok(d.clone());
        }
        let sealed = self.security("sealDraft", &json!([d])).await?;
        let mut stub = fields(
            d,
            &[
                "id",
                "accountId",
                "identityId",
                "updatedAt",
                "encryption",
                "encryptionRequired",
                "status",
                "serverId",
            ],
        );
        merge(
            &mut stub,
            json!({"subject":"","text":"","html":"","to":[],"cc":[],"bcc":[],"attachments":[],"stageIds":array(&d["attachments"])?.iter().map(|a|&a["id"]).collect::<Vec<_>>(),"sealed":sealed}),
        );
        Ok(stub)
    }
    pub(super) async fn save_draft(&self, input: &V, trust_server: bool) -> Res {
        let mut d = draft_fields(input)?;
        let aid = id(&d["accountId"])?.to_owned();
        let key = id(&d["id"])?.to_owned();
        self.account(&aid)?;
        if let Some((owner, j)) = self.store.find("journal", &key)? {
            if owner != aid || locked_state(&j) {
                return Err(
                    "This draft is already queued or submitted. Check its delivery status.".into(),
                );
            }
        }
        let old = self.store.find("draft", &key)?;
        let transfer = old
            .as_ref()
            .and_then(|(owner, _)| (owner != &aid).then(|| owner.clone()));
        if let Some(owner) = &transfer {
            self.account(owner)?;
            let original = &old.as_ref().unwrap().1;
            let source_bound = |v: &V| {
                ["serverId", "serverFingerprint", "replyThreadId", "sealed"]
                    .iter()
                    .any(|k| !v[k].is_null())
                    || ["inReplyTo", "references", "attachments"]
                        .iter()
                        .any(|k| v[k].as_array().is_some_and(|a| !a.is_empty()))
                    || v["encryptionRequired"] == true
                    || protected(v)
            };
            if source_bound(original)
                || source_bound(input)
                || self.store.find("journal", &key)?.is_some()
            {
                return Err("This draft belongs to another account.".into());
            }
            self.identity(&aid, id(&d["identityId"])?).await?;
        }
        let old = match old {
            Some((_, r)) => Some(self.unpack_draft(&r).await?),
            None => None,
        };
        if let Some(old) = &old {
            let date =
                |v: &V| OffsetDateTime::parse(v["updatedAt"].as_str().unwrap_or(""), &Rfc3339).ok();
            if date(old) > date(&d) {
                return Ok(old.clone());
            }
            if !protected(&d)
                && (protected(old) || old["encryptionRequired"] == true)
                && d["downgradeConfirmed"] != true
            {
                return Err("Confirm removing encryption before saving this draft.".into());
            }
            if !(old["errorKind"] == "conflict" && input["serverId"].is_null()) {
                merge(&mut d, fields(old, &["serverId", "serverFingerprint"]));
            }
        }
        if protected(&d)
            && old
                .as_ref()
                .is_some_and(|o| !protected(o) || o["earlierPlaintext"] == true)
        {
            d["earlierPlaintext"] = json!(true);
        }
        if d["encryptionRequired"] == true && !protected(&d) && d["downgradeConfirmed"] != true {
            return Err("Confirm removing encryption before saving this draft.".into());
        }
        if trust_server {
            merge(&mut d, fields(input, &["serverId", "serverFingerprint"]));
        }
        let mut stages = vec![];
        let mut metas = vec![];
        for a in array(&d["attachments"])? {
            let k = id(&a["id"])?;
            let (owner, row, data) = self.stage(&aid, k).await?;
            let sealed = protected(&d) && row["sealed"].is_null();
            if owner.is_empty() || sealed {
                let ready = if sealed {
                    self.seal_stage(&data).await?
                } else {
                    row
                };
                stages.push((owner, k.to_owned(), ready));
            }
            metas.push(stage_meta(&data));
        }
        d["attachments"] = json!(metas);
        d["status"] = json!(if trust_server { "synced" } else { "local" });
        let row = self.pack_draft(&d).await?;
        self.store.atomic(|| {
            self.account(&aid)?;
            if let Some(from) = transfer {
                self.store.remove("draft", &from, &key)?;
            }
            for (from, k, record) in stages {
                if from != aid {
                    self.store.remove("stage", &from, &k)?;
                }
                self.store.put("stage", &aid, &k, &record)?;
            }
            self.store.put("draft", &aid, &key, &row)?;
            if self
                .store
                .get("journal", &aid, &key)?
                .is_some_and(|j| j["state"] == "rejected")
            {
                self.store.remove("journal", &aid, &key)?;
            }
            for meta in array(&d["attachments"])? {
                self.staged.lock().remove(id(&meta["id"])?);
            }
            if old
                .as_ref()
                .is_some_and(|v| v["attachments"] != d["attachments"])
            {
                self.gc_stages(&aid)?;
            }
            Ok(())
        })?;
        Ok(d)
    }
    pub(super) async fn remote_draft(&self, aid: &str, mid: &str) -> Res<(V, V, String)> {
        let (ms, state) = self.metadata(aid, "messages", json!([[mid], true])).await?;
        let m = array(&ms)?
            .iter()
            .find(|m| m["id"] == mid && m["keywords"]["$draft"] == true)
            .ok_or(CONFLICT)?;
        let fp = if let Some(rev) = m["protectedRevision"].as_str() {
            rev.to_owned()
        } else {
            format!(
                "{:x}",
                Sha256::digest(
                    fields(
                        m,
                        &[
                            "subject",
                            "from",
                            "to",
                            "cc",
                            "bcc",
                            "html",
                            "text",
                            "attachments",
                            "messageId"
                        ]
                    )
                    .to_string()
                    .as_bytes()
                )
            )
        };
        Ok((m.clone(), state, fp))
    }
    pub(super) async fn check_revision(&self, d: &V) -> Res<()> {
        if let Some(mid) = d["serverId"].as_str() {
            let aid = id(&d["accountId"])?;
            let (m, _, fp) = self.remote_draft(aid, mid).await?;
            let raw = self.provider(aid, "rawMessage", json!([mid, MAX_SOURCE_BYTES]));
            if !revision_matches(&m, &fp, d["serverFingerprint"].as_str(), protected(d), raw)
                .await?
            {
                return Err(CONFLICT.into());
            }
        }
        Ok(())
    }
    pub(super) async fn outgoing_draft(
        &self,
        d: &V,
        message_id: &str,
        server_draft: bool,
    ) -> Res<(V, V)> {
        let aid = id(&d["accountId"])?;
        let identity_id = id(&d["identityId"])?;
        if !server_draft {
            legacy::require_sending_identity(&self.store, aid, identity_id)?;
        }
        let identity = self.identity(aid, identity_id).await?;
        let mut attachments = vec![];
        for a in array(&d["attachments"])? {
            let (_, _, data) = self.stage(aid, id(&a["id"])?).await?;
            attachments.push(data);
        }
        let mut needs_crypto = protected(d);
        if !server_draft {
            let status = self.security("encryptionStatus", &json!([])).await?;
            let enabled =
                self.store.get("identityProtection", aid, identity_id)? == Some(V::Bool(true));
            if enabled && status["vault"] != "unlocked" {
                return Err(
                    "Unlock the encryption vault to send with this identity's protection settings."
                        .into(),
                );
            }
            needs_crypto |= d["encryption"] == "sign" || enabled;
        }
        if needs_crypto {
            let mime = self
                .security(
                    "composeMessage",
                    &json!([d, identity, message_id, attachments, server_draft]),
                )
                .await?;
            if mime.as_str().is_none_or(str::is_empty) {
                return Err("Could not protect this message.".into());
            }
            let mut provider_draft = d.clone();
            // The protected message's body and attachments must only travel inside the MIME.
            for k in ["text", "html"] {
                provider_draft[k] = json!("");
            }
            provider_draft["attachments"] = json!([]);
            return Ok((provider_draft, mime));
        }
        let mut ready = d.clone();
        if self.account(aid)?["protocol"] == "jmap" {
            for a in &mut attachments {
                a["blobId"] = self
                    .provider(aid, "upload", json!([a["data"], a["type"]]))
                    .await?;
                remove(a, "data");
            }
        }
        ready["attachments"] = json!(attachments);
        Ok((ready, V::Null))
    }
    /// Reconnect may sync local edits and file proven deliveries. It cannot transmit a queued message.
    pub(super) async fn retry_pending(&self, aid: &str) -> Res<()> {
        for j in self.store.list("journal", Some(aid))? {
            if j["sentCopy"] != "pending"
                || !matches!(j["state"].as_str(), Some("sent" | "partial"))
            {
                continue;
            }
            let key = id(&j["draftId"])?;
            if let Ok(_lock) = self.gate("draft", key).try_lock_owned() {
                let _lease = self.account_lease(aid).await?;
                let _ = self.outbox_command("retrySentCopy", &json!([key])).await;
            }
        }
        let cutoff = OffsetDateTime::now_utc() - time::Duration::seconds(3);
        for row in self
            .store
            .list("draft", Some(aid))?
            .into_iter()
            .filter(|row| {
                row["status"] == "local"
                    && row["identityId"].as_str().is_some_and(|s| !s.is_empty())
                    && row["updatedAt"]
                        .as_str()
                        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
                        .is_some_and(|t| t < cutoff)
            })
            .take(20)
        {
            let key = id(&row["id"])?;
            if let Ok(_lock) = self.gate("draft", key).try_lock_owned() {
                let _lease = self.account_lease(aid).await?;
                if let Ok(d) = self.draft(key).await
                    && d["updatedAt"] == row["updatedAt"]
                {
                    let _ = self.sync_draft(&d).await;
                }
            }
        }
        Ok(())
    }
    async fn sync_draft(&self, input: &V) -> Res {
        let mut d = self.save_draft(input, false).await?;
        let aid = id(&d["accountId"])?.to_owned();
        let key = id(&d["id"])?.to_owned();
        let original = d.clone();
        let result = async {
            self.check_revision(&d).await?;
            let msg_id = format!("{}@inlark.local", uid());
            let (ready, mime) = self.outgoing_draft(&d, &msg_id, true).await?;
            let server = self
                .provider(&aid, "createDraft", json!([ready, msg_id, mime]))
                .await?;
            let mid = id(&server)?.to_owned();
            // Record the new server link before the verification read or removal of the old copy.
            d["serverId"] = json!(mid);
            remove(&mut d, "serverFingerprint");
            self.store
                .put("draft", &aid, &key, &self.pack_draft(&d).await?)?;
            let (_, _, fp) = self.remote_draft(&aid, &mid).await?;
            d["serverFingerprint"] = json!(fp);
            d["status"] = json!("synced");
            self.store
                .put("draft", &aid, &key, &self.pack_draft(&d).await?)?;
            if let Some(old) = original["serverId"].as_str().filter(|s| *s != mid) {
                self.delete_remote(&aid, old, original["serverFingerprint"].as_str())
                    .await?;
            }
            Ok::<_, String>(())
        }
        .await;
        if let Err(e) = result {
            d["status"] = json!("error");
            d["errorKind"] = json!(if e == CONFLICT {
                "conflict"
            } else {
                "connection"
            });
            d["error"] = json!(if e == CONFLICT {
                CONFLICT
            } else {
                "The server could not save this draft. Your local copy is safe."
            });
            self.store
                .put("draft", &aid, &key, &self.pack_draft(&d).await?)?;
        }
        self.event(json!({"type":"changed","accountId":aid}));
        Ok(d)
    }
    async fn resume(&self, aid: &str, mid: &str) -> Res {
        self.account(aid)?;
        for row in self.store.list("draft", Some(aid))? {
            if row["serverId"] == mid {
                return self.unpack_draft(&row).await;
            }
        }
        let (m, _, fp) = self.remote_draft(aid, mid).await?;
        let message = self.read_message(aid, &m).await?;
        if matches!(
            message["security"]["state"].as_str(),
            Some("locked" | "missingKey" | "integrityFailure")
        ) {
            return Err("Unlock and verify this draft before editing it.".into());
        }
        let identities = self.cached_read(aid, "identities", json!([]), "").await?;
        let xs = array(&identities)?;
        let identity = xs
            .iter()
            .find(|i| i["email"] == message["from"][0]["email"])
            .or(xs.first())
            .ok_or("No sending identity.")?;
        let encrypted = message["security"]["encrypted"] == true;
        let mut d = fields(
            &message,
            &["subject", "to", "cc", "bcc", "inReplyTo", "references"],
        );
        let items = message
            .get("attachments")
            .filter(|v| v.is_array())
            .cloned()
            .unwrap_or(json!([]));
        merge(
            &mut d,
            json!({"id":uid(),"accountId":aid,"identityId":identity["id"],"attachments":self.stage_remote(aid,&items,encrypted).await?,"serverId":mid,"serverFingerprint":fp,"text":message["text"].as_str().unwrap_or(""),"html":message["html"].as_str().unwrap_or(""),"updatedAt":now(),"encryption":if encrypted{"encrypt"}else{"none"},"encryptionRequired":encrypted}),
        );
        self.save_draft(&d, true).await
    }
    pub(super) async fn delete_remote(
        &self,
        aid: &str,
        mid: &str,
        expected: Option<&str>,
    ) -> Res<()> {
        let (m, state, fp) = self.remote_draft(aid, mid).await?;
        let raw = self.provider(aid, "rawMessage", json!([mid, MAX_SOURCE_BYTES]));
        if expected.is_some() && !revision_matches(&m, &fp, expected, false, raw).await? {
            return Err(CONFLICT.into());
        }
        let report = self
            .provider(aid, "update", json!([{}, [mid], state]))
            .await?;
        if !array(&report["failures"])?.is_empty()
            || !array(&report["updated"])?.iter().any(|x| x == mid)
        {
            return Err("The server draft could not be removed.".into());
        }
        Ok(())
    }
    pub(super) fn gc_stages(&self, aid: &str) -> Res<()> {
        self.store
            .collect_stages(Some(aid), false, &self.staged.lock())
    }
    async fn delete_draft(&self, key: &str) -> Res {
        if self.store.find("draft", key)?.is_none() {
            return Ok(V::Null);
        }
        let d = self.draft(key).await?;
        let aid = id(&d["accountId"])?;
        if self
            .store
            .find("journal", key)?
            .is_some_and(|(_, j)| locked_state(&j))
        {
            return Err("Check this draft's delivery status first.".into());
        }
        if let Some(mid) = d["serverId"].as_str() {
            self.delete_remote(aid, mid, Some(id(&d["serverFingerprint"])?))
                .await?;
        }
        self.store.atomic(|| {
            self.store.remove("draft", aid, key)?;
            self.store.remove("journal", aid, key)?;
            self.gc_stages(aid)
        })?;
        self.event(json!({"type":"changed","accountId":aid}));
        Ok(V::Null)
    }
}

pub(super) async fn revision_matches(
    message: &V,
    current: &str,
    expected: Option<&str>,
    encrypted: bool,
    raw: impl std::future::Future<Output = Res>,
) -> Res<bool> {
    let Some(expected) = expected else {
        return Ok(false);
    };
    if current == expected {
        return Ok(true);
    }
    let encrypted = encrypted
        || message["security"]["encrypted"] == true
        || message["encryptionIntent"] == true
        || message["protectedRevision"].is_string()
        || message["protectedPreview"] == true;
    if encrypted && expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        // Electron persisted a ciphertext digest. JMAP names the same immutable MIME by blob ID.
        let raw = raw.await?;
        let source = raw
            .as_str()
            .filter(|s| s.len() <= MAX_SOURCE_BYTES.div_ceil(3) * 4)
            .ok_or("Protected source exceeds the size limit.")?;
        let bytes = STANDARD
            .decode(source)
            .map_err(|_| "Invalid protected message source.")?;
        if bytes.len() > MAX_SOURCE_BYTES {
            return Err("Protected source exceeds the size limit.".into());
        }
        return Ok(format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(expected));
    }
    let Ok(old) = serde_json::from_str::<V>(expected) else {
        return Ok(false);
    };
    let blobs = message["attachments"]
        .as_array()
        .map(|xs| xs.iter().map(|a| &a["blobId"]).collect::<Vec<_>>());
    Ok(old
        == json!([
            message["subject"],
            message["to"],
            message["cc"],
            message["bcc"],
            message["html"],
            message["text"],
            blobs
        ]))
}
