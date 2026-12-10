use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

impl Shell {
    pub(super) fn reset_results(&mut self, cx: &mut Context<Self>) {
        self.loading = false;
        self.reload_pending = false;
        self.query_id += 1;
        self.cursor = None;
        self.list_warning = None;
        self.incomplete = false;
        self.conversations.clear();
        self.rows.clear();
        self.list.reset(0);
        self.total = 0;
        self.focused = None;
        self.all_matching = false;
        self.selected.clear();
        self.anchor = None;
        self.open_id += 1;
        self.loading_thread = false;
        self.reload(cx);
    }
    fn focus_row(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.conversations.len() {
            return;
        }
        self.focused = Some(i);
        if let Some(ix) = self
            .rows
            .iter()
            .position(|row| matches!(row,Row::Mail(j) if *j==i))
        {
            self.list.scroll_to_reveal_item(ix);
        }
        if i + 4 >= self.conversations.len() {
            self.next_page(cx);
        }
        cx.notify();
    }
    fn select(&mut self, index: usize, range: bool, cx: &mut Context<Self>) {
        let Some(row) = self.conversations.get(index) else {
            return;
        };
        self.all_matching = false;
        let key = string(row, "key").to_owned();
        if range {
            let anchor = self.anchor.unwrap_or(index);
            for row in self
                .conversations
                .iter()
                .take(anchor.max(index) + 1)
                .skip(anchor.min(index))
            {
                self.selected.insert(string(row, "key").to_owned());
            }
        } else if !self.selected.remove(&key) {
            self.selected.insert(key);
        }
        self.anchor = Some(index);
        self.focused = Some(index);
        cx.notify();
    }
    pub(super) fn targets(&self) -> Vec<Value> {
        if self.page() == Some(Page::Reader)
            && let Some((_, summary)) = &self.reader
        {
            return vec![json!({"accountId":summary["accountId"],"threadId":summary["id"]})];
        }
        self.conversations
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                if self.selected.is_empty() {
                    Some(*i) == self.focused
                } else {
                    self.selected.contains(string(c, "key"))
                }
            })
            .map(|(_, c)| json!({"accountId":c["accountId"],"threadId":c["id"]}))
            .collect()
    }
    pub(super) fn mutate(&mut self, action: &str, folder: Option<String>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let targets = self.targets();
        if targets.is_empty() {
            self.notice = Some("Select a conversation first.".into());
            cx.notify();
            return;
        }
        let mut input = json!({"action":action,"targets":targets});
        if let Some(id) = folder {
            input["mailboxId"] = json!(id);
        }
        self.submit_mutation("mutate", json!([input]), cx);
    }

    fn submit_mutation(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        self.busy = true;
        self.client.call(cx, method, params, |v, r, cx| {
            v.busy = false;
            match r {
                Err(e) => v.notice = Some(e),
                Ok(result) => {
                    let failures: Vec<_> = array(&result["failures"])
                        .iter()
                        .filter_map(Value::as_str)
                        .collect();
                    v.notice = Some(if failures.is_empty() {
                        format!(
                            "Updated {} conversation{}.",
                            result["changed"].as_u64().unwrap_or(0),
                            if result["changed"] == 1 { "" } else { "s" }
                        )
                    } else {
                        failures.join(" · ")
                    });
                    v.undo = result["undoId"].as_str().map(str::to_owned);
                    v.all_matching = false;
                    v.selected.clear();
                    v.reload(cx);
                    v.load_folders(cx);
                }
            }
            cx.notify();
        });
        cx.notify();
    }
    fn confirm_mutation(&mut self, action: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let count = if self.all_matching {
            self.total
        } else {
            self.targets().len()
        };
        if count == 0 {
            return;
        }
        let (method, params) = if self.all_matching {
            ("mutateAll", json!([self.query(), action]))
        } else {
            (
                "mutate",
                json!([{"action":action,"targets":self.targets()}]),
            )
        };
        let verb = match action {
            "destroy" => "Permanently delete",
            "read" => "Mark as read",
            "unread" => "Mark as unread",
            "trash" => "Move to trash",
            "star" => "Star",
            "unstar" => "Unstar",
            "spam" => "Mark as spam",
            "notSpam" | "restore" => "Restore to inbox",
            _ => "Archive",
        };
        let question = format!(
            "{verb} · {count} conversation{}",
            if count == 1 { "" } else { "s" }
        );
        let detail = if action == "destroy" {
            "Permanent deletion cannot be undone."
        } else {
            "This applies to every conversation matching this mailbox or search."
        };
        let answer = w.prompt(
            PromptLevel::Warning,
            &question,
            Some(detail),
            &[PromptButton::cancel("Cancel"), PromptButton::new(verb)],
            cx,
        );
        cx.spawn(async move |entity, cx| {
            if answer.await == Ok(1) {
                let _ = entity.update(cx, |v, cx| {
                    if !v.busy {
                        v.submit_mutation(method, params, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn undo_action(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.undo.clone() else { return };
        if self.busy {
            return;
        }
        self.busy = true;
        self.client.call(cx, "undo", json!([id]), |v, r, cx| {
            v.busy = false;
            match r {
                Ok(result) => {
                    v.undo = None;
                    v.notice = Some(
                        if let Some(e) = array(&result["failures"]).first().and_then(Value::as_str)
                        {
                            e.into()
                        } else {
                            "Action undone.".into()
                        },
                    );
                    v.reload(cx);
                    v.load_folders(cx);
                }
                Err(e) => v.notice = Some(e),
            }
            cx.notify();
        });
    }
    pub(super) fn command_available(&self, id: &str) -> bool {
        if id == "unsubscribe" {
            return false;
        }
        match self.page() {
            Some(Page::Drafts) => {
                matches!(
                    id,
                    "next"
                        | "previous"
                        | "open"
                        | "back"
                        | "select"
                        | "selectRange"
                        | "selectAll"
                        | "trash"
                        | "compose"
                        | "settings"
                        | "refresh"
                        | "toggleSidebar"
                        | "search"
                        | "commandMenu"
                        | "shortcuts"
                        | "filter"
                        | "undo"
                ) || id.starts_with("go")
            }
            Some(Page::Reader) => !matches!(
                id,
                "select" | "selectAll" | "selectRange" | "open" | "authAction"
            ),
            None => true,
            _ => false,
        }
    }

    pub(super) fn run_command(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        if !self.command_available(id) {
            return;
        }
        if self.page() == Some(Page::Drafts)
            && matches!(
                id,
                "next"
                    | "previous"
                    | "open"
                    | "back"
                    | "select"
                    | "selectRange"
                    | "selectAll"
                    | "trash"
            )
            && let Some(drafts) = self
                .screen
                .as_ref()
                .and_then(|s| s.view.clone().downcast::<DraftList>().ok())
        {
            drafts.update(cx, |v, cx| v.command(id, w, cx));
            return;
        }
        if self.page() == Some(Page::Reader) {
            match id {
                "next" | "previous" | "archive" | "unread" | "read" | "star" | "trash" | "spam"
                | "notSpam" | "restore" => {
                    self.reader_command(id, w, cx);
                    return;
                }
                "back" => {
                    self.screen_event(&ScreenEvent::Back, w, cx);
                    return;
                }
                "reply" | "replyAll" | "forward" => {
                    if let Some((_, summary)) = &self.reader {
                        let mode = match id {
                            "reply" => "reply",
                            "replyAll" => "replyAll",
                            _ => "forward",
                        };
                        self.open_conversation(summary.clone(), Some(mode), w, cx);
                    }
                    return;
                }
                _ => {}
            }
        }
        let focus = self
            .focused
            .or_else(|| (!self.conversations.is_empty()).then_some(0));
        match id {
            "next" | "previous" => {
                let i = if id == "next" {
                    self.focused.map_or(0, |i| {
                        (i + 1).min(self.conversations.len().saturating_sub(1))
                    })
                } else {
                    self.focused.unwrap_or(0).saturating_sub(1)
                };
                self.focus_row(i, cx);
            }
            "open" | "reply" | "replyAll" | "forward" => {
                if let Some(i) = focus {
                    let mode = match id {
                        "reply" => Some("reply"),
                        "replyAll" => Some("replyAll"),
                        "forward" => Some("forward"),
                        _ => None,
                    };
                    self.open_index(i, mode, w, cx);
                }
            }
            "back" => {
                if self.loading_thread {
                    self.open_id += 1;
                    self.loading_thread = false;
                } else if !self.selected.is_empty() {
                    self.all_matching = false;
                    self.selected.clear();
                } else if !self.text.is_empty() || self.unread || self.filters != json!({}) {
                    self.text.clear();
                    self.unread = false;
                    self.filters = json!({});
                    self.reset_results(cx);
                } else {
                    self.focused = None;
                }
                cx.notify();
            }
            "select" | "selectRange" => {
                if let Some(i) = focus {
                    self.select(i, id == "selectRange", cx);
                }
            }
            "selectAll" => {
                if self.selected.len() == self.conversations.len() {
                    self.all_matching = false;
                    self.selected.clear();
                } else {
                    self.selected = self
                        .conversations
                        .iter()
                        .map(|m| string(m, "key").to_owned())
                        .collect();
                }
                cx.notify();
            }
            "refresh" => self.refresh(w, cx),
            "settings" => self.settings(false, w, cx),
            "compose" => self.compose(json!({"mode":"new"}), w, cx),
            "search" => self.show_dialog(Dialog::Search, w, cx),
            "commandMenu" => self.show_dialog(Dialog::Commands, w, cx),
            "shortcuts" => self.show_dialog(Dialog::Shortcuts, w, cx),
            "filter" => self.show_dialog(Dialog::Filters, w, cx),
            "toggleSidebar" => {
                self.collapsed = !self.collapsed;
                self.save_preferences();
                cx.notify();
            }
            "toggleDensity" => {
                self.compact = !self.compact;
                self.save_preferences();
                let pos = self.list.logical_scroll_top();
                self.list.reset(self.rows.len());
                self.list.scroll_to(pos);
                cx.notify();
            }
            "toggleUnread" => {
                self.unread = !self.unread;
                self.show_search_results(w, cx);
            }
            "undo" => self.undo_action(cx),
            "createFolder" => {
                let account = self.default_account();
                if !account.is_empty() {
                    self.show_dialog(
                        Dialog::Folder {
                            account,
                            id: None,
                            delete: false,
                        },
                        w,
                        cx,
                    );
                }
            }
            "move" if self.all_matching => {
                self.notice =
                    Some("Select individual conversations to choose a destination folder.".into());
                cx.notify();
            }
            "move" => {
                if self.focused.is_none() {
                    self.focused = focus;
                }
                self.show_dialog(Dialog::Move, w, cx);
            }
            "archive" | "trash" | "spam" | "notSpam" | "restore" | "star" | "unread" | "read"
            | "destroy" => {
                if self.focused.is_none() {
                    self.focused = focus;
                }
                let action = if id == "star"
                    && self
                        .conversations
                        .iter()
                        .enumerate()
                        .filter(|(i, c)| {
                            if self.selected.is_empty() {
                                Some(*i) == self.focused
                            } else {
                                self.selected.contains(string(c, "key"))
                            }
                        })
                        .all(|(_, c)| c["starred"] == true)
                {
                    "unstar"
                } else {
                    id
                };
                if self.all_matching || action == "destroy" {
                    self.confirm_mutation(action, w, cx);
                } else {
                    self.mutate(action, None, cx);
                }
            }
            "authAction" => {
                if let Some(i) = focus {
                    self.auth(i, cx);
                }
            }
            _ => {
                let view = match id {
                    "goInbox" => "inbox",
                    "goStarred" => "starred",
                    "goSent" => "sent",
                    "goDrafts" => "drafts",
                    "goArchive" => "archive",
                    "goSpam" => "junk",
                    "goTrash" => "trash",
                    "goAll" => "all",
                    _ => return,
                };
                self.navigate(Route::new(view, None, None), w, cx);
            }
        }
    }

    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some()
            || matches!(self.page(), Some(Page::Composer | Page::Settings))
            || (self.screen.is_none()
                && !self.focus.is_focused(w)
                && matches!(e.keystroke.key.as_str(), "enter" | "space"))
        {
            return;
        }
        if self.last_key.elapsed() > Duration::from_secs(1) {
            self.typed.clear();
        }
        self.last_key = Instant::now();
        self.typed.push(e.keystroke.clone());
        let mut found = shortcuts::resolve(&self.typed, &self.bootstrap["settings"]);
        if matches!(found, shortcuts::Match::None) && self.typed.len() > 1 {
            self.typed = vec![e.keystroke.clone()];
            found = shortcuts::resolve(&self.typed, &self.bootstrap["settings"]);
        }
        match found {
            shortcuts::Match::Complete(id) => {
                self.typed.clear();
                if !e.is_held || matches!(id, "next" | "previous") {
                    self.run_command(id, w, cx);
                }
            }
            shortcuts::Match::Prefix => {}
            shortcuts::Match::None => {
                self.typed.clear();
                return;
            }
        }
        cx.stop_propagation();
        w.prevent_default();
    }

    fn auth(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(row) = self.conversations.get(i) else {
            return;
        };
        let a = &row["auth"]["candidate"];
        if let Some(token) = a["value"].as_str() {
            if a["type"] == "code" {
                cx.write_to_clipboard(ClipboardItem::new_string(token.to_owned()));
                self.notice = Some("Code copied.".into());
                cx.notify();
            } else if a["type"] == "link" {
                self.client
                    .call(cx, "openExternal", json!([token]), |v, r, cx| {
                        if let Err(e) = r {
                            v.notice = Some(e);
                            cx.notify();
                        }
                    });
            }
        }
    }

    fn sidebar(&self, s: theme::Skin, cx: &Context<Self>) -> AnyElement {
        let collapsed = self.collapsed;
        let mut links = div().flex().flex_col().gap(px(2.)).min_h_0().pb_4();
        let unread = self.unread_count(None);
        for &(id, label, glyph) in VIEWS.iter().filter(|(id, _, _)| *id != "all") {
            let active = self.route.view == id
                && self.route.account.is_none()
                && self.route.folder.is_none();
            let count = if id == "inbox" {
                unread
            } else if id == "drafts" {
                self.draft_count
            } else {
                0
            };
            links = links.child(
                self.nav(id, label, glyph, active, count, s)
                    .when(id == "archive", |el| el.mt_2())
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.navigate(Route::new(id, None, None), w, cx)
                    })),
            );
        }
        let section = div()
            .id("accounts")
            .tab_index(0)
            .h(px(32.))
            .mt_4()
            .px_2()
            .flex()
            .gap_1()
            .items_center()
            .text_color(s.muted)
            .text_size(px(11.))
            .cursor_pointer()
            .child("Accounts")
            .child(icon(
                if self.accounts_open { "down" } else { "right" },
                12.,
                s.faint,
            ))
            .on_click(cx.listener(|v, _, _, cx| {
                v.accounts_open = !v.accounts_open;
                v.save_preferences();
                cx.notify();
            }));
        if !collapsed {
            links = links.child(section);
        }
        if self.accounts_open || collapsed {
            for (i, a) in self.accounts().iter().enumerate() {
                let id = string(a, "id").to_owned();
                let aid = id.clone();
                let expanded = !self.hidden_accounts.contains(&id);
                let name = string(a, "name").to_owned();
                links = links.child(
                    div()
                        .id(("account", i))
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .h(px(34.))
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |e| e.bg(s.hover))
                        .when(collapsed, |e| e.justify_center())
                        .child(crate::settings::account_mark(a, 16.))
                        .when(!collapsed, |e| {
                            e.child(div().flex_1().truncate().child(name))
                                .when(self.unread_count(Some(&id)) > 0, |r| {
                                    r.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(s.muted)
                                            .child(self.unread_count(Some(&id)).to_string()),
                                    )
                                })
                                .when(a["status"] != "connected", |r| {
                                    r.child(
                                        div().text_size(px(10.)).text_color(s.danger).child("!"),
                                    )
                                })
                                .child(icon(if expanded { "down" } else { "right" }, 12., s.faint))
                        })
                        .on_click(cx.listener(move |v, _, w, cx| {
                            if collapsed {
                                v.navigate(Route::new("inbox", Some(aid.clone()), None), w, cx)
                            } else {
                                if !v.hidden_accounts.remove(&aid) {
                                    v.hidden_accounts.insert(aid.clone());
                                }
                                v.save_preferences();
                                cx.notify();
                            }
                        })),
                );
                if collapsed || !expanded {
                    continue;
                }
                let mut tree = div()
                    .ml(px(14.))
                    .pl_1()
                    .border_l_1()
                    .border_color(s.border)
                    .flex()
                    .flex_col();
                for &(view, label, glyph) in VIEWS
                    .iter()
                    .filter(|(id, _, _)| !matches!(*id, "all" | "drafts"))
                {
                    let a = id.clone();
                    let active = self.route.account.as_ref() == Some(&a)
                        && self.route.view == view
                        && self.route.folder.is_none();
                    tree = tree.child(
                        self.nav(
                            SharedString::from(format!("{a}:{view}")),
                            label,
                            glyph,
                            active,
                            if view == "inbox" {
                                self.unread_count(Some(&a))
                            } else {
                                0
                            },
                            s,
                        )
                        .h(px(29.))
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.navigate(Route::new(view, Some(a.clone()), None), w, cx)
                        })),
                    );
                }
                for f in self
                    .mailboxes
                    .get(&id)
                    .into_iter()
                    .flatten()
                    .filter(|f| f["role"].is_null())
                {
                    let fid = string(f, "id").to_owned();
                    let a = id.clone();
                    let active = self.route.account.as_ref() == Some(&a)
                        && self.route.folder.as_ref() == Some(&fid);
                    tree = tree.child(
                        self.nav(
                            SharedString::from(format!("{a}:folder:{fid}")),
                            string(f, "name"),
                            "folder",
                            active,
                            0,
                            s,
                        )
                        .h(px(29.))
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.navigate(Route::new("all", Some(a.clone()), Some(fid.clone())), w, cx)
                        })),
                    );
                }
                tree = tree.child(
                    self.nav(
                        SharedString::from(format!("{id}:new-folder")),
                        "New folder",
                        "add",
                        false,
                        0,
                        s,
                    )
                    .h(px(29.))
                    .text_color(s.muted)
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.show_dialog(
                            Dialog::Folder {
                                account: id.clone(),
                                id: None,
                                delete: false,
                            },
                            w,
                            cx,
                        )
                    })),
                );
                links = links.child(tree);
            }
        }
        let brand = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(icon("mark", 26., s.strong))
            .when(!collapsed, |b| {
                b.child(
                    svg()
                        .path("inlark/wordmark")
                        .w(px(59.))
                        .h(px(21.))
                        .text_color(s.strong),
                )
            });
        let tools = div()
            .flex()
            .gap_1()
            .when(collapsed, |d| d.flex_col())
            .child(
                icon_button("search", "Search and commands", s)
                    .on_click(cx.listener(|v, _, w, cx| v.show_dialog(Dialog::Commands, w, cx))),
            )
            .child(
                icon_button("compose", "Compose", s)
                    .bg(s.raised)
                    .on_click(cx.listener(|v, _, w, cx| v.compose(json!({"mode":"new"}), w, cx))),
            );
        div()
            .w(px(if collapsed { 58. } else { 234. }))
            .flex_shrink_0()
            .h_full()
            .bg(s.sidebar)
            .px_3()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_2()
                    .min_h(px(60.))
                    .when(collapsed, |d| d.flex_col().gap_1())
                    .child(brand)
                    .child(tools),
            )
            .child(
                div()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(links),
            )
            .when(self.submissions > 0 || !self.held.is_empty(), |d| {
                d.child(
                    self.nav(
                        "sending-status",
                        "Send status",
                        "sent",
                        false,
                        self.submissions + self.held.len(),
                        s,
                    )
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.navigate(Route::new("drafts", None, None), w, cx)
                    })),
                )
            })
            .child(
                div()
                    .pt_2()
                    .pb_2()
                    .border_t_1()
                    .border_color(s.border)
                    .flex()
                    .items_center()
                    .when(collapsed, |d| d.flex_col())
                    .child(
                        self.nav("settings-nav", "Settings", "settings", false, 0, s)
                            .flex_1()
                            .on_click(cx.listener(|v, _, w, cx| v.settings(false, w, cx))),
                    )
                    .child(
                        icon_button(
                            if collapsed { "expand" } else { "collapse" },
                            "Toggle sidebar",
                            s,
                        )
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.collapsed = !v.collapsed;
                            v.save_preferences();
                            cx.notify();
                        })),
                    ),
            )
            .into_any_element()
    }

    fn unread_count(&self, account: Option<&str>) -> usize {
        if account.is_none()
            && let Some(n) = self.bootstrap["unread"].as_u64()
        {
            return n as usize;
        }
        self.mailboxes
            .iter()
            .filter(|(id, _)| account.is_none_or(|a| id.as_str() == a))
            .flat_map(|(_, m)| m.iter())
            .filter(|m| m["role"] == "inbox")
            .filter_map(|m| m["unreadEmails"].as_u64())
            .sum::<u64>() as usize
    }
    fn nav(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        glyph: &'static str,
        active: bool,
        count: usize,
        s: theme::Skin,
    ) -> Stateful<Div> {
        let name = label.to_owned();
        div()
            .id(id)
            .tab_index(0)
            .flex()
            .items_center()
            .h(px(34.))
            .px_2()
            .gap(px(10.))
            .rounded_md()
            .cursor_pointer()
            .hover(move |d| d.bg(s.hover))
            .when(active, |d| {
                d.bg(s.active)
                    .text_color(s.strong)
                    .font_weight(FontWeight::MEDIUM)
            })
            .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(name.clone()).build(w, cx))
            .when(self.collapsed, |d| d.justify_center())
            .child(icon(glyph, 16., if active { s.strong } else { s.muted }))
            .when(!self.collapsed, |d| {
                d.child(div().flex_1().truncate().child(label.to_owned()))
                    .when(count > 0, |d| {
                        d.child(
                            div()
                                .text_size(px(11.))
                                .text_color(s.muted)
                                .child(count.to_string()),
                        )
                    })
            })
    }

    fn header(&self, s: theme::Skin, cx: &Context<Self>) -> Div {
        let account_name = self
            .route
            .account
            .as_deref()
            .and_then(|id| self.account(id))
            .map(|a| string(a, "name"))
            .unwrap_or("All accounts");
        let role = VIEWS
            .iter()
            .find(|(id, _, _)| *id == self.route.view)
            .map(|v| v.1)
            .unwrap_or("Mail");
        let folder = self.route.folder.as_ref().and_then(|id| {
            self.route
                .account
                .as_ref()
                .and_then(|a| self.mailboxes.get(a))
                .and_then(|fs| fs.iter().find(|f| f["id"] == *id))
        });
        let title = folder.map(|f| string(f, "name")).unwrap_or(role).to_owned();
        let count = if self.cursor.is_some() {
            format!("{}+", self.total)
        } else {
            self.total.to_string()
        };
        let mut actions = div().flex().gap_1();
        for (glyph, label, id) in [
            ("refresh", "Refresh mail", "refresh"),
            ("search", "Search mail", "search"),
            ("density", "Toggle message density", "toggleDensity"),
        ] {
            actions = actions.child(
                icon_button(glyph, label, s)
                    .on_click(cx.listener(move |v, _, w, cx| v.run_command(id, w, cx))),
            );
        }
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(28.))
            .py(px(20.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.))
                            .text_color(s.muted)
                            .child("Mail")
                            .child(icon("right", 10., s.faint))
                            .child(
                                div()
                                    .id("scope")
                                    .tab_index(0)
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .child(account_name.to_owned())
                                    .child(icon("down", 10., s.faint))
                                    .on_click(cx.listener(|v, _, w, cx| {
                                        v.show_dialog(Dialog::Account, w, cx)
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(s.strong)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.))
                                    .rounded_md()
                                    .bg(s.surface)
                                    .text_color(s.muted)
                                    .text_size(px(11.))
                                    .child(count),
                            ),
                    ),
            )
            .child(actions);
        let mut bar = div()
            .h(px(46.))
            .px(px(28.))
            .flex()
            .gap_4()
            .items_center()
            .border_b_1()
            .border_color(s.border);
        bar = bar.child(
            div()
                .id("select-all")
                .tab_index(0)
                .size(px(14.))
                .rounded_sm()
                .border_1()
                .border_color(s.faint)
                .cursor_pointer()
                .when(!self.selected.is_empty(), |e| {
                    e.bg(s.accent_solid).child(icon("check", 12., s.strong))
                })
                .on_click(cx.listener(|v, _, w, cx| v.run_command("selectAll", w, cx))),
        );
        for (label, unread) in [("All messages", false), ("Unread", true)] {
            bar = bar.child(
                div()
                    .id(label)
                    .tab_index(0)
                    .h_full()
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .border_b_2()
                    .border_color(if self.unread == unread {
                        s.accent
                    } else {
                        gpui::transparent_black()
                    })
                    .text_color(if self.unread == unread {
                        s.strong
                    } else {
                        s.muted
                    })
                    .child(label)
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.unread = unread;
                        v.reset_results(cx);
                    })),
            );
        }
        bar = bar.child(div().flex_1());
        if let Some(f) = folder
            && let Some(a) = self.route.account.clone()
        {
            for (label, delete, allowed) in [
                ("Rename", false, f["rights"]["mayRename"] == true),
                ("Delete", true, f["rights"]["mayDelete"] == true),
            ] {
                if !allowed {
                    continue;
                }
                let id = string(f, "id").to_owned();
                let a = a.clone();
                bar = bar.child(button(label, label, s).on_click(cx.listener(
                    move |v, _, w, cx| {
                        v.show_dialog(
                            Dialog::Folder {
                                account: a.clone(),
                                id: Some(id.clone()),
                                delete,
                            },
                            w,
                            cx,
                        )
                    },
                )));
            }
        }
        bar = bar.child(
            div()
                .id("filter")
                .flex()
                .items_center()
                .h(px(28.))
                .gap_2()
                .cursor_pointer()
                .child(icon("filter", 14., s.muted))
                .child("Filter")
                .on_click(cx.listener(|v, _, w, cx| v.show_dialog(Dialog::Filters, w, cx))),
        );
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(head)
            .child(bar)
    }

    fn list_item(&mut self, row: usize, s: theme::Skin, cx: &mut Context<Self>) -> AnyElement {
        let index = match self.rows.get(row) {
            Some(Row::Mail(i)) => *i,
            Some(Row::Day(title)) => {
                return div()
                    .w_full()
                    .h(px(37.))
                    .px(px(28.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(s.border)
                    .text_size(px(11.))
                    .text_color(s.muted)
                    .child(title.clone())
                    .into_any_element();
            }
            None => return div().into_any_element(),
        };
        let c = &self.conversations[index];
        let first = &c["from"][0];
        let email = string(first, "email").to_owned();
        let sender = array(&c["from"])
            .iter()
            .map(|f| {
                f["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| f["email"].as_str())
                    .unwrap_or("Unknown")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let account = self.account(string(c, "accountId"));
        let tint = account.map(|a| color_of(a, s.accent)).unwrap_or(s.accent);
        let account_mark = account.map(|a| crate::settings::account_mark(a, 20.));
        let tip = account
            .map(|a| string(a, "email").to_owned())
            .unwrap_or_default();
        let fallback = div()
            .size(px(24.))
            .rounded_md()
            .flex()
            .justify_center()
            .items_center()
            .bg(tint.opacity(0.18))
            .text_color(tint)
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                sender
                    .split_whitespace()
                    .take(2)
                    .filter_map(|s| s.chars().next())
                    .collect::<String>()
                    .to_uppercase(),
            );
        let avatar = if self.bootstrap["settings"]["remoteImages"] == true && !self.client.is_demo()
        {
            match self.avatar_cache.get(&email) {
                Some(Some(image)) => img(image.clone())
                    .size(px(24.))
                    .rounded_md()
                    .into_any_element(),
                Some(None) => fallback.into_any_element(),
                None => {
                    if !email.is_empty() && self.avatar_cache.len() < 512 {
                        self.avatar_cache.insert(email.clone(), None);
                        self.client
                            .call(cx, "senderAvatar", json!([email]), move |v, r, cx| {
                                if v.bootstrap["settings"]["remoteImages"] == true
                                    && let Ok(data) = r
                                    && let Some(img) = data.as_str().and_then(image_data)
                                {
                                    v.avatar_cache.insert(email, Some(Arc::new(img)));
                                    cx.notify();
                                }
                            });
                    }
                    fallback.into_any_element()
                }
            }
        } else if self.client.is_demo() && self.bootstrap["settings"]["remoteImages"] == true {
            demo_avatar(&email).unwrap_or_else(|| fallback.into_any_element())
        } else {
            fallback.into_any_element()
        };
        let unread = c["unread"] == true;
        let selected = self.selected.contains(string(c, "key"));
        let focused = self.focused == Some(index);
        let compact = self.compact;
        let time = self.date_label(string(c, "receivedAt"), false);
        let subject = c["subject"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("(No subject)")
            .to_owned();
        let mut content = div()
            .min_w_0()
            .flex_1()
            .flex()
            .when(compact, |d| d.items_center().gap_3())
            .when(!compact, |d| d.flex_col().gap_1())
            .child(
                div()
                    .min_w_0()
                    .flex_shrink()
                    .truncate()
                    .text_color(if unread { s.strong } else { s.text })
                    .when(unread, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(subject),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink()
                    .truncate()
                    .text_color(s.muted)
                    .text_size(px(12.))
                    .child(string(c, "preview").to_owned()),
            );
        if let Some(value) = c["auth"]["candidate"]["value"].as_str() {
            let code = c["auth"]["candidate"]["type"] == "code";
            let label = if code {
                value.to_string()
            } else {
                "Open link".to_owned()
            };
            content = content.child(button(("auth", index), label, s).h(px(23.)).on_click(
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.auth(index, cx);
                }),
            ));
        }
        let mut quick = div()
            .absolute()
            .right(px(44.))
            .flex()
            .gap_1()
            .px_1()
            .bg(s.hover)
            .rounded_md()
            .invisible()
            .group_hover("mail-row", |d| d.visible());
        for (glyph, label, action) in [
            (
                "read",
                if unread {
                    "Mark as read"
                } else {
                    "Mark as unread"
                },
                if unread { "read" } else { "unread" },
            ),
            ("archive", "Archive conversation", "archive"),
            ("trash", "Move conversation to trash", "trash"),
        ] {
            if self.route.view == action {
                continue;
            }
            quick = quick.child(icon_button(glyph, label, s).tab_stop(false).on_click(
                cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.all_matching = false;
                    v.selected.clear();
                    v.focused = Some(index);
                    v.mutate(action, None, cx);
                }),
            ));
        }
        div()
            .id(("conversation", index))
            .relative()
            .group("mail-row")
            .h(px(if compact { 46. } else { 64. }))
            .w_full()
            .px(px(26.))
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .border_b_1()
            .border_color(s.border)
            .when(unread, |d| d.bg(s.surface.opacity(0.32)))
            .hover(move |d| d.bg(s.hover))
            .when(focused || selected, |d| d.bg(s.active))
            .when(focused, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.))
                        .bg(s.accent),
                )
            })
            .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                v.focus.focus(w);
                if e.modifiers().shift || e.modifiers().control || e.modifiers().platform {
                    v.select(index, e.modifiers().shift, cx);
                } else {
                    v.open_index(index, None, w, cx);
                }
            }))
            .child(
                div()
                    .id(("select", index))
                    .size(px(16.))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .child(
                        div()
                            .size(px(if selected { 14. } else { 6. }))
                            .rounded_full()
                            .bg(if selected {
                                s.accent_solid
                            } else if unread {
                                s.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .group_hover("mail-row", move |e| {
                                e.size(px(14.))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(s.muted)
                            })
                            .when(selected, |d| d.child(icon("check", 12., s.strong))),
                    )
                    .on_click(cx.listener(move |v, e: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        v.focus.focus(w);
                        v.select(index, e.modifiers().shift, cx);
                    })),
            )
            .child(
                div()
                    .w(px(146.))
                    .min_w_0()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(avatar)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(unread, |d| {
                                d.font_weight(FontWeight::SEMIBOLD).text_color(s.strong)
                            })
                            .child(sender),
                    )
                    .when(c["count"].as_u64().unwrap_or(1) > 1, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(s.muted)
                                .child(c["count"].to_string()),
                        )
                    }),
            )
            .child(content)
            .when(c["hasAttachment"] == true, |d| {
                d.child(icon("attachment", 12., s.muted))
            })
            .child(
                div()
                    .id(("account-dot", index))
                    .size(px(20.))
                    .flex_shrink_0()
                    .children(account_mark)
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                    }),
            )
            .child(
                div()
                    .w(px(63.))
                    .text_right()
                    .text_size(px(11.))
                    .text_color(s.muted)
                    .child(time),
            )
            .child(
                div()
                    .id(("star", index))
                    .size(px(16.))
                    .when(c["starred"] != true, |d| {
                        d.opacity(0.).group_hover("mail-row", |d| d.opacity(1.))
                    })
                    .child(icon(
                        "star",
                        14.,
                        if c["starred"] == true {
                            rgb(0xd4b36e).into()
                        } else {
                            s.muted
                        },
                    ))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        cx.stop_propagation();
                        v.all_matching = false;
                        v.selected.clear();
                        v.focused = Some(index);
                        let action = if v.conversations[index]["starred"] == true {
                            "unstar"
                        } else {
                            "star"
                        };
                        v.mutate(action, None, cx);
                    })),
            )
            .child(quick)
            .into_any_element()
    }

    fn selection_bar(&self, s: theme::Skin, cx: &Context<Self>) -> Div {
        let mut bar = div()
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .p_2()
            .bg(s.surface)
            .border_t_1()
            .border_color(s.border_strong)
            .flex_wrap()
            .child(format!(
                "{} selected",
                if self.all_matching {
                    self.total
                } else {
                    self.selected.len()
                }
            ));
        if !self.all_matching
            && self.selected.len() == self.conversations.len()
            && self.total > self.selected.len()
        {
            bar = bar.child(
                button(
                    "select-matching",
                    format!("Select all {} matching", self.total),
                    s,
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    v.all_matching = true;
                    cx.notify();
                })),
            );
        }
        for (id, label) in [
            ("read", "Mark read"),
            ("star", "Star"),
            ("archive", "Archive"),
            ("move", "Move"),
            ("trash", "Trash"),
            ("destroy", "Delete permanently"),
            ("restore", "Restore to inbox"),
        ] {
            if (id == "destroy" && self.route.view != "trash")
                || (id == "restore"
                    && !matches!(self.route.view.as_str(), "trash" | "archive" | "junk"))
                || (id == "move" && self.all_matching)
                || (id == self.route.view)
            {
                continue;
            }
            bar = bar.child(
                button(id, label, s)
                    .on_click(cx.listener(move |v, _, w, cx| v.run_command(id, w, cx))),
            );
        }
        bar
    }
    fn mailbox(&self, s: theme::Skin, cx: &Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let mut page = div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.header(s, cx));
        if !self.text.is_empty() || self.filters != json!({}) {
            let mut labels = Vec::new();
            if !self.text.is_empty() {
                labels.push(format!("“{}”", self.text));
            }
            if let Some(filters) = self.filters.as_object() {
                labels.extend(
                    filters
                        .iter()
                        .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or("yes"))),
                );
            }
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(28.))
                    .py_1()
                    .bg(s.accent_tint)
                    .text_color(s.accent)
                    .child(div().flex_1().truncate().child(labels.join(" · ")))
                    .when(
                        self.route.view != "all" || self.route.account.is_some(),
                        |d| {
                            d.child(button("wider", "Widen search", s).on_click(cx.listener(
                                |v, _, _, cx| {
                                    if v.route.view != "all" || v.route.folder.is_some() {
                                        v.route.view = "all".into();
                                        v.route.folder = None;
                                    } else {
                                        v.route.account = None;
                                    }
                                    v.reset_results(cx);
                                },
                            )))
                        },
                    )
                    .child(
                        icon_button("close", "Clear search", s).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.text.clear();
                                v.filters = json!({});
                                v.reset_results(cx);
                            },
                        )),
                    ),
            );
        }
        if let Some(a) = self.accounts().iter().find(|a| {
            a["indexing"]["complete"] == false
                && self.route.account.as_ref().is_none_or(|id| a["id"] == *id)
        }) {
            let indexing = &a["indexing"];
            let indexed = indexing["indexed"].as_u64().unwrap_or(0);
            let total = indexing["total"].as_u64().unwrap_or(0);
            page = page.child(
                div()
                    .px(px(28.))
                    .h(px(34.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(s.border)
                    .text_color(s.muted)
                    .text_size(px(11.))
                    .child(format!(
                        "Still indexing {} — older mail may be missing",
                        string(a, "name")
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(format!("Indexed · {indexed} of {total}"))
                            .child(
                                div()
                                    .w(px(66.))
                                    .h(px(3.))
                                    .rounded_full()
                                    .bg(s.raised)
                                    .child(div().h_full().rounded_full().bg(s.accent).w(relative(
                                        (indexed as f32 / total.max(1) as f32).min(1.),
                                    ))),
                            ),
                    ),
            );
        }
        if let Some(warning) = &self.list_warning {
            page = page.child(
                div()
                    .px(px(28.))
                    .py_2()
                    .text_color(s.muted)
                    .text_size(px(12.))
                    .child(warning.clone()),
            );
        }
        if self.rows.is_empty() {
            let title = if self.loading {
                "Loading mail…"
            } else if self.list_warning.is_some() {
                "Mail is unavailable"
            } else if !self.text.is_empty() || self.filters != json!({}) {
                "No conversations found"
            } else if self.unread {
                "No unread conversations"
            } else {
                match self.route.view.as_str() {
                    "inbox" => "You’re all caught up",
                    "starred" => "No starred conversations",
                    "sent" => "Nothing sent yet",
                    "archive" => "Your archive is empty",
                    "junk" => "No spam",
                    "trash" => "Trash is empty",
                    _ => "This folder is empty",
                }
            };
            page = page.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        if self.text.is_empty() {
                            "inbox"
                        } else {
                            "search"
                        },
                        26.,
                        s.faint,
                    ))
                    .child(div().text_size(px(17.)).text_color(s.strong).child(title))
                    .when(
                        !self.loading
                            && self.list_warning.is_none()
                            && title == "You’re all caught up",
                        |d| {
                            d.child(
                                div()
                                    .text_color(s.muted)
                                    .child("New mail will show up here."),
                            )
                        },
                    ),
            );
        } else {
            page = page.child(
                list(self.list.clone(), move |i, _, cx| {
                    entity.update(cx, |v, cx| v.list_item(i, s, cx))
                })
                .min_h_0()
                .flex_1(),
            );
        }
        if !self.selected.is_empty() {
            page = page.child(self.selection_bar(s, cx));
        }
        let bad = self
            .accounts()
            .iter()
            .filter(|a| a["status"] != "connected")
            .collect::<Vec<_>>();
        let reconnect = bad.first().map(|a| string(a, "id").to_owned());
        let status = if self.loading_thread {
            "Opening conversation…".into()
        } else if self.loading {
            "Loading mail…".into()
        } else if bad.is_empty() {
            "All accounts connected".into()
        } else {
            format!(
                "{} · {}",
                string(bad[0], "name"),
                match string(bad[0], "status") {
                    "authentication" => "Sign in required",
                    "connecting" => "Connecting",
                    "offline" => "Offline",
                    _ => "Connection needs attention",
                }
            )
        };
        page.child(
            div()
                .h(px(30.))
                .flex_shrink_0()
                .px_5()
                .flex()
                .items_center()
                .justify_between()
                .border_t_1()
                .border_color(s.border)
                .child(
                    div()
                        .id("connection-status")
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .text_size(px(10.))
                        .text_color(s.muted)
                        .child(div().size(px(5.)).rounded_full().bg(if bad.is_empty() {
                            s.success
                        } else {
                            s.danger
                        }))
                        .child(status)
                        .on_click(cx.listener(move |v, _, w, cx| {
                            v.settings(false, w, cx);
                            if let Some(id) = &reconnect
                                && let Some(view) = &v.settings_view
                            {
                                view.update(cx, |settings, cx| settings.open_account(id, w, cx));
                            }
                        })),
                )
                .child(
                    div()
                        .id("key-help")
                        .tab_index(0)
                        .cursor_pointer()
                        .text_size(px(10.))
                        .text_color(s.faint)
                        .child("J K   Navigate      ↵   Open      ?   Shortcuts")
                        .on_click(
                            cx.listener(|v, _, w, cx| v.show_dialog(Dialog::Shortcuts, w, cx)),
                        ),
                ),
        )
        .into_any_element()
    }
}

