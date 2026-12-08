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
    /// Next sample (decode order) to feed.
    next: usize,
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
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8) as i32;
        unsafe { de265_start_worker_threads(ctx, threads) };
        let mut r = Self { file, track, len_size, params, ctx, next: 0, flushed: false, buf: Vec::new(), last: None };
        r.push_params();
        Ok(r)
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
        self.flushed = false;
        self.last = None;
    }

    /// Feed the next frame's NAL units. False at the end of the clip.
    fn feed(&mut self) -> bool {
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
        // Keep a few frames queued so worker threads have work.
        let mut spins = 0;
        loop {
            let img = unsafe { de265_get_next_picture(self.ctx) };
            if !img.is_null() {
                let pts = unsafe { de265_get_image_PTS(img) };
                let time = self.track.samples.get(pts.max(0) as usize).map(|s| s.time).unwrap_or(0.0);
                self.last = Some(time);
                return Some(unsafe { to_rgba(img, time, max_w) });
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

/// YUV (8 or 10 bit, 4:2:0/4:2:2/4:4:4) → RGBA, nearest-neighbour downscale.
unsafe fn to_rgba(img: *const c_void, time: f64, max_w: usize) -> Picture {
    let (w, h) = (de265_get_image_width(img, 0) as usize, de265_get_image_height(img, 0) as usize);
    let mono = de265_get_chroma_format(img) == 0;
    let (cw, ch) = if mono { (w, h) } else { (de265_get_image_width(img, 1).max(1) as usize, de265_get_image_height(img, 1).max(1) as usize) };
    let bits = de265_get_bits_per_pixel(img, 0);
    let (mut sy, mut su, mut sv) = (0i32, 0i32, 0i32);
    let py = de265_get_image_plane(img, 0, &mut sy);
    let (pu, pv) = if mono { (py, py) } else { (de265_get_image_plane(img, 1, &mut su), de265_get_image_plane(img, 2, &mut sv)) };
    let px = |p: *const u8, stride: i32, x: usize, y: usize| -> i32 {
        if bits > 8 {
            (*(p.add(y * stride as usize) as *const u16).add(x) >> (bits - 8)) as i32
        } else {
            *p.add(y * stride as usize + x) as i32
        }
    };
    // BT.601 for SD-style matrices (5, 6), BT.709 otherwise; limited range unless flagged.
    let full = de265_get_image_full_range_flag(img) != 0;
    let m = de265_get_image_matrix_coefficients(img);
    let (kr, kb) = if m == 5 || m == 6 { (0.299, 0.114) } else { (0.2126, 0.0722) };
    let kg = 1.0 - kr - kb;
    let (ys, cs) = if full { (1.0, 1.0) } else { (255.0 / 219.0, 255.0 / 224.0) };
    let fx = |v: f64| (v * 65536.0).round() as i32;
    let (cy, crv, cgu, cgv, cbu) = (
        fx(ys),
        fx(cs * 2.0 * (1.0 - kr)),
        fx(cs * 2.0 * (1.0 - kb) * kb / kg),
        fx(cs * 2.0 * (1.0 - kr) * kr / kg),
        fx(cs * 2.0 * (1.0 - kb)),
    );
    let y0 = if full { 0 } else { 16 };

    let out_w = w.min(max_w.max(16));
    let out_h = ((h * out_w) / w.max(1)).max(1);
    // Chroma is upsampled bilinearly (left-sited horizontally, centred
    // vertically, as H.264/HEVC 4:2:0 is): smooth colour edges. Rows are
    // converted on several threads.
    let (hx, hy) = ((w / cw.max(1)).max(1), (h / ch.max(1)).max(1)); // 2 for 4:2:0
    struct Planes(*const u8, *const u8, *const u8);
    unsafe impl Sync for Planes {}
    let planes = Planes(py, pu, pv);
    let coef = (cy, crv, cgu, cgv, cbu, y0);
    let mut rgba = vec![255u8; out_w * out_h * 4];
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    let band = out_h.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (bi, chunk) in rgba.chunks_mut(band * out_w * 4).enumerate() {
            let planes = &planes;
            scope.spawn(move || {
                let Planes(py, pu, pv) = *planes;
                let (cy, crv, cgu, cgv, cbu, y0) = coef;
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
                            urow[cx] = px(pu, su, cx, c0) * (256 - ay) + px(pu, su, cx, c1) * ay;
                            vrow[cx] = px(pv, sv, cx, c0) * (256 - ay) + px(pv, sv, cx, c1) * ay;
                        }
                    }
                    for ox in 0..out_w {
                        let x = ox * w / out_w;
                        let yy = (px(py, sy, x, y) - y0) * cy;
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
