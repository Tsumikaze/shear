# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Shear (formerly "ezclip"; renamed in 0.6.0) is a Windows-only instant-replay clipper written in Rust. It keeps the last N seconds of screen and audio in RAM, already encoded, and writes an MP4 when a hotkey is pressed. `README.md` is the user-facing doc; `CHANGELOG.md` has the per-version notes.

## Commands

The crate refuses to compile on non-Windows targets (`compile_error!` in `src/main.rs`). On Linux, always pass the Windows target.

```bash
# one-time setup on Linux
rustup target add x86_64-pc-windows-gnu
apt-get install -y gcc-mingw-w64-x86-64 g++-mingw-w64-x86-64-posix

cargo check --target x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu   # -> target/x86_64-pc-windows-gnu/release/shear.exe
```

On Windows, `cargo build --release` and `cargo test --release` work directly. A single test runs with `cargo test --release trims_to_window_on_keyframes`.

Unit tests live in `src/recorder/buffer.rs`, `src/game_match.rs`, `src/clipmeta.rs`, `src/sha256.rs`, `src/release.rs` and `src/recorder/micproc.rs`. These files, plus `src/clipfile.rs`, `src/mp4w.rs`, `src/recorder/mux.rs` and `src/cleanup.rs`, use no Windows APIs, but they sit in a Windows-only crate, so on Linux:
- `cargo test --target x86_64-pc-windows-gnu --no-run` only checks that the tests compile.
- To run them, include those files with `#[path]` in a scratch crate, with tiny stubs for `crate::win` / `crate::log` where needed.

The same `#[path]` approach tests `recorder/mux.rs` and `clipfile.rs` (trim) against real H.264/HEVC/AV1 + AAC files made with ffmpeg (`libx264`, `libx265`, `libsvtav1`), checking the results with ffprobe and an `ffmpeg -f null` decode. Split raw AV1 streams by walking OBUs, never by byte-pattern search. CI (`.github/workflows/build.yml`, `windows-latest`) runs `cargo test --release` and the MSVC build on every push.

Debug builds keep a console and echo the log to stderr. Release builds use the `windows` subsystem and only log to `%APPDATA%\shear\{recorder,ui}.log`.

