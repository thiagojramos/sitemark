use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Serialize;

use crate::discover::{make_candidate, Candidate, Lead, Origin};
use crate::imaging::{self, Adjust};
use crate::storage::{self, ConflictPolicy, SaveOutcome};

pub const CONVERTIBLE: [&str; 7] = ["svg", "png", "webp", "ico", "jpg", "jpeg", "gif"];
const FOLDER_SOURCES: [&str; 3] = ["svg", "png", "webp"];

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderReport {
    pub converted: usize,
    pub normalized: usize,
    pub already_ok: usize,
    pub moved: usize,
    pub errors: Vec<(String, String)>,
    pub log: Vec<String>,
}

/// Decodes a local image (any supported format) into a candidate.
pub fn candidate_from_bytes(name: &str, bytes: &[u8]) -> anyhow::Result<Candidate> {
    let lead = Lead { url: name.to_string(), origin: Origin::Local, rel: "icon".into(), sizes_hint: 0, maskable: false };
    make_candidate(bytes, "", &lead)
}

/// Converts one local file (bytes) into `<dir>/<stem>.ico` following the conflict policy.
pub fn convert_bytes(dir: &Path, name: &str, bytes: &[u8], adj: &Adjust, policy: ConflictPolicy, interactive: bool) -> anyhow::Result<(SaveOutcome, Candidate)> {
    let cand = candidate_from_bytes(name, bytes)?;
    let ico = imaging::build_ico(&cand.decoded, adj)?;
    let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "favicon".into());
    let out = storage::save_ico_file(dir, &stem, &ico, policy, interactive)?;
    Ok((out, cand))
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Same job as the old `Converter_para_ICO.bat`: converts .svg/.png/.webp into 256 px PNG-ICO, normalizes old
/// ICOs (BMP-only or low resolution) and moves the originals into `Originais/` without overwriting anything.
pub fn process_folder(dir: &Path, adj: &Adjust) -> anyhow::Result<FolderReport> {
    let mut report = FolderReport::default();
    let mut groups: BTreeMap<String, Vec<std::path::PathBuf>> = BTreeMap::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let p = entry.path();
        if p.is_file() && FOLDER_SOURCES.contains(&ext_of(&p).as_str()) {
            let key = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            groups.entry(key).or_default().push(p);
        }
    }
    for files in groups.values_mut() {
        files.sort_by_key(|p| FOLDER_SOURCES.iter().position(|e| *e == ext_of(p)).unwrap_or(99));
    }

    for files in groups.values() {
        let primary_stem = files[0].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let ico_name = format!("{primary_stem}.ico");
        let ico_path = storage::find_case_insensitive(dir, &ico_name).unwrap_or_else(|| dir.join(&ico_name));

        if ico_path.exists() && fs::read(&ico_path).map(|b| imaging::is_modern_ico(&b)).unwrap_or(false) {
            report.already_ok += 1;
            report.log.push(format!("[OK] {} já estava no padrão", ico_path.file_name().unwrap_or_default().to_string_lossy()));
            for src in files {
                if storage::move_to_originals(src).is_ok() {
                    report.moved += 1;
                }
            }
            continue;
        }

        let mut last_err = String::new();
        let mut done = false;
        for src in files {
            let result = fs::read(src).map_err(anyhow::Error::from).and_then(|bytes| {
                let name = src.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let cand = candidate_from_bytes(&name, &bytes)?;
                imaging::build_ico(&cand.decoded, adj)
            });
            match result {
                Ok(ico) => {
                    if ico_path.exists() {
                        if let Err(e) = storage::backup_to_originals(&ico_path) {
                            last_err = e.to_string();
                            continue;
                        }
                    }
                    if let Err(e) = fs::write(&ico_path, ico) {
                        last_err = e.to_string();
                        continue;
                    }
                    report.converted += 1;
                    report.log.push(format!(
                        "[OK] {} -> {}",
                        src.file_name().unwrap_or_default().to_string_lossy(),
                        ico_path.file_name().unwrap_or_default().to_string_lossy()
                    ));
                    done = true;
                    break;
                }
                Err(e) => last_err = e.to_string(),
            }
        }
        let names = files.iter().map(|f| f.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect::<Vec<_>>().join(" / ");
        if done {
            for src in files {
                if storage::move_to_originals(src).is_ok() {
                    report.moved += 1;
                }
            }
        } else {
            report.log.push(format!("[ERRO] {names}: {last_err}"));
            report.errors.push((names, last_err));
        }
    }

    let mut icos: Vec<_> = fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.is_file() && ext_of(p) == "ico").collect();
    icos.sort();
    for ico_path in icos {
        let name = ico_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Ok(bytes) = fs::read(&ico_path) else { continue };
        if imaging::is_modern_ico(&bytes) {
            continue;
        }
        let result = candidate_from_bytes(&name, &bytes).and_then(|c| imaging::build_ico(&c.decoded, adj)).and_then(|ico| {
            storage::backup_to_originals(&ico_path)?;
            fs::write(&ico_path, ico)?;
            Ok(())
        });
        match result {
            Ok(()) => {
                report.normalized += 1;
                report.log.push(format!("[CORRIGIDO] {name} -> padrão 256 px PNG-ICO"));
            }
            Err(e) => {
                report.log.push(format!("[ERRO] {name}: {e}"));
                report.errors.push((name, e.to_string()));
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn folder_processing_matches_bat() {
        let t = tempfile::tempdir().unwrap();
        let png = imaging::png_bytes(&RgbaImage::from_pixel(64, 64, Rgba([1, 2, 3, 255])));
        fs::write(t.path().join("Site.png"), &png).unwrap();
        fs::write(t.path().join("Site.svg"), br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="red"/></svg>"#).unwrap();
        let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
        let img = ico::IconImage::from_rgba_data(32, 32, vec![200; 32 * 32 * 4]);
        dir.add_entry(ico::IconDirEntry::encode_as_bmp(&img).unwrap());
        let mut old = Vec::new();
        dir.write(&mut old).unwrap();
        fs::write(t.path().join("Old.ico"), &old).unwrap();
        fs::write(t.path().join("broken.webp"), b"nope").unwrap();

        let r = process_folder(t.path(), &Adjust::default()).unwrap();
        assert_eq!(r.converted, 1);
        assert_eq!(r.normalized, 1);
        assert_eq!(r.moved, 2);
        assert_eq!(r.errors.len(), 1);
        let site = fs::read(t.path().join("Site.ico")).unwrap();
        assert!(imaging::is_modern_ico(&site));
        assert!(t.path().join("Originais").join("Site.svg").exists());
        assert!(t.path().join("Originais").join("Old.ico").exists());
        assert!(t.path().join("broken.webp").exists());

        let again = process_folder(t.path(), &Adjust::default()).unwrap();
        assert_eq!(again.converted + again.normalized, 0);
    }
}
