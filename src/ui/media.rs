//! Media Foundation helpers for the window process:
//! * `FrameGrabber`: decodes single frames for the trim editor preview.
//! * `shrink`: re-encodes a clip to fit a size limit ("Shrink for Discord").
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::{Interface, Result, GUID, HSTRING, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;

const MF_VERSION: u32 = 0x0002_0070;
pub(super) const FIRST_VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub(super) const ALL_STREAMS: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const MEDIASOURCE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;

pub(super) fn mf_thread_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, 0);
    }
}

pub(super) fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

pub(super) fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

pub(super) fn attrs(pairs: &[(GUID, u32)], guids: &[(GUID, GUID)]) -> Result<IMFAttributes> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, (pairs.len() + guids.len()) as u32)?;
        let a = a.unwrap();
        for (k, v) in pairs {
            a.SetUINT32(k, *v)?;
        }
        for (k, v) in guids {
            a.SetGUID(k, v)?;
        }
        Ok(a)
    }
}

// ============================================================== audio ===

/// One audio track decoded to 32-bit float stereo, frame by frame, using
/// Windows' AAC decoder directly on the track's AAC frames (read by
/// `clipfile`), so the editor always gets exactly the track it asks for.
pub(super) struct TrackAudio {
    pub rate: u32,
    track: crate::clipfile::AudioTrackData,
    file: std::fs::File,
    mft: IMFTransform,
    channels: usize,
    out_size: u32,
    /// Output is 32-bit float (else 16-bit PCM).
    float: bool,
    /// Next AAC frame to decode.
    next: usize,
}

impl TrackAudio {
    /// The clip's main track: the enabled one (Shear's "Game + Microphone"), else the first.
    pub fn main(path: &Path) -> std::result::Result<Self, String> {
        let tracks = crate::clipfile::audio_track_data(path)?;
        let i = tracks.iter().position(|t| t.enabled).unwrap_or(0);
        let track = tracks.into_iter().nth(i).ok_or("clip has no AAC audio")?;
        crate::log::write(&format!("playback audio: track {i} '{}', {} Hz", track.name, track.sample_rate));
        Self::open(path, track)
    }

