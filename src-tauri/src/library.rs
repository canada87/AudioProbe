//! The recordings made with AudioProbe: `history.json` in the app config dir, audio in the local
//! working folder until Save. Save delivers `<base>.json` first, then the audio as `<base>.<ext>.part`
//! renamed when complete, so AudioVault never sees a half file and always finds the JSON already there.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Manager, State};

use crate::record::{Recorder, ffmpeg};
use crate::settings::get_settings;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Participant {
    name: String,
    email: String, // empty = unknown
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Entry {
    /// `YYYY-MM-DD HH-MM-SS` of the start: the file name, the only one AudioVault accepts.
    pub base: String,
    pub started_at: Option<String>, // RFC 3339; None for files found after a crash
    pub ended_at: Option<String>,
    pub secs: Option<f64>,
    /// The call app detected when the recording started ("teams", "zoom"…).
    pub app: Option<String>,
    pub title: String,
    pub tags: Vec<String>,
    pub participants: Vec<Participant>,
    /// The delivered file once saved; None = still to save (the audio is in the working folder).
    pub saved_to: Option<String>,
}

// One read-modify-write of history.json at a time.
static LOCK: Mutex<()> = Mutex::new(());

pub fn work_dir(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|e| e.to_string())?.join("in-corso"))
}

fn history_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_config_dir().map_err(|e| e.to_string())?.join("history.json"))
}

fn load(app: &AppHandle) -> Result<Vec<Entry>, String> {
    match fs::read_to_string(history_path(app)?) {
        Ok(s) => serde_json::from_str(&s).map_err(|e| format!("history.json illeggibile: {e}")),
        Err(_) => Ok(vec![]),
    }
}

fn store(app: &AppHandle, entries: &[Entry]) -> Result<(), String> {
    let p = history_path(app)?;
    fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(entries).unwrap()).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

fn edit<T>(app: &AppHandle, f: impl FnOnce(&mut Vec<Entry>) -> Result<T, String>) -> Result<T, String> {
    let _g = LOCK.lock().unwrap();
    let mut entries = load(app)?;
    let out = f(&mut entries)?;
    store(app, &entries)?;
    Ok(out)
}

/// Called when a recording stops.
pub fn add(app: &AppHandle, entry: Entry) -> Result<(), String> {
    edit(app, |es| {
        es.retain(|e| e.base != entry.base);
        es.push(entry);
        Ok(())
    })
}

/// Lines the history up with the working folder: files left by a crash appear as "to save",
/// entries whose file was deleted by hand go away. Newest first.
fn sync(entries: &mut Vec<Entry>, local: &[String], recording: Option<&str>) {
    entries.retain(|e| e.saved_to.is_some() || local.contains(&e.base));
    for base in local {
        if Some(base.as_str()) != recording && !entries.iter().any(|e| &e.base == base) {
            entries.push(Entry { base: base.clone(), ..Default::default() });
        }
    }
    entries.sort_by(|a, b| b.base.cmp(&a.base));
}

fn local_file(app: &AppHandle, base: &str) -> Result<PathBuf, String> {
    Ok(work_dir(app)?.join(format!("{base}.mkv")))
}

