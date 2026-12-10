use super::document::Style;
use super::*;
use crate::{
    theme::{Skin, skin},
    ui::{
        button, icon, icon_button,
        shortcuts::{Command, bindings},
    },
};
use gpui_component::{input::Input, text::TextView};
use std::ops::Range;

fn action(id: &'static str, label: impl Into<SharedString>, p: Skin) -> Stateful<Div> {
    button(id, label, p).tab_index(0)
}
fn tool(name: &'static str, label: &'static str, p: Skin) -> Stateful<Div> {
    icon_button(name, label, p)
        .tab_index(0)
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
}
fn strip() -> Div {
    div().flex().items_center().gap_2().flex_wrap()
}
fn secondary(text: impl Into<SharedString>, p: Skin) -> Div {
    div().text_xs().text_color(p.muted).child(text.into())
}
fn row(label: &'static str, content: impl IntoElement, p: Skin) -> Div {
    div()
        .flex()
        .items_center()
        .min_h(px(42.))
        .flex_shrink_0()
        .border_b_1()
        .border_color(p.border)
        .gap(px(11.))
        .child(
            div()
                .w(px(43.))
                .text_size(px(11.))
                .text_color(p.muted)
                .child(label),
        )
        .child(div().min_w_0().flex_1().child(content))
}

