use super::*;
use std::cell::{Cell, RefCell};
use std::fs;

const FILE: &str = "21829f77-7ce1-45f2-8ebf-d649c66ba76e";
const WHEN: &str = "2026-03-20T14:00:00.000Z";
const NOTE: &str = "8d05642a-961f-4f91-aade-744a58890682";
const OTHER: &str = "33ff66cb-6113-4f52-ab84-787868b7fd9b";

struct Profile {
    dir: tempfile::TempDir,
    store: Store,
}

impl Profile {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("mail")).unwrap();
        let store = Store::open(dir.path()).unwrap();
        Self { dir, store }
    }
    fn doc(&self, name: &str, version: u64, data: V) {
        fs::write(
            self.dir.path().join("mail").join(format!("{name}.json")),
            json!({"version":version,"data":data}).to_string(),
        )
        .unwrap();
    }
    fn import(&self, keys: &Keys) {
        import_with(&self.store, self.dir.path(), keys).unwrap();
    }
    fn report(&self) -> V {
        self.store.get("meta", "", REPORT).unwrap().unwrap()
    }
    fn get(&self, kind: &str, key: &str) -> V {
        self.store
            .find(kind, key)
            .unwrap()
            .map(|(_, r)| r)
            .unwrap_or(V::Null)
    }
}

#[derive(Default)]
struct Keys {
    locked: Cell<bool>,
    opened: Cell<usize>,
    saved: RefCell<BTreeMap<String, V>>,
}

impl connections::Credentials for Keys {
    fn open(&self, _: &Path, ciphertexts: &V) -> Option<V> {
        self.opened.set(self.opened.get() + 1);
        let mut result = json!({});
        for (key, value) in ciphertexts.as_object()? {
            result[key] = json!(value.as_str()?.strip_prefix("fixture:")?);
        }
        Some(result)
    }
    fn save(&self, slot: &str, secret: &V) -> bool {
        if self.locked.get() {
            return false;
        }
        self.saved.borrow_mut().insert(slot.into(), secret.clone());
        true
    }
}

fn aid(conn: &str, remote: &str) -> String {
    json!([conn, remote]).to_string()
}

fn connection(conn: &str, remote: &str) -> V {
    let email = format!("{conn}@example.test");
    let cfg = if remote == "imap" {
        let server =
            json!({"host":"mail.example.test","port":993,"security":"tls","username":email});
        json!({"protocol":"imap","email":email,"incoming":server,
            "outgoing":{"host":"mail.example.test","port":465,"security":"tls","username":email},
            "outgoingSameCredentials":false})
    } else {
        json!({"protocol":"jmap","username":email,"serverUrl":"https://jmap.example.test/"})
    };
    json!({"id":conn,"name":conn,"config":cfg,
        "accounts":[{"id":aid(conn, remote),"remoteId":remote,"connectionId":conn,"name":conn,
            "senderName":"Sender","email":email,"color":"#aaccee"}]})
}

fn draft(key: &str, owner: &str) -> V {
    json!({"id":key,"accountId":owner,"identityId":"default","to":[{"name":"Recipient","email":"recipient@example.test"}],
        "cc":[],"bcc":[],"subject":"Sample","text":"Local body","html":"<p>Local body</p>","status":"local",
        "updatedAt":WHEN,"attachments":[]})
}

