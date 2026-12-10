use super::*;

const PENDING: &str = "legacyVaultStatus";
const VAULT: &str = "legacyVault";
pub(super) const DEFERRED: &str =
    "Unlock your earlier encryption vault to recover protected drafts and keys.";

pub(super) fn snapshot(
    store: &Store,
    source: &Source,
    docs: &Documents,
    report: &mut Report,
) -> Res<()> {
    if imported(store, "vault", "")? || has_pending_vault(store)? {
        return Ok(());
    }
    let Some((vault, state)) = source.vault(report) else {
        return Ok(());
    };
    if vault.is_null()
        && docs
            .drafts
            .as_ref()
            .and_then(|(_, v)| v.as_array())
            .is_some_and(|ds| ds.iter().any(|d| d["encryption"] == "encrypt"))
    {
        report.problem("The earlier profile has protected drafts but its encryption vault is missing. Restore encryption-vault.json and restart.");
        return Ok(());
    }
    let mode = if vault.is_null() {
        json!("public")
    } else {
        vault["protection"]["mode"].clone()
    };
    // Only the original wrapped key and authenticated ciphertext are staged.
    // These records commit with the content-free draft placeholders. Keeping a
    // separate, small status avoids reading a large vault for every UI query.
    store.put(VAULT, "", "snapshot", &vault)?;
    store.put(VAULT, "", "publicState", &state)?;
    let enabled: Vec<_> = state["identities"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|i| i["enabled"] == true)
        .map(|i| json!([i["accountId"], i["identityId"]]))
        .collect();
    store.put(
        "meta",
        "",
        PENDING,
        &json!({"protection":mode,"id":vault["id"],"enabled":enabled}),
    )
}

pub(crate) fn has_pending_vault(store: &Store) -> Res<bool> {
    Ok(store.get("meta", "", PENDING)?.is_some())
}

pub(crate) fn require_sending_identity(store: &Store, account: &str, identity: &str) -> Res<()> {
    let identity = json!([account, identity]);
    if store.get("meta", "", PENDING)?.is_some_and(|p| {
        p["enabled"]
            .as_array()
            .is_some_and(|list| list.contains(&identity))
    }) {
        return Err(
            "Unlock the earlier encryption vault before sending with this protected identity."
                .into(),
        );
    }
    Ok(())
}

pub(crate) fn status(store: &Store, mut status: V) -> Res<V> {
    if let Some(pending) = store.get("meta", "", PENDING)? {
        status["nativeVault"] = status["vault"].clone();
        status["vault"] = json!("locked");
        status["protection"] = if pending["protection"] == "public" {
            json!("password")
        } else {
            pending["protection"].clone()
        };
        status["legacyProtection"] = pending["protection"].clone();
        status["legacyMessage"] = if pending["protection"] == "public" {
            json!(
                "Protect your imported contact keys with your system keyring or a vault password of at least 10 characters."
            )
        } else {
            json!(DEFERRED)
        };
    }
    Ok(status)
}

pub(crate) fn unlock(core: &Core, password: &V) -> Res<()> {
    unlock_with(
        &core.store,
        password.as_str().filter(|s| !s.is_empty()),
        &connections::SystemCredentials,
    )
}

pub(super) fn automatic(store: &Store, backend: &dyn connections::Credentials) -> Res<()> {
    if store
        .get("meta", "", PENDING)?
        .is_some_and(|p| p["protection"] == "os" || p["protection"] == "public")
    {
        // OS or native keyrings can be locked. Keep the staged snapshot for the
        // next launch or explicit unlock. Never block unrelated mail on this.
        let _ = unlock_with(store, None, backend);
    }
    Ok(())
}

pub(super) fn unlock_with(
    store: &Store,
    password: Option<&str>,
    backend: &dyn connections::Credentials,
) -> Res<()> {
    if store.get("meta", "", "legacyDeliveryVerified")? != Some(V::Bool(true)) {
        return Err("Repair the earlier submission records before unlocking protected drafts. Earlier deliveries must be verified first.".into());
    }
    let Some(vault) = store.get(VAULT, "", "snapshot")? else {
        return Err(
            "The earlier vault snapshot is missing. Restore the earlier profile and restart."
                .into(),
        );
    };
    let state = store.get(VAULT, "", "publicState")?.unwrap_or(V::Null);
    let root = store.dir.parent().ok_or("Missing profile directory.")?;
    match import_snapshot(store, &vault, &state, password, backend, root) {
        Ok(()) => Ok(()),
        Err(error) => {
            // The user may have repaired their original file after a snapshot
            // was staged. Authenticate the replacement before changing anything.
            // A different profile's vault can never satisfy these placeholders.
            let Some((corrected, public)) = Source::new(root).vault(&mut Report::default()) else {
                return Err(error);
            };
            if corrected["id"] != vault["id"] || (corrected == vault && public == state) {
                return Err(error);
            }
            import_snapshot(store, &corrected, &public, password, backend, root)
        }
    }
}

