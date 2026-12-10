use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

fn rows(doc: &Option<(u64, V)>) -> &[V] {
    doc.as_ref()
        .and_then(|(_, data)| data.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn index<'a>(rows: &'a [V], key: &str) -> Option<BTreeMap<&'a str, &'a V>> {
    let mut indexed = BTreeMap::new();
    for row in rows {
        if indexed.insert(id(&row[key]).ok()?, row).is_some() {
            return None;
        }
    }
    Some(indexed)
}

fn original_account(store: &Store, account: &str) -> Res<bool> {
    Ok(imported(store, "account", account)? && store.get("account", account, account)?.is_some())
}

fn journal_state(old: &V) -> &'static str {
    match old["state"].as_str() {
        Some("preparing" | "held" | "unsent") => "unsent",
        Some("rejected") => "rejected",
        Some("sent") => "sent",
        Some("partial") => "partial",
        _ => "uncertain",
    }
}

fn save_journal(store: &Store, old: &V, draft: Option<&V>, report: &mut Report) -> Res<()> {
    let key = id(&old["draftId"])?;
    if imported(store, "journal", key)? {
        return Ok(());
    }
    let Ok(aid) = id(&old["accountId"]) else {
        report.problem(
            "A delivery record in the earlier profile has no account. Its draft was held back.",
        );
        return Ok(());
    };
    if !original_account(store, aid)? {
        if !imported(store, "account", aid)? {
            report.problem("Delivery records for an unresolved earlier account were preserved in submissions.json.");
        }
        return Ok(());
    }
    if store.find("journal", key)?.is_some() || store.find("draft", key)?.is_some() {
        report.problem(format!("Earlier delivery record {key} has a native ID conflict. The existing native record was preserved."));
        return Ok(());
    }
    let mut j = fields(
        old,
        &[
            "draftId",
            "accountId",
            "at",
            "accepted",
            "rejected",
            "dismissed",
        ],
    );
    j["state"] = json!(journal_state(old));
    let protected = draft.is_some_and(|d| d["encryption"] == "encrypt");
    j["subject"] = if protected {
        json!("")
    } else {
        json!(old["subject"].as_str().unwrap_or(""))
    };
    if j["at"].is_null() {
        j["at"] = json!(crate::now());
    }
    // A prior attempt's identifiers can be used to check delivery. Never create
    // an outgoing message eligible for submission or arm the old undo timer.
    if old["messageId"].is_string() || old["emailId"].is_string() {
        j["outgoing"] = fields(old, &["messageId", "emailId"]);
    }
    if matches!(
        old["sentCopy"].as_str(),
        Some("pending" | "uncertain" | "failed" | "appending")
    ) && old["dismissed"] != true
        && matches!(j["state"].as_str(), Some("sent" | "partial" | "uncertain"))
    {
        j["sentCopy"] = json!("failed");
        j["error"] = json!("Review this Sent copy in your earlier app.");
        report.notes.insert(format!("The Sent copy for earlier attempt {key} needs review in your earlier app. Its original outgoing files were preserved."));
    }
    store.put("journal", aid, key, &j)?;
    mark(store, "journal", key)
}

