use super::model::identity_key;
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

pub fn account_mark(account: &Value, size: f32) -> Div {
    let avatar = div()
        .size(px(size))
        .flex_shrink_0()
        .rounded_full()
        .overflow_hidden();
    if let Some((header, data)) = account["image"]
        .as_str()
        .and_then(|s| s.strip_prefix("data:"))
        .and_then(|s| s.split_once(";base64,"))
    {
        if data.len() <= 256 * 1024
            && let Some(format) = ImageFormat::from_mime_type(header)
            && matches!(
                format,
                ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Webp
            )
            && let Ok(bytes) = STANDARD.decode(data)
        {
            return avatar.child(img(Arc::new(Image::from_bytes(format, bytes))).size(px(size)));
        }
    }
    let seed = account["seed"]
        .as_str()
        .or(account["email"].as_str())
        .unwrap_or("inlark");
    let hash = seed.bytes().fold(2_166_136_261_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16_777_619)
    });
    let colors = [0x4b3fb5, 0xa69aef, 0xe7ae7c, 0xd491ac, 0x7caee4];
    let i = hash as usize % colors.len();
    let j = (i + 1 + (hash >> 8) as usize % (colors.len() - 1)) % colors.len();
    avatar.bg(linear_gradient(
        (hash % 360) as f32,
        linear_color_stop(rgb(colors[i]), 0.05),
        linear_color_stop(rgb(colors[j]), 0.92),
    ))
}

fn avatar_data(bytes: Vec<u8>) -> Result<String, &'static str> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Could not identify that image.")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "Choose a smaller PNG, JPEG or WebP image.")?
        .resize_to_fill(128, 128, image::imageops::FilterType::Lanczos3);
    let mut data = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut data, image::ImageFormat::Png)
        .map_err(|_| "Could not prepare this picture.")?;
    Ok(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(data.into_inner())
    ))
}

