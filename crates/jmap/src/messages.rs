use crate::transport::Session;
use crate::{JmapResult, arg, array, ids, list, nonempty, note_state, required, string};
use base64::prelude::{BASE64_STANDARD, Engine};
use reqwest::Url;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

const SUMMARY: &[&str] = &[
    "id",
    "threadId",
    "mailboxIds",
    "keywords",
    "size",
    "receivedAt",
    "sentAt",
    "from",
    "to",
    "cc",
    "bcc",
    "replyTo",
    "subject",
    "preview",
    "hasAttachment",
    "messageId",
    "inReplyTo",
    "references",
    "bodyStructure",
];
const BODY: &[&str] = &[
    "blobId",
    "bodyValues",
    "textBody",
    "htmlBody",
    "attachments",
    "header:List-Unsubscribe",
    "header:List-Unsubscribe-Post",
    "header:Autocrypt:all",
];

fn email_args(bodies: bool) -> Value {
    let mut props = SUMMARY.to_vec();
    let mut args = json!({});
    if bodies {
        props.extend_from_slice(BODY);
        args["fetchAllBodyValues"] = json!(true);
        args["maxBodyValueBytes"] = json!(5_000_000);
    }
    args["properties"] = json!(props);
    args["bodyProperties"] = if bodies {
        json!([
            "partId",
            "type",
            "name",
            "size",
            "blobId",
            "cid",
            "charset",
            "disposition",
            "subParts",
            "header:Content-Transfer-Encoding:asText"
        ])
    } else {
        json!(["type", "subParts"])
    };
    args
}

fn parts<'a>(part: &'a Value, found: &mut Vec<&'a Value>, body: bool) {
    if !part.is_object()
        || (body && string(&part["disposition"]).eq_ignore_ascii_case("attachment"))
    {
        return;
    }
    found.push(part);
    for child in array(&part["subParts"]) {
        parts(child, found, body);
    }
}

fn addresses(value: &Value) -> Value {
    json!(
        array(value)
            .iter()
            .filter_map(|a| Some(json!({"email":nonempty(&a["email"])?,"name":string(&a["name"])})))
            .collect::<Vec<_>>()
    )
}

fn display_parts<'a>(raw: &'a Value, field: &str, typ: &str) -> Vec<&'a Value> {
    let mut preferred: Vec<_> = array(&raw[field])
        .iter()
        .filter(|p| {
            let kind = string(&p["type"]);
            kind.eq_ignore_ascii_case(typ)
                || (field == "htmlBody" && kind.eq_ignore_ascii_case("text/plain"))
        })
        .collect();
    if preferred.is_empty() {
        let mut tree = Vec::new();
        parts(&raw["bodyStructure"], &mut tree, true);
        preferred = tree
            .into_iter()
            .filter(|p| string(&p["type"]).eq_ignore_ascii_case(typ))
            .collect();
    }
    preferred
}

