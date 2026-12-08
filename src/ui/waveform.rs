//! Audio waveforms for the editor: every audio track of a clip is decoded on
//! a worker thread into peak and loudness (RMS) values, 100 per second, and
//! drawn as one line per track under the timeline.
use super::media::{mf_thread_init, TrackAudio};
use crate::clipfile;
use eframe::egui::{self, Color32, Rect};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

/// Values per second of audio.
pub const RES: f64 = 100.0;

pub struct Lane {
    pub name: String,
    /// (peak, rms) per 1/`RES` s, both 0..1.
    pub values: Vec<(f32, f32)>,
}

pub struct Waveforms {
    rx: Receiver<Vec<Lane>>,
    pub lanes: Option<Vec<Lane>>,
}

impl Waveforms {
    pub fn load(path: PathBuf, ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("waveform".into())
            .spawn(move || {
                mf_thread_init();
                let lanes = decode(&path).unwrap_or_else(|e| {
                    crate::log::write(&format!("waveform: {e}"));
                    Vec::new()
                });
                let _ = tx.send(lanes);
                ctx.request_repaint();
            })
            .ok();
        Self { rx, lanes: None }
    }

    /// Lanes once decoded (empty if the clip has no audio).
    pub fn poll(&mut self) -> Option<&[Lane]> {
        if self.lanes.is_none() {
            self.lanes = self.rx.try_recv().ok();
        }
        self.lanes.as_deref()
    }
}

/// Which tracks get a line, and what they're called. Shear's clips with
/// separate tracks hold the mix (enabled) plus game and microphone (disabled):
/// those two are shown, since the mix is just their sum.
fn lane_names(tracks: &[(String, bool)]) -> Vec<Option<String>> {
    let count = tracks.len();
    let parts = count > 1 && tracks.iter().filter(|t| t.1).count() == 1;
    tracks
        .iter()
        .enumerate()
        .map(|(i, (name, enabled))| {
            if parts && *enabled {
                return None;
            }
            let generic = name.is_empty() || name.contains("Handler");
            Some(match (generic, count) {
                (false, _) => name.clone(),
                (true, 1) => "Audio".into(),
                (true, _) => format!("Audio {}", i + 1),
            })
        })
        .collect()
}

/// Decode every shown track straight from the MP4 (exactly that track's AAC
/// frames) into peak / loudness values.
fn decode(path: &Path) -> std::result::Result<Vec<Lane>, String> {
    let tracks = clipfile::audio_track_data(path)?;
    let names = lane_names(&tracks.iter().map(|t| (t.name.clone(), t.enabled)).collect::<Vec<_>>());
    let mut lanes = Vec::new();
    for (track, name) in tracks.into_iter().zip(names) {
        let Some(name) = name else { continue };
        let mut audio = match TrackAudio::open(path, track) {
            Ok(a) => a,
            Err(e) => {
                crate::log::write(&format!("waveform '{name}': {e}"));
                continue;
            }
        };
        let rate = audio.rate.max(1) as f64;
        let per = (rate / RES).max(1.0) as usize; // stereo frames per value
        let mut values = Vec::new();
        let mut pcm: Vec<f32> = Vec::new();
        let (mut peak, mut sq, mut n) = (0f32, 0f64, 0usize);
        let mut done = false;
        while !done {
            pcm.clear();
            done = audio.decode_next(&mut pcm).is_none();
            for f in pcm.chunks_exact(2) {
                let a = f[0].abs().max(f[1].abs());
                peak = peak.max(a);
                sq += (f[0] * f[0] + f[1] * f[1]) as f64 / 2.0;
                n += 1;
                if n == per {
                    values.push((peak.min(1.0), ((sq / n as f64).sqrt() as f32).min(1.0)));
                    (peak, sq, n) = (0.0, 0.0, 0);
                }
            }
        }
        lanes.push(Lane { name, values });
    }
    Ok(lanes)
}

pub const WAVE: Color32 = Color32::from_rgb(150, 160, 255);

/// Draw one lane's waveform into `rect`, where x = `x_of(seconds)`. The
/// part outside [`sel_start`, `sel_end`] is dimmed.
pub fn paint(p: &egui::Painter, rect: Rect, lane: &Lane, dur: f64, sel: (f64, f64)) {
    if lane.values.is_empty() || dur <= 0.0 {
        return;
    }
    let mid = rect.center().y;
    let half = rect.height() / 2.0 - 1.0;
    let cols = rect.width().max(1.0) as usize;
    // Loudness is shown on a gentle curve so quiet speech is still visible.
    let shape = |v: f32| v.max(0.0).powf(0.6);
    let mut mesh = egui::Mesh::default();
    for c in 0..cols {
        let t0 = dur * c as f64 / cols as f64;
        let t1 = dur * (c + 1) as f64 / cols as f64;
        let (i0, i1) = ((t0 * RES) as usize, ((t1 * RES).ceil() as usize).max((t0 * RES) as usize + 1));
        let slice = &lane.values[i0.min(lane.values.len())..i1.min(lane.values.len())];
        if slice.is_empty() {
            continue;
        }
        let peak = slice.iter().map(|v| v.0).fold(0.0, f32::max);
        let rms = (slice.iter().map(|v| v.1 * v.1).sum::<f32>() / slice.len() as f32).sqrt();
        let x = rect.left() + c as f32 + 0.5;
        let inside = t1 >= sel.0 && t0 <= sel.1;
        let (outer, inner) = if inside { (WAVE.gamma_multiply(0.45), WAVE) } else { (WAVE.gamma_multiply(0.15), WAVE.gamma_multiply(0.35)) };
        let hp = (shape(peak) * half).max(0.5);
        let hr = (shape(rms) * half).max(0.5).min(hp);
        // One mesh for the whole lane: cheap to draw every frame during playback.
        mesh.add_colored_rect(Rect::from_min_max(egui::pos2(x - 0.5, mid - hp), egui::pos2(x + 0.5, mid + hp)), outer);
        mesh.add_colored_rect(Rect::from_min_max(egui::pos2(x - 0.5, mid - hr), egui::pos2(x + 0.5, mid + hr)), inner);
    }
    p.add(egui::Shape::mesh(mesh));
}