#[test]
fn two_connections_settings_aliases_binary_attachment_and_retries() {
    let f = Profile::new();
    let keys = Keys::default();
    let mut imap = connection("work", "imap");
    imap["secret"] = json!("fixture:in-test");
    imap["outgoingLocalSecret"] = json!("out-test");
    imap["accounts"][0]["aliases"] =
        json!([{"id":"alias-one","email":"alias@example.test","name":"Alias"}]);
    imap["accounts"][0]["seed"] = json!("avatar");
    imap["folders"] = json!({"sent":{"path":"Sent Mail"}});
    let mut jmap = connection("personal", "personal-id");
    jmap["localSecret"] = json!("local-test-secret");
    let personal = aid("personal", "personal-id");
    let work = aid("work", "imap");
    let signature = json!([work, "alias-one"]).to_string();
    f.doc("connections", 2, json!([jmap, imap]));
    f.doc(
        "settings",
        1,
        json!({"theme":"light","remoteImages":false,"defaultAccountId":personal,
        "signatures":{signature.clone():"Regards"},"htmlSignatures":{signature.clone():true},
        "shortcuts":{"archive":[["A"]]}}),
    );
    let stage = json!({"id":FILE,"name":"original.bin","type":"application/octet-stream","size":3});
    let mut d = draft(NOTE, &work);
    d["attachments"] = json!([stage]);
    d["identityId"] = json!("alias-one");
    d["serverId"] = json!("opaque/123");
    d["serverFingerprint"] = json!("old revision");
    let e = draft(OTHER, &personal);
    f.doc("drafts", 1, json!([d, e]));
    f.doc("staging", 1, json!([stage]));
    let source = fs::read(f.dir.path().join("mail/connections.json")).unwrap();
    keys.locked.set(true);
    f.import(&keys);
    assert_eq!(f.report()["importedAccounts"], 2);
    assert_eq!(
        f.report()["credentialConnectionIds"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(f.get("account", &work)["status"], "authentication");
    assert_eq!(
        f.get("account", &work)["aliases"],
        imap["accounts"][0]["aliases"]
    );
    assert_eq!(f.get("account", &work)["seed"], "avatar");
    assert_eq!(f.get("connection", "work")["folders"], imap["folders"]);
    assert_eq!(
        f.get("meta", "settings")["signatures"][&signature],
        "Regards"
    );
    assert!(f.get("draft", NOTE).is_null());
    assert_eq!(f.get("draft", OTHER)["text"], "Local body");
    let slot = f.get("connection", "work")["legacyCredentialSlot"].clone();
    // Native edits and deletion must survive retries while independently repairing
    // both a locked credential store and a missing source attachment.
    let mut settings = f.get("meta", "settings");
    settings["theme"] = json!("system");
    f.store.put("meta", "", "settings", &settings).unwrap();
    f.store.remove("draft", &personal, OTHER).unwrap();
    fs::create_dir(f.dir.path().join("mail/attachments")).unwrap();
    fs::write(
        f.dir.path().join("mail/attachments").join(FILE),
        [0, 255, 7],
    )
    .unwrap();
    keys.locked.set(false);
    f.import(&keys);
    assert_eq!(f.get("connection", "work")["credentialId"], slot);
    assert_eq!(
        keys.saved.borrow()[slot.as_str().unwrap()],
        json!({"password":"in-test","outgoingPassword":"out-test"})
    );
    assert_eq!(keys.saved.borrow().len(), 2);
    assert_eq!(f.report()["complete"], true);
    assert_eq!(f.report()["credentialConnectionIds"], json!([]));
    assert_eq!(f.report()["importedDrafts"], 2);
    assert_eq!(f.get("stage", FILE)["data"], "AP8H");
    assert!(f.get("draft", NOTE)["serverId"].is_null());
    assert!(f.get("draft", NOTE)["serverFingerprint"].is_null());
    assert_eq!(f.get("draft", NOTE)["attachments"], json!([stage]));
    assert_eq!(f.get("meta", "settings")["theme"], "system");
    assert!(f.get("draft", OTHER).is_null());
    let opened = keys.opened.get();
    f.import(&keys);
    assert_eq!(keys.opened.get(), opened);
    assert_eq!(
        fs::read(f.dir.path().join("mail/connections.json")).unwrap(),
        source
    );
    let native_db = fs::read(f.dir.path().join("native-v1/mail.sqlite3")).unwrap();
    for secret in ["in-test", "out-test", "local-test-secret"] {
        assert!(
            !native_db
                .windows(secret.len())
                .any(|part| part == secret.as_bytes())
        );
    }
}

#[test]
fn future_documents_and_corrupt_journal_preserve_source_and_recover_independently() {
    let f = Profile::new();
    let keys = Keys::default();
    let owner = aid("old", "r");
    let mut c = connection("old", "r");
    c["serverUrl"] = c["config"]["serverUrl"].clone();
    c["username"] = c["config"]["username"].clone();
    c.as_object_mut().unwrap().remove("config");
    f.doc("connections", 1, json!([c]));
    f.doc("drafts", 1, json!([draft(NOTE, &owner)]));
    f.doc("settings", 42, json!({"remoteImages":true,"theme":"light"}));
    let broken = f.dir.path().join("mail/submissions.json");
    fs::write(&broken, b"{").unwrap();
    f.import(&keys);
    assert_eq!(f.report()["complete"], false);
    assert!(
        f.report()["warnings"]
            .to_string()
            .contains("submissions.json")
    );
    assert!(f.report()["warnings"].to_string().contains("settings.json"));
    assert!(f.get("draft", NOTE).is_null());
    assert!(f.get("meta", "settings").is_null());
    assert_eq!(f.get("account", &owner)["protocol"], "jmap");
    assert_eq!(fs::read(&broken).unwrap(), b"{");
    f.doc(
        "submissions",
        1,
        json!([{"draftId":NOTE,"accountId":owner,"state":"submitting","at":WHEN}]),
    );
    f.doc("settings", 1, json!({"theme":"dark","remoteImages":false}));
    f.import(&keys);
    assert_eq!(f.get("journal", NOTE)["state"], "uncertain");
    assert!(f.get("journal", NOTE)["outgoing"].is_null());
    assert_eq!(f.get("draft", NOTE)["status"], "uncertain");
    assert_eq!(f.report()["complete"], true);
    assert_eq!(f.get("meta", "settings")["remoteImages"], false);
}

#[test]
fn recovery_never_imports_editable_protected_stubs_or_requeues_an_old_send() {
    let f = Profile::new();
    let owner = aid("one", "imap");
    f.doc("connections", 2, json!([connection("one", "imap")]));
    let mut protected = draft("vault-draft", &owner);
    protected["encryption"] = json!("encrypt");
    protected["html"] = json!("private fixture text");
    let mut uncertain = draft("missing-proof", &owner);
    uncertain["status"] = json!("sending");
    let mut drafts = vec![protected, uncertain];
    let mut journals = Vec::new();
    for state in [
        "preparing",
        "held",
        "submitting",
        "uncertain",
        "partial",
        "sent",
        "rejected",
    ] {
        drafts.push(draft(state, &owner));
        journals
            .push(json!({"draftId":state,"accountId":owner,"state":state,"at":WHEN,"sendAt":WHEN}));
    }
    f.doc("drafts", 1, json!(drafts));
    f.doc("submissions", 1, json!(journals));
    f.import(&Keys::default());
    for state in ["preparing", "held"] {
        assert_eq!(f.get("journal", state)["state"], "unsent");
    }
    for key in ["submitting", "uncertain", "missing-proof"] {
        assert_eq!(f.get("journal", key)["state"], "uncertain");
    }
    assert!(f.get("journal", "held")["sendAt"].is_null());
    assert!(f.get("draft", "sent").is_null());
    assert_eq!(f.get("journal", "sent")["state"], "sent");
    assert_eq!(f.get("journal", "partial")["state"], "partial");
    assert_eq!(f.get("draft", "vault-draft")["legacyLocked"], true);
    assert_eq!(f.get("draft", "vault-draft")["text"], "");
    assert!(f.report()["warnings"].to_string().contains("vault-draft"));
    let bytes = fs::read(f.dir.path().join("native-v1/mail.sqlite3")).unwrap();
    assert!(!bytes.windows(20).any(|s| s == b"private fixture text"));
}

#[test]
fn invalid_v2_or_future_connections_never_steal_an_existing_account() {
    let f = Profile::new();
    let keys = Keys::default();
    let mut wrong = connection("one", "imap");
    wrong["accounts"][0]["id"] = json!(aid("two", "imap"));
    let data = json!([wrong, connection("two", "imap")]);
    f.doc("connections", 99, data.clone());
    f.import(&keys);
    assert!(f.store.list("account", None).unwrap().is_empty());
    assert_eq!(f.report()["complete"], false);
    f.doc("connections", 2, data);
    f.import(&keys);
    assert_eq!(f.store.list("account", None).unwrap().len(), 1);
    assert_eq!(f.get("account", &aid("two", "imap"))["name"], "two");
    assert!(f.report()["warnings"].to_string().contains("Connection 1"));
    assert_eq!(keys.opened.get(), 0);
}

#[cfg(unix)]
#[test]
fn staged_attachment_symlinks_and_relative_paths_are_rejected() {
    use std::os::unix::fs::symlink;
    let f = Profile::new();
    let mail = f.dir.path().join("mail");
    fs::create_dir(mail.join("attachments")).unwrap();
    fs::write(f.dir.path().join("external"), b"fixture").unwrap();
    symlink(
        f.dir.path().join("external"),
        mail.join("attachments").join(FILE),
    )
    .unwrap();
    let source = Source::new(f.dir.path());
    assert!(source.attachment(FILE, 7).is_err());
    assert!(source.attachment("../../external", 7).is_err());
}

#[test]
fn public_first_launch_and_restart_leave_uncertain_delivery_inert() {
    // No remembered credentials. Opening and listing drafts/submissions needs
    // neither the machine's OS keyring nor a running mailbox server.
    let f = Profile::new();
    let owner = aid("session", "imap");
    f.doc("connections", 2, json!([connection("session", "imap")]));
    let d = draft(NOTE, &owner);
    f.doc("drafts", 1, json!([d]));
    f.doc(
        "submissions",
        1,
        json!([{"draftId":NOTE,"accountId":owner,"state":"submitting","at":WHEN}]),
    );
    let Profile { dir, store } = f;
    drop(store);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // The full service dispatch includes several async provider futures.
    let worker = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            for _ in 0..2 {
                let service = crate::MailService::open(dir.path().to_owned()).unwrap();
                rt.block_on(async {
                    let drafts = service.call("drafts", json!([])).await.unwrap();
                    assert_eq!(drafts[0]["status"], "uncertain");
                    assert_eq!(drafts[0]["text"], "Local body");
                    assert_eq!(
                        service.call("heldSends", json!([])).await.unwrap(),
                        json!([])
                    );
                    assert_eq!(
                        service.call("submissions", json!([])).await.unwrap()[0]["state"],
                        "uncertain"
                    );
                    assert_eq!(
                        service.call("send", json!([d])).await.unwrap()["status"],
                        "uncertain"
                    );
                    assert!(service.call("sendNow", json!([NOTE])).await.is_err());
                });
            }
        })
        .unwrap();
    worker.join().unwrap();
}

