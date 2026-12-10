use crate::{
    CLIENT_ID,
    http::{DEVICE_ENDPOINT, Http, Reply, Request, TOKEN_ENDPOINT},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    time::{Instant, sleep, sleep_until},
};
use uuid::Uuid;

const PERSONAL_DIRECTORY: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
// One audience per device grant. Static consent covers the delegated permissions
// registered on the app for both Exchange and Graph. Renew for each audience separately.
const DEVICE_SCOPES: &str = "https://outlook.office.com/.default openid email offline_access";
const MAIL_SCOPES: &str = "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access";
const GRAPH_SCOPES: &str = "https://graph.microsoft.com/Mail.Send offline_access";
const NETWORK: &str = "network: Microsoft’s sign-in service could not be reached. Check your connection and try again.";
const AUTHENTICATION: &str =
    "authentication: Microsoft did not accept this sign-in. Sign in with Microsoft again.";
const GRANT_LIFETIME: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resource {
    Mail,
    Graph,
}

struct CachedToken {
    token: String,
    expires: Instant,
}

struct Tokens {
    refresh: String,
    needs_save: bool,
    access: HashMap<Resource, CachedToken>,
}

#[derive(Clone)]
pub struct MicrosoftSession {
    pub personal: bool,
    pub email: Option<String>,
    http: Http,
    tokens: Arc<AsyncMutex<Tokens>>,
}

impl MicrosoftSession {
    pub async fn refresh_token(&self) -> String {
        self.tokens.lock().await.refresh.clone()
    }

    pub async fn access_token(
        &self,
        resource: Resource,
        mut persist: impl FnMut(&str) -> Result<(), String>,
    ) -> Result<String, String> {
        let mut tokens = self.tokens.lock().await;
        if tokens.needs_save {
            persist(&tokens.refresh)?;
            tokens.needs_save = false;
        }
        if let Some(cached) = tokens.access.get(&resource)
            && cached.expires.saturating_duration_since(Instant::now()) > Duration::from_secs(300)
        {
            return Ok(cached.token.clone());
        }

        let (scope, network_error) = match resource {
            Resource::Mail => (MAIL_SCOPES, NETWORK),
            Resource::Graph => (
                GRAPH_SCOPES,
                "outgoingNetwork: Microsoft's sign-in service could not be reached. Nothing was sent.",
            ),
        };
        let fields = [
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("scope", scope),
            ("refresh_token", tokens.refresh.as_str()),
        ];
        let reply = self
            .http
            .post(Request::Auth(TOKEN_ENDPOINT, &fields))
            .await
            .map_err(|_| network_error)?;
        if temporary(&reply) {
            return Err(network_error.into());
        }
        let access = access_token(&reply).ok_or(match resource {
            Resource::Mail => AUTHENTICATION,
            Resource::Graph => "outgoingAuthentication: Microsoft did not grant permission to send for this mailbox. Sign in with Microsoft again.",
        })?;
        let result = access.token.clone();
        tokens.access.insert(resource, access);
        if let Some(rotated) = string(&reply.body, "refresh_token")
            && rotated != tokens.refresh
        {
            tokens.refresh = rotated.to_owned();
            tokens.needs_save = true;
            persist(&tokens.refresh)?;
            tokens.needs_save = false;
        }
        Ok(result)
    }
}

struct Challenge {
    code: String,
    expires: Instant,
    interval: Duration,
}

enum Flow {
    Device(Challenge),
    Browser(tokio::sync::oneshot::Receiver<Result<Reply, Value>>),
}

struct Pending {
    id: String,
    cancel: watch::Sender<bool>,
    challenge: Option<Flow>,
}

#[derive(Default)]
struct State {
    pending: Option<Pending>,
    grants: HashMap<String, (MicrosoftSession, Instant)>,
}

pub struct MicrosoftAuth {
    http: Http,
    state: Mutex<State>,
}

impl MicrosoftAuth {
    #[cfg(test)]
    pub(crate) fn for_test(mock: Arc<crate::tests::Mock>) -> Self {
        Self {
            http: Http::Mock(mock),
            state: Mutex::default(),
        }
    }

    pub fn new() -> Result<Self, String> {
        Ok(Self {
            http: Http::new()?,
            state: Mutex::default(),
        })
    }

    pub fn resume(
        &self,
        refresh_token: String,
        personal: bool,
        email: Option<String>,
    ) -> MicrosoftSession {
        MicrosoftSession {
            http: self.http.clone(),
            personal,
            email,
            tokens: Arc::new(AsyncMutex::new(Tokens {
                refresh: refresh_token,
                needs_save: false,
                access: HashMap::new(),
            })),
        }
    }

    fn begin(&self) -> (String, watch::Receiver<bool>) {
        let id = Uuid::new_v4().to_string();
        let (cancel, cancelled) = watch::channel(false);
        {
            let mut state = self.state.lock().unwrap();
            if let Some(old) = state.pending.replace(Pending {
                id: id.clone(),
                cancel,
                challenge: None,
            }) {
                old.cancel.send_replace(true);
            }
            sweep(&mut state);
        }
        (id, cancelled)
    }

