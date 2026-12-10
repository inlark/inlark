//! Run with `node scripts/stalwart-test.mjs --native` from the workspace.
//! The runner provisions a disposable loopback server and a synthetic identity.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use inlark_core::MailService;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use uuid::Uuid;

const BODY: &str = "Grüße aus Wien. A synthetic native mail fixture.";
const BYTES: &[u8] = b"inlark attachment\x00\xff\r\n";
const REPLY: &str = "A synthetic threaded reply.";

fn env(name: &str) -> String {
    std::env::var(name)
        .unwrap_or_else(|_| panic!("missing {name}. Run node scripts/stalwart-test.mjs --native"))
}

fn login(protocol: &str) -> Value {
    assert!(env("STALWART_TEST_CONTAINER").starts_with("inlark-test-"));
    let url = url::Url::parse(&env("STALWART_TEST_URL")).unwrap();
    assert_eq!(url.host_str(), Some("127.0.0.1"));
    let user = env("STALWART_TEST_USERNAME");
    assert!(user.ends_with("@inlark.test"));
    let server = |var| {
        json!({"host":"127.0.0.1", "port":env(var).parse::<u16>().unwrap(),
                             "security":"tls", "username":user})
    };
    let config = match protocol {
        "jmap" => json!({"protocol":protocol, "serverUrl":url.as_str(), "username":user}),
        "imap" => json!({"protocol":protocol, "email":user, "outgoingSameCredentials":true,
                        "incoming":server("STALWART_TEST_IMAPS_PORT"),
                        "outgoing":server("STALWART_TEST_SUBMISSIONS_PORT")}),
        _ => unreachable!(),
    };
    json!({"config":config, "name":"Test mailbox", "remember":false,
           "password":env("STALWART_TEST_PASSWORD")})
}

async fn call(service: &MailService, method: &str, args: Value) -> Value {
    Box::pin(service.call(method, args))
        .await
        .unwrap_or_else(|err| panic!("{method}: {err}"))
}

async fn query(service: &MailService, filter: &Value) -> Value {
    let page = call(service, "query", json!([filter])).await;
    assert_eq!(
        page["failedAccounts"],
        json!([]),
        "query fell back to cached mail: {filter}"
    );
    page["items"].clone()
}

async fn conversation(service: &MailService, thread: &Value) -> Value {
    Box::pin(service.call("conversation", json!([thread["accountId"], thread["id"]])))
        .await
        .unwrap_or_else(|err| panic!("could not open matching synthetic thread: {err}\n{thread}"))
}

async fn wait_for_thread(
    service: &MailService,
    filter: &Value,
    mailbox: &str,
    subjects: &[&str],
) -> Value {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        let rows = query(service, filter).await;
        if let [thread] = rows.as_array().unwrap().as_slice()
            && subjects.iter().all(|subject| {
                thread["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|message| {
                        message["mailboxIds"][mailbox] == true && message["subject"] == *subject
                    })
            })
        {
            return thread.clone();
        }
        assert!(
            Instant::now() < end,
            "expected one thread containing {subjects:?} in {mailbox} for {filter}, got {rows}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn draft(account_id: &Value, identity: &Value, subject: &str, text: &str) -> Value {
    json!({
        "id":Uuid::new_v4().to_string(), "accountId":account_id, "identityId":identity["id"],
        "to":[{"name":"Self","email":identity["email"]}], "cc":[], "bcc":[],
        "subject":subject, "text":text, "html":format!("<p>{text}</p>"), "attachments":[],
        "updatedAt":"2026-01-01T12:00:00Z", "status":"local"
    })
}

