use super::{
    Composer, FIELDS,
    document::{addresses, array, parse_addresses, s, valid_email},
};
use crate::{theme::Skin, ui::icon};
use gpui::{prelude::*, *};
use gpui_component::{input::Input, tooltip::Tooltip};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Recipients {
    pub chips: Vec<Value>,
    pub text: String,
}

impl Recipients {
    pub fn resume(saved: &[Value]) -> Self {
        Self {
            chips: saved.to_vec(),
            text: String::new(),
        }
    }

    fn merged(&self, additions: impl IntoIterator<Item = Value>) -> Vec<Value> {
        let mut next = self.chips.clone();
        for address in additions {
            if !next
                .iter()
                .any(|a| s(a, "email").eq_ignore_ascii_case(s(&address, "email")))
            {
                next.push(address);
            }
        }
        next
    }

    fn snapshot(&self) -> Vec<Value> {
        self.merged(parse_addresses(&self.text))
    }

    fn commit(&mut self, suggestion: Option<Value>) {
        self.chips = match suggestion {
            Some(address) => self.merged([address]),
            None => self.snapshot(),
        };
        self.text.clear();
    }

    fn matches(&self, suggestions: &[Value]) -> Vec<Value> {
        let query = self.text.trim().to_lowercase();
        if query.is_empty() {
            return vec![];
        }
        suggestions
            .iter()
            .filter(|a| {
                let name = s(a, "name").to_lowercase();
                let email = s(a, "email").to_lowercase();
                !self
                    .chips
                    .iter()
                    .any(|c| s(c, "email").eq_ignore_ascii_case(&email))
                    && (name.split_whitespace().any(|part| part.starts_with(&query))
                        || email.starts_with(&query)
                        || (query.chars().count() > 2
                            && (name.contains(&query) || email.contains(&query))))
            })
            .take(6)
            .cloned()
            .collect()
    }
}

impl Composer {
    pub(super) fn reset_recipient(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.recipients[i] = Recipients::resume(array(&self.draft, FIELDS[i]));
        self.sync_recipient_input(i, w, cx);
    }

    fn sync_recipient_input(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.fields[i].update(cx, |f, cx| {
            f.set_placeholder(
                if i == 0 && self.recipients[i].chips.is_empty() {
                    "Name or email address"
                } else {
                    ""
                },
                w,
                cx,
            );
            f.set_value(self.recipients[i].text.clone(), w, cx);
        });
    }

    pub(super) fn recipient_changed(&mut self, i: usize, cx: &mut Context<Self>) {
        let next = json!(self.recipients[i].snapshot());
        if self.draft[FIELDS[i]] != next {
            self.draft[FIELDS[i]] = next;
            self.readiness_key = Value::Null;
            self.readiness = Value::Null;
            self.changed(cx);
        }
        cx.notify();
    }

    fn finish_recipient(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.suggesting == Some(i) {
            self.suggesting = None;
        }
        self.sync_recipient_input(i, w, cx);
        self.recipient_changed(i, cx);
    }

    pub(super) fn commit_recipient(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.recipients[i].text.is_empty() {
            return;
        }
        self.recipients[i].commit(None);
        self.finish_recipient(i, w, cx);
    }

    fn choose_recipient(
        &mut self,
        i: usize,
        address: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recipients[i].commit(Some(address));
        self.finish_recipient(i, w, cx);
        self.fields[i].update(cx, |f, cx| f.focus(w, cx));
    }

