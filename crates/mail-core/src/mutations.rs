use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn plan(
    ms: &V,
    boxes: &V,
    action: &str,
    dest: Option<&str>,
    exclusive: bool,
) -> Res<(V, V, Vec<String>)> {
    let bs = array(boxes)?;
    let role = match action {
        "archive" => Some("archive"),
        "trash" => Some("trash"),
        "restore" | "notSpam" => Some("inbox"),
        "spam" => Some("junk"),
        "move" | "destroy" | "read" | "unread" | "star" | "unstar" => None,
        _ => return Err("Unknown mail action.".into()),
    };
    let destination = if role.is_some() || action == "move" {
        let b = bs
            .iter()
            .find(|b| {
                if action == "move" {
                    dest.is_some_and(|s| b["id"] == s)
                } else {
                    b["role"].as_str() == role
                }
            })
            .ok_or("Choose a destination folder in account settings.")?;
        if b["rights"]["mayAddItems"] != true {
            return Err("The destination folder is read-only.".into());
        }
        Some(id(&b["id"])?)
    } else {
        None
    };
    let mut changes = json!({});
    let mut inverse = json!({});
    let mut destroy = BTreeSet::new();
    for m in array(ms)? {
        let mid = id(&m["id"])?;
        let sources: Vec<_> = bs
            .iter()
            .filter(|b| b["id"].as_str().is_some_and(|k| m["mailboxIds"][k] == true))
            .collect();
        let mut forward = json!({});
        let mut back = json!({});
        if action == "destroy" {
            if !sources.iter().any(|b| b["role"] == "trash") {
                return Err("Only messages in Trash can be permanently deleted.".into());
            }
            if sources
                .iter()
                .any(|b| b["rights"]["mayRemoveItems"] != true)
            {
                return Err("The folder is read-only.".into());
            }
            destroy.insert(mid.to_owned());
            continue;
        }
        let keyword = match action {
            "read" | "unread" => Some(("$seen", "maySetSeen", action == "read")),
            "star" | "unstar" => Some(("$flagged", "maySetKeywords", action == "star")),
            _ => None,
        };
        if let Some((flag, right, wanted)) = keyword {
            if sources.iter().any(|b| b["rights"][right] != true) {
                return Err("Some messages are read-only.".into());
            }
            let current = m["keywords"][flag] == true;
            if current != wanted {
                forward["keywords"][flag] = json!(wanted);
                back["keywords"][flag] = json!(current);
            }
        }
        if let Some(to) = destination {
            let mut removed = false;
            for b in &sources {
                let folder = id(&b["id"])?;
                let leave = match action {
                    "archive" => b["role"] == "inbox",
                    "restore" | "notSpam" => b["role"] == "junk" || b["role"] == "trash",
                    _ => true,
                };
                if folder != to && leave {
                    if b["rights"]["mayRemoveItems"] != true {
                        return Err("Some messages cannot be moved.".into());
                    }
                    forward["mailboxes"][folder] = json!(false);
                    back["mailboxes"][folder] = json!(true);
                    removed = true;
                }
            }
            if m["mailboxIds"][to] != true && (!exclusive || removed) {
                forward["mailboxes"][to] = json!(true);
                back["mailboxes"][to] = json!(false);
            }
        }
        if !forward.as_object().unwrap().is_empty() {
            changes[mid] = forward;
            inverse[mid] = back;
        }
    }
    Ok((changes, inverse, destroy.into_iter().collect()))
}
impl Core {
    pub(super) async fn metadata(&self, aid: &str, method: &str, params: V) -> Res<(V, V)> {
        let a = self.account(aid)?;
        let (ms, state) = if a["protocol"] == "jmap" {
            let reply = self
                .provider(aid, &format!("{method}WithState"), params)
                .await?;
            (reply["messages"].clone(), reply["state"].clone())
        } else {
            (self.provider(aid, method, params).await?, V::Null)
        };
        mail::owned(&ms, aid)?;
        Ok((ms, state))
    }
    fn reflect_changes(
        &self,
        aid: &str,
        current: &V,
        patches: &V,
        destroy: &[String],
        updated: &[V],
    ) -> Res<()> {
        let accepted: BTreeSet<_> = updated.iter().filter_map(V::as_str).collect();
        let threads: BTreeSet<_> = array(current)?
            .iter()
            .filter(|m| m["id"].as_str().is_some_and(|k| accepted.contains(k)))
            .filter_map(|m| m["threadId"].as_str())
            .collect();
        self.store.atomic(|| {
            for tid in threads {
                for kind in ["summary", "conversation"] {
                    let Some(mut item) = self.store.get(kind, aid, tid)? else {
                        continue;
                    };
                    let rows = if kind == "summary" {
                        item["messages"].as_array_mut()
                    } else {
                        item.as_array_mut()
                    };
                    let Some(rows) = rows else { continue };
                    rows.retain(|m| {
                        !m["id"]
                            .as_str()
                            .is_some_and(|k| accepted.contains(k) && destroy.iter().any(|d| d == k))
                    });
                    for m in rows.iter_mut() {
                        let mid = id(&m["id"])?;
                        if !accepted.contains(mid) {
                            continue;
                        }
                        let patch = &patches[mid];
                        for (map, field) in [("mailboxes", "mailboxIds"), ("keywords", "keywords")]
                        {
                            for (key, value) in patch[map].as_object().into_iter().flatten() {
                                if value == true {
                                    m[field][key] = json!(true)
                                } else {
                                    remove(&mut m[field], key);
                                }
                            }
                        }
                    }
                    if rows.is_empty() {
                        self.store.remove(kind, aid, tid)?;
                        continue;
                    }
                    if kind == "summary" {
                        let unread = rows.iter().any(|m| m["keywords"]["$seen"] != true);
                        let starred = rows.iter().any(|m| m["keywords"]["$flagged"] == true);
                        let count = rows.len();
                        let latest = rows
                            .iter()
                            .max_by_key(|m| m["receivedAt"].as_str())
                            .unwrap();
                        let patch = fields(latest, &["subject", "receivedAt", "preview"]);
                        merge(&mut item, patch);
                        item["unread"] = json!(unread);
                        item["starred"] = json!(starred);
                        item["count"] = json!(count);
                    }
                    self.store.put(kind, aid, tid, &item)?;
                }
            }
            self.invalidate(aid)
        })
    }
    async fn mutate_group(
        &self,
        aid: &str,
        ids: &[String],
        action: &str,
        dest: Option<&str>,
    ) -> Res<(usize, Vec<V>, V)> {
        let _lease = self.account_lease(aid).await?;
        let _guard = self.gate("mutation", aid).lock_owned().await;
        let a = self.account(aid)?;
        let boxes = self.provider(aid, "mailboxes", json!([])).await?;
        mail::owned(&boxes, aid)?;
        let (ms, state) = self
            .metadata(aid, "conversationMetadata", json!([ids]))
            .await?;
        let (before, after, destroy) = plan(&ms, &boxes, action, dest, a["protocol"] == "imap")?;
        if destroy.is_empty() && before.as_object().unwrap().is_empty() {
            return Ok((0, vec![], V::Null));
        }
        let reply = self
            .provider(aid, "update", json!([before, destroy, state]))
            .await?;
        let updated = array(&reply["updated"])?;
        self.reflect_changes(aid, &ms, &before, &destroy, updated)?;
        let mut expected = json!({});
        let mut inverse = json!({});
        for v in updated {
            let k = id(v)?;
            if let Some(changes) = before.get(k) {
                expected[k] = changes.clone();
                inverse[k] = after[k].clone();
            }
        }
        let history = if inverse.as_object().unwrap().is_empty() {
            V::Null
        } else {
            json!({"accountId":aid,"expected":expected,"inverse":inverse})
        };
        Ok((updated.len(), array(&reply["failures"])?.clone(), history))
    }
    pub(super) async fn mutate(&self, input: &V) -> Res {
        let action = id(&input["action"])?;
        let mut groups: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for t in array(&input["targets"])? {
            let aid = id(&t["accountId"])?;
            self.account(aid)?;
            groups
                .entry(aid.into())
                .or_default()
                .insert(id(&t["threadId"])?.into());
        }
        let mut changed = 0;
        let mut failures = vec![];
        let mut history = vec![];
        for (aid, group) in groups {
            for ids in group.into_iter().collect::<Vec<_>>().chunks(100) {
                match self
                    .mutate_group(&aid, ids, action, input["mailboxId"].as_str())
                    .await
                {
                    Ok((n, mut errors, undo)) => {
                        changed += n;
                        failures.append(&mut errors);
                        if !undo.is_null() {
                            history.push(undo);
                        }
                    }
                    Err(e) => failures.push(json!(e)),
                }
            }
            self.invalidate(&aid)?;
            self.event(json!({"type":"changed","accountId":aid}));
        }
        let mut result = json!({"changed":changed,"failures":failures});
        if !history.is_empty() {
            let mut undos = self.undos.lock();
            if undos.len() >= 100
                && let Some(key) = undos.keys().next().cloned()
            {
                undos.remove(&key);
            }
            let token = uid();
            undos.insert(token.clone(), history);
            result["undoId"] = json!(token);
        }
        Ok(result)
    }
    pub(super) async fn mutate_all(&self, q: &V, action: &str) -> Res {
        if q["mailboxId"].is_string() && !q["accountId"].is_string() {
            return Err("Choose an account for this folder.".into());
        }
        if let Some(aid) = q["accountId"].as_str() {
            self.account(aid)?;
        }
        let mut targets = vec![];
        for a in self.accounts()? {
            let aid = id(&a["id"])?;
            if q["accountId"].as_str().is_some_and(|v| v != aid) {
                continue;
            }
            let mut pos = 0;
            loop {
                let p = self.provider(aid, "query", json!([q, pos, 100])).await?;
                mail::owned(&p["items"], aid)?;
                if p["incomplete"] == true {
                    return Err(
                        "Wait for this folder to finish indexing before changing all its messages."
                            .into(),
                    );
                }
                for row in array(&p["items"])? {
                    targets.push(json!({"accountId":aid,"threadId":id(&row["id"])?}));
                }
                match p["next"].as_u64() {
                    Some(next) if next > pos => pos = next,
                    Some(_) => return Err("Server returned an invalid cursor.".into()),
                    None => break,
                }
            }
        }
        self.mutate(&json!({"targets":targets,"action":action}))
            .await
    }
    pub(super) async fn undo(&self, key: &str) -> Res {
        let entries = self
            .undos
            .lock()
            .remove(key)
            .ok_or("This change can no longer be undone.")?;
        let mut changed = 0;
        let mut failures = vec![];
        for entry in entries {
            let aid = id(&entry["accountId"])?;
            let _lease = self.account_lease(aid).await?;
            let _guard = self.gate("mutation", aid).lock_owned().await;
            let res = async {
                let ids: Vec<_> = entry["inverse"]
                    .as_object()
                    .ok_or("Invalid undo entry.")?
                    .keys()
                    .collect();
                let (messages, state) = self.metadata(aid, "messages", json!([ids, false])).await?;
                let mut patches = json!({});
                for m in array(&messages)? {
                    let k = id(&m["id"])?;
                    if let Some(expected) = entry["expected"].get(k)
                        && matches_expected(m, expected)
                    {
                        patches[k] = entry["inverse"][k].clone();
                    }
                }
                if patches.as_object().unwrap().is_empty() {
                    return Ok((0, vec![]));
                }
                let response = self
                    .provider(aid, "update", json!([patches, [], state]))
                    .await?;
                let updated = array(&response["updated"])?;
                self.reflect_changes(aid, &messages, &patches, &[], updated)?;
                Ok::<_, String>((updated.len(), array(&response["failures"])?.clone()))
            }
            .await;
            match res {
                Ok((n, mut e)) => {
                    changed += n;
                    failures.append(&mut e);
                }
                Err(e) => failures.push(json!(e)),
            }
            self.invalidate(aid)?;
            self.event(json!({"type":"changed","accountId":aid}));
        }
        Ok(json!({"changed":changed,"failures":failures}))
    }
}
pub(super) fn matches_expected(m: &V, expected: &V) -> bool {
    [("mailboxes", "mailboxIds"), ("keywords", "keywords")]
        .iter()
        .all(|(field, actual)| {
            expected[field]
                .as_object()
                .into_iter()
                .flatten()
                .all(|(k, v)| (m[actual][k] == true) == (v == true))
        })
}
