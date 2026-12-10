use reqwest::{Client, redirect, retry};
use serde_json::Value;
use std::time::Duration;

pub(crate) const DEVICE_ENDPOINT: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/devicecode";
pub(crate) const TOKEN_ENDPOINT: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/token";
const GRAPH_ENDPOINT: &str = "https://graph.microsoft.com/v1.0/me/sendMail";

#[derive(Clone)]
pub(crate) enum Http {
    Microsoft(Client),
    #[cfg(test)]
    Mock(std::sync::Arc<crate::tests::Mock>),
}

pub(crate) enum Request<'a> {
    Auth(&'static str, &'a [(&'static str, &'a str)]),
    Graph {
        token: &'a str,
        body: String,
        probe: bool,
    },
}

pub(crate) struct Reply {
    pub status: u16,
    pub body: Value,
}

pub(crate) enum Failure {
    Connect,
    Unknown,
}

impl Http {
    pub fn new() -> Result<Self, String> {
        Client::builder()
            .https_only(true)
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .build()
            .map(Self::Microsoft)
            .map_err(|_| "network: Could not initialize the secure Microsoft connection.".into())
    }

    pub async fn post(&self, request: Request<'_>) -> Result<Reply, Failure> {
        let client = match self {
            Self::Microsoft(client) => client,
            #[cfg(test)]
            Self::Mock(mock) => return mock.post(request).await,
        };
        let request = match request {
            Request::Auth(endpoint, fields) => client
                .post(endpoint)
                .form(fields)
                .timeout(Duration::from_secs(30)),
            Request::Graph { token, body, probe } => client
                .post(GRAPH_ENDPOINT)
                .bearer_auth(token)
                .header("Content-Type", "text/plain")
                .body(body)
                .timeout(Duration::from_secs(if probe { 30 } else { 120 })),
        };
        let mut response = request.send().await.map_err(|error| {
            if error.is_connect() {
                Failure::Connect
            } else {
                Failure::Unknown
            }
        })?;
        let status = response.status().as_u16();
        let mut body = Vec::new();
        // After headers arrive, even a truncated or timed-out body cannot change the status.
        if status != 202 {
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) if body.len() + chunk.len() <= 65536 => {
                        body.extend_from_slice(&chunk)
                    }
                    Ok(None) => break,
                    _ => {
                        body.clear();
                        break;
                    }
                }
            }
        }
        Ok(Reply {
            status,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        })
    }
}
