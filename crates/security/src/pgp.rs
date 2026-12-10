use std::io::{Read, Write};

use crate::{MAX_KEY, MAX_MESSAGE};
use anyhow::{Context, Result, bail, ensure};
use pgp::{
    Cert, KeyHandle, Packet,
    armor::Kind,
    cert::prelude::*,
    crypto::{KeyPair, Password, SessionKey},
    packet::{PKESK, SKESK, UserID},
    parse::{Parse, stream::*},
    policy::StandardPolicy,
    serialize::{SerializeInto, stream::*},
    types::{HashAlgorithm, KeyFlags, ReasonForRevocation, RevocationStatus, SymmetricAlgorithm},
};
use sequoia_openpgp as pgp;
use zeroize::Zeroizing;

pub fn fingerprint(cert: &Cert) -> String {
    cert.fingerprint().to_hex().to_ascii_lowercase()
}

pub fn parse(data: &[u8]) -> Result<Cert> {
    ensure!(data.len() <= MAX_KEY, "The key exceeds the 1 MiB limit.");
    Cert::from_bytes(data).map_err(|_| anyhow::anyhow!("Invalid OpenPGP certificate."))
}

pub fn generate(email: &str, name: &str) -> Result<Cert> {
    let uid = UserID::from_address(Some(name), None, email)?;
    let (cert, _) = CertBuilder::new()
        .set_profile(pgp::Profile::RFC4880)?
        .set_features(pgp::types::Features::empty().set_seipdv1())?
        .set_cipher_suite(CipherSuite::Cv25519)
        .add_userid(uid)
        .set_primary_key_flags(KeyFlags::empty().set_certification().set_signing())
        .add_subkey(
            KeyFlags::empty()
                .set_transport_encryption()
                .set_storage_encryption(),
            None,
            None,
        )
        .generate()?;
    Ok(cert)
}

pub fn matches(cert: &Cert, email: &str) -> bool {
    cert.userids()
        .with_policy(&StandardPolicy::new(), None)
        .revoked(false)
        .any(|uid| {
            uid.userid()
                .email_normalized()
                .ok()
                .flatten()
                .is_some_and(|s| s.eq_ignore_ascii_case(email))
        })
}

/// Check a historical UID at its binding time. This permits expired keys to
/// recover old messages while keeping unsigned UID strings out of ownership decisions.
pub fn historical_email(cert: &Cert, email: &str) -> bool {
    if matches(cert, email) {
        return true;
    }
    let policy = StandardPolicy::new();
    cert.userids()
        .filter(|uid| {
            uid.userid()
                .email_normalized()
                .ok()
                .flatten()
                .is_some_and(|s| s.eq_ignore_ascii_case(email))
        })
        .any(|uid| {
            uid.self_signatures()
                .filter_map(|s| s.signature_creation_time())
                .any(|at| {
                    cert.userids()
                        .with_policy(&policy, at)
                        .revoked(false)
                        .any(|valid| valid.userid() == uid.userid())
                })
        })
}

pub fn problem(cert: &Cert, email: &str) -> Option<&'static str> {
    let policy = StandardPolicy::new();
    if matches!(
        cert.revocation_status(&policy, None),
        RevocationStatus::Revoked(_)
    ) {
        return Some("revoked");
    }
    let Ok(valid) = cert.with_policy(&policy, None) else {
        return Some("unusable");
    };
    if valid.alive().is_err() {
        return Some("expired");
    }
    if !matches(cert, email) {
        return Some("unusable");
    }
    let keys = || {
        valid
            .keys()
            .supported()
            .revoked(false)
            .for_transport_encryption()
    };
    if keys().alive().next().is_some() {
        None
    } else if keys().next().is_some() {
        Some("expired")
    } else {
        Some("unusable")
    }
}

pub fn public_armor(cert: &Cert) -> Result<String> {
    Ok(String::from_utf8(cert.armored().to_vec()?)?)
}
pub fn secret_armor(cert: &Cert) -> Result<String> {
    ensure!(cert.is_tsk(), "A private key is required.");
    Ok(String::from_utf8(cert.as_tsk().armored().to_vec()?)?)
}

pub fn password_keys(cert: Cert, password: &str, encrypt: bool) -> Result<Cert> {
    ensure!(cert.is_tsk(), "Choose a file containing a private key.");
    let pass = Password::from(password);
    let mut packets: Vec<Packet> = Vec::new();
    for ka in cert.keys().secret() {
        let key = ka.key().clone();
        let key = if encrypt {
            key.encrypt_secret(&pass)?
        } else if key.has_unencrypted_secret() {
            continue;
        } else {
            let policy = StandardPolicy::new();
            match key {
                pgp::packet::Key::V4(k) => pgp::packet::Key::V4(
                    k.decrypt_secret_with_policy(&pass, &policy)
                        .context("Cannot unlock the imported private key.")?,
                ),
                pgp::packet::Key::V6(k) => pgp::packet::Key::V6(
                    k.decrypt_secret_with_policy(&pass, &policy)
                        .context("Cannot unlock the imported private key.")?,
                ),
                _ => bail!("Unsupported private key version."),
            }
        };
        packets.push(if ka.primary() {
            key.role_into_primary().into()
        } else {
            key.role_into_subordinate().into()
        });
    }
    Ok(cert.insert_packets(packets)?.0)
}

