mod file;

use super::Reader;
use crate::ui::{ScreenEvent, string};
use file::{store, suggested_name};
use gpui::prelude::*;
use serde_json::{Value, json};
use std::path::PathBuf;

impl Reader {
    pub(super) fn save_attachment(
        &mut self,
        attachment: Value,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let account = self.conversation["accountId"].clone();
        let name = suggested_name(string(&attachment, "name"));
        let dialog = cx.prompt_for_new_path(
            &std::env::home_dir().unwrap_or_else(|| PathBuf::from(".")),
            Some(&name),
        );
        cx.spawn(async move |entity, cx| {
            let path = match dialog.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = entity.update(cx, |_, cx| {
                        cx.emit(ScreenEvent::Notice(
                            "Could not open the save dialog.".into(),
                        ))
                    });
                    return;
                }
            };
            let _ = entity.update(cx, |view, cx| {
                view.client.call(
                    cx,
                    "attachment",
                    json!([account, attachment, open]),
                    move |_, result, cx| {
                        let data = match result {
                            Ok(data) => data,
                            Err(err) => {
                                cx.emit(ScreenEvent::Notice(err));
                                return;
                            }
                        };
                        let dest = path.clone();
                        let task = cx.background_executor().spawn(async move {
                            store(
                                &dest,
                                data.as_str().ok_or("The attachment data is unavailable.")?,
                            )
                        });
                        cx.spawn(async move |entity, cx| {
                            let outcome = task.await;
                            let _ = entity.update(cx, |_, cx| match outcome {
                                Ok(()) => {
                                    if open {
                                        cx.open_with_system(&path);
                                    }
                                    cx.emit(ScreenEvent::Notice("Attachment saved.".into()));
                                }
                                Err(err) => cx.emit(ScreenEvent::Notice(err.into())),
                            });
                        })
                        .detach();
                    },
                );
            });
        })
        .detach();
    }
}
