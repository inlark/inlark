//! Durable header metadata. Each visible query spends a bounded FETCH budget. UID inventories
//! and committed batches survive process restarts. A folder generation fences late responses.
mod offline;
mod page;
mod storage;
mod sync;
mod threads;
pub use offline::cached_query;
pub(super) use offline::includes;
pub(super) use storage::close;
pub(super) use sync::query;
#[cfg(test)]
mod tests;

use crate::{MailResult, field, folders::Folder, read::Location};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

const DB_NAME: &str = "imap-metadata-v1.sqlite3";
const DB_ERROR: &str = "Could not read or save the local IMAP metadata index.";
pub(super) const BATCH: usize = 128;
pub(super) const REFRESH_SECONDS: i64 = 60;

trait LocalResult<T> {
    fn local(self) -> MailResult<T>;
}

impl<T> LocalResult<T> for rusqlite::Result<T> {
    fn local(self) -> MailResult<T> {
        self.map_err(|_| DB_ERROR.to_owned())
    }
}

pub fn remove_account(profile: &Path, account: &str) -> MailResult<()> {
    if !profile.join(DB_NAME).try_exists().map_err(|_| DB_ERROR)? {
        return Ok(());
    }
    let mut db = storage::file(profile)?;
    let tx = db.transaction().local()?;
    tx.execute("DELETE FROM folders WHERE account=?", [account])
        .local()?;
    tx.execute("DELETE FROM origins WHERE account=?", [account])
        .local()?;
    tx.commit().local()
}

pub(super) fn invalidate(account: &Value) -> MailResult<()> {
    invalidate_messages(account, &Value::Null)
}

pub(super) fn invalidate_messages(account: &Value, changes: &Value) -> MailResult<()> {
    let Some(mut db) = storage::connection(account, false)? else {
        return Ok(());
    };
    let owner = field(account, "id")?;
    let tx = db.transaction().local()?;
    tx.execute("UPDATE folders SET checked=0, generation=?, search_key=NULL, search_hits=NULL WHERE account=?",
        params![uuid::Uuid::new_v4().to_string(),owner]).local()?;
    for id in changes
        .get(0)
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|m| m.keys().map(String::as_str))
        .chain(
            changes
                .get(1)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
    {
        // Moved IDs can be old aliases. A malformed ID is reported per operation by the provider.
        if let Ok(loc) = crate::mutate::resolve(account, id) {
            let cleared=tx.execute("UPDATE messages SET data=NULL,thread=NULL,received=NULL WHERE account=?1 AND path=?2 AND uid=?3 AND data IS NOT NULL
                        AND EXISTS(SELECT 1 FROM folders WHERE account=?1 AND path=?2 AND validity=?4)",
                params![owner,loc.1,loc.3,loc.2]).local()?;
            tx.execute(
                "UPDATE progress SET indexed=indexed-? WHERE account=? AND path=?",
                params![cleared, owner, loc.1],
            )
            .local()?;
        }
    }
    tx.commit().local()
}

pub(super) struct Index {
    db: Connection,
    owner: String,
}

pub(super) struct Snapshot {
    pub validity: u32,
    pub stamp: String,
    pub checked: i64,
    pub generation: String,
}

impl Snapshot {
    pub fn fresh(&self, validity: u32, stamp: &str, now: i64) -> bool {
        self.validity == validity
            && self.stamp == stamp
            && self.checked > 0
            && (0..REFRESH_SECONDS).contains(&now.saturating_sub(self.checked))
    }
}

impl Index {
    pub fn open(account: &Value) -> MailResult<Self> {
        let db = storage::connection(account, true)?.ok_or(DB_ERROR)?;
        Self::bind(account, db)
    }

    fn existing(account: &Value) -> MailResult<Option<Self>> {
        storage::connection(account, false)?
            .map(|db| Self::bind(account, db))
            .transpose()
    }