impl Composer {
    fn selection(&self, window: &mut Window, cx: &mut Context<Self>) -> Range<usize> {
        self.fields[4].update(cx, |field, cx| {
            let text = field.value();
            let selection = field
                .selected_text_range(false, window, cx)
                .map(|s| s.range)
                .unwrap_or_default();
            let byte = |offset: usize| {
                let mut units = 0;
                for (idx, c) in text.char_indices() {
                    if units >= offset {
                        return idx;
                    }
                    units += c.len_utf16()
                }
                text.len()
            };
            byte(selection.start)..byte(selection.end)
        })
    }
    fn format(&mut self, style: Style, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() || self.preview || self.document.source.is_some() {
            return;
        }
        let selection = self.selection(window, cx);
        if selection.is_empty() {
            self.error = "Select the text to format.".into();
            cx.notify();
            return;
        }
        self.document.original = None;
        self.document.body.toggle(selection, style);
        self.fields[4].update(cx, |f, cx| f.focus(window, cx));
        self.changed(cx);
    }
    fn bullets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() || self.preview || self.document.source.is_some() {
            return;
        }
        let selection = self.selection(window, cx);
        let text = &self.document.body.text;
        if selection.end > text.len() {
            return;
        }
        let start = text[..selection.start].rfind('\n').map_or(0, |p| p + 1);
        let end = text[selection.end..]
            .find('\n')
            .map_or(text.len(), |p| selection.end + p);
        self.document.original = None;
        let selected = &text[start..end];
        let remove = selected.split('\n').all(|line| line.starts_with("• "));
        let edits: Vec<_> = selected
            .split_inclusive('\n')
            .scan(start, |pos, line| {
                let at = *pos;
                *pos += line.len();
                Some((at, line.starts_with("• ")))
            })
            .collect();
        if selected.is_empty() {
            let mut next = text.clone();
            next.insert_str(start, "• ");
            self.document.body.edit(next);
        } else {
            for (p, marked) in edits.into_iter().rev() {
                let mut next = self.document.body.text.clone();
                if remove {
                    next.replace_range(p..p + "• ".len(), "")
                } else if !marked {
                    next.insert_str(p, "• ")
                }
                self.document.body.edit(next);
            }
        }
        self.fields[4].update(cx, |f, cx| {
            f.set_value(self.document.body.text.clone(), window, cx);
            f.focus(window, cx)
        });
        self.changed(cx);
    }
    fn apply_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked() {
            return;
        }
        let Some(mut selection) = self.link_selection.clone() else {
            return;
        };
        let raw = self.link.read(cx).value().trim().to_owned();
        let target = if valid_email(&raw) {
            format!("mailto:{raw}")
        } else if !raw.contains(':') && raw.contains('.') {
            format!("https://{raw}")
        } else {
            raw.clone()
        };
        if !safe_link(&target) {
            self.error = "Enter an http, https, or email address.".into();
            cx.notify();
            return;
        }
        if selection.end > self.document.body.text.len() {
            self.link_selection = None;
            cx.notify();
            return;
        }
        self.document.original = None;
        if selection.is_empty() {
            let mut next = self.document.body.text.clone();
            next.insert_str(selection.start, &raw);
            self.document.body.edit(next);
            selection.end += raw.len();
            self.fields[4].update(cx, |f, cx| {
                f.set_value(self.document.body.text.clone(), window, cx)
            });
        }
        self.document.body.toggle(selection, Style::Link(target));
        self.link_selection = None;
        self.changed(cx);
        self.fields[4].update(cx, |f, cx| f.focus(window, cx));
    }
    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker {
            return;
        }
        self.picker = true;
        let password = self.password.read(cx).value();
        let params = if password.is_empty() {
            json!([])
        } else {
            json!([password.as_str()])
        };
        self.password
            .update(cx, |f, cx| f.set_value("", window, cx));
        self.client.call_in(
            window,
            cx,
            "unlockEncryption",
            params,
            |this, r, window, cx| {
                this.picker = false;
                match r {
                    Ok(v) => this.unlocked(v, window, cx),
                    Err(e) => this.error = e,
                }
                cx.notify();
            },
        );
    }
    /// Shell forwards encryption events so external locks immediately hide the editor.
    pub fn vault_changed(&mut self, locked: bool, window: &mut Window, cx: &mut Context<Self>) {
        if locked {
            self.vault["vault"] = json!("locked");
            self.readiness_key = Value::Null;
            self.readiness = Value::Null;
            if self.draft["encryption"] == "encrypt" {
                self.link_selection = None;
                self.downgrade = None;
                self.identity_menu = false;
                self.protection_menu = false;
            }
        } else if !self.picker {
            self.client.call_in(
                window,
                cx,
                "encryptionStatus",
                json!([]),
                |this, r, w, cx| {
                    if let Ok(v) = r {
                        this.unlocked(v, w, cx)
                    }
                    cx.notify();
                },
            );
        }
        cx.notify();
    }
    fn unlocked(&mut self, v: Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.need_reload {
            self.picker = true;
            self.client.call_in(
                window,
                cx,
                "drafts",
                json!([]),
                move |this, r, window, cx| {
                    this.picker = false;
                    match r.and_then(|rows| {
                        rows.as_array()
                            .and_then(|a| a.iter().find(|d| d["id"] == this.draft["id"]))
                            .cloned()
                            .ok_or("Could not load the unlocked draft.".into())
                    }) {
                        Ok(d) => {
                            this.vault = v;
                            this.need_reload = false;
                            this.draft = d;
                            this.document = Document::resume(&this.draft);
                            this.error.clear();
                            this.refresh_fields(window, cx);
                            this.show_cc = !array(&this.draft, "cc").is_empty()
                                || !array(&this.draft, "bcc").is_empty();
                            this.preview = this.document.source.is_some();
                            this.check_readiness(cx);
                        }
                        Err(e) => this.error = e,
                    }
                    cx.notify();
                },
            );
        } else {
            self.vault = v;
            self.error.clear();
            self.readiness_key = Value::Null;
            self.check_readiness(cx);
            if let Some(mode) = self.unlock_for.take() {
                self.set_protection(&mode, false, cx)
            }
            if self.revision != self.saved {
                self.save(cx)
            }
        }
    }
    fn refresh_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (idx, key) in FIELDS.iter().enumerate() {
            if idx < 3 {
                self.reset_recipient(idx, window, cx);
                continue;
            }
            let value = match idx {
                3 => s(&self.draft, key).to_owned(),
                _ => self.document.editor_text(),
            };
            self.fields[idx].update(cx, |f, cx| f.set_value(value, window, cx));
        }
    }
    fn focus_next(&self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = |w: &mut Window| {
            if reverse {
                w.focus_prev()
            } else {
                w.focus_next()
            }
        };
        step(window);
        let first = window.focused(cx);
        while !self.focus.contains_focused(window, cx) {
            step(window);
            if window.focused(cx) == first {
                self.focus.focus(window);
                break;
            }
        }
    }
    pub(super) fn shortcut(
        &mut self,
        key: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.locked()
            && self.link_selection.is_none()
            && self.downgrade.is_none()
            && !self.discard_prompt
            && self.recipient_key(key, window, cx)
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if key.key == "tab" && !key.modifiers.secondary() && !key.modifiers.alt {
            self.focus_next(key.modifiers.shift, window, cx);
        } else if key.key == "escape" {
            if self.discard_prompt {
                self.discard_prompt = false
            } else if self.downgrade.is_some() {
                self.downgrade = None
            } else if self.link_selection.is_some() {
                self.link_selection = None
            } else if self.identity_menu || self.protection_menu {
                self.identity_menu = false;
                self.protection_menu = false
            } else {
                self.request_close(cx)
            }
        } else {
            if self.discard_prompt || self.downgrade.is_some() || self.link_selection.is_some() {
                return;
            }
            if self
                .chord_at
                .is_some_and(|t| t.elapsed() > Duration::from_secs(1))
            {
                self.chords.clear()
            }
            if self.chords.is_empty() && !key.modifiers.secondary() && !key.modifiers.alt {
                return;
            }
            let mut chord = Vec::new();
            if key.modifiers.secondary() {
                chord.push("mod")
            }
            if key.modifiers.alt {
                chord.push("alt")
            }
            if key.modifiers.shift {
                chord.push("shift")
            }
            chord.push(&key.key);
            self.chords.push(chord.join("+").to_lowercase());
            self.chord_at = Some(std::time::Instant::now());
            let mut found = None;
            let mut prefix = false;
            for (id, default) in [
                ("send", "Mod+Enter"),
                ("expandComposer", "Mod+Shift+F"),
                ("saveClose", "Mod+Shift+Enter"),
                ("attachFiles", "Mod+Shift+A"),
                ("showCc", "Mod+Shift+C"),
                ("showBcc", "Mod+Shift+B"),
                ("discardDraft", "Mod+Shift+Backspace"),
                ("toggleEncryption", "Mod+Shift+E"),
                ("bold", "Mod+B"),
                ("italic", "Mod+I"),
            ] {
                let seqs: Vec<Vec<String>> = self.settings["shortcuts"][id]
                    .as_array()
                    .map(|options| {
                        options
                            .iter()
                            .filter_map(|seq| {
                                seq.as_array().map(|list| {
                                    list.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_lowercase)
                                        .collect()
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_else(|| vec![vec![default.to_lowercase()]]);
                for seq in seqs {
                    if seq.starts_with(&self.chords) {
                        if seq.len() == self.chords.len() {
                            found = Some(id)
                        } else {
                            prefix = true
                        }
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            if let Some(id) = found {
                self.chords.clear();
                match id {
                    "send" | "saveClose" => {
                        // Consume the release in the dialog before restoring the underlying focus.
                        self.release_action = Some((
                            key.key.clone(),
                            if id == "send" {
                                Intent::Send
                            } else {
                                Intent::Close
                            },
                        ));
                    }
                    "expandComposer" => self.expanded = !self.expanded,
                    "attachFiles" => self.attach(cx),
                    "bold" | "italic"
                        if self.fields[4].read(cx).focus_handle(cx).is_focused(window) =>
                    {
                        self.format(
                            if id == "bold" {
                                Style::Bold
                            } else {
                                Style::Italic
                            },
                            window,
                            cx,
                        )
                    }
                    "showCc" | "showBcc" if !self.locked() => {
                        self.show_cc = true;
                        self.fields[if id == "showCc" { 1 } else { 2 }]
                            .update(cx, |f, cx| f.focus(window, cx));
                    }
                    "discardDraft" if !self.locked() => self.discard_prompt = true,
                    "toggleEncryption" if !self.locked() => self.set_protection(
                        if self.draft["encryption"] == "encrypt" {
                            "none"
                        } else {
                            "encrypt"
                        },
                        false,
                        cx,
                    ),
                    _ => return,
                }
            } else if !prefix {
                self.chords.clear();
                return;
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = skin(cx);
        let locked = self.locked();
        let modal =
            self.discard_prompt || self.downgrade.is_some() || self.link_selection.is_some();
        let title = if matches!(self.mode.as_str(), "reply" | "replyAll")
            || self.draft["replyThreadId"].is_string()
        {
            "Reply"
        } else if self.mode == "forward"
            || s(&self.draft, "subject")
                .to_ascii_lowercase()
                .starts_with("fwd:")
        {
            "Forward"
        } else {
            "New message"
        };
        let status_icon = if !self.error.is_empty() || self.draft["status"] == "uncertain" {
            "draft-alert"
        } else if self.persisted && self.revision == self.saved {
            "check"
        } else {
            "draft-status"
        };
        let mut page = div()
            .id("composer-page")
            .occlude()
            .tab_group()
            .track_focus(&self.focus)
            .capture_key_up(cx.listener(|me, e: &KeyUpEvent, w, cx| {
                if me
                    .release_action
                    .as_ref()
                    .is_some_and(|(key, _)| key == &e.keystroke.key)
                {
                    let (_, action) = me.release_action.take().unwrap();
                    w.prevent_default();
                    cx.stop_propagation();
                    if action == Intent::Send {
                        me.send(cx);
                    } else {
                        me.request_close(cx);
                    }
                }
            }))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.surface)
            .border_1()
            .border_color(p.border_strong)
            .shadow_2xl()
            .text_color(p.text)
            .map(|card| {
                if self.expanded {
                    card.w(relative(0.9))
                        .max_w(px(900.))
                        .h(relative(0.85))
                        .rounded(px(11.))
                } else {
                    card.size_full()
                        .max_w(px(660.))
                        .max_h(px(700.))
                        .rounded(px(16.))
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(24.))
                    .pr(px(17.))
                    .h(px(48.))
                    .flex_shrink_0()
                    .bg(p.raised)
                    .rounded_t(px(if self.expanded { 10. } else { 15. }))
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().size(px(5.)).rounded_full().bg(p.accent))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(icon(status_icon, 11., p.muted))
                    .child(
                        div()
                            .mr(px(12.))
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(self.status.clone()),
                    )
                    .child(
                        tool(
                            "arrow-up-right",
                            if self.expanded {
                                "Restore composer size"
                            } else {
                                "Expand composer"
                            },
                            p,
                        )
                        .id("compose-expand")
                        .on_click(cx.listener(|me, _, _, cx| {
                            me.expanded = !me.expanded;
                            cx.notify();
                        })),
                    )
                    .child(
                        tool("close", "Save and close", p)
                            .on_click(cx.listener(|me, _, _, cx| me.request_close(cx))),
                    ),
            );
        let mut content = div()
            .id("compose-content")
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .pt(px(5.))
            .px(px(24.));
        let account_id = s(&self.draft, "accountId");
        let account = self.accounts.iter().find(|a| a["id"] == account_id);
        let identities = self.identities.get(account_id);
        let sender = identities
            .into_iter()
            .flatten()
            .find(|i| i["id"] == self.draft["identityId"]);
        let sender_label = if let Some(i) = sender {
            let name = s(i, "name");
            let email = s(i, "email");
            let address = if name.is_empty() {
                email.to_owned()
            } else {
                format!("{name} <{email}>")
            };
            if self.accounts.len() > 1
                && let Some(prefix) = account
                    .map(|a| s(a, "name"))
                    .filter(|a| !a.is_empty() && *a != name)
            {
                format!("{prefix} · {address}")
            } else {
                address
            }
        } else if identities.is_none() {
            if self.mode == "new"
                && let Some(email) = account
                    .map(|a| s(a, "email"))
                    .filter(|email| !email.is_empty())
            {
                email.to_owned()
            } else {
                "Loading sending addresses…".into()
            }
        } else {
            "Choose a sending address".into()
        };
        content = content.child(row(
            "From",
            div()
                .id("compose-from")
                .tab_index(0)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(12.))
                .child(sender_label)
                .child(icon("down", 12., p.muted))
                .on_click(cx.listener(|me, _, _, cx| {
                    if !me.locked() {
                        me.identity_menu = !me.identity_menu;
                        cx.notify()
                    }
                })),
            p,
        ));
        if self.identity_menu {
            let mut menu = div()
                .id("compose-from-menu")
                .max_h(px(150.))
                .overflow_y_scroll()
                .p_2()
                .bg(p.raised)
                .rounded_md();
            for (idx, i) in self.identities.values().flatten().enumerate() {
                if self.draft["accountId"] != i["accountId"]
                    && (self.draft["serverId"].is_string()
                        || self.draft["replyThreadId"].is_string()
                        || !array(&self.draft, "attachments").is_empty()
                        || !self.pending_forward.is_empty())
                {
                    continue;
                }
                let i = i.clone();
                let account = self
                    .accounts
                    .iter()
                    .find(|a| a["id"] == i["accountId"])
                    .map(|a| s(a, "name"))
                    .unwrap_or("");
                menu = menu.child(
                    div()
                        .id(("choose-sender", idx))
                        .tab_index(0)
                        .cursor_pointer()
                        .py_1()
                        .px_2()
                        .rounded_sm()
                        .text_sm()
                        .hover(move |d| d.bg(p.hover))
                        .child(format!("{account} · {}  {}", s(&i, "name"), s(&i, "email")))
                        .on_click(cx.listener(move |me, _, w, cx| me.select_identity(&i, w, cx))),
                );
            }
            content = content.child(menu);
        }
        let protected_locked =
            self.draft["encryption"] == "encrypt" && self.vault["vault"] != "unlocked";
        for (i, label) in ["To", "Cc", "Bcc", "Subject"].into_iter().enumerate() {
            if protected_locked {
                break;
            }
            if (i == 1 || i == 2) && !self.show_cc {
                continue;
            }
            let mut line = strip().flex_nowrap().child(if i < 3 {
                self.recipient_field(i, locked || modal, p, cx)
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Input::new(&self.fields[i])
                            .appearance(false)
                            .disabled(locked || modal)
                            .tab_index(0)
                            .px_0()
                            .text_size(px(12.)),
                    )
                    .into_any_element()
            });
            if i == 0 && !self.show_cc {
                line = line.child(
                    div()
                        .id("compose-cc")
                        .tab_index(0)
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child("Cc / Bcc")
                        .on_click(cx.listener(|me, _, window, cx| {
                            me.show_cc = true;
                            me.fields[1].update(cx, |f, cx| f.focus(window, cx));
                            cx.notify()
                        })),
                )
            }
            let focused = self.fields[i].read(cx).focus_handle(cx).is_focused(window);
            let mut field = row(label, line, p)
                .relative()
                .when(focused, |d| d.border_color(p.accent_solid));
            if i < 3 && focused && self.suggesting == Some(i) && !locked && !modal {
                if let Some(menu) = self.suggestion_menu(i, p, cx) {
                    field = field.child(menu);
                }
            }
            content = content.child(field);
        }
        let protection = s(&self.draft, "encryption");
        if protection == "encrypt" || protection == "sign" || self.unlock_for.is_some() {
            let blocked: Vec<_> = array(&self.readiness, "recipients")
                .iter()
                .filter(|a| a["status"] != "ready")
                .map(|a| format!("{} ({})", s(a, "email"), s(a, "status")))
                .collect();
            let mut info = div()
                .px_3()
                .py_2()
                .my_2()
                .bg(p.accent_tint)
                .text_color(p.accent)
                .text_xs();
            info = info.child(if self.unlock_for.is_some() {
                "Unlock the vault to protect this message.".into()
            } else if protection == "sign" {
                "Digitally signed".into()
            } else if self.vault["vault"] != "unlocked" {
                "Unlock your encryption vault to continue.".into()
            } else if self.readiness["senderReady"] != true {
                "Encryption needs a usable sender key.".into()
            } else if !blocked.is_empty() {
                format!("Review recipient keys: {}", blocked.join(", "))
            } else {
                "Encrypted message".into()
            });
            if self.draft["earlierPlaintext"] == true {
                info = info.child(" · An earlier copy may have been saved unencrypted.")
            }
            if self.vault["vault"] == "locked" {
                let mut unlock = strip();
                if self.vault["protection"] == "password" {
                    unlock = unlock.child(div().w(px(200.)).child(Input::new(&self.password)))
                }
                info = info.child(
                    unlock.child(
                        action("unlock-vault", "Unlock vault", p)
                            .on_click(cx.listener(|me, _, w, cx| me.unlock(w, cx))),
                    ),
                );
            }
            content = content.child(info);
        }
        if !protected_locked {
            if self.preview {
                content = content.child(div().py_3().min_h(px(160.)).child(TextView::html(
                    "compose-preview",
                    self.document.preview(),
                    window,
                    cx,
                )));
            } else {
                content = content.child(
                    div()
                        .pt(px(24.))
                        .pb(px(20.))
                        .min_h(px(120.))
                        .flex_1()
                        .child(
                            Input::new(&self.fields[4])
                                .appearance(false)
                                .h_full()
                                .disabled(locked || modal)
                                .tab_index(0)
                                .p_0()
                                .text_size(px(14.)),
                        ),
                );
                if !self.document.signature.text.is_empty() {
                    content = content.child(
                        strip()
                            .py_2()
                            .child(secondary(self.document.signature.text.clone(), p))
                            .child(action("signature-remove", "Remove signature", p).on_click(
                                cx.listener(|me, _, _, cx| {
                                    if !me.locked() {
                                        me.document.original = None;
                                        me.document.signature = Section::default();
                                        me.changed(cx)
                                    }
                                }),
                            )),
                    );
                }
                if !self.document.quote.text.is_empty() {
                    content = content.child(
                        action(
                            "compose-quote",
                            if self.show_quote {
                                "Hide quoted message"
                            } else {
                                "Show quoted message"
                            },
                            p,
                        )
                        .on_click(cx.listener(|me, _, _, cx| {
                            me.show_quote = !me.show_quote;
                            cx.notify()
                        })),
                    );
                    if self.show_quote {
                        content = content.child(
                            div()
                                .p_3()
                                .text_sm()
                                .text_color(p.muted)
                                .border_l_1()
                                .border_color(p.border_strong)
                                .child(self.document.quote.text.clone()),
                        )
                    }
                }
            }
        }
        if !array(&self.draft, "attachments").is_empty() && !protected_locked {
            let mut files = strip().py_2();
            for (i, a) in array(&self.draft, "attachments").iter().enumerate() {
                let id = s(a, "id").to_owned();
                files = files.child(
                    button(
                        ("remove-attachment", i),
                        format!(
                            "{}  ·  {} KB  ×",
                            s(a, "name"),
                            a["size"].as_u64().unwrap_or(0).div_ceil(1024)
                        ),
                        p,
                    )
                    .on_click(cx.listener(move |me, _, _, cx| {
                        if !me.locked() {
                            if let Some(files) = me.draft["attachments"].as_array_mut() {
                                files.retain(|a| s(a, "id") != id)
                            }
                            me.changed(cx)
                        }
                    })),
                );
            }
            content = content.child(files);
        }
        page = page.child(content);
        if !self.error.is_empty() {
            let mut bar = strip().px_5().py_2().child(
                div()
                    .text_sm()
                    .text_color(p.danger)
                    .child(self.error.clone()),
            );
            if self.draft["errorKind"] == "conflict" {
                bar = bar.child(
                    action("keep-both", "Keep both versions", p).on_click(cx.listener(
                        |me, _, _, cx| {
                            if !me.locked() {
                                if let Some(obj) = me.draft.as_object_mut() {
                                    obj.remove("serverId");
                                    obj.remove("serverFingerprint");
                                }
                                me.changed(cx)
                            }
                        },
                    )),
                )
            }
            if !self.pending_forward.is_empty() {
                bar = bar
                    .child(
                        action("retry-forward", "Retry attachments", p)
                            .on_click(cx.listener(|me, _, _, cx| me.stage_forward(cx))),
                    )
                    .child(
                        action("omit-forward-files", "Continue without files", p).on_click(
                            cx.listener(|me, _, _, cx| {
                                if !me.picker {
                                    me.pending_forward.clear();
                                    me.changed(cx)
                                }
                            }),
                        ),
                    )
            }
            if !self.initialized || s(&self.draft, "identityId").is_empty() {
                bar = bar.child(action("retry-compose", "Retry", p).on_click(cx.listener(
                    |me, _, w, cx| me.load_identities(s(&me.draft, "accountId").into(), w, cx),
                )))
            }
            page = page.child(bar);
        }
        if let Some(limit) = self
            .accounts
            .iter()
            .find(|a| a["id"] == self.draft["accountId"])
            .map(|a| &a["limits"]["send"])
            && let Some(max) = limit["maxBytes"].as_u64()
        {
            let bytes: u64 = array(&self.draft, "attachments")
                .iter()
                .filter_map(|a| a["size"].as_u64())
                .sum();
            let content = self.document.body.text.len()
                + self.document.signature.html.len()
                + self.document.quote.html.len()
                + self.document.source.as_ref().map_or(0, String::len);
            let mut estimate =
                bytes.saturating_mul(137) / 100 + (content.saturating_mul(2) as u64) + 2000;
            if protection == "encrypt" {
                estimate = estimate.saturating_mul(137) / 100
            }
            if estimate > max {
                page=page.child(div().px_5().py_2().text_xs().text_color(p.danger).child(format!(
                    "Estimated message size {:.1} MB exceeds the account’s {:.1} MB limit. {}",estimate as f64/1e6,max as f64/1e6,s(limit,"reason"))));
            }
        }
        if self.discard_prompt {
            page = page.child(
                strip()
                    .px_5()
                    .py_3()
                    .bg(p.raised)
                    .child("Discard this draft and its attachments?")
                    .child(
                        action("compose-keep", "Keep writing", p).on_click(cx.listener(
                            |me, _, _, cx| {
                                me.discard_prompt = false;
                                cx.notify()
                            },
                        )),
                    )
                    .child(
                        action("compose-delete", "Discard draft", p)
                            .text_color(p.danger)
                            .on_click(cx.listener(|me, _, _, cx| {
                                if !me.locked() {
                                    me.discard_prompt = false;
                                    me.intent = Some(Intent::Delete);
                                    me.save(cx)
                                }
                            })),
                    ),
            );
        } else if let Some(mode) = self.downgrade.clone() {
            page =
                page.child(
                    strip()
                        .px_5()
                        .py_3()
                        .bg(p.raised)
                        .child(secondary(
                            "The draft and attachments will be saved and sent as readable mail.",
                            p,
                        ))
                        .child(action("keep-encrypting", "Keep encrypting", p).on_click(
                            cx.listener(|me, _, _, cx| {
                                me.downgrade = None;
                                cx.notify()
                            }),
                        ))
                        .child(
                            action(
                                "confirm-downgrade",
                                if mode == "sign" {
                                    "Sign only"
                                } else {
                                    "Stop encrypting"
                                },
                                p,
                            )
                            .text_color(p.danger)
                            .on_click(
                                cx.listener(move |me, _, _, cx| me.set_protection(&mode, true, cx)),
                            ),
                        ),
                );
        } else if self.link_selection.is_some() {
            page = page.child(
                strip()
                    .px_5()
                    .py_2()
                    .child(div().flex_1().child(Input::new(&self.link)))
                    .child(
                        action("apply-link", "Insert link", p)
                            .on_click(cx.listener(|me, _, w, cx| me.apply_link(w, cx))),
                    )
                    .child(action("cancel-link", "Cancel", p).on_click(cx.listener(
                        |me, _, _, cx| {
                            me.link_selection = None;
                            cx.notify()
                        },
                    ))),
            );
        } else {
            let mut toolbar = strip()
                .flex_shrink_0()
                .gap(px(5.))
                .px(px(18.))
                .py(px(7.))
                .border_t_1()
                .border_color(p.border);
            if !locked && !self.preview && self.document.source.is_none() {
                toolbar = toolbar
                    .child(
                        tool("bold", "Bold", p)
                            .on_click(cx.listener(|me, _, w, cx| me.format(Style::Bold, w, cx))),
                    )
                    .child(
                        tool("italic", "Italic", p)
                            .on_click(cx.listener(|me, _, w, cx| me.format(Style::Italic, w, cx))),
                    )
                    .child(
                        tool("bullets", "Bulleted list", p)
                            .on_click(cx.listener(|me, _, w, cx| me.bullets(w, cx))),
                    )
                    .child(
                        tool("link", "Add link", p).on_click(cx.listener(|me, _, w, cx| {
                            me.link_selection = Some(me.selection(w, cx));
                            me.link.update(cx, |f, cx| {
                                f.set_value("", w, cx);
                                f.focus(w, cx)
                            });
                            cx.notify();
                        })),
                    );
            }
            if !locked {
                toolbar = toolbar
                    .child(div().mx(px(4.)).w(px(1.)).h(px(17.)).bg(p.border_strong))
                    .child(
                        tool("attachment", "Attach files", p)
                            .on_click(cx.listener(|me, _, _, cx| me.attach(cx))),
                    );
                if self.protection_menu {
                    for (id, label) in [
                        ("none", "Standard"),
                        ("sign", "Sign"),
                        ("encrypt", "Encrypt"),
                    ] {
                        toolbar = toolbar.child(action(id, label, p).on_click(
                            cx.listener(move |me, _, _, cx| me.set_protection(id, false, cx)),
                        ));
                    }
                }
            }
            if !protected_locked
                && (self.preview
                    || self.document.source.is_some()
                    || !self.document.body.text.is_empty()
                    || !self.document.quote.text.is_empty())
            {
                let label = if self.preview {
                    if self.document.source.is_some() {
                        "Edit HTML"
                    } else {
                        "Write"
                    }
                } else {
                    "Preview"
                };
                toolbar = toolbar.child(
                    div()
                        .id("compose-preview-toggle")
                        .tab_index(0)
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(label)
                        .on_click(cx.listener(|me, _, w, cx| {
                            me.preview = !me.preview;
                            if !me.preview {
                                me.fields[4].update(cx, |f, cx| f.focus(w, cx));
                            }
                            cx.notify()
                        })),
                );
            }
            if !locked {
                let current = match protection {
                    "encrypt" => "Encrypted",
                    "sign" => "Signed",
                    _ => "Not encrypted",
                };
                toolbar = toolbar.child(div().flex_1()).child(
                    div()
                        .id("compose-protection")
                        .tab_index(0)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(29.))
                        .px(px(9.))
                        .rounded_md()
                        .hover(move |d| d.bg(p.hover))
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(icon("lock", 14., p.muted))
                        .child(current)
                        .child(icon("down", 12., p.muted))
                        .on_click(cx.listener(|me, _, _, cx| {
                            me.protection_menu = !me.protection_menu;
                            cx.notify()
                        })),
                );
            }
            page = page.child(toolbar);
        }
        let send_label = if self.intent == Some(Intent::Send) && self.draft["status"] == "uncertain"
        {
            "Checking delivery…"
        } else if self.intent == Some(Intent::Send) {
            "Sending…"
        } else if self.draft["status"] == "uncertain" {
            "Check delivery"
        } else if self.client.is_demo() {
            "Simulate send"
        } else if protection == "encrypt" {
            "Send encrypted"
        } else if protection == "sign" {
            "Send signed"
        } else {
            "Send message"
        };
        let can_send = self.connected()
            && (identities.is_some() || self.draft["status"] == "uncertain")
            && (!locked || self.draft["status"] == "uncertain")
            && !modal
            && self.intent.is_none();
        let shortcut = bindings(
            &Command {
                id: "send",
                title: "Send",
                keys: &["Mod+Enter"],
            },
            &self.settings,
        )
        .first()
        .map(|seq| {
            seq.replace(
                "Mod+",
                if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Ctrl+"
                },
            )
            .replace("Enter", "↵")
        });
        let email = sender
            .map(|i| s(i, "email"))
            .or_else(|| {
                if identities.is_none() {
                    account.map(|a| s(a, "email"))
                } else {
                    None
                }
            })
            .unwrap_or("")
            .to_owned();
        let send = div()
            .id("compose-send")
            .tab_index(0)
            .tab_stop(can_send)
            .flex()
            .items_center()
            .gap(px(7.))
            .h(px(32.))
            .px(px(12.))
            .rounded_md()
            .bg(p.accent_solid)
            .text_color(rgb(0xffffff))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .child(icon(
                if protection == "encrypt" {
                    "lock"
                } else {
                    "sent"
                },
                13.,
                rgb(0xffffff).into(),
            ))
            .child(send_label)
            .when_some(shortcut, |d, keys| {
                d.child(
                    div()
                        .ml(px(10.))
                        .text_size(px(11.))
                        .opacity(0.65)
                        .child(keys),
                )
            })
            .when(can_send, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(|me, _, _, cx| me.send(cx)))
            })
            .when(!can_send, |d| d.opacity(0.45));
        let footer = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(10.))
            .px(px(20.))
            .py(px(13.))
            .border_t_1()
            .border_color(p.border)
            .child(send)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_right()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(email),
            )
            .child(
                tool("trash", "Discard draft", p)
                    .when(locked || modal, |d| d.opacity(0.45).tab_stop(false))
                    .when(!locked && !modal, |d| {
                        d.on_click(cx.listener(|me, _, _, cx| {
                            me.discard_prompt = true;
                            cx.notify()
                        }))
                    }),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .occlude()
            .map(|layer| {
                if self.expanded {
                    layer.items_center().justify_center()
                } else {
                    layer.p(px(24.)).items_end().justify_end()
                }
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000044))
                    .on_any_mouse_down(|_, w, cx| {
                        w.prevent_default();
                        cx.stop_propagation();
                    }),
            )
            .child(page.child(footer))
    }
}
