use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub const MAX_BODY: usize = 10 * 1024 * 1024;
const CACHE_CAP: usize = 400;

pub const ACCEPT_HTML: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8";
pub const ACCEPT_IMAGE: &str = "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";
pub const ACCEPT_JSON: &str = "application/manifest+json,application/json,*/*;q=0.8";

#[derive(Debug, Clone)]
pub struct Fetched {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub body: Arc<Vec<u8>>,
}

impl Fetched {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Debug)]
pub enum NetError {
    Cancelled,
    Timeout,
    TooLarge,
    Other(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Cancelled => write!(f, "cancelado"),
            NetError::Timeout => write!(f, "tempo esgotado"),
            NetError::TooLarge => write!(f, "arquivo grande demais"),
            NetError::Other(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for NetError {}

/// Shared HTTP client: Chrome TLS/HTTP2 fingerprint, pooled connections, global concurrency cap and a small response cache.
pub struct Net {
    client: wreq::Client,
    limit: Arc<Semaphore>,
    cache: Mutex<(HashMap<String, Fetched>, VecDeque<String>)>,
}

impl Net {
    pub fn new(max_connections: usize) -> anyhow::Result<Self> {
        let client = wreq::Client::builder()
            .emulation(wreq_util::Emulation::Chrome149)
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
            .redirect(wreq::redirect::Policy::limited(8))
            .pool_max_idle_per_host(8)
            .gzip(true)
            .brotli(true)
            .deflate(true)
            .zstd(true)
            .build()?;
        Ok(Self {
            client,
            limit: Arc::new(Semaphore::new(max_connections.clamp(2, 64))),
            cache: Mutex::new((HashMap::new(), VecDeque::new())),
        })
    }

    pub fn cached(&self, url: &str) -> Option<Fetched> {
        self.cache.lock().ok()?.0.get(url).cloned()
    }

    fn remember(&self, key: &str, f: &Fetched) {
        if let Ok(mut guard) = self.cache.lock() {
            let (map, order) = &mut *guard;
            if map.insert(key.to_string(), f.clone()).is_none() {
                order.push_back(key.to_string());
                while order.len() > CACHE_CAP {
                    if let Some(old) = order.pop_front() {
                        map.remove(&old);
                    }
                }
            }
        }
    }

    pub async fn get(&self, url: &str, accept: &str, timeout: Duration, cancel: &CancellationToken) -> Result<Fetched, NetError> {
        if let Some(hit) = self.cached(url) {
            return Ok(hit);
        }
        let fut = async {
            let _permit = self.limit.acquire().await.map_err(|e| NetError::Other(e.to_string()))?;
            let req = self
                .client
                .get(url)
                .header("accept", accept)
                .header("accept-language", "pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7")
                .timeout(timeout);
            self.finish(req).await
        };
        let res = tokio::select! {
            _ = cancel.cancelled() => Err(NetError::Cancelled),
            r = fut => r,
        }?;
        if res.ok() {
            self.remember(url, &res);
        }
        Ok(res)
    }

    pub async fn post_form(&self, url: &str, form: &[(&str, &str)], timeout: Duration, cancel: &CancellationToken) -> Result<Fetched, NetError> {
        let body: String = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let fut = async {
            let _permit = self.limit.acquire().await.map_err(|e| NetError::Other(e.to_string()))?;
            let req = self
                .client
                .post(url)
                .header("accept", ACCEPT_HTML)
                .header("accept-language", "pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body)
                .timeout(timeout);
            self.finish(req).await
        };
        tokio::select! {
            _ = cancel.cancelled() => Err(NetError::Cancelled),
            r = fut => r,
        }
    }

    async fn finish(&self, req: wreq::RequestBuilder) -> Result<Fetched, NetError> {
        let resp = req.send().await.map_err(map_err)?;
        if resp.content_length().is_some_and(|n| n as usize > MAX_BODY) {
            return Err(NetError::TooLarge);
        }
        let final_url = resp.uri().to_string();
        let status = resp.status().as_u16();
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let body = resp.bytes().await.map_err(map_err)?;
        if body.len() > MAX_BODY {
            return Err(NetError::TooLarge);
        }
        Ok(Fetched { url: final_url, status, content_type, body: Arc::new(body.to_vec()) })
    }
}

fn map_err(e: wreq::Error) -> NetError {
    if e.is_timeout() {
        NetError::Timeout
    } else if e.is_connect() {
        NetError::Other("falha de conexão".into())
    } else {
        let msg = e.to_string();
        NetError::Other(msg.chars().take(160).collect())
    }
}
