use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use base64::Engine as _;
use image_hasher::ImageHash;
use scraper::{Html, Selector};
use serde::Serialize;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::domain;
use crate::imaging::{self, Adjust, Decoded, Format};
use crate::net::{Fetched, Net, NetError, ACCEPT_HTML, ACCEPT_IMAGE, ACCEPT_JSON};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Html,
    Manifest,
    Root,
    Service,
    OpenGraph,
    Local,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::Html => "HTML",
            Origin::Manifest => "Manifest",
            Origin::Root => "Raiz do site",
            Origin::Service => "Serviço externo",
            Origin::OpenGraph => "og:image",
            Origin::Local => "Arquivo local",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Lead {
    pub url: String,
    pub origin: Origin,
    pub rel: String,
    pub sizes_hint: u32,
    pub maskable: bool,
}

impl Lead {
    fn new(url: String, origin: Origin, rel: &str) -> Self {
        Self { url, origin, rel: rel.to_string(), sizes_hint: 0, maskable: false }
    }
}

#[derive(Clone)]
pub struct Candidate {
    pub id: u64,
    pub url: String,
    pub origin: Origin,
    pub rel: String,
    pub decoded: Decoded,
    pub score: f32,
    pub hash: ImageHash,
    pub thumb: String,
}

impl Candidate {
    pub fn info(&self, replaces: Option<u64>) -> CandidateInfo {
        CandidateInfo {
            id: self.id,
            url: self.url.clone(),
            origin: self.origin.label().to_string(),
            format: self.decoded.format.label().to_string(),
            width: self.decoded.width,
            height: self.decoded.height,
            frames: self.decoded.frames.iter().map(|f| f.width()).collect(),
            score: self.score.round(),
            thumb: self.thumb.clone(),
            replaces,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateInfo {
    pub id: u64,
    pub url: String,
    pub origin: String,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<u32>,
    pub score: f32,
    pub thumb: String,
    pub replaces: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub url: String,
    pub origin: String,
    pub ok: bool,
    pub detail: String,
    pub ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FetchEvent {
    Site { site_name: String, host: String, apex: String },
    Progress { done: usize, total: usize, message: String },
    Candidate { candidate: CandidateInfo },
    Removed { id: u64 },
    Attempt { attempt: Attempt },
}

pub type Emit = Arc<dyn Fn(FetchEvent) + Send + Sync>;
/// Receives each candidate as soon as it is accepted, so it can be saved before the search ends.
pub type Keep = Arc<dyn Fn(&Candidate) + Send + Sync>;

#[derive(Clone, Debug)]
pub struct FetchOptions {
    pub use_services: bool,
    pub deadline: Duration,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self { use_services: true, deadline: Duration::from_secs(12) }
    }
}

pub struct FetchResult {
    pub site_name: String,
    pub host: String,
    pub apex: String,
    pub candidates: Vec<Arc<Candidate>>,
    pub cancelled: bool,
    pub elapsed_ms: u64,
}

const ICON_RELS: [&str; 6] = ["icon", "shortcut", "apple-touch-icon", "apple-touch-icon-precomposed", "mask-icon", "fluid-icon"];
const ROOT_PATHS: [(&str, &str); 5] = [
    ("/favicon.svg", "icon"),
    ("/favicon.ico", "icon"),
    ("/apple-touch-icon.png", "apple-touch-icon"),
    ("/apple-touch-icon-precomposed.png", "apple-touch-icon"),
    ("/favicon.png", "icon"),
];
const DEDUPE_DISTANCE: u32 = 4;

/// Quality score: vector first, then large raster; penalizes maskable/monochrome, third-party services and banners.
pub fn score(format: Format, w: u32, h: u32, origin: Origin, rel: &str, sizes_hint: u32, maskable: bool) -> f32 {
    if w < 12 || h < 12 {
        return -100.0;
    }
    let aspect = w.max(h) as f32 / w.min(h).max(1) as f32;
    let aspect_penalty = if aspect <= 1.35 { 0.0 } else { (aspect - 1.35) * 180.0 };
    let mut s = if format == Format::Svg {
        if rel.contains("mask-icon") { 300.0 } else { 1200.0 }
    } else {
        let eff = w.min(h).min(512) as f32 * 1.8;
        eff + match format {
            Format::Png => 45.0,
            Format::Webp | Format::Avif => 35.0,
            Format::Ico => 15.0,
            _ => 0.0,
        }
    };
    if rel.contains("apple-touch-icon") && format != Format::Svg {
        s += 30.0;
    }
    if sizes_hint > 0 && sizes_hint == w.min(h) {
        s += 10.0;
    }
    match origin {
        Origin::Manifest => s += 25.0,
        Origin::Service => s -= 250.0,
        Origin::OpenGraph => s -= 900.0,
        _ => {}
    }
    if maskable {
        s -= 180.0;
    }
    s - aspect_penalty
}

fn parse_sizes(sizes: &str) -> u32 {
    sizes
        .split_whitespace()
        .filter_map(|t| t.to_ascii_lowercase().split_once('x').and_then(|(a, _)| a.parse::<u32>().ok()))
        .max()
        .unwrap_or(0)
}

fn strip_fragment(u: &str) -> String {
    u.split('#').next().unwrap_or(u).to_string()
}

pub struct PageLeads {
    pub leads: Vec<Lead>,
    pub manifests: Vec<String>,
}

pub fn parse_html(html: &str, page_url: &Url) -> PageLeads {
    let text = if html.len() > 1_500_000 { &html[..html.floor_char_boundary(1_500_000)] } else { html };
    let doc = Html::parse_document(text);
    let sel = |s: &str| Selector::parse(s).expect("static selector");
    let base = doc
        .select(&sel("base[href]"))
        .next()
        .and_then(|b| b.value().attr("href"))
        .and_then(|h| page_url.join(h.trim()).ok())
        .unwrap_or_else(|| page_url.clone());
    let resolve = |href: &str| -> Option<String> {
        let h = href.trim();
        if h.is_empty() || h.starts_with("javascript:") {
            return None;
        }
        if h.starts_with("data:") {
            return Some(h.to_string());
        }
        base.join(h).ok().filter(|u| matches!(u.scheme(), "http" | "https")).map(|u| u.to_string())
    };

    let mut out = PageLeads { leads: Vec::new(), manifests: Vec::new() };
    for el in doc.select(&sel("link[rel][href]")) {
        let v = el.value();
        let rel = v.attr("rel").unwrap_or("").to_ascii_lowercase();
        let Some(url) = v.attr("href").and_then(resolve) else { continue };
        let tokens: Vec<&str> = rel.split_whitespace().collect();
        if tokens.contains(&"manifest") {
            out.manifests.push(url);
        } else if tokens.iter().any(|t| ICON_RELS.contains(t)) {
            let mut lead = Lead::new(url, Origin::Html, &rel);
            lead.sizes_hint = parse_sizes(v.attr("sizes").unwrap_or(""));
            out.leads.push(lead);
        }
    }
    for el in doc.select(&sel("meta[content]")) {
        let v = el.value();
        let key = v.attr("name").or_else(|| v.attr("property")).unwrap_or("").to_ascii_lowercase();
        let Some(url) = v.attr("content").and_then(resolve) else { continue };
        match key.as_str() {
            "msapplication-tileimage" => out.leads.push(Lead::new(url, Origin::Html, "tile")),
            "og:image" | "og:image:url" | "og:image:secure_url" => out.leads.push(Lead::new(url, Origin::OpenGraph, "og")),
            _ => {}
        }
    }
    out
}

pub fn parse_manifest(text: &str, manifest_url: &Url) -> Vec<Lead> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let Some(icons) = json.get("icons").and_then(|v| v.as_array()) else { return Vec::new() };
    icons
        .iter()
        .filter_map(|icon| {
            let src = icon.get("src")?.as_str()?;
            let url = manifest_url.join(src.trim()).ok()?;
            let purpose = icon.get("purpose").and_then(|p| p.as_str()).unwrap_or("any").to_ascii_lowercase();
            let mut lead = Lead::new(url.to_string(), Origin::Manifest, "manifest-icon");
            lead.sizes_hint = parse_sizes(icon.get("sizes").and_then(|s| s.as_str()).unwrap_or(""));
            lead.maskable = purpose.contains("maskable") && !purpose.contains("any");
            Some(lead)
        })
        .collect()
}

fn decode_data_uri(uri: &str) -> anyhow::Result<(Vec<u8>, String)> {
    let rest = uri.strip_prefix("data:").ok_or_else(|| anyhow!("data URI inválida"))?;
    let (header, payload) = rest.split_once(',').ok_or_else(|| anyhow!("data URI inválida"))?;
    let ct = header.split(';').next().unwrap_or("").to_ascii_lowercase();
    let bytes = if header.contains(";base64") {
        base64::engine::general_purpose::STANDARD.decode(payload.trim())?
    } else {
        percent_encoding::percent_decode_str(payload).collect()
    };
    Ok((bytes, ct))
}

pub fn service_leads(host: &str) -> Vec<Lead> {
    vec![
        Lead::new(format!("https://www.google.com/s2/favicons?domain={host}&sz=256"), Origin::Service, "google"),
        Lead::new(format!("https://icons.duckduckgo.com/ip3/{host}.ico"), Origin::Service, "duckduckgo"),
        Lead::new(format!("https://icon.horse/icon/{host}"), Origin::Service, "icon.horse"),
    ]
}

/// Ranking can go negative for a small fallback icon because third-party services are penalized.
/// That penalty should lose to a first-party icon, not discard the only icon a blocked site has.
fn keep_candidate(score: f32, width: u32, height: u32, origin: Origin) -> bool {
    if width < 12 || height < 12 {
        return false;
    }
    if score >= 0.0 {
        return true;
    }
    if origin != Origin::Service {
        return false;
    }
    let aspect = width.max(height) as f32 / width.min(height).max(1) as f32;
    aspect <= 1.35
}

/// Builds a candidate from bytes (CPU-heavy: call from a blocking thread).
pub fn make_candidate(bytes: &[u8], content_type: &str, lead: &Lead) -> anyhow::Result<Candidate> {
    let decoded = imaging::decode(bytes, content_type, &lead.url)?;
    let mut s = score(decoded.format, decoded.width, decoded.height, lead.origin, &lead.rel, lead.sizes_hint, lead.maskable);
    // RealFaviconGenerator and similar tools wrap a JPEG in SVG. That render is a flat bitmap,
    // often with a baked background, so a transparent PNG of the same logo should win.
    if decoded.format == Format::Svg && imaging::svg_is_opaque_bitmap(bytes, &decoded.master) {
        let side = decoded.master.width().min(decoded.master.height());
        s = score(Format::Jpeg, side, side, lead.origin, &lead.rel, lead.sizes_hint, lead.maskable);
    }
    if !keep_candidate(s, decoded.width, decoded.height, lead.origin) {
        bail!("pequena demais ({}×{})", decoded.width, decoded.height);
    }
    let preview = imaging::render_frame(&decoded, 96, &Adjust::default());
    Ok(Candidate {
        id: next_id(),
        url: lead.url.clone(),
        origin: lead.origin,
        rel: lead.rel.clone(),
        hash: imaging::perceptual_hash(&preview),
        thumb: imaging::png_data_url(&preview),
        decoded,
        score: s,
    })
}

enum Done {
    Page { result: Result<Fetched, NetError> },
    Manifest { url: String, result: Result<Fetched, NetError> },
    Image { lead: Lead, result: Result<Candidate, String>, ms: u64 },
}

struct Run {
    set: JoinSet<Done>,
    seen: HashSet<String>,
    probed_hosts: HashSet<String>,
    total: usize,
    net: Arc<Net>,
    cancel: CancellationToken,
}

impl Run {
    fn spawn_lead(&mut self, lead: Lead) {
        let key = strip_fragment(&lead.url);
        if !self.seen.insert(key) {
            return;
        }
        self.total += 1;
        let net = self.net.clone();
        let cancel = self.cancel.clone();
        self.set.spawn(async move {
            let t0 = Instant::now();
            let fetched: Result<(Arc<Vec<u8>>, String), String> = if lead.url.starts_with("data:") {
                decode_data_uri(&lead.url).map(|(b, ct)| (Arc::new(b), ct)).map_err(|e| e.to_string())
            } else {
                match net.get(&lead.url, ACCEPT_IMAGE, Duration::from_secs(8), &cancel).await {
                    Ok(f) if f.ok() => Ok((f.body, f.content_type)),
                    Ok(f) => Err(format!("HTTP {}", f.status)),
                    Err(e) => Err(e.to_string()),
                }
            };
            let result = match fetched {
                Ok((body, ct)) => {
                    let lead2 = lead.clone();
                    tokio::task::spawn_blocking(move || make_candidate(&body, &ct, &lead2).map_err(|e| e.to_string()))
                        .await
                        .unwrap_or_else(|e| Err(e.to_string()))
                }
                Err(e) => Err(e),
            };
            Done::Image { lead, result, ms: t0.elapsed().as_millis() as u64 }
        });
    }

    fn spawn_page(&mut self, url: String) {
        if !self.seen.insert(format!("page:{url}")) {
            return;
        }
        self.total += 1;
        let net = self.net.clone();
        let cancel = self.cancel.clone();
        self.set.spawn(async move {
            Done::Page { result: net.get(&url, ACCEPT_HTML, Duration::from_secs(8), &cancel).await }
        });
    }

    fn spawn_manifest(&mut self, url: String) {
        if !self.seen.insert(format!("manifest:{url}")) {
            return;
        }
        self.total += 1;
        let net = self.net.clone();
        let cancel = self.cancel.clone();
        self.set.spawn(async move {
            let result = net.get(&url, ACCEPT_JSON, Duration::from_secs(6), &cancel).await;
            Done::Manifest { url, result }
        });
    }

    fn probe_root(&mut self, scheme: &str, host: &str) {
        if !self.probed_hosts.insert(host.to_string()) {
            return;
        }
        for (path, rel) in ROOT_PATHS {
            self.spawn_lead(Lead::new(format!("{scheme}://{host}{path}"), Origin::Root, rel));
        }
    }
}

/// Fetches every favicon source of a site at once and streams candidates as they are decoded.
pub async fn fetch_site(
    net: Arc<Net>,
    raw_url: &str,
    opts: FetchOptions,
    cancel: CancellationToken,
    emit: Emit,
    keep: Option<Keep>,
) -> anyhow::Result<FetchResult> {
    let publish = |c: &Candidate, replaces: Option<u64>| {
        if let Some(k) = &keep {
            k(c);
        }
        emit(FetchEvent::Candidate { candidate: c.info(replaces) });
    };
    let t0 = Instant::now();
    let url = domain::normalize_url(raw_url).ok_or_else(|| anyhow!("URL inválida. Informe um domínio ou link válido."))?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let (site_name, apex) = domain::split_domain(&host);
    emit(FetchEvent::Site { site_name: site_name.clone(), host: host.clone(), apex: apex.clone() });

    let child = cancel.child_token();
    let mut run = Run {
        set: JoinSet::new(),
        seen: HashSet::new(),
        probed_hosts: HashSet::new(),
        total: 0,
        net,
        cancel: child.clone(),
    };
    let scheme = url.scheme().to_string();
    let origin_root = format!("{scheme}://{}/", url.host_str().unwrap_or_default());

    run.spawn_page(url.to_string());
    run.spawn_page(origin_root);
    run.probe_root(&scheme, &host);
    if !apex.is_empty() && apex != host {
        run.spawn_page(format!("https://{apex}/"));
        run.probe_root("https", &apex);
    }
    if opts.use_services {
        for lead in service_leads(&host) {
            run.spawn_lead(lead);
        }
    }

    let mut kept: Vec<Candidate> = Vec::new();
    let mut done = 0usize;
    let deadline = tokio::time::Instant::now() + opts.deadline;
    emit(FetchEvent::Progress { done, total: run.total, message: "Consultando o site e todas as fontes em paralelo…".into() });

    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => break,
            r = tokio::time::timeout_at(deadline, run.set.join_next()) => r,
        };
        let joined = match next {
            Err(_) => {
                emit(FetchEvent::Progress { done, total: run.total, message: "Tempo limite atingido; usando o que já chegou.".into() });
                break;
            }
            Ok(None) => break,
            Ok(Some(j)) => j,
        };
        done += 1;
        let Ok(item) = joined else { continue };
        match item {
            Done::Page { result } => {
                if let Ok(page) = result {
                    if let Ok(page_url) = Url::parse(&page.url) {
                        if let Some(h) = page_url.host_str() {
                            let h = h.to_ascii_lowercase();
                            run.probe_root(page_url.scheme(), &h);
                        }
                        let is_html = page.content_type.contains("html") || imaging::looks_like_html(&page.body);
                        if is_html {
                            let html = page.text();
                            let leads = tokio::task::spawn_blocking(move || parse_html(&html, &page_url)).await;
                            if let Ok(found) = leads {
                                for m in found.manifests {
                                    run.spawn_manifest(m);
                                }
                                for l in found.leads {
                                    run.spawn_lead(l);
                                }
                            }
                        }
                    }
                }
            }
            Done::Manifest { url, result } => {
                if let (Ok(f), Ok(murl)) = (result, Url::parse(&url)) {
                    if f.ok() {
                        let base = Url::parse(&f.url).unwrap_or(murl);
                        for l in parse_manifest(&f.text(), &base) {
                            run.spawn_lead(l);
                        }
                    }
                }
            }
            Done::Image { lead, result, ms } => {
                let mut attempt = Attempt { url: lead.url.clone(), origin: lead.origin.label().into(), ok: false, detail: String::new(), ms };
                match result {
                    Err(e) => attempt.detail = e,
                    Ok(cand) => {
                        attempt.ok = true;
                        attempt.detail = format!("{} {}×{}", cand.decoded.format.label(), cand.decoded.width, cand.decoded.height);
                        if let Some(idx) = kept.iter().position(|k| k.hash.dist(&cand.hash) <= DEDUPE_DISTANCE) {
                            let old = &kept[idx];
                            if cand.score > old.score {
                                let mut cand = cand;
                                inherit_frames(&mut cand, old);
                                emit(FetchEvent::Removed { id: old.id });
                                publish(&cand, Some(old.id));
                                kept[idx] = cand;
                            } else {
                                inherit_frames(&mut kept[idx], &cand);
                                if let Some(k) = &keep {
                                    k(&kept[idx]);
                                }
                                attempt.detail.push_str(" — duplicada");
                            }
                        } else {
                            publish(&cand, None);
                            kept.push(cand);
                        }
                    }
                }
                emit(FetchEvent::Attempt { attempt });
            }
        }
        emit(FetchEvent::Progress { done, total: run.total, message: format!("Avaliando fontes ({done}/{})…", run.total) });
    }
    child.cancel();
    run.set.abort_all();

