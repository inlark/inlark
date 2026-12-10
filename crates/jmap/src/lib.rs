//! Account-scoped JMAP Mail and Submission transport for the native mail service.
mod messages;
mod operations;
mod submission;
mod transport;

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};
use transport::{MAIL, Session};

type JmapResult<T> = Result<T, String>;
type StateMap = BTreeMap<String, String>;
static STATES: LazyLock<Mutex<StateMap>> = LazyLock::new(|| Mutex::new(StateMap::new()));

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}
fn required<'a>(object: &'a Value, key: &str) -> JmapResult<&'a str> {
    nonempty(&object[key]).ok_or_else(|| format!("Missing or invalid {key}."))
}
fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn list(value: &Value) -> JmapResult<&Vec<Value>> {
    value["list"]
        .as_array()
        .ok_or_else(|| "Missing JMAP object list.".into())
}
fn ids(value: &Value) -> JmapResult<Vec<String>> {
    let list = value.as_array().ok_or("Expected an array of IDs.")?;
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for value in list {
        let id = nonempty(value).ok_or("Expected a non-empty ID.")?;
        if seen.insert(id) {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}
fn arg(params: &Value, idx: usize) -> JmapResult<&str> {
    nonempty(&params[idx]).ok_or_else(|| "Missing command argument.".into())
}
fn state_key(a: &Value) -> String {
    json!([
        a["profileDirectory"],
        a["connectionId"],
        a["remoteId"],
        a["config"]["serverUrl"],
        a["config"]["username"]
    ])
    .to_string()
}
fn note_state(a: &Value, state: &Value) {
    if let Some(state) = nonempty(state) {
        STATES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(state_key(a), state.to_owned());
    }
}

impl Session<'_> {
    fn accounts(&self) -> JmapResult<Value> {
        let connection = required(self.account, "connectionId")?;
        let colors = [
            "#a69aef", "#7caee4", "#6fc0cc", "#83bba8", "#d9bd6a", "#e7ae7c", "#d491ac", "#e58f8f",
        ];
        let mut items = Vec::new();
        for (remote, data) in self.data["accounts"]
            .as_object()
            .ok_or("Missing JMAP accounts.")?
        {
            if !data["accountCapabilities"][MAIL].is_object() {
                continue;
            }
            let email = nonempty(&self.data["username"])
                .unwrap_or(string(&self.account["config"]["username"]));
            let name = nonempty(&self.account["name"])
                .or(nonempty(&data["name"]))
                .unwrap_or(email);
            let mut account = json!({"id":json!([connection,remote]).to_string(),"connectionId":connection,"remoteId":remote,"name":name,"email":email,
                "color":colors[items.len()%colors.len()],"status":"connected","protocol":"jmap"});
            if let Some(name) = nonempty(&self.account["senderName"]) {
                account["senderName"] = json!(name);
            }
            items.push(account);
        }
        if items.is_empty() {
            return Err("This login has no JMAP Mail accounts.".into());
        }
        Ok(json!(items))
    }

    async fn mailboxes(&self) -> JmapResult<Vec<Value>> {
        let response = self.invoke("Mailbox/get", json!({})).await?;
        list(&response)?.iter().map(|m| Ok(json!({
            "accountId":self.account["id"], "id":required(m,"id")?, "name":m["name"],"role":m["role"],
            "parentId":m["parentId"],"rights":m["myRights"],"unreadEmails":m["unreadEmails"],"totalEmails":m["totalEmails"],
        }))).collect()
    }
    async fn identities(&self) -> JmapResult<Vec<Value>> {
        if !self.has_submission() {
            return Ok(Vec::new());
        }
        let response = self.invoke("Identity/get", json!({})).await?;
        list(&response)?.iter().map(|i| {
            let mut identity = json!({"id":required(i,"id")?,"accountId":self.account["id"],"email":required(i,"email")?,
                "name": nonempty(&self.account["senderName"]).unwrap_or(string(&i["name"]))});
            for key in ["mayDelete","textSignature","htmlSignature"] {
                if !i[key].is_null() { identity[key] = i[key].clone(); }
            }
            Ok(identity)
        }).collect()
    }
}

pub async fn call(
    account: &Value,
    credentials: &Value,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    if !params.is_array() {
        return Err("JMAP command arguments must be a positional array.".into());
    }
    match method {
        "close" | "dispose" => {
            STATES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&state_key(account));
            return Ok(Value::Null);
        }
        "getStateToken" => {
            return Ok(json!(
                STATES
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&state_key(account))
            ));
        }
        "folderMappings" | "setFolderMappings" => {
            return Err("This server defines its special folders itself.".into());
        }
        _ => {}
    }
    let session = Session::discover(account, credentials).await;
    if method == "testConnection" {
        return Ok(match session.and_then(|s| s.accounts()) {
            Ok(_) => json!({"incoming":{"ok":true}}),
            Err(error) => json!({"incoming":{"ok":false,"error":error}}),
        });
    }
    let s = session.map_err(|error| {
        if method == "submit" {
            format!("submissionRejected: {error}")
        } else {
            error
        }
    })?;
    if method == "connect" {
        return s.accounts();
    }
    s.remote().map_err(|error| {
        if method == "submit" {
            format!("submissionRejected: {error}")
        } else {
            error
        }
    })?;
    match method {
        "capabilities" => Ok(
            json!({"mail":true,"submission":s.has_submission(),"push":false,"blobUpload":true,"sentCopy":"server",
            "maxObjectsInGet":s.limit("maxObjectsInGet",100),"maxObjectsInSet":s.limit("maxObjectsInSet",100),"maxUploadSize":s.limit("maxSizeUpload",50_000_000)}),
        ),
        "mailboxes" => Ok(json!(s.mailboxes().await?)),
        "arrivalSnapshot" => s.arrival_snapshot(params).await,
        "identities" => Ok(json!(s.identities().await?)),
        "query" => s.query(params).await,
        "messages"
        | "messagesWithState"
        | "conversation"
        | "conversationMetadata"
        | "conversationMetadataWithState" => s.read_messages(method, params).await,
        "encryptionHints" => s.encryption_hints(arg(params, 0)?).await,
        "update" => s.update(params).await,
        "folder" => s.folder(params).await,
        "upload" => Ok(json!(
            s.upload(arg_allow_empty(params, 0)?, arg(params, 1)?)
                .await?
        )),
        "download" => {
            s.download(&params[0], params[1].as_u64().unwrap_or(100_000_000))
                .await
        }
        "rawMessage" => {
            s.raw_message(
                arg(params, 0)?,
                params[1].as_u64().unwrap_or(64 * 1024 * 1024),
            )
            .await
        }
        "createDraft" | "prepareSubmission" => s.prepare(method, params).await,
        "submit" => s.submit(params).await,
        "submissionExists" => s.submission_exists(&params[0]).await,
        "fileSentCopy" => s.file_sent_copy(&params[0]).await,
        _ => Err("Unknown JMAP provider method.".into()),
    }
}

fn arg_allow_empty(params: &Value, idx: usize) -> JmapResult<&str> {
    params[idx]
        .as_str()
        .ok_or_else(|| "Missing command argument.".into())
}
