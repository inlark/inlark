use crate::{
    theme::{Skin, skin},
    ui::{Client, ScreenEvent},
};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

mod accounts;
mod certificate;
mod keys;
mod model;
mod preferences;
mod setup;

pub use accounts::account_mark;
use setup::Setup;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Accounts,
    Signatures,
    Encryption,
    Shortcuts,
    About,
    Address,
    Server,
    Folders,
    Details,
    Aliases,
    Remove,
}

const TABS: [(Page, &str); 6] = [
    (Page::General, "General"),
    (Page::Accounts, "Accounts"),
    (Page::Signatures, "Signatures"),
    (Page::Encryption, "Encryption"),
    (Page::Shortcuts, "Keyboard shortcuts"),
    (Page::About, "About"),
];

struct Field {
    initial: String,
    state: Entity<InputState>,
    _subscription: Subscription,
}

pub struct Settings {
    focus: FocusHandle,
    client: Client,
    bootstrap: Value,
    page: Page,
    onboarding: bool,
    fields: HashMap<&'static str, Field>,
    setup: Setup,
    account: Value,
    aliases: Vec<Value>,
    editing_alias: Option<usize>,
    identities: Vec<Value>,
    identity: usize,
    signature_html: bool,
    signature_preview: Option<AnyView>,
    preview_revision: u64,
    initial_html: bool,
    keys: Value,
    key_confirmation: Option<&'static str>,
    busy: Option<&'static str>,
    error: String,
    notice: String,
    icon: Arc<Image>,
    contact_keys: Vec<Value>,
    confirm_contact: Option<usize>,
    transfer_code: Option<String>,
    startup: Value,
    loading_startup: bool,
    shortcut: Option<&'static str>,
}

impl EventEmitter<ScreenEvent> for Settings {}

