use crate::operations::{check_writable, pointer, role};
use crate::transport::{Session, error_type};
use crate::{JmapResult, arg, array, nonempty, required, string};
use serde_json::{Value, json};
use std::collections::HashSet;

fn safe_header(s: &str) -> bool {
    !s.chars().any(|c| matches!(c, '\r' | '\n' | '\0'))
}

fn valid_email(s: &str) -> bool {
    s.len() <= 320
        && !s
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "<>,;".contains(c))
        && s.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

fn recipients(draft: &Value, sending: bool) -> JmapResult<Vec<String>> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for field in ["to", "cc", "bcc"] {
        for address in draft[field]
            .as_array()
            .ok_or("Missing draft recipient list.")?
        {
            let email = address["email"]
                .as_str()
                .ok_or("Missing recipient address.")?;
            if !safe_header(email)
                || !safe_header(string(&address["name"]))
                || sending && !valid_email(email)
            {
                return Err("Invalid recipient address.".into());
            }
            if seen.insert(email.to_owned()) {
                result.push(email.to_owned());
            }
        }
    }
    if sending && result.is_empty() {
        return Err("Add a recipient before sending.".into());
    }
    Ok(result)
}

impl Session<'_> {
    async fn save_email(
        &self,
        draft: &Value,
        identity: &Value,
        folder: &str,
        message_id: Option<&str>,
        mime: Option<&str>,
    ) -> JmapResult<String> {
        let memberships = json!({folder:true});
        let keywords = json!({"$draft":true,"$seen":true});
        let result = if let Some(raw) = mime {
            let blob = self.upload(raw, "message/rfc822").await?;
            self.invoke("Email/import",json!({"emails":{"draft":{"blobId":blob,"mailboxIds":memberships,"keywords":keywords}}})).await?
        } else {
            if draft["encryption"] == "encrypt"
                || (draft["encryptionRequired"] == true && draft["downgradeConfirmed"] != true)
            {
                return Err("Protected drafts require a precomposed MIME message.".into());
            }
            let mut attached = Vec::new();
            for a in draft["attachments"]
                .as_array()
                .ok_or("Missing draft attachment list.")?
            {
                let typ = nonempty(&a["type"]).unwrap_or("application/octet-stream");
                let blob = match nonempty(&a["blobId"]) {
                    Some(blob) => blob.to_owned(),
                    None => {
                        self.upload(
                            a["data"]
                                .as_str()
                                .ok_or("An attachment has not been staged.")?,
                            typ,
                        )
                        .await?
                    }
                };
                let cid = nonempty(&a["cid"]);
                let mut part = json!({"blobId":blob,"type":typ,"name":nonempty(&a["name"]).unwrap_or("attachment"),
                    "disposition":if cid.is_some() {"inline"} else {"attachment"}});
                if let Some(cid) = cid {
                    part["cid"] = json!(cid);
                }
                attached.push(part);
            }
            let mut email = json!({"mailboxIds":memberships,"keywords":keywords,"from":[{"name":identity["name"],"email":identity["email"]}],
                "to":draft["to"],"cc":draft["cc"],"bcc":draft["bcc"],"subject":string(&draft["subject"]),
                "textBody":[{"partId":"text","type":"text/plain"}],"htmlBody":[{"partId":"html","type":"text/html"}],
                "bodyValues":{"text":{"value":string(&draft["text"])},"html":{"value":string(&draft["html"])}},"attachments":attached});
            if let Some(id) = message_id {
                email["messageId"] = json!([id]);
            }
            for key in ["inReplyTo", "references"] {
                if !array(&draft[key]).is_empty() {
                    if !array(&draft[key])
                        .iter()
                        .all(|id| nonempty(id).is_some_and(safe_header))
                    {
                        return Err("Invalid message reference.".into());
                    }
                    email[key] = draft[key].clone();
                }
            }
            self.invoke("Email/set", json!({"create":{"draft":email}}))
                .await?
        };
        nonempty(&result["created"]["draft"]["id"])
            .map(str::to_owned)
            .ok_or_else(|| {
                format!(
                    "The server did not confirm the draft ({}).",
                    error_type(&result["notCreated"]["draft"])
                )
            })
    }

    pub async fn prepare(&self, method: &str, params: &Value) -> JmapResult<Value> {
        let draft = &params[0];
        let sending = method == "prepareSubmission";
        if sending && draft["encryption"] == "sign" && nonempty(&params[2]).is_none() {
            return Err("Signing requires a precomposed MIME message.".into());
        }
        if draft["accountId"] != self.account["id"] {
            return Err("This draft belongs to another account.".into());
        }
        let message_id = nonempty(&params[1]);
        if sending && message_id.is_none()
            || message_id.is_some_and(|v| !safe_header(v))
            || !safe_header(string(&draft["subject"]))
        {
            return Err("Invalid draft message headers.".into());
        }
        let recipients = recipients(draft, sending)?;
        let identity_id = required(draft, "identityId")?;
        let identity = self
            .identities()
            .await?
            .into_iter()
            .find(|i| i["id"] == identity_id)
            .ok_or("Choose a valid sending identity.")?;
        let boxes = self.mailboxes().await?;
        let drafts = check_writable(role(&boxes, "drafts")?)?;
        if sending {
            check_writable(role(&boxes, "sent")?)?;
        }
        let mime = if params[2].is_null() {
            None
        } else {
            Some(arg(params, 2)?)
        };
        let email = self
            .save_email(draft, &identity, drafts, message_id, mime)
            .await?;
        if !sending {
            return Ok(json!(email));
        }
        Ok(
            json!({"messageId":message_id,"emailId":email,"envelope":{"from":identity["email"],"to":recipients}}),
        )
    }

    async fn submission_args(&self, params: &Value) -> JmapResult<Value> {
        if !self.has_submission() {
            return Err("This account cannot send through JMAP.".into());
        }
        let outgoing = &params[0];
        let email_id = required(outgoing, "emailId")?;
        let identity_id = arg(params, 1)?;
        let envelope = &outgoing["envelope"];
        let from = required(envelope, "from")?;
        let recipients = envelope["to"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("The message has no recipients.")?;
        if !valid_email(from)
            || !recipients
                .iter()
                .all(|v| nonempty(v).is_some_and(valid_email))
        {
            return Err("Invalid envelope address.".into());
        }
        let rcpt: Vec<_> = recipients
            .iter()
            .map(|email| json!({"email":email}))
            .collect();
        let boxes = self.mailboxes().await?;
        let sent = check_writable(role(&boxes, "sent")?)?;
        let drafts = required(role(&boxes, "drafts")?, "id")?;
        Ok(
            json!({"create":{"send":{"emailId":email_id,"identityId":identity_id,"envelope":{"mailFrom":{"email":from},"rcptTo":rcpt}}},
            "onSuccessUpdateEmail":{"#send":{"keywords/$draft":Value::Null,format!("mailboxIds/{}",pointer(drafts)):Value::Null,format!("mailboxIds/{}",pointer(sent)):true}}}),
        )
    }
    pub async fn submit(&self, params: &Value) -> JmapResult<Value> {
        let args = self
            .submission_args(params)
            .await
            .map_err(|e| format!("submissionRejected: {e}"))?;
        let result = self.invoke("EmailSubmission/set", args).await?;
        if nonempty(&result["created"]["send"]["id"]).is_some() {
            let mut outcome = json!({"accepted":params[0]["envelope"]["to"],"rejected":[]});
            if result["sentCopyPending"] == true {
                outcome["sentCopyPending"] = json!(true);
            }
            return Ok(outcome);
        }
        if result["notCreated"]["send"].is_object() {
            return Err(format!(
                "submissionRejected: The server rejected the message ({}).",
                error_type(&result["notCreated"]["send"])
            ));
        }
        Err("The server did not confirm whether it accepted this message.".into())
    }
    pub async fn submission_exists(&self, outgoing: &Value) -> JmapResult<Value> {
        let id = required(outgoing, "emailId")?;
        let result = self
            .invoke(
                "EmailSubmission/query",
                json!({"filter":{"emailIds":[id]},"limit":1}),
            )
            .await?;
        let ids = crate::ids(&result["ids"])?;
        Ok(json!(!ids.is_empty()))
    }
    pub async fn file_sent_copy(&self, outgoing: &Value) -> JmapResult<Value> {
        let id = required(outgoing, "emailId")?;
        let boxes = self.mailboxes().await?;
        let sent = required(role(&boxes, "sent")?, "id")?;
        let result = self
            .invoke(
                "Email/get",
                json!({"ids":[id],"properties":["id","keywords","mailboxIds"]}),
            )
            .await?;
        let email = crate::list(&result)?
            .iter()
            .find(|m| m["id"] == id)
            .ok_or("The submitted message no longer exists.")?;
        if email["mailboxIds"][sent] == true && email["keywords"]["$draft"] != true {
            return Ok(json!("server"));
        }
        // A server can accept the submission but fail the implicit onSuccessUpdateEmail.
        // Repair only the original draft at the observed revision after proving acceptance.
        let drafts = required(role(&boxes, "drafts")?, "id")?;
        if email["mailboxIds"][drafts] != true
            || email["keywords"]["$draft"] != true
            || self.submission_exists(outgoing).await? != true
        {
            return Err("The server has not confirmed a submitted draft to file.".into());
        }
        let args = json!({
            "ifInState": required(&result,"state")?,
            "update": {id: {
                "keywords/$draft": Value::Null,
                format!("mailboxIds/{}",pointer(drafts)): Value::Null,
                format!("mailboxIds/{}",pointer(sent)): true
            }}
        });
        let response = self.invoke("Email/set", args).await?;
        if response["updated"].get(id).is_none() {
            return Err("The server did not confirm the Sent copy.".into());
        }
        Ok(json!("filed"))
    }
}
