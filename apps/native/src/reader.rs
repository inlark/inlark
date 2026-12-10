mod actions;
mod attachments;
mod body;
mod thread;

use crate::theme::{Skin, skin};
use crate::ui::{Client, ScreenEvent, array, button, icon, shortcuts, string};
use actions::Unsubscribe;
use body::{Body, OpenMailto};
use chrono::{DateTime, Local};
use gpui::{prelude::*, *};
use gpui_component::scroll::ScrollableElement as _;
use serde_json::Value;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct ReadingPosition {
    /// Document-space position of the envelope when the expanded card is in view.
    visible_top: Cell<Option<Pixels>>,
    restore: Cell<bool>,
}

pub struct Reader {
    client: Client,
    conversation: Value,
    messages: Vec<Arc<Value>>,
    expanded: Option<usize>,
    body: Option<Entity<Body>>,
    details: bool,
    unsubscribe: Unsubscribe,
    history: bool,
    zoom: u16,
    color_choices: HashMap<String, bool>,
    list_revision: u64,
    focus: FocusHandle,
    scroll: ScrollHandle,
    position: Rc<ReadingPosition>,
    chord: Vec<Keystroke>,
    chord_started: Instant,
}

impl EventEmitter<ScreenEvent> for Reader {}

/// Settings retains this view while its signature and image preference are current.
pub(crate) fn signature_preview(
    client: Client,
    html: String,
    allow_remote: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let message = Arc::new(serde_json::json!({"html": html}));
    cx.new(|cx| {
        let mut body = Body::new(client, message, allow_remote, false, 100, window, cx);
        body.preview_only = true;
        body
    })
    .into()
}

fn address_label(addr: &Value, full: bool) -> String {
    let name = string(addr, "name");
    let email = string(addr, "email");
    if full && !name.is_empty() && !email.is_empty() && name != email {
        format!("{name} <{email}>")
    } else if !name.is_empty() {
        name.to_owned()
    } else {
        email.to_owned()
    }
}