impl Settings {
    pub(super) fn accounts(&self, s: Skin, cx: &Context<Self>) -> Div {
        let mut body = stack()
            .child(
                row().justify_between().child(heading("Accounts", s)).child(
                    act("add-account", "Add account", cx, |v, w, c| {
                        v.start_setup(w, c);
                        v.setup.welcome = false;
                    })
                    .primary(),
                ),
            )
            .child(help(
                "Manage the addresses and servers you use with inlark.",
                s,
            ));
        for (index, account) in items(&self.bootstrap["accounts"]).iter().enumerate() {
            let imap = account["protocol"] == "imap";
            let mut card = stack()
                .mt_3()
                .pt_4()
                .border_t_1()
                .border_color(s.border)
                .child(
                    row().child(account_mark(account, 28.)).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(string(account, "name")),
                    ),
                )
                .child(help(
                    format!(
                        "{}   ·   {}   ·   {}",
                        string(account, "email"),
                        if imap { "IMAP and SMTP" } else { "JMAP" },
                        string(account, "status")
                    ),
                    s,
                ));
            for field in ["error", "outgoingError"] {
                if let Some(message) = account[field].as_str() {
                    card = card.child(help(message.to_owned(), s));
                }
            }
            let mut controls = row();
            for (id, label) in [
                ("details", "Account details"),
                ("server", "Server and login"),
                ("reconnect", "Reconnect"),
                ("aliases", "Aliases"),
                ("folders", "Special folders"),
                ("remove", "Remove…"),
            ] {
                if !imap && matches!(id, "aliases" | "folders") {
                    continue;
                }
                controls = controls.child(
                    act(format!("{id}-{index}"), label, cx, move |v, w, c| {
                        let account = v.bootstrap["accounts"][index].clone();
                        v.account = account.clone();
                        match id {
                            "details" => v.details(w, c),
                            "aliases" => v.alias_form(None, w, c),
                            "server" => v.open_account(&string(&account, "id"), w, c),
                            "reconnect" => v.rpc(
                                "Reconnecting…",
                                "reconnect",
                                json!([account["connectionId"]]),
                                w,
                                c,
                                |v, _, _, c| {
                                    c.emit(ScreenEvent::AccountsChanged);
                                    v.notice = "Reconnect requested.".into();
                                },
                            ),
                            "folders" => v.rpc(
                                "Loading folders…",
                                "folderMappings",
                                json!([account["id"]]),
                                w,
                                c,
                                |v, review, w, c| {
                                    v.setup = Setup::default();
                                    v.folder_form(review, w, c);
                                },
                            ),
                            "remove" => {
                                v.set_page(Page::Remove);
                                c.notify();
                            }
                            _ => {}
                        }
                    })
                    .disabled(self.busy.is_some())
                    .ghost(),
                );
            }
            body = body.child(card.child(controls));
        }
        if items(&self.bootstrap["accounts"]).is_empty() {
            body = body.child(section("No accounts yet", s).child(help(
                "Add your first email account to start reading and writing mail.",
                s,
            )));
        }
        body
    }

    /// Open a saved connection directly from its status in the mailbox.
    pub fn open_account(&mut self, account_id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        let account = items(&self.bootstrap["accounts"])
            .iter()
            .find(|a| a["id"] == account_id)
            .cloned();
        self.leave(w, cx, move |v, w, c| {
            v.set_page(Page::Accounts);
            let Some(account) = account else {
                v.error = "This account is no longer available.".into();
                c.notify();
                return;
            };
            let connection = account["connectionId"].clone();
            v.account = account;
            v.rpc(
                "Reading saved connection…",
                "connectionSettings",
                json!([connection]),
                w,
                c,
                |v, saved, w, c| {
                    if !saved["config"].is_object()
                        || saved["connectionId"] != v.account["connectionId"]
                    {
                        v.error = "Could not load this account’s saved connection settings.".into();
                        return;
                    }
                    v.setup = Setup::default();
                    v.setup.email = saved["config"]["email"]
                        .as_str()
                        .or(v.account["email"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    v.setup.remember =
                        saved["remember"] == true && v.bootstrap["secureStorage"] == true;
                    v.setup.saved = saved.clone();
                    v.server_form(saved["config"].clone(), w, c);
                },
            );
        });
    }

    fn details(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Details);
        self.field(
            "name",
            "Account label",
            &string(&self.account, "name"),
            w,
            cx,
        );
        self.field(
            "sender",
            "Sender name",
            &string(&self.account, "senderName"),
            w,
            cx,
        );
        cx.notify();
    }

    fn alias_form(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Aliases);
        self.aliases = items(&self.account["aliases"]).to_vec();
        self.editing_alias = index;
        let alias = index
            .and_then(|i| self.aliases.get(i))
            .cloned()
            .unwrap_or(Value::Null);
        self.field(
            "alias_email",
            "alias@example.com",
            &string(&alias, "email"),
            w,
            cx,
        );
        self.field("alias_name", "Optional", &string(&alias, "name"), w, cx);
        cx.notify();
    }

    fn account_update(
        &mut self,
        method: &'static str,
        data: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rpc(
            "Saving account…",
            method,
            json!([self.account["id"], data]),
            w,
            cx,
            |v, updated, w, c| {
                if !updated.is_array()
                    || !items(&updated).iter().any(|a| a["id"] == v.account["id"])
                {
                    v.error = "The service did not return this account after saving.".into();
                    return;
                }
                v.bootstrap["accounts"] = updated;
                v.navigate(Page::Accounts, w, c);
                v.notice = "Account updated.".into();
                c.emit(ScreenEvent::AccountsChanged);
            },
        );
    }

    fn save_alias(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let email = self.value("alias_email", cx).trim().to_owned();
        if !super::model::valid_address(&email) {
            self.error = "Enter a valid alias email address.".into();
            cx.notify();
            return;
        }
        if string(&self.account, "email").eq_ignore_ascii_case(&email)
            || self.aliases.iter().enumerate().any(|(i, a)| {
                Some(i) != self.editing_alias && string(a, "email").eq_ignore_ascii_case(&email)
            })
        {
            self.error = "This address is already on the account.".into();
            cx.notify();
            return;
        }
        let mut aliases = self.aliases.clone();
        let mut alias = self
            .editing_alias
            .map(|i| aliases[i].clone())
            .unwrap_or(json!({}));
        alias["email"] = json!(email);
        alias["name"] = json!(self.value("alias_name", cx).trim());
        if let Some(i) = self.editing_alias {
            aliases[i] = alias;
        } else {
            aliases.push(alias);
        }
        self.account_update("setAliases", json!(aliases), w, cx);
    }

    pub(super) fn account_editor(&self, s: Skin, cx: &Context<Self>) -> Div {
        let body = stack()
            .child(row().child(act("back", "‹  Accounts", cx, |v, w, c| v.back(w, c)).ghost()))
            .child(heading(
                match self.page {
                    Page::Details => "Account details",
                    Page::Aliases => "Sending aliases",
                    _ => "Remove this connection?",
                },
                s,
            ))
            .child(help(string(&self.account, "email"), s));
        match self.page {
            Page::Details=>body.child(self.input("name","Private account label",s))
                .child(self.input("sender","Name recipients see",s))
                .child(row().child(act("details-save","Save details",cx,|v,w,c|{
                    let data=json!({"name":v.value("name",c).trim(),"senderName":v.value("sender",c).trim()});
                    v.account_update("updateAccountDetails",data,w,c);
                }).primary()))
                .child(section("Account picture",s).child(account_mark(&self.account,52.))
                    .child(row().child(act("new-pattern","Shuffle avatar",cx,|v,w,c|{
                        v.account_update("updateAccount",json!({"seed":uuid::Uuid::new_v4().to_string()}),w,c);
                    })).child(act("upload-avatar","Choose picture…",cx,|v,w,c|v.pick_file(12*1024*1024,w,c,|v,bytes,w,c|{
                        v.busy=Some("Preparing account picture…"); c.notify();
                        let job=c.background_executor().spawn(async move { avatar_data(bytes) });
                        c.spawn_in(w,async move |view,c|{
                            let result=job.await;
                            let _=view.update_in(c,|v,w,c|{
                                v.busy=None;
                                match result {Ok(data)=>v.account_update("updateAccount",json!({"image":data}),w,c),Err(error)=>v.error=error.into()}
                                c.notify();
                            });
                        }).detach();
                        Ok(())
                    }))))),
            Page::Aliases=>{
                let mut body=body.child(help("Add addresses your provider already delivers to this account and allows you to send from.",s));
                for (i,a) in self.aliases.iter().enumerate() {
                    body=body.child(row().justify_between().child(string(a,"email"))
                        .child(act(format!("edit-alias-{i}"),"Edit",cx,move |v,w,c|v.leave(w,c,move|v,w,c|v.alias_form(Some(i),w,c)))));
                }
                body.child(section(if self.editing_alias.is_some() {"Edit alias"} else {"Add alias"},s)
                    .child(self.input("alias_email","Email address",s)).child(self.input("alias_name","Sender name",s))
                    .child(row().child(act("save-alias","Save alias",cx,|v,w,c|v.save_alias(w,c)).primary())
                        .when_some(self.editing_alias,|r,i|r.child(act("remove-alias","Remove alias",cx,move |v,w,c|{
                            let mut aliases=v.aliases.clone(); aliases.remove(i);v.account_update("setAliases",json!(aliases),w,c);
                        }).danger()).child(act("new-alias","Add another alias",cx,|v,w,c|v.leave(w,c,|v,w,c|v.alias_form(None,w,c))).ghost()))))
            }
            _=>{
                let affected=items(&self.bootstrap["accounts"]).iter().filter(|a|a["connectionId"]==self.account["connectionId"])
                    .filter_map(|a|a["email"].as_str()).collect::<Vec<_>>().join(", ");
                body.child(help(format!("This removes the local connection for {affected} and its saved login. Mail on the server stays with your provider."),s))
                    .child(row().child(act("keep-account","Keep account",cx,|v,w,c|v.back(w,c)))
                        .child(act("confirm-remove","Remove connection",cx,|v,w,c|{
                            v.rpc("Removing connection…","disconnect",json!([v.account["connectionId"]]),w,c,|_,_,_,c|{
                                c.emit(ScreenEvent::AccountsChanged);c.emit(ScreenEvent::Back);
                            });
                        }).danger()))
            }
        }
    }

    pub(super) fn select_account(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.fields.clear();
        self.identities.clear();
        self.signature_preview = None;
        self.preview_revision += 1;
        if self.page == Page::Encryption {
            self.key_fields(w, cx);
        }
        self.key_confirmation = None;
        let Some(account) = items(&self.bootstrap["accounts"]).get(index).cloned() else {
            return;
        };
        self.account = account.clone();
        self.rpc(
            "Loading sending identities…",
            "identities",
            json!([account["id"]]),
            w,
            cx,
            |v, result, w, c| {
                v.identities = items(&result).to_vec();
                v.select_identity(0, w, c);
            },
        );
    }

    fn select_identity(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.fields.clear();
        self.identity = i;
        self.signature_preview = None;
        self.preview_revision += 1;
        self.transfer_code = None;
        self.contact_keys.clear();
        self.confirm_contact = None;
        self.key_confirmation = None;
        if self.page == Page::Encryption {
            self.key_fields(w, cx);
        }
        if let Some(identity) = self.identities.get(i) {
            if self.page == Page::Signatures {
                let key = identity_key(identity);
                let settings = &self.bootstrap["settings"];
                let (html, signature) = if let Some(custom) = settings["signatures"][&key].as_str()
                {
                    (settings["htmlSignatures"][&key] == true, custom.to_owned())
                } else if let Some(html) = identity["htmlSignature"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                {
                    (true, html.to_owned())
                } else {
                    (false, string(identity, "textSignature"))
                };
                self.signature_html = html;
                self.initial_html = html;
                self.field("signature", "Your signature", &signature, w, cx);
                self.refresh_signature_preview(w, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn identity_list(&self, s: Skin, cx: &Context<Self>) -> Div {
        let mut controls =
            stack().child(
                row().children(items(&self.bootstrap["accounts"]).iter().enumerate().map(
                    |(i, a)| {
                        act(
                            format!("account-{i}"),
                            string(a, "name"),
                            cx,
                            move |v, w, c| v.leave(w, c, move |v, w, c| v.select_account(i, w, c)),
                        )
                        .selected(self.account["id"] == a["id"])
                        .disabled(self.busy.is_some())
                    },
                )),
            );
        if self.identities.is_empty() && self.busy.is_none() {
            controls = controls.child(help(
                if items(&self.bootstrap["accounts"]).is_empty() {
                    "Connect an account to see its sending identities."
                } else {
                    "No identities loaded. Select the account to try again."
                },
                s,
            ));
        } else {
            controls = controls.child(row().children(self.identities.iter().enumerate().map(
                |(i, identity)| {
                    act(
                        format!("identity-{i}"),
                        string(identity, "email"),
                        cx,
                        move |v, w, c| v.leave(w, c, move |v, w, c| v.select_identity(i, w, c)),
                    )
                    .selected(i == self.identity)
                    .disabled(self.busy.is_some())
                },
            )));
        }
        controls
    }

    pub(super) fn refresh_signature_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.preview_revision += 1;
        let revision = self.preview_revision;
        self.signature_preview = None;
        if !self.signature_html || self.page != Page::Signatures {
            return;
        }
        cx.spawn_in(w, async move |view, c| {
            c.background_executor()
                .timer(std::time::Duration::from_millis(350))
                .await;
            let _ = view.update_in(c, |v, w, c| {
                if v.preview_revision != revision || !v.signature_html || v.page != Page::Signatures
                {
                    return;
                }
                let html = v.value("signature", c);
                if !html.trim().is_empty() {
                    let allowed = v.bootstrap["settings"]["remoteImages"] == true;
                    v.signature_preview = Some(crate::reader::signature_preview(
                        v.client.clone(),
                        html,
                        allowed,
                        w,
                        c,
                    ));
                }
                c.notify();
            });
        })
        .detach();
    }

    pub(super) fn signatures(&self, s: Skin, cx: &Context<Self>) -> Div {
        let mut body = stack()
            .child(heading("Signatures", s))
            .child(help(
                "Set the signature used when writing from each address.",
                s,
            ))
            .child(self.identity_list(s, cx));
        if let Some(identity) = self.identities.get(self.identity) {
            let key = identity_key(identity);
            body = body
                .child(
                    section("Signature format", s).child(
                        row().children(
                            [(false, "Plain text"), (true, "HTML code")]
                                .into_iter()
                                .map(|(html, label)| {
                                    act(label, label, cx, move |v, w, c| {
                                        v.signature_html = html;
                                        v.refresh_signature_preview(w, c);
                                        c.notify();
                                    })
                                    .selected(self.signature_html == html)
                                }),
                        ),
                    ),
                )
                .child(self.input("signature", "Signature", s))
                .when_some(self.signature_preview.clone(), |d, preview| {
                    d.child(
                        section("Preview", s).child(
                            div()
                                .id("signature-preview")
                                .max_h(px(240.))
                                .overflow_y_scroll()
                                .child(preview),
                        ),
                    )
                })
                .child(
                    row().child(
                        act("save-signature", "Save signature", cx, move |v, w, c| {
                            let mut next = v.bootstrap["settings"].clone();
                            next["signatures"][&key] = json!(v.value("signature", c));
                            next["htmlSignatures"][&key] = json!(v.signature_html);
                            v.save(next, w, c);
                        })
                        .primary()
                        .disabled(self.busy.is_some()),
                    ),
                );
        }
        body
    }
}
