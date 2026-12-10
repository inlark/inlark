use std::io;

use percent_encoding::percent_decode_str;
use serde::Serialize;
use serde_json::{Value, json};

pub(crate) const MAX_URI: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Address {
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MailtoDraft {
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub text: String,
}

impl MailtoDraft {
    pub fn seed(&self, account_id: &str) -> Value {
        json!({"mode": "new", "accountId": account_id, "to": self.to, "cc": self.cc,
               "bcc": self.bcc, "subject": self.subject, "text": self.text})
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Invalid email link.")
}

fn decode(input: &str, body: bool) -> io::Result<String> {
    let bytes = input.as_bytes();
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'%'
            && !bytes
                .get(i + 1..i + 3)
                .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
        {
            return Err(invalid());
        }
    }
    let text = percent_decode_str(input)
        .decode_utf8()
        .map_err(|_| invalid())?;
    if text
        .chars()
        .any(|c| c.is_control() && !(body && matches!(c, '\r' | '\n' | '\t')))
    {
        return Err(invalid());
    }
    Ok(text.into_owned())
}

fn addresses(value: &str) -> Vec<Address> {
    let mut quoted = false;
    let mut bracketed = false;
    let mut escaped = false;
    value
        .split(|c| {
            if escaped {
                escaped = false;
                return false;
            }
            match c {
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                '<' if !quoted => bracketed = true,
                '>' if !quoted => bracketed = false,
                ',' | ';' if !quoted && !bracketed => return true,
                _ => {}
            }
            false
        })
        .filter_map(|s| {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            let (name, email) = s
                .strip_suffix('>')
                .and_then(|v| v.rsplit_once('<'))
                .unwrap_or(("", s));
            Some(Address {
                name: name.trim().trim_matches('"').into(),
                email: email.trim().into(),
            })
        })
        .collect()
}

pub fn parse_mailto(uri: &str) -> io::Result<MailtoDraft> {
    let (scheme, rest) = uri.split_once(':').ok_or_else(invalid)?;
    if !scheme.eq_ignore_ascii_case("mailto")
        || rest.starts_with("//")
        || uri.len() > MAX_URI
        || uri.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut draft = MailtoDraft {
        to: addresses(&decode(path, false)?),
        ..Default::default()
    };
    let mut subject = None;
    let mut body = None;
    for field in query.split('&') {
        let (key, value) = field.split_once('=').unwrap_or((field, ""));
        let key = decode(key, false)?.to_ascii_lowercase();
        let value = value.replace('+', " ");
        match key.as_str() {
            "to" => draft.to.extend(addresses(&decode(&value, false)?)),
            "cc" => draft.cc.extend(addresses(&decode(&value, false)?)),
            "bcc" => draft.bcc.extend(addresses(&decode(&value, false)?)),
            "subject" if subject.is_none() => subject = Some(decode(&value, false)?),
            "body" if body.is_none() => body = Some(decode(&value, true)?),
            _ => {}
        }
    }
    draft.subject = subject.unwrap_or_default();
    draft.text = body.unwrap_or_default();
    Ok(draft)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses_and_unicode_fields_reach_composer() {
        let d = parse_mailto("MAILTO:one+tag@example.org,%22Doe%2C%20Jane%22%20%3Cj@e.de%3E?to=extra@e.de&cc=c%2Btag@e.de&bcc=b@e.de&subject=Gr%C3%BC%C3%9Fe+%26+mail&body=One%0D%0ATwo&subject=ignored&attach=/tmp/private").unwrap();
        assert_eq!(d.to.len(), 3);
        assert_eq!(d.to[0].email, "one+tag@example.org");
        assert_eq!(d.to[1].name, "Doe, Jane");
        assert_eq!(d.cc[0].email, "c+tag@e.de");
        assert_eq!(d.bcc[0].email, "b@e.de");
        assert_eq!(d.subject, "Grüße & mail");
        assert_eq!(d.text, "One\r\nTwo");
        assert_eq!(d.seed("a")["to"][1]["email"], "j@e.de");
        assert!(d.seed("a").get("attach").is_none());
    }
    #[test]
    fn rejects_invalid_scheme_authority_and_header_controls() {
        for uri in [
            "https://example.org",
            "mailto://user@host",
            "mailto:%0Approbe",
            "mailto:a?subject=x%0d%0abcc:y",
            "mailto:%gg",
            "mailto:%FF",
            "mailto:?body=%00",
        ] {
            assert!(parse_mailto(uri).is_err());
        }
        assert!(parse_mailto(&format!("mailto:{}", "a".repeat(MAX_URI))).is_err());
        assert_eq!(parse_mailto("mailto:").unwrap(), MailtoDraft::default());
    }
}