async fn round_trip(protocol: &str) {
    let profile = tempfile::tempdir().unwrap();
    let service = MailService::open(profile.path().to_owned()).expect("open disposable profile");
    let mut input = login(protocol);
    let checked = call(&service, "testConnection", json!([input])).await;
    assert_eq!(checked["incoming"]["ok"], true, "{protocol} {checked}");
    if protocol == "imap" {
        assert_eq!(checked["outgoing"]["ok"], true, "{checked}");
    }
    let accounts = call(&service, "connect", json!([input])).await;
    assert_eq!(accounts.as_array().unwrap().len(), 1);
    let account = &accounts[0];
    let aid = &account["id"];
    let identities = call(&service, "identities", json!([aid])).await;
    let identity = &identities[0];
    assert_eq!(identity["email"], env("STALWART_TEST_USERNAME"));
    let tag = format!("native{protocol}{}", Uuid::new_v4().simple());
    let cancelled_subject = format!("cancelled{}", Uuid::new_v4().simple());
    let mut message = draft(aid, identity, &cancelled_subject, BODY);
    message["attachments"] = call(
        &service,
        "stageAttachments",
        json!([false, [{
            "name":"fixture.bin", "type":"application/octet-stream", "data":STANDARD.encode(BYTES)
        }]]),
    )
    .await;
    let saved = call(&service, "saveDraft", json!([message])).await;
    assert_eq!(saved["attachments"][0]["size"], BYTES.len());
    let synced = call(&service, "syncDraft", json!([saved])).await;
    assert_eq!(
        synced["status"], "synced",
        "{protocol} draft sync: {synced}"
    );
    assert!(synced["serverId"].is_string());
    drop(service);

    let service = MailService::open(profile.path().to_owned()).expect("open disposable profile");
    let restored = call(&service, "drafts", json!([])).await;
    assert_eq!(restored, json!([synced]));
    let bootstrap = call(&service, "bootstrap", json!([])).await;
    assert_eq!(bootstrap["accounts"][0]["id"], *aid);
    // Session-only accounts authenticate again after opening their saved profile.
    input["connectionId"] = account["connectionId"].clone();
    assert_eq!(
        call(&service, "connect", json!([input])).await[0]["id"],
        *aid
    );
    call(&service, "settings", json!([{"undoSendSeconds":30}])).await;
    let held = call(&service, "holdSend", json!([restored[0]])).await;
    assert_eq!(held["draftId"], saved["id"]);
    assert_eq!(call(&service, "heldSends", json!([])).await, json!([held]));
    let mut edited = call(&service, "cancelSend", json!([held["draftId"]])).await;
    assert_eq!(edited["text"], BODY);
    assert_eq!(edited["attachments"], saved["attachments"]);
    assert_eq!(call(&service, "heldSends", json!([])).await, json!([]));

    edited["subject"] = json!(tag);
    edited["updatedAt"] = json!(
        time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    );
    let sent = call(&service, "send", json!([edited])).await;
    assert_eq!(sent["status"], "sent", "{protocol} {sent}");
    assert_eq!(sent["sentCopy"], "filed", "{protocol} {sent}");
    let inbox = json!({"accountId":aid,"view":"inbox","subject":tag});
    let boxes = call(&service, "mailboxes", json!([aid])).await;
    let mailbox_id = |role: &str| {
        boxes
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["role"] == role)
            .unwrap_or_else(|| panic!("missing {role} mailbox"))["id"]
            .as_str()
            .unwrap()
    };
    let inbox_id = mailbox_id("inbox");
    let thread = wait_for_thread(&service, &inbox, inbox_id, &[&tag]).await;
    let opened = conversation(&service, &thread).await;
    let opener = opened
        .as_array()
        .unwrap()
        .iter()
        .find(|m| {
            m["mailboxIds"][inbox_id] == true
                && m["text"].as_str().is_some_and(|s| s.contains(BODY))
        })
        .expect("delivered opener body");
    let file = &opener["attachments"][0];
    assert_eq!(file["name"], "fixture.bin");
    assert_eq!(file["size"], BYTES.len());
    assert_eq!(
        call(&service, "attachment", json!([aid, file])).await,
        STANDARD.encode(BYTES)
    );

    let reply_subject = format!("Re: {tag}");
    let mut reply = draft(aid, identity, &reply_subject, REPLY);
    assert!(opener["messageId"][0].is_string());
    reply["inReplyTo"] = opener["messageId"].clone();
    reply["references"] = opener["messageId"].clone();
    reply["replyThreadId"] = thread["id"].clone();
    let held_reply = call(&service, "holdSend", json!([reply])).await;
    call(&service, "sendNow", json!([held_reply["draftId"]])).await;
    let events = call(&service, "drainEvents", json!([])).await;
    let finished = events
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "sendFinished" && e["draftId"] == reply["id"])
        .expect("send completion event");
    assert_eq!(
        finished["result"]["status"], "sent",
        "{protocol} reply: {finished}"
    );
    assert_eq!(call(&service, "heldSends", json!([])).await, json!([]));
    let joined = wait_for_thread(&service, &inbox, inbox_id, &[&tag, &reply_subject]).await;
    assert_eq!(joined["id"], thread["id"]);
    let messages = conversation(&service, &thread).await;
    let sent_id = mailbox_id("sent");
    let sent_filter = json!({"accountId":aid,"view":"sent","subject":tag});
    let filed = wait_for_thread(&service, &sent_filter, sent_id, &[&tag, &reply_subject]).await;
    for subject in [&tag, &reply_subject] {
        let is_sent_copy =
            |m: &Value| m["mailboxIds"][sent_id] == true && m["subject"] == subject.as_str();
        assert!(
            messages.as_array().unwrap().iter().any(is_sent_copy),
            "{protocol} conversation omitted {subject} from Sent before opening that mailbox"
        );
        let copies = filed["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| is_sent_copy(m))
            .count();
        assert_eq!(copies, 1, "{protocol} Sent copies of {subject}");
    }
    for text in [BODY, REPLY] {
        assert!(
            messages
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["text"].as_str().is_some_and(|s| s.contains(text))),
            "missing body in joined conversation: {text}"
        );
    }

    let folder_name = format!("Moved{}", Uuid::new_v4().simple());
    call(
        &service,
        "folder",
        json!([{"accountId":aid,"operation":"create","name":folder_name}]),
    )
    .await;
    let folders = call(&service, "mailboxes", json!([aid])).await;
    let folder = folders
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == folder_name)
        .unwrap();
    let moved = call(&service, "mutate", json!([{
        "targets":[{"accountId":aid,"threadId":thread["id"]}], "action":"move","mailboxId":folder["id"]
    }])).await;
    assert_eq!(moved["failures"], json!([]), "{protocol} move: {moved}");
    assert!(moved["changed"].as_u64().unwrap() >= 2);
    let target = json!({"accountId":aid,"view":"all","mailboxId":folder["id"],"subject":tag});
    wait_for_thread(
        &service,
        &target,
        folder["id"].as_str().unwrap(),
        &[&tag, &reply_subject],
    )
    .await;
    assert_eq!(query(&service, &inbox).await, json!([]));
    let undone = call(&service, "undo", json!([moved["undoId"]])).await;
    assert_eq!(
        undone["failures"],
        json!([]),
        "{protocol} undo move: {undone}"
    );
    assert_eq!(undone["changed"], moved["changed"]);
    wait_for_thread(&service, &inbox, inbox_id, &[&tag, &reply_subject]).await;
    assert_eq!(query(&service, &target).await, json!([]));
    let cancelled = json!({"accountId":aid,"view":"all","subject":cancelled_subject});
    assert_eq!(query(&service, &cancelled).await, json!([]));
}

