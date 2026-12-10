use crate::http::{Failure, Http, Reply, Request};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub const GRAPH_MESSAGE_LIMIT: usize = 2_900_000;
const TOO_LARGE: &str = "submissionRejected: This mailbox has SMTP switched off. Graph accepts messages up to about 2.9 MB with attachments. Remove or shrink attachments and try again. Nothing was sent.";
const UNCERTAIN: &str = "submissionUncertain: Microsoft did not confirm whether it accepted this message. Check Sent or ask a recipient before sending again.";
const VERIFY_FAILED: &str =
    "outgoingNetwork: Microsoft could not check sending for this mailbox. Try again in a moment.";

pub async fn verify_graph(token: &str) -> Result<(), String> {
    probe(&Http::new().map_err(|_| VERIFY_FAILED)?, token).await
}

pub async fn submit_graph(token: &str, outgoing: &Value) -> Result<Value, String> {
    let http = Http::new().map_err(
        |_| "outgoingNetwork: Could not initialize the connection to Microsoft. Nothing was sent.",
    )?;
    submit(&http, token, outgoing).await
}

pub(super) async fn probe(http: &Http, token: &str) -> Result<(), String> {
    let reply = http
        .post(Request::Graph {
            token,
            body: "!".into(),
            probe: true,
        })
        .await
        .map_err(|_| VERIFY_FAILED)?;
    let error = &reply.body["error"];
    if reply.status == 400
        && (error["code"] == "ErrorMimeContentInvalidBase64String"
            || error["message"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .contains("invalid base64 string for mime content"))
    {
        return Ok(());
    }
    if matches!(reply.status, 401 | 403 | 404) {
        return Err(explained(
            "outgoingAuthentication: SMTP is disabled and Microsoft did not allow inlark to send for this mailbox through Graph.",
            &reply,
            token,
        ));
    }
    Err(VERIFY_FAILED.into())
}

fn addresses(value: &Value) -> Result<&[Value], String> {
    let invalid =
        "submissionRejected: The outgoing message contains an invalid recipient. Nothing was sent.";
    let list = value.as_array().ok_or(invalid)?;
    for item in list {
        let address = item.as_str().ok_or(invalid)?;
        if address.trim().is_empty() || address.chars().any(char::is_control) {
            return Err(invalid.into());
        }
    }
    Ok(list)
}

fn graph_body(message: &Value) -> Result<String, String> {
    let mime = message["mime"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("submissionRejected: The message was not prepared.")?;
    if mime.len() > GRAPH_MESSAGE_LIMIT.div_ceil(3) * 4 {
        return Err(TOO_LARGE.into());
    }
    let raw = STANDARD
        .decode(mime)
        .map_err(|_| "submissionRejected: The prepared MIME is invalid.")?;
    if raw.len() > GRAPH_MESSAGE_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let bcc = &message["envelope"]["bcc"];
    if bcc.is_null() {
        return Ok(mime.into());
    }
    let bcc = addresses(bcc)?;
    if bcc.is_empty() {
        return Ok(mime.into());
    }

    // The IMAP provider prepares MIME without Bcc. Graph has no separate envelope.
    // Prepending this header preserves every byte of a signed or encrypted message.
    let mut bytes = b"Bcc: ".to_vec();
    for (i, address) in bcc.iter().enumerate() {
        let address = address.as_str().unwrap();
        let separator: &[u8] = if i == 0 { b"" } else { b",\r\n " };
        if bytes.len() + separator.len() + address.len() + 2 + raw.len() > GRAPH_MESSAGE_LIMIT {
            return Err(TOO_LARGE.into());
        }
        bytes.extend_from_slice(separator);
        bytes.extend_from_slice(address.as_bytes());
    }
    bytes.extend_from_slice(b"\r\n");
    bytes.extend_from_slice(&raw);
    Ok(STANDARD.encode(bytes))
}

pub(super) async fn submit(http: &Http, token: &str, outgoing: &Value) -> Result<Value, String> {
    let recipients = addresses(&outgoing["envelope"]["to"])?;
    if recipients.is_empty() {
        return Err("submissionRejected: The message has no recipients.".into());
    }
    let body = graph_body(outgoing)?;
    let reply = http
        .post(Request::Graph {
            token,
            body,
            probe: false,
        })
        .await
        .map_err(|failure| match failure {
            Failure::Connect => {
                "outgoingNetwork: Microsoft could not be reached. Nothing was sent."
            }
            Failure::Unknown => UNCERTAIN,
        })?;
    if reply.status == 202 {
        return Ok(json!({"accepted":recipients, "rejected":[]}));
    }
    let reason = refusal(&reply);
    if reason.starts_with("submissionRejected:") {
        return Err(explained(reason, &reply, token));
    }
    Err(reason.into())
}

fn refusal(reply: &Reply) -> &'static str {
    let code = reply.body["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match reply.status {
        401 => {
            "outgoingAuthentication: Microsoft did not accept this sign-in for sending. Sign in with Microsoft again."
        }
        413 => TOO_LARGE,
        _ if code.contains("sizeexceeded") || code.contains("toolarge") => TOO_LARGE,
        429 | 503 => {
            "outgoingNetwork: Microsoft is temporarily limiting sending. Nothing was sent. Try again in a few minutes."
        }
        _ if code.contains("sendasdenied") => {
            "submissionRejected: Microsoft refused the From address. Check that the signed-in mailbox may send from this alias. Nothing was sent."
        }
        400..500 => "submissionRejected: Microsoft refused the message. Nothing was sent.",
        _ => UNCERTAIN,
    }
}

/// Keep the server's explanation bounded and single-line. Authentication errors never
/// include raw OAuth responses, and a Graph reply echoing the bearer is discarded.
fn explained(reason: &str, reply: &Reply, token: &str) -> String {
    let Some(detail) = reply.body["error"]["message"].as_str() else {
        return reason.into();
    };
    if detail.trim().is_empty() || (!token.is_empty() && detail.contains(token)) {
        return reason.into();
    }
    let clean: String = detail
        .trim()
        .chars()
        .take(300)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("{reason} Microsoft said “{clean}”")
}
