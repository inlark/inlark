use super::{Index, LocalResult};
use crate::{MailResult, read::summary};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

// Keep large JSON payloads out of sorting/grouping. Only the threads actually shown on this
// page need their full metadata decoded. Internal dates are canonical, millisecond UTC strings.
impl Index {
    pub fn page(
        &mut self,
        q: &Value,
        cursor: &Value,
        limit: usize,
        filtered: bool,
        drafts: &HashSet<&str>,
        backfill: bool,
    ) -> MailResult<Value> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .local()?;
        let stale:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM scope s WHERE NOT EXISTS(
            SELECT 1 FROM folders f WHERE f.account=? AND f.path=s.path AND f.generation=s.generation))",
            [&self.owner],|r|r.get(0)).local()?;
        if stale {
            return Err("The IMAP folder changed during indexing. Refresh mail.".into());
        }
        let source = if filtered {
            "hits h CROSS JOIN messages m ON m.account=?1 AND m.path=h.path AND m.uid=h.uid"
        } else {
            "scope s CROSS JOIN messages m ON m.account=?1 AND m.path=s.path"
        };
        let counts = if filtered {
            format!("SELECT count(m.thread),count(*) FROM {source}")
        } else {
            "SELECT coalesce(sum(indexed),0),coalesce(sum(total),0) FROM scope s CROSS JOIN progress p
             ON p.account=? AND p.path=s.path".into()
        };
        let (indexed, total_uids): (u64, u64) = tx
            .query_row(&counts, [&self.owner], |r| Ok((r.get(0)?, r.get(1)?)))
            .local()?;
        let awaiting_ids: u64 = tx.query_row("SELECT count(*) FROM scope s CROSS JOIN pending_identities p
            ON p.account=?1 AND p.path=s.path CROSS JOIN messages m USING(account,path,uid)
            WHERE m.data IS NOT NULL AND (?2=0 OR EXISTS(SELECT 1 FROM hits h WHERE h.path=p.path AND h.uid=p.uid))",
            params![self.owner,filtered],|r|r.get(0)).local()?;
        let indexed = indexed.saturating_sub(awaiting_ids);
        let flags = match (q["unread"].as_bool(), q["view"] == "starred") {
            (Some(true), true) => " AND m.seen=0 AND m.starred=1",
            (Some(true), false) => " AND m.seen=0",
            (_, true) => " AND m.starred=1",
            _ => "",
        };
        let attachment = if q["hasAttachment"] == true {
            " AND m.attached=1"
        } else {
            ""
        };
        let canonical = |d: chrono::DateTime<chrono::Utc>| {
            d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let after = crate::read::query_date(&q["after"])?.map(canonical);
        let before = crate::read::query_date(&q["before"])?.map(canonical);
        let sql=format!("WITH grouped AS MATERIALIZED (
            SELECT m.thread, max(m.received) AS latest FROM {source} WHERE m.thread IS NOT NULL {flags} {attachment}
                AND (?2 IS NULL OR m.received>=?2) AND (?3 IS NULL OR m.received<?3)
                GROUP BY m.thread)
            SELECT (SELECT count(*) FROM grouped),
                   (SELECT json_group_array(thread ORDER BY latest DESC,thread) FROM (
                      SELECT thread,latest FROM grouped WHERE ?4 IS NULL OR latest<?4 OR (latest=?4 AND thread>?5)
                      ORDER BY latest DESC,thread LIMIT ?6 OFFSET ?7))");
        let query_key = ring::digest::digest(&ring::digest::SHA256, q.to_string().as_bytes());
        let position = cursor
            .as_u64()
            .or_else(|| cursor["position"].as_u64())
            .unwrap_or_default()
            .min(i64::MAX as u64);
        let boundary = if cursor.is_object() {
            Some((
                crate::field(cursor, "receivedAt")?.to_owned(),
                crate::field(cursor, "threadId")?.to_owned(),
            ))
        } else if position > 0 {
            // The original positional provider API also gets a keyset anchor across process restarts.
            tx.query_row("SELECT received,thread FROM cursors WHERE account=? AND query_key=? AND position=?",
                params![self.owner,query_key.as_ref(),position],|r|Ok((r.get(0)?,r.get(1)?))).optional().local()?
        } else {
            None
        };
        let (anchor, tid) = boundary.unzip();
        let offset = if anchor.is_some() {
            0
        } else {
            position.min(i64::MAX as u64)
        };
        let (total, threads): (usize, String) = tx
            .query_row(
                &sql,
                params![self.owner, after, before, anchor, tid, limit + 1, offset],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .local()?;
        let mut threads: Vec<String> =
            serde_json::from_str(&threads).map_err(|_| super::DB_ERROR)?;
        let more = threads.len() > limit;
        threads.truncate(limit);
        let mut groups = load_threads(
            &tx,
            &self.owner,
            &threads,
            filtered,
            drafts,
            q,
            after.as_deref(),
            before.as_deref(),
        )?;
        let mut items = Vec::with_capacity(threads.len());
        for thread in threads {
            let group = groups.remove(&thread).ok_or(super::DB_ERROR)?;
            let representative = &group.rows[group.matching.ok_or(super::DB_ERROR)?];
            let date = representative["receivedAt"].clone();
            let subject = json!(
                representative["subject"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(No subject)")
            );
            let preview = representative["preview"].clone();
            let mut item = summary(&self.owner, &thread, group.rows);
            item["receivedAt"] = date;
            item["subject"] = subject;
            item["preview"] = preview;
            items.push(item);
        }
        let incomplete = indexed < total_uids;
        let mut page = json!({"items":items,"total":total,"indexing":{"indexed":indexed,"total":total_uids,"complete":!incomplete}});
        if incomplete {
            page["incomplete"] = json!(true);
        }
        if more || (backfill && incomplete) {
            if let Some(last) = items.last() {
                tx.execute("INSERT OR REPLACE INTO cursors(account,query_key,position,received,thread) VALUES(?,?,?,?,?)",
                    params![self.owner,query_key.as_ref(),position.saturating_add(items.len() as u64).min(i64::MAX as u64),
                    crate::field(last,"receivedAt")?,crate::field(last,"id")?]).local()?;
                tx.execute("DELETE FROM cursors WHERE account=?1 AND seq<(SELECT seq FROM cursors WHERE account=?1 ORDER BY seq DESC LIMIT 1 OFFSET 511)",
                    [&self.owner]).local()?;
            }
            page["next"] = json!(position.saturating_add(items.len() as u64));
        }
        tx.commit().local()?;
        Ok(page)
    }
}

#[derive(Default)]
struct Thread {
    rows: Vec<Value>,
    matching: Option<usize>,
}

#[allow(clippy::too_many_arguments)]
fn load_threads(
    tx: &Transaction<'_>,
    owner: &str,
    threads: &[String],
    filtered: bool,
    drafts: &HashSet<&str>,
    q: &Value,
    after: Option<&str>,
    before: Option<&str>,
) -> MailResult<BTreeMap<String, Thread>> {
    let mut groups = BTreeMap::<String, Thread>::new();
    let mut stmt=tx.prepare("SELECT m.path,m.thread,m.data,m.seen,m.starred,
            s.path IS NOT NULL AND (?3=0 OR EXISTS(SELECT 1 FROM hits h WHERE h.path=m.path AND h.uid=m.uid))
        FROM json_each(?2) j CROSS JOIN messages m ON m.account=?1 AND m.thread=j.value
        LEFT JOIN scope s ON m.path=s.path ORDER BY m.thread,m.received,m.path,m.uid").local()?;
    let mut rows = stmt
        .query(params![owner, json!(threads).to_string(), filtered])
        .local()?;
    while let Some(row) = rows.next().local()? {
        let path: String = row.get(0).local()?;
        let thread: String = row.get(1).local()?;
        let raw: String = row.get(2).local()?;
        let mut m: Value = serde_json::from_str(&raw).map_err(|_| super::DB_ERROR)?;
        let seen: bool = row.get(3).local()?;
        let starred: bool = row.get(4).local()?;
        let keys = m["keywords"].as_object_mut().ok_or(super::DB_ERROR)?;
        for (key, value) in [("$seen", seen), ("$flagged", starred)] {
            if value {
                keys.insert(key.into(), Value::Bool(true));
            } else {
                keys.remove(key);
            }
        }
        if drafts.contains(path.as_str()) {
            keys.insert("$draft".into(), Value::Bool(true));
        }
        m["threadId"] = json!(thread);
        let group = groups.entry(thread).or_default();
        let date = crate::field(&m, "receivedAt")?;
        if row.get::<_, bool>(5).local()?
            && (q["unread"] != true || !seen)
            && (q["view"] != "starred" || starred)
            && (q["hasAttachment"] != true || m["hasAttachment"] == true)
            && after.is_none_or(|a| date >= a)
            && before.is_none_or(|b| date < b)
        {
            group.matching = Some(group.rows.len());
        }
        group.rows.push(m);
    }
    Ok(groups)
}
