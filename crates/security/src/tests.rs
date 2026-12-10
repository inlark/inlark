use super::*;
use sequoia_openpgp::{Cert, parse::Parse};
use std::fs;
use tempfile::tempdir;

const ALICE: &str = include_str!("../../../tests/fixtures/openpgp/alice-private.asc");
const BOB: &str = include_str!("../../../tests/fixtures/openpgp/bob-private.asc");
const CAROL: &str = include_str!("../../../tests/fixtures/openpgp/carol-private.asc");
const SIGNED: &[u8] = include_bytes!("../../../tests/fixtures/openpgp/encrypted-signed.eml");
const PASSWORD: &str = "fixture vault password";

fn identity(name: &str) -> Value {
    json!({"id":name,"accountId":format!("account-{name}"),"name":name,"email":format!("{name}@encryption.test")})
}
fn msg(account: &str, from: &str) -> Value {
    json!({"accountId":format!("account-{account}"),"from":[{"email":format!("{from}@encryption.test")}],"to":[{"email":"bob@encryption.test"}],"cc":[],"keywords":{},"receivedAt":"2026-10-07T10:00:00Z","preview":"upstream preview","text":"upstream body","attachments":[{"name":"untrusted"}]})
}
fn import(name: &str, key: &str) -> Value {
    let identity = identity(name);
    json!([{"action":"import","accountId":identity["accountId"],"identityId":name,"keyData":key,"password":PASSWORD},identity])
}
fn read(account: &str, from: &str, raw: &[u8]) -> Value {
    json!([
        format!("account-{account}"),
        msg(account, from),
        B64.encode(raw)
    ])
}