fn body(raw: &Value, field: &str, typ: &str) -> String {
    display_parts(raw, field, typ)
        .iter()
        .filter_map(|p| {
            let value = nonempty(&raw["bodyValues"][nonempty(&p["partId"])?]["value"])?;
            if typ == "text/html" && string(&p["type"]).eq_ignore_ascii_case("text/plain") {
                let escaped = value
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                Some(format!(
                    "<div style=\"white-space:pre-wrap\">{escaped}</div>"
                ))
            } else {
                Some(value.to_owned())
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn attachments(raw: &Value) -> Vec<Value> {
    let mut all = Vec::new();
    parts(&raw["bodyStructure"], &mut all, false);
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for (p, explicit) in all
        .into_iter()
        .map(|p| (p, false))
        .chain(array(&raw["attachments"]).iter().map(|p| (p, true)))
    {
        let Some(blob) = nonempty(&p["blobId"]) else {
            continue;
        };
        if !(explicit
            || p["disposition"] == "attachment"
            || nonempty(&p["cid"]).is_some()
            || nonempty(&p["name"]).is_some())
            || !seen.insert(blob)
        {
            continue;
        }
        let mut a = json!({"blobId":blob,"name":nonempty(&p["name"]).unwrap_or("attachment"),"type":nonempty(&p["type"]).unwrap_or("application/octet-stream"),"size":p["size"].as_u64().unwrap_or(0)});
        for key in ["cid", "disposition"] {
            if let Some(value) = nonempty(&p[key]) {
                a[key] = json!(value);
            }
        }
        result.push(a);
    }
    result
}

fn unsubscribe(raw: &Value) -> Option<Value> {
    let header = string(&raw["header:List-Unsubscribe"]);
    let urls: Vec<_> = header
        .split('<')
        .skip(1)
        .filter_map(|t| t.split_once('>').map(|v| v.0))
        .filter_map(|t| Url::parse(t).ok())
        .filter(|url| url.username().is_empty() && url.password().is_none())
        .collect();
    let target = urls
        .iter()
        .find(|u| u.scheme() == "https")
        .or_else(|| urls.iter().find(|u| u.scheme() == "mailto"))?;
    Some(
        json!({"url":target.as_str(),"oneClick":target.scheme()=="https" && string(&raw["header:List-Unsubscribe-Post"]).trim().eq_ignore_ascii_case("List-Unsubscribe=One-Click")}),
    )
}

fn message(account: &Value, raw: &Value, bodies: bool) -> JmapResult<Value> {
    let mut m = json!({"id":required(raw,"id")?,"threadId":required(raw,"threadId")?,"accountId":account["id"],
        "receivedAt":raw["receivedAt"],"subject":string(&raw["subject"]),"preview":string(&raw["preview"]),
        "hasAttachment":raw["hasAttachment"].as_bool().unwrap_or(false),"size":raw["size"].as_u64().unwrap_or(0),
        "mailboxIds":raw["mailboxIds"].as_object().cloned().unwrap_or_default(),"keywords":raw["keywords"].as_object().cloned().unwrap_or_default()});
    if !raw["sentAt"].is_null() {
        m["sentAt"] = raw["sentAt"].clone();
    }
    for key in ["from", "to", "cc", "bcc", "replyTo"] {
        m[key] = addresses(&raw[key]);
    }
    for key in ["messageId", "references", "inReplyTo"] {
        m[key] = json!(array(&raw[key]));
    }
    if bodies {
        m["html"] = json!(body(raw, "htmlBody", "text/html"));
        m["text"] = json!(body(raw, "textBody", "text/plain"));
        m["attachments"] = json!(attachments(raw));
        if let Some(link) = unsubscribe(raw) {
            m["unsubscribe"] = link;
        }
    }
    let mut tree = Vec::new();
    parts(&raw["bodyStructure"], &mut tree, false);
    if tree
        .iter()
        .any(|p| string(&p["type"]).eq_ignore_ascii_case("multipart/encrypted"))
        || ["preview", "text", "html"]
            .iter()
            .any(|k| string(&m[*k]).contains("-----BEGIN PGP MESSAGE-----"))
    {
        m["security"] =
            json!({"encrypted":true,"state":"locked","signature":"unknown","confirmed":false});
        for key in ["preview", "text", "html"] {
            m[key] = json!("");
        }
        m["attachments"] = json!([]);
        if let Some(rev) = nonempty(&raw["blobId"]) {
            m["protectedRevision"] = json!(rev);
        }
    } else if bodies && let Some(headers) = plain_headers(raw, &tree) {
        m["plainSource"] = json!(BASE64_STANDARD.encode(headers));
    }
    Ok(m)
}

// Ordinary mail can be read even when the complete MIME blob exceeds the raw-message limit.
// Only skip that download when every part has been checked for OpenPGP material.
fn plain_headers(raw: &Value, tree: &[&Value]) -> Option<String> {
    let values = raw["bodyValues"].as_object()?;
    if tree.is_empty()
        || values.values().any(|v| {
            v["isTruncated"] == true
                || v["isEncodingProblem"] == true
                || v["value"]
                    .as_str()
                    .is_none_or(|s| s.contains("-----BEGIN PGP "))
        })
    {
        return None;
    }
    for part in tree {
        let mime = nonempty(&part["type"])?.to_ascii_lowercase();
        let name = string(&part["name"]).to_ascii_lowercase();
        if matches!(
            mime.as_str(),
            "multipart/encrypted" | "multipart/signed" | "message/rfc822"
        ) || mime.starts_with("application/pgp")
            || [".asc", ".gpg", ".pgp", ".sig"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        {
            return None;
        }
        if mime.starts_with("multipart/") {
            if array(&part["subParts"]).is_empty() {
                return None;
            }
        } else if !values.contains_key(string(&part["partId"]))
            && !string(&part["header:Content-Transfer-Encoding:asText"])
                .trim()
                .eq_ignore_ascii_case("base64")
        {
            return None;
        }
    }
    let mut headers = String::from("Content-Type: text/plain\r\n");
    for value in array(&raw["header:Autocrypt:all"]) {
        let value = value
            .as_str()?
            .trim()
            .replace("\r\n ", " ")
            .replace("\r\n\t", " ");
        if value.contains(['\n', '\r', '\0']) || headers.len() + value.len() > 20 * 1024 {
            return None;
        }
        headers.push_str("Autocrypt: ");
        headers.push_str(&value);
        headers.push_str("\r\n");
    }
    headers.push_str("\r\n");
    Some(headers)
}

fn filter(query: &Value, boxes: &[Value]) -> Option<Value> {
    let view = string(&query["view"]);
    let mut clauses = Vec::new();
    if let Some(id) = nonempty(&query["mailboxId"]) {
        boxes.iter().find(|b| b["id"] == id)?;
        clauses.push(json!({"inMailbox":id}));
    } else if matches!(
        view,
        "inbox" | "archive" | "sent" | "drafts" | "junk" | "trash"
    ) {
        let b = boxes.iter().find(|b| b["role"] == view)?;
        clauses.push(json!({"inMailbox":b["id"]}));
    } else {
        let excluded: Vec<_> = boxes
            .iter()
            .filter(|b| matches!(string(&b["role"]), "trash" | "junk"))
            .map(|b| &b["id"])
            .collect();
        if !excluded.is_empty() {
            clauses.push(json!({"inMailboxOtherThan":excluded}));
        }
    }
    if view == "starred" {
        clauses.push(json!({"hasKeyword":"$flagged"}));
    }
    if query["unread"] == true {
        clauses.push(json!({"notKeyword":"$seen"}));
    }
    for key in ["text", "from", "to", "subject", "after", "before"] {
        if let Some(value) = nonempty(&query[key]) {
            clauses.push(json!({key:value}));
        }
    }
    if query["hasAttachment"] == true {
        clauses.push(json!({"hasAttachment":true}));
    }
    Some(match clauses.len() {
        0 => json!({}),
        1 => clauses.pop().unwrap(),
        _ => json!({"operator":"AND","conditions":clauses}),
    })
}

fn row(account: &Value, matched: &Value, members: &[Value], count: usize) -> Value {
    let mut senders = Vec::new();
    let mut emails = HashSet::new();
    let has_sent = members.iter().any(|m| m["keywords"]["$draft"] != true);
    let mut sorted: Vec<_> = members.iter().collect();
    sorted.sort_by(|a, b| string(&b["receivedAt"]).cmp(string(&a["receivedAt"])));
    for m in sorted {
        if has_sent && m["keywords"]["$draft"] == true {
            continue;
        }
        for a in array(&m["from"]) {
            if emails.insert(string(&a["email"]).to_lowercase()) {
                senders.push(a);
            }
        }
    }
    let thread = &matched["threadId"];
    json!({"id":thread,"accountId":account["id"],"key":json!([account["id"],thread]).to_string(),
           "subject":nonempty(&matched["subject"]).unwrap_or("(No subject)"),"preview":matched["preview"],"receivedAt":matched["receivedAt"],"from":senders,
           "count":count,"messages":members,"unread":members.iter().any(|m|m["keywords"]["$seen"]!=true),
           "starred":members.iter().any(|m|m["keywords"]["$flagged"]==true),"hasAttachment":members.iter().any(|m|m["hasAttachment"]==true)})
}

impl Session<'_> {
    async fn get(
        &self,
        method: &str,
        ids: &[String],
        args: &Value,
        consistent: bool,
    ) -> JmapResult<(Vec<Value>, Value)> {
        let mut objects = Vec::new();
        let mut state = Value::Null;
        for batch in ids.chunks(self.limit("maxObjectsInGet", 100).min(500)) {
            let mut args = args.clone();
            args["ids"] = json!(batch);
            let result = self.invoke(method, args).await?;
            let next = required(&result, "state")?;
            if consistent && !state.is_null() && state != next {
                return Err("Mail changed while reading. Refresh and try again.".into());
            }
            state = json!(next);
            let requested: HashSet<_> = batch.iter().map(String::as_str).collect();
            for object in list(&result)? {
                if !requested.contains(required(object, "id")?) {
                    return Err("The server returned an unrequested object.".into());
                }
                objects.push(object.clone());
            }
        }
        Ok((objects, state))
    }

    async fn repair_body(&self, raw: &mut Value) {
        if !raw["bodyValues"].is_null() && !raw["bodyValues"].is_object() {
            return;
        }
        let mut repairs = BTreeMap::new();
        for p in display_parts(raw, "textBody", "text/plain")
            .into_iter()
            .chain(display_parts(raw, "htmlBody", "text/html"))
        {
            let (Some(blob), Some(id)) = (nonempty(&p["blobId"]), nonempty(&p["partId"])) else {
                continue;
            };
            let v = &raw["bodyValues"][id];
            if p["size"].as_u64().unwrap_or(0) > 5_000_000 || v["isTruncated"] == true {
                continue;
            }
            if v["value"].is_null()
                || v["isEncodingProblem"] == true
                || string(&v["value"]).contains('\u{fffd}')
            {
                repairs.insert(
                    id.to_owned(),
                    (
                        json!({"blobId":blob,"name":"body","type":p["type"]}),
                        string(&p["charset"]).to_owned(),
                    ),
                );
            }
        }
        for (id, (attachment, charset)) in repairs.into_iter().take(16) {
            if let Ok(bytes) = self.download_bytes(&attachment, 5_000_000).await {
                let declared = encoding_rs::Encoding::for_label(charset.as_bytes());
                let (decoded, _, bad) = declared.unwrap_or(encoding_rs::UTF_8).decode(&bytes);
                let text = if bad {
                    encoding_rs::WINDOWS_1252.decode(&bytes).0
                } else {
                    decoded
                };
                raw["bodyValues"][id] = json!({"value":text});
            }
        }
    }

    async fn emails(
        &self,
        ids: &[String],
        bodies: bool,
        consistent: bool,
    ) -> JmapResult<(Vec<Value>, Value)> {
        let (raw, state) = self
            .get("Email/get", ids, &email_args(bodies), consistent)
            .await?;
        let mut messages = Vec::new();
        for mut r in raw {
            if bodies {
                self.repair_body(&mut r).await;
            }
            messages.push(message(self.account, &r, bodies)?);
        }
        Ok((messages, state))
    }

    pub async fn read_messages(&self, method: &str, params: &Value) -> JmapResult<Value> {
        let conversation = method == "conversation";
        let direct = method.starts_with("messages");
        let bodies = conversation || (direct && params[1] == true);
        let email_ids = if direct {
            ids(&params[0])?
        } else {
            let threads = if conversation {
                vec![arg(params, 0)?.to_owned()]
            } else {
                ids(&params[0])?
            };
            let (found, _) = self.get("Thread/get", &threads, &json!({}), true).await?;
            if conversation && found.is_empty() {
                return Err("This conversation is no longer available.".into());
            }
            let mut all = Vec::new();
            for t in found {
                all.extend(ids(&t["emailIds"])?);
            }
            all
        };
        let (mut messages, state) = self.emails(&email_ids, bodies, true).await?;
        if conversation {
            messages.sort_by(|a, b| string(&a["receivedAt"]).cmp(string(&b["receivedAt"])));
        } else {
            note_state(self.account, &state);
        }
        if method.ends_with("WithState") {
            Ok(json!({"messages":messages,"state":state}))
        } else {
            Ok(json!(messages))
        }
    }

    /// Sample live account-wide states even when the inbox is empty. The query used by
    /// the UI expands entire threads, which would make polling costs depend on their size.
    pub async fn arrival_snapshot(&self, params: &Value) -> JmapResult<Value> {
        let boxes = self
            .invoke(
                "Mailbox/get",
                json!({"properties":["id","role","unreadEmails"]}),
            )
            .await?;
        let inbox = list(&boxes)?.iter().find(|b| b["role"] == "inbox");
        let email = self
            .invoke("Email/get", json!({"ids":[], "properties":["id"]}))
            .await?;
        let state = json!([required(&boxes, "state")?, required(&email, "state")?]).to_string();
        let inbox_id = inbox.map(|b| required(b, "id")).transpose()?;
        let unread = inbox
            .map(|b| {
                b["unreadEmails"]
                    .as_u64()
                    .ok_or("Missing inbox unread count.")
            })
            .transpose()?
            .unwrap_or(0);
        let mut messages = Vec::new();
        if params[0] != state
            && let Some(inbox_id) = inbox_id
        {
            let limit = params[1].as_u64().unwrap_or(100).clamp(1, 100);
            let query = self.invoke("Email/query", json!({
                "filter":{"inMailbox":inbox_id}, "sort":[{"property":"receivedAt","isAscending":false}],
                "limit":limit, "collapseThreads":false
            })).await?;
            let matched = ids(&query["ids"])?;
            if matched.len() > limit as usize {
                return Err("The mail server exceeded the requested inbox page size.".into());
            }
            (messages, _) = self.emails(&matched, false, false).await?;
            // A message may have been moved since the Email/query.
            messages.retain(|m| m["mailboxIds"][inbox_id] == true);
        }
        Ok(
            json!({"state":state,"mailboxEpoch":inbox_id,"inboxId":inbox_id,"unread":unread,"messages":messages}),
        )
    }

    pub async fn query(&self, params: &Value) -> JmapResult<Value> {
        let boxes = self.mailboxes().await?;
        let Some(filter) = filter(&params[0], &boxes) else {
            return Ok(json!({"items":[],"total":0}));
        };
        let position = params[1].as_u64().unwrap_or(0);
        let limit = params[2].as_u64().unwrap_or(50).clamp(1, 500);
        let result = self.invoke("Email/query",json!({"filter":filter,"sort":[{"property":"receivedAt","isAscending":false}],"collapseThreads":true,"position":position,"limit":limit,"calculateTotal":true})).await?;
        let matched = ids(&result["ids"])?;
        let (summaries, _) = self.emails(&matched, false, false).await?;
        let thread_ids = summaries
            .iter()
            .map(|m| required(m, "threadId").map(str::to_owned))
            .collect::<Result<Vec<_>, _>>()?;
        let (threads, _) = self
            .get("Thread/get", &thread_ids, &json!({}), false)
            .await?;
        let by_id: BTreeMap<_, _> = summaries.iter().map(|m| (string(&m["id"]), m)).collect();
        let mut counts = BTreeMap::new();
        let mut others = Vec::new();
        for t in &threads {
            let members = ids(&t["emailIds"])?;
            counts.insert(required(t, "id")?, members.len());
            others.extend(
                members
                    .into_iter()
                    .filter(|id| !by_id.contains_key(id.as_str())),
            );
        }
        let (remaining, _) = self.emails(&others, false, false).await?;
        let mut grouped: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for m in summaries.iter().chain(&remaining) {
            grouped
                .entry(string(&m["threadId"]))
                .or_default()
                .push(m.clone());
        }
        let mut rows = Vec::new();
        for id in &matched {
            if let Some(m) = by_id.get(id.as_str()) {
                let thread = string(&m["threadId"]);
                rows.push(row(
                    self.account,
                    m,
                    &grouped[thread],
                    *counts.get(thread).unwrap_or(&1),
                ));
            }
        }
        let end = position.saturating_add(matched.len() as u64);
        let total = result["total"].as_u64();
        let mut page = json!({"items":rows,"total":total.unwrap_or(end)});
        if !matched.is_empty() && total.map_or(matched.len() as u64 == limit, |total| end < total) {
            page["next"] = json!(end);
        }
        Ok(page)
    }

    pub async fn encryption_hints(&self, email: &str) -> JmapResult<Value> {
        let filter = filter(
            &json!({"view":"all","from":email}),
            &self.mailboxes().await?,
        )
        .unwrap();
        let query = self.invoke("Email/query",json!({"filter":filter,"sort":[{"property":"receivedAt","isAscending":false}],"limit":40})).await?;
        let (rows,_) = self.get("Email/get",&ids(&query["ids"])?,&json!({"properties":["id","threadId","from","to","cc","receivedAt","sentAt","keywords","mailboxIds","header:Autocrypt:all"]}),false).await?;
        let mut hints = Vec::new();
        for raw in rows {
            if array(&raw["from"]).len() != 1
                || !string(&raw["from"][0]["email"]).eq_ignore_ascii_case(email)
            {
                continue;
            }
            let mut headers = Vec::new();
            for v in array(&raw["header:Autocrypt:all"]) {
                // Unfold continuation lines before constructing a new header block.
                let value = string(v)
                    .trim_end()
                    .replace("\r\n ", " ")
                    .replace("\r\n\t", " ");
                if value.contains(['\n', '\r', '\0']) {
                    continue;
                }
                headers.push(format!("Autocrypt: {value}"));
            }
            if headers.is_empty() {
                headers.push("Content-Type: text/plain".into());
            }
            let block = format!("{}\r\n\r\n", headers.join("\r\n"));
            if block.len() <= 20 * 1024 {
                hints.push(json!({"message":message(self.account,&raw,false)?,"headers":BASE64_STANDARD.encode(block)}));
            }
        }
        Ok(json!(hints))
    }
}
