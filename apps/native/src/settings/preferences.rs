use super::*;
use crate::ui::shortcuts::{COMMANDS, Command, bindings};

const WRITING: &[Command] = &[
    Command {
        id: "send",
        title: "Send message",
        keys: &["Mod+Enter"],
    },
    Command {
        id: "saveClose",
        title: "Save and close draft",
        keys: &["Mod+Shift+Enter"],
    },
    Command {
        id: "expandComposer",
        title: "Expand or restore composer",
        keys: &["Mod+Shift+F"],
    },
    Command {
        id: "attachFiles",
        title: "Attach files",
        keys: &["Mod+Shift+A"],
    },
    Command {
        id: "showCc",
        title: "Show Cc",
        keys: &["Mod+Shift+C"],
    },
    Command {
        id: "showBcc",
        title: "Show Bcc",
        keys: &["Mod+Shift+B"],
    },
    Command {
        id: "discardDraft",
        title: "Discard draft",
        keys: &["Mod+Shift+Backspace"],
    },
    Command {
        id: "toggleEncryption",
        title: "Toggle encryption",
        keys: &["Mod+Shift+E"],
    },
    Command {
        id: "bold",
        title: "Bold",
        keys: &["Mod+B"],
    },
    Command {
        id: "italic",
        title: "Italic",
        keys: &["Mod+I"],
    },
];

impl Settings {
    fn patch(&mut self, key: &str, value: Value, w: &mut Window, cx: &mut Context<Self>) {
        let mut next = self.bootstrap["settings"].clone();
        next[key] = value;
        self.save(next, w, cx);
    }

    pub(super) fn theme_choices(&self, cx: &Context<Self>) -> Div {
        row().children(
            [("dark", "Dark"), ("light", "Light"), ("system", "System")]
                .into_iter()
                .map(|(value, label)| {
                    act(format!("theme-{value}"), label, cx, move |v, w, c| {
                        v.patch("theme", json!(value), w, c)
                    })
                    .selected(self.bootstrap["settings"]["theme"] == value)
                    .disabled(self.busy.is_some())
                }),
        )
    }

    fn theme_previews(&self, s: Skin, cx: &Context<Self>) -> Div {
        let options = [("dark", "Dark"), ("light", "Light"), ("system", "System")];
        row().children(options.into_iter().map(|(value, label)| {
            let active = self.bootstrap["settings"]["theme"] == value;
            let panel = |dark: bool| {
                let surface = rgb(if dark { 0x202022 } else { 0xffffff });
                let rail = rgb(if dark { 0x161618 } else { 0xf1f1f3 });
                let line = rgb(if dark { 0x49494f } else { 0xdadae1 });
                div()
                    .flex()
                    .flex_1()
                    .h_full()
                    .bg(surface)
                    .child(div().w(px(14.)).h_full().bg(rail))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .p_2()
                            .flex_1()
                            .child(div().w(px(21.)).h(px(3.)).rounded_full().bg(line))
                            .child(div().w(px(15.)).h(px(3.)).rounded_full().bg(line)),
                    )
            };
            let preview = div()
                .w(px(82.))
                .h(px(40.))
                .rounded_md()
                .border_1()
                .border_color(if active { s.accent } else { s.border_strong })
                .flex()
                .overflow_hidden()
                .child(panel(value != "light"))
                .when(value == "system", |d| d.child(panel(false)));
            Button::new(SharedString::from(format!("preview-{value}")))
                .ghost()
                .h(px(76.))
                .px_1()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .items_start()
                        .child(preview)
                        .child(
                            row()
                                .gap_1()
                                .child(
                                    div()
                                        .size(px(9.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(if active { s.accent } else { s.faint })
                                        .when(active, |d| d.bg(s.accent_solid)),
                                )
                                .child(label),
                        ),
                )
                .disabled(self.busy.is_some())
                .on_click(cx.listener(move |v, _, w, c| v.patch("theme", json!(value), w, c)))
        }))
    }

    fn options(
        &self,
        key: &'static str,
        selected: Value,
        choices: Vec<(String, Value)>,
        cx: &Context<Self>,
    ) -> Div {
        row().children(choices.into_iter().enumerate().map(|(i, (label, value))| {
            let active = selected == value;
            act(format!("{key}-{i}"), label, cx, move |v, w, c| {
                v.patch(key, value.clone(), w, c)
            })
            .selected(active)
            .disabled(self.busy.is_some())
        }))
    }

