use super::{array, client::Reply, string};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub struct Demo {
    accounts: Vec<Value>,
    messages: Vec<Value>,
    settings: Value,
    drafts: BTreeMap<String, Value>,
    undo: Option<Vec<Value>>,
    held: BTreeMap<String, (DateTime<Utc>, Value)>,
    files: BTreeMap<String, String>,
    sequence: usize,
    folders: BTreeMap<String, Vec<Value>>,
    events: Vec<Value>,
}

impl Demo {
    pub fn new() -> Self {
        let catalog: Vec<[String; 5]> =
            serde_json::from_str(include_str!("demo-mail.json")).expect("bundled demo mail");
        let mut accounts: Vec<_> = [("Personal","#a69aef"),("Studio","#83bba8"),("Projects","#e7ae7c"),("Community","#7caee4"),("Archive","#d491ac")]
            .into_iter().enumerate().map(|(i,(name,color))| json!({"id":format!("demo-{i}"), "connectionId":format!("demo-{i}"),
                "remoteId":"mail","name":name,"color":color,"email":format!("{}@example.com",name.to_lowercase()),"status":"connected","protocol":if i%2==0 {"jmap"} else {"imap"}})).collect();
        accounts[1]["indexing"] = json!({"indexed":12340,"total":50000,"complete":false});
        let base = chrono::NaiveDate::from_ymd_opt(2026, 9, 25)
            .unwrap()
            .and_hms_opt(11, 42, 0)
            .unwrap()
            .and_local_timezone(chrono::Local)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        let mut messages = vec![];
        let mut folders = BTreeMap::new();
        for (i, account) in accounts.iter().enumerate() {
            folders.insert(string(account,"id").to_owned(),["inbox","sent","drafts","archive","junk","trash","receipts","projects"].into_iter().map(|id|{
                let custom=matches!(id,"receipts"|"projects");
                json!({"id":id,"accountId":account["id"],"name":if id=="receipts"{"Receipts"}else if id=="projects"{"Projects"}else{id},
                    "role":if custom{Value::Null}else{json!(id)},"parentId":null,"rights":{"mayReadItems":true,"mayAddItems":true,"mayRename":custom,"mayDelete":custom}})
            }).collect());
            for j in 0..32 {
                let [sender, email, subject, preview, kind] = &catalog[(j + i * 3) % catalog.len()];
                let at = base - TimeDelta::minutes((47 * j + 13 * i) as i64);
                let mut boxes = json!({});
                boxes[if j < 28 { "inbox" } else { "archive" }] = json!(true);
                if kind == "invoice" {
                    boxes["receipts"] = json!(true);
                }
                let body = if kind == "report" {
                    format!(
                        "<div style='padding:24px;font-family:sans-serif;background:#fff;color:#161824'><h2>{subject}</h2><p>{preview}</p><table cellpadding='12' style='border-collapse:collapse;background:#f3f5f8'><tr><th>This week</th><th>Total</th></tr><tr><td>Visitors</td><td>1,284</td></tr><tr><td>Requests</td><td>48.2k</td></tr></table></div>"
                    )
                } else {
                    format!(
                        "<p>Hi Paul,</p><p>{preview}</p><p>You can find the full details in your dashboard. If you have any questions, we’re always happy to help.</p><p>Best,<br>The {sender} team</p>"
                    )
                };
                messages.push(json!({"accountId":account["id"],"id":format!("msg-{j}"),"threadId":format!("thread-{j}"),
                    "subject":subject,"from":[{"name":sender,"email":email}],"to":[{"name":"Paul","email":account["email"]}],
                    "cc":[],"bcc":[],"replyTo":[],"receivedAt":at.to_rfc3339(),"preview":preview,"text":preview,"html":body,
                    "mailboxIds":boxes,"keywords":{"$seen":j>=3 || i>=3,"$flagged":j==2 || j==10},
                    "authCandidate":if sender=="OpenRouter"{json!({"type":"code","value":"813718"})}else if sender=="Linear" && subject.contains("sign-in"){json!({"type":"link","value":"https://example.com/demo-sign-in","action":"signIn"})}else{Value::Null},
                    "size":4200,"messageId":[format!("sample-{i}-{j}@example.com")],
                    "hasAttachment":kind=="invoice","attachments":if kind=="invoice" {json!([{"blobId":"sample-text","name":"Invoice.txt","size":20,"type":"text/plain"}])}else{json!([])}}));
            }
        }
        messages.sort_by(|a, b| string(b, "receivedAt").cmp(string(a, "receivedAt")));
        let draft = json!({"id":"demo-draft","accountId":accounts[0]["id"],"identityId":"default","to":[{"name":"Maya Chen","email":"maya.chen@gmail.com"}],"cc":[],"bcc":[],
            "subject":"A few ideas for next week","text":"Hi Maya,","html":"<p>Hi Maya,</p>","attachments":[],"status":"local","updatedAt":base.to_rfc3339()});
        Self {
            accounts,
            messages,
            settings: json!({"theme":"dark","signatures":{},"notifications":true,"closeToTray":true,"remoteImages":true,"undoSendSeconds":5}),
            held: BTreeMap::new(),
            files: BTreeMap::new(),
            sequence: 0,
            folders,
            drafts: BTreeMap::from([("demo-draft".into(), draft)]),
            undo: None,
            events: vec![],
        }
    }

