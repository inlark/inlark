use base64::prelude::{BASE64_STANDARD, Engine};
use inlark_jmap::call;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

struct Request {
    path: String,
    headers: Vec<String>,
    bytes: Vec<u8>,
}
impl Request {
    fn authorized(&self) -> bool {
        self.headers
            .iter()
            .any(|h| h.trim().eq_ignore_ascii_case("Authorization: Basic dTpw"))
    }
}
enum Reply {
    Json(Value),
    Bytes(Vec<u8>),
    Redirect(String),
    Disconnect,
}

struct Fixture {
    addr: SocketAddr,
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Fixture {
    fn start(serve: impl Fn(Request) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let worker = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                let mut socket = incoming.unwrap();
                if flag.load(Ordering::Acquire) {
                    break;
                }
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap().to_owned();
                let mut headers = Vec::new();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, n)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("Content-Length") {
                            length = n.trim().parse().unwrap();
                        }
                    }
                    headers.push(line.clone());
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let reply = serve(Request {
                    path,
                    headers,
                    bytes,
                });
                let (status, extra, body) = match reply {
                    Reply::Json(v) => (
                        "200 OK",
                        "Content-Type: application/json\r\n".into(),
                        serde_json::to_vec(&v).unwrap(),
                    ),
                    Reply::Bytes(v) => ("200 OK", String::new(), v),
                    Reply::Redirect(to) => ("302 Found", format!("Location: {to}\r\n"), vec![]),
                    Reply::Disconnect => continue,
                };
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                socket.write_all(&body).unwrap();
            }
        });
        Self {
            addr,
            stopped,
            worker: Some(worker),
        }
    }
    fn account(&self) -> Value {
        json!({"config":{"protocol":"jmap","serverUrl":format!("http://{}",self.addr),"username":"u"},
            "id":"a","connectionId":"c","remoteId":"r","senderName":"Alice"})
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        call(&self.account(), &json!({"password":"p"}), method, &params).await
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.addr);
        if !std::thread::panicking() {
            self.worker.take().unwrap().join().unwrap();
        }
    }
}

fn session() -> Value {
    let caps = json!({"urn:ietf:params:jmap:core":{"maxObjectsInGet":1,"maxObjectsInSet":1,"maxSizeUpload":1024},
        "urn:ietf:params:jmap:mail":{},"urn:ietf:params:jmap:submission":{}});
    json!({"username":"a@example.test","capabilities":caps,"accounts":{"r":{"name":"Personal","accountCapabilities":caps},"calendar":{"accountCapabilities":{}}},
        "apiUrl":"/api","uploadUrl":"/upload/{accountId}","downloadUrl":"/download/{accountId}/{blobId}/{name}?type={type}"})
}
fn boxes() -> Value {
    json!(["inbox","drafts","sent","trash"].iter().map(|role|json!({"id":role,"role":role,"name":role,"myRights":{"mayAddItems":true},"totalEmails":1,"unreadEmails":1})).collect::<Vec<_>>())
}
fn object(id: &str) -> Value {
    let draft = id == "reply-draft";
    json!({"id":id,"blobId":"message-blob","threadId":"t","receivedAt":if draft {"2026-01-02T00:00:00Z"} else {"2026-01-01T00:00:00Z"},
        "subject":if draft {"Unsent reply"} else {"Subject"},"preview":"Preview","from":[{"email":if draft {"me@example.test"} else {"a@example.test"},"name":Value::Null}],
        "keywords":if draft {json!({"$draft":true,"$seen":true})} else {json!({})}, "mailboxIds":if draft {json!({"drafts":true})} else {json!({"inbox":true})},
        "bodyValues":{"p":{"value":"<plain>"}},"htmlBody":[{"partId":"p","type":"text/plain"}],"textBody":[{"partId":"p","type":"text/plain"}],
        "attachments":[{"blobId":"a/b","type":"image/png","size":3}],"header:List-Unsubscribe":"<mailto:unsubscribe@example.test>, <https://example.test/unsubscribe>"})
}
fn api(method: &str, mut result: Value) -> Reply {
    result["accountId"] = json!("r");
    Reply::Json(json!({"methodResponses":[[method,result,"1"]]}))
}
fn method_call(request: &Request) -> (String, Value) {
    let body: Value = serde_json::from_slice(&request.bytes).unwrap();
    let method = body["methodCalls"][0][0].as_str().unwrap();
    assert_eq!(body["methodCalls"][0][1]["accountId"], "r");
    if method.starts_with("Identity/") || method.starts_with("EmailSubmission/") {
        assert!(
            body["using"]
                .as_array()
                .unwrap()
                .contains(&json!("urn:ietf:params:jmap:submission"))
        );
    }
    (method.to_owned(), body["methodCalls"][0][1].clone())
}

