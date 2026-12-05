//! Audio waveforms for the editor: every audio track of a clip is decoded on
//! a worker thread into peak and loudness (RMS) values, 100 per second, and
//! drawn as one line per track under the timeline.
use super::media::{mf_thread_init, ALL_STREAMS};
use crate::clipfile;
use eframe::egui::{self, Color32, Rect};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use windows::core::{Result, GUID};
use windows::Win32::Media::MediaFoundation::*;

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
                let lanes = unsafe { decode(&path) }.unwrap_or_else(|e| {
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
fn lane_names(path: &Path, count: usize) -> Vec<Option<String>> {
    let tracks = clipfile::audio_tracks(path).unwrap_or_default();
    let parts = tracks.len() == count && count > 1 && tracks.iter().filter(|t| t.1).count() == 1;
    (0..count)
        .map(|i| {
            let (name, enabled) = tracks.get(i).cloned().unwrap_or_default();
            if parts && enabled {
                return None;
            }
            let generic = name.is_empty() || name.eq_ignore_ascii_case("SoundHandler") || name.contains("Handler");
            Some(match (generic, count) {
                (false, _) => name,
                (true, 1) => "Audio".into(),
                (true, _) => format!("Audio {}", i + 1),
            })
        })
        .collect()
}

unsafe fn decode(path: &Path) -> Result<Vec<Lane>> {
    let reader = MFCreateSourceReaderFromURL(&windows::core::HSTRING::from(path.as_os_str()), None)?;
    reader.SetStreamSelection(ALL_STREAMS, false)?;
    // Stream indices of the audio tracks, in file order.
    let mut streams = Vec::new();
    for i in 0..32u32 {
        let Ok(t) = reader.GetNativeMediaType(i, 0) else { break };
        if t.GetMajorType()? == MFMediaType_Audio {
            streams.push(i);
        }
    }
    let names = lane_names(path, streams.len());
    // (stream index, lane index, channels, rate, accumulators)
    struct Acc {
        stream: u32,
        lane: usize,
        channels: usize,
        rate: f64,
        peak: Vec<f32>,
        sq: Vec<f64>,
        n: Vec<u32>,
    }
    let mut accs = Vec::new();
    let mut lanes = Vec::new();
    for (k, &s) in streams.iter().enumerate() {
        let Some(name) = names[k].clone() else { continue };
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        if reader.SetCurrentMediaType(s, None, &t).is_err() {
            continue;
        }
        reader.SetStreamSelection(s, true)?;
        let cur = reader.GetCurrentMediaType(s)?;
        let channels = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).max(1) as usize;
        let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(48_000).max(1) as f64;
        accs.push(Acc { stream: s, lane: lanes.len(), channels, rate, peak: Vec::new(), sq: Vec::new(), n: Vec::new() });
        lanes.push(Lane { name, values: Vec::new() });
    }
    if accs.is_empty() {
        return Ok(lanes);
    }
    reader.SetCurrentPosition(&GUID::zeroed(), &windows::core::PROPVARIANT::from(0i64))?;

    let mut open = accs.len();
    while open > 0 {
        let mut idx = 0u32;
        let mut flags = 0u32;
        let mut ts = 0i64;
        let mut sample = None;
        reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
        let Some(acc) = accs.iter_mut().find(|a| a.stream == idx) else { continue };
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            reader.SetStreamSelection(idx, false)?;
            open -= 1;
            continue;
        }
        let Some(s) = sample else { continue };
        let buf = s.ConvertToContiguousBuffer()?;
        let mut p = std::ptr::null_mut();
        let mut len = 0u32;
        buf.Lock(&mut p, None, Some(&mut len))?;
        let data = std::slice::from_raw_parts(p as *const f32, len as usize / 4);
        let start = ts as f64 / 1e7;
        for (f, frame) in data.chunks_exact(acc.channels).enumerate() {
            let b = ((start + f as f64 / acc.rate) * RES).max(0.0) as usize;
            if b >= acc.peak.len() {
                acc.peak.resize(b + 1, 0.0);
                acc.sq.resize(b + 1, 0.0);
                acc.n.resize(b + 1, 0);
            }
            for &v in frame {
                let a = v.abs();
                acc.peak[b] = acc.peak[b].max(a);
                acc.sq[b] += (v * v) as f64;
            }
            acc.n[b] += acc.channels as u32;
        }
        let _ = buf.Unlock();
    }
    for a in accs {
        lanes[a.lane].values = a
            .peak
            .iter()
            .zip(a.sq.iter().zip(&a.n))
            .map(|(&p, (&sq, &n))| (p.min(1.0), if n > 0 { ((sq / n as f64).sqrt() as f32).min(1.0) } else { 0.0 }))
            .collect();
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
