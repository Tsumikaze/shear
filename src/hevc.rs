//! Shear's own HEVC decoder, so HEVC clips show and play in the editor even
//! when Windows has no HEVC decoder (Microsoft's "HEVC Video Extensions").
//!
//! Frames are read straight from the MP4 (`clipfile::video_track_data`) and
//! decoded on the CPU by libde265 (bundled, LGPL-3.0, see
//! `third_party/libde265`). No Windows calls, so it's testable anywhere.
use crate::clipfile::{self, VideoTrackData};
use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[allow(non_snake_case)]
extern "C" {
    fn de265_new_decoder() -> *mut c_void;
    fn de265_start_worker_threads(ctx: *mut c_void, threads: i32) -> i32;
    fn de265_free_decoder(ctx: *mut c_void) -> i32;
    fn de265_push_NAL(ctx: *mut c_void, data: *const c_void, len: i32, pts: i64, user: *mut c_void) -> i32;
    fn de265_flush_data(ctx: *mut c_void) -> i32;
    fn de265_decode(ctx: *mut c_void, more: *mut i32) -> i32;
    fn de265_reset(ctx: *mut c_void);
    fn de265_get_next_picture(ctx: *mut c_void) -> *const c_void;
    fn de265_get_image_width(img: *const c_void, channel: i32) -> i32;
    fn de265_get_image_height(img: *const c_void, channel: i32) -> i32;
    fn de265_get_image_plane(img: *const c_void, channel: i32, stride: *mut i32) -> *const u8;
    fn de265_get_image_PTS(img: *const c_void) -> i64;
    fn de265_get_bits_per_pixel(img: *const c_void, channel: i32) -> i32;
    fn de265_get_chroma_format(img: *const c_void) -> i32;
    fn de265_get_image_full_range_flag(img: *const c_void) -> i32;
    fn de265_get_image_matrix_coefficients(img: *const c_void) -> i32;
    fn de265_set_verbosity(level: i32);
}

const WAITING_FOR_INPUT: i32 = 13;

/// A decoded picture, RGBA, possibly scaled down.
pub struct Picture {
    /// Presentation time in seconds.
    pub time: f64,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub struct HevcReader {
    file: File,
    track: VideoTrackData,
    len_size: usize,
    params: Vec<Vec<u8>>,
    ctx: *mut c_void,
    /// Next sample (decode order) to feed, and where to stop feeding.
    next: usize,
    limit: usize,
    flushed: bool,
    buf: Vec<u8>,
    /// Time of the last picture handed out (None after a seek).
    last: Option<f64>,
}

// The decoder context is only ever used by the thread that owns the reader.
unsafe impl Send for HevcReader {}

impl Drop for HevcReader {
    fn drop(&mut self) {
        unsafe {
            de265_free_decoder(self.ctx);
        }
    }
}

/// Is this clip HEVC (by its sample entry)?
pub fn is_hevc(path: &Path) -> bool {
    clipfile::quick_info(path).is_some_and(|q| q.codec_name() == "HEVC")
}

impl HevcReader {
    pub fn open(path: &Path) -> Result<Self, String> {
        // libde265's own threads only help streams with WPP/tiles; a couple
        // is plenty and leaves the CPU to the window.
        Self::open_with_threads(path, 2)
    }

    /// `threads`: libde265's own worker threads (they only help with
    /// WPP/tiles; GOP-parallel playback uses few per decoder).
    pub fn open_with_threads(path: &Path, threads: usize) -> Result<Self, String> {
        let track = clipfile::video_track_data(path)?;
        if !matches!(&track.fourcc, b"hvc1" | b"hev1") {
            return Err("not an HEVC clip".into());
        }
        let (len_size, params) = track.hevc_params().ok_or("bad hvcC")?;
        let file = File::open(path).map_err(|e| e.to_string())?;
        let ctx = unsafe {
            de265_set_verbosity(0);
            de265_new_decoder()
        };
        if ctx.is_null() {
            return Err("can't start the HEVC decoder".into());
        }
        unsafe { de265_start_worker_threads(ctx, threads.max(1) as i32) };
        let mut r = Self { file, track, len_size, params, ctx, next: 0, limit: usize::MAX, flushed: false, buf: Vec::new(), last: None };
        r.push_params();
        Ok(r)
    }

