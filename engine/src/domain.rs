use url::Url;

/// True when the text looks like a link or domain; false when it is just a site/brand name.
pub fn is_likely_url(raw: &str) -> bool {
    let text = raw.trim();
    if text.is_empty() {
        return false;
    }
    if has_scheme(text) {
        return true;
    }
    if text.contains(char::is_whitespace) {
        return false;
    }
    let host = host_part(text);
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    match host.rsplit_once('.') {
        Some((left, tld)) => !left.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_alphanumeric() || c == '-'),
        None => false,
    }
}

fn has_scheme(text: &str) -> bool {
    match text.find("://") {
        Some(idx) if idx > 0 => {
            let scheme = &text[..idx];
            scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        }
        _ => false,
    }
}

fn host_part(text: &str) -> &str {
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    let host = &text[..end];
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    host.split(':').next().unwrap_or(host)
}

/// Normalizes any link or domain typed by the user into an http(s) URL.
pub fn normalize_url(raw: &str) -> Option<Url> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let with_scheme = if has_scheme(text) { text.to_string() } else { format!("https://{text}") };
    let url = Url::parse(&with_scheme).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.host_str()?;
    Some(url)
}

/// Returns (site_name, registrable_domain) for a host such as `sub.siteexemplo.com.br`.
pub fn split_domain(host: &str) -> (String, String) {
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let clean = clean.split(':').next().unwrap_or("").to_string();
    if clean.is_empty() {
        return ("favicon".into(), String::new());
    }
    let is_ip = clean.parse::<std::net::IpAddr>().is_ok() || clean.starts_with('[');
    if is_ip || !clean.contains('.') {
        return (sanitize_filename(&clean), clean);
    }
    let apex = psl::domain_str(&clean).map(str::to_string).unwrap_or_else(|| {
        let labels: Vec<&str> = clean.split('.').collect();
        labels[labels.len().saturating_sub(2)..].join(".")
    });
    let name = apex.split('.').next().unwrap_or(&apex).to_string();
    (sanitize_filename(&name), apex)
}

/// Clean site name from any URL, subdomain or subpath.
pub fn site_name_from_url(raw: &str) -> String {
    normalize_url(raw)
        .and_then(|u| u.host_str().map(|h| split_domain(h).0))
        .unwrap_or_default()
}

/// Removes characters that are invalid in Windows file names.
pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_us = false;
    for c in name.trim().chars() {
        let bad = matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20;
        if bad {
            if !last_us {
                out.push('_');
            }
            last_us = true;
        } else {
            out.push(c);
            last_us = false;
        }
    }
    let trimmed = out.trim_matches(|c| c == '.' || c == ' ').to_string();
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1",
        "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if trimmed.is_empty() {
        "favicon".into()
    } else if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(&trimmed)) {
        format!("{trimmed}_")
    } else {
        trimmed
    }
}

/// File stem for what the user typed: keeps a typed name as-is ("Perplexity"), derives it from a URL otherwise.
pub fn suggested_stem(input: &str) -> String {
    let text = input.trim();
    if text.is_empty() {
        return String::new();
    }
    if is_likely_url(text) {
        return site_name_from_url(text);
    }
    sanitize_filename(text)
}

/// Strips a trailing `.ico` and sanitizes.
pub fn clean_stem(name: &str) -> String {
    let t = name.trim();
    let t = if t.len() > 4 && t[t.len() - 4..].eq_ignore_ascii_case(".ico") { &t[..t.len() - 4] } else { t };
    sanitize_filename(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_detection() {
        assert!(is_likely_url("perplexity.ai"));
        assert!(is_likely_url("sub.siteexemplo.com.br/pagina?x=1"));
        assert!(is_likely_url("https://x.com"));
        assert!(is_likely_url("localhost:3000"));
        assert!(!is_likely_url("Perplexity"));
        assert!(!is_likely_url("Casa do Cidadão"));
        assert!(!is_likely_url("muse.ai app"));
        assert!(!is_likely_url(""));
    }

    #[test]
    fn domain_split() {
        assert_eq!(split_domain("sub.siteexemplo.com.br"), ("siteexemplo".into(), "siteexemplo.com.br".into()));
        assert_eq!(split_domain("www.github.com"), ("github".into(), "github.com".into()));
        assert_eq!(split_domain("user.github.io"), ("user".into(), "user.github.io".into()));
        assert_eq!(split_domain("app.vercel.app").1, "app.vercel.app");
        assert_eq!(split_domain("bbc.co.uk"), ("bbc".into(), "bbc.co.uk".into()));
        assert_eq!(split_domain("192.168.0.1").0, "192.168.0.1");
        assert_eq!(split_domain("localhost").0, "localhost");
    }

    #[test]
    fn names() {
        assert_eq!(site_name_from_url("https://www.perplexity.ai/search?q=1"), "perplexity");
        assert_eq!(suggested_stem("Perplexity"), "Perplexity");
        assert_eq!(suggested_stem("a/b:c"), "a_b_c");
        assert_eq!(sanitize_filename("  ..  "), "favicon");
        assert_eq!(sanitize_filename("CON"), "CON_");
        assert_eq!(clean_stem("Cloudflare.ICO"), "Cloudflare");
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_url("github.com").unwrap().as_str(), "https://github.com/");
        assert!(normalize_url("ftp://x.com").is_none());
        assert!(normalize_url("").is_none());
    }
}