    fn bind(account: &Value, mut db: Connection) -> MailResult<Self> {
        let owner = field(account, "id")?.to_owned();
        let endpoint = storage::endpoint(account);
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .local()?;
        let prior: Option<String> = tx
            .query_row(
                "SELECT endpoint FROM origins WHERE account=?",
                [&owner],
                |r| r.get(0),
            )
            .optional()
            .local()?;
        if prior.as_deref() != Some(&endpoint) {
            // An account edit can point the same account ID at another server or another login.
            // Independent servers can legitimately use the same UIDVALIDITY and UID values.
            tx.execute("DELETE FROM folders WHERE account=?", [&owner])
                .local()?;
            tx.execute(
                "INSERT OR REPLACE INTO origins VALUES(?,?)",
                params![owner, endpoint],
            )
            .local()?;
        }
        tx.commit().local()?;
        Ok(Self { db, owner })
    }

    pub fn sync_listing(&mut self, boxes: &[&Folder]) -> MailResult<()> {
        let listing: Vec<_> = boxes.iter().map(|b| (&b.path, b.role, b.special)).collect();
        let data = json!(listing).to_string();
        let tx = self.db.transaction().local()?;
        tx.execute("DELETE FROM folders WHERE account=? AND path NOT IN (SELECT json_extract(value,'$[0]') FROM json_each(?))",
            params![self.owner,data]).local()?;
        tx.execute("INSERT INTO listings(account,listing) VALUES(?,?) ON CONFLICT(account) DO UPDATE SET listing=excluded.listing
                   WHERE listing!=excluded.listing",params![self.owner,data]).local()?;
        tx.commit().local()
    }

    pub fn snapshot(&self, path: &str) -> MailResult<Option<Snapshot>> {
        self.db.query_row("SELECT validity, stamp, checked, generation FROM folders WHERE account=? AND path=?",
            params![self.owner,path], |r| Ok(Snapshot {validity:r.get(0)?,stamp:r.get(1)?,checked:r.get(2)?,generation:r.get(3)?}))
            .optional().local()
    }

    pub fn has_headers(&self, path: &str) -> MailResult<bool> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE account=? AND path=? AND data IS NOT NULL)",
            params![self.owner,path], |r|r.get(0)).local()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reconcile(
        &mut self,
        path: &str,
        old: Option<&Snapshot>,
        validity: u32,
        stamp: &str,
        now: i64,
        uids: &[u32],
        flags: Option<(&[u32], &[u32])>,
    ) -> MailResult<String> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .local()?;
        let current: Option<String> = tx
            .query_row(
                "SELECT generation FROM folders WHERE account=? AND path=?",
                params![self.owner, path],
                |r| r.get(0),
            )
            .optional()
            .local()?;
        if current.as_deref() != old.map(|s| s.generation.as_str()) {
            return Err("The IMAP folder changed during indexing. Refresh mail.".into());
        }
        if old.is_some_and(|s| s.validity != validity) {
            tx.execute("DELETE FROM cursors WHERE account=?", [&self.owner])
                .local()?;
            tx.execute(
                "DELETE FROM folders WHERE account=? AND path=?",
                params![self.owner, path],
            )
            .local()?;
        }
        let generation = uuid::Uuid::new_v4().to_string();
        tx.execute("INSERT INTO folders(account,path,validity,stamp,checked,generation) VALUES(?,?,?,?,?,?)
            ON CONFLICT(account,path) DO UPDATE SET stamp=excluded.stamp,checked=excluded.checked,
            generation=excluded.generation,search_key=NULL,search_hits=NULL",
            params![self.owner,path,validity,stamp,now,generation]).local()?;
        let inventory = json!(uids).to_string();
        tx.execute("DELETE FROM messages WHERE account=? AND path=? AND uid NOT IN (SELECT value FROM json_each(?))",
            params![self.owner,path,inventory]).local()?;
        tx.execute("INSERT OR IGNORE INTO messages(account,path,uid) SELECT ?,?,value FROM json_each(?) WHERE value>0",
            params![self.owner,path,inventory]).local()?;
        if let Some((unseen, starred)) = flags {
            tx.execute("UPDATE messages SET seen=(uid NOT IN (SELECT value FROM json_each(?1)))
                WHERE account=?2 AND path=?3 AND data IS NOT NULL AND seen!=(uid NOT IN (SELECT value FROM json_each(?1)))",
                params![json!(unseen).to_string(),self.owner,path]).local()?;
            tx.execute("UPDATE messages SET starred=(uid IN (SELECT value FROM json_each(?1)))
                WHERE account=?2 AND path=?3 AND data IS NOT NULL AND starred!=(uid IN (SELECT value FROM json_each(?1)))",
                params![json!(starred).to_string(),self.owner,path]).local()?;
        }
        tx.execute("INSERT OR REPLACE INTO progress SELECT ?1,?2,count(thread),count(*) FROM messages WHERE account=?1 AND path=?2",
            params![self.owner,path]).local()?;
        tx.commit().local()?;
        Ok(generation)
    }

    pub fn add_scope(&self, path: &str, generation: &str) -> MailResult<()> {
        self.db
            .execute("INSERT INTO scope VALUES(?,?)", params![path, generation])
            .local()?;
        Ok(())
    }

    // Only the digest of the search terms is durable. UID matches expire with the folder snapshot.
    pub fn cached_search(
        &self,
        path: &str,
        generation: &str,
        key: &[u8],
    ) -> MailResult<Option<String>> {
        self.db.query_row("SELECT search_hits FROM folders WHERE account=? AND path=? AND generation=? AND search_key=?",
            params![self.owner,path,generation,key],|r|r.get(0)).optional().local()
    }

    pub fn save_search(
        &mut self,
        path: &str,
        generation: &str,
        key: &[u8],
        uids: &[u32],
        q: &Value,
    ) -> MailResult<String> {
        let hits = json!(uids).to_string();
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .local()?;
        check_generation(&tx, &self.owner, path, generation)?;
        // A message may arrive after the inventory but before the filtered SEARCH.
        let added=tx.execute("INSERT OR IGNORE INTO messages(account,path,uid) SELECT ?,?,value FROM json_each(?) WHERE value>0",
            params![self.owner,path,hits]).local()?;
        tx.execute(
            "UPDATE progress SET total=total+? WHERE account=? AND path=?",
            params![added, self.owner, path],
        )
        .local()?;
        if q["unread"] == true || q["view"] == "starred" {
            tx.execute("UPDATE messages SET seen=iif(?4,0,seen),starred=iif(?5,1,starred)
               WHERE account=?1 AND path=?2 AND uid IN (SELECT value FROM json_each(?3)) AND data IS NOT NULL
                 AND ((?4 AND seen=1) OR (?5 AND starred=0))",
                params![self.owner,path,hits,q["unread"]==true,q["view"]=="starred"]).local()?;
        }
        tx.execute(
            "UPDATE folders SET search_key=?,search_hits=? WHERE account=? AND path=?",
            params![key, hits, self.owner, path],
        )
        .local()?;
        tx.commit().local()?;
        Ok(hits)
    }

    pub fn use_search(&self, path: &str, hits: &str) -> MailResult<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO hits SELECT ?,value FROM json_each(?)",
                params![path, hits],
            )
            .local()?;
        Ok(())
    }

    pub fn flags_due(&self, path: &str, now: i64, budget: usize) -> MailResult<Vec<u32>> {
        self.db.prepare("SELECT uid FROM messages WHERE account=? AND path=? AND data IS NOT NULL AND flags_checked<=?
            ORDER BY flags_checked,uid LIMIT ?").local()?.query_map(params![self.owner,path,now-REFRESH_SECONDS,budget],|r|r.get(0)).local()?
            .collect::<rusqlite::Result<_>>().local()
    }

    pub fn refresh_flags(
        &mut self,
        path: &str,
        generation: &str,
        now: i64,
        updates: &[(u32, Value)],
    ) -> MailResult<()> {
        let tx = self.db.transaction().local()?;
        check_generation(&tx, &self.owner, path, generation)?;
        let mut stmt=tx.prepare("UPDATE messages SET data=json_set(data,'$.keywords',json(?)),seen=?,starred=?,flags_checked=?
            WHERE account=? AND path=? AND uid=? AND data IS NOT NULL").local()?;
        for (uid, keys) in updates {
            stmt.execute(params![
                keys.to_string(),
                keys["$seen"] == true,
                keys["$flagged"] == true,
                now,
                self.owner,
                path,
                uid
            ])
            .local()?;
        }
        drop(stmt);
        tx.commit().local()
    }

    pub fn pending(&self, path: &str, filtered: bool, budget: usize) -> MailResult<Vec<u32>> {
        let sql = if filtered {
            "SELECT h.uid FROM hits h CROSS JOIN messages m ON m.account=?1 AND m.path=h.path AND m.uid=h.uid
             WHERE h.path=?2 AND m.data IS NULL ORDER BY h.uid DESC LIMIT ?3"
        } else {
            "SELECT uid FROM messages WHERE account=?1 AND path=?2 AND data IS NULL ORDER BY uid DESC LIMIT ?3"
        };
        self.db
            .prepare(sql)
            .local()?
            .query_map(params![self.owner, path, budget], |r| r.get(0))
            .local()?
            .collect::<rusqlite::Result<_>>()
            .local()
    }

    pub fn put_batch(
        &mut self,
        path: &str,
        validity: u32,
        generation: &str,
        now: i64,
        requested: &[u32],
        rows: Vec<Value>,
    ) -> MailResult<()> {
        let tx = self.db.transaction().local()?;
        check_generation(&tx, &self.owner, path, generation)?;
        let mut missing: std::collections::BTreeSet<_> = requested.iter().copied().collect();
        let mut added = 0;
        let mut removed = 0;
        for row in rows {
            let loc = Location::parse(&self.owner, field(&row, "id")?)?;
            if loc.1 != path || loc.2 != validity || !missing.remove(&loc.3) {
                return Err("Unexpected IMAP metadata location.".into());
            }
            let row = cacheable(row)?;
            let thread = threads::assign(&tx, &self.owner, &row)?;
            added+=tx.execute("UPDATE messages SET thread=?,received=?,data=?,attached=?,seen=?,starred=?,flags_checked=?
                WHERE account=? AND path=? AND uid=? AND data IS NULL", params![thread,field(&row,"receivedAt")?,
                row.to_string(),row["hasAttachment"]==true,row["keywords"]["$seen"]==true,row["keywords"]["$flagged"]==true,
                now,self.owner,path,loc.3]).local()?;
        }
        // A successful UID FETCH silently omits UIDs expunged between SEARCH and FETCH.
        for uid in missing {
            removed += tx
                .execute(
                    "DELETE FROM messages WHERE account=? AND path=? AND uid=? AND data IS NULL",
                    params![self.owner, path, uid],
                )
                .local()?;
        }
        tx.execute(
            "UPDATE progress SET indexed=indexed+?,total=total-? WHERE account=? AND path=?",
            params![added, removed, self.owner, path],
        )
        .local()?;
        tx.commit().local()
    }
}