    fn toggle(
        &self,
        key: &'static str,
        label: &str,
        description: &str,
        default: bool,
        s: Skin,
        cx: &Context<Self>,
    ) -> Div {
        let enabled = self.bootstrap["settings"][key].as_bool().unwrap_or(default);
        row()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w(px(140.))
                    .child(label.to_owned())
                    .child(help(description.to_owned(), s)),
            )
            .child(
                act(
                    key,
                    if enabled { "On" } else { "Off" },
                    cx,
                    move |v, w, c| v.patch(key, json!(!enabled), w, c),
                )
                .selected(enabled)
                .disabled(self.busy.is_some()),
            )
    }

    pub(super) fn startup_load(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.loading_startup {
            return;
        }
        self.loading_startup = true;
        self.client
            .call_in(w, cx, "startupStatus", json!([]), |v, status, _, c| {
                v.loading_startup = false;
                match status {
                    Ok(data) => v.startup = data,
                    Err(message) if v.page == Page::General => v.error = message,
                    Err(_) => {}
                }
                c.notify();
            });
    }
    fn startup_save(&mut self, patch: Value, w: &mut Window, cx: &mut Context<Self>) {
        self.rpc(
            "Saving startup preferences…",
            "setStartup",
            json!([patch]),
            w,
            cx,
            |v, status, _, _| v.startup = status,
        );
    }

    pub(super) fn general(&self, s: Skin, cx: &Context<Self>) -> Div {
        let prefs = &self.bootstrap["settings"];
        let chosen = |key: &str, fallback: &str| json!(prefs[key].as_str().unwrap_or(fallback));
        let choices = |opts: &[(&str, &str)]| {
            opts.iter()
                .map(|(label, value)| (label.to_string(), json!(value)))
                .collect()
        };
        let mut body = stack()
            .child(heading("General", s))
            .child(section("Appearance", s).child(self.theme_previews(s, cx)))
            .child(
                section("Reading", s)
                    .child("After archiving or deleting")
                    .child(self.options(
                        "afterArchive",
                        chosen("afterArchive", "next"),
                        choices(&[
                            ("Next conversation", "next"),
                            ("Previous conversation", "previous"),
                            ("Back to list", "list"),
                        ]),
                        cx,
                    ))
                    .child("Email colors in dark mode")
                    .child(self.options(
                        "messageColors",
                        chosen("messageColors", "dark"),
                        choices(&[
                            ("Use dark colors", "dark"),
                            ("Use original light colors", "light"),
                        ]),
                        cx,
                    )),
            )
            .child(section("Privacy", s).child(self.toggle(
                "remoteImages",
                "Load remote images",
                "Senders can see when images in their messages are loaded.",
                true,
                s,
                cx,
            )));
        let mut writing = section("Writing", s).child("Undo send").child(
            self.options(
                "undoSendSeconds",
                json!(prefs["undoSendSeconds"].as_u64().unwrap_or(5)),
                [0, 5, 10, 20, 30]
                    .into_iter()
                    .map(|n| {
                        (
                            if n == 0 {
                                "Off".to_string()
                            } else {
                                format!("{n} seconds")
                            },
                            json!(n),
                        )
                    })
                    .collect(),
                cx,
            ),
        );
        let accounts = items(&self.bootstrap["accounts"]);
        if accounts.len() > 1 {
            writing = writing.child("Default sending account").child(
                self.options(
                    "defaultAccountId",
                    prefs
                        .get("defaultAccountId")
                        .cloned()
                        .unwrap_or_else(|| accounts[0]["id"].clone()),
                    accounts
                        .iter()
                        .map(|a| (string(a, "name"), a["id"].clone()))
                        .collect(),
                    cx,
                ),
            );
        }
        let mut desktop = section("Desktop", s)
            .child(self.toggle(
                "notifications",
                "Desktop notifications",
                "Show a notification when new mail arrives.",
                true,
                s,
                cx,
            ))
            .child(self.toggle(
                "closeToTray",
                "Keep running in the tray",
                "Keep checking mail after the window is closed when a tray is available.",
                true,
                s,
                cx,
            ))
            .child(self.toggle(
                "autoCopyAuth",
                "Copy verification codes and links",
                "Copy fresh sign-in and reset codes to the clipboard when new mail arrives.",
                true,
                s,
                cx,
            ))
            .child(self.toggle(
                "systemTitleBar",
                "Use the system title bar",
                "Applies the next time you open inlark.",
                false,
                s,
                cx,
            ));
        if self.startup["supported"] == true {
            let enabled = self.startup["enabled"] == true;
            let minimized = self.startup["startMinimized"] != false;
            desktop = desktop
                .child(
                    row()
                        .justify_between()
                        .child("Launch on system startup")
                        .child(
                            act(
                                "startup-enabled",
                                if enabled { "On" } else { "Off" },
                                cx,
                                move |v, w, c| v.startup_save(json!({"enabled":!enabled}), w, c),
                            )
                            .selected(enabled)
                            .disabled(self.busy.is_some()),
                        ),
                )
                .child(
                    row().justify_between().child("On automatic launch").child(
                        act(
                            "startup-behavior",
                            if minimized {
                                "Start in tray"
                            } else {
                                "Open window"
                            },
                            cx,
                            move |v, w, c| {
                                v.startup_save(json!({"startMinimized":!minimized}), w, c)
                            },
                        )
                        .disabled(self.busy.is_some()),
                    ),
                );
            if self.startup["requiresApproval"] == true {
                desktop = desktop.child(help(
                    "Allow inlark in System Settings → General → Login Items.",
                    s,
                ));
            }
            if let Some(error) = self.startup["error"].as_str() {
                desktop = desktop.child(help(error.to_owned(), s));
            }
        } else if self.startup.is_null() {
            desktop = desktop.child(
                row().child("Launch on system startup").child(
                    act(
                        "check-startup",
                        if self.loading_startup {
                            "Checking…"
                        } else {
                            "Check availability"
                        },
                        cx,
                        |v, w, c| v.startup_load(w, c),
                    )
                    .disabled(self.loading_startup || self.busy.is_some()),
                ),
            );
        } else {
            desktop = desktop.child(help(
                self.startup["error"]
                    .as_str()
                    .unwrap_or("Automatic startup is unavailable in this installation.")
                    .to_owned(),
                s,
            ));
        }
        body = body.child(desktop).child(writing);
        body
    }

    pub(super) fn shortcuts(&self, s: Skin, cx: &Context<Self>) -> Div {
        let settings = &self.bootstrap["settings"];
        let mut body = stack()
            .child(heading("Keyboard shortcuts", s))
            .child(help("Customize mailbox navigation and actions.", s));
        if let Some(id) = self.shortcut {
            let Some(cmd) = COMMANDS.iter().chain(WRITING).find(|cmd| cmd.id == id) else {
                return body;
            };
            body=body.child(section(cmd.title,s).child(self.input("shortcut","Bindings",s))
                .child(help("Separate alternatives with | and successive keystrokes with spaces. For example, Mod+K | G I. Leave empty to turn off.",s))
                .child(row().child(act("shortcuts-apply","Save shortcut",cx,move |v,w,c|{
                    let text=v.value("shortcut",c);
                    match parse_bindings(&text,id,&v.bootstrap["settings"]) {
                        Ok(bindings)=>{let mut next=v.bootstrap["settings"].clone();next["shortcuts"][id]=json!(bindings);v.save(next,w,c);}
                        Err(e)=>{v.error=e;c.notify();}
                    }
                }).primary()).child(act("shortcut-default","Restore default",cx,move|v,w,c|{
                    let mut next=v.bootstrap["settings"].clone();
                    if let Some(map)=next["shortcuts"].as_object_mut(){map.remove(id);}
                    v.shortcut=None;v.save(next,w,c);
                })).child(act("shortcuts-back","All shortcuts",cx,|v,w,c|v.leave(w,c,|v,_,c|{v.shortcut=None;v.fields.clear();c.notify();})).ghost())));
        } else {
            for cmd in COMMANDS.iter().chain(WRITING) {
                if cmd.id == "send" {
                    body = body.child(section("While composing", s));
                }
                let current = bindings(cmd, settings);
                let label = if current.is_empty() {
                    "Unassigned".to_owned()
                } else {
                    current.join("   /   ")
                };
                body = body.child(
                    row()
                        .justify_between()
                        .border_b_1()
                        .border_color(s.border)
                        .pb_2()
                        .child(cmd.title)
                        .child(act(
                            format!("edit-{}", cmd.id),
                            label,
                            cx,
                            move |v, w, c| {
                                v.shortcut = Some(cmd.id);
                                v.error.clear();
                                v.notice.clear();
                                let value = bindings(cmd, &v.bootstrap["settings"]).join(" | ");
                                v.field("shortcut", "Mod+K", &value, w, c);
                                v.focus("shortcut", w, c);
                                c.notify();
                            },
                        )),
                );
            }
        }
        body
    }

    pub(super) fn about(&self, s: Skin, cx: &Context<Self>) -> Div {
        stack().child(img(self.icon.clone()).size(px(44.))).child(heading("About inlark",s))
            .child(help(format!("Version {}",string(&self.bootstrap,"version")),s))
            .child(section("Privacy",s).child(help("Mail stays between your computer and your provider. inlark includes no telemetry.",s))
                .child(row().child(act("about-privacy","Privacy policy ↗",cx,|_,_,c|c.open_url("https://inlark.com/privacy")).ghost())))
            .child(section("Support",s).child(row().child(act("support-link","Support inlark ↗",cx,|_,_,c|c.open_url("https://inlark.com/support")).ghost())))
            .child(section("Troubleshooting",s).child(row().child(act("diagnostics","Copy diagnostics",cx,|v,w,c|{
                v.rpc("Preparing diagnostics…","diagnostics",json!([]),w,c,|v,result,_,c|{
                    if let Some(text)=result.as_str(){ c.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));v.notice="Diagnostics copied.".into(); }
                    else { v.error="The service did not return diagnostics.".into(); }
                });
            }))))
    }
}