#[test]
fn microsoft_refresh_tokens_stay_bound_to_microsoft_and_repair_wins() {
    let f = Profile::new();
    let mut m = connection("outlook", "imap");
    m["config"]["outgoingSameCredentials"] = json!(true);
    m["config"]["incoming"]["host"] = json!("outlook.office365.com");
    m["config"]["outgoing"]["host"] = json!("smtp.office365.com");
    m["microsoft"] = json!({"secret":"fixture:ms-token","graph":true,"personal":false});
    let mut manual = connection("manual", "remote-id");
    manual["localSecret"] = json!("obsolete-secret");
    f.doc("connections", 2, json!([manual, m]));
    let keys = Keys::default();
    keys.locked.set(true);
    f.import(&keys);
    // Replacing a login (including switching it to session-only) creates a native
    // connection record without a migration reservation.
    let mut repaired = f.get("connection", "manual");
    repaired
        .as_object_mut()
        .unwrap()
        .remove("legacyCredentialSlot");
    repaired.as_object_mut().unwrap().remove("legacyNeedsLogin");
    repaired["remember"] = json!(false);
    f.store.put("connection", "", "manual", &repaired).unwrap();
    keys.locked.set(false);
    f.import(&keys);
    assert_eq!(f.report()["credentialConnectionIds"], json!([]));
    let m = f.get("connection", "outlook");
    assert_eq!(m["graph"], true);
    assert_eq!(m["personal"], false);
    assert_eq!(
        keys.saved.borrow()[m["credentialId"].as_str().unwrap()],
        json!({"refreshToken":"ms-token"})
    );
    assert_eq!(keys.saved.borrow().len(), 1);
    assert_eq!(f.get("connection", "manual"), repaired);
}

