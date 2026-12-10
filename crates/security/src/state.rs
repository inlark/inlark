use std::collections::{BTreeMap, BTreeSet};

use crate::{address, pgp};
use anyhow::{Context, Result, ensure};
use sequoia_openpgp::Cert;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::ZeroizeOnDrop;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub account_id: String,
    pub identity_id: String,
    pub email: String,
    pub fingerprint: String,
    pub enabled: bool,
    pub prefer: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactKey {
    pub email: String,
    pub fingerprint: String,
    pub sources: BTreeSet<String>,
    pub public_key: String,
    pub accepted: bool,
    pub confirmed: bool,
    pub retired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup: Option<String>,
}

impl ContactKey {
    pub fn cert(&self) -> Result<Cert> {
        pgp::parse(self.public_key.as_bytes())
    }
    pub fn problem(&self) -> Option<&'static str> {
        self.cert()
            .map_or(Some("unusable"), |c| pgp::problem(&c, &self.email))
    }
    pub fn summary(&self) -> Value {
        let mut v = json!(self);
        let problem = self.problem();
        v["usable"] = json!(problem.is_none());
        if let Some(reason) = problem {
            v["problem"] = json!(reason);
        }
        v
    }
}

#[derive(Serialize, Deserialize, ZeroizeOnDrop)]
pub struct Private {
    pub(crate) armor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revocation: Option<String>,
    #[zeroize(skip)]
    pub(crate) accounts: BTreeSet<String>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Peer {
    pub last_seen: i64,
    pub advertised: i64,
    pub gossip: i64,
    pub mutual: bool,
    pub fingerprint: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    pub identities: Vec<Identity>,
    pub keys: Vec<ContactKey>,
    pub(crate) secrets: BTreeMap<String, Private>,
    #[serde(default)]
    pub(crate) imported_vaults: BTreeSet<String>,
    pub peers: BTreeMap<String, Peer>,
    pub refreshed: BTreeMap<String, i64>,
    #[serde(skip)]
    pub dirty: bool,
}

impl State {
    pub fn identity(&self, account: &str, id: &str) -> Option<&Identity> {
        self.identities
            .iter()
            .find(|i| i.account_id == account && i.identity_id == id)
    }
    pub fn own(&self, account: &str, id: &str, email: &str) -> Result<Identity> {
        let own = self
            .identity(account, id)
            .context("Set up encryption for this identity.")?;
        ensure!(
            own.email == address(email)?,
            "The identity email differs from its encryption key."
        );
        Ok(own.clone())
    }
    pub fn summaries(&self, email: Option<&str>) -> Vec<Value> {
        self.keys
            .iter()
            .filter(|k| email.is_none_or(|e| k.email == e))
            .map(ContactKey::summary)
            .collect()
    }
    pub fn key(&self, email: &str, fp: &str) -> Result<&ContactKey> {
        self.keys
            .iter()
            .find(|k| k.email == email && k.fingerprint == fp)
            .context("Key not found for this address.")
    }
    pub fn private(&self, fp: &str) -> Result<Cert> {
        pgp::parse(
            self.secrets
                .get(fp)
                .context("Private key unavailable.")?
                .armor
                .as_bytes(),
        )
    }
    pub fn secrets_for(&self, account: &str) -> Result<Vec<Cert>> {
        self.secrets
            .values()
            .filter(|s| s.accounts.contains(account))
            .map(|s| pgp::parse(s.armor.as_bytes()))
            .collect()
    }
    pub fn candidate(&mut self, cert: Cert, email: &str, source: &str) -> Result<&mut ContactKey> {
        let fp = pgp::fingerprint(&cert);
        ensure!(
            pgp::historical_email(&cert, email) || self.key(email, &fp).is_ok(),
            "The key has no valid user ID for this address."
        );
        let cert = cert.strip_secret_key_material();
        self.dirty = true;
        if let Some(pos) = self
            .keys
            .iter()
            .position(|k| k.email == email && k.fingerprint == fp)
        {
            let key = &mut self.keys[pos];
            let merged = key.cert()?.merge_public(cert)?;
            key.public_key = pgp::public_armor(&merged)?;
            key.sources.insert(source.into());
            return Ok(key);
        }
        let k = ContactKey {
            email: email.into(),
            fingerprint: fp,
            sources: BTreeSet::from([source.into()]),
            public_key: pgp::public_armor(&cert)?,
            accepted: false,
            confirmed: false,
            retired: false,
            backup: None,
        };
        self.keys.push(k);
        Ok(self.keys.last_mut().expect("inserted key"))
    }
    pub fn install(
        &mut self,
        account: &str,
        id: &str,
        email: &str,
        cert: Cert,
        historical: bool,
        prefer: Option<bool>,
    ) -> Result<()> {
        let fp = pgp::fingerprint(&cert);
        let current = self.identity(account, id).cloned();
        if !historical {
            ensure!(
                pgp::problem(&cert, email).is_none(),
                "This private key is expired, revoked or unusable."
            );
            pgp::signer(&cert)?;
            ensure!(
                cert.keys()
                    .unencrypted_secret()
                    .with_policy(&sequoia_openpgp::policy::StandardPolicy::new(), None)
                    .supported()
                    .alive()
                    .revoked(false)
                    .for_transport_encryption()
                    .next()
                    .is_some(),
                "The private encryption subkey is missing."
            );
        }
        let k = self.candidate(
            cert.clone(),
            email,
            if historical { "import" } else { "own" },
        )?;
        k.backup.get_or_insert_with(|| "needed".into());
        if historical && !k.accepted {
            k.retired = true;
        }
        let secret = self.secrets.entry(fp.clone()).or_insert_with(|| Private {
            armor: String::new(),
            revocation: None,
            accounts: Default::default(),
        });
        let secret_cert = if secret.armor.is_empty() {
            cert
        } else {
            pgp::parse(secret.armor.as_bytes())?.merge_public_and_secret(cert)?
        };
        use zeroize::Zeroize;
        secret.armor.zeroize();
        secret.armor = pgp::secret_armor(&secret_cert)?;
        secret.accounts.insert(account.into());
        if !historical {
            self.accept(email, &fp, true)?;
            self.identities
                .retain(|i| i.account_id != account || i.identity_id != id);
            self.identities.push(Identity {
                account_id: account.into(),
                identity_id: id.into(),
                email: email.into(),
                fingerprint: fp,
                enabled: current.as_ref().is_none_or(|i| i.enabled),
                prefer: prefer.unwrap_or_else(|| current.is_some_and(|i| i.prefer)),
            });
        }
        self.dirty = true;
        Ok(())
    }
    pub fn accept(&mut self, email: &str, fp: &str, confirmed: bool) -> Result<()> {
        ensure!(
            self.key(email, fp)?.problem().is_none(),
            "This key cannot be used for encryption."
        );
        for k in self.keys.iter_mut().filter(|k| k.email == email) {
            k.accepted = k.fingerprint == fp;
            k.retired = !k.accepted;
            k.confirmed = k.accepted && confirmed;
        }
        self.dirty = true;
        Ok(())
    }
    pub fn backup_status(&mut self, fp: &str, status: &str) -> Result<()> {
        ensure!(self.secrets.contains_key(fp), "Private key unavailable.");
        for k in self.keys.iter_mut().filter(|k| k.fingerprint == fp) {
            k.backup = Some(status.into());
        }
        self.dirty = true;
        Ok(())
    }
    pub fn revoke(&mut self, fp: &str) -> Result<()> {
        let cert = self.private(fp)?;
        let revoked =
            if let Some(record) = self.secrets.get(fp).and_then(|s| s.revocation.as_deref()) {
                pgp::apply_revocation(cert.clone(), record).or_else(|_| pgp::revoke(cert))?
            } else {
                pgp::revoke(cert)?
            };
        for key in self.keys.iter_mut().filter(|k| k.fingerprint == fp) {
            key.public_key = pgp::public_armor(
                &key.cert()?
                    .merge_public(revoked.clone().strip_secret_key_material())?,
            )?;
            key.confirmed = false;
        }
        let record = self
            .secrets
            .get_mut(fp)
            .context("Private key unavailable.")?;
        use zeroize::Zeroize;
        record.armor.zeroize();
        record.armor = pgp::secret_armor(&revoked)?;
        for own in self.identities.iter_mut().filter(|i| i.fingerprint == fp) {
            own.enabled = false;
            own.prefer = false;
        }
        self.dirty = true;
        Ok(())
    }
    pub fn recipient(&mut self, email: &str, own: &Identity) -> Result<Value> {
        let keys: Vec<_> = self
            .keys
            .iter()
            .filter(|k| k.email == email && !k.retired)
            .collect();
        let usable: Vec<_> = keys
            .iter()
            .copied()
            .filter(|k| k.problem().is_none())
            .collect();
        let accepted = keys.iter().copied().find(|k| k.accepted);
        let (status, chosen) = if let Some(key) = accepted {
            (
                if usable.iter().any(|k| k.fingerprint != key.fingerprint) {
                    "changed"
                } else {
                    key.problem().unwrap_or("ready")
                },
                Some(key),
            )
        } else if usable.len() > 1 {
            ("conflict", None)
        } else if let Some(key) = usable.first() {
            ("ready", Some(*key))
        } else {
            (
                keys.first().and_then(|k| k.problem()).unwrap_or("missing"),
                None,
            )
        };
        let mut value = json!({"email":email,"status":status,"confirmed":false,"prefers":false});
        if let Some(k) = chosen {
            let fp = k.fingerprint.clone();
            let prefers = if email == own.email {
                own.prefer
            } else {
                self.peers.get(email).is_some_and(|p| {
                    p.mutual && p.fingerprint == fp && p.last_seen - p.advertised <= 35 * 86400
                })
            };
            value["fingerprint"] = json!(fp);
            value["confirmed"] = json!(k.confirmed);
            value["prefers"] = json!(prefers);
            if accepted.is_none() {
                let k = self
                    .keys
                    .iter_mut()
                    .find(|k| k.email == email && k.fingerprint == fp)
                    .expect("selected key");
                k.accepted = true;
                self.dirty = true;
            }
        }
        Ok(value)
    }
}
