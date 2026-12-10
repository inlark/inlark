use crate::{MAX_MESSAGE, MailResult, array, field, plain, transport::Endpoint};
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::{
    Address, Message,
    address::Envelope,
    message::{Attachment, Mailbox, MultiPart, SinglePart, header::ContentType},
    transport::smtp::{
        commands::{Data, Mail, Rcpt},
        extension::{Extension, MailBodyParameter, MailParameter},
        response::Severity,
    },
};
use mail_parser::{HeaderName, MessageParser};
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn identities(account: &Value) -> MailResult<Vec<Value>> {
    let id = field(account, "id")?;
    let name = account["senderName"].as_str().unwrap_or("");
    let email = account["config"]["email"]
        .as_str()
        .or(account["email"].as_str())
        .ok_or("Missing account address.")?;
    let mut identities =
        vec![json!({"id":"default","accountId":id,"email":email,"name":name,"mayDelete":false})];
    for a in account["aliases"].as_array().into_iter().flatten() {
        identities.push(json!({"id":field(a,"id")?,"accountId":id,"email":field(a,"email")?,"name":a["name"].as_str().filter(|n|!n.is_empty()).unwrap_or(name),"mayDelete":true}));
    }
    Ok(identities)
}
fn identity(account: &Value, id: &str) -> MailResult<Value> {
    identities(account)?
        .into_iter()
        .find(|i| i["id"] == id)
        .ok_or("This sending identity is no longer available.".into())
}
fn mailbox(a: &Value) -> MailResult<Mailbox> {
    let name = a["name"].as_str().filter(|n| !n.is_empty());
    let email = field(a, "email")?;
    if !plain(email) || name.is_some_and(|s| !plain(s)) {
        return Err("Invalid email address or display name.".into());
    }
    Ok(Mailbox::new(
        name.map(str::to_owned),
        email.parse().map_err(|_| "Invalid email address.")?,
    ))
}
fn bracketed(id: &str) -> MailResult<String> {
    if id.is_empty()
        || id.len() > 998
        || id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '<' || c == '>')
    {
        return Err("Invalid Message-ID.".into());
    }
    Ok(format!("<{id}>"))
}
fn references(ids: &Value) -> MailResult<String> {
    ids.as_array()
        .into_iter()
        .flatten()
        .map(|v| bracketed(v.as_str().ok_or("Invalid reference.")?))
        .collect::<MailResult<Vec<_>>>()
        .map(|v| v.join(" "))
}
pub fn bytes(base64: &str) -> MailResult<Vec<u8>> {
    if base64.len() > MAX_MESSAGE.div_ceil(3) * 4 {
        return Err("Message exceeds the size limit.".into());
    }
    STANDARD
        .decode(base64)
        .map_err(|_| "Invalid base64 message data.".into())
}
pub fn validate_mime(raw: &[u8], id: &str, draft: bool) -> MailResult<()> {
    if raw.len() > MAX_MESSAGE {
        return Err("Message exceeds the size limit.".into());
    }
    let mail = MessageParser::default()
        .parse_headers(raw)
        .ok_or("Invalid message headers.")?;
    if mail.message_id() != Some(id) {
        return Err("The prepared Message-ID does not match the message.".into());
    }
    if !draft
        && mail.headers().iter().any(|h| {
            h.name == HeaderName::Bcc || h.name.as_str().eq_ignore_ascii_case("resent-bcc")
        })
    {
        return Err("The prepared message contains a blind-copy header.".into());
    }
    Ok(())
}
pub fn prepare(account: &Value, p: &Value, server_draft: bool) -> MailResult<Value> {
    let draft = &p[0];
    if draft["accountId"] != account["id"] {
        return Err("Draft belongs to another account.".into());
    }
    let sender = identity(account, field(draft, "identityId")?)?;
    let from = mailbox(&sender)?;
    let id = if let Some(id) = p[1].as_str() {
        id.to_owned()
    } else if server_draft {
        format!("{}@{}", uuid::Uuid::new_v4(), from.email.domain())
    } else {
        return Err("Missing outgoing Message-ID.".into());
    };
    let subject = draft["subject"].as_str().unwrap_or("");
    if !plain(subject) {
        return Err("Invalid message subject.".into());
    }
    let mut builder = Message::builder()
        .from(from.clone())
        .subject(subject)
        .message_id(Some(bracketed(&id)?));
    let mut recipients = Vec::new();
    let mut bcc = Vec::new();
    let mut seen = HashSet::new();
    for key in ["to", "cc", "bcc"] {
        for a in draft[key].as_array().into_iter().flatten() {
            let addr = mailbox(a)?;
            let email = addr.email.to_string();
            if seen.insert(email.to_lowercase()) {
                recipients.push(email.clone());
                if key == "bcc" {
                    bcc.push(email);
                }
            }
            builder = match key {
                "to" => builder.to(addr),
                "cc" => builder.cc(addr),
                _ => builder.bcc(addr),
            };
        }
    }
    if server_draft {
        builder = builder.keep_bcc();
        // An unsent draft may have no recipients. The builder's private envelope is discarded.
        if recipients.is_empty() {
            builder = builder.envelope(
                Envelope::new(Some(from.email.clone()), vec![from.email.clone()])
                    .map_err(|_| "Invalid draft sender.")?,
            );
        }
    } else if recipients.is_empty() {
        return Err("Choose at least one recipient.".into());
    }
    let raw = if let Some(prebuilt) = p[2].as_str() {
        bytes(prebuilt)?
    } else {
        if matches!(draft["encryption"].as_str(), Some("sign" | "encrypt"))
            || draft["encryptionRequired"] == true
        {
            return Err("Protected MIME is required for this draft.".into());
        }
        let reply = references(&draft["inReplyTo"])?;
        let refs = references(&draft["references"])?;
        if !reply.is_empty() {
            builder = builder.in_reply_to(reply);
        }
        if !refs.is_empty() {
            builder = builder.references(refs);
        }
        let text = SinglePart::plain(draft["text"].as_str().unwrap_or("").to_owned());
        let html = draft["html"].as_str().filter(|s| !s.is_empty());
        let mut files = Vec::new();
        let mut inline = Vec::new();
        let mut total =
            subject.len() + draft["text"].as_str().map_or(0, str::len) + html.map_or(0, str::len);
        for a in draft["attachments"].as_array().into_iter().flatten() {
            let name = field(a, "name")?;
            if !plain(name) {
                return Err("Invalid attachment name.".into());
            }
            let typ = a["type"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("application/octet-stream")
                .parse::<ContentType>()
                .map_err(|_| "Invalid attachment type.")?;
            let data = bytes(field(a, "data")?)?;
            total = total.saturating_add(data.len());
            if total > MAX_MESSAGE {
                return Err("Message exceeds the size limit.".into());
            }
            if let Some(cid) = a["cid"].as_str() {
                bracketed(cid)?;
                inline.push(
                    Attachment::new_inline_with_name(cid.into(), name.into()).body(data, typ),
                );
            } else {
                files.push(Attachment::new(name.into()).body(data, typ));
            }
        }
        let built = if let Some(html) = html {
            let rich = SinglePart::html(html.to_owned());
            let alt = if inline.is_empty() {
                MultiPart::alternative().singlepart(text).singlepart(rich)
            } else {
                let related = inline
                    .into_iter()
                    .fold(MultiPart::related().singlepart(rich), |m, f| {
                        m.singlepart(f)
                    });
                MultiPart::alternative().singlepart(text).multipart(related)
            };
            if files.is_empty() {
                builder.multipart(alt)
            } else {
                builder.multipart(
                    files
                        .into_iter()
                        .fold(MultiPart::mixed().multipart(alt), |m, f| m.singlepart(f)),
                )
            }
        } else {
            files.extend(inline);
            if files.is_empty() {
                builder.singlepart(text)
            } else {
                builder.multipart(
                    files
                        .into_iter()
                        .fold(MultiPart::mixed().singlepart(text), |m, f| m.singlepart(f)),
                )
            }
        };
        built
            .map_err(|_| "Could not compose the MIME message.")?
            .formatted()
    };
    validate_mime(&raw, &id, server_draft)?;
    Ok(
        json!({"messageId":id,"mime":STANDARD.encode(raw),"envelope":{"from":from.email.to_string(),"to":recipients,"bcc":bcc}}),
    )
}

fn rejected(reason: impl AsRef<str>) -> String {
    format!("submissionRejected: {}", reason.as_ref())
}
pub async fn submit(account: &Value, credentials: &Value, p: &Value) -> MailResult<Value> {
    let out = &p[0];
    let (from, recipients, raw) = (|| {
        let sender = identity(account, p[1].as_str().ok_or("Missing identity.")?)?;
        let envelope = &out["envelope"];
        let from: Address = field(envelope, "from")?
            .parse()
            .map_err(|_| "Invalid sender.")?;
        if !from
            .to_string()
            .eq_ignore_ascii_case(field(&sender, "email")?)
        {
            return Err("Sending identity changed.".into());
        }
        let recipients: Vec<Address> = array(&envelope["to"])?
            .iter()
            .map(|r| {
                r.as_str()
                    .ok_or("Invalid recipient.")?
                    .parse()
                    .map_err(|_| "Invalid recipient.")
            })
            .collect::<Result<_, _>>()?;
        if recipients.is_empty() {
            return Err("No recipients.".into());
        }
        let raw = bytes(field(out, "mime")?)?;
        validate_mime(&raw, field(out, "messageId")?, false)?;
        Ok((from, recipients, raw))
    })()
    .map_err(|e: String| rejected(e))?;
    let endpoint = Endpoint::new(account, credentials, "outgoing").map_err(rejected)?;
    let mut client = tokio::time::timeout(crate::transport::TIMEOUT, endpoint.smtp())
        .await
        .map_err(|_| rejected("Outgoing login timed out."))?
        .map_err(|e| {
            if e.starts_with("outgoingDisabled:") {
                e
            } else {
                rejected(e)
            }
        })?;
    let mut options = Vec::new();
    if !from.to_string().is_ascii() || recipients.iter().any(|r| !r.to_string().is_ascii()) {
        if !client
            .server_info()
            .supports_feature(Extension::SmtpUtfEight)
        {
            return Err(rejected(
                "The server does not accept international email addresses.",
            ));
        }
        options.push(MailParameter::SmtpUtfEight);
    }
    if !raw.is_ascii() {
        if !client
            .server_info()
            .supports_feature(Extension::EightBitMime)
        {
            return Err(rejected("The server does not accept 8-bit MIME."));
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
    }
    let envelope = async {
        let reply = client
            .command(Mail::new(Some(from), options))
            .await
            .map_err(|_| rejected("The server did not accept the envelope sender."))?;
        if !reply.has_code(250) {
            return Err(rejected("Unexpected sender reply."));
        }
        let mut accepted = Vec::new();
        let mut refused = Vec::new();
        for recipient in recipients {
            match client.command(Rcpt::new(recipient.clone(), vec![])).await {
                Ok(reply) if matches!(reply.code().severity, Severity::PositiveCompletion) => {
                    accepted.push(recipient.to_string());
                }
                Err(err) if err.is_transient() || err.is_permanent() => {
                    let reason = format!("Recipient refused (SMTP {}).", err.status().unwrap());
                    refused.push(json!({"email": recipient.to_string(), "reason": reason}));
                }
                _ => return Err(rejected("The envelope could not be completed.")),
            }
        }
        if accepted.is_empty() {
            return Err(rejected("All recipients were refused."));
        }
        let reply = client
            .command(Data)
            .await
            .map_err(|_| rejected("The server refused to receive the message."))?;
        if !reply.has_code(354) {
            return Err(rejected("Unexpected DATA reply."));
        }
        Ok((accepted, refused))
    };
    let (accepted, refused) = tokio::time::timeout(crate::transport::TIMEOUT, envelope)
        .await
        .map_err(|_| rejected("The envelope timed out before delivery."))??;
    // Once DATA bytes can have reached the server, only its final response can prove the outcome.
    let outcome = tokio::time::timeout(crate::transport::TIMEOUT, client.message(&raw)).await;
    match outcome {
        Ok(Ok(reply)) if reply.has_code(250)=>Ok(json!({"accepted":accepted,"rejected":refused})),
        Ok(Err(err)) if err.is_permanent() || err.is_transient()=>Err(rejected("The server rejected the message after DATA.")),
        _=>Err("submissionUncertain: The server did not confirm delivery. Check Sent before sending again.".into())
    }
}
