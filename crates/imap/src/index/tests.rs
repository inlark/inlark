use super::*;
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

mod wire;

struct Profile(PathBuf);
impl Profile {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("inlark-metadata-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn account(&self, id: &str) -> Value {
        json!({"id":id,"profileDirectory":self.0,"config":{"incoming":{"host":"mail.example","port":993,"username":id}}})
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn message(owner: &str, path: &str, validity: u32, uid: u32, thread: &str, date: i64) -> Value {
    let date = chrono::DateTime::from_timestamp(date, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    json!({"id":Location(owner.into(),path.into(),validity,uid).id(),"accountId":owner,"threadId":thread,
        "subject":format!("Message {uid}"),"receivedAt":date,"preview":"snippet","keywords":{},"mailboxIds":{(path):true},
        "from":[{"email":"sender@example.test"}],"hasAttachment":false})
}

fn thread_uids(account: &Value, path: &str, validity: u32, thread: &str) -> MailResult<Vec<u32>> {
    Index::open(account)?.thread_uids(path, validity, thread)
}

fn sync(index: &mut Index, path: &str, validity: u32, uids: &[u32]) -> String {
    let old = index.snapshot(path).unwrap();
    index
        .reconcile(path, old.as_ref(), validity, "stamp", 1000, uids, None)
        .unwrap()
}

fn page(index: &mut Index, cursor: &Value, limit: usize) -> Value {
    index
        .page(
            &json!({"view":"all"}),
            cursor,
            limit,
            false,
            &HashSet::new(),
            true,
        )
        .unwrap()
}

#[test]
fn historical_batches_survive_restart_and_reach_oldest_sparse_uid() {
    let profile = Profile::new();
    let account = profile.account("work");
    let mut index = Index::open(&account).unwrap();
    let uids: Vec<_> = (1..=5099).map(|v| v * 7).collect();
    let generation = sync(&mut index, "Inbox", 4, &uids);
    let mut visited = BTreeSet::new();
    for pass in 0.. {
        // Every pass opens the file from scratch; no in-memory high-water mark is involved.
        let mut index = Index::open(&account).unwrap();
        assert_eq!(
            index.snapshot("Inbox").unwrap().unwrap().generation,
            generation
        );
        let batch = index.pending("Inbox", false, BATCH).unwrap();
        if batch.is_empty() {
            break;
        }
        assert!(batch.len() <= BATCH);
        assert!(batch.iter().all(|n| visited.insert(*n)));
        let rows = batch
            .iter()
            .map(|n| message("work", "Inbox", 4, *n, &n.to_string(), *n as i64))
            .collect();
        index
            .put_batch("Inbox", 4, &generation, 1000, &batch, rows)
            .unwrap();
        if pass == 0 {
            index.add_scope("Inbox", &generation).unwrap();
            let first = page(&mut index, &json!(0), 50);
            assert_eq!(
                first["indexing"],
                json!({"indexed":BATCH,"total":5099,"complete":false})
            );
            assert_eq!(first["items"].as_array().unwrap().len(), 50);
        }
    }
    assert_eq!(visited, uids.iter().copied().collect());
    index.add_scope("Inbox", &generation).unwrap();
    let last = page(&mut index, &json!(5098), 50);
    assert_eq!(last["total"], 5099);
    assert_eq!(last["items"][0]["id"], "7");
    assert_eq!(
        last["indexing"],
        json!({"indexed":5099,"total":5099,"complete":true})
    );
    assert!(last.get("next").is_none());
}

#[test]
fn persisted_keyset_handles_equal_dates_new_arrivals_and_expunge() {
    let profile = Profile::new();
    let account = profile.account("a");
    let mut idx = Index::open(&account).unwrap();
    let gen1 = sync(&mut idx, "Inbox", 8, &[1, 2, 3, 4]);
    let rows = ["a", "b", "c", "d"]
        .iter()
        .enumerate()
        .map(|(i, id)| message("a", "Inbox", 8, i as u32 + 1, id, 900))
        .collect();
    idx.put_batch("Inbox", 8, &gen1, 1000, &[1, 2, 3, 4], rows)
        .unwrap();
    idx.add_scope("Inbox", &gen1).unwrap();
    let first = page(&mut idx, &json!(0), 2);
    assert_eq!(first["items"][0]["id"], "a");
    let last = &first["items"][1];
    let cursor = json!({"receivedAt":last["receivedAt"],"threadId":last["id"],"position":2});
    drop(idx);
    let mut idx = Index::open(&account).unwrap();
    let gen2 = sync(&mut idx, "Inbox", 8, &[2, 3, 4, 5, 6]);
    idx.put_batch(
        "Inbox",
        8,
        &gen2,
        1100,
        &[5, 6],
        vec![
            message("a", "Inbox", 8, 5, "new", 1000),
            message("a", "Inbox", 8, 6, "aa", 900),
        ],
    )
    .unwrap();
    idx.add_scope("Inbox", &gen2).unwrap();
    let next = page(&mut idx, &cursor, 2);
    assert_eq!(next["total"], 5);
    assert_eq!(next["items"][0]["id"], "c");
    assert_eq!(next["items"][1]["id"], "d");
    assert_eq!(next["items"], page(&mut idx, &first["next"], 2)["items"]);
    assert!(next.get("next").is_none());
}

#[test]
fn account_folder_and_generation_fence_reused_uids_and_inflight_fetches() {
    let profile = Profile::new();
    let a = profile.account("a");
    let b = profile.account("b");
    let mut idx = Index::open(&a).unwrap();
    let inbox = sync(&mut idx, "Inbox", 7, &[1, 2]);
    let sent = sync(&mut idx, "Sent", 7, &[1]);
    let mut second = Index::open(&b).unwrap();
    let other = sync(&mut second, "Inbox", 7, &[1]);
    for (db, owner, path, generation) in [
        (&mut idx, "a", "Inbox", &inbox),
        (&mut second, "b", "Inbox", &other),
    ] {
        db.put_batch(
            path,
            7,
            generation,
            1000,
            &[1],
            vec![message(owner, path, 7, 1, "same", 1)],
        )
        .unwrap();
    }
    idx.put_batch(
        "Sent",
        7,
        &sent,
        1000,
        &[1],
        vec![message("a", "Sent", 7, 1, "same", 2)],
    )
    .unwrap();
    let replacing = sync(&mut idx, "Inbox", 8, &[1]);
    assert!(
        idx.put_batch(
            "Inbox",
            7,
            &inbox,
            1001,
            &[1],
            vec![message("a", "Inbox", 7, 1, "old", 1)]
        )
        .is_err()
    );
    assert_eq!(idx.pending("Inbox", false, BATCH).unwrap(), vec![1]);
    assert!(thread_uids(&a, "Inbox", 7, "same").unwrap().is_empty());
    assert!(thread_uids(&a, "Inbox", 8, "same").unwrap().is_empty());
    assert_eq!(thread_uids(&a, "Sent", 7, "same").unwrap(), vec![1]);
    assert_eq!(thread_uids(&b, "Inbox", 7, "same").unwrap(), vec![1]);
    idx.add_scope("Inbox", &replacing).unwrap();
    assert_eq!(page(&mut idx, &json!(0), 2)["total"], 0);
    idx.sync_listing(&[]).unwrap();
    assert!(thread_uids(&a, "Sent", 7, "same").unwrap().is_empty());
    remove_account(&profile.0, "a").unwrap();
    assert!(idx.snapshot("Inbox").unwrap().is_none());
    assert!(
        idx.page(&json!({}), &Value::Null, 2, false, &HashSet::new(), true)
            .is_err()
    );
    let mut changed = b.clone();
    changed["config"]["incoming"]["username"] = json!("another-login");
    assert!(
        thread_uids(&changed, "Inbox", 7, "same")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn mutations_search_membership_and_flag_reconcile_do_not_discard_untouched_headers() {
    let profile = Profile::new();
    let account = profile.account("a");
    let mut idx = Index::open(&account).unwrap();
    let gen1 = sync(&mut idx, "Inbox", 1, &[1, 2, 3, 4]);
    let rows = (1..=4)
        .map(|n| message("a", "Inbox", 1, n, &n.to_string(), n as i64))
        .collect();
    idx.put_batch("Inbox", 1, &gen1, 1000, &[1, 2, 3, 4], rows)
        .unwrap();
    idx.save_search("Inbox", &gen1, b"key", &[1, 3], &json!({}))
        .unwrap();
    let changed = Location("a".into(), "Inbox".into(), 1, 1).id();
    invalidate_messages(
        &account,
        &json!([{(changed):{"keywords":{"$seen":true}}},[]]),
    )
    .unwrap();
    assert!(idx.cached_search("Inbox", &gen1, b"key").unwrap().is_none());
    let old = idx.snapshot("Inbox").unwrap().unwrap();
    assert!(!old.fresh(1, "stamp", 1000));
    // Message 2 was expunged and an external client changed seen/starred.
    let gen2 = idx
        .reconcile(
            "Inbox",
            Some(&old),
            1,
            "new",
            1001,
            &[1, 3, 4],
            Some((&[4], &[3])),
        )
        .unwrap();
    assert_eq!(idx.pending("Inbox", false, BATCH).unwrap(), vec![1]);
    idx.add_scope("Inbox", &gen2).unwrap();
    idx.use_search("Inbox", "[3]").unwrap();
    let starred = idx
        .page(
            &json!({"view":"starred"}),
            &Value::Null,
            50,
            true,
            &HashSet::new(),
            true,
        )
        .unwrap();
    assert_eq!(
        starred["indexing"],
        json!({"indexed":1,"total":1,"complete":true})
    );
    assert_eq!(
        starred["items"][0]["messages"][0]["keywords"],
        json!({"$seen":true,"$flagged":true})
    );
    idx.refresh_flags(
        "Inbox",
        &gen2,
        1050,
        &[(4, json!({"$answered":true,"custom":true}))],
    )
    .unwrap();
    let mail = page(&mut idx, &Value::Null, 50);
    assert_eq!(
        mail["items"][0]["messages"][0]["keywords"],
        json!({"$answered":true,"custom":true})
    );
    assert_eq!(mail["indexing"]["indexed"], 2);
    assert_eq!(mail["indexing"]["total"], 3);
    assert!(thread_uids(&account, "Inbox", 1, "2").unwrap().is_empty());
}

#[test]
fn summary_uses_matching_representative_and_full_known_thread() {
    let profile = Profile::new();
    let account = profile.account("a");
    let mut idx = Index::open(&account).unwrap();
    for (path, uid, date) in [("Inbox", 10, 10), ("Sent", 11, 20)] {
        let generation = sync(&mut idx, path, 1, &[uid]);
        idx.put_batch(
            path,
            1,
            &generation,
            1000,
            &[uid],
            vec![message("a", path, 1, uid, "root", date)],
        )
        .unwrap();
        if path == "Inbox" {
            idx.add_scope(path, &generation).unwrap();
        }
    }
    let item = &page(&mut idx, &Value::Null, 50)["items"][0];
    assert_eq!(item["subject"], "Message 10");
    assert_eq!(item["count"], 2);
    assert_eq!(item["messages"][1]["subject"], "Message 11");
}

#[test]
fn precise_date_bounds_apply_to_messages_before_thread_grouping() {
    let account = json!({"id":"date-filter"});
    let mut idx = Index::open(&account).unwrap();
    let generation = sync(&mut idx, "Inbox", 1, &[1, 2, 3]);
    let rows = (1..=3)
        .map(|id| message("date-filter", "Inbox", 1, id, "root", id as i64))
        .collect();
    idx.put_batch("Inbox", 1, &generation, 1000, &[1, 2, 3], rows)
        .unwrap();
    idx.add_scope("Inbox", &generation).unwrap();
    let q = json!({"after":"1970-01-01T01:00:02+01:00","before":"1970-01-01T00:00:03Z"});
    assert_eq!(
        crate::read::criteria(&q).unwrap(),
        "UNDELETED SINCE 31-Dec-1969 BEFORE 03-Jan-1970"
    );
    let page = idx
        .page(&q, &Value::Null, 50, false, &HashSet::new(), true)
        .unwrap();
    assert_eq!(page["items"][0]["subject"], "Message 2");
    assert_eq!(page["items"][0]["count"], 3);
    close(&account);
}

#[test]
fn no_profile_callers_resume_in_memory_until_the_account_closes() {
    let account = json!({"id":"session-only"});
    let mut idx = Index::open(&account).unwrap();
    let generation = sync(&mut idx, "Inbox", 1, &[1, 2]);
    idx.put_batch(
        "Inbox",
        1,
        &generation,
        1000,
        &[2],
        vec![message("session-only", "Inbox", 1, 2, "root", 2)],
    )
    .unwrap();
    drop(idx);
    assert_eq!(
        Index::open(&account)
            .unwrap()
            .pending("Inbox", false, 10)
            .unwrap(),
        vec![1]
    );
    assert_eq!(thread_uids(&account, "Inbox", 1, "root").unwrap(), vec![2]);
    close(&account);
    assert!(Index::existing(&account).unwrap().is_none());
}
#[test]
fn search_can_discover_new_uids_and_fresher_flags_than_the_last_inventory() {
    let account = json!({"id":"a"});
    let mut idx = Index::open(&account).unwrap();
    let generation = sync(&mut idx, "Inbox", 7, &[1]);
    let mut m = message("a", "Inbox", 7, 1, "old", 1);
    m["keywords"] = json!({"$seen":true});
    idx.put_batch("Inbox", 7, &generation, 1000, &[1], vec![m])
        .unwrap();
    let q = json!({"view":"starred","unread":true});
    let hits = idx
        .save_search("Inbox", &generation, b"test", &[1, 2], &q)
        .unwrap();
    idx.add_scope("Inbox", &generation).unwrap();
    idx.use_search("Inbox", &hits).unwrap();
    assert_eq!(idx.pending("Inbox", true, 128).unwrap(), vec![2]);
    let page = idx
        .page(&q, &Value::Null, 50, true, &HashSet::new(), true)
        .unwrap();
    assert_eq!(page["items"][0]["unread"], true);
    assert_eq!(page["items"][0]["starred"], true);
    assert_eq!(
        page["indexing"],
        json!({"indexed":1,"total":2,"complete":false})
    );
}

#[test]
fn failed_batch_rolls_back_and_protected_plaintext_never_reaches_disk() {
    let profile = Profile::new();
    let account = profile.account("a");
    let mut idx = Index::open(&account).unwrap();
    let generation = sync(&mut idx, "Inbox", 1, &[1, 2]);
    let mut m = message("a", "Inbox", 1, 1, "root", 1);
    let secret = "private fixture plaintext";
    m["protectedPreview"] = json!(true);
    for k in [
        "text",
        "html",
        "authCandidate",
        "auth",
        "attachments",
        "preview",
    ] {
        m[k] = json!(secret);
    }
    assert!(
        idx.put_batch(
            "Inbox",
            1,
            &generation,
            1000,
            &[1, 2],
            vec![m.clone(), message("a", "wrong", 1, 2, "bad", 0)]
        )
        .is_err()
    );
    assert_eq!(idx.pending("Inbox", false, BATCH).unwrap(), vec![2, 1]);
    let mut decrypted = m.clone();
    decrypted["plainSource"] = json!(secret);
    decrypted["subject"] = json!(secret);
    assert!(
        idx.put_batch("Inbox", 1, &generation, 1000, &[1], vec![decrypted])
            .is_err()
    );
    idx.put_batch("Inbox", 1, &generation, 1000, &[1, 2], vec![m])
        .unwrap();
    idx.add_scope("Inbox", &generation).unwrap();
    let page = page(&mut idx, &Value::Null, 10);
    assert_eq!(page["items"][0]["preview"], "");
    assert_eq!(
        page["indexing"],
        json!({"indexed":1,"total":1,"complete":true})
    );
    assert!(!page.to_string().contains(secret));
    drop(idx);
    let bytes = std::fs::read(profile.0.join(DB_NAME)).unwrap();
    assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
}

#[test]
fn bridges_merge_into_oldest_thread_and_preserve_aliases_after_reopen() {
    let profile = Profile::new();
    let account = profile.account("a");
    let mut idx = Index::open(&account).unwrap();
    let inbox = sync(&mut idx, "Inbox", 9, &[1, 2, 3, 4, 5]);
    let sent = sync(&mut idx, "Sent", 2, &[1]);
    let put = |idx: &mut Index, uid, mid: &str, refs: &[&str], reply: &[&str]| {
        let header_root = refs
            .first()
            .or_else(|| reply.first())
            .copied()
            .unwrap_or(mid);
        let mut m = message(
            "a",
            "Inbox",
            9,
            uid,
            &crate::read::thread("a", header_root),
            uid.into(),
        );
        m["messageId"] = json!([mid]);
        m["references"] = json!(refs);
        m["inReplyTo"] = json!(reply);
        idx.put_batch("Inbox", 9, &inbox, 1, &[uid], vec![m])
            .unwrap();
    };
    put(&mut idx, 1, "child@x", &[], &["parent@x"]);
    put(&mut idx, 2, "d@x", &[], &[]);
    put(&mut idx, 3, "e@x", &[], &[]);
    let oldest = crate::read::thread("a", "parent@x");
    let d = crate::read::thread("a", "d@x");
    let e = crate::read::thread("a", "e@x");
    put(&mut idx, 4, "bridge@x", &["e@x", "d@x"], &[]);
    assert_eq!(idx.resolve_thread(&e).unwrap(), d);
    put(&mut idx, 5, "parent@x", &["d@x"], &[]);
    // Same RFC Message-ID, physically separate delivery without a server email ID.
    let mut copy = message("a", "Sent", 2, 1, &e, 1);
    copy["messageId"] = json!(["e@x"]);
    idx.put_batch("Sent", 2, &sent, 1, &[1], vec![copy])
        .unwrap();
    drop(idx);

    let mut idx = Index::open(&account).unwrap();
    for id in [&oldest, &d, &e] {
        assert_eq!(idx.resolve_thread(id).unwrap(), oldest);
        assert_eq!(idx.thread_uids("Inbox", 9, id).unwrap(), [1, 2, 3, 4, 5]);
        assert_eq!(idx.thread_uids("Sent", 2, id).unwrap(), [1]);
    }
    idx.add_scope("Inbox", &inbox).unwrap();
    let page = page(&mut idx, &Value::Null, 50);
    assert_eq!(page["total"], 1);
    let summary = &page["items"][0];
    assert_eq!(summary["id"], oldest);
    assert_eq!(summary["count"], 6);
    assert!(
        summary["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["threadId"] == oldest)
    );

    let b = profile.account("b");
    let other = Index::open(&b).unwrap();
    assert_eq!(other.resolve_thread(&e).unwrap(), e);
    remove_account(&profile.0, "a").unwrap();
    assert_eq!(idx.resolve_thread(&d).unwrap(), d);
}

#[test]
fn old_header_index_migrates_offline_and_queues_existing_locations_for_gmail_ids() {
    let profile = Profile::new();
    let account = profile.account("a");
    let mut idx = Index::open(&account).unwrap();
    let generation = sync(&mut idx, "Inbox", 2, &[1, 2]);
    let first = crate::read::thread("a", "grandparent@x");
    let second = crate::read::thread("a", "parent@x");
    let mut parent = message("a", "Inbox", 2, 1, &first, 1);
    parent["messageId"] = json!(["parent@x"]);
    parent["references"] = json!(["grandparent@x"]);
    let mut child = message("a", "Inbox", 2, 2, &second, 2);
    child["messageId"] = json!(["child@x"]);
    child["inReplyTo"] = json!(["parent@x"]);
    idx.put_batch("Inbox", 2, &generation, 5, &[1, 2], vec![parent, child])
        .unwrap();
    // Restore the original persisted format, including its split thread column.
    idx.db
        .execute_batch(
            "DROP TABLE thread_keys; DROP TABLE pending_identities; DROP TABLE gmail_accounts; PRAGMA user_version=0;",
        )
        .unwrap();
    idx.db
        .execute("UPDATE messages SET thread=? WHERE uid=2", [&second])
        .unwrap();
    drop(idx);
    let mut idx = Index::open(&account).unwrap();
    assert_eq!(idx.resolve_thread(&second).unwrap(), first);
    idx.configure_gmail(true).unwrap();
    assert_eq!(idx.pending_identities("Inbox", 1, false).unwrap(), [2]);
    idx.add_scope("Inbox", &generation).unwrap();
    let first_page = page(&mut idx, &Value::Null, 2);
    assert_eq!(first_page["items"][0]["count"], 2);
    assert_eq!(
        first_page["indexing"],
        json!({"indexed":0, "total":2, "complete":false})
    );
    idx.backfill_identities("Inbox", &generation, &[2], &Default::default())
        .unwrap();
    idx.configure_gmail(true).unwrap();
    assert_eq!(idx.pending_identities("Inbox", 10, false).unwrap(), [1]);
    assert_eq!(page(&mut idx, &Value::Null, 2)["indexing"]["indexed"], 1);
    idx.configure_gmail(false).unwrap();
    assert_eq!(
        page(&mut idx, &Value::Null, 2)["indexing"]["complete"],
        true
    );
}