    pub fn open(path: &Path, track: crate::clipfile::AudioTrackData) -> std::result::Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let (mft, channels, out_size, float) = unsafe { Self::decoder(&track) }.map_err(|e| format!("AAC decoder: {e}"))?;
        Ok(Self { rate: track.sample_rate, track, file, mft, channels, out_size, float, next: 0 })
    }

    unsafe fn decoder(t: &crate::clipfile::AudioTrackData) -> Result<(IMFTransform, usize, u32, bool)> {
        let mft: IMFTransform = CoCreateInstance(&CLSID_MSAACDecMFT, None, CLSCTX_INPROC_SERVER)?;
        let inp = MFCreateMediaType()?;
        inp.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        inp.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        inp.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, t.sample_rate)?;
        inp.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, t.channels)?;
        inp.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?; // raw AAC frames
        // HEAACWAVEINFO after WAVEFORMATEX: payload type, profile, struct type,
        // reserved (12 bytes), then the AudioSpecificConfig.
        let mut ud = vec![0u8, 0, 0xFE, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        ud.extend_from_slice(&t.asc);
        inp.SetBlob(&MF_MT_USER_DATA, &ud)?;
        mft.SetInputType(0, &inp, 0)?;
        // Float output if offered, else 16-bit PCM.
        let mut chosen = None;
        for i in 0..16 {
            let Ok(o) = mft.GetOutputAvailableType(0, i) else { break };
            let sub = o.GetGUID(&MF_MT_SUBTYPE)?;
            if sub == MFAudioFormat_Float {
                chosen = Some(o);
                break;
            }
            if chosen.is_none() && sub == MFAudioFormat_PCM && o.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE).unwrap_or(0) == 16 {
                chosen = Some(o);
            }
        }
        let out = chosen.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        mft.SetOutputType(0, &out, 0)?;
        let channels = out.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(t.channels).max(1) as usize;
        let float = out.GetGUID(&MF_MT_SUBTYPE)? == MFAudioFormat_Float;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        let info = mft.GetOutputStreamInfo(0)?;
        Ok((mft, channels, info.cbSize.max(1024 * 8 * 8), float))
    }

    /// Continue from the AAC frame holding `t` seconds. Returns where that frame starts.
    pub fn seek(&mut self, t: f64) -> f64 {
        let s = &self.track.samples;
        let i = s.iter().rposition(|x| x.time <= t + 1e-9).unwrap_or(0);
        // One frame earlier primes the decoder (AAC frames overlap).
        self.next = i.saturating_sub(1);
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
        s.get(self.next).map(|x| x.time).unwrap_or(0.0)
    }

    /// Decode the next AAC frame into interleaved stereo floats (appended).
    /// Returns the frame's start time, or None at the end of the track.
    pub fn decode_next(&mut self, out: &mut Vec<f32>) -> Option<f64> {
        use std::io::{Read, Seek, SeekFrom};
        let s = *self.track.samples.get(self.next)?;
        self.next += 1;
        let mut data = vec![0u8; s.size as usize];
        if self.file.seek(SeekFrom::Start(s.offset)).is_err() || self.file.read_exact(&mut data).is_err() {
            return Some(s.time);
        }
        unsafe {
            let ok = (|| -> Result<()> {
                let buf = MFCreateMemoryBuffer(data.len() as u32)?;
                let mut p = std::ptr::null_mut();
                buf.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                buf.Unlock()?;
                buf.SetCurrentLength(data.len() as u32)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buf)?;
                sample.SetSampleTime((s.time * 1e7) as i64)?;
                self.mft.ProcessInput(0, &sample, 0)?;
                self.drain(out)
            })();
            if let Err(e) = ok {
                crate::log::write(&format!("AAC decode: {e}"));
            }
        }
        Some(s.time)
    }

    unsafe fn drain(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let (float, size) = (self.float, self.out_size);
        loop {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&MFCreateMemoryBuffer(size)?)?;
            let mut o = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(sample)),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let r = self.mft.ProcessOutput(0, &mut o, &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut o[0].pSample);
            drop(std::mem::ManuallyDrop::take(&mut o[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e),
            }
            let Some(sample) = sample else { return Ok(()) };
            let buf = sample.ConvertToContiguousBuffer()?;
            let mut p = std::ptr::null_mut();
            let mut len = 0u32;
            buf.Lock(&mut p, None, Some(&mut len))?;
            let ch = self.channels;
            if float {
                let d = std::slice::from_raw_parts(p as *const f32, len as usize / 4);
                for f in d.chunks_exact(ch) {
                    let (l, r) = if ch == 1 { (f[0], f[0]) } else { (f[0], f[1]) };
                    out.push(l);
                    out.push(r);
                }
            } else {
                let d = std::slice::from_raw_parts(p as *const i16, len as usize / 2);
                for f in d.chunks_exact(ch) {
                    let (l, r) = if ch == 1 { (f[0], f[0]) } else { (f[0], f[1]) };
                    out.push(l as f32 / 32768.0);
                    out.push(r as f32 / 32768.0);
                }
            }
            let _ = buf.Unlock();
        }
    }
}

/// Run the calling thread below normal priority: background decoding must
/// never make the window (or a game) stutter.
pub(super) fn background_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

fn duration_100ns(reader: &IMFSourceReader) -> Option<u64> {
    unsafe {
        let v = reader.GetPresentationAttribute(MEDIASOURCE, &MF_PD_DURATION).ok()?;
        u64::try_from(&v).ok()
    }
}

// ============================================================ frames ===

pub struct FrameRequest {
    pub path: PathBuf,
    pub seconds: f64,
    /// false: nearest keyframe at or before (fast); true: the exact frame.
    pub exact: bool,
    pub id: u64,
}

pub struct Frame {
    pub id: u64,
    pub image: Option<egui::ColorImage>,
}

pub struct FrameGrabber {
    tx: Sender<FrameRequest>,
    rx: Receiver<Frame>,
}

