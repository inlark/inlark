use crate::{
    MailResult, array, field,
    folders::{Folder, wire},
    read::{Location, quoted},
    transport::Session,
};
use imap_proto::{MailboxDatum, Response, ResponseCode, Status, UidSetMember};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Keep only confirmed COPYUID mappings. Never locate a message for mutation by an RFC Message-ID.
fn database(profile: &str) -> MailResult<Connection> {
    let path = Path::new(profile).join("imap-locations.sqlite3");
    if std::fs::symlink_metadata(&path).is_ok_and(|s| !s.is_file()) {
        return Err("Invalid IMAP location index file.".into());
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    drop(
        opts.open(&path)
            .map_err(|_| "Cannot create the IMAP location index.")?,
    );
    let db = Connection::open(path).map_err(|_| "Cannot open the IMAP location index.")?;
    db.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "Cannot open the IMAP location index.")?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS moves (source TEXT PRIMARY KEY, destination TEXT NOT NULL)",
    )
    .map_err(|_| "Cannot initialize the IMAP location index.")?;
    Ok(db)
}
fn ephemeral() -> &'static Mutex<BTreeMap<String, String>> {
    static DATA: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
    DATA.get_or_init(Default::default)
}
pub fn resolve(account: &Value, id: &str) -> MailResult<Location> {
    let owner = field(account, "id")?;
    let mut loc = Location::parse(owner, id)?;
    let db = account["profileDirectory"]
        .as_str()
        .map(database)
        .transpose()?;
    let mut seen = HashSet::new();
    loop {
        let source = loc.id();
        if !seen.insert(source.clone()) {
            return Err("Inconsistent IMAP location index.".into());
        }
        let target = if let Some(db) = &db {
            db.query_row(
                "SELECT destination FROM moves WHERE source=?1",
                [&source],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|_| "Cannot read the IMAP location index.")?
        } else {
            ephemeral()
                .lock()
                .map_err(|_| "Cannot read the IMAP location index.")?
                .get(&source)
                .cloned()
        };
        match target {
            Some(t) => loc = Location::parse(owner, &t)?,
            None => return Ok(loc),
        }
    }
}
fn record(account: &Value, old: &Location, new: &Location) -> MailResult<()> {
    if let Some(profile) = account["profileDirectory"].as_str() {
        database(profile)?
            .execute(
                "INSERT INTO moves(source,destination) VALUES (?1,?2)",
                params![old.id(), new.id()],
            )
            .map_err(|_| "Moved the message but could not save its new location.")?;
    } else {
        ephemeral()
            .lock()
            .map_err(|_| "Cannot update location index.")?
            .insert(old.id(), new.id());
    }
    Ok(())
}

