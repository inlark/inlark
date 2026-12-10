//! IMAP/SMTP provider behind the native mail service's positional JSON boundary.
mod arrival;
mod certificate;
mod certificates;
mod folders;
mod gmail;
mod index;
mod mutate;
mod read;
mod send;
mod transport;

pub use index::cached_query;

use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::TryStreamExt;
use mail_parser::MessageParser;
use read::Location;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;
use transport::{Endpoint, Session, TIMEOUT};

type MailResult<T> = Result<T, String>;
const MAX_MESSAGE: usize = 100 * 1024 * 1024;
fn field<'a>(v: &'a Value, k: &str) -> MailResult<&'a str> {
    v[k].as_str()
        .ok_or_else(|| format!("Missing or invalid field {k}."))
}
fn array(v: &Value) -> MailResult<&Vec<Value>> {
    v.as_array().ok_or("Expected an array.".into())
}
fn plain(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

struct MutationIndex<'a> {
    account: &'a Value,
    changes: &'a Value,
}

impl Drop for MutationIndex<'_> {
    fn drop(&mut self) {
        // A concurrent query can cache server state between the first invalidation and
        // the tagged response. Fence that query even when the network operation times out.
        // Keep the server's actual mutation outcome if the cache is temporarily unavailable.
        let _ = index::invalidate_messages(self.account, self.changes);
    }
}

