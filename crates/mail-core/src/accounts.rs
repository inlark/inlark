use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use inlark_microsoft::{MicrosoftSession, Resource};
use std::collections::BTreeSet;

const COLORS: &[&str] = &[
    "#a69aef", "#7caee4", "#6fc0cc", "#83bba8", "#d9bd6a", "#e7ae7c", "#d491ac", "#e58f8f",
];

pub(crate) fn email_ok(s: &str) -> bool {
    s.len() <= 320
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>,;".contains(c))
        && s.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}
fn text_field(v: &V, k: &str, limit: usize) -> Res<String> {
    v[k].as_str()
        .filter(|s| s.len() <= limit && !s.chars().any(char::is_control))
        .map(|s| s.trim().to_owned())
        .ok_or_else(|| format!("Invalid {k}."))
}
pub(super) fn clean_config(v: &V) -> Res {
    match v["protocol"].as_str() {
        Some("jmap") => {
            let u = url::Url::parse(id(&v["serverUrl"])?).map_err(|_| "Invalid JMAP URL.")?;
            let local = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
            if !(u.scheme() == "https" || (u.scheme() == "http" && local))
                || !u.username().is_empty()
                || u.password().is_some()
                || u.fragment().is_some()
                || u.query().is_some()
            {
                return Err("Use a secure JMAP URL without embedded credentials.".into());
            }
            Ok(json!({"protocol":"jmap","username":id(&v["username"])?,"serverUrl":u.as_str()}))
        }
        Some("imap") => {
            let mut cfg = fields(v, &["protocol", "email", "outgoingSameCredentials"]);
            if !email_ok(id(&cfg["email"])?) || !cfg["outgoingSameCredentials"].is_boolean() {
                return Err("Invalid IMAP account.".into());
            }
            for k in ["incoming", "outgoing"] {
                let s = &v[k];
                let host = id(&s["host"])?;
                if host.len() > 253
                    || !host
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))
                    || !matches!(s["port"].as_u64(), Some(1..=65535))
                    || !matches!(s["security"].as_str(), Some("tls" | "starttls"))
                {
                    return Err("Invalid mail server settings.".into());
                }
                id(&s["username"])?;
                cfg[k] = fields(s, &["host", "port", "security", "username"]);
                if let Some(cert) = s.get("certificate").filter(|c| !c.is_null()) {
                    let pem = cert["pem"].as_str().ok_or("Missing certificate.")?;
                    if pem.len() > 16384
                        || !pem.starts_with("-----BEGIN CERTIFICATE-----")
                        || !pem.trim_end().ends_with("-----END CERTIFICATE-----")
                        || pem.contains("PRIVATE KEY")
                    {
                        return Err("Invalid server certificate.".into());
                    }
                    cfg[k]["certificate"] = fields(cert, &["sha256", "pem"]);
                }
            }
            Ok(cfg)
        }
        _ => Err("Unknown connection protocol.".into()),
    }
}
pub(crate) fn mappings(v: &V) -> Res {
    let mut m = json!({});
    for role in ["sent", "drafts", "archive", "junk", "trash"] {
        if let Some(value) = v.get(role) {
            m[role] = if value.is_null() {
                V::Null
            } else {
                let mut folder = json!({"path":id(&value["path"])?});
                if value["create"] == true {
                    folder["create"] = V::Bool(true)
                }
                folder
            }
        }
    }
    Ok(m)
}
pub(super) fn ms_binding(config: &V) -> Res<()> {
    for k in ["incoming", "outgoing"] {
        if config["protocol"] != "imap"
            || !inlark_microsoft::is_microsoft_mail_host(id(&config[k]["host"])?)
            || !config[k]["certificate"].is_null()
        {
            return Err(
                "Microsoft sign-in requires Microsoft's mail servers and public certificates."
                    .into(),
            );
        }
    }
    Ok(())
}
fn mailbox_binding(config: &V) -> V {
    if config["protocol"] == "imap" {
        let incoming = &config["incoming"];
        json!([
            "imap",
            incoming["host"]
                .as_str()
                .unwrap_or("")
                .trim_end_matches('.')
                .to_ascii_lowercase(),
            incoming["port"],
            incoming["username"]
        ])
    } else {
        json!(["jmap", config["serverUrl"], config["username"]])
    }
}
impl Core {
    pub(super) fn local_account_id(
        &self,
        connection: &str,
        old: Option<&V>,
        config: &V,
        row: &V,
    ) -> Res<String> {
        let proposed = id(&row["id"])?;
        let binding = mailbox_binding(config);
        for known in self
            .accounts()?
            .into_iter()
            .filter(|a| a["connectionId"] == connection && a["remoteId"] == row["remoteId"])
        {
            let aid = id(&known["id"])?;
            let previous = self.store.get("binding", aid, "")?.or_else(|| {
                old.filter(|_| known["accessRemoved"] != true)
                    .map(|c| mailbox_binding(&c["config"]))
            });
            if previous.as_ref() == Some(&binding) {
                return Ok(aid.to_owned());
            }
        }
        if let Some(other) = self.store.get("account", proposed, proposed)? {
            if other["connectionId"] != connection {
                return Err("Account identifier belongs to another connection.".into());
            }
            return Ok(json!([connection, row["remoteId"], uid()]).to_string());
        }
        Ok(proposed.to_owned())
    }
    pub(super) async fn secret(&self, c: &V) -> Res {
        let connection = id(&c["connectionId"])?;
        if let Some(s) = self.session.lock().get(connection) {
            return Ok(s.clone());
        }
        let slot = c["credentialId"]
            .as_str()
            .ok_or("Sign in again to reconnect this session-only account.")?;
        credentials::read(slot.to_owned()).await
    }
    async fn ms_session(&self, c: &V) -> Res<MicrosoftSession> {
        let conn = id(&c["connectionId"])?;
        if let Some(s) = self.microsoft.lock().get(conn).cloned() {
            return Ok(s);
        }
        let s = self.secret(c).await?;
        let session = self.auth.resume(
            s["refreshToken"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("Sign in with Microsoft again.")?
                .to_owned(),
            c["personal"] == true,
            c["msEmail"].as_str().map(str::to_owned),
        );
        self.microsoft.lock().insert(conn.into(), session.clone());
        Ok(session)
    }
    async fn token(&self, s: &MicrosoftSession, c: &V, r: Resource) -> Res<String> {
        ms_binding(&c["config"])?;
        s.access_token(r, |next| {
            if let Some(slot) = c["credentialId"].as_str() {
                let entry = keyring::Entry::new("inlark.native.mail", slot)
                    .map_err(|_| "Could not open the credential store.")?;
                entry
                    .set_password(&json!({"refreshToken":next}).to_string())
                    .map_err(|_| "Could not save renewed Microsoft credentials.")?;
            }
            Ok(())
        })
        .await
    }
    pub(super) async fn provider_credentials(&self, c: &V) -> Res {
        if c["microsoft"] != true {
            return self.secret(c).await;
        }
        Ok(
            json!({"microsoft":true,"accessToken":self.token(&self.ms_session(c).await?,c,Resource::Mail).await?}),
        )
    }
    pub(super) async fn account_call(&self, a: &V, c: &V, secret: &V, method: &str, p: &V) -> Res {
        if c["microsoft"] == true && method == "submit" {
            if c["graph"] != true {
                match provider_call(a, secret, method, p).await {
                    Err(e) if e.starts_with("outgoingDisabled:") => (),
                    other => return other,
                }
            }
            let token = self
                .token(&self.ms_session(c).await?, c, Resource::Graph)
                .await?;
            if c["graph"] != true {
                let key = id(&c["connectionId"])?;
                self.store.atomic(||{
                    let mut conn=self.connection(key)?;
                    conn["graph"]=json!(true);
                    self.store.put("connection","",key,&conn)?;
                    for mut a in self.accounts()?.into_iter().filter(|a|a["connectionId"]==key){
                        a["limits"]["send"]=json!({"maxBytes":inlark_microsoft::GRAPH_MESSAGE_LIMIT,"reason":"Microsoft Graph message limit."});
                        self.store.put("account",id(&a["id"])?,id(&a["id"])?,&a)?;
                    }
                    Ok(())
                })?;
                self.account_event()?;
            }
            return inlark_microsoft::submit_graph(&token, &p[0]).await;
        }
        if c["graph"] == true && method == "fileSentCopy" {
            return Ok(json!("server"));
        }
        provider_call(a, secret, method, p).await
    }
    pub(super) async fn connect(&self, input: &V, test: bool, restore: bool) -> Res {
        let mut cfg = clean_config(&input["config"])?;
        let _changes = if let Some(key) = input["connectionId"].as_str() {
            Some(
                self.connection_gate(&format!("editing/{key}"))
                    .write_owned()
                    .await,
            )
        } else {
            None
        };
        let _edit_guard = if let Some(key) = input["connectionId"].as_str() {
            Some(self.connection_gate(key).write_owned().await)
        } else {
            None
        };
        let existing = input["connectionId"]
            .as_str()
            .map(|k| self.connection(k))
            .transpose()?;
        if existing
            .as_ref()
            .is_some_and(|c| c["config"]["protocol"] != cfg["protocol"])
        {
            return Err("Remove this connection before changing its protocol.".into());
        }
        let key = existing
            .as_ref()
            .map(|c| id(&c["connectionId"]).map(str::to_owned))
            .transpose()?
            .unwrap_or_else(uid);
        if let Some(c) = &existing {
            let login = if cfg["protocol"] == "imap" {
                "email"
            } else {
                "username"
            };
            if c["config"][login]
                .as_str()
                .zip(cfg[login].as_str())
                .is_some_and(|(a, b)| !a.eq_ignore_ascii_case(b))
            {
                return Err("Add a separate connection for a different mailbox.".into());
            }
            if input["microsoft"].is_object()
                && input["microsoft"]["grant"].is_null()
                && ["incoming", "outgoing"]
                    .iter()
                    .any(|k| c["config"][k]["username"] != cfg[k]["username"])
            {
                return Err("Sign in with Microsoft again to change the login name.".into());
            }
        }
        let mut record = json!({"connectionId":key,"config":cfg,"remember":input["remember"]==true,"name":text_field(input,"name",100)?,"folders":mappings(&input["folders"])?});
        let grant = input["microsoft"]["grant"].as_str();
        let ms = if !input["microsoft"].is_null() {
            ms_binding(&cfg)?;
            let s = if let Some(g) = grant {
                self.auth.grant(g).ok_or("Sign in with Microsoft again.")?
            } else {
                self.ms_session(
                    existing
                        .as_ref()
                        .filter(|c| c["microsoft"] == true)
                        .ok_or("Sign in with Microsoft again.")?,
                )
                .await?
            };
            cfg["outgoing"]["username"] = cfg["incoming"]["username"].clone();
            cfg["outgoingSameCredentials"] = json!(true);
            record["config"] = cfg.clone();
            record["microsoft"] = json!(true);
            record["personal"] = json!(s.personal);
            record["msEmail"] = json!(s.email);
            if grant.is_none()
                && let Some(old) = &existing
            {
                record["credentialId"] = old["credentialId"].clone();
            }
            Some(s)
        } else {
            None
        };
        let secrets = if let Some(s) = &ms {
            json!({"accessToken":self.token(s,&record,Resource::Mail).await?,"microsoft":true})
        } else if restore {
            self.secret(existing.as_ref().ok_or("Missing connection.")?)
                .await?
        } else {
            let s = fields(input, &["password", "outgoingPassword"]);
            if !s["password"].as_str().is_some_and(|v| !v.is_empty())
                || (cfg["protocol"] == "imap"
                    && cfg["outgoingSameCredentials"] == false
                    && !s["outgoingPassword"]
                        .as_str()
                        .is_some_and(|v| !v.is_empty()))
            {
                return Err("Enter the account password.".into());
            }
            s
        };
        let mut a = json!({"id":key,"connectionId":key,"protocol":cfg["protocol"],"name":record["name"],"senderName":input["senderName"].as_str().unwrap_or(""),"config":cfg,"folders":record["folders"],"profileDirectory":self.store.dir,"email":cfg["email"].as_str().or(cfg["username"].as_str()).unwrap_or("")});
        if test {
            let mut result = provider_call(&a, &secrets, "testConnection", &json!([])).await?;
            if let Some(s) = &ms
                && result["outgoing"]["error"]
                    .as_str()
                    .is_some_and(|e| e.starts_with("outgoingDisabled:"))
            {
                let token = self.token(s, &record, Resource::Graph).await?;
                inlark_microsoft::verify_graph(&token).await?;
                result["outgoing"] =
                    json!({"ok":true,"note":"Messages are sent through Microsoft Graph."});
            }
            return Ok(result);
        }
        let found = provider_call(&a, &secrets, "connect", &json!([])).await?;
        let rows = array(&found)?;
        if rows.is_empty() {
            return Err("This login has no accessible mail accounts.".into());
        }
        if cfg["protocol"] == "imap" && !restore {
            if let Err(e) = provider_call(&a, &secrets, "verifyOutgoing", &json!([])).await {
                if !e.starts_with("outgoingDisabled:") || ms.is_none() {
                    return Err(e);
                }
                let token = self
                    .token(
                        ms.as_ref().ok_or("Sign in again.")?,
                        &record,
                        Resource::Graph,
                    )
                    .await?;
                inlark_microsoft::verify_graph(&token).await?;
                record["graph"] = json!(true);
            }
        } else if restore && let Some(c) = &existing {
            record["graph"] = c["graph"].clone();
        }
        let mut used: BTreeSet<_> = self
            .accounts()?
            .into_iter()
            .filter_map(|a| a["color"].as_str().map(str::to_owned))
            .collect();
        let mut accounts = vec![];
        let mut identities = vec![];
        for row in rows {
            let resolved = self.local_account_id(&key, existing.as_ref(), &cfg, row)?;
            let aid = resolved.as_str();
            if accounts.iter().any(|a: &V| a["id"] == aid) {
                return Err("Server returned duplicate account IDs.".into());
            }
            let known = self.store.get("account", aid, aid)?;
            if known
                .as_ref()
                .is_some_and(|a| a["connectionId"] != key || a["remoteId"] != row["remoteId"])
            {
                return Err("Account identifier belongs to another mailbox.".into());
            }
            let mut account = fields(row, &["id", "remoteId", "name", "email", "limits"]);
            account["id"] = json!(aid);
            account["connectionId"] = json!(key);
            account["protocol"] = cfg["protocol"].clone();
            account["status"] = json!("connected");
            account["sessionOnly"] = json!(record["remember"] != true);
            if let Some(old) = &known {
                merge(
                    &mut account,
                    fields(old, &["color", "seed", "image", "aliases"]),
                );
            }
            if account["color"].is_null() {
                account["color"] = json!(
                    COLORS
                        .iter()
                        .find(|c| !used.contains(**c))
                        .unwrap_or(&COLORS[used.len() % COLORS.len()])
                );
            }
            used.insert(id(&account["color"])?.to_owned());
            if restore && let Some(old) = &known {
                merge(&mut account, fields(old, &["name", "senderName"]));
            } else {
                if !record["name"].as_str().unwrap_or("").is_empty() {
                    account["name"] = record["name"].clone();
                }
                if let Some(s) = input["senderName"].as_str() {
                    account["senderName"] = json!(s.trim());
                }
            }
            if account["email"].as_str().is_none_or(str::is_empty) {
                account["email"] = a["email"].clone();
            }
            if record["graph"] == true {
                account["limits"]["send"] = json!({"maxBytes":inlark_microsoft::GRAPH_MESSAGE_LIMIT,"reason":"Microsoft Graph message limit."});
            }
            if account["name"].as_str().is_none_or(str::is_empty) {
                account["name"] = account["email"].clone();
            }
            let mut context = a.clone();
            merge(&mut context, account.clone());
            let found = provider_call(&context, &secrets, "identities", &json!([])).await?;
            mail::owned(&found, aid)?;
            if let Some(email) = found[0]["email"].as_str().filter(|s| email_ok(s)) {
                account["email"] = json!(email);
            }
            identities.push((aid.to_owned(), found));
            accounts.push(account);
        }
        if !restore
            && cfg["protocol"] == "imap"
            && !record["folders"].as_object().is_none_or(|m| m.is_empty())
        {
            merge(&mut a, accounts[0].clone());
            let review = provider_call(
                &a,
                &secrets,
                "setFolderMappings",
                &json!([record["folders"]]),
            )
            .await?;
            record["folders"] = mappings(&review["mappings"])?;
        }
        let stored = if let Some(s) = &ms {
            json!({"refreshToken":s.refresh_token().await})
        } else {
            secrets
        };
        let old_slot = existing.as_ref().and_then(|c| c["credentialId"].as_str());
        if restore {
            if let Some(slot) = old_slot {
                record["credentialId"] = json!(slot);
            }
        } else if record["remember"] == true {
            let slot = uid();
            credentials::write(slot.clone(), stored.clone()).await?;
            record["credentialId"] = json!(slot);
        } else {
            remove(&mut record, "credentialId");
        }
        let result = self.store.atomic(|| {
            self.store.put("connection", "", &key, &record)?;
            for mut old in self.accounts()?.into_iter().filter(|a| {
                a["connectionId"] == key && !accounts.iter().any(|x| x["id"] == a["id"])
            }) {
                // Preserve unsent work if a server stops advertising a shared account.
                let aid = id(&old["id"])?;
                if self.store.get("binding", aid, "")?.is_none()
                    && let Some(previous) = &existing
                {
                    self.store
                        .put("binding", aid, "", &mailbox_binding(&previous["config"]))?;
                }
                old["status"] = json!("authentication");
                old["accessRemoved"] = json!(true);
                self.store
                    .put("account", id(&old["id"])?, id(&old["id"])?, &old)?;
            }
            for (aid, list) in &identities {
                self.store.put("identities", aid, "", list)?;
            }
            for account in &accounts {
                let aid = id(&account["id"])?;
                self.store.put("account", aid, aid, account)?;
                self.store.put("binding", aid, "", &mailbox_binding(&cfg))?;
            }
            Ok(())
        });
        if let Err(e) = result {
            if !restore && let Some(slot) = record["credentialId"].as_str() {
                let _ = credentials::delete(slot.to_owned()).await;
            }
            return Err(e);
        }
        self.session.lock().insert(key.clone(), stored);
        self.microsoft.lock().remove(&key);
        if let Some(s) = ms {
            self.microsoft.lock().insert(key, s);
            if let Some(g) = grant {
                self.auth.release(g);
            }
        }
        self.account_event()?;
        if let Some(slot) = old_slot
            && !restore
            && record["credentialId"] != slot
        {
            credentials::delete(slot.to_owned()).await?;
        }
        Ok(json!(self.accounts()?))
    }
    pub(super) async fn reconnect(&self, key: &str) -> Res {
        let mut c = self.connection(key)?;
        if c["microsoft"] == true {
            c["microsoft"] = json!({})
        } else {
            remove(&mut c, "microsoft")
        }
        match self.connect(&c, false, true).await {
            Ok(_) => Ok(V::Null),
            Err(e) => {
                for mut a in self
                    .accounts()?
                    .into_iter()
                    .filter(|a| a["connectionId"] == key)
                {
                    let aid = id(&a["id"])?.to_owned();
                    a["status"] = json!(if e.to_lowercase().contains("sign in")
                        || e.contains("credential")
                    {
                        "authentication"
                    } else {
                        "offline"
                    });
                    self.store.put("account", &aid, &aid, &a)?;
                }
                self.account_event()?;
                Err(e)
            }
        }
    }
    pub(super) async fn disconnect(&self, key: &str) -> Res {
        let _changes = self
            .connection_gate(&format!("editing/{key}"))
            .write_owned()
            .await;
        let _edit_guard = self.connection_gate(key).write_owned().await;
        let c = self.connection(key)?;
        if let Some(slot) = c["credentialId"].as_str() {
            credentials::delete(slot.to_owned()).await?;
        }
        let accounts = self.accounts()?;
        self.store.atomic(|| {
            let mut settings = self.settings()?;
            for a in accounts.iter().filter(|a| a["connectionId"] == key) {
                let aid = id(&a["id"])?;
                if a["protocol"] == "imap" {
                    inlark_imap::remove_account(&self.store.dir, aid)?;
                }
                self.store.purge(aid, None)?;
                if settings["defaultAccountId"] == aid {
                    remove(&mut settings, "defaultAccountId");
                }
            }
            self.store.put("meta", "", "settings", &settings)?;
            self.store.remove("connection", "", key)
        })?;
        self.session.lock().remove(key);
        self.microsoft.lock().remove(key);
        self.undos.lock().clear();
        self.account_event()?;
        Ok(V::Null)
    }

    pub(super) fn save_settings(&self, input: &V) -> Res {
        if !input.is_object() {
            return Err("Invalid settings.".into());
        }
        let mut s = self.settings()?;
        merge(
            &mut s,
            fields(
                input,
                &[
                    "theme",
                    "remoteImages",
                    "notifications",
                    "autoCopyAuth",
                    "closeToTray",
                    "systemTitleBar",
                    "defaultAccountId",
                    "signatures",
                    "htmlSignatures",
                    "afterArchive",
                    "messageColors",
                    "undoSendSeconds",
                    "shortcuts",
                ],
            ),
        );
        if input.get("defaultAccountId").is_none_or(V::is_null) {
            remove(&mut s, "defaultAccountId");
        }
        if let Some(a) = s["defaultAccountId"].as_str() {
            self.account(a)?;
        }
        if !matches!(s["theme"].as_str(), Some("light" | "dark" | "system"))
            || !matches!(s["undoSendSeconds"].as_u64(), Some(0 | 5 | 10 | 20 | 30))
            || [
                "remoteImages",
                "notifications",
                "closeToTray",
                "systemTitleBar",
                "autoCopyAuth",
            ]
            .iter()
            .any(|k| !s[k].is_boolean())
        {
            return Err("Invalid settings.".into());
        }
        let valid_map = |field: &str, check: fn(&V) -> bool| {
            s.get(field)
                .is_none_or(|v| v.as_object().is_some_and(|m| m.values().all(check)))
        };
        if !valid_map("signatures", |v| {
            v.as_str().is_some_and(|s| s.len() <= 100_000)
        }) || !valid_map("htmlSignatures", V::is_boolean)
            || !valid_map("shortcuts", |v| {
                v.as_array().is_some_and(|a| {
                    a.len() <= 16
                        && a.iter().all(|c| {
                            c.as_array().is_some_and(|xs| {
                                !xs.is_empty()
                                    && xs.len() <= 4
                                    && xs.iter().all(|k| {
                                        k.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 64)
                                    })
                            })
                        })
                })
            })
            || s.get("messageColors")
                .is_some_and(|v| !matches!(v.as_str(), Some("light" | "dark")))
            || s.get("afterArchive")
                .is_some_and(|v| !matches!(v.as_str(), Some("list" | "next" | "previous")))
        {
            return Err("Invalid signature, shortcut, or reading preference.".into());
        }
        self.store.put("meta", "", "settings", &s)?;
        Ok(s)
    }
    pub(super) fn edit_account(&self, aid: &str, method: &str, input: &V) -> Res {
        let mut a = self.account(aid)?;
        match method {
            "updateAccount" => {
                let x = fields(input, &["image", "seed"]);
                if let Some(image) = x["image"].as_str() {
                    let verified = image.len() <= 262144
                        && image
                            .split_once(";base64,")
                            .is_some_and(|(header, payload)| {
                                let Some(expected) = header.strip_prefix("data:") else {
                                    return false;
                                };
                                matches!(expected, "image/png" | "image/jpeg" | "image/webp")
                                    && STANDARD
                                        .decode(payload)
                                        .ok()
                                        .is_some_and(|bytes| mail::raster(&bytes) == Some(expected))
                            });
                    if !verified {
                        return Err("Choose a small PNG, JPEG or WebP picture.".into());
                    }
                }
                remove(&mut a, "image");
                remove(&mut a, "seed");
                merge(&mut a, x);
            }
            "updateAccountDetails" => {
                let name = text_field(input, "name", 100)?;
                if !name.is_empty() {
                    a["name"] = json!(name);
                }
                a["senderName"] = json!(text_field(input, "senderName", 100)?);
            }
            _ => {
                if a["protocol"] != "imap" {
                    return Err("This server manages its own sending addresses.".into());
                }
                let mut seen =
                    BTreeSet::from([a["email"].as_str().unwrap_or("").to_ascii_lowercase()]);
                let mut aliases = vec![];
                for item in array(input)? {
                    let email = text_field(item, "email", 320)?;
                    if !email_ok(&email) || !seen.insert(email.to_ascii_lowercase()) {
                        return Err("Choose a unique, valid alias address.".into());
                    }
                    let known = a["aliases"]
                        .as_array()
                        .and_then(|xs| xs.iter().find(|x| x["id"] == item["id"]));
                    let mut alias = json!({"id":known.and_then(|x|x["id"].as_str()).map(str::to_owned).unwrap_or_else(uid),"email":email});
                    if item.get("name").is_some() {
                        alias["name"] = json!(text_field(item, "name", 100)?);
                    }
                    aliases.push(alias);
                }
                a["aliases"] = json!(aliases);
            }
        }
        self.store.atomic(|| {
            self.store.put("account", aid, aid, &a)?;
            self.store.purge(aid, Some("identities"))
        })?;
        self.account_event()?;
        Ok(json!(self.accounts()?))
    }
    pub(super) async fn refresh(&self) -> Res {
        for c in self.store.list("connection", None)? {
            let _ = self.reconnect(id(&c["connectionId"])?).await;
        }
        for a in self.accounts()? {
            let aid = id(&a["id"])?;
            if a["status"] == "connected" {
                if a["protocol"] == "imap" {
                    let _ = self.provider(aid, "invalidateIndex", json!([])).await;
                }
                let _ = self.cached_read(aid, "mailboxes", json!([]), "").await;
                let _ = self
                    .query(&json!({"view":"inbox","accountId":aid}), &V::Null)
                    .await;
                self.retry_pending(aid).await?;
                self.event(json!({"type":"changed","accountId":aid}));
            }
        }
        Ok(V::Null)
    }
}
