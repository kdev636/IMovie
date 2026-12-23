//! Sound for the preview. The timeline's sound is mixed by FFmpeg into a WAV
//! file using the same graph as the export, then played from the playhead.
//! Waveforms for the timeline are decoded from the same sources.

use clipwright_core::{audio_preview_args, Timeline};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

/// Peaks per second in a waveform.
pub const PEAKS_PER_SECOND: f64 = 100.0;

pub struct AudioPreview {
    dir: PathBuf,
    device: Option<MixerDeviceSink>,
    device_error: Option<String>,
    player: Option<Player>,
    /// Key of the sound that is playing, so a jump or an edit can restart it.
    active_key: Option<u64>,
    /// The rendered mix, and the state key it was rendered from.
    wav: Option<(PathBuf, u64)>,
    /// A render in progress: its state key and the channel for its result.
    pending: Option<(u64, Receiver<Result<PathBuf, String>>)>,
}

impl AudioPreview {
    /// Opens the default sound output. A missing device is not an error here:
    /// the preview stays silent and the export still contains the sound.
    pub fn new(dir: PathBuf) -> Self {
        let (device, device_error) = match DeviceSinkBuilder::open_default_sink() {
            Ok(device) => (Some(device), None),
            Err(e) => (None, Some(e.to_string())),
        };
        Self {
            dir,
            device,
            device_error,
            player: None,
            active_key: None,
            wav: None,
            pending: None,
        }
    }

    pub fn has_device(&self) -> bool {
        self.device.is_some()
    }

    pub fn device_error(&self) -> Option<&str> {
        self.device_error.as_deref()
    }

    /// Starts rendering the mix for `key` unless it is ready or already rendering.
    pub fn prepare(
        &mut self,
        timeline: &Timeline,
        key: u64,
        loudness: Option<f64>,
    ) -> Result<(), String> {
        if self.wav.as_ref().map(|w| w.1) == Some(key) {
            return Ok(());
        }
        if self.pending.as_ref().map(|p| p.0) == Some(key) {
            return Ok(());
        }
        let path = self.dir.join(format!("mix-{key:016x}.wav"));
        let args = audio_preview_args(timeline, &path, loudness).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel();
        let output = path.clone();
        thread::spawn(move || {
            let result = match Command::new("ffmpeg").args(&args).output() {
                Ok(out) if out.status.success() => Ok(output),
                Ok(out) => Err(last_line(&out.stderr)),
                Err(e) => Err(format!("could not run ffmpeg ({e})")),
            };
            let _ = tx.send(result);
        });
        self.pending = Some((key, rx));
        Ok(())
    }

    /// Collects a finished render. Returns an error message if the render failed.
    pub fn poll(&mut self) -> Option<String> {
        let (key, result) = match &self.pending {
            Some((key, rx)) => match rx.try_recv() {
                Ok(result) => (*key, result),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    (*key, Err("the sound render stopped".to_string()))
                }
            },
            None => return None,
        };
        self.pending = None;
        match result {
            Ok(path) => {
                if let Some((old, _)) = self.wav.take() {
                    let _ = std::fs::remove_file(old);
                }
                self.wav = Some((path, key));
                None
            }
            Err(message) => Some(message),
        }
    }

    pub fn is_rendering(&self) -> bool {
        self.pending.is_some()
    }

    /// Keeps playback on the mix for `key`. Starts it from `playhead` when nothing
    /// is playing yet, and restarts it when the mix changes.
    pub fn sync(&mut self, key: u64, playhead: f64) -> Result<(), String> {
        if self.active_key.is_some() && self.active_key != Some(key) {
            self.stop();
        }
        if self.active_key.is_some() {
            return Ok(());
        }
        let Some((path, ready_key)) = self.wav.clone() else {
            return Ok(());
        };
        if ready_key != key {
            return Ok(());
        }
        // Mark it started first, so a failure is reported once, not every frame.
        self.active_key = Some(key);
        self.start(&path, playhead)
    }

    /// Stops playback. The next `sync` starts again from the playhead.
    pub fn stop(&mut self) {
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.active_key = None;
    }

    fn start(&mut self, path: &Path, from: f64) -> Result<(), String> {
        let device = self
            .device
            .as_ref()
            .ok_or_else(|| "no sound output device; the preview is silent".to_string())?;
        let file = File::open(path).map_err(|e| e.to_string())?;
        let decoder = Decoder::try_from(file).map_err(|e| e.to_string())?;
        let player = Player::connect_new(device.mixer());
        player.append(decoder);
        let _ = player.try_seek(Duration::from_secs_f64(from.max(0.0)));
        player.play();
        self.player = Some(player);
        Ok(())
    }
}

/// Peaks of a file's sound, `PEAKS_PER_SECOND` per second, each in 0..=1.
/// Returns nothing when the file has no sound or cannot be read.
pub fn load_peaks(path: &Path) -> Vec<f32> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "2000", "-f", "s16le", "-"])
        .output();
    let Ok(out) = out else { return Vec::new() };
    let samples: Vec<i16> = out
        .stdout
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    samples
        .chunks(20)
        .map(|chunk| {
            let loudest = chunk.iter().map(|s| (*s as i32).abs()).max().unwrap_or(0);
            loudest as f32 / 32768.0
        })
        .collect()
}

fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("ffmpeg exited with an error")
        .to_string()
}