fn addresses(message: &Value, key: &str, full: bool) -> String {
    array(&message[key])
        .iter()
        .map(|a| address_label(a, full))
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn date(message: &Value) -> String {
    let raw = string(message, "receivedAt");
    DateTime::parse_from_rfc3339(raw)
        .map(|d| {
            d.with_timezone(&Local)
                .format("%b %-d, %Y · %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| raw.into())
}

fn readable(message: &Value) -> bool {
    !matches!(
        message["security"]["state"].as_str(),
        Some("integrityFailure" | "locked" | "missingKey")
    )
}

fn security_label(security: &Value) -> Option<String> {
    let state = match security["state"].as_str()? {
        "decrypted" => "Encrypted",
        "signed" => "Signed",
        "locked" => "Encrypted · keys are locked",
        "missingKey" => "Encrypted · missing key",
        "integrityFailure" => "Message integrity check failed",
        _ => return None,
    };
    let signature = match security["signature"].as_str() {
        Some("valid") if security["confirmed"] == true => " · confirmed signature",
        Some("valid") => " · valid signature, unconfirmed key",
        Some("invalid") => " · invalid signature",
        Some("unknown") => " · unknown signature",
        _ => "",
    };
    Some(format!("{state}{signature}"))
}

fn human_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{bytes} B")
    }
}

impl Reader {
    pub fn new(
        client: Client,
        conversation: Value,
        messages: Vec<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut reader = Self {
            color_choices: HashMap::new(),
            list_revision: 0,
            client,
            conversation,
            messages: thread::ordered(messages),
            expanded: None,
            body: None,
            details: false,
            unsubscribe: Unsubscribe::Ready,
            history: false,
            zoom: 100,
            focus,
            scroll: ScrollHandle::new(),
            position: Rc::default(),
            chord: vec![],
            chord_started: Instant::now(),
        };
        if let Some(last) = reader.messages.len().checked_sub(1) {
            reader.expand(last, window, cx);
        }
        reader
    }

    pub fn update_summary(&mut self, summary: &Value, cx: &mut Context<Self>) {
        if summary["id"] != self.conversation["id"]
            || summary["accountId"] != self.conversation["accountId"]
        {
            return;
        }
        for key in ["unread", "starred"] {
            if let Some(value) = summary[key].as_bool() {
                self.conversation[key] = value.into();
            }
        }
        cx.notify();
    }

    pub fn update_messages(
        &mut self,
        mut summary: Value,
        messages: Vec<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if summary["id"] != self.conversation["id"]
            || summary["accountId"] != self.conversation["accountId"]
            || messages.iter().any(|m| {
                m["accountId"] != summary["accountId"]
                    || m["threadId"] != summary["id"]
                    || !m["id"].is_string()
            })
        {
            return;
        }
        let incoming = thread::ordered(messages);
        let next = thread::expanded_after_refresh(&self.messages, self.expanded, &incoming);
        let previous = self.expanded.and_then(|i| self.messages.get(i));
        let same_selection = previous
            .zip(next.map(|i| &incoming[i]))
            .is_some_and(|(a, b)| a["id"] == b["id"]);
        let previous_list = self.list_message().map(|i| self.messages[i].clone());
        self.remember_colors(cx);
        for key in ["readerSettings", "readerFolder", "accountLabel"] {
            if summary.get(key).is_none() {
                summary[key] = self.conversation[key].clone();
            }
        }
        if summary["subject"].is_null() {
            summary["subject"] = incoming
                .last()
                .map(|m| m["subject"].clone())
                .unwrap_or_default();
        }
        self.conversation = summary;
        self.messages = incoming;
        self.expanded = next;
        self.position.restore.set(same_selection);
        if !same_selection {
            self.details = false;
            self.position.visible_top.set(None);
        }
        let list = self.list_message().map(|i| &self.messages[i]);
        if previous_list
            .as_ref()
            .map(|m| (&m["id"], &m["unsubscribe"]))
            != list.map(|m| (&m["id"], &m["unsubscribe"]))
        {
            self.unsubscribe = Unsubscribe::Ready;
            self.list_revision += 1;
        }
        // Keep the entity (including selection, consent, textures and image jobs)
        // across arrivals and flag/recipient changes to the open message.
        let reused = same_selection
            && self.body.as_ref().zip(next).is_some_and(|(body, i)| {
                body.update(cx, |b, cx| {
                    b.refresh_message(
                        self.messages[i].clone(),
                        self.remote_images(),
                        self.colors(i),
                        cx,
                    )
                })
            });
        if !reused {
            self.rebuild_body(window, cx);
        }
        cx.notify();
    }

    fn remote_images(&self) -> bool {
        self.conversation["readerSettings"]["remoteImages"] == true
    }

    fn colors(&self, index: usize) -> bool {
        self.color_choices
            .get(string(&self.messages[index], "id"))
            .copied()
            .unwrap_or(self.conversation["readerSettings"]["messageColors"] != "light")
    }

    fn remember_colors(&mut self, cx: &App) {
        if let (Some(i), Some(body)) = (self.expanded, &self.body) {
            let value = body.read(cx).reader_colors;
            if value != self.colors(i) {
                self.color_choices
                    .insert(string(&self.messages[i], "id").into(), value);
            }
        }
    }

    fn rebuild_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.body = self
            .expanded
            .filter(|&i| readable(&self.messages[i]))
            .map(|i| {
                let body = cx.new(|cx| {
                    Body::new(
                        self.client.clone(),
                        self.messages[i].clone(),
                        self.remote_images(),
                        self.colors(i),
                        self.zoom,
                        window,
                        cx,
                    )
                });
                cx.subscribe(&body, |v, _, OpenMailto(url), cx| v.mailto(url, cx))
                    .detach();
                body
            });
    }

    fn expand(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_colors(cx);
        self.position.visible_top.set(None);
        self.position.restore.set(false);
        self.details = false;
        self.expanded = if self.expanded == Some(index) && self.messages.len() > 1 {
            None
        } else {
            Some(index)
        };
        self.rebuild_body(window, cx);
        cx.notify();
    }

    fn compose(&self, mode: &str, cx: &mut Context<Self>) {
        let Some(message) = thread::reply_target(&self.messages) else {
            return;
        };
        if readable(message) {
            cx.emit(ScreenEvent::Compose {
                mode: mode.to_string(),
                message: message.clone(),
            });
        }
    }

    fn set_zoom(&mut self, delta: i16, cx: &mut Context<Self>) {
        self.zoom = if delta == 0 {
            100
        } else {
            (self.zoom as i16 + delta).clamp(60, 200) as u16
        };
        if let Some(body) = &self.body {
            body.update(cx, |v, cx| v.set_zoom(self.zoom, cx));
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if (mods.control || mods.platform) && matches!(key.key.as_str(), "=" | "+" | "-" | "0") {
            self.set_zoom(
                match key.key.as_str() {
                    "-" => -10,
                    "0" => 0,
                    _ => 10,
                },
                cx,
            );
            cx.stop_propagation();
            return;
        }
        if !mods.control
            && !mods.platform
            && !mods.alt
            && matches!(key.key.as_str(), "pageup" | "pagedown" | "home" | "end")
        {
            let mut offset = self.scroll.offset();
            let page = self.scroll.bounds().size.height * 0.85;
            match key.key.as_str() {
                "pageup" => offset.y += page,
                "pagedown" => offset.y -= page,
                "home" => offset.y = px(0.),
                _ => {
                    self.scroll.scroll_to_bottom();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
            }
            self.scroll.set_offset(offset);
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let now = Instant::now();
        if self.chord_started.elapsed() > Duration::from_secs(1) {
            self.chord.clear();
        }
        self.chord_started = now;
        self.chord.push(key.clone());
        let settings = &self.conversation["readerSettings"];
        let mut action = shortcuts::resolve(&self.chord, settings);
        if matches!(action, shortcuts::Match::None) && self.chord.len() > 1 {
            self.chord = vec![key.clone()];
            action = shortcuts::resolve(&self.chord, settings);
        }
        match action {
            shortcuts::Match::Prefix => return,
            shortcuts::Match::Complete("back") => cx.emit(ScreenEvent::Back),
            shortcuts::Match::Complete("unsubscribe") => self.unsubscribe(window, cx),
            shortcuts::Match::Complete("authAction") => {
                if let Some(i) = self
                    .messages
                    .iter()
                    .rposition(|m| readable(m) && m["authCandidate"].is_object())
                {
                    if self.expanded != Some(i) {
                        self.expand(i, window, cx);
                    }
                    if let Some(body) = &self.body {
                        body.update(cx, |body, cx| body.run_auth_action(window, cx));
                    }
                }
            }
            shortcuts::Match::Complete(
                id @ ("archive" | "trash" | "read" | "unread" | "star" | "restore" | "previous"
                | "next" | "spam" | "notSpam"),
            ) => {
                cx.emit(ScreenEvent::MailboxCommand(id.into()));
            }
            shortcuts::Match::Complete(id @ ("reply" | "replyAll" | "forward")) => {
                self.compose(id, cx)
            }
            _ => {
                self.chord.clear();
                return;
            }
        }
        self.chord.clear();
        cx.stop_propagation();
    }

    fn header(&self, s: Skin, cx: &mut Context<Self>) -> Div {
        let action = |command: &'static str, image: &'static str, label: &'static str| {
            crate::ui::icon_button(image, label, s)
                .tab_index(0)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ScreenEvent::MailboxCommand(command.to_string()))
                }))
        };
        let folder = string(&self.conversation, "readerFolder");
        let mut actions = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                crate::ui::icon_button("back", "Back to mailbox", s)
                    .tab_index(0)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ScreenEvent::Back))),
            )
            .child(div().w(px(1.)).h(px(15.)).mx_1().bg(s.border_strong));
        if folder != "archive" && folder != "trash" && folder != "junk" {
            actions = actions.child(action("archive", "archive", "Archive conversation"));
        } else {
            actions = actions.child(action(
                if folder == "junk" {
                    "notSpam"
                } else {
                    "restore"
                },
                "inbox",
                "Restore to inbox",
            ));
        }
        if folder != "trash" {
            actions = actions.child(action("trash", "trash", "Move to trash"));
        }
        let unread = self.conversation["unread"] == true;
        let starred = self.conversation["starred"] == true;
        actions = actions
            .child(action(
                if unread { "read" } else { "unread" },
                "read",
                if unread {
                    "Mark as read"
                } else {
                    "Mark as unread"
                },
            ))
            .child(
                action(
                    "star",
                    "star",
                    if starred {
                        "Remove star"
                    } else {
                        "Star conversation"
                    },
                )
                .when(starred, |b| b.bg(s.accent_tint)),
            );
        if self.list_message().is_some() {
            actions = actions.child(self.unsubscribe_button(s, cx));
        }
        div()
            .flex()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .min_h(px(48.))
            .px_3()
            .border_b_1()
            .border_color(s.border)
            .child(actions)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(action("previous", "back", "Previous conversation"))
                    .child(action("next", "right", "Next conversation"))
                    .child(div().w(px(1.)).h(px(15.)).mx_1().bg(s.border_strong))
                    .child(
                        button("reader-zoom-out", "−", s)
                            .tab_index(0)
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new("Zoom out").build(w, cx)
                            })
                            .on_click(cx.listener(|v, _, _, cx| v.set_zoom(-10, cx))),
                    )
                    .child(
                        div()
                            .id("reader-zoom-reset")
                            .tab_index(0)
                            .cursor_pointer()
                            .w(px(52.))
                            .text_center()
                            .text_xs()
                            .text_color(s.muted)
                            .child(format!("{}%", self.zoom))
                            .on_click(cx.listener(|v, _, _, cx| v.set_zoom(0, cx))),
                    )
                    .child(
                        button("reader-zoom-in", "+", s)
                            .tab_index(0)
                            .tooltip(|w, cx| {
                                gpui_component::tooltip::Tooltip::new("Zoom in").build(w, cx)
                            })
                            .on_click(cx.listener(|v, _, _, cx| v.set_zoom(10, cx))),
                    ),
            )
    }

    fn envelope(&self, m: &Value, open: bool, s: Skin, cx: &mut Context<Self>) -> Stateful<Div> {
        let sender = addresses(m, "from", false);
        let sender = if sender.is_empty() {
            "Unknown sender".to_owned()
        } else {
            sender
        };
        let initials: String = sender
            .split_whitespace()
            .take(2)
            .filter_map(|s| s.chars().next())
            .flat_map(char::to_uppercase)
            .collect();
        let show_to = addresses(m, "to", false);
        let sub = if open {
            if show_to.is_empty() {
                "Undisclosed recipients".into()
            } else {
                format!("to {show_to}")
            }
        } else {
            string(m, "preview").into()
        };
        let id = string(m, "id").to_owned();
        let mut header = div()
            .id(SharedString::from(format!("message-{id}")))
            .tab_index(0)
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded_full()
                    .bg(s.accent_tint)
                    .text_color(s.accent)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(initials),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.strong)
                            .child(sender),
                    )
                    .child(div().truncate().text_xs().text_color(s.muted).child(sub)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(s.muted)
                    .child(date(m)),
            );
        if self.messages.len() > 1 {
            header = header.child(icon(if open { "down" } else { "right" }, 14., s.faint));
        }
        header.on_click(cx.listener(move |view, _, window, cx| {
            if view.messages.len() == 1 {
                view.details = !view.details;
                cx.notify();
            } else {
                if let Some(index) = view.messages.iter().position(|m| m["id"] == id) {
                    view.expand(index, window, cx);
                }
            }
        }))
    }

    fn track_position(&self, card: Div, cx: &Context<Self>) -> Div {
        let position = self.position.clone();
        let scroll = self.scroll.clone();
        let entity = cx.entity_id();
        card.on_children_prepainted(move |children, window, cx| {
            let (Some(first), Some(last)) = (children.first(), children.last()) else {
                return;
            };
            let viewport = scroll.bounds();
            let start = first.top() - viewport.top() - scroll.offset().y;
            if position.restore.replace(false)
                && let Some(previous) = position.visible_top.get()
                && previous != start
            {
                // Older messages can be inserted or folded above the active card.
                // Apply the layout delta to the current offset to preserve user scrolling.
                let scroll = scroll.clone();
                window.defer(cx, move |_, cx| {
                    let mut offset = scroll.offset();
                    offset.y =
                        (offset.y + previous - start).clamp(-scroll.max_offset().height, px(0.));
                    scroll.set_offset(offset);
                    cx.notify(entity);
                });
            }
            let visible = scroll.offset().y < px(0.)
                && first.top() < viewport.bottom()
                && last.bottom() > viewport.top();
            position.visible_top.set(visible.then_some(start));
        })
    }

    fn message(&self, index: usize, s: Skin, cx: &mut Context<Self>) -> Div {
        let m = &self.messages[index];
        let open = self.expanded == Some(index);
        let mut card = div()
            .flex()
            .flex_col()
            .w_full()
            .gap_4()
            .py_5()
            .border_b_1()
            .border_color(s.border)
            .child(self.envelope(m, open, s, cx));
        if !open {
            return card;
        }
        card = self.track_position(card, cx);
        let mut meta = div().flex().flex_wrap().items_center().gap_3().child(
            div()
                .id("show-message-details")
                .tab_index(0)
                .cursor_pointer()
                .text_xs()
                .text_color(s.muted)
                .hover(move |d| d.text_color(s.strong))
                .child(if self.details {
                    "Hide details"
                } else {
                    "Message details"
                })
                .on_click(cx.listener(|view, _, _, cx| {
                    view.details = !view.details;
                    cx.notify();
                })),
        );
        if let Some(security) = security_label(&m["security"]) {
            meta = meta.child(
                div()
                    .text_xs()
                    .text_color(if readable(m) && m["security"]["signature"] != "invalid" {
                        s.muted
                    } else {
                        s.danger
                    })
                    .child(security),
            );
        }
        card = card.child(meta);
        if self.details {
            let mut values = div()
                .flex()
                .flex_col()
                .gap_1()
                .rounded_md()
                .bg(s.surface)
                .border_1()
                .border_color(s.border)
                .p_3()
                .text_sm();
            for (key, label) in [
                ("from", "From"),
                ("to", "To"),
                ("cc", "Cc"),
                ("bcc", "Bcc"),
                ("replyTo", "Reply to"),
            ] {
                let value = addresses(m, key, true);
                if !value.is_empty() {
                    values = values.child(detail_line(label, value, s));
                }
            }
            values = values.child(detail_line("Received", date(m), s));
            if let Some(id) = m["messageId"]
                .as_array()
                .and_then(|ids| ids.first())
                .and_then(Value::as_str)
            {
                values = values.child(detail_line("Message ID", id.to_owned(), s));
            }
            card = card.child(values);
        }
        if !readable(m) {
            return card.child(
                div().py_3().text_color(s.muted).child(
                    m["security"]["detail"]
                        .as_str()
                        .unwrap_or("This message could not be decrypted.")
                        .to_owned(),
                ),
            );
        }
        if let Some(body) = &self.body {
            card = card.child(body.clone());
        }
        for (i, attachment) in array(&m["attachments"])
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                a["cid"].as_str().unwrap_or("").is_empty() || a["disposition"] == "attachment"
            })
        {
            let a = attachment.clone();
            let b = a.clone();
            let name = attachment["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Attachment")
                .to_owned();
            let label = format!(
                "{} · {}",
                string(attachment, "type"),
                human_bytes(attachment["size"].as_u64().unwrap_or(0))
            );
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .rounded_lg()
                    .p_3()
                    .bg(s.surface)
                    .border_1()
                    .border_color(s.border_strong)
                    .child(icon("attachment", 18., s.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(name))
                            .child(div().text_xs().text_color(s.muted).child(label)),
                    )
                    .child(
                        button(("save-attachment", i), "Save", s)
                            .tab_index(0)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.save_attachment(a.clone(), false, cx)
                            })),
                    )
                    .child(
                        button(("open-attachment", i), "Save and open", s)
                            .tab_index(0)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.save_attachment(b.clone(), true, cx)
                            })),
                    ),
            );
        }
        card
    }

    fn reply_buttons(&self, s: Skin, cx: &Context<Self>) -> Div {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .pt_2()
            .child(
                button("reader-reply", "Reply", s)
                    .tab_index(0)
                    .on_click(cx.listener(|v, _, _, cx| v.compose("reply", cx))),
            )
            .child(
                button("reader-reply-all", "Reply all", s)
                    .tab_index(0)
                    .on_click(cx.listener(|v, _, _, cx| v.compose("replyAll", cx))),
            )
            .child(
                button("reader-forward", "Forward", s)
                    .tab_index(0)
                    .on_click(cx.listener(|v, _, _, cx| v.compose("forward", cx))),
            )
    }
}

