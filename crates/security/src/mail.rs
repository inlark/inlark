use std::collections::BTreeSet;

use crate::{
    MAX_MESSAGE, address, arr, decode, discovery, field, pgp,
    state::{Identity, State},
    vault::Session,
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use mail_builder::{MessageBuilder, mime::MimePart};
use mail_parser::{Message, MessageParser, MessagePart, MimeHeaders};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

pub fn safe_header(v: &str) -> Result<&str> {
    ensure!(
        v.len() <= 8192 && !v.chars().any(|c| c.is_control()),
        "Invalid mail header."
    );
    Ok(v)
}
fn addresses(value: &Value) -> Result<Vec<(String, String)>> {
    arr(value)?
        .iter()
        .map(|a| {
            Ok((
                safe_header(a["name"].as_str().unwrap_or(""))?.into(),
                address(field(a, "email")?)?,
            ))
        })
        .collect()
}
fn id(s: &str) -> Result<String> {
    let val = s
        .strip_prefix('<')
        .and_then(|v| v.strip_suffix('>'))
        .unwrap_or(s);
    ensure!(
        !val.is_empty()
            && val.len() <= 990
            && !val
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "<>".contains(c)),
        "Invalid mail identifier."
    );
    Ok(val.into())
}
fn ids(v: &Value) -> Result<Vec<String>> {
    if v.is_null() {
        return Ok(Vec::new());
    }
    arr(v)?
        .iter()
        .map(|v| id(v.as_str().context("Invalid message reference.")?))
        .collect()
}

pub fn readiness(
    state: &mut State,
    own: Option<&Identity>,
    emails: &[String],
    unlocked: bool,
) -> Result<Value> {
    let mut recipients = Vec::new();
    let mut seen = BTreeSet::new();
    let own = own.filter(|i| i.enabled);
    for email in emails {
        let email = address(email)?;
        if !seen.insert(email.clone()) {
            continue;
        }
        if let Some(own) = own {
            // A previously accepted key remains available when the directory is offline.
            let _ = discovery::discover(state, &email, false);
            recipients.push(state.recipient(&email, own)?);
        } else {
            recipients
                .push(json!({"email":email,"status":"missing","confirmed":false,"prefers":false}));
        }
    }
    let sender = unlocked
        && own.is_some_and(|i| {
            state
                .key(&i.email, &i.fingerprint)
                .is_ok_and(|k| k.problem().is_none())
                && state
                    .private(&i.fingerprint)
                    .is_ok_and(|c| pgp::signer(&c).is_ok())
        });
    let recommend = sender
        && own.is_some_and(|i| i.prefer)
        && !recipients.is_empty()
        && recipients
            .iter()
            .all(|r| r["status"] == "ready" && r["prefers"] == true);
    Ok(json!({"senderReady":sender,"recommend":recommend,"recipients":recipients}))
}

