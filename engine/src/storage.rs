use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::domain;
use crate::imaging::Adjust;

pub const ORIGINALS: &str = "Originais";
const HISTORY_CAP: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictPolicy {
    /// Copy the existing file into `Originais/` and replace it.
    #[default]
    BackupReplace,
    /// Ask the user; unattended saves (auto-save, batch) are skipped.
    Ask,
    /// Never replace: save as `Name_2.ico`.
    Suffix,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub output_dir: String,
    pub auto_save: bool,
    pub conflict_policy: ConflictPolicy,
    pub use_services: bool,
    pub max_connections: usize,
    pub batch_parallel: usize,
    pub theme: String,
    pub font_scale: u32,
    pub adjust: Adjust,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            output_dir: default_output_dir().to_string_lossy().into_owned(),
            auto_save: true,
            conflict_policy: ConflictPolicy::BackupReplace,
            use_services: true,
            max_connections: 24,
            batch_parallel: 6,
            theme: "system".into(),
            font_scale: 100,
            adjust: Adjust::default(),
        }
    }
}

fn default_output_dir() -> PathBuf {
    let preferred = PathBuf::from(r"D:\Downloads\TMP\Favicons");
    if preferred.is_dir() {
        return preferred;
    }
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        return exe_dir;
    }
    dirs::download_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn app_dir() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(std::env::temp_dir);
    let dir = base.join("SiteMark");
    if !dir.exists() {
        for legacy in ["IconeDoSite", "FaviconGrabber"] {
            let old = base.join(legacy);
            if old.is_dir() {
                let _ = fs::rename(&old, &dir);
                break;
            }
        }
    }
    let _ = fs::create_dir_all(&dir);
    dir
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_settings(dir: &Path) -> Settings {
    let mut s: Settings = read_json(&dir.join("settings.json"));
    if s.output_dir.trim().is_empty() || !Path::new(&s.output_dir).is_dir() {
        s.output_dir = default_output_dir().to_string_lossy().into_owned();
    }
    s.max_connections = s.max_connections.clamp(4, 64);
    s.batch_parallel = s.batch_parallel.clamp(1, 12);
    s.font_scale = s.font_scale.clamp(80, 160);
    s
}

pub fn save_settings(dir: &Path, s: &Settings) -> anyhow::Result<()> {
    write_json(&dir.join("settings.json"), s)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: u64,
    pub file_name: String,
    pub path: String,
    pub site: String,
    pub source_url: String,
    pub format: String,
    pub saved_at: u64,
    pub thumb: String,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn load_history(dir: &Path) -> Vec<HistoryEntry> {
    read_json(&dir.join("history.json"))
}

pub fn push_history(dir: &Path, entry: HistoryEntry) -> anyhow::Result<Vec<HistoryEntry>> {
    let mut list = load_history(dir);
    list.retain(|e| !e.path.eq_ignore_ascii_case(&entry.path));
    list.insert(0, entry);
    list.truncate(HISTORY_CAP);
    write_json(&dir.join("history.json"), &list)?;
    Ok(list)
}

pub fn remove_history(dir: &Path, id: Option<u64>) -> anyhow::Result<Vec<HistoryEntry>> {
    let mut list = load_history(dir);
    match id {
        Some(id) => list.retain(|e| e.id != id),
        None => list.clear(),
    }
    write_json(&dir.join("history.json"), &list)?;
    Ok(list)
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SaveOutcome {
    Saved { path: String, file_name: String, replaced: bool, backup: Option<String> },
    /// A file with the same name exists and the policy is `Ask` (interactive save).
    Conflict { existing: String, file_name: String },
    /// A file exists and the save was unattended with policy `Ask`.
    Skipped { existing: String, file_name: String },
}

impl SaveOutcome {
    pub fn path(&self) -> Option<&str> {
        match self {
            SaveOutcome::Saved { path, .. } => Some(path),
            _ => None,
        }
    }
}

/// Finds `name` in `dir` ignoring case, returning the name as it exists on disk.
pub fn find_case_insensitive(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    let entries = fs::read_dir(dir).ok()?;
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            return Some(e.path());
        }
    }
    direct.exists().then_some(direct)
}

fn unique_in(dir: &Path, stem: &str, ext: &str, sep: &str, start: u32) -> PathBuf {
    let mut n = start;
    loop {
        let candidate = format!("{stem}{sep}{n}{ext}");
        if find_case_insensitive(dir, &candidate).is_none() {
            return dir.join(candidate);
        }
        n += 1;
    }
}

/// Copies `file` into `<its dir>/Originais/` without overwriting earlier backups.
pub fn backup_to_originals(file: &Path) -> anyhow::Result<PathBuf> {
    let dest = originals_dest(file)?;
    fs::copy(file, &dest).with_context(|| format!("backup de {}", file.display()))?;
    Ok(dest)
}

/// Moves `file` into `<its dir>/Originais/` without overwriting.
pub fn move_to_originals(file: &Path) -> anyhow::Result<PathBuf> {
    let dest = originals_dest(file)?;
    if fs::rename(file, &dest).is_err() {
        fs::copy(file, &dest)?;
        fs::remove_file(file)?;
    }
    Ok(dest)
}