impl FrameGrabber {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, worker_rx) = channel::<FrameRequest>();
        let (worker_tx, rx) = channel::<Frame>();
        std::thread::Builder::new()
            .name("frames".into())
            .spawn(move || {
                mf_thread_init();
                let mut open: Option<(PathBuf, Reader)> = None;
                while let Ok(mut req) = worker_rx.recv() {
                    // Only the newest request matters while the user drags.
                    while let Ok(r) = worker_rx.try_recv() {
                        req = r;
                    }
                    if open.as_ref().map(|(p, _)| p != &req.path).unwrap_or(true) {
                        open = Reader::open(&req.path).ok().map(|r| (req.path.clone(), r));
                    }
                    let image = open.as_mut().and_then(|(_, r)| r.grab(req.seconds, req.exact, 3840).ok());
                    if worker_tx.send(Frame { id: req.id, image }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .unwrap();
        Self { tx, rx }
    }

    pub fn request(&self, r: FrameRequest) {
        let _ = self.tx.send(r);
    }

    pub fn poll(&self) -> Option<Frame> {
        let mut last = None;
        while let Ok(f) = self.rx.try_recv() {
            last = Some(f);
        }
        last
    }
}

struct Reader {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    crop: (u32, u32, u32, u32), // x, y, w, h of the visible picture
    frame_100ns: i64,
    /// Seconds (0 if unknown).
    duration: f64,
}

impl Reader {
    fn open(path: &Path) -> Result<Self> {
        unsafe {
            let a = attrs(&[(MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)], &[])?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &a)?;
            reader.SetStreamSelection(ALL_STREAMS, false)?;
            reader.SetStreamSelection(FIRST_VIDEO, true)?;
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(FIRST_VIDEO, None, &t)?;
            let cur = reader.GetCurrentMediaType(FIRST_VIDEO)?;
            let (width, height) = unpack(cur.GetUINT64(&MF_MT_FRAME_SIZE)?);
            let mut crop = (0, 0, width, height);
            // Decoders often pad to 16 lines (1080 -> 1088); the aperture says what's real.
            let mut blob = [0u8; 16];
            if cur.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut blob, None).is_ok() {
                let x = i16::from_le_bytes([blob[2], blob[3]]).max(0) as u32;
                let y = i16::from_le_bytes([blob[6], blob[7]]).max(0) as u32;
                let w = i32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]).max(0) as u32;
                let h = i32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]).max(0) as u32;
                if w > 0 && h > 0 && x + w <= width && y + h <= height {
                    crop = (x, y, w, h);
                }
            }
            let (num, den) = cur.GetUINT64(&MF_MT_FRAME_RATE).map(unpack).unwrap_or((60, 1));
            let frame_100ns = (10_000_000i64 * den.max(1) as i64 / num.max(1) as i64).max(1);
            let duration = duration_100ns(&reader).map(|d| d as f64 / 1e7).unwrap_or(0.0);
            Ok(Self { reader, width, height, crop, frame_100ns, duration })
        }
    }

    /// Decode the frame at `seconds`, downscaled to at most `max_w` pixels wide.
    fn grab(&mut self, seconds: f64, exact: bool, max_w: usize) -> Result<egui::ColorImage> {
        unsafe {
            let target = (seconds.max(0.0) * 1e7) as i64;
            self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(target))?;
            let mut best: Option<IMFSample> = None;
            for _ in 0..900 {
                let mut flags = 0u32;
                let mut ts = 0i64;
                let mut sample = None;
                self.reader.ReadSample(FIRST_VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
                if let Some(s) = sample {
                    let done = !exact || ts + self.frame_100ns / 2 >= target;
                    best = Some(s);
                    if done {
                        break;
                    }
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
            let s = best.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            self.to_image(&s, max_w)
        }
    }

    unsafe fn to_image(&self, s: &IMFSample, max_w: usize) -> Result<egui::ColorImage> {
        let buf = s.ConvertToContiguousBuffer()?;
        let (w, h) = (self.width as usize, self.height as usize);
        let mut scan0 = std::ptr::null_mut();
        let mut pitch = (w * 4) as i32;
        let two_d = buf.cast::<IMF2DBuffer>().ok();
        let mut locked_2d = false;
        if let Some(b) = &two_d {
            if b.Lock2D(&mut scan0, &mut pitch).is_ok() {
                locked_2d = true;
            }
        }
        if !locked_2d {
            let mut len = 0u32;
            buf.Lock(&mut scan0, None, Some(&mut len))?;
            if (len as usize) < w * h * 4 {
                let _ = buf.Unlock();
                return Err(windows::Win32::Foundation::E_FAIL.into());
            }
        }
        let (cx, cy, cw, ch) = (self.crop.0 as usize, self.crop.1 as usize, self.crop.2 as usize, self.crop.3 as usize);
        // Box-downscale to at most `max_w` px wide.
        let scale = (cw as f64 / max_w.max(1) as f64).ceil().max(1.0) as usize;
        let (ow, oh) = (cw / scale, ch / scale);
        let mut px = vec![0u8; ow * oh * 4];
        for oy in 0..oh {
            for ox in 0..ow {
                let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                for dy in 0..scale {
                    let row = scan0.offset((cy + oy * scale + dy) as isize * pitch as isize);
                    for dx in 0..scale {
                        let p = row.add((cx + ox * scale + dx) * 4);
                        b += *p as u32;
                        g += *p.add(1) as u32;
                        r += *p.add(2) as u32;
                    }
                }
                let n = (scale * scale) as u32;
                let i = (oy * ow + ox) * 4;
                px[i] = (r / n) as u8;
                px[i + 1] = (g / n) as u8;
                px[i + 2] = (b / n) as u8;
                px[i + 3] = 255;
            }
        }
        if locked_2d {
            let _ = two_d.unwrap().Unlock2D();
        } else {
            let _ = buf.Unlock();
        }
        Ok(egui::ColorImage::from_rgba_unmultiplied([ow, oh], &px))
    }
}

// ===================================================== hover preview ===

/// Frames per clip for hover scrubbing.
pub const HOVER_FRAMES: usize = 8;

pub struct HoverFrame {
    pub path: PathBuf,
    /// Frame slot, or `None` if the clip can't be decoded at all.
    pub index: Option<usize>,
    pub image: Option<egui::ColorImage>,
}

/// Decodes a few small keyframe-only frames of the clip being hovered.
/// Hovering another clip abandons the current one.
pub struct HoverGrabber {
    tx: Sender<PathBuf>,
    rx: Receiver<HoverFrame>,
}

impl HoverGrabber {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, worker_rx) = channel::<PathBuf>();
        let (worker_tx, rx) = channel::<HoverFrame>();
        std::thread::Builder::new()
            .name("hover".into())
            .spawn(move || {
                background_priority();
                mf_thread_init();
                let mut pending: Option<PathBuf> = None;
                'next: loop {
                    let mut path = match pending.take() {
                        Some(p) => p,
                        None => match worker_rx.recv() {
                            Ok(p) => p,
                            Err(_) => break,
                        },
                    };
                    while let Ok(p) = worker_rx.try_recv() {
                        path = p;
                    }
                    let mut reader = match Reader::open(&path) {
                        Ok(r) if r.duration > 0.0 => r,
                        _ => {
                            let _ = worker_tx.send(HoverFrame { path, index: None, image: None });
                            ctx.request_repaint();
                            continue;
                        }
                    };
                    for i in 0..HOVER_FRAMES {
                        if let Ok(p) = worker_rx.try_recv() {
                            pending = Some(p);
                            continue 'next;
                        }
                        let t = reader.duration * (i as f64 + 0.5) / HOVER_FRAMES as f64;
                        let image = reader.grab(t, false, 320).ok();
                        if worker_tx.send(HoverFrame { path: path.clone(), index: Some(i), image }).is_err() {
                            break 'next;
                        }
                        ctx.request_repaint();
                    }
                }
            })
            .unwrap();
        Self { tx, rx }
    }

    pub fn request(&self, path: PathBuf) {
        let _ = self.tx.send(path);
    }

    pub fn poll(&self) -> Vec<HoverFrame> {
        self.rx.try_iter().collect()
    }
}