pub fn compose(state: &mut State, params: &[Value]) -> Result<Value> {
    let [draft, identity, message_id, attachments, server] = params else {
        bail!("Invalid compose parameters.")
    };
    let server = server.as_bool().context("Missing server draft flag.")?;
    let account = field(draft, "accountId")?;
    let identity_id = field(draft, "identityId")?;
    ensure!(
        account == field(identity, "accountId")? && identity_id == field(identity, "id")?,
        "Draft and identity differ."
    );
    let own = state.own(account, identity_id, field(identity, "email")?)?;
    ensure!(own.enabled, "Enable encryption for this identity first.");
    let mode = if draft["encryption"].is_null() {
        "none"
    } else {
        field(draft, "encryption")?
    };
    ensure!(
        mode == "encrypt" || (matches!(mode, "sign" | "none") && !server),
        "Choose a protected message format."
    );
    ensure!(
        mode == "encrypt"
            || draft["encryptionRequired"] != true
            || draft["downgradeConfirmed"] == true,
        "Confirm the change from encrypted mail."
    );
    let public = state.key(&own.email, &own.fingerprint)?;
    let usable = public.problem().is_none();
    ensure!(
        mode == "none" || usable,
        "The sender key is expired, revoked or unusable."
    );
    let cert = public.cert()?;

    let to = addresses(&draft["to"])?;
    let cc = addresses(&draft["cc"])?;
    let bcc = addresses(&draft["bcc"])?;
    let mut outer = MessageBuilder::new()
        .from((
            safe_header(field(identity, "name")?)?.to_owned(),
            own.email.clone(),
        ))
        .subject(safe_header(field(draft, "subject")?)?)
        .message_id(id(message_id.as_str().context("Missing Message-ID.")?)?);
    if !to.is_empty() {
        outer = outer.to(to.clone());
    }
    if !cc.is_empty() {
        outer = outer.cc(cc.clone());
    }
    let replies = ids(&draft["inReplyTo"])?;
    let refs = ids(&draft["references"])?;
    if !replies.is_empty() {
        outer = outer.in_reply_to(replies);
    }
    if !refs.is_empty() {
        outer = outer.references(refs);
    }
    let mut body = MessageBuilder::new()
        .text_body(field(draft, "text")?)
        .html_body(field(draft, "html")?);
    let mut total = field(draft, "text")?.len() + field(draft, "html")?.len();
    let files = arr(attachments)?;
    ensure!(
        files.len() == arr(&draft["attachments"])?.len(),
        "A staged attachment is missing."
    );
    for (file, expected) in files.iter().zip(arr(&draft["attachments"])?) {
        if let (Some(staged), Some(selected)) = (file["id"].as_str(), expected["id"].as_str()) {
            ensure!(
                staged == selected,
                "The staged attachment does not belong to this draft."
            );
        }
        let name = safe_header(field(file, "name")?)?;
        let mime = safe_header(field(file, "type")?)?;
        ensure!(
            mime.split_once('/')
                .is_some_and(|(a, b)| [a, b].iter().all(|v| !v.is_empty()
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b)))),
            "Invalid attachment media type."
        );
        let data = decode(field(file, "data")?, MAX_MESSAGE)?;
        total += data.len();
        ensure!(
            total <= MAX_MESSAGE,
            "Message exceeds the encryption size limit."
        );
        body = if let Some(cid) = file["cid"].as_str() {
            body.inline(mime, id(cid)?, data)
        } else {
            body.attachment(mime, name, data)
        };
    }
    let mut content = Zeroizing::new(Vec::new());
    let mut recipients = vec![cert.clone()];
    let mut seen = BTreeSet::from([own.fingerprint.clone()]);
    if !server && mode == "encrypt" {
        let emails = to
            .iter()
            .chain(&cc)
            .chain(&bcc)
            .map(|p| p.1.clone())
            .collect::<Vec<_>>();
        ensure!(!emails.is_empty(), "Encrypted mail requires a recipient.");
        let ready = readiness(state, Some(&own), &emails, true)?;
        for r in arr(&ready["recipients"])? {
            ensure!(
                r["status"] == "ready",
                "Encrypted send blocked for {} ({}).",
                field(r, "email")?,
                field(r, "status")?
            );
            let fp = field(r, "fingerprint")?;
            if seen.insert(fp.to_string()) {
                recipients.push(state.key(field(r, "email")?, fp)?.cert()?);
            }
        }
    }
    if mode == "encrypt" {
        for email in to.iter().chain(&cc).map(|p| &p.1).collect::<BTreeSet<_>>() {
            if let Some(key) = state
                .keys
                .iter()
                .find(|k| k.email == *email && k.accepted && !k.retired && k.problem().is_none())
            {
                content.extend_from_slice(
                    discovery::header(email, key.cert()?, false, true)?.as_bytes(),
                );
                content.extend_from_slice(b"\r\n");
            }
        }
    }
    if server && !bcc.is_empty() {
        content.extend_from_slice(
            format!(
                "X-Inlark-Draft-Bcc: {}\r\n",
                B64.encode(serde_json::to_vec(&draft["bcc"])?)
            )
            .as_bytes(),
        );
    }
    body.write_body(&mut *content)?;
    ensure!(
        content.len() <= MAX_MESSAGE,
        "Message exceeds the encryption size limit."
    );
    if mode == "none" {
        let mut entity = Vec::new();
        if usable {
            entity.extend_from_slice(
                discovery::header(&own.email, cert, own.prefer, false)?.as_bytes(),
            );
            entity.extend_from_slice(b"\r\n");
        }
        entity.extend_from_slice(&content);
        let raw = outer.body(MimePart::raw(entity)).write_to_vec()?;
        ensure!(
            raw.len() <= MAX_MESSAGE,
            "Message exceeds the transport size limit."
        );
        return Ok(json!(B64.encode(raw)));
    }
    let secret = state.private(&own.fingerprint)?;
    let b = format!("inlark-{}", Uuid::new_v4().simple());
    let mut envelope = Vec::new();
    if server {
        envelope.extend_from_slice(
            format!(
                "Autocrypt-Draft-State: encrypt=yes; _by-choice=yes; _is-reply-to-encrypted={}\r\n",
                if draft["encryptionRequired"] == true {
                    "yes"
                } else {
                    "no"
                }
            )
            .as_bytes(),
        );
    } else {
        envelope
            .extend_from_slice(discovery::header(&own.email, cert, own.prefer, false)?.as_bytes());
        envelope.extend_from_slice(b"\r\n");
    }
    if mode == "encrypt" {
        let armor = pgp::encrypt(
            &content,
            &recipients,
            (!server).then_some(&secret),
            !bcc.is_empty(),
        )?;
        envelope.extend_from_slice(format!("Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"{b}\"\r\n\r\n--{b}\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\r\n--{b}\r\nContent-Type: application/octet-stream\r\n\r\n{}\r\n--{b}--\r\n", crlf(&armor)).as_bytes());
    } else {
        let sig = pgp::detached(&content, &secret)?;
        envelope.extend_from_slice(format!("Content-Type: multipart/signed; protocol=\"application/pgp-signature\"; micalg=pgp-sha256; boundary=\"{b}\"\r\n\r\n--{b}\r\n").as_bytes());
        envelope.extend_from_slice(&content);
        envelope.extend_from_slice(
            format!(
                "\r\n--{b}\r\nContent-Type: application/pgp-signature\r\n\r\n{}\r\n--{b}--\r\n",
                crlf(&sig)
            )
            .as_bytes(),
        );
    }
    let raw = outer.body(MimePart::raw(envelope)).write_to_vec()?;
    ensure!(
        raw.len() <= MAX_MESSAGE,
        "Protected mail exceeds the transport size limit."
    );
    Ok(json!(B64.encode(raw)))
}
fn crlf(s: &str) -> String {
    s.trim_end().replace("\r\n", "\n").replace('\n', "\r\n")
}

