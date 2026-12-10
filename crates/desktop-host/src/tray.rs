use crate::HostEvent;
use std::io;

fn pixels(unread: usize) -> io::Result<image::RgbaImage> {
    let png: &[u8] = if unread == 0 {
        include_bytes!("../assets/tray.png")
    } else {
        include_bytes!("../assets/tray-unread.png")
    };
    Ok(
        image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .map_err(io::Error::other)?
            .into_rgba8(),
    )
}

fn tooltip(unread: usize) -> String {
    format!("inlark · {unread} unread messages")
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ksni::{
        blocking::TrayMethods,
        menu::{MenuItem, StandardItem},
    };
    use std::sync::mpsc::{self, Receiver, Sender};

    struct Item {
        events: Sender<HostEvent>,
        unread: usize,
        icons: [ksni::Icon; 2],
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "inlark".into()
        }
        fn title(&self) -> String {
            "inlark".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.icons[usize::from(self.unread > 0)].clone()]
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: tooltip(self.unread),
                ..Default::default()
            }
        }
        fn activate(&mut self, _: i32, _: i32) {
            let _ = self.events.send(HostEvent::Show);
        }
        fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
            // A hidden window needs another way back when the status area goes away.
            let _ = self.events.send(HostEvent::Show);
            false
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let item = |label: &str, event: HostEvent| {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |this: &mut Self| {
                        let _ = this.events.send(event.clone());
                    }),
                    ..Default::default()
                }
                .into()
            };
            vec![
                item("Open inlark", HostEvent::Show),
                item("Check for new mail", HostEvent::Refresh),
                MenuItem::Separator,
                item("Quit", HostEvent::Quit),
            ]
        }
    }

    pub(crate) struct Tray {
        handle: ksni::blocking::Handle<Item>,
        events: Receiver<HostEvent>,
    }
    impl Tray {
        pub fn install() -> io::Result<Self> {
            let icon = |unread| -> io::Result<ksni::Icon> {
                let pixels = pixels(unread)?;
                let (w, h) = pixels.dimensions();
                let mut data = pixels.into_raw();
                for rgba in data.chunks_exact_mut(4) {
                    rgba.rotate_right(1);
                } // network-order ARGB
                Ok(ksni::Icon {
                    width: w as i32,
                    height: h as i32,
                    data,
                })
            };
            let (events, rx) = mpsc::channel();
            let item = Item {
                events,
                unread: 0,
                icons: [icon(0)?, icon(1)?],
            };
            let sandboxed = std::env::var_os("FLATPAK_ID").is_some();
            let handle = item
                .disable_dbus_name(sandboxed)
                .spawn()
                .map_err(io::Error::other)?;
            Ok(Self { handle, events: rx })
        }
        pub fn drain(&self, events: &mut Vec<HostEvent>) {
            events.extend(self.events.try_iter());
        }
        pub fn available(&self) -> bool {
            !self.handle.is_closed()
        }
        pub fn set_unread(&self, count: usize) -> io::Result<()> {
            self.handle
                .update(|item| item.unread = count)
                .ok_or_else(|| io::Error::other("Tray is unavailable."))
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod platform {
    use super::*;
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    pub(crate) struct Tray(TrayIcon);
    fn icon(count: usize) -> io::Result<Icon> {
        let pixels = pixels(count)?;
        let (w, h) = pixels.dimensions();
        Icon::from_rgba(pixels.into_raw(), w, h).map_err(io::Error::other)
    }
    impl Tray {
        pub fn install() -> io::Result<Self> {
            let menu = Menu::new();
            menu.append_items(&[
                &MenuItem::with_id("inlark-open", "Open inlark", true, None),
                &MenuItem::with_id("inlark-refresh", "Check for new mail", true, None),
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id("inlark-quit", "Quit", true, None),
            ])
            .map_err(io::Error::other)?;
            let tray = TrayIconBuilder::new()
                .with_tooltip("inlark")
                .with_icon(icon(0)?)
                .with_menu_on_left_click(false)
                .with_menu(Box::new(menu))
                .build()
                .map_err(io::Error::other)?;
            Ok(Self(tray))
        }
        pub fn available(&self) -> bool {
            true
        }
        pub fn drain(&self, events: &mut Vec<HostEvent>) {
            for event in MenuEvent::receiver().try_iter() {
                match event.id().0.as_str() {
                    "inlark-open" => events.push(HostEvent::Show),
                    "inlark-refresh" => events.push(HostEvent::Refresh),
                    "inlark-quit" => events.push(HostEvent::Quit),
                    _ => {}
                }
            }
            for event in TrayIconEvent::receiver().try_iter() {
                if matches!(event, TrayIconEvent::Click { ref id, button: MouseButton::Left, button_state: MouseButtonState::Up, .. } if id == self.0.id())
                {
                    events.push(HostEvent::Show);
                }
            }
        }
        pub fn set_unread(&self, count: usize) -> io::Result<()> {
            self.0
                .set_icon(Some(icon(count)?))
                .map_err(io::Error::other)?;
            self.0
                .set_tooltip(Some(tooltip(count)))
                .map_err(io::Error::other)?;
            #[cfg(target_os = "macos")]
            self.0.set_title(if count > 0 {
                Some(count.to_string())
            } else {
                None
            });
            Ok(())
        }
    }
}

pub(crate) use platform::Tray;
