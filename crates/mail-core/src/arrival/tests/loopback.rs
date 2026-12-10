use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

#[derive(Default)]
struct Fixture {
    messages: Mutex<Vec<V>>,
    pause: AtomicBool,
    offline: AtomicBool,
    paused: Notify,
    resume: Notify,
    queries: AtomicUsize,
    bodies: AtomicUsize,
}

async fn serve(socket: TcpStream, fixture: &Fixture) {
    let mut stream = BufReader::new(socket);
    let mut line = String::new();
    if stream.read_line(&mut line).await.unwrap() == 0 {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap().to_owned();
    let mut length = 0;
    loop {
        line.clear();
        if stream.read_line(&mut line).await.unwrap() == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, n)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = n.trim().parse().unwrap();
        }
    }
    let mut data = vec![0; length];
    stream.read_exact(&mut data).await.unwrap();
    let caps = json!({"urn:ietf:params:jmap:core":{},"urn:ietf:params:jmap:mail":{}});
    let status = if fixture.offline.load(Ordering::Acquire) {
        "503 Offline"
    } else {
        "200 OK"
    };
    let value = if path != "/api" {
        assert_eq!(path, "/.well-known/jmap");
        json!({"capabilities":caps,"accounts":{"remote":{"accountCapabilities":caps}},
            "apiUrl":"/api","uploadUrl":"/upload","downloadUrl":"/download/{blobId}"})
    } else {
        let input: V = serde_json::from_slice(&data).unwrap();
        let call = &input["methodCalls"][0];
        let args = &call[1];
        assert_eq!(args["accountId"], "remote");
        if call[0] == "Mailbox/get" && fixture.pause.swap(false, Ordering::AcqRel) {
            fixture.paused.notify_one();
            fixture.resume.notified().await;
        }
        let messages = fixture.messages.lock();
        let method = call[0].as_str().unwrap();
        let mut result = match method {
            "Mailbox/get" => {
                json!({"list":[{"id":"inbox","role":"inbox","unreadEmails":messages.len()}],"state":"boxes"})
            }
            "Email/get" => {
                if args["fetchAllBodyValues"] == true {
                    fixture.bodies.fetch_add(1, Ordering::SeqCst);
                }
                let requested = args["ids"].as_array().unwrap();
                json!({"list":messages.iter().filter(|m| requested.contains(&m["id"])).collect::<Vec<_>>(),
                    "state":messages.len().to_string()})
            }
            "Email/query" => {
                assert_eq!(args["collapseThreads"], false);
                assert_eq!(args["filter"]["inMailbox"], "inbox");
                assert!(args["limit"].as_u64().unwrap() <= PAGE_SIZE as u64);
                fixture.queries.fetch_add(1, Ordering::SeqCst);
                json!({"ids":messages.iter().map(|m| &m["id"]).collect::<Vec<_>>()})
            }
            _ => panic!("unexpected fixture request {method}"),
        };
        result["accountId"] = json!("remote");
        json!({"methodResponses":[[method,result,call[2]]]})
    };
    let body = value.to_string();
    let response = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

