use super::inbox::{received, recent};
use super::*;

#[derive(Default)]
pub(super) struct Shared {
    state: Mutex<Published>,
}

#[derive(Default)]
struct Published {
    counts: BTreeMap<String, u64>,
    copy: Preference,
    notifications: Preference,
    last_copy: Option<i64>,
}

#[derive(Default)]
struct Preference {
    enabled: bool,
    since: Option<i64>,
    version: u64,
}

impl Preference {
    fn set(&mut self, enabled: bool, since: Option<i64>) {
        if enabled != self.enabled {
            self.enabled = enabled;
            self.since = since;
            self.version = self.version.wrapping_add(1);
        }
    }

    fn allows(&self, at: i64) -> bool {
        self.enabled && self.since.is_none_or(|since| at > since)
    }
}

pub(super) struct PreferenceVersions {
    copy: u64,
    notifications: u64,
}

impl Shared {
    pub(super) fn preference_versions(&self) -> PreferenceVersions {
        let state = self.state.lock();
        PreferenceVersions {
            copy: state.copy.version,
            notifications: state.notifications.version,
        }
    }

    pub(super) fn set_preferences(&self, core: &Core, settings: &V, since: Option<i64>) {
        let mut state = self.state.lock();
        state.copy.set(auth::auto_copy_enabled(settings), since);
        state
            .notifications
            .set(settings["notifications"] == true, since);
        core.events.lock().retain(|ev| match ev["type"].as_str() {
            Some("authCopy") => state.copy.enabled,
            Some("notification") => state.notifications.enabled,
            _ => true,
        });
    }

    pub(super) fn unread(&self, core: &Core, aid: &str, count: u64) {
        let mut state = self.state.lock();
        if state.counts.insert(aid.into(), count) != Some(count) {
            Self::total(core, &state.counts);
        }
    }

    pub(super) fn retain_accounts(&self, core: &Core, accounts: &BTreeSet<String>) {
        let mut state = self.state.lock();
        let before = state.counts.len();
        state.counts.retain(|aid, _| accounts.contains(aid));
        if before != state.counts.len() {
            Self::total(core, &state.counts);
        }
        core.events.lock().retain(|ev| {
            !matches!(ev["type"].as_str(), Some("authCopy" | "notification"))
                || ev["accountId"]
                    .as_str()
                    .is_some_and(|aid| accounts.contains(aid))
        });
    }

    fn total(core: &Core, counts: &BTreeMap<String, u64>) {
        let count = counts.values().copied().fold(0u64, u64::saturating_add);
        core.event(json!({"type":"unread","count":count}));
    }

    fn can_copy(&self, at: i64, now: i64, version: u64) -> bool {
        let state = self.state.lock();
        recent(at, now)
            && state.copy.version == version
            && state.copy.allows(at)
            && state.last_copy.is_none_or(|last| at >= last)
    }
}

impl Watched {
    pub(super) async fn deliver(
        &self,
        core: &Core,
        fresh: &[V],
        inbox: Option<&str>,
        preferences: PreferenceVersions,
    ) -> Res<()> {
        let Some(inbox) = inbox else { return Ok(()) };
        let copy = if auth::auto_copy_enabled(&core.settings()?) {
            timeout(
                Duration::from_secs(20),
                self.verification(core, fresh, inbox, preferences.copy),
            )
            .await
            .ok()
            .flatten()
        } else {
            None
        };

        let _guard = core.connection_gate(&self.cid).read_owned().await;
        let Some(account) = self.current_account(core) else {
            return Ok(());
        };
        let settings = core.settings()?;
        let now = millis();
        let mut state = self.shared.state.lock();
        let mut queue = core.events.lock();
        let mut copied = None;
        if let Some((message, candidate)) = copy
            && let Some(at) = received(message)
            && recent(at, now)
            && state.copy.version == preferences.copy
            && state.copy.allows(at)
            && auth::auto_copy_enabled(&settings)
            && state.last_copy.is_none_or(|latest| at >= latest)
        {
            // Only the latest verified value can win if multiple accounts arrive before the UI drains.
            queue.retain(|e| e["type"] != "authCopy");
            queue.push_back(
                json!({"type":"authCopy","accountId":self.aid,"threadId":message["threadId"],
                "candidate":candidate,"receivedAt":message["receivedAt"]}),
            );
            state.last_copy = Some(at);
            copied = message["threadId"].as_str();
        }
        if settings["notifications"] == true
            && state.notifications.version == preferences.notifications
            && let Some(event) = notification(&account, fresh, copied, &state.notifications, now)
        {
            queue.retain(|e| e["type"] != "notification" || e["accountId"] != self.aid);
            queue.push_back(event);
        }
        Ok(())
    }

