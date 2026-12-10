//! Account-scoped arrival monitors. Each account owns its cursor and its retry timer.
//! The last MailService owns the tasks; the tasks never own the service or its monitor.
mod delivery;
mod inbox;
#[cfg(test)]
mod tests;

use super::*;
use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::sync::Weak;
use std::time::Duration;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

const PAGE_SIZE: usize = 100;
const PERIOD: Duration = Duration::from_secs(30);
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(45);

fn millis() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

pub(super) struct Monitor {
    registry: Mutex<Registry>,
    shared: Arc<delivery::Shared>,
    permits: Arc<Semaphore>,
    period: Duration,
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            registry: Default::default(),
            shared: Default::default(),
            permits: Arc::new(Semaphore::new(4)),
            period: PERIOD,
        }
    }
}

#[derive(Default)]
struct Registry {
    core: Weak<Core>,
    workers: BTreeMap<String, Worker>,
}

struct Worker {
    binding: V,
    wake: watch::Sender<()>,
    task: JoinHandle<()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Monitor {
    pub(super) fn start(&self, core: &Arc<Core>) {
        let mut registry = self.registry.lock();
        if registry.core.upgrade().is_some() {
            return;
        }
        registry.core = Arc::downgrade(core);
        if let Ok(settings) = core.settings() {
            self.shared.set_preferences(core, &settings, None);
        }
        self.reconcile(core, &mut registry);
    }

    pub(super) fn preferences(&self, settings: &V) {
        if let Some(core) = self.registry.lock().core.upgrade() {
            self.shared.set_preferences(&core, settings, Some(millis()));
        }
    }

    pub(super) fn wake(&self) {
        let mut registry = self.registry.lock();
        if let Some(core) = registry.core.upgrade() {
            self.reconcile(&core, &mut registry);
        }
    }

    pub(super) fn after_change(&self, method: &str, params: &V) {
        let account_ids: BTreeSet<&str> = match method {
            "mutate" => params[0]["targets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|target| target["accountId"].as_str())
                .collect(),
            "folder" | "mutateAll" if params[0]["accountId"].is_string() => {
                params[0]["accountId"].as_str().into_iter().collect()
            }
            "connect" | "reconnect" | "disconnect" | "refresh" | "undo" | "mutateAll"
            | "setFolderMappings" => return self.wake(),
            _ => return,
        };
        let registry = self.registry.lock();
        for aid in account_ids {
            if let Some(worker) = registry.workers.get(aid) {
                worker.wake.send_replace(());
            }
        }
    }

    fn reconcile(&self, core: &Arc<Core>, registry: &mut Registry) {
        let Ok(accounts) = core.accounts() else {
            return;
        };
        let mut active = BTreeSet::new();
        for account in accounts {
            let (Ok(aid), Ok(cid)) = (id(&account["id"]), id(&account["connectionId"])) else {
                continue;
            };
            let Ok(connection) = core.connection(cid) else {
                continue;
            };
            // Session-only accounts from a previous run need new credentials. Retrying them
            // can't restore the session and may open the system keychain unnecessarily.
            if account["accessRemoved"] == true
                || connection["legacyNeedsLogin"] == true
                || (!connection["credentialId"].is_string()
                    && !core.session.lock().contains_key(cid))
            {
                continue;
            }
            active.insert(aid.to_owned());
            let binding = binding(&account, &connection);
            if let Some(worker) = registry.workers.get(aid)
                && worker.binding == binding
                && !worker.task.is_finished()
            {
                worker.wake.send_replace(());
                continue;
            }
            let (wake, receiver) = watch::channel(());
            let account = Watched {
                aid: aid.to_owned(),
                cid: cid.to_owned(),
                binding: binding.clone(),
                shared: self.shared.clone(),
                permits: self.permits.clone(),
            };
            let task = tokio::spawn(account.run(registry.core.clone(), receiver, self.period));
            registry.workers.insert(
                aid.to_owned(),
                Worker {
                    binding,
                    wake,
                    task,
                },
            );
        }
        registry.workers.retain(|aid, _| active.contains(aid));
        self.shared.retain_accounts(core, &active);
    }
}

fn binding(account: &V, connection: &V) -> V {
    json!([
        account["remoteId"],
        account["connectionId"],
        connection["config"],
        connection["credentialId"],
        connection["microsoft"],
        connection["folders"]
    ])
}

struct Watched {
    aid: String,
    cid: String,
    binding: V,
    shared: Arc<delivery::Shared>,
    permits: Arc<Semaphore>,
}

impl Watched {
    fn current_account(&self, core: &Core) -> Option<V> {
        let account = core.account(&self.aid).ok()?;
        let conn = core.connection(&self.cid).ok()?;
        (account["accessRemoved"] != true && binding(&account, &conn) == self.binding)
            .then_some(account)
    }

    async fn run(self, core: Weak<Core>, mut wake: watch::Receiver<()>, period: Duration) {
        let mut inbox = inbox::Inbox::default();
        let mut failures = 0u32;
        loop {
            let result = {
                let Ok(_permit) = self.permits.acquire().await else {
                    return;
                };
                // Any wakes received while waiting for capacity are covered by this check.
                wake.borrow_and_update();
                let Some(core) = core.upgrade() else { return };
                self.check(&core, &mut inbox).await
            };
            failures = if result.is_ok() {
                0
            } else {
                failures.saturating_add(1)
            };
            tokio::select! {
                _ = sleep(retry_after(period, failures)) => {},
                signal = wake.changed() => {
                    if signal.is_err() { return; }
                    // A burst during a check gets only one trailing check. Also bound
                    // the request rate when focus and mutation events arrive continuously.
                    sleep(period.min(Duration::from_secs(1))).await;
                }
            }
        }
    }

    async fn check(&self, core: &Core, inbox: &mut inbox::Inbox) -> Res<()> {
        let preferences = self.shared.preference_versions();
        let result = timeout(
            SNAPSHOT_TIMEOUT,
            core.provider(
                &self.aid,
                "arrivalSnapshot",
                json!([inbox.state, PAGE_SIZE]),
            ),
        )
        .await
        .map_err(|_| "The mail server did not respond in time.".to_owned())
        .and_then(|r| r);
        let fresh = {
            let _guard = core.connection_gate(&self.cid).read_owned().await;
            let Some(account) = self.current_account(core) else {
                return Ok(());
            };
            let snapshot = match result {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    if let Some(status) = failure_status(&error) {
                        set_status(core, &self.aid, status)?;
                    }
                    return Err(error);
                }
            };
            let at = millis();
            let update = inbox.observe(&self.aid, &snapshot, at)?;
            set_status(core, &self.aid, "connected")?;
            self.shared.unread(core, &self.aid, update.unread);
            // JMAP's Email and Mailbox states cover the whole account. An IMAP
            // inbox token cannot see flag or membership changes in another folder.
            if update.changed
                || (account["protocol"] == "imap" && inbox.refresh_due(Instant::now()))
            {
                // Preserve offline pages. The shell's reload reads the provider first and
                // replaces each cached page on success.
                core.event(json!({"type":"changed","accountId":self.aid}));
                inbox.last_refresh = Some(Instant::now());
            }
            update.fresh
        };
        if !fresh.is_empty() {
            self.deliver(core, &fresh, inbox.inbox_id.as_str(), preferences)
                .await?;
        }
        Ok(())
    }
}

fn retry_after(period: Duration, failures: u32) -> Duration {
    period
        .saturating_mul(1 << failures.saturating_sub(1).min(5))
        .min(Duration::from_secs(300))
}

fn failure_status(error: &str) -> Option<&'static str> {
    let lower = error.to_ascii_lowercase();
    if ["ratelimit", "rate limit", "limiting requests"]
        .iter()
        .any(|s| lower.contains(s))
    {
        None
    } else if [
        "credential",
        "authentication",
        "login failed",
        "refused the login",
        "sign in",
        "imapdisabled",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        Some("authentication")
    } else {
        Some("offline")
    }
}

fn set_status(core: &Core, aid: &str, status: &str) -> Res<()> {
    core.store.atomic(|| {
        let mut account = core.account(aid)?;
        if account["status"] == status {
            return Ok(());
        }
        account["status"] = json!(status);
        match status {
            "authentication" => {
                account["error"] = json!("Sign in again or unlock your credential store.")
            }
            "offline" => {
                account["error"] =
                    json!("The mail server could not be reached. inlark will retry automatically.")
            }
            _ => remove(&mut account, "error"),
        }
        core.store.put("account", aid, aid, &account)?;
        core.account_event()
    })
}