// ============================================================ shrink ===

pub enum ShrinkUpdate {
    Progress(PathBuf, f32),
    /// Ok(path of the small file; may be the original if it already fits).
    Done(PathBuf, std::result::Result<PathBuf, String>),
}

/// Re-encode `src` to fit in `limit_mb` on a background thread.
pub fn shrink(src: PathBuf, limit_mb: u32, tx: Sender<ShrinkUpdate>, ctx: egui::Context) {
    std::thread::Builder::new()
        .name("shrink".into())
        .spawn(move || {
            mf_thread_init();
            let progress = |f: f32| {
                let _ = tx.send(ShrinkUpdate::Progress(src.clone(), f));
                ctx.request_repaint();
            };
            let r = shrink_blocking(&src, limit_mb as u64 * 1_000_000, &progress);
            if let Err(e) = &r {
                crate::log::write(&format!("shrink {}: {e}", src.display()));
            }
            let _ = tx.send(ShrinkUpdate::Done(src.clone(), r));
            ctx.request_repaint();
        })
        .unwrap();
}

/// "Export for Twitter" on a background thread: an H.264 copy that Twitter
/// accepts. Reports through the shrink channel (the UI tells them apart).
pub fn export_twitter(src: PathBuf, tx: Sender<ShrinkUpdate>, ctx: egui::Context) {
    std::thread::Builder::new()
        .name("export-twitter".into())
        .spawn(move || {
            mf_thread_init();
            let progress = |f: f32| {
                let _ = tx.send(ShrinkUpdate::Progress(src.clone(), f));
                ctx.request_repaint();
            };
            let r = export_twitter_blocking(&src, &progress);
            if let Err(e) = &r {
                crate::log::write(&format!("export for Twitter {}: {e}", src.display()));
            }
            let _ = tx.send(ShrinkUpdate::Done(src.clone(), r));
            ctx.request_repaint();
        })
        .unwrap();
}

