use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use scraper::{Html, Selector};
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::domain;
use crate::net::{Net, ACCEPT_HTML};

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SiteSuggestion {
    pub title: String,
    pub domain: String,
    pub url: String,
    pub site_name: String,
    pub exact: bool,
}

const NOISY: [&str; 16] = [
    "apps.microsoft.com",
    "wikipedia.org",
    "reddit.com",
    "youtube.com",
    "linkedin.com",
    "play.google.com",
    "apps.apple.com",
    "facebook.com",
    "instagram.com",
    "crunchbase.com",
    "scamadviser.com",
    "host.io",
    "downforeveryoneorjustme.com",
    "gridinsoft.com",
    "t.co",
    "x.com",
];
const PARKED_MARKERS: [&str; 14] = [
    "domain is for sale",
    "this domain may be for sale",
    "buy this domain",
    "domain for sale",
    "hugedomains",
    "sedoparking",
    "sedo.com",
    "afternic",
    "dan.com",
    "parkingcrew",
    "bodis.com",
    "godaddy.com/forsale",
    "abovedomains",
    "forsale.min.js",
];
const PROBE_TLDS: [&str; 20] = [
    "com", "ai", "io", "app", "com.br", "org", "dev", "net", "co", "xyz", "me", "site", "online", "tech", "cloud", "pro",
    "info", "cc", "so", "gg",
];

fn slug(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Resolves DuckDuckGo `uddg=` redirects into the real site URL.
fn real_url(href: &str) -> Option<Url> {
    let abs = if href.starts_with("//") { format!("https:{href}") } else { href.to_string() };
    let u = Url::parse(&abs).or_else(|_| Url::parse(&format!("https://duckduckgo.com{abs}"))).ok()?;
    if let Some((_, v)) = u.query_pairs().find(|(k, _)| k == "uddg") {
        return Url::parse(&v).ok();
    }
    matches!(u.scheme(), "http" | "https").then_some(u)
}

pub fn parse_ddg(html: &str) -> Vec<(String, Url)> {
    let doc = Html::parse_document(html);
    let mut out = Vec::new();
    for selector in ["a.result__a", "a.result-link"] {
        let sel = Selector::parse(selector).expect("static selector");
        for a in doc.select(&sel) {
            let Some(u) = a.value().attr("href").and_then(real_url) else { continue };
            let title = a.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
            out.push((title, u));
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

fn to_suggestion(title: &str, u: &Url, q_slug: &str) -> Option<SiteSuggestion> {
    let host = u.host_str()?.to_ascii_lowercase();
    if host.contains("duckduckgo.com") {
        return None;
    }
    let (site_name, _) = domain::split_domain(&host);
    Some(SiteSuggestion {
        title: if title.is_empty() { site_name.clone() } else { title.to_string() },
        domain: host.clone(),
        url: format!("{}://{host}", u.scheme()),
        exact: slug(&site_name) == q_slug,
        site_name,
    })
}

fn is_parked(body: &str) -> bool {
    let low = body.to_lowercase();
    PARKED_MARKERS.iter().any(|m| low.contains(m))
}

fn visible_text_len(html: &str) -> usize {
    let low = html.to_ascii_lowercase();
    let mut text = String::new();
    let mut rest = low.as_str();
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let skip_until = if after.starts_with("script") {
            "</script>"
        } else if after.starts_with("style") {
            "</style>"
        } else {
            ">"
        };
        rest = match after.find(skip_until) {
            Some(i) => &after[i + skip_until.len()..],
            None => "",
        };
    }
    text.push_str(rest);
    text.split_whitespace().map(str::len).sum()
}

/// Parking pages, registrar placeholders and bot-check walls are not the site the user asked for.
fn is_placeholder(title: &str, host: &str, body: &str) -> bool {
    if is_parked(body) || is_parked(title) {
        return true;
    }
    let low = body.to_ascii_lowercase();
    let title_low = title.to_ascii_lowercase();
    const WALLS: [&str; 5] = ["validate the user", "click here to enter", "htttrack.com", "domain registered at", "safenames"];
    if WALLS.iter().any(|m| low.contains(m) || title_low.contains(m)) {
        return true;
    }
    let host = host.trim_start_matches("www.").to_ascii_lowercase();
    let bare_title = title_low == host || title_low == format!("www.{host}");
    bare_title && visible_text_len(body) < 80
}

/// The page title is the brand itself, not a directory listing that only mentions the domain.
pub fn brand_title(title: &str, query: &str) -> bool {
    let q = slug(query);
    !q.is_empty() && slug(title) == q
}

/// Hostnames written in a search result title, such as `cantrustai.xyz` inside "cantrustai.xyz (CanTrustAI)".
fn domains_in_text(text: &str) -> Vec<String> {
    let low = text.to_ascii_lowercase();
    let bytes = low.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'.') {
            i += 1;
        }
        let token = low[start..i].trim_matches('.');
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() < 2 || parts.iter().any(|p| p.is_empty() || p.starts_with('-') || p.ends_with('-')) {
            continue;
        }
        let tld = parts[parts.len() - 1];
        if tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()) {
            out.push(token.to_string());
        }
    }
    out
}

