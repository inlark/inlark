use super::{Reader, readable};
use crate::{
    theme::Skin,
    ui::{ScreenEvent, button, string},
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unsubscribe {
    Ready,
    Pending,
    Done,
}

impl Reader {
    pub(super) fn mailto(&self, url: &str, cx: &mut Context<Self>) {
        match crate::host::parse_mailto(url) {
            Ok(draft) => cx.emit(ScreenEvent::Compose {
                mode: "new".into(),
                message: draft.seed(string(&self.conversation, "accountId")),
            }),
            Err(_) => cx.emit(ScreenEvent::Notice("Invalid email link.".into())),
        }
    }

    pub(super) fn list_message(&self) -> Option<usize> {
        self.messages
            .iter()
            .rposition(|m| readable(m) && m["unsubscribe"]["url"].is_string())
    }

    pub(super) fn unsubscribe_button(&self, s: Skin, cx: &Context<Self>) -> Stateful<Div> {
        let text = match self.unsubscribe {
            Unsubscribe::Ready => "Unsubscribe",
            Unsubscribe::Pending => "Unsubscribing…",
            Unsubscribe::Done => "Unsubscribed",
        };
        button("reader-unsubscribe", text, s).when(self.unsubscribe == Unsubscribe::Ready, |b| {
            b.tab_index(0)
                .on_click(cx.listener(|v, _, w, cx| v.unsubscribe(w, cx)))
        })
    }

    pub(super) fn unsubscribe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.list_message() else {
            return;
        };
        let m = &self.messages[index];
        let Some(url) = m["unsubscribe"]["url"]
            .as_str()
            .and_then(inlark_mail_render::safe_link)
        else {
            cx.emit(ScreenEvent::Notice("Invalid unsubscribe link.".into()));
            return;
        };
        if self.unsubscribe != Unsubscribe::Ready {
            return;
        }
        self.unsubscribe = Unsubscribe::Pending;
        cx.notify();
        let params = json!([m["accountId"], m["id"]]);
        let revision = self.list_revision;
        let choice = window.prompt(
            PromptLevel::Info,
            "Unsubscribe from this mailing list?",
            Some(&url),
            &["Cancel", "Unsubscribe"],
            cx,
        );
        cx.spawn(async move |entity, cx| {
            let confirmed = choice.await == Ok(1);
            let _ = entity.update(cx, |view, cx| {
                if view.list_revision != revision {
                    return;
                }
                if !confirmed {
                    view.unsubscribe = Unsubscribe::Ready;
                    cx.notify();
                    return;
                }
                view.client
                    .call(cx, "unsubscribe", params, move |view, response, cx| {
                        if view.list_revision == revision {
                            view.finish_unsubscribe(response, cx);
                        }
                    });
            });
        })
        .detach();
    }
    fn finish_unsubscribe(&mut self, response: Result<Value, String>, cx: &mut Context<Self>) {
        self.unsubscribe = Unsubscribe::Ready;
        cx.notify();
        let info = match response {
            Ok(info) => info,
            Err(e) => {
                cx.emit(ScreenEvent::Notice(e));
                return;
            }
        };
        let url = info["url"].as_str().and_then(inlark_mail_render::safe_link);
        match (info["kind"].as_str(), url) {
            (Some("done"), _) => {
                self.unsubscribe = Unsubscribe::Done;
                cx.emit(ScreenEvent::Notice(
                    "Unsubscribed from the mailing list.".into(),
                ));
            }
            (Some("mailto"), Some(url)) if url.starts_with("mailto:") => self.mailto(&url, cx),
            (Some("browser"), Some(url))
                if url.starts_with("http://") || url.starts_with("https://") =>
            {
                self.client
                    .call(cx, "openExternal", json!([url]), |_, result, cx| {
                        let notice = result
                            .err()
                            .unwrap_or_else(|| "Finish unsubscribing in your browser.".into());
                        cx.emit(ScreenEvent::Notice(notice));
                    });
            }
            _ => cx.emit(ScreenEvent::Notice("Invalid unsubscribe link.".into())),
        }
    }
}