/// Twitter's limits: H.264 High + AAC-LC, at most 1920×1200 and 60 fps, 512 MB.
fn export_twitter_blocking(src: &Path, progress: &dyn Fn(f32)) -> std::result::Result<PathBuf, String> {
    let codec_hint = || match crate::clipfile::quick_info(src) {
        Some(q) if q.codec_name() == "AV1" => " (AV1 clips need Microsoft's free \"AV1 Video Extension\" to be decoded)".to_string(),
        _ => String::new(),
    };
    let (w, h, fps, dur) = unsafe { probe(src) }.map_err(|e| format!("can't read clip: {e}{}", codec_hint()))?;
    let secs = (dur as f64 / 1e7).max(0.5);
    let scale = (1920.0 / w.max(1) as f64).min(1200.0 / h.max(1) as f64).min(1.0);
    let out_w = ((w as f64 * scale) as u32).max(2) & !1;
    let out_h = ((h as f64 * scale) as u32).max(2) & !1;
    let step = fps.div_ceil(60).max(1);
    let out_fps = (fps / step).max(1);
    // Sharp, but well inside Twitter's 512 MB.
    let quality = (out_w as f64 * out_h as f64 * out_fps as f64 * 0.12).clamp(5e6, 25e6);
    let budget = 512e6 * 8.0 * 0.9 / secs - 128_000.0;
    let video_bps = quality.min(budget);
    if video_bps < 500_000.0 {
        return Err(format!("{secs:.0} s is too long for Twitter's 512 MB limit, trim it first"));
    }
    let p = Plan { width: out_w, height: out_h, fps: out_fps, step, video_bps: video_bps as u32, audio_bytes_per_sec: 16_000 };
    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let dst = src.with_file_name(format!("{stem} (Twitter).mp4"));
    let tmp = dst.with_extension("mp4.part");
    unsafe { encode(src, &tmp, &p, dur, progress) }.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("encoding failed: {e}{}", codec_hint())
    })?;
    if dst.exists() {
        let _ = std::fs::remove_file(&dst);
    }
    std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
    crate::clipmeta::mark_shear(&dst);
    Ok(dst)
}

struct Plan {
    width: u32,
    height: u32,
    fps: u32,
    /// Keep every n-th source frame.
    step: u32,
    video_bps: u32,
    audio_bytes_per_sec: u32,
}

fn shrink_blocking(src: &Path, limit: u64, progress: &dyn Fn(f32)) -> std::result::Result<PathBuf, String> {
    let size = std::fs::metadata(src).map_err(|e| e.to_string())?.len();
    if size <= limit {
        return Ok(src.to_path_buf()); // already fits
    }
    let codec_hint = || match crate::clipfile::quick_info(src) {
        Some(q) if q.codec_name() == "AV1" => " (AV1 clips need Microsoft's free \"AV1 Video Extension\" to be decoded)".to_string(),
        _ => String::new(),
    };
    let (src_w, src_h, src_fps, dur) = unsafe { probe(src) }.map_err(|e| format!("can't read clip: {e}{}", codec_hint()))?;
    let secs = (dur as f64 / 1e7).max(0.5);
    let audio_bytes_per_sec = if limit <= 10_000_000 { 12_000 } else { 16_000 }; // 96 / 128 kbps
    // 8 % headroom for the container and encoder overshoot.
    let mut video_bps = (limit as f64 * 8.0 * 0.92 / secs) - audio_bytes_per_sec as f64 * 8.0;
    if video_bps < 150_000.0 {
        return Err(format!("{:.0} s is too long for {} MB — trim it first", secs, limit / 1_000_000));
    }

    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let dst = src.with_file_name(format!("{stem} ({} MB).mp4", limit / 1_000_000));
    let tmp = dst.with_extension("mp4.part");

    for _attempt in 0..3 {
        let p = plan(src_w, src_h, src_fps, video_bps as u32, audio_bytes_per_sec);
        unsafe { encode(src, &tmp, &p, dur, progress) }.map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("encoding failed: {e}{}", codec_hint())
        })?;
        let got = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(u64::MAX);
        if got <= limit {
            if dst.exists() {
                let _ = std::fs::remove_file(&dst);
            }
            std::fs::rename(&tmp, &dst).map_err(|e| e.to_string())?;
            crate::clipmeta::mark_shear(&dst);
            return Ok(dst);
        }
        // Encoder overshot: aim lower in proportion and try again.
        video_bps *= limit as f64 / got as f64 * 0.92;
    }
    let _ = std::fs::remove_file(&tmp);
    Err("couldn't get the clip small enough — try trimming it".into())
}

