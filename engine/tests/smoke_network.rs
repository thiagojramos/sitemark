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
async fn search_by_name() {
    let net = Arc::new(Net::new(24).unwrap());
    let t0 = Instant::now();
    let r = search_sites(net, "Perplexity", 6, CancellationToken::new()).await;
    println!("{} ms: {:#?}", t0.elapsed().as_millis(), r);
    assert!(r.iter().any(|s| s.domain.contains("perplexity")));
}