    fn summary(msg: &Value) -> Value {
        json!({"id":msg["threadId"],"accountId":msg["accountId"],"key":format!("{}:{}",string(msg,"accountId"),string(msg,"threadId")),
            "subject":msg["subject"],"from":msg["from"],"preview":msg["preview"],"receivedAt":msg["receivedAt"],"unread":msg["keywords"]["$seen"]!=true,
            "starred":msg["keywords"]["$flagged"]==true,"hasAttachment":msg["hasAttachment"],"count":1,"auth":{"messageId":msg["id"],"candidate":msg["authCandidate"]},"messages":[msg]})
    }

    fn query(&self, query: &Value, offset: usize) -> Value {
        let view = string(query, "view");
        let found: Vec<_> = self
            .messages
            .iter()
            .filter(|msg| {
                let folders = &msg["mailboxIds"];
                let matches_text = |name: &str, text: String| {
                    text.to_lowercase()
                        .contains(&string(query, name).to_lowercase())
                };
                (query["accountId"].is_null() || query["accountId"] == msg["accountId"])
                    && (query["mailboxId"].is_null() || folders[string(query, "mailboxId")] == true)
                    && match view {
                        "all" => true,
                        "starred" => msg["keywords"]["$flagged"] == true,
                        other => folders[other] == true,
                    }
                    && (query["unread"] != true || msg["keywords"]["$seen"] != true)
                    && (query["hasAttachment"] != true || msg["hasAttachment"] == true)
                    && matches_text(
                        "text",
                        format!("{} {} {}", msg["subject"], msg["from"], msg["preview"]),
                    )
                    && matches_text("from", msg["from"].to_string())
                    && matches_text("to", msg["to"].to_string())
                    && matches_text("subject", msg["subject"].to_string())
                    && (query["after"].is_null()
                        || string(msg, "receivedAt") >= string(query, "after"))
                    && (query["before"].is_null()
                        || string(msg, "receivedAt") < string(query, "before"))
            })
            .collect();
        let items: Vec<_> = found
            .iter()
            .skip(offset)
            .take(48)
            .map(|m| Self::summary(m))
            .collect();
        let next = offset + items.len();
        json!({"total":found.len(),"items":items,"next":if next<found.len(){json!({"demo":next})}else{Value::Null},"failedAccounts":[]})
    }

