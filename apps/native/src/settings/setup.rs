use super::*;

pub(super) const ROLES: [(&str, &str); 5] = [
    ("sent", "Sent"),
    ("drafts", "Drafts"),
    ("archive", "Archive"),
    ("junk", "Junk"),
    ("trash", "Trash"),
];

#[derive(Default)]
pub(super) struct Setup {
    pub(super) welcome: bool,
    pub(super) email: String,
    candidates: Vec<Value>,
    pub(super) config: Value,
    pub(super) certificates: Vec<certificate::CertificateReview>,
    pub(super) saved: Value,
    pub(super) remember: bool,
    advanced: bool,
    jmap: bool,
    separate: bool,
    starttls: [bool; 2],
    pending: Option<Value>,
    pub(super) review: Value,
    folder_pick: Option<&'static str>,
    waiting: Value,
    grant: Option<String>,
    fresh_sign_in: bool,
}

impl Setup {
    pub(super) fn clear_waiting(&mut self) {
        self.waiting = Value::Null;
    }
}

use super::model::{google, mail_password, microsoft, valid_address};

impl Settings {
    pub(super) fn start_setup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Address);
        self.account = Value::Null;
        self.setup = Setup {
            welcome: self.onboarding,
            remember: self.bootstrap["secureStorage"] == true,
            ..Default::default()
        };
        self.field("email", "you@example.com", "", w, cx);
        self.focus("email", w, cx);
        cx.notify();
    }

    fn address(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let email = self.value("email", cx).trim().to_owned();
        if valid_address(&email) {
            Some(email)
        } else {
            self.error = "Enter a valid email address.".into();
            cx.notify();
            None
        }
    }

    pub(super) fn discover(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(email) = self.address(cx) else {
            return;
        };
        self.setup.email = email.clone();
        self.rpc(
            "Finding server settings…",
            "discover",
            json!([email]),
            w,
            cx,
            |v, result, w, c| {
                v.setup.candidates = items(&result["candidates"]).to_vec();
                let config = v.setup.candidates.first().cloned().unwrap_or(Value::Null);
                v.server_form(config, w, c);
                if v.setup.candidates.is_empty() {
                    v.notice =
                        "No server settings were found. Enter the details from your mail provider."
                            .into();
                }
            },
        );
    }

    pub(super) fn server_form(&mut self, config: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Server);
        self.setup.certificates.clear();
        self.setup.grant = None;
        self.setup.advanced = config.is_null() || self.setup.saved.is_object();
        self.setup.jmap = config["protocol"] == "jmap";
        self.setup.starttls = [
            config["incoming"]["security"] == "starttls",
            config["outgoing"]["security"] == "starttls",
        ];
        let email = self.setup.email.clone();
        let fallback = |value: &Value, key: &str, default: &str| {
            value[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(default)
                .to_owned()
        };
        let user = if self.setup.jmap {
            fallback(&config, "username", &email)
        } else {
            fallback(&config["incoming"], "username", &email)
        };
        let outgoing = fallback(&config["outgoing"], "username", &user);
        self.setup.separate = !config["outgoingSameCredentials"]
            .as_bool()
            .unwrap_or(user == outgoing);
        let incoming_port = config["incoming"]["port"]
            .as_u64()
            .unwrap_or(993)
            .to_string();
        let outgoing_port = config["outgoing"]["port"]
            .as_u64()
            .unwrap_or(465)
            .to_string();
        for (id, placeholder, value) in [
            (
                "url",
                "https://mail.example.com/.well-known/jmap",
                string(&config, "serverUrl"),
            ),
            (
                "imap",
                "imap.example.com",
                string(&config["incoming"], "host"),
            ),
            ("imap_port", "993", incoming_port),
            (
                "smtp",
                "smtp.example.com",
                string(&config["outgoing"], "host"),
            ),
            ("smtp_port", "465", outgoing_port),
            ("user", "Username", user),
            ("smtp_user", "Outgoing username", outgoing),
            ("password", "Password", String::new()),
            ("smtp_password", "Outgoing password", String::new()),
            (
                "name",
                "Account label",
                fallback(&self.setup.saved, "name", &email),
            ),
            ("sender", "Your name", string(&self.account, "senderName")),
        ] {
            self.field(id, placeholder, &value, w, cx);
        }
        self.setup.config = config;
        cx.notify();
    }

    pub(super) fn connect_input(&self, cx: &App) -> Result<Value, String> {
        let val = |id| self.value(id, cx).trim().to_owned();
        let user = val("user");
        if user.is_empty() {
            return Err("Enter the username for your mail server.".into());
        }
        let config = if self.setup.jmap {
            let url = val("url");
            if url.is_empty() {
                return Err("Enter the JMAP server URL.".into());
            }
            json!({"protocol":"jmap","username":user,"serverUrl":url})
        } else {
            let server = |host, port, kind: &str, idx: usize, username| -> Result<Value, String> {
                let hostname = val(host);
                if hostname.is_empty()
                    || hostname.contains(['/', '@'])
                    || hostname.chars().any(char::is_whitespace)
                {
                    return Err(format!("Enter a hostname for the {kind} server."));
                }
                let port = val(port)
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0)
                    .ok_or_else(|| {
                        format!("Enter a port between 1 and 65535 for the {kind} server.")
                    })?;
                let mut server = json!({"host":hostname,"port":port,"security":if self.setup.starttls[idx] {"starttls"} else {"tls"},"username":username});
                let previous = &self.setup.config[kind];
                if previous["host"] == hostname
                    && previous["port"] == port
                    && previous["security"] == server["security"]
                    && previous["certificate"].is_object()
                {
                    server["certificate"] = previous["certificate"].clone();
                }
                Ok(server)
            };
            let smtp_user = if self.setup.separate {
                val("smtp_user")
            } else {
                user.clone()
            };
            if smtp_user.is_empty() {
                return Err("Enter the outgoing username.".into());
            }
            json!({"protocol":"imap","email":self.setup.email,"incoming":server("imap","imap_port","incoming",0,user.clone())?,
                "outgoing":server("smtp","smtp_port","outgoing",1,smtp_user)?,"outgoingSameCredentials":!self.setup.separate})
        };
        let mut input = json!({"config":config,"name":val("name"),"senderName":val("sender"),"remember":self.setup.remember});
        for key in ["connectionId", "folders"] {
            if let Some(value) = self.setup.saved.get(key) {
                input[key] = value.clone();
            }
        }
        let imap = !self.setup.jmap;
        if imap && microsoft(&val("imap")) {
            if !microsoft(&val("smtp"))
                || self.setup.separate
                || !user.eq_ignore_ascii_case(&self.setup.email)
            {
                return Err(
                    "Use Microsoft’s outgoing server and the same email address for both logins."
                        .into(),
                );
            }
            input["microsoft"] = self
                .setup
                .grant
                .as_ref()
                .map(|g| json!({"grant":g}))
                .unwrap_or(json!({}));
        } else {
            let password = self.value("password", cx);
            if password.is_empty() {
                return Err("Enter the password for your account.".into());
            }
            input["password"] = json!(if imap {
                mail_password(&val("imap"), password)
            } else {
                password
            });
            if imap && self.setup.separate {
                let password = self.value("smtp_password", cx);
                if password.is_empty() {
                    return Err("Enter the outgoing server password.".into());
                }
                input["outgoingPassword"] = json!(mail_password(&val("smtp"), password));
            }
        }
        Ok(input)
    }

    pub(super) fn check_connection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let input = match self.connect_input(cx) {
            Ok(input) => input,
            Err(e) => {
                self.error = e;
                cx.notify();
                return;
            }
        };
        if input["microsoft"].is_object()
            && self.setup.grant.is_none()
            && (self.setup.saved["microsoft"] != true || self.setup.fresh_sign_in)
        {
            self.start_microsoft(w, cx);
            return;
        }
        self.rpc(
            "Checking connection…",
            "testConnection",
            json!([input]),
            w,
            cx,
            move |v, result, w, c| {
                if input["config"]["protocol"] == "imap" && input["microsoft"].is_null() {
                    v.setup.certificates =
                        certificate::CertificateReview::from_check(&input["config"], &result);
                    if !v.setup.certificates.is_empty() {
                        v.focus.focus(w);
                        return;
                    }
                }
                for (kind, label) in [("incoming", "Incoming"), ("outgoing", "Outgoing")] {
                    if kind == "outgoing"
                        && result[kind].is_null()
                        && input["config"]["protocol"] == "jmap"
                    {
                        continue;
                    }
                    if result[kind]["ok"] != true {
                        let reason = result[kind]["error"]
                            .as_str()
                            .unwrap_or("The server did not confirm the connection.");
                        v.error = format!("{label} server · {reason}");
                        if result[kind]["fix"] == "microsoftSignIn" {
                            v.setup.grant = None;
                            v.setup.fresh_sign_in = true;
                        }
                        return;
                    }
                }
                if result["folders"].is_object() {
                    let mut review = result["folders"].clone();
                    for (role, _) in ROLES {
                        if let Some(choice) = input["folders"].get(role) {
                            review["mappings"][role] = if choice.is_null() {
                                Value::Null
                            } else {
                                json!({"path":choice["path"],"source":"user"})
                            };
                        }
                    }
                    if ROLES.iter().any(|(role, _)| {
                        review["mappings"].get(*role).is_none()
                            || review["mappings"][*role]["source"] == "name"
                    }) {
                        v.setup.pending = Some(input);
                        v.folder_form(review, w, c);
                        return;
                    }
                }
                v.connect(input, w, c);
            },
        );
    }

    fn connect(&mut self, input: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.rpc(
            "Connecting account…",
            "connect",
            json!([input]),
            w,
            cx,
            |v, accounts, _, c| {
                if items(&accounts).is_empty() {
                    v.error = "The service did not return a connected account.".into();
                    return;
                }
                v.fields.clear();
                v.setup = Setup::default();
                c.emit(ScreenEvent::AccountsChanged);
                c.emit(ScreenEvent::Back);
            },
        );
    }

    fn start_microsoft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.rpc("Starting Microsoft sign-in…","startMicrosoftSignIn",json!([self.setup.email]),w,cx,|v,started,w,c| {
            let url = string(&started,"url");
            let id = string(&started,"id");
            if id.is_empty() || !url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?") {
                v.error = "Microsoft did not return a recognized sign-in page.".into();
                return;
            }
            c.open_url(&url);
            v.setup.waiting = started;
            v.rpc("Waiting for Microsoft sign-in…","finishMicrosoftSignIn",json!([id]),w,c,|v,out,w,c| {
                v.setup.waiting = Value::Null;
                if out["ok"] != true {
                    v.error = out["message"].as_str().unwrap_or("Microsoft sign-in ended. Try again.").to_owned();
                } else if out["email"].as_str().is_some_and(|mail| !mail.eq_ignore_ascii_case(&v.setup.email)) {
                    v.error = "Microsoft signed in a different address. Retry with this account or go back to change the address.".into();
                } else if let Some(grant) = out["grant"].as_str().filter(|g| !g.is_empty()) {
                    v.setup.grant = Some(grant.to_owned());
                    v.check_connection(w,c);
                } else { v.error = "Microsoft did not confirm the sign-in.".into(); }
            });
        });
    }

    fn switch_tls(&mut self, idx: usize, w: &mut Window, cx: &mut Context<Self>) {
        let id = ["imap_port", "smtp_port"][idx];
        let standard = if idx == 0 {
            ["993", "143"]
        } else {
            ["465", "587"]
        };
        let old = self.setup.starttls[idx] as usize;
        self.setup.starttls[idx] = old == 0;
        if self.value(id, cx) == standard[old] {
            self.fields[id]
                .state
                .update(cx, |field, c| field.set_value(standard[1 - old], w, c));
        }
        cx.notify();
    }

    pub(super) fn render_setup(&self, s: Skin, cx: &Context<Self>) -> Div {
        if self.page == Page::Server && !self.setup.certificates.is_empty() {
            return self.render_certificates(s, cx);
        }
        if self.page == Page::Address {
            let container = stack().when(self.setup.welcome, |d| d.child(img(self.icon.clone()).size(px(52.)).mb_2()))
                .child(heading(if self.setup.welcome {"Welcome to inlark"} else {"Connect an account"},s))
                .child(help("Enter your email address and inlark finds your server settings. You’ll see them before your password is sent anywhere.",s))
                .child(self.input("email","Email address",s))
                .child(act("discover","Find server settings",cx,|v,w,c|v.discover(w,c)).primary().disabled(self.busy.is_some()).w_full())
                .child(row().child(act("manual","Set up manually",cx,|v,w,c| {
                    if let Some(email) = v.address(c) {v.setup.email = email; v.server_form(Value::Null,w,c);}
                }).ghost().disabled(self.busy.is_some())));
            return if self.setup.welcome {
                container.child(
                    section("Your privacy", s)
                        .child(help(
                            "Your mail goes between this computer and your mail provider.",
                            s,
                        ))
                        .child(help(
                            if self.bootstrap["secureStorage"] == true {
                                "Saved logins use your system keyring."
                            } else {
                                "Logins stay in memory for this session."
                            },
                            s,
                        ))
                        .child(help("No telemetry, analytics or crash reports.", s))
                        .child(
                            row().child(
                                act(
                                    "privacy",
                                    "How inlark handles your data ↗",
                                    cx,
                                    |_, _, c| c.open_url("https://inlark.com/privacy"),
                                )
                                .ghost(),
                            ),
                        ),
                )
            } else {
                container.child(act("back", "Cancel", cx, |v, w, c| v.back(w, c)).ghost())
            };
        }

        let ms = !self.setup.jmap && microsoft(&self.value("imap", cx));
        let gmail = !self.setup.jmap && google(&self.value("imap", cx));
        let mut body = stack()
            .child(
                row().child(
                    act("back", "‹  Back", cx, |v, w, c| v.back(w, c))
                        .ghost()
                        .disabled(self.busy.is_some()),
                ),
            )
            .child(heading("Server and sign-in", s))
            .child(help(self.setup.email.clone(), s));
        if self.setup.candidates.len() > 1 {
            let mut candidates = row();
            for (i, candidate) in self.setup.candidates.iter().enumerate() {
                let label = if candidate["protocol"] == "jmap" {
                    string(candidate, "serverUrl")
                } else {
                    string(&candidate["incoming"], "host")
                };
                candidates = candidates.child(
                    act(format!("candidate-{i}"), label, cx, move |v, w, c| {
                        v.server_form(v.setup.candidates[i].clone(), w, c);
                    })
                    .selected(*candidate == self.setup.config)
                    .disabled(self.busy.is_some()),
                );
            }
            body = body.child(section("Discovered servers", s).child(candidates));
        }
        if self.setup.advanced {
            body = body.child(
                row().children([(false, "IMAP and SMTP"), (true, "JMAP")].into_iter().map(
                    |(jmap, label)| {
                        act(label, label, cx, move |v, _, c| {
                            v.setup.jmap = jmap;
                            v.setup.grant = None;
                            c.notify();
                        })
                        .selected(self.setup.jmap == jmap)
                        .disabled(
                            self.busy.is_some()
                                || self.setup.saved.is_object()
                                    && self.setup.saved["config"]["protocol"]
                                        != if jmap { "jmap" } else { "imap" },
                        )
                    },
                )),
            );
            if self.setup.jmap {
                body = body.child(self.input("url", "JMAP server URL", s));
            } else {
                for (idx, host, port, title) in [
                    (0, "imap", "imap_port", "Incoming · IMAP"),
                    (1, "smtp", "smtp_port", "Outgoing · SMTP"),
                ] {
                    body = body.child(
                        section(title, s)
                            .child(
                                row()
                                    .child(self.input(host, "Host", s))
                                    .child(self.input(port, "Port", s)),
                            )
                            .child(
                                row().child(
                                    act(
                                        format!("security-{idx}"),
                                        if self.setup.starttls[idx] {
                                            "STARTTLS"
                                        } else {
                                            "SSL/TLS"
                                        },
                                        cx,
                                        move |v, w, c| v.switch_tls(idx, w, c),
                                    )
                                    .disabled(self.busy.is_some()),
                                ),
                            ),
                    );
                }
            }
        } else {
            let origin = match self.setup.config["source"].as_str() {
                Some("directory") => "Provider directory",
                Some("jmap-srv" | "imap-srv" | "mx" | "cname") => "Domain DNS records",
                _ => "Domain configuration",
            };
            let mut summary = section("Server settings", s).child(help(origin, s));
            if self.setup.jmap {
                summary = summary.child(help(format!("JMAP · {}", self.value("url", cx)), s));
            } else {
                for (idx, protocol, host, port) in [
                    (0, "IMAP", "imap", "imap_port"),
                    (1, "SMTP", "smtp", "smtp_port"),
                ] {
                    summary = summary.child(help(
                        format!(
                            "{protocol} · {}:{} · {}",
                            self.value(host, cx),
                            self.value(port, cx),
                            if self.setup.starttls[idx] {
                                "STARTTLS"
                            } else {
                                "SSL/TLS"
                            }
                        ),
                        s,
                    ));
                }
            }
            body = body.child(
                summary.child(
                    row().child(
                        act("edit-servers", "Edit server settings", cx, |v, _, c| {
                            v.setup.advanced = true;
                            c.notify();
                        })
                        .ghost(),
                    ),
                ),
            );
        }
        body = body.child(section("Login", s).child(self.input("user", "Username", s)));
        if ms {
            if self.setup.saved["microsoft"] == true {
                body = body.child(
                    row().child(
                        act(
                            "fresh-microsoft",
                            "Sign in again with Microsoft",
                            cx,
                            |v, w, c| {
                                v.setup.grant = None;
                                v.setup.fresh_sign_in = true;
                                v.check_connection(w, c);
                            },
                        )
                        .ghost()
                        .disabled(self.busy.is_some()),
                    ),
                );
            }
            body = body.child(help(
                "Sign in on Microsoft’s website to authorize access to your mailbox.",
                s,
            ));
            if self.setup.waiting.is_object() && self.busy.is_some() {
                let id = string(&self.setup.waiting, "id");
                let url = string(&self.setup.waiting, "url");
                body = body.child(
                    section("Continue in your browser", s).child(
                        row()
                            .child(
                                Button::new("reopen-ms")
                                    .label("Open sign-in page ↗")
                                    .on_click(move |_, _, c| c.open_url(&url)),
                            )
                            .child(Button::new("cancel-ms").label("Cancel sign-in").on_click(
                                cx.listener(move |v, _, _, c| {
                                    v.client.call(
                                        c,
                                        "cancelMicrosoftSignIn",
                                        json!([id]),
                                        |v, r, c| {
                                            if let Err(e) = r {
                                                v.error = e;
                                            }
                                            c.notify();
                                        },
                                    );
                                }),
                            )),
                    ),
                );
            }
        } else {
            if gmail {
                body = body
                    .child(help("Use an app password from your Google account.", s))
                    .child(
                        row().child(
                            act("google-help", "Get an app password ↗", cx, |_, _, c| {
                                c.open_url("https://myaccount.google.com/apppasswords")
                            })
                            .ghost(),
                        ),
                    );
            }
            body = body.child(self.input(
                "password",
                if gmail { "App password" } else { "Password" },
                s,
            ));
            if !self.setup.jmap && (self.setup.advanced || self.setup.separate) {
                body = body.child(
                    row().child(
                        act(
                            "same-credentials",
                            if self.setup.separate {
                                "Use the same login for SMTP"
                            } else {
                                "Use a separate SMTP login"
                            },
                            cx,
                            |v, _, c| {
                                v.setup.separate = !v.setup.separate;
                                c.notify();
                            },
                        )
                        .ghost()
                        .disabled(self.busy.is_some()),
                    ),
                );
                if self.setup.separate {
                    body = body
                        .child(self.input("smtp_user", "Outgoing username", s))
                        .child(self.input("smtp_password", "Outgoing password", s));
                }
            }
        }
        let secure = self.bootstrap["secureStorage"] == true;
        body.child(self.input("name", "Account label", s))
            .child(self.input("sender", "Sender name", s))
            .child(
                row().child(
                    act(
                        "remember",
                        if self.setup.remember {
                            "✓  Remember login"
                        } else {
                            "Remember login"
                        },
                        cx,
                        |v, _, c| {
                            v.setup.remember = !v.setup.remember;
                            c.notify();
                        },
                    )
                    .selected(self.setup.remember)
                    .disabled(!secure || self.busy.is_some()),
                ),
            )
            .when(!secure, |d| {
                d.child(help(
                    "The system keyring is unavailable. This login lasts for this session.",
                    s,
                ))
            })
            .child(
                act(
                    "connect",
                    if ms {
                        "Continue with Microsoft"
                    } else {
                        "Test and connect"
                    },
                    cx,
                    |v, w, c| v.check_connection(w, c),
                )
                .primary()
                .disabled(self.busy.is_some()),
            )
    }

    pub(super) fn folder_form(&mut self, review: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Folders);
        for (role, standard) in ROLES {
            let path = match review["mappings"].get(role) {
                Some(map) => string(map, "path"),
                None => items(&review["folders"])
                    .iter()
                    .find(|f| {
                        f["path"]
                            .as_str()
                            .is_some_and(|p| p.eq_ignore_ascii_case(standard))
                    })
                    .map(|f| string(f, "path"))
                    .unwrap_or_else(|| standard.into()),
            };
            self.field(role, "None", &path, w, cx);
        }
        self.setup.review = review;
        cx.notify();
    }

    pub(super) fn render_folders(&self, s: Skin, cx: &Context<Self>) -> Div {
        let mut body = stack().child(heading("Special folders",s))
            .child(help("Choose where this account keeps each kind of mail. Leave a field empty to disable that role.",s));
        let folders = items(&self.setup.review["folders"]);
        let paths = folders
            .iter()
            .filter_map(|f| f["path"].as_str())
            .filter(|p| !p.eq_ignore_ascii_case("INBOX"))
            .collect::<Vec<_>>();
        for (role, label) in ROLES {
            let path = self.value(role, cx);
            body = body.child(
                row().child(self.input(role, label, s)).child(
                    act(
                        format!("choose-{role}"),
                        "Choose folder…",
                        cx,
                        move |v, w, c| {
                            v.setup.folder_pick = if v.setup.folder_pick == Some(role) {
                                None
                            } else {
                                Some(role)
                            };
                            if v.setup.folder_pick.is_some() {
                                v.field("folder_search", "Search folders", "", w, c);
                                v.focus("folder_search", w, c);
                            }
                            c.notify();
                        },
                    )
                    .disabled(paths.is_empty() || self.busy.is_some()),
                ),
            );
            if self.setup.folder_pick == Some(role) {
                let query = self.value("folder_search", cx).trim().to_lowercase();
                let mut picker = stack().p_3().bg(s.surface).rounded_md().child(self.input(
                    "folder_search",
                    "Search existing folders",
                    s,
                ));
                let mut matches = paths
                    .iter()
                    .filter(|p| p.to_lowercase().contains(&query))
                    .peekable();
                if matches.peek().is_none() {
                    picker = picker.child(help("No matching folders.", s));
                }
                for (i, p) in matches.by_ref().take(12).enumerate() {
                    let p = p.to_string();
                    picker = picker.child(
                        act(
                            format!("folder-option-{role}-{i}"),
                            p.clone(),
                            cx,
                            move |v, w, c| {
                                v.fields[role]
                                    .state
                                    .update(c, |f, c| f.set_value(p.clone(), w, c));
                                v.setup.folder_pick = None;
                                c.notify();
                            },
                        )
                        .ghost()
                        .justify_start(),
                    );
                }
                if matches.peek().is_some() {
                    picker = picker.child(help("Type more of the name to narrow the list.", s));
                }
                body = body.child(picker);
            }
            if !path.trim().is_empty() && !paths.contains(&path.trim()) {
                body = body.child(help(format!("Saving will create “{}”.", path.trim()), s));
            }
        }
        body.child(
            row()
                .child(act("folder-back", "Cancel", cx, |v, w, c| v.back(w, c)).ghost())
                .child(
                    act("save-folders", "Save folders", cx, |v, w, c| {
                        let mut choices = json!({});
                        let paths = items(&v.setup.review["folders"]);
                        for (role, _) in ROLES {
                            let path = v.value(role, c).trim().to_owned();
                            if path.eq_ignore_ascii_case("inbox")
                                || path.chars().any(char::is_control)
                            {
                                v.error = "Choose a valid folder other than Inbox.".into();
                                c.notify();
                                return;
                            }
                            choices[role] = if path.is_empty() {
                                Value::Null
                            } else if paths.iter().any(|f| f["path"] == path) {
                                json!({"path":path})
                            } else {
                                json!({"path":path,"create":true})
                            };
                        }
                        if let Some(mut pending) = v.setup.pending.clone() {
                            pending["folders"] = choices;
                            v.connect(pending, w, c);
                        } else {
                            v.rpc(
                                "Saving folders…",
                                "setFolderMappings",
                                json!([v.account["id"], choices]),
                                w,
                                c,
                                |v, _, w, c| {
                                    v.navigate(Page::Accounts, w, c);
                                    v.notice = "Folder mappings saved.".into();
                                },
                            );
                        }
                    })
                    .primary()
                    .disabled(self.busy.is_some()),
                ),
        )
    }
}