fn import_snapshot(
    store: &Store,
    vault: &V,
    state: &V,
    password: Option<&str>,
    backend: &dyn connections::Credentials,
    root: &Path,
) -> Res<()> {
    let os = vault["protection"]["mode"] == "os";
    let key = if os {
        let opened = backend.open(root, &json!({"vaultKey":vault["protection"]["key"]}))
            .ok_or("Unlock your OS credential store and enable the inlark Electron migration helper to recover this vault.")?;
        Some(
            opened["vaultKey"]
                .as_str()
                .ok_or("Could not unlock the original vault key.")?
                .to_owned(),
        )
    } else {
        None
    };
    let output =
        inlark_security::import_legacy(&store.dir, vault, state, password, key.as_deref())?;
    store.atomic(|| apply(store, &output))
}

fn apply(store: &Store, output: &V) -> Res<()> {
    let mut owners: BTreeMap<String, String> = BTreeMap::new();
    let mut needed = BTreeSet::new();
    let mut count = 0;
    for draft in crate::array(&output["drafts"])? {
        let aid = id(&draft["accountId"])?;
        let key = id(&draft["id"])?;
        if !imported(store, "account", aid)? {
            return Err("A protected draft belongs to an unresolved account. Restore the account and unlock the vault again.".into());
        }
        if store.get("account", aid, aid)?.is_none() {
            continue;
        }
        let existing = store.find("draft", key)?;
        let placeholder = existing
            .as_ref()
            .is_some_and(|(owner, d)| owner == aid && d["legacyLocked"] == true);
        let journal = store.find("journal", key)?;
        if journal.as_ref().is_some_and(|(owner, _)| owner != aid) {
            return Err(
                "A protected draft has a conflicting delivery record. The vault is preserved."
                    .into(),
            );
        }
        if journal
            .as_ref()
            .is_some_and(|(_, j)| j["state"] == "sent" || j["dismissed"] == true)
        {
            if placeholder {
                store.remove("draft", aid, key)?;
            }
            continue;
        }
        // A more recent unprotected draft, native edit, or deletion takes precedence.
        if !placeholder && (existing.is_some() || imported(store, "draft", key)?) {
            continue;
        }
        if journal.is_none()
            && matches!(
                draft["status"].as_str(),
                Some("sending" | "uncertain" | "sent")
            )
        {
            let state = if draft["status"] == "sent" {
                "sent"
            } else {
                "uncertain"
            };
            store.put("journal", aid, key, &json!({"state":state,"subject":"","at":draft["updatedAt"],"accountId":aid,"draftId":key}))?;
            mark(store, "journal", key)?;
            if state == "sent" {
                mark(store, "draft", key)?;
                if placeholder {
                    store.remove("draft", aid, key)?;
                }
                continue;
            }
        }
        let mut row = fields(
            draft,
            &[
                "id",
                "accountId",
                "identityId",
                "updatedAt",
                "encryption",
                "serverId",
                "sealed",
                "status",
            ],
        );
        if !row["sealed"].is_object() {
            return Err("The imported draft was not sealed.".into());
        }
        row["stageIds"] = draft["attachmentIds"].clone();
        if let Some((_, stub)) = &existing {
            row["status"] = stub["status"].clone();
        }
        merge(
            &mut row,
            json!({"subject":"","text":"","html":"","to":[],"cc":[],"bcc":[],"attachments":[]}),
        );
        for a in crate::array(&draft["attachmentIds"])? {
            let stage = id(a)?.to_owned();
            if owners
                .insert(stage.clone(), aid.into())
                .is_some_and(|other| other != aid)
            {
                return Err("A protected attachment belongs to more than one account. The vault is preserved.".into());
            }
            needed.insert(stage);
        }
        store.put("draft", aid, key, &row)?;
        mark(store, "draft", key)?;
        count += 1;
    }
    // A snapshot without a matching authenticated record must never replace
    // an outstanding protected stub with an editable empty draft.
    for row in store.list("draft", None)? {
        if row["legacyLocked"] == true {
            return Err("A protected draft is missing from the earlier vault. Restore its matching vault snapshot and try again.".into());
        }
    }
    for stage in crate::array(&output["stages"])? {
        let key = id(&stage["id"])?;
        let owner = owners.get(key).map(String::as_str).unwrap_or("");
        if store.find("stage", key)?.is_some() || !stage["sealed"].is_object() {
            return Err(
                "A protected attachment has conflicting native data. The vault is preserved."
                    .into(),
            );
        }
        store.put("stage", owner, key, &fields(stage, &["id", "sealed"]))?;
        mark(store, "stage", key)?;
        needed.remove(key);
    }
    if !needed.is_empty() {
        return Err("A protected attachment is missing. The vault is preserved.".into());
    }
    let mut report = store.get("meta", "", REPORT)?.unwrap_or_else(|| json!({}));
    report["importedDrafts"] = json!(report["importedDrafts"].as_u64().unwrap_or(0) + count);
    if let Some(warnings) = report["warnings"].as_array_mut() {
        warnings.retain(|v| v != DEFERRED);
    }
    store.put("meta", "", REPORT, &report)?;
    mark(store, "vault", "")?;
    store.purge("", Some(VAULT))?;
    store.remove("meta", "", PENDING)
}