    fn entries_held(&self) -> Vec<Value> {
        self.held.values().map(|(at,d)|json!({"draftId":d["id"],"accountId":d["accountId"],"subject":d["subject"],"sendAt":at.to_rfc3339()})).collect()
    }
    fn held_event(&mut self) {
        self.events
            .push(json!({"type":"held","held":self.entries_held()}));
    }
    fn check_draft(d: &Value) -> Result<(), String> {
        if matches!(d["encryption"].as_str(), Some("sign" | "encrypt"))
            || d["encryptionRequired"] == true
        {
            return Err("Signing and encryption require a real account and keys.".into());
        }
        Ok(())
    }
    fn send_demo(&mut self, d: &Value) -> Reply {
        Self::check_draft(d)?;
        let account = self
            .accounts
            .iter()
            .find(|a| a["id"] == d["accountId"])
            .ok_or("Unknown demo account.")?;
        let key = string(d, "id");
        self.sequence += 1;
        let mut msg = d.clone();
        msg["id"] = json!(format!("sent-{}", self.sequence));
        msg["threadId"] = json!(format!("sent-{}", self.sequence));
        msg["receivedAt"] = json!(Utc::now().to_rfc3339());
        msg["from"] = json!([{"name":account["name"],"email":account["email"]}]);
        msg["preview"] = json!(string(d, "text").chars().take(180).collect::<String>());
        msg["mailboxIds"] = json!({"sent":true});
        msg["keywords"] = json!({"$seen":true});
        msg["hasAttachment"] = json!(!array(&d["attachments"]).is_empty());
        for a in msg["attachments"].as_array_mut().into_iter().flatten() {
            a["blobId"] = a["id"].clone();
        }
        self.messages.insert(0, msg);
        self.drafts.remove(key);
        self.events
            .push(json!({"type":"changed","accountId":d["accountId"]}));
        Ok(json!({"status":"sent","message":"Demo message sent."}))
    }
    fn finish_held(&mut self, id: &str) -> Reply {
        let (_, draft) = self
            .held
            .remove(id)
            .ok_or("The message is no longer queued.")?;
        let result = self.send_demo(&draft)?;
        self.events.push(json!({"type":"sendFinished","draftId":id,"accountId":draft["accountId"],"subject":draft["subject"],"result":result}));
        self.held_event();
        Ok(Value::Null)
    }

    fn mailboxes(&self, account: &str) -> Value {
        let mut folders = self.folders.get(account).cloned().unwrap_or_default();
        for folder in &mut folders {
            let id = string(folder, "id");
            let messages = self.messages.iter().filter(|message| {
                message["accountId"] == account && message["mailboxIds"][id] == true
            });
            let total = messages.clone().count();
            let unread = messages
                .filter(|message| message["keywords"]["$seen"] != true)
                .count();
            folder["totalEmails"] = json!(total);
            folder["unreadEmails"] = json!(unread);
        }
        json!(folders)
    }

    fn folder(&mut self, input: &Value) -> Reply {
        let folders = self
            .folders
            .get_mut(string(input, "accountId"))
            .ok_or("Unknown demo account.")?;
        match string(input, "operation") {
            "create" => {
                self.sequence += 1;
                folders.push(json!({
                    "id":format!("folder-{}",self.sequence),
                    "accountId": input["accountId"], "name":input["name"],
                    "role":null,"parentId":input["parentId"],
                    "rights":{"mayReadItems":true,"mayAddItems":true,"mayRename":true,"mayDelete":true}
                }));
            }
            "rename" => {
                let folder = folders
                    .iter_mut()
                    .find(|f| f["id"] == input["id"] && f["role"].is_null())
                    .ok_or("Cannot rename that folder.")?;
                folder["name"] = input["name"].clone();
            }
            "delete" => folders.retain(|f| f["id"] != input["id"] || !f["role"].is_null()),
            _ => return Err("Unknown folder operation.".into()),
        }
        Ok(Value::Null)
    }

    fn stage(&mut self, params: &Value, remote: bool) -> Reply {
        if params[if remote { 2 } else { 0 }] == true {
            return Err("Protected attachments require a real account and keys.".into());
        }
        let mut files = Vec::new();
        for file in array(&params[1]) {
            let data = if remote {
                self.attachment(file)?
            } else {
                string(file, "data").to_owned()
            };
            let size = STANDARD
                .decode(&data)
                .map_err(|_| "Invalid attachment bytes.")?
                .len();
            self.sequence += 1;
            let id = format!("attachment-{}", self.sequence);
            self.files.insert(id.clone(), data);
            files.push(json!({"id":id, "type":file["type"], "name":file["name"], "size":size, "cid":file["cid"]}));
        }
        Ok(json!(files))
    }

