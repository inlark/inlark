use super::*;
use crate::{accounts, credentials, uid};
use std::collections::BTreeSet;

mod safe_storage;

pub(super) trait Credentials {
    fn open(&self, root: &Path, ciphertexts: &V) -> Option<V>;
    fn save(&self, slot: &str, secret: &V) -> bool;
}

pub(super) struct SystemCredentials;
impl Credentials for SystemCredentials {
    fn open(&self, root: &Path, ciphertexts: &V) -> Option<V> {
        safe_storage::open(root, ciphertexts)
    }

    fn save(&self, slot: &str, secret: &V) -> bool {
        credentials::write_sync(slot, secret).is_ok()
    }
}

fn config(version: u64, old: &V) -> Res<V> {
    let v = if version == 1 {
        json!({"protocol":"jmap", "serverUrl":old["serverUrl"], "username":old["username"]})
    } else {
        old["config"].clone()
    };
    let cfg = accounts::clean_config(&v)?;
    if !old["microsoft"].is_null() {
        accounts::ms_binding(&cfg)?;
        if !old["microsoft"]["personal"].is_boolean() {
            return Err("Invalid Microsoft account type.".into());
        }
    }
    Ok(cfg)
}

fn account(row: &V, connection: &str, cfg: &V) -> Res<V> {
    let aid = id(&row["id"])?;
    let remote = id(&row["remoteId"])?;
    if row["connectionId"] != connection || aid != json!([connection, remote]).to_string() {
        return Err("Account identity does not match the connection.".into());
    }
    let mut a = fields(
        row,
        &[
            "id",
            "remoteId",
            "connectionId",
            "name",
            "email",
            "senderName",
            "color",
            "seed",
            "image",
        ],
    );
    if !a["email"].is_string() || !a["name"].is_string() || !a["color"].is_string() {
        return Err("Missing account details.".into());
    }
    if let Some(aliases) = row.get("aliases") {
        let mut saved = Vec::new();
        let mut ids = BTreeSet::new();
        for alias in aliases.as_array().ok_or("Malformed account aliases.")? {
            if !accounts::email_ok(id(&alias["email"])?) || !ids.insert(id(&alias["id"])?) {
                return Err("Malformed account alias.".into());
            }
            saved.push(fields(alias, &["id", "email", "name"]));
        }
        a["aliases"] = V::Array(saved);
    }
    if let Some(limits) = row["limits"].as_object() {
        let mut saved = fields(&row["limits"], &["move", "destroy"]);
        if let Some(send) = limits.get("send") {
            saved["send"] = fields(send, &["maxBytes", "reason"]);
        }
        a["limits"] = saved;
    }
    a["protocol"] = cfg["protocol"].clone();
    a["status"] = json!("authentication");
    a["error"] = json!("Sign in to this connection to use it in the native app.");
    Ok(a)
}

