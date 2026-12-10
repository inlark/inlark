use crate::{JmapResult, array, required, string};
use reqwest::{Client, Method, Url, header};
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::time::Duration;

pub(crate) const CORE: &str = "urn:ietf:params:jmap:core";
pub(crate) const MAIL: &str = "urn:ietf:params:jmap:mail";
pub(crate) const SUBMISSION: &str = "urn:ietf:params:jmap:submission";
const JSON_LIMIT: usize = 64 * 1024 * 1024;
static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();

pub(crate) struct Session<'a> {
    pub account: &'a Value,
    pub data: Value,
    base: Url,
    username: &'a str,
    password: &'a str,
    client: &'static Client,
}

fn trusted(base: &Url, url: Url) -> JmapResult<Url> {
    if url.origin() != base.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("The server advertised an endpoint outside its trusted origin.".into());
    }
    Ok(url)
}

fn parse_base(value: &str) -> JmapResult<Url> {
    let url = Url::parse(value).map_err(|_| "Enter a valid JMAP server URL.")?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    if !(url.scheme() == "https" || (local && url.scheme() == "http")) || url.host().is_none() {
        return Err("Use HTTPS for the mail server, or HTTP on localhost.".into());
    }
    trusted(&url, url.clone())
}

fn encoded(value: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            result.push(byte as char);
        } else {
            write!(&mut result, "%{byte:02X}").unwrap();
        }
    }
    result
}

