use crate::{
    MAX_MESSAGE, MailResult, array, field,
    folders::{Folder, wire},
    plain,
    transport::Session,
};
use async_imap::types::{Fetch, Flag};
use chrono::{SecondsFormat, Utc};
use futures_util::TryStreamExt;
use imap_proto::BodyStructure;
use mail_parser::{Address, MessageParser, MimeHeaders, PartType};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Deserialize, Serialize, Debug, PartialEq, Eq)]
pub struct Location(pub String, pub String, pub u32, pub u32);
impl Location {
    pub fn id(&self) -> String {
        serde_json::to_string(self).expect("serializable tuple")
    }
    pub fn parse(account: &str, id: &str) -> MailResult<Self> {
        let loc: Self = serde_json::from_str(id).map_err(|_| "Invalid message ID.")?;
        if loc.0 != account || loc.2 == 0 || loc.3 == 0 || loc.1.is_empty() || !plain(&loc.1) {
            return Err("Invalid message location for this account.".into());
        }
        Ok(loc)
    }
    pub async fn select(&self, session: &mut Session, edit: bool) -> MailResult<()> {
        let wire = wire(&self.1)?;
        let mailbox = if edit {
            session.select(&wire).await
        } else {
            session.examine(&wire).await
        }
        .map_err(|_| "This message's folder is unavailable.")?;
        if mailbox.uid_validity != Some(self.2) {
            return Err("The folder's UIDVALIDITY changed. Refresh mail before continuing.".into());
        }
        Ok(())
    }
}
pub fn quoted(s: &str) -> MailResult<String> {
    if !plain(s) {
        return Err("Invalid characters in IMAP argument.".into());
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}
fn addrs(addresses: Option<&Address>) -> Value {
    json!(
        addresses
            .into_iter()
            .flat_map(|a| a.iter())
            .filter_map(|a| Some(json!({"name":a.name().unwrap_or(""),"email":a.address()?})))
            .collect::<Vec<_>>()
    )
}

fn has_attachment(part: &BodyStructure) -> bool {
    use BodyStructure::*;
    match part {
        Multipart { bodies, .. } => bodies.iter().any(has_attachment),
        Basic { common, .. } | Text { common, .. } | Message { common, .. } => {
            if let Some(disposition) = &common.disposition {
                if disposition.ty.eq_ignore_ascii_case("attachment") {
                    return true;
                }
                if disposition.ty.eq_ignore_ascii_case("inline") {
                    return false;
                }
            }
            !common.ty.ty.eq_ignore_ascii_case("text")
                || common
                    .ty
                    .params
                    .as_ref()
                    .is_some_and(|p| p.iter().any(|(k, _)| k.eq_ignore_ascii_case("name")))
        }
    }
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 998
        && !id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '<' || c == '>')
}
pub(super) fn thread(account: &str, root: &str) -> String {
    json!([account, "thread", root]).to_string()
}
fn attachment_parts<'a>(
    mail: &'a mail_parser::Message<'a>,
) -> impl Iterator<Item = (usize, &'a mail_parser::MessagePart<'a>)> {
    mail.parts.iter().enumerate().filter(|(i, p)| {
        mail.attachments.contains(&(*i as u32))
            || (p.content_id().is_some()
                && matches!(p.body, PartType::InlineBinary(_) | PartType::Binary(_)))
    })
}
fn attachment_bytes<'a>(
    part: &'a mail_parser::MessagePart<'_>,
    raw: &'a [u8],
) -> MailResult<std::borrow::Cow<'a, [u8]>> {
    use mail_parser::{
        Encoding,
        decoders::{base64::base64_decode, quoted_printable::quoted_printable_decode},
    };
    if !matches!(part.body, PartType::Text(_) | PartType::Html(_)) {
        return Ok(part.contents().into());
    }
    // Text attachments keep their original charset when saved. MIME's display string is UTF-8.
    let encoded = raw
        .get(part.offset_body as usize..part.offset_end as usize)
        .ok_or("Invalid attachment boundaries.")?;
    Ok(match part.encoding {
        Encoding::None => encoded.into(),
        Encoding::Base64 => base64_decode(encoded)
            .ok_or("Invalid base64 attachment.")?
            .into(),
        Encoding::QuotedPrintable => quoted_printable_decode(encoded)
            .ok_or("Invalid quoted-printable attachment.")?
            .into(),
    })
}
fn unsubscribe(mail: &mail_parser::Message) -> Option<Value> {
    let header = mail.header_raw("List-Unsubscribe")?;
    let urls: Vec<_> = header
        .split('<')
        .skip(1)
        .filter_map(|s| s.split_once('>'))
        .map(|(s, _)| s.trim())
        .filter(|s| plain(s))
        .filter_map(|s| url::Url::parse(s).ok())
        .filter(|u| u.username().is_empty() && u.password().is_none())
        .collect();
    let url = urls
        .iter()
        .find(|u| u.scheme() == "https" && u.has_host())
        .or_else(|| urls.iter().find(|u| u.scheme() == "mailto"))?;
    let one_click = url.scheme() == "https"
        && mail
            .header_raw("List-Unsubscribe-Post")
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("List-Unsubscribe=One-Click"));
    Some(json!({"url":url.as_str(),"oneClick":one_click}))
}
pub fn attachment(blob_id: &str, raw: &[u8]) -> MailResult<Vec<u8>> {
    let (_, part): (String, usize) =
        serde_json::from_str(blob_id).map_err(|_| "Invalid attachment ID.")?;
    let mail = MessageParser::default()
        .parse(raw)
        .ok_or("Invalid MIME message.")?;
    attachment_parts(&mail)
        .find(|(i, _)| *i == part)
        .map(|(_, p)| attachment_bytes(p, raw).map(|b| b.into_owned()))
        .ok_or("Attachment unavailable.")?
}
pub(super) fn keywords(fetch: &Fetch) -> Value {
    let mut keys = json!({});
    for flag in fetch.flags() {
        let key = match flag {
            Flag::Seen => "$seen",
            Flag::Flagged => "$flagged",
            Flag::Answered => "$answered",
            Flag::Draft => "$draft",
            Flag::Deleted => "$deleted",
            Flag::Custom(name) => {
                if !name.starts_with('\\') {
                    keys[name.to_lowercase()] = json!(true);
                }
                continue;
            }
            _ => continue,
        };
        keys[key] = json!(true);
    }
    keys
}

