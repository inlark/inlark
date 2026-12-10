use super::*;

#[derive(Clone, PartialEq)]
pub(super) enum Dialog {
    Search,
    Commands,
    Filters,
    Move,
    Shortcuts,
    Account,
    Folder {
        account: String,
        id: Option<String>,
        delete: bool,
    },
}

impl Shell {
    pub(super) fn show_dialog(&mut self, dialog: Dialog, w: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_none() {
            self.dialog_focus = w.focused(cx);
        }
        self.dialog_choice = 0;
        self.dialog_scroll = ScrollHandle::new();
        let initial = match &dialog {
            Dialog::Search => self.text.clone(),
            Dialog::Folder {
                account,
                id: Some(id),
                ..
            } => self
                .mailboxes
                .get(account)
                .into_iter()
                .flatten()
                .find(|f| f["id"] == *id)
                .map(|f| string(f, "name").to_owned())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let prompt = match &dialog {
            Dialog::Commands => "Search mail and commands",
            Dialog::Search => "Search this mailbox",
            Dialog::Move => "Find a folder",
            Dialog::Folder { .. } => "Folder name",
            Dialog::Shortcuts => "Find a shortcut",
            Dialog::Account => "Find an account",
            Dialog::Filters => "",
        };
        self.input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(prompt)
                .default_value(initial)
        });
        // Replace the subscription along with the input so focus and event callbacks share a lifetime.
        self._subscriptions[0] = cx.subscribe_in(&self.input, w, |v, _, ev, w, cx| match ev {
            InputEvent::Change => {
                v.dialog_choice = 0;
                v.dialog_scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => v.submit_dialog(w, cx),
            _ => {}
        });
        self.filter_fields.clear();
        self.filter_attachment = self.filters["hasAttachment"] == true;
        if dialog == Dialog::Filters {
            for (key, label) in [
                ("from", "Sender name or address"),
                ("to", "Recipient name or address"),
                ("subject", "Words in subject"),
                ("after", "YYYY-MM-DD"),
                ("before", "YYYY-MM-DD"),
            ] {
                let input = cx.new(|cx| {
                    InputState::new(w, cx).placeholder(label).default_value(
                        if matches!(key, "after" | "before") {
                            string(&self.filters, key)
                                .get(..10)
                                .unwrap_or("")
                                .to_owned()
                        } else {
                            string(&self.filters, key).to_owned()
                        },
                    )
                });
                self.filter_fields.push((key, input));
            }
        }
        let focus = self
            .filter_fields
            .first()
            .map(|(_, i)| i)
            .unwrap_or(&self.input);
        focus.read(cx).focus_handle(cx).focus(w);
        self.dialog = Some(dialog);
        cx.notify();
    }

