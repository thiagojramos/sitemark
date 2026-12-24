use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::discover::{self, Candidate, FetchOptions};
use crate::imaging::{self, Adjust};
use crate::net::Net;
use crate::search::{self, SiteSuggestion};
use crate::storage::{self, ConflictPolicy, HistoryEntry, SaveOutcome};
use crate::{domain, save_candidate};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchItem {
    pub index: usize,
    pub input: String,
    /// Forces a specific site URL (chosen by the user among suggestions) while keeping `input` as the file name.
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum BatchStatus {
    Searching,
    Fetching,
    Saved,
    Skipped,
    Failed,
    NeedsChoice,
    Cancelled,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchEvent {
    pub index: usize,
    pub status: BatchStatus,
    pub message: String,
    pub file_name: Option<String>,
    pub path: Option<String>,
    pub thumb: Option<String>,
    pub suggestions: Vec<SiteSuggestion>,
}

impl BatchEvent {
    fn new(index: usize, status: BatchStatus, message: impl Into<String>) -> Self {
        Self { index, status, message: message.into(), file_name: None, path: None, thumb: None, suggestions: Vec::new() }
    }
}

#[derive(Clone)]
pub struct BatchConfig {
    pub dir: PathBuf,
    pub app_dir: PathBuf,
    pub policy: ConflictPolicy,
    pub adjust: Adjust,
    pub parallel: usize,
    pub fetch: FetchOptions,
}

pub type BatchEmit = Arc<dyn Fn(BatchEvent) + Send + Sync>;

pub async fn run_batch(net: Arc<Net>, items: Vec<BatchItem>, cfg: BatchConfig, cancel: CancellationToken, emit: BatchEmit) {
    let parallel = cfg.parallel.clamp(1, 12);
    futures::stream::iter(items)
        .for_each_concurrent(parallel, |item| {
            let (net, cfg, cancel, emit) = (net.clone(), cfg.clone(), cancel.clone(), emit.clone());
            async move {
                let index = item.index;
                let ev = if cancel.is_cancelled() {
                    BatchEvent::new(index, BatchStatus::Cancelled, "Cancelado")
                } else {
                    run_one(net, item, &cfg, &cancel, &emit).await
                };
                emit(ev);
            }
        })
        .await;
}

async fn run_one(net: Arc<Net>, item: BatchItem, cfg: &BatchConfig, cancel: &CancellationToken, emit: &BatchEmit) -> BatchEvent {
    let index = item.index;
    let input = item.input.trim().to_string();
    let typed_name = !domain::is_likely_url(&input);

    let url = match item.url.clone() {
        Some(u) => u,
        None if !typed_name => input.clone(),
        None => {
            emit(BatchEvent::new(index, BatchStatus::Searching, "Procurando o site oficial…"));
            let found = search::search_sites(net.clone(), &input, 5, cancel.clone()).await;
            if cancel.is_cancelled() {
                return BatchEvent::new(index, BatchStatus::Cancelled, "Cancelado");
            }
            let strong: Vec<_> = found.iter().filter(|s| s.exact && search::brand_title(&s.title, &input)).cloned().collect();
            let exact: Vec<_> = found.iter().filter(|s| s.exact).cloned().collect();
            match strong.as_slice() {
                [only] => only.url.clone(),
                [] => match exact.as_slice() {
                    [only] => only.url.clone(),
                    [] if found.is_empty() => return BatchEvent::new(index, BatchStatus::Failed, "Nenhum site encontrado para este nome"),
                    _ => {
                        let mut ev = BatchEvent::new(index, BatchStatus::NeedsChoice, "Vários sites possíveis: escolha um");
                        ev.suggestions = found;
                        return ev;
                    }
                },
                _ => {
                    let mut ev = BatchEvent::new(index, BatchStatus::NeedsChoice, "Vários sites possíveis: escolha um");
                    ev.suggestions = strong;
                    return ev;
                }
            }
        }
    };

    emit(BatchEvent::new(index, BatchStatus::Fetching, format!("Baixando ícones de {url}…")));
    let noop: discover::Emit = Arc::new(|_| {});
    let result = match discover::fetch_site(net, &url, cfg.fetch.clone(), cancel.clone(), noop, None).await {
        Ok(r) => r,
        Err(e) => return BatchEvent::new(index, BatchStatus::Failed, e.to_string()),
    };
    if result.cancelled {
        return BatchEvent::new(index, BatchStatus::Cancelled, "Cancelado");
    }
    let Some(best) = result.candidates.first().cloned() else {
        return BatchEvent::new(index, BatchStatus::Failed, "Nenhum favicon encontrado (site inacessível ou bloqueado)");
    };
    let stem = if typed_name { domain::sanitize_filename(&input) } else { result.site_name.clone() };

    let (dir, adjust, policy) = (cfg.dir.clone(), cfg.adjust.clone(), cfg.policy);
    let best2 = best.clone();
    let saved = tokio::task::spawn_blocking(move || save_candidate(&best2, &dir, &stem, &adjust, policy, false))
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))
        .and_then(|r| r);

    let mut ev = match saved {
        Err(e) => return BatchEvent::new(index, BatchStatus::Failed, e.to_string()),
        Ok(SaveOutcome::Saved { path, file_name, replaced, .. }) => {
            record_history(cfg, &best, &path, &file_name, &url);
            let mut ev = BatchEvent::new(
                index,
                BatchStatus::Saved,
                format!("{} {}×{}{}", best.decoded.format.label(), best.decoded.width, best.decoded.height, if replaced { " (substituído, backup em Originais)" } else { "" }),
            );
            ev.file_name = Some(file_name);
            ev.path = Some(path);
            ev
        }
        Ok(SaveOutcome::Skipped { file_name, existing } | SaveOutcome::Conflict { file_name, existing }) => {
            let mut ev = BatchEvent::new(index, BatchStatus::Skipped, "Já existe; pulado pela política \"Perguntar\"");
            ev.file_name = Some(file_name);
            ev.path = Some(existing);
            ev
        }
    };
    ev.thumb = Some(best.thumb.clone());
    ev
}

pub fn record_history(cfg: &BatchConfig, cand: &Candidate, path: &str, file_name: &str, site: &str) {
    let thumb = imaging::png_data_url(&imaging::render_frame(&cand.decoded, 48, &cfg.adjust));
    let _ = storage::push_history(
        &cfg.app_dir,
        HistoryEntry {
            id: discover::next_id() ^ storage::now_ms(),
            file_name: file_name.to_string(),
            path: path.to_string(),
            site: site.to_string(),
            source_url: cand.url.clone(),
            format: cand.decoded.format.label().to_string(),
            saved_at: storage::now_ms(),
            thumb,
        },
    );
}
