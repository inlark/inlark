use super::*;
use tempfile::TempDir;

fn fixture() -> (TempDir, MailService) {
    let dir = TempDir::new().unwrap();
    let service = MailService::open(dir.path().into()).unwrap();
    for aid in ["a", "b"] {
        let c = json!({"connectionId":aid,"remember":false,"config":{"protocol":"jmap"}});
        let a = json!({"id":aid,"remoteId":aid,"protocol":"jmap","connectionId":aid,"sessionOnly":true,"status":"offline","email":format!("{aid}@example.org"),"name":aid});
        service.core.store.put("connection", "", aid, &c).unwrap();
        service.core.store.put("account", aid, aid, &a).unwrap();
        service
            .core
            .store
            .put(
                "identities",
                aid,
                "",
                &json!([{"id":"me","accountId":aid,"name":aid,"email":a["email"]}]),
            )
            .unwrap();
    }
    (dir, service)
}
fn draft(aid: &str, key: &str) -> V {
    json!({"id":key,"accountId":aid,"identityId":"me","subject":"Work in progress","to":[{"name":"Sam","email":"sam@example.org"}],"cc":[],"bcc":[],"text":"unsent body","html":"","attachments":[],"updatedAt":"2026-04-04T11:10:02Z","status":"local"})
}
async fn call(s: &MailService, m: &str, p: V) -> V {
    s.call(m, p).await.unwrap()
}

#[tokio::test]
async fn stale_autosave_and_session_restart_preserve_local_content() {
    let (dir, s) = fixture();
    let d = draft("a", "d");
    let saved = call(&s, "saveDraft", json!([d])).await;
    let mut stale = d.clone();
    stale["updatedAt"] = json!("2026-04-04T11:10:01Z");
    stale["subject"] = json!("older");
    assert_eq!(call(&s, "saveDraft", json!([stale])).await, saved);
    let meta = call(&s, "identities", json!(["a"])).await;
    assert_eq!(meta[0]["accountId"], "a");
    s.core
        .session
        .lock()
        .insert("a".into(), json!({"password":"secret-session-only"}));
    assert!(MailService::open(dir.path().into()).is_err());
    drop(s);
    let s = MailService::open(dir.path().into()).unwrap();
    assert_eq!(call(&s, "drafts", json!([])).await, json!([saved]));
    assert_eq!(s.core.account("a").unwrap()["status"], "authentication");
    for entry in std::fs::read_dir(dir.path().join("native-v1"))
        .unwrap()
        .flatten()
    {
        if entry.path().is_file() {
            assert!(
                !std::fs::read(entry.path())
                    .unwrap()
                    .windows(19)
                    .any(|w| w == b"secret-session-only")
            );
        }
    }
}

#[tokio::test]
async fn restart_cancels_holds_and_never_resubmits_uncertain_or_sent() {
    let (dir, s) = fixture();
    let held = draft("a", "held");
    call(&s, "settings", json!([{"undoSendSeconds":30}])).await;
    let h = call(&s, "holdSend", json!([held])).await;
    assert!(s.call("deleteDraft", json!(["held"])).await.is_err());
    assert_eq!(call(&s, "heldSends", json!([])).await, json!([h]));
    let interrupted = draft("b", "interrupted");
    call(&s, "saveDraft", json!([interrupted])).await;
    s.core.store.put("journal","b","interrupted",&json!({"draftId":"interrupted","accountId":"b","state":"submitting","at":now(),"subject":"Work in progress"})).unwrap();
    drop(s);
    let s = MailService::open(dir.path().into()).unwrap();
    assert!(
        array(&call(&s, "heldSends", json!([])).await)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        s.core.store.get("journal", "a", "held").unwrap().unwrap()["state"],
        "unsent"
    );
    assert_eq!(
        call(&s, "send", json!([interrupted])).await["status"],
        "uncertain"
    );
    assert!(s.call("saveDraft", json!([interrupted])).await.is_err());
    assert!(s.call("deleteDraft", json!(["interrupted"])).await.is_err());
    let replacement = call(&s, "replaceUncertain", json!(["interrupted"])).await;
    assert_ne!(replacement["id"], interrupted["id"]);
    call(&s, "dismissSubmission", json!(["interrupted"])).await;
    assert_eq!(
        call(&s, "send", json!([interrupted])).await["status"],
        "uncertain"
    );
}

