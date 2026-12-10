use super::*;

#[derive(Clone)]
pub(super) struct CertificateReview {
    details: Value,
    // Snapshot only the endpoints that presented this exact leaf in this connection test.
    servers: Vec<(&'static str, Value)>,
}

impl CertificateReview {
    pub(super) fn from_check(config: &Value, result: &Value) -> Vec<Self> {
        let mut reviews: Vec<Self> = Vec::new();
        for side in ["incoming", "outgoing"] {
            let check = &result[side];
            let details = &check["certificate"];
            if check["ok"] != false || !details["sha256"].is_string() || !details["pem"].is_string()
            {
                continue;
            }
            let server = (side, config[side].clone());
            if let Some(review) = reviews.iter_mut().find(|r| r.details == *details) {
                review.servers.push(server);
            } else {
                reviews.push(Self {
                    details: details.clone(),
                    servers: vec![server],
                });
            }
        }
        reviews
    }

    fn trustable(&self) -> bool {
        self.servers.iter().all(|(_, endpoint)| {
            endpoint["host"]
                .as_str()
                .is_some_and(|host| model::can_pin(&self.details, host))
        }) && self.details["validFrom"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .zip(
                self.details["validTo"]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()),
            )
            .is_some_and(|(from, to)| {
                let now = chrono::Utc::now();
                from <= now && now <= to
            })
    }

    fn approve(&self, config: &mut Value) -> bool {
        if config["protocol"] != "imap"
            || !self.trustable()
            || self
                .servers
                .iter()
                .any(|(side, endpoint)| &config[*side] != endpoint)
        {
            return false;
        }
        for (side, _) in &self.servers {
            config[*side]["certificate"] =
                json!({"sha256": self.details["sha256"], "pem": self.details["pem"]});
        }
        true
    }

    fn render(&self, s: Skin, cx: &Context<Settings>) -> Div {
        let details = &self.details;
        let problem = match details["problem"].as_str() {
            Some("selfSigned") => "Self-signed certificate",
            Some("unknownIssuer") => "Unknown certificate authority",
            Some("otherName") => "Certificate issued for a different hostname",
            Some("changed") => "Certificate differs from the one you trusted",
            Some("expired") => "Certificate has expired",
            Some("notYetValid") => "Certificate is not valid yet",
            _ => "Certificate verification failed",
        };
        let mut panel = section(problem, s);
        for (side, endpoint) in &self.servers {
            let protocol = if *side == "incoming" { "IMAP" } else { "SMTP" };
            let security = if endpoint["security"] == "starttls" {
                "STARTTLS"
            } else {
                "TLS"
            };
            panel = panel.child(div().text_sm().text_color(s.strong).child(format!(
                "{} · {}:{} · {}",
                protocol,
                string(endpoint, "host"),
                endpoint["port"],
                security
            )));
        }
        let names = items(&details["names"])
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let date = |key: &str| {
            details[key]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| {
                    d.with_timezone(&chrono::Utc)
                        .format("%d %b %Y, %H:%M UTC")
                        .to_string()
                })
                .unwrap_or_default()
        };
        for (label, value) in [
            ("Issued to", string(details, "subject")),
            ("Server names", names),
            ("Issued by", string(details, "issuer")),
            ("Valid from", date("validFrom")),
            ("Valid until", date("validTo")),
        ] {
            if !value.is_empty() {
                panel = panel.child(
                    row()
                        .child(div().w(px(90.)).text_xs().text_color(s.muted).child(label))
                        .child(div().flex_1().text_sm().child(value)),
                );
            }
        }
        let fingerprint = string(details, "sha256");
        let mut identity = stack().gap_1().p_3().bg(s.raised).rounded_md().child(
            div()
                .text_xs()
                .text_color(s.muted)
                .child("SHA-256 fingerprint"),
        );
        let octets: Vec<_> = fingerprint.split(':').collect();
        for line in octets.chunks(16) {
            identity = identity.child(div().text_sm().child(line.join(":")));
        }
        panel = panel.child(identity);
        if self.trustable() {
            let review = self.clone();
            panel = panel.child(help("Compare this fingerprint with the one from your server administrator before trusting this certificate.", s))
                .child(row().child(act(format!("trust-{}", self.servers[0].0), "Trust and check again", cx, move |v, w, c| {
                    v.trust_certificate(&review, w, c);
                })));
        } else {
            panel = panel.child(help("Check your computer’s clock and ask your administrator for a valid server certificate.", s));
        }
        panel
    }
}

