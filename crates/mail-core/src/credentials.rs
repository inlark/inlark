use crate::{Res, V};

const UNAVAILABLE: &str =
    "Unlock your operating system credential store, or choose a session-only login.";
const SERVICE: &str = "inlark.native.mail";

/// Bootstrap only needs to know whether the OS offers a credential store.
/// Looking up a secret here can activate a locked collection and prompt for its password.
#[cfg(target_os = "linux")]
mod availability {
    use std::future::Future;
    use std::time::{Duration, Instant};
    use tokio::sync::Mutex;
    use tokio::time::timeout;

    const BUS_BUDGET: Duration = Duration::from_millis(200);
    const CACHE_TTL: Duration = Duration::from_secs(30);
    const SECRET_SERVICE: &str = "org.freedesktop.secrets";
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::const_new(None);

    async fn advertised() -> zbus::Result<bool> {
        let bus = zbus::Connection::session().await?;
        let dbus = zbus::fdo::DBusProxy::new(&bus).await?;
        // Ask the bus daemon itself. These methods neither start the Secret Service
        // nor access a collection or item on it.
        if dbus
            .list_names()
            .await?
            .iter()
            .any(|name| name.as_str() == SECRET_SERVICE)
        {
            return Ok(true);
        }
        Ok(dbus
            .list_activatable_names()
            .await?
            .iter()
            .any(|name| name.as_str() == SECRET_SERVICE))
    }

    async fn cached(
        cache: &Mutex<Option<(Instant, bool)>>,
        budget: Duration,
        probe: impl Future<Output = bool>,
    ) -> bool {
        let mut last = cache.lock().await;
        if let Some((at, value)) = *last
            && at.elapsed() < CACHE_TTL
        {
            return value;
        }
        let value = timeout(budget, probe).await.unwrap_or(false);
        *last = Some((Instant::now(), value));
        value
    }

    pub(super) async fn available() -> bool {
        cached(&CACHE, BUS_BUDGET, async {
            advertised().await.unwrap_or(false)
        })
        .await
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        async fn unresponsive_bus_has_a_bounded_cached_result() {
            let cache = Mutex::new(None);
            let budget = Duration::from_millis(10);
            let result = timeout(
                Duration::from_secs(2),
                cached(&cache, budget, std::future::pending()),
            )
            .await;
            assert_eq!(result, Ok(false));
            assert!(!cached(&cache, budget, async { panic!("started a second probe") }).await);
            *cache.lock().await = Some((Instant::now() - CACHE_TTL, false));
            assert!(cached(&cache, budget, async { true }).await);
        }
    }
}

pub async fn available() -> bool {
    #[cfg(target_os = "linux")]
    {
        availability::available().await
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

pub async fn read(id: String) -> Res<V> {
    tokio::task::spawn_blocking(move || {
        let entry = keyring::Entry::new(SERVICE, &id).map_err(|_| UNAVAILABLE)?;
        let value = entry.get_password().map_err(|_| UNAVAILABLE)?;
        serde_json::from_str(&value).map_err(|_| UNAVAILABLE.into())
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
pub(super) fn write_sync(id: &str, secret: &V) -> Res<()> {
    keyring::Entry::new(SERVICE, id)
        .and_then(|e| e.set_password(&secret.to_string()))
        .map_err(|_| UNAVAILABLE.into())
}
pub async fn write(id: String, secret: V) -> Res<()> {
    tokio::task::spawn_blocking(move || write_sync(&id, &secret))
        .await
        .map_err(|_| UNAVAILABLE)?
}
pub async fn delete(id: String) -> Res<()> {
    tokio::task::spawn_blocking(move || {
        match keyring::Entry::new(SERVICE, &id).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(UNAVAILABLE.into()),
        }
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}