#[tokio::test]
async fn account_bound_attachments_cannot_move_and_are_collected_after_last_draft() {
    let (_dir, s) = fixture();
    let files = call(
        &s,
        "stageAttachments",
        json!([false,[{"name":"hello.txt","type":"text/plain","data":"aGVsbG8="}]]),
    )
    .await;
    let file_id = id(&files[0]["id"]).unwrap();
    let mut first = draft("a", "first");
    first["attachments"] = files.clone();
    call(&s, "saveDraft", json!([first])).await;
    let mut second = first.clone();
    second["id"] = json!("second");
    call(&s, "saveDraft", json!([second])).await;
    let mut alien = draft("b", "third");
    alien["attachments"] = files.clone();
    assert!(s.call("saveDraft", json!([alien])).await.is_err());
    let mut switch = first.clone();
    switch["accountId"] = json!("b");
    assert!(s.call("saveDraft", json!([switch])).await.is_err());
    first["attachments"] = json!([]);
    call(&s, "saveDraft", json!([first])).await;
    assert!(s.core.store.get("stage", "a", file_id).unwrap().is_some());
    call(&s, "deleteDraft", json!(["second"])).await;
    assert!(s.core.store.find("stage", file_id).unwrap().is_none());
    first["accountId"] = json!("b");
    call(&s, "saveDraft", json!([first])).await;
    assert!(s.core.store.get("draft", "a", "first").unwrap().is_none());
    assert!(s.core.store.get("draft", "b", "first").unwrap().is_some());
}

