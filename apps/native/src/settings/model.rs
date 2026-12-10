use serde_json::{Value, json};

pub(super) fn valid_address(s: &str) -> bool {
    s.len() <= 320
        && !s
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>,;".contains(c))
        && s.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.contains('@') && !domain.is_empty()
        })
}

pub(super) fn microsoft(host: &str) -> bool {
    matches!(
        host.trim()
            .trim_end_matches('.')
            .to_ascii_lowercase()
            .as_str(),
        "outlook.office365.com"
            | "imap-mail.outlook.com"
            | "smtp-mail.outlook.com"
            | "smtp.office365.com"
            | "smtp-legacy.office365.com"
    )
}

pub(super) fn google(host: &str) -> bool {
    matches!(
        host.trim()
            .trim_end_matches('.')
            .to_ascii_lowercase()
            .as_str(),
        "imap.gmail.com" | "imap.googlemail.com" | "smtp.gmail.com" | "smtp.googlemail.com"
    )
}

pub(super) fn mail_password(host: &str, password: String) -> String {
    if google(host) {
        let groups: Vec<_> = password.split_whitespace().collect();
        if groups.len() == 4
            && groups
                .iter()
                .all(|s| s.len() == 4 && s.bytes().all(|c| c.is_ascii_alphabetic()))
        {
            return groups.concat();
        }
    }
    password
}

pub(super) fn identity_key(identity: &Value) -> String {
    json!([identity["accountId"], identity["id"]]).to_string()
}

pub(super) fn can_pin(certificate: &Value, host: &str) -> bool {
    !microsoft(host)
        && matches!(
            certificate["problem"].as_str(),
            Some("selfSigned" | "unknownIssuer" | "otherName" | "changed")
        )
        && certificate["sha256"].as_str().is_some_and(|s| {
            s.len() == 95
                && s.split(':')
                    .all(|byte| byte.len() == 2 && byte.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        && certificate["pem"].as_str().is_some_and(|pem| {
            pem.len() <= 16384
                && pem.starts_with("-----BEGIN CERTIFICATE-----")
                && pem.trim_end().ends_with("-----END CERTIFICATE-----")
        })
}

pub(super) fn setup_code(value: &str) -> Option<String> {
    let digits = value
        .chars()
        .filter(|ch| *ch != '-' && !ch.is_whitespace())
        .collect::<String>();
    if digits.len() != 36 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(
        (0..9)
            .map(|i| &digits[4 * i..4 * i + 4])
            .collect::<Vec<_>>()
            .join("-"),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn certificate_review_respects_validity_and_oauth_endpoints() {
        let mut cert = json!({"sha256":vec!["AB";32].join(":"),"pem":"-----BEGIN CERTIFICATE-----\nAA==\n-----END CERTIFICATE-----","problem":"selfSigned"});
        assert!(can_pin(&cert, "mail.example.test"));
        assert!(!can_pin(&cert, "outlook.office365.com"));
        for reason in ["expired", "notYetValid", "unrecognized"] {
            cert["problem"] = json!(reason);
            assert!(!can_pin(&cert, "mail.example.test"));
        }
    }

    #[test]
    fn passwords_only_normalize_google_app_password_groups() {
        let grouped = " abcd efgh ijkl mnop ";
        assert_eq!(
            mail_password("IMAP.GMAIL.COM.", grouped.into()),
            "abcdefghijklmnop"
        );
        assert_eq!(mail_password("imap.example.com", grouped.into()), grouped);
        assert_eq!(
            mail_password("smtp.gmail.com", " space inside ".into()),
            " space inside "
        );
    }
    #[test]
    fn microsoft_endpoints_are_exact() {
        assert!(microsoft("outlook.office365.com"));
        assert!(!microsoft("outlook.office365.com.example.net"));
    }
    #[test]
    fn signatures_share_the_desktop_identity_key_format() {
        assert_eq!(
            identity_key(&json!({"accountId":"a","id":"i\"d"})),
            r#"["a","i\"d"]"#
        );
    }

    #[test]
    fn setup_code_accepts_the_displayed_code_and_unformatted_digits() {
        let code = "1234-5678-9012-3456-7890-1234-5678-9012-3456";
        assert_eq!(setup_code(code).as_deref(), Some(code));
        assert_eq!(setup_code(&code.replace('-', "")).as_deref(), Some(code));
        assert!(setup_code(&code.replace("1234", "abcd")).is_none());
    }
}
