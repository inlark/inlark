use crate::{MailResult, field, plain, transport::Session};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use futures_util::TryStreamExt;
use imap_proto::NameAttribute;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const ROLES: &[&str] = &["sent", "drafts", "archive", "junk", "trash"];

/// IMAP4rev1 mailbox names use modified UTF-7; JSON paths always use Unicode.
pub fn wire(path: &str) -> MailResult<String> {
    if path.is_empty() || !plain(path) {
        return Err("Invalid IMAP folder path.".into());
    }
    let mut result = String::new();
    let mut run = Vec::new();
    for c in path.chars().chain(std::iter::once('\0')) {
        if c.is_ascii() {
            if !run.is_empty() {
                result.push('&');
                result.push_str(&STANDARD_NO_PAD.encode(&run).replace('/', ","));
                result.push('-');
                run.clear();
            }
            if c == '&' {
                result.push_str("&-");
            } else if c != '\0' {
                result.push(c);
            }
        } else {
            for w in c.encode_utf16(&mut [0; 2]) {
                run.extend_from_slice(&w.to_be_bytes());
            }
        }
    }
    Ok(result)
}
fn unicode(mut name: &str) -> MailResult<String> {
    let mut result = String::new();
    while let Some((before, after)) = name.split_once('&') {
        result.push_str(before);
        let (encoded, rest) = after.split_once('-').ok_or("Malformed IMAP folder name.")?;
        if encoded.is_empty() {
            result.push('&');
        } else {
            let bytes = STANDARD_NO_PAD
                .decode(encoded.replace(',', "/"))
                .map_err(|_| "Malformed IMAP folder name.")?;
            if !bytes.len().is_multiple_of(2) {
                return Err("Malformed IMAP folder name.".into());
            }
            let words: Vec<_> = bytes
                .chunks_exact(2)
                .map(|p| u16::from_be_bytes([p[0], p[1]]))
                .collect();
            result
                .push_str(&String::from_utf16(&words).map_err(|_| "Malformed IMAP folder name.")?);
        }
        name = rest;
    }
    result.push_str(name);
    Ok(result)
}

pub struct Folder {
    pub path: String,
    pub delimiter: Option<String>,
    pub selectable: bool,
    children: bool,
    pub special: Option<&'static str>,
    pub role: Option<&'static str>,
    source: Option<&'static str>,
}
impl Folder {
    pub fn parent(&self) -> Option<&str> {
        self.path
            .rsplit_once(self.delimiter.as_deref()?)
            .map(|(parent, _)| parent)
    }
    pub fn name(&self) -> &str {
        if self.path.eq_ignore_ascii_case("INBOX") {
            "Inbox"
        } else {
            self.delimiter
                .as_ref()
                .and_then(|d| self.path.rsplit_once(d))
                .map(|(_, n)| n)
                .unwrap_or(&self.path)
        }
    }
}

