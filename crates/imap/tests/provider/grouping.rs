use super::*;

#[tokio::test]
async fn gmail_label_locations_have_one_reader_row_and_independent_mutation_locators() {
    const THREAD: &str = "18446744073709551614";
    const FIRST: &str = "18446744073709551612";
    const SECOND: &str = "18446744073709551613";
    let fixture = Fixture::new().await;
    let account = fixture.account("tls");
    let task = tokio::spawn(async move {
        let mut downloads = Vec::new();
        for pass in 0..4 {
            let mut io = fixture.imap(false).await;
            let mut inbox = false;
            while let Some((tag, c)) = command(&mut io).await {
                if c == "CAPABILITY" {
                    line(&mut io, "* CAPABILITY IMAP4rev1 X-GM-EXT-1").await;
                } else if c.starts_with("LIST ") {
                    line(
                        &mut io,
                        "* LIST () \"/\" \"INBOX\"\r\n* LIST (\\All) \"/\" \"All Mail\"",
                    )
                    .await;
                } else if c.starts_with("EXAMINE ") {
                    inbox = c == "EXAMINE \"INBOX\"";
                    selected(
                        &mut io,
                        if inbox { 71 } else { 80 },
                        if inbox { 2 } else { 1 },
                    )
                    .await;
                } else if c == "UID SEARCH UNDELETED"
                    || c == format!("UID SEARCH UNDELETED X-GM-THRID {THREAD}")
                {
                    line(
                        &mut io,
                        if inbox {
                            "* SEARCH 42 43"
                        } else {
                            "* SEARCH 10"
                        },
                    )
                    .await;
                } else if let Some(args) = c.strip_prefix("UID FETCH ") {
                    let (set, attrs) = args.split_once(' ').unwrap();
                    for uid in set.split(',').map(|s| s.parse::<u32>().unwrap()) {
                        assert!(if inbox {
                            [42, 43].contains(&uid)
                        } else {
                            uid == 10
                        });
                        let email = if uid == 43 { SECOND } else { FIRST };
                        if attrs.contains("X-GM-THRID") {
                            assert!(attrs.contains("X-GM-MSGID"));
                            if uid == 42 && pass > 0 {
                                // A later FETCH omitted the optional attributes for this label.
                                line(&mut io, &format!("* 1 FETCH (UID {uid})")).await;
                                continue;
                            }
                            if uid == 10 {
                                // The message ID alone links this copy to the Gmail thread.
                                line(
                                    &mut io,
                                    &format!("* 1 FETCH (UID {uid} X-GM-MSGID {email})"),
                                )
                                .await;
                                continue;
                            }
                            line(
                                &mut io,
                                &format!(
                                    "* 1 FETCH (X-GM-THRID {THREAD} UID {uid} X-GM-MSGID {email})"
                                ),
                            )
                            .await;
                            continue;
                        }
                        let body = attrs.contains("BODY.PEEK[]");
                        if body {
                            downloads.push((pass, uid));
                            if pass == 3 && uid == 10 {
                                continue;
                            }
                        }
                        let subject = if uid == 43 {
                            "Reply with no ancestry"
                        } else {
                            "Labelled message"
                        };
                        let hdr = format!("Subject: {subject}\r\nFrom: test@example.test\r\n\r\n");
                        let raw = format!("{hdr}{subject}");
                        let payload = if body {
                            format!("BODY[]<0> {{{}}}\r\n{raw}", raw.len())
                        } else {
                            assert!(attrs.contains("BODY.PEEK[HEADER]"));
                            format!(
                                "BODY[HEADER] {{{}}}\r\n{hdr} BODY[TEXT]<0> {{{}}}\r\n{subject}",
                                hdr.len(),
                                subject.len()
                            )
                        };
                        let flags = if uid == 42 { "\\Flagged" } else { "\\Seen" };
                        line(
                            &mut io,
                            &format!(
                                "* 1 FETCH (UID {uid} FLAGS ({flags}) RFC822.SIZE {} {payload})",
                                raw.len()
                            ),
                        )
                        .await;
                    }
                } else {
                    panic!("Unexpected Gmail command {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
        }
        downloads
    });
    let query = json!([{"view":"all"},0,50]);
    let page = call(&account, &creds(), "query", &query).await.unwrap();
    let summary = &page["items"][0];
    let thread = json!(["fixture", "gmail-thread", THREAD]).to_string();
    assert_eq!(page["total"], 1);
    assert_eq!(page["indexing"]["indexed"], 3);
    assert_eq!(summary["id"], thread);
    assert_eq!(summary["unread"], true);
    assert_eq!(summary["starred"], true);
    assert_eq!(summary["count"], 2);
    assert_eq!(summary["messages"].as_array().unwrap().len(), 2);
    assert_eq!(
        inlark_imap::cached_query(&account, &query)
            .unwrap()
            .unwrap()["items"],
        page["items"]
    );
    let metadata = call(
        &account,
        &creds(),
        "conversationMetadata",
        &json!([[thread, thread]]),
    )
    .await
    .unwrap();
    let rows = metadata.as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (path, validity, uid) in [("INBOX", 71, 42), ("All Mail", 80, 10), ("INBOX", 71, 43)] {
        assert!(rows.iter().any(|m| m["id"]
            == json!(["fixture", path, validity, uid]).to_string()
            && m["mailboxIds"][path] == true
            && m["threadId"] == thread));
    }
    for pass in [2, 3] {
        let reader = call(&account, &creds(), "conversation", &json!([thread]))
            .await
            .unwrap();
        let rows = reader.as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|m| m["text"].is_string() && m["threadId"] == thread)
        );
        if pass == 2 {
            assert_eq!(
                rows.iter().map(|m| &m["id"]).collect::<Vec<_>>(),
                summary["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| &m["id"])
                    .collect::<Vec<_>>()
            );
        } else {
            assert!(rows.iter().all(|m| m["mailboxIds"]["INBOX"] == true));
        }
    }
    assert_eq!(
        task.await.unwrap(),
        [(2, 10), (2, 43), (3, 10), (3, 42), (3, 43)]
    );
}

#[tokio::test]
async fn earlier_thread_handle_still_opens_every_member_after_a_late_bridge() {
    let fixture = Fixture::new().await;
    let account = fixture.account("tls");
    let server = tokio::spawn(async move {
        for pass in 0..4 {
            let count = if pass == 0 { 2 } else { 3 };
            let mut io = fixture.imap(false).await;
            while let Some((tag, c)) = command(&mut io).await {
                if c == "CAPABILITY" {
                    line(&mut io, "* CAPABILITY IMAP4rev1").await;
                } else if c.starts_with("LIST ") {
                    line(&mut io, "* LIST () \"/\" \"INBOX\"").await;
                } else if c == "EXAMINE \"INBOX\"" {
                    selected(&mut io, 97, count).await;
                } else if c == "UID SEARCH UNDELETED" || c == "UID SEARCH UNDELETED UNSEEN" {
                    line(
                        &mut io,
                        if pass == 0 {
                            "* SEARCH 1 2"
                        } else {
                            "* SEARCH 1 2 3"
                        },
                    )
                    .await;
                } else if c.starts_with("UID SEARCH ") {
                    // Simulate delayed header-search visibility.
                    line(&mut io, "* SEARCH").await;
                } else if c.starts_with("FETCH 1:3 ") {
                    // The existing indexed locations suffice even without this fallback.
                } else if let Some(args) = c.strip_prefix("UID FETCH ") {
                    let (set, attrs) = args.split_once(' ').unwrap();
                    for uid in set.split(',').map(|s| s.parse::<u32>().unwrap()) {
                        let references = if uid == 3 {
                            "References: <1@x> <2@x>\r\n"
                        } else {
                            ""
                        };
                        let hdr = format!(
                            "Subject: Message {uid}\r\nMessage-ID: <{uid}@x>\r\n{references}\r\n"
                        );
                        let raw = format!("{hdr}hello");
                        let payload = if attrs.contains("BODY.PEEK[]") {
                            format!("BODY[]<0> {{{}}}\r\n{raw}", raw.len())
                        } else {
                            assert!(attrs.contains("BODY.PEEK[HEADER]"));
                            format!(
                                "BODY[HEADER] {{{}}}\r\n{hdr} BODY[TEXT]<0> {{5}}\r\nhello",
                                hdr.len()
                            )
                        };
                        line(
                            &mut io,
                            &format!(
                                "* {uid} FETCH (UID {uid} FLAGS () RFC822.SIZE {} {payload})",
                                raw.len()
                            ),
                        )
                        .await;
                    }
                } else {
                    panic!("Unexpected generic IMAP command {c}");
                }
                line(&mut io, &format!("{tag} OK done")).await;
            }
        }
    });
    let query = json!([{"view":"inbox"},0,50]);
    let first = call(&account, &creds(), "query", &query).await.unwrap();
    assert_eq!(first["total"], 2);
    let joined = call(&account, &creds(), "query", &query).await.unwrap();
    assert_eq!(joined["total"], 1);
    let canonical = &joined["items"][0]["id"];
    let former = &first["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| &r["id"] != canonical)
        .unwrap()["id"];
    let reader = call(&account, &creds(), "conversation", &json!([former]))
        .await
        .unwrap();
    assert_eq!(reader.as_array().unwrap().len(), 3);
    assert!(
        reader
            .as_array()
            .unwrap()
            .iter()
            .all(|m| &m["threadId"] == former && m["text"] == "hello")
    );
    let metadata = call(
        &account,
        &creds(),
        "conversationMetadata",
        &json!([[former, canonical]]),
    )
    .await
    .unwrap();
    assert_eq!(metadata.as_array().unwrap().len(), 3);
    assert!(
        metadata
            .as_array()
            .unwrap()
            .iter()
            .all(|m| &m["threadId"] == canonical)
    );
    server.await.unwrap();
}
