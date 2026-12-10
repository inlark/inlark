#[cfg(target_os = "windows")]
use crate::APP_ID;
use std::io;

/// Display a service-approved notification. Call on a worker thread.
pub fn notify(title: &str, body: &str) -> io::Result<()> {
    display(title, body, None)
}

/// Call on a dedicated worker. On activation, dispatch the original account/thread to the UI.
/// Dismissal returns without activating the window. Flatpak supports delivery through its portal.
pub fn notify_with_activation(title: &str, body: &str, activate: impl FnOnce()) -> io::Result<()> {
    display(title, body, Some(Box::new(activate)))
}

#[cfg(target_os = "macos")]
fn display(title: &str, body: &str, activate: Option<Box<dyn FnOnce() + '_>>) -> io::Result<()> {
    use mac_usernotifications::{Notification, request_auth};
    // UNUserNotificationCenter takes its identity from the signed app bundle.
    futures_lite::future::block_on(async {
        if !request_auth().await.map_err(|_| {
            io::Error::other("Notifications require the installed inlark application.")
        })? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Notifications are disabled for inlark.",
            ));
        }
        let handle = Notification::new()
            .title(title)
            .message(body)
            .default_sound()
            .send()
            .await
            .map_err(|_| io::Error::other("The desktop could not show the notification."))?;
        if let Some(activate) = activate {
            let response = handle
                .response()
                .await
                .map_err(|_| io::Error::other("Could not receive the notification action."))?;
            if response.is_default_action() {
                activate();
            }
        }
        Ok(())
    })
}

#[cfg(not(target_os = "macos"))]
fn display(title: &str, body: &str, activate: Option<Box<dyn FnOnce() + '_>>) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("FLATPAK_ID").is_some() {
        return crate::portal::notify(title, body, activate);
    }
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body);
    #[cfg(target_os = "linux")]
    {
        // Freedesktop notification daemons may render markup in the body.
        let escaped = body
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        notification
            .body(&escaped)
            .appname("inlark")
            .icon("inlark")
            .hint(notify_rust::Hint::DesktopEntry("inlark".into()));
        if activate.is_some() {
            notification.action("default", "Open inlark");
        }
    }
    #[cfg(target_os = "windows")]
    notification.app_id(APP_ID);
    let handle = notification
        .show()
        .map_err(|_| io::Error::other("The desktop could not show the notification."))?;
    if let Some(activate) = activate {
        handle.wait_for_response(|response: &notify_rust::NotificationResponse| {
            if response.is_default_action() || matches!(response, notify_rust::NotificationResponse::Action(action) if action == "default") { activate(); }
        }).map_err(|_| io::Error::other("Could not receive the notification action."))?;
    }
    Ok(())
}
