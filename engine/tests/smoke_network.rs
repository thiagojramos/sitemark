//! Live network checks: `cargo test -p engine --test smoke_network -- --ignored --nocapture`

use std::sync::Arc;
use std::time::Instant;

use engine::discover::{fetch_site, Emit, FetchOptions};
use engine::net::Net;
use engine::imaging::{self, Adjust};
use engine::search::{quick_preview, search_sites};
use tokio_util::sync::CancellationToken;

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn fetch_real_sites() {
    let net = Arc::new(Net::new(24).unwrap());
    for site in ["github.com", "cloudflare.com", "perplexity.ai", "mercadopago.com.br", "linear.app"] {
        let t0 = Instant::now();
        let noop: Emit = Arc::new(|_| {});
        let r = fetch_site(net.clone(), site, FetchOptions::default(), CancellationToken::new(), noop, None).await.unwrap();
        let best = r.candidates.first().expect("at least one candidate");
        println!(
            "{site:>20}: {:>5} ms, {} candidatos, melhor = {} {}x{} ({}) {}",
            t0.elapsed().as_millis(),
            r.candidates.len(),
            best.decoded.format.label(),
            best.decoded.width,
            best.decoded.height,
            best.origin.label(),
            best.url
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn fetch_cantrustai() {
    let net = Arc::new(Net::new(24).unwrap());
    let emit: Emit = Arc::new(|ev| {
        if let engine::discover::FetchEvent::Attempt { attempt } = ev {
            println!("attempt ok={} {} {} — {}", attempt.ok, attempt.origin, attempt.url, attempt.detail);
        }
    });
    let r = fetch_site(
        net,
        "https://cantrustai.xyz/",
        FetchOptions::default(),
        CancellationToken::new(),
        emit,
        None,
    )
    .await
    .unwrap();
    println!("candidates={} cancelled={} ms={}", r.candidates.len(), r.cancelled, r.elapsed_ms);
    for c in &r.candidates {
        println!(
            "  {} {}x{} score={} {}",
            c.decoded.format.label(),
            c.decoded.width,
            c.decoded.height,
            c.score,
            c.url
        );
    }
    assert!(!r.candidates.is_empty(), "cantrustai.xyz should yield at least one icon");
    let best = &r.candidates[0];
    let transparent = best.decoded.master.pixels().filter(|p| p[3] < 16).count();
    assert!(
        transparent * 20 > best.decoded.master.pixels().len(),
        "best CanTrustAI icon should keep the transparent background, got {} {}",
        best.decoded.format.label(),
        best.url
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn search_cantrustai() {
    let net = Arc::new(Net::new(24).unwrap());
    for q in ["CanTrustAI", "cantrustai", "cantrustai.xyz", "CanTrust AI"] {
        let t0 = Instant::now();
        let r = search_sites(net.clone(), q, 8, CancellationToken::new()).await;
        println!("query={q:?} {} ms count={}", t0.elapsed().as_millis(), r.len());
        for s in &r {
            println!("  {} {} exact={}", s.domain, s.title, s.exact);
        }
        if q != "cantrustai.xyz" {
            assert!(
                r.iter().any(|s| s.domain == "cantrustai.xyz" || s.domain.ends_with(".cantrustai.xyz")),
                "search for {q} should include cantrustai.xyz, got {:?}",
                r.iter().map(|s| s.domain.as_str()).collect::<Vec<_>>()
            );
        }
        assert!(
            r.iter().all(|s| s.domain != "cantrustai.com"),
            "parked cantrustai.com should not be suggested"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn search_by_name() {
    let net = Arc::new(Net::new(24).unwrap());
    let t0 = Instant::now();
    let r = search_sites(net, "Perplexity", 6, CancellationToken::new()).await;
    println!("{} ms: {:#?}", t0.elapsed().as_millis(), r);
    assert!(r.iter().any(|s| s.domain.contains("perplexity")));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn search_oneforma() {
    let net = Arc::new(Net::new(24).unwrap());
    let found = search_sites(net.clone(), "OneForma", 8, CancellationToken::new()).await;
    println!(
        "oneforma search: {:?}",
        found.iter().map(|s| format!("{} | {} | {}", s.domain, s.title, s.site_name)).collect::<Vec<_>>()
    );
    for s in &found {
        let preview = quick_preview(net.clone(), &s.domain, CancellationToken::new()).await;
        println!("preview {} => {}", s.domain, preview.as_ref().map(|p| p.len()).unwrap_or(0));
        if let Some(data) = preview {
            let b64 = data.split(',').nth(1).unwrap_or("");
            let bytes = base64_decode(b64);
            let path = std::env::temp_dir().join(format!("oneforma-preview-{}.png", s.domain.replace('.', "_")));
            std::fs::write(&path, &bytes).unwrap();
            println!("wrote {}", path.display());
            if s.domain.contains("oneforma.com") && !s.domain.contains("com.br") {
                let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
                let opaque: Vec<_> = img.pixels().filter(|p| p[3] > 200).collect();
                let dark = opaque.iter().filter(|p| (p[0] as u16 + p[1] as u16 + p[2] as u16) < 80).count();
                println!("oneforma preview dark={dark}/{}", opaque.len());
                assert!(opaque.len() > 40 && dark * 10 >= opaque.len() * 8, "oneforma.com preview should be the dark favicon, not a photo");
            }
        }
    }
    assert!(found.iter().any(|s| s.domain.contains("oneforma.com")), "search should include oneforma.com, got {found:?}");
}

fn base64_decode(input: &str) -> Vec<u8> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::new();
    let bytes: Vec<u8> = input.bytes().filter(|b| *b != b'\n' && *b != b'\r').collect();
    for chunk in bytes.chunks(4) {
        let a = val(chunk[0]).unwrap_or(0);
        let b = chunk.get(1).copied().and_then(val).unwrap_or(0);
        let c = chunk.get(2).copied().and_then(val);
        let d = chunk.get(3).copied().and_then(val);
        out.push((a << 2) | (b >> 4));
        if let Some(c) = c {
            out.push((b << 4) | (c >> 2));
            if let Some(d) = d {
                out.push((c << 6) | d);
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn fetch_pcgamingwiki() {
    let net = Arc::new(Net::new(24).unwrap());
    let emit: Emit = Arc::new(|ev| {
        if let engine::discover::FetchEvent::Attempt { attempt } = ev {
            println!("attempt ok={} {} {} — {}", attempt.ok, attempt.origin, attempt.url, attempt.detail);
        }
    });
    let r = fetch_site(
        net,
        "https://www.pcgamingwiki.com",
        FetchOptions::default(),
        CancellationToken::new(),
        emit,
        None,
    )
    .await
    .unwrap();
    println!("candidates={} cancelled={} {} ms", r.candidates.len(), r.cancelled, r.elapsed_ms);
    for c in &r.candidates {
        println!(
            "  {} {}x{} score={} {}",
            c.decoded.format.label(),
            c.decoded.width,
            c.decoded.height,
            c.score,
            c.url
        );
    }
    let best = r.candidates.first().expect("pcgamingwiki should yield at least one icon");
    assert!(best.decoded.width >= 32 && best.decoded.height >= 32);
    assert!(best.url.contains("pcgamingwiki") || best.url.contains("google.com") || best.url.contains("duckduckgo.com") || best.url.contains("icon.horse"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn fetch_oneforma() {
    let net = Arc::new(Net::new(24).unwrap());
    let emit: Emit = Arc::new(|ev| {
        if let engine::discover::FetchEvent::Attempt { attempt } = ev {
            println!("attempt ok={} {} {} — {}", attempt.ok, attempt.origin, attempt.url, attempt.detail);
        }
    });
    let r = fetch_site(net, "https://www.oneforma.com/", FetchOptions::default(), CancellationToken::new(), emit, None)
        .await
        .unwrap();
    println!("candidates={}", r.candidates.len());
    for c in &r.candidates {
        let dark = c.decoded.master.pixels().filter(|p| p[3] > 200 && (p[0] as u16 + p[1] as u16 + p[2] as u16) < 80).count();
        let opaque = c.decoded.master.pixels().filter(|p| p[3] > 200).count();
        println!(
            "  {} {}x{} score={} dark={dark}/{opaque} misplaced={} {}",
            c.decoded.format.label(),
            c.decoded.width,
            c.decoded.height,
            c.score,
            imaging::content_is_misplaced(&c.decoded.master),
            c.url
        );
    }
    assert!(!r.candidates.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn reshax_icon_and_search() {
    let net = Arc::new(Net::new(24).unwrap());
    let preview = quick_preview(net.clone(), "reshax.com", CancellationToken::new()).await;
    assert!(preview.as_ref().is_some_and(|p| p.starts_with("data:image/png")), "reshax.com preview missing");

    let found = search_sites(net.clone(), "reshax", 8, CancellationToken::new()).await;
    println!("reshax search: {:?}", found.iter().map(|s| s.domain.as_str()).collect::<Vec<_>>());
    assert!(found.iter().any(|s| s.domain.contains("reshax.com")), "search should include reshax.com");
    assert!(found.iter().all(|s| s.domain != "reshax.org"), "dead reshax.org should not be suggested");

    let icon = net
        .get(
            "https://reshax.com/uploads/monthly_2023_10/android-chrome-512x512.png",
            engine::net::ACCEPT_IMAGE,
            std::time::Duration::from_secs(8),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let decoded = imaging::decode(&icon.body, &icon.content_type, "reshax.png").unwrap();
    assert!(imaging::content_is_misplaced(&decoded.master));
    let frame = imaging::render_frame(&decoded, 64, &Adjust::default());
    let mut minx = 64;
    let mut maxx = 0;
    for (x, _, p) in frame.enumerate_pixels() {
        if p[3] > 16 {
            minx = minx.min(x);
            maxx = maxx.max(x);
        }
    }
    let center = (minx + maxx) as f32 / 2.0;
    println!("reshax content x={minx}-{maxx} center={center}");
    assert!((center - 31.5).abs() < 6.0, "reshax logo should be centered, center={center}");
}
