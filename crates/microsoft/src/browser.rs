use crate::{
    CLIENT_ID,
    auth::{cancelled_result, failure, oauth_failure},
    http::{Http, Reply, Request, TOKEN_ENDPOINT},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
    time::timeout,
};

const AUTHORIZATION: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
const CONSENT: &str = "openid email offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send https://graph.microsoft.com/Mail.Send";
const EXCHANGE: &str = "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send openid email offline_access";

fn random<const N: usize>() -> Result<String, String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "Could not securely start Microsoft sign-in.")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) async fn start(
    email: &str,
    http: Http,
    mut cancelled: watch::Receiver<bool>,
) -> Result<(String, oneshot::Receiver<Result<Reply, Value>>), String> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| "Could not open the local Microsoft sign-in callback.")?;
    let redirect = format!(
        "http://{}/",
        listener
            .local_addr()
            .map_err(|_| "Could not read the local callback address.")?
    );
    let verifier = random::<48>()?;
    let state = random::<24>()?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(AUTHORIZATION).unwrap();
    url.query_pairs_mut().extend_pairs([
        ("client_id", CLIENT_ID),
        ("response_type", "code"),
        ("response_mode", "query"),
        ("redirect_uri", redirect.as_str()),
        ("scope", CONSENT),
        ("prompt", "select_account"),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
        ("state", &state),
    ]);
    if email.trim().contains('@') {
        url.query_pairs_mut()
            .append_pair("login_hint", email.trim());
    }
    let (send, result) = oneshot::channel();
    tokio::spawn(async move {
        let outcome = tokio::select! {
            biased;
            _ = cancelled.changed() => Err(cancelled_result()),
            result = timeout(Duration::from_secs(600), callback(listener,&redirect,&state,&verifier,http)) =>
                result.unwrap_or_else(|_| Err(failure("timeout","Microsoft sign-in timed out. Start again."))),
        };
        let _ = send.send(outcome);
    });
    Ok((url.to_string(), result))
}

async fn callback(
    listener: TcpListener,
    redirect: &str,
    state: &str,
    verifier: &str,
    http: Http,
) -> Result<Reply, Value> {
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|_| failure("failed", "The local Microsoft sign-in callback closed."))?;
        let Some(params) = timeout(Duration::from_secs(2), request(&mut stream, state))
            .await
            .ok()
            .flatten()
        else {
            let _ = timeout(
                Duration::from_secs(1),
                stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                ),
            )
            .await;
            continue;
        };
        drop(listener);
        let outcome = if let Some(code) = params["code"]
            .as_str()
            .filter(|s| !s.is_empty() && params["error"].is_null())
        {
            let fields = [
                ("client_id", CLIENT_ID),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", redirect),
                ("code_verifier", verifier),
                ("scope", EXCHANGE),
            ];
            match http.post(Request::Auth(TOKEN_ENDPOINT, &fields)).await {
                Ok(reply)
                    if reply.status == 200
                        && ["access_token", "refresh_token"].iter().all(|k| {
                            reply.body[k].as_str().is_some_and(|s| !s.trim().is_empty())
                        }) =>
                {
                    Ok(reply)
                }
                Ok(reply) => Err(oauth_failure(&reply.body)),
                Err(_) => Err(failure(
                    "failed",
                    "Microsoft's sign-in service could not be reached. Try again.",
                )),
            }
        } else {
            Err(oauth_failure(&params))
        };
        let title = if outcome.is_ok() {
            "You're signed in"
        } else {
            "Sign-in didn't finish"
        };
        let script = "history.replaceState(null,'','/')";
        let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(script));
        let css = ":root{color-scheme:light dark}body{margin:0;min-height:100vh;display:grid;place-items:center;font:15px/1.6 system-ui,sans-serif;background:#fbfbfc;color:#1c1c21}main{max-width:26rem;padding:2rem}h1{margin:0 0 .5rem;font-size:20px;font-weight:600;letter-spacing:-.4px}p{margin:0;color:#6b6b76}@media(prefers-color-scheme:dark){body{background:#101014;color:#ededf0}p{color:#9a9aa6}}";
        let style_hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(css));
        let body = format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>inlark</title><style>{css}</style><script>{script}</script></head><body><main><h1>{title}</h1><p>You can close this tab and go back to inlark.</p></main></body></html>"#
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Security-Policy: default-src 'none'; style-src 'sha256-{style_hash}'; script-src 'sha256-{hash}'\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = timeout(
            Duration::from_secs(1),
            stream.write_all(response.as_bytes()),
        )
        .await;
        return outcome;
    }
}

async fn request(stream: &mut TcpStream, state: &str) -> Option<Value> {
    let mut header = Vec::new();
    let mut chunk = [0; 1024];
    while header.len() < 16384 {
        let count = stream.read(&mut chunk).await.ok()?;
        if count == 0 {
            return None;
        }
        header.extend_from_slice(&chunk[..count]);
        if header.windows(4).any(|s| s == b"\r\n\r\n") {
            let line = header.split(|b| *b == b'\n').next()?;
            let mut pieces = std::str::from_utf8(line).ok()?.split_ascii_whitespace();
            if pieces.next()? != "GET" {
                return None;
            }
            let query = pieces.next()?.strip_prefix("/?")?;
            if !matches!(pieces.next()?, "HTTP/1.1" | "HTTP/1.0") || pieces.next().is_some() {
                return None;
            }
            let url = Url::parse(&format!("http://127.0.0.1/?{query}")).ok()?;
            let mut params = json!({});
            for (key, value) in url.query_pairs() {
                if params.get(key.as_ref()).is_some() {
                    return None;
                }
                params[key.as_ref()] = Value::String(value.into_owned());
            }
            return (params["state"] == state).then_some(params);
        }
    }
    None
}
