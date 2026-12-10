use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, stream};
use std::collections::BTreeSet;

pub(super) fn owned(list: &V, aid: &str) -> Res<()> {
    for v in array(list)? {
        if v["accountId"] != aid {
            return Err("Provider returned mail for a different account.".into());
        }
    }
    Ok(())
}
pub(super) fn candidate(m: &V, partial: bool) -> Option<V> {
    if m["keywords"]["$draft"] == true || m["security"]["signature"] == "invalid" {
        return None;
    }
    auth::detect_auth(auth::AuthInput {
        subject: m["subject"].as_str().unwrap_or(""),
        text: m[if partial { "preview" } else { "text" }]
            .as_str()
            .unwrap_or(""),
        html: if partial {
            ""
        } else {
            m["html"].as_str().unwrap_or("")
        },
        partial,
        protected: m["protectedPreview"] == true
            || m["security"]["encrypted"] == true
            || m["encryptionIntent"] == true
            || m["protectedRevision"].is_string(),
    })
}
fn plain_summary(c: &V) -> V {
    let mut row = c.clone();
    remove(&mut row, "auth");
    if let Some(messages) = row["messages"].as_array_mut() {
        let mut protected = false;
        for m in messages {
            for k in [
                "html",
                "text",
                "plainSource",
                "authCandidate",
                "attachments",
            ] {
                remove(m, k);
            }
            if m["security"]["encrypted"] == true || m["encryptionIntent"] == true {
                m["preview"] = json!("");
                protected = true;
            }
        }
        if protected {
            row["preview"] = json!("");
            remove(&mut row, "auth");
        }
    }
    row
}
pub(super) fn raster(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[255, 216, 255]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.get(4..8) == Some(b"ftyp")
        && matches!(bytes.get(8..12), Some(b"avif" | b"avis"))
    {
        Some("image/avif")
    } else {
        None
    }
}
impl Core {
    pub(super) async fn cached_read(&self, aid: &str, method: &str, params: V, key: &str) -> Res {
        self.account(aid)?;
        match self.provider(aid, method, params).await {
            Ok(v) => {
                if matches!(method, "identities" | "mailboxes") {
                    owned(&v, aid)?;
                }
                self.store.put(method, aid, key, &v)?;
                Ok(v)
            }
            Err(e) => self.store.get(method, aid, key)?.ok_or(e),
        }
    }
    pub(super) async fn identity(&self, aid: &str, key: &str) -> Res {
        let v = self.cached_read(aid, "identities", json!([]), "").await?;
        array(&v)?
            .iter()
            .find(|i| i["accountId"] == aid && i["id"] == key)
            .cloned()
            .ok_or_else(|| "Choose a sending identity belonging to this account.".into())
    }
    pub(super) async fn change_folder(&self, method: &str, p: &V) -> Res {
        let aid = if method == "folder" {
            id(&p[0]["accountId"])?
        } else {
            id(&p[0])?
        };
        let a = self.account(aid)?;
        let result = if method == "folder" {
            let input = &p[0];
            if !matches!(
                input["operation"].as_str(),
                Some("create" | "rename" | "delete")
            ) {
                return Err("Unknown folder operation.".into());
            }
            self.provider(
                aid,
                "folder",
                json!([
                    input["operation"],
                    input["id"],
                    input["name"],
                    input["parentId"]
                ]),
            )
            .await?
        } else {
            let result = self
                .provider(aid, method, json!([accounts::mappings(&p[1])?]))
                .await?;
            let mut c = self.connection(id(&a["connectionId"])?)?;
            c["folders"] = accounts::mappings(&result["mappings"])?;
            self.store
                .put("connection", "", id(&a["connectionId"])?, &c)?;
            self.store.put("folderMappings", aid, "", &result)?;
            result
        };
        self.invalidate(aid)?;
        self.event(json!({"type":"changed","accountId":aid}));
        Ok(result)
    }
    pub(super) fn invalidate(&self, aid: &str) -> Res<()> {
        self.store.purge(aid, Some("page"))
    }
    async fn account_page(
        &self,
        a: &V,
        input: &V,
        cursor: &V,
    ) -> Res<(String, u64, V, bool, bool)> {
        let aid = id(&a["id"])?;
        let _lease = self.account_lease(aid).await?;
        let previous = &cursor[aid];
        let pos = previous
            .as_u64()
            .or_else(|| previous["position"].as_u64())
            .unwrap_or(0);
        let provider_position = if a["protocol"] == "imap" && previous.is_object() {
            previous.clone()
        } else {
            json!(pos)
        };
        let mut q = fields(
            input,
            &[
                "view",
                "mailboxId",
                "text",
                "from",
                "to",
                "subject",
                "after",
                "before",
                "hasAttachment",
                "unread",
            ],
        );
        q["accountId"] = json!(aid);
        let key = json!([q, provider_position]).to_string();
        let mut offline = false;
        let page = match self
            .provider(aid, "query", json!([q, provider_position, 50]))
            .await
        {
            Ok(mut page) => {
                owned(&page["items"], aid)?;
                let mut rows = vec![];
                for c in array(&page["items"])? {
                    if let Some(ms) = c.get("messages") {
                        owned(ms, aid)?;
                    }
                    rows.push(plain_summary(c));
                }
                page["items"] = json!(rows);
                self.store.atomic(|| {
                    for row in &rows {
                        self.store.put("summary", aid, id(&row["id"])?, row)?;
                    }
                    self.store.put("page", aid, &key, &page)
                })?;
                page
            }
            Err(_) => {
                offline = true;
                if a["protocol"] == "imap" && a["accessRemoved"] != true {
                    let mut context = a.clone();
                    context["config"] = self.connection(id(&a["connectionId"])?)?["config"].clone();
                    context["profileDirectory"] = json!(self.store.dir);
                    let args = json!([q, provider_position, 50]);
                    let index_page = tokio::task::spawn_blocking(move || {
                        inlark_imap::cached_query(&context, &args)
                    })
                    .await
                    .map_err(|_| "Reading the local IMAP index was interrupted.")??;
                    if let Some(mut page) = index_page {
                        owned(&page["items"], aid)?;
                        page["items"] = json!(
                            array(&page["items"])?
                                .iter()
                                .map(plain_summary)
                                .collect::<Vec<_>>()
                        );
                        return Ok((aid.into(), pos, page, true, true));
                    }
                }
                if let Some(page) = self.store.get("page", aid, &key)? {
                    page
                } else {
                    match self.offline_continuation(aid, &q, previous, pos)? {
                        Some(page) => page,
                        None => self.offline_page(aid, &q, pos)?,
                    }
                }
            }
        };
        Ok((aid.into(), pos, page, a["protocol"] == "imap", offline))
    }
    fn offline_continuation(&self, aid: &str, q: &V, cursor: &V, pos: u64) -> Res<Option<V>> {
        if pos == 0 {
            return Ok(None);
        }
        // A unified page may consume just part of an account page. Reuse its tail even
        // when the app went offline before the next provider cursor was requested.
        for start in (pos.saturating_sub(50)..pos).rev() {
            let Some(mut page) = self
                .store
                .get("page", aid, &json!([q, start]).to_string())?
            else {
                continue;
            };
            let rows = array(&page["items"])?;
            let offset = if let Some(thread) = cursor["threadId"].as_str() {
                let Some(i) = rows
                    .iter()
                    .position(|v| v["id"] == thread && v["receivedAt"] == cursor["receivedAt"])
                else {
                    continue;
                };
                i + 1
            } else {
                (pos - start) as usize
            };
            if offset >= rows.len() {
                continue;
            }
            page["items"] = json!(&rows[offset..]);
            return Ok(Some(page));
        }
        Ok(None)
    }
    pub(super) async fn query(&self, input: &V, cursor: &V) -> Res {
        if !matches!(
            input["view"].as_str(),
            Some("inbox" | "starred" | "sent" | "archive" | "drafts" | "junk" | "trash" | "all")
        ) {
            return Err("Unknown mail view.".into());
        }
        if let Some(aid) = input["accountId"].as_str() {
            self.account(aid)?;
        }
        if !input["mailboxId"].is_null() && input["accountId"].is_null() {
            return Err("Choose an account for this folder.".into());
        }
        let mut pages = vec![];
        let mut failed = vec![];
        let mut incomplete = vec![];
        let mut indexing = json!({});
        let roster = self.accounts()?;
        let requested = roster.into_iter().filter(|a| {
            let aid = a["id"].as_str().unwrap_or("");
            input["accountId"].as_str().is_none_or(|s| s == aid)
                && (cursor.is_null() || cursor.get(aid).is_some())
        });
        let mut requests = stream::iter(
            requested.map(|a| async move { self.account_page(&a, input, cursor).await }),
        )
        .buffered(6);
        while let Some(answer) = requests.next().await {
            let (aid, pos, page, imap, offline) = answer?;
            if offline {
                failed.push(aid.clone());
            }
            if page["incomplete"] == true {
                incomplete.push(aid.clone());
            }
            if let Some(progress) = page.get("indexing").filter(|p| p.is_object()) {
                indexing[&aid] = progress.clone();
            }
            pages.push((aid, pos, page, imap));
        }
        let mut rows: Vec<V> = pages
            .iter()
            .flat_map(|(_, _, p, _)| p["items"].as_array().into_iter().flatten().cloned())
            .collect();
        sort_rows(&mut rows);
        rows.truncate(50);
        let mut next = json!({});
        for (aid, pos, page, imap) in &pages {
            let consumed = rows
                .iter()
                .filter(|v| v["accountId"] == aid.as_str())
                .count();
            if consumed < array(&page["items"])?.len()
                || page["next"].as_u64().is_some_and(|n| n > *pos)
            {
                next[aid] = if *imap && consumed > 0 {
                    let last = rows
                        .iter()
                        .rev()
                        .find(|r| r["accountId"] == aid.as_str())
                        .unwrap();
                    json!({"position":pos+consumed as u64,"receivedAt":last["receivedAt"],"threadId":last["id"]})
                } else if *imap && consumed == 0 && !cursor[aid].is_null() {
                    cursor[aid].clone()
                } else {
                    json!(pos + consumed as u64)
                };
            }
        }
        for row in &mut rows {
            if let Some(m) = row["messages"]
                .as_array()
                .and_then(|ms| ms.iter().max_by_key(|m| m["receivedAt"].as_str()))
            {
                let mut hint = json!({"messageId":m["id"]});
                if let Some(value) = candidate(m, true) {
                    hint["candidate"] = value;
                }
                row["auth"] = hint;
            }
        }
        let mut result = json!({"items":rows,"total":pages.iter().map(|(_,_,p,_)|p["total"].as_u64().unwrap_or(0)).sum::<u64>(),"failedAccounts":failed});
        if indexing.as_object().is_some_and(|o| !o.is_empty()) {
            result["indexing"] = indexing;
        }
        if !incomplete.is_empty() {
            result["incompleteAccounts"] = json!(incomplete);
        }
        if !next.as_object().unwrap().is_empty() {
            result["next"] = next;
        }
        Ok(result)
    }
    fn offline_page(&self, aid: &str, q: &V, pos: u64) -> Res {
        let mut rows = self.store.list("summary", Some(aid))?;
        let boxes = self.store.get("mailboxes", aid, "")?.unwrap_or(json!([]));
        let role = q["view"].as_str().unwrap_or("");
        let folders: BTreeSet<_> = array(&boxes)?
            .iter()
            .filter(|b| b["role"] == role)
            .filter_map(|b| b["id"].as_str())
            .collect();
        let needle = |k: &str| q[k].as_str().unwrap_or("").to_lowercase();
        let (text, subject, from, to) = (
            needle("text"),
            needle("subject"),
            needle("from"),
            needle("to"),
        );
        rows.retain(|c| {
            let messages = c["messages"].as_array().into_iter().flatten();
            let membership = messages.clone().any(|m| {
                m["mailboxIds"].as_object().is_some_and(|ids| {
                    ids.iter().any(|(k, v)| {
                        v == true
                            && q["mailboxId"]
                                .as_str()
                                .map_or_else(|| folders.contains(k.as_str()), |folder| folder == k)
                    })
                })
            });
            (if q["mailboxId"].is_string() {
                membership
            } else {
                match role {
                    "all" => true,
                    "starred" => c["starred"] == true,
                    _ => membership,
                }
            }) && (q["unread"].is_null() || q["unread"] == c["unread"])
                && (q["hasAttachment"] != true || c["hasAttachment"] == true)
                && c["subject"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&subject)
                && c["from"].to_string().to_lowercase().contains(&from)
                && (to.is_empty()
                    || messages
                        .clone()
                        .any(|m| m["to"].to_string().to_lowercase().contains(&to)))
                && (text.is_empty()
                    || ["subject", "preview", "from"]
                        .iter()
                        .any(|k| c[k].to_string().to_lowercase().contains(&text)))
                && q["after"]
                    .as_str()
                    .is_none_or(|t| c["receivedAt"].as_str().unwrap_or("") >= t)
                && q["before"]
                    .as_str()
                    .is_none_or(|t| c["receivedAt"].as_str().unwrap_or("") < t)
        });
        sort_rows(&mut rows);
        let total = rows.len();
        let items: Vec<_> = rows.into_iter().skip(pos as usize).take(50).collect();
        let mut page = json!({"items":items,"total":total,"incomplete":true});
        if pos.saturating_add(50) < total as u64 {
            page["next"] = json!(pos + 50);
        }
        Ok(page)
    }
    pub(super) async fn read_message(&self, aid: &str, message: &V) -> Res {
        if message["accountId"] != aid {
            return Err("Message belongs to a different account.".into());
        }
        let mid = id(&message["id"])?;
        let raw = if let Some(source) = message["plainSource"].as_str() {
            json!(source)
        } else if let Some(raw) = self.store.get("source", aid, mid)? {
            raw
        } else {
            let raw = self
                .provider(aid, "rawMessage", json!([mid, 64 * 1024 * 1024]))
                .await?;
            self.store.put("source", aid, mid, &raw)?;
            raw
        };
        let mut m = message.clone();
        remove(&mut m, "plainSource");
        let mut read = self.security("readMessage", &json!([aid, m, raw])).await?;
        if let Some(value) = candidate(&read, false) {
            read["authCandidate"] = value;
        }
        Ok(read)
    }
    pub(super) async fn conversation(&self, aid: &str, tid: &str) -> Res {
        let messages = self
            .cached_read(aid, "conversation", json!([tid]), tid)
            .await?;
        owned(&messages, aid)?;
        let mut out = vec![];
        for m in array(&messages)? {
            if m["threadId"] != tid {
                return Err("Provider returned another conversation.".into());
            }
            out.push(self.read_message(aid, m).await?);
        }
        Ok(json!(out))
    }
    pub(super) async fn attachment(&self, aid: &str, a: &V, inline: bool) -> Res {
        self.account(aid)?;
        let blob = id(&a["blobId"])?;
        if inline && a["size"].as_u64().is_none_or(|n| n > 10_000_000) {
            return Err("Inline image is too large.".into());
        }
        let data = if blob.starts_with("decrypted:") {
            self.security("readAttachment", &json!([aid, blob])).await?
        } else {
            self.provider(
                aid,
                "download",
                json!([a, if inline { 10_000_000 } else { 100_000_000 }]),
            )
            .await?
        };
        if !inline {
            return Ok(data);
        }
        let s = data.as_str().ok_or("Invalid image data.")?;
        if s.len() > 13_333_336 {
            return Err("Inline image is too large.".into());
        }
        let bytes = STANDARD.decode(s).map_err(|_| "Invalid image data.")?;
        let mime = raster(&bytes)
            .filter(|m| a["type"] == *m)
            .ok_or("Unsupported inline image.")?;
        Ok(json!(format!("data:{mime};base64,{s}")))
    }
    pub(super) async fn unsubscribe(&self, aid: &str, mid: &str) -> Res {
        let list = self.provider(aid, "messages", json!([[mid], true])).await?;
        owned(&list, aid)?;
        let m = array(&list)?
            .iter()
            .find(|m| m["id"] == mid)
            .ok_or("Message no longer exists.")?;
        let read = self.read_message(aid, m).await?;
        let info = &read["unsubscribe"];
        let url = url::Url::parse(
            info["url"]
                .as_str()
                .ok_or("This message has no unsubscribe link.")?,
        )
        .map_err(|_| "Invalid unsubscribe link.")?;
        if url.password().is_some() || !url.username().is_empty() {
            return Err("Invalid unsubscribe link.".into());
        }
        match url.scheme() {
            "mailto" => Ok(json!({"kind":"mailto","url":url.as_str()})),
            "https" if info["oneClick"] == true => {
                inlark_assets::one_click_unsubscribe(url.as_str()).await?;
                Ok(json!({"kind":"done"}))
            }
            "https" | "http" => Ok(json!({"kind":"browser","url":url.as_str()})),
            _ => Err("Unsupported unsubscribe link.".into()),
        }
    }
}
fn sort_rows(rows: &mut [V]) {
    rows.sort_by(|a, b| {
        b["receivedAt"]
            .as_str()
            .cmp(&a["receivedAt"].as_str())
            .then_with(|| a["accountId"].as_str().cmp(&b["accountId"].as_str()))
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
}
