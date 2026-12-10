use crate::{
    composer::{Composer, DraftList},
    host::{DesktopHost, HostEvent, MailtoDraft},
    reader::Reader,
    settings::Settings,
    theme,
    ui::{Client, ScreenEvent, array, button, icon, icon_button, shortcuts, string},
};
use chrono::{DateTime, Local, NaiveDate};
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputEvent, InputState};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

#[path = "ui/dialog.rs"]
mod dialog;
#[path = "ui/mailbox.rs"]
mod mailbox;
#[path = "ui/updates.rs"]
mod updates;
use dialog::Dialog;
use updates::{ReaderRefresh, Updates};

const VIEWS: &[(&str, &str, &str)] = &[
    ("inbox", "Inbox", "inbox"),
    ("starred", "Starred", "star"),
    ("sent", "Sent", "sent"),
    ("drafts", "Drafts", "drafts"),
    ("archive", "Archive", "archive"),
    ("junk", "Spam", "junk"),
    ("trash", "Trash", "trash"),
    ("all", "All mail", "all"),
];

#[derive(Default, Clone, PartialEq, Eq)]
struct Route {
    view: String,
    account: Option<String>,
    folder: Option<String>,
}

impl Route {
    fn new(view: &str, account: Option<String>, folder: Option<String>) -> Self {
        Self {
            view: view.into(),
            account,
            folder,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Reader,
    Composer,
    Settings,
    Drafts,
}
struct Screen {
    kind: Page,
    view: AnyView,
    _events: Subscription,
}
enum Row {
    Day(String),
    Mail(usize),
}

pub struct Shell {
    client: Client,
    host: DesktopHost,
    custom_frame: bool,
    smoke: bool,
    reader: Option<(Entity<Reader>, Value)>,
    reader_refresh: ReaderRefresh<EntityId>,
    submissions: usize,
    last_auth: Option<DateTime<chrono::FixedOffset>>,
    notified: std::sync::mpsc::Receiver<(String, String)>,
    notice_open: std::sync::mpsc::Sender<(String, String)>,
    incomplete: bool,
    next_index_check: Instant,
    filter_attachment: bool,
    external_mailto: Rc<RefCell<VecDeque<MailtoDraft>>>,
    focus: FocusHandle,
    bootstrap: Value,
    boot_request: u64,
    boot_error: Option<String>,
    mailboxes: HashMap<String, Vec<Value>>,
    route: Route,
    screen: Option<Screen>,
    previous: Option<Screen>,
    previous_focus: Option<FocusHandle>,
    composer: Option<Entity<Composer>>,
    settings_view: Option<Entity<Settings>>,
    close_after_save: bool,
    rows: Vec<Row>,
    conversations: Vec<Value>,
    list: ListState,
    focused: Option<usize>,
    selected: HashSet<String>,
    all_matching: bool,
    anchor: Option<usize>,
    query_id: u64,
    reload_pending: bool,
    open_id: u64,
    loading: bool,
    loading_thread: bool,
    cursor: Option<Value>,
    total: usize,
    list_warning: Option<String>,
    busy: bool,
    filters: Value,
    text: String,
    unread: bool,
    collapsed: bool,
    hidden_accounts: HashSet<String>,
    accounts_open: bool,
    compact: bool,
    dialog: Option<Dialog>,
    input: Entity<InputState>,
    dialog_choice: usize,
    dialog_focus: Option<FocusHandle>,
    dialog_scroll: ScrollHandle,
    filter_fields: Vec<(&'static str, Entity<InputState>)>,
    undo: Option<String>,
    held: Vec<Value>,
    notice: Option<String>,
    typed: Vec<Keystroke>,
    last_key: Instant,
    avatar_cache: HashMap<String, Option<Arc<Image>>>,
    draft_count: usize,
    event_pending: bool,
    host_error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(
        client: Client,
        host: DesktopHost,
        boot: Result<Value, String>,
        custom_frame: bool,
        smoke: bool,
        external_mailto: Rc<RefCell<VecDeque<MailtoDraft>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search mail and commands"));
        let input_events =
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, ev, window, cx| match ev {
                    InputEvent::Change => {
                        this.dialog_choice = 0;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => this.submit_dialog(window, cx),
                    _ => {}
                },
            );
        let active = cx.observe_window_activation(window, |v: &mut Self, w, cx| {
            if w.is_window_active() {
                v.wake(cx);
                v.refresh_reader(w, cx);
            }
        });
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            if this.bootstrap["settings"]["theme"] == "system" {
                theme::apply("system", window, cx);
                cx.notify();
            }
        });
        let list = ListState::new(0, ListAlignment::Top, px(240.));
        let entity = cx.weak_entity();
        list.set_scroll_handler(move |event, window, cx| {
            if event.visible_range.end.saturating_add(5) >= event.count {
                let entity = entity.clone();
                window.defer(cx, move |_, cx| {
                    let _ = entity.update(cx, |v, cx| v.next_page(cx));
                });
            }
        });
        let (notice_open, notified) = std::sync::mpsc::channel();
        let mut this = Self {
            notice_open,
            notified,
            client,
            host,
            custom_frame,
            smoke,
            reader: None,
            reader_refresh: Default::default(),
            submissions: 0,
            last_auth: None,
            incomplete: false,
            next_index_check: Instant::now(),
            filter_attachment: false,
            external_mailto,
            focus,
            bootstrap: Value::Null,
            boot_request: 0,
            boot_error: None,
            mailboxes: HashMap::new(),
            route: Route::new("inbox", None, None),
            screen: None,
            previous: None,
            previous_focus: None,
            composer: None,
            settings_view: None,
            close_after_save: false,
            rows: vec![],
            conversations: vec![],
            list,
            focused: None,
            selected: HashSet::new(),
            all_matching: false,
            anchor: None,
            query_id: 0,
            reload_pending: false,
            open_id: 0,
            loading: false,
            loading_thread: false,
            cursor: None,
            total: 0,
            list_warning: None,
            busy: false,
            filters: json!({}),
            text: String::new(),
            unread: false,
            collapsed: false,
            hidden_accounts: HashSet::new(),
            accounts_open: true,
            compact: true,
            dialog: None,
            input,
            dialog_choice: 0,
            dialog_focus: None,
            dialog_scroll: ScrollHandle::new(),
            filter_fields: vec![],
            undo: None,
            held: vec![],
            notice: None,
            typed: vec![],
            last_key: Instant::now(),
            avatar_cache: HashMap::new(),
            draft_count: 0,
            event_pending: false,
            host_error: None,
            _subscriptions: vec![input_events, appearance, active],
        };
        let entity = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            entity
                .update(cx, |v, cx| v.close(false, w, cx))
                .unwrap_or(true)
        });
        this.apply_boot(boot, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                if view.update_in(cx, |v, w, cx| v.tick(w, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn accounts(&self) -> &[Value] {
        array(&self.bootstrap["accounts"])
    }
    fn account(&self, id: &str) -> Option<&Value> {
        self.accounts().iter().find(|a| a["id"] == id)
    }
    fn page(&self) -> Option<Page> {
        self.screen.as_ref().map(|p| p.kind)
    }
    fn default_account(&self) -> String {
        self.route
            .account
            .as_deref()
            .or(self.bootstrap["settings"]["defaultAccountId"].as_str())
            .filter(|id| self.account(id).is_some())
            .or_else(|| self.accounts().first().and_then(|a| a["id"].as_str()))
            .unwrap_or_default()
            .into()
    }
    fn bootstrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.boot_request += 1;
        let version = self.boot_request;
        self.boot_error = None;
        self.client
            .call_in(window, cx, "bootstrap", json!([]), move |v, res, w, cx| {
                if version != v.boot_request {
                    return;
                }
                v.apply_boot(res, w, cx);
                cx.notify();
            });
        cx.notify();
    }

    fn save_preferences(&self) {
        self.client.save_preferences(json!({
            "compact": self.compact, "collapsed": self.collapsed, "accountsOpen": self.accounts_open,
            "hiddenAccounts": self.hidden_accounts, "view": self.route.view, "account": self.route.account,
            "folder": self.route.folder
        }));
    }

    fn restore_preferences(&mut self) {
        let prefs = &self.bootstrap["uiPreferences"];
        self.compact = prefs["compact"].as_bool().unwrap_or(true);
        self.collapsed = prefs["collapsed"] == true;
        self.accounts_open = prefs["accountsOpen"].as_bool().unwrap_or(true);
        self.hidden_accounts = array(&prefs["hiddenAccounts"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| self.account(id).is_some())
            .map(str::to_owned)
            .collect();
        let view = string(prefs, "view");
        let account = prefs["account"].as_str();
        let folder = prefs["folder"].as_str();
        if VIEWS.iter().any(|(id, _, _)| *id == view)
            && (folder.is_none() || (view == "all" && account.is_some()))
            && account.is_none_or(|id| self.account(id).is_some())
        {
            self.route = Route::new(view, account.map(str::to_owned), folder.map(str::to_owned));
        }
    }

    fn apply_boot(&mut self, res: Result<Value, String>, w: &mut Window, cx: &mut Context<Self>) {
        match res {
            Err(e) => self.boot_error = Some(e),
            Ok(boot) => {
                let first = self.bootstrap.is_null();
                self.bootstrap = boot;
                self.update_composer_accounts(w, cx);
                theme::apply(string(&self.bootstrap["settings"], "theme"), w, cx);
                if let Some(id) = &self.route.account
                    && self.account(id).is_none()
                {
                    self.route = Route::new("inbox", None, None);
                }
                if first {
                    self.restore_preferences();
                    self.client.call(cx, "ready", json!([]), |v, r, cx| {
                        if let Err(e) = r {
                            v.notice = Some(e);
                            cx.notify();
                        }
                    });
                    self.client
                        .call(cx, "submissions", json!([]), |v, res, cx| {
                            if let Ok(rows) = res {
                                v.submissions = array(&rows).len();
                                cx.notify();
                            }
                        });
                    self.client.call(cx, "heldSends", json!([]), |v, r, cx| {
                        if let Ok(rows) = r {
                            v.held = array(&rows).to_vec();
                            cx.notify();
                        }
                    });
                }
                self.load_folders(cx);
                self.load_draft_count(cx);
                self.reload(cx);
                if self.accounts().is_empty()
                    && self.composer.is_none()
                    && self.page() != Some(Page::Settings)
                {
                    self.settings(true, w, cx);
                } else if first && self.route.view == "drafts" {
                    self.show_drafts(w, cx);
                }
            }
        }
    }

    fn load_folders(&self, cx: &mut Context<Self>) {
        let epoch = self.boot_request;
        for account in self.accounts() {
            let id = string(account, "id").to_owned();
            self.client
                .call(cx, "mailboxes", json!([id]), move |v, r, cx| {
                    if epoch == v.boot_request
                        && let Ok(boxes) = r
                    {
                        v.mailboxes.insert(id, array(&boxes).to_vec());
                        cx.notify();
                    }
                });
        }
    }

    fn load_draft_count(&self, cx: &mut Context<Self>) {
        self.client.call(cx, "drafts", json!([]), |v, r, cx| {
            if let Ok(d) = r {
                v.draft_count = array(&d).len();
                cx.notify();
            }
        });
    }

    fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.host.drain_events() {
            Ok(events) => {
                for event in events {
                    match event {
                        HostEvent::Show => {
                            cx.activate(true);
                            w.activate_window();
                            self.wake(cx);
                        }
                        HostEvent::Mailto(d) => {
                            cx.activate(true);
                            w.activate_window();
                            self.external_mailto.borrow_mut().push_back(d);
                        }
                        HostEvent::Refresh => self.refresh(w, cx),
                        HostEvent::Quit => {
                            if self.close(true, w, cx) {
                                cx.quit();
                                return;
                            }
                        }
                    }
                }
            }
            Err(e) => {
                let msg = e.to_string();
                if self.host_error.as_ref() != Some(&msg) {
                    self.host_error = Some(msg.clone());
                    self.notice = Some(msg);
                    cx.notify();
                }
            }
        }
        if self.composer.is_none()
            && self.page() != Some(Page::Settings)
            && let Ok((account, thread)) = self.notified.try_recv()
            && self.account(&account).is_some()
        {
            cx.activate(true);
            w.activate_window();
            self.open_conversation(json!({"accountId":account,"id":thread}), None, w, cx);
        }
        if self.composer.is_none()
            && self.dialog.is_none()
            && self.page() != Some(Page::Settings)
            && !self.accounts().is_empty()
        {
            let mailto = self.external_mailto.borrow_mut().pop_front();
            if let Some(draft) = mailto {
                self.compose(draft.seed(&self.default_account()), w, cx);
            }
        }
        if self.incomplete
            && !self.loading
            && self.screen.is_none()
            && Instant::now() >= self.next_index_check
        {
            self.next_index_check = Instant::now() + Duration::from_secs(8);
            self.reload(cx);
        }
        if self.event_pending || self.bootstrap.is_null() {
            return;
        }
        self.event_pending = true;
        self.client
            .call_in(w, cx, "drainEvents", json!([]), |v, r, w, cx| {
                v.event_pending = false;
                let Ok(events) = r else { return };
                let updates = Updates::from_events(
                    array(&events),
                    v.reader.as_ref().and_then(|(_, s)| s["accountId"].as_str()),
                );
                for ev in array(&events) {
                    match string(ev, "type") {
                        "accounts" => {
                            v.bootstrap["accounts"] = ev["accounts"].clone();
                        }
                        "held" => {
                            v.held = array(&ev["held"]).to_vec();
                        }
                        "sendFinished" => {
                            v.notice = Some(
                                ev["error"]
                                    .as_str()
                                    .or_else(|| ev["result"]["message"].as_str())
                                    .unwrap_or("Send status updated.")
                                    .into(),
                            );
                        }
                        "submissions" => v.submissions = array(&ev["submissions"]).len(),
                        "unread" => {
                            v.bootstrap["unread"] = ev["count"].clone();
                            let _ = v
                                .host
                                .set_unread(ev["count"].as_u64().unwrap_or(0) as usize);
                        }
                        "notification" | "authCopy" => v.arrival(ev, cx),
                        "encryption" => {
                            let locked = ev["locked"] == true;
                            if let Some(editor) = &v.composer {
                                editor.update(cx, |c, cx| c.vault_changed(locked, w, cx));
                            }
                            if locked {
                                v.open_id += 1;
                                v.loading_thread = false;
                                v.reader = None;
                                v.previous = None;
                                v.previous_focus = None;
                                if v.page() == Some(Page::Reader) {
                                    v.screen = None;
                                    v.focus.focus(w);
                                }
                                v.all_matching = false;
                                v.selected.clear();
                                v.anchor = None;
                                v.focused = None;
                                v.query_id += 1;
                                v.loading = false;
                                v.reload_pending = false;
                                v.conversations.clear();
                                v.rows.clear();
                                v.list.reset(0);
                            }
                        }
                        "open" => {
                            if v.composer.is_none() {
                                v.open_conversation(
                                    json!({"accountId":ev["accountId"],"id":ev["threadId"]}),
                                    None,
                                    w,
                                    cx,
                                );
                            }
                        }
                        "mailto" => {
                            if let Ok(d) = crate::host::parse_mailto(string(ev, "url")) {
                                v.external_mailto.borrow_mut().push_back(d);
                            }
                        }
                        _ => {}
                    }
                }
                if updates.accounts {
                    v.update_composer_accounts(w, cx);
                    if v.reader
                        .as_ref()
                        .is_some_and(|(_, s)| v.account(string(s, "accountId")).is_none())
                    {
                        v.remove_reader(w, cx);
                    }
                    if v.route
                        .account
                        .as_deref()
                        .is_some_and(|id| v.account(id).is_none())
                    {
                        v.route = Route::new("inbox", None, None);
                        v.reset_results(cx);
                    }
                }
                if updates.drafts {
                    v.refresh_drafts(cx);
                    v.load_draft_count(cx);
                }
                if updates.reader {
                    v.refresh_reader(w, cx);
                }
                if updates.mailbox {
                    v.reload(cx);
                    v.load_folders(cx);
                }
                if !array(&events).is_empty() {
                    cx.notify();
                }
            });
    }

    fn update_composer_accounts(&self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.composer {
            editor.update(cx, |c, cx| {
                c.update_accounts(self.accounts().to_vec(), w, cx)
            });
        }
    }

    fn refresh_drafts(&self, cx: &mut Context<Self>) {
        for screen in self.screen.iter().chain(self.previous.iter()) {
            if screen.kind == Page::Drafts
                && let Ok(drafts) = screen.view.clone().downcast::<DraftList>()
            {
                drafts.update(cx, |d, cx| d.reload(cx));
            }
        }
    }

    fn remove_reader(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reader = None;
        if self.page() == Some(Page::Reader) {
            self.screen = None;
            self.focus.focus(w);
        } else if self
            .previous
            .as_ref()
            .is_some_and(|screen| screen.kind == Page::Reader)
        {
            self.previous = None;
            self.previous_focus = None;
        }
        cx.notify();
    }

    fn refresh_reader(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((reader, summary)) = &self.reader else {
            return;
        };
        let entity_id = reader.entity_id();
        if !self.reader_refresh.start(entity_id) {
            return;
        }
        let params = json!([summary["accountId"], summary["id"]]);
        self.client.call_in(w,cx,"conversation",params,move |v,reply,w,cx| {
            let Some(pending) = v.reader_refresh.finish(entity_id) else {return;};
            let foreground = v.page() == Some(Page::Reader) && w.is_window_active() && !v.loading_thread;
            let Some((reader, summary)) = &mut v.reader else { return; };
            if reader.entity_id() != entity_id { return; }
            if let Ok(Value::Array(messages)) = reply {
                if let Some(latest) = latest_message(&messages) {
                    summary["subject"] = latest["subject"].clone();
                    summary["count"] = json!(messages.len());
                    summary["unread"] = json!(messages.iter().any(|m| m["keywords"]["$seen"] != true));
                    summary["starred"] = json!(messages.iter().any(|m| m["keywords"]["$flagged"] == true));
                    if foreground && summary["unread"] == true && latest["id"] != summary["readerLastSeen"] {
                        summary["readerLastSeen"] = latest["id"].clone();
                        let target = json!({"accountId": summary["accountId"], "threadId": summary["id"]});
                        v.client.call(cx, "mutate", json!([{"action":"read","targets":[target]}]), |v,result,cx| {
                            let error = match result {
                                Err(e) => Some(e),
                                Ok(reply) => array(&reply["failures"]).first().and_then(Value::as_str).map(str::to_owned),
                            };
                            if let Some(e) = error { v.notice=Some(e);cx.notify(); }
                        });
                    }
                    reader.update(cx, |viewer, cx| viewer.update_messages(summary.clone(), messages, w,cx));
                } else {
                    v.remove_reader(w, cx);
                }
            }
            if pending {v.refresh_reader(w,cx);}
        });
    }

    fn wake(&self, cx: &mut Context<Self>) {
        if !self.bootstrap.is_null() && !self.client.is_demo() && !self.smoke {
            self.client
                .call(cx, "wakeArrivals", json!([]), |_, _, _| {});
        }
    }

    fn arrival(&mut self, event: &Value, cx: &mut Context<Self>) {
        if self.smoke || self.client.is_demo() {
            return;
        }
        let account = string(event, "accountId");
        if self.account(account).is_none() {
            return;
        }
        let Ok(at) = DateTime::parse_from_rfc3339(string(event, "receivedAt")) else {
            return;
        };
        let age = chrono::Utc::now().signed_duration_since(at);
        if age < chrono::TimeDelta::minutes(-1) || age > chrono::TimeDelta::minutes(5) {
            return;
        }
        let (title, body) = if event["type"] == "authCopy" {
            if self.bootstrap["settings"]["autoCopyAuth"] != true {
                return;
            }
            let candidate = &event["candidate"];
            let Some(value) = candidate["value"].as_str().filter(|v| !v.is_empty()) else {
                return;
            };
            if self.last_auth.is_some_and(|last| last > at)
                || !matches!(string(candidate, "type"), "code" | "link")
            {
                return;
            }
            cx.write_to_clipboard(ClipboardItem::new_string(value.to_owned()));
            if cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref()
                != Some(value)
            {
                self.notice = Some("Could not copy the verification value.".into());
                cx.notify();
                return;
            }
            self.last_auth = Some(at);
            let title = if candidate["type"] == "code" {
                "Verification code copied"
            } else {
                "Verification link copied"
            };
            (title, "")
        } else {
            (string(event, "title"), string(event, "body"))
        };
        if self.bootstrap["settings"]["notifications"] == true {
            let tx = self.notice_open.clone();
            let key = (account.to_owned(), string(event, "threadId").to_owned());
            self.client
                .show_notification(title.to_owned(), body.to_owned(), move || {
                    let _ = tx.send(key);
                });
        }
    }

    fn reader_command(&mut self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.reader_action(id, None, w, cx);
    }

    fn reader_action(
        &mut self,
        id: &str,
        folder: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, summary)) = self.reader.as_ref() else {
            return;
        };
        let index = self
            .conversations
            .iter()
            .position(|c| c["accountId"] == summary["accountId"] && c["id"] == summary["id"]);
        if matches!(id, "next" | "previous") {
            if let Some(ix) = index.and_then(|i| {
                if id == "next" {
                    i.checked_add(1)
                } else {
                    i.checked_sub(1)
                }
            }) {
                self.open_index(ix, None, w, cx);
            }
            return;
        }
        if self.busy {
            return;
        }
        let action = match id {
            "star" if summary["starred"] == true => "unstar",
            "read" | "unread" | "star" | "unstar" | "archive" | "trash" | "spam" | "notSpam"
            | "restore" | "move" => id,
            _ => return,
        }
        .to_owned();
        let leaves = match action.as_str() {
            "read" => self.unread,
            "unstar" => self.route.view == "starred",
            "unread" => true,
            "archive" => self.route.view != "archive" && self.route.view != "all",
            "trash" => self.route.view != "trash",
            "move" => self.route.folder != folder && self.route.view != "all",
            "spam" => self.route.view != "junk",
            "restore" | "notSpam" => self.route.view != "inbox",
            _ => false,
        };
        let preference = self.bootstrap["settings"]["afterArchive"]
            .as_str()
            .unwrap_or("next");
        let neighbor = if leaves && preference != "list" && action != "unread" {
            index
                .and_then(|i| {
                    let prev = i.checked_sub(1).and_then(|ix| self.conversations.get(ix));
                    let next = self.conversations.get(i + 1);
                    if preference == "previous" {
                        prev.or(next)
                    } else {
                        next.or(prev)
                    }
                })
                .cloned()
        } else {
            None
        };
        self.busy = true;
        let epoch = self.open_id;
        let target = json!({"accountId": summary["accountId"], "threadId": summary["id"]});
        let params = json!([{"action":action,"targets":[target],"mailboxId":folder}]);
        self.client
            .call_in(w, cx, "mutate", params, move |v, result, w, cx| {
                v.busy = false;
                match result {
                    Err(error) => v.notice = Some(error),
                    Ok(reply) => {
                        let errors: Vec<_> = array(&reply["failures"])
                            .iter()
                            .filter_map(Value::as_str)
                            .collect();
                        v.undo = reply["undoId"].as_str().map(str::to_owned);
                        v.notice = Some(if errors.is_empty() {
                            "Conversation updated.".into()
                        } else {
                            errors.join(" · ")
                        });
                        if errors.is_empty() && v.open_id == epoch && v.page() == Some(Page::Reader)
                        {
                            if leaves {
                                if let Some(next) = neighbor {
                                    v.open_conversation(next, None, w, cx);
                                } else {
                                    v.screen = None;
                                    v.reader = None;
                                    v.focus.focus(w);
                                }
                            } else if let Some((reader, summary)) = &mut v.reader {
                                match action.as_str() {
                                    "star" | "unstar" => {
                                        summary["starred"] = json!(action == "star")
                                    }
                                    "read" | "unread" => {
                                        summary["unread"] = json!(action == "unread")
                                    }
                                    _ => {}
                                }
                                reader.update(cx, |reader, cx| reader.update_summary(summary, cx));
                            }
                        }
                        v.reload(cx);
                        v.load_folders(cx);
                    }
                }
                cx.notify();
            });
    }