    pub async fn start(&self, email: &str) -> Result<Value, String> {
        let (id, cancelled) = self.begin();
        let (url, result) = crate::browser::start(email, self.http.clone(), cancelled).await?;
        let mut state = self.state.lock().unwrap();
        let pending = state
            .pending
            .as_mut()
            .filter(|p| p.id == id && !*p.cancel.borrow())
            .ok_or("Microsoft sign-in was cancelled.")?;
        pending.challenge = Some(Flow::Browser(result));
        Ok(json!({"id":id, "url":url}))
    }

    pub async fn start_device(&self, _email: &str) -> Result<Value, String> {
        let (id, mut cancelled) = self.begin();
        let fields = [("client_id", CLIENT_ID), ("scope", DEVICE_SCOPES)];
        let response = tokio::select! {
            biased;
            _ = cancelled.changed() => return Err("Microsoft sign-in was cancelled.".into()),
            response = self.http.post(Request::Auth(DEVICE_ENDPOINT, &fields)) => response,
        };
        let mut state = self.state.lock().unwrap();
        let pending = state
            .pending
            .as_mut()
            .filter(|p| p.id == id && !*p.cancel.borrow())
            .ok_or("Microsoft sign-in was cancelled.")?;
        let info = response
            .map_err(|_| NETWORK.to_owned())
            .and_then(device_info);
        match info {
            Ok((challenge, mut view)) => {
                pending.challenge = Some(Flow::Device(challenge));
                view["id"] = Value::String(id);
                Ok(view)
            }
            Err(error) => {
                state.pending = None;
                Err(error)
            }
        }
    }

    pub fn cancel(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        if let Some(pending) = state.pending.as_mut().filter(|p| p.id == id) {
            pending.cancel.send_replace(true);
            pending.challenge = None;
        }
    }

    pub async fn finish(&self, id: &str) -> Result<Value, String> {
        let (challenge, mut cancelled) = {
            let mut state = self.state.lock().unwrap();
            let Some(pending) = state.pending.as_mut().filter(|p| p.id == id) else {
                return Ok(failure(
                    "failed",
                    "This sign-in is no longer waiting. Start again.",
                ));
            };
            if *pending.cancel.borrow() {
                return Ok(cancelled_result());
            }
            let Some(challenge) = pending.challenge.take() else {
                return Ok(failure("failed", "This sign-in is already being checked."));
            };
            (challenge, pending.cancel.subscribe())
        };
        let outcome = tokio::select! {
            biased;
            _ = cancelled.changed() => Err(cancelled_result()),
            result = async {
                match challenge {
                    Flow::Browser(result) => {
                        let reply = result.await.map_err(|_| cancelled_result())??;
                        self.session_from(&reply).await
                    }
                    Flow::Device(device) => tokio::select! {
                        biased;
                        _ = sleep_until(device.expires) => Err(expired()),
                        result = self.poll(&device) => result,
                    }
                }
            } => result,
        };
        let mut state = self.state.lock().unwrap();
        if !state
            .pending
            .as_ref()
            .is_some_and(|p| p.id == id && !*p.cancel.borrow())
        {
            return Ok(cancelled_result());
        }
        state.pending = None;
        let session = match outcome {
            Ok(session) => session,
            Err(failure) => return Ok(failure),
        };
        let grant = Uuid::new_v4().to_string();
        let mut view = json!({"ok":true, "grant":grant, "personal":session.personal});
        if let Some(email) = &session.email {
            view["email"] = json!(email);
        }
        sweep(&mut state);
        state.grants.insert(grant, (session, Instant::now()));
        Ok(view)
    }

    async fn poll(&self, challenge: &Challenge) -> Result<MicrosoftSession, Value> {
        let mut interval = challenge.interval;
        let fields = [
            ("client_id", CLIENT_ID),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", challenge.code.as_str()),
        ];
        loop {
            sleep(interval).await;
            let response = self.http.post(Request::Auth(TOKEN_ENDPOINT, &fields)).await;
            let reply = match response {
                Ok(reply) if string(&reply.body, "error") == Some("slow_down") => {
                    interval += Duration::from_secs(5);
                    continue;
                }
                Ok(reply) if !temporary(&reply) => reply,
                // Back off network failures and throttling until the device code expires.
                _ => {
                    interval = interval.saturating_mul(2);
                    continue;
                }
            };
            if reply.status == 200 {
                return self.session_from(&reply).await;
            }
            match string(&reply.body, "error") {
                Some("authorization_pending") => (),
                _ => return Err(oauth_failure(&reply.body)),
            }
        }
    }

