mod autoconfig;
mod network;

use serde::Serialize;
use serde_json::{Value, json};
use std::{cmp::Reverse, future::Future, net::Ipv6Addr, time::Duration};
use tokio::time::{Instant, timeout_at};
use url::{Host, Url};

use network::Network;

const MAX_BYTES: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);
const INVALID_EMAIL: &str = "Enter a valid email address.";
const JMAP_PATH: &str = "/.well-known/jmap";

/// Return likely JMAP or IMAP settings for the address. Discovery requests only use its domain.
/// Run inside a Tokio runtime with time and network I/O enabled.
pub async fn discover(email: &str) -> Result<Value, String> {
    let address = Address::parse(email)?;
    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    if address.ip_literal {
        return Ok(address.result(Vec::new()));
    }

    let network = Network::new();
    let context = Context {
        transport: &network,
        deadline,
        request_timeout: REQUEST_TIMEOUT,
    };
    Ok(address.result(context.discover(&address).await))
}

struct Address<'a> {
    email: &'a str,
    domain: String,
    ip_literal: bool,
}

impl<'a> Address<'a> {
    fn parse(email: &'a str) -> Result<Self, String> {
        let email = email.trim();
        let (local, domain) = email.rsplit_once('@').ok_or(INVALID_EMAIL)?;
        let raw_domain = normalize_host(domain);
        if local.is_empty()
            || local.contains(char::is_whitespace)
            || raw_domain.is_empty()
            || email.encode_utf16().count() > 320
        {
            return Err(INVALID_EMAIL.into());
        }

        // Bracketed and dotted IP literals have no domain records to consult.
        let labels = raw_domain.split('.');
        if raw_domain.starts_with('[')
            || (labels.clone().count() == 4
                && labels.into_iter().all(|label| {
                    !label.is_empty()
                        && label.len() <= 3
                        && label.bytes().all(|b| b.is_ascii_digit())
                }))
        {
            return Ok(Self {
                email,
                domain: raw_domain,
                ip_literal: true,
            });
        }
        if raw_domain.contains(['/', '?', '#', '@', ':', '\\', '%'])
            || raw_domain.contains(char::is_whitespace)
        {
            return Err(INVALID_EMAIL.into());
        }

        // The URL host parser applies IDNA and also recognizes alternate IPv4 spellings.
        let (domain, ip_literal) = match Host::parse(&raw_domain) {
            Ok(Host::Domain(domain)) if is_dns_name(&domain) => (domain, false),
            Ok(Host::Ipv4(ip)) => (ip.to_string(), true),
            _ => return Err(INVALID_EMAIL.into()),
        };
        Ok(Self {
            email,
            domain,
            ip_literal,
        })
    }

    fn result(&self, candidates: Vec<Candidate>) -> Value {
        json!({ "email": self.email, "domain": self.domain, "candidates": candidates })
    }
}

fn normalize_host(host: &str) -> String {
    let host = host.trim();
    host.strip_suffix('.').unwrap_or(host).to_lowercase()
}

fn is_dns_name(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Security {
    Tls,
    StartTls,
}

#[derive(PartialEq, Eq, Serialize)]
struct Server {
    host: String,
    port: u16,
    security: Security,
    username: String,
}

impl Server {
    fn new(host: impl Into<String>, port: u16, security: Security, username: &str) -> Self {
        Self {
            host: host.into(),
            port,
            security,
            username: username.into(),
        }
    }

    fn valid(&self) -> bool {
        let dns_host = self.host.strip_suffix('.').unwrap_or(&self.host);
        let ip_host = self
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&self.host);
        self.host.len() <= 253
            && (is_dns_name(dns_host) || ip_host.parse::<Ipv6Addr>().is_ok())
            && self.port > 0
            && !self.username.is_empty()
            && self.username.encode_utf16().count() <= 320
    }
}

#[derive(Serialize)]
#[serde(tag = "protocol", rename_all = "lowercase")]
enum Candidate {
    Jmap {
        source: Source,
        #[serde(rename = "serverUrl")]
        server_url: String,
        username: String,
    },
    Imap {
        source: Source,
        incoming: Server,
        outgoing: Server,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
    },
}

impl Candidate {
    fn jmap(source: Source, server_url: String, username: &str) -> Self {
        Self::Jmap {
            source,
            server_url,
            username: username.into(),
        }
    }

