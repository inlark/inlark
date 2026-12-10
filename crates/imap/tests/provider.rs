use base64::{Engine, engine::general_purpose::STANDARD};
use inlark_imap::call;
use rcgen::generate_simple_self_signed;
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

struct Fixture {
    listener: TcpListener,
    tls: TlsAcceptor,
    pin: Value,
}
impl Fixture {
    async fn new() -> Self {
        let cert = generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let fingerprint = ring::digest::digest(&ring::digest::SHA256, cert.cert.der());
        let pin = json!({"sha256":fingerprint.as_ref().iter().map(|b|format!("{b:02X}")).collect::<Vec<_>>().join(":"),"pem":cert.cert.pem()});
        let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into();
        #[allow(deprecated)]
        let tls =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.cert.der().clone()], key)
                .unwrap();
        Self {
            listener: TcpListener::bind("127.0.0.1:0").await.unwrap(),
            tls: TlsAcceptor::from(Arc::new(tls)),
            pin,
        }
    }
    fn account(&self, security: &str) -> Value {
        let s = json!({"host":"127.0.0.1","port":self.listener.local_addr().unwrap().port(),"username":"fixture@example.test","certificate":self.pin,"security":security});
        json!({"id":"fixture","connectionId":"fixture","config":{"protocol":"imap","email":"fixture@example.test","incoming":s,"outgoing":s,"outgoingSameCredentials":true}})
    }
    async fn imap(&self, starttls: bool) -> BufReader<TlsStream<TcpStream>> {
        let (tcp, _) = self.listener.accept().await.unwrap();
        let tcp = if starttls {
            let mut plain = BufReader::new(tcp);
            line(&mut plain, "* OK fixture").await;
            let (tag, command) = command(&mut plain).await.unwrap();
            assert_eq!(command, "STARTTLS");
            line(&mut plain, &format!("{tag} OK upgrade")).await;
            plain.into_inner()
        } else {
            tcp
        };
        let mut io = BufReader::new(self.tls.accept(tcp).await.unwrap());
        if !starttls {
            line(&mut io, "* OK fixture").await;
        }
        let (tag, command) = command(&mut io).await.unwrap();
        assert_eq!(
            command,
            "LOGIN \"fixture@example.test\" \"fixture-password\""
        );
        line(&mut io, &format!("{tag} OK logged in")).await;
        io
    }
    async fn smtp(self, starttls: bool) -> BufReader<TlsStream<TcpStream>> {
        let (tcp, _) = self.listener.accept().await.unwrap();
        let tcp = if starttls {
            let mut plain = BufReader::new(tcp);
            line(&mut plain, "220 fixture SMTP").await;
            assert!(next(&mut plain).await.starts_with("EHLO "));
            line(&mut plain, "250-fixture\r\n250 STARTTLS").await;
            assert_eq!(next(&mut plain).await, "STARTTLS");
            line(&mut plain, "220 upgrade").await;
            plain.into_inner()
        } else {
            tcp
        };
        let mut io = BufReader::new(self.tls.accept(tcp).await.unwrap());
        if !starttls {
            line(&mut io, "220 fixture SMTP").await;
        }
        assert!(next(&mut io).await.starts_with("EHLO "));
        line(&mut io, "250-fixture\r\n250-8BITMIME\r\n250 AUTH PLAIN").await;
        let auth = next(&mut io).await;
        assert_eq!(
            auth,
            format!(
                "AUTH PLAIN {}",
                STANDARD.encode(b"\0fixture@example.test\0fixture-password")
            )
        );
        line(&mut io, "235 authenticated").await;
        io
    }
}
async fn next<T: AsyncRead + Unpin>(io: &mut BufReader<T>) -> String {
    let mut s = String::new();
    if let Err(error) = io.read_line(&mut s).await {
        if error.kind() != std::io::ErrorKind::UnexpectedEof || !s.is_empty() {
            panic!("{error}");
        }
    }
    s.trim_end_matches(['\r', '\n']).to_owned()
}
async fn command<T: AsyncRead + Unpin>(io: &mut BufReader<T>) -> Option<(String, String)> {
    let cmd = next(io).await;
    cmd.split_once(' ')
        .map(|(tag, c)| (tag.to_owned(), c.to_owned()))
}
async fn line<T: AsyncWrite + Unpin>(io: &mut T, s: &str) {
    io.write_all(s.as_bytes()).await.unwrap();
    io.write_all(b"\r\n").await.unwrap();
    io.flush().await.unwrap();
}
fn creds() -> Value {
    json!({"password":"fixture-password"})
}
fn draft() -> Value {
    json!({"accountId":"fixture","identityId":"default","to":[{"email":"one@example.test"}],"cc":[],"bcc":[{"email":"blind@example.test"}],
    "subject":"Grüße","text":"Hello from the loopback fixture.","html":"<p>Hello</p>","references":["root@example.test"],"inReplyTo":["root@example.test"],
    "attachments":[{"type":"application/octet-stream","name":"tešt.bin","data":STANDARD.encode([0u8,1,255])}]})
}

