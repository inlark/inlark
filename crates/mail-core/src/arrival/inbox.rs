use super::*;

pub(super) const FRESH_MS: i64 = 5 * 60 * 1000;
const SKEW_MS: i64 = 60 * 1000;
const MAX_SEEN: usize = 4096;

pub(super) fn received(message: &V) -> Option<i64> {
    let at = OffsetDateTime::parse(message["receivedAt"].as_str()?, &Rfc3339).ok()?;
    Some((at.unix_timestamp_nanos() / 1_000_000) as i64)
}

pub(super) fn recent(at: i64, now: i64) -> bool {
    (now - FRESH_MS..=now + SKEW_MS).contains(&at)
}

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) state: V,
    pub(super) inbox_id: V,
    pub(super) last_refresh: Option<Instant>,
    epoch: V,
    since: i64,
    seen: BTreeMap<String, i64>,
}

pub(super) struct Update {
    pub(super) changed: bool,
    pub(super) unread: u64,
    pub(super) fresh: Vec<V>,
}

impl Inbox {
    pub(super) fn refresh_due(&self, now: Instant) -> bool {
        self.last_refresh
            .is_none_or(|last| now.duration_since(last) >= 4 * PERIOD)
    }

    pub(super) fn observe(&mut self, aid: &str, snapshot: &V, now: i64) -> Res<Update> {
        let state = snapshot["state"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("Missing mailbox state.")?;
        let unread = snapshot["unread"].as_u64().ok_or("Missing unread count.")?;
        let messages = array(&snapshot["messages"])?;
        mail::owned(&snapshot["messages"], aid)?;
        if messages.len() > PAGE_SIZE {
            return Err("The mail server exceeded the arrival page limit.".into());
        }
        let initial = self.state.is_null()
            || self.epoch != snapshot["mailboxEpoch"]
            || self.inbox_id != snapshot["inboxId"];
        let changed = initial || self.state != state;
        if initial {
            self.seen.clear();
            // The first successful sample is silent even after long outages or migration.
            // If all current messages fit, their IDs also disambiguate a genuine
            // arrival in the same second on servers with whole-second dates.
            self.since = now / 1000 * 1000 - i64::from(messages.len() < PAGE_SIZE);
        }
        self.seen.retain(|_, at| *at >= now - FRESH_MS);
        let mut fresh = Vec::new();
        for message in messages {
            let (Ok(mid), Ok(_), Some(at)) = (
                id(&message["id"]),
                id(&message["threadId"]),
                received(message),
            ) else {
                continue;
            };
            if !recent(at, now) || message["keywords"]["$draft"] == true {
                continue;
            }
            let Some(folder) = snapshot["inboxId"].as_str() else {
                continue;
            };
            if message["mailboxIds"][folder] != true {
                continue;
            }
            let seen = self.seen.insert(mid.to_owned(), at).is_some();
            if changed && !initial && !seen && at > self.since {
                fresh.push((at, message.clone()));
            }
        }
        if self.seen.len() > MAX_SEEN {
            // Eviction also advances the time fence so that a later page cannot replay IDs.
            let mut times: Vec<_> = self.seen.values().copied().collect();
            let remove = times.len() - MAX_SEEN;
            self.since = self.since.max(*times.select_nth_unstable(remove - 1).1);
            self.seen.retain(|_, at| *at > self.since);
        }
        fresh.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        self.state = json!(state);
        self.epoch = snapshot["mailboxEpoch"].clone();
        self.inbox_id = snapshot["inboxId"].clone();
        Ok(Update {
            changed,
            unread,
            fresh: fresh.into_iter().map(|(_, m)| m).collect(),
        })
    }
}
