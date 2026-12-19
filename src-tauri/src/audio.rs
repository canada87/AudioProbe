//! Device listing and the level monitor: mic as an input stream, speaker as WASAPI loopback
//! (an input stream opened on an output device).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::mix::{self, RATE};
use crate::record::{RecStatus, Recorder};

/// Mono 48 kHz samples from one stream, waiting to be mixed.
type Queue = Arc<Mutex<VecDeque<f32>>>;

/// The mixer runs this far behind real time, so the device queues have a cushion and rarely run short.
const MIX_DELAY: f64 = 0.1;
/// A queue more than this ahead (device clock drifting from ours) loses its oldest samples.
const MAX_LAG: usize = RATE as usize * 4 / 10;

#[derive(Serialize)]
pub struct Dev {
    id: String,
    name: String,
}

#[derive(Serialize)]
pub struct Devices {
    inputs: Vec<Dev>,
    outputs: Vec<Dev>,
    default_input: Option<String>,
    default_output: Option<String>,
}

/// Peak of each channel since the last emit, 0..1, and the recording state (None = not recording).
#[derive(Serialize, Clone)]
struct Levels {
    mic: f32,
    speaker: f32,
    rec: Option<RecStatus>,
}

/// New Windows default id of each channel that changed (None = unchanged or no default anymore).
#[derive(Serialize, Clone)]
struct DefaultChanged {
    mic: Option<String>,
    speaker: Option<String>,
}

/// Holds the stop handle of the running monitor thread: dropping the sender stops it.
#[derive(Default)]
pub struct Monitor(Mutex<Option<mpsc::Sender<()>>>);

fn dev(d: cpal::Device) -> Option<Dev> {
    Some(Dev { id: d.id().ok()?.to_string(), name: d.to_string() })
}

fn default_id(d: Option<cpal::Device>) -> Option<String> {
    d?.id().ok().map(|id| id.to_string())
}

#[tauri::command]
pub fn list_devices() -> Result<Devices, String> {
    let host = cpal::default_host();
    Ok(Devices {
        inputs: host.input_devices().map_err(|e| e.to_string())?.filter_map(dev).collect(),
        outputs: host.output_devices().map_err(|e| e.to_string())?.filter_map(dev).collect(),
        default_input: default_id(host.default_input_device()),
        default_output: default_id(host.default_output_device()),
    })
}

pub fn peak(data: &[f32]) -> f32 {
    data.iter().fold(0.0, |m, s| m.max(s.abs()))
}