fn parse_bindings(text: &str, id: &str, settings: &Value) -> Result<Vec<Vec<String>>, String> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut result: Vec<Vec<String>> = vec![];
    for alternative in text.split('|') {
        let chords: Vec<String> = alternative.split_whitespace().map(str::to_owned).collect();
        if chords.is_empty() || chords.len() > 4 || result.len() >= 16 {
            return Err(
                "Use up to four chords per binding and at most sixteen alternatives.".into(),
            );
        }
        for chord in &chords {
            let mut parts: Vec<_> = chord.split('+').collect();
            let key = parts.pop().unwrap_or("");
            if key.is_empty()
                || key.len() > 20
                || (key.chars().count() != 1
                    && !matches!(
                        key.to_ascii_lowercase().as_str(),
                        "enter"
                            | "escape"
                            | "backspace"
                            | "delete"
                            | "tab"
                            | "space"
                            | "arrowup"
                            | "arrowdown"
                            | "arrowleft"
                            | "arrowright"
                            | "home"
                            | "end"
                            | "pageup"
                            | "pagedown"
                    )
                    && !key
                        .strip_prefix(['F', 'f'])
                        .and_then(|s| s.parse::<u8>().ok())
                        .is_some_and(|n| (1..=24).contains(&n)))
                || parts.iter().any(|m| {
                    !matches!(
                        m.to_ascii_lowercase().as_str(),
                        "mod" | "ctrl" | "alt" | "shift" | "cmd"
                    )
                })
            {
                return Err(format!("“{chord}” is not a recognized keyboard chord."));
            }
        }
        if WRITING.iter().any(|cmd| cmd.id == id) {
            for (i, chord) in chords.iter().enumerate() {
                let lower = chord.to_lowercase();
                let parts = lower.split('+').collect::<Vec<_>>();
                let mods = &parts[..parts.len() - 1];
                let order = ["mod", "alt", "shift"]
                    .into_iter()
                    .filter(|m| mods.contains(m))
                    .collect::<Vec<_>>();
                if order != mods || (i == 0 && !mods.contains(&"mod") && !mods.contains(&"alt")) {
                    return Err("While composing, start with Mod or Alt and list modifiers as Mod, Alt, Shift.".into());
                }
            }
        }
        let sequence = chords.join(" ").to_lowercase();
        let overlaps = |other: &str| {
            let o = other.to_lowercase();
            o == sequence
                || o.starts_with(&(sequence.clone() + " "))
                || sequence.starts_with(&(o + " "))
        };
        if result.iter().any(|saved| overlaps(&saved.join(" "))) {
            return Err("Two bindings overlap. Choose distinct shortcuts.".into());
        }
        let scope = if WRITING.iter().any(|cmd| cmd.id == id) {
            WRITING
        } else {
            COMMANDS
        };
        if let Some(other) = scope
            .iter()
            .filter(|cmd| cmd.id != id)
            .find(|cmd| bindings(cmd, settings).iter().any(|b| overlaps(b)))
        {
            return Err(format!(
                "This overlaps with “{}”. Change that binding first.",
                other.title
            ));
        }
        result.push(chords);
    }
    Ok(result)
}
