use std::{
    collections::BTreeMap,
    io::Read,
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use crate::{MAX_KEY, address, pgp, state::State};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, Utc};
use hickory_resolver::{
    TokioResolver,
    proto::{ProtoErrorKind, op::ResponseCode},
};
use mail_parser::{Message, MimeHeaders};
use reqwest::{Url, blocking::Client, redirect::Policy};
use sequoia_openpgp::{Cert, cert::CertParser, parse::Parse, serialize::SerializeInto};
use serde_json::Value;
use sha1::{Digest, Sha1};

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !(a == 0
                || a == 10
                || a == 127
                || a >= 224
                || (a == 169 && b == 254)
                || (a == 172 && (16..32).contains(&b))
                || (a == 192 && [0, 168].contains(&b))
                || (a == 198 && ([18, 19].contains(&b) || (b == 51 && c == 100)))
                || (a == 203 && b == 0 && c == 113)
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 88 && c == 99))
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            s[0] >> 13 == 1
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
                && s[0] != 0x3fff
        }
    }
}

async fn resolve(resolver: &TokioResolver, host: &str) -> Result<Vec<SocketAddr>> {
    let lookup = tokio::time::timeout(
        Duration::from_secs(8),
        resolver.lookup_ip(format!("{host}.")),
    )
    .await?;
    match lookup {
        Ok(ips) => {
            let ips: Vec<_> = ips.iter().collect();
            ensure!(
                ips.iter().all(|ip| public(*ip)),
                "WKD directory resolved to a private or reserved address."
            );
            Ok(ips.into_iter().map(|ip| SocketAddr::new(ip, 443)).collect())
        }
        Err(e)
            if matches!(
                e.proto().map(|p| p.kind()),
                Some(ProtoErrorKind::NoRecordsFound {
                    response_code: ResponseCode::NXDomain | ResponseCode::NoError,
                    ..
                })
            ) =>
        {
            Ok(Vec::new())
        }
        Err(_) => bail!("Key discovery DNS lookup failed. Refresh to try again."),
    }
}