#[test]
fn public_workflows_and_gnupg_fixtures() {
    let tmp = tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let run = |method: &str, p: Value| rt.block_on(call(tmp.path(), method, &p));
    assert_eq!(
        run("encryptionStatus", json!([])).unwrap()["vault"],
        "absent"
    );
    assert_eq!(
        run("readMessage", read("bob", "alice", SIGNED)).unwrap()["security"]["state"],
        "locked"
    );
    run("setupEncryption", import("bob", BOB)).unwrap();
    // Only Bob's key is available. Authenticated decryption can succeed without verifying Alice.
    let unverified = run("readMessage", read("bob", "alice", SIGNED)).unwrap();
    assert_eq!(unverified["security"]["signature"], "unknown");
    assert_eq!(unverified["security"]["confirmed"], false);
    run("setupEncryption", import("alice", ALICE)).unwrap();
    let carol = run("setupEncryption", import("carol", CAROL)).unwrap();
    assert_eq!(carol["keys"].as_array().unwrap().len(), 3);
    assert!(!carol.to_string().contains("PRIVATE KEY BLOCK"));
    let different_account = run("readMessage", read("carol", "alice", SIGNED)).unwrap();
    assert_eq!(different_account["security"]["state"], "missingKey");
    assert_eq!(different_account["text"], "");
    for (raw, signature) in [
        (SIGNED, "valid"),
        (
            include_bytes!("../../../tests/fixtures/openpgp/encrypted-bcc.eml").as_slice(),
            "unsigned",
        ),
        (
            include_bytes!("../../../tests/fixtures/openpgp/encrypted-unsigned.eml").as_slice(),
            "unsigned",
        ),
        (
            include_bytes!("../../../tests/fixtures/openpgp/signed.eml").as_slice(),
            "valid",
        ),
        (
            include_bytes!("../../../tests/fixtures/openpgp/invalid-signature.eml").as_slice(),
            "invalid",
        ),
        (
            include_bytes!("../../../tests/fixtures/openpgp/inline-signed.eml").as_slice(),
            "valid",
        ),
        (
            include_bytes!("../../../tests/fixtures/openpgp/inline-encrypted.eml").as_slice(),
            "unsigned",
        ),
    ] {
        let v = run("readMessage", read("bob", "alice", raw)).unwrap();
        assert_eq!(v["security"]["signature"], signature, "{}", v["security"]);
        assert_eq!(v["security"]["confirmed"], signature == "valid");
        assert!(!v["text"].as_str().unwrap().is_empty());
    }
    let inline = include_str!("../../../tests/fixtures/openpgp/inline-signed.eml");
    let (_, signed_body) = inline.split_once("\r\n\r\n").unwrap();
    let alternatives = format!(
        "Content-Type: multipart/alternative; boundary=alt\r\n\r\n--alt\r\nContent-Type: text/plain\r\n\r\n{signed_body}\r\n--alt\r\nContent-Type: text/html\r\n\r\n<b>unsigned alternate content</b>\r\n--alt--\r\n"
    );
    let displayed = run("readMessage", read("bob", "alice", alternatives.as_bytes())).unwrap();
    assert_eq!(displayed["security"]["signature"], "valid");
    assert_eq!(displayed["html"], "");
    assert!(
        displayed["text"]
            .as_str()
            .unwrap()
            .contains("Secret inline fixture body")
    );
    let v = run("readMessage", read("bob", "carol", SIGNED)).unwrap();
    assert_eq!(v["security"]["confirmed"], false);
    let blob = &v["attachments"][0]["blobId"];
    assert_eq!(
        run("readAttachment", json!(["account-bob", blob])).unwrap(),
        B64.encode("Secret fixture attachment.")
    );
    assert!(run("readAttachment", json!(["account-carol", blob])).is_err());
    let mut broken = SIGNED.to_vec();
    let i = broken
        .windows(8)
        .position(|s| s == b"=\r\n-----" || s.starts_with(b"-----END"))
        .unwrap();
    broken[i - 14] = if broken[i - 14] == b'B' { b'C' } else { b'B' };
    let blocked = run("readMessage", read("bob", "alice", &broken)).unwrap();
    assert_eq!(blocked["security"]["state"], "integrityFailure");
    assert_eq!(blocked["attachments"], json!([]));
    let identity = identity("alice");
    let draft = json!({"id":"d","accountId":"account-alice","identityId":"alice","to":[{"name":"Bob","email":"bob@encryption.test"}],"cc":[],
        "bcc":[{"name":"Carol","email":"carol@encryption.test"}],"subject":"visible","text":"protected text marker","html":"<b>protected html marker</b>","encryption":"encrypt","attachments":[{"id":"a","name":"private.bin","type":"application/octet-stream"}]});
    let files = json!([{"id":"a","name":"private.bin","type":"application/octet-stream","data":B64.encode(b"private file marker")}]);
    let compose = |d: &Value, server: bool| {
        run(
            "composeMessage",
            json!([d, identity, "id@encryption.test", files, server]),
        )
    };
    let raw = B64
        .decode(compose(&draft, false).unwrap().as_str().unwrap())
        .unwrap();
    let envelope = String::from_utf8_lossy(&raw);
    for marker in [
        "protected text marker",
        "private.bin",
        "private file marker",
        "carol@encryption.test",
        "Bcc:",
    ] {
        assert!(!envelope.contains(marker));
    }
    let opened = run("readMessage", read("carol", "alice", &raw)).unwrap();
    assert_eq!(opened["security"]["signature"], "valid");
    assert!(
        opened["text"]
            .as_str()
            .unwrap()
            .contains("protected text marker")
    );
    assert_eq!(opened["attachments"][0]["name"], "private.bin");
    let server = B64
        .decode(compose(&draft, true).unwrap().as_str().unwrap())
        .unwrap();
    assert_eq!(
        run("readMessage", read("bob", "alice", &server)).unwrap()["security"]["state"],
        "missingKey"
    );
    let mut saved = read("alice", "alice", &server);
    saved[1]["keywords"]["$draft"] = json!(true);
    assert_eq!(run("readMessage", saved).unwrap()["bcc"], draft["bcc"]);
    let mut sign = draft.clone();
    sign["encryption"] = json!("sign");
    let signed = B64
        .decode(compose(&sign, false).unwrap().as_str().unwrap())
        .unwrap();
    assert_eq!(
        run("readMessage", read("bob", "alice", &signed)).unwrap()["security"]["signature"],
        "valid"
    );
    let mut unknown = draft.clone();
    unknown["to"][0]["email"] = json!("bob-with-no-key@encryption.test");
    assert!(compose(&unknown, false).is_err());
    let opaque = run("sealDraft", json!([draft])).unwrap();
    assert!(!opaque.to_string().contains("marker"));
    assert_ne!(opaque, run("sealDraft", json!([draft])).unwrap());
    assert_eq!(run("openDraft", json!([opaque])).unwrap(), draft);
    assert!(run("openAttachment", json!([opaque])).is_err());
    let binary = B64.encode([0, 2, 255]);
    let sealed = run("sealAttachment", json!([binary])).unwrap();
    assert_eq!(run("openAttachment", json!([sealed])).unwrap(), binary);
    let fp = &carol["identities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["identityId"] == "alice")
        .unwrap()["fingerprint"];
    let key = run(
        "exportEncryptionKey",
        json!([fp, "backup", "long backup password"]),
    )
    .unwrap();
    let cert = Cert::from_bytes(key.as_str().unwrap()).unwrap();
    assert!(
        cert.keys()
            .secret()
            .all(|k| !k.key().has_unencrypted_secret())
    );
    let mut trans = json!({"action":"export","accountId":"account-alice","identityId":"alice"});
    let exported = run("transferEncryption", json!([trans, identity])).unwrap();
    assert!(
        !exported["data"]
            .as_str()
            .unwrap()
            .contains("PRIVATE KEY BLOCK")
    );
    trans["action"] = json!("import");
    trans["code"] = exported["code"].clone();
    trans["keyData"] = exported["data"].clone();
    run("transferEncryption", json!([trans, identity])).unwrap();
    let mut replacement = import("bob", BOB);
    replacement[0]["action"] = json!("replace");
    run("setupEncryption", replacement).unwrap();
    assert_eq!(
        run("readMessage", read("bob", "alice", SIGNED)).unwrap()["security"]["state"],
        "decrypted"
    );
    run("revokeEncryptionKey", json!([fp])).unwrap();
    assert!(compose(&draft, false).is_err());
    run("lockEncryption", json!([])).unwrap();
    assert!(run("openDraft", json!([opaque])).is_err());
    assert!(run("readAttachment", json!(["account-bob", blob])).is_err());
    let file = tmp.path().join("security-v1.vault");
    let persisted = fs::read_to_string(&file).unwrap();
    for marker in [
        "PRIVATE KEY",
        "alice@encryption.test",
        "protected text marker",
        PASSWORD,
    ] {
        assert!(!persisted.contains(marker));
    }
    assert!(run("unlockEncryption", json!(["wrong password"])).is_err());
    assert_eq!(
        run("unlockEncryption", json!([PASSWORD])).unwrap()["vault"],
        "unlocked"
    );
    assert_eq!(run("openDraft", json!([opaque])).unwrap(), draft);
    run("lockEncryption", json!([])).unwrap();
    let mut damaged: Value = serde_json::from_str(&persisted).unwrap();
    damaged["state"]["nonce"] = json!(B64.encode([0; 12]));
    fs::write(&file, damaged.to_string()).unwrap();
    assert!(run("unlockEncryption", json!([PASSWORD])).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), damaged.to_string());
}

