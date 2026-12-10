use super::{DB_ERROR, Index, LocalResult};
use crate::{MailResult, field, read};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

fn resolve(db: &Connection, owner: &str, key: &str) -> MailResult<String> {
    Ok(db
        .query_row(
            "SELECT thread FROM thread_keys WHERE account=? AND key=?",
            params![owner, key],
            |r| r.get(0),
        )
        .optional()
        .local()?
        .unwrap_or_else(|| key.to_owned()))
}

// Every key points directly to its surviving public thread ID. The row number of
// the survivor's own key records discovery order, independently of message date.
pub(super) fn assign(tx: &Transaction<'_>, owner: &str, row: &Value) -> MailResult<String> {
    let header = field(row, "threadId")?;
    let mut keys = vec![header.to_owned()];
    for id in ["messageId", "inReplyTo", "references"]
        .iter()
        .flat_map(|k| row[k].as_array())
        .flatten()
        .filter_map(Value::as_str)
    {
        keys.push(read::thread(owner, id));
    }
    let mut preferred = header.to_owned();
    if let Some(id) = row["emailId"].as_str() {
        let key = json!([owner, "gmail-message", id]).to_string();
        if header == field(row, "id")? {
            preferred = key.clone();
        }
        keys.push(key);
    }
    if let Some(id) = row["gmailThreadId"].as_str() {
        preferred = json!([owner, "gmail-thread", id]).to_string();
        keys.push(preferred.clone());
    }
    let keys = json!(keys).to_string();
    let mut find = tx
        .prepare_cached(
            "SELECT DISTINCT k.thread,t.seq FROM json_each(?2) j
        CROSS JOIN thread_keys k ON k.account=?1 AND k.key=j.value
        JOIN thread_keys t ON t.account=k.account AND t.key=k.thread ORDER BY t.seq",
        )
        .local()?;
    let known = find
        .query_map(params![owner, keys], |r| r.get::<_, String>(0))
        .local()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .local()?;
    let survivor = known.first().unwrap_or(&preferred);
    for other in known.iter().skip(1) {
        tx.execute(
            "UPDATE messages SET thread=? WHERE account=? AND thread=?",
            params![survivor, owner, other],
        )
        .local()?;
        tx.execute(
            "UPDATE thread_keys SET thread=? WHERE account=? AND thread=?",
            params![survivor, owner, other],
        )
        .local()?;
    }
    tx.prepare_cached("INSERT OR IGNORE INTO thread_keys(account,key,thread) SELECT ?1,value,?2 FROM json_each(?3)").local()?
        .execute(params![owner,survivor,keys]).local()?;
    Ok(survivor.clone())
}

impl Index {
    pub fn resolve_thread(&self, id: &str) -> MailResult<String> {
        resolve(&self.db, &self.owner, id)
    }

    pub fn observe(&mut self, rows: &mut [Value], gmail: bool) -> MailResult<()> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .local()?;
        for m in rows.iter_mut() {
            if gmail && (m["emailId"].is_null() || m["gmailThreadId"].is_null()) {
                // A server can omit an optional attribute from a later FETCH.
                // Reuse it only for the exact physical UID and UIDVALIDITY.
                let loc = read::Location::parse(&self.owner, field(m, "id")?)?;
                let cached = tx.prepare_cached("SELECT json_extract(data,'$.emailId'),json_extract(data,'$.gmailThreadId')
                    FROM messages JOIN folders USING(account,path) WHERE account=? AND path=? AND validity=? AND uid=?").local()?
                    .query_row(params![self.owner,loc.1,loc.2,loc.3],|r|Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<String>>(1)?))).optional().local()?;
                if let Some((email, thread)) = cached {
                    for (field, id) in [("emailId", email), ("gmailThreadId", thread)] {
                        if m[field].is_null()
                            && let Some(id) = id
                        {
                            m[field] = json!(id);
                        }
                    }
                }
            }
            m["threadId"] = json!(assign(&tx, &self.owner, m)?);
        }
        // A later member of this batch can bridge two earlier groups.
        for m in rows {
            m["threadId"] = json!(resolve(&tx, &self.owner, field(m, "threadId")?)?);
        }
        tx.commit().local()
    }

    pub fn thread_keys(&self, id: &str) -> MailResult<Vec<String>> {
        let mut stmt = self
            .db
            .prepare("SELECT key FROM thread_keys WHERE account=? AND thread=?")
            .local()?;
        stmt.query_map(params![self.owner, self.resolve_thread(id)?], |r| r.get(0))
            .local()?
            .collect::<rusqlite::Result<_>>()
            .local()
    }

    pub fn thread_uids(&self, path: &str, validity: u32, thread_id: &str) -> MailResult<Vec<u32>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT uid FROM messages JOIN folders USING(account,path)
            WHERE account=? AND path=? AND validity=? AND thread=? ORDER BY uid",
            )
            .local()?;
        stmt.query_map(
            params![self.owner, path, validity, self.resolve_thread(thread_id)?],
            |r| r.get(0),
        )
        .local()?
        .collect::<rusqlite::Result<_>>()
        .local()
    }
}