/// Opens and starts a stream that keeps the running peak in `level` (as f32 bits) and pushes its audio,
/// as mono 48 kHz, into `queue`.
/// `loopback` = the device is an output and we capture what it plays.
/// `on_error` gets the errors that stop the stream (device turned off or unplugged), not the harmless ones.
fn open(
    host: &cpal::Host,
    id: Option<&str>,
    loopback: bool,
    level: Arc<AtomicU32>,
    queue: Queue,
    mut on_error: impl FnMut(String) + Send + 'static,
) -> Result<cpal::Stream, String> {
    let device = match id {
        Some(id) => host.device_by_id(&id.parse::<cpal::DeviceId>().map_err(|e| format!("{e:?}"))?),
        None if loopback => host.default_output_device(),
        None => host.default_input_device(),
    }
    .ok_or("dispositivo non trovato")?;
    let config = if loopback { device.default_output_config() } else { device.default_input_config() }
        .map_err(|e| e.to_string())?;
    // shortcut: only f32, the WASAPI shared-mode format; handle other formats if a device ever needs it
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err(format!("formato {:?} non gestito", config.sample_format()));
    }
    let channels = config.channels() as usize;
    let mut resampler = mix::Linear::new(config.sample_rate());
    let stream = device
        .build_input_stream::<f32, _, _>(
            config.into(),
            move |data, _| {
                // For non-negative floats the bit patterns sort like the values, so fetch_max on bits works.
                level.fetch_max(peak(data).to_bits(), Relaxed);
                // shortcut: a short lock in the audio callback; swap for a lock-free ring if it ever glitches.
                resampler.process(&mix::downmix(data, channels), &mut queue.lock().unwrap());
            },
            move |e| match e.kind() {
                cpal::ErrorKind::Xrun | cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied => {}
                _ => on_error(e.to_string()),
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// (Re)starts the monitor on the given devices (None = Windows default): emits `levels` every 50 ms and
/// feeds the mixed track to the recorder. A running recording carries on across a restart.
#[tauri::command]
pub fn start_monitor(
    app: AppHandle,
    state: State<Monitor>,
    rec: State<Recorder>,
    mic: Option<String>,
    speaker: Option<String>,
) -> Result<(), String> {
    let recorder = rec.inner().clone();
    let mut slot = state.0.lock().unwrap();
    slot.take(); // stops the previous monitor
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();

    // The streams live and die on this thread (cpal streams are not Send on every platform).
    std::thread::spawn(move || {
        let host = cpal::default_host();
        let (mic_l, spk_l) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let (mic_q, spk_q) = (Queue::default(), Queue::default());
        let report = |what: &'static str| {
            let app = app.clone();
            move |e: String| {
                app.emit("stream-error", format!("Il {what} non risponde più (spento o scollegato?): {e}")).ok();
            }
        };
        let streams = open(&host, mic.as_deref(), false, mic_l.clone(), mic_q.clone(), report("microfono"))
            .map_err(|e| format!("microfono: {e}"))
            .and_then(|m| {
                let s = open(&host, speaker.as_deref(), true, spk_l.clone(), spk_q.clone(), report("speaker"))
                    .map_err(|e| format!("speaker: {e}"))?;
                Ok((m, s))
            });
        let ok = streams.is_ok();
        ready_tx.send(streams.as_ref().map(|_| ()).map_err(Clone::clone)).ok();
        if !ok {
            return;
        }
        let defaults = || (default_id(host.default_input_device()), default_id(host.default_output_device()));
        let mut known = defaults();
        let ids = || -> Vec<String> {
            host.devices()
                .map(|it| it.filter_map(|d| d.id().ok()).map(|id| id.to_string()).collect())
                .unwrap_or_default()
        };
        let mut known_ids = ids();
        let mut tick = 0u32;
        let t0 = Instant::now();
        let mut mixed_until = 0u64; // samples mixed since t0
        while let Err(mpsc::RecvTimeoutError::Timeout) = stop_rx.recv_timeout(Duration::from_millis(50)) {
            // The wall clock decides how many samples are due, so a silent loopback (no packets) still
            // lines up with the mic: it gets zeros.
            let due = ((t0.elapsed().as_secs_f64() - MIX_DELAY).max(0.0) * RATE as f64) as u64;
            let n = (due - mixed_until) as usize;
            mixed_until = due;
            let a = mix::take(&mut mic_q.lock().unwrap(), n, MAX_LAG);
            let b = mix::take(&mut spk_q.lock().unwrap(), n, MAX_LAG);
            let block: Vec<f32> = a.iter().zip(&b).map(|(x, y)| (x + y).clamp(-1.0, 1.0)).collect();
            let rec = recorder.feed(&block).unwrap_or_else(|e| {
                app.emit("recording-error", e).ok();
                None
            });
            let levels = Levels {
                mic: f32::from_bits(mic_l.swap(0, Relaxed)),
                speaker: f32::from_bits(spk_l.swap(0, Relaxed)),
                rec,
            };
            app.emit("levels", levels).ok();
            // Every 2 s: tell the UI once when Windows switches its default device (e.g. headphones
            // turned on). We never switch on our own: the user decides.
            tick += 1;
            if tick % 40 == 0 {
                let now = defaults();
                if now != known {
                    let changed = DefaultChanged {
                        mic: now.0.clone().filter(|_| now.0 != known.0),
                        speaker: now.1.clone().filter(|_| now.1 != known.1),
                    };
                    app.emit("default-changed", changed).ok();
                    known = now;
                }
                // A device appeared or disappeared: the UI checks whether a preferred one is now available.
                let now_ids = ids();
                if now_ids != known_ids {
                    app.emit("devices-changed", ()).ok();
                    known_ids = now_ids;
                }
            }
        }
    });

    ready_rx.recv().map_err(|e| e.to_string())??;
    *slot = Some(stop_tx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_and_bit_order() {
        assert_eq!(peak(&[0.1, -0.5, 0.3]), 0.5);
        assert_eq!(peak(&[]), 0.0);
        // open() relies on this to keep the max with fetch_max on the raw bits.
        assert!(0.5f32.to_bits() > 0.25f32.to_bits() && 0.25f32.to_bits() > 0f32.to_bits());
    }

    /// Needs real audio devices: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn opens_default_mic_and_loopback() {
        let host = cpal::default_host();
        let (m, s) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let q = Queue::default();
        let _mic = open(&host, None, false, m.clone(), q.clone(), |e| eprintln!("{e}")).expect("microfono");
        let _spk = open(&host, None, true, s.clone(), Queue::default(), |e| eprintln!("{e}")).expect("loopback speaker");
        std::thread::sleep(Duration::from_secs(1));
        println!("mic {} speaker {}", f32::from_bits(m.load(Relaxed)), f32::from_bits(s.load(Relaxed)));
        // About one second of mic audio, resampled to 48 kHz.
        let got = q.lock().unwrap().len();
        assert!(got > RATE as usize * 8 / 10, "{got} campioni dal microfono");
    }
}
