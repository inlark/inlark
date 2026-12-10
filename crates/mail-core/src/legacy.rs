//! Read-only import of Electron's versioned JsonStore at <userData>/mail.
//! Record receipts survive account/draft deletion. Retrying a damaged document or
//! a locked keyring must never resurrect a discarded draft or overwrite an edit.
mod connections;
mod drafts;
mod protected;
mod source;
pub(super) use protected::{has_pending_vault, require_sending_identity, status, unlock};

use super::{Core, Res, Store, V, defaults, fields, id, json, merge};
use source::{Documents, Source};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const RECEIPT: &str = "legacyImported";
const REPORT: &str = "legacyImport";

pub(super) fn import(core: &Core, root: &Path) -> Res<()> {
    import_with(&core.store, root, &connections::SystemCredentials)?;
    protected::automatic(&core.store, &connections::SystemCredentials)
}

#[derive(Default)]
struct Report {
    warnings: BTreeSet<String>,
    notes: BTreeSet<String>,
    retry: bool,
    accounts: usize,
    drafts: usize,
}

impl Report {
    fn problem(&mut self, message: impl Into<String>) {
        self.retry = true;
        self.warnings.insert(message.into());
    }
}

fn receipt_key(kind: &str, item: &str) -> String {
    json!([kind, item]).to_string()
}

fn imported(store: &Store, kind: &str, item: &str) -> Res<bool> {
    Ok(store.get(RECEIPT, "", &receipt_key(kind, item))?.is_some())
}

fn mark(store: &Store, kind: &str, item: &str) -> Res<()> {
    store.put(RECEIPT, "", &receipt_key(kind, item), &V::Bool(true))
}

fn import_with(store: &Store, root: &Path, credentials: &dyn connections::Credentials) -> Res<()> {
    let previous = store.get("meta", "", REPORT)?.unwrap_or(V::Null);
    let complete = previous["complete"] == true;
    if complete
        && previous["credentialConnectionIds"]
            .as_array()
            .is_none_or(Vec::is_empty)
    {
        return Ok(());
    }

    let mut report = Report {
        notes: previous["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(V::as_str)
            .map(str::to_owned)
            .collect(),
        accounts: previous["importedAccounts"].as_u64().unwrap_or(0) as usize,
        drafts: previous["importedDrafts"].as_u64().unwrap_or(0) as usize,
        ..Default::default()
    };
    if complete {
        let connections = store.list("connection", None)?;
        if !connections
            .iter()
            .any(|c| c["legacyCredentialSlot"].is_string())
        {
            return save_report(store, &report, &connections::pending(store)?);
        }
    }
    let source = Source::new(root);
    let docs = Documents::load(&source, complete, &mut report);
    if !docs.present && previous.is_null() && report.warnings.is_empty() {
        return Ok(());
    }

    // The slot reservation and native rows commit before writing the OS keyring.
    // After a crash the same pending slot can be filled safely on the next launch.
    if !complete {
        store.atomic(|| {
            if let Some((version, data)) = &docs.connections {
                connections::import_accounts(store, *version, data, &mut report)?;
            }
            if let Some((_, data)) = &docs.settings {
                import_settings(store, data, &mut report)?;
            }
            protected::snapshot(store, &source, &docs, &mut report)?;
            drafts::import(store, &source, &docs, &mut report)?;
            let pending = connections::pending(store)?;
            save_report(store, &report, &pending)
        })?;
    }

    if let Some((version, records)) = &docs.connections {
        connections::restore(store, root, *version, records, credentials)?;
    }
    let pending = connections::pending(store)?;
    store.atomic(|| save_report(store, &report, &pending))
}

fn save_report(store: &Store, report: &Report, pending: &[String]) -> Res<()> {
    let mut warnings = report
        .warnings
        .union(&report.notes)
        .cloned()
        .collect::<BTreeSet<_>>();
    if has_pending_vault(store)? {
        warnings.insert(protected::DEFERRED.to_owned());
    }
    let next = json!({
        "complete": !report.retry, "importedAccounts": report.accounts, "importedDrafts": report.drafts,
        "warnings": warnings, "notes": report.notes,
        "credentialConnectionIds": pending,
    });
    if store.get("meta", "", REPORT)?.as_ref() != Some(&next) {
        store.put("meta", "", REPORT, &next)?;
    }
    Ok(())
}

fn import_settings(store: &Store, raw: &V, report: &mut Report) -> Res<()> {
    if imported(store, "settings", "")? {
        return Ok(());
    }
    if store.get("meta", "", "settings")?.is_some() {
        return mark(store, "settings", "");
    }
    let Some(settings) = raw.as_object() else {
        report.problem(
            "Earlier settings could not be read. The original settings.json was preserved.",
        );
        return Ok(());
    };
    let mut out = defaults();
    for (key, value) in settings {
        let valid = match key.as_str() {
            "theme" => matches!(value.as_str(), Some("light" | "dark" | "system")),
            "remoteImages" | "notifications" | "autoCopyAuth" | "closeToTray"
            | "systemTitleBar" => value.is_boolean(),
            "messageColors" => matches!(value.as_str(), Some("light" | "dark")),
            "afterArchive" => matches!(value.as_str(), Some("next" | "previous" | "list")),
            "undoSendSeconds" => matches!(value.as_u64(), Some(0 | 5 | 10 | 20 | 30)),
            "defaultAccountId" => id(value).is_ok(),
            "signatures" => value
                .as_object()
                .is_some_and(|m| m.values().all(V::is_string)),
            "htmlSignatures" => value
                .as_object()
                .is_some_and(|m| m.values().all(V::is_boolean)),
            "shortcuts" => value.as_object().is_some_and(|m| {
                m.values().all(|bindings| {
                    bindings.as_array().is_some_and(|xs| {
                        xs.iter().all(|chord| {
                            chord
                                .as_array()
                                .is_some_and(|keys| keys.iter().all(V::is_string))
                        })
                    })
                })
            }),
            _ => continue,
        };
        if !valid {
            report.problem(format!("Earlier settings.json contains an invalid {key} preference. Your settings were preserved for recovery."));
            return Ok(());
        }
        out[key] = value.clone();
    }
    store.put("meta", "", "settings", &out)?;
    mark(store, "settings", "")
}

#[cfg(test)]
mod tests;
