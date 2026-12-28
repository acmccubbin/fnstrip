//! Live inputs for the extras buttons: the webcam service's preview file (the camera button's
//! picture) and an audio feed (pw-record → samples) for the spectra (see `spectrum`).
//!
//! The audio feed is a child process plus a reader thread keeping only the latest data; dropping
//! it kills the process.

// Pixel and sample maths is f32; every float-to-int cast is clamped into range first.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

pub(crate) use crate::spectrum::{AudioSource, FFT_SIZE};

/// The built-in camera (H.264 only).
pub(crate) const CAMERA_DEVICE: &str = "/dev/v4l/by-id/usb-Apple_Inc._iBridge-video-index0";
/// In `$XDG_RUNTIME_DIR`: see [`CameraPreview`].
const CAMERA_PREVIEW: &str = "t1-webcam-preview.bgr0";
/// A preview older than this isn't live: the camera has stalled (it's rewritten ~12 times a
/// second).
const PREVIEW_STALE: Duration = Duration::from_secs(2);

/// `pw-record` (mono f32 at 48 kHz) into a rolling window of the latest `FFT_SIZE`
/// samples. Only alive while something shows it.
pub(crate) struct AudioFeed {
    child: Child,
    pub(crate) samples: Arc<Mutex<Vec<f32>>>,
}

impl AudioFeed {
    pub(crate) fn start(source: AudioSource) -> Option<Self> {
        let mut command = Command::new("pw-record");
        if source == AudioSource::Speakers {
            command.args(["-P", "{ stream.capture.sink = true }"]);
        }
        let spawned = command
            .args([
                "--raw",
                "--rate",
                "48000",
                "--channels",
                "1",
                "--format",
                "f32",
                "--latency",
                "10ms",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                eprintln!("fnstrip: could not run pw-record: {error}");
                return None;
            }
        };
        let mut stdout = child.stdout.take()?;
        let samples = Arc::new(Mutex::new(vec![0.0; FFT_SIZE]));
        let shared = Arc::clone(&samples);
        thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            let mut pending = Vec::new();
            loop {
                let read = match stdout.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                pending.extend_from_slice(&buffer[..read]);
                let whole = pending.len() / 4 * 4;
                let fresh: Vec<f32> = pending[..whole]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| f32::from_ne_bytes(*bytes))
                    .collect();
                pending.drain(..whole);
                let Ok(mut window) = shared.lock() else {
                    break;
                };
                let keep = fresh.len().min(FFT_SIZE);
                window.drain(..keep);
                window.extend_from_slice(&fresh[fresh.len() - keep..]);
            }
        });
        Some(Self { child, samples })
    }
}

impl AudioFeed {
    /// The capture process has exited (device gone, or it never started properly).
    pub(crate) fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for AudioFeed {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The small mirrored preview that `t1-webcam.service` writes while it runs (a second
/// ffmpeg output, `$XDG_RUNTIME_DIR/t1-webcam-preview.bgr0`): raw XRGB8888 at the extras
/// plate size, replaced whole (atomically) about 12 times a second. Unlike opening the
/// loopback device, reading it works while a browser call has the webcam.
pub(crate) struct CameraPreview {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    /// The latest picture; empty until one of the expected size has been read.
    pub(crate) frame: Vec<u8>,
}

impl CameraPreview {
    pub(crate) fn new() -> Self {
        Self {
            path: std::env::var_os("XDG_RUNTIME_DIR")
                .map(|directory| PathBuf::from(directory).join(CAMERA_PREVIEW)),
            modified: None,
            frame: Vec::new(),
        }
    }

    /// Re-reads the file when it has changed; keeps it only if it is `bytes` long. Drops a
    /// picture that has stopped changing, so a stalled camera shows its icon, not a still
    /// that looks live.
    pub(crate) fn refresh(&mut self, bytes: usize) {
        let Some(path) = &self.path else {
            return;
        };
        let modified = fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok();
        // A time in the future is a changed clock, not an old picture.
        let live = modified.is_some_and(|modified| {
            modified.elapsed().is_ok_and(|age| age < PREVIEW_STALE) || modified > SystemTime::now()
        });
        if !live {
            self.frame.clear();
            self.modified = None;
            return;
        }
        if modified == self.modified {
            return;
        }
        self.modified = modified;
        if let Ok(frame) = fs::read(path)
            && frame.len() == bytes
        {
            self.frame = frame;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spectrum::{SAMPLE_RATE, Spectrum};

    #[test]
    fn a_camera_picture_that_stops_changing_is_dropped() {
        let path = std::env::temp_dir().join(format!("fnstrip-preview-{}", std::process::id()));
        let mut preview = CameraPreview {
            path: Some(path.clone()),
            modified: None,
            frame: Vec::new(),
        };
        let write = |age: Duration, picture: &[u8]| {
            fs::write(&path, picture).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        };
        write(Duration::ZERO, &[1; 8]);
        preview.refresh(8);
        assert_eq!(preview.frame, [1; 8]);
        // Stalled.
        write(Duration::from_secs(5), &[1; 8]);
        preview.refresh(8);
        assert!(preview.frame.is_empty());
        // Going again, then turned off.
        write(Duration::ZERO, &[2; 8]);
        preview.refresh(8);
        assert_eq!(preview.frame, [2; 8]);
        fs::remove_file(&path).unwrap();
        preview.refresh(8);
        assert!(preview.frame.is_empty());
    }

    #[test]
    fn fft_finds_a_pure_tone() {
        let mut spectrum = Spectrum::new(108);
        let hz = 1_000.0;
        let tone: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE).sin() * 0.01)
            .collect();
        spectrum.analyse(&tone);
        let loudest = spectrum
            .targets
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(bar, _)| bar)
            .unwrap();
        let (low, high) = spectrum.bands[loudest];
        let bin = (hz * FFT_SIZE as f32 / SAMPLE_RATE) as usize;
        assert!(
            (low..high + 1).contains(&bin),
            "bar {loudest} covers {low}..{high}"
        );
    }
}