pub async fn call(
    account: &Value,
    credentials: &Value,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    array(params)?;
    if method == "submit" {
        return send::submit(account, credentials, params).await;
    }
    tokio::time::timeout(
        Duration::from_secs(180),
        dispatch(account, credentials, method, params),
    )
    .await
    .map_err(|_| {
        "The mail operation timed out. Refresh to see the server's current state.".to_owned()
    })?
}
async fn incoming(account: &Value, creds: &Value) -> MailResult<Session> {
    tokio::time::timeout(TIMEOUT, Endpoint::new(account, creds, "incoming")?.imap())
        .await
        .map_err(|_| "The incoming login timed out.")?
}
async fn outgoing(account: &Value, creds: &Value) -> MailResult<()> {
    let endpoint = Endpoint::new(account, creds, "outgoing")?;
    tokio::time::timeout(TIMEOUT, endpoint.smtp())
        .await
        .map_err(|_| "The outgoing login timed out.")??;
    Ok(())
}
fn check(result: MailResult<()>, account: &Value) -> Value {
    match result {
        Ok(()) => json!({"ok":true}),
        Err(e) if e.starts_with("imapDisabled:") => {
            let personal = account["config"]["outgoing"]["host"]
                .as_str()
                .is_some_and(|host| {
                    host.trim_end_matches('.')
                        .eq_ignore_ascii_case("smtp-mail.outlook.com")
                });
            let fix = if personal {
                "outlookImap"
            } else {
                "microsoftImapAdmin"
            };
            json!({"ok":false,"error":e,"fix":fix})
        }
        Err(e) => json!({"ok":false,"error":e}),
    }
}
fn discover(email: &str) -> MailResult<Value> {
    let parsed: lettre::Address = email.parse().map_err(|_| "Enter a valid email address.")?;
    let domain = parsed.domain().to_lowercase();
    let candidate = match domain.as_str() {
        "gmail.com" | "googlemail.com" => {
            Some(("Gmail", "imap.gmail.com", "smtp.gmail.com", 465, "tls"))
        }
        "outlook.com" | "hotmail.com" | "live.com" | "msn.com" => Some((
            "Outlook.com",
            "outlook.office365.com",
            "smtp-mail.outlook.com",
            587,
            "starttls",
        )),
        d if d.ends_with(".onmicrosoft.com") => Some((
            "Microsoft 365",
            "outlook.office365.com",
            "smtp.office365.com",
            587,
            "starttls",
        )),
        _ => None,
    };
    Ok(
        json!({"email":email,"domain":domain,"candidates":candidate.into_iter().map(|(provider,imap,smtp,port,security)|json!({
        "protocol":"imap","source":"directory","provider":provider,"incoming":{"host":imap,"username":email,"security":"tls","port":993},
        "outgoing":{"host":smtp,"username":email,"port":port,"security":security}})).collect::<Vec<_>>()}),
    )
}
async fn dispatch(
    account: &Value,
    credentials: &Value,
    method: &str,
    p: &Value,
) -> MailResult<Value> {
    match method {
        "discover" => return discover(p[0].as_str().ok_or("Missing email address.")?),
        "invalidateIndex" => {
            index::invalidate(account)?;
            return Ok(Value::Null);
        }
        "close" | "dispose" => {
            index::close(account);
            return Ok(Value::Null);
        }
        "getStateToken" => return Ok(Value::Null),
        "submissionExists" => return Ok(json!(false)),
        "identities" => return Ok(json!(send::identities(account)?)),
        "prepareSubmission" => return send::prepare(account, p, false),
        "inspectCertificate" => {
            return certificate::inspect(account, p[0].as_str().ok_or("Missing server side.")?)
                .await;
        }
        "verifyOutgoing" => {
            outgoing(account, credentials).await?;
            return Ok(Value::Null);
        }
        "testConnection" => {
            let (incoming, smtp) = tokio::join!(
                async {
                    let mut session = incoming(account, credentials).await?;
                    let list = folders::list(&mut session, &account["folders"]).await?;
                    Ok(folders::review(&list, &account["folders"]))
                },
                outgoing(account, credentials)
            );
            let mut result = json!({"outgoing":check(smtp,account)});
            match incoming {
                Ok(f) => {
                    result["incoming"] = json!({"ok":true});
                    result["folders"] = f;
                }
                Err(e) => result["incoming"] = check(Err(e), account),
            }
            for side in ["incoming", "outgoing"] {
                if !credentials["accessToken"].is_string()
                    && result[side]["error"]
                        .as_str()
                        .is_some_and(|e| e.contains("TLS") || e.contains("certificate"))
                    && let Ok(cert) = certificate::inspect(account, side).await
                    && !cert.is_null()
                {
                    result[side]["certificate"] = cert;
                }
            }
            return Ok(result);
        }
        "fileSentCopy"
            if account["serverSentCopy"] == true
                || account["config"]["outgoing"]["host"]
                    .as_str()
                    .is_some_and(|s| transport::google(s) || transport::microsoft(s)) =>
        {
            return Ok(json!("server"));
        }
        "upload" => return Err("IMAP draft attachments must include their staged bytes.".into()),
        "arrivalSnapshot"
        | "connect"
        | "mailboxes"
        | "query"
        | "conversation"
        | "messages"
        | "conversationMetadata"
        | "folderMappings"
        | "setFolderMappings"
        | "folder"
        | "update"
        | "download"
        | "rawMessage"
        | "fileSentCopy"
        | "createDraft"
        | "encryptionHints" => (),
        _ => return Err(format!("Unsupported IMAP provider method {method}.")),
    }
    let id = field(account, "id")?;
    let mut session = incoming(account, credentials).await?;
    if method == "connect" {
        let caps = session
            .capabilities()
            .await
            .map_err(|_| "Could not read incoming capabilities.")?;
        let incoming = &account["config"]["incoming"];
        // UIDVALIDITY is guaranteed only within one mail store. A connection edit may point
        // the same email address at a different server with an overlapping UID namespace.
        let origin = json!([
            field(incoming, "host")?
                .trim_end_matches('.')
                .to_ascii_lowercase(),
            incoming["port"],
            field(incoming, "username")?
        ])
        .to_string();
        let fingerprint = ring::digest::digest(&ring::digest::SHA256, origin.as_bytes());
        let scope = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(fingerprint.as_ref());
        let cid = field(account, "connectionId")?;
        let email = field(&account["config"], "email")?;
        let mut a = json!({
            "id":json!([cid,"imap",scope]).to_string(),"connectionId":cid,"remoteId":"imap","protocol":"imap",
            "email":email,"name":account["name"].as_str().filter(|s|!s.is_empty()).unwrap_or(email),
            "color":"#a69aef","status":"connected"
        });
        if !caps.has_str("MOVE") {
            a["limits"]["move"] = json!("The server does not support safe moves (MOVE).");
        }
        if !caps.has_str("UIDPLUS") {
            a["limits"]["destroy"] =
                json!("The server does not support targeted deletion (UIDPLUS).");
        }
        let _ = folders::list(&mut session, &account["folders"]).await?;
        return Ok(json!([a]));
    }
    if method == "rawMessage" || method == "download" {
        let (mid, limit) = if method == "rawMessage" {
            (
                p[0].as_str().ok_or("Invalid message ID.")?.to_owned(),
                p[1].as_u64().unwrap_or(MAX_MESSAGE as u64) as usize,
            )
        } else {
            let (id, _): (String, usize) = serde_json::from_str(field(&p[0], "blobId")?)
                .map_err(|_| "Invalid attachment ID.")?;
            (id, MAX_MESSAGE)
        };
        let row = read::full(&mut session, &mutate::resolve(account, &mid)?, limit).await?;
        let raw = row.body().ok_or("Message body unavailable.")?;
        if method == "rawMessage" {
            return Ok(json!(STANDARD.encode(raw)));
        }
        let data = read::attachment(field(&p[0], "blobId")?, raw)?;
        if data.len() > p[1].as_u64().unwrap_or(MAX_MESSAGE as u64) as usize {
            return Err("Attachment exceeds download limit.".into());
        }
        return Ok(json!(STANDARD.encode(data)));
    }
    let changes = match method {
        "update" => Some(p),
        "folder" | "setFolderMappings" | "createDraft" | "fileSentCopy" => Some(&Value::Null),
        _ => None,
    };
    let _mutation_index = if let Some(changes) = changes {
        index::invalidate_messages(account, changes)?;
        Some(MutationIndex { account, changes })
    } else {
        None
    };
    if method == "setFolderMappings" {
        return folders::mappings(&mut session, &p[0]).await;
    }
    let boxes = folders::list(&mut session, &account["folders"]).await?;
    let gmail = matches!(
        method,
        "arrivalSnapshot"
            | "query"
            | "conversation"
            | "conversationMetadata"
            | "messages"
            | "encryptionHints"
    ) && gmail::supported(&mut session).await?;
    match method {
        "mailboxes" => folders::mailboxes(&mut session, &boxes, id).await,
        "folderMappings" => Ok(folders::review(&boxes, &account["folders"])),
        "folder" => {
            folders::change(&mut session, &boxes, p).await?;
            Ok(Value::Null)
        }
        "arrivalSnapshot" => {
            let mut snapshot = arrival::snapshot(&mut session, id, &boxes, p, gmail).await?;
            if let Some(rows) = snapshot["messages"]
                .as_array_mut()
                .filter(|v| !v.is_empty())
            {
                index::Index::open(account)?.observe(rows, gmail)?;
            }
            Ok(snapshot)
        }
        "query" => read::query(&mut session, account, &boxes, p, gmail).await,
        "conversation" => Ok(json!(
            read::conversations(&mut session, account, &boxes, &json!([p[0]]), true, gmail).await?
        )),
        "conversationMetadata" => Ok(json!(
            read::conversations(&mut session, account, &boxes, &p[0], false, gmail).await?
        )),
        "messages" => {
            let mut ids = Vec::new();
            let mut original = BTreeMap::new();
            for mid in array(&p[0])? {
                let location =
                    mutate::resolve(account, mid.as_str().ok_or("Invalid message ID.")?)?.id();
                original.insert(location.clone(), mid);
                ids.push(location);
            }
            let mut rows =
                read::messages(&mut session, id, &boxes, &json!(ids), p[1] == true, gmail).await?;
            index::Index::open(account)?.observe(&mut rows, gmail)?;
            for row in &mut rows {
                if let Some(old) = row["id"].as_str().and_then(|id| original.get(id)) {
                    row["id"] = (*old).clone();
                }
            }
            Ok(json!(rows))
        }
        "update" => mutate::update(&mut session, account, &boxes, p).await,
        "fileSentCopy" | "createDraft" => {
            let draft = method == "createDraft";
            let role = if draft { "drafts" } else { "sent" };
            let folder = boxes
                .iter()
                .find(|f| f.role == Some(role))
                .ok_or_else(|| format!("Choose a {role} folder first."))?;
            let out = if draft {
                send::prepare(account, p, true)?
            } else {
                p[0].clone()
            };
            append(&mut session, id, &folder.path, &out, draft).await
        }
        "encryptionHints" => {
            let address = p[0].as_str().ok_or("Missing sender address.")?;
            let page = read::query(
                &mut session,
                account,
                &boxes,
                &json!([{"view":"all","from":address},0,20]),
                gmail,
            )
            .await?;
            let mut hints = Vec::new();
            for m in array(&page["items"])?
                .iter()
                .flat_map(|c| c["messages"].as_array().into_iter().flatten())
            {
                if !m["from"].as_array().into_iter().flatten().any(|a| {
                    a["email"]
                        .as_str()
                        .is_some_and(|e| e.eq_ignore_ascii_case(address))
                }) {
                    continue;
                }
                let loc = Location::parse(id, field(m, "id")?)?;
                loc.select(&mut session, false).await?;
                let rows: Vec<_> = session
                    .uid_fetch(loc.3.to_string(), "(UID BODY.PEEK[HEADER]<0.65537>)")
                    .await
                    .map_err(|_| "Cannot request headers.")?
                    .try_collect()
                    .await
                    .map_err(|_| "Cannot read headers.")?;
                if let Some(h) = rows
                    .iter()
                    .filter(|f| f.uid == Some(loc.3))
                    .find_map(|f| f.header())
                    .filter(|h| h.len() <= 65536)
                {
                    hints.push(json!({"message":m,"headers":STANDARD.encode(h)}));
                }
                if hints.len() >= 20 {
                    break;
                }
            }
            Ok(json!(hints))
        }
        _ => Err("Unknown IMAP method.".into()),
    }
}
async fn exact_message(
    session: &mut Session,
    mid: &str,
    uid_next: Option<u32>,
) -> MailResult<Vec<u32>> {
    let term = read::quoted(&format!("<{mid}>"))?;
    let candidates = mutate::search(session, &format!("HEADER Message-ID {term}")).await?;
    let mut matches = Vec::new();
    for uid in candidates {
        let rows: Vec<_> = session
            .uid_fetch(uid.to_string(), "(UID BODY.PEEK[HEADER])")
            .await
            .map_err(|_| "Cannot check Message-ID.")?
            .try_collect()
            .await
            .map_err(|_| "Cannot check Message-ID.")?;
        let headers = rows
            .iter()
            .filter(|f| f.uid == Some(uid))
            .find_map(|f| f.header())
            .ok_or("Could not verify the matching Message-ID.")?;
        let mail = MessageParser::default()
            .parse_headers(headers)
            .ok_or("Could not verify the matching Message-ID.")?;
        if mail.message_id() == Some(mid) {
            matches.push(uid);
        }
    }
    if let Some(next) = uid_next.filter(|n| *n > 1) {
        // Some servers index HEADER searches asynchronously. Inspect recent live envelopes as well.
        let envelopes = session
            .uid_fetch(
                format!("{}:*", next.saturating_sub(200).max(1)),
                "(UID ENVELOPE)",
            )
            .await
            .map_err(|_| "Cannot check recent Message-IDs.")?
            .try_collect::<Vec<_>>()
            .await
            .map_err(|_| "Cannot check recent Message-IDs.")?;
        let expected = format!("<{mid}>");
        for row in envelopes {
            if let Some(uid) = row.uid
                && let Some(entry) = row.envelope().and_then(|e| e.message_id.as_deref())
                && (entry == expected.as_bytes() || entry == mid.as_bytes())
            {
                matches.push(uid);
            }
        }
    }
    matches.sort_unstable();
    matches.dedup();
    Ok(matches)
}
async fn append(
    session: &mut Session,
    account: &str,
    path: &str,
    out: &Value,
    draft: bool,
) -> MailResult<Value> {
    static APPENDS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = APPENDS.lock().await;
    let mid = field(out, "messageId")?;
    let raw = send::bytes(field(out, "mime")?)?;
    send::validate_mime(&raw, mid, draft)?;
    let wire = folders::wire(path)?;
    let selected = session
        .select(&wire)
        .await
        .map_err(|_| "Cannot open the destination folder.")?;
    let validity = selected
        .uid_validity
        .filter(|v| *v != 0)
        .ok_or("Missing UIDVALIDITY.")?;
    let mut before = exact_message(session, mid, selected.uid_next).await?;
    if !draft && before.is_empty() {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let fresh = session
            .select(&wire)
            .await
            .map_err(|_| "Cannot recheck Sent.")?;
        if fresh.uid_validity != Some(validity) {
            return Err("Sent UIDVALIDITY changed while checking the copy.".into());
        }
        before = exact_message(session, mid, fresh.uid_next).await?;
    }
    if !before.is_empty() {
        if !draft {
            return Ok(json!("server"));
        }
        if before.len() != 1 {
            return Err("Ambiguous draft Message-ID.".into());
        }
        let loc = Location(account.into(), path.into(), validity, before[0]);
        if read::full(session, &loc, MAX_MESSAGE).await?.body() == Some(raw.as_slice()) {
            return Ok(json!(loc.id()));
        }
        return Err("A different draft already uses this Message-ID.".into());
    }
    let flags = if draft {
        "(\\Draft \\Seen)"
    } else {
        "(\\Seen)"
    };
    let appended = append_literal(session, &wire, flags, &raw).await?;
    if !draft {
        return Ok(json!("filed"));
    }
    if let Some((generation, uid)) = appended {
        return Ok(json!(
            Location(account.into(), path.into(), generation, uid).id()
        ));
    }
    let fresh = session
        .select(&wire)
        .await
        .map_err(|_| "Cannot recheck the saved draft.")?;
    if fresh.uid_validity != Some(validity) {
        return Err("Drafts UIDVALIDITY changed during the append.".into());
    }
    let found = exact_message(session, mid, fresh.uid_next).await?;
    if found.len() != 1 {
        return Err("The server did not confirm the saved draft's UID.".into());
    }
    Ok(json!(
        Location(account.into(), path.into(), validity, found[0]).id()
    ))
}