    async fn verification<'a>(
        &self,
        core: &Core,
        fresh: &'a [V],
        inbox: &str,
        version: u64,
    ) -> Option<(&'a V, V)> {
        // Prefer likely candidates in a burst, but a body-only verification code can still win.
        // Summaries only rank work; automatic copy always requires a checked full message.
        let mut eligible: Vec<_> = fresh
            .iter()
            .filter(|m| {
                received(m).is_some_and(|at| self.shared.can_copy(at, millis(), version))
                    && m["protectedPreview"] != true
                    && m["security"]["encrypted"] != true
                    && m["encryptionIntent"] != true
                    && m["size"].as_u64().is_some_and(|n| n <= 2 * 1024 * 1024)
            })
            .map(|m| (mail::candidate(m, true).is_none(), m))
            .collect();
        eligible.sort_by_key(|(no_hint, _)| *no_hint);
        let mut best: Option<(&V, V)> = None;
        for (_, arrival) in eligible.into_iter().take(12) {
            // A hint determines fetch order, never which valid value takes precedence.
            if best
                .as_ref()
                .is_some_and(|(m, _)| received(m) >= received(arrival))
            {
                continue;
            }
            if !self.shared.can_copy(received(arrival)?, millis(), version) {
                continue;
            }
            let mid = &arrival["id"];
            let Ok(rows) = core
                .provider(&self.aid, "messages", json!([[mid], true]))
                .await
            else {
                continue;
            };
            let Some(message) = rows
                .as_array()
                .and_then(|ms| ms.iter().find(|m| m["id"] == *mid))
            else {
                continue;
            };
            if message["accountId"] != self.aid
                || message["threadId"] != arrival["threadId"]
                || message["mailboxIds"][inbox] != true
                || message["keywords"]["$draft"] == true
                || message["security"]["encrypted"] == true
                || message["encryptionIntent"] == true
            {
                continue;
            }
            // Keep verification-body work transient, including when a provider requires
            // the original MIME to check the protection envelope.
            let mut message = message.clone();
            if !message["plainSource"].is_string() {
                let Ok(raw) = core
                    .provider(&self.aid, "rawMessage", json!([mid, 2 * 1024 * 1024]))
                    .await
                else {
                    continue;
                };
                message["plainSource"] = raw;
            }
            let Ok(read) = core.read_message(&self.aid, &message).await else {
                continue;
            };
            if let Some(candidate) = read.get("authCandidate") {
                best = Some((arrival, candidate.clone()));
            }
        }
        best
    }
}

fn notification(
    account: &V,
    fresh: &[V],
    copied: Option<&str>,
    preference: &Preference,
    now: i64,
) -> Option<V> {
    let mut threads = BTreeSet::new();
    let mut messages = fresh.iter().filter(|m| {
        let thread = m["threadId"].as_str();
        m["keywords"]["$seen"] != true
            && thread != copied
            && received(m).is_some_and(|at| recent(at, now) && preference.allows(at))
            && threads.insert(thread)
    });
    let first = messages.next()?;
    let count = 1 + messages.count();
    let sender = &first["from"][0];
    let (title, body) = if count == 1 {
        (
            sender["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| sender["email"].as_str())
                .unwrap_or("New email")
                .to_owned(),
            first["subject"].as_str().unwrap_or(""),
        )
    } else {
        (
            format!("{count} new conversations"),
            account["name"].as_str().unwrap_or(""),
        )
    };
    Some(
        json!({"type":"notification","accountId":account["id"],"threadId":first["threadId"],
        "receivedAt":first["receivedAt"],"title":title,"body":body}),
    )
}
