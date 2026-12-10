use crate::{get, image_at, read_bytes};
use reqwest::header;
use scraper::{Html, Selector};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tokio::{
    sync::{Mutex, OnceCell, Semaphore},
    time::timeout,
};
use url::Url;

const LIMIT: usize = 512_000;
const AVATAR_TIME: Duration = Duration::from_secs(5);
static LOOKUPS: Semaphore = Semaphore::const_new(4);
type Entry = Arc<OnceCell<(Instant, Option<String>)>>;
static CACHE: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Mutex::default);

async fn cached(key: String, load: impl Future<Output = Option<String>>) -> Option<String> {
    let entry = {
        let mut cache = CACHE.lock().await;
        if cache
            .get(&key)
            .and_then(|v| v.get())
            .is_some_and(|(expiry, _)| *expiry <= Instant::now())
        {
            cache.remove(&key);
        }
        if cache.len() >= 200
            && !cache.contains_key(&key)
            && let Some(oldest) = cache
                .iter()
                .filter_map(|(k, v)| Some((v.get()?.0, k.clone())))
                .min()
        {
            cache.remove(&oldest.1);
        }
        cache.entry(key).or_default().clone()
    };
    let (_, value) = entry
        .get_or_init(|| async {
            let value = load.await;
            let ttl = if value.is_some() { 7 * 86400 } else { 15 * 60 };
            (Instant::now() + Duration::from_secs(ttl), value)
        })
        .await;
    value.clone()
}

fn domain_of(email: &str) -> Option<&str> {
    let (local, domain) = email.split_once('@')?;
    let suffix = domain.rsplit_once('.')?.1;
    if local.is_empty()
        || email.len() > 320
        || !domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || matches!(
            suffix,
            "example" | "invalid" | "localhost" | "local" | "test" | "onion"
        )
        || !suffix.bytes().any(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    Some(domain)
}

fn parent(domain: &str) -> Option<&str> {
    let (_, parent) = domain.split_once('.')?;
    let (first, suffix) = parent.split_once('.')?;
    if suffix.len() == 2 && matches!(first, "ac" | "co" | "com" | "edu" | "gov" | "net" | "org") {
        return None;
    }
    Some(parent)
}

fn icon_urls(page: &str, base: &Url) -> Vec<Url> {
    let html = Html::parse_document(page);
    let mut touch = Vec::new();
    let mut icons = Vec::new();
    for link in html.select(&Selector::parse("link[rel][href]").expect("static link selector")) {
        let rel = link.attr("rel").unwrap_or_default().to_ascii_lowercase();
        let Ok(url) = base.join(link.attr("href").unwrap_or_default()) else {
            continue;
        };
        if crate::validate_url(&url, true).is_err()
            || url.path().to_ascii_lowercase().ends_with(".svg")
        {
            continue;
        }
        let dest = if rel
            .split_ascii_whitespace()
            .any(|r| matches!(r, "apple-touch-icon" | "apple-touch-icon-precomposed"))
        {
            &mut touch
        } else if rel.split_ascii_whitespace().any(|r| r == "icon") {
            &mut icons
        } else {
            continue;
        };
        if dest.len() < 5 && !dest.contains(&url) {
            dest.push(url);
        }
    }
    touch.extend(icons);
    touch.truncate(5);
    touch
}

async fn try_icon(url: &str) -> Option<String> {
    timeout(AVATAR_TIME, image_at(url, true, LIMIT))
        .await
        .ok()?
        .ok()
}

async fn site_logo(domain: &str) -> Option<String> {
    let origin = format!("https://{domain}");
    if let Some(icon) = try_icon(&format!("{origin}/apple-touch-icon.png")).await {
        return Some(icon);
    }
    let hints = timeout(AVATAR_TIME, async {
        let page = get(Url::parse(&origin).ok()?, true).await.ok()?;
        if !page
            .headers()
            .get(header::CONTENT_TYPE)?
            .to_str()
            .ok()?
            .to_ascii_lowercase()
            .starts_with("text/html")
        {
            return None;
        }
        let base = page.url().clone();
        let bytes = read_bytes(page, LIMIT, true).await.ok()?;
        Some(icon_urls(&String::from_utf8_lossy(&bytes), &base))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    for url in hints {
        if let Some(icon) = try_icon(url.as_str()).await {
            return Some(icon);
        }
    }
    for filename in ["favicon.ico", "favicon.png", "favicon-32x32.png"] {
        if let Some(icon) = try_icon(&format!("{origin}/{filename}")).await {
            return Some(icon);
        }
    }
    None
}

pub async fn sender_avatar(email: &str) -> Result<String, String> {
    let email = email.trim().to_lowercase();
    let mut domain = domain_of(&email).ok_or("No public sender image.")?;
    let hash = format!("{:x}", Sha256::digest(email.as_bytes()));
    let _permit = LOOKUPS
        .acquire()
        .await
        .map_err(|_| "Image service unavailable.")?;
    let portrait = format!("https://gravatar.com/avatar/{hash}?s=96&d=404");
    if let Some(image) = cached(format!("portrait:{hash}"), try_icon(&portrait)).await {
        return Ok(image);
    }
    for _ in 0..5 {
        if let Some(image) = cached(format!("brand:{domain}"), site_logo(domain)).await {
            return Ok(image);
        }
        let Some(next) = parent(domain) else { break };
        domain = next;
    }
    cached(format!("directory:{domain}"), async {
        if let Some(icon) = try_icon(&format!("https://twenty-icons.com/{domain}")).await {
            return Some(icon);
        }
        try_icon(&format!("https://icons.duckduckgo.com/ip3/{domain}.ico")).await
    })
    .await
    .ok_or_else(|| "No public sender image.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn brands_use_https_and_do_not_request_country_code_public_suffixes() {
        assert_eq!(parent("mail.example.co.uk"), Some("example.co.uk"));
        assert_eq!(parent("example.co.uk"), None);
        assert_eq!(domain_of("sample@127.0.0.1"), None);
        assert_eq!(domain_of("sample@local.test"), None);
        let base = Url::parse("https://example.org").unwrap();
        let icons = icon_urls(
            r#"<link rel='icon' href='a.ico'><link rel='apple-touch-icon' href='/b.png'><link rel='icon' href='http://example.org/c.png'>"#,
            &base,
        );
        assert_eq!(
            icons.iter().map(Url::path).collect::<Vec<_>>(),
            ["/b.png", "/a.ico"]
        );
    }
}
