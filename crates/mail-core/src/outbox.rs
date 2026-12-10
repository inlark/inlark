use super::drafts::{locked_state, valid_send};
use super::*;
use std::collections::BTreeSet;
use std::time::Duration;

fn result(j: &V) -> V {
    let state = j["state"].as_str().unwrap_or("uncertain");
    let pending = matches!(
        j["sentCopy"].as_str(),
        Some("pending" | "appending" | "failed" | "uncertain")
    );
    match state {
        "sent" | "partial" => {
            let mut r = json!({"status":state,"message":if state=="partial"{"The server accepted only some recipients."}else if pending{"Message sent. Sent copy pending."}else{"Message sent."},"sentCopy":if pending{"pending"}else{"filed"}});
            if state == "partial" {
                r["rejected"] = j["rejected"].clone();
            }
            r
        }
        _ => {
            json!({"status":"uncertain","message":"Delivery is unconfirmed. Check the Sent folder before sending a replacement."})
        }
    }
}
impl Core {
    fn journal(&self, key: &str) -> Res {
        let (owner, j) = self
            .store
            .find("journal", key)?
            .ok_or("Submission no longer exists.")?;
        self.account(&owner)?;
        Ok(j)
    }
    fn put_journal(&self, j: &V) -> Res<()> {
        self.store
            .put("journal", id(&j["accountId"])?, id(&j["draftId"])?, j)
    }
    fn notices(&self) -> Res {
        let mut out = vec![];
        for j in self.store.list("journal", None)? {
            if j["dismissed"] == true {
                continue;
            }
            if matches!(
                j["state"].as_str(),
                Some("unsent" | "partial" | "uncertain")
            ) || (j["state"] == "sent"
                && matches!(
                    j["sentCopy"].as_str(),
                    Some("failed" | "uncertain" | "pending" | "appending")
                ))
            {
                let mut summary = fields(
                    &j,
                    &[
                        "draftId",
                        "accountId",
                        "at",
                        "subject",
                        "state",
                        "sentCopy",
                        "rejected",
                        "error",
                    ],
                );
                if matches!(summary["sentCopy"].as_str(), Some("filed" | "server")) {
                    remove(&mut summary, "sentCopy");
                }
                if summary["sentCopy"] == "appending" {
                    summary["sentCopy"] = json!("pending");
                }
                out.push(summary);
            }
        }
        out.sort_by(|a, b| b["at"].as_str().cmp(&a["at"].as_str()));
        Ok(json!(out))
    }
    fn held_list(&self) -> Res {
        Ok(json!(
            self.store
                .list("journal", None)?
                .iter()
                .filter(|j| j["state"] == "held")
                .map(|j| fields(j, &["draftId", "accountId", "subject", "sendAt"]))
                .collect::<Vec<_>>()
        ))
    }
    fn notify_outbox(&self) -> Res<()> {
        self.event(json!({"type":"held","held":self.held_list()?}));
        self.event(json!({"type":"submissions","submissions":self.notices()?}));
        Ok(())
    }
    pub(super) fn recover_startup(&self) -> Res<()> {
        self.store.atomic(|| {
            for mut j in self.store.list("journal", None)? {
                match j["state"].as_str() {
                    Some("held" | "preparing") => {
                        j["state"] = json!("unsent");
                        j["error"] = json!("inlark closed before this message was sent.");
                    }
                    Some("submitting") => {
                        j["state"] = json!("uncertain");
                    }
                    _ => {}
                }
                if j["sentCopy"] == "appending" {
                    j["sentCopy"] = json!("uncertain");
                }
                self.put_journal(&j)?;
            }
            self.store.collect_stages(None, true, &Default::default())?;
            for mut a in self.accounts()? {
                a["status"] = json!(if a["sessionOnly"] == true
                    || self.connection(id(&a["connectionId"])?)?["legacyNeedsLogin"] == true
                {
                    "authentication"
                } else {
                    "offline"
                });
                self.store
                    .put("account", id(&a["id"])?, id(&a["id"])?, &a)?;
            }
            Ok(())
        })
    }
    pub(super) async fn hold(&self, input: &V) -> Res<(V, Duration, String)> {
        valid_send(input)?;
        let d = self.save_draft(input, false).await?;
        valid_send(&d)?;
        let seconds = self.settings()?["undoSendSeconds"].as_u64().unwrap_or(5);
        let token = uid();
        let subject = if d["encryption"] == "encrypt" {
            json!("")
        } else {
            d["subject"].clone()
        };
        let mut j = json!({"draftId":d["id"],"accountId":d["accountId"],"subject":subject,"state":"held","token":token,"at":now()});
        j["sendAt"] = json!(timestamp(
            OffsetDateTime::now_utc() + time::Duration::seconds(seconds as i64)
        ));
        self.put_journal(&j)?;
        self.notify_outbox()?;
        Ok((
            fields(&j, &["draftId", "accountId", "subject", "sendAt"]),
            Duration::from_secs(seconds),
            token,
        ))
    }
    pub(super) async fn send_held(&self, key: &str) -> Res {
        let mut j = self.journal(key)?;
        if j["state"] != "held" {
            return Err("The undo window has ended.".into());
        }
        let sent = async {
            let d = self.draft(key).await?;
            self.deliver(d).await
        }
        .await;
        let mut event = fields(&j, &["draftId", "accountId", "subject"]);
        event["type"] = json!("sendFinished");
        match sent {
            Ok(r) => event["result"] = r,
            Err(e) => {
                if self.journal(key)?["state"] == "held" {
                    j["state"] = json!("unsent");
                    self.put_journal(&j)?;
                }
                event["error"] = json!(e);
            }
        }
        self.notify_outbox()?;
        self.event(event);
        Ok(V::Null)
    }
    pub(super) async fn outbox_command(&self, method: &str, p: &V) -> Res {
        if method == "send" {
            let d = &p[0];
            let aid = id(&d["accountId"])?;
            let key = id(&d["id"])?;
            self.account(aid)?;
            if let Some((owner, j)) = self.store.find("journal", key)? {
                if owner != aid {
                    return Err("This draft belongs to another account.".into());
                }
                if locked_state(&j) {
                    return match j["state"].as_str() {
                        Some("sent" | "partial" | "uncertain") => Ok(result(&j)),
                        _ => Err("This message is already queued.".into()),
                    };
                }
            }
            valid_send(d)?;
            let saved = self.save_draft(d, false).await?;
            return self.deliver(saved).await;
        }
        if method == "heldSends" {
            return self.held_list();
        }
        if method == "submissions" {
            return self.notices();
        }
        let key = id(&p[0])?;
        let mut j = self.journal(key)?;
        let aid = id(&j["accountId"])?.to_owned();
        match method {
            "sendNow" => self.send_held(key).await,
            "cancelSend" => {
                if j["state"] != "held" {
                    return Err("The undo window has ended.".into());
                }
                self.store.remove("journal", &aid, key)?;
                self.notify_outbox()?;
                let row = self
                    .store
                    .get("draft", &aid, key)?
                    .ok_or("Draft no longer exists.")?;
                self.visible_draft(&row).await
            }
            "reconcile" => {
                if j["state"] == "uncertain" {
                    let outgoing = self.recovery_message(&j).await?;
                    if self
                        .provider(&aid, "submissionExists", json!([outgoing]))
                        .await?
                        == true
                    {
                        j["state"] = json!("sent");
                        self.store.atomic(|| {
                            self.put_journal(&j)?;
                            self.store.remove("draft", &aid, key)?;
                            if !matches!(
                                j["sentCopy"].as_str(),
                                Some("pending" | "failed" | "uncertain")
                            ) {
                                self.store.remove("outgoing", &aid, key)?;
                            }
                            self.gc_stages(&aid)
                        })?;
                    }
                }
                if !matches!(j["state"].as_str(), Some("sent" | "partial" | "uncertain")) {
                    return Err("This message has not been submitted.".into());
                }
                self.notify_outbox()?;
                Ok(result(&j))
            }
            "retrySentCopy" => {
                if !matches!(j["state"].as_str(), Some("sent" | "partial")) {
                    return Err("Delivery must be confirmed before filing a copy.".into());
                }
                if matches!(
                    j["sentCopy"].as_str(),
                    Some("pending" | "failed" | "uncertain")
                ) {
                    let outgoing = self.recovery_message(&j).await?;
                    self.file_sent(&mut j, &outgoing).await?;
                }
                self.notify_outbox()?;
                Ok(result(&j))
            }
            "recoverRejected" | "replaceUncertain" => {
                let refused = method == "recoverRejected";
                if j["dismissed"] == true
                    || j["state"] != if refused { "partial" } else { "uncertain" }
                {
                    return Err("No matching delivery to recover.".into());
                }
                let mut d = self.draft(key).await?;
                if refused {
                    let rejected: BTreeSet<_> = array(&j["rejected"])?
                        .iter()
                        .filter_map(|r| r["email"].as_str().map(str::to_ascii_lowercase))
                        .collect();
                    for k in ["to", "cc", "bcc"] {
                        d[k] = json!(
                            array(&d[k])?
                                .iter()
                                .filter(|a| a["email"]
                                    .as_str()
                                    .is_some_and(|s| rejected.contains(&s.to_ascii_lowercase())))
                                .collect::<Vec<_>>()
                        );
                    }
                    valid_send(&d)?;
                }
                for k in ["serverId", "serverFingerprint", "error", "errorKind"] {
                    remove(&mut d, k);
                }
                d["id"] = json!(uid());
                d["updatedAt"] = json!(now());
                d["status"] = json!("local");
                let row = self.pack_draft(&d).await?;
                self.store.atomic(|| {
                    self.store.put("draft", &aid, id(&d["id"])?, &row)?;
                    if refused {
                        if matches!(
                            j["sentCopy"].as_str(),
                            Some("pending" | "failed" | "uncertain")
                        ) {
                            j["state"] = json!("sent");
                            remove(&mut j, "rejected");
                        } else {
                            j["dismissed"] = json!(true);
                            self.store.remove("outgoing", &aid, key)?;
                        }
                        self.put_journal(&j)?;
                        self.store.remove("draft", &aid, key)?;
                    }
                    Ok(())
                })?;
                self.notify_outbox()?;
                Ok(d)
            }
            "dismissSubmission" => {
                if !matches!(
                    j["state"].as_str(),
                    Some("partial" | "uncertain" | "sent" | "unsent" | "rejected")
                ) {
                    return Err("This message is still being sent.".into());
                }
                self.store.atomic(|| {
                    if matches!(j["state"].as_str(), Some("unsent" | "rejected")) {
                        return self.store.remove("journal", &aid, key);
                    }
                    j["dismissed"] = json!(true);
                    self.store.remove("outgoing", &aid, key)?;
                    for f in ["outgoing", "sealedOutgoing", "rejected"] {
                        remove(&mut j, f);
                    }
                    self.put_journal(&j)?;
                    self.store.remove("draft", &aid, key)?;
                    self.gc_stages(&aid)
                })?;
                self.notify_outbox()?;
                Ok(V::Null)
            }
            _ => Err("Unknown draft action.".into()),
        }
    }