    /// Coded size from the MP4 (tkhd).
    pub fn size(&self) -> (u32, u32) {
        (self.track.width, self.track.height)
    }

    pub fn frame_count(&self) -> usize {
        self.track.samples.len()
    }

    /// Total video bytes (for picking a bitrate when re-encoding).
    pub fn video_bytes(&self) -> u64 {
        self.track.samples.iter().map(|s| s.size as u64).sum()
    }

    pub fn duration(&self) -> f64 {
        let s = &self.track.samples;
        let last = s.iter().map(|x| x.time).fold(0.0, f64::max);
        let step = if s.len() > 1 { last / (s.len() - 1) as f64 } else { 0.0 };
        last + step
    }

    fn push_params(&mut self) {
        for p in &self.params {
            unsafe { de265_push_NAL(self.ctx, p.as_ptr() as _, p.len() as i32, -1, std::ptr::null_mut()) };
        }
    }

    /// Start decoding again from the keyframe at or before `t`.
    pub fn seek(&mut self, t: f64) {
        unsafe { de265_reset(self.ctx) };
        self.push_params();
        self.next = self.track.keyframe_before(t);
        self.limit = usize::MAX;
        self.flushed = false;
        self.last = None;
    }

    /// Decode only samples `start..end` (decode order) from here on:
    /// one independent group of pictures.
    fn seek_range(&mut self, start: usize, end: usize) {
        unsafe { de265_reset(self.ctx) };
        self.push_params();
        self.next = start;
        self.limit = end;
        self.flushed = false;
        self.last = None;
    }

    /// Sample index ranges of the clip's GOPs (keyframe to next keyframe).
    pub fn gops(&self) -> Vec<(usize, usize)> {
        let keys: Vec<usize> = self.track.samples.iter().enumerate().filter(|(_, s)| s.key).map(|(i, _)| i).collect();
        let n = self.track.samples.len();
        let mut out: Vec<(usize, usize)> = keys.windows(2).map(|w| (w[0], w[1])).collect();
        if let Some(&last) = keys.last() {
            out.push((last, n));
        }
        if out.is_empty() && n > 0 {
            out.push((0, n));
        }
        out
    }

    /// Feed the next frame's NAL units. False at the end of the clip.
    fn feed(&mut self) -> bool {
        if self.next >= self.limit {
            return false;
        }
        let Some(s) = self.track.samples.get(self.next).copied() else { return false };
        let idx = self.next as i64;
        self.next += 1;
        self.buf.resize(s.size as usize, 0);
        if self.file.seek(SeekFrom::Start(s.offset)).is_err() || self.file.read_exact(&mut self.buf).is_err() {
            return true; // unreadable frame: skip it
        }
        let mut i = 0;
        while i + self.len_size <= self.buf.len() {
            let mut n = 0usize;
            for b in &self.buf[i..i + self.len_size] {
                n = (n << 8) | *b as usize;
            }
            i += self.len_size;
            let end = (i + n).min(self.buf.len());
            unsafe { de265_push_NAL(self.ctx, self.buf[i..end].as_ptr() as _, (end - i) as i32, idx, std::ptr::null_mut()) };
            i = end;
        }
        true
    }

    /// The next picture in display order, scaled to at most `max_w` wide.
    pub fn next_picture(&mut self, max_w: usize) -> Option<Picture> {
        let (img, time) = self.next_image()?;
        Some(unsafe { convert(&Yuv::of(img), time, max_w) })
    }

