use hickory_resolver::{
    TokioResolver,
    proto::rr::{Name, RData, RecordType},
};
use reqwest::{Client, header, redirect};
use url::Url;

use super::{MAX_BYTES, MxRecord, Response, SrvRecord, Transport};

pub(super) struct Network {
    resolver: Option<TokioResolver>,
    client: Option<Client>,
}

impl Network {
    pub(super) fn new() -> Self {
        Self {
            resolver: TokioResolver::builder_tokio()
                .ok()
                .map(|builder| builder.build()),
            client: Client::builder()
                .https_only(true)
                .redirect(redirect::Policy::none())
                .referer(false)
                .no_proxy()
                .build()
                .ok(),
        }
    }

    fn dns_query(&self, name: &str) -> Option<(&TokioResolver, Name)> {
        // The trailing dot keeps the system resolver from appending search suffixes.
        Some((
            self.resolver.as_ref()?,
            Name::from_ascii(format!("{name}.")).ok()?,
        ))
    }
}

impl Transport for Network {
    async fn resolve_srv(&self, name: &str) -> Vec<SrvRecord> {
        let Some((resolver, name)) = self.dns_query(name) else {
            return Vec::new();
        };
        let Ok(records) = resolver.srv_lookup(name).await else {
            return Vec::new();
        };
        records
            .iter()
            .map(|record| SrvRecord {
                name: record.target().to_ascii(),
                port: record.port(),
                priority: record.priority(),
                weight: record.weight(),
            })
            .collect()
    }

    async fn resolve_mx(&self, name: &str) -> Vec<MxRecord> {
        let Some((resolver, name)) = self.dns_query(name) else {
            return Vec::new();
        };
        let Ok(records) = resolver.mx_lookup(name).await else {
            return Vec::new();
        };
        records
            .iter()
            .map(|record| MxRecord {
                exchange: record.exchange().to_ascii(),
                priority: record.preference(),
            })
            .collect()
    }

    async fn resolve_cname(&self, name: &str) -> Vec<String> {
        let Some((resolver, name)) = self.dns_query(name) else {
            return Vec::new();
        };
        let Ok(records) = resolver.lookup(name.clone(), RecordType::CNAME).await else {
            return Vec::new();
        };
        records
            .record_iter()
            .filter(|record| record.name() == &name)
            .filter_map(|record| match record.data() {
                RData::CNAME(target) => Some(target.to_ascii()),
                _ => None,
            })
            .collect()
    }

    async fn get(&self, url: &Url) -> Option<Response> {
        let mut response = self
            .client
            .as_ref()?
            .get(url.clone())
            .header(header::CACHE_CONTROL, "no-store")
            .send()
            .await
            .ok()?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_BYTES as u64)
        {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > MAX_BYTES - body.len() {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        let location = response
            .headers()
            .get(header::LOCATION)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned());
        Some(Response {
            status: response.status().as_u16(),
            location,
            body,
        })
    }
}