fn guess(name: &str, role: &str) -> bool {
    let s = name.to_lowercase();
    match role {
        "sent" => matches!(
            s.as_str(),
            "sent" | "sent items" | "sent mail" | "sent messages"
        ),
        "drafts" => s == "drafts",
        "archive" => matches!(s.as_str(), "archive" | "archives" | "all mail"),
        "junk" => matches!(s.as_str(), "junk" | "spam" | "junk email"),
        "trash" => matches!(s.as_str(), "trash" | "deleted items" | "deleted messages"),
        _ => false,
    }
}
pub async fn list(session: &mut Session, choices: &Value) -> MailResult<Vec<Folder>> {
    let names: Vec<_> = session
        .list(Some(""), Some("*"))
        .await
        .map_err(|_| "Cannot list folders.")?
        .try_collect()
        .await
        .map_err(|_| "Cannot read folder list.")?;
    if names.is_empty() {
        return Err("The IMAP server did not return its folder list.".into());
    }
    let mut boxes = Vec::new();
    for n in names {
        let path = unicode(n.name())?;
        let special = n.attributes().iter().find_map(|a| match a {
            NameAttribute::All => Some("all"),
            NameAttribute::Archive => Some("archive"),
            NameAttribute::Sent => Some("sent"),
            NameAttribute::Drafts => Some("drafts"),
            NameAttribute::Trash => Some("trash"),
            NameAttribute::Junk => Some("junk"),
            NameAttribute::Flagged => Some("starred"),
            _ => None,
        });
        let inbox = path.eq_ignore_ascii_case("INBOX");
        boxes.push(Folder {
            path,
            delimiter: n.delimiter().filter(|d| !d.is_empty()).map(str::to_owned),
            selectable: !n.attributes().contains(&NameAttribute::NoSelect),
            children: !n.attributes().contains(&NameAttribute::NoInferiors),
            special,
            role: inbox.then_some("inbox"),
            source: None,
        });
    }
    for &role in ROLES {
        if let Some(path) = choices[role]["path"].as_str()
            && let Some(b) = boxes
                .iter_mut()
                .find(|f| f.selectable && f.role.is_none() && f.path == path)
        {
            b.role = Some(role);
            b.source = Some("user");
        }
    }
    for &role in ROLES {
        if boxes.iter().any(|b| b.role == Some(role))
            || choices.get(role).is_some_and(Value::is_null)
        {
            continue;
        }
        let available = |b: &Folder| b.selectable && b.role.is_none();
        let target = boxes
            .iter()
            .position(|b| available(b) && b.special == Some(role))
            .map(|i| (i, "server"))
            .or_else(|| {
                boxes
                    .iter()
                    .position(|b| available(b) && guess(b.name(), role))
                    .map(|i| (i, "name"))
            });
        if let Some((i, source)) = target {
            boxes[i].role = Some(role);
            boxes[i].source = Some(source);
        }
    }
    Ok(boxes)
}
pub fn review(boxes: &[Folder], choices: &Value) -> Value {
    let mut mappings = json!({});
    for role in ROLES {
        if let Some(b) = boxes.iter().find(|f| f.role == Some(role)) {
            mappings[*role] = json!({"path":b.path,"source":b.source});
        } else if choices.get(role).is_some_and(Value::is_null) {
            mappings[*role] = Value::Null;
        }
    }
    json!({"folders":boxes.iter().filter(|b|b.selectable).map(|b|json!({"path":b.path,"name":b.name()})).collect::<Vec<_>>(),"mappings":mappings})
}
fn root_path(boxes: &[Folder], name: &str) -> String {
    let Some(inbox) = boxes.iter().find(|f| f.role == Some("inbox")) else {
        return name.to_owned();
    };
    let Some(delimiter) = inbox.delimiter.as_deref() else {
        return name.to_owned();
    };
    let prefix = format!("{}{delimiter}", inbox.path);
    let mut others = boxes.iter().filter(|b| b.role != Some("inbox")).peekable();
    if others.peek().is_some()
        && others.all(|b| b.path.starts_with(&prefix))
        && !name.starts_with(&prefix)
    {
        format!("{prefix}{name}")
    } else {
        name.to_owned()
    }
}
pub async fn mappings(session: &mut Session, choices: &Value) -> MailResult<Value> {
    let obj = choices.as_object().ok_or("Expected folder mappings.")?;
    let mut boxes = list(session, choices).await?;
    let mut resolved = choices.clone();
    let mut paths = BTreeSet::new();
    let mut create = Vec::new();
    // Validate the entire request before the first CREATE. A retry reuses any folder
    // created before a later server error.
    for (role, mapping) in obj {
        if !ROLES.contains(&role.as_str()) {
            return Err("Unknown folder role.".into());
        }
        if mapping.is_null() {
            continue;
        }
        let requested = field(mapping, "path")?;
        let path = if mapping["create"] == true && !boxes.iter().any(|b| b.path == requested) {
            root_path(&boxes, requested)
        } else {
            requested.into()
        };
        if !paths.insert(path.clone()) || path.eq_ignore_ascii_case("INBOX") {
            return Err("Choose a separate folder for each role.".into());
        }
        match boxes.iter().find(|b| b.path == path) {
            Some(b) if b.selectable => (),
            None if mapping["create"] == true => create.push(wire(&path)?),
            _ => return Err("The mapped folder is unavailable.".into()),
        }
        resolved[role] = json!({"path":path});
    }
    for path in create {
        session
            .create(path)
            .await
            .map_err(|_| "Could not create the mapped folder.")?;
    }
    boxes = list(session, &resolved).await?;
    if paths
        .iter()
        .any(|p| !boxes.iter().any(|b| b.selectable && &b.path == p))
    {
        return Err("The mapped folder is unavailable.".into());
    }
    Ok(review(&boxes, &resolved))
}

