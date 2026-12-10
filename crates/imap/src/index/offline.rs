use super::{Index, LocalResult};
use crate::{MailResult, read::criteria};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(crate) fn includes(q: &Value, path: &str, role: Option<&str>, special: Option<&str>) -> bool {
    if let Some(id) = q["mailboxId"].as_str() {
        return path == id;
    }
    let view = q["view"].as_str().unwrap_or("inbox");
    if matches!(view, "all" | "starred") {
        !matches!(role, Some("trash" | "junk")) && special != Some("starred")
    } else {
        role == Some(view)
    }
}

/// Reads a previously authenticated account's durable metadata when its server is unreachable.
/// Body searches can be answered only from a prior server search for the same criteria.
pub fn cached_query(account: &Value, p: &Value) -> MailResult<Option<Value>> {
    let Some(mut index) = Index::existing(account)? else {
        return Ok(None);
    };
    let encoded: Option<String> = index
        .db
        .query_row(
            "SELECT listing FROM listings WHERE account=?",
            [&index.owner],
            |r| r.get(0),
        )
        .optional()
        .local()?;
    let Some(encoded) = encoded else {
        return Ok(None);
    };
    let listing: Vec<(String, Option<String>, Option<String>)> =
        serde_json::from_str(&encoded).map_err(|_| super::DB_ERROR)?;
    let q = &p[0];
    let search = criteria(q)?;
    let key = ring::digest::digest(&ring::digest::SHA256, search.as_bytes());
    let filtered = ["text", "from", "to", "subject"]
        .iter()
        .any(|k| q[k].as_str().is_some_and(|s| !s.is_empty()));
    let mut drafts = HashSet::new();
    let mut missing = false;
    let mut covered = false;
    for (path, role, special) in &listing {
        if role.as_deref() == Some("drafts") {
            drafts.insert(path.as_str());
        }
        if !includes(q, path, role.as_deref(), special.as_deref()) {
            continue;
        }
        let Some(snapshot) = index.snapshot(path)? else {
            missing = true;
            continue;
        };
        if snapshot.checked == 0 {
            missing = true;
        }
        if filtered {
            let Some(hits) = index.cached_search(path, &snapshot.generation, key.as_ref())? else {
                missing = true;
                continue;
            };
            index.use_search(path, &hits)?;
        }
        index.add_scope(path, &snapshot.generation)?;
        covered = true;
    }
    if !covered && missing {
        return Ok(None);
    }
    let limit = p[2].as_u64().unwrap_or(50).clamp(1, 500) as usize;
    let mut page = index.page(q, &p[1], limit, filtered, &drafts, false)?;
    page["offline"] = json!(true);
    if missing {
        page["incomplete"] = json!(true);
        page["indexing"]["complete"] = json!(false);
    }
    Ok(Some(page))
}