fn demo_avatar(email: &str) -> Option<AnyElement> {
    let (name, fg, bg) = match email.rsplit('@').next()? {
        "github.com" => ("demo-github", 0xffffff, 0x151515),
        "gitlab.com" => ("demo-gitlab", 0xf57436, 0x27232a),
        "gmail.com" => ("demo-google", 0x4285f4, 0xffffff),
        "stripe.com" => ("demo-stripe", 0xffffff, 0x6655fb),
        "outlook.com" => ("demo-microsoft", 0x7ab8ee, 0x17314c),
        "figma.com" => ("demo-figma", 0xf2a4ac, 0x211c24),
        "notion.so" => ("demo-notion", 0x171718, 0xf6f6f7),
        _ => return None,
    };
    Some(
        div()
            .size(px(24.))
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(bg))
            .child(icon(name, 19., rgb(fg).into()))
            .into_any_element(),
    )
}

fn color_of(value: &Value, fallback: Hsla) -> Hsla {
    let hex = string(value, "color").trim_start_matches('#');
    if hex.len() == 6 {
        u32::from_str_radix(hex, 16)
            .ok()
            .map(|c| rgb(c).into())
            .unwrap_or(fallback)
    } else {
        fallback
    }
}
fn image_data(url: &str) -> Option<Image> {
    let (header, data) = url.strip_prefix("data:")?.split_once(';')?;
    let format = ImageFormat::from_mime_type(header)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Webp | ImageFormat::Gif
    ) {
        return None;
    }
    let data = data.strip_prefix("base64,")?;
    if data.len() > 2_000_000 {
        return None;
    }
    Some(Image::from_bytes(format, STANDARD.decode(data).ok()?))
}