fn string(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn stack() -> Div {
    div().flex().flex_col().gap_3().w_full().min_w_0()
}
fn row() -> Div {
    div().flex().items_center().flex_wrap().gap_2()
}
fn heading(label: impl Into<SharedString>, s: Skin) -> Div {
    div()
        .text_size(px(23.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(s.strong)
        .child(label.into())
}
fn help(label: impl Into<SharedString>, s: Skin) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(s.muted)
        .child(label.into())
}
fn section(label: impl Into<SharedString>, s: Skin) -> Div {
    stack()
        .mt_3()
        .pt_4()
        .border_t_1()
        .border_color(s.border)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(s.strong)
                .child(label.into()),
        )
}
fn act(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &Context<Settings>,
    run: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
) -> Button {
    Button::new(id.into())
        .label(label)
        .small()
        .on_click(cx.listener(move |view, _, window, cx| {
            if view.busy.is_none() {
                run(view, window, cx);
            }
        }))
}

impl Settings {
    pub fn new(
        client: Client,
        bootstrap: Value,
        onboarding: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut this = Self {
            focus,
            client,
            bootstrap,
            onboarding,
            page: Page::General,
            fields: HashMap::new(),
            setup: Setup::default(),
            account: Value::Null,
            aliases: vec![],
            editing_alias: None,
            identities: vec![],
            identity: 0,
            signature_html: false,
            signature_preview: None,
            preview_revision: 0,
            initial_html: false,
            keys: Value::Null,
            key_confirmation: None,
            busy: None,
            error: String::new(),
            notice: String::new(),
            shortcut: None,
            contact_keys: vec![],
            confirm_contact: None,
            transfer_code: None,
            startup: Value::Null,
            loading_startup: false,
            icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../desktop/resources/icon.png").to_vec(),
            )),
        };
        if onboarding {
            this.start_setup(window, cx);
        } else {
            this.startup_load(window, cx);
        }
        this
    }

    fn set_page(&mut self, page: Page) {
        self.page = page;
        self.signature_preview = None;
        self.preview_revision += 1;
        self.fields.clear();
        self.key_confirmation = None;
        self.transfer_code = None;
        self.contact_keys.clear();
        self.confirm_contact = None;
        self.error.clear();
        self.notice.clear();
    }

    fn field(
        &mut self,
        id: &'static str,
        placeholder: &'static str,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| {
            let input = InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(initial.to_owned());
            match id {
                "password" | "smtp_password" | "vault_password" | "key_password"
                | "backup_confirm" | "transfer_code" => input.masked(true),
                "signature" => input.multi_line(true).rows(5),
                _ => input,
            }
        });
        let subscription =
            cx.subscribe_in(
                &state,
                window,
                move |view, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } if view.busy.is_none() => match (view.page, id) {
                        (Page::Address, "email") => view.discover(window, cx),
                        (Page::Server, "password" | "smtp_password") => {
                            view.check_connection(window, cx)
                        }
                        (Page::Encryption, "vault_password") => view.unlock(window, cx),
                        _ => {}
                    },
                    InputEvent::Change => {
                        if id == "signature" && view.page == Page::Signatures {
                            view.refresh_signature_preview(window, cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            );
        self.fields.insert(
            id,
            Field {
                state,
                initial: initial.to_owned(),
                _subscription: subscription,
            },
        );
    }

    fn value(&self, id: &str, cx: &App) -> String {
        self.fields
            .get(id)
            .map(|f| f.state.read(cx).value().to_string())
            .unwrap_or_default()
    }

    fn input(&self, id: &str, label: &str, s: Skin) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w(px(95.))
            .when(
                matches!(
                    id,
                    "password"
                        | "smtp_password"
                        | "vault_password"
                        | "key_password"
                        | "backup_confirm"
                        | "transfer_code"
                ),
                |d| {
                    d.capture_action(|_: &gpui_component::input::Copy, _, cx| cx.stop_propagation())
                        .capture_action(|_: &gpui_component::input::Cut, _, cx| {
                            cx.stop_propagation()
                        })
                },
            )
            .child(div().text_xs().text_color(s.text).child(label.to_owned()))
            .children(
                self.fields
                    .get(id)
                    .map(|f| Input::new(&f.state).disabled(self.busy.is_some())),
            )
    }

    fn focus(&self, id: &str, window: &mut Window, cx: &mut App) {
        if let Some(f) = self.fields.get(id) {
            f.state.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    fn rpc(
        &mut self,
        activity: &'static str,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Value, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(activity);
        self.error.clear();
        self.notice.clear();
        cx.notify();
        self.client.call_in(
            window,
            cx,
            method,
            params,
            move |view, result, window, cx| {
                view.busy = None;
                match result {
                    Ok(data) => done(view, data, window, cx),
                    Err(message) => {
                        if method == "finishMicrosoftSignIn" {
                            view.setup.clear_waiting();
                        }
                        view.error = message;
                    }
                }
                if !view.error.is_empty() {
                    let sensitive = [
                        "password",
                        "smtp_password",
                        "vault_password",
                        "key_password",
                        "backup_confirm",
                        "transfer_code",
                    ];
                    if sensitive
                        .iter()
                        .filter_map(|id| view.fields.get(id))
                        .any(|field| {
                            let value = field.state.read(cx).value();
                            !value.is_empty() && view.error.contains(value.as_str())
                        })
                    {
                        view.error = "The request failed. Check the details and try again.".into();
                    }
                }
                cx.notify();
            },
        );
    }

    fn save(&mut self, next: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.rpc(
            "Saving…",
            "settings",
            json!([next]),
            window,
            cx,
            |view, saved, _, cx| {
                if !saved.is_object() {
                    view.error = "The service did not return the saved settings.".into();
                    return;
                }
                if matches!(view.page, Page::Signatures | Page::Shortcuts) {
                    for field in view.fields.values_mut() {
                        field.initial = field.state.read(cx).value().to_string();
                    }
                    view.initial_html = view.signature_html;
                }
                view.bootstrap["settings"] = saved.clone();
                cx.emit(ScreenEvent::SettingsChanged(saved));
                view.notice = "Settings saved.".into();
            },
        );
    }

    pub fn request_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_none() {
            self.leave(w, cx, |v, w, c| {
                if v.onboarding {
                    v.start_setup(w, c);
                } else {
                    c.emit(ScreenEvent::Back);
                }
            });
        }
    }

    fn leave(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        destination: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let form = matches!(
            self.page,
            Page::Details
                | Page::Aliases
                | Page::Signatures
                | Page::Folders
                | Page::Server
                | Page::Shortcuts
        );
        let dirty = form
            && (self
                .fields
                .values()
                .any(|f| f.state.read(cx).value().as_str() != f.initial)
                || self.page == Page::Signatures && self.signature_html != self.initial_html);
        if !dirty {
            destination(self, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Discard your changes?",
            Some("Your edits on this page have not been saved."),
            &[
                PromptButton::cancel("Keep editing"),
                PromptButton::new("Discard changes"),
            ],
            cx,
        );
        self.busy = Some("Waiting for your choice…");
        cx.notify();
        cx.spawn_in(window, async move |view, c| {
            let discard = answer.await == Ok(1);
            let _ = view.update_in(c, |v, w, c| {
                v.busy = None;
                if discard {
                    destination(v, w, c);
                }
                c.notify();
            });
        })
        .detach();
    }

    fn navigate(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.set_page(page);
        self.setup = Setup::default();
        self.shortcut = None;
        if page == Page::General && self.startup.is_null() {
            self.startup_load(window, cx);
        }
        if page == Page::Encryption {
            self.keys = Value::Null;
            self.identities.clear();
            self.key_fields(window, cx);
            self.load_keys(window, cx);
        }
        if page == Page::Signatures {
            self.select_account(0, window, cx);
        }
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Server && !self.setup.certificates.is_empty() {
            self.setup.certificates.clear();
            self.error.clear();
            cx.notify();
            return;
        }
        self.leave(window, cx, |v, w, c| v.leave_page(w, c));
    }

    fn leave_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page {
            Page::Address if !self.setup.welcome => self.navigate(Page::Accounts, window, cx),
            Page::Server | Page::Folders if self.setup.welcome => self.start_setup(window, cx),
            Page::Details | Page::Remove | Page::Aliases | Page::Server | Page::Folders => {
                self.navigate(Page::Accounts, window, cx)
            }
            _ if self.onboarding => self.start_setup(window, cx),
            _ => cx.emit(ScreenEvent::Back),
        }
    }

    fn feedback(&self, s: Skin) -> Div {
        let (message, color) = if let Some(busy) = self.busy {
            (busy, s.muted)
        } else if !self.error.is_empty() {
            (self.error.as_str(), s.danger)
        } else {
            (self.notice.as_str(), s.text)
        };
        div().when(!message.is_empty(), |d| {
            d.mt_2()
                .px_3()
                .py_2()
                .bg(s.raised)
                .rounded_md()
                .text_sm()
                .text_color(color)
                .child(message.to_owned())
        })
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = skin(cx);
        let setup = matches!(self.page, Page::Address | Page::Server | Page::Folders);
        let welcome = self.setup.welcome && setup;
        let content = match self.page {
            Page::Address | Page::Server => self.render_setup(s, cx),
            Page::Folders => self.render_folders(s, cx),
            Page::General => self.general(s, cx),
            Page::Accounts => self.accounts(s, cx),
            Page::Details | Page::Aliases | Page::Remove => self.account_editor(s, cx),
            Page::Signatures => self.signatures(s, cx),
            Page::Encryption => self.encryption(s, cx),
            Page::Shortcuts => self.shortcuts(s, cx),
            Page::About => self.about(s, cx),
        };
        let active_tab =
            if setup || matches!(self.page, Page::Details | Page::Aliases | Page::Remove) {
                Page::Accounts
            } else {
                self.page
            };
        let rail = div()
            .flex()
            .flex_col()
            .gap_1()
            .w(px(182.))
            .flex_shrink_0()
            .p_3()
            .bg(s.sidebar)
            .border_r_1()
            .border_color(s.border)
            .child(
                div()
                    .px_2()
                    .pt_3()
                    .pb_4()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            )
            .children(TABS.into_iter().map(|(tab, label)| {
                act(label, label, cx, move |v, w, c| {
                    v.leave(w, c, move |v, w, c| v.navigate(tab, w, c))
                })
                .ghost()
                .selected(tab == active_tab)
                .disabled(self.busy.is_some())
                .w_full()
                .justify_start()
            }))
            .child(div().flex_1())
            .child(
                act(
                    "close-settings",
                    if self.onboarding {
                        "Back to setup"
                    } else {
                        "Back to mail"
                    },
                    cx,
                    Self::request_close,
                )
                .ghost()
                .disabled(self.busy.is_some()),
            );
        let body = stack()
            .max_w(px(if welcome { 480. } else { 760. }))
            .py(px(if welcome && self.page == Page::Address {
                68.
            } else {
                30.
            }))
            .px_5()
            .child(content);
        let scroll = div()
            .id(SharedString::from(format!(
                "settings-page-{}-{}",
                self.page as u8,
                !self.setup.certificates.is_empty()
            )))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(div().flex().justify_center().w_full().child(body));
        div()
            .size_full()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|v, event: &KeyDownEvent, w, c| {
                if event.keystroke.key == "escape" && v.busy.is_none() {
                    c.stop_propagation();
                    if v.key_confirmation.is_some() {
                        v.key_confirmation = None;
                        v.key_fields(w, c);
                        c.notify();
                    } else if v.page != Page::Address || !v.setup.welcome {
                        v.back(w, c);
                    }
                }
            }))
            .flex()
            .bg(s.bg)
            .text_color(s.text)
            .when(!welcome, |d| d.child(rail))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(scroll)
                    .when(
                        self.busy.is_some() || !self.error.is_empty() || !self.notice.is_empty(),
                        |d| d.child(div().flex_shrink_0().px_4().pb_2().child(self.feedback(s))),
                    )
                    .when(welcome && self.page == Page::Address, |d| {
                        d.child(
                            row()
                                .justify_between()
                                .px_4()
                                .py_3()
                                .child(self.theme_choices(cx))
                                .child(
                                    act("welcome-settings", "Settings", cx, |v, w, c| {
                                        v.navigate(Page::General, w, c)
                                    })
                                    .ghost()
                                    .disabled(self.busy.is_some()),
                                ),
                        )
                    }),
            )
    }
}
