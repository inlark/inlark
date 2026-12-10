use super::*;
use crate::index::Index;
use std::collections::BTreeSet;

/// Check the most recent arrivals in each folder directly. Header search can lag SMTP and
/// APPEND independently in Inbox and Sent, even when it already finds older thread members.
async fn recent_thread_uids(
    session: &mut Session,
    count: u32,
    keys: &HashSet<String>,
) -> MailResult<Vec<u32>> {
    let seq = format!("{}:{count}", count.saturating_sub(100) + 1);
    let mut found = Vec::new();
    let mut hits = session
        .fetch(
            seq,
            "(UID FLAGS BODY.PEEK[HEADER.FIELDS (MESSAGE-ID REFERENCES IN-REPLY-TO)])",
        )
        .await
        .map_err(|_| "Cannot check recent thread members.")?;
    while let Some(row) = hits
        .try_next()
        .await
        .map_err(|_| "Could not read conversation headers.")?
    {
        if row.flags().any(|f| matches!(f, Flag::Deleted)) {
            continue;
        }
        let Some(uid) = row.uid else {
            continue;
        };
        let Some(mail) = row
            .header()
            .and_then(|h| MessageParser::default().parse_headers(h))
        else {
            continue;
        };
        if mail.message_id().is_some_and(|id| keys.contains(id))
            || [mail.references(), mail.in_reply_to()].iter().any(|v| {
                v.as_text_list()
                    .into_iter()
                    .flatten()
                    .any(|s| keys.contains(s.as_ref()))
            })
        {
            found.push(uid);
        }
    }
    Ok(found)
}

#[derive(Default)]
struct Lookup {
    searches: BTreeSet<String>,
    headers: HashSet<String>,
    singletons: BTreeMap<(String, u32), BTreeSet<u32>>,
}

impl Lookup {
    fn new(index: &Index, account: &str, threads: &[&str], gmail: bool) -> MailResult<Self> {
        let mut lookup = Self::default();
        for &id in threads {
            let canonical = index.resolve_thread(id)?;
            let mut keys = index.thread_keys(id)?;
            keys.extend([id.to_owned(), canonical.clone()]);
            let mut gmail_messages = BTreeSet::new();
            let mut has_gmail_thread = false;
            for key in keys {
                if let Ok(loc) = Location::parse(account, &key) {
                    lookup
                        .singletons
                        .entry((loc.1, loc.2))
                        .or_default()
                        .insert(loc.3);
                    continue;
                }
                let (owner, kind, value): (String, String, String) =
                    serde_json::from_str(&key).map_err(|_| "Invalid thread ID.")?;
                if owner != account {
                    return Err("Invalid thread ID for this account.".into());
                }
                match kind.as_str() {
                    "thread" if valid_id(&value) => {
                        if key == id || key == canonical {
                            let term = quoted(&format!("<{value}>"))?;
                            lookup.searches.insert(format!("UNDELETED OR HEADER Message-ID {term} OR HEADER References {term} HEADER In-Reply-To {term}"));
                        }
                        lookup.headers.insert(value);
                    }
                    "gmail-thread" | "gmail-message" => {
                        let n: u64 = value.parse().map_err(|_| "Invalid Gmail ID.")?;
                        if gmail {
                            if kind == "gmail-thread" {
                                has_gmail_thread = true;
                                lookup.searches.insert(format!("UNDELETED X-GM-THRID {n}"));
                            } else {
                                gmail_messages.insert(n);
                            }
                        }
                    }
                    _ => return Err("Invalid thread ID.".into()),
                }
            }
            if !has_gmail_thread {
                lookup.searches.extend(
                    gmail_messages
                        .into_iter()
                        .map(|n| format!("UNDELETED X-GM-MSGID {n}")),
                );
            }
        }
        Ok(lookup)
    }
}