pub fn signer(cert: &Cert) -> Result<KeyPair> {
    cert.keys()
        .unencrypted_secret()
        .with_policy(&StandardPolicy::new(), None)
        .supported()
        .alive()
        .revoked(false)
        .for_signing()
        .next()
        .context("No usable signing key for this identity.")?
        .key()
        .clone()
        .into_keypair()
}

pub fn apply_revocation(cert: Cert, armor: &str) -> Result<Cert> {
    ensure!(
        armor.len() <= MAX_KEY,
        "The revocation certificate is too large."
    );
    let mut packets = pgp::PacketPile::from_bytes(armor)?.into_children();
    let Some(Packet::Signature(sig)) = packets.next() else {
        bail!("Invalid revocation certificate.")
    };
    ensure!(
        packets.next().is_none() && sig.typ() == pgp::types::SignatureType::KeyRevocation,
        "Invalid revocation certificate."
    );
    let cert = cert.insert_packets([sig])?.0;
    ensure!(
        matches!(
            cert.revocation_status(&StandardPolicy::new(), None),
            RevocationStatus::Revoked(_)
        ),
        "The revocation certificate does not match this key."
    );
    Ok(cert)
}

pub fn revoke(cert: Cert) -> Result<Cert> {
    let mut primary = cert
        .primary_key()
        .key()
        .clone()
        .parts_into_secret()?
        .into_keypair()?;
    let rev = cert.revoke(
        &mut primary,
        ReasonForRevocation::KeyRetired,
        b"Retired by the key owner",
    )?;
    Ok(cert.insert_packets([rev])?.0)
}

pub fn detached(content: &[u8], cert: &Cert) -> Result<String> {
    let mut out = Vec::new();
    let msg = Armorer::new(Message::new(&mut out))
        .kind(Kind::Signature)
        .build()?;
    let mut msg = Signer::new(msg, signer(cert)?)?
        .hash_algo(HashAlgorithm::SHA256)?
        .detached()
        .build()?;
    msg.write_all(content)?;
    msg.finalize()?;
    Ok(String::from_utf8(out)?)
}

pub fn encrypt(
    content: &[u8],
    certs: &[Cert],
    signing: Option<&Cert>,
    hidden: bool,
) -> Result<String> {
    let policy = StandardPolicy::new();
    let mut recipients = Vec::new();
    for cert in certs {
        let key = cert
            .keys()
            .with_policy(&policy, None)
            .supported()
            .alive()
            .revoked(false)
            .for_transport_encryption()
            .next()
            .context("No usable recipient key.")?;
        recipients.push(if hidden {
            Recipient::new(key.valid_cert().features(), None, key.key())
        } else {
            Recipient::from(key)
        });
    }
    ensure!(
        !recipients.is_empty(),
        "Encrypted mail requires a recipient key."
    );
    let mut out = Vec::new();
    let msg = Armorer::new(Message::new(&mut out)).build()?;
    let msg = Encryptor::for_recipients(msg, recipients).build()?;
    let msg = if let Some(cert) = signing {
        Signer::new(msg, signer(cert)?)?.build()?
    } else {
        msg
    };
    let mut writer = LiteralWriter::new(msg).build()?;
    writer.write_all(content)?;
    writer.finalize()?;
    Ok(String::from_utf8(out)?)
}

pub fn encrypt_transfer(content: &[u8], code: &str) -> Result<String> {
    let mut out = Vec::new();
    let msg = Armorer::new(Message::new(&mut out))
        .add_header("Passphrase-Format", "numeric9x4")
        .add_header("Passphrase-Begin", &code[..2])
        .build()?;
    let msg = Encryptor::with_passwords(msg, [Password::from(code)]).build()?;
    let mut writer = LiteralWriter::new(msg).build()?;
    writer.write_all(content)?;
    writer.finalize()?;
    Ok(String::from_utf8(out)?)
}

#[derive(Default)]
pub struct Signatures {
    pub valid: Vec<String>,
    invalid: bool,
    missing: bool,
}
impl Signatures {
    pub fn combine(&mut self, other: Self) {
        self.valid.extend(other.valid);
        self.invalid |= other.invalid;
        self.missing |= other.missing;
    }
    pub fn status(&self) -> &'static str {
        if self.invalid {
            "invalid"
        } else if self.missing {
            "unknown"
        } else if !self.valid.is_empty() {
            "valid"
        } else {
            "unsigned"
        }
    }
}