fn name_matches(host: &str, q_slug: &str) -> bool {
    if q_slug.is_empty() {
        return false;
    }
    let (site_name, _) = domain::split_domain(host);
    let name = slug(&site_name);
    name == q_slug || name.contains(q_slug)
}

async fn probe_host(net: Arc<Net>, host: String, cancel: CancellationToken) -> Option<(String, Url)> {
    let f = net.get(&format!("https://{host}/"), ACCEPT_HTML, Duration::from_millis(3500), &cancel).await.ok()?;
    if f.status >= 500 {
        return None;
    }
    let body = f.text();
    let u = Url::parse(&f.url).ok()?;
    let final_host = u.host_str()?.to_string();
    let title = scraper::Html::parse_document(&body)
        .select(&Selector::parse("title").expect("static selector"))
        .next()
        .map(|t| t.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| final_host.clone());
    if is_placeholder(&title, &final_host, &body) {
        return None;
    }
    Some((title, u))
}

fn rank(s: &SiteSuggestion, q_slug: &str) -> (u8, u8, u8) {
    let name = slug(&s.site_name);
    let exact = if name == q_slug { 0 } else if !q_slug.is_empty() && name.contains(q_slug) { 1 } else { 2 };
    let title = if slug(&s.title) == q_slug { 0 } else if slug(&s.title).contains(q_slug) { 1 } else { 2 };
    let noisy = NOISY.iter().any(|n| s.domain.ends_with(n)) as u8;
    (noisy, exact, title)
}

fn push_unique(urls: &mut Vec<String>, url: String) {
    if !urls.iter().any(|seen| seen == &url) {
        urls.push(url);
    }
}

/// Icon URLs first, in page order. Social preview images come last: inserting them at the front
/// reversed the list and made a tall `og:image` photo win over the real favicon.
fn preview_urls(host: &str, leads: &[crate::discover::Lead]) -> Vec<String> {
    let mut urls = Vec::new();
    let mut social = Vec::new();
    for lead in leads {
        if lead.origin == crate::discover::Origin::OpenGraph {
            push_unique(&mut social, lead.url.clone());
        } else {
            push_unique(&mut urls, lead.url.clone());
        }
    }
    for url in [
        format!("https://{host}/favicon.ico"),
        format!("https://{host}/apple-touch-icon.png"),
        format!("https://www.google.com/s2/favicons?domain={host}&sz=64"),
        format!("https://icons.duckduckgo.com/ip3/{host}.ico"),
    ] {
        push_unique(&mut urls, url);
    }
    for url in social {
        push_unique(&mut urls, url);
    }
    urls
}

fn preview_shape_ok(width: u32, height: u32) -> bool {
    let short = width.min(height);
    let long = width.max(height);
    short >= 12 && long as f32 / short.max(1) as f32 <= 1.45
}