fn import_stages(
    store: &Store,
    source: &Source,
    stages: &BTreeMap<&str, &V>,
    drafts: &BTreeMap<&str, &V>,
    report: &mut Report,
) -> Res<()> {
    let mut owners: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (&draft_id, draft) in drafts {
        // A completed or deliberately removed native draft needs no new files.
        if imported(store, "draft", draft_id)? {
            continue;
        }
        let Some(aid) = draft["accountId"].as_str() else {
            continue;
        };
        if !original_account(store, aid)? {
            continue;
        }
        for a in draft["attachments"].as_array().into_iter().flatten() {
            if let Some(key) = a["id"].as_str() {
                owners.entry(key).or_default().insert(aid);
            }
        }
    }
    for (key, owners) in owners {
        let Some(&stage) = stages.get(key) else {
            continue;
        };
        if stage["blobId"]
            .as_str()
            .is_some_and(|s| s.starts_with("vault:"))
        {
            continue;
        }
        let mut targets = Vec::new();
        for owner in owners {
            let mapping = store.get("legacyStageMap", owner, key)?;
            if let Some(target) = mapping.as_ref().and_then(V::as_str) {
                if store.get("stage", owner, target)?.is_some() {
                    continue;
                }
                // Startup collects files not yet referenced by a complete draft.
                targets.push((owner, target.to_owned()));
            } else {
                // Older profiles could share one staged file across mailboxes. Native
                // attachment IDs are account-bound, so give each mailbox its own copy.
                let first = targets.is_empty()
                    && !imported(store, "stage", key)?
                    && store.find("stage", key)?.is_none();
                targets.push((owner, if first { key.to_owned() } else { crate::uid() }));
            }
        }
        if targets.is_empty() {
            continue;
        }
        let name_ok = stage["name"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && !s.contains(['/', '\\']) && s != "." && s != "..");
        let bytes = stage["size"]
            .as_u64()
            .and_then(|size| source.attachment(key, size).ok());
        let Some(bytes) = bytes.filter(|_| name_ok && stage["type"].is_string()) else {
            report.problem(format!("Earlier attachment {key} is missing, invalid or unreadable. Restore its original file or reattach it before sending."));
            continue;
        };
        let mut row = crate::drafts::stage_meta(stage);
        row["data"] = V::String(STANDARD.encode(bytes));
        for (owner, target) in targets {
            row["id"] = json!(target);
            store.put("stage", owner, &target, &row)?;
            store.put("legacyStageMap", owner, key, &row["id"])?;
        }
        mark(store, "stage", key)?;
    }
    Ok(())
}

