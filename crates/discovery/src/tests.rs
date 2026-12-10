use std::{collections::BTreeMap, future::pending, sync::Mutex};

use super::*;
use tokio::time::sleep;

const EMAIL: &str = "local.private@example.com";
const JMAP: &str = "https://example.com/.well-known/jmap";
const AUTOCONFIG: &str = "https://autoconfig.example.com/mail/config-v1.1.xml";
const WELL_KNOWN: &str = "https://example.com/.well-known/autoconfig/mail/config-v1.1.xml";
const DIRECTORY: &str = "https://autoconfig.thunderbird.net/v1.1/example.com";

enum Reply<T> {
    Now(T),
    After(Duration, T),
    Hang,
}

async fn reply<T: Clone + Default>(reply: Option<&Reply<T>>) -> T {
    match reply {
        Some(Reply::Now(value)) => value.clone(),
        Some(Reply::After(delay, value)) => {
            sleep(*delay).await;
            value.clone()
        }
        Some(Reply::Hang) => pending().await,
        None => T::default(),
    }
}

#[derive(Default)]
struct Fixture {
    srv: BTreeMap<&'static str, Reply<Vec<SrvRecord>>>,
    mx: BTreeMap<&'static str, Reply<Vec<MxRecord>>>,
    cname: BTreeMap<&'static str, Reply<Vec<String>>>,
    http: BTreeMap<&'static str, Reply<Option<Response>>>,
    calls: Mutex<Vec<String>>,
}

impl Fixture {
    fn record_call(&self, address: &str) {
        self.calls.lock().unwrap().push(address.to_owned());
    }

    fn called(&self, address: &str) -> bool {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .any(|value| value == address)
    }

    async fn result(&self, email: &str) -> Value {
        self.timed_result(email, DISCOVERY_TIMEOUT, REQUEST_TIMEOUT)
            .await
    }

    async fn timed_result(
        &self,
        email: &str,
        budget: Duration,
        request_timeout: Duration,
    ) -> Value {
        let address = Address::parse(email).unwrap();
        let context = Context {
            transport: self,
            deadline: Instant::now() + budget,
            request_timeout,
        };
        address.result(context.discover(&address).await)
    }

    fn respond(&mut self, url: &'static str, status: u16, body: &str) {
        self.http
            .insert(url, Reply::Now(Some(response(status, body))));
    }

    fn redirect(&mut self, url: &'static str, status: u16, location: &str) {
        self.http.insert(
            url,
            Reply::Now(Some(Response {
                location: Some(location.to_owned()),
                ..response(status, "")
            })),
        );
    }
}

impl Transport for Fixture {
    async fn resolve_srv(&self, name: &str) -> Vec<SrvRecord> {
        self.record_call(name);
        reply(self.srv.get(name)).await
    }

    async fn resolve_mx(&self, name: &str) -> Vec<MxRecord> {
        self.record_call(name);
        reply(self.mx.get(name)).await
    }

    async fn resolve_cname(&self, name: &str) -> Vec<String> {
        self.record_call(name);
        reply(self.cname.get(name)).await
    }

    async fn get(&self, url: &Url) -> Option<Response> {
        self.record_call(url.as_str());
        reply(self.http.get(url.as_str())).await
    }
}

fn srv(name: &str, port: u16, priority: u16, weight: u16) -> SrvRecord {
    SrvRecord {
        name: name.into(),
        port,
        priority,
        weight,
    }
}

fn mx(exchange: &str, priority: u16) -> MxRecord {
    MxRecord {
        exchange: exchange.into(),
        priority,
    }
}

fn response(status: u16, body: &str) -> Response {
    Response {
        status,
        location: None,
        body: body.as_bytes().to_vec(),
    }
}