    fn attachment(&self, file: &Value) -> Result<String, String> {
        let blob = string(file, "blobId");
        if blob == "sample-text" {
            return Ok("RGVtbyBpbnZvaWNlCg==".into());
        }
        self.files
            .get(blob)
            .cloned()
            .ok_or_else(|| "Attachment unavailable.".into())
    }

    fn mutate(&mut self, input: &Value) -> Reply {
        let target = |message: &Value| {
            array(&input["targets"]).iter().any(|t| {
                t["accountId"] == message["accountId"] && t["threadId"] == message["threadId"]
            })
        };
        let action = string(input, "action");
        if action == "destroy" {
            let before = self.messages.len();
            self.messages.retain(|message| !target(message));
            self.undo = None;
            return Ok(json!({"changed":before-self.messages.len(),"failures":[]}));
        }
        let previous = self.messages.clone();
        let mut changed = 0;
        for message in self.messages.iter_mut().filter(|m| target(m)) {
            match action {
                "read" | "unread" => message["keywords"]["$seen"] = json!(action == "read"),
                "star" | "unstar" => message["keywords"]["$flagged"] = json!(action == "star"),
                "trash" | "archive" | "spam" | "notSpam" | "restore" | "move" => {
                    let folder = match action {
                        "restore" | "notSpam" => "inbox",
                        "spam" => "junk",
                        "move" => string(input, "mailboxId"),
                        other => other,
                    };
                    message["mailboxIds"] = json!({folder:true});
                }
                _ => return Err("This demo action is unavailable.".into()),
            }
            changed += 1;
        }
        self.undo = Some(previous);
        Ok(json!({"changed":changed,"failures":[],"undoId":"demo-undo"}))
    }

    fn mutate_all(&mut self, params: &Value) -> Reply {
        let mut offset = 0;
        let mut targets = Vec::new();
        loop {
            let page = self.query(&params[0], offset);
            targets.extend(
                array(&page["items"])
                    .iter()
                    .map(|m| json!({"accountId":m["accountId"],"threadId":m["id"]})),
            );
            let Some(next) = page["next"]["demo"].as_u64() else {
                break;
            };
            offset = next as usize;
        }
        self.mutate(&json!({"targets":targets,"action":params[1]}))
    }

