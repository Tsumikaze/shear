//! "Convert to AV1": re-encode an HEVC clip's video to AV1 on the GPU and
//! keep its audio tracks byte for byte.
//!
//! HEVC is decoded by Shear's own decoder (`hevc::GopPlayer`, several GOPs
//! in parallel), each picture is uploaded to a D3D11 texture and handed to
//! the same hardware AV1 encoder the recorder uses, and the result is written
//! with the audio tracks copied from the original (`mux::write_converted`).
//! The original then goes to the Recycle Bin and the AV1 clip takes its name.
use crate::config::{Codec, Quality};
use crate::recorder::buffer::{inspect, VideoCodec};
use crate::recorder::encoder::{memory_sample, texture_sample, EncoderEvent, VideoEncoder, VideoSettings};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::Interface;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

pub type Result<T> = std::result::Result<T, String>;

fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |err| format!("{what}: {err}")
}

/// GPU, NV12 upload textures and the encoder.
struct Gpu {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    pool: Vec<ID3D11Texture2D>,
    next: usize,
}

impl Gpu {
    unsafe fn new(w: u32, h: u32) -> std::result::Result<(Self, LUID), windows::core::Error> {
        let mut device = None;
        let mut ctx = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
        let device = device.unwrap();
        let ctx = ctx.unwrap();
        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }
        let luid = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?.AdapterLuid;
        let desc = |usage: D3D11_USAGE, bind: u32, cpu: u32| D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind,
            CPUAccessFlags: cpu,
            MiscFlags: 0,
        };
        let mut staging = None;
        device.CreateTexture2D(&desc(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_WRITE.0 as u32), None, Some(&mut staging))?;
        let mut pool = Vec::new();
        for _ in 0..8 {
            let mut t = None;
            device.CreateTexture2D(&desc(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0), None, Some(&mut t))?;
            pool.push(t.unwrap());
        }
        Ok((Self { device, ctx, staging: staging.unwrap(), pool, next: 0 }, luid))
    }

    /// Copy an NV12 picture into the next pool texture.
    unsafe fn upload(&mut self, f: &crate::hevc::SmallFrame) -> std::result::Result<ID3D11Texture2D, windows::core::Error> {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(&self.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut m))?;
        let pitch = m.RowPitch as usize;
        let len = pitch * (f.height() + f.height() / 2);
        f.write_nv12(std::slice::from_raw_parts_mut(m.pData as *mut u8, len), pitch);
        self.ctx.Unmap(&self.staging, 0);
        let tex = self.pool[self.next].clone();
        self.next = (self.next + 1) % self.pool.len();
        self.ctx.CopyResource(&tex, &self.staging);
        Ok(tex)
    }
}

