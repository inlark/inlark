//! Obtain review details without entering an authenticated mail session.
use super::{MailResult, TIMEOUT, transport::TlsEndpoint};
use serde_json::Value;

pub(super) async fn inspect(account: &Value, side: &str) -> MailResult<Value> {
    if !matches!(side, "incoming" | "outgoing") {
        return Err("Unknown server for certificate review.".into());
    }
    let endpoint = TlsEndpoint::new(&account["config"][side])?;
    tokio::time::timeout(TIMEOUT, endpoint.inspect(side == "outgoing"))
        .await
        .map_err(|_| "Certificate inspection timed out.")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{call, certificates::fingerprint, transport::Endpoint};
    use rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    };
    use serde_json::json;
    use std::sync::Arc;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };
    use tokio_rustls::TlsAcceptor;

    const NEW: (&str, &str) = (
        include_str!("../../../tests/fixtures/tls/untrusted.crt"),
        include_str!("../../../tests/fixtures/tls/untrusted.key"),
    );
    const EXPIRED: (&str, &str) = (
        include_str!("../../../tests/fixtures/tls/expired.crt"),
        include_str!("../../../tests/fixtures/tls/expired.key"),
    );
    const PRIVATE_CA: (&str, &str) = (
        include_str!("../../../tests/fixtures/tls/server.crt"),
        include_str!("../../../tests/fixtures/tls/server.key"),
    );

    fn pin(pem: &str) -> Value {
        let der = CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
        json!({"pem":pem,"sha256":fingerprint(&der)})
    }

    #[derive(Copy, Clone)]
    enum AfterTls {
        Inspect,
        OfferSmtpAuth,
    }

    async fn fixture(
        side: &'static str,
        starttls: bool,
        cert: (&str, &str),
        attempts: usize,
        after_tls: AfterTls,
    ) -> (Value, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = json!({"host":"127.0.0.1","port":listener.local_addr().unwrap().port(),"username":"fixture@example.test",
            "security":if starttls {"starttls"} else {"tls"}});
        let key = PrivateKeyDer::from_pem_slice(cert.1.as_bytes()).unwrap();
        #[allow(deprecated)]
        let tls =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from_pem_slice(cert.0.as_bytes()).unwrap()],
                    key,
                )
                .unwrap();
        let listener_task = tokio::spawn(async move {
            let tls = TlsAcceptor::from(Arc::new(tls));
            for _ in 0..attempts {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut tcp = BufReader::new(tcp);
                let mut line = String::new();
                if starttls && side == "outgoing" {
                    tcp.write_all(b"220 fixture SMTP\r\n").await.unwrap();
                    tcp.read_line(&mut line).await.unwrap();
                    assert!(line.starts_with("EHLO "));
                    tcp.write_all(b"250-fixture\r\n250 STARTTLS\r\n")
                        .await
                        .unwrap();
                    line.clear();
                    tcp.read_line(&mut line).await.unwrap();
                    assert_eq!(line, "STARTTLS\r\n");
                    tcp.write_all(b"220 upgrade\r\n").await.unwrap();
                } else if starttls {
                    tcp.write_all(b"* OK fixture IMAP\r\n").await.unwrap();
                    tcp.read_line(&mut line).await.unwrap();
                    let tag = line.strip_suffix(" STARTTLS\r\n").unwrap();
                    assert!(!tag.contains(' '));
                    tcp.write_all(format!("{tag} OK upgrade\r\n").as_bytes())
                        .await
                        .unwrap();
                }
                if let Ok(stream) = tls.accept(tcp.into_inner()).await {
                    let mut stream = BufReader::new(stream);
                    if let AfterTls::OfferSmtpAuth = after_tls {
                        stream.write_all(b"220 fixture SMTP\r\n").await.unwrap();
                        line.clear();
                        stream.read_line(&mut line).await.unwrap();
                        assert!(line.starts_with("EHLO "));
                        stream
                            .write_all(b"250-fixture\r\n250 AUTH PLAIN\r\n")
                            .await
                            .unwrap();
                    }
                    let mut data = Vec::new();
                    let _ = stream.read_to_end(&mut data).await;
                    assert!(
                        data.is_empty(),
                        "unexpected application data before certificate acceptance"
                    );
                }
            }
        });
        (server, listener_task)
    }

    #[tokio::test]
    async fn connection_check_returns_both_reviewable_leaves() {
        let (imap, incoming) = fixture("incoming", true, NEW, 2, AfterTls::Inspect).await;
        let (smtp, outgoing) = fixture("outgoing", false, PRIVATE_CA, 2, AfterTls::Inspect).await;
        let account = json!({"config":{"incoming":imap,"outgoing":smtp}});
        let checked = call(
            &account,
            &json!({"password":"fixture-password"}),
            "testConnection",
            &json!([]),
        )
        .await
        .unwrap();
        for (side, expected, problem) in [
            ("incoming", NEW.0, "selfSigned"),
            ("outgoing", PRIVATE_CA.0, "unknownIssuer"),
        ] {
            assert_eq!(checked[side]["ok"], false, "{checked}");
            assert_eq!(
                checked[side]["certificate"]["problem"], problem,
                "{checked}"
            );
            assert_eq!(
                checked[side]["certificate"]["sha256"],
                pin(expected)["sha256"]
            );
        }
        incoming.await.unwrap();
        outgoing.await.unwrap();
    }

    #[tokio::test]
    async fn inspection_refuses_changed_and_expired_pins_and_accepts_only_reviewed_leaf() {
        for (side, starttls, cert, saved, problem) in [
            ("outgoing", true, NEW, Some(PRIVATE_CA.0), Some("changed")),
            ("incoming", false, EXPIRED, Some(EXPIRED.0), Some("expired")),
            ("outgoing", true, NEW, Some(NEW.0), None),
            ("incoming", false, NEW, Some(NEW.0), None),
        ] {
            let (mut server, task) = fixture(side, starttls, cert, 1, AfterTls::Inspect).await;
            server["certificate"] = saved.map(pin).unwrap_or_default();
            let account = json!({"config":{(side):server}});
            let details = call(&account, &Value::Null, "inspectCertificate", &json!([side]))
                .await
                .unwrap();
            if let Some(problem) = problem {
                assert_eq!(details["problem"], problem);
                assert_eq!(details["sha256"], pin(cert.0)["sha256"]);
            } else {
                assert!(details.is_null());
            }
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn changed_and_expired_smtp_leaves_stop_the_login_before_auth() {
        for (leaf, saved) in [(NEW, PRIVATE_CA.0), (EXPIRED, EXPIRED.0)] {
            let (mut server, task) =
                fixture("outgoing", false, leaf, 1, AfterTls::OfferSmtpAuth).await;
            server["certificate"] = pin(saved);
            let account = json!({"config":{"outgoing":server}});
            let failed = call(
                &account,
                &json!({"password":"fixture-password"}),
                "verifyOutgoing",
                &json!([]),
            )
            .await
            .unwrap_err();
            assert!(failed.to_lowercase().contains("certificate"), "{failed}");
            task.await.unwrap();
        }
    }

    #[test]
    fn oauth_credentials_require_their_provider_and_public_certificates() {
        for (ms, allowed, wrong) in [
            (true, "smtp.office365.com", "smtp.gmail.com"),
            (false, "smtp.gmail.com", "smtp.office365.com"),
        ] {
            let creds = json!({"accessToken":"fixture-token","microsoft":ms});
            let mut account = json!({"config":{"outgoing":{"host":allowed,"username":"fixture","port":465,"security":"tls"}}});
            assert!(Endpoint::new(&account, &creds, "outgoing").is_ok());
            account["config"]["outgoing"]["certificate"] = pin(NEW.0);
            assert!(Endpoint::new(&account, &creds, "outgoing").is_err());
            account["config"]["outgoing"]["certificate"] = Value::Null;
            for host in [wrong, "mail.example.test"] {
                account["config"]["outgoing"]["host"] = json!(host);
                assert!(Endpoint::new(&account, &creds, "outgoing").is_err());
            }
        }
    }
}