fn config(host: &str, provider: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
        <clientConfig version="1.1">
            <emailProvider id="example.com">
                <displayName>{provider}</displayName>
                <incomingServer type="imap">
                    <hostname>{host}</hostname><port>993</port><socketType>SSL</socketType>
                    <username>%EMAILLOCALPART%</username><authentication>password-encrypted</authentication>
                </incomingServer>
                <outgoingServer type="smtp">
                    <hostname>{host}</hostname><port>587</port><socketType>STARTTLS</socketType>
                    <username>%EMAILADDRESS%</username>
                </outgoingServer>
            </emailProvider>
        </clientConfig>"#,
    )
}

fn hosts(result: &Value) -> Vec<(&str, &str)> {
    result["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|candidate| {
            let endpoint = candidate["serverUrl"]
                .as_str()
                .or_else(|| candidate["incoming"]["host"].as_str())
                .unwrap();
            (candidate["source"].as_str().unwrap(), endpoint)
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn prefer_published_sources_in_order_and_deduplicate() {
    let mut fixture = Fixture::default();
    fixture.srv.insert(
        "_jmap._tcp.example.com",
        Reply::After(
            Duration::from_secs(2),
            vec![
                srv(".", 443, 0, 0),
                srv("backup.example.com", 443, 10, 100),
                srv("light.example.com", 443, 5, 1),
                srv("JMAP.EXAMPLE.NET.", 8443, 5, 50),
            ],
        ),
    );
    fixture.srv.insert(
        "_imap._tcp.example.com",
        Reply::Now(vec![srv("fallback.example.com", 143, 0, 0)]),
    );
    fixture.srv.insert(
        "_imaps._tcp.example.com",
        Reply::Now(vec![srv("imap.example.com.", 993, 0, 0)]),
    );
    fixture.srv.insert(
        "_submissions._tcp.example.com",
        Reply::Now(vec![srv(".", 0, 0, 0)]),
    );
    fixture.srv.insert(
        "_submission._tcp.example.com",
        Reply::Now(vec![srv("smtp.example.com.", 587, 0, 0)]),
    );
    fixture
        .mx
        .insert("example.com", Reply::Now(vec![mx("google.com", 1)]));
    fixture.respond(JMAP, 401, "");
    fixture.respond(
        AUTOCONFIG,
        200,
        &config("autoconfig.example.com", "First provider"),
    );
    fixture.respond(
        WELL_KNOWN,
        200,
        &config("autoconfig.example.com", "Duplicate provider"),
    );
    fixture.respond(
        DIRECTORY,
        200,
        &config("directory.example.com", "Directory provider"),
    );
    let result = fixture.result(EMAIL).await;
    assert_eq!(
        hosts(&result),
        [
            ("jmap-srv", "https://jmap.example.net:8443"),
            ("jmap-well-known", "https://example.com"),
            ("autoconfig", "autoconfig.example.com"),
            ("imap-srv", "imap.example.com"),
        ]
    );
    assert_eq!(result["candidates"][2]["provider"], "First provider");
    assert_eq!(
        result["candidates"][3],
        json!({
            "protocol": "imap",
            "source": "imap-srv",
            "incoming": { "host": "imap.example.com", "port": 993, "security": "tls", "username": EMAIL },
            "outgoing": { "host": "smtp.example.com", "port": 587, "security": "starttls", "username": EMAIL }
        })
    );
    assert!(!fixture.called(DIRECTORY));
    fixture.srv.insert(
        "_jmap._tcp.example.com",
        Reply::Now(vec![srv("example.com", 443, 0, 0)]),
    );
    let result = fixture.result(EMAIL).await;
    assert_eq!(hosts(&result)[0], ("jmap-srv", "https://example.com"));
    assert_eq!(hosts(&result).len(), 3);
}

#[tokio::test]
async fn sends_only_domain_and_falls_back_to_directory() {
    let mut fixture = Fixture::default();
    fixture.respond(
        DIRECTORY,
        200,
        &config("server.%EMAILDOMAIN%.", "Example &amp; Company"),
    );
    let address = "Local.Private@EXAMPLE.COM";
    let result = fixture.result(&format!("  {address}  ")).await;
    assert_eq!(
        result,
        json!({
            "email": address, "domain": "example.com", "candidates": [{
                "protocol": "imap", "source": "directory", "provider": "Example & Company",
                "incoming": { "host": "server.example.com", "port": 993, "security": "tls", "username": "Local.Private" },
                "outgoing": { "host": "server.example.com", "port": 587, "security": "starttls", "username": address }
            }]
        })
    );
    let mut calls = fixture.calls.lock().unwrap().clone();
    let mut expected = vec![
        JMAP,
        AUTOCONFIG,
        WELL_KNOWN,
        DIRECTORY,
        "_jmap._tcp.example.com",
        "_imap._tcp.example.com",
        "_imaps._tcp.example.com",
        "_submission._tcp.example.com",
        "_submissions._tcp.example.com",
        "example.com",
        "autodiscover.example.com",
    ];
    assert_eq!(calls.last().map(String::as_str), Some(DIRECTORY));
    calls.sort();
    expected.sort();
    assert_eq!(calls, expected);

    let fixture = Fixture::default();
    let result = fixture.result("local.private@BÜCHER.example.").await;
    assert_eq!(result["domain"], "xn--bcher-kva.example");
    assert!(fixture.called("https://xn--bcher-kva.example/.well-known/jmap"));
}

#[tokio::test]
async fn public_boundary_handles_malformed_and_ip_literal_addresses() {
    // The exported future must be usable in the native application's background tasks.
    let task = tokio::spawn(discover(" local.private@[IPv6:2001:DB8::8] "));
    assert_eq!(
        task.await.unwrap().unwrap(),
        json!({
            "email": "local.private@[IPv6:2001:DB8::8]", "domain": "[ipv6:2001:db8::8]", "candidates": []
        })
    );
    assert_eq!(
        discover("a@192.0.2.1").await.unwrap()["candidates"],
        json!([])
    );
    for invalid in [
        "no-domain",
        "@example.com",
        "a@bad host",
        "a@example.com/path",
        "a@foo%2etest",
        "a@host:443",
    ] {
        assert_eq!(discover(invalid).await, Err(INVALID_EMAIL.to_owned()));
    }
}

#[tokio::test(start_paused = true)]
async fn keeps_completed_candidates_within_deadline_and_bounds_each_request() {
    let mut fixture = Fixture::default();
    fixture.http.insert(AUTOCONFIG, Reply::Hang);
    fixture.http.insert(DIRECTORY, Reply::Hang);
    fixture.srv.insert("_jmap._tcp.example.com", Reply::Hang);
    fixture
        .cname
        .insert("autodiscover.example.com", Reply::Hang);
    fixture.mx.insert(
        "example.com",
        Reply::Now(vec![mx("aspmx.googlemail.com", 1)]),
    );
    let start = Instant::now();
    let result = fixture
        .timed_result(EMAIL, Duration::from_secs(3), Duration::from_secs(10))
        .await;
    assert_eq!(Instant::now() - start, Duration::from_secs(3));
    assert_eq!(hosts(&result), [("mx", "imap.gmail.com")]);
    assert!(!fixture.called(DIRECTORY));

    fixture.respond(JMAP, 401, "");
    let start = Instant::now();
    let result = fixture
        .timed_result(EMAIL, Duration::from_secs(3), Duration::from_secs(1))
        .await;
    assert_eq!(Instant::now() - start, Duration::from_secs(1));
    assert_eq!(hosts(&result), [("jmap-well-known", "https://example.com")]);
}

#[tokio::test]
async fn uses_the_best_mx_then_microsoft_cname() {
    let mut fixture = Fixture::default();
    fixture.cname.insert(
        "autodiscover.example.com",
        Reply::Now(vec!["AUTODISCOVER-S.OUTLOOK.COM.".into()]),
    );
    for (exchange, provider, smtp) in [
        ("aspmx.l.google.com.", "Google Workspace", "smtp.gmail.com"),
        (
            "Tenant.olc.protection.outlook.com.",
            "Outlook.com",
            "smtp-mail.outlook.com",
        ),
        (
            "Tenant.mail.protection.outlook.com.",
            "Microsoft 365",
            "smtp.office365.com",
        ),
        (
            "Tenant.o-v1.mx.microsoft.",
            "Microsoft 365",
            "smtp.office365.com",
        ),
    ] {
        fixture.mx.insert(
            "example.com",
            Reply::Now(vec![mx(".", 0), mx("mx.example.com", 10), mx(exchange, 5)]),
        );
        let result = fixture.result(EMAIL).await;
        assert_eq!(result["candidates"][0]["source"], "mx");
        assert_eq!(result["candidates"][0]["provider"], provider);
        assert_eq!(result["candidates"][0]["outgoing"]["host"], smtp);
        assert!(!fixture.called(DIRECTORY));
    }

    fixture.mx.insert(
        "example.com",
        Reply::Now(vec![mx("notgoogle.com", 1), mx("google.com", 10)]),
    );
    let result = fixture.result(EMAIL).await;
    assert_eq!(hosts(&result), [("cname", "outlook.office365.com")]);
    assert_eq!(result["candidates"][0]["provider"], "Microsoft 365");
    fixture.cname.insert(
        "autodiscover.example.com",
        Reply::Now(vec!["autodiscover.outlook.com.invalid".into()]),
    );
    assert!(hosts(&fixture.result(EMAIL).await).is_empty());

    fixture.mx.insert(
        "gmail.com",
        Reply::Now(vec![mx("gmail-smtp-in.l.google.com", 1)]),
    );
    let result = fixture.result("local.private@gmail.com").await;
    assert_eq!(result["candidates"][0]["provider"], "Gmail");
}

#[tokio::test]
async fn jmap_requires_evidence_and_checks_every_redirect() {
    let mut fixture = Fixture::default();
    for (status, body) in [
        (403, ""),
        (200, "<html/>"),
        (200, r#"{"capabilities":null}"#),
    ] {
        fixture.respond(JMAP, status, body);
        assert!(hosts(&fixture.result(EMAIL).await).is_empty());
    }
    fixture.redirect(JMAP, 301, "https://jmap.example.net/.well-known/jmap");
    fixture.respond("https://jmap.example.net/.well-known/jmap", 401, "");
    assert_eq!(
        hosts(&fixture.result(EMAIL).await),
        [("jmap-well-known", "https://jmap.example.net")]
    );

    fixture.redirect(JMAP, 302, "/one");
    fixture.redirect("https://example.com/one", 303, "two");
    fixture.redirect(
        "https://example.com/two",
        307,
        "https://jmap.example.net/session#ignore",
    );
    fixture.respond(
        "https://jmap.example.net/session",
        200,
        r#"{"capabilities":{}}"#,
    );
    assert_eq!(
        hosts(&fixture.result(EMAIL).await),
        [("jmap-well-known", "https://jmap.example.net/session")]
    );
    for target in [
        "https://too-many.example/",
        "http://insecure.example/",
        "https://credential@example.net/",
    ] {
        fixture.redirect("https://jmap.example.net/session", 308, target);
        assert!(hosts(&fixture.result(EMAIL).await).is_empty());
        assert!(!fixture.called(target));
    }
    for target in [
        "http://insecure.example/",
        "https://credential@example.net/",
    ] {
        fixture.redirect(JMAP, 301, target);
        assert!(hosts(&fixture.result(EMAIL).await).is_empty());
        assert!(!fixture.called(target));
    }
}

#[tokio::test]
async fn rejects_oversized_and_incomplete_sources() {
    let mut fixture = Fixture::default();
    fixture.respond(JMAP, 401, &"x".repeat(MAX_BYTES + 1));
    fixture.respond(
        AUTOCONFIG,
        200,
        &config("imap.example.com", &"x".repeat(MAX_BYTES)),
    );
    fixture.srv.insert(
        "_imaps._tcp.example.com",
        Reply::Now(vec![srv("imap.example.com", 993, 0, 0)]),
    );
    assert!(hosts(&fixture.result(EMAIL).await).is_empty());
}

#[test]
fn autoconfig_validates_servers_and_decodes_safe_xml() {
    let xml = r#"<clientConfig><!-- comment --><emailProvider id='example'>
        <displayName>A &amp; B &#x4D;ail &#77; <![CDATA[<co>]]></displayName>
        <incomingServer type="imap"><hostname>imap.example.com</hostname><port>143</port><socketType>STARTTLS</socketType></incomingServer>
        <incomingServer type="pop3"><hostname>pop.example.com</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
        <incomingServer type="imap"><hostname>plain.example.com</hostname><port>143</port><socketType>plain</socketType></incomingServer>
        <incomingServer type="imap"><hostname>oauth.example.com</hostname><port>993</port><socketType>SSL</socketType><authentication>OAuth2</authentication></incomingServer>
        <incomingServer type="imap"><hostname>https://invalid.example</hostname><port>993</port><socketType>SSL</socketType></incomingServer>
        <incomingServer type="imap"><hostname>badport.example.com</hostname><port>99999</port><socketType>SSL</socketType></incomingServer>
        <incomingServer type="imap"><hostname>badport.example.com</hostname><port>+993</port><socketType>SSL</socketType></incomingServer>
        <incomingServer type="IMAP"><hostname>IMAP.%EMAILDOMAIN%.</hostname><port>993</port><socketType>ssl</socketType>
            <username>a&apos;b</username><authentication>OAuth2</authentication><authentication>secure</authentication>
        </incomingServer>
        <outgoingServer type="smtp"/>
        <outgoingServer type="smtp"><hostname>[2001:db8::8]</hostname><port>587</port><socketType>STARTTLS</socketType></outgoingServer>
    </emailProvider></clientConfig>"#;
    let config = autoconfig::parse(xml, EMAIL).unwrap();
    assert_eq!(config.provider.as_deref(), Some("A & B Mail M <co>"));
    assert_eq!(
        serde_json::to_value(config.incoming).unwrap(),
        json!({"host":"imap.example.com", "port":993, "security":"tls", "username":"a'b"})
    );
    assert_eq!(
        serde_json::to_value(config.outgoing).unwrap(),
        json!({"host":"[2001:db8::8]", "port":587, "security":"starttls", "username":EMAIL})
    );
}

#[test]
fn autoconfig_rejects_malformed_and_unbounded_xml() {
    let valid = config("server.example.com", "Example");
    let broken = [
        "<!DOCTYPE a [<!ENTITY x 'example'>]>".to_string(),
        "<?xml-stylesheet href='example'?>".to_string(),
        valid.replace("Example", "&custom;"),
        valid.replace("Example", "A & B"),
        valid.replace("Example", "&#0;"),
        valid.replace("Example", "</unmatched>"),
        valid.replace("Example", "<!-- unterminated"),
        valid.replace("version=\"1.1\"", "a=\"1\" a=\"2\""),
        valid.replace(
            "Example",
            &format!("{}{}", "<a>".repeat(32), "</a>".repeat(32)),
        ),
        valid.replace("Example", &"<a/>".repeat(4096)),
        format!("{valid}<clientConfig/>"),
        format!("{valid}trailing"),
    ];
    for entry in broken {
        let input = if entry.starts_with("<!") || entry.starts_with("<?xml-stylesheet") {
            format!("{entry}{}", valid.split_once("?>").unwrap().1)
        } else {
            entry
        };
        assert!(autoconfig::parse(&input, EMAIL).is_none());
    }
}
