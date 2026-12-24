//! Live network checks: `cargo test -p engine --test smoke_network -- --ignored --nocapture`

use std::sync::Arc;
use std::time::Instant;

use engine::discover::{fetch_site, Emit, FetchOptions};
use engine::net::Net;
use engine::search::search_sites;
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
