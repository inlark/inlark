use std::{future::Future, io, time::Duration};

use ashpd::desktop::{
    background::Background,
    notification::{Notification, NotificationProxy},
};
use futures_lite::{StreamExt, future};

// Match the async-io D-Bus backend used by GPUI. Requests can run on a mail service worker.
async fn timeout<T>(seconds: u64, operation: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    future::or(operation, async {
        async_io::Timer::after(Duration::from_secs(seconds)).await;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "The desktop did not respond.",
        ))
    })
    .await
}

pub(crate) fn autostart(enabled: bool) -> io::Result<()> {
    async_io::block_on(timeout(120, async {
        let response = Background::request()
            .reason("Check for new email and show notifications after you sign in.")
            .auto_start(enabled)
            .command(["inlark", "--autostart"])
            .dbus_activatable(false)
            .send()
            .await
            .and_then(|r| r.response())
            .map_err(|_| io::Error::other("The desktop could not grant startup permission."))?;
        if response.auto_start() == enabled {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Startup permission was not granted.",
            ))
        }
    }))
}

pub(crate) fn notify(
    title: &str,
    body: &str,
    activate: Option<Box<dyn FnOnce() + '_>>,
) -> io::Result<()> {
    fn unavailable(_: ashpd::Error) -> io::Error {
        io::Error::other("The desktop could not show the notification.")
    }
    async_io::block_on(async {
        let proxy = timeout(10, async {
            NotificationProxy::new().await.map_err(unavailable)
        })
        .await?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut notification = Notification::new(title).body(body);
        let mut actions = if activate.is_some() {
            notification = notification.default_action("open");
            Some(
                timeout(10, async {
                    proxy.receive_action_invoked().await.map_err(unavailable)
                })
                .await?,
            )
        } else {
            None
        };
        timeout(10, async {
            proxy
                .add_notification(&id, notification)
                .await
                .map_err(unavailable)
        })
        .await?;
        if let (Some(activate), Some(stream)) = (activate, actions.as_mut()) {
            // The portal has no dismissal signal. Bound how long a notification retains
            // an activation listener after the desktop has discarded the banner.
            let clicked = future::or(
                async {
                    while let Some(action) = stream.next().await {
                        if action.id() == id && action.name() == "open" {
                            return true;
                        }
                    }
                    false
                },
                async {
                    async_io::Timer::after(Duration::from_secs(300)).await;
                    false
                },
            )
            .await;
            if clicked {
                activate();
            }
        }
        Ok(())
    })
}