pub fn remove_account(profile: &std::path::Path, account: &str) -> Result<(), String> {
    index::remove_account(profile, account)?;
    mutate::remove_account(profile, account)
}

async fn append_literal(
    session: &mut Session,
    path: &str,
    flags: &str,
    raw: &[u8],
) -> MailResult<Option<(u32, u32)>> {
    use imap_proto::{Response, ResponseCode, Status, UidSetMember};
    use tokio::io::AsyncWriteExt;
    let cmd = format!("APPEND {} {flags} {{{}}}", read::quoted(path)?, raw.len());
    let tag = session
        .run_command(&cmd)
        .await
        .map_err(|_| "Could not request an IMAP append.")?;
    let uncertain = "filingUncertain: The server did not confirm the append. Check the destination before retrying.";
    let mut sent = false;
    loop {
        let response = session
            .read_response()
            .await
            .map_err(|_| uncertain)?
            .ok_or(uncertain)?;
        match response.parsed() {
            Response::Continue { .. } if !sent => {
                let stream = session.get_mut();
                stream.write_all(raw).await.map_err(|_| uncertain)?;
                stream.write_all(b"\r\n").await.map_err(|_| uncertain)?;
                stream.flush().await.map_err(|_| uncertain)?;
                sent = true;
            }
            Response::Done {
                tag: t,
                status,
                code,
                ..
            } if *t == tag => {
                if *status != Status::Ok {
                    return Err("The server refused the IMAP append.".into());
                }
                if !sent {
                    return Err("The server did not receive the message literal.".into());
                }
                return Ok(match code {
                    Some(ResponseCode::AppendUid(v, uids)) if *v != 0 => match uids.as_slice() {
                        [UidSetMember::Uid(n)] if *n != 0 => Some((*v, *n)),
                        _ => None,
                    },
                    _ => None,
                });
            }
            Response::Data {
                status: Status::Bye,
                ..
            }
            | Response::Continue { .. } => return Err(uncertain.into()),
            _ => (),
        }
    }
}
