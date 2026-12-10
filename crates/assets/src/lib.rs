//! Network access for resources named by a message. The mail service applies
//! the user's image preference before calling this boundary.
mod avatar;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader};
use reqwest::{Client, Response, StatusCode, header, redirect};
use std::{io::Cursor, net::IpAddr, time::Duration};
use tokio::{net::lookup_host, time::timeout};
use url::Url;

pub use avatar::sender_avatar;
pub use inlark_discovery::discover;

const REQUEST_TIME: Duration = Duration::from_secs(15);
const MAX_IMAGE_BYTES: usize = 10_000_000;

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !matches!(
                    (a, b),
                    (169, 254)
                        | (172, 16..=31)
                        | (192, 0 | 168)
                        | (198, 18 | 19 | 51)
                        | (203, 0)
                        | (100, 64..=127)
                        | (192, 88)
                )
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            first & 0xe000 == 0x2000
                && !matches!(first, 0x2002 | 0x3fff)
                && !(first == 0x2001 && (second <= 0x1ff || second == 0xdb8))
        }
    }
}

fn validate_url(url: &Url, https_only: bool) -> Result<(), String> {
    let scheme_allowed = url.scheme() == "https" || (!https_only && url.scheme() == "http");
    if !scheme_allowed
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.port_or_known_default(), Some(80 | 443))
        || (https_only && url.port_or_known_default() != Some(443))
    {
        return Err("Unsupported public resource address.".into());
    }
    Ok(())
}

async fn client_for(url: &Url, https_only: bool) -> Result<Client, String> {
    validate_url(url, https_only)?;
    let host = url
        .host_str()
        .ok_or("Missing resource host.")?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .ok_or("Missing resource port.")?;
    let addresses: Vec<_> = lookup_host((host, port))
        .await
        .map_err(|_| "Could not resolve resource host.")?
        .collect();
    if addresses.is_empty() || addresses.iter().any(|a| !public_ip(a.ip())) {
        return Err("Private network resources are blocked in messages.".into());
    }
    // Connecting through a system HTTP proxy would allow the proxy to perform
    // another DNS lookup after validation. Keep the original URL for SNI/TLS.
    Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .referer(false)
        .resolve_to_addrs(host, &addresses)
        .timeout(REQUEST_TIME)
        .user_agent("Mozilla/5.0")
        .build()
        .map_err(|_| "Image transport unavailable.".into())
}

async fn get(mut url: Url, https_only: bool) -> Result<Response, String> {
    for _ in 0..=5 {
        let response = client_for(&url, https_only)
            .await?
            .get(url.clone())
            .send()
            .await
            .map_err(|_| "Could not load resource.")?;
        if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return (response.status() == StatusCode::OK)
                .then_some(response)
                .ok_or_else(|| "Resource unavailable.".into());
        }
        let next = response
            .headers()
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or("Missing redirect address.")?;
        url = url.join(next).map_err(|_| "Invalid redirect.")?;
    }
    Err("Too many resource redirects.".into())
}

async fn read_bytes(mut response: Response, limit: usize, prefix: bool) -> Result<Vec<u8>, String> {
    if !prefix
        && response
            .content_length()
            .is_some_and(|size| size > limit as u64)
    {
        return Err("Resource is too large.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Resource download interrupted.")?
    {
        let available = limit - bytes.len();
        if chunk.len() > available {
            if prefix {
                bytes.extend_from_slice(&chunk[..available]);
                break;
            }
            return Err("Resource is too large.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub fn raster_data(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("Image is too large.".into());
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| "Unknown image format.")?;
    let mime = match reader.format() {
        Some(ImageFormat::Png) => "image/png",
        Some(ImageFormat::Jpeg) => "image/jpeg",
        Some(ImageFormat::Gif) => "image/gif",
        Some(ImageFormat::WebP) => "image/webp",
        Some(ImageFormat::Ico) => "image/x-icon",
        _ => return Err("Unsupported email image format.".into()),
    };
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| "Invalid image dimensions.")?;
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 32_000_000 {
        return Err("Image is too large to display.".into());
    }
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

async fn image_at(value: &str, https_only: bool, max_bytes: usize) -> Result<String, String> {
    let url = Url::parse(value).map_err(|_| "Invalid image address.")?;
    let response = get(url, https_only).await?;
    raster_data(&read_bytes(response, max_bytes, false).await?)
}

pub async fn remote_image(value: &str) -> Result<String, String> {
    timeout(REQUEST_TIME, image_at(value, false, MAX_IMAGE_BYTES))
        .await
        .map_err(|_| "Image download timed out.")?
}

/// Used after the user confirms an RFC 8058 one-click unsubscribe action.
pub async fn one_click_unsubscribe(value: &str) -> Result<(), String> {
    timeout(REQUEST_TIME, async {
        let url = Url::parse(value).map_err(|_| "Invalid unsubscribe address.")?;
        let response = client_for(&url, true)
            .await?
            .post(url)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body("List-Unsubscribe=One-Click")
            .send()
            .await
            .map_err(|_| "The unsubscribe request failed.")?;
        response
            .status()
            .is_success()
            .then_some(())
            .ok_or_else(|| "The unsubscribe request failed.".into())
    })
    .await
    .map_err(|_| "The unsubscribe request timed out.")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_destinations_are_accepted() {
        for address in [
            "127.0.0.1",
            "100.72.8.9",
            "192.168.3.4",
            "198.18.2.3",
            "::1",
            "::ffff:7f00:1",
            "fe80::1",
            "2001:db8::4",
            "2001::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public_ip(address.parse().unwrap()), "{address}");
        }
        assert!(public_ip("8.8.8.8".parse().unwrap()));
        assert!(public_ip("2606:4700:4700::1111".parse().unwrap()));
        for input in [
            "file:///tmp/icon",
            "https://user@example.com",
            "https://example.com:8443",
        ] {
            assert!(validate_url(&Url::parse(input).unwrap(), false).is_err());
        }
    }

    #[test]
    fn arbitrary_content_is_never_passed_to_the_renderer_as_an_image() {
        assert!(raster_data(b"<svg></svg>").is_err());
        assert!(raster_data(b"GIF89a").is_err());
    }
}