#[tokio::test]
async fn authenticated_session_query_conversation_and_state_guarded_mutations() {
    let fixture = Fixture::start(move |request| {
        assert!(request.authorized());
        if request.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        assert_eq!(request.path, "/api");
        let (method, args) = method_call(&request);
        let v = match method.as_str() {
            "Mailbox/get" => json!({"list":boxes()}),
            "Email/query" => {
                assert_eq!(args["collapseThreads"], true);
                assert_eq!(
                    args["filter"],
                    json!({"operator":"AND","conditions":[{"inMailbox":"inbox"},{"notKeyword":"$seen"},{"subject":"Subject"}]})
                );
                json!({"ids":["in"],"total":2})
            }
            "Thread/get" => {
                json!({"state":"threads","list":[{"id":"t","emailIds":["in","reply-draft"]}]})
            }
            "Email/get" => {
                assert_eq!(args["ids"].as_array().unwrap().len(), 1);
                json!({"state":"s1","list":[object(args["ids"][0].as_str().unwrap())]})
            }
            "Email/set" => {
                if args["update"].get("in").is_some() {
                    assert_eq!(args["ifInState"], "s1");
                    assert_eq!(
                        args["update"]["in"],
                        json!({"mailboxIds/box~1~0":true,"keywords/$seen":true})
                    );
                    json!({"newState":"s2","updated":{"in":null}})
                } else {
                    assert_eq!(args["ifInState"], "s2");
                    assert_eq!(args["destroy"], json!(["deleted"]));
                    json!({"newState":"s2","notDestroyed":{"deleted":{"type":"forbidden"}}})
                }
            }
            _ => panic!("unexpected {method}"),
        };
        api(&method, v)
    });
    let connect = fixture.call("connect", json!([])).await.unwrap();
    assert_eq!(connect[0]["id"], r#"["c","r"]"#);
    assert_eq!(connect.as_array().unwrap().len(), 1);
    assert_eq!(
        fixture.call("testConnection", json!([])).await.unwrap(),
        json!({"incoming":{"ok":true}})
    );
    assert_eq!(
        fixture.call("capabilities", json!([])).await.unwrap()["maxObjectsInSet"],
        1
    );
    let query = fixture
        .call(
            "query",
            json!([{"view":"inbox","unread":true,"subject":"Subject"},0,1]),
        )
        .await
        .unwrap();
    assert_eq!(query["next"], 1);
    let row = &query["items"][0];
    assert_eq!(row["subject"], "Subject");
    assert_eq!(row["count"], 2);
    assert_eq!(row["unread"], true);
    assert_eq!(row["from"], json!([{"email":"a@example.test","name":""}]));
    assert_eq!(
        fixture
            .call("query", json!([{"view":"junk"}]))
            .await
            .unwrap(),
        json!({"items":[],"total":0})
    );
    let messages = fixture.call("conversation", json!(["t"])).await.unwrap();
    assert_eq!(messages[0]["id"], "in");
    assert_eq!(
        messages[0]["html"],
        "<div style=\"white-space:pre-wrap\">&lt;plain&gt;</div>"
    );
    assert_eq!(messages[0]["attachments"][0]["blobId"], "a/b");
    assert_eq!(
        messages[0]["unsubscribe"]["url"],
        "https://example.test/unsubscribe"
    );
    fixture
        .call("conversationMetadata", json!([["t"]]))
        .await
        .unwrap();
    let token = fixture.call("getStateToken", json!([])).await.unwrap();
    assert_eq!(token, "s1");
    let change=fixture.call("update",json!([{"in":{"mailboxes":{"box/~":true},"keywords":{"$seen":true}}},["deleted"],token])).await.unwrap();
    assert_eq!(
        change,
        json!({"updated":["in"],"failures":["deleted: forbidden"]})
    );
}

#[tokio::test]
async fn credentials_never_follow_an_untrusted_session_or_redirect() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = count.clone();
    let sink = Fixture::start(move |_| {
        calls.fetch_add(1, Ordering::SeqCst);
        Reply::Json(json!({}))
    });
    let target = format!("http://{}/not-mine", sink.addr);
    for advertise in [true, false] {
        let other = target.clone();
        let source = Fixture::start(move |r| {
            assert!(r.authorized());
            if advertise {
                let mut data = session();
                data["downloadUrl"] = json!(other);
                Reply::Json(data)
            } else {
                Reply::Redirect(other.clone())
            }
        });
        let result = source.call("testConnection", json!([])).await.unwrap();
        assert_eq!(result["incoming"]["ok"], false);
        assert!(
            result["incoming"]["error"]
                .as_str()
                .unwrap()
                .contains("trusted origin")
        );
    }
    assert_eq!(count.load(Ordering::SeqCst), 0);
    for server in [
        "http://example.test",
        "https://user:pass@example.test",
        "ftp://127.0.0.1",
    ] {
        let account = json!({"config":{"protocol":"jmap","serverUrl":server,"username":"u"}});
        assert!(
            call(
                &account,
                &json!({"password":"fixture-secret"}),
                "connect",
                &json!([])
            )
            .await
            .is_err()
        );
    }
}