fn parse(data: &[u8]) -> Result<Message<'_>> {
    MessageParser::default()
        .parse(data)
        .context("Could not parse MIME message.")
}
fn pair<'a, 'b>(
    m: &'a Message<'b>,
    protocol: &str,
) -> Result<(&'a MessagePart<'b>, &'a MessagePart<'b>)> {
    let ct = m.content_type().context("Missing security envelope.")?;
    ensure!(
        ct.attribute("protocol")
            .is_some_and(|s| s.eq_ignore_ascii_case(protocol)),
        "Unsupported protected mail protocol."
    );
    let boundary = ct.attribute("boundary").context("Missing MIME boundary.")?;
    ensure!(
        !boundary.is_empty() && boundary.len() <= 70 && !boundary.chars().any(|c| c.is_control()),
        "Invalid MIME boundary."
    );
    let end = format!("--{boundary}--");
    ensure!(
        m.raw_message()
            .split(|b| *b == b'\n')
            .any(|line| line.trim_ascii_end() == end.as_bytes()),
        "Incomplete protected envelope."
    );
    let Some([a, b]) = m.root_part().sub_parts() else {
        bail!("Invalid protected MIME parts.")
    };
    let a = m.part(*a).context("Missing protected content.")?;
    let b = m.part(*b).context("Missing protection data.")?;
    ensure!(
        !a.is_encoding_problem && !b.is_encoding_problem,
        "Invalid MIME encoding."
    );
    Ok((a, b))
}
fn signed(
    m: &Message<'_>,
    raw: &[u8],
    keys: &[sequoia_openpgp::Cert],
) -> Result<(Vec<u8>, pgp::Signatures)> {
    let (a, b) = pair(m, "application/pgp-signature")?;
    ensure!(
        b.is_content_type("application", "pgp-signature"),
        "Missing OpenPGP signature."
    );
    let entity = raw
        .get(a.offset_header as usize..a.offset_end as usize)
        .context("Invalid signed MIME offsets.")?;
    Ok((entity.to_vec(), pgp::verify(entity, b.contents(), keys)?))
}
fn block<'a>(input: &'a str, begin: &str, end: &str) -> Result<&'a str> {
    let (_, tail) = input.split_once(begin).context("Missing OpenPGP header.")?;
    let pos = tail.find(end).context("Incomplete OpenPGP armor.")?;
    let start = input.len() - tail.len() - begin.len();
    Ok(&input[start..start + begin.len() + pos + end.len()])
}

