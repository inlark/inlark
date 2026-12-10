use crate::{MailResult, certificates, field, plain};
use async_imap::{Authenticator, Client};
use imap_proto::{Response, Status};
use lettre::transport::smtp::{
    authentication::{Credentials, Mechanism},
    client::{AsyncSmtpConnection, TlsParameters},
    extension::ClientId,
};
use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream};

pub type Session = async_imap::Session<TlsStream<TcpStream>>;
pub const TIMEOUT: Duration = Duration::from_secs(30);

pub struct Endpoint<'a> {
    server: TlsEndpoint<'a>,
    username: &'a str,
    password: String,
    token: bool,
}

pub(super) struct TlsEndpoint<'a> {
    host: &'a str,
    port: u16,
    starttls: bool,
    pin: Option<CertificateDer<'static>>,
}

pub(crate) fn google(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "imap.gmail.com" | "smtp.gmail.com" | "imap.googlemail.com" | "smtp.googlemail.com"
    )
}
pub(crate) use inlark_microsoft::is_microsoft_mail_host as microsoft;

impl<'a> TlsEndpoint<'a> {
    pub(super) fn new(server: &'a Value) -> MailResult<Self> {
        let host = field(server, "host")?;
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Invalid server hostname.".into());
        }
        let port = server["port"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
            .ok_or("Invalid server port.")?;
        let starttls = match field(server, "security")? {
            "tls" => false,
            "starttls" => true,
            _ => return Err("Choose TLS or STARTTLS.".into()),
        };
        let pin = if server["certificate"].is_null() {
            None
        } else {
            let cert = &server["certificate"];
            let der = CertificateDer::from_pem_slice(field(cert, "pem")?.as_bytes())
                .map_err(|_| "Invalid saved certificate.")?;
            let sha256 = certificates::fingerprint(der.as_ref());
            if !sha256.eq_ignore_ascii_case(field(cert, "sha256")?) {
                return Err("Saved certificate fingerprint mismatch.".into());
            }
            Some(der)
        };
        Ok(Self {
            host,
            port,
            starttls,
            pin,
        })
    }
    async fn tls(
        &self,
        tcp: TcpStream,
        review: Option<certificates::Review>,
    ) -> MailResult<TlsStream<TcpStream>> {
        let config = certificates::config(self.pin.as_ref(), review)?;
        let name =
            ServerName::try_from(self.host.to_owned()).map_err(|_| "Invalid TLS hostname.")?;
        TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|_| "Could not verify or establish the TLS connection.".into())
    }
    async fn tcp(&self, smtp: bool) -> MailResult<TcpStream> {
        let mut tcp = TcpStream::connect((self.host, self.port))
            .await
            .map_err(|_| "Could not reach the incoming server.")?;
        if self.starttls && smtp {
            return smtp_upgrade(tcp).await;
        }
        if self.starttls {
            let mut client = Client::new(tcp);
            greeting(&mut client).await?;
            client
                .run_command_and_check_ok("STARTTLS", None)
                .await
                .map_err(|_| "The incoming server refused STARTTLS.")?;
            tcp = client.into_inner();
        }
        Ok(tcp)
    }
    pub async fn inspect(&self, smtp: bool) -> MailResult<Value> {
        let tcp = self.tcp(smtp).await?;
        let review = certificates::Review::default();
        let _ = self.tls(tcp, Some(review.clone())).await;
        Ok(review
            .lock()
            .map_err(|_| "Certificate review failed.")?
            .take()
            .unwrap_or(Value::Null))
    }
}