fn hash_local(local: &str) -> String {
    const ALPHABET: &[u8] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let mut buffer = 0u32;
    let mut bits = 0;
    let mut hash = String::new();
    for b in Sha1::digest(local.as_bytes()) {
        buffer = (buffer << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            hash.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    hash
}

fn fetch(email: &str) -> Result<Vec<Cert>> {
    let (local, domain) = email.split_once('@').context("Invalid address.")?;
    // URL canonicalization also converts Unicode hostnames to IDNA.
    let domain_url = Url::parse(&format!("https://{domain}/"))?;
    let domain = domain_url
        .domain()
        .context("WKD needs a public mail domain.")?;
    ensure!(
        domain.contains('.')
            && domain.split('.').all(|l| !l.is_empty()
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "Invalid WKD domain."
    );
    let advanced = format!("openpgpkey.{domain}");
    let (host, ips, path) = tokio::runtime::Handle::current().block_on(async {
        let resolver = TokioResolver::builder_tokio()?.build();
        let ips = resolve(&resolver, &advanced).await?;
        if ips.is_empty() {
            Ok::<_, anyhow::Error>((
                domain.to_owned(),
                resolve(&resolver, domain).await?,
                "/.well-known/openpgpkey/hu/".to_owned(),
            ))
        } else {
            Ok((
                advanced.clone(),
                ips,
                format!("/.well-known/openpgpkey/{domain}/hu/"),
            ))
        }
    })?;
    if ips.is_empty() {
        return Ok(Vec::new());
    }
    let mut url = Url::parse(&format!("https://{host}{path}{}", hash_local(local)))?;
    url.query_pairs_mut().append_pair("l", local);
    let response = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .resolve_to_addrs(&host, &ips)
        .timeout(Duration::from_secs(10))
        .build()?
        .get(url)
        .send()
        .map_err(|_| anyhow::anyhow!("Could not reach the WKD key directory."))?;
    if matches!(response.status().as_u16(), 404 | 410) {
        return Ok(Vec::new());
    }
    ensure!(
        response.status().as_u16() == 200,
        "The WKD key directory returned an error."
    );
    let mut bytes = Vec::new();
    response.take(MAX_KEY as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_KEY,
        "The WKD response exceeds the key size limit."
    );
    let mut certs = Vec::new();
    for c in CertParser::from_bytes(&bytes)? {
        let cert = c?;
        if !cert.is_tsk() {
            certs.push(cert);
        }
    }
    Ok(certs)
}

pub fn discover(state: &mut State, email: &str, refresh: bool) -> Result<()> {
    let now = Utc::now().timestamp();
    if !refresh
        && (state.keys.iter().any(|k| k.email == email && k.accepted)
            || state.refreshed.get(email).is_some_and(|t| now - *t < 86400))
    {
        return Ok(());
    }
    for cert in fetch(email)? {
        if state.key(email, &pgp::fingerprint(&cert)).is_ok() || pgp::historical_email(&cert, email)
        {
            state.candidate(cert, email, "wkd")?;
        }
    }
    state.refreshed.insert(email.into(), now);
    state.dirty = true;
    Ok(())
}

pub fn header(email: &str, cert: Cert, prefer: bool, gossip: bool) -> Result<String> {
    use sequoia_openpgp::{Packet, policy::StandardPolicy};
    let public = cert.strip_secret_key_material();
    let policy = StandardPolicy::new();
    let validated = public.with_policy(&policy, None)?;
    let uid = validated
        .userids()
        .revoked(false)
        .find(|u| {
            u.userid()
                .email_normalized()
                .ok()
                .flatten()
                .is_some_and(|s| s.eq_ignore_ascii_case(email))
        })
        .context("No valid user ID for the Autocrypt address.")?;
    // Advertise the address binding and mail subkeys. Third-party certifications,
    // unrelated identities and photo attributes stay out of outgoing headers.
    let mut packets: Vec<Packet> = vec![validated.primary_key().key().clone().into()];
    if let Ok(sig) = validated.direct_key_signature() {
        packets.push(sig.clone().into());
    }
    packets.push(uid.userid().clone().into());
    packets.push(uid.binding_signature().clone().into());
    let mut has_encryption = validated.primary_key().for_transport_encryption();
    for k in validated
        .keys()
        .subkeys()
        .supported()
        .alive()
        .revoked(false)
    {
        let encrypt = !has_encryption && k.for_transport_encryption();
        if encrypt || k.for_signing() {
            packets.push(k.key().clone().into());
            packets.push(k.binding_signature().clone().into());
            has_encryption |= encrypt;
        }
    }
    ensure!(has_encryption, "No usable Autocrypt encryption key.");
    let encoded = B64.encode(Cert::from_packets(packets.into_iter())?.to_vec()?);
    let name = if gossip {
        "Autocrypt-Gossip"
    } else {
        "Autocrypt"
    };
    let pref = if prefer && !gossip {
        "prefer-encrypt=mutual; "
    } else {
        ""
    };
    let mut out = format!("{name}: addr={email}; {pref}keydata=");
    for (i, line) in encoded.as_bytes().chunks(72).enumerate() {
        if i > 0 {
            out.push_str("\r\n ");
        }
        out.push_str(std::str::from_utf8(line)?);
    }
    ensure!(
        out.len() < 10240,
        "This key is too large to advertise via Autocrypt."
    );
    Ok(out)
}

fn parse_header(value: &str) -> Option<(String, bool, Cert)> {
    if value.len() > 10240 {
        return None;
    }
    let mut fields = BTreeMap::new();
    let unfolded = value.trim().replace("\r\n ", " ").replace("\r\n\t", " ");
    if unfolded.contains(['\n', '\r']) {
        return None;
    }
    for field in unfolded.split(';') {
        let (name, value) = field.trim().split_once('=')?;
        let name = name.trim().to_ascii_lowercase();
        if fields.contains_key("keydata")
            || !(matches!(name.as_str(), "addr" | "prefer-encrypt" | "keydata")
                || name.starts_with('_'))
            || fields.insert(name, value.trim()).is_some()
        {
            return None;
        }
    }
    let email = address(fields.get("addr")?).ok()?;
    let raw = fields
        .get("keydata")?
        .split_ascii_whitespace()
        .collect::<String>();
    let cert = pgp::parse(&B64.decode(raw).ok()?).ok()?;
    if cert.is_tsk() {
        return None;
    }
    Some((email, fields.get("prefer-encrypt") == Some(&"mutual"), cert))
}

pub fn observe(state: &mut State, msg: &Value, mime: &Message<'_>, gossip: bool) {
    if msg["keywords"]["$junk"] == true
        || msg["keywords"]["$draft"] == true
        || mime.is_content_type("multipart", "report")
    {
        return;
    }
    let Some(from) = msg["from"]
        .as_array()
        .filter(|v| v.len() == 1)
        .and_then(|v| v[0]["email"].as_str())
        .and_then(|s| address(s).ok())
    else {
        return;
    };
    let time = |key: &str| {
        msg[key]
            .as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp())
    };
    let Some(received) = time("receivedAt") else {
        return;
    };
    let date = received
        .min(time("sentAt").unwrap_or(received))
        .min(Utc::now().timestamp());
    let header = if gossip {
        "autocrypt-gossip"
    } else {
        "autocrypt"
    };
    let values: Vec<_> = mime
        .headers_raw()
        .filter(|(k, _)| k.eq_ignore_ascii_case(header))
        .map(|(_, v)| v)
        .collect();
    if !gossip {
        let peer = state.peers.entry(from.clone()).or_default();
        if date > peer.last_seen {
            peer.last_seen = date;
            state.dirty = true;
        }
        if values.len() != 1 {
            return;
        }
    }
    for value in values {
        let Some((email, mutual, cert)) = parse_header(value) else {
            continue;
        };
        let fp = pgp::fingerprint(&cert);
        if gossip {
            let visible = ["to", "cc"]
                .iter()
                .filter_map(|f| msg[f].as_array())
                .flatten()
                .any(|a| {
                    a["email"]
                        .as_str()
                        .is_some_and(|s| email.eq_ignore_ascii_case(s))
                });
            if !visible || state.peers.get(&email).is_some_and(|p| date <= p.gossip) {
                continue;
            }
            if state.candidate(cert, &email, "gossip").is_ok() {
                state.peers.entry(email).or_default().gossip = date;
            }
        } else if from == email
            && state.peers.get(&email).is_none_or(|p| date > p.advertised)
            && state.candidate(cert, &email, "autocrypt").is_ok()
        {
            let peer = state.peers.entry(email).or_default();
            peer.advertised = date;
            peer.mutual = mutual;
            peer.fingerprint = fp;
        }
    }
}
