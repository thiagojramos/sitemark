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

const NOISY: [&str; 10] = [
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
];
const PARKED_MARKERS: [&str; 12] = [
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
];
const PROBE_TLDS: [&str; 9] = ["com", "ai", "io", "app", "com.br", "org", "dev", "net", "co"];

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

fn rank(s: &SiteSuggestion, q_slug: &str) -> (u8, u8) {
    let name = slug(&s.site_name);
    let exact = if name == q_slug { 0 } else if !q_slug.is_empty() && name.contains(q_slug) { 1 } else { 2 };
    let noisy = NOISY.iter().any(|n| s.domain.ends_with(n)) as u8;
    (noisy, exact)
}

/// Turns a plain name ("Perplexity") into likely official sites.
pub async fn search_sites(net: Arc<Net>, query: &str, max: usize, cancel: CancellationToken) -> Vec<SiteSuggestion> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let q_slug = slug(q);
    let timeout = Duration::from_secs(7);

    let probe_cancel = cancel.child_token();
    let probes = tokio::spawn(futures::future::join_all(PROBE_TLDS.iter().filter(|_| q_slug.len() >= 2).map(|tld| {
        let net = net.clone();
        let cancel = probe_cancel.clone();
        let domain = format!("{q_slug}.{tld}");
        async move {
            let f = net.get(&format!("https://{domain}/"), ACCEPT_HTML, Duration::from_millis(3500), &cancel).await.ok()?;
            if f.status >= 500 || is_parked(&f.text()) {
                return None;
            }
            let u = Url::parse(&f.url).ok()?;
            let host = u.host_str()?.to_string();
            let title = scraper::Html::parse_document(&f.text())
                .select(&Selector::parse("title").expect("static selector"))
                .next()
                .map(|t| t.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| host.clone());
            Some((title, u))
        }
    })));

    let form = [("q", q)];
    let mut results: Vec<(String, Url)> = match net.post_form("https://html.duckduckgo.com/html/", &form, timeout, &cancel).await {
        Ok(f) if f.ok() => parse_ddg(&f.text()),
        _ => Vec::new(),
    };
    if results.is_empty() && !cancel.is_cancelled() {
        let lite = format!("https://lite.duckduckgo.com/lite/?q={}", url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>());
        if let Ok(f) = net.get(&lite, ACCEPT_HTML, timeout, &cancel).await {
            results = parse_ddg(&f.text());
        }
    }
    let ddg_has_exact = results.iter().filter_map(|(t, u)| to_suggestion(t, u, &q_slug)).any(|s| s.exact);
    let probe_res: Vec<Option<(String, Url)>> = if ddg_has_exact && results.len() >= 3 {
        probe_cancel.cancel();
        Vec::new()
    } else {
        probes.await.unwrap_or_default()
    };

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (title, u) in results.iter().chain(probe_res.iter().flatten()) {
        let Some(s) = to_suggestion(title, u, &q_slug) else { continue };
        let (_, apex) = domain::split_domain(&s.domain);
        if seen.insert(if apex.is_empty() { s.domain.clone() } else { apex }) {
            out.push(s);
        }
    }
    out.sort_by_key(|s| rank(s, &q_slug));
    out.truncate(max);
    out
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
    }
}
