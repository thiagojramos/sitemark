use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use engine::batch::{self, BatchConfig, BatchEvent, BatchItem};
use engine::discover::{self, Candidate, CandidateInfo, FetchEvent, FetchOptions};
use engine::folder_convert::{self, FolderReport};
use engine::imaging::{self, Adjust, PREVIEW_SIZES};
use engine::net::Net;
use engine::search::{self, SiteSuggestion};
use engine::storage::{self, ConflictPolicy, HistoryEntry, SaveOutcome, Settings};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeBody, Request};
use tauri::State;
use tokio_util::sync::CancellationToken;

const CANDIDATE_CAP: usize = 600;

struct AppState {
    net: RwLock<Arc<Net>>,
    net_connections: Mutex<usize>,
    app_dir: PathBuf,
    settings: Mutex<Settings>,
    candidates: Arc<Mutex<BTreeMap<u64, Arc<Candidate>>>>,
    jobs: Mutex<HashMap<String, CancellationToken>>,
}

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

impl AppState {
    fn net(&self) -> Arc<Net> {
        self.net.read().expect("net lock").clone()
    }

    fn settings(&self) -> Settings {
        self.settings.lock().expect("settings lock").clone()
    }

    fn start_job(&self, id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        if let Some(old) = self.jobs.lock().expect("jobs lock").insert(id.to_string(), token.clone()) {
            old.cancel();
        }
        token
    }

    fn end_job(&self, id: &str) {
        self.jobs.lock().expect("jobs lock").remove(id);
    }

    fn candidates_handle(&self) -> Arc<Mutex<BTreeMap<u64, Arc<Candidate>>>> {
        self.candidates.clone()
    }

    fn candidate(&self, id: u64) -> CmdResult<Arc<Candidate>> {
        self.candidates
            .lock()
            .expect("candidates lock")
            .get(&id)
            .cloned()
            .ok_or_else(|| "Ícone não está mais na memória; busque novamente.".to_string())
    }

    fn batch_config(&self, s: &Settings) -> BatchConfig {
        BatchConfig {
            dir: PathBuf::from(&s.output_dir),
            app_dir: self.app_dir.clone(),
            policy: s.conflict_policy,
            adjust: s.adjust.clone(),
            parallel: s.batch_parallel,
            fetch: FetchOptions { use_services: s.use_services, ..FetchOptions::default() },
        }
    }
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    storage::save_settings(&state.app_dir, &settings).map_err(err)?;
    let normalized = storage::load_settings(&state.app_dir);
    let mut conns = state.net_connections.lock().expect("conn lock");
    if *conns != normalized.max_connections {
        if let Ok(net) = Net::new(normalized.max_connections) {
            *state.net.write().expect("net lock") = Arc::new(net);
            *conns = normalized.max_connections;
        }
    }
    *state.settings.lock().expect("settings lock") = normalized.clone();
    Ok(normalized)
}

#[tauri::command]
fn cancel_job(state: State<'_, AppState>, job_id: String) {
    if let Some(t) = state.jobs.lock().expect("jobs lock").remove(&job_id) {
        t.cancel();
    }
}

#[tauri::command]
fn suggested_stem(input: String) -> String {
    engine::domain::suggested_stem(&input)
}

#[tauri::command]
fn is_url(input: String) -> bool {
    engine::domain::is_likely_url(&input)
}

