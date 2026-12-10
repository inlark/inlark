use crate::{
    MailResult,
    folders::{Folder, wire},
    mutate::command,
    read::{metadata, quoted},
    transport::Session,
};
use imap_proto::{AttributeValue, MailboxDatum, Response, StatusAttribute};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub async fn snapshot(
    session: &mut Session,
    account: &str,
    boxes: &[Folder],
    p: &Value,
    gmail: bool,
) -> MailResult<Value> {
    let inbox = boxes
        .iter()
        .find(|f| f.role == Some("inbox") && f.selectable)
        .ok_or("Inbox is unavailable.")?;
    let path = wire(&inbox.path)?;
    let limit = p[1].as_u64().unwrap_or(50).clamp(1, 100) as u32;
    let mut unread = None;
    let mut status_validity = None;
    command(
        session,
        &format!("STATUS {} (UNSEEN UIDVALIDITY)", quoted(&path)?),
        |r| {
            if let Response::MailboxData(MailboxDatum::Status { mailbox, status }) = r
                && mailbox.eq_ignore_ascii_case(&path)
            {
                for attr in status {
                    match attr {
                        StatusAttribute::Unseen(n) => unread = Some(*n),
                        StatusAttribute::UidValidity(n) => status_validity = Some(*n),
                        _ => (),
                    }
                }
            }
        },
    )
    .await?;
    let selected = session
        .examine(&path)
        .await
        .map_err(|_| "Cannot read Inbox.")?;
    let validity = selected
        .uid_validity
        .filter(|v| *v != 0)
        .ok_or("Missing Inbox UIDVALIDITY.")?;
    if Some(validity) != status_validity {
        return Err("Inbox generation changed during refresh.".into());
    }
    let unread = unread.ok_or("Missing Inbox unread count.")?;
    let mut recent = BTreeMap::new();
    if selected.exists > 0 {
        let start = selected.exists.saturating_sub(limit) + 1;
        command(
            session,
            &format!("FETCH {start}:{} (UID FLAGS)", selected.exists),
            |r| {
                if let Response::Fetch(seq, attrs) = r
                    && *seq >= start
                    && *seq <= selected.exists
                {
                    let uid = attrs.iter().find_map(|a| {
                        if let AttributeValue::Uid(uid) = a {
                            Some(*uid)
                        } else {
                            None
                        }
                    });
                    let flags = attrs.iter().find_map(|a| {
                        if let AttributeValue::Flags(f) = a {
                            Some(f)
                        } else {
                            None
                        }
                    });
                    if let (Some(uid), Some(f)) = (uid, flags) {
                        let mut flags = f
                            .iter()
                            .filter(|s| !s.eq_ignore_ascii_case("\\Recent"))
                            .map(|s| s.to_lowercase())
                            .collect::<Vec<_>>();
                        flags.sort();
                        recent.insert(uid, flags);
                    }
                }
            },
        )
        .await?;
    }
    let folder_state: Vec<_> = boxes
        .iter()
        .map(|b| (&b.path, b.role, b.selectable))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let fingerprint = json!([
        validity,
        selected.uid_next,
        selected.highest_modseq,
        selected.exists,
        unread,
        recent,
        folder_state
    ])
    .to_string();
    let state = crate::certificates::fingerprint(fingerprint.as_bytes());
    let messages = if p[0] == state {
        vec![]
    } else {
        let uids = recent.keys().copied().collect::<Vec<_>>();
        metadata(session, account, inbox, validity, &uids, gmail)
            .await?
            .into_iter()
            .filter(|m| m["keywords"]["$deleted"] != true)
            .collect()
    };
    Ok(
        json!({"state":state,"mailboxEpoch":validity.to_string(),"inboxId":inbox.path,"unread":unread,"messages":messages}),
    )
}
