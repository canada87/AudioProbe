//! Recording: the monitor thread feeds the mixed mono 48 kHz track to an ffmpeg process that writes
//! AAC in Matroska into the local working folder. Matroska is written as it goes, so the file stays
//! playable even if the PC dies mid-call; pausing simply stops feeding it.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, State};

use crate::calls::Calls;
use crate::library::{self, Entry};
use crate::mix::RATE;

pub struct Recording {
    child: Child,
    stdin: ChildStdin,
    path: PathBuf,
    paused: bool,
    samples: u64, // written to the file, pauses excluded
    started: chrono::DateTime<chrono::Local>,
    app: Option<String>,   // call detected at the start, if any
    title: Option<String>, // its window title, as the proposed title
}

/// Shared with the monitor thread that feeds it, so it survives monitor restarts (device changes).
#[derive(Default, Clone)]
pub struct Recorder(Arc<Mutex<Option<Recording>>>);

#[derive(Serialize, Clone)]
pub struct RecStatus {
    secs: f64,
    paused: bool,
}

impl Recorder {
    /// Writes one mixed block unless paused. If ffmpeg is gone the recording is closed and the error returned.
    pub fn feed(&self, block: &[f32]) -> Result<Option<RecStatus>, String> {
        let mut slot = self.0.lock().unwrap();
        let Some(r) = slot.as_mut() else { return Ok(None) };
        if !r.paused {
            let bytes: Vec<u8> = block.iter().flat_map(|s| s.to_le_bytes()).collect();
            if let Err(e) = r.stdin.write_all(&bytes) {
                let path = r.path.display().to_string();
                finish(slot.take().unwrap()).ok();
                return Err(format!("La registrazione si è interrotta ({e}). Il file finora è in {path}"));
            }
            r.samples += block.len() as u64;
        }
        Ok(Some(RecStatus { secs: r.samples as f64 / RATE as f64, paused: r.paused }))
    }

    /// File name (without extension) of the recording in progress, if any.
    pub fn current_base(&self) -> Option<String> {
        let slot = self.0.lock().unwrap();
        Some(slot.as_ref()?.path.file_stem()?.to_string_lossy().into_owned())
    }
}

/// The ffmpeg bundled next to our exe (installer); in development the one on PATH.
pub fn ffmpeg() -> Command {
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("ffmpeg.exe")))
        .filter(|p| p.exists());
    let mut cmd = Command::new(bundled.unwrap_or_else(|| "ffmpeg".into()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashing up
    }
    cmd
}

/// Closing stdin makes ffmpeg write the end of the file and exit.
fn finish(r: Recording) -> Result<String, String> {
    let Recording { mut child, stdin, path, .. } = r;
    drop(stdin);
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("ffmpeg è uscito con errore ({status}); file: {}", path.display()));
    }
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn start_recording(app: AppHandle, rec: State<Recorder>, calls: State<Calls>) -> Result<(), String> {
    let mut slot = rec.0.lock().unwrap();
    if slot.is_some() {
        return Err("Sta già registrando".into());
    }
    let dir = library::work_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // The only name AudioVault accepts: start time, local clock.
    let started = chrono::Local::now();
    let path = dir.join(format!("{}.mkv", started.format("%Y-%m-%d %H-%M-%S")));
    let mut child = ffmpeg()
        .args(["-hide_banner", "-loglevel", "error", "-f", "f32le", "-ar", &RATE.to_string(), "-ac", "1"])
        .args(["-i", "pipe:0", "-c:a", "aac", "-b:a", "96k", "-y"])
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Non riesco ad avviare ffmpeg: {e}"))?;
    let stdin = child.stdin.take().unwrap();
    let (call_app, title) = calls.current();
    *slot = Some(Recording { child, stdin, path, paused: false, samples: 0, started, app: call_app, title });
    Ok(())
}

#[tauri::command]
pub fn pause_recording(rec: State<Recorder>, paused: bool) -> Result<(), String> {
    let mut slot = rec.0.lock().unwrap();
    slot.as_mut().ok_or("Nessuna registrazione in corso")?.paused = paused;
    Ok(())
}

/// Closes the file, adds it to the history as "to save" and opens the main window on it.
/// Async so the wait for ffmpeg does not block the UI thread.
#[tauri::command]
pub async fn stop_recording(app: AppHandle, rec: State<'_, Recorder>) -> Result<String, String> {
    let r = rec.0.lock().unwrap().take().ok_or("Nessuna registrazione in corso")?;
    let entry = Entry {
        base: r.path.file_stem().unwrap().to_string_lossy().into_owned(),
        started_at: Some(r.started.to_rfc3339()),
        ended_at: Some(chrono::Local::now().to_rfc3339()),
        secs: Some(r.samples as f64 / RATE as f64),
        app: r.app.clone(),
        title: r.title.clone().unwrap_or_default(),
        ..Default::default()
    };
    let path = finish(r)?;
    library::add(&app, entry)?;
    crate::show_home(app);
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs ffmpeg on PATH: `cargo test -- --ignored`. Two seconds of a 440 Hz tone with a pause in the middle.
    #[test]
    #[ignore]
    fn writes_a_playable_mkv() {
        let path = std::env::temp_dir().join("audioprobe-test.mkv");
        let mut child = ffmpeg()
            .args(["-hide_banner", "-loglevel", "error", "-f", "f32le", "-ar", "48000", "-ac", "1"])
            .args(["-i", "pipe:0", "-c:a", "aac", "-b:a", "96k", "-y"])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let rec = Recorder(Arc::new(Mutex::new(Some(Recording { child, stdin, path: path.clone(), paused: false, samples: 0, started: chrono::Local::now(), app: None, title: None }))));
        let tone: Vec<f32> = (0..RATE).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.3).collect();
        rec.feed(&tone).unwrap();
        rec.0.lock().unwrap().as_mut().unwrap().paused = true;
        rec.feed(&tone).unwrap(); // dropped: paused
        rec.0.lock().unwrap().as_mut().unwrap().paused = false;
        let st = rec.feed(&tone).unwrap().unwrap();
        assert_eq!(st.secs, 2.0);
        finish(rec.0.lock().unwrap().take().unwrap()).unwrap();
        let out = Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "format=duration:stream=codec_name", "-of", "csv=p=0"])
            .arg(&path)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        println!("{text}");
        assert!(text.contains("aac"));
        let dur: f64 = text.lines().last().unwrap().trim().parse().unwrap();
        assert!((dur - 2.0).abs() < 0.1, "{dur}");
    }
}