    async fn recovery_message(&self, j: &V) -> Res {
        if let Some(row) = self
            .store
            .get("outgoing", id(&j["accountId"])?, id(&j["draftId"])?)?
        {
            if row["message"].is_object() {
                return Ok(row["message"].clone());
            }
            if !row["sealed"].is_null() {
                return self.decrypt_value(&row["sealed"]).await;
            }
        }
        if let Some(o) = j.get("outgoing").filter(|o| o.is_object()) {
            return Ok(o.clone());
        }
        if let Some(s) = j.get("sealedOutgoing").filter(|v| !v.is_null()) {
            return self.decrypt_value(s).await;
        }
        Err("The original submission record is unavailable. Check your Sent folder.".into())
    }
    async fn file_sent(&self, j: &mut V, outgoing: &V) -> Res<()> {
        j["sentCopy"] = json!("appending");
        self.put_journal(j)?;
        let response = self
            .provider(id(&j["accountId"])?, "fileSentCopy", json!([outgoing]))
            .await;
        j["sentCopy"] = match response {
            Ok(value) if value == "filed" || value == "server" => value,
            Err(e) if e.starts_with("filingUncertain:") => json!("uncertain"),
            _ => json!("failed"),
        };
        if j["state"] == "sent" && matches!(j["sentCopy"].as_str(), Some("filed" | "server")) {
            remove(j, "outgoing");
            remove(j, "sealedOutgoing");
        }
        self.store.atomic(|| {
            self.put_journal(j)?;
            if matches!(j["sentCopy"].as_str(), Some("filed" | "server")) {
                self.store
                    .remove("outgoing", id(&j["accountId"])?, id(&j["draftId"])?)?;
            }
            Ok(())
        })
    }
    async fn deliver(&self, d: V) -> Res {
        valid_send(&d)?;
        let aid = id(&d["accountId"])?;
        let key = id(&d["id"])?;
        let a = self.account(aid)?;
        let protected = d["encryption"] == "encrypt";
        let domain = a["email"]
            .as_str()
            .and_then(|e| e.split_once('@'))
            .map(|(_, domain)| domain)
            .filter(|s| {
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            })
            .unwrap_or("inlark.local");
        let message_id = format!("{}@{}", uid(), domain);
        let mut j = json!({"draftId":key,"accountId":aid,"subject":if protected{json!("")}else{d["subject"].clone()},"messageId":message_id,"at":now(),"state":"preparing"});
        self.put_journal(&j)?;
        let prepared = async {
            self.check_revision(&d).await?;
            let (ready, mime) = self.outgoing_draft(&d, &message_id, false).await?;
            let outgoing = self
                .provider(aid, "prepareSubmission", json!([ready, message_id, mime]))
                .await?;
            if !outgoing.is_object() || outgoing["messageId"] != message_id {
                return Err("Provider returned an invalid prepared message.".into());
            }
            let saved = if protected {
                json!({"sealed":self.encrypt_value(&outgoing).await?})
            } else {
                json!({"message":outgoing})
            };
            Ok::<_, String>((outgoing, saved))
        }
        .await;
        let (outgoing, saved) = match prepared {
            Ok(v) => v,
            Err(e) => {
                rejected(&mut j, &e);
                self.put_journal(&j)?;
                self.notify_outbox()?;
                return Err(e);
            }
        };
        let connection = self.connection(id(&a["connectionId"])?)?;
        let file_copy = a["protocol"] == "imap" && connection["microsoft"] != true;
        j["sentCopy"] = json!(if file_copy { "pending" } else { "server" });
        j["state"] = json!("submitting");
        self.store.atomic(|| {
            self.store.put("outgoing", aid, key, &saved)?;
            self.put_journal(&j)
        })?;
        drop(saved);
        // Once this marker commits, only explicit delivery reconciliation may resolve ambiguity.
        let response = self
            .provider(aid, "submit", json!([outgoing, d["identityId"]]))
            .await;
        let outcome = match response {
            Ok(r)
                if r["accepted"].as_array().is_some_and(|a| !a.is_empty())
                    && r["rejected"].is_array() =>
            {
                r
            }
            Err(e)
                if [
                    "submissionRejected:",
                    "outgoingAuthentication:",
                    "outgoingNetwork:",
                    "outgoingCertificate:",
                ]
                .iter()
                .any(|p| e.starts_with(p)) =>
            {
                rejected(&mut j, &e);
                remove(&mut j, "outgoing");
                remove(&mut j, "sealedOutgoing");
                remove(&mut j, "sentCopy");
                self.store.atomic(|| {
                    self.put_journal(&j)?;
                    self.store.remove("outgoing", aid, key)
                })?;
                self.notify_outbox()?;
                return Err(e);
            }
            _ => {
                j["state"] = json!("uncertain");
                self.put_journal(&j)?;
                self.notify_outbox()?;
                return Ok(result(&j));
            }
        };
        let failed: BTreeSet<_> = array(&outcome["rejected"])?
            .iter()
            .filter_map(|v| v["email"].as_str().map(str::to_ascii_lowercase))
            .collect();
        j["state"] = json!(if array(&outcome["rejected"])?.is_empty() {
            "sent"
        } else {
            "partial"
        });
        j["rejected"] = json!(
            ["to", "cc", "bcc"]
                .iter()
                .flat_map(|k| d[k].as_array().into_iter().flatten())
                .filter(|r| r["email"]
                    .as_str()
                    .is_some_and(|s| failed.contains(&s.to_ascii_lowercase())))
                .collect::<Vec<_>>()
        );
        let file_copy = file_copy || outcome["sentCopyPending"] == true;
        if file_copy {
            j["sentCopy"] = json!("pending");
        }
        if !file_copy {
            remove(&mut j, "outgoing");
            remove(&mut j, "sealedOutgoing");
        }
        let recorded = self.store.atomic(|| {
            self.put_journal(&j)?;
            if !file_copy {
                self.store.remove("outgoing", aid, key)?;
            }
            if j["state"] == "sent" {
                self.store.remove("draft", aid, key)?;
                self.gc_stages(aid)?;
            }
            Ok(())
        });
        if recorded.is_err() {
            let mut r = result(&j);
            r["message"] =
                json!("The server accepted the message. Local delivery status could not be saved.");
            return Ok(r);
        }
        if file_copy {
            // Delivery was recorded before attempting to file the copy.
            let _ = self.file_sent(&mut j, &outgoing).await;
        }
        if let (Some(mid), Some(fp)) = (d["serverId"].as_str(), d["serverFingerprint"].as_str())
            && outgoing["emailId"] != mid
        {
            let _ = self.delete_remote(aid, mid, Some(fp)).await;
        }
        self.notify_outbox()?;
        self.event(json!({"type":"changed","accountId":aid}));
        Ok(result(&j))
    }
}

fn rejected(j: &mut V, reason: &str) {
    // Persist recovery guidance independently of server-provided diagnostic text.
    let (kind, description) = if reason.starts_with("outgoingAuthentication:") {
        (
            "outgoingAuthentication",
            "The outgoing server rejected the login.",
        )
    } else if reason.starts_with("outgoingCertificate:") {
        ("certificate", "Check the outgoing server certificate.")
    } else if reason.starts_with("submissionRejected:") {
        ("rejected", "The server refused this message.")
    } else if reason.contains("another client") {
        (
            "conflict",
            "This draft changed in another client. Review the local copy.",
        )
    } else {
        (
            "connection",
            "The message was not sent. Your draft is saved.",
        )
    };
    j["state"] = json!("rejected");
    j["errorKind"] = json!(kind);
    j["error"] = json!(description);
}