// Existing profiles already contain the outer headers. Rebuild their aliases locally,
// before the next connection to the server.
pub(super) fn migrate(db: &mut Connection) -> MailResult<()> {
    if db
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .local()?
        != 0
    {
        return Ok(());
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .local()?;
    if tx
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .local()?
        == 0
    {
        let mut stmt = tx.prepare("WITH locations AS MATERIALIZED (SELECT account,path,uid FROM messages WHERE data IS NOT NULL)
            SELECT q.account,q.path,q.uid,m.data FROM locations q CROSS JOIN messages m USING(account,path,uid) ORDER BY q.account,q.path,q.uid").local()?;
        let mut rows = stmt.query([]).local()?;
        while let Some(row) = rows.next().local()? {
            let (owner, path, uid, data): (String, String, u32, String) = (
                row.get(0).local()?,
                row.get(1).local()?,
                row.get(2).local()?,
                row.get(3).local()?,
            );
            let m = serde_json::from_str(&data).map_err(|_| DB_ERROR)?;
            let thread = assign(&tx, &owner, &m)?;
            tx.execute(
                "UPDATE messages SET thread=? WHERE account=? AND path=? AND uid=?",
                params![thread, owner, path, uid],
            )
            .local()?;
        }
        tx.execute_batch("PRAGMA user_version=1").local()?;
    }
    tx.commit().local()
}

impl Index {
    // Queue pre-existing headers once when this endpoint first advertises Gmail IDs.
    // Fresh Gmail locations receive their identifiers in the normal header batch.
    pub fn configure_gmail(&mut self, gmail: bool) -> MailResult<()> {
        let tx = self.db.transaction().local()?;
        if gmail {
            if tx
                .execute(
                    "INSERT OR IGNORE INTO gmail_accounts(account) VALUES(?)",
                    [&self.owner],
                )
                .local()?
                > 0
            {
                tx.execute("INSERT INTO pending_identities SELECT account,path,uid FROM messages WHERE account=? AND data IS NOT NULL",[&self.owner]).local()?;
            }
        } else {
            tx.execute("DELETE FROM gmail_accounts WHERE account=?", [&self.owner])
                .local()?;
        }
        tx.commit().local()
    }

    pub fn pending_identities(
        &self,
        path: &str,
        limit: usize,
        filtered: bool,
    ) -> MailResult<Vec<u32>> {
        let mut stmt = self.db.prepare("SELECT p.uid FROM pending_identities p WHERE account=?1 AND path=?2
            AND (?4=0 OR EXISTS(SELECT 1 FROM hits h WHERE h.path=p.path AND h.uid=p.uid)) ORDER BY uid DESC LIMIT ?3").local()?;
        stmt.query_map(params![self.owner, path, limit, filtered], |r| r.get(0))
            .local()?
            .collect::<rusqlite::Result<_>>()
            .local()
    }

    pub fn backfill_identities(
        &mut self,
        path: &str,
        generation: &str,
        uids: &[u32],
        ids: &std::collections::BTreeMap<u32, crate::gmail::Identity>,
    ) -> MailResult<()> {
        let tx = self.db.transaction().local()?;
        super::check_generation(&tx, &self.owner, path, generation)?;
        for uid in uids {
            if let Some(identity) = ids.get(uid) {
                let data: Option<String> = tx
                    .query_row(
                        "SELECT data FROM messages WHERE account=? AND path=? AND uid=?",
                        params![self.owner, path, uid],
                        |r| r.get(0),
                    )
                    .optional()
                    .local()?
                    .flatten();
                if let Some(data) = data {
                    let mut row = serde_json::from_str(&data).map_err(|_| DB_ERROR)?;
                    identity.apply(&mut row);
                    let thread = assign(&tx, &self.owner, &row)?;
                    tx.execute(
                        "UPDATE messages SET thread=?,data=? WHERE account=? AND path=? AND uid=?",
                        params![thread, row.to_string(), self.owner, path, uid],
                    )
                    .local()?;
                }
            }
            tx.execute(
                "DELETE FROM pending_identities WHERE account=? AND path=? AND uid=?",
                params![self.owner, path, uid],
            )
            .local()?;
        }
        tx.commit().local()
    }
}