    /// The next decoded image (valid until the next decoder call) and its time.
    fn next_image(&mut self) -> Option<(*const c_void, f64)> {
        let mut spins = 0;
        loop {
            let img = unsafe { de265_get_next_picture(self.ctx) };
            if !img.is_null() {
                let pts = unsafe { de265_get_image_PTS(img) };
                let time = self.track.samples.get(pts.max(0) as usize).map(|s| s.time).unwrap_or(0.0);
                self.last = Some(time);
                return Some((img, time));
            }
            let mut more = 0;
            let err = unsafe { de265_decode(self.ctx, &mut more) };
            if err == WAITING_FOR_INPUT || more == 0 {
                if self.feed() {
                    continue;
                }
                if !self.flushed {
                    unsafe { de265_flush_data(self.ctx) };
                    self.flushed = true;
                    continue;
                }
                if more == 0 {
                    return None;
                }
            }
            spins += 1;
            if spins > 100_000 {
                return None; // the decoder is stuck on a broken stream
            }
        }
    }

    /// The picture shown at `t`: decodes from the keyframe before it. With
    /// `exact` false, the keyframe itself (fast, for thumbnails / scrubbing).
    pub fn picture_at(&mut self, t: f64, exact: bool, max_w: usize) -> Option<Picture> {
        // Scrubbing forward within the same GOP: keep decoding instead of
        // starting over from the keyframe.
        let k = self.track.keyframe_before(t);
        let ahead = self.last.is_some_and(|l| exact && l < t && self.track.keyframe_before(l) == k);
        if !ahead {
            self.seek(t);
        }
        // The picture nearest to `t` (the first one less than half a frame before it).
        let half = self.duration() / self.track.samples.len().max(1) as f64 / 2.0;
        let mut last = None;
        while let Some(p) = self.next_picture(max_w) {
            if !exact || p.time + half >= t {
                return Some(p);
            }
            last = Some(p);
        }
        last
    }
}

/// A view of a YUV picture: libde265's output, or a `SmallFrame`.
struct Yuv {
    w: usize,
    h: usize,
    cw: usize,
    ch: usize,
    mono: bool,
    /// 8, or 10+ (16-bit samples).
    bits: i32,
    planes: [(*const u8, usize); 3],
    full: bool,
    matrix: i32,
}

// Only read, from scoped threads, while the picture is alive.
unsafe impl Sync for Yuv {}

impl Yuv {
    unsafe fn of(img: *const c_void) -> Self {
        let (w, h) = (de265_get_image_width(img, 0) as usize, de265_get_image_height(img, 0) as usize);
        let mono = de265_get_chroma_format(img) == 0;
        let (cw, ch) = if mono { (w, h) } else { (de265_get_image_width(img, 1).max(1) as usize, de265_get_image_height(img, 1).max(1) as usize) };
        let mut planes = [(std::ptr::null(), 0usize); 3];
        for (c, p) in planes.iter_mut().enumerate() {
            if mono && c > 0 {
                continue;
            }
            let mut stride = 0i32;
            let ptr = de265_get_image_plane(img, c as i32, &mut stride);
            *p = (ptr, stride.max(0) as usize);
        }
        if mono {
            planes[1] = planes[0];
            planes[2] = planes[0];
        }
        Yuv {
            w,
            h,
            cw,
            ch,
            mono,
            bits: de265_get_bits_per_pixel(img, 0),
            planes,
            full: de265_get_image_full_range_flag(img) != 0,
            matrix: de265_get_image_matrix_coefficients(img),
        }
    }