#[test]
#[ignore = "requires GnuPG and permission to start its disposable local agent"]
fn gnupg_opens_native_output() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let dir = tempdir().unwrap();
    let home = dir.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let gpg = |args: &[&str], input: &[u8]| {
        let mut p = Command::new("gpg")
            .arg("--homedir")
            .arg(home)
            .args([
                "--no-options",
                "--batch",
                "--no-tty",
                "--yes",
                "--pinentry-mode",
                "loopback",
                "--passphrase",
                "fixture-for-interop",
            ])
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        p.stdin.take().unwrap().write_all(input).unwrap();
        let out = p.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    };
    struct AgentGuard<'a>(&'a Path);
    impl Drop for AgentGuard<'_> {
        fn drop(&mut self) {
            let _ = Command::new("gpgconf")
                .arg("--homedir")
                .arg(self.0)
                .args(["--kill", "gpg-agent"])
                .status();
        }
    }
    let _guard = AgentGuard(home);
    let native = pgp::generate("sender@encryption.test", "Native").unwrap();
    let backup = pgp::password_keys(native.clone(), "fixture-for-interop", true).unwrap();
    gpg(
        &["--import"],
        pgp::secret_armor(&backup).unwrap().as_bytes(),
    );
    let content = include_bytes!("../../../tests/fixtures/openpgp/entity.mime");
    let armored = pgp::encrypt(content, &[native.clone()], Some(&native), true).unwrap();
    let out = gpg(&["--status-fd", "2", "--decrypt"], armored.as_bytes());
    assert_eq!(out.stdout, content.as_slice());
    let status = String::from_utf8_lossy(&out.stderr);
    assert!(status.contains("[GNUPG:] VALIDSIG"));
    assert!(status.contains("[GNUPG:] ENC_TO 0000000000000000"));
    let sig = pgp::detached(content, &native).unwrap();
    let entity = home.join("entity.mime");
    fs::write(&entity, content).unwrap();
    let out = gpg(
        &[
            "--status-fd",
            "2",
            "--verify",
            "-",
            entity.to_str().unwrap(),
        ],
        sig.as_bytes(),
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("[GNUPG:] VALIDSIG"));
}