#[test]
fn password_vault_survives_deferred_unlock_and_restores_native_sealed_rows() {
    // Fixture generated with the Electron vault.ts AES-GCM AAD and scrypt parameters.
    // Includes a draft plus attachment and metadata records, all synthetic.
    let f = Profile::new();
    let owner = aid("vault", "imap");
    f.doc("connections", 2, json!([connection("vault", "imap")]));
    let mut stub = draft(NOTE, &owner);
    stub["encryption"] = json!("encrypt");
    stub["status"] = json!("synced");
    stub["serverId"] = json!("old-server-draft");
    let vault = include_bytes!("fixtures/password-vault.json");
    fs::write(f.dir.path().join("mail/encryption-vault.json"), vault).unwrap();
    f.doc("drafts", 1, json!([stub]));
    f.doc(
        "staging",
        1,
        json!([{"id":FILE,"name":"Protected attachment","size":4,
        "type":"application/octet-stream","blobId":format!("vault:{FILE}")}]),
    );
    f.import(&Keys::default());
    assert_eq!(f.get("draft", NOTE)["legacyLocked"], true);
    assert_eq!(f.get("draft", NOTE)["subject"], "");
    assert!(f.report()["warnings"].to_string().contains("Unlock"));
    let Profile { dir, store } = f;
    drop(store);
    // Source data can be archived between the import and unlocking.
    fs::rename(dir.path().join("mail"), dir.path().join("preserved-mail")).unwrap();
    let worker = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let service = crate::MailService::open(dir.path().to_owned()).unwrap();
            rt.block_on(async {
                let status = service.call("encryptionStatus", json!([])).await.unwrap();
                assert_eq!(status["legacyProtection"], "password");
                assert!(service.call("saveDraft", json!([stub])).await.is_err());
                assert!(
                    service
                        .call("unlockEncryption", json!(["wrong fixture password"]))
                        .await
                        .is_err()
                );
                assert_eq!(
                    service.call("drafts", json!([])).await.unwrap()[0]["legacyLocked"],
                    true
                );
                service
                    .call("unlockEncryption", json!(["Synthetic vault fixture"]))
                    .await
                    .unwrap();
                let recovered = service.call("drafts", json!([])).await.unwrap();
                assert_eq!(recovered[0]["text"], "Synthetic sealed body");
                assert_eq!(recovered[0]["attachments"][0]["name"], "private sample.bin");
                assert!(recovered[0]["serverId"].is_null());
            });
            drop(service);
            let store = Store::open(dir.path()).unwrap();
            assert!(!has_pending_vault(&store).unwrap());
            assert_eq!(
                store.get("meta", "", REPORT).unwrap().unwrap()["importedDrafts"],
                1
            );
            assert!(store.get("legacyVault", "", "snapshot").unwrap().is_none());
            let sealed = store.get("stage", &owner, FILE).unwrap().unwrap();
            let stage = rt
                .block_on(inlark_security::call(
                    &store.dir,
                    "openAttachment",
                    &json!([sealed["sealed"]]),
                ))
                .unwrap();
            use base64::{Engine as _, engine::general_purpose::STANDARD};
            let stage: V =
                serde_json::from_slice(&STANDARD.decode(stage.as_str().unwrap()).unwrap()).unwrap();
            assert_eq!(stage["data"], "AQIDBA==");
            for name in ["mail.sqlite3", "security-v1.vault"] {
                let bytes = fs::read(store.dir.join(name)).unwrap();
                for hidden in [
                    "Synthetic sealed body",
                    "private sample.bin",
                    "Synthetic vault fixture",
                ] {
                    assert!(
                        !bytes
                            .windows(hidden.len())
                            .any(|part| part == hidden.as_bytes())
                    );
                }
            }
            assert_eq!(
                fs::read(dir.path().join("preserved-mail/encryption-vault.json")).unwrap(),
                vault
            );
        })
        .unwrap();
    worker.join().unwrap();
}

