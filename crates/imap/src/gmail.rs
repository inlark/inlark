//! Gmail's unsigned 64-bit identifiers are opaque strings at the JSON boundary.
use crate::{MailResult, mutate::command, transport::Session};
use imap_proto::{AttributeValue, Response};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub async fn supported(session: &mut Session) -> MailResult<bool> {
    Ok(session
        .capabilities()
        .await
        .map_err(|_| "Cannot check IMAP capabilities.")?
        .has_str("X-GM-EXT-1"))
}

#[derive(Default)]
pub struct Identity {
    message: Option<u64>,
    thread: Option<u64>,
}

impl Identity {
    pub fn apply(&self, row: &mut Value) {
        if let Some(id) = self.message {
            row["emailId"] = json!(id.to_string());
        }
        if let Some(id) = self.thread {
            row["gmailThreadId"] = json!(id.to_string());
        }
    }
}

// async-imap's high-level Fetch exposes MSGID but not THRID. Read both in one
// small UID-addressed batch on the already selected mailbox.
pub async fn identities(session: &mut Session, set: &str) -> MailResult<BTreeMap<u32, Identity>> {
    let mut ids = BTreeMap::new();
    command(
        session,
        &format!("UID FETCH {set} (UID X-GM-MSGID X-GM-THRID)"),
        |r| {
            if let Response::Fetch(_, attrs) = r {
                let mut uid = None;
                let mut identity = Identity::default();
                for attr in attrs {
                    match attr {
                        AttributeValue::Uid(n) => uid = Some(*n),
                        AttributeValue::GmailMsgId(n) => identity.message = Some(*n),
                        AttributeValue::GmailThrId(n) => identity.thread = Some(*n),
                        _ => {}
                    }
                }
                if let Some(uid) = uid {
                    let current = ids.entry(uid).or_insert_with(Identity::default);
                    current.message = identity.message.or(current.message);
                    current.thread = identity.thread.or(current.thread);
                }
            }
        },
    )
    .await?;
    Ok(ids)
}