    #[inline]
    fn px(&self, c: usize, x: usize, y: usize) -> i32 {
        let (p, stride) = self.planes[c];
        unsafe {
            if self.bits > 8 {
                (*(p.add(y * stride) as *const u16).add(x) >> (self.bits - 8)) as i32
            } else {
                *p.add(y * stride + x) as i32
            }
        }
    }
}

/// A decoded picture kept small for playback: 8-bit 4:2:0 at reduced size
/// (about 1.4 MB at 1280×720), converted to RGBA only when it's shown.
pub struct SmallFrame {
    pub time: f64,
    w: usize,
    h: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
    full: bool,
    matrix: i32,
}

impl SmallFrame {
    /// Nearest-neighbour shrink of a decoded image to at most `max_w` wide.
    fn from_yuv(src: &Yuv, time: f64, max_w: usize) -> Self {
        let w = (src.w.min(max_w.max(16))) & !1;
        let h = (((src.h * w) / src.w.max(1)).max(2)) & !1;
        let (cw, ch) = (w / 2, h / 2);
        let mut y = vec![0u8; w * h];
        let xs: Vec<usize> = (0..w).map(|ox| ox * src.w / w).collect();
        for oy in 0..h {
            let sy = oy * src.h / h;
            let row = &mut y[oy * w..(oy + 1) * w];
            if src.bits <= 8 && w == src.w {
                // Same size: copy the row.
                let (p, stride) = src.planes[0];
                row.copy_from_slice(unsafe { std::slice::from_raw_parts(p.add(sy * stride), w) });
            } else {
                for (ox, d) in row.iter_mut().enumerate() {
                    *d = src.px(0, xs[ox], sy) as u8;
                }
            }
        }
        let (mut u, mut v) = (vec![128u8; cw * ch], vec![128u8; cw * ch]);
        if !src.mono {
            for oy in 0..ch {
                let sy = (oy * src.ch / ch).min(src.ch - 1);
                for ox in 0..cw {
                    let sx = (ox * src.cw / cw).min(src.cw - 1);
                    u[oy * cw + ox] = src.px(1, sx, sy) as u8;
                    v[oy * cw + ox] = src.px(2, sx, sy) as u8;
                }
            }
        }
        SmallFrame { time, w, h, y, u, v, full: src.full, matrix: src.matrix }
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    /// Write as NV12 (Y plane, then interleaved U/V) with `pitch` bytes per row.
    pub fn write_nv12(&self, out: &mut [u8], pitch: usize) {
        let (w, h) = (self.w, self.h);
        for y in 0..h {
            out[y * pitch..y * pitch + w].copy_from_slice(&self.y[y * w..(y + 1) * w]);
        }
        let uv = &mut out[h * pitch..];
        let cw = w / 2;
        for y in 0..h / 2 {
            let row = &mut uv[y * pitch..y * pitch + w];
            for x in 0..cw {
                row[2 * x] = self.u[y * cw + x];
                row[2 * x + 1] = self.v[y * cw + x];
            }
        }
    }

    pub fn picture(&self) -> Picture {
        let view = Yuv {
            w: self.w,
            h: self.h,
            cw: self.w / 2,
            ch: self.h / 2,
            mono: false,
            bits: 8,
            planes: [(self.y.as_ptr(), self.w), (self.u.as_ptr(), self.w / 2), (self.v.as_ptr(), self.w / 2)],
            full: self.full,
            matrix: self.matrix,
        };
        unsafe { convert(&view, self.time, usize::MAX) }
    }
}

/// YUV (8 or 10 bit, 4:2:0/4:2:2/4:4:4) → RGBA, nearest-neighbour downscale,
/// bilinear chroma.
unsafe fn convert(src: &Yuv, time: f64, max_w: usize) -> Picture {
    let (w, h, cw, ch, mono) = (src.w, src.h, src.cw.max(1), src.ch.max(1), src.mono);
    // BT.601 for SD-style matrices (5, 6), BT.709 otherwise; limited range unless flagged.
    let (kr, kb) = if src.matrix == 5 || src.matrix == 6 { (0.299, 0.114) } else { (0.2126, 0.0722) };
    let kg = 1.0 - kr - kb;
    let (ys, cs) = if src.full { (1.0, 1.0) } else { (255.0 / 219.0, 255.0 / 224.0) };
    let fx = |v: f64| (v * 65536.0).round() as i32;
    let (cy, crv, cgu, cgv, cbu) = (
        fx(ys),
        fx(cs * 2.0 * (1.0 - kr)),
        fx(cs * 2.0 * (1.0 - kb) * kb / kg),
        fx(cs * 2.0 * (1.0 - kr) * kr / kg),
        fx(cs * 2.0 * (1.0 - kb)),
    );
    let y0 = if src.full { 0 } else { 16 };

    let out_w = w.min(max_w.max(16));
    let out_h = ((h * out_w) / w.max(1)).max(1);
    // Chroma is upsampled bilinearly (left-sited horizontally, centred
    // vertically, as H.264/HEVC 4:2:0 is): smooth colour edges. Rows are
    // converted on several threads.
    let (hx, hy) = ((w / cw).max(1), (h / ch).max(1)); // 2 for 4:2:0
    let mut rgba = vec![255u8; out_w * out_h * 4];
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 2);
    let band = out_h.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (bi, chunk) in rgba.chunks_mut(band * out_w * 4).enumerate() {
            scope.spawn(move || {
                // Chroma rows blended vertically, then sampled horizontally.
                let mut urow = vec![0i32; cw];
                let mut vrow = vec![0i32; cw];
                for (ry, row) in chunk.chunks_mut(out_w * 4).enumerate() {
                    let oy = bi * band + ry;
                    let y = oy * h / out_h;
                    if !mono {
                        let fy = if hy > 1 { ((y * 256 + 128) / hy).saturating_sub(128) } else { y * 256 };
                        let (c0, c1) = ((fy >> 8).min(ch - 1), ((fy >> 8) + 1).min(ch - 1));
                        let ay = (fy & 255) as i32;
                        for cx in 0..cw {
                            urow[cx] = src.px(1, cx, c0) * (256 - ay) + src.px(1, cx, c1) * ay;
                            vrow[cx] = src.px(2, cx, c0) * (256 - ay) + src.px(2, cx, c1) * ay;
                        }
                    }
                    for ox in 0..out_w {
                        let x = ox * w / out_w;
                        let yy = (src.px(0, x, y) - y0) * cy;
                        let (u, v) = if mono {
                            (0, 0)
                        } else {
                            let fx = (x * 256) / hx;
                            let (x0, x1) = ((fx >> 8).min(cw - 1), ((fx >> 8) + 1).min(cw - 1));
                            let ax = (fx & 255) as i32;
                            (
                                ((urow[x0] * (256 - ax) + urow[x1] * ax + 32768) >> 16) - 128,
                                ((vrow[x0] * (256 - ax) + vrow[x1] * ax + 32768) >> 16) - 128,
                            )
                        };
                        let r = (yy + crv * v + 32768) >> 16;
                        let g = (yy - cgu * u - cgv * v + 32768) >> 16;
                        let b = (yy + cbu * u + 32768) >> 16;
                        let o = ox * 4;
                        row[o] = r.clamp(0, 255) as u8;
                        row[o + 1] = g.clamp(0, 255) as u8;
                        row[o + 2] = b.clamp(0, 255) as u8;
                    }
                }
            });
        }
    });
    Picture { time, width: out_w, height: out_h, rgba }
}