impl<'a> Session<'a> {
    pub async fn discover(account: &'a Value, credentials: &'a Value) -> JmapResult<Self> {
        let config = &account["config"];
        if config["protocol"] != "jmap" {
            return Err("A JMAP connection is required.".into());
        }
        let base = parse_base(required(config, "serverUrl")?)?;
        let username = required(config, "username")?;
        if username.contains(':') {
            return Err("The login name cannot contain a colon.".into());
        }
        let client = CLIENT
            .get_or_init(|| {
                Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
                    .connect_timeout(Duration::from_secs(15))
                    .timeout(Duration::from_secs(90))
                    .build()
                    .map_err(|_| "The secure HTTP client could not be initialized.".to_owned())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let mut session = Self {
            account,
            base,
            username,
            password: required(credentials, "password")?,
            client,
            data: Value::Null,
        };
        let mut url = session.base.clone();
        if url.path() == "/" {
            url.set_path("/.well-known/jmap");
        }
        let (raw, document_url) = session
            .request_at(Method::GET, url, None, 2 * 1024 * 1024)
            .await?;
        session.base = document_url;
        session.data =
            serde_json::from_slice(&raw).map_err(|_| "Invalid JMAP session response.")?;
        if !session.data["capabilities"][MAIL].is_object() || !session.data["accounts"].is_object()
        {
            return Err("This server does not provide JMAP Mail.".into());
        }
        for key in ["apiUrl", "uploadUrl", "downloadUrl"] {
            session.endpoint(required(&session.data, key)?)?;
        }
        Ok(session)
    }

    pub fn endpoint(&self, value: &str) -> JmapResult<Url> {
        let url = self
            .base
            .join(value)
            .map_err(|_| "Invalid JMAP endpoint.")?;
        trusted(&self.base, url)
    }

    pub fn blob_url(&self, field: &str, values: &[(&str, &str)]) -> JmapResult<Url> {
        let mut template = required(&self.data, field)?.to_owned();
        for (key, value) in values {
            template = template.replace(&format!("{{{key}}}"), &encoded(value));
        }
        if template.contains(['{', '}']) {
            return Err("Unsupported JMAP URL template.".into());
        }
        self.endpoint(&template)
    }

    pub async fn request(
        &self,
        method: Method,
        url: Url,
        payload: Option<(&str, Vec<u8>)>,
        limit: usize,
    ) -> JmapResult<Vec<u8>> {
        Ok(self.request_at(method, url, payload, limit).await?.0)
    }

    async fn request_at(
        &self,
        method: Method,
        mut url: Url,
        payload: Option<(&str, Vec<u8>)>,
        limit: usize,
    ) -> JmapResult<(Vec<u8>, Url)> {
        let mut body = payload;
        for redirect in 0..=4 {
            url = trusted(&self.base, url)?;
            let mut request = self
                .client
                .request(method.clone(), url.clone())
                .basic_auth(self.username, Some(self.password));
            if let Some((kind, bytes)) = body.take() {
                request = request.header(header::CONTENT_TYPE, kind).body(bytes);
            }
            let mut response = request
                .send()
                .await
                .map_err(|_| "The mail server could not be reached securely.")?;
            let status = response.status();
            if status.is_redirection() {
                if method != Method::GET || redirect == 4 {
                    return Err("The mail server redirected this operation.".into());
                }
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or("Invalid JMAP redirect.")?;
                url = url.join(location).map_err(|_| "Invalid JMAP redirect.")?;
                continue;
            }
            if !status.is_success() {
                return Err(match status.as_u16() {
                    401 | 403 => "The server rejected these credentials or permissions.".into(),
                    429 => "The server is limiting requests. Try again later.".into(),
                    _ => format!("The mail server returned HTTP {}.", status.as_u16()),
                });
            }
            if response.content_length().is_some_and(|n| n > limit as u64) {
                return Err("The server response exceeds the size limit.".into());
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| "The server response was interrupted.")?
            {
                if chunk.len() > limit - bytes.len() {
                    return Err("The server response exceeds the size limit.".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            return Ok((bytes, url));
        }
        Err("Too many JMAP redirects.".into())
    }

    pub fn remote(&self) -> JmapResult<&str> {
        let id = required(self.account, "remoteId")?;
        if !self.data["accounts"][id]["accountCapabilities"][MAIL].is_object() {
            return Err("This mail account is no longer available.".into());
        }
        Ok(id)
    }

    pub fn has_submission(&self) -> bool {
        self.remote().is_ok_and(|id| {
            self.data["capabilities"][SUBMISSION].is_object()
                && self.data["accounts"][id]["accountCapabilities"][SUBMISSION].is_object()
        })
    }

    pub fn limit(&self, name: &str, fallback: usize) -> usize {
        self.data["capabilities"][CORE][name]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(fallback)
            .max(1)
    }

    pub async fn invoke(&self, method: &str, mut args: Value) -> JmapResult<Value> {
        let remote = self.remote()?;
        args["accountId"] = json!(remote);
        let submission = method.starts_with("Identity/") || method.starts_with("EmailSubmission/");
        let mut using = vec![CORE, MAIL];
        if submission {
            if !self.has_submission() {
                return Err("The mail account does not support submission.".into());
            }
            using.push(SUBMISSION);
        }
        let request = json!({"using":using,"methodCalls":[[method,args,"1"]]});
        let url = self.endpoint(required(&self.data, "apiUrl")?)?;
        let bytes = self
            .request(
                Method::POST,
                url,
                Some((
                    "application/json",
                    serde_json::to_vec(&request).map_err(|_| "Invalid JMAP request.")?,
                )),
                JSON_LIMIT,
            )
            .await?;
        let data: Value =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid JMAP API response.")?;
        let result = array(&data["methodResponses"])
            .iter()
            .find(|r| r[2] == "1" && (r[0] == method || r[0] == "error"))
            .ok_or("Missing JMAP method response.")?;
        if result[0] == "error" {
            let code = error_type(&result[1]);
            if method == "EmailSubmission/set"
                && matches!(
                    code,
                    "forbidden"
                        | "accountReadOnly"
                        | "invalidArguments"
                        | "accountNotFound"
                        | "accountNotSupportedByMethod"
                        | "stateMismatch"
                        | "unknownMethod"
                )
            {
                return Err(format!(
                    "submissionRejected: The server refused submission ({code})."
                ));
            }
            return Err(format!("{method} failed ({code})."));
        }
        if result[1]["accountId"] != remote {
            return Err("The server returned a response for a different account.".into());
        }
        let mut value = result[1].clone();
        if method == "EmailSubmission/set"
            && let Some(id) = args["create"]["send"]["emailId"].as_str()
        {
            let filed = array(&data["methodResponses"]).iter().any(|r| {
                r[0] == "Email/set"
                    && r[2] == "1"
                    && r[1]["accountId"] == remote
                    && r[1]["updated"].get(id).is_some()
            });
            value["sentCopyPending"] = json!(!filed);
        }
        Ok(value)
    }
}

// Only protocol error names reach logs or the UI. Descriptions can echo caller data.
pub(crate) fn error_type(error: &Value) -> &str {
    match string(&error["type"]) {
        code @ ("forbidden"
        | "accountReadOnly"
        | "invalidArguments"
        | "accountNotFound"
        | "accountNotSupportedByMethod"
        | "stateMismatch"
        | "unknownMethod"
        | "invalidProperties"
        | "overQuota"
        | "tooLarge"
        | "notFound"
        | "blobNotFound"
        | "invalidEmail"
        | "mailboxHasEmail"
        | "mailboxHasChild"
        | "alreadyExists"
        | "invalidRecipients"
        | "forbiddenFrom"
        | "forbiddenToSend"
        | "rateLimit"
        | "tooManyRecipients"
        | "serverFail"
        | "serverPartialFail"
        | "unsupportedFilter"
        | "requestTooLarge") => code,
        _ => "unknown",
    }
}