fn detail_line(label: &'static str, value: String, s: Skin) -> Div {
    div()
        .flex()
        .gap_3()
        .child(
            div()
                .w(px(78.))
                .flex_shrink_0()
                .text_color(s.muted)
                .child(label),
        )
        .child(div().min_w_0().flex_1().child(value))
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = skin(cx);
        let title = self.conversation["subject"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("(No subject)")
            .to_owned();
        let count = self.messages.len();
        let mut context = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_xs()
            .text_color(s.muted);
        if let Some(account) = self.conversation["accountLabel"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            context = context.child(account.to_owned());
            if count > 1 {
                context = context.child("·");
            }
        }
        if count > 1 {
            context = context.child(format!("{count} messages"));
        }
        let mut thread = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(910.))
            .px_6()
            .py_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pb_4()
                    .border_b_1()
                    .border_color(s.border)
                    .child(
                        div()
                            .text_size(px(25.))
                            .line_height(px(32.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(s.strong)
                            .child(title),
                    )
                    .child(context),
            );
        if count > 3 {
            thread = thread.child(
                div()
                    .id("older-messages")
                    .tab_index(0)
                    .py_3()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(s.accent)
                    .child(if self.history {
                        "Hide earlier messages".into()
                    } else {
                        format!("Show {} earlier messages", count - 2)
                    })
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.history = !v.history;
                        cx.notify();
                    })),
            );
        }
        for index in 0..count {
            if count <= 3 || self.history || index >= count - 2 || self.expanded == Some(index) {
                thread = thread.child(self.message(index, s, cx));
            }
        }
        if thread::reply_target(&self.messages).is_some_and(readable) {
            thread = thread.child(self.reply_buttons(s, cx));
        }
        if count == 0 {
            thread = thread.child(
                div()
                    .py_5()
                    .text_color(s.muted)
                    .child("No messages in this conversation."),
            );
        }
        div()
            .id("conversation-reader")
            .track_focus(&self.focus)
            .tab_group()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(s.bg)
            .text_color(s.text)
            .on_key_down(cx.listener(Self::key))
            .child(self.header(s, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .id("conversation-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(div().w_full().flex().justify_center().child(thread)),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}
