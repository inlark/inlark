//! Drafts are deduplicated by (accountId, serverId), not by thread. A server conversation
//! can contain several draft messages. Resume server drafts through the service first.
use super::document::{addresses, array, s};
use crate::{
    theme::skin,
    ui::{Client, ScreenEvent, button},
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    server: bool,
    account: String,
    id: String,
}
pub struct DraftList {
    client: Client,
    account: Option<String>,
    rows: BTreeMap<Key, Value>,
    selected: BTreeSet<Key>,
    anchor: Option<Key>,
    held: Vec<Value>,
    loading: u8,
    reload_pending: bool,
    working: bool,
    confirm: bool,
    submissions: Vec<Value>,
    recovery_confirm: Option<(String, String)>,
    error: String,
    cursor: Option<Value>,
    focus: FocusHandle,
    focused_row: Option<Key>,
    scroll: ScrollHandle,
}
impl EventEmitter<ScreenEvent> for DraftList {}
impl DraftList {
    pub fn new(
        client: Client,
        account_id: Option<String>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            client,
            account: account_id,
            rows: BTreeMap::new(),
            selected: BTreeSet::new(),
            anchor: None,
            held: vec![],
            loading: 0,
            reload_pending: false,
            working: false,
            confirm: false,
            submissions: vec![],
            recovery_confirm: None,
            error: String::new(),
            cursor: None,
            focus: cx.focus_handle(),
            focused_row: None,
            scroll: ScrollHandle::new(),
        };
        this.reload(cx);
        this
    }
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading != 0 || self.working {
            self.reload_pending = true;
            return;
        }
        self.reload_pending = false;
        self.rows.clear();
        self.cursor = None;
        self.error.clear();
        self.loading = 3;
        self.client.call(cx, "drafts", json!([]), |this, r, cx| {
            match r {
                Ok(v) => {
                    for d in v.as_array().into_iter().flatten() {
                        if d["status"] != "sent" {
                            this.insert(false, d)
                        }
                    }
                }
                Err(e) => this.error = e,
            }
            this.loaded(cx);
        });
        self.client.call(cx, "heldSends", json!([]), |this, r, cx| {
            if let Ok(v) = r {
                this.held = v.as_array().cloned().unwrap_or_default()
            }
            this.loaded(cx);
        });
        self.client
            .call(cx, "submissions", json!([]), |this, r, cx| {
                match r {
                    Ok(v) => this.submissions = v.as_array().cloned().unwrap_or_default(),
                    Err(e) => this.error = e,
                }
                this.loaded(cx);
            });
        self.remote(cx);
        cx.notify();
    }
    fn loaded(&mut self, cx: &mut Context<Self>) {
        self.loading -= 1;
        if self.loading == 0 {
            self.selected = std::mem::take(&mut self.selected)
                .into_iter()
                .filter(|k| self.deletable(k))
                .collect();
            if self.selected.is_empty() {
                self.confirm = false;
            }
            self.resume_reload(cx);
        }
        cx.notify();
    }
    fn resume_reload(&mut self, cx: &mut Context<Self>) {
        if self.reload_pending && !self.working && self.loading == 0 {
            self.reload(cx);
        }
    }
    fn insert(&mut self, server: bool, v: &Value) {
        let account = s(v, "accountId");
        if self.account.as_deref().is_some_and(|id| id != account) {
            return;
        }
        self.rows.insert(
            Key {
                server,
                account: account.into(),
                id: s(v, "id").into(),
            },
            v.clone(),
        );
    }
    fn remote(&mut self, cx: &mut Context<Self>) {
        self.loading += 1;
        let mut query = json!({"view":"drafts"});
        if let Some(id) = &self.account {
            query["accountId"] = json!(id)
        }
        let params = match self.cursor.take() {
            Some(cursor) => json!([query, cursor]),
            None => json!([query]),
        };
        self.client.call(cx, "query", params, |this, r, cx| {
            match r {
                Ok(v) => {
                    for row in array(&v, "items") {
                        for msg in array(row, "messages")
                            .iter()
                            .filter(|m| m["keywords"]["$draft"] == true)
                        {
                            this.insert(true, msg)
                        }
                    }
                    this.cursor = v.get("next").filter(|c| c.is_object()).cloned();
                    if !array(&v, "failedAccounts").is_empty() {
                        this.error = "Some accounts could not load their server drafts.".into()
                    }
                }
                Err(e) => this.error = e,
            }
            this.loaded(cx);
        });
    }
    fn sorted(&self) -> Vec<(Key, Value)> {
        let linked: BTreeSet<_> = self
            .rows
            .iter()
            .filter(|(k, _)| !k.server)
            .filter_map(|(k, v)| Some((k.account.as_str(), v["serverId"].as_str()?)))
            .collect();
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|(k, _)| !k.server || !linked.contains(&(k.account.as_str(), k.id.as_str())))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        rows.sort_by(|(ka, a), (kb, b)| {
            s(b, if kb.server { "receivedAt" } else { "updatedAt" })
                .cmp(s(a, if ka.server { "receivedAt" } else { "updatedAt" }))
                .then(ka.cmp(kb))
        });
        rows
    }
    pub fn command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        if id == "back" {
            if self.recovery_confirm.is_some() {
                self.recovery_confirm = None;
            } else if self.confirm {
                self.confirm = false;
            } else if !self.selected.is_empty() {
                self.selected.clear();
                self.anchor = None;
            } else {
                self.focused_row = None;
            }
            self.focus.focus(window);
            cx.notify();
            return;
        }
        if self.confirm || self.recovery_confirm.is_some() || self.loading != 0 {
            return;
        }
        let rows = self.sorted();
        if rows.is_empty() {
            return;
        }
        let current = rows
            .iter()
            .position(|(key, _)| Some(key) == self.focused_row.as_ref());
        let index = match id {
            "next" => current.map_or(0, |i| (i + 1).min(rows.len() - 1)),
            "previous" => current.unwrap_or(0).saturating_sub(1),
            _ => current.unwrap_or(0),
        };
        let key = rows[index].0.clone();
        self.focused_row = Some(key.clone());
        self.focus.focus(window);
        self.scroll.scroll_to_item(index + 1); // The delivery status section precedes the rows.
        match id {
            "next" | "previous" => {}
            "open" => self.open(&key, cx),
            "select" | "selectRange" => self.select(&key, id == "selectRange"),
            "selectAll" => {
                self.selected = rows
                    .into_iter()
                    .map(|(k, _)| k)
                    .filter(|k| self.deletable(k))
                    .collect()
            }
            "trash" => {
                if self.selected.is_empty() && self.deletable(&key) {
                    self.selected.insert(key);
                }
                self.confirm = !self.selected.is_empty();
            }
            _ => return,
        }
        cx.notify();
    }
    fn deletable(&self, k: &Key) -> bool {
        self.rows.get(k).is_some_and(|v| {
            k.server || !matches!(s(v, "status"), "sending" | "uncertain" | "sent")
        }) && !self.held.iter().any(|h| h["draftId"] == k.id.as_str())
    }
    fn open(&mut self, k: &Key, cx: &mut Context<Self>) {
        if self.working || self.confirm || self.loading != 0 {
            return;
        }
        let Some(v) = self.rows.get(k) else { return };
        self.focused_row = Some(k.clone());
        if !k.server
            && v["status"] != "sending"
            && !self.held.iter().any(|h| h["draftId"] == k.id.as_str())
        {
            cx.emit(ScreenEvent::Compose {
                mode: "draft".into(),
                message: v.clone(),
            });
            return;
        }
        let (method, args) = if k.server {
            ("resumeDraft", json!([k.account, k.id]))
        } else if self.held.iter().any(|h| h["draftId"] == k.id.as_str()) {
            ("cancelSend", json!([k.id]))
        } else {
            self.error = "Delivery is in progress.".into();
            cx.notify();
            return;
        };
        self.working = true;
        self.client.call(cx, method, args, |this, r, cx| {
            this.working = false;
            match r {
                Ok(d) => cx.emit(ScreenEvent::Compose {
                    mode: "draft".into(),
                    message: d,
                }),
                Err(e) => this.error = e,
            }
            this.resume_reload(cx);
            cx.notify();
        });
        cx.notify();
    }
    fn select(&mut self, key: &Key, range: bool) {
        if !self.deletable(key) || self.working || self.confirm || self.loading != 0 {
            return;
        }
        self.focused_row = Some(key.clone());
        if range && let Some(anchor) = &self.anchor {
            let keys: Vec<_> = self.sorted().into_iter().map(|(k, _)| k).collect();
            if let (Some(a), Some(b)) = (
                keys.iter().position(|k| k == anchor),
                keys.iter().position(|k| k == key),
            ) {
                for k in &keys[a.min(b)..=a.max(b)] {
                    if self.deletable(k) {
                        self.selected.insert(k.clone());
                    }
                }
                return;
            }
        }
        if !self.selected.remove(key) {
            self.selected.insert(key.clone());
        }
        self.anchor = Some(key.clone());
    }
    fn delete_next(&mut self, cx: &mut Context<Self>) {
        let Some(k) = self.selected.iter().next().cloned() else {
            self.working = false;
            self.confirm = false;
            cx.emit(ScreenEvent::Refresh);
            self.resume_reload(cx);
            cx.notify();
            return;
        };
        if !self.deletable(&k) {
            self.working = false;
            self.confirm = false;
            self.error = "This draft is being sent.".into();
            self.resume_reload(cx);
            cx.notify();
            return;
        }
        self.working = true;
        let (method, args) = if k.server {
            ("deleteServerDraft", json!([k.account, k.id]))
        } else {
            ("deleteDraft", json!([k.id]))
        };
        self.client.call(cx, method, args, move |this, r, cx| {
            match r {
                Ok(_) => {
                    if let Some(v) = this.rows.remove(&k)
                        && !k.server
                        && let Some(id) = v["serverId"].as_str()
                    {
                        this.rows.remove(&Key {
                            server: true,
                            account: k.account.clone(),
                            id: id.to_owned(),
                        });
                    }
                    this.selected.remove(&k);
                    this.delete_next(cx);
                }
                Err(e) => {
                    this.error = e;
                    this.confirm = false;
                    this.working = false;
                }
            }
            this.resume_reload(cx);
            cx.notify();
        });
    }
    fn recover(&mut self, method: &'static str, id: String, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        self.working = true;
        self.recovery_confirm = None;
        self.client
            .call(cx, method, json!([id]), move |this, r, cx| {
                this.working = false;
                match r {
                    Ok(v) if matches!(method, "recoverRejected" | "replaceUncertain") => {
                        cx.emit(ScreenEvent::Compose {
                            mode: "draft".into(),
                            message: v,
                        })
                    }
                    Ok(v) => {
                        if let Some(msg) = v["message"].as_str() {
                            cx.emit(ScreenEvent::Notice(msg.into()))
                        }
                        this.reload(cx);
                    }
                    Err(e) => this.error = e,
                }
                this.resume_reload(cx);
                cx.notify();
            });
        cx.notify();
    }
    fn delivery_rows(&self, cx: &mut Context<Self>) -> Div {
        let p = skin(cx);
        let mut section = div().flex().flex_col();
        for (index, record) in self.submissions.iter().enumerate() {
            if self
                .account
                .as_deref()
                .is_some_and(|id| Some(id) != record["accountId"].as_str())
            {
                continue;
            }
            let id = s(record, "draftId").to_string();
            let state = s(record, "state");
            let title = if s(record, "subject").is_empty() {
                "Message"
            } else {
                s(record, "subject")
            };
            let text = match state {
                "uncertain" => "Delivery unconfirmed. Check before sending another copy.".into(),
                "partial" => format!(
                    "Sent to some recipients. Refused: {}",
                    addresses(array(record, "rejected"))
                ),
                "unsent" => "Sending was interrupted. The draft is saved.".into(),
                _ => "Message sent. The copy in Sent needs attention.".into(),
            };
            let mut item = div()
                .px_6()
                .py_3()
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.to_owned()),
                )
                .child(div().text_xs().text_color(p.muted).child(text));
            let mut controls = div().mt_2().flex().flex_wrap().gap_2();
            let mut options = Vec::new();
            if state == "uncertain" {
                options.extend([
                    ("reconcile", "Check delivery"),
                    ("replaceUncertain", "Create replacement draft"),
                ])
            }
            if state == "partial" {
                options.push(("recoverRejected", "Draft to refused recipients"))
            }
            if matches!(s(record, "sentCopy"), "pending" | "failed" | "uncertain") {
                options.push(("retrySentCopy", "Retry saving Sent copy"))
            }
            options.push(("dismissSubmission", "Dismiss"));
            for (method, label) in options {
                let id = id.clone();
                controls = controls.child(button((method, index), label, p).tab_index(0).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.working {
                            return;
                        }
                        if matches!(method, "replaceUncertain" | "dismissSubmission") {
                            this.recovery_confirm = Some((method.into(), id.clone()));
                            cx.notify();
                        } else {
                            this.recover(method, id.clone(), cx)
                        }
                    }),
                ));
            }
            item = item.child(controls);
            section = section.child(item);
        }
        if let Some((method, id)) = self.recovery_confirm.clone() {
            let replace = method == "replaceUncertain";
            section = section.child(
                div()
                    .px_6()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .bg(p.raised)
                    .child(div().flex_1().text_sm().child(if replace {
                        "The original may have arrived. Create another editable draft?"
                    } else {
                        "Dismiss this delivery record and its recovery options?"
                    }))
                    .child(
                        button("recovery-cancel", "Cancel", p)
                            .tab_index(0)
                            .on_click(cx.listener(|me, _, _, cx| {
                                me.recovery_confirm = None;
                                cx.notify()
                            })),
                    )
                    .child(
                        button(
                            "recovery-accept",
                            if replace { "Create draft" } else { "Dismiss" },
                            p,
                        )
                        .tab_index(0)
                        .on_click(cx.listener(move |me, _, _, cx| {
                            me.recover(
                                if replace {
                                    "replaceUncertain"
                                } else {
                                    "dismissSubmission"
                                },
                                id.clone(),
                                cx,
                            )
                        })),
                    ),
            );
        }
        section
    }
}
impl Render for DraftList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = skin(cx);
        let mut root = div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .child(
                div()
                    .h(px(58.))
                    .px_6()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.strong)
                            .child("Drafts"),
                    )
                    .child(
                        button("drafts-refresh", "Refresh", p)
                            .on_click(cx.listener(|me, _, _, cx| me.reload(cx))),
                    ),
            );
        let mut list = div()
            .id("draft-list")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .child(self.delivery_rows(cx));
        let rows = self.sorted();
        if rows.is_empty() {
            list = list.child(div().px_6().py_6().text_sm().text_color(p.muted).child(
                if self.loading > 0 {
                    "Loading drafts…"
                } else {
                    "No drafts"
                },
            ))
        }
        for (index, (k, v)) in rows.into_iter().enumerate() {
            let chosen = self.selected.contains(&k);
            let held = self.held.iter().any(|h| h["draftId"] == k.id.as_str());
            let state = if k.server {
                "Server draft"
            } else if held {
                "Undo send"
            } else {
                match s(&v, "status") {
                    "uncertain" => "Check delivery",
                    "sending" => "Sending…",
                    "error" => "Needs attention",
                    _ => "Saved draft",
                }
            };
            let who = addresses(array(&v, "to"));
            let date = s(&v, if k.server { "receivedAt" } else { "updatedAt" })
                .split('T')
                .next()
                .unwrap_or("");
            let open = k.clone();
            let select = k.clone();
            let mut row = div()
                .px_6()
                .py_3()
                .flex()
                .items_center()
                .gap_3()
                .border_b_1()
                .border_color(p.border)
                .when(self.focused_row.as_ref() == Some(&k), |d| d.bg(p.hover))
                .when(chosen, |d| d.bg(p.active));
            if self.deletable(&k) {
                row = row.child(
                    button(("select-draft", index), if chosen { "☑" } else { "☐" }, p)
                        .tab_index(0)
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.select(&select, event.modifiers().shift);
                            cx.notify()
                        })),
                )
            }
            row = row
                .child(
                    div()
                        .id(("open-draft", index))
                        .tab_index(0)
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(if s(&v, "subject").is_empty() {
                                    "New message".into()
                                } else {
                                    s(&v, "subject").to_owned()
                                }),
                        )
                        .child(div().truncate().text_xs().text_color(p.muted).child(
                            if who.is_empty() {
                                "No recipients yet".into()
                            } else {
                                who
                            },
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(&open, cx))),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if held { p.accent } else { p.muted })
                        .child(state),
                )
                .child(div().text_xs().text_color(p.faint).child(date.to_owned()));
            if self.deletable(&k) {
                row = row.child(
                    button(("delete-draft", index), "Delete", p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if !this.working {
                                this.selected.clear();
                                this.selected.insert(k.clone());
                                this.confirm = true;
                                cx.notify()
                            }
                        },
                    )),
                )
            }
            list = list.child(row);
        }
        if self.cursor.is_some() {
            list = list.child(button("draft-load-more", "Load more drafts", p).on_click(
                cx.listener(|this, _, _, cx| {
                    if this.loading == 0 {
                        this.remote(cx)
                    }
                }),
            ))
        }
        root = root.child(list);
        if !self.error.is_empty() {
            root = root.child(
                div()
                    .px_6()
                    .py_2()
                    .text_sm()
                    .text_color(p.danger)
                    .child(self.error.clone()),
            )
        }
        if !self.selected.is_empty() {
            let mut actions = div()
                .border_t_1()
                .border_color(p.border)
                .px_6()
                .py_3()
                .flex()
                .items_center()
                .gap_2();
            if self.confirm {
                actions = actions
                    .child(format!(
                        "Delete {} saved draft(s) and their attachments?",
                        self.selected.len()
                    ))
                    .child(button("draft-keep", "Keep drafts", p).on_click(cx.listener(
                        |this, _, _, cx| {
                            if !this.working {
                                this.confirm = false;
                                cx.notify()
                            }
                        },
                    )))
                    .child(
                        button("draft-confirm", "Delete", p)
                            .text_color(p.danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.working && this.loading == 0 {
                                    this.delete_next(cx)
                                }
                            })),
                    );
            } else {
                actions = actions
                    .child(format!("{} selected", self.selected.len()))
                    .child(
                        button("draft-select-all", "Select all", p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.selected = this
                                    .sorted()
                                    .into_iter()
                                    .map(|(k, _)| k)
                                    .filter(|k| this.deletable(k))
                                    .collect();
                                cx.notify()
                            },
                        )),
                    )
                    .child(button("draft-clear", "Clear", p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.selected.clear();
                            cx.notify()
                        },
                    )))
                    .child(
                        button("draft-delete-selection", "Delete selected", p).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.confirm = true;
                                cx.notify()
                            }),
                        ),
                    );
            }
            root = root.child(actions);
        }
        root
    }
}
