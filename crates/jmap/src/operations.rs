use crate::transport::{Session, error_type};
use crate::{JmapResult, arg, ids, nonempty, note_state, required, string};
use base64::prelude::{BASE64_STANDARD, Engine};
use reqwest::Method;
use serde_json::{Value, json};

pub(crate) fn pointer(value: &str) -> String {
    value.replace('~', "~0").replace('/', "~1")
}

fn patch(change: &Value) -> JmapResult<Value> {
    let mut patch = json!({});
    if !change.is_object() {
        return Err("Expected message changes.".into());
    }
    for (field, property) in [("mailboxes", "mailboxIds"), ("keywords", "keywords")] {
        if let Some(fields) = change.get(field) {
            for (key, value) in fields
                .as_object()
                .ok_or("Expected mailbox or keyword flags.")?
            {
                let set = value.as_bool().ok_or("Expected a boolean flag.")?;
                patch[format!("{property}/{}", pointer(key))] =
                    if set { json!(true) } else { Value::Null };
            }
        }
    }
    Ok(patch)
}

impl Session<'_> {
    pub async fn update(&self, params: &Value) -> JmapResult<Value> {
        let changes = params[0]
            .as_object()
            .ok_or("Expected a map of message changes.")?;
        let destroy = if params[1].is_null() {
            Vec::new()
        } else {
            ids(&params[1])?
        };
        let mut updates = Vec::new();
        for (id, change) in changes {
            let patch = patch(change)?;
            if patch != json!({}) {
                updates.push((id.as_str(), patch));
            }
        }
        let max = self.limit("maxObjectsInSet", 100).min(500);
        let mut operations = Vec::new();
        for batch in updates.chunks(max) {
            let mut update = json!({});
            for (id, value) in batch {
                update[*id] = value.clone();
            }
            operations.push(json!({"update":update}));
        }
        for batch in destroy.chunks(max) {
            operations.push(json!({"destroy":batch}));
        }

        let mut updated = Vec::new();
        let mut failures = Vec::new();
        let mut state = params[2].as_str().map(str::to_owned);
        for mut args in operations {
            if let Some(state) = &state {
                args["ifInState"] = json!(state);
            }
            let result = match self.invoke("Email/set", args.clone()).await {
                Ok(result) => result,
                Err(error) if !updated.is_empty() || !failures.is_empty() => {
                    failures.push(error);
                    break;
                }
                Err(error) => return Err(error),
            };
            let destroyed = if result["destroyed"].is_null() {
                Vec::new()
            } else {
                ids(&result["destroyed"])?
            };
            if let Some(changes) = args["update"].as_object() {
                for id in changes.keys() {
                    if result["updated"].get(id).is_some() {
                        updated.push(id.to_owned());
                    } else {
                        failures.push(format!("{id}: {}", error_type(&result["notUpdated"][id])));
                    }
                }
            }
            if args["destroy"].is_array() {
                for id in ids(&args["destroy"])? {
                    if destroyed.contains(&id) {
                        updated.push(id);
                    } else {
                        failures.push(format!(
                            "{id}: {}",
                            error_type(&result["notDestroyed"][&id])
                        ));
                    }
                }
            }
            state = nonempty(&result["newState"]).map(str::to_owned);
            if state.is_none() {
                failures.push(
                    "The server omitted the new Email state. Refresh before continuing.".into(),
                );
                break;
            }
            note_state(self.account, &result["newState"]);
        }
        Ok(json!({"updated":updated,"failures":failures}))
    }

    pub async fn folder(&self, params: &Value) -> JmapResult<Value> {
        let operation = arg(params, 0)?;
        let boxes = self.mailboxes().await?;
        let (args, success, key) = match operation {
            "create" => {
                let name = arg(params, 2)?;
                if let Some(parent) = nonempty(&params[3]) {
                    if !boxes
                        .iter()
                        .any(|b| b["id"] == parent && b["rights"]["mayCreateChild"] == true)
                    {
                        return Err("Cannot create a folder here.".into());
                    }
                }
                (
                    json!({"create":{"folder":{"name":name,"parentId":params[3]}}}),
                    "created",
                    "folder",
                )
            }
            "rename" | "delete" => {
                let id = arg(params, 1)?;
                let b = boxes
                    .iter()
                    .find(|b| b["id"] == id)
                    .ok_or("This folder is unavailable.")?;
                if !b["role"].is_null() {
                    return Err("Special folders cannot be renamed or deleted.".into());
                }
                if operation == "rename" {
                    if b["rights"]["mayRename"] != true {
                        return Err("You cannot rename this folder.".into());
                    }
                    (
                        json!({"update":{id:{"name":arg(params,2)?}}}),
                        "updated",
                        id,
                    )
                } else {
                    if b["rights"]["mayDelete"] != true {
                        return Err("You cannot delete this folder.".into());
                    }
                    (
                        json!({"destroy":[id],"onDestroyRemoveEmails":false}),
                        "destroyed",
                        id,
                    )
                }
            }
            _ => return Err("Unknown folder operation.".into()),
        };
        let result = self.invoke("Mailbox/set", args).await?;
        let ok = match success {
            "destroyed" => crate::array(&result[success]).iter().any(|id| id == key),
            "created" => nonempty(&result[success][key]["id"]).is_some(),
            _ => result[success].get(key).is_some(),
        };
        if !ok {
            return Err(
                "The server did not confirm the folder change. Check its permissions and contents."
                    .into(),
            );
        }
        Ok(Value::Null)
    }

    pub async fn upload(&self, encoded: &str, media_type: &str) -> JmapResult<String> {
        let max = self.limit("maxSizeUpload", 50_000_000).min(100_000_000);
        if encoded.len() > max.div_ceil(3) * 4 {
            return Err("This attachment exceeds the upload limit.".into());
        }
        let bytes = BASE64_STANDARD
            .decode(encoded)
            .map_err(|_| "Invalid base64 attachment.")?;
        if bytes.len() > max {
            return Err("This attachment exceeds the upload limit.".into());
        }
        let remote = self.remote()?;
        let url = self.blob_url("uploadUrl", &[("accountId", remote)])?;
        let size = bytes.len() as u64;
        let result = self
            .request(Method::POST, url, Some((media_type, bytes)), 65536)
            .await?;
        let blob: Value =
            serde_json::from_slice(&result).map_err(|_| "Invalid upload response.")?;
        if blob["accountId"] != remote || blob["size"].as_u64() != Some(size) {
            return Err("The upload could not be verified.".into());
        }
        Ok(required(&blob, "blobId")?.to_owned())
    }
    pub async fn download_bytes(&self, attachment: &Value, max: u64) -> JmapResult<Vec<u8>> {
        let max = max.min(100_000_000);
        if attachment["size"].as_u64().unwrap_or(0) > max {
            return Err("The attachment exceeds the download limit.".into());
        }
        let remote = self.remote()?;
        let url = self.blob_url(
            "downloadUrl",
            &[
                ("accountId", remote),
                ("blobId", required(attachment, "blobId")?),
                (
                    "name",
                    nonempty(&attachment["name"]).unwrap_or("attachment"),
                ),
                (
                    "type",
                    nonempty(&attachment["type"]).unwrap_or("application/octet-stream"),
                ),
            ],
        )?;
        self.request(Method::GET, url, None, max as usize).await
    }
    pub async fn download(&self, attachment: &Value, max: u64) -> JmapResult<Value> {
        Ok(json!(
            BASE64_STANDARD.encode(self.download_bytes(attachment, max).await?)
        ))
    }
    pub async fn raw_message(&self, id: &str, max: u64) -> JmapResult<Value> {
        let result = self
            .invoke(
                "Email/get",
                json!({"ids":[id],"properties":["id","blobId","size"]}),
            )
            .await?;
        let raw = crate::list(&result)?
            .iter()
            .find(|m| m["id"] == id)
            .ok_or("The complete message is unavailable.")?;
        self.download(&json!({"blobId":raw["blobId"],"name":"message.eml","type":"message/rfc822","size":raw["size"]}),max.min(64*1024*1024)).await
    }
}

pub(crate) fn role<'a>(boxes: &'a [Value], name: &str) -> JmapResult<&'a Value> {
    boxes
        .iter()
        .find(|b| b["role"] == name)
        .ok_or_else(|| format!("A {name} folder is required."))
}

pub(crate) fn check_writable(folder: &Value) -> JmapResult<&str> {
    if folder["rights"]["mayAddItems"] != true {
        return Err(format!(
            "The {} folder is not writable.",
            string(&folder["role"])
        ));
    }
    required(folder, "id")
}