    kept.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(FetchResult {
        site_name,
        host,
        apex,
        candidates: kept.into_iter().map(Arc::new).collect(),
        cancelled: cancel.is_cancelled(),
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

/// When two candidates are the same logo, keep the small hand-made ICO frames for the raster winner.
fn inherit_frames(winner: &mut Candidate, other: &Candidate) {
    if winner.decoded.svg.is_some() || other.decoded.frames.is_empty() {
        return;
    }
    let mut frames: Vec<_> = winner.decoded.frames.iter().cloned().collect();
    for f in other.decoded.frames.iter() {
        let square = f.width() == f.height();
        let smaller = f.width() < winner.decoded.width.min(winner.decoded.height);
        if square && smaller && !frames.iter().any(|g| g.width() == f.width()) {
            frames.push(f.clone());
        }
    }
    winner.decoded.frames = Arc::new(frames);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_leads() {
        let html = r#"<html><head><base href="/sub/">
            <link rel="icon" href="fav.svg" type="image/svg+xml">
            <link rel="apple-touch-icon" sizes="180x180" href="/apple.png">
            <link rel="manifest" href="site.webmanifest">
            <link rel="stylesheet" href="x.css">
            <meta property="og:image" content="https://cdn.x.com/og.png">
            <meta name="msapplication-TileImage" content="/tile.png">
            </head></html>"#;
        let page = Url::parse("https://www.x.com/a/b").unwrap();
        let p = parse_html(html, &page);
        let urls: Vec<_> = p.leads.iter().map(|l| l.url.as_str()).collect();
        assert!(urls.contains(&"https://www.x.com/sub/fav.svg"));
        assert!(urls.contains(&"https://www.x.com/apple.png"));
        assert!(urls.contains(&"https://www.x.com/tile.png"));
        assert_eq!(p.manifests, vec!["https://www.x.com/sub/site.webmanifest"]);
        let apple = p.leads.iter().find(|l| l.rel.contains("apple")).unwrap();
        assert_eq!(apple.sizes_hint, 180);
        assert!(p.leads.iter().any(|l| l.origin == Origin::OpenGraph));
    }

    #[test]
    fn manifest_leads() {
        let m = r#"{"icons":[{"src":"/i-512.png","sizes":"512x512","purpose":"maskable"},{"src":"i-192.png","sizes":"192x192","purpose":"any maskable"}]}"#;
        let leads = parse_manifest(m, &Url::parse("https://x.com/app/manifest.json").unwrap());
        assert_eq!(leads[0].url, "https://x.com/i-512.png");
        assert!(leads[0].maskable);
        assert_eq!(leads[1].url, "https://x.com/app/i-192.png");
        assert!(!leads[1].maskable);
    }

    #[test]
    fn scoring_order() {
        let svg = score(Format::Svg, 32, 32, Origin::Html, "icon", 0, false);
        let mask = score(Format::Svg, 16, 16, Origin::Html, "mask-icon", 0, false);
        let png180 = score(Format::Png, 180, 180, Origin::Html, "apple-touch-icon", 180, false);
        let ico32 = score(Format::Ico, 32, 32, Origin::Root, "icon", 0, false);
        let service256 = score(Format::Png, 256, 256, Origin::Service, "google", 0, false);
        let maskable512 = score(Format::Png, 512, 512, Origin::Manifest, "manifest-icon", 512, true);
        let banner = score(Format::Png, 1200, 630, Origin::OpenGraph, "og", 0, false);
        assert!(svg > png180 && png180 > service256 && service256 > ico32);
        assert!(png180 > mask);
        assert!(maskable512 < score(Format::Png, 512, 512, Origin::Manifest, "manifest-icon", 512, false));
        assert!(banner < 0.0);
        assert!(score(Format::Png, 10, 10, Origin::Html, "icon", 0, false) < 0.0);
        let service64 = score(Format::Png, 64, 64, Origin::Service, "google", 0, false);
        assert!(service64 < 0.0);
        assert!(keep_candidate(service64, 64, 64, Origin::Service));
        assert!(!keep_candidate(banner, 1200, 630, Origin::OpenGraph));
        assert!(!keep_candidate(-100.0, 10, 10, Origin::Service));
    }

    #[test]
    fn data_uri() {
        let (b, ct) = decode_data_uri("data:image/svg+xml,%3Csvg%3E%3C/svg%3E").unwrap();
        assert_eq!(ct, "image/svg+xml");
        assert_eq!(b, b"<svg></svg>");
        let (b, _) = decode_data_uri("data:image/png;base64,aGk=").unwrap();
        assert_eq!(b, b"hi");
    }
}