    pub(super) fn close_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.filter_fields.clear();
        self.dialog_focus
            .take()
            .unwrap_or_else(|| self.focus.clone())
            .focus(w);
        cx.notify();
    }

    fn options(&self, cx: &App) -> Vec<(String, String, String)> {
        let term = self.input.read(cx).value().trim().to_lowercase();
        let mut choices = vec![];
        match &self.dialog {
            Some(Dialog::Commands | Dialog::Shortcuts) => {
                if !term.is_empty() && self.dialog == Some(Dialog::Commands) {
                    choices.push((
                        "search-value".into(),
                        format!("Search mail for “{}”", self.input.read(cx).value()),
                        "Enter".into(),
                    ));
                }
                for cmd in shortcuts::COMMANDS {
                    if self.dialog == Some(Dialog::Commands) && !self.command_available(cmd.id) {
                        continue;
                    }
                    if !cmd.title.to_lowercase().contains(&term) {
                        continue;
                    }
                    choices.push((
                        cmd.id.into(),
                        cmd.title.into(),
                        shortcuts::bindings(cmd, &self.bootstrap["settings"])
                            .first()
                            .cloned()
                            .unwrap_or_default(),
                    ));
                }
            }
            Some(Dialog::Account) => {
                if "all accounts".contains(&term) {
                    choices.push((String::new(), "All accounts".into(), String::new()));
                }
                choices.extend(
                    self.accounts()
                        .iter()
                        .filter(|a| {
                            format!("{} {}", string(a, "name"), string(a, "email"))
                                .to_lowercase()
                                .contains(&term)
                        })
                        .map(|a| {
                            (
                                string(a, "id").into(),
                                string(a, "name").into(),
                                string(a, "email").into(),
                            )
                        }),
                );
            }
            Some(Dialog::Move) => {
                let targets = self.targets();
                if let Some(first) = targets.first()
                    && targets.iter().all(|t| t["accountId"] == first["accountId"])
                {
                    for m in self
                        .mailboxes
                        .get(string(first, "accountId"))
                        .into_iter()
                        .flatten()
                    {
                        if m["rights"]["mayAddItems"] == false
                            || !string(m, "name").to_lowercase().contains(&term)
                        {
                            continue;
                        }
                        choices.push((
                            string(m, "id").into(),
                            string(m, "name").into(),
                            String::new(),
                        ));
                    }
                }
            }
            _ => {}
        }
        choices
    }

    pub(super) fn show_search_results(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.screen = None;
        self.reader = None;
        if self.route.view == "drafts" {
            self.route.view = "all".into();
        }
        self.focus.focus(w);
        self.reset_results(cx);
    }

    pub(super) fn submit_dialog(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        let text = self.input.read(cx).value().trim().to_string();
        match dialog {
            Dialog::Search => {
                self.close_dialog(w, cx);
                self.text = text;
                self.show_search_results(w, cx);
            }
            Dialog::Filters => {
                let mut filters = json!({});
                if self.filter_attachment {
                    filters["hasAttachment"] = json!(true);
                }
                for (k, input) in &self.filter_fields {
                    let value = input.read(cx).value();
                    let val = value.trim();
                    if val.is_empty() {
                        continue;
                    }
                    if matches!(*k, "before" | "after") {
                        let Ok(day) = NaiveDate::parse_from_str(val, "%Y-%m-%d") else {
                            self.notice = Some("Enter dates as YYYY-MM-DD.".into());
                            cx.notify();
                            return;
                        };
                        filters[*k] = json!(format!("{day}T00:00:00.000Z"));
                    } else {
                        filters[*k] = json!(val);
                    }
                }
                self.filters = filters;
                self.close_dialog(w, cx);
                self.show_search_results(w, cx);
            }
            Dialog::Folder {
                account,
                id,
                delete,
            } => {
                if text.is_empty() && !delete {
                    return;
                }
                let mut f = json!({"accountId":account,"operation":if delete{"delete"}else if id.is_some(){"rename"}else{"create"}});
                if let Some(id) = id {
                    f["id"] = json!(id);
                }
                if !delete {
                    f["name"] = json!(text);
                }
                self.close_dialog(w, cx);
                self.client
                    .call_in(w, cx, "folder", json!([f]), move |v, r, w, cx| match r {
                        Ok(_) => {
                            v.load_folders(cx);
                            if delete && v.route.folder == f["id"].as_str().map(str::to_owned) {
                                v.navigate(Route::new("inbox", Some(account), None), w, cx);
                            }
                        }
                        Err(e) => {
                            v.notice = Some(e);
                            cx.notify();
                        }
                    });
            }
            Dialog::Shortcuts => {}
            Dialog::Commands | Dialog::Move | Dialog::Account => {
                if let Some((id, _, _)) = self.options(cx).get(self.dialog_choice).cloned() {
                    self.choose(id, w, cx);
                }
            }
        }
    }

    fn choose(&mut self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        match self.dialog.clone() {
            Some(Dialog::Commands) => {
                let term = self.input.read(cx).value().trim().to_owned();
                self.close_dialog(w, cx);
                if id == "search-value" {
                    self.text = term;
                    self.show_search_results(w, cx);
                } else {
                    self.run_command(&id, w, cx);
                }
            }
            Some(Dialog::Move) => {
                self.close_dialog(w, cx);
                if self.page() == Some(Page::Reader) {
                    self.reader_action("move", Some(id), w, cx);
                } else {
                    self.mutate("move", Some(id), cx);
                }
            }
            Some(Dialog::Account) => {
                self.close_dialog(w, cx);
                let account = (!id.is_empty()).then_some(id);
                self.navigate(Route::new(&self.route.view, account, None), w, cx);
            }
            _ => {}
        }
    }

    pub(super) fn dialog_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_none() {
            return;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.close_dialog(w, cx),
            "up" | "down"
                if matches!(
                    self.dialog,
                    Some(Dialog::Commands | Dialog::Move | Dialog::Account)
                ) =>
            {
                let len = self.options(cx).len();
                self.dialog_choice = if e.keystroke.key == "up" {
                    self.dialog_choice.saturating_sub(1)
                } else {
                    (self.dialog_choice + 1).min(len.saturating_sub(1))
                };
                self.dialog_scroll.scroll_to_item(self.dialog_choice);
                cx.notify();
            }
            "enter" if self.dialog == Some(Dialog::Filters) => self.submit_dialog(w, cx),
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
    }

    pub(super) fn render_dialog(&self, s: theme::Skin, cx: &Context<Self>) -> AnyElement {
        let Some(dialog) = self.dialog.as_ref() else {
            return div().into_any_element();
        };
        let title = match dialog {
            Dialog::Search => "Search mail",
            Dialog::Commands => "Search and commands",
            Dialog::Filters => "Filter conversations",
            Dialog::Move => "Move to folder",
            Dialog::Shortcuts => "Keyboard shortcuts",
            Dialog::Account => "Choose account",
            Dialog::Folder { id, delete, .. } => {
                if *delete {
                    "Delete folder?"
                } else if id.is_some() {
                    "Rename folder"
                } else {
                    "New folder"
                }
            }
        };
        let mut body = div()
            .id("dialog-body")
            .on_click(|_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .w(px(480.))
            .max_w_full()
            .max_h(relative(0.86))
            .overflow_hidden()
            .bg(s.surface)
            .border_1()
            .border_color(s.border_strong)
            .rounded_xl()
            .shadow_xl()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .child(
                        icon_button("close", "Close", s)
                            .on_click(cx.listener(|v, _, w, cx| v.close_dialog(w, cx))),
                    ),
            );
        if !matches!(
            dialog,
            Dialog::Filters | Dialog::Folder { delete: true, .. }
        ) {
            body = body.child(div().px_4().pb_3().child(Input::new(&self.input)));
        }
        if *dialog == Dialog::Filters {
            let mut fields = div().px_4().flex().flex_col().gap_2();
            for (key, input) in &self.filter_fields {
                fields = fields.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(div().w(px(62.)).text_color(s.muted).child(match *key {
                            "from" => "From",
                            "to" => "To",
                            "subject" => "Subject",
                            "after" => "After",
                            _ => "Before",
                        }))
                        .child(div().min_w_0().flex_1().child(Input::new(input))),
                );
            }
            fields = fields.child(
                button(
                    "has-attachment",
                    if self.filter_attachment {
                        "✓ Has attachment"
                    } else {
                        "Has attachment"
                    },
                    s,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.filter_attachment = !v.filter_attachment;
                    cx.notify();
                })),
            );
            body = body.child(fields);
        }
        if matches!(
            dialog,
            Dialog::Commands | Dialog::Shortcuts | Dialog::Move | Dialog::Account
        ) {
            let mut entries = div()
                .id("options")
                .min_h_0()
                .max_h(px(365.))
                .overflow_y_scroll()
                .track_scroll(&self.dialog_scroll)
                .flex()
                .flex_col()
                .p_2();
            let choices = self.options(cx);
            if choices.is_empty() {
                entries = entries.child(div().p_3().text_color(s.muted).child(
                    if *dialog == Dialog::Move {
                        "Choose conversations from one account to move them."
                    } else {
                        "No matches"
                    },
                ));
            }
            for (i, (id, label, key)) in choices.into_iter().enumerate() {
                entries = entries.child(
                    div()
                        .id(("choice", i))
                        .px_3()
                        .h(px(32.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded_md()
                        .when(
                            *dialog != Dialog::Shortcuts && i == self.dialog_choice,
                            |d| d.bg(s.active),
                        )
                        .when(*dialog != Dialog::Shortcuts, |d| {
                            d.cursor_pointer().hover(move |d| d.bg(s.hover)).on_click(
                                cx.listener(move |v, _, w, cx| v.choose(id.clone(), w, cx)),
                            )
                        })
                        .child(label)
                        .child(div().text_size(px(11.)).text_color(s.muted).child(key)),
                );
            }
            body = body.child(entries);
        } else {
            if matches!(dialog, Dialog::Folder { delete: true, .. }) {
                body = body.child(
                    div()
                        .px_4()
                        .text_color(s.muted)
                        .child("This removes the folder from your account."),
                );
            }
            let label = match dialog {
                Dialog::Search => "Search",
                Dialog::Filters => "Apply filters",
                Dialog::Folder { delete: true, .. } => "Delete folder",
                _ => "Save folder",
            };
            body = body.child(
                div().p_4().flex().justify_end().child(
                    button("apply", label, s)
                        .bg(s.accent_solid)
                        .text_color(rgb(0xffffff))
                        .on_click(cx.listener(|v, _, w, cx| v.submit_dialog(w, cx))),
                ),
            );
        }
        div()
            .id("dialog-background")
            .on_click(cx.listener(|v, _, w, cx| v.close_dialog(w, cx)))
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000066))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(82.))
            .capture_key_down(cx.listener(|v, e, w, cx| v.dialog_key(e, w, cx)))
            .child(body)
            .into_any_element()
    }
}