// MessagePart::contents converts text attachments to UTF-8 for display.
fn attachment_bytes<'a>(
    raw: &'a [u8],
    part: &MessagePart<'_>,
) -> Result<std::borrow::Cow<'a, [u8]>> {
    use mail_parser::{
        Encoding,
        decoders::{base64::base64_decode, quoted_printable::quoted_printable_decode},
    };
    let bytes = raw
        .get(part.offset_body as usize..part.offset_end as usize)
        .context("Invalid attachment offsets.")?;
    ensure!(
        !part.is_encoding_problem,
        "Invalid protected attachment encoding."
    );
    Ok(match part.encoding {
        Encoding::Base64 => base64_decode(bytes)
            .context("Invalid base64 attachment.")?
            .into(),
        Encoding::QuotedPrintable => quoted_printable_decode(bytes)
            .context("Invalid quoted-printable attachment.")?
            .into(),
        Encoding::None => bytes.into(),
    })
}

pub fn read(
    state: &mut State,
    session: &mut Session,
    account: &str,
    msg: &Value,
    raw: &[u8],
) -> Result<Value> {
    ensure!(
        field(msg, "accountId")? == account,
        "Message belongs to a different account."
    );
    let mime = parse(raw)?;
    ensure!(
        mime.headers_raw()
            .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .count()
            <= 1,
        "Ambiguous MIME content type."
    );
    let mut safe = msg.clone();
    let object = safe.as_object_mut().context("Invalid message.")?;
    for key in [
        "security",
        "protectedRevision",
        "encryptionIntent",
        "plainSource",
    ] {
        object.remove(key);
    }
    if session.unlocked() {
        discovery::observe(state, msg, &mime, false);
    }
    let multi_enc = mime.is_content_type("multipart", "encrypted");
    let multi_sig = mime.is_content_type("multipart", "signed");
    // Inline armored messages also arrive inside multipart/alternative. Use only
    // display body parts: a separate .asc attachment does not protect the email.
    let inline = if multi_enc || multi_sig {
        ""
    } else {
        mime.text_body
            .iter()
            .chain(&mime.html_body)
            .filter_map(|id| mime.part(*id))
            .filter_map(MessagePart::text_contents)
            .find(|body| {
                body.contains("-----BEGIN PGP MESSAGE-----")
                    || body.contains("-----BEGIN PGP SIGNED MESSAGE-----")
            })
            .unwrap_or("")
    };
    let inline_enc = inline.contains("-----BEGIN PGP MESSAGE-----");
    let inline_sig = inline.contains("-----BEGIN PGP SIGNED MESSAGE-----");
    if !multi_enc && !multi_sig && !inline_enc && !inline_sig {
        ensure!(
            msg["security"]["encrypted"] != true && msg["encryptionIntent"] != true,
            "The protected message source is unavailable."
        );
        return Ok(safe);
    }
    safe.as_object_mut()
        .context("Invalid message.")?
        .remove("authCandidate");
    let encrypted = multi_enc || inline_enc;
    for key in ["text", "html", "preview"] {
        safe[key] = json!("");
    }
    safe["attachments"] = json!([]);
    safe["hasAttachment"] = json!(false);
    safe["protectedRevision"] = json!(format!("{:x}", Sha256::digest(raw)));
    safe["encryptionIntent"] = json!(encrypted);
    let failure = |mut safe: Value, state: &str, detail: &str| {
        safe["security"] = json!({"encrypted":encrypted,"state":state,"signature":"unknown","confirmed":false,"detail":detail});
        safe
    };
    if encrypted && !session.unlocked() {
        return Ok(failure(
            safe,
            "locked",
            "Unlock the vault or import the original private key.",
        ));
    }
    let keys = state
        .keys
        .iter()
        .map(|k| k.cert())
        .collect::<Result<Vec<_>>>()?;
    let open = || -> Result<(Zeroizing<Vec<u8>>, pgp::Signatures, bool)> {
        if encrypted {
            let payload = if multi_enc {
                let (version, data) = pair(&mime, "application/pgp-encrypted")?;
                ensure!(
                    version.is_content_type("application", "pgp-encrypted")
                        && version
                            .contents()
                            .trim_ascii()
                            .eq_ignore_ascii_case(b"Version: 1")
                        && data.is_content_type("application", "octet-stream"),
                    "Invalid encrypted MIME format."
                );
                data.contents()
            } else {
                block(
                    inline,
                    "-----BEGIN PGP MESSAGE-----",
                    "-----END PGP MESSAGE-----",
                )?
                .as_bytes()
            };
            let (mut data, mut sig) =
                pgp::decrypt(payload, &state.secrets_for(account)?, &keys, None)?;
            let inner = parse(&data).ok();
            let is_entity = inner.as_ref().is_some_and(|m| m.content_type().is_some());
            if let Some(inner) = inner.filter(|m| m.is_content_type("multipart", "signed")) {
                let (entity, inner_sig) = signed(&inner, &data, &keys)?;
                data = Zeroizing::new(entity);
                sig.combine(inner_sig);
            }
            Ok((data, sig, is_entity))
        } else if multi_sig {
            let (entity, sig) = signed(&mime, raw, &keys)?;
            Ok((Zeroizing::new(entity), sig, true))
        } else {
            let (content, sig) = pgp::cleartext(
                block(
                    inline,
                    "-----BEGIN PGP SIGNED MESSAGE-----",
                    "-----END PGP SIGNATURE-----",
                )?
                .as_bytes(),
                &keys,
            )?;
            Ok((Zeroizing::new(content), sig, false))
        }
    };
    let (content, sig, entity) = match open() {
        Ok(v) => v,
        Err(e) if e.chain().any(|e| e.to_string() == "missingKey") => {
            return Ok(failure(
                safe,
                "missingKey",
                "Import the original private key to read this message.",
            ));
        }
        Err(_) => {
            return Ok(failure(
                safe,
                "integrityFailure",
                "Could not authenticate the protected content. Its body and attachments are blocked.",
            ));
        }
    };
    let status = sig.status();
    let sender = msg["from"]
        .as_array()
        .filter(|v| v.len() == 1)
        .and_then(|v| v[0]["email"].as_str())
        .and_then(|s| address(s).ok());
    let confirmed = status == "valid"
        && sender.as_ref().is_some_and(|email| {
            sig.valid.iter().all(|fp| {
                state
                    .key(email, fp)
                    .is_ok_and(|k| k.confirmed && k.accepted && !k.retired)
            })
        });
    safe["security"] = json!({"encrypted":encrypted,"state":if encrypted {"decrypted"}else{"signed"},"signature":status,"confirmed":confirmed});
    if let Some(fp) = sig.valid.first() {
        safe["security"]["fingerprint"] = json!(fp);
    }
    if !entity {
        safe["text"] = json!(String::from_utf8_lossy(&content));
        return Ok(safe);
    }
    let inner = parse(&content)?;
    if encrypted {
        discovery::observe(state, msg, &inner, true);
    }
    safe["text"] = json!(inner.body_text(0).unwrap_or_default());
    safe["html"] = json!(inner.body_html(0).unwrap_or_default());
    let mut attachments = Vec::new();
    let revision = field(&safe, "protectedRevision")?;
    for (index, a) in inner.attachments().enumerate() {
        let bytes = attachment_bytes(&content, a)?;
        let blob = session.cache_attachment(account, revision, index, &bytes)?;
        let mime = a
            .content_type()
            .map(|t| {
                format!(
                    "{}/{}",
                    t.c_type,
                    t.c_subtype.as_deref().unwrap_or("octet-stream")
                )
            })
            .unwrap_or_else(|| "application/octet-stream".into());
        let mut info = json!({"blobId":blob,"name":a.attachment_name().unwrap_or("attachment"),"type":mime,"size":bytes.len()});
        if let Some(cid) = a.content_id() {
            info["cid"] = json!(cid);
        }
        if let Some(cd) = a.content_disposition() {
            info["disposition"] = json!(cd.c_type);
        }
        attachments.push(info);
    }
    safe["hasAttachment"] = json!(!attachments.is_empty());
    safe["attachments"] = json!(attachments);
    if encrypted && msg["keywords"]["$draft"] == true {
        if let Some(bcc) = inner.header_raw("X-Inlark-Draft-Bcc") {
            let addrs: Value = serde_json::from_slice(&decode(bcc.trim(), 64 * 1024)?)?;
            addresses(&addrs)?;
            safe["bcc"] = addrs;
        }
    }
    Ok(safe)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_attachment_keeps_its_original_charset_bytes() {
        let raw=b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhello\r\n--b\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Disposition: attachment; filename=cafe.txt\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\ncaf=E9\r\n--b--\r\n";
        let parsed = parse(raw).unwrap();
        let file = parsed.attachments().next().unwrap();
        assert_eq!(attachment_bytes(raw, file).unwrap().as_ref(), b"caf\xe9");
    }
}
