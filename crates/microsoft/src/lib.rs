//! Microsoft public-client enrollment and MIME submission for the native mail service.

mod auth;
mod browser;
mod graph;
mod http;

pub use auth::{MicrosoftAuth, MicrosoftSession, Resource};
pub use graph::{GRAPH_MESSAGE_LIMIT, submit_graph, verify_graph};

pub const CLIENT_ID: &str = "75e89ace-e7ac-4516-9e1c-daf835270869";

fn normalized_host(host: &str) -> String {
    let host = host.trim();
    host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase()
}

pub fn is_microsoft_mail_host(host: &str) -> bool {
    matches!(
        normalized_host(host).as_str(),
        "outlook.office365.com"
            | "imap-mail.outlook.com"
            | "smtp-mail.outlook.com"
            | "smtp.office365.com"
            | "smtp-legacy.office365.com"
    )
}

pub fn is_microsoft_personal_host(host: &str) -> bool {
    matches!(
        normalized_host(host).as_str(),
        "imap-mail.outlook.com" | "smtp-mail.outlook.com"
    )
}

pub fn smtp_host(personal: bool) -> &'static str {
    if personal {
        "smtp-mail.outlook.com"
    } else {
        "smtp.office365.com"
    }
}

pub fn is_microsoft_smtp_disabled(reply: &str) -> bool {
    reply
        .to_ascii_lowercase()
        .contains("smtpclientauthentication is disabled")
}

pub fn is_microsoft_imap_disabled(reply: &str) -> bool {
    reply
        .to_ascii_lowercase()
        .contains("authenticated but not connected")
}

#[cfg(test)]
mod tests;