#[test]
fn shared_attachments_stay_account_scoped_and_incomplete_drafts_survive_collection() {
    let f = Profile::new();
    let a = aid("a", "imap");
    let b = aid("b", "imap");
    f.doc(
        "connections",
        2,
        json!([connection("a", "imap"), connection("b", "imap")]),
    );
    let missing = "09553747-62b5-48ac-9e54-5181047865a9";
    let common = json!({"id":FILE,"name":"both.txt","size":1,"type":"text/plain"});
    let later = json!({"id":missing,"name":"later.txt","size":1,"type":"text/plain"});
    let mut first = draft(NOTE, &a);
    let mut second = draft(OTHER, &b);
    first["attachments"] = json!([common, later]);
    second["attachments"] = json!([common]);
    f.doc("drafts", 1, json!([first, second]));
    f.doc("staging", 1, json!([common, later]));
    let files = f.dir.path().join("mail/attachments");
    fs::create_dir(&files).unwrap();
    fs::write(files.join(FILE), b"a").unwrap();
    f.import(&Keys::default());
    assert!(f.get("draft", NOTE).is_null());
    let saved = f.get("draft", OTHER);
    let other_id = saved["attachments"][0]["id"].as_str().unwrap();
    assert_ne!(other_id, FILE);
    assert_eq!(
        f.store.get("stage", &b, other_id).unwrap().unwrap()["data"],
        "YQ=="
    );
    f.store
        .collect_stages(None, true, &Default::default())
        .unwrap();
    assert!(f.get("stage", FILE).is_null());
    fs::write(files.join(missing), b"b").unwrap();
    f.import(&Keys::default());
    assert_eq!(f.get("draft", NOTE)["attachments"][0]["id"], FILE);
    assert_eq!(
        f.store.get("stage", &a, FILE).unwrap().unwrap()["data"],
        "YQ=="
    );
    assert_eq!(f.get("draft", OTHER), saved);
    assert_eq!(f.report()["complete"], true);
}