#[tokio::test]
#[ignore = "requires a disposable server from scripts/stalwart-test.mjs --native"]
async fn jmap_mail_lifecycle() {
    round_trip("jmap").await;
}

#[tokio::test]
#[ignore = "requires a disposable server from scripts/stalwart-test.mjs --native"]
async fn imap_smtp_mail_lifecycle() {
    round_trip("imap").await;
}

#[tokio::test]
#[ignore = "requires a disposable server from scripts/stalwart-test.mjs --native"]
async fn reconnect_imported_imap_account_preserves_its_draft_and_alias() {
    let profile = tempfile::tempdir().unwrap();
    let mail = profile.path().join("mail");
    std::fs::create_dir(&mail).unwrap();

    let mut input = login("imap");
    let cid = Uuid::new_v4().to_string();
    let aid = json!(json!([cid, "imap"]).to_string());
    let alias = json!({"id":"alias-one", "name":"Test alias", "email":"alias@inlark.test"});
    let account = json!({"id":aid, "remoteId":"imap", "connectionId":cid, "name":"Test mailbox",
        "email":input["config"]["email"], "color":"#aaccee", "aliases":[alias]});
    let conn =
        json!({"id":cid, "name":"Test mailbox", "config":input["config"], "accounts":[account]});
    let original = draft(&aid, &alias, "Earlier draft", BODY);
    for (name, envelope) in [
        ("connections.json", json!({"version":2, "data":[conn]})),
        ("drafts.json", json!({"version":1, "data":[original]})),
    ] {
        std::fs::write(mail.join(name), envelope.to_string()).unwrap();
    }

    let service = MailService::open(profile.path().to_owned()).unwrap();
    let initial = call(&service, "bootstrap", json!([])).await;
    assert_eq!(initial["legacyImport"]["importedAccounts"], 1);
    assert_eq!(initial["legacyImport"]["importedDrafts"], 1);
    assert_eq!(initial["accounts"][0]["id"], aid);
    assert_eq!(initial["accounts"][0]["sessionOnly"], true);
    let imported = call(&service, "drafts", json!([])).await;
    assert_eq!(imported[0]["id"], original["id"]);
    assert_eq!(imported[0]["accountId"], aid);
    assert_eq!(imported[0]["identityId"], alias["id"]);
    assert_eq!(imported[0]["text"], BODY);

    input["connectionId"] = json!(cid);
    let connected = call(&service, "connect", json!([input])).await;
    assert_eq!(connected.as_array().unwrap().len(), 1);
    assert_eq!(connected[0]["id"], aid);
    assert_eq!(connected[0]["status"], "connected");
    let identities = call(&service, "identities", json!([aid])).await;
    assert!(
        identities
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["accountId"] == aid
                && i["id"] == alias["id"]
                && i["email"] == alias["email"])
    );
    query(&service, &json!({"view":"inbox", "accountId":aid})).await;
    drop(service);

    let reopened = MailService::open(profile.path().to_owned()).unwrap();
    let accounts = call(&reopened, "bootstrap", json!([])).await["accounts"].clone();
    assert_eq!(accounts.as_array().unwrap().len(), 1);
    assert_eq!(accounts[0]["id"], aid);
    assert_eq!(accounts[0]["aliases"], json!([alias]));
    assert_eq!(call(&reopened, "drafts", json!([])).await, imported);
}