fn connection(version: u64, old: &V) -> Res<(String, V, Vec<V>)> {
    let key = id(&old["id"])?;
    let cfg = config(version, old)?;
    let old_rows = old["accounts"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("Missing accounts.")?;
    let mut a: Vec<_> = old_rows
        .iter()
        .map(|r| account(r, key, &cfg))
        .collect::<Res<_>>()?;
    let names: BTreeSet<_> = a.iter().map(|r| r["id"].as_str()).collect();
    if names.len() != a.len() {
        return Err("Duplicate account.".into());
    }

    let microsoft = old["microsoft"].is_object();
    let source = if microsoft { &old["microsoft"] } else { old };
    let remembered = ["secret", "localSecret"]
        .iter()
        .any(|k| source[*k].as_str().is_some_and(|s| !s.is_empty()));
    let mut c = json!({
        "connectionId":key, "config":cfg, "name":old["name"].as_str().unwrap_or(""),
        "folders":accounts::mappings(&old["folders"])?, "remember":remembered, "legacyNeedsLogin":true,
    });
    if remembered {
        c["legacyCredentialSlot"] = json!(uid());
    }
    if microsoft {
        c["microsoft"] = json!(true);
        c["personal"] = old["microsoft"]["personal"].clone();
        c["graph"] = V::Bool(old["microsoft"]["graph"] == true);
        c["msEmail"] = old["config"]["email"].clone();
    }
    for row in &mut a {
        row["sessionOnly"] = V::Bool(!remembered);
    }
    Ok((key.to_owned(), c, a))
}

pub(super) fn import_accounts(
    store: &Store,
    version: u64,
    records: &V,
    report: &mut Report,
) -> Res<()> {
    let records = records.as_array().expect("checked envelope");
    let mut seen = BTreeSet::new();
    let duplicate: BTreeSet<_> = records
        .iter()
        .filter_map(|r| r["id"].as_str())
        .filter(|key| !seen.insert(*key))
        .collect();
    for (index, old) in records.iter().enumerate() {
        if old["id"]
            .as_str()
            .is_some_and(|key| duplicate.contains(key))
        {
            report.problem(format!("Connection {} has a duplicate ID in the earlier profile and could not be imported.", index + 1));
            continue;
        }
        if let Some(key) = old["id"].as_str()
            && imported(store, "connection", key)?
        {
            continue;
        }
        let Ok((key, c, rows)) = connection(version, old) else {
            report.problem(format!("Connection {} in the earlier profile could not be imported. Review it in your earlier app.", index + 1));
            continue;
        };
        let mut collision = store.get("connection", "", &key)?.is_some();
        for row in &rows {
            let aid = id(&row["id"])?;
            collision |= store.get("account", aid, aid)?.is_some();
        }
        if collision {
            report.problem(format!("Connection {} has an ID already used by the native profile. Your existing accounts were preserved.", index + 1));
            continue;
        }
        store.put("connection", "", &key, &c)?;
        for row in rows {
            let aid = id(&row["id"])?;
            store.put("account", aid, aid, &row)?;
            mark(store, "account", aid)?;
            report.accounts += 1;
        }
        mark(store, "connection", &key)?;
    }
    Ok(())
}

pub(super) fn pending(store: &Store) -> Res<Vec<String>> {
    Ok(store
        .list("connection", None)?
        .into_iter()
        .filter(|c| c["legacyNeedsLogin"] == true)
        .filter_map(|c| c["connectionId"].as_str().map(str::to_owned))
        .collect())
}

fn recover(root: &Path, old: &V, c: &V, backend: &dyn Credentials) -> Option<V> {
    let mut plain = json!({});
    let mut encrypted = json!({});
    let fields = if c["microsoft"] == true {
        vec![("refreshToken", &old["microsoft"], "secret", "localSecret")]
    } else {
        let mut fields = vec![("password", old, "secret", "localSecret")];
        if c["config"]["outgoingSameCredentials"] == false {
            fields.push((
                "outgoingPassword",
                old,
                "outgoingSecret",
                "outgoingLocalSecret",
            ));
        }
        fields
    };
    for (native, source, cipher, local) in &fields {
        if let Some(text) = source[*cipher].as_str().filter(|s| !s.is_empty()) {
            if text.len() > 64 * 1024 {
                return None;
            }
            encrypted[*native] = json!(text);
        } else {
            let text = source[*local]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 32 * 1024)?;
            plain[*native] = json!(text);
        }
    }
    if !encrypted.as_object()?.is_empty() {
        let opened = backend.open(root, &encrypted)?;
        for name in encrypted.as_object()?.keys() {
            let text = opened[name]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 32 * 1024)?;
            plain[name] = json!(text);
        }
    }
    Some(plain)
}

pub(super) fn restore(
    store: &Store,
    root: &Path,
    version: u64,
    records: &V,
    backend: &dyn Credentials,
) -> Res<()> {
    let records = records.as_array().expect("checked envelope");
    for mut c in store.list("connection", None)? {
        let Some(slot) = c["legacyCredentialSlot"].as_str().map(str::to_owned) else {
            continue;
        };
        let key = id(&c["connectionId"])?.to_owned();
        let mut candidates = records.iter().filter(|r| r["id"] == key);
        let Some(old) = candidates.next() else {
            continue;
        };
        if candidates.next().is_some()
            || config(version, old).ok().as_ref() != Some(&c["config"])
            || old["microsoft"].is_object() != (c["microsoft"] == true)
        {
            continue;
        }
        let Some(secret) = recover(root, old, &c, backend) else {
            continue;
        };
        if !backend.save(&slot, &secret) {
            continue;
        }
        c["credentialId"] = json!(slot);
        c.as_object_mut().unwrap().remove("legacyCredentialSlot");
        c.as_object_mut().unwrap().remove("legacyNeedsLogin");
        store.atomic(|| {
            store.put("connection", "", &key, &c)?;
            for mut a in store
                .list("account", None)?
                .into_iter()
                .filter(|a| a["connectionId"] == key)
            {
                a["status"] = json!("connecting");
                a.as_object_mut().unwrap().remove("error");
                let aid = id(&a["id"])?;
                store.put("account", aid, aid, &a)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}
