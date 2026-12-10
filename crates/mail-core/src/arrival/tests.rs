use super::*;

fn ms_date(at: i64) -> String {
    timestamp(OffsetDateTime::from_unix_timestamp_nanos(at as i128 * 1_000_000).unwrap())
}

fn message(mid: &str, at: i64) -> V {
    json!({"id":mid,"accountId":"a","threadId":mid,"mailboxIds":{"inbox":true},"keywords":{},
        "receivedAt":ms_date(at),"subject":"New subject","from":[{"name":"Sam"}]})
}
fn snapshot(state: &str, rows: Vec<V>) -> V {
    json!({"state":state,"mailboxEpoch":"1","inboxId":"inbox","unread":rows.len(),"messages":rows})
}

#[test]
fn first_connection_reset_and_empty_unchanged_samples_are_silent() {
    let now = 1_800_000_000_000;
    let mut inbox = inbox::Inbox::default();
    let first = snapshot("s1", vec![message("before", now - 1)]);
    assert!(inbox.observe("a", &first, now).unwrap().fresh.is_empty());
    let unchanged = inbox.observe("a", &snapshot("s1", vec![]), now).unwrap();
    assert!(!unchanged.changed);
    let at = now + 1000;
    let mut draft = message("draft", at);
    draft["keywords"]["$draft"] = json!(true);
    let mut elsewhere = message("sent", at);
    elsewhere["mailboxIds"] = json!({"sent":true});
    let next = snapshot(
        "s2",
        vec![
            message("one", at),
            message("old", now - 1000),
            draft,
            elsewhere,
            message("future", at + 61_000),
            message("two", at),
            message("one", at),
        ],
    );
    let fresh = inbox.observe("a", &next, at).unwrap().fresh;
    assert_eq!(
        fresh
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    let mut reset = snapshot("s3", vec![message("renumbered", at)]);
    reset["mailboxEpoch"] = json!("2");
    assert!(inbox.observe("a", &reset, at).unwrap().fresh.is_empty());
}

#[test]
fn an_invalid_account_sample_cannot_advance_the_cursor() {
    let mut inbox = inbox::Inbox::default();
    let sample = snapshot("s1", vec![message("m", millis())]);
    assert!(inbox.observe("another", &sample, millis()).is_err());
    assert!(inbox.state.is_null());
}

#[test]
fn retries_back_off_independently_and_recover_to_the_ordinary_interval() {
    assert_eq!(retry_after(PERIOD, 0), PERIOD);
    assert_eq!(retry_after(PERIOD, 2), 2 * PERIOD);
    assert_eq!(retry_after(PERIOD, u32::MAX), Duration::from_secs(300));
    assert_eq!(failure_status("The server is limiting requests."), None);
    assert_eq!(
        failure_status("The server rejected these credentials."),
        Some("authentication")
    );
}

mod loopback;

#[test]
fn unread_is_aggregated_and_disconnected_accounts_lose_queued_alerts() {
    let dir = tempfile::tempdir().unwrap();
    let service = MailService::open(dir.path().into()).unwrap();
    let shared = &service.arrival.shared;
    for (aid, count) in [("a", 2), ("b", 3), ("a", 1)] {
        shared.unread(&service.core, aid, count);
    }
    let pending = service.core.events.lock().drain(..).collect::<Vec<_>>();
    assert_eq!(pending, [json!({"type":"unread","count":4})]);
    service
        .core
        .event(json!({"type":"authCopy","accountId":"a"}));
    service
        .core
        .event(json!({"type":"notification","accountId":"a"}));
    shared.retain_accounts(&service.core, &BTreeSet::from(["b".into()]));
    let pending = service.core.events.lock().drain(..).collect::<Vec<_>>();
    assert_eq!(pending, [json!({"type":"unread","count":3})]);
}

#[tokio::test]
async fn mutations_wake_only_the_affected_accounts_and_coalesce() {
    let monitor = Monitor::default();
    let (a, mut a_rx) = watch::channel(());
    let (b, b_rx) = watch::channel(());
    for (key, wake) in [("a", a), ("b", b)] {
        monitor.registry.lock().workers.insert(
            key.into(),
            Worker {
                binding: V::Null,
                wake,
                task: tokio::spawn(std::future::pending()),
            },
        );
    }
    for _ in 0..10 {
        monitor.after_change(
            "mutate",
            &json!([{"targets":[{"accountId":"a","threadId":"t"}]}]),
        );
    }
    assert!(a_rx.has_changed().unwrap());
    assert!(!b_rx.has_changed().unwrap());
    a_rx.changed().await.unwrap();
    assert!(!a_rx.has_changed().unwrap());
}

#[test]
fn flags_outside_the_imap_inbox_get_a_periodic_reload() {
    let now = Instant::now();
    let mut inbox = inbox::Inbox::default();
    inbox.last_refresh = Some(now);
    assert!(!inbox.refresh_due(now + PERIOD));
    assert!(inbox.refresh_due(now + 4 * PERIOD));
}