    async fn session_from(&self, reply: &Reply) -> Result<MicrosoftSession, Value> {
        let access = access_token(reply).ok_or_else(|| oauth_failure(&reply.body))?;
        let refresh = string(&reply.body, "refresh_token").ok_or_else(|| {
            failure(
                "failed",
                "Microsoft did not allow inlark to stay signed in. Start again.",
            )
        })?;
        let (personal, email) = identity(&reply.body);
        let session = self.resume(refresh.into(), personal, email);
        session
            .tokens
            .lock()
            .await
            .access
            .insert(Resource::Mail, access);
        Ok(session)
    }

    pub fn grant(&self, id: &str) -> Option<MicrosoftSession> {
        let mut state = self.state.lock().unwrap();
        sweep(&mut state);
        let (session, touched) = state.grants.get_mut(id)?;
        *touched = Instant::now();
        Some(session.clone())
    }

    pub fn release(&self, id: &str) {
        self.state.lock().unwrap().grants.remove(id);
    }
}

fn sweep(state: &mut State) {
    state
        .grants
        .retain(|_, (_, at)| at.elapsed() < GRANT_LIFETIME);
}

fn string<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key)?.as_str().filter(|s| !s.trim().is_empty())
}

fn access_token(reply: &Reply) -> Option<CachedToken> {
    if reply.status != 200 {
        return None;
    }
    Some(CachedToken {
        token: string(&reply.body, "access_token")?.into(),
        expires: Instant::now()
            + Duration::from_secs(reply.body["expires_in"].as_u64().unwrap_or(3600).min(86400)),
    })
}

fn temporary(reply: &Reply) -> bool {
    reply.status == 429
        || reply.status >= 500
        || string(&reply.body, "error") == Some("temporarily_unavailable")
}

fn device_info(reply: Reply) -> Result<(Challenge, Value), String> {
    if temporary(&reply) {
        return Err(NETWORK.into());
    }
    if reply.status != 200 {
        return Err(oauth_failure(&reply.body)["message"]
            .as_str()
            .unwrap()
            .into());
    }
    let invalid = "Microsoft returned an incomplete device sign-in. Start again.";
    let body = reply.body;
    let url = string(&body, "verification_uri")
        .and_then(|s| reqwest::Url::parse(s).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port().is_none()
                && matches!(
                    url.host_str(),
                    Some("microsoft.com" | "www.microsoft.com" | "login.microsoftonline.com")
                )
        })
        .ok_or(invalid)?;
    let user_code = string(&body, "user_code").ok_or(invalid)?;
    let code = string(&body, "device_code").ok_or(invalid)?.into();
    let ttl = body["expires_in"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or(invalid)?
        .min(3600);
    let interval = Duration::from_secs(body["interval"].as_u64().unwrap_or(5).clamp(1, 3600));
    Ok((
        Challenge {
            code,
            interval,
            expires: Instant::now() + Duration::from_secs(ttl),
        },
        json!({"url":url.as_str(), "userCode":user_code, "expiresIn":ttl}),
    ))
}

// Only consume identity metadata from Microsoft's token endpoint, reached directly over TLS.
fn identity(body: &Value) -> (bool, Option<String>) {
    let claims = string(body, "id_token")
        .and_then(|jwt| jwt.split('.').nth(1))
        .and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok())
        .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
        .unwrap_or_default();
    let email = ["email", "preferred_username"]
        .iter()
        .filter_map(|key| string(&claims, key))
        .find(|email| email.contains('@') && !email.chars().any(char::is_control))
        .map(str::to_owned);
    (string(&claims, "tid") == Some(PERSONAL_DIRECTORY), email)
}

pub(super) fn failure(reason: &str, message: &str) -> Value {
    json!({"ok":false, "reason":reason, "message":message})
}
fn expired() -> Value {
    failure(
        "timeout",
        "The Microsoft device code expired. Start sign-in again.",
    )
}
pub(super) fn cancelled_result() -> Value {
    failure("cancelled", "Microsoft sign-in was cancelled.")
}

pub(super) fn oauth_failure(body: &Value) -> Value {
    let description = string(body, "error_description")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let has_code = |code: u64| {
        body["error_codes"]
            .as_array()
            .is_some_and(|codes| codes.iter().any(|v| v.as_u64() == Some(code)))
            || description
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|s| s == format!("aadsts{code}"))
    };
    if [65001, 90094, 900941, 650052, 650057, 50105, 700016]
        .into_iter()
        .any(has_code)
        || [
            "admin consent",
            "administrator consent",
            "admin approval",
            "administrator approval",
        ]
        .iter()
        .any(|s| description.contains(s))
    {
        return failure(
            "adminApproval",
            "Your organization requires an administrator to approve inlark.",
        );
    }
    match string(body, "error") {
        Some("expired_token" | "code_expired") => expired(),
        Some("access_denied") if description.is_empty() || has_code(65004) => {
            failure("sentBack", "Microsoft returned without completing sign-in.")
        }
        Some("authorization_declined" | "access_denied") => cancelled_result(),
        _ => failure(
            "failed",
            "Microsoft could not finish this sign-in. Start again.",
        ),
    }
}