// ------------------------------------------------------------ playback ---

/// Plays a clip faster than one decoder can: each GOP (keyframe to keyframe)
/// decodes on its own, so several are decoded at once on separate threads.
/// Pictures of the GOP being played are handed out as soon as they're
/// decoded; later GOPs wait (kept small, as `SmallFrame`s) until it's their
/// turn. Dropping it stops the workers.
pub struct GopPlayer {
    rx: std::sync::mpsc::Receiver<SmallFrame>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Lets blocked workers notice `stop`.
    shared: std::sync::Arc<(std::sync::Mutex<usize>, std::sync::Condvar)>,
}

/// Worker → orderer: a picture of GOP `.0`, or `None` when that GOP is done.
type GopMsg = (usize, Option<SmallFrame>);

impl GopPlayer {
    /// Start at the GOP holding `from`; pictures at most `max_w` wide.
    /// `on_thread` runs first on every background thread (the window lowers
    /// their priority there, so decoding never makes it stutter).
    pub fn start(path: &Path, from: f64, max_w: usize, on_thread: fn()) -> Result<Self, String> {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::{mpsc, Arc, Condvar, Mutex};

        let probe = HevcReader::open_with_threads(path, 1)?;
        let gops = probe.gops();
        let first = probe.track.keyframe_before(from);
        let start_gop = gops.iter().position(|g| g.0 == first).unwrap_or(0);
        let longest = gops.iter().map(|g| g.1 - g.0).max().unwrap_or(1);
        let (cw, ch) = probe.size();
        drop(probe);

        // Workers: bounded by memory (≈1.5 GB of waiting pictures at most).
        let frame_bytes = {
            let w = (max_w.min(cw.max(16) as usize)) as f64;
            w * w * (ch.max(9) as f64 / cw.max(16) as f64) * 1.5
        };
        let by_memory = (1.5e9 / (frame_bytes * longest as f64)).floor() as usize;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        // A quarter of the CPU: plenty to beat real time once a few GOPs are
        // ahead, and the window (and the game, if one runs) keep the rest.
        let workers = (cores / 4).clamp(1, 4).min(by_memory.max(1)).min(gops.len().max(1));
        let size = if max_w >= cw as usize { "full size".to_string() } else { format!("{max_w} px") };
        crate::log::write(&format!("hevc decode: {workers} decoders, GOPs of up to {longest} frames, {size}"));

        let stop = Arc::new(AtomicBool::new(false));
        // Index of the GOP being played; workers stay at most `workers` ahead.
        let shared = Arc::new((Mutex::new(start_gop), Condvar::new()));
        let next = Arc::new(AtomicUsize::new(start_gop));
        let (done_tx, done_rx) = mpsc::channel::<GopMsg>();
        let gops = Arc::new(gops);

        for _ in 0..workers {
            let (path, stop, shared, next, done_tx, gops) = (path.to_path_buf(), stop.clone(), shared.clone(), next.clone(), done_tx.clone(), gops.clone());
            std::thread::Builder::new()
                .name("hevc-gop".into())
                .spawn(move || {
                    on_thread();
                    let Ok(mut r) = HevcReader::open_with_threads(&path, 1) else { return };
                    loop {
                        let g = next.fetch_add(1, Ordering::SeqCst);
                        if g >= gops.len() {
                            return;
                        }
                        {
                            let (lock, cv) = &*shared;
                            let mut playing = lock.lock().unwrap();
                            // The GOP being played, plus up to `workers` ahead of it.
                            while g > *playing + workers && !stop.load(Ordering::Relaxed) {
                                playing = cv.wait(playing).unwrap();
                            }
                        }
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let (a, b) = gops[g];
                        r.seek_range(a, b);
                        while let Some((img, time)) = r.next_image() {
                            let f = SmallFrame::from_yuv(&unsafe { Yuv::of(img) }, time, max_w);
                            if stop.load(Ordering::Relaxed) || done_tx.send((g, Some(f))).is_err() {
                                return;
                            }
                        }
                        if done_tx.send((g, None)).is_err() {
                            return;
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        drop(done_tx);

        // Hand out pictures in order: the current GOP's as they arrive,
        // later GOPs' once it's their turn.
        let (tx, rx) = mpsc::sync_channel::<SmallFrame>(3);
        {
            let (stop, shared, n) = (stop.clone(), shared.clone(), gops.len());
            std::thread::Builder::new()
                .name("hevc-order".into())
                .spawn(move || {
                    on_thread();
                    use std::collections::{BTreeMap, VecDeque};
                    // Per GOP: waiting pictures, and whether it's complete.
                    let mut waiting: BTreeMap<usize, (VecDeque<SmallFrame>, bool)> = BTreeMap::new();
                    let mut expect = start_gop;
                    while expect < n && !stop.load(Ordering::Relaxed) {
                        // Pass on what's ready of the current GOP.
                        if let Some((q, done)) = waiting.get_mut(&expect) {
                            while let Some(f) = q.pop_front() {
                                if tx.send(f).is_err() {
                                    return;
                                }
                            }
                            if *done {
                                waiting.remove(&expect);
                                expect += 1;
                                let (lock, cv) = &*shared;
                                *lock.lock().unwrap() = expect;
                                cv.notify_all();
                                continue;
                            }
                        }
                        match done_rx.recv() {
                            Ok((g, f)) => {
                                let e = waiting.entry(g).or_insert_with(|| (VecDeque::new(), false));
                                match f {
                                    Some(f) => e.0.push_back(f),
                                    None => e.1 = true,
                                }
                            }
                            Err(_) => return,
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        Ok(Self { rx, stop, shared })
    }

    /// The next picture in display order (None at the end of the clip).
    pub fn next(&self) -> Option<SmallFrame> {
        self.rx.recv().ok()
    }
}

impl Drop for GopPlayer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.shared.1.notify_all();
    }
}