    pub(super) fn recipient_key(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(i) = (0..3).find(|i| self.fields[*i].read(cx).focus_handle(cx).is_focused(w))
        else {
            return false;
        };
        if key.modifiers.secondary() && key.key == "v" && !key.modifiers.alt {
            // Single-line inputs strip newlines. Preserve their meaning in a pasted address list.
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                && text.contains([',', ';', '\n'])
            {
                self.recipients[i].text = self.fields[i].update(cx, |f, cx| {
                    f.replace_text_in_range(None, &text.replace('\n', ","), w, cx);
                    f.value().to_string()
                });
                self.commit_recipient(i, w, cx);
                return true;
            }
        }
        if key.modifiers.secondary()
            || key.modifiers.alt
            || key.modifiers.platform
            || key.modifiers.control
        {
            return false;
        }
        let matches = if self.suggesting == Some(i) {
            self.recipients[i].matches(array(&self.seed, "suggestions"))
        } else {
            vec![]
        };
        let count = matches.len();
        let active = self.suggestion_index.min(count.saturating_sub(1));
        match key.key.as_str() {
            "up" | "down" if count > 0 => {
                self.suggestion_index = if key.key == "up" {
                    (active + count - 1) % count
                } else {
                    (active + 1) % count
                };
                cx.notify();
            }
            "enter" | "tab" if count > 0 => {
                self.choose_recipient(i, matches[active].clone(), w, cx)
            }
            "escape" if count > 0 => {
                self.suggesting = None;
                cx.notify();
            }
            "enter" | "," | ";" if !self.recipients[i].text.trim().is_empty() => {
                self.commit_recipient(i, w, cx)
            }
            "backspace"
                if self.recipients[i].text.is_empty() && !self.recipients[i].chips.is_empty() =>
            {
                let last = self.recipients[i].chips.pop().unwrap();
                self.recipients[i].text = addresses(&[last]);
                self.finish_recipient(i, w, cx);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn recipient_field(
        &self,
        i: usize,
        disabled: bool,
        p: Skin,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let mut chips = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .py(px(4.));
        for (index, address) in self.recipients[i].chips.iter().enumerate() {
            let email = s(address, "email");
            let name = s(address, "name");
            let invalid = !valid_email(email);
            let tooltip = if invalid {
                format!("{email} is not a valid address")
            } else {
                email.to_owned()
            };
            let mut chip = div()
                .id(("recipient-chip", index))
                .flex()
                .items_center()
                .gap(px(3.))
                .h(px(24.))
                .max_w(px(260.))
                .pl(px(8.))
                .pr(px(4.))
                .bg(p.hover)
                .border_1()
                .border_color(if invalid { p.danger } else { p.border_strong })
                .rounded_full()
                .text_size(px(12.))
                .text_color(if invalid { p.danger } else { p.text })
                .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx))
                .child(div().truncate().child(if name.is_empty() {
                    email.to_owned()
                } else {
                    name.to_owned()
                }));
            if !disabled {
                chip = chip
                    .on_click(cx.listener(move |me, event: &ClickEvent, w, cx| {
                        if event.click_count() == 2 && index < me.recipients[i].chips.len() {
                            me.recipients[i].commit(None);
                            let address = me.recipients[i].chips.remove(index);
                            me.recipients[i].text = addresses(&[address]);
                            me.finish_recipient(i, w, cx);
                            me.fields[i].update(cx, |f, cx| f.focus(w, cx));
                        }
                    }))
                    .child(
                        div()
                            .id(("remove-recipient", index))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded_full()
                            .hover(move |d| d.bg(p.active))
                            .child(icon("close", 11., p.muted))
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                            .on_click(cx.listener(move |me, _, w, cx| {
                                cx.stop_propagation();
                                if index < me.recipients[i].chips.len() {
                                    me.recipients[i].chips.remove(index);
                                    me.finish_recipient(i, w, cx);
                                    me.fields[i].update(cx, |f, cx| f.focus(w, cx));
                                }
                            })),
                    );
            }
            chips = chips.child(chip);
        }
        div().id(FIELDS[i]).flex_1().min_w_0().child(
            chips.child(
                div().flex_1().min_w(px(120.)).child(
                    Input::new(&self.fields[i])
                        .appearance(false)
                        .disabled(disabled)
                        .tab_index(0)
                        .px_0()
                        .text_size(px(12.)),
                ),
            ),
        )
    }

    pub(super) fn suggestion_menu(
        &self,
        i: usize,
        p: Skin,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let matches = self.recipients[i].matches(array(&self.seed, "suggestions"));
        if matches.is_empty() {
            return None;
        }
        let mut menu = div()
            .id("recipient-suggestions")
            .occlude()
            .absolute()
            .top(relative(1.))
            .left(px(43.))
            .mt(px(4.))
            .w(px(360.))
            .max_w(relative(0.86))
            .p(px(4.))
            .bg(p.raised)
            .border_1()
            .border_color(p.border_strong)
            .rounded_lg()
            .shadow_lg();
        for (index, address) in matches.into_iter().enumerate() {
            let name = s(&address, "name").to_owned();
            let email = s(&address, "email").to_owned();
            let label = if name.is_empty() {
                email.clone()
            } else {
                name.clone()
            };
            menu = menu.child(
                div()
                    .id(("recipient-match", index))
                    .flex()
                    .gap(px(10.))
                    .items_center()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded_sm()
                    .cursor_pointer()
                    .when(self.suggestion_index == index, |d| d.bg(p.hover))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_mouse_move(cx.listener(move |me, _, _, cx| {
                        if me.suggestion_index != index {
                            me.suggestion_index = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |me, _, w, cx| {
                        me.choose_recipient(i, address.clone(), w, cx)
                    }))
                    .child(
                        div()
                            .size(px(24.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.accent)
                            .bg(p.accent_tint)
                            .child(
                                label
                                    .chars()
                                    .next()
                                    .unwrap_or('?')
                                    .to_uppercase()
                                    .to_string(),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(div().truncate().text_size(px(12.)).child(label))
                            .when(!name.is_empty(), |d| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(p.muted)
                                        .child(email),
                                )
                            }),
                    ),
            );
        }
        Some(deferred(menu).with_priority(1))
    }
}

#[cfg(test)]
mod tests {
    use super::Recipients;
    use serde_json::json;
    #[test]
    fn commits_lists_and_preserves_uncommitted_text_and_names_on_save() {
        let mut r = Recipients::default();
        r.text = "\"Family, Test\" <test@example.org>;test@EXAMPLE.org\nother@example.org".into();
        let saved = r.snapshot();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0]["name"], "Family, Test");
        r.commit(None);
        assert!(r.text.is_empty());
        assert_eq!(Recipients::resume(&saved).snapshot(), r.chips);
        r.text = "unfinished".into();
        assert_eq!(r.snapshot()[2]["email"], "unfinished");
    }
    #[test]
    fn suggestions_keep_mailbox_rank_and_skip_already_committed_addresses() {
        let suggestions = vec![
            json!({"name":"Sal Lee","email":"a@example.org"}),
            json!({"name":"Tess Lee","email":"b@example.org"}),
            json!({"name":"Lee","email":"c@example.org"}),
        ];
        let mut r = Recipients::resume(&suggestions[1..2]);
        r.text = "le".into();
        assert_eq!(
            r.matches(&suggestions),
            vec![suggestions[0].clone(), suggestions[2].clone()]
        );
        r.commit(Some(suggestions[0].clone()));
        assert_eq!(r.chips.len(), 2);
        assert!(r.text.is_empty());
    }
}