impl Settings {
    pub(super) fn render_certificates(&self, s: Skin, cx: &Context<Self>) -> Div {
        stack()
            .child(
                row().child(
                    act(
                        "edit-certificate-server",
                        "‹  Server settings",
                        cx,
                        |v, _, c| {
                            v.setup.certificates.clear();
                            v.error.clear();
                            c.notify();
                        },
                    )
                    .ghost(),
                ),
            )
            .child(heading("Review server certificate", s))
            .children(self.setup.certificates.iter().map(|r| r.render(s, cx)))
    }

    fn trust_certificate(
        &mut self,
        review: &CertificateReview,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(input) = self.connect_input(cx) else {
            self.error = "Check your server settings and test the connection again.".into();
            cx.notify();
            return;
        };
        let mut config = input["config"].clone();
        if input["microsoft"].is_object() || !review.approve(&mut config) {
            self.error =
                "Check the current server settings and certificate validity, then test again."
                    .into();
            cx.notify();
            return;
        }
        for (side, _) in &review.servers {
            self.setup.config[*side] = config[*side].clone();
        }
        self.setup.certificates.clear();
        self.check_connection(w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::CertificateReview;
    use serde_json::{Value, json};
    fn config() -> Value {
        json!({"protocol":"imap","incoming":{"host":"mail.example.test","port":993,"security":"tls"},
            "outgoing":{"host":"mail.example.test","port":587,"security":"starttls"}})
    }
    fn check(problem: &str) -> Value {
        json!({"ok":false,"certificate":{"problem":problem,"sha256":vec!["AB";32].join(":"),
            "pem":"-----BEGIN CERTIFICATE-----\nAQ==\n-----END CERTIFICATE-----",
            "validFrom":"2000-01-01T00:00:00Z","validTo":"2099-01-01T00:00:00Z"}})
    }
    #[test]
    fn approval_is_scoped_to_presenting_servers_and_the_tested_endpoint() {
        let config = config();
        let check = check("selfSigned");
        let reviews = CertificateReview::from_check(
            &config,
            &json!({"incoming":check,"outgoing":{"ok":true}}),
        );
        let mut approved = config.clone();
        assert!(reviews[0].approve(&mut approved));
        assert_eq!(
            approved["incoming"]["certificate"]["sha256"],
            check["certificate"]["sha256"]
        );
        assert!(approved["outgoing"]["certificate"].is_null());
        for (key, value) in [
            ("host", json!("different.example.test")),
            ("port", json!(143)),
            ("security", json!("starttls")),
        ] {
            let mut changed = config.clone();
            changed["incoming"][key] = value;
            assert!(!reviews[0].approve(&mut changed));
            assert!(changed["incoming"]["certificate"].is_null());
        }
        let reviews =
            CertificateReview::from_check(&config, &json!({"incoming":check,"outgoing":check}));
        assert_eq!(reviews.len(), 1);
        let mut approved = config.clone();
        assert!(reviews[0].approve(&mut approved));
        assert_eq!(
            approved["incoming"]["certificate"],
            approved["outgoing"]["certificate"]
        );
    }
    #[test]
    fn differing_leaves_need_separate_approval_and_invalid_dates_cannot_be_approved() {
        let config = config();
        let mut outgoing = check("selfSigned");
        outgoing["certificate"]["sha256"] = json!(vec!["CD"; 32].join(":"));
        let reviews = CertificateReview::from_check(
            &config,
            &json!({"incoming":check("changed"),"outgoing":outgoing}),
        );
        assert_eq!(reviews.len(), 2);
        let mut approved = config.clone();
        assert!(reviews[1].approve(&mut approved));
        assert!(approved["incoming"]["certificate"].is_null());
        for reason in ["expired", "notYetValid", "unrecognized"] {
            let reviews =
                CertificateReview::from_check(&config, &json!({"incoming":check(reason)}));
            assert!(!reviews[0].approve(&mut approved));
        }
        let mut stale = check("changed");
        stale["certificate"]["validTo"] = json!("2001-01-01T00:00:00Z");
        assert!(
            !CertificateReview::from_check(&config, &json!({"incoming":stale}))[0]
                .approve(&mut approved)
        );
    }
}