#[tokio::test]
async fn smtp_mime_partial_delivery_and_unknown_acceptance() {
    for (mode, ambiguous) in [("tls", false), ("starttls", true)] {
        let fixture = Fixture::new().await;
        let account = fixture.account(mode);
        let outgoing = call(
            &account,
            &creds(),
            "prepareSubmission",
            &json!([draft(), "m1@example.test", null]),
        )
        .await
        .unwrap();
        assert_eq!(outgoing["envelope"]["bcc"], json!(["blind@example.test"]));
        let raw = STANDARD.decode(outgoing["mime"].as_str().unwrap()).unwrap();
        let parsed = mail_parser::MessageParser::default().parse(&raw).unwrap();
        assert_eq!(parsed.subject(), Some("Grüße"));
        assert!(parsed.bcc().is_none());
        assert_eq!(parsed.message_id(), Some("m1@example.test"));
        assert_eq!(
            parsed.attachments().next().unwrap().contents(),
            &[0, 1, 255]
        );
        let task = tokio::spawn(async move {
            let mut io = fixture.smtp(ambiguous).await;
            assert!(
                next(&mut io)
                    .await
                    .starts_with("MAIL FROM:<fixture@example.test>")
            );
            line(&mut io, "250 OK").await;
            assert_eq!(next(&mut io).await, "RCPT TO:<one@example.test>");
            line(&mut io, "250 OK").await;
            assert_eq!(next(&mut io).await, "RCPT TO:<blind@example.test>");
            line(&mut io, "550 refused").await;
            assert_eq!(next(&mut io).await, "DATA");
            line(&mut io, "354 continue").await;
            let mut received = Vec::new();
            loop {
                let mut buf = Vec::new();
                assert_ne!(io.read_until(b'\n', &mut buf).await.unwrap(), 0);
                if buf == b".\r\n" {
                    break;
                }
                received.extend(buf);
            }
            assert_eq!(received, raw);
            if !ambiguous {
                line(&mut io, "250 delivered").await;
            }
        });
        let result = call(&account, &creds(), "submit", &json!([outgoing, "default"])).await;
        task.await.unwrap();
        if ambiguous {
            assert!(result.unwrap_err().starts_with("submissionUncertain:"));
        } else {
            let r = result.unwrap();
            assert_eq!(r["accepted"], json!(["one@example.test"]));
            assert_eq!(r["rejected"][0]["email"], "blind@example.test");
        }
    }
}

const HEADER: &str = "From: Fixture <sender@example.test>\r\nTo: Person <fixture@example.test>\r\nMessage-ID: <m1@example.test>\r\nReferences: <root@example.test>\r\nSubject: Test thread\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n";
const TEXT: &str = "Hello from my mailbox.";
const LIST: &str = "* LIST () \"/\" \"INBOX\"\r\n* LIST (\\Archive) \"/\" \"Archive\"";
async fn fetched<T: AsyncWrite + Unpin>(io: &mut T, body: bool) {
    let raw = format!("{HEADER}{TEXT}");
    let payload = if body {
        format!("BODY[]<0> {{{}}}\r\n{raw}", raw.len())
    } else {
        format!(
            "BODY[HEADER] {{{}}}\r\n{HEADER} BODY[TEXT]<0> {{{}}}\r\n{TEXT}",
            HEADER.len(),
            TEXT.len()
        )
    };
    line(io,&format!("* 1 FETCH (UID 42 FLAGS (\\Seen) INTERNALDATE \"10-Dec-2026 10:00:00 +0000\" RFC822.SIZE {} {payload})",raw.len())).await;
}
async fn selected<T: AsyncWrite + Unpin>(io: &mut T, v: u32, count: u32) {
    line(io,&format!("* FLAGS (\\Seen \\Flagged \\Deleted)\r\n* {count} EXISTS\r\n* OK [UIDVALIDITY {v}] stable generation")).await;
}