/// Small preview of a site's icon, fetched before the user commits to the full download.
pub async fn quick_preview(net: Arc<Net>, host: &str, cancel: CancellationToken) -> Option<String> {
    let host = host.trim().trim_start_matches("https://").trim_start_matches("http://").split('/').next()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let timeout = Duration::from_secs(4);
    let mut leads = Vec::new();
    if let Ok(page) = net.get(&format!("https://{host}/"), ACCEPT_HTML, timeout, &cancel).await {
        if page.ok() {
            if let Ok(page_url) = Url::parse(&page.url) {
                leads = crate::discover::parse_html(&page.text(), &page_url).leads;
            }
        }
    }
    for url in preview_urls(&host, &leads) {
        if cancel.is_cancelled() {
            return None;
        }
        let Ok(f) = net.get(&url, crate::net::ACCEPT_IMAGE, timeout, &cancel).await else { continue };
        if !f.ok() || f.body.len() < 16 {
            continue;
        }
        let body = f.body.clone();
        let ct = f.content_type.clone();
        let url2 = url.clone();
        let rendered = tokio::task::spawn_blocking(move || {
            let decoded = crate::imaging::decode(&body, &ct, &url2).ok()?;
            if !preview_shape_ok(decoded.width, decoded.height) {
                return None;
            }
            let frame = crate::imaging::render_frame(&decoded, 48, &crate::imaging::Adjust::default());
            Some(crate::imaging::png_data_url(&frame))
        })
        .await
        .ok()
        .flatten();
        if rendered.is_some() {
            return rendered;
        }
    }
    None
}

