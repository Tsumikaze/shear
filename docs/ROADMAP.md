# Shear: roadmap & status

Where Shear stands, what's next, and what still needs checking.
Per-version details are in [CHANGELOG.md](../CHANGELOG.md). Downloads are on the
[Releases](https://github.com/Tsumikaze/shear/releases) page.

## Status

| | |
| --- | --- |
| Latest release | **v0.10.0** (2026-12-08) |
| Builds | Every push is built and tested on Windows by GitHub Actions ([build](https://github.com/Tsumikaze/shear/actions/workflows/build.yml)); a new version number publishes a release automatically |
| Tested on real Windows | **In review.** The main features are confirmed working with v0.3.2 on the developer's PC (i7-12700K, RX 9070 XT, Windows 10); the less critical checks are still open in [#1](https://github.com/Tsumikaze/shear/issues/1) |

### How it has been verified so far
Development happens in a Linux cloud environment, cross-compiling for Windows:
- **Compiles** for Windows (MinGW locally, MSVC in CI) with no warnings.
- **Unit tests:** replay buffer trimming/extension (including extending past the buffer length), game-folder matching, clip-name recognition.
- **Convert to AV1:** the remuxer was checked with real AV1 video and Shear's three
  audio tracks (names, default track, decode with ffmpeg). The decoder's full-size NV12
  output is byte-identical to ffmpeg's. The GPU AV1 encode step needs real hardware.
- **Built-in HEVC decoder:** decoded x265 clips and HEVC clips written by Shear's own
  muxer, compared with ffmpeg (luma/colour within 3/255 using the same chroma filter),
  checked exact-frame seeking and forward scrubbing, and measured speed (1440p without
  WPP: ~22 fps on 4 cloud cores).
- **Mic processing:** unit tests for mono (one-sided mic), auto level (quiet voice up,
  silence not boosted) and the limiter.
- **MP4 output and trimming:** real H.264, HEVC and AV1 streams (+ AAC) generated with
  ffmpeg were pushed through the same code. Results were checked with ffprobe (duration,
  A/V start times) and decoded with ffmpeg with zero errors, including clips with
  B-frames. The HEVC/AV1 config boxes are byte-identical to ffmpeg's. Trimming was tested
  on Shear's own H.264/HEVC/AV1 clips and on ffmpeg-made files, then re-trimmed and
  trimmed in place. Clips with three audio tracks (mix, game, mic) were checked the same
  way, including the track names and which track plays by default, before and after trimming.
- **Updates:** the release reader and SHA-256 were checked against GitHub's live answer
  and the real v0.4.2 download (checksum matches GitHub's digest).
- **Auto-cleanup:** checked on a mock folder (age limit, size limit, favourites,
  renamed clips, other recorders' files).
- **UI:** rendered and inspected as screenshots.

On a real PC, the main features (recording, game folders, Copy to Discord,
Shrink for Discord) are confirmed working. The remaining, less critical checks are
tracked in [#1](https://github.com/Tsumikaze/shear/issues/1), which stays open until
the owner has gone through them.

## Done

### v0.10.0
- [x] Convert HEVC clips to AV1 (GPU encode, audio tracks copied unchanged; one, or all from Settings)

### v0.9.4
- [x] Lighter built-in HEVC decoding; recommend AV1 (free Windows extension) over HEVC (paid)

### v0.9.3
- [x] Built-in HEVC decoding no longer freezes the window (fewer threads, lower priority)

### v0.9.2
- [x] Editor decodes audio tracks itself (correct playback track and waveforms)
- [x] Smoother built-in HEVC playback (streamed GOPs, more decoders, head start)
- [x] Per-track audio levels in the recorder log

### v0.9.1
- [x] Built-in HEVC playback: GOP-parallel decoding, never stuck at 0:00
- [x] Editor plays the clip's main (mix) audio track

### v0.9.0
- [x] Mic: mono/stereo, auto level, limiter
- [x] System audio from every playback device
- [x] Built-in HEVC decoding (libde265) for thumbnails, hover, editor preview and playback
- [x] Game folders: prefix matching ("osu!" -> "osu!(lazer)"), save log

### v0.8.0
- [x] Better picture quality: video processor in quality mode, encoder quality presets, higher bitrates
- [x] Custom clip frame rate and a selectable frame blending rate

### v0.7.0
- [x] Clicking a clip opens the editor and plays it; full-resolution editor playback
- [x] Separate *Game* and *Microphone* audio tracks next to the mix, with waveform lines in the editor
- [x] Frame blending (high-Hz monitor → clip frame rate) on the GPU
- [x] Less RAM: no permanent 10 s extension reserve, reused encoder output buffer, RAM shown in the sidebar

### v0.6.0
- [x] Renamed ezclip → Shear, new scissors logo/icon, automatic migration of existing installs

### v0.5.0
- [x] Microphone device picker, live mic volume, level meter, and clear mic diagnostics
- [x] In-app updates from GitHub releases (SHA-256 verified, elevates only if needed)

### v0.4.2
- [x] Trim works on every codec and recorder: HEVC and AV1 too, B-frames, multiple audio tracks

### v0.4.1
- [x] Playback (picture + sound) in the trim editor; *Play selection* plays what will be kept

### v0.4.0
- [x] AV1 / HEVC recording option with H.264 fallback, plus a new built-in MP4 writer ([#2](https://github.com/Tsumikaze/shear/issues/2))
- [x] Hover a thumbnail to scrub through the clip ([#3](https://github.com/Tsumikaze/shear/issues/3))
- [x] Save sound: four sounds and a volume control ([#4](https://github.com/Tsumikaze/shear/issues/4))

### v0.3.2
- [x] Any Discord shrink size: presets plus a custom MB value; per-clip *Shrink to size*

### v0.3.1
- [x] Fix: "Show in folder" opened Documents for paths with spaces
- [x] Copy shrinks clips over the Discord limit first (reuses an existing small copy)
- [x] Brighter favourite star; version shown in the window

### v0.3.0
- [x] Lossless, instant trim editor
- [x] Favourites (stored with the file, survive renames)
- [x] Optional auto-cleanup by size / age (Shear's clips only, favourites kept, preview first)
- [x] Shrink for Discord (GPU re-encode to a size limit, auto-copy)
- [x] Search, game filter, sort, favourites filter

### v0.2.0
- [x] Clips named after the game and filed into matching folders (e.g. `E:\videos\Valorant`)
- [x] Copy a clip to paste into Discord
- [x] Tray icon shows recording state; nothing visual on save
- [x] Double-press: tap protection, and pressing again within 10 s extends the clip

### v0.1.0
- [x] Replay buffer in the tray, hotkey save, GPU (hardware) H.264 encoding, system audio + mic
- [x] Starts with Windows; black, minimal window with clips library and settings

## Next
Nothing scheduled. Pick from the ideas below, or open an issue.

## Ideas not scheduled
- Per-track volume / mute in the editor (export with the mic quieter)
- Draw the mouse cursor into clips
- "Only record while a game is running" option
- Second hotkey for a longer clip

## Known limitations
- The mouse cursor isn't drawn into clips.
- Frame blending is new and not yet checked on real hardware. If its shaders can't be
  compiled on a PC, Shear logs it and records without blending.
- HDR desktops may look washed out.
- Smooth HEVC playback needs Microsoft's paid HEVC extension; without it, Shear decodes
  HEVC on the CPU, which can stutter at 1440p. AV1 (free extension) is the better choice.
- AV1/HEVC clips need Microsoft's video extensions for Windows' own players and for
  Shear's previews (thumbnails, hover, trim preview and playback). Trimming itself works
  without them; VLC, browsers and Discord play these clips anyway.
- Windows only (by design).

## Working on Shear
Build commands, architecture notes and gotchas are in [CLAUDE.md](../CLAUDE.md).
The release process: bump `version` in `Cargo.toml`, add a `## <version>` section to
`CHANGELOG.md`, and push. CI builds, tests and publishes the release.