#[tokio::test]
async fn preparation_uploads_draft_once_and_submission_uses_the_bcc_envelope() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let wire = calls.clone();
    let fixture = Fixture::start(move |r| {
        assert!(r.authorized());
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        if r.path == "/upload/r" {
            wire.lock().unwrap().push("upload".to_owned());
            return Reply::Json(json!({"accountId":"r","blobId":"blob","size":r.bytes.len()}));
        }
        let (method, a) = method_call(&r);
        wire.lock().unwrap().push(method.clone());
        let reply = match method.as_str() {
            "Identity/get" => {
                json!({"list":[{"id":"i","email":"a@example.test","name":"Server name"}]})
            }
            "Mailbox/get" => json!({"list":boxes()}),
            "Email/set" => {
                let d = &a["create"]["draft"];
                assert_eq!(d["keywords"], json!({"$draft":true,"$seen":true}));
                assert_eq!(d["from"][0]["name"], "Alice");
                assert_eq!(d["bcc"][0]["email"], "private@example.test");
                assert_eq!(d["attachments"][0]["blobId"], "blob");
                json!({"created":{"draft":{"id":"prepared"}}})
            }
            "Email/import" => {
                assert_eq!(
                    a["emails"]["draft"]["keywords"],
                    json!({"$draft":true,"$seen":true})
                );
                json!({"created":{"draft":{"id":"protected"}}})
            }
            "EmailSubmission/set" => {
                assert_eq!(a["create"]["send"]["emailId"], "prepared");
                assert_eq!(a["create"]["send"]["identityId"], "i");
                assert_eq!(
                    a["create"]["send"]["envelope"]["rcptTo"],
                    json!([{"email":"first@example.test"},{"email":"private@example.test"}])
                );
                assert_eq!(
                    a["onSuccessUpdateEmail"]["#send"],
                    json!({"keywords/$draft":null,"mailboxIds/drafts":null,"mailboxIds/sent":true})
                );
                json!({"created":{"send":{"id":"submission1"}}})
            }
            "EmailSubmission/query" => {
                assert_eq!(a["filter"], json!({"emailIds":["prepared"]}));
                json!({"ids":["submission1"]})
            }
            _ => panic!("unexpected {method}"),
        };
        api(&method, reply)
    });
    let draft = json!({"accountId":"a","identityId":"i","to":[{"email":"first@example.test"}],"cc":[],"bcc":[{"email":"private@example.test"}],
        "subject":"Subject","text":"Text","html":"<p>Text</p>","attachments":[{"name":"attachment","type":"text/plain","data":"eA=="}]});
    let out = fixture
        .call(
            "prepareSubmission",
            json!([draft, "unique@example.test", null]),
        )
        .await
        .unwrap();
    assert_eq!(out["emailId"], "prepared");
    assert!(
        !calls
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "EmailSubmission/set")
    );
    let sent = fixture.call("submit", json!([out, "i"])).await.unwrap();
    assert_eq!(
        sent["accepted"],
        json!(["first@example.test", "private@example.test"])
    );
    assert_eq!(
        fixture
            .call("submissionExists", json!([out]))
            .await
            .unwrap(),
        true
    );
    let mut protected = draft;
    protected["encryption"] = json!("encrypt");
    assert!(
        fixture
            .call("createDraft", json!([protected]))
            .await
            .is_err()
    );
    assert_eq!(
        fixture
            .call("createDraft", json!([protected, null, "eA=="]))
            .await
            .unwrap(),
        "protected"
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.as_str() == "EmailSubmission/set")
            .count(),
        1
    );
}