#[tauri::command]
pub fn list_recordings(app: AppHandle, rec: State<Recorder>) -> Result<Vec<Entry>, String> {
    let local: Vec<String> = fs::read_dir(work_dir(&app)?)
        .map(|rd| {
            rd.flatten()
                .filter_map(|f| f.file_name().to_str()?.strip_suffix(".mkv").map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let recording = rec.current_base();
    edit(&app, |es| {
        sync(es, &local, recording.as_deref());
        Ok(es.clone())
    })
}

/// Title, tags and participants of a recording still to save.
#[tauri::command]
pub fn update_recording(app: AppHandle, entry: Entry) -> Result<(), String> {
    edit(&app, |es| {
        let e = es.iter_mut().find(|e| e.base == entry.base).ok_or("Registrazione non trovata")?;
        if e.saved_to.is_some() {
            return Err("Già salvata: ora si modifica nel vault".into());
        }
        e.title = entry.title;
        e.tags = entry.tags;
        e.participants = entry.participants;
        Ok(())
    })
}

#[tauri::command]
pub fn discard_recording(app: AppHandle, base: String) -> Result<(), String> {
    edit(&app, |es| {
        match fs::remove_file(local_file(&app, &base)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("Non riesco a cancellare il file: {e}")),
            _ => {}
        }
        es.retain(|e| e.base != base);
        Ok(())
    })
}

/// The sidecar AudioVault reads at import (see SPEC.md). Empty fields are left out.
fn sidecar(e: &Entry) -> serde_json::Value {
    let mut v = json!({ "version": 1 });
    if !e.title.trim().is_empty() {
        v["title"] = json!(e.title.trim());
    }
    if !e.tags.is_empty() {
        v["tags"] = json!(e.tags);
    }
    let people: Vec<_> = e
        .participants
        .iter()
        .filter(|p| !p.name.trim().is_empty())
        .map(|p| match p.email.trim() {
            "" => json!({ "name": p.name.trim() }),
            m => json!({ "name": p.name.trim(), "email": m }),
        })
        .collect();
    if !people.is_empty() {
        v["participants"] = json!(people);
    }
    for (k, x) in [("app", &e.app), ("started_at", &e.started_at), ("ended_at", &e.ended_at)] {
        if let Some(x) = x {
            v[k] = json!(x);
        }
    }
    v
}

/// JSON first, then the audio under a `.part` name, renamed only once complete.
fn deliver(src: &Path, dest: &Path, e: &Entry, format: &str) -> Result<PathBuf, String> {
    let target = dest.join(format!("{}.{format}", e.base));
    if target.exists() {
        return Err(format!("Esiste già {} nella cartella di destinazione", target.display()));
    }
    let json_path = dest.join(format!("{}.json", e.base));
    fs::write(&json_path, serde_json::to_string_pretty(&sidecar(e)).unwrap())
        .map_err(|err| format!("Non riesco a scrivere {}: {err}", json_path.display()))?;
    let part = dest.join(format!("{}.{format}.part", e.base));
    let copied = if format == "mp4" {
        // Same AAC stream, only the container changes.
        let out = ffmpeg()
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(src)
            .args(["-c", "copy", "-f", "mp4"])
            .arg(&part)
            .output()
            .map_err(|err| format!("Non riesco ad avviare ffmpeg: {err}"))?;
        if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
    } else {
        fs::copy(src, &part).map(|_| ()).map_err(|err| err.to_string())
    };
    if let Err(err) = copied.and_then(|_| fs::rename(&part, &target).map_err(|err| err.to_string())) {
        fs::remove_file(&part).ok();
        return Err(format!("Copia dell'audio non riuscita: {err}"));
    }
    Ok(target)
}

#[tauri::command]
pub async fn save_recording(app: AppHandle, entry: Entry) -> Result<(), String> {
    update_recording(app.clone(), entry.clone())?;
    let s = get_settings(app.clone());
    let dest = PathBuf::from(s.dest_dir.trim());
    if s.dest_dir.trim().is_empty() || !dest.is_dir() {
        return Err("Scegli prima una cartella di destinazione esistente nelle impostazioni".into());
    }
    let format = if s.format == "mp4" { "mp4" } else { "mkv" };
    let entry = load(&app)?.into_iter().find(|e| e.base == entry.base).ok_or("Registrazione non trovata")?;
    let src = local_file(&app, &entry.base)?;
    let target = deliver(&src, &dest, &entry, format)?;
    edit(&app, |es| {
        if let Some(e) = es.iter_mut().find(|e| e.base == entry.base) {
            e.saved_to = Some(target.display().to_string());
        }
        Ok(())
    })?;
    // Delivered: the local copy is no longer needed.
    fs::remove_file(&src).ok();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(base: &str) -> Entry {
        Entry { base: base.into(), ..Default::default() }
    }

    #[test]
    fn sync_adds_leftovers_and_drops_missing() {
        let mut es = vec![entry("2026-01-01 10-00-00"), Entry { saved_to: Some("x".into()), ..entry("2026-01-02 10-00-00") }];
        let local = ["2026-01-03 10-00-00".to_string(), "2026-01-04 10-00-00".to_string()];
        sync(&mut es, &local, Some("2026-01-04 10-00-00"));
        let bases: Vec<_> = es.iter().map(|e| e.base.as_str()).collect();
        // missing unsaved one gone, saved one kept, crash leftover added, the one still recording skipped
        assert_eq!(bases, ["2026-01-03 10-00-00", "2026-01-02 10-00-00"]);
    }

    #[test]
    fn delivers_json_before_audio_and_refuses_overwrite() {
        let dir = std::env::temp_dir().join(format!("audioprobe-deliver-{}", std::process::id()));
        let dest = dir.join("dest");
        fs::create_dir_all(&dest).unwrap();
        let src = dir.join("src.mkv");
        fs::write(&src, b"audio").unwrap();
        let e = Entry {
            title: " Sprint ".into(),
            tags: vec!["cliente-x".into()],
            participants: vec![
                Participant { name: "Mario".into(), email: "m@x.it".into() },
                Participant { name: "Giulia".into(), email: "".into() },
                Participant { name: " ".into(), email: "".into() },
            ],
            ..entry("2026-01-01 10-00-00")
        };
        let target = deliver(&src, &dest, &e, "mkv").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"audio");
        assert!(!dest.join("2026-01-01 10-00-00.mkv.part").exists());
        let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(dest.join("2026-01-01 10-00-00.json")).unwrap()).unwrap();
        assert_eq!(
            v,
            json!({"version":1,"title":"Sprint","tags":["cliente-x"],
                   "participants":[{"name":"Mario","email":"m@x.it"},{"name":"Giulia"}]})
        );
        assert!(deliver(&src, &dest, &e, "mkv").is_err());
        fs::remove_dir_all(&dir).ok();
    }
}
