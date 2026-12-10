use super::*;
use std::{
    io::{Read, Write},
    path::Path,
};

impl Settings {
    pub(super) fn pick_file(
        &mut self,
        limit: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Vec<u8>, &mut Window, &mut Context<Self>) -> Result<(), String>
        + 'static,
    ) {
        self.busy = Some("Choosing a file…");
        self.error.clear();
        self.notice.clear();
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(w, async move |view, c| {
            let result = async {
                let paths = receiver
                    .await
                    .map_err(|_| "File picker closed unexpectedly.")?
                    .map_err(|_| "Could not open the file picker.")?;
                let Some(path) = paths.and_then(|mut paths| paths.pop()) else {
                    return Ok(None);
                };
                c.background_executor()
                    .spawn(async move {
                        let file =
                            std::fs::File::open(path).map_err(|_| "Could not open that file.")?;
                        let metadata = file
                            .metadata()
                            .map_err(|_| "Could not read the file details.")?;
                        if !metadata.is_file() || metadata.len() > limit {
                            return Err("Choose a smaller, regular file.".to_owned());
                        }
                        let mut data = Vec::new();
                        file.take(limit + 1)
                            .read_to_end(&mut data)
                            .map_err(|_| "Could not read that file.")?;
                        if data.len() as u64 > limit {
                            return Err("This file is too large.".into());
                        }
                        Ok(Some(data))
                    })
                    .await
            }
            .await;
            let _ = view.update_in(c, |v, w, c| {
                v.busy = None;
                match result {
                    Ok(Some(data)) => {
                        if let Err(e) = done(v, data, w, c) {
                            v.error = e;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => v.error = e,
                }
                c.notify();
            });
        })
        .detach();
    }

    fn save_file(
        &mut self,
        name: &str,
        data: String,
        w: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.busy = Some("Saving file…");
        cx.notify();
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let receiver = cx.prompt_for_new_path(&home, Some(name));
        cx.spawn_in(w, async move |view, c| {
            let result: Result<bool, String> = async {
                let Some(path) = receiver
                    .await
                    .map_err(|_| "File picker closed unexpectedly.")?
                    .map_err(|_| "Could not open the save dialog.")?
                else {
                    return Ok(false);
                };
                c.background_executor()
                    .spawn(async move {
                        let dir = path.parent().unwrap_or(Path::new("."));
                        let mut file = tempfile::NamedTempFile::new_in(dir)
                            .map_err(|_| "Could not create the file in this folder.")?;
                        file.write_all(data.as_bytes())
                            .and_then(|_| file.as_file().sync_all())
                            .map_err(
                                |_| "The file could not be written. Check available disk space.",
                            )?;
                        file.persist(&path)
                            .map_err(|_| "Could not save the requested file.")?;
                        Ok(true)
                    })
                    .await
            }
            .await;
            let _ = view.update_in(c, |v, w, c| {
                v.busy = None;
                match result {
                    Ok(true) => done(v, w, c),
                    Ok(false) => {}
                    Err(e) => v.error = e,
                }
                c.notify();
            });
        })
        .detach();
    }

    pub(super) fn key_fields(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.field("vault_password", "Vault password", "", w, cx);
        self.field("key_password", "Key file password", "", w, cx);
        self.field("backup_confirm", "Confirm backup password", "", w, cx);
        self.field("transfer_code", "Setup code", "", w, cx);
        self.field("contact_email", "contact@example.com", "", w, cx);
    }

    pub(super) fn load_keys(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.rpc(
            "Loading encryption status…",
            "encryptionStatus",
            json!([]),
            w,
            cx,
            |v, status, w, c| {
                v.keys = status;
                if v.identities.is_empty() && v.keys["vault"] != "locked" {
                    v.select_account(0, w, c);
                }
            },
        );
    }

    fn accept_key_status(&mut self, status: Value, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(
            status["vault"].as_str(),
            Some("unlocked" | "locked" | "absent")
        ) {
            self.error = "The service did not return the key status.".into();
            return;
        }
        self.keys = status;
        self.key_confirmation = None;
        self.key_fields(w, cx);
    }

    pub(super) fn unlock(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.keys["vault"] != "locked" {
            return;
        }
        let password = self.value("vault_password", cx);
        self.rpc(
            "Unlocking vault…",
            "unlockEncryption",
            if password.is_empty() {
                json!([])
            } else {
                json!([password])
            },
            w,
            cx,
            |v, status, w, c| {
                let migrated = v.keys.get("legacyProtection").is_some();
                v.accept_key_status(status, w, c);
                if migrated {
                    c.emit(ScreenEvent::AccountsChanged);
                    c.emit(ScreenEvent::Refresh);
                }
                if v.identities.is_empty() {
                    v.select_account(0, w, c);
                }
            },
        );
    }

    fn create_key(
        &mut self,
        action: &'static str,
        import: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(identity) = self.identities.get(self.identity) else {
            return;
        };
        let mut input =
            json!({"accountId":identity["accountId"],"identityId":identity["id"],"action":action});
        let vault = self.value("vault_password", cx);
        if !vault.is_empty() {
            input["password"] = json!(vault);
        }
        if !import {
            self.rpc(
                "Setting up encryption…",
                "setupEncryption",
                json!([input]),
                w,
                cx,
                |v, status, w, c| v.accept_key_status(status, w, c),
            );
            return;
        }
        let transfer = action == "transfer";
        if transfer {
            let code = self.value("transfer_code", cx);
            let Some(code) = super::model::setup_code(&code) else {
                self.error = "Enter the 36-digit code from the other device.".into();
                cx.notify();
                return;
            };
            input["code"] = json!(code);
            input["action"] = json!("import");
        } else {
            input["keyPassword"] = json!(self.value("key_password", cx));
            if action == "replace" {
                input["importReplacement"] = json!(true);
            }
        }
        self.pick_file(1024 * 1024, w, cx, move |v, data, w, c| {
            let armor = String::from_utf8(data)
                .map_err(|_| "Choose an ASCII-armored key or a Setup Message.")?;
            input["keyData"] = json!(armor);
            if transfer {
                v.rpc(
                    "Importing Setup Message…",
                    "transferEncryption",
                    json!([input]),
                    w,
                    c,
                    |v, _, w, c| {
                        v.key_fields(w, c);
                        v.load_keys(w, c);
                    },
                );
            } else {
                v.rpc(
                    "Importing key…",
                    "setupEncryption",
                    json!([input]),
                    w,
                    c,
                    |v, status, w, c| v.accept_key_status(status, w, c),
                );
            }
            Ok(())
        });
    }

    fn export_key(
        &mut self,
        kind: &'static str,
        fp: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == "transfer" {
            let Some(identity) = self.identities.get(self.identity) else {
                return;
            };
            let input = json!({"accountId":identity["accountId"],"identityId":identity["id"],"action":"export"});
            self.rpc(
                "Creating Setup Message…",
                "transferEncryption",
                json!([input]),
                w,
                cx,
                |v, result, w, c| {
                    let Some((code, data)) = result["code"]
                        .as_str()
                        .zip(result["data"].as_str())
                        .filter(|(code, data)| !code.is_empty() && !data.is_empty())
                    else {
                        v.error = "The service did not return a Setup Message and code.".into();
                        return;
                    };
                    let code = code.to_owned();
                    v.save_file(
                        "inlark-setup-message.eml",
                        data.to_owned(),
                        w,
                        c,
                        move |v, _, _| {
                            v.transfer_code = Some(code);
                            v.key_confirmation = None;
                        },
                    );
                },
            );
            return;
        }
        let mut params = json!([fp, kind]);
        if kind == "backup" {
            let password = self.value("key_password", cx);
            if password.chars().count() < 10 || password != self.value("backup_confirm", cx) {
                self.error =
                    "Enter the same backup password of at least 10 characters in both fields."
                        .into();
                cx.notify();
                return;
            }
            params = json!([fp, kind, password]);
        }
        self.rpc(
            "Exporting key…",
            "exportEncryptionKey",
            params,
            w,
            cx,
            move |v, data, w, c| {
                let Some(armor) = data.as_str().filter(|s| !s.is_empty()) else {
                    v.error = "The service did not return a key file.".into();
                    return;
                };
                v.save_file(
                    if kind == "backup" {
                        "inlark-key-backup.asc"
                    } else {
                        "inlark-public-key.asc"
                    },
                    armor.to_owned(),
                    w,
                    c,
                    move |v, w, c| {
                        if kind == "backup" {
                            v.key_fields(w, c);
                            v.rpc(
                                "Recording backup…",
                                "completeEncryptionBackup",
                                json!([fp]),
                                w,
                                c,
                                |v, status, w, c| {
                                    v.accept_key_status(status, w, c);
                                    v.notice = "Key backup saved.".into();
                                },
                            );
                        } else {
                            v.notice = "Public key saved.".into();
                        }
                    },
                );
            },
        );
    }

    fn contacts(&self, s: Skin, cx: &Context<Self>) -> Div {
        let mut content = section("Contact keys", s)
            .child(self.input("contact_email", "Look up a contact’s public key", s))
            .child(row().child(act("find-contact", "Find keys", cx, |v, w, c| {
                let email = v.value("contact_email", c).trim().to_owned();
                if !super::model::valid_address(&email) {
                    v.error = "Enter a valid contact email address.".into();
                    c.notify();
                    return;
                }
                v.contact_keys.clear();
                v.confirm_contact = None;
                v.rpc(
                    "Finding contact keys…",
                    "discoverEncryptionKeys",
                    json!([email, true]),
                    w,
                    c,
                    |v, keys, _, _| {
                        v.contact_keys = items(&keys).to_vec();
                        if v.contact_keys.is_empty() {
                            v.notice = "No public key found.".into();
                        }
                    },
                );
            })));
        for (i, key) in self.contact_keys.iter().enumerate() {
            let email = string(key, "email");
            let fp = string(key, "fingerprint");
            let confirmed = self.confirm_contact == Some(i);
            content=content.child(stack().child(email.clone()).child(help(fp.clone(),s))
                .child(if key["confirmed"]==true {help("Fingerprint verified",s).into_any_element()}
                    else if key["usable"]!=true {help("This key cannot be used for encryption.",s).into_any_element()}
                    else if confirmed {
                        row().child(help("Compare this fingerprint with your contact through a trusted channel.",s))
                            .child(act(format!("verify-{i}"),"Fingerprints match",cx,move|v,w,c|{
                                v.rpc("Accepting key…","acceptEncryptionKey",json!([email,fp,true]),w,c,|v,data,w,c|{
                                    v.contact_keys.clear();v.confirm_contact=None;v.accept_key_status(data,w,c);v.notice="Contact key verified.".into();
                                });
                            }).primary()).into_any_element()
                    }else{act(format!("review-key-{i}"),"Verify fingerprint…",cx,move|v,_,c|{v.confirm_contact=Some(i);c.notify();}).into_any_element()}));
        }
        content
    }

    pub(super) fn encryption(&self, s: Skin, cx: &Context<Self>) -> Div {
        let mut body = stack()
            .child(heading("Encryption", s))
            .child(help("Manage OpenPGP keys for your sending addresses.", s))
            .child(self.identity_list(s, cx));
        if self.keys.is_null() {
            return body.child(
                act("reload-keys", "Retry loading key status", cx, |v, w, c| {
                    v.load_keys(w, c)
                })
                .disabled(self.busy.is_some()),
            );
        }
        if self.bootstrap["demo"] == true {
            return body.child(help(
                "Key management requires a connected account. This is demo mail.",
                s,
            ));
        }
        let vault = string(&self.keys, "vault");
        if vault == "locked" {
            body = body.child(section("Vault locked", s));
            if let Some(message) = self.keys["legacyMessage"].as_str() {
                body = body.child(help(message.to_owned(), s));
            }
            if self.keys["protection"] == "password" {
                body = body.child(self.input("vault_password", "Vault password", s));
            }
            return body.child(
                row().child(act("unlock", "Unlock vault", cx, |v, w, c| v.unlock(w, c)).primary()),
            );
        }
        if vault == "absent" {
            body=body.child(section("Protect your keys",s)
                .child(help("Choose a vault password of at least 10 characters or leave it empty to use your system keyring.",s))
                .child(self.input("vault_password","Vault password",s)));
        } else {
            body = body.child(row().child(help("Vault unlocked", s)).child(act(
                "lock",
                "Lock vault",
                cx,
                |v, w, c| {
                    v.rpc(
                        "Locking vault…",
                        "lockEncryption",
                        json!([]),
                        w,
                        c,
                        |v, _, w, c| {
                            v.keys = Value::Null;
                            v.contact_keys.clear();
                            v.transfer_code = None;
                            v.key_fields(w, c);
                            v.load_keys(w, c);
                        },
                    );
                },
            )));
        }
        let Some(identity) = self.identities.get(self.identity) else {
            return body;
        };
        let own = items(&self.keys["identities"])
            .iter()
            .find(|i| i["accountId"] == identity["accountId"] && i["identityId"] == identity["id"]);
        if let Some(own) = own {
            let fp = string(own, "fingerprint");
            let enabled = own["enabled"] == true;
            let prefer = own["prefer"] == true;
            let mut active = section("Current key", s).child(help(fp.clone(), s));
            let summary = items(&self.keys["keys"])
                .iter()
                .find(|k| k["fingerprint"] == fp && k["email"] == identity["email"]);
            let usable = summary.is_some_and(|k| k["usable"] == true);
            if let Some(summary) = summary {
                if let Some(problem) = summary["problem"].as_str() {
                    active = active.child(help(format!("Key status · {problem}"), s));
                }
                active = active.child(help(
                    match summary["backup"].as_str() {
                        Some("done") => "Encrypted backup saved",
                        Some("postponed") => "Backup postponed",
                        _ => "Back up this key to recover encrypted mail if you lose this device.",
                    },
                    s,
                ));
                if summary["backup"] == "needed" {
                    let fp = fp.clone();
                    active = active.child(
                        row().child(
                            act("postpone-backup", "Remind me later", cx, move |v, w, c| {
                                v.rpc(
                                    "Saving backup preference…",
                                    "postponeEncryptionBackup",
                                    json!([fp]),
                                    w,
                                    c,
                                    |v, status, w, c| v.accept_key_status(status, w, c),
                                );
                            })
                            .ghost(),
                        ),
                    );
                }
            }
            for (id, label, a, b, selected) in [
                ("enable-key", "Enable encryption", !enabled, prefer, enabled),
                (
                    "prefer-key",
                    "Prefer encrypted mail",
                    enabled,
                    !prefer,
                    prefer,
                ),
            ] {
                let args = json!([identity["accountId"], identity["id"], a, b]);
                active = active.child(
                    row().justify_between().child(label).child(
                        act(
                            id,
                            if selected { "On" } else { "Off" },
                            cx,
                            move |v, w, c| {
                                v.rpc(
                                    "Saving key preference…",
                                    "setEncryptionPreference",
                                    args.clone(),
                                    w,
                                    c,
                                    |v, data, w, c| v.accept_key_status(data, w, c),
                                );
                            },
                        )
                        .selected(selected)
                        .disabled(!usable || id == "prefer-key" && !enabled || self.busy.is_some()),
                    ),
                );
            }
            if let Some(code) = &self.transfer_code {
                active=active.child(section("Enter this code on your other device",s).child(heading(code.clone(),s))
                    .child(help("Keep the setup code separate from the file. Anyone with both can use your private key.",s))
                    .child(act("hide-transfer","Done",cx,|v,_,c|{v.transfer_code=None;c.notify();})));
            }
            let mut actions = row();
            for (id, label) in [
                ("public", "Export public key…"),
                ("backup", "Back up key…"),
                ("transfer", "Move to another device…"),
                ("replace", "Replace key…"),
                ("revoke", "Revoke key…"),
            ] {
                let fp = fp.clone();
                actions = actions.child(act(id, label, cx, move |v, w, c| {
                    if id == "public" || id == "transfer" {
                        v.export_key(id, fp.clone(), w, c);
                    } else {
                        v.key_confirmation = Some(id);
                        v.error.clear();
                        c.notify();
                    }
                }));
            }
            active = active.child(actions);
            match self.key_confirmation {
                Some("backup")=>{
                    let fp=fp.clone();
                    active=active.child(section("Save an encrypted backup",s).child(self.input("key_password","Backup password",s))
                        .child(self.input("backup_confirm","Confirm backup password",s))
                        .child(act("export-backup","Choose backup location…",cx,move|v,w,c|v.export_key("backup",fp.clone(),w,c)).primary()));
                }
                Some("replace")=>active=active.child(section("Replace this address’s key?",s)
                    .child(help("Contacts will see a new fingerprint. Your current key stays available for older mail.",s))
                    .child(self.input("key_password","Password for imported key (if any)",s))
                    .child(row().child(act("replace-new","Create replacement",cx,|v,w,c|v.create_key("replace",false,w,c)))
                        .child(act("replace-file","Import replacement…",cx,|v,w,c|v.create_key("replace",true,w,c))))),
                Some("revoke")=>active=active.child(section("Revoke this key?",s).child(help("Contacts who receive the revocation will stop encrypting new mail to this key.",s))
                    .child(act("revoke-confirm","Revoke key",cx,move|v,w,c|{
                        v.rpc("Revoking key…","revokeEncryptionKey",json!([fp]),w,c,|v,data,w,c|v.accept_key_status(data,w,c));
                    }).danger())),
                _=>{}
            }
            if self.key_confirmation.is_some() {
                active = active.child(
                    row().child(
                        act("cancel-key-action", "Cancel", cx, |v, w, c| {
                            v.key_confirmation = None;
                            v.key_fields(w, c);
                            c.notify();
                        })
                        .ghost(),
                    ),
                );
            }
            body = body.child(active);
            if self.key_confirmation.is_none() {
                body = body.child(
                    section("Older mail", s)
                        .child(self.input("key_password", "Key file password (if any)", s))
                        .child(row().child(act(
                            "historical",
                            "Import an older key…",
                            cx,
                            |v, w, c| v.create_key("historical", true, w, c),
                        ))),
                );
            }
        } else {
            body = body.child(
                section("Set up encryption", s)
                    .child(
                        row().child(
                            act("generate-key", "Create a new key", cx, |v, w, c| {
                                v.create_key("create", false, w, c)
                            })
                            .primary(),
                        ),
                    )
                    .child(self.input("key_password", "Existing key file password (if any)", s))
                    .child(row().child(act(
                        "import-key",
                        "Import a private key…",
                        cx,
                        |v, w, c| v.create_key("import", true, w, c),
                    )))
                    .child(self.input(
                        "transfer_code",
                        "36-digit setup code from another device",
                        s,
                    ))
                    .child(row().child(act(
                        "import-transfer",
                        "Import Setup Message…",
                        cx,
                        |v, w, c| v.create_key("transfer", true, w, c),
                    ))),
            );
        }
        if vault == "unlocked" {
            body = body.child(self.contacts(s, cx));
        }
        body
    }
}