#[tokio::test]
async fn bounded_blob_download_preserves_bytes_and_checks_response_account() {
    let fixture = Fixture::start(|r| {
        assert!(r.authorized());
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        if r.path == "/api" {
            let (m, _) = method_call(&r);
            if m == "Mailbox/get" {
                return api(&m, json!({"list":boxes()}));
            }
            return api(&m, json!({"list":[{"id":"mail","blobId":"a/b","size":3}]}));
        }
        if r.path == "/upload/r" {
            return Reply::Json(json!({"accountId":"someone-else","blobId":"b","size":3}));
        }
        assert!(r.path.starts_with("/download/r/a%2Fb/"));
        Reply::Bytes(vec![0, 255, 1])
    });
    let data = BASE64_STANDARD.encode([0, 255, 1]);
    let attachment = json!({"blobId":"a/b","name":"name #1","type":"text/plain"});
    assert_eq!(
        fixture
            .call("download", json!([attachment, 3]))
            .await
            .unwrap(),
        data
    );
    assert!(
        fixture
            .call("download", json!([attachment, 2]))
            .await
            .is_err()
    );
    assert_eq!(
        fixture
            .call("rawMessage", json!(["mail", 3]))
            .await
            .unwrap(),
        data
    );
    assert!(
        fixture
            .call("upload", json!([data, "text/plain"]))
            .await
            .is_err()
    );
    assert!(
        fixture
            .call("folder", json!(["delete", "inbox"]))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn lost_submission_response_is_uncertain_and_never_retried() {
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts = count.clone();
    let fixture = Fixture::start(move |r| {
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        let (m, args) = method_call(&r);
        match m.as_str() {
            "Mailbox/get" => api(&m, json!({"list":boxes()})),
            "EmailSubmission/set" => {
                attempts.fetch_add(1, Ordering::SeqCst);
                if args["create"]["send"]["emailId"] == "lost" {
                    Reply::Disconnect
                } else {
                    api(
                        &m,
                        json!({"notCreated":{"send":{"type":"invalidRecipients"}}}),
                    )
                }
            }
            _ => panic!("unexpected {m}"),
        }
    });
    let mut o =
        json!({"emailId":"lost","envelope":{"from":"a@example.test","to":["b@example.test"]}});
    let err = fixture.call("submit", json!([o, "i"])).await.unwrap_err();
    assert!(!err.starts_with("submissionRejected:"));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    o["emailId"] = json!("refused");
    let err = fixture.call("submit", json!([o, "i"])).await.unwrap_err();
    assert!(err.starts_with("submissionRejected:"));
}

#[tokio::test]
async fn headers_only_for_ordinary_mail_and_header_samples_are_scoped_to_sender() {
    let fixture = Fixture::start(|r| {
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        let (m, a) = method_call(&r);
        let response = match m.as_str() {
            "Mailbox/get" => json!({"list":boxes()}),
            "Email/query" => json!({"ids":["plain","foreign"]}),
            "Email/get" => {
                let id = a["ids"][0].as_str().unwrap();
                let mut raw = object(id);
                raw["header:Autocrypt:all"] = json!(["addr=a@example.test; keydata= abc"]);
                if id == "foreign" {
                    raw["from"][0]["email"] = json!("elsewhere@example.test");
                }
                raw["bodyStructure"] = json!({"partId":"p","type":"text/plain"});
                match id {
                    "truncated" => raw["bodyValues"]["p"]["isTruncated"] = json!(true),
                    "signed" => {
                        raw["bodyValues"]["p"]["value"] =
                            json!("-----BEGIN PGP SIGNED MESSAGE-----")
                    }
                    "encrypted" => raw["bodyStructure"] = json!({"type":"multipart/encrypted"}),
                    _ => {}
                }
                json!({"list":[raw],"state":"same"})
            }
            _ => panic!("unexpected {m}"),
        };
        api(&m, response)
    });
    let result = fixture
        .call(
            "messagesWithState",
            json!([["plain", "truncated", "signed", "encrypted"], true]),
        )
        .await
        .unwrap();
    let m = &result["messages"];
    assert_eq!(result["state"], "same");
    let headers = BASE64_STANDARD
        .decode(m[0]["plainSource"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        headers,
        b"Content-Type: text/plain\r\nAutocrypt: addr=a@example.test; keydata= abc\r\n\r\n"
    );
    for i in 1..=3 {
        assert!(m[i]["plainSource"].is_null());
    }
    assert_eq!(m[3]["security"]["state"], "locked");
    assert_eq!(m[3]["text"], "");
    assert_eq!(m[3]["attachments"], json!([]));
    let hints = fixture
        .call("encryptionHints", json!(["a@example.test"]))
        .await
        .unwrap();
    assert_eq!(hints.as_array().unwrap().len(), 1);
    assert_eq!(hints[0]["message"]["id"], "plain");
}

#[tokio::test]
async fn folder_changes_check_rights_and_never_implicitly_remove_mail() {
    let fixture = Fixture::start(|r| {
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        let (m, a) = method_call(&r);
        let response = match m.as_str() {
            "Mailbox/get" => {
                json!({"list":[{"id":"f","role":null,"myRights":{"mayRename":true,"mayDelete":true,"mayCreateChild":true}}]})
            }
            "Mailbox/set" if !a["create"].is_null() => {
                assert_eq!(a["create"]["folder"], json!({"name":"New","parentId":"f"}));
                json!({"created":{"folder":{"id":"new"}}})
            }
            "Mailbox/set" if !a["update"].is_null() => {
                assert_eq!(a["update"]["f"]["name"], "Rename");
                json!({"updated":{"f":null}})
            }
            "Mailbox/set" => {
                assert_eq!(a["onDestroyRemoveEmails"], false);
                assert_eq!(a["destroy"], json!(["f"]));
                json!({"destroyed":["f"]})
            }
            _ => panic!("unexpected {m}"),
        };
        api(&m, response)
    });
    for args in [
        json!(["create", null, "New", "f"]),
        json!(["rename", "f", "Rename"]),
        json!(["delete", "f"]),
    ] {
        assert!(fixture.call("folder", args).await.unwrap().is_null());
    }
}

#[tokio::test]
async fn a_mutation_snapshot_cannot_mix_email_revisions_across_batches() {
    let fixture = Fixture::start(|r| {
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        let (m, a) = method_call(&r);
        assert_eq!(m, "Email/get");
        let id = a["ids"][0].as_str().unwrap();
        api(&m, json!({"list":[object(id)],"state":id}))
    });
    assert!(
        fixture
            .call("messagesWithState", json!([["first", "second"], false]))
            .await
            .unwrap_err()
            .contains("Mail changed")
    );
}

#[tokio::test]
async fn separate_sent_copy_failure_can_be_repaired_without_resubmitting() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let wire = calls.clone();
    let fixture = Fixture::start(move |r| {
        if r.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        let (m, a) = method_call(&r);
        wire.lock().unwrap().push(m.clone());
        let reply = match m.as_str() {
            "Mailbox/get" => json!({"list":boxes()}),
            "EmailSubmission/set" => {
                return Reply::Json(json!({"methodResponses":[
                    ["EmailSubmission/set",{"accountId":"r","created":{"send":{"id":"accepted"}}},"1"],
                    ["Email/set",{"accountId":"r","notUpdated":{"mail":{"type":"overQuota"}}},"1"]
                ]}));
            }
            "EmailSubmission/query" => {
                assert_eq!(a["filter"], json!({"emailIds":["mail"]}));
                json!({"ids":["accepted"]})
            }
            "Email/get" => {
                json!({"list":[{"id":"mail","keywords":{"$draft":true},"mailboxIds":{"drafts":true}}],"state":"s1"})
            }
            "Email/set" => {
                assert_eq!(a["ifInState"], "s1");
                assert_eq!(
                    a["update"]["mail"],
                    json!({"keywords/$draft":null,"mailboxIds/drafts":null,"mailboxIds/sent":true})
                );
                json!({"updated":{"mail":null},"newState":"s2"})
            }
            _ => panic!("unexpected {m}"),
        };
        api(&m, reply)
    });
    let out =
        json!({"emailId":"mail","envelope":{"from":"a@example.test","to":["b@example.test"]}});
    let accepted = fixture.call("submit", json!([out, "i"])).await.unwrap();
    assert_eq!(
        accepted,
        json!({"accepted":["b@example.test"],"rejected":[],"sentCopyPending":true})
    );
    assert_eq!(
        fixture.call("fileSentCopy", json!([out])).await.unwrap(),
        "filed"
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.as_str() == "EmailSubmission/set")
            .count(),
        1
    );
}

#[tokio::test]
async fn same_origin_discovery_redirect_resolves_relative_session_endpoints() {
    let fixture = Fixture::start(|r| {
        assert!(r.authorized());
        match r.path.as_str() {
            "/.well-known/jmap" => Reply::Redirect("/mail/session".into()),
            "/mail/session" => {
                let mut s = session();
                s["apiUrl"] = json!("api");
                Reply::Json(s)
            }
            "/mail/api" => api("Mailbox/get", json!({"list":boxes()})),
            _ => panic!("wrong endpoint"),
        }
    });
    assert_eq!(
        fixture.call("mailboxes", json!([])).await.unwrap()[0]["id"],
        "inbox"
    );
}

#[tokio::test]
async fn arrival_snapshot_observes_live_states_and_fetches_only_bounded_inbox_metadata() {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let fixture = Fixture::start(move |request| {
        if request.path == "/.well-known/jmap" {
            return Reply::Json(session());
        }
        let (method, args) = method_call(&request);
        recorded.lock().unwrap().push(method.clone());
        let reply = match method.as_str() {
            "Mailbox/get" => json!({"state":"folders","list":boxes()}),
            "Email/get" if args["ids"] == json!([]) => json!({"state":"emails","list":[]}),
            "Email/query" => {
                assert_eq!(args["limit"], 100);
                assert_eq!(args["collapseThreads"], false);
                assert_eq!(args["filter"], json!({"inMailbox":"inbox"}));
                json!({"ids":["in","moved"]})
            }
            "Email/get" => {
                assert_eq!(args["fetchAllBodyValues"], Value::Null);
                let mut m = object(args["ids"][0].as_str().unwrap());
                if m["id"] == "moved" {
                    m["mailboxIds"] = json!({"trash":true});
                }
                json!({"state":"emails","list":[m]})
            }
            _ => panic!("unexpected arrival request {method}"),
        };
        api(&method, reply)
    });
    let initial = fixture
        .call("arrivalSnapshot", json!([null, 9999]))
        .await
        .unwrap();
    assert_eq!(initial["unread"], 1);
    assert_eq!(initial["messages"].as_array().unwrap().len(), 1);
    assert_eq!(initial["messages"][0]["id"], "in");
    assert_eq!(initial["inboxId"], "inbox");
    calls.lock().unwrap().clear();
    let stable = fixture
        .call("arrivalSnapshot", json!([initial["state"], 100]))
        .await
        .unwrap();
    assert_eq!(stable["messages"], json!([]));
    assert_eq!(*calls.lock().unwrap(), ["Mailbox/get", "Email/get"]);
}