impl Render for Shell {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = theme::skin(cx);
        let page = self.page();
        let modal_settings = page == Some(Page::Settings) && !self.accounts().is_empty();
        let overlay = modal_settings || page == Some(Page::Composer);
        let background = if overlay {
            self.previous.as_ref()
        } else {
            self.screen.as_ref()
        };
        let content = if let Some(screen) = background {
            screen.view.clone().into_any_element()
        } else if self.bootstrap.is_null() || self.accounts().is_empty() {
            let welcome = !self.bootstrap.is_null();
            let title = if self.boot_error.is_some() {
                "Couldn’t open your mail"
            } else if welcome {
                "Welcome to inlark"
            } else {
                "Opening your mail…"
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(icon("mark", 56., s.strong))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(27.))
                        .text_color(s.strong)
                        .child(title),
                )
                .when(welcome, |d| {
                    d.child(
                        div()
                            .text_color(s.muted)
                            .child("Connect your email account to get started."),
                    )
                    .child(
                        button("connect", "Connect an account", s)
                            .bg(s.accent_solid)
                            .text_color(rgb(0xffffff))
                            .on_click(cx.listener(|v, _, w, cx| v.settings(true, w, cx))),
                    )
                })
                .when_some(self.boot_error.clone(), |d, e| {
                    d.child(div().text_color(s.danger).child(e)).child(
                        button("retry", "Try again", s)
                            .on_click(cx.listener(|v, _, w, cx| v.bootstrap(w, cx))),
                    )
                })
                .into_any_element()
        } else {
            self.mailbox(s, cx)
        };
        let mut area = div()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(s.bg);
        for warning in array(&self.bootstrap["legacyImport"]["warnings"])
            .iter()
            .filter_map(Value::as_str)
        {
            area = area.child(
                div()
                    .px_5()
                    .py_2()
                    .bg(s.raised)
                    .text_color(s.text)
                    .child(warning.to_owned()),
            );
        }
        area = area.child(div().flex_1().min_h_0().child(content));
        if let Some(h) = self.held.last() {
            let id = string(h, "draftId").to_owned();
            let undo_send = button("undo-send", "Undo send", s).on_click(cx.listener(move |v,_,w,cx| {
                v.client.call_in(w,cx,"cancelSend",json!([id]),|v,result,w,cx| {
                    match result {
                        Ok(draft) if v.composer.is_none() && v.page() != Some(Page::Settings) => {
                            v.compose(json!({"mode":"draft","draft":draft,"accountId":draft["accountId"]}),w,cx);
                        }
                        Ok(_) => { v.notice=Some("Send cancelled. Your message is in Drafts.".into()); }
                        Err(e) => { v.notice=Some(e); }
                    }
                    cx.notify();
                });
            }));
            area = area.child(
                div()
                    .p_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .bg(s.raised)
                    .child("Message queued")
                    .child(undo_send),
            );
        }
        if let Some(msg) = self.notice.as_ref() {
            area = area.child(
                div()
                    .px_4()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(s.raised)
                    .border_t_1()
                    .border_color(s.border_strong)
                    .child(div().flex_1().text_size(px(12.)).child(msg.clone()))
                    .when(self.undo.is_some(), |d| {
                        d.child(
                            button("undo", "Undo", s)
                                .on_click(cx.listener(|v, _, _, cx| v.undo_action(cx))),
                        )
                    })
                    .child(
                        icon_button("close", "Dismiss notice", s).on_click(cx.listener(
                            |v, _, _, cx| {
                                v.notice = None;
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        let show_sidebar = !self.accounts().is_empty();
        let custom_frame = self.custom_frame
            && (!cfg!(target_os = "linux")
                || matches!(w.window_decorations(), Decorations::Client { .. }));
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .bg(s.sidebar)
            .text_color(s.text)
            .text_size(px(13.))
            .on_key_down(cx.listener(|v, e, w, cx| v.key(e, w, cx)))
            .when(custom_frame, |d| {
                d.child(
                    gpui_component::TitleBar::new()
                        .bg(s.sidebar)
                        .border_color(s.sidebar)
                        .on_close_window(cx.listener(|v, _, w, cx| {
                            if v.close(false, w, cx) {
                                w.remove_window();
                            }
                        })),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .when(show_sidebar, |d| d.child(self.sidebar(s, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(show_sidebar, |d| d.py(px(6.)).pr(px(6.)))
                            .child(
                                div()
                                    .size_full()
                                    .rounded_lg()
                                    .border_1()
                                    .border_color(s.border_strong)
                                    .overflow_hidden()
                                    .child(area),
                            ),
                    )
                    .when(overlay, |d| {
                        let view = self.screen.as_ref().unwrap().view.clone();
                        let layer = div().absolute().inset_0().occlude();
                        if modal_settings {
                            d.child(
                                layer
                                    .id("settings-backdrop")
                                    .on_click(cx.listener(|v, _, w, cx| {
                                        if let Some(settings) = &v.settings_view {
                                            settings
                                                .update(cx, |view, cx| view.request_close(w, cx));
                                        }
                                    }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .px_5()
                                    .py_8()
                                    .bg(rgba(0x0505079c))
                                    .child(
                                        div()
                                            .id("settings-panel")
                                            .on_click(|_, _, cx| cx.stop_propagation())
                                            .w(px(880.))
                                            .max_w_full()
                                            .h(px(620.))
                                            .max_h_full()
                                            .rounded_xl()
                                            .shadow_xl()
                                            .border_1()
                                            .border_color(s.border_strong)
                                            .overflow_hidden()
                                            .child(view),
                                    ),
                            )
                        } else {
                            d.child(layer.child(view))
                        }
                    }),
            )
            .when(self.dialog.is_some(), |d| {
                d.child(self.render_dialog(s, cx))
            })
            .children(gpui_component::Root::render_dialog_layer(w, cx))
            .children(gpui_component::Root::render_sheet_layer(w, cx))
    }
}