    fn close(&mut self, quit: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if !quit && self.host.tray_available() && self.bootstrap["settings"]["closeToTray"] == true
        {
            #[cfg(target_os = "macos")]
            cx.hide();
            #[cfg(not(target_os = "macos"))]
            w.minimize_window();
            return false;
        }
        if let Some(composer) = &self.composer {
            self.close_after_save = true;
            composer.update(cx, |c, cx| c.request_close(cx));
            return false;
        }
        let _ = w;
        true
    }

    fn set_screen<T: Render + EventEmitter<ScreenEvent>>(
        &mut self,
        kind: Page,
        screen: Entity<T>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialog = None;
        let sub = cx.subscribe_in(&screen, w, move |v, _, ev, w, cx| {
            if v.page() == Some(kind) {
                v.screen_event(ev, w, cx);
            }
        });
        if kind == Page::Drafts {
            self.reader = None;
        }
        self.screen = Some(Screen {
            kind,
            view: screen.into(),
            _events: sub,
        });
        cx.notify();
    }

    fn screen_event(&mut self, event: &ScreenEvent, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            ScreenEvent::MailboxCommand(command) => self.reader_command(command, w, cx),
            ScreenEvent::Back => {
                let was = self.page();
                if was == Some(Page::Reader) {
                    self.reader = None;
                }
                self.composer = None;
                self.settings_view = None;
                self.screen = self.previous.take();
                if let Some(focus) = self.previous_focus.take() {
                    focus.focus(w);
                }
                if self.close_after_save {
                    self.close_after_save = false;
                    w.remove_window();
                    return;
                }
                if was == Some(Page::Composer) {
                    self.load_draft_count(cx);
                    self.refresh_drafts(cx);
                }
                if self.page() == Some(Page::Reader) {
                    self.refresh_reader(w, cx);
                }
                if self.screen.is_none()
                    && self.route.view == "drafts"
                    && !self.accounts().is_empty()
                {
                    self.show_drafts(w, cx);
                } else if self.screen.is_none() {
                    self.focus.focus(w);
                    self.reload(cx);
                }
            }
            ScreenEvent::Refresh => {
                self.reload(cx);
                self.load_draft_count(cx);
            }
            ScreenEvent::AccountsChanged => self.bootstrap(w, cx),
            ScreenEvent::SettingsChanged(settings) => {
                self.bootstrap["settings"] = settings.clone();
                theme::apply(string(settings, "theme"), w, cx);
                if let Some((_, summary)) = &mut self.reader {
                    summary["readerSettings"] = settings.clone();
                    self.refresh_reader(w, cx);
                }
                if settings["remoteImages"] != true {
                    self.avatar_cache.clear();
                }
            }
            ScreenEvent::Compose { mode, message } => {
                let seed = if mode == "new" {
                    message.clone()
                } else if mode == "draft" {
                    json!({"mode":mode,"draft":message,"accountId":message["accountId"]})
                } else {
                    json!({"mode":mode,"message":message,"accountId":message["accountId"]})
                };
                self.compose(seed, w, cx);
            }
            ScreenEvent::Notice(message) => self.notice = Some(message.clone()),
        }
        cx.notify();
    }

    fn save_background(&mut self, w: &Window, cx: &App) {
        self.previous_focus = w.focused(cx);
        self.previous = self.screen.take();
    }

    fn settings(&mut self, onboarding: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_some()
            || self.page() == Some(Page::Settings)
            || self.bootstrap.is_null()
        {
            return;
        }
        self.open_id += 1;
        self.loading_thread = false;
        self.save_background(w, cx);
        let screen = cx.new(|cx| {
            Settings::new(
                self.client.clone(),
                self.bootstrap.clone(),
                onboarding,
                w,
                cx,
            )
        });
        self.settings_view = Some(screen.clone());
        self.set_screen(Page::Settings, screen, w, cx);
    }
    fn compose(&mut self, mut seed: Value, w: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_some() {
            return;
        }
        if self.accounts().is_empty() {
            self.settings(true, w, cx);
            return;
        }
        self.open_id += 1;
        self.loading_thread = false;
        if seed["accountId"].is_null() {
            seed["accountId"] = json!(self.default_account());
        }
        seed["settings"] = self.bootstrap["settings"].clone();
        seed["suggestions"] = json!(crate::ui::recipient_suggestions(
            self.accounts(),
            &self.conversations
        ));
        self.save_background(w, cx);
        let screen =
            cx.new(|cx| Composer::new(self.client.clone(), self.accounts().to_vec(), seed, w, cx));
        self.composer = Some(screen.clone());
        self.set_screen(Page::Composer, screen, w, cx);
    }
    fn show_drafts(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let s = cx.new(|cx| DraftList::new(self.client.clone(), self.route.account.clone(), w, cx));
        self.set_screen(Page::Drafts, s, w, cx);
    }

    fn navigate(&mut self, route: Route, w: &mut Window, cx: &mut Context<Self>) {
        if self.composer.is_some() {
            return;
        }
        self.open_id += 1;
        self.loading_thread = false;
        self.reader = None;
        self.route = route;
        self.save_preferences();
        self.dialog = None;
        self.screen = None;
        self.previous = None;
        self.previous_focus = None;
        self.text.clear();
        self.unread = false;
        self.filters = json!({});
        self.all_matching = false;
        self.selected.clear();
        self.focused = None;
        self.anchor = None;
        self.list.scroll_to(ListOffset::default());
        self.focus.focus(w);
        if self.route.view == "drafts" {
            self.query_id += 1;
            self.show_drafts(w, cx);
        } else {
            self.reset_results(cx);
        }
    }
    fn query(&self) -> Value {
        let mut q = self.filters.clone();
        q["view"] = json!(self.route.view);
        if let Some(id) = &self.route.account {
            q["accountId"] = json!(id);
        }
        if let Some(id) = &self.route.folder {
            q["mailboxId"] = json!(id);
        }
        if !self.text.is_empty() {
            q["text"] = json!(self.text);
        }
        if self.unread {
            q["unread"] = json!(true);
        }
        q
    }
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.route.view == "drafts" || self.accounts().is_empty() {
            cx.notify();
            return;
        }
        if self.loading {
            self.reload_pending = true;
            return;
        }
        self.request_page(None, cx);
    }

    fn next_page(&mut self, cx: &mut Context<Self>) {
        if !self.loading
            && let Some(cursor) = self.cursor.clone()
        {
            self.request_page(Some(cursor), cx);
        }
    }

    fn request_page(&mut self, cursor: Option<Value>, cx: &mut Context<Self>) {
        self.loading = true;
        let id = self.query_id;
        let append = cursor.is_some();
        let wanted = if append { 0 } else { self.conversations.len() };
        let query = self.query();
        let client = self.client.clone();
        cx.spawn(async move |entity, cx| {
            let mut cursor = cursor;
            let mut items = Vec::new();
            let mut seen = HashSet::new();
            let mut incomplete = false;
            let mut failed = false;
            let mut progress = serde_json::Map::new();
            let result = loop {
                let params = match &cursor {
                    None => json!([query]),
                    Some(cursor) => json!([query, cursor]),
                };
                let response = client
                    .request("query", params)
                    .await
                    .unwrap_or_else(|_| Err("The mail service stopped unexpectedly.".into()));
                if !entity
                    .read_with(cx, |v, _| v.query_id == id)
                    .unwrap_or(false)
                {
                    return;
                }
                let mut page = match response {
                    Ok(page) => page,
                    Err(error) => break Err(error),
                };
                let Value::Array(mut batch) = page["items"].take() else {
                    break Err("The mail service returned an invalid mailbox page.".into());
                };
                if let Value::Object(accounts) = page["indexing"].take() {
                    progress.extend(accounts);
                }
                let empty = batch.is_empty();
                items.append(&mut batch);
                incomplete |= !array(&page["incompleteAccounts"]).is_empty();
                failed |= !array(&page["failedAccounts"]).is_empty();
                cursor = page.get("next").filter(|c| c.is_object()).cloned();
                if let Some(next) = &cursor
                    && !seen.insert(next.to_string())
                {
                    cursor = None;
                }
                if empty || items.len() >= wanted || cursor.is_none() {
                    let total = page["total"].as_u64().unwrap_or(items.len() as u64) as usize;
                    break Ok((items, cursor, total));
                }
            };
            let _ = entity.update(cx, |v, cx| {
                v.loading = false;
                match result {
                    Err(e) => {
                        v.list_warning = Some(e);
                    }
                    Ok((items, next, total)) => {
                        v.apply_page(items, append);
                        v.cursor = next;
                        v.total = total;
                        if let Some(accounts) = v.bootstrap["accounts"].as_array_mut() {
                            for account in accounts {
                                if let Some(info) = progress.remove(string(account, "id")) {
                                    account["indexing"] = info;
                                }
                            }
                        }
                        v.incomplete = incomplete;
                        v.list_warning = if failed {
                            Some("Some accounts could not be reached. Refresh to try again.".into())
                        } else if incomplete
                            && !v.accounts().iter().any(|a| {
                                a["indexing"]["complete"] == false
                                    && v.route.account.as_ref().is_none_or(|aid| a["id"] == *aid)
                            })
                        {
                            Some("Still indexing mail. Older messages may be missing.".into())
                        } else {
                            None
                        };
                    }
                }
                if std::mem::take(&mut v.reload_pending) {
                    v.reload(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_page(&mut self, items: Vec<Value>, append: bool) {
        let mail_key = |i: usize| {
            self.conversations
                .get(i)
                .map(|m| string(m, "key").to_owned())
        };
        let focused_key = self.focused.and_then(mail_key);
        let anchor_key = self.anchor.and_then(mail_key);
        let mut offset = self.list.logical_scroll_top();
        let top = (!append && offset.item_ix > 0)
            .then(|| match self.rows.get(offset.item_ix) {
                Some(Row::Mail(i)) => mail_key(*i).map(|key| (false, key)),
                Some(Row::Day(title)) => Some((true, title.clone())),
                None => None,
            })
            .flatten();
        if !append {
            self.conversations.clear();
        }
        let mut keys: HashSet<_> = self
            .conversations
            .iter()
            .map(|c| string(c, "key").to_owned())
            .collect();
        self.conversations.extend(
            items
                .into_iter()
                .filter(|c| keys.insert(string(c, "key").to_owned())),
        );
        if self.all_matching {
            self.selected = keys;
        } else {
            self.selected.retain(|k| keys.contains(k));
        }
        let index = |key: String| self.conversations.iter().position(|m| m["key"] == key);
        self.focused = focused_key.and_then(index);
        self.anchor = anchor_key.and_then(index);
        self.rebuild_rows();
        if self.rows.is_empty() {
            return;
        }
        if let Some((header, key)) = top
            && let Some(i) = self.rows.iter().position(|row| match row {
                Row::Day(day) => header && *day == key,
                Row::Mail(i) => !header && self.conversations[*i]["key"] == key,
            })
        {
            offset.item_ix = i;
        }
        offset.item_ix = offset.item_ix.min(self.rows.len() - 1);
        self.list.scroll_to(offset);
    }
    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let mut previous = String::new();
        for (i, c) in self.conversations.iter().enumerate() {
            let date = self.date_label(string(c, "receivedAt"), true);
            if date != previous {
                self.rows.push(Row::Day(date.clone()));
                previous = date;
            }
            self.rows.push(Row::Mail(i));
        }
        self.list.reset(self.rows.len());
    }
    fn date_label(&self, at: &str, day: bool) -> String {
        let Ok(at) = DateTime::parse_from_rfc3339(at) else {
            return String::new();
        };
        let at = at.with_timezone(&Local);
        let today = if self.client.is_demo() {
            NaiveDate::from_ymd_opt(2026, 9, 25).unwrap()
        } else {
            Local::now().date_naive()
        };
        if day && at.date_naive() == today {
            return "Today".into();
        }
        if day && Some(at.date_naive()) == today.pred_opt() {
            return "Yesterday".into();
        }
        at.format(if day {
            "%A, %b %-d"
        } else if at.date_naive() == today {
            "%-I:%M %p"
        } else {
            "%b %-d"
        })
        .to_string()
    }
    fn refresh(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bootstrap.is_null() {
            self.bootstrap(w, cx);
            return;
        }
        self.client
            .call_in(w, cx, "refresh", json!([]), |v, r, w, cx| {
                if let Err(e) = r {
                    v.notice = Some(e);
                }
                v.bootstrap(w, cx);
            });
    }
    fn open_index(
        &mut self,
        index: usize,
        mode: Option<&'static str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(c) = self.conversations.get(index).cloned() {
            self.focused = Some(index);
            self.open_conversation(c, mode, w, cx);
        }
    }
    fn open_conversation(
        &mut self,
        mut summary: Value,
        mode: Option<&'static str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer.is_some() {
            return;
        }
        self.open_id += 1;
        let id = self.open_id;
        self.loading_thread = true;
        let account = summary["accountId"].clone();
        let params = json!([account, summary["id"]]);
        self.client
            .call_in(w, cx, "conversation", params, move |v, result, w, cx| {
                if id != v.open_id {
                    return;
                }
                v.loading_thread = false;
                match result {
                    Err(error) => v.notice = Some(error),
                    Ok(result) => {
                        let messages = array(&result);
                        let Some(last) = latest_message(messages) else {
                            v.notice = Some("This conversation is no longer available.".into());
                            cx.notify();
                            return;
                        };
                        if let Some(mode) = mode {
                            v.compose(
                                json!({"mode":mode,"accountId":account,"message":last}),
                                w,
                                cx,
                            );
                        } else {
                            if summary["subject"].is_null() {
                                summary["subject"] = last["subject"].clone();
                            }
                            let unread = messages.iter().any(|m| m["keywords"]["$seen"] != true);
                            if summary["unread"].as_bool().unwrap_or(unread) {
                                summary["unread"] = json!(false);
                                let target = json!({"accountId":account,"threadId":summary["id"]});
                                v.client.call(
                                    cx,
                                    "mutate",
                                    json!([{"action":"read","targets":[target]}]),
                                    |v, result, cx| {
                                        match result {
                                            Err(e) => v.notice = Some(e),
                                            Ok(reply) => {
                                                if let Some(e) = array(&reply["failures"])
                                                    .first()
                                                    .and_then(Value::as_str)
                                                {
                                                    v.notice = Some(e.to_owned());
                                                }
                                                v.reload(cx);
                                                v.load_folders(cx);
                                            }
                                        }
                                        cx.notify();
                                    },
                                );
                            }
                            if summary["starred"].is_null() {
                                summary["starred"] = json!(
                                    messages.iter().any(|m| m["keywords"]["$flagged"] == true)
                                );
                            }
                            summary["readerLastSeen"] = last["id"].clone();
                            summary["readerFolder"] = json!(v.route.view);
                            summary["readerSettings"] = v.bootstrap["settings"].clone();
                            summary["accountLabel"] = v
                                .account(account.as_str().unwrap_or(""))
                                .map(|a| a["email"].clone())
                                .unwrap_or_default();
                            let screen = cx.new(|cx| {
                                Reader::new(
                                    v.client.clone(),
                                    summary.clone(),
                                    messages.to_vec(),
                                    w,
                                    cx,
                                )
                            });
                            v.reader = Some((screen.clone(), summary));
                            v.set_screen(Page::Reader, screen, w, cx);
                        }
                    }
                }
                cx.notify();
            });
        cx.notify();
    }
}

fn latest_message(messages: &[Value]) -> Option<&Value> {
    messages.iter().max_by_key(|m| {
        (
            m["keywords"]["$draft"] != true,
            DateTime::parse_from_rfc3339(string(m, "receivedAt")).ok(),
        )
    })
}