    fn same_settings(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Jmap {
                    server_url,
                    username,
                    ..
                },
                Self::Jmap {
                    server_url: other_url,
                    username: other_user,
                    ..
                },
            ) => server_url == other_url && username == other_user,
            (
                Self::Imap {
                    incoming, outgoing, ..
                },
                Self::Imap {
                    incoming: other_in,
                    outgoing: other_out,
                    ..
                },
            ) => incoming == other_in && outgoing == other_out,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Source {
    JmapSrv,
    JmapWellKnown,
    Autoconfig,
    ImapSrv,
    Directory,
    Mx,
    Cname,
}

#[cfg_attr(test, derive(Clone))]
struct SrvRecord {
    name: String,
    port: u16,
    priority: u16,
    weight: u16,
}

#[cfg_attr(test, derive(Clone))]
struct MxRecord {
    exchange: String,
    priority: u16,
}

#[cfg_attr(test, derive(Clone))]
struct Response {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

trait Transport {
    async fn resolve_srv(&self, name: &str) -> Vec<SrvRecord>;
    async fn resolve_mx(&self, name: &str) -> Vec<MxRecord>;
    async fn resolve_cname(&self, name: &str) -> Vec<String>;
    async fn get(&self, url: &Url) -> Option<Response>;
}

struct Context<'a, T> {
    transport: &'a T,
    deadline: Instant,
    request_timeout: Duration,
}

impl<T: Transport> Context<'_, T> {
    async fn discover(&self, address: &Address<'_>) -> Vec<Candidate> {
        let Address { email, domain, .. } = address;
        // The sources run concurrently. This order controls preference and deduplication.
        let published = async {
            let autoconfig_url = format!("https://autoconfig.{domain}/mail/config-v1.1.xml");
            let well_known_url =
                format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml");
            let (jmap_srv, jmap_https, autoconfig, well_known, imap_srv) = tokio::join!(
                self.jmap_srv(domain, email),
                self.jmap_well_known(domain, email),
                self.autoconfig(&autoconfig_url, Source::Autoconfig, email),
                self.autoconfig(&well_known_url, Source::Autoconfig, email),
                self.imap_srv(domain, email),
            );
            let mut candidates = Vec::<Candidate>::new();
            for candidate in [jmap_srv, jmap_https, autoconfig, well_known, imap_srv]
                .into_iter()
                .flatten()
            {
                if !candidates
                    .iter()
                    .any(|existing| existing.same_settings(&candidate))
                {
                    candidates.push(candidate);
                }
            }
            (!candidates.is_empty()).then_some(candidates)
        };
        let known = async {
            self.known_provider(domain, email)
                .await
                .map(|candidate| vec![candidate])
        };
        if let Some(candidates) = prefer(published, known).await {
            return candidates;
        }

        // The directory learns the domain. Ask it only after the domain and provider lookups.
        self.autoconfig(
            &format!("https://autoconfig.thunderbird.net/v1.1/{domain}"),
            Source::Directory,
            email,
        )
        .await
        .into_iter()
        .collect()
    }

    async fn request<R>(&self, future: impl Future<Output = R>) -> Option<R> {
        let now = Instant::now();
        if now >= self.deadline {
            return None;
        }
        timeout_at(self.deadline.min(now + self.request_timeout), future)
            .await
            .ok()
    }

    async fn srv(&self, service: &str, domain: &str) -> Option<SrvRecord> {
        let name = format!("_{service}._tcp.{domain}");
        self.request(self.transport.resolve_srv(&name))
            .await?
            .into_iter()
            .filter_map(|mut record| {
                record.name = normalize_host(&record.name);
                // A "." target indicates an unavailable service (RFC 2782).
                (record.port > 0 && is_dns_name(&record.name)).then_some(record)
            })
            .min_by_key(|record| (record.priority, Reverse(record.weight)))
    }