fn plan(w: u32, h: u32, fps: u32, video_bps: u32, audio_bytes_per_sec: u32) -> Plan {
    let max_h = match video_bps {
        b if b >= 9_000_000 => 1440,
        b if b >= 5_000_000 => 1080,
        b if b >= 2_500_000 => 720,
        b if b >= 1_200_000 => 540,
        _ => 360,
    };
    let out_h = h.min(max_h).max(2) & !1;
    let out_w = ((w as u64 * out_h as u64 / h.max(1) as u64) as u32).max(2) & !1;
    let cap = if video_bps < 3_000_000 { 30 } else { 60 };
    let step = fps.div_ceil(cap).max(1);
    Plan { width: out_w, height: out_h, fps: (fps / step).max(1), step, video_bps, audio_bytes_per_sec }
}

/// 16-bit PCM bytes as a Media Foundation sample.
unsafe fn pcm_sample(bytes: &[u8]) -> Result<IMFSample> {
    let buf = MFCreateMemoryBuffer(bytes.len() as u32)?;
    let mut p = std::ptr::null_mut();
    buf.Lock(&mut p, None, None)?;
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
    buf.Unlock()?;
    buf.SetCurrentLength(bytes.len() as u32)?;
    let s = MFCreateSample()?;
    s.AddBuffer(&buf)?;
    Ok(s)
}

unsafe fn probe(src: &Path) -> Result<(u32, u32, u32, u64)> {
    let reader = MFCreateSourceReaderFromURL(&HSTRING::from(src.as_os_str()), None)?;
    let t = reader.GetNativeMediaType(FIRST_VIDEO, 0)?;
    let (w, h) = unpack(t.GetUINT64(&MF_MT_FRAME_SIZE)?);
    let (n, d) = t.GetUINT64(&MF_MT_FRAME_RATE).map(unpack).unwrap_or((60, 1));
    let fps = ((n as f64 / d.max(1) as f64).round() as u32).clamp(1, 240);
    let dur = duration_100ns(&reader).unwrap_or(0);
    Ok((w, h, fps, dur))
}

