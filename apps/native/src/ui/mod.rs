mod assets;
mod client;
mod demo;
pub mod shortcuts;
mod suggestions;
pub(crate) use suggestions::recipient_suggestions;

use crate::theme::Skin;
pub use assets::Assets;
pub use client::Client;
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Clone)]
pub enum ScreenEvent {
    Back,
    MailboxCommand(String),
    Refresh,
    AccountsChanged,
    SettingsChanged(Value),
    Compose { mode: String, message: Value },
    Notice(String),
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, s: Skin) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .focus(move |d| d.bg(s.active))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .h(px(30.))
        .px_3()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(s.border_strong)
        .bg(s.surface)
        .text_color(s.text)
        .text_size(px(13.))
        .cursor_pointer()
        .hover(move |el| el.bg(s.hover))
        .child(label.into())
}

pub fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(format!("inlark/{name}"))
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

pub fn icon_button(name: &'static str, label: &'static str, s: Skin) -> Stateful<Div> {
    div()
        .id(label)
        .tab_index(0)
        .focus(move |d| d.bg(s.active))
        .size(px(30.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover(move |it| it.bg(s.hover))
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(label).build(window, cx))
        .child(icon(name, 16., s.muted))
}

pub fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