`build.rs` also compiles the bundled HEVC decoder (`third_party/libde265`, LGPL-3.0, C++) with the `cc` crate via `third_party/libde265/build_de265.rs` (decoder only: `en265.cc` and `encoder/` aren't compiled). `.cargo/config.toml` links the C/C++ runtimes statically (`+crt-static`) and points the GNU target at MinGW's posix-thread g++. The same `build_de265::build` works natively on Linux, so `src/hevc.rs` can be tested in a scratch crate with `#[path]` includes of `mp4w.rs`, `clipfile.rs` and `hevc.rs`.

## Releases

CI publishes a GitHub release `v<version>` from builds of `main` whenever `Cargo.toml`'s `version` has no release yet. The release notes are that version's `## <version>` section of `CHANGELOG.md`. To release, bump the version, add the changelog section, and push to the branch.

Each release carries `shear.exe` and, during the transition from the old name, an identical `ezclip.exe`. That's what the v0.5.0 updater downloads; drop it from the workflow once nobody runs ezclip.

Do not push git tags: tag pushes are blocked from cloud sessions, and CI creates the tag itself.

Commits are authored as the owner so they count on their GitHub contribution graph. Before committing, set the repo identity: `git config user.name "IceAngelEZ"` and `git config user.email "156002147+Tsumikaze@users.noreply.github.com"` (their GitHub no-reply address, as on the initial commit; never their personal email). Keep the `Co-Authored-By: Claude` trailer in each commit message.

Progress is tracked on GitHub. `docs/ROADMAP.md` holds status, done/next lists, verification notes and known limitations. Planned features and the real-hardware test checklist are GitHub issues. When a version ships, update the roadmap and close its issues with a comment. The real-hardware test checklist (#1) is closed by the owner only, never by a session.

Work happens on `claude/clipping-program-rust-cpp-fyfxy6`. `main` is the repo's front page, so after each pushed change, fast-forward it as well (`git push origin HEAD:main`, after checking that `origin/main` is an ancestor). The owner approved keeping `main` current this way.

## Architecture

### Two processes, one exe (`src/main.rs`)
- `shear.exe --background` runs the **recorder** (`src/recorder/`): a hidden Win32 window that owns the tray icon, the global hotkey (`RegisterHotKey`) and the capture pipeline. This is what the HKCU `Run` startup entry launches.
- `shear.exe` (or `--ui`) runs the **window** (`src/ui/`, eframe/egui 0.29 with the glow backend). It starts the recorder first if it isn't running. Both roles are single-instance via named mutexes.
- The two processes talk through:
  - `PostMessage` to the recorder window, found by class `ShearRecorderWindow`, using `WM_SHEAR_RELOAD`, `WM_SHEAR_SAVE` and `WM_SHEAR_QUIT` from `src/win.rs`.
  - `%APPDATA%\shear\config.json`: the UI writes it, then posts `WM_SHEAR_RELOAD`.
  - `%APPDATA%\shear\status.json`: the recorder writes it via `StatusSink`, and the UI polls it every second.
- `Config::capture_key()` decides whether a reload restarts the capture pipeline. Restarting clears the buffer; hotkey, folder and length changes don't need a restart.

### Capture pipeline (`src/recorder/`)
- `video.rs` (one thread): DXGI Desktop Duplication → copy into a source texture → (optional frame blending, `blend.rs`) → D3D11 video processor (BGRA→NV12, scaling, BT.709 limited) → a pool of 8 NV12 textures → the hardware H.264 / HEVC / AV1 MFT (`encoder.rs`, codec from `Config::codec`). If no HEVC/AV1 hardware encoder opens, it records H.264 and says so in the status. Only H.264 has a software fallback.
  - Textures go to the encoder zero-copy through `IMFDXGIDeviceManager`.
  - Hardware MFTs are **async**: the loop is driven by `METransformNeedInput` / `METransformHaveOutput` events, and frame pacing happens inside the NeedInput handler.
  - A sync software MFT with CPU readback is only a fallback.
  - The encoder uses a 1 s GOP, no B-frames and low-latency mode, so decode order equals display order.
  - Desktop size or format changes rebuild only the video processor; the encoder's output size stays fixed.
  - `blend.rs` (`Config::frame_blend`): while waiting for each output slot, every desktop frame is acquired and added to an R16G16B16A16 float accumulator (linear light), weighted by how long it was on screen; at the deadline a resolve pass divides by the total weight into `Blender::out`, which the video processor reads instead of the source texture. HLSL is compiled at runtime with `D3DCompile`; if that fails, capture runs without blending. With `Config::blend_fps` set (0 = every refresh), it instead takes `round(blend_fps / fps)` evenly spaced looks per frame and averages them with equal weights.
  - The video processor runs with `D3D11_VIDEO_USAGE_OPTIMAL_QUALITY`, and `CODECAPI_AVEncCommonQualityVsSpeed` comes from `Quality::quality_vs_speed()`.
  - Encoders that don't provide output samples get one reused scratch sample (flags and length cleared before each `ProcessOutput`).
- `audio.rs` (one thread): WASAPI loopback plus an optional mic, polled every 10 ms.
  - With `Config::all_outputs`, every active playback device gets a loopback of its own (`extra` sources, re-synced every 3 s against `audiodev::speaker_ids()`); they all go into the game track.
  - The mic runs through `micproc.rs` (pure, unit-tested) before mixing: mono (uses the live channel of a one-sided mic), auto level, the user's volume, then a soft limiter. Mono and auto level are `Arc<AtomicBool>`s updated live, like the volume. The mix gets the same limiter when there's more than one source.
  - The mic is `Config::mic_device` (an MMDevice id, opened through `audiodev.rs`), or Windows' default when that's `None`. If the chosen mic is missing it falls back to the default and retries every 3 s. Its volume is an `Arc<AtomicU32>` (percent) that `reload()` updates live, so it isn't part of `capture_key()`.
  - Each source's `describe()` feeds the sidebar status. It reports privacy blocks (`E_ACCESSDENIED`), missing devices, and mics that delivered only exact zeros (muted or blocked).
  - Each packet is placed on the timeline by its **QPC capture timestamp** (`Clock`), not by arrival time. This keeps sync when loopback is silent or a device starts late.
  - The mixer emits exactly `elapsed × 48 kHz` samples, padding silence, then encodes to AAC with the Media Foundation AAC MFT.
  - Audio tracks: 0 = mix. With both sources on, 1 = game and 2 = mic too, each with its own AAC encoder (a `Lane`); all lanes are flushed together so their frames line up.
  - It follows default-device changes.
- **Shared clock:** both threads get the same `start: Instant`. All timestamps are 100 ns ticks since `start` (`buffer::TICKS`).
- `buffer.rs`: `ClipBuffer` holds encoded video (Annex-B for H.264/HEVC, low-overhead OBUs for AV1) and raw AAC packets per audio track as `Arc<[u8]>`.
  - Trimming drops whole GOPs, and a stream must start on a keyframe. H.264/HEVC keyframes are found from NAL types; AV1 uses the encoder's `MFSampleExtension_CleanPoint` flag.
  - Parameter sets come from the bitstream: SPS/PPS, VPS/SPS/PPS, or the AV1 sequence header OBU.
  - Keep length is `clip_seconds` (+2 s slack). Double-press extension doesn't need more: `LastSave` holds the last `Snapshot` (packets shared with the buffer) for 10 s, and `ClipBuffer::extend` appends what was recorded since, or returns `None` if the stream doesn't continue seamlessly.
- `mux.rs`: snapshot → MP4 with a small built-in writer (no re-encode). It writes `avc1`/`avcC`, `hvc1`/`hvcC` and `av01`/`av1C`, plus one `mp4a`/`esds` track per audio track and a BT.709 `colr` box. With separate tracks they're named (`hdlr`) "Game + Microphone" (enabled), "Game" and "Microphone" (disabled), all in alternate group 1, so players play only the mix. NAL streams become length-prefixed with parameter sets removed. AV1 drops temporal delimiters and forces OBU size fields. There's one sample per chunk, a 64-bit `mdat`, and `moov` at the end. Audio timing is by AAC frame index from the first video timestamp. The `hvcC`/`av1C` bytes were verified identical to ffmpeg's. Box building and sample tables live in the shared `src/mp4w.rs`.
- `mod.rs`: tray, hotkey, saving and the pipeline lifecycle.
  - Recorder state lives in a `thread_local` `RefCell` reached through `with_state` (`try_borrow_mut`, so re-entrant window messages are safe).
  - Never hold the borrow across modal loops such as `TrackPopupMenu`.
  - Saves are serialized on one saver thread. A clip is written as `.mp4.part` and then renamed.
  - A hotkey press within 1.5 s of the last is ignored. Within 10 s it extends the previous clip's snapshot and replaces that file. A timer drops the held snapshot afterwards.
  - Worker threads reach the window through `post()` and the `HWND_RAW` global.
- `game.rs`: works out where a clip goes. It tracks the last non-shell foreground window (`SetWinEventHook`), then gathers candidate names: window title, exe `ProductName`/`FileDescription`, store install folder, exe stem.
  - `game_match.rs` (pure logic) fuzzy-matches those names against the clips folder's subfolders: exact, contains (≥4 chars) or prefix (≥3 chars, "osu!" → "osu!(lazer)"). `clip_path` logs the detected game and matched folder.
  - When saving from the tray or the Shear window, it uses the remembered game.

### Renamed from ezclip (`migrate.rs`)
The project was called ezclip until 0.6.0. These legacy names are still deliberately handled:
- `migrate::exe_name()`: when running as `ezclip.exe`, copy to `shear.exe` and relaunch with the same args (if the copy fails, e.g. Program Files, keep running as ezclip.exe).
- `migrate::run()`: copy `%APPDATA%\ezclip\{config,favorites}.json` once, replace the HKCU Run value `ezclip` with `shear`, post quit to an old `EzClipRecorderWindow`, and delete the old exe once it's free.
- `release.rs` accepts both `Tsumikaze/shear` and `Tsumikaze/ezclip` download URLs and both `shear.exe` / `ezclip.exe` assets; `update::check()` tries the new repo first.
- `clipmeta.rs` still recognises the old `ezclip.clip` marker; `update::cleanup()` removes `ezclip.exe.old`.

### Clip files (shared by both processes)
- `mp4w.rs`: the MP4 writing toolkit shared by saving (`mux.rs`) and trimming: box builders, `Track` (sample tables with optional `stss`/`ctts`, one sample per chunk, `stco`/`co64`), `trak`/`mvhd`/`ftyp`. There is no third-party MP4 crate.
- `clipfile.rs`: its own MP4 reader. `quick_info()` returns duration and video codec for the clips list. `probe()`/`trim()` parse every track's `stts`/`ctts`/`stss`/`stsz`/`stsc`/`stco`/`co64` to locate samples. Trim is codec-agnostic: it keeps the video track and every audio track (with their enabled flag, alternate group and `hdlr` name), copies the kept samples and the original `stsd` box verbatim, and rebuilds the timing tables with `mp4w`. `audio_track_data()` returns each AAC track (name, enabled flag, AudioSpecificConfig, frame locations); the editor decodes those frames itself with Windows' AAC decoder (`media::TrackAudio`) for playback and waveforms, instead of trusting Windows' MP4 reader with alternate tracks. The start snaps back to a keyframe. Edit lists aren't carried over, and fragmented MP4s are refused. Trimming in place drops the source handle before replacing the file.
- `clipmeta.rs`: two per-clip flags stored as NTFS alternate data streams (`clip.mp4:shear.favorite`, `clip.mp4:shear.clip`), so they survive renames in Explorer. Favourites fall back to `%APPDATA%\shear\favorites.json` on drives without streams. "Made by Shear" falls back to the `<name> YYYY-MM-DD HH-MM-SS.mp4` file name pattern.
- `cleanup.rs`: `plan()` is a dry run, also used for the Settings preview; `run()` applies it. It only touches clips `clipmeta::is_shear` accepts (the user's clips folder also holds other recorders' videos) and never favourites. The recorder runs it on its saver thread at startup, after each save and on reload.

- `audiodev.rs`: lists microphones (id + friendly name) and opens one by id or the default. `explain()` turns WASAPI errors into user-facing reasons.
- `release.rs` (pure): parses GitHub's `releases/latest` JSON, accepts only `shear.exe` from this repo's release downloads, and compares versions. `sha256.rs` (pure) verifies downloads against the asset's `digest`.
- `update.rs`: in-app updates over WinHTTP. `check()` → `download()` (size, SHA-256 and `MZ` checks, saved to `%TEMP%\shear-update`) → `install()`, which renames the running exe to `.exe.old` and copies the new one in. On `PermissionDenied` it reruns the downloaded exe elevated with `--install-update <target>`. `restart()` quits the recorder and starts `--background`, then `--ui --wait-pid <old pid>`. `main.rs` handles those flags and calls `update::cleanup()` at every start.
- `convert.rs`: "Convert to AV1" for HEVC clips. Decodes with `hevc::GopPlayer` at full size (below normal priority), uploads each `SmallFrame` as NV12 (staging texture → pool of 8) to the recorder's `VideoEncoder` (AV1, `quality_vs_speed` 100, bitrate 85 % of the source's, capped at Ultra), drains it, then `mux::write_converted` writes AV1 + every audio track copied verbatim (`clipfile::audio_track_data`: samples, `stsd`, names, flags). The original goes to the Recycle Bin and the result takes its name, keeping the favourite / made-by-Shear flags. The window queues conversions one at a time (`App::queue_convert`, clip menu, editor button, Settings → Video "Convert all"), closing the editor and dropping the frame/hover grabbers first so nothing holds the file open.
- `sound.rs`: the save sounds (Chirp/Click/Bell/Rise), generated as in-memory WAVs at the chosen volume and played with `PlaySound`. The recorder plays them on save, the window plays previews.

### UI (`src/ui/`)
- `clips.rs`: scans the clips folder and one level of game subfolders. Thumbnails come from the Windows shell (`IShellItemImageFactory`) on a worker thread, and durations and codecs from `clipfile::quick_info`.
- `media.rs`: Media Foundation in the window process. `FrameGrabber` is a worker that decodes single frames (source reader → RGB32) for the trim preview and keeps only the newest request. `HoverGrabber` decodes 8 small keyframe-only frames of the hovered clip for thumbnail scrubbing; hovering another clip abandons the current one. `shrink` is "Shrink for Discord": source reader (advanced video processing: scale + NV12) → sink writer (hardware H.264 + AAC). It picks resolution and fps from the bitrate budget and retries with a lower bitrate if the file comes out too big.
- `player.rs`: playback in the trim editor. A video thread (source reader with advanced video processing → RGB32 at ≤960×540, frames shown when due, late frames dropped) and an audio thread (`media::TrackAudio` on the enabled track → float → WASAPI render with AUTOCONVERTPCM) share one start `Instant`. Dropping the `Player` stops both.
- `editor.rs`: the editor (`Page::Editor`), opened by clicking a clip (`ClipAction::Edit(path, autoplay)`; `External` opens Windows' player). Frames are decoded at native size (≤4K) and uploaded with mipmaps; the player's frame channel is bounded (2). Works for any codec; when Windows can't decode a preview (HEVC/AV1 without Microsoft's extensions), it says so over the picture. Space or the Play button plays from the playhead, *Play selection* plays start→end, and touching the timeline pauses. Trim and shrink jobs run on threads and report back over channels drained in `App::pump_jobs`.
- `waveform.rs`: decodes every audio track on a worker (`media::TrackAudio`, exact track) into (peak, RMS) at 100 values per second, and paints one mesh per lane under the timeline. For Shear's separate-track clips the mix lane is skipped.
- HEVC without Microsoft's extension: `media::use_own_hevc()` (clip is HEVC and `MFTEnumEx` finds no HEVC decoder, checked once) switches `FrameGrabber`/`HoverGrabber` (`AnyReader`), playback (`player::own_hevc_loop`) and clip thumbnails to `hevc::HevcReader`. It reads samples and `hvcC` via `clipfile::video_track_data`, decodes with libde265 (worker threads), and converts YUV→RGBA on several threads with bilinear chroma. Exact seeks continue forward within a GOP instead of restarting at the keyframe. Playback uses `hevc::GopPlayer`: up to cores/4 (max 4) worker threads at below-normal priority (each its own `HevcReader` with 1 libde265 thread) decode GOPs in parallel into `SmallFrame`s (8-bit 4:2:0, ≤1280 wide, ~1.5 GB cap on waiting pictures; previews ≤1920); an ordering thread streams the current GOP's pictures as they're decoded and later GOPs in turn. Playback gets a 700 ms head start, and `own_hevc_loop` shows a late picture at least every 100 ms. When this decoder is in use, the editor explains that smooth HEVC needs Microsoft's paid extension and suggests recording AV1 (links the free AV1 extension). Editor audio plays the enabled track via `media::TrackAudio`.
- `micmeter.rs`: the live mic level in Settings. It's a separate WASAPI capture of the selected device that runs only while Settings is open with the mic on, and is dropped otherwise.
- `mod.rs` also holds the update state machine (`Upd`/`UpdMsg`): an automatic check when the window opens if `check_updates` is on, a green sidebar button when an update is available, and the Updates row in General.
- `theme.rs` / `widgets.rs`: the black theme loads Segoe UI from `C:\Windows\Fonts` when available. It provides custom chips, a toggle, cards and `setting_row`.

egui layout pitfalls already hit here:
- `Ui::set_max_width(w)` *grows* the region if `w` is larger than the available width. Clamp it to `available_width()`.
- A widget that overflows inside a `ScrollArea` widens every card on the next frame. `setting_row` therefore uses fixed rects with `new_child`. Inside its right-to-left control area, pass chip options in reverse.
- The default egui fonts lack some glyphs (e.g. `→`, `⋯`) that only render when Segoe UI is present. Prefer ASCII or `·`.

### `windows` crate
The project is pinned to `windows` 0.58. Signatures differ between versions; check `~/.cargo/registry/src/*/windows-0.58.0/src/Windows/Win32/...` before guessing. Required Win32 features are listed explicitly in `Cargo.toml`.

`build.rs` includes `src/icon.rs` and generates `shear.ico` (32-bit BMP entries, 16–256 px) into `OUT_DIR`, then embeds it as resource id 1 via `winresource`. Failing to embed only produces a warning. The logo is an open pair of scissors drawn with signed distance fields: `icon::logo_rgba` (solid white, sidebar) and `icon::app_icon_rgba` (white with a black outline on transparent; window, tray and exe). The tray icon no longer changes with the recorder state; `icon::State` only drives the tooltip.
