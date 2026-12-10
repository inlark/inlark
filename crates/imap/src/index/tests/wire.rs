use super::{BATCH, DB_NAME, Profile};
use crate::call;
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;

#[derive(Default)]
struct Traffic {
    headers: Vec<u32>,
    inventories: usize,
    searches: usize,
}

#[tokio::test]
async fn large_mailbox_wire_requests_are_bounded_and_search_reuses_durable_headers() {
    const COUNT: u32 = 5101;
    const SECRET: &str = "this signed content must never enter the metadata index";
    let profile = Profile::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let sha = ring::digest::digest(&ring::digest::SHA256, cert.cert.der());
    let pin = json!({"sha256":sha.as_ref().iter().map(|b|format!("{b:02X}")).collect::<Vec<_>>().join(":"),"pem":cert.cert.pem()});
    #[allow(deprecated)]
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.cert.der().clone()],
                PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
            )
            .unwrap();
    let mut account = profile.account("work");
    account["config"]["incoming"] = json!({"host":"127.0.0.1","username":"fixture","port":listener.local_addr().unwrap().port(),"security":"tls","certificate":pin});
    let server = tokio::spawn(async move {
        let tls = TlsAcceptor::from(Arc::new(config));
        let inventory = (1..=COUNT)
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let mut connections = Vec::new();
        for _ in 0..4 {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(tls.accept(socket).await.unwrap());
            socket
                .get_mut()
                .write_all(b"* OK fixture\r\n")
                .await
                .unwrap();
            let mut traffic = Traffic::default();
            let mut command = String::new();
            while matches!(socket.read_line(&mut command).await,Ok(n) if n>0) {
                let (tag, cmd) = command.trim_end().split_once(' ').unwrap();
                let mut reply = String::new();
                if cmd.starts_with("LOGIN ") {
                } else if cmd == "CAPABILITY" {
                    reply.push_str("* CAPABILITY IMAP4rev1\r\n");
                } else if cmd.starts_with("LIST ") {
                    reply.push_str("* LIST () \"/\" \"INBOX\"\r\n");
                } else if cmd == "EXAMINE \"INBOX\"" {
                    reply.push_str(&format!("* {COUNT} EXISTS\r\n* OK [UIDNEXT {}] next\r\n* OK [UIDVALIDITY 7] generation\r\n",COUNT+1));
                } else if cmd == "UID SEARCH UNDELETED" {
                    traffic.inventories += 1;
                    reply.push_str(&format!("* SEARCH {inventory}\r\n"));
                } else if cmd == "UID SEARCH UNDELETED SUBJECT \"rare\"" {
                    traffic.searches += 1;
                    reply.push_str("* SEARCH 1\r\n");
                } else if let Some(args) = cmd.strip_prefix("UID FETCH ") {
                    assert!(args.contains("BODY.PEEK[HEADER]"));
                    let set = args.split_once(' ').unwrap().0;
                    for uid in set.split(',').map(|s| s.parse::<u32>().unwrap()) {
                        traffic.headers.push(uid);
                        let (ctype, body) = if uid == 1 {
                            (
                                "multipart/signed; boundary=example; protocol=\"application/pgp-signature\"",
                                format!(
                                    "--example\r\nContent-Type: text/plain\r\n\r\n{SECRET}\r\n--example--\r\n"
                                ),
                            )
                        } else {
                            ("text/plain", "Ordinary preview".into())
                        };
                        let subject = if uid == 1 {
                            "rare".into()
                        } else {
                            format!("Message {uid}")
                        };
                        let headers = format!(
                            "From: sender@example.test\r\nMessage-ID: <{uid}@example.test>\r\nSubject: {subject}\r\nContent-Type: {ctype}\r\n\r\n"
                        );
                        let date = chrono::DateTime::from_timestamp(1_700_000_000 + uid as i64, 0)
                            .unwrap()
                            .format("%d-%b-%Y %H:%M:%S +0000");
                        reply.push_str(&format!("* {uid} FETCH (UID {uid} FLAGS () INTERNALDATE \"{date}\" RFC822.SIZE {} BODY[HEADER] {{{}}}\r\n{headers} BODY[TEXT]<0> {{{}}}\r\n{body})\r\n",
                            headers.len()+body.len(),headers.len(),body.len()));
                    }
                } else {
                    panic!("Unexpected fixture command {cmd}")
                }
                reply.push_str(&format!("{tag} OK done\r\n"));
                socket.get_mut().write_all(reply.as_bytes()).await.unwrap();
                socket.get_mut().flush().await.unwrap();
                command.clear();
            }
            connections.push(traffic);
        }
        connections
    });
    let creds = json!({"password":"fixture-password"});
    let q = json!({"view":"inbox"});
    let first = call(&account, &creds, "query", &json!([q, 0, 50]))
        .await
        .unwrap();
    assert_eq!(
        first["indexing"],
        json!({"indexed":BATCH,"total":COUNT,"complete":false})
    );
    let items = first["items"].as_array().unwrap();
    let last = items.last().unwrap();
    let cursor = json!({"position":50,"receivedAt":last["receivedAt"],"threadId":last["id"]});
    let next = call(&account, &creds, "query", &json!([q, cursor, 50]))
        .await
        .unwrap();
    assert_eq!(next["indexing"]["indexed"], BATCH * 2);
    assert_eq!(
        next["items"][0]["subject"],
        format!("Message {}", COUNT - 50)
    );
    let search = json!([{"view":"inbox","subject":"rare"},0,50]);
    for _ in 0..2 {
        let page = call(&account, &creds, "query", &search).await.unwrap();
        assert_eq!(page["items"][0]["subject"], "rare");
        assert_eq!(page["items"][0]["preview"], "");
        assert_eq!(page["items"][0]["messages"][0]["protectedPreview"], true);
        assert_eq!(
            page["indexing"],
            json!({"indexed":1,"total":1,"complete":true})
        );
    }
    // The listener has served its final request. Reopen SQLite without credentials or network.
    let cached = crate::index::cached_query(&account, &search)
        .unwrap()
        .unwrap();
    assert_eq!(cached["items"][0]["subject"], "rare");
    assert_eq!(cached["offline"], true);
    let unseen_page = crate::index::cached_query(&account, &json!([q, 100, 50]))
        .unwrap()
        .unwrap();
    assert_eq!(
        unseen_page["items"][0]["subject"],
        format!("Message {}", COUNT - 100)
    );
    assert_eq!(unseen_page["indexing"]["indexed"], BATCH * 2 + 1);
    let tail = crate::index::cached_query(&account, &json!([q, BATCH * 2, 50]))
        .unwrap()
        .unwrap();
    assert!(tail["next"].is_null());
    assert_eq!(tail["incomplete"], true);
    assert!(
        crate::index::cached_query(
            &account,
            &json!([{"view":"inbox","text":"uncached body"},0,50])
        )
        .unwrap()
        .is_none()
    );
    let traffic = server.await.unwrap();
    assert_eq!(
        traffic.iter().map(|t| t.inventories).collect::<Vec<_>>(),
        [1, 0, 0, 0]
    );
    assert_eq!(
        traffic.iter().map(|t| t.searches).collect::<Vec<_>>(),
        [0, 0, 1, 0]
    );
    assert_eq!(
        traffic.iter().map(|t| t.headers.len()).collect::<Vec<_>>(),
        [BATCH, BATCH, 1, 0]
    );
    assert_eq!(
        traffic
            .iter()
            .flat_map(|t| t.headers.iter())
            .collect::<BTreeSet<_>>()
            .len(),
        BATCH * 2 + 1
    );
    let bytes = std::fs::read(profile.0.join(DB_NAME)).unwrap();
    assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
}