pub async fn conversations(
    session: &mut Session,
    account_value: &Value,
    boxes: &[Folder],
    ids: &Value,
    body: bool,
    gmail: bool,
) -> MailResult<Vec<Value>> {
    let account = field(account_value, "id")?;
    let threads = array(ids)?
        .iter()
        .map(|id| id.as_str().ok_or("Invalid thread ID."))
        .collect::<Result<Vec<_>, _>>()?;
    if threads.is_empty() {
        return Ok(Vec::new());
    }
    let mut index = Index::open(account_value)?;
    let lookup = Lookup::new(&index, account, &threads, gmail)?;
    let mut rows = Vec::new();
    let mut examined = Vec::new();
    for b in boxes.iter().filter(|b| b.selectable) {
        let status = session
            .examine(wire(&b.path)?)
            .await
            .map_err(|_| "Cannot read conversation folder.")?;
        if status.exists == 0 {
            continue;
        }
        let validity = status
            .uid_validity
            .filter(|v| *v != 0)
            .ok_or("Missing UIDVALIDITY.")?;
        let mut uids = lookup
            .singletons
            .get(&(b.path.clone(), validity))
            .cloned()
            .unwrap_or_default();
        for id in &threads {
            uids.extend(index.thread_uids(&b.path, validity, id)?);
        }
        for criteria in &lookup.searches {
            uids.extend(crate::mutate::search(session, criteria).await?);
        }
        if !lookup.headers.is_empty() {
            uids.extend(recent_thread_uids(session, status.exists, &lookup.headers).await?);
        }
        let requested: Vec<_> = uids.iter().copied().collect();
        let mut found = metadata(session, account, b, validity, &requested, gmail).await?;
        found.retain(|m| m["keywords"]["$deleted"] != true);
        index.observe(&mut found, gmail)?;
        rows.extend(found);
        examined.push((b, validity, uids));
    }
    // A bridge found in a later folder can join indexed members of a folder
    // we already examined. Re-read only their still-current UIDs.
    for (b, validity, requested) in examined {
        let mut extra = BTreeSet::new();
        for id in &threads {
            extra.extend(
                index
                    .thread_uids(&b.path, validity, id)?
                    .into_iter()
                    .filter(|uid| !requested.contains(uid)),
            );
        }
        if let Some(&first) = extra.first() {
            Location(account.into(), b.path.clone(), validity, first)
                .select(session, false)
                .await?;
            let uids: Vec<_> = extra.into_iter().collect();
            let mut found = metadata(session, account, b, validity, &uids, gmail).await?;
            found.retain(|m| m["keywords"]["$deleted"] != true);
            index.observe(&mut found, gmail)?;
            rows.extend(found);
        }
    }
    let wanted = threads
        .iter()
        .map(|id| index.resolve_thread(id))
        .collect::<MailResult<HashSet<_>>>()?;
    let mut matched = Vec::new();
    for mut row in rows {
        let canonical = index.resolve_thread(field(&row, "threadId")?)?;
        if wanted.contains(&canonical) {
            row["threadId"] = json!(canonical);
            matched.push(row);
        }
    }
    matched.sort_by(message_order);
    propagate_drafts(&mut matched);
    if !body {
        return Ok(matched);
    }

    reader(session, account, threads[0], matched).await
}

async fn reader(
    session: &mut Session,
    account: &str,
    requested: &str,
    matched: Vec<Value>,
) -> MailResult<Vec<Value>> {
    // Try the same representative shown in the summary first. A label can disappear
    // between listing and body FETCH. In that case another location can supply the body.
    let mut emails = BTreeMap::<String, Vec<Value>>::new();
    for row in matched {
        let key = row["emailId"]
            .as_str()
            .unwrap_or(field(&row, "id")?)
            .to_owned();
        emails.entry(key).or_default().push(row);
    }
    let mut result = Vec::new();
    for locations in emails.into_values() {
        let mut last_error = None;
        for row in locations {
            let loc = Location::parse(account, field(&row, "id")?)?;
            let fetch = match full_if_present(session, &loc, MAX_MESSAGE).await {
                Ok(Some(f)) => f,
                Ok(None) => continue,
                Err(err) => {
                    last_error = Some(err);
                    continue;
                }
            };
            let mut m = message(
                &fetch,
                &loc,
                fetch.body().unwrap(),
                true,
                row["keywords"]["$draft"] == true,
            )?;
            // Core verifies a reader response against its requested public handle,
            // including handles that now alias this canonical thread.
            m["threadId"] = json!(requested);
            result.push(m);
            last_error = None;
            break;
        }
        if let Some(err) = last_error {
            return Err(err);
        }
    }
    result.sort_by(message_order);
    if result.is_empty() {
        return Err("This conversation is no longer available.".into());
    }
    Ok(result)
}