#[tokio::test]
async fn cancel_and_autosave_do_not_wait_for_an_unrelated_connection_or_draft() {
    let (_dir, s) = fixture();
    let hold = draft("a", "h");
    call(&s, "holdSend", json!([hold])).await;
    let _other = s.core.gate("draft", "unrelated").lock_owned().await;
    let _network = s.core.connection_gate("b").write_owned().await;
    let d = draft("b", "d");
    let canceled = call(&s, "cancelSend", json!(["h"])).await;
    assert_eq!(canceled["text"], "unsent body");
    call(&s, "saveDraft", json!([d])).await;
    assert_eq!(
        call(&s, "drafts", json!([]))
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn offline_pages_merge_by_account_without_skipping_equal_timestamp_rows() {
    let (dir, s) = fixture();
    for aid in ["a", "b"] {
        let mut rows = vec![];
        for n in 0..50 {
            rows.push(json!({"id":format!("thread{n}"),"key":format!("{n:02}/{aid}"),"accountId":aid,"subject":aid,"receivedAt":format!("2026-01-03T00:00:{n:02}Z"),"messages":[]}));
        }
        let query = json!({"view":"all","accountId":aid});
        s.core
            .store
            .put(
                "page",
                aid,
                &json!([query, 0]).to_string(),
                &json!({"items":rows,"total":50}),
            )
            .unwrap();
    }
    drop(s);
    let s = MailService::open(dir.path().into()).unwrap();
    let page = call(&s, "query", json!([{"view":"all"}])).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 50);
    assert_eq!(page["next"], json!({"a":25,"b":25}));
    assert_eq!(page["failedAccounts"], json!(["a", "b"]));
    let tail = call(&s, "query", json!([{"view":"all"},page["next"]])).await;
    assert_eq!(tail["items"].as_array().unwrap().len(), 50);
    assert!(tail["next"].is_null());
    assert!(
        s.call("query", json!([{"view":"all","accountId":"outside"}]))
            .await
            .is_err()
    );
}

#[test]
fn mutation_plan_respects_trash_rights_exclusive_folders_and_external_changes() {
    let boxes = json!([{"id":"in","role":"inbox","rights":{"mayRemoveItems":true,"maySetSeen":true}},
        {"id":"ar","role":"archive","rights":{"mayAddItems":true}},{"id":"sent","role":"sent","rights":{"mayRemoveItems":false}}]);
    let messages = json!([{"id":"1","mailboxIds":{"in":true},"keywords":{}},{"id":"2","mailboxIds":{"sent":true},"keywords":{}}]);
    let (forward, inverse, _) = mutations::plan(&messages, &boxes, "archive", None, true).unwrap();
    assert_eq!(forward, json!({"1":{"mailboxes":{"in":false,"ar":true}}}));
    assert_eq!(inverse, json!({"1":{"mailboxes":{"in":true,"ar":false}}}));
    assert!(!mutations::matches_expected(&messages[0], &forward["1"]));
    assert!(mutations::matches_expected(
        &json!({"mailboxIds":{"ar":true,"elsewhere":true}}),
        &forward["1"]
    ));
    assert!(mutations::plan(&messages, &boxes, "destroy", None, false).is_err());
}

#[tokio::test]
async fn partial_recovery_addresses_only_rejected_recipients_and_is_single_use() {
    let (_dir, s) = fixture();
    let mut d = draft("b", "partial");
    d["bcc"] = json!([{"name":"B","email":"b@example.org"}]);
    call(&s, "saveDraft", json!([d])).await;
    let j = json!({"draftId":"partial","accountId":"b","state":"partial","at":now(),"rejected":[{"email":"B@EXAMPLE.ORG"}]});
    s.core.store.put("journal", "b", "partial", &j).unwrap();
    let recovered = call(&s, "recoverRejected", json!(["partial"])).await;
    assert_eq!(recovered["to"], json!([]));
    assert_eq!(recovered["bcc"], d["bcc"]);
    assert!(s.call("recoverRejected", json!(["partial"])).await.is_err());
    assert_eq!(call(&s, "send", json!([d])).await["status"], "partial");
}
#[tokio::test]
async fn protection_is_required_without_a_vault_and_no_plaintext_hits_disk() {
    let (dir, s) = fixture();
    let mut d = draft("a", "protected");
    d["text"] = json!("a protected draft sentinel");
    d["encryptionRequired"] = json!(true);
    assert!(s.call("saveDraft", json!([d])).await.is_err());
    d["encryption"] = json!("encrypt");
    assert!(s.call("saveDraft", json!([d])).await.is_err());
    assert!(s.core.store.find("draft", "protected").unwrap().is_none());
    let db = std::fs::read(dir.path().join("native-v1/mail.sqlite3")).unwrap();
    assert!(!db.windows(26).any(|w| w == b"a protected draft sentinel"));
}

#[test]
fn reconnect_reuses_the_imported_id_only_for_the_original_mailbox() {
    let (_dir, s) = fixture();
    let config = json!({"protocol":"imap","incoming":{"host":"mail.example.org","port":993,"username":"sam"}});
    let previous = json!({"connectionId":"c","config":config});
    let imported = json!(["c", "imap"]).to_string();
    s.core
        .store
        .put(
            "account",
            &imported,
            &imported,
            &json!({"id":imported,"connectionId":"c","remoteId":"imap"}),
        )
        .unwrap();
    let provider = json!({"id":"native-endpoint-derived-id","remoteId":"imap"});
    assert_eq!(
        s.core
            .local_account_id("c", Some(&previous), &config, &provider)
            .unwrap(),
        imported
    );
    let mut newer = config.clone();
    newer["incoming"]["host"] = json!("another.example.org");
    assert_eq!(
        s.core
            .local_account_id("c", Some(&previous), &newer, &provider)
            .unwrap(),
        "native-endpoint-derived-id"
    );
}

#[tokio::test]
async fn migrated_protected_jmap_revision_checks_original_ciphertext_before_a_write() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use sha2::{Digest, Sha256};
    let msg = json!({"security":{"encrypted":true},"protectedRevision":"B123"});
    let mime = b"Content-Type: application/octet-stream\r\n\r\nciphertext";
    let digest = format!("{:x}", Sha256::digest(mime));
    let fetch = async { Ok(json!(STANDARD.encode(mime))) };
    assert!(
        drafts::revision_matches(&msg, "B123", Some(&digest), true, fetch)
            .await
            .unwrap()
    );
    let changed = async { Ok(json!(STANDARD.encode(b"changed ciphertext"))) };
    assert!(
        !drafts::revision_matches(&msg, "B456", Some(&digest), true, changed)
            .await
            .unwrap()
    );
    let offline = async { Err("Cannot reach the server.".into()) };
    assert!(
        drafts::revision_matches(&msg, "B123", Some(&digest), true, offline)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn protected_identity_cannot_fall_back_to_an_unprotected_submission() {
    let (_dir, s) = fixture();
    s.core
        .remember_identity_protection(
            &json!({"identities":[{"accountId":"a","identityId":"me","enabled":true}]}),
        )
        .unwrap();
    let err = s
        .core
        .outgoing_draft(&draft("a", "d"), "unique@example.org", false)
        .await
        .unwrap_err();
    assert!(err.contains("Unlock the encryption vault"));
    assert!(
        s.core
            .outgoing_draft(&draft("b", "e"), "unique@example.org", false)
            .await
            .is_ok()
    );
}
