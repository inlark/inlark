use std::{
    collections::{HashMap, VecDeque},
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::Path,
};

use crate::{MAX_MESSAGE, state::State};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_VAULT: usize = 256 << 20;
pub(crate) type Key = Zeroizing<[u8; 32]>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sealed {
    nonce: String,
    data: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Protection {
    Os,
    Password,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vault {
    version: u8,
    id: String,
    protection: Protection,
    salt: String,
    state: Sealed,
}

#[derive(Default)]
pub struct Session {
    key: Option<(String, Key)>,
    pub hints: HashMap<(String, String), std::time::Instant>,
    attachment_order: VecDeque<String>,
    attachment_bytes: usize,
    pub attachments: HashMap<String, (String, Zeroizing<Vec<u8>>)>,
}
impl Session {
    pub fn lock(&mut self) {
        self.key = None;
        self.attachments.clear();
        self.attachment_order.clear();
        self.attachment_bytes = 0;
        self.hints.clear();
    }
    pub fn unlocked(&self) -> bool {
        self.key.is_some()
    }
    pub fn cache_attachment(
        &mut self,
        account: &str,
        revision: &str,
        index: usize,
        data: &[u8],
    ) -> Result<String> {
        let id = format!(
            "decrypted:{:x}",
            Sha256::digest(serde_json::to_vec(&(account, revision, index))?)
        );
        if self.attachments.contains_key(&id) {
            return Ok(id);
        }
        ensure!(
            data.len() <= MAX_MESSAGE,
            "Attachment exceeds the message limit."
        );
        while self.attachment_bytes + data.len() > MAX_VAULT || self.attachments.len() >= 4096 {
            let oldest = self
                .attachment_order
                .pop_front()
                .context("Attachment cache unavailable.")?;
            if let Some((_, bytes)) = self.attachments.remove(&oldest) {
                self.attachment_bytes -= bytes.len();
            }
        }
        self.attachments
            .insert(id.clone(), (account.into(), Zeroizing::new(data.into())));
        self.attachment_bytes += data.len();
        self.attachment_order.push_back(id.clone());
        Ok(id)
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .context("Secure randomness is unavailable.")?;
    Ok(bytes)
}
pub(crate) fn derive(password: &str, salt: &[u8]) -> Result<Key> {
    ensure!(
        !password.is_empty() && password.len() <= 4096 && salt.len() == 32,
        "Enter the vault password."
    );
    let mut key = Zeroizing::new([0; 32]);
    let params = scrypt::Params::new(17, 8, 1, 32).expect("fixed scrypt parameters");
    scrypt::scrypt(password.as_bytes(), salt, &params, key.as_mut())
        .map_err(|_| anyhow::anyhow!("Could not derive the vault key."))?;
    Ok(key)
}
fn crypt(key: &Key) -> Aes256Gcm {
    Aes256Gcm::new(key.as_ref().into())
}

fn os_entry(profile: &Path, id: &str) -> Result<keyring::Entry> {
    let profile_hash = Sha256::digest(profile.as_os_str().as_encoded_bytes());
    keyring::Entry::new(
        "inlark.native.encryption",
        &format!("{profile_hash:x}.{id}"),
    )
    .context("Open your OS keyring to access this vault.")
}

impl Vault {
    pub fn mode(&self) -> &'static str {
        match self.protection {
            Protection::Os => "os",
            Protection::Password => "password",
        }
    }
    fn aad(&self, label: &str) -> Vec<u8> {
        format!(
            "inlark.native.vault/{}/{}/{}/{}/{}",
            self.version,
            self.id,
            self.mode(),
            self.salt,
            label
        )
        .into_bytes()
    }
    fn key<'a>(&self, session: &'a Session) -> Result<&'a Key> {
        session
            .key
            .as_ref()
            .filter(|(id, _)| id == &self.id)
            .map(|(_, k)| k)
            .context("Unlock the encryption vault first.")
    }
    pub fn seal(&self, session: &Session, label: &str, data: &[u8]) -> Result<Sealed> {
        let nonce = random::<12>()?;
        let encrypted = crypt(self.key(session)?)
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: data,
                    aad: &self.aad(label),
                },
            )
            .map_err(|_| anyhow::anyhow!("Could not encrypt this record."))?;
        Ok(Sealed {
            nonce: B64.encode(nonce),
            data: B64.encode(encrypted),
        })
    }
    fn open_key(
        &self,
        key: &Key,
        label: &str,
        sealed: &Sealed,
        limit: usize,
    ) -> Result<Zeroizing<Vec<u8>>> {
        ensure!(
            sealed.data.len() <= (limit + 16).div_ceil(3) * 4 && sealed.nonce.len() == 16,
            "Invalid sealed record."
        );
        let nonce: [u8; 12] = B64
            .decode(&sealed.nonce)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid vault nonce."))?;
        let cipher = B64.decode(&sealed.data)?;
        ensure!(
            cipher.len() <= limit + 16,
            "Sealed record exceeds its size limit."
        );
        let data = crypt(key)
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &cipher,
                    aad: &self.aad(label),
                },
            )
            .map_err(|_| {
                anyhow::anyhow!(
                    "Incorrect key or damaged vault record. Your files have been preserved."
                )
            })?;
        Ok(Zeroizing::new(data))
    }
    pub fn open(
        &self,
        session: &Session,
        label: &str,
        sealed: &Sealed,
    ) -> Result<Zeroizing<Vec<u8>>> {
        self.open_key(
            self.key(session)?,
            label,
            sealed,
            if label == "attachment" {
                crate::MAX_STAGE_RECORD
            } else {
                MAX_MESSAGE
            },
        )
    }
    pub fn state(&self, session: &Session) -> Result<State> {
        Ok(serde_json::from_slice(&self.open_key(
            self.key(session)?,
            "state",
            &self.state,
            MAX_VAULT,
        )?)?)
    }
    pub fn load(profile: &Path) -> Result<Option<Self>> {
        let file = match File::open(profile.join("security-v1.vault")) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            file.metadata()?.len() <= MAX_VAULT as u64,
            "The encryption vault exceeds its size limit."
        );
        let doc: Self = serde_json::from_reader(file.take(MAX_VAULT as u64 + 1))
            .context("Could not read the encryption vault. Your files have been preserved.")?;
        ensure!(
            doc.version == 1 && Uuid::parse_str(&doc.id).is_ok(),
            "Unsupported encryption vault."
        );
        Ok(Some(doc))
    }
    pub fn unlock(
        &self,
        profile: &Path,
        session: &mut Session,
        password: Option<&str>,
    ) -> Result<()> {
        if self.key(session).is_ok() {
            return Ok(());
        }
        session.lock();
        let key = match self.protection {
            Protection::Password => derive(
                password.context("Enter the vault password.")?,
                &B64.decode(&self.salt)?,
            )?,
            Protection::Os => {
                let bytes = Zeroizing::new(
                    os_entry(profile, &self.id)?
                        .get_secret()
                        .context("Restore access to the OS keyring for this vault.")?,
                );
                Zeroizing::new(
                    bytes
                        .as_slice()
                        .try_into()
                        .context("Invalid key in OS storage.")?,
                )
            }
        };
        self.open_key(&key, "state", &self.state, MAX_VAULT)?;
        session.key = Some((self.id.clone(), key));
        Ok(())
    }
    pub fn create(
        profile: &Path,
        session: &mut Session,
        password: Option<&str>,
        state: &State,
    ) -> Result<Self> {
        ensure!(
            !session.unlocked(),
            "The active vault file is missing. Restore the original vault."
        );
        let id = Uuid::new_v4().to_string();
        let salt = random::<32>()?;
        let (mode, key) = if let Some(password) = password.filter(|s| !s.is_empty()) {
            ensure!(
                password.chars().count() >= 10,
                "Use a vault password of at least 10 characters."
            );
            (Protection::Password, derive(password, &salt)?)
        } else {
            let key = Zeroizing::new(random::<32>()?);
            let entry = os_entry(profile, &id)?;
            entry.set_secret(key.as_ref()).context("Secure OS storage is unavailable. Choose a vault password of at least 10 characters.")?;
            (Protection::Os, key)
        };
        let mut vault = Self {
            version: 1,
            id: id.clone(),
            protection: mode,
            salt: B64.encode(salt),
            state: Sealed {
                nonce: String::new(),
                data: String::new(),
            },
        };
        session.key = Some((id, key));
        if let Err(e) = vault.save(profile, session, state, true) {
            session.lock();
            return Err(e);
        }
        Ok(vault)
    }
    pub fn save(
        &mut self,
        profile: &Path,
        session: &Session,
        state: &State,
        create: bool,
    ) -> Result<()> {
        let data = Zeroizing::new(serde_json::to_vec(state)?);
        self.state = self.seal(session, "state", &data)?;
        let serialized = serde_json::to_vec(self)?;
        ensure!(
            serialized.len() <= MAX_VAULT,
            "The encryption vault is full."
        );
        let mut file = NamedTempFile::new_in(profile)?;
        file.write_all(&serialized)?;
        file.as_file().sync_all()?;
        let dest = profile.join("security-v1.vault");
        if create {
            file.persist_noclobber(dest)?;
        } else {
            file.persist(dest)?;
        }
        #[cfg(unix)]
        File::open(profile)?.sync_all()?;
        Ok(())
    }
}

pub fn lock_file(profile: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(profile.join("security-v1.lock"))?;
    file.lock()
        .context("Could not lock the encryption profile.")?;
    Ok(file)
}

pub fn check_session(vault: Option<&Vault>, session: &mut Session) -> Result<()> {
    if let Some((id, _)) = &session.key {
        if !vault.is_some_and(|doc| &doc.id == id) {
            session.lock();
            bail!("The active vault was moved or replaced. Restore it and unlock again.");
        }
    }
    Ok(())
}