pub(super) fn import(
    store: &Store,
    source: &Source,
    docs: &Documents,
    report: &mut Report,
) -> Res<()> {
    store.put("meta", "", "legacyDeliveryVerified", &V::Bool(false))?;
    if docs.journal_unreadable {
        report.warnings.insert("Earlier drafts will be available after their delivery records can be read. Nothing was queued to send.".into());
        return Ok(());
    }
    if docs.drafts_unreadable {
        return Ok(());
    }
    let Some(journals) = index(rows(&docs.submissions), "draftId") else {
        report.problem("Earlier delivery records contain missing or duplicate draft IDs. Draft import will retry when submissions.json is repaired.");
        return Ok(());
    };
    let Some(drafts) = index(rows(&docs.drafts), "id") else {
        report.problem("Earlier drafts contain missing or duplicate IDs. Their original files were preserved for recovery.");
        return Ok(());
    };
    for (&key, &j) in &journals {
        save_journal(store, j, drafts.get(key).copied(), report)?;
    }

    if journals.values().all(|j| id(&j["accountId"]).is_ok())
        && drafts.iter().all(|(key, d)| {
            journals
                .get(key)
                .is_none_or(|j| j["accountId"] == d["accountId"])
        })
    {
        store.put("meta", "", "legacyDeliveryVerified", &V::Bool(true))?;
    }

    let stages = index(rows(&docs.staging), "id");
    if let Some(stages) = stages.as_ref() {
        import_stages(store, source, stages, &drafts, report)?;
    } else {
        report.problem("Earlier staged attachments contain missing or duplicate IDs. Their original files were preserved for recovery.");
    }

    for (&key, &old) in &drafts {
        if imported(store, "draft", key)? {
            if old["encryption"] == "encrypt"
                && !super::has_pending_vault(store)?
                && store
                    .find("draft", key)?
                    .is_some_and(|(_, d)| d["legacyLocked"] == true)
            {
                report.problem(format!("Protected draft {key} is waiting for its earlier encryption vault. Restore encryption-vault.json and restart."));
            }
            continue;
        }
        let Ok(aid) = id(&old["accountId"]) else {
            report.problem(format!(
                "Earlier draft {key} has no account and could not be imported."
            ));
            continue;
        };
        if !original_account(store, aid)? {
            if !imported(store, "account", aid)? {
                report.problem(format!("Earlier draft {key} belongs to an unresolved account. It is preserved in drafts.json."));
            }
            continue;
        }
        let journal = journals.get(key).copied();
        if journal.is_some_and(|j| j["accountId"] != aid)
            || store.find("draft", key)?.is_some()
            || store.find("journal", key)?.is_some() && !imported(store, "journal", key)?
        {
            report.problem(format!("Earlier draft {key} has conflicting ownership or delivery records. Its original file was preserved."));
            continue;
        }
        let Ok(mut d) = crate::drafts::draft_fields(old) else {
            report.problem(format!(
                "Earlier draft {key} could not be read. Its original file was preserved."
            ));
            continue;
        };
        merge(
            &mut d,
            fields(
                old,
                &["serverId", "serverFingerprint", "error", "errorKind"],
            ),
        );
        if journal.is_none()
            && matches!(
                old["status"].as_str(),
                Some("sent" | "sending" | "uncertain")
            )
        {
            let state = if old["status"] == "sent" {
                "sent"
            } else {
                "uncertain"
            };
            let j = json!({"draftId":key,"accountId":aid,"state":state,"at":old["updatedAt"]});
            save_journal(store, &j, Some(old), report)?;
        }
        let imap_copy = old["serverId"].is_string()
            && store
                .get("account", aid, aid)?
                .is_some_and(|a| a["protocol"] == "imap");
        if imap_copy {
            for field in ["serverId", "serverFingerprint"] {
                d.as_object_mut().unwrap().remove(field);
            }
            report.notes.insert("Earlier IMAP server drafts were imported as local copies. The original drafts remain on their servers.".into());
        }
        let state = store.get("journal", aid, key)?.unwrap_or(V::Null);
        match state["state"].as_str() {
            Some("sent") => {
                // A delivered draft is a tombstone; the journal keeps its ID blocked.
                mark(store, "draft", key)?;
                continue;
            }
            Some("partial") => d["status"] = json!("sent"),
            Some("uncertain") => {
                d["status"] = json!("uncertain");
                d["error"] = json!(
                    "Delivery was not confirmed. Check the original attempt before creating another draft."
                );
            }
            Some("unsent") => {
                d["status"] = json!("local");
                d["error"] = json!("This message was not sent. Review it before sending.");
            }
            _ => {
                d["status"] = json!(match old["status"].as_str() {
                    Some("synced") => "synced",
                    Some("error") => "error",
                    _ => "local",
                })
            }
        }

        if imap_copy && d["status"] == "synced" {
            d["status"] = json!("local");
        }
        if old["encryption"] == "encrypt" {
            // The public Electron stub can still contain recipients and subject.
            // Keep only identifiers needed to match its authenticated vault copy.
            let mut stub = fields(
                &d,
                &[
                    "id",
                    "accountId",
                    "identityId",
                    "status",
                    "updatedAt",
                    "serverId",
                    "encryption",
                    "encryptionRequired",
                ],
            );
            merge(
                &mut stub,
                json!({"legacyLocked":true,"text":"","html":"","subject":"","to":[],"cc":[],"bcc":[],"attachments":[],
                "error":"Unlock the earlier encryption vault to resume this draft."}),
            );
            store.put("draft", aid, key, &stub)?;
            mark(store, "draft", key)?;
            if !super::has_pending_vault(store)? {
                report.problem(format!("Protected draft {key} is waiting for its earlier encryption vault. Restore encryption-vault.json and restart."));
            }
            continue;
        }
        let mut metas = Vec::new();
        let mut ready = true;
        for a in d["attachments"].as_array().unwrap() {
            let Ok(aid_ref) = id(&a["id"]) else {
                ready = false;
                break;
            };
            let mapping = store.get("legacyStageMap", aid, aid_ref)?;
            let Some(target) = mapping.as_ref().and_then(V::as_str) else {
                ready = false;
                break;
            };
            if store.get("stage", aid, target)?.is_none() {
                ready = false;
                break;
            }
            let mut meta = crate::drafts::stage_meta(
                stages
                    .as_ref()
                    .and_then(|m| m.get(aid_ref).copied())
                    .unwrap_or(a),
            );
            meta["id"] = json!(target);
            if let Some(cid) = a["cid"].as_str() {
                meta["cid"] = json!(cid);
            }
            metas.push(meta);
        }
        if !ready {
            report.problem(format!("Earlier draft {key} is waiting for its staged attachments. Its complete original remains available in the earlier app."));
            continue;
        }
        d["attachments"] = V::Array(metas);
        store.put("draft", aid, key, &d)?;
        mark(store, "draft", key)?;
        report.drafts += 1;
    }
    Ok(())
}