fn protected_type(subtype: &str) -> bool {
    matches!(
        subtype.to_ascii_lowercase().as_str(),
        "signed"
            | "encrypted"
            | "pgp"
            | "pgp-encrypted"
            | "pgp-signature"
            | "pkcs7-mime"
            | "x-pkcs7-mime"
            | "pkcs7-signature"
            | "x-pkcs7-signature"
    )
}

fn protected_structure(part: &BodyStructure<'_>) -> bool {
    use BodyStructure::*;
    let common = match part {
        Multipart { common, bodies, .. } => {
            if bodies.iter().any(protected_structure) {
                return true;
            }
            common
        }
        Message { common, body, .. } => {
            if protected_structure(body) {
                return true;
            }
            common
        }
        Basic { common, .. } | Text { common, .. } => common,
    };
    protected_type(&common.ty.subtype)
        || common.ty.params.as_ref().is_some_and(|p| {
            p.iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("protected-headers"))
        })
}

fn message(
    fetch: &Fetch,
    loc: &Location,
    raw: &[u8],
    body: bool,
    drafts: bool,
) -> MailResult<Value> {
    let mail = MessageParser::default()
        .parse(raw)
        .ok_or("Malformed MIME message.")?;
    let refs: Vec<_> = mail
        .references()
        .as_text_list()
        .unwrap_or(&[])
        .iter()
        .map(|s| s.as_ref())
        .filter(|s| valid_id(s))
        .collect();
    let refs = &refs[refs.len().saturating_sub(50)..];
    let reply: Vec<_> = mail
        .in_reply_to()
        .as_text_list()
        .unwrap_or(&[])
        .iter()
        .map(|s| s.as_ref())
        .filter(|s| valid_id(s))
        .collect();
    let mid = mail.message_id().filter(|id| valid_id(id));
    let root = refs
        .first()
        .copied()
        .or_else(|| reply.first().copied())
        .or(mid);
    let id = loc.id();
    let mut keys = keywords(fetch);
    if drafts {
        keys["$draft"] = json!(true);
    }
    let sent = mail
        .date()
        .and_then(|d| chrono::DateTime::from_timestamp(d.to_timestamp(), 0))
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Millis, true));
    let received = fetch
        .internal_date()
        .map(|d| {
            d.with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Millis, true)
        })
        .or_else(|| sent.clone())
        .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".into());
    let text = (0..mail.text_body_count())
        .filter_map(|n| mail.body_text(n))
        .collect::<Vec<_>>()
        .join("\n");
    let protected = fetch.bodystructure().is_some_and(protected_structure)
        || mail
            .parts
            .iter()
            .filter_map(|p| p.content_type())
            .any(|ct| {
                ct.c_subtype.as_deref().is_some_and(protected_type)
                    || ct.attribute("protected-headers").is_some()
            })
        || text.contains("-----BEGIN PGP ");
    let preview = if protected {
        String::new()
    } else {
        text.lines()
            .filter(|s| !s.trim_start().starts_with('>'))
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(256)
            .collect()
    };
    let mut m = json!({"id":id,"accountId":loc.0,"threadId":root.map(|r|thread(&loc.0,r)).unwrap_or_else(||id.clone()),"subject":mail.subject().unwrap_or(""),
        "from":addrs(mail.from()),"to":addrs(mail.to()),"cc":addrs(mail.cc()),"bcc":addrs(mail.bcc()),"replyTo":addrs(mail.reply_to()),
        "receivedAt":received,"preview":preview,"keywords":keys,"mailboxIds":{(&loc.1):true},"size":fetch.size.unwrap_or(raw.len() as u32),
        "hasAttachment":fetch.bodystructure().is_some_and(has_attachment),"messageId":mid.into_iter().collect::<Vec<_>>(),"references":refs,"inReplyTo":reply});
    if protected {
        m["protectedPreview"] = json!(true);
    }
    if let Some(sent) = sent {
        m["sentAt"] = json!(sent);
    }
    if let Some(link) = unsubscribe(&mail) {
        m["unsubscribe"] = link;
    }
    if body {
        m["text"] = json!(text);
        let html = mail
            .html_body
            .iter()
            .filter_map(|i| match &mail.part(*i)?.body {
                PartType::Html(h) => Some(h.as_ref()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if !html.is_empty() {
            m["html"] = json!(html.join("\n"));
        }
        let mut files = Vec::new();
        for (i, p) in attachment_parts(&mail) {
            let typ = p
                .content_type()
                .map(|c| {
                    format!(
                        "{}/{}",
                        c.c_type,
                        c.c_subtype.as_deref().unwrap_or("octet-stream")
                    )
                })
                .unwrap_or_else(|| "application/octet-stream".into());
            let mut a = json!({"blobId":json!([id,i]).to_string(),"name":p.attachment_name().unwrap_or("attachment"),"type":typ,"size":attachment_bytes(p,raw)?.len()});
            if let Some(cid) = p.content_id() {
                a["cid"] = json!(cid);
            }
            if let Some(d) = p.content_disposition() {
                a["disposition"] = json!(d.c_type);
            }
            if !(a["disposition"] == "inline" && a["cid"].is_string()) {
                m["hasAttachment"] = json!(true);
            }
            files.push(a);
        }
        m["attachments"] = json!(files);
    }
    Ok(m)
}

pub async fn full(session: &mut Session, loc: &Location, limit: usize) -> MailResult<Fetch> {
    full_if_present(session, loc, limit)
        .await?
        .ok_or_else(|| "The message is no longer available.".into())
}

async fn full_if_present(
    session: &mut Session,
    loc: &Location,
    limit: usize,
) -> MailResult<Option<Fetch>> {
    loc.select(session, false).await?;
    let limit = limit.min(MAX_MESSAGE);
    let q = format!(
        "(UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[]<0.{}>)",
        limit + 1
    );
    let rows: Vec<_> = session
        .uid_fetch(loc.3.to_string(), q)
        .await
        .map_err(|_| "Could not request message.")?
        .try_collect()
        .await
        .map_err(|_| "Could not read message.")?;
    let Some(row) = rows
        .into_iter()
        .find(|r| r.uid == Some(loc.3) && r.body().is_some())
    else {
        return Ok(None);
    };
    let bytes = row.body().unwrap();
    if bytes.len() > limit || row.size.is_some_and(|n| n as usize > limit) {
        return Err("The message exceeds the download limit.".into());
    }
    if row.size != Some(bytes.len() as u32) {
        return Err("Incomplete message download.".into());
    }
    Ok(Some(row))
}

const META: &str =
    "(UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER] BODY.PEEK[TEXT]<0.1024>)";
pub(super) async fn metadata(
    session: &mut Session,
    account: &str,
    b: &Folder,
    validity: u32,
    uids: &[u32],
    gmail: bool,
) -> MailResult<Vec<Value>> {
    metadata_rows(
        session,
        account,
        b,
        validity,
        uids,
        b.role == Some("drafts"),
        gmail,
    )
    .await
}

pub(super) async fn metadata_rows(
    session: &mut Session,
    account: &str,
    b: &Folder,
    validity: u32,
    uids: &[u32],
    drafts: bool,
    gmail: bool,
) -> MailResult<Vec<Value>> {
    let mut rows = Vec::new();
    for chunk in uids.chunks(64) {
        let set = chunk
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let identities = if gmail {
            crate::gmail::identities(session, &set).await?
        } else {
            BTreeMap::new()
        };
        let mut stream = session
            .uid_fetch(set, META)
            .await
            .map_err(|_| "Could not request message metadata.")?;
        while let Some(fetch) = stream
            .try_next()
            .await
            .map_err(|_| "Could not read message metadata.")?
        {
            let Some(uid) = fetch.uid.filter(|u| chunk.contains(u)) else {
                continue;
            };
            let Some(headers) = fetch.header() else {
                continue;
            };
            let mut raw = headers.to_vec();
            raw.extend_from_slice(fetch.text().unwrap_or(&[]));
            let mut row = message(
                &fetch,
                &Location(account.into(), b.path.clone(), validity, uid),
                &raw,
                false,
                drafts,
            )?;
            if let Some(ids) = identities.get(&uid) {
                ids.apply(&mut row);
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

pub async fn messages(
    session: &mut Session,
    account: &str,
    boxes: &[Folder],
    ids: &Value,
    bodies: bool,
    gmail: bool,
) -> MailResult<Vec<Value>> {
    let mut result = Vec::new();
    let mut grouped: BTreeMap<(String, u32), Vec<u32>> = BTreeMap::new();
    for id in array(ids)? {
        let loc = Location::parse(account, id.as_str().ok_or("Invalid message ID.")?)?;
        let b = boxes
            .iter()
            .find(|b| b.path == loc.1)
            .ok_or("The folder no longer exists.")?;
        if bodies {
            let f = full(session, &loc, MAX_MESSAGE).await?;
            let mut row = message(&f, &loc, f.body().unwrap(), true, b.role == Some("drafts"))?;
            if gmail
                && let Some(ids) = crate::gmail::identities(session, &loc.3.to_string())
                    .await?
                    .get(&loc.3)
            {
                ids.apply(&mut row);
            }
            result.push(row);
        } else {
            grouped.entry((loc.1, loc.2)).or_default().push(loc.3);
        }
    }
    for ((path, v), uids) in grouped {
        Location(account.to_owned(), path.clone(), v, uids[0])
            .select(session, false)
            .await?;
        let b = boxes.iter().find(|b| b.path == path).unwrap();
        result.extend(metadata(session, account, b, v, &uids, gmail).await?);
    }
    Ok(result)
}
pub(super) fn query_date(v: &Value) -> MailResult<Option<chrono::DateTime<Utc>>> {
    let Some(s) = v.as_str() else { return Ok(None) };
    let date = chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.to_utc())
        .ok()
        .or_else(|| {
            chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
                .map(|d| d.and_utc())
        })
        .ok_or("Invalid search date.")?;
    Ok(Some(date))
}

pub(super) fn criteria(q: &Value) -> MailResult<String> {
    let mut terms = vec!["UNDELETED".to_owned()];
    if q["unread"] == true {
        terms.push("UNSEEN".into());
    }
    if q["view"] == "starred" {
        terms.push("FLAGGED".into());
    }
    for key in ["text", "from", "to", "subject"] {
        if let Some(v) = q[key].as_str().filter(|s| !s.is_empty()) {
            terms.push(format!("{} {}", key.to_uppercase(), quoted(v)?));
        }
    }
    // IMAP calendar-date searches ignore the message time zone. Search a superset on the
    // server, then apply the exact UTC instant bounds to the indexed INTERNALDATE locally.
    for (field, command, days) in [("after", "SINCE", -1), ("before", "BEFORE", 2)] {
        if let Some(date) =
            query_date(&q[field])?.and_then(|d| d.checked_add_signed(chrono::Duration::days(days)))
        {
            terms.push(format!("{command} {}", date.format("%d-%b-%Y")));
        }
    }
    let mut criteria = terms.join(" ");
    if !criteria.is_ascii() {
        criteria.insert_str(0, "CHARSET UTF-8 ");
    }
    Ok(criteria)
}

fn propagate_drafts(rows: &mut [Value]) {
    let drafts: HashSet<_> = rows
        .iter()
        .filter(|m| m["keywords"]["$draft"] == true)
        .filter_map(|m| m["emailId"].as_str().map(str::to_owned))
        .collect();
    for row in rows {
        if row["emailId"]
            .as_str()
            .is_some_and(|id| drafts.contains(id))
        {
            row["keywords"]["$draft"] = json!(true);
        }
    }
}

fn message_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    a["receivedAt"]
        .as_str()
        .cmp(&b["receivedAt"].as_str())
        .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
}

pub(super) fn summary(account: &str, id: &str, mut rows: Vec<Value>) -> Value {
    propagate_drafts(&mut rows);
    rows.sort_by(message_order);
    let latest = rows.last().unwrap();
    let mut seen = HashSet::new();
    let sent = rows.iter().any(|m| m["keywords"]["$draft"] != true);
    let from: Vec<_> = rows
        .iter()
        .rev()
        .filter(|m| !sent || m["keywords"]["$draft"] != true)
        .flat_map(|m| m["from"].as_array().into_iter().flatten())
        .filter(|a| seen.insert(a["email"].as_str().unwrap_or("").to_lowercase()))
        .collect();
    let mut item = json!({"id":id,"key":json!([account,id]).to_string(),"accountId":account,"subject":latest["subject"].as_str().filter(|s|!s.is_empty()).unwrap_or("(No subject)"),
        "from":from,"receivedAt":latest["receivedAt"],"preview":latest["preview"],"unread":rows.iter().any(|m|m["keywords"]["$seen"]!=true),
        "starred":rows.iter().any(|m|m["keywords"]["$flagged"]==true),"hasAttachment":rows.iter().any(|m|m["hasAttachment"]==true)});
    let mut shown = HashSet::new();
    rows.retain(|m| {
        m["emailId"]
            .as_str()
            .is_none_or(|id| shown.insert(id.to_owned()))
    });
    item["count"] = json!(rows.len());
    item["messages"] = Value::Array(rows);
    item
}
pub(super) use crate::index::query;

mod conversation;
pub use conversation::conversations;