impl<'a> Endpoint<'a> {
    pub fn new(account: &'a Value, credentials: &Value, side: &str) -> MailResult<Self> {
        let config = &account["config"];
        let server = &config[side];
        let tls = TlsEndpoint::new(server)?;
        let host = tls.host;
        let username = field(server, "username")?;
        let token = credentials["accessToken"].is_string();
        let password = if token {
            let provider_host = if credentials["microsoft"] == true {
                microsoft(host)
            } else {
                google(host)
            };
            if !provider_host || !server["certificate"].is_null() {
                return Err("The access token cannot be used with this server.".into());
            }
            field(credentials, "accessToken")?
        } else if side == "outgoing" && config["outgoingSameCredentials"] == false {
            field(credentials, "outgoingPassword")?
        } else {
            field(credentials, "password")?
        };
        if password.is_empty() || username.is_empty() || !plain(username) || !plain(password) {
            return Err("Missing or invalid login credentials.".into());
        }
        let words: Vec<_> = password.split_whitespace().collect();
        let password = if !token
            && google(host)
            && words.len() == 4
            && words
                .iter()
                .all(|w| w.len() == 4 && w.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            words.concat()
        } else {
            password.to_owned()
        };
        Ok(Self {
            server: tls,
            username,
            password,
            token,
        })
    }
    pub async fn imap(&self) -> MailResult<Session> {
        let mut client = Client::new(self.server.tls(self.server.tcp(false).await?, None).await?);
        if !self.server.starttls {
            greeting(&mut client).await?;
        }
        let login = if self.token {
            client
                .authenticate(
                    "XOAUTH2",
                    Sasl(Some(format!(
                        "user={}\x01auth=Bearer {}\x01\x01",
                        self.username, self.password
                    ))),
                )
                .await
        } else {
            client.login(self.username, &self.password).await
        };
        login.map_err(|(err, _)| {
            if self.token
                && microsoft(self.server.host)
                && inlark_microsoft::is_microsoft_imap_disabled(&err.to_string())
            {
                "imapDisabled: Microsoft has switched off IMAP for this mailbox.".into()
            } else if google(self.server.host) {
                "Gmail refused the login. Check the app password.".into()
            } else {
                "The incoming server refused the login.".into()
            }
        })
    }
    pub async fn smtp(&self) -> MailResult<AsyncSmtpConnection> {
        let mut params = TlsParameters::builder(self.server.host.to_owned());
        if self.server.pin.is_some() {
            // Explicit pinning replaces CA/hostname validation for this endpoint only. Lettre
            // still verifies TLS handshake signatures. Check the exact leaf and lifetime before AUTH.
            params = params
                .dangerous_accept_invalid_hostnames(true)
                .dangerous_accept_invalid_certs(true);
        }
        let tls = params
            .build_rustls()
            .map_err(|_| "Could not configure outgoing TLS.")?;
        let hello = ClientId::default();
        let mut client = AsyncSmtpConnection::connect_tokio1(
            (self.server.host, self.server.port),
            Some(TIMEOUT),
            &hello,
            (!self.server.starttls).then(|| tls.clone()),
            None,
        )
        .await
        .map_err(|_| "Could not connect to the outgoing server or verify its certificate.")?;
        if self.server.starttls {
            client
                .starttls(tls, &hello)
                .await
                .map_err(|_| "Could not establish verified outgoing STARTTLS.")?;
        }
        if let Some(pin) = &self.server.pin {
            certificates::valid_pin(pin, client.peer_certificate().ok().as_deref())?;
        }
        let mechanisms = if self.token {
            &[Mechanism::Xoauth2][..]
        } else {
            &[Mechanism::Plain, Mechanism::Login][..]
        };
        let reply = client
            .auth(
                mechanisms,
                &Credentials::new(self.username.into(), self.password.clone()),
            )
            .await
            .map_err(|err| {
                if self.token
                    && microsoft(self.server.host)
                    && err.is_permanent()
                    && inlark_microsoft::is_microsoft_smtp_disabled(&err.to_string())
                {
                    "outgoingDisabled: Microsoft has switched off SMTP for this mailbox."
                } else {
                    "The outgoing server refused the login."
                }
            })?;
        if !reply.has_code(235) {
            return Err("The outgoing login was not confirmed.".into());
        }
        Ok(client)
    }
}

struct Sasl(Option<String>);
impl Authenticator for Sasl {
    type Response = String;
    fn process(&mut self, _: &[u8]) -> String {
        self.0.take().unwrap_or_default()
    }
}

async fn greeting<T>(client: &mut Client<T>) -> MailResult<()>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + std::fmt::Debug + Unpin,
{
    let reply = client
        .read_response()
        .await
        .ok()
        .flatten()
        .ok_or("Missing IMAP greeting.")?;
    match reply.parsed() {
        Response::Data {
            status: Status::Ok, ..
        } => Ok(()),
        _ => Err("Invalid IMAP greeting.".into()),
    }
}

/// Certificate inspection stops at the handshake. No credentials enter this exchange.
async fn smtp_upgrade(tcp: TcpStream) -> MailResult<TcpStream> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    async fn reply(io: &mut BufReader<TcpStream>, code: &[u8]) -> MailResult<Vec<String>> {
        let mut lines = Vec::new();
        for _ in 0..64 {
            let mut buf = Vec::new();
            (&mut *io)
                .take(2048)
                .read_until(b'\n', &mut buf)
                .await
                .map_err(|_| "Cannot read SMTP greeting.")?;
            if !buf.ends_with(b"\r\n") || buf.len() < 6 || &buf[..3] != code {
                return Err("Invalid SMTP greeting.".into());
            }
            let done = match buf[3] {
                b' ' => true,
                b'-' => false,
                _ => return Err("Invalid SMTP greeting.".into()),
            };
            lines.push(String::from_utf8_lossy(&buf[4..buf.len() - 2]).to_string());
            if done {
                return Ok(lines);
            }
        }
        Err("SMTP greeting too long.".into())
    }
    let mut io = BufReader::new(tcp);
    reply(&mut io, b"220").await?;
    io.write_all(b"EHLO localhost\r\n")
        .await
        .map_err(|_| "Cannot greet SMTP server.")?;
    if !reply(&mut io, b"250")
        .await?
        .iter()
        .any(|l| l.eq_ignore_ascii_case("STARTTLS"))
    {
        return Err("No outgoing STARTTLS.".into());
    }
    io.write_all(b"STARTTLS\r\n")
        .await
        .map_err(|_| "Cannot start outgoing TLS.")?;
    reply(&mut io, b"220").await?;
    if !io.buffer().is_empty() {
        return Err("Unexpected plaintext after STARTTLS.".into());
    }
    Ok(io.into_inner())
}