async fn events_until(service: &MailService, done: impl Fn(&V) -> bool) -> Vec<V> {
    timeout(Duration::from_secs(8), async {
        let mut events = Vec::new();
        loop {
            let batch = service.call("drainEvents", json!([])).await.unwrap();
            events.extend(array(&batch).unwrap().iter().cloned());
            if events.iter().any(&done) {
                return events;
            }
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("expected mail service event")
}

fn email(mid: &str, body: &str) -> V {
    let mut email = message(mid, millis() + 1);
    let part = json!({"type":"text/plain","partId":"p"});
    email["size"] = json!(64);
    email["bodyStructure"] = part.clone();
    email["textBody"] = json!([part]);
    email["bodyValues"] = json!({"p":{"value":body}});
    email
}

#[tokio::test]
async fn idle_service_recovers_detects_mail_and_drops_during_network_work() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let fixture = Arc::new(Fixture::default());
    let server = {
        let fixture = fixture.clone();
        tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                serve(socket, &fixture).await;
            }
        })
    };
    let dir = tempfile::tempdir().unwrap();
    let mut service = MailService::open(dir.path().into()).unwrap();
    Arc::get_mut(&mut service.arrival).unwrap().period = Duration::from_millis(30);
    let account = json!({"id":"a","connectionId":"c","remoteId":"remote","protocol":"jmap",
        "sessionOnly":false,"status":"connected","name":"Fixture"});
    let connection = json!({"connectionId":"c","config":{"protocol":"jmap","username":"fixture","serverUrl":url}});
    service
        .core
        .store
        .put("connection", "", "c", &connection)
        .unwrap();
    service
        .core
        .store
        .put("account", "a", "a", &account)
        .unwrap();
    service.core.recover_startup().unwrap();
    assert_eq!(service.core.account("a").unwrap()["status"], "offline");
    service
        .core
        .session
        .lock()
        .insert("c".into(), json!({"password":"synthetic"}));
    fixture
        .messages
        .lock()
        .push(email("existing", "Your verification code is: 111111"));
    fixture.pause.store(true, Ordering::Release);
    service.call("ready", json!([])).await.unwrap();
    timeout(Duration::from_secs(4), fixture.paused.notified())
        .await
        .unwrap();

    let draft = json!({"id":"draft","identityId":"me","accountId":"a","text":"Local edit","html":"",
        "subject":"","to":[],"cc":[],"bcc":[],"attachments":[],"updatedAt":now()});
    let saved = timeout(
        Duration::from_secs(1),
        service.call("saveDraft", json!([draft])),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(saved["text"], "Local edit");
    for _ in 0..15 {
        service.call("wakeArrivals", json!([])).await.unwrap();
    }
    assert_eq!(service.arrival.registry.lock().workers.len(), 1);
    fixture.resume.notify_one();
    let baseline = events_until(&service, |e| e["type"] == "changed").await;
    assert!(
        baseline
            .iter()
            .any(|e| e["type"] == "unread" && e["count"] == 1)
    );
    assert!(
        baseline
            .iter()
            .all(|e| e["type"] != "authCopy" && e["type"] != "notification")
    );
    assert_eq!(service.core.account("a").unwrap()["status"], "connected");
    assert_eq!(fixture.bodies.load(Ordering::Acquire), 0);

    // The following changes are observed on the idle timer without calling refresh or wake.
    fixture.offline.store(true, Ordering::Release);
    events_until(&service, |e| {
        e["type"] == "accounts" && e["accounts"][0]["status"] == "offline"
    })
    .await;
    fixture.messages.lock().extend([
        email("ordinary", "Hello"),
        email("signin", "Your verification code is: 012345"),
    ]);
    fixture.offline.store(false, Ordering::Release);
    let events = events_until(&service, |e| e["type"] == "notification").await;
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "unread" && e["count"] == 3)
    );
    assert!(events.iter().any(|e| e["type"] == "authCopy"
        && e["candidate"]["value"] == "012345"
        && e["threadId"] == "signin"));
    assert!(
        events
            .iter()
            .any(|e| e["type"] == "notification" && e["threadId"] == "ordinary")
    );
    assert_eq!(service.core.account("a").unwrap()["status"], "connected");

    service
        .call(
            "settings",
            json!([{"autoCopyAuth":false,"notifications":false}]),
        )
        .await
        .unwrap();
    let bodies = fixture.bodies.load(Ordering::Acquire);
    fixture
        .messages
        .lock()
        .push(email("disabled", "Your verification code is: 222222"));
    let muted = events_until(&service, |e| e["type"] == "unread" && e["count"] == 4).await;
    assert!(
        muted
            .iter()
            .all(|e| e["type"] != "authCopy" && e["type"] != "notification")
    );
    assert_eq!(fixture.bodies.load(Ordering::Acquire), bodies);

    // Re-enabling while a sample is in flight must not replay mail from the disabled
    // interval, including a server's slightly fast clock.
    fixture.pause.store(true, Ordering::Release);
    timeout(Duration::from_secs(4), fixture.paused.notified())
        .await
        .unwrap();
    let mut during = email("during", "Your verification code is: 333333");
    during["receivedAt"] = json!(ms_date(millis() + 10_000));
    fixture.messages.lock().push(during);
    service
        .call(
            "settings",
            json!([{"autoCopyAuth":true,"notifications":true}]),
        )
        .await
        .unwrap();
    fixture.resume.notify_one();
    let mut resumed = events_until(&service, |e| e["type"] == "unread" && e["count"] == 5).await;
    fixture.pause.store(true, Ordering::Release);
    timeout(Duration::from_secs(4), fixture.paused.notified())
        .await
        .unwrap();
    resumed.extend(
        array(&service.call("drainEvents", json!([])).await.unwrap())
            .unwrap()
            .iter()
            .cloned(),
    );
    assert!(
        resumed
            .iter()
            .all(|e| e["type"] != "authCopy" && e["type"] != "notification")
    );
    assert_eq!(fixture.bodies.load(Ordering::Acquire), bodies);
    let weak = Arc::downgrade(&service.core);
    drop(service);
    timeout(Duration::from_secs(2), async {
        while weak.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // The profile lock is released even though the fixture still hasn't replied.
    drop(MailService::open(dir.path().into()).unwrap());
    assert_eq!(fixture.queries.load(Ordering::Acquire), 4);
    server.abort();
}