    async fn fetch_following(&self, start: &str) -> Option<(Url, Response)> {
        let mut url = Url::parse(start).ok()?;
        for hop in 0..=MAX_REDIRECTS {
            if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
                return None;
            }
            url.set_fragment(None);
            let response = self.request(self.transport.get(&url)).await??;
            if response.body.len() > MAX_BYTES {
                return None;
            }
            let redirect = matches!(response.status, 301 | 302 | 303 | 307 | 308);
            let Some(location) = response
                .location
                .as_deref()
                .filter(|location| redirect && !location.is_empty())
            else {
                return Some((url, response));
            };
            if hop == MAX_REDIRECTS {
                return None;
            }
            url = url.join(location).ok()?;
        }
        None
    }

    async fn jmap_srv(&self, domain: &str, email: &str) -> Option<Candidate> {
        let record = self.srv("jmap", domain).await?;
        let mut url = format!("https://{}", record.name);
        if record.port != 443 {
            url.push(':');
            url.push_str(&record.port.to_string());
        }
        Some(Candidate::jmap(Source::JmapSrv, url, email))
    }

    async fn jmap_well_known(&self, domain: &str, email: &str) -> Option<Candidate> {
        let (url, response) = self
            .fetch_following(&format!("https://{domain}{JMAP_PATH}"))
            .await?;
        let evidence =
            response.status == 401 || (response.status == 200 && has_capabilities(&response.body));
        if !evidence {
            return None;
        }
        // The app authenticates to the configured origin. Use the final URL after redirects.
        let server_url = if url.path() == JMAP_PATH {
            url.origin().ascii_serialization()
        } else {
            url.into()
        };
        (server_url.encode_utf16().count() <= 2048)
            .then(|| Candidate::jmap(Source::JmapWellKnown, server_url, email))
    }

    async fn autoconfig(&self, url: &str, source: Source, email: &str) -> Option<Candidate> {
        let (_, response) = self.fetch_following(url).await?;
        if response.status != 200 {
            return None;
        }
        let config = autoconfig::parse(&String::from_utf8_lossy(&response.body), email)?;
        Some(Candidate::Imap {
            source,
            incoming: config.incoming,
            outgoing: config.outgoing,
            provider: config.provider,
        })
    }

    async fn imap_srv(&self, domain: &str, email: &str) -> Option<Candidate> {
        let lookup = |service, security| async move {
            let record = self.srv(service, domain).await?;
            let server = Server::new(record.name, record.port, security, email);
            server.valid().then_some(server)
        };
        let (imaps, imap, submissions, submission) = tokio::join!(
            lookup("imaps", Security::Tls),
            lookup("imap", Security::StartTls),
            lookup("submissions", Security::Tls),
            lookup("submission", Security::StartTls),
        );
        // RFC 8314 prefers implicit TLS. Both directions must be available.
        Some(Candidate::Imap {
            source: Source::ImapSrv,
            incoming: imaps.or(imap)?,
            outgoing: submissions.or(submission)?,
            provider: None,
        })
    }

    async fn known_provider(&self, domain: &str, email: &str) -> Option<Candidate> {
        let mx = async {
            let preferred = self
                .request(self.transport.resolve_mx(domain))
                .await?
                .into_iter()
                .filter_map(|mut record| {
                    record.exchange = normalize_host(&record.exchange);
                    // A "." exchange indicates the domain accepts no mail (RFC 7505).
                    is_dns_name(&record.exchange).then_some(record)
                })
                .min_by_key(|record| record.priority)?;
            Provider::from_mx(&preferred.exchange)
                .map(|provider| provider.candidate(email, Source::Mx))
        };
        let cname = async {
            let name = format!("autodiscover.{domain}");
            let pointers = self.request(self.transport.resolve_cname(&name)).await?;
            pointers
                .iter()
                .any(|host| {
                    matches!(
                        normalize_host(host).as_str(),
                        "autodiscover.outlook.com" | "autodiscover-s.outlook.com"
                    )
                })
                .then(|| Provider::MicrosoftWork.candidate(email, Source::Cname))
        };
        prefer(mx, cname).await
    }
}

/// Both sources can make progress together. Even when the fallback finishes first, the preferred
/// source keeps its priority.
async fn prefer<T>(
    preferred: impl Future<Output = Option<T>>,
    fallback: impl Future<Output = Option<T>>,
) -> Option<T> {
    tokio::pin!(preferred, fallback);
    tokio::select! {
        biased;
        result = &mut fallback => preferred.await.or(result),
        result = &mut preferred => match result {
            Some(_) => result,
            None => fallback.await,
        },
    }
}

fn has_capabilities(body: &[u8]) -> bool {
    // The HTTP adapter in desktop decodes UTF-8 and strips a leading BOM.
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str::<Value>(text).is_ok_and(|session| {
        session
            .get("capabilities")
            .is_some_and(|capabilities| capabilities.is_object() || capabilities.is_array())
    })
}

// Keep the recognized hosts and candidate settings in sync with core's google.ts and microsoft.ts.
enum Provider {
    Google,
    MicrosoftPersonal,
    MicrosoftWork,
}

impl Provider {
    fn from_mx(host: &str) -> Option<Self> {
        if host == "google.com"
            || host.ends_with(".google.com")
            || host == "googlemail.com"
            || host.ends_with(".googlemail.com")
        {
            Some(Self::Google)
        } else if host.ends_with(".olc.protection.outlook.com") {
            Some(Self::MicrosoftPersonal)
        } else if host.ends_with(".protection.outlook.com") || host.ends_with(".mx.microsoft") {
            Some(Self::MicrosoftWork)
        } else {
            None
        }
    }

    fn candidate(self, email: &str, source: Source) -> Candidate {
        let (provider, incoming, outgoing) = match self {
            Self::Google => (
                if is_gmail_address(email) {
                    "Gmail"
                } else {
                    "Google Workspace"
                },
                "imap.gmail.com",
                Server::new("smtp.gmail.com", 465, Security::Tls, email),
            ),
            Self::MicrosoftPersonal => (
                "Outlook.com",
                "outlook.office365.com",
                Server::new("smtp-mail.outlook.com", 587, Security::StartTls, email),
            ),
            Self::MicrosoftWork => (
                "Microsoft 365",
                "outlook.office365.com",
                Server::new("smtp.office365.com", 587, Security::StartTls, email),
            ),
        };
        Candidate::Imap {
            source,
            provider: Some(provider.into()),
            incoming: Server::new(incoming, 993, Security::Tls, email),
            outgoing,
        }
    }
}

fn is_gmail_address(email: &str) -> bool {
    email.rsplit_once('@').is_some_and(|(_, domain)| {
        let domain = domain.strip_suffix('.').unwrap_or(domain);
        domain.eq_ignore_ascii_case("gmail.com") || domain.eq_ignore_ascii_case("googlemail.com")
    })
}

#[cfg(test)]
mod tests;
