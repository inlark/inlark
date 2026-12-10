use crate::{
    auth::*,
    graph::{self, GRAPH_MESSAGE_LIMIT},
    http::*,
    *,
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{Instant, advance};

enum Answer {
    Reply(u16, Value),
    Lost,
    Unreachable,
    Waiting,
}

pub(crate) struct Mock {
    responses: Mutex<VecDeque<Answer>>,
    calls: Mutex<Vec<(Instant, Value)>>,
}

impl Mock {
    fn new(responses: impl IntoIterator<Item = Answer>) -> Arc<Self> {
        Arc::new(Self {
            responses: Mutex::new(responses.into_iter().collect()),
            calls: Mutex::default(),
        })
    }

    pub(crate) async fn post(&self, req: Request<'_>) -> Result<Reply, Failure> {
        let request = match req {
            Request::Auth(endpoint, fields) => {
                let mut form = json!({"endpoint":endpoint});
                for (key, value) in fields {
                    form[key] = json!(value);
                }
                form
            }
            Request::Graph { token, body, probe } => {
                json!({"token":token, "body":body, "probe":probe})
            }
        };
        self.calls.lock().unwrap().push((Instant::now(), request));
        let next = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected HTTP call");
        match next {
            Answer::Reply(status, body) => Ok(Reply { status, body }),
            Answer::Lost => Err(Failure::Unknown),
            Answer::Unreachable => Err(Failure::Connect),
            Answer::Waiting => std::future::pending().await,
        }
    }
}

fn challenge() -> Answer {
    Answer::Reply(
        200,
        json!({"device_code":"test-private-code","user_code":"ABCD123","verification_uri":"https://microsoft.com/devicelogin","expires_in":900,"interval":3}),
    )
}

fn tokens(personal: bool) -> Answer {
    let claims = json!({"tid":if personal {"9188040d-6c67-4c5b-b112-36a304b66dad"} else {"work-tenant"}, "preferred_username":"chosen@example.test"});
    let jwt = format!("hdr.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()));
    Answer::Reply(
        200,
        json!({"id_token":jwt,"access_token":"initial-mail","refresh_token":"initial-refresh","expires_in":3600}),
    )
}

#[tokio::test(start_paused = true)]
async fn poll_honors_intervals_and_keeps_tokens_behind_a_grant() {
    let mock = Mock::new([
        challenge(),
        Answer::Reply(400, json!({"error":"authorization_pending"})),
        Answer::Reply(400, json!({"error":"slow_down"})),
        Answer::Unreachable,
        tokens(true),
    ]);
    let auth = MicrosoftAuth::for_test(mock.clone());
    let start = auth.start_device("hint@example.test").await.unwrap();
    assert_eq!(start["userCode"], "ABCD123");
    assert!(!start.to_string().contains("test-private-code"));
    let finish = auth.finish(start["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(finish["email"], "chosen@example.test");
    assert_eq!(finish["personal"], true);
    assert!(!finish.to_string().contains("initial-"));
    let id = finish["grant"].as_str().unwrap();
    let session = auth.grant(id).unwrap();
    assert_eq!(
        session
            .access_token(Resource::Mail, |_| panic!())
            .await
            .unwrap(),
        "initial-mail"
    );
    assert_eq!(session.refresh_token().await, "initial-refresh");
    {
        let calls = mock.calls.lock().unwrap();
        let delays: Vec<_> = calls
            .windows(2)
            .map(|p| (p[1].0 - p[0].0).as_secs())
            .collect();
        assert_eq!(delays, [3, 3, 8, 16]);
        assert_eq!(calls[0].1["endpoint"], DEVICE_ENDPOINT);
        assert!(
            calls[0].1["scope"]
                .as_str()
                .unwrap()
                .contains("offline_access")
        );
        assert_eq!(
            calls[1].1["grant_type"],
            "urn:ietf:params:oauth:grant-type:device_code"
        );
        assert_eq!(calls[1].1["device_code"], "test-private-code");
    }
    advance(Duration::from_secs(1800)).await;
    assert!(auth.grant(id).is_none());
}

#[tokio::test(start_paused = true)]
async fn pending_poll_is_cancelled_even_during_http() {
    let mock = Mock::new([challenge(), Answer::Waiting]);
    let auth = Arc::new(MicrosoftAuth::for_test(mock.clone()));
    let start = auth.start_device("").await.unwrap();
    let id = start["id"].as_str().unwrap().to_owned();
    let task = {
        let auth = auth.clone();
        let id = id.clone();
        tokio::spawn(async move { auth.finish(&id).await.unwrap() })
    };
    tokio::task::yield_now().await;
    advance(Duration::from_secs(3)).await;
    tokio::task::yield_now().await;
    assert_eq!(mock.calls.lock().unwrap().len(), 2);
    auth.cancel(&id);
    assert_eq!(task.await.unwrap()["reason"], "cancelled");
}

#[tokio::test(start_paused = true)]
async fn new_start_replaces_waiter_and_deadline_covers_a_stalled_poll() {
    let mock = Mock::new([challenge(), challenge(), Answer::Waiting]);
    let auth = Arc::new(MicrosoftAuth::for_test(mock));
    let first = auth.start_device("").await.unwrap();
    let old = {
        let auth = auth.clone();
        tokio::spawn(async move { auth.finish(first["id"].as_str().unwrap()).await.unwrap() })
    };
    tokio::task::yield_now().await;
    let second = auth.start_device("").await.unwrap();
    assert_eq!(old.await.unwrap()["reason"], "cancelled");
    assert_eq!(
        auth.finish(second["id"].as_str().unwrap()).await.unwrap()["reason"],
        "timeout"
    );
}

#[tokio::test(start_paused = true)]
async fn denial_expiry_and_admin_consent_have_distinct_ui_results() {
    for (body, reason) in [
        (json!({"error":"authorization_declined"}), "cancelled"),
        (json!({"error":"expired_token"}), "timeout"),
        (
            json!({"error":"access_denied","error_description":"AADSTS90094: protected-detail"}),
            "adminApproval",
        ),
        (json!({"error":"access_denied"}), "sentBack"),
        (
            json!({"error":"bad_verification_code", "error_description":"protected-detail"}),
            "failed",
        ),
    ] {
        let auth = MicrosoftAuth::for_test(Mock::new([challenge(), Answer::Reply(400, body)]));
        let id = auth.start_device("").await.unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let end = auth.finish(&id).await.unwrap();
        assert_eq!(end["reason"], reason);
        assert!(!end.to_string().contains("protected-detail"));
        assert!(end["grant"].is_null());
    }
}

#[tokio::test(start_paused = true)]
async fn work_account_uses_work_smtp_and_grant_can_be_released() {
    let auth = MicrosoftAuth::for_test(Mock::new([challenge(), tokens(false)]));
    let start = auth.start_device("").await.unwrap();
    let end = auth.finish(start["id"].as_str().unwrap()).await.unwrap();
    let id = end["grant"].as_str().unwrap();
    let session = auth.grant(id).unwrap();
    assert_eq!(smtp_host(session.personal), "smtp.office365.com");
    auth.release(id);
    assert!(auth.grant(id).is_none());
    assert_eq!(smtp_host(true), "smtp-mail.outlook.com");
}

#[tokio::test(start_paused = true)]
async fn rotations_are_serialized_across_audiences_and_failed_saves_retry() {
    let mock = Mock::new([
        Answer::Reply(200, json!({"access_token":"new-mail","refresh_token":"r2"})),
        Answer::Reply(
            200,
            json!({"access_token":"new-graph","refresh_token":"r3"}),
        ),
    ]);
    let auth = MicrosoftAuth::for_test(mock.clone());
    let session = auth.resume("r1".into(), false, None);
    let mut saved = Vec::new();
    let (a, b) = tokio::join!(biased; session.access_token(Resource::Mail, |_| Err("keychain unavailable".into())),
        session.access_token(Resource::Graph, |value| { saved.push(value.to_owned()); Ok(()) }));
    assert_eq!(a.unwrap_err(), "keychain unavailable");
    assert_eq!(b.unwrap(), "new-graph");
    assert_eq!(saved, ["r2", "r3"]);
    assert_eq!(
        session
            .access_token(Resource::Mail, |_| panic!())
            .await
            .unwrap(),
        "new-mail"
    );
    assert_eq!(session.refresh_token().await, "r3");
    let calls = mock.calls.lock().unwrap();
    assert_eq!(calls[0].1["refresh_token"], "r1");
    assert_eq!(calls[1].1["refresh_token"], "r2");
    assert!(
        calls[0].1["scope"]
            .as_str()
            .unwrap()
            .contains("IMAP.AccessAsUser.All")
    );
    assert_eq!(
        calls[1].1["scope"],
        "https://graph.microsoft.com/Mail.Send offline_access"
    );
}

#[tokio::test(start_paused = true)]
async fn access_is_refreshed_five_minutes_early_and_missing_rotation_keeps_current_secret() {
    let mock = Mock::new([
        challenge(),
        tokens(false),
        Answer::Reply(200, json!({"access_token":"mail2"})),
        Answer::Reply(
            400,
            json!({"error":"invalid_grant","error_description":"private"}),
        ),
    ]);
    let auth = MicrosoftAuth::for_test(mock);
    let start = auth.start_device("").await.unwrap();
    let end = auth.finish(start["id"].as_str().unwrap()).await.unwrap();
    let session = auth.grant(end["grant"].as_str().unwrap()).unwrap();
    advance(Duration::from_secs(3300)).await;
    assert_eq!(
        session
            .access_token(Resource::Mail, |_| panic!())
            .await
            .unwrap(),
        "mail2"
    );
    assert_eq!(session.refresh_token().await, "initial-refresh");
    let denied = session
        .access_token(Resource::Graph, |_| panic!())
        .await
        .unwrap_err();
    assert!(denied.starts_with("outgoingAuthentication:"));
    assert!(!denied.contains("private"));
}

fn message(raw: &[u8]) -> Value {
    json!({"mime":STANDARD.encode(raw), "envelope":{"from":"sender@example.test", "to":["to@example.test","hidden@example.test"], "bcc":["hidden@example.test"]}})
}

#[tokio::test]
async fn graph_uses_original_mime_with_bcc_and_accepts_only_202() {
    let raw = b"To: to@example.test\r\n\r\n\x99signed";
    let msg = message(raw);
    let mock = Mock::new([Answer::Reply(202, Value::Null)]);
    let result = graph::submit(&Http::Mock(mock.clone()), "graph-token", &msg)
        .await
        .unwrap();
    assert_eq!(
        result,
        json!({"accepted":msg["envelope"]["to"],"rejected":[]})
    );
    let calls = mock.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let posted = STANDARD
        .decode(calls[0].1["body"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        posted,
        [b"Bcc: hidden@example.test\r\n".as_slice(), raw].concat()
    );
    assert_eq!(calls[0].1["token"], "graph-token");
}

#[tokio::test]
async fn graph_refuses_large_and_invalid_envelopes_before_posting() {
    let mock = Mock::new([]);
    let http = Http::Mock(mock.clone());
    let mut msg = message(&vec![0; GRAPH_MESSAGE_LIMIT]);
    assert!(
        graph::submit(&http, "token", &msg)
            .await
            .unwrap_err()
            .contains("2.9 MB")
    );
    msg = message(b"MIME");
    msg["envelope"]["bcc"] = json!(["victim@example.test\r\nTo: other@example.test"]);
    assert!(
        graph::submit(&http, "token", &msg)
            .await
            .unwrap_err()
            .starts_with("submissionRejected:")
    );
    assert!(mock.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn graph_verification_requires_documented_mime_diagnostic() {
    for (status, body, success) in [
        (
            400,
            json!({"error":{"code":"ErrorMimeContentInvalidBase64String"}}),
            true,
        ),
        (
            400,
            json!({"error":{"message":"Invalid base64 string for MIME content."}}),
            true,
        ),
        (400, Value::Null, false),
        (403, Value::Null, false),
        (202, Value::Null, false),
    ] {
        let mock = Mock::new([Answer::Reply(status, body)]);
        assert_eq!(
            graph::probe(&Http::Mock(mock.clone()), "token")
                .await
                .is_ok(),
            success
        );
        assert_eq!(mock.calls.lock().unwrap()[0].1["body"], "!");
    }
}

#[tokio::test]
async fn graph_send_distinguishes_definite_refusals_and_unknown_delivery_without_retries() {
    for (answer, category) in [
        (Answer::Lost, "submissionUncertain:"),
        (Answer::Unreachable, "outgoingNetwork:"),
        (Answer::Reply(401, Value::Null), "outgoingAuthentication:"),
        (
            Answer::Reply(403, json!({"error":{"code":"ErrorSendAsDenied"}})),
            "submissionRejected:",
        ),
        (Answer::Reply(413, Value::Null), "submissionRejected:"),
        (Answer::Reply(429, Value::Null), "outgoingNetwork:"),
        (Answer::Reply(503, Value::Null), "outgoingNetwork:"),
        (Answer::Reply(500, Value::Null), "submissionUncertain:"),
        (Answer::Reply(200, Value::Null), "submissionUncertain:"),
    ] {
        let mock = Mock::new([answer]);
        let error = graph::submit(&Http::Mock(mock.clone()), "access-token", &message(b"mail"))
            .await
            .unwrap_err();
        assert!(error.starts_with(category), "{error}");
        assert_eq!(mock.calls.lock().unwrap().len(), 1);
    }
}

#[test]
fn fallback_and_hosts_match_microsoft_diagnostics() {
    assert!(is_microsoft_mail_host(" OUTLOOK.office365.com. "));
    assert!(!is_microsoft_mail_host(
        "outlook.office365.com.example.test"
    ));
    assert!(is_microsoft_personal_host("smtp-mail.outlook.com"));
    assert!(!is_microsoft_personal_host("smtp.office365.com"));
    assert!(is_microsoft_smtp_disabled(
        "535 5.7.139 SmtpClientAuthentication is disabled for this tenant"
    ));
    assert!(!is_microsoft_smtp_disabled(
        "535 Authentication unsuccessful"
    ));
    assert!(is_microsoft_imap_disabled(
        "NO Authenticated but not connected."
    ));
}

#[tokio::test]
async fn graph_refusal_preserves_bounded_explanation_and_drops_an_echoed_bearer() {
    let mock = Mock::new([
        Answer::Reply(
            400,
            json!({"error":{"message":"One recipient\nis invalid."}}),
        ),
        Answer::Reply(
            400,
            json!({"error":{"message":"Rejected token test-bearer"}}),
        ),
    ]);
    let http = Http::Mock(mock);
    let msg = message(b"MIME");
    let first = graph::submit(&http, "test-bearer", &msg).await.unwrap_err();
    assert!(first.contains("“One recipient is invalid.”"));
    let second = graph::submit(&http, "test-bearer", &msg).await.unwrap_err();
    assert!(!second.contains("test-bearer"));
}

#[tokio::test(start_paused = true)]
async fn unusable_device_or_refresh_credentials_never_issue_a_grant() {
    let auth = MicrosoftAuth::for_test(Mock::new([
        Answer::Reply(
            200,
            json!({"verification_uri":"https://other.example.test/", "user_code":"ABC", "device_code":"test-private-code","expires_in":900}),
        ),
        challenge(),
        Answer::Reply(200, json!({"access_token":"initial-mail"})),
    ]));
    assert!(auth.start_device("").await.is_err());
    let start = auth.start_device("").await.unwrap();
    let result = auth.finish(start["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(result["ok"], false);
    assert!(result["grant"].is_null());
}

#[tokio::test(start_paused = true)]
async fn graph_refresh_network_failure_is_definite_before_submission() {
    let auth = MicrosoftAuth::for_test(Mock::new([Answer::Unreachable]));
    let session = auth.resume("saved".into(), false, None);
    let error = session
        .access_token(Resource::Graph, |_| panic!())
        .await
        .unwrap_err();
    assert!(error.starts_with("outgoingNetwork:"));
}

fn browser_params(start: &Value) -> std::collections::HashMap<String, String> {
    let url = reqwest::Url::parse(start["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("login.microsoftonline.com"));
    assert_eq!(url.path(), "/common/oauth2/v2.0/authorize");
    url.query_pairs().into_owned().collect()
}

async fn return_from_browser(redirect: &str, query: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let address = redirect
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .strip_suffix('/')
        .unwrap();
    let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", address.parse::<u16>().unwrap()))
        .await
        .unwrap();
    let request = format!("GET /?{query} HTTP/1.1\r\nHost: 127.0.0.1:{address}\r\n\r\n");
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_to_string(&mut reply))
        .await
        .unwrap()
        .unwrap();
    reply
}

#[tokio::test]
async fn system_browser_pkce_checks_state_and_redeems_code_once_with_the_same_redirect() {
    use sha2::{Digest, Sha256};
    let mock = Mock::new([tokens(true)]);
    let auth = MicrosoftAuth::for_test(mock.clone());
    let start = auth.start(" hint@example.test ").await.unwrap();
    let params = browser_params(&start);
    assert_eq!(params["prompt"], "select_account");
    assert_eq!(params["client_id"], CLIENT_ID);
    assert_eq!(params["login_hint"], "hint@example.test");
    assert_eq!(params["code_challenge_method"], "S256");
    assert!(params["scope"].contains("https://graph.microsoft.com/Mail.Send"));
    let redirect = &params["redirect_uri"];
    let bad = return_from_browser(redirect, "state=wrong&code=unsolicited").await;
    assert!(bad.starts_with("HTTP/1.1 404"));
    assert!(mock.calls.lock().unwrap().is_empty());
    let good = return_from_browser(
        redirect,
        &format!("state={}&code=synthetic-code", params["state"]),
    )
    .await;
    assert!(good.starts_with("HTTP/1.1 200"));
    assert!(good.contains("You're signed in"));
    assert!(!good.contains("synthetic-code"));
    let result = auth.finish(start["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(result["personal"], true);
    assert_eq!(result["email"], "chosen@example.test");
    assert!(auth.grant(result["grant"].as_str().unwrap()).is_some());
    let calls = mock.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    let request = &calls[0].1;
    assert_eq!(request["grant_type"], "authorization_code");
    assert_eq!(request["redirect_uri"], redirect.as_str());
    assert_eq!(request["code"], "synthetic-code");
    assert!(
        !request["scope"]
            .as_str()
            .unwrap()
            .contains("graph.microsoft.com")
    );
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(
            request["code_verifier"].as_str().unwrap().as_bytes()
        )),
        params["code_challenge"]
    );
}

#[tokio::test]
async fn system_browser_denial_preserves_reason_and_cancellation_closes_a_pending_signin() {
    let auth = MicrosoftAuth::for_test(Mock::new([]));
    let start = auth.start("").await.unwrap();
    let params = browser_params(&start);
    let page = return_from_browser(
        &params["redirect_uri"],
        &format!(
            "state={}&error=access_denied&error_description=AADSTS90094",
            params["state"]
        ),
    )
    .await;
    assert!(page.contains("Sign-in didn't finish"));
    let result = auth.finish(start["id"].as_str().unwrap()).await.unwrap();
    assert_eq!(result["reason"], "adminApproval");
    let new = auth.start("").await.unwrap();
    let id = new["id"].as_str().unwrap();
    auth.cancel(id);
    assert_eq!(auth.finish(id).await.unwrap()["reason"], "cancelled");
}