/// Convert `src` (HEVC) to AV1 in place. `progress` gets 0..1; `cancel` stops
/// it (the original is left untouched). Returns the converted clip's path.
pub fn hevc_to_av1(src: &Path, cancel: &AtomicBool, progress: &dyn Fn(f32)) -> Result<PathBuf> {
    let reader = crate::hevc::HevcReader::open_with_threads(src, 1)?;
    let (w, h) = reader.size();
    let (w, h) = (w & !1, h & !1);
    let total = reader.frame_count().max(1);
    let duration = reader.duration().max(0.1);
    let fps = ((total as f64 / duration).round() as u32).clamp(1, 240);
    // Keep about the same quality: AV1 needs ~15 % fewer bits than HEVC.
    let source_bps = reader.video_bytes() as f64 * 8.0 / duration;
    let ceiling = Quality::Ultra.bitrate(w, h, fps) as f64 * Codec::Av1.bitrate_factor();
    let bitrate = (source_bps * 0.85).clamp(2_000_000.0, ceiling.max(2_000_000.0)) as u32;
    drop(reader);
    let audio = crate::clipfile::audio_track_data(src)?;

    let (mut gpu, luid) = unsafe { Gpu::new(w, h) }.map_err(e("graphics card"))?;
    let settings = VideoSettings { width: w, height: h, fps, bitrate, codec: Codec::Av1, quality_vs_speed: 100 };
    let enc = VideoEncoder::create(&gpu.device, luid, &settings).map_err(|err| format!("no AV1 encoder on this graphics card ({err})"))?;
    crate::log::write(&format!(
        "convert {}: {w}x{h} @ {fps} fps, {} frames, {} kbps AV1 with '{}'",
        src.display(),
        total,
        bitrate / 1000,
        enc.name
    ));

    // Decode at full size; let the window and games come first.
    let frames = crate::hevc::GopPlayer::start(src, 0.0, usize::MAX, || unsafe {
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    })?;
    let frame_dur = 10_000_000i64 / fps as i64;
    let mut cpu = Vec::new();
    let mut make_sample = |f: &crate::hevc::SmallFrame| -> Result<windows::Win32::Media::MediaFoundation::IMFSample> {
        let pts = (f.time * 1e7) as i64;
        if enc.gpu_input {
            let tex = unsafe { gpu.upload(f) }.map_err(e("upload"))?;
            texture_sample(&tex, pts, frame_dur).map_err(e("sample"))
        } else {
            cpu.resize(w as usize * h as usize * 3 / 2, 0);
            f.write_nv12(&mut cpu, w as usize);
            memory_sample(&cpu, pts, frame_dur).map_err(e("sample"))
        }
    };

    let mut out: Vec<(i64, Vec<u8>, bool)> = Vec::with_capacity(total);
    let mut seq: Option<Vec<u8>> = None;
    let mut collect = |pts: i64, data: Vec<u8>, key: bool| {
        let (k, params) = inspect(VideoCodec::Av1, &data, key);
        if let Some((_, s)) = params.into_iter().next() {
            seq.get_or_insert(s);
        }
        out.push((pts, data, k));
    };
    let mut fed = 0usize;
    let mut drained = false;
    if enc.is_async() {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            match enc.next_event().map_err(e("encoder"))? {
                EncoderEvent::NeedInput if !drained => match frames.next() {
                    Some(f) if f.width() == w as usize && f.height() == h as usize => {
                        let s = make_sample(&f)?;
                        enc.input(&s).map_err(e("encode"))?;
                        fed += 1;
                        progress(fed as f32 / total as f32);
                    }
                    Some(_) => return Err("the clip changes size midway".into()),
                    None => {
                        enc.drain().map_err(e("encoder"))?;
                        drained = true;
                    }
                },
                EncoderEvent::HaveOutput => {
                    if let Some((pts, data, key)) = enc.output().map_err(e("encoder output"))? {
                        collect(pts, data, key);
                    }
                }
                EncoderEvent::DrainComplete => break,
                _ => {}
            }
        }
    } else {
        while let Some(f) = frames.next() {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            enc.input(&make_sample(&f)?).map_err(e("encode"))?;
            fed += 1;
            progress(fed as f32 / total as f32);
            while let Some((pts, data, key)) = enc.output().map_err(e("encoder output"))? {
                collect(pts, data, key);
            }
        }
        enc.drain().map_err(e("encoder"))?;
        while let Some((pts, data, key)) = enc.output().map_err(e("encoder output"))? {
            collect(pts, data, key);
        }
    }
    drop(frames);
    let seq = seq.ok_or("the AV1 encoder produced no sequence header")?;
    out.sort_by_key(|p| p.0);

    // Write next to the original, then swap: original to the Recycle Bin.
    let part = src.with_extension("av1.part");
    crate::recorder::mux::write_converted(&part, src, &out, &seq, w, h, fps, &audio).map_err(|err| {
        let _ = std::fs::remove_file(&part);
        err
    })?;
    let favorite = crate::clipmeta::is_favorite(src);
    let shear = crate::clipmeta::is_shear(src);
    // The editor's players may still be letting go of the file: retry briefly.
    let recycled = (0..15).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        crate::win::recycle(src)
    });
    if !recycled {
        let _ = std::fs::remove_file(&part);
        return Err("couldn't move the original to the Recycle Bin (is it open somewhere?)".into());
    }
    std::fs::rename(&part, src).map_err(|err| format!("saved as {} but couldn't rename it: {err}", part.display()))?;
    if shear {
        crate::clipmeta::mark_shear(src);
    }
    if favorite {
        crate::clipmeta::set_favorite(src, true);
    }
    crate::log::write(&format!("convert {}: done, {} frames", src.display(), out.len()));
    Ok(src.to_path_buf())
}