fn check_generation(db: &Connection, owner: &str, path: &str, generation: &str) -> MailResult<()> {
    let valid: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM folders WHERE account=? AND path=? AND generation=?)",
            params![owner, path, generation],
            |r| r.get(0),
        )
        .local()?;
    if valid {
        Ok(())
    } else {
        Err("The IMAP folder changed during indexing. Refresh mail.".into())
    }
}

// Cache only outer, server-delivered list metadata. Never accept reader output or raw MIME.
fn cacheable(mut m: Value) -> MailResult<Value> {
    if m.get("plainSource").is_some() || m.get("protectedRevision").is_some() {
        return Err("Reader output cannot be saved in the IMAP metadata index.".into());
    }
    if m["protectedPreview"] == true
        || m["security"]["encrypted"] == true
        || m["security"]["signed"] == true
        || m["encryptionIntent"] == true
    {
        m["preview"] = json!("");
        m["protectedPreview"] = json!(true);
    }
    if let Some(fields) = m.as_object_mut() {
        fields.retain(|name, _| {
            matches!(
                name.as_str(),
                "id" | "accountId"
                    | "threadId"
                    | "emailId"
                    | "gmailThreadId"
                    | "subject"
                    | "from"
                    | "to"
                    | "cc"
                    | "bcc"
                    | "replyTo"
                    | "receivedAt"
                    | "sentAt"
                    | "protectedPreview"
                    | "preview"
                    | "keywords"
                    | "mailboxIds"
                    | "size"
                    | "unsubscribe"
                    | "hasAttachment"
                    | "messageId"
                    | "references"
                    | "inReplyTo"
            )
        });
    }
    Ok(m)
}