pub async fn command(
    session: &mut Session,
    command: &str,
    mut inspect: impl FnMut(&Response<'_>),
) -> MailResult<()> {
    let tag = session
        .run_command(command)
        .await
        .map_err(|_| "Could not send IMAP command.")?;
    loop {
        let r = session
            .read_response()
            .await
            .map_err(|_| "Lost IMAP connection.")?
            .ok_or("IMAP server disconnected.")?;
        let r = r.parsed();
        inspect(r);
        match r {
            Response::Done { tag: t, status, .. } if *t == tag => {
                return if *status == Status::Ok {
                    Ok(())
                } else {
                    Err("The server refused the IMAP command.".into())
                };
            }
            Response::Data {
                status: Status::Bye,
                ..
            } => return Err("IMAP server disconnected.".into()),
            _ => (),
        }
    }
}
pub async fn search(session: &mut Session, criteria: &str) -> MailResult<Vec<u32>> {
    let mut result = None;
    command(session, &format!("UID SEARCH {criteria}"), |r| {
        if let Response::MailboxData(MailboxDatum::Search(uids)) = r {
            result = Some(uids.clone())
        }
    })
    .await?;
    result.ok_or("Missing IMAP search result.".into())
}
async fn exists(session: &mut Session, uid: u32) -> MailResult<bool> {
    Ok(search(session, &format!("UID {uid}")).await?.contains(&uid))
}
fn one(set: &[UidSetMember]) -> Option<u32> {
    match set {
        [UidSetMember::Uid(n)] => Some(*n),
        [UidSetMember::UidRange(r)] if r.start() == r.end() => Some(*r.start()),
        _ => None,
    }
}
async fn move_to(
    session: &mut Session,
    account: &Value,
    loc: &Location,
    dest: &str,
) -> MailResult<()> {
    let mut mapped = None;
    command(
        session,
        &format!("UID MOVE {} {}", loc.3, quoted(&wire(dest)?)?),
        |r| {
            let code = match r {
                Response::Done { code, .. } | Response::Data { code, .. } => code,
                _ => return,
            };
            if let Some(ResponseCode::CopyUid(valid, source, target)) = code
                && one(source) == Some(loc.3)
                && let Some(uid) = one(target)
                && *valid != 0
                && uid != 0
            {
                mapped = Some(Location(loc.0.clone(), dest.to_owned(), *valid, uid));
            }
        },
    )
    .await?;
    if let Some(new) = mapped {
        return record(account, loc, &new);
    }
    Err(
        "The move was acknowledged without a destination UID. Refresh the folders to confirm it."
            .into(),
    )
}
fn keyword(key: &str) -> MailResult<String> {
    Ok(match key {
        "$seen" => "\\Seen".into(),
        "$draft" => "\\Draft".into(),
        "$flagged" => "\\Flagged".into(),
        "$answered" => "\\Answered".into(),
        s if !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)) =>
        {
            s.into()
        }
        _ => return Err("Unsupported IMAP keyword.".into()),
    })
}
async fn apply(
    session: &mut Session,
    account: &Value,
    boxes: &[Folder],
    id: &str,
    change: &Value,
    delete: bool,
    capabilities: (bool, bool),
) -> MailResult<()> {
    let loc = resolve(account, id)?;
    let mut dest = None;
    let mut removed = false;
    for (path, v) in change["mailboxes"].as_object().into_iter().flatten() {
        if v == true && *path != loc.1 {
            if dest.is_some() || !boxes.iter().any(|b| b.selectable && &b.path == path) {
                return Err("Invalid IMAP move destination.".into());
            }
            dest = Some(path);
        } else if v == false && *path == loc.1 {
            removed = true;
        } else if v == false && *path != loc.1 {
            return Err("The message moved before this change. Refresh the folder first.".into());
        } else if !v.is_boolean() {
            return Err("Invalid folder change.".into());
        }
    }
    if !delete && removed != dest.is_some() {
        return Err("A move needs the current folder and one destination.".into());
    }
    if dest.is_some() && !capabilities.0 {
        return Err("This server does not support safe moves (MOVE).".into());
    }
    if delete && !capabilities.1 {
        return Err("This server does not support targeted deletion (UIDPLUS).".into());
    }
    let mut flags = Vec::new();
    for (k, v) in change["keywords"].as_object().into_iter().flatten() {
        flags.push((keyword(k)?, v.as_bool().ok_or("Invalid keyword value.")?));
    }
    loc.select(session, true).await?;
    if !exists(session, loc.3).await? {
        return Err("This message no longer exists.".into());
    }
    if delete {
        session
            .run_command_and_check_ok(format!("UID STORE {} +FLAGS.SILENT (\\Deleted)", loc.3))
            .await
            .map_err(|_| "Could not mark message for deletion.")?;
        session
            .run_command_and_check_ok(format!("UID EXPUNGE {}", loc.3))
            .await
            .map_err(|_| "Could not expunge the selected message.")?;
        if exists(session, loc.3).await? {
            return Err("Deletion was not confirmed.".into());
        }
    } else {
        for set in [true, false] {
            let list = flags
                .iter()
                .filter(|(_, add)| *add == set)
                .map(|(f, _)| f.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if !list.is_empty() {
                let op = if set { '+' } else { '-' };
                session
                    .run_command_and_check_ok(format!(
                        "UID STORE {} {op}FLAGS.SILENT ({list})",
                        loc.3
                    ))
                    .await
                    .map_err(|_| "Could not update message flags.")?;
            }
        }
        if !flags.is_empty() {
            let mut verified = false;
            command(session, &format!("UID FETCH {} (UID FLAGS)", loc.3), |r| {
                if let Response::Fetch(_, attrs) = r
                    && attrs
                        .iter()
                        .any(|a| matches!(a,imap_proto::AttributeValue::Uid(uid) if *uid==loc.3))
                {
                    if let Some(current) = attrs.iter().find_map(|a| {
                        if let imap_proto::AttributeValue::Flags(v) = a {
                            Some(v)
                        } else {
                            None
                        }
                    }) {
                        verified = flags.iter().all(|(f, wanted)| {
                            current.iter().any(|x| x.eq_ignore_ascii_case(f)) == *wanted
                        });
                    }
                }
            })
            .await?;
            if !verified {
                return Err("The server did not confirm the requested flags.".into());
            }
        }
        if let Some(dest) = dest {
            move_to(session, account, &loc, dest).await?;
        }
    }
    Ok(())
}
pub async fn update(
    session: &mut Session,
    account: &Value,
    boxes: &[Folder],
    p: &Value,
) -> MailResult<Value> {
    if !p[2].is_null() {
        return Err("This IMAP server does not expose a global state token.".into());
    }
    let mut updated = Vec::new();
    let mut failures = Vec::new();
    let changes = p[0].as_object().ok_or("Expected IMAP message changes.")?;
    let destroy: HashSet<&str> = if p[1].is_null() {
        HashSet::new()
    } else {
        array(&p[1])?
            .iter()
            .map(|v| v.as_str().ok_or("Invalid message ID."))
            .collect::<Result<_, _>>()?
    };
    let caps = session
        .capabilities()
        .await
        .map_err(|_| "Cannot check server capabilities.")?;
    let capabilities = (caps.has_str("MOVE"), caps.has_str("UIDPLUS"));
    for id in changes
        .keys()
        .map(String::as_str)
        .filter(|id| !destroy.contains(id))
        .chain(destroy.iter().copied())
    {
        match apply(
            session,
            account,
            boxes,
            id,
            &p[0][id],
            destroy.contains(id),
            capabilities,
        )
        .await
        {
            Ok(()) => updated.push(id),
            Err(e) => failures.push(e),
        }
    }
    Ok(json!({"updated":updated,"failures":failures}))
}

pub fn remove_account(profile: &Path, id: &str) -> MailResult<()> {
    let path = profile.join("imap-locations.sqlite3");
    if path
        .try_exists()
        .map_err(|_| "Cannot check the IMAP location index.")?
    {
        let db = database(profile.to_str().ok_or("Invalid profile directory.")?)?;
        db.execute_batch("PRAGMA secure_delete=ON")
            .map_err(|_| "Cannot clear the IMAP location index.")?;
        db.execute(
            "DELETE FROM moves WHERE json_extract(source,'$[0]')=?1",
            [id],
        )
        .map_err(|_| "Cannot clear the IMAP location index.")?;
    }
    ephemeral()
        .lock()
        .map_err(|_| "Cannot clear the IMAP location index.")?
        .retain(|source, _| Location::parse(id, source).is_err());
    Ok(())
}