pub async fn mailboxes(
    session: &mut Session,
    boxes: &[Folder],
    account_id: &str,
) -> MailResult<Value> {
    let caps = session
        .capabilities()
        .await
        .map_err(|_| "Cannot check folder capabilities.")?;
    let mut result = Vec::new();
    for b in boxes {
        let status = if b.selectable {
            Some(
                session
                    .status(wire(&b.path)?, "(MESSAGES UNSEEN)")
                    .await
                    .map_err(|_| "Cannot read folder counts.")?,
            )
        } else {
            None
        };
        let movable = b.selectable && caps.has_str("MOVE");
        result.push(json!({"id":b.path,"accountId":account_id,"name":b.name(),"role":b.role,"parentId":b.parent().filter(|p|boxes.iter().any(|f|f.path==*p)),
            "totalEmails":status.as_ref().map_or(0,|s|s.exists),"unreadEmails":status.and_then(|s|s.unseen).unwrap_or(0),
            "rights":{"mayReadItems":b.selectable,"mayAddItems":b.selectable,"mayRemoveItems":movable,
                "maySetSeen":b.selectable,"maySetKeywords":b.selectable,"mayCreateChild":b.children && b.delimiter.is_some(),
                "mayRename":b.role.is_none() && b.special.is_none(),"mayDelete":b.role.is_none() && b.special.is_none()}}));
    }
    Ok(json!(result))
}
pub async fn change(session: &mut Session, boxes: &[Folder], p: &Value) -> MailResult<()> {
    let op = p[0].as_str().ok_or("Missing folder operation.")?;
    let existing = boxes
        .iter()
        .find(|b| Some(b.path.as_str()) == p[1].as_str());
    if op != "create" && existing.is_none_or(|b| b.role.is_some() || b.special.is_some()) {
        return Err("This folder is unavailable or protected.".into());
    }
    let find_parent = |id: &str| {
        boxes
            .iter()
            .find(|b| b.path == id)
            .ok_or("The parent folder is unavailable.")
    };
    if op == "delete" {
        let b = existing.ok_or("Folder unavailable.")?;
        if boxes.iter().any(|f| f.parent() == Some(&b.path)) {
            return Err("Move or delete the child folders first.".into());
        }
        let path = wire(&b.path)?;
        let mut count = None;
        crate::mutate::command(
            session,
            &format!("STATUS {} (MESSAGES)", crate::read::quoted(&path)?),
            |r| {
                if let imap_proto::Response::MailboxData(imap_proto::MailboxDatum::Status {
                    mailbox,
                    status,
                }) = r
                    && mailbox.as_ref() == path
                {
                    count = status.iter().find_map(|s| {
                        if let imap_proto::StatusAttribute::Messages(n) = s {
                            Some(*n)
                        } else {
                            None
                        }
                    });
                }
            },
        )
        .await?;
        if count.ok_or("Cannot confirm the folder is empty.")? != 0 {
            return Err("Move or delete the messages in this folder first.".into());
        }
        session
            .delete(path)
            .await
            .map_err(|_| "Could not delete the folder.")?;
        return Ok(());
    }
    let name = p[2]
        .as_str()
        .filter(|s| !s.trim().is_empty() && plain(s))
        .ok_or("Invalid folder name.")?;
    let parent = match op {
        "create" => p[3].as_str().map(find_parent).transpose()?,
        "rename" => existing
            .and_then(Folder::parent)
            .map(find_parent)
            .transpose()?,
        _ => return Err("Unknown folder operation.".into()),
    };
    let delimiter = parent
        .and_then(|b| b.delimiter.as_deref())
        .or_else(|| boxes.iter().find_map(|b| b.delimiter.as_deref()));
    if delimiter.is_some_and(|d| name.contains(d)) {
        return Err("A folder name contains the hierarchy separator.".into());
    }
    let dest = match parent {
        Some(p) if p.children => format!(
            "{}{}{name}",
            p.path,
            p.delimiter
                .as_ref()
                .ok_or("This folder cannot have children.")?
        ),
        Some(_) => return Err("This folder cannot have children.".into()),
        None if op == "create" => root_path(boxes, name),
        None => name.to_owned(),
    };
    if op == "create" {
        session
            .create(wire(&dest)?)
            .await
            .map_err(|_| "Could not create the folder.")?;
    } else {
        session
            .rename(wire(&existing.unwrap().path)?, wire(&dest)?)
            .await
            .map_err(|_| "Could not rename the folder.")?;
    }
    Ok(())
}