/// Turns a plain name ("Perplexity") into likely official sites.
pub async fn search_sites(net: Arc<Net>, query: &str, max: usize, cancel: CancellationToken) -> Vec<SiteSuggestion> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_slug = slug(q);
    let timeout = Duration::from_secs(7);

    let probes = futures::future::join_all(PROBE_TLDS.iter().filter(|_| q_slug.len() >= 2).map(|tld| {
        probe_host(net.clone(), format!("{q_slug}.{tld}"), cancel.clone())
    }));

    let form = [("q", q)];
    let ddg = async {
        let mut results: Vec<(String, Url)> = match net.post_form("https://html.duckduckgo.com/html/", &form, timeout, &cancel).await {
            Ok(f) if f.ok() => parse_ddg(&f.text()),
            _ => Vec::new(),
        };
        if results.is_empty() && !cancel.is_cancelled() {
            let lite = format!(
                "https://lite.duckduckgo.com/lite/?q={}",
                url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()
            );
            if let Ok(f) = net.get(&lite, ACCEPT_HTML, timeout, &cancel).await {
                results = parse_ddg(&f.text());
            }
        }
        results
    };
    let (results, probe_res) = tokio::join!(ddg, probes);

    let mut mentioned = HashSet::new();
    if domain::is_likely_url(q) {
        if let Some(host) = domain::normalize_url(q).and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase())) {
            mentioned.insert(host);
        }
    }
    for (title, u) in &results {
        for host in domains_in_text(title).into_iter().chain(u.host_str().map(|h| h.to_ascii_lowercase())) {
            if name_matches(&host, &q_slug) {
                mentioned.insert(host);
            }
        }
    }
    let probed: HashSet<String> = PROBE_TLDS.iter().map(|tld| format!("{q_slug}.{tld}")).collect();
    let extra = futures::future::join_all(
        mentioned
            .into_iter()
            .filter(|host| !probed.contains(host))
            .map(|host| probe_host(net.clone(), host, cancel.clone())),
    )
    .await;

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (title, u) in results.iter().chain(probe_res.iter().flatten()).chain(extra.iter().flatten()) {
        let Some(s) = to_suggestion(title, u, &q_slug) else { continue };
        if is_parked(title) {
            continue;
        }
        let (_, apex) = domain::split_domain(&s.domain);
        let key = if apex.is_empty() { s.domain.clone() } else { apex };
        if seen.insert(key) {
            out.push(s);
        }
    }

    let checks = futures::future::join_all(out.iter().enumerate().filter(|(_, s)| s.exact || name_matches(&s.domain, &q_slug)).map(|(i, s)| {
        let net = net.clone();
        let cancel = cancel.clone();
        let host = s.domain.clone();
        async move {
            let parked = match net.get(&format!("https://{host}/"), ACCEPT_HTML, Duration::from_millis(3500), &cancel).await {
                Ok(f) if f.status >= 500 => true,
                Ok(f) if f.status < 500 => {
                    let body = f.text();
                    let title = scraper::Html::parse_document(&body)
                        .select(&Selector::parse("title").expect("static selector"))
                        .next()
                        .map(|t| t.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "))
                        .unwrap_or_default();
                    let final_host = Url::parse(&f.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or(host);
                    is_placeholder(&title, &final_host, &body)
                }
                _ => false,
            };
            (i, parked)
        }
    }))
    .await;
    let mut drop = vec![false; out.len()];
    for (i, parked) in checks {
        drop[i] = parked;
    }
    let mut kept = Vec::new();
    for (i, s) in out.into_iter().enumerate() {
        if !drop[i] {
            kept.push(s);
        }
    }
    kept.sort_by_key(|s| rank(s, &q_slug));
    kept.truncate(max);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddg_parsing() {
        let html = r#"<div><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.perplexity.ai%2F&rut=x">Perplexity <b>AI</b></a>
        <a class="result__a" href="https://en.wikipedia.org/wiki/Perplexity">Perplexity - Wikipedia</a></div>"#;
        let r = parse_ddg(html);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].0, "Perplexity AI");
        assert_eq!(r[0].1.host_str(), Some("www.perplexity.ai"));
    }

    #[test]
    fn ranking() {
        let q = slug("Perplexity");
        let wiki = to_suggestion("w", &Url::parse("https://en.wikipedia.org/x").unwrap(), &q).unwrap();
        let site = to_suggestion("p", &Url::parse("https://www.perplexity.ai/").unwrap(), &q).unwrap();
        assert!(site.exact);
        assert!(rank(&site, &q) < rank(&wiki, &q));
        assert!(is_parked("<h1>This domain is for sale!</h1>"));
        assert!(is_parked(r#"<script src="https://assets.abovedomains.com/javascript/forsale.min.js"></script>"#));
        let wall = "<html><head><title>cantrustai.com</title></head><body><a>Click here to enter</a><script>const x=1</script></body></html>";
        assert!(is_placeholder("cantrustai.com", "cantrustai.com", wall));
        assert!(!is_placeholder("CanTrustAI", "cantrustai.xyz", "<html><head><title>CanTrustAI</title></head><body><h1>CanTrustAI</h1><p>Trusted agents for real work.</p></body></html>"));
        assert!(brand_title("CanTrustAI", "CanTrustAI"));
        assert!(brand_title("Perplexity", "perplexity"));
    }

    #[test]
    fn title_domains() {
        let found = domains_in_text("cantrustai.xyz (CanTrustAI) - host.io");
        assert!(found.iter().any(|d| d == "cantrustai.xyz"));
        assert!(found.iter().any(|d| d == "host.io"));
        assert!(name_matches("cantrustai.xyz", "cantrustai"));
        assert!(!name_matches("cantrust.ai", "cantrustai"));
    }

    #[test]
    fn preview_prefers_declared_icons_over_social_image() {
        let leads = crate::discover::parse_html(
            r#"<link rel="icon" href="/fmark-150.png"><link rel="icon" href="/fmark-300.png"><link rel="apple-touch-icon" href="/fmark-300.png"><meta property="og:image" content="https://cdn.example/photo.jpg">"#,
            &Url::parse("https://www.oneforma.com/").unwrap(),
        )
        .leads;
        let urls = preview_urls("www.oneforma.com", &leads);
        assert_eq!(urls[0], "https://www.oneforma.com/fmark-150.png");
        assert_eq!(urls[1], "https://www.oneforma.com/fmark-300.png");
        let photo = urls.iter().position(|u| u.ends_with("photo.jpg")).unwrap();
        let icon = urls.iter().position(|u| u.ends_with("fmark-150.png")).unwrap();
        assert!(icon < photo, "social photo must not be tried before the favicon: {urls:?}");
        assert!(!preview_shape_ok(382, 699));
        assert!(preview_shape_ok(150, 150));
    }
}