#[test]
fn public_only_encryption_settings_are_staged_for_native_protection() {
    let f = Profile::new();
    let state = json!({"identities":{},"keys":[],"accepted":{},"peers":{
        "peer@example.test":{"lastSeen":WHEN,"mutual":false}},"refreshed":{}});
    f.doc("encryption-state", 1, state.clone());
    f.import(&Keys::default());
    let saved = f.get("legacyVault", "publicState");
    assert_eq!(saved["peers"], state["peers"]);
    let pending = status(&f.store, json!({"vault":"absent"})).unwrap();
    assert_eq!(pending["legacyProtection"], "public");
    assert_eq!(pending["protection"], "password");
    // Selecting a password keeps the test independent of the OS keyring.
    protected::unlock_with(
        &f.store,
        Some("Synthetic native password"),
        &Keys::default(),
    )
    .unwrap();
    assert!(!has_pending_vault(&f.store).unwrap());
    assert!(f.store.dir.join("security-v1.vault").is_file());
    assert!(f.get("legacyVault", "publicState").is_null());
}

#[test]
fn a_missing_private_vault_stays_recoverable_across_retries() {
    let f = Profile::new();
    let owner = aid("vault", "imap");
    f.doc("connections", 2, json!([connection("vault", "imap")]));
    let mut stub = draft(NOTE, &owner);
    stub["encryption"] = json!("encrypt");
    f.doc("drafts", 1, json!([stub]));
    f.doc(
        "encryption-state",
        1,
        json!({"keys":[],"identities":{"one":{
        "email":"vault@example.test","accountId":owner,"identityId":"default","enabled":true,
        "fingerprint":"fixture","prefer":true}},"accepted":{},"peers":{}}),
    );
    for _ in 0..2 {
        f.import(&Keys::default());
        assert_eq!(f.report()["complete"], false);
        assert!(f.report()["warnings"].to_string().contains("missing vault"));
        assert_eq!(f.get("draft", NOTE)["legacyLocked"], true);
    }
}

#[test]
fn an_authenticated_repair_of_the_original_vault_can_finish_a_pending_import() {
    let f = Profile::new();
    let owner = aid("vault", "imap");
    f.doc("connections", 2, json!([connection("vault", "imap")]));
    let mut stub = draft(NOTE, &owner);
    stub["encryption"] = json!("encrypt");
    f.doc("drafts", 1, json!([stub]));
    let source = f.dir.path().join("mail/encryption-vault.json");
    let original = include_bytes!("fixtures/password-vault.json");
    let mut damaged: V = serde_json::from_slice(original).unwrap();
    damaged["records"]["check"]["tag"] = json!("AAAAAAAAAAAAAAAAAAAAAA==");
    fs::write(&source, damaged.to_string()).unwrap();
    f.import(&Keys::default());
    assert!(has_pending_vault(&f.store).unwrap());
    fs::write(&source, original).unwrap();
    protected::unlock_with(&f.store, Some("Synthetic vault fixture"), &Keys::default()).unwrap();
    assert!(f.get("draft", NOTE)["sealed"].is_object());
    assert!(!has_pending_vault(&f.store).unwrap());
    assert_eq!(fs::read(source).unwrap(), original);
}
