use super::{BATCH, Index, includes};
use crate::{
    MailResult,
    folders::{Folder, wire},
    read::{Location, criteria, keywords, metadata_rows},
    transport::Session,
};
use chrono::Utc;
use futures_util::TryStreamExt;
use serde_json::{Value, json};
use std::collections::HashSet;

pub(crate) async fn query(
    session: &mut Session,
    account: &Value,
    boxes: &[Folder],
    p: &Value,
    gmail: bool,
) -> MailResult<Value> {
    let q = &p[0];
    let search = criteria(q)?;
    let filtered = search != "UNDELETED";
    let search_key = ring::digest::digest(&ring::digest::SHA256, search.as_bytes());
    let limit = p[2].as_u64().unwrap_or(50).clamp(1, 500) as usize;
    let listed: Vec<_> = boxes.iter().filter(|b| b.selectable).collect();
    let drafts = listed
        .iter()
        .filter(|b| b.role == Some("drafts"))
        .map(|b| b.path.as_str())
        .collect();
    let mut index = Index::open(account)?;
    index.sync_listing(&listed)?;
    index.configure_gmail(gmail)?;
    let scope: Vec<_> = listed
        .into_iter()
        .filter(|b| includes(q, &b.path, b.role, b.special))
        .collect();
    let now = Utc::now().timestamp();
    let mut budget = BATCH;
    let mut flags_budget = BATCH;
    let mut identity_budget = BATCH;
    for (i, b) in scope.iter().enumerate() {
        let (validity, generation, empty) =
            select_folder(session, &mut index, &b.path, now).await?;
        index.add_scope(&b.path, &generation)?;
        if filtered {
            let hits = match index.cached_search(&b.path, &generation, search_key.as_ref())? {
                Some(hits) => hits,
                None => {
                    let uids = if empty {
                        Vec::new()
                    } else {
                        crate::mutate::search(session, &search).await?
                    };
                    index.save_search(&b.path, &generation, search_key.as_ref(), &uids, q)?
                }
            };
            index.use_search(&b.path, &hits)?;
        }
        let folders_left = scope.len() - i;
        if gmail {
            let old = index.pending_identities(
                &b.path,
                identity_budget.div_ceil(folders_left),
                filtered,
            )?;
            identity_budget -= old.len();
            for chunk in old.chunks(64) {
                let set = chunk
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                let ids = crate::gmail::identities(session, &set).await?;
                index.backfill_identities(&b.path, &generation, chunk, &ids)?;
            }
        }
        let pending = index.pending(&b.path, filtered, budget.div_ceil(folders_left))?;
        budget -= pending.len();
        fetch_headers(
            session,
            &mut index,
            b,
            validity,
            &generation,
            now,
            &pending,
            gmail,
        )
        .await?;
        let due = index.flags_due(&b.path, now, flags_budget.div_ceil(folders_left))?;
        flags_budget -= due.len();
        fetch_flags(session, &mut index, &b.path, &generation, now, &due).await?;
    }
    index.page(q, &p[1], limit, filtered, &drafts, true)
}

async fn select_folder(
    session: &mut Session,
    index: &mut Index,
    path: &str,
    now: i64,
) -> MailResult<(u32, String, bool)> {
    let status = session
        .examine(wire(path)?)
        .await
        .map_err(|_| "Cannot read folder.")?;
    let validity = status
        .uid_validity
        .filter(|v| *v != 0)
        .ok_or("Missing UIDVALIDITY.")?;
    let stamp = json!([status.exists, status.uid_next, status.highest_modseq]).to_string();
    let mut old = index.snapshot(path)?;
    if old.as_ref().is_some_and(|s| s.validity != validity) {
        // EXAMINE alone proves these locations invalid. Even an interrupted subsequent SEARCH
        // must never let an offline fallback resurrect the previous generation.
        index.reconcile(path, old.as_ref(), validity, &stamp, 0, &[], None)?;
        old = index.snapshot(path)?;
    }
    let generation = if let Some(old) = old.as_ref().filter(|s| s.fresh(validity, &stamp, now)) {
        old.generation.clone()
    } else {
        let uids = if status.exists == 0 {
            Vec::new()
        } else {
            crate::mutate::search(session, "UNDELETED").await?
        };
        let flags = if !uids.is_empty()
            && old.as_ref().is_some_and(|s| s.validity == validity)
            && index.has_headers(path)?
        {
            Some((
                crate::mutate::search(session, "UNDELETED UNSEEN").await?,
                crate::mutate::search(session, "UNDELETED FLAGGED").await?,
            ))
        } else {
            None
        };
        index.reconcile(
            path,
            old.as_ref(),
            validity,
            &stamp,
            now,
            &uids,
            flags
                .as_ref()
                .map(|(unseen, starred)| (unseen.as_slice(), starred.as_slice())),
        )?
    };
    Ok((validity, generation, status.exists == 0))
}

#[allow(clippy::too_many_arguments)]
async fn fetch_headers(
    session: &mut Session,
    index: &mut Index,
    b: &Folder,
    validity: u32,
    generation: &str,
    now: i64,
    pending: &[u32],
    gmail: bool,
) -> MailResult<()> {
    let owner = &index.owner;
    if pending.is_empty() {
        return Ok(());
    }
    let rows = metadata_rows(session, owner, b, validity, pending, false, gmail).await?;
    if rows.len() != pending.len() {
        let found: HashSet<_> = rows
            .iter()
            .filter_map(|row| {
                Location::parse(owner, row["id"].as_str()?)
                    .ok()
                    .map(|l| l.3)
            })
            .collect();
        let missing = pending
            .iter()
            .filter(|u| !found.contains(u))
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        if !missing.is_empty()
            && !crate::mutate::search(session, &format!("UNDELETED UID {missing}"))
                .await?
                .is_empty()
        {
            return Err(
                "The IMAP server returned incomplete message metadata. Refresh mail to retry."
                    .into(),
            );
        }
    }
    index.put_batch(&b.path, validity, generation, now, pending, rows)?;
    Ok(())
}

async fn fetch_flags(
    session: &mut Session,
    index: &mut Index,
    path: &str,
    generation: &str,
    now: i64,
    due: &[u32],
) -> MailResult<()> {
    if due.is_empty() {
        return Ok(());
    }
    let set = due.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let mut stream = session
        .uid_fetch(set, "(UID FLAGS)")
        .await
        .map_err(|_| "Could not request message flags.")?;
    let mut flags = Vec::new();
    while let Some(row) = stream
        .try_next()
        .await
        .map_err(|_| "Could not read message flags.")?
    {
        if let Some(uid) = row.uid.filter(|u| due.contains(u)) {
            flags.push((uid, keywords(&row)));
        }
    }
    index.refresh_flags(path, generation, now, &flags)?;
    Ok(())
}