fn originals_dest(file: &Path) -> anyhow::Result<PathBuf> {
    let dir = file.parent().context("arquivo sem pasta")?.join(ORIGINALS);
    fs::create_dir_all(&dir)?;
    let name = file.file_name().context("arquivo sem nome")?.to_string_lossy().into_owned();
    if find_case_insensitive(&dir, &name).is_none() {
        return Ok(dir.join(name));
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    Ok(unique_in(&dir, &stem, &ext, "_", 1))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("ico.part");
    fs::write(&tmp, bytes).with_context(|| format!("gravando {}", path.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("gravando {}", path.display()))?;
    Ok(())
}

/// Saves an .ico applying the conflict policy. `interactive` decides whether `Ask` returns `Conflict` or `Skipped`.
pub fn save_ico_file(dir: &Path, stem: &str, bytes: &[u8], policy: ConflictPolicy, interactive: bool) -> anyhow::Result<SaveOutcome> {
    fs::create_dir_all(dir).with_context(|| format!("criando {}", dir.display()))?;
    let stem = domain::clean_stem(stem);
    let name = format!("{stem}.ico");
    let Some(existing) = find_case_insensitive(dir, &name) else {
        let path = dir.join(&name);
        write_atomic(&path, bytes)?;
        return Ok(SaveOutcome::Saved { path: path.to_string_lossy().into(), file_name: name, replaced: false, backup: None });
    };
    let existing_name = existing.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
    match policy {
        ConflictPolicy::BackupReplace => {
            let backup = backup_to_originals(&existing)?;
            write_atomic(&existing, bytes)?;
            Ok(SaveOutcome::Saved {
                path: existing.to_string_lossy().into(),
                file_name: existing_name,
                replaced: true,
                backup: Some(backup.to_string_lossy().into()),
            })
        }
        ConflictPolicy::Suffix => {
            let path = unique_in(dir, &stem, ".ico", "_", 2);
            write_atomic(&path, bytes)?;
            let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Ok(SaveOutcome::Saved { path: path.to_string_lossy().into(), file_name, replaced: false, backup: None })
        }
        ConflictPolicy::Ask if interactive => Ok(SaveOutcome::Conflict { existing: existing.to_string_lossy().into(), file_name: existing_name }),
        ConflictPolicy::Ask => Ok(SaveOutcome::Skipped { existing: existing.to_string_lossy().into(), file_name: existing_name }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_file_is_written() {
        let t = tempfile::tempdir().unwrap();
        let out = save_ico_file(t.path(), "Perplexity.ico", b"new", ConflictPolicy::BackupReplace, false).unwrap();
        assert!(matches!(&out, SaveOutcome::Saved { replaced: false, file_name, .. } if file_name == "Perplexity.ico"));
        assert_eq!(fs::read(t.path().join("Perplexity.ico")).unwrap(), b"new");
    }

    #[test]
    fn backup_replace_keeps_disk_casing() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("Cloudflare.ico"), b"old").unwrap();
        let out = save_ico_file(t.path(), "cloudflare", b"new", ConflictPolicy::BackupReplace, false).unwrap();
        let SaveOutcome::Saved { file_name, replaced, backup, .. } = out else { panic!() };
        assert_eq!(file_name, "Cloudflare.ico");
        assert!(replaced);
        assert_eq!(fs::read(backup.unwrap()).unwrap(), b"old");
        assert_eq!(fs::read(t.path().join("Cloudflare.ico")).unwrap(), b"new");

        fs::write(t.path().join(ORIGINALS).join("Cloudflare.ico"), b"older").unwrap();
        let out = save_ico_file(t.path(), "Cloudflare", b"newer", ConflictPolicy::BackupReplace, false).unwrap();
        let SaveOutcome::Saved { backup, .. } = out else { panic!() };
        assert!(backup.unwrap().ends_with("Cloudflare_1.ico"));
    }

    #[test]
    fn ask_policy() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("GitHub.ico"), b"old").unwrap();
        let out = save_ico_file(t.path(), "github", b"new", ConflictPolicy::Ask, true).unwrap();
        assert!(matches!(out, SaveOutcome::Conflict { .. }));
        let out = save_ico_file(t.path(), "github", b"new", ConflictPolicy::Ask, false).unwrap();
        assert!(matches!(out, SaveOutcome::Skipped { .. }));
        assert_eq!(fs::read(t.path().join("GitHub.ico")).unwrap(), b"old");
    }

    #[test]
    fn suffix_policy() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("Neon.ico"), b"a").unwrap();
        fs::write(t.path().join("neon_2.ico"), b"b").unwrap();
        let out = save_ico_file(t.path(), "Neon", b"c", ConflictPolicy::Suffix, false).unwrap();
        let SaveOutcome::Saved { file_name, .. } = out else { panic!() };
        assert_eq!(file_name, "Neon_3.ico");
        assert_eq!(fs::read(t.path().join("Neon.ico")).unwrap(), b"a");
    }

    #[test]
    fn history_roundtrip() {
        let t = tempfile::tempdir().unwrap();
        let e = |id, path: &str| HistoryEntry {
            id,
            file_name: "a.ico".into(),
            path: path.into(),
            site: String::new(),
            source_url: String::new(),
            format: "PNG".into(),
            saved_at: 1,
            thumb: String::new(),
        };
        push_history(t.path(), e(1, "C:\\x\\A.ico")).unwrap();
        let list = push_history(t.path(), e(2, "c:\\x\\a.ico")).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, 2);
        assert!(remove_history(t.path(), None).unwrap().is_empty());
    }

    #[test]
    fn settings_defaults() {
        let t = tempfile::tempdir().unwrap();
        let s = load_settings(t.path());
        assert_eq!(s.conflict_policy, ConflictPolicy::BackupReplace);
        assert!(s.auto_save);
        save_settings(t.path(), &s).unwrap();
        assert_eq!(load_settings(t.path()), s);
    }
}