#[derive(Default)]
struct Helper<'a> {
    certs: &'a [Cert],
    secret: &'a [Cert],
    password: Option<Password>,
    require_encryption: bool,
    signatures: Signatures,
}

impl VerificationHelper for Helper<'_> {
    fn get_certs(&mut self, _: &[KeyHandle]) -> Result<Vec<Cert>> {
        Ok(self.certs.to_vec())
    }
    fn check(&mut self, structure: MessageStructure) -> Result<()> {
        let mut encrypted = false;
        for layer in structure {
            match layer {
                MessageLayer::Encryption { .. } => encrypted = true,
                MessageLayer::SignatureGroup { results } => {
                    ensure!(
                        !self.require_encryption || encrypted,
                        "Unexpected signature outside the encrypted content."
                    );
                    for result in results {
                        match result {
                            Ok(ok) => self.signatures.valid.push(fingerprint(ok.ka.cert())),
                            Err(VerificationError::MissingKey { .. }) => {
                                self.signatures.missing = true
                            }
                            Err(_) => self.signatures.invalid = true,
                        }
                    }
                }
                _ => {}
            }
        }
        ensure!(
            encrypted == self.require_encryption,
            "Unexpected OpenPGP message structure."
        );
        Ok(())
    }
}

impl DecryptionHelper for Helper<'_> {
    fn decrypt(
        &mut self,
        packets: &[PKESK],
        skesks: &[SKESK],
        algorithm: Option<SymmetricAlgorithm>,
        decrypt: &mut dyn FnMut(Option<SymmetricAlgorithm>, &SessionKey) -> bool,
    ) -> Result<Option<Cert>> {
        ensure!(
            packets.len() + skesks.len() <= 512,
            "Too many recipient packets."
        );
        if let Some(password) = &self.password {
            for packet in skesks {
                if let Ok((alg, key)) = packet.decrypt_with_policy(password, &StandardPolicy::new())
                {
                    if decrypt(alg, &key) {
                        return Ok(None);
                    }
                }
            }
        } else {
            for cert in self.secret {
                for key in cert.keys().unencrypted_secret() {
                    let mut pair = match key.key().clone().into_keypair() {
                        Ok(k) => k,
                        Err(_) => continue,
                    };
                    for packet in packets {
                        if packet
                            .recipient()
                            .is_some_and(|id| !id.aliases(key.key().key_handle()))
                        {
                            continue;
                        }
                        if let Some((alg, sk)) = packet.decrypt(&mut pair, algorithm) {
                            if decrypt(alg, &sk) {
                                return Ok(Some(cert.clone()));
                            }
                        }
                    }
                }
            }
        }
        bail!("missingKey")
    }
}

pub fn decrypt(
    input: &[u8],
    secret: &[Cert],
    public: &[Cert],
    password: Option<&str>,
) -> Result<(Zeroizing<Vec<u8>>, Signatures)> {
    let policy = StandardPolicy::new();
    let helper = Helper {
        certs: public,
        secret,
        password: password.map(Password::from),
        require_encryption: true,
        ..Default::default()
    };
    let mut reader = DecryptorBuilder::from_bytes(input)?.with_policy(&policy, None, helper)?;
    let limit = if password.is_some() {
        MAX_KEY
    } else {
        MAX_MESSAGE
    };
    let mut out = Zeroizing::new(Vec::new());
    (&mut reader).take(limit as u64 + 1).read_to_end(&mut out)?;
    ensure!(out.len() <= limit, "The decrypted message is too large.");
    Ok((out, reader.into_helper().signatures))
}

pub fn verify(content: &[u8], signature: &[u8], public: &[Cert]) -> Result<Signatures> {
    let policy = StandardPolicy::new();
    let helper = Helper {
        certs: public,
        ..Default::default()
    };
    let mut reader =
        DetachedVerifierBuilder::from_bytes(signature)?.with_policy(&policy, None, helper)?;
    reader.verify_bytes(content)?;
    let result = reader.into_helper().signatures;
    ensure!(result.status() != "unsigned", "The signature is missing.");
    Ok(result)
}

pub fn cleartext(input: &[u8], public: &[Cert]) -> Result<(Vec<u8>, Signatures)> {
    let policy = StandardPolicy::new();
    let helper = Helper {
        certs: public,
        ..Default::default()
    };
    let mut reader = VerifierBuilder::from_bytes(input)?.with_policy(&policy, None, helper)?;
    let mut out = Vec::new();
    (&mut reader)
        .take(MAX_MESSAGE as u64 + 1)
        .read_to_end(&mut out)?;
    let result = reader.into_helper().signatures;
    ensure!(
        result.status() != "unsigned" && out.len() <= MAX_MESSAGE,
        "Invalid inline signature."
    );
    Ok((out, result))
}