#[tokio::test]
async fn search_thread_and_body_keep_mail_unread_and_verify_generation() {
    for mode in ["tls", "starttls"] {
        let fixture = Fixture::new().await;
        let account = fixture.account(mode);
        let task = tokio::spawn(async move {
            let mut io = fixture.imap(mode == "starttls").await;
            while let Some((tag, c)) = command(&mut io).await {
                if c == "CAPABILITY" {
                    line(&mut io, "* CAPABILITY IMAP4rev1").await;
                } else if c.starts_with("LIST ") {
                    line(&mut io, LIST).await;
                } else if c == "EXAMINE \"INBOX\"" {
                    selected(&mut io, 71, 1).await;
                } else if c == "UID SEARCH UNDELETED"
                    || c == "UID SEARCH UNDELETED SUBJECT \"thread\""
                {
                    line(&mut io, "* SEARCH 42").await;
                } else if c.starts_with("UID FETCH 42 ") && c.contains("BODY.PEEK[HEADER]") {
                    fetched(&mut io, false).await;
                } else {
                    panic!("Unexpected command {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
        });
        let page = call(
            &account,
            &creds(),
            "query",
            &json!([{"view":"inbox","subject":"thread"},0,50]),
        )
        .await
        .unwrap();
        task.await.unwrap();
        assert_eq!(page["total"], 1);
        let row = &page["items"][0];
        assert_eq!(row["subject"], "Test thread");
        assert_eq!(row["preview"], TEXT);
        assert_eq!(row["unread"], false);
        let mid = row["messages"][0]["id"].clone();
        let fixture = Fixture::new().await;
        let account = fixture.account(mode);
        let task = tokio::spawn(async move {
            let mut io = fixture.imap(mode == "starttls").await;
            while let Some((tag, c)) = command(&mut io).await {
                if c.starts_with("EXAMINE ") {
                    selected(&mut io, 71, 1).await;
                } else if c.starts_with("UID FETCH 42 ") && c.contains("BODY.PEEK[]") {
                    fetched(&mut io, true).await;
                } else {
                    panic!("Unexpected command {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
        });
        let result = call(&account, &creds(), "rawMessage", &json!([mid, 4096]))
            .await
            .unwrap();
        assert_eq!(
            STANDARD.decode(result.as_str().unwrap()).unwrap(),
            format!("{HEADER}{TEXT}").as_bytes()
        );
        task.await.unwrap();
    }
}

#[tokio::test]
async fn inbox_search_hit_keeps_a_recent_reply_from_an_unindexed_sent_folder() {
    let fixture = Fixture::new().await;
    let account = fixture.account("tls");
    let task = tokio::spawn(async move {
        let mut io = fixture.imap(false).await;
        let mut inbox = false;
        while let Some((tag, c)) = command(&mut io).await {
            if c == "CAPABILITY" {
                line(&mut io, "* CAPABILITY IMAP4rev1").await;
            } else if c.starts_with("LIST ") {
                line(
                    &mut io,
                    "* LIST () \"/\" \"INBOX\"\r\n* LIST (\\Sent) \"/\" \"Sent\"",
                )
                .await;
            } else if c.starts_with("EXAMINE ") {
                inbox = c == "EXAMINE \"INBOX\"";
                selected(&mut io, if inbox { 71 } else { 83 }, 1).await;
            } else if c.starts_with("UID SEARCH UNDELETED OR HEADER Message-ID ") {
                line(&mut io, if inbox { "* SEARCH 42" } else { "* SEARCH" }).await;
            } else if c.starts_with("FETCH 1:1 (UID FLAGS BODY.PEEK[HEADER.FIELDS ") {
                let headers =
                    "Message-ID: <m1@example.test>\r\nReferences: <root@example.test>\r\n\r\n";
                line(&mut io, &format!("* 1 FETCH (UID 42 FLAGS () BODY[HEADER.FIELDS (MESSAGE-ID REFERENCES IN-REPLY-TO)] {{{}}}\r\n{headers})", headers.len())).await;
            } else if c.starts_with("UID FETCH 42 ") && c.contains("BODY.PEEK[HEADER]") {
                fetched(&mut io, false).await;
            } else if c.starts_with("UID FETCH 42 ") && c.contains("BODY.PEEK[]") {
                fetched(&mut io, true).await;
            } else {
                panic!("Unexpected thread lookup {c}");
            }
            line(&mut io, &format!("{tag} OK done")).await;
        }
    });
    let id = json!(["fixture", "thread", "root@example.test"]).to_string();
    let messages = call(&account, &creds(), "conversation", &json!([id]))
        .await
        .unwrap();
    task.await.unwrap();
    let rows = messages.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for folder in ["INBOX", "Sent"] {
        assert!(rows.iter().any(|m| m["mailboxIds"][folder] == true));
    }
}

#[tokio::test]
async fn stale_uids_and_missing_uidplus_never_issue_store_or_expunge() {
    for (caps, v, expected) in [
        ("MOVE UIDPLUS", 999, "UIDVALIDITY"),
        ("MOVE", 71, "UIDPLUS"),
    ] {
        let fixture = Fixture::new().await;
        let account = fixture.account("tls");
        let task = tokio::spawn(async move {
            let mut io = fixture.imap(false).await;
            while let Some((tag, c)) = command(&mut io).await {
                if c.starts_with("LIST ") {
                    line(&mut io, LIST).await;
                } else if c == "CAPABILITY" {
                    line(&mut io, &format!("* CAPABILITY IMAP4rev1 {caps}")).await;
                } else if c == "SELECT \"INBOX\"" {
                    selected(&mut io, v, 1).await;
                } else {
                    panic!("Unexpected mutation {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
        });
        let old = json!(["fixture", "INBOX", 71, 42]).to_string();
        let result = call(&account, &creds(), "update", &json!([{}, [old], null]))
            .await
            .unwrap();
        task.await.unwrap();
        assert_eq!(result["updated"], json!([]));
        assert!(result["failures"][0].as_str().unwrap().contains(expected));
    }
}

#[tokio::test]
async fn starttls_refusal_and_untrusted_certificate_keep_credentials_private() {
    let fixture = Fixture::new().await;
    let account = fixture.account("starttls");
    let task = tokio::spawn(async move {
        let (tcp, _) = fixture.listener.accept().await.unwrap();
        let mut io = BufReader::new(tcp);
        line(&mut io, "220 fixture SMTP").await;
        assert!(next(&mut io).await.starts_with("EHLO "));
        line(&mut io, "250-fixture\r\n250 AUTH PLAIN").await;
        let last = next(&mut io).await;
        assert!(!last.contains("AUTH"), "credentials sent without STARTTLS");
    });
    let r = call(&account, &creds(), "verifyOutgoing", &json!([])).await;
    task.await.unwrap();
    assert!(r.is_err());
    let fixture = Fixture::new().await;
    let mut account = fixture.account("tls");
    account["config"]["incoming"]["certificate"] = Value::Null;
    let task = tokio::spawn(async move {
        let (tcp, _) = fixture.listener.accept().await.unwrap();
        assert!(fixture.tls.accept(tcp).await.is_err());
    });
    let r = call(&account, &creds(), "connect", &json!([])).await;
    task.await.unwrap();
    assert!(r.unwrap_err().contains("TLS"));
}

#[tokio::test]
async fn append_preserves_unsent_bcc_and_uses_confirmed_appenduid() {
    let fixture = Fixture::new().await;
    let account = fixture.account("tls");
    let server = tokio::spawn(async move {
        let mut io = fixture.imap(false).await;
        while let Some((tag, c)) = command(&mut io).await {
            if c.starts_with("LIST ") {
                line(&mut io, "* LIST (\\Drafts) \"/\" \"Drafts\"").await;
            } else if c == "SELECT \"Drafts\"" {
                selected(&mut io, 81, 0).await;
            } else if c.starts_with("UID SEARCH HEADER Message-ID ") {
                line(&mut io, "* SEARCH").await;
            } else if c.starts_with("APPEND \"Drafts\" (\\Draft \\Seen)") {
                let n: usize = c
                    .rsplit_once('{')
                    .unwrap()
                    .1
                    .trim_end_matches('}')
                    .parse()
                    .unwrap();
                line(&mut io, "+ ready").await;
                let mut raw = vec![0; n + 2];
                io.read_exact(&mut raw).await.unwrap();
                assert_eq!(&raw[n..], b"\r\n");
                let mail = mail_parser::MessageParser::default()
                    .parse(&raw[..n])
                    .unwrap();
                assert_eq!(
                    mail.bcc().unwrap().first().unwrap().address(),
                    Some("blind@example.test")
                );
                assert_eq!(mail.attachments().next().unwrap().contents(), [0, 1, 255]);
                line(&mut io, &format!("{tag} OK [APPENDUID 81 318] filed")).await;
                break;
            } else {
                panic!("Unexpected command {c}");
            }
            line(&mut io, &format!("{tag} OK done")).await;
        }
    });
    let result = call(
        &account,
        &creds(),
        "createDraft",
        &json!([draft(), "m1@example.test", null]),
    )
    .await
    .unwrap();
    assert_eq!(result, json!(["fixture", "Drafts", 81, 318]).to_string());
    server.await.unwrap();
}

#[tokio::test]
async fn review_reads_certificate_without_a_login() {
    let fixture = Fixture::new().await;
    let mut account = fixture.account("tls");
    let pin = account["config"]["incoming"]["certificate"].take();
    let task = tokio::spawn(async move {
        let (tcp, _) = fixture.listener.accept().await.unwrap();
        assert!(fixture.tls.accept(tcp).await.is_err());
    });
    let cert = call(
        &account,
        &json!({}),
        "inspectCertificate",
        &json!(["incoming"]),
    )
    .await
    .unwrap();
    task.await.unwrap();
    assert_eq!(cert["sha256"], pin["sha256"]);
    assert_eq!(cert["problem"], "selfSigned");
    assert_eq!(cert["names"], json!(["127.0.0.1"]));
}

#[tokio::test]
async fn snapshots_bound_the_inbox_fetch_and_skip_unchanged_metadata() {
    let mut previous = Value::Null;
    for changed in [true, false] {
        let fixture = Fixture::new().await;
        let account = fixture.account("tls");
        let task = tokio::spawn(async move {
            let mut io = fixture.imap(false).await;
            while let Some((tag, c)) = command(&mut io).await {
                if c == "CAPABILITY" {
                    line(&mut io, "* CAPABILITY IMAP4rev1").await;
                } else if c.starts_with("LIST ") {
                    line(&mut io, LIST).await;
                } else if c.starts_with("STATUS \"INBOX\"") {
                    line(&mut io, "* STATUS \"INBOX\" (UNSEEN 12 UIDVALIDITY 71)").await;
                } else if c == "EXAMINE \"INBOX\"" {
                    selected(&mut io, 71, 200).await;
                } else if c == "FETCH 200:200 (UID FLAGS)" {
                    line(&mut io, "* 200 FETCH (UID 42 FLAGS (\\Seen))").await;
                } else if changed
                    && c.starts_with("UID FETCH 42 ")
                    && c.contains("BODY.PEEK[HEADER]")
                {
                    fetched(&mut io, false).await;
                } else {
                    panic!("Unexpected snapshot operation {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
        });
        let result = call(&account, &creds(), "arrivalSnapshot", &json!([previous, 1]))
            .await
            .unwrap();
        task.await.unwrap();
        assert_eq!(result["inboxId"], "INBOX");
        assert_eq!(result["mailboxEpoch"], "71");
        assert_eq!(result["unread"], 12);
        assert_eq!(
            result["messages"].as_array().unwrap().len(),
            usize::from(changed)
        );
        previous = result["state"].clone();
    }
}

#[tokio::test]
async fn folder_delete_requires_an_explicit_empty_status() {
    let fixture = Fixture::new().await;
    let account = fixture.account("tls");
    let task = tokio::spawn(async move {
        let mut io = fixture.imap(false).await;
        while let Some((tag, c)) = command(&mut io).await {
            if c.starts_with("LIST ") {
                line(&mut io, "* LIST () \"/\" \"ordinary\"").await;
            } else if c == "STATUS \"ordinary\" (MESSAGES)" {
            }
            // deliberately omit count
            else {
                panic!("Unexpected operation on unconfirmed mailbox {c}");
            }
            line(&mut io, &format!("{tag} OK done")).await;
        }
    });
    let err = call(
        &account,
        &creds(),
        "folder",
        &json!(["delete", "ordinary", null, null]),
    )
    .await
    .unwrap_err();
    assert!(err.contains("empty"));
    task.await.unwrap();
}

#[tokio::test]
async fn store_and_expunge_are_limited_to_the_selected_uid() {
    for delete in [false, true] {
        let fixture = Fixture::new().await;
        let account = fixture.account("tls");
        let task = tokio::spawn(async move {
            let mut io = fixture.imap(false).await;
            let mut commands = Vec::new();
            let mut expunged = false;
            while let Some((tag, c)) = command(&mut io).await {
                if c.starts_with("LIST ") {
                    line(&mut io, LIST).await;
                } else if c == "CAPABILITY" {
                    line(&mut io, "* CAPABILITY IMAP4rev1 MOVE UIDPLUS").await;
                } else if c == "SELECT \"INBOX\"" {
                    selected(&mut io, 71, 2).await;
                } else if c == "UID SEARCH UID 42" {
                    line(&mut io, if expunged { "* SEARCH" } else { "* SEARCH 42" }).await;
                } else if c == "UID FETCH 42 (UID FLAGS)" {
                    line(&mut io, "* 1 FETCH (UID 42 FLAGS (\\Flagged))").await;
                } else if c.starts_with("UID STORE 42 ") {
                    commands.push(c);
                } else if c == "UID EXPUNGE 42" {
                    commands.push(c);
                    expunged = true;
                } else {
                    panic!("Unexpected command {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
            commands
        });
        let mid = json!(["fixture", "INBOX", 71, 42]).to_string();
        let data = if delete {
            json!([{}, [mid], null])
        } else {
            json!([{(&mid):{"keywords":{"$flagged":true}}},[],null])
        };
        let result = call(&account, &creds(), "update", &data).await.unwrap();
        assert_eq!(result, json!({"updated":[mid],"failures":[]}));
        let sent = task.await.unwrap();
        if delete {
            assert_eq!(
                sent,
                ["UID STORE 42 +FLAGS.SILENT (\\Deleted)", "UID EXPUNGE 42"]
            );
        } else {
            assert_eq!(sent, ["UID STORE 42 +FLAGS.SILENT (\\Flagged)"]);
        }
    }
}

#[tokio::test]
async fn text_attachment_download_preserves_source_charset() {
    let fixture = Fixture::new().await;
    let account = fixture.account("tls");
    let task = tokio::spawn(async move {
        let mut io = fixture.imap(false).await;
        while let Some((tag, c)) = command(&mut io).await {
            if c.starts_with("EXAMINE ") {
                selected(&mut io, 71, 1).await;
            } else if c.starts_with("UID FETCH 42 ") {
                let mime = concat!(
                    "From: sender@example.test\r\nSubject: text attachment\r\nContent-Type: multipart/mixed; boundary=example\r\n\r\n",
                    "--example\r\nContent-Type: text/plain\r\n\r\nMessage\r\n--example\r\n",
                    "Content-Type: text/plain; charset=iso-8859-1\r\nContent-Disposition: attachment; filename=test.txt\r\n",
                    "Content-Transfer-Encoding: quoted-printable\r\n\r\nGr=FC=DFe\r\n--example--\r\n"
                );
                line(
                    &mut io,
                    &format!(
                        "* 1 FETCH (UID 42 FLAGS () RFC822.SIZE {} BODY[]<0> {{{}}}\r\n{mime})",
                        mime.len(),
                        mime.len()
                    ),
                )
                .await;
            } else {
                panic!("Unexpected command {c}");
            }
            line(&mut io, &format!("{tag} OK done")).await;
        }
    });
    let mid = json!(["fixture", "INBOX", 71, 42]).to_string();
    let result = call(
        &account,
        &creds(),
        "download",
        &json!([{"blobId":json!([mid,2]).to_string()}]),
    )
    .await
    .unwrap();
    assert_eq!(result, STANDARD.encode(b"Gr\xfc\xdfe"));
    task.await.unwrap();
}

#[path = "provider/grouping.rs"]
mod grouping;