unsafe fn encode(src: &Path, dst: &Path, p: &Plan, dur: u64, progress: &dyn Fn(f32)) -> Result<()> {
    // Decoder side: scale + convert to NV12 inside the source reader.
    let ra = attrs(&[(MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)], &[])?;
    let reader = MFCreateSourceReaderFromURL(&HSTRING::from(src.as_os_str()), &ra)?;
    reader.SetStreamSelection(ALL_STREAMS, false)?;
    reader.SetStreamSelection(FIRST_VIDEO, true)?;
    // Sound: the clip's main track (Shear's mix), decoded by us. Windows' MP4
    // reader can hand out the wrong one of several audio tracks.
    let mut audio = TrackAudio::main(src).ok().filter(|a| a.rate == 48_000 || a.rate == 44_100);

    let vin = MFCreateMediaType()?;
    vin.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    vin.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
    vin.SetUINT64(&MF_MT_FRAME_SIZE, pack(p.width, p.height))?;
    vin.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
    vin.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    // No frame rate here: the reader keeps the source rate and frames are
    // dropped below (every `step`-th kept), so conversions don't stack.
    reader.SetCurrentMediaType(FIRST_VIDEO, None, &vin)?;
    // What the encoder is told it receives: the reduced rate.
    let venc_in = MFCreateMediaType()?;
    vin.CopyAllItems(&venc_in)?;
    venc_in.SetUINT64(&MF_MT_FRAME_RATE, pack(p.fps, 1))?;

    let rate = audio.as_ref().map(|a| a.rate).unwrap_or(48_000);
    let ain = MFCreateMediaType()?;
    ain.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
    ain.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
    ain.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
    ain.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
    ain.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
    ain.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
    ain.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * 4)?;

    // Encoder side: hardware H.264 + AAC into MP4.
    let wa = attrs(
        // moov first ("fast start"): what upload sites expect.
        &[(MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1), (MF_SINK_WRITER_DISABLE_THROTTLING, 1), (MF_MPEG4SINK_MOOV_BEFORE_MDAT, 1)],
        &[(MF_TRANSCODE_CONTAINERTYPE, MFTranscodeContainerType_MPEG4)],
    )?;
    let writer = MFCreateSinkWriterFromURL(&HSTRING::from(dst.as_os_str()), None, &wa)?;

    let vout = MFCreateMediaType()?;
    vout.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    vout.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
    vout.SetUINT32(&MF_MT_AVG_BITRATE, p.video_bps)?;
    vout.SetUINT64(&MF_MT_FRAME_SIZE, pack(p.width, p.height))?;
    vout.SetUINT64(&MF_MT_FRAME_RATE, pack(p.fps, 1))?;
    vout.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
    vout.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    vout.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
    let vs = writer.AddStream(&vout)?;
    writer.SetInputMediaType(vs, &venc_in, None)?;

    let mut astream = None;
    if audio.is_some() {
        let aout = MFCreateMediaType()?;
        aout.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        aout.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        aout.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        aout.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        aout.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        aout.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, p.audio_bytes_per_sec)?;
        let a = writer.AddStream(&aout)?;
        writer.SetInputMediaType(a, &ain, None)?;
        astream = Some(a);
    }
    writer.BeginWriting()?;

    // Write the sound up to `until` (100 ns), interleaved with the pictures.
    let mut pcm: Vec<f32> = Vec::new();
    let mut audio_done = audio.is_none();
    let mut write_audio = |until: i64| -> Result<()> {
        let (Some(a), Some(stream)) = (audio.as_mut(), astream) else { return Ok(()) };
        while !audio_done {
            pcm.clear();
            let Some(t) = a.decode_next(&mut pcm) else {
                audio_done = true;
                break;
            };
            if !pcm.is_empty() {
                let bytes: Vec<u8> = pcm.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
                let s = pcm_sample(&bytes)?;
                s.SetSampleTime((t * 1e7) as i64)?;
                s.SetSampleDuration((pcm.len() as i64 / 2) * 10_000_000 / rate as i64)?;
                writer.WriteSample(stream, &s)?;
            }
            if (t * 1e7) as i64 > until {
                break;
            }
        }
        Ok(())
    };

    let mut kinds: HashMap<u32, bool> = HashMap::new(); // stream -> is_video
    let mut ended = 0;
    let wanted = 1;
    let mut frame_no: u64 = 0;
    let frame_dur = 10_000_000i64 / p.fps.max(1) as i64;
    let mut last_report = 0.0f32;
    while ended < wanted {
        let mut idx = 0u32;
        let mut flags = 0u32;
        let mut ts = 0i64;
        let mut sample = None;
        reader.ReadSample(FIRST_VIDEO, 0, Some(&mut idx), Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
        let is_video = *kinds.entry(idx).or_insert_with(|| {
            reader
                .GetCurrentMediaType(idx)
                .and_then(|t| t.GetGUID(&MF_MT_MAJOR_TYPE))
                .map(|g| g == MFMediaType_Video)
                .unwrap_or(false)
        });
        if let Some(s) = sample {
            if is_video {
                if frame_no % p.step as u64 == 0 {
                    s.SetSampleDuration(frame_dur)?;
                    writer.WriteSample(vs, &s)?;
                    write_audio(ts + 5_000_000)?;
                }
                frame_no += 1;
                if dur > 0 {
                    let f = (ts as f64 / dur as f64).clamp(0.0, 1.0) as f32;
                    if f - last_report > 0.02 {
                        last_report = f;
                        progress(f);
                    }
                }
            }
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            ended += 1;
        }
    }
    write_audio(i64::MAX)?;
    writer.Finalize()?;
    progress(1.0);
    Ok(())
}