#[tauri::command]
fn existing_file(state: State<'_, AppState>, stem: String) -> Option<String> {
    let dir = PathBuf::from(state.settings().output_dir);
    let name = format!("{}.ico", engine::domain::clean_stem(&stem));
    storage::find_case_insensitive(&dir, &name).and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

#[tauri::command]
async fn search_sites(state: State<'_, AppState>, job_id: String, query: String) -> CmdResult<Vec<SiteSuggestion>> {
    let token = state.start_job(&job_id);
    let found = search::search_sites(state.net(), &query, 8, token.clone()).await;
    state.end_job(&job_id);
    if token.is_cancelled() {
        return Err("Pesquisa cancelada.".into());
    }
    Ok(found)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchSummary {
    site_name: String,
    host: String,
    apex: String,
    candidates: Vec<CandidateInfo>,
    cancelled: bool,
    elapsed_ms: u64,
}

#[tauri::command]
async fn site_preview(state: State<'_, AppState>, host: String) -> CmdResult<Option<String>> {
    Ok(search::quick_preview(state.net(), &host, CancellationToken::new()).await)
}

#[tauri::command]
async fn fetch_icons(state: State<'_, AppState>, job_id: String, url: String, on_event: Channel<FetchEvent>) -> CmdResult<FetchSummary> {
    let token = state.start_job(&job_id);
    let s = state.settings();
    let opts = FetchOptions { use_services: s.use_services, ..FetchOptions::default() };
    let emit: discover::Emit = Arc::new(move |ev| {
        let _ = on_event.send(ev);
    });
    let store = state.candidates_handle();
    let keep: discover::Keep = Arc::new(move |c| {
        let mut map = store.lock().expect("candidates lock");
        map.insert(c.id, Arc::new(c.clone()));
        while map.len() > CANDIDATE_CAP {
            map.pop_first();
        }
    });
    let result = discover::fetch_site(state.net(), &url, opts, token, emit, Some(keep)).await;
    state.end_job(&job_id);
    let r = result.map_err(err)?;
    Ok(FetchSummary {
        site_name: r.site_name,
        host: r.host,
        apex: r.apex,
        candidates: r.candidates.iter().map(|c| c.info(None)).collect(),
        cancelled: r.cancelled,
        elapsed_ms: r.elapsed_ms,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SizePreview {
    size: u32,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    large: String,
    sizes: Vec<SizePreview>,
}

#[tauri::command]
async fn preview(state: State<'_, AppState>, candidate_id: u64, adjust: Adjust) -> CmdResult<Preview> {
    let c = state.candidate(candidate_id)?;
    tauri::async_runtime::spawn_blocking(move || Preview {
        large: imaging::png_data_url(&imaging::render_frame(&c.decoded, 256, &adjust)),
        sizes: PREVIEW_SIZES
            .iter()
            .map(|&s| SizePreview { size: s, url: imaging::png_data_url(&imaging::render_frame(&c.decoded, s, &adjust)) })
            .collect(),
    })
    .await
    .map_err(err)
}

#[tauri::command]
async fn save_icon(
    state: State<'_, AppState>,
    candidate_id: u64,
    stem: String,
    adjust: Adjust,
    policy: Option<ConflictPolicy>,
    auto: bool,
    site: String,
) -> CmdResult<SaveOutcome> {
    let c = state.candidate(candidate_id)?;
    let s = state.settings();
    let policy = policy.unwrap_or(s.conflict_policy);
    let dir = PathBuf::from(&s.output_dir);
    let stem = if stem.trim().is_empty() { engine::domain::site_name_from_url(&site) } else { stem };
    let (c2, adj2) = (c.clone(), adjust.clone());
    let out = tauri::async_runtime::spawn_blocking(move || engine::save_candidate(&c2, &dir, &stem, &adj2, policy, !auto))
        .await
        .map_err(err)?
        .map_err(err)?;
    if let SaveOutcome::Saved { path, file_name, .. } = &out {
        let mut cfg = state.batch_config(&s);
        cfg.adjust = adjust;
        batch::record_history(&cfg, &c, path, file_name, &site);
    }
    Ok(out)
}

#[tauri::command]
async fn batch_start(state: State<'_, AppState>, job_id: String, items: Vec<BatchItem>, on_event: Channel<BatchEvent>) -> CmdResult<()> {
    let token = state.start_job(&job_id);
    let cfg = state.batch_config(&state.settings());
    let emit: batch::BatchEmit = Arc::new(move |ev| {
        let _ = on_event.send(ev);
    });
    batch::run_batch(state.net(), items, cfg, token, emit).await;
    state.end_job(&job_id);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConvertResult {
    name: String,
    outcome: Option<SaveOutcome>,
    error: Option<String>,
    thumb: Option<String>,
    format: Option<String>,
    size: Option<String>,
}

fn convert_one(state: &AppState, name: &str, bytes: &[u8], policy: Option<ConflictPolicy>) -> ConvertResult {
    let s = state.settings();
    let policy = policy.unwrap_or(s.conflict_policy);
    let dir = PathBuf::from(&s.output_dir);
    match folder_convert::convert_bytes(&dir, name, bytes, &s.adjust, policy, true) {
        Ok((outcome, cand)) => {
            if let SaveOutcome::Saved { path, file_name, .. } = &outcome {
                batch::record_history(&state.batch_config(&s), &cand, path, file_name, "Arquivo local");
            }
            ConvertResult {
                name: name.to_string(),
                outcome: Some(outcome),
                error: None,
                thumb: Some(cand.thumb.clone()),
                format: Some(cand.decoded.format.label().to_string()),
                size: Some(format!("{}×{}", cand.decoded.width, cand.decoded.height)),
            }
        }
        Err(e) => ConvertResult { name: name.to_string(), outcome: None, error: Some(e.to_string()), thumb: None, format: None, size: None },
    }
}

#[tauri::command]
async fn convert_file(state: State<'_, AppState>, request: Request<'_>) -> CmdResult<ConvertResult> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Corpo da requisição inválido".into());
    };
    let header = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).map(|v| percent_encoding::percent_decode_str(v).decode_utf8_lossy().into_owned());
    let name = header("x-name").unwrap_or_else(|| "favicon.png".into());
    let policy = header("x-policy").and_then(|p| serde_json::from_str::<ConflictPolicy>(&format!("\"{p}\"")).ok());
    let bytes = bytes.clone();
    let state_ref: &AppState = &state;
    Ok(tokio::task::block_in_place(|| convert_one(state_ref, &name, &bytes, policy)))
}

#[tauri::command]
async fn convert_paths(state: State<'_, AppState>, paths: Vec<String>, policy: Option<ConflictPolicy>) -> CmdResult<Vec<ConvertResult>> {
    let state_ref: &AppState = &state;
    Ok(tokio::task::block_in_place(|| {
        paths
            .iter()
            .map(|p| {
                let name = Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
                match std::fs::read(p) {
                    Ok(bytes) => convert_one(state_ref, &name, &bytes, policy),
                    Err(e) => ConvertResult { name, outcome: None, error: Some(e.to_string()), thumb: None, format: None, size: None },
                }
            })
            .collect()
    }))
}

#[tauri::command]
async fn process_folder(state: State<'_, AppState>, dir: String) -> CmdResult<FolderReport> {
    let adjust = state.settings().adjust;
    tauri::async_runtime::spawn_blocking(move || folder_convert::process_folder(Path::new(&dir), &adjust))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
fn history_list(state: State<'_, AppState>) -> Vec<HistoryEntry> {
    storage::load_history(&state.app_dir)
}

#[tauri::command]
fn history_remove(state: State<'_, AppState>, id: Option<u64>) -> CmdResult<Vec<HistoryEntry>> {
    storage::remove_history(&state.app_dir, id).map_err(err)
}

#[tauri::command]
fn write_text(path: String, contents: String) -> CmdResult<()> {
    std::fs::write(&path, contents.as_bytes()).map_err(err)
}

#[tauri::command]
fn path_exists(path: String) -> bool {
    Path::new(&path).exists()
}

#[cfg(windows)]
fn explorer(arg: String) -> CmdResult<()> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("explorer").raw_arg(arg).spawn().map(|_| ()).map_err(err)
}

#[cfg(not(windows))]
fn explorer(_arg: String) -> CmdResult<()> {
    Err("Disponível apenas no Windows".into())
}

#[tauri::command]
fn reveal_path(path: String) -> CmdResult<()> {
    if !Path::new(&path).exists() {
        return Err("O arquivo não existe mais.".into());
    }
    explorer(format!("/select,\"{path}\""))
}

#[tauri::command]
fn open_dir(path: String) -> CmdResult<()> {
    std::fs::create_dir_all(&path).map_err(err)?;
    explorer(format!("\"{path}\""))
}

pub fn run() {
    let app_dir = storage::app_dir();
    let settings = storage::load_settings(&app_dir);
    let net = Net::new(settings.max_connections).expect("HTTP client");
    let state = AppState {
        net: RwLock::new(Arc::new(net)),
        net_connections: Mutex::new(settings.max_connections),
        app_dir,
        settings: Mutex::new(settings),
        candidates: Arc::new(Mutex::new(BTreeMap::new())),
        jobs: Mutex::new(HashMap::new()),
    };

    tauri::Builder::default()
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(tauri_plugin_window_state::StateFlags::all() - tauri_plugin_window_state::StateFlags::VISIBLE)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            cancel_job,
            suggested_stem,
            is_url,
            existing_file,
            search_sites,
            site_preview,
            fetch_icons,
            preview,
            save_icon,
            batch_start,
            convert_file,
            convert_paths,
            process_folder,
            history_list,
            history_remove,
            write_text,
            path_exists,
            reveal_path,
            open_dir,
        ])
        .run(tauri::generate_context!())
        .expect("error while running SiteMark");
}
