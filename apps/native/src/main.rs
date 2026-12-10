#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod composer;
mod host;
mod reader;
mod settings;
mod shell;
mod theme;
mod ui;

use gpui::{prelude::*, *};
use gpui_component::Root;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("inlark {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "inlark [--demo] [--autostart] [mailto:address]\nSet INLARK_DATA_DIR to use a separate profile."
        );
        return Ok(());
    }
    let demo = args.iter().any(|a| a == "--demo");
    let smoke = args.iter().any(|a| a == "--smoke-test");
    // A demonstration is independent of every real profile and single-instance endpoint.
    let demo_dir = demo.then(tempfile::tempdir).transpose()?;
    let profile = match &demo_dir {
        Some(dir) => dir.path().to_owned(),
        None => host::user_data_dir()?,
    };
    let Some(mut host) = host::DesktopHost::start(&profile, &args)? else {
        return Ok(());
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .thread_name("inlark-mail")
        .enable_all()
        .build()?;
    let client = ui::Client::new(runtime.handle().clone(), profile, demo, host.startup());
    let app = Application::new().with_assets(ui::Assets);
    let mailto = Rc::new(RefCell::new(VecDeque::new()));
    let incoming = mailto.clone();
    app.on_open_urls(move |urls| {
        for url in urls {
            if let Ok(draft) = host::parse_mailto(&url) {
                incoming.borrow_mut().push_back(draft);
            }
        }
    });
    app.on_reopen(|cx| {
        cx.activate(true);
        for window in cx.windows() {
            let _ = window.update(cx, |_, w, _| w.activate_window());
        }
    });
    app.run(move |cx| {
        let _ = cx
            .text_system()
            .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                "ui/fonts/InterVariable.ttf"
            ))]);
        gpui_component::init(cx);
        host.install_tray();
        let hidden = host.start_hidden();
        if smoke {
            eprintln!("Opening isolated mail profile");
        }
        let boot = client.request("bootstrap", serde_json::json!([]));
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            let boot = boot.await.unwrap_or_else(|_| {
                Err("The mail service stopped while opening your profile.".into())
            });
            if smoke {
                if let Err(e) = &boot {
                    eprintln!("inlark smoke failed: {e}");
                    std::process::exit(1);
                }
                eprintln!("Opening native window");
            }
            let custom_frame = boot
                .as_ref()
                .is_ok_and(|b| b["settings"]["systemTitleBar"] != true);
            let result = cx.update(|cx| {
                let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
                let mut titlebar = if custom_frame {
                    gpui_component::TitleBar::title_bar_options()
                } else {
                    TitlebarOptions::default()
                };
                titlebar.title = Some("inlark".into());
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(680.), px(440.))),
                    titlebar: Some(titlebar),
                    window_decorations: Some(if custom_frame {
                        WindowDecorations::Client
                    } else {
                        WindowDecorations::Server
                    }),
                    app_id: Some(host::window_app_id().into()),
                    ..Default::default()
                };
                let handle = cx.open_window(options, move |w, cx| {
                    theme::apply("dark", w, cx);
                    let view = cx.new(|cx| {
                        shell::Shell::new(client, host, boot, custom_frame, smoke, mailto, w, cx)
                    });
                    if hidden {
                        w.minimize_window();
                    } else {
                        w.activate_window();
                    }
                    cx.new(|cx| Root::new(view, w, cx))
                })?;
                // GPUI completes one draw before open_window returns. Headless X11 may never
                // request another frame when nothing changes in the first-run window.
                if smoke {
                    println!("inlark native smoke passed");
                    handle.update(cx, |_, w, cx| {
                        w.remove_window();
                        cx.quit();
                    })?;
                }
                Ok(())
            });
            if let Err(e) = result.and_then(|result| result) {
                eprintln!("Could not open inlark: {e}");
                std::process::exit(1);
            }
        })
        .detach();
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    drop(demo_dir);
    Ok(())
}