#[test]
fn discovery_checks_identity_chronology_and_key_changes() {
    let own = state::Identity {
        account_id: "account-bob".into(),
        identity_id: "bob".into(),
        email: "bob@encryption.test".into(),
        fingerprint: String::new(),
        enabled: true,
        prefer: true,
    };
    let mut state = State::default();
    let old = pgp::parse(ALICE.as_bytes()).unwrap();
    let new = pgp::generate("alice@encryption.test", "new").unwrap();
    let header = |cert: &Cert| {
        format!(
            "{}\r\n\r\n",
            discovery::header("alice@encryption.test", cert.clone(), true, false).unwrap()
        )
    };
    let old_header = header(&old);
    let new_header = header(&new);
    let observe = |s: &mut State, msg: &Value, raw: &str| {
        let m = MessageParser::default()
            .parse_headers(raw.as_bytes())
            .unwrap();
        discovery::observe(s, msg, &m, false);
    };
    let mut m = msg("bob", "other");
    observe(&mut state, &m, &old_header);
    assert!(state.keys.is_empty());
    m["from"][0]["email"] = json!("alice@encryption.test");
    observe(&mut state, &m, &old_header);
    let accepted = state.recipient("alice@encryption.test", &own).unwrap();
    assert_eq!(accepted["status"], "ready");
    assert_eq!(accepted["confirmed"], false);
    assert_eq!(accepted["prefers"], true);
    m["receivedAt"] = json!("2026-10-06T10:00:00Z");
    observe(&mut state, &m, &new_header);
    assert_eq!(state.keys.len(), 1);
    m["receivedAt"] = json!("2026-10-08T10:00:00Z");
    observe(&mut state, &m, &new_header);
    assert_eq!(
        state.recipient("alice@encryption.test", &own).unwrap()["status"],
        "changed"
    );
    state
        .accept("alice@encryption.test", &pgp::fingerprint(&new), true)
        .unwrap();
    assert_eq!(
        state.recipient("alice@encryption.test", &own).unwrap()["confirmed"],
        true
    );
    let rotated = new.clone();
    m["receivedAt"] = json!("2026-12-05T10:00:00Z");
    observe(&mut state, &m, "Content-Type: text/plain\r\n\r\n");
    assert_eq!(
        state.recipient("alice@encryption.test", &own).unwrap()["prefers"],
        false
    );
    state
        .candidate(
            pgp::revoke(rotated).unwrap(),
            "alice@encryption.test",
            "wkd",
        )
        .unwrap();
    assert_eq!(
        state.recipient("alice@encryption.test", &own).unwrap()["status"],
        "revoked"
    );
}

#[test]
fn rejects_plaintext_in_an_encrypted_envelope() {
    use sequoia_openpgp::{
        armor::Kind,
        serialize::stream::{Armorer, LiteralWriter, Message},
    };
    use std::io::Write;
    let mut armor = Vec::new();
    let msg = Armorer::new(Message::new(&mut armor))
        .kind(Kind::Message)
        .build()
        .unwrap();
    let mut literal = LiteralWriter::new(msg).build().unwrap();
    literal.write_all(b"unauthenticated text").unwrap();
    literal.finalize().unwrap();
    assert!(pgp::decrypt(&armor, &[], &[], None).is_err());
}