    pub fn call(&mut self, method: &str, p: Value) -> Reply {
        let due: Vec<_> = self
            .held
            .iter()
            .filter(|(_, (at, _))| *at <= Utc::now())
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.finish_held(&id)?;
        }
        let reply = match method {
            "bootstrap" => json!({
                "accounts":self.accounts,"settings": self.settings,
                "secureStorage":false,"demo":true,"version":env!("CARGO_PKG_VERSION")
            }),
            "settings" => {
                self.settings = p[0].clone();
                self.settings.clone()
            }
            "ready" | "refresh" | "wakeArrivals" => Value::Null,
            "drainEvents" => json!(std::mem::take(&mut self.events)),
            "query" => self.query(&p[0], p[1]["demo"].as_u64().unwrap_or(0) as usize),
            "conversation" => {
                let messages: Vec<_> = self
                    .messages
                    .iter()
                    .filter(|m| m["accountId"] == p[0] && m["threadId"] == p[1])
                    .collect();
                json!(messages)
            }
            "mailboxes" => self.mailboxes(p[0].as_str().unwrap_or_default()),
            "folder" => return self.folder(&p[0]),
            "identities" => {
                let identities: Vec<_> = self.accounts.iter().filter(|a| a["id"] == p[0])
                    .map(|a| json!({"id":"default","accountId":a["id"],"name":a["name"],"email":a["email"]})).collect();
                json!(identities)
            }
            "drafts" => json!(self.drafts.values().collect::<Vec<_>>()),
            "saveDraft" | "syncDraft" => {
                Self::check_draft(&p[0])?;
                self.drafts.insert(string(&p[0], "id").into(), p[0].clone());
                p[0].clone()
            }
            "deleteDraft" => {
                self.drafts.remove(p[0].as_str().unwrap_or_default());
                Value::Null
            }
            "send" => return self.send_demo(&p[0]),
            "holdSend" => {
                let draft = &p[0];
                Self::check_draft(draft)?;
                let id = string(draft, "id").to_owned();
                if self.held.contains_key(&id) {
                    return Err("Message already queued.".into());
                }
                let seconds = self.settings["undoSendSeconds"]
                    .as_i64()
                    .unwrap_or(5)
                    .clamp(0, 30);
                let at = Utc::now() + TimeDelta::seconds(seconds);
                self.held.insert(id.clone(), (at, draft.clone()));
                self.drafts.remove(&id);
                self.held_event();
                json!({"draftId":id,"accountId":draft["accountId"],"subject":draft["subject"],"sendAt":at.to_rfc3339()})
            }
            "heldSends" => json!(self.entries_held()),
            "submissions" => json!([]),
            "sendNow" => return self.finish_held(p[0].as_str().unwrap_or_default()),
            "cancelSend" => {
                let id = p[0].as_str().unwrap_or_default();
                let (_, draft) = self
                    .held
                    .remove(id)
                    .ok_or("The message has already left the queue.")?;
                self.drafts.insert(id.into(), draft.clone());
                self.held_event();
                draft
            }
            "stageAttachments" | "stageRemoteAttachments" => {
                return self.stage(&p, method == "stageRemoteAttachments");
            }
            "attachment" => json!(self.attachment(&p[1])?),
            "remoteImage" | "senderAvatar" => Value::Null,
            "startupStatus" => {
                json!({"supported":false,"enabled":false,"startMinimized":false,"requiresApproval":false})
            }
            "updateStatus" => json!({"phase":"idle"}),
            "encryptionStatus" => json!({"vault":"absent","identities":[],"keys":[]}),
            "encryptionReadiness" => json!({"senderReady":false,"recipients":[],"recommend":false}),
            "mutateAll" => return self.mutate_all(&p),
            "mutate" => return self.mutate(&p[0]),
            "undo" => {
                self.messages = self.undo.take().ok_or("There is nothing to undo.")?;
                json!({"changed":1,"failures":[]})
            }
            _ => {
                return Err(
                    "This action requires a connected account. You’re viewing demo mail.".into(),
                );
            }
        };
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_stages_real_bytes_and_keeps_a_cancelled_send_editable() {
        let mut demo = Demo::new();
        let file = json!({"name":"note.txt","type":"text/plain","data":"aGVsbG8="});
        let staged = demo
            .call("stageAttachments", json!([false, [file]]))
            .unwrap();
        let mut draft = demo.call("drafts", json!([])).unwrap()[0].clone();
        draft["attachments"] = staged;
        demo.call("holdSend", json!([draft])).unwrap();
        assert_eq!(
            demo.call("heldSends", json!([])).unwrap()[0]["draftId"],
            draft["id"]
        );
        assert_eq!(
            demo.call("cancelSend", json!([draft["id"]])).unwrap(),
            draft
        );
        demo.call("send", json!([draft])).unwrap();
        let sent = demo.call("query", json!([{"view":"sent"}])).unwrap();
        let attachment = &sent["items"][0]["messages"][0]["attachments"][0];
        assert_eq!(
            demo.call("attachment", json!([draft["accountId"], attachment]))
                .unwrap(),
            "aGVsbG8="
        );
        draft["encryption"] = json!("encrypt");
        assert!(demo.call("holdSend", json!([draft])).is_err());
        assert!(demo.call("send", json!([draft])).is_err());
    }

    #[test]
    fn bulk_action_reaches_the_last_page_and_can_be_undone() {
        let mut demo = Demo::new();
        let inbox = json!({"view":"inbox"});
        let first = demo.call("query", json!([inbox])).unwrap();
        assert!(first["total"].as_u64().unwrap() > array(&first["items"]).len() as u64);
        let result = demo.call("mutateAll", json!([inbox, "archive"])).unwrap();
        assert_eq!(demo.call("query", json!([inbox])).unwrap()["total"], 0);
        demo.call("undo", json!([result["undoId"]])).unwrap();
        assert_eq!(
            demo.call("query", json!([inbox])).unwrap()["total"],
            first["total"]
        );
    }
}
