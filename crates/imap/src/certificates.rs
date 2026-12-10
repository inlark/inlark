//! A saved exception trusts exactly one leaf public certificate until its expiry.
//! TLS handshake signatures are always verified, including on certificate review probes.
use crate::MailResult;
use base64::{Engine, engine::general_purpose::STANDARD};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, OnceLock};
use x509_parser::prelude::{FromDer, GeneralName, X509Certificate, X509Name};

#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
pub fn fingerprint(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}
fn leaf_problem(der: &[u8], now: u64) -> Result<Option<&'static str>, Error> {
    let (tail, x) = X509Certificate::from_der(der)
        .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
    if !tail.is_empty() {
        return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
    }
    if !x
        .extended_key_usage()
        .is_ok_and(|e| e.is_none_or(|e| e.value.server_auth || e.value.any))
        || !x
            .key_usage()
            .is_ok_and(|e| e.is_none_or(|e| e.value.digital_signature()))
    {
        return Err(Error::InvalidCertificate(CertificateError::InvalidPurpose));
    }
    let now = now as i64;
    Ok(if now < x.validity().not_before.timestamp() {
        Some("notYetValid")
    } else if now > x.validity().not_after.timestamp() {
        Some("expired")
    } else {
        None
    })
}
pub fn valid_pin(expected: &CertificateDer, actual: Option<&[u8]>) -> MailResult<()> {
    if Some(expected.as_ref()) != actual {
        return Err("The server certificate has changed.".into());
    }
    match leaf_problem(expected.as_ref(), UnixTime::now().as_secs()) {
        Ok(None) => Ok(()),
        _ => Err("The saved certificate is outside its validity period or invalid.".into()),
    }
}

pub type Review = Arc<Mutex<Option<Value>>>;
fn label(name: &X509Name) -> String {
    name.iter_common_name()
        .chain(name.iter_organization())
        .filter_map(|s| s.as_str().ok())
        .next()
        .map(str::to_owned)
        .unwrap_or_else(|| name.to_string())
}
fn details(der: &[u8], problem: &str) -> Option<Value> {
    let (_, cert) = X509Certificate::from_der(der).ok()?;
    let mut names = Vec::new();
    if let Some(san) = cert.subject_alternative_name().ok().flatten() {
        for n in &san.value.general_names {
            match n {
                GeneralName::DNSName(name) => names.push(name.to_string()),
                GeneralName::IPAddress(ip) => {
                    if let Ok(bytes) = <[u8; 4]>::try_from(*ip) {
                        names.push(std::net::Ipv4Addr::from(bytes).to_string())
                    } else if let Ok(bytes) = <[u8; 16]>::try_from(*ip) {
                        names.push(std::net::Ipv6Addr::from(bytes).to_string());
                    }
                }
                _ => (),
            }
        }
    }
    let body = STANDARD.encode(der);
    let lines = body
        .as_bytes()
        .chunks(64)
        .map(|s| std::str::from_utf8(s).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let date = |n| chrono::DateTime::from_timestamp(n, 0).map(|d| d.to_rfc3339());
    Some(
        json!({"problem":problem,"sha256":fingerprint(der),"pem":format!("-----BEGIN CERTIFICATE-----\n{lines}\n-----END CERTIFICATE-----\n"),
        "subject":label(cert.subject()),"issuer":label(cert.issuer()),"names":names,"validFrom":date(cert.validity().not_before.timestamp())?,"validTo":date(cert.validity().not_after.timestamp())?}),
    )
}
#[derive(Debug)]
struct Verifier {
    standard: Arc<WebPkiServerVerifier>,
    pin: Option<CertificateDer<'static>>,
    review: Option<Review>,
}
impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let result = self
            .standard
            .verify_server_cert(end, intermediates, server, ocsp, now);
        let problem = if let Some(date) = leaf_problem(end, now.as_secs())? {
            date
        } else {
            let refusal = match &result {
                Ok(_)
                    if self
                        .pin
                        .as_ref()
                        .is_some_and(|pin| pin.as_ref() != end.as_ref()) =>
                {
                    "changed"
                }
                Ok(_) => return result,
                Err(Error::InvalidCertificate(CertificateError::UnknownIssuer)) => {
                    if X509Certificate::from_der(end)
                        .ok()
                        .is_some_and(|(_, x)| x.subject() == x.issuer())
                    {
                        "selfSigned"
                    } else {
                        "unknownIssuer"
                    }
                }
                // Some self-hosted servers use their own self-issued CA certificate as the
                // leaf. Permit review of that exact server-auth leaf, never trust it as a CA.
                Err(Error::InvalidCertificate(CertificateError::Other(err)))
                    if err.0.downcast_ref::<webpki::Error>()
                        == Some(&webpki::Error::CaUsedAsEndEntity)
                        && X509Certificate::from_der(end)
                            .ok()
                            .is_some_and(|(_, x)| x.subject() == x.issuer()) =>
                {
                    "selfSigned"
                }
                Err(Error::InvalidCertificate(
                    CertificateError::NotValidForName
                    | CertificateError::NotValidForNameContext { .. },
                )) => "otherName",
                _ => return result,
            };
            match &self.pin {
                Some(pin) if pin.as_ref() == end.as_ref() => {
                    return Ok(ServerCertVerified::assertion());
                }
                Some(_) => "changed",
                None => refusal,
            }
        };
        if let Some(review) = &self.review
            && let Ok(mut slot) = review.lock()
        {
            *slot = details(end, problem);
        }
        Err(Error::InvalidCertificate(
            CertificateError::ApplicationVerificationFailure,
        ))
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.standard.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.standard.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.standard.supported_verify_schemes()
    }
}
pub fn config(
    pin: Option<&CertificateDer<'static>>,
    review: Option<Review>,
) -> MailResult<ClientConfig> {
    static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
    let roots = ROOTS.get_or_init(|| {
        let mut r = RootCertStore::empty();
        r.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Arc::new(r)
    });
    let provider = provider();
    let standard = WebPkiServerVerifier::builder_with_provider(roots.clone(), provider.clone())
        .build()
        .map_err(|_| "No trusted certificate authorities available.")?;
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| "TLS setup failed.")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Verifier {
            standard,
            pin: pin.cloned(),
            review,
        }))
        .with_no_client_auth())
}
