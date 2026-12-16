# Changelog

## 0.11.3

- **Your voice no longer comes from the left** when your mic is on an audio interface.
  *All outputs* also recorded the interface's own outputs, which carry your mic played
  back ("Listen to this device" or monitoring). That added a second, left-only copy of
  your voice to the game sound. Shear now skips the outputs of the device your mic is on.

## 0.11.2

- "Export for X / Twitter" is now called **Export for Twitter**, and the file it saves
  is "<name> (Twitter).mp4".
- Old HEVC clips without a thumbnail now show **"HEVC · no preview"** instead of an
  empty tile. Shear doesn't decode HEVC any more, and Windows only does with Microsoft's
  paid extension.

## 0.11.1

- **Export for X / Twitter** (clip menu **···**): X doesn't accept AV1, only H.264.
  This saves an H.264 copy next to the clip, named "<name> (X).mp4", that meets X's
  limits: up to 1920×1200, 60 fps and 512 MB, with the main sound track. It's copied
  to the clipboard, ready to paste into a post.
- **Shrink for Discord now always keeps the right sound.** On clips with separate
  tracks it could take the wrong one, such as just the microphone. Shrunk and exported
  files also put their index at the start, as upload sites prefer.

## 0.11.0

- **HEVC is gone.** Shear records in **H.264** or **AV1** only. If your settings were
  on HEVC, they switch to AV1 by themselves. AV1 makes smaller files, and Windows plays
  it with Microsoft's free AV1 extension (HEVC needs a paid one).
- Removed Shear's built-in HEVC decoder. `shear.exe` is noticeably smaller.
  Old HEVC clips still open in the editor if Windows can decode HEVC.
- Removed **Convert to AV1**.
- The Codec setting has an info button explaining why there's no HEVC.

## 0.10.0

- **Convert old HEVC clips to AV1.** AV1 plays smoothly on your GPU everywhere in
  Windows with Microsoft's free AV1 extension, and the files are smaller.
  - One clip: its **···** menu → *Convert to AV1*, or the button under the picture in
    the editor.
  - All of them: Settings → Video → *Convert old HEVC clips* → **Convert all to AV1**.
  - The video is re-encoded on your graphics card by the same AV1 encoder Shear
    records with, at about the same quality. The sound tracks (mix, game, mic) are
    copied unchanged.
  - The converted clip keeps the original's name, favourite star and game folder. The
    HEVC original goes to the Recycle Bin, so nothing is lost if you change your mind.
  - Clips convert one at a time in the background, with progress and a Cancel button.

## 0.9.4

- **Lighter built-in HEVC decoding**, so the window stops freezing on HEVC clips:
  playback runs at up to 1280 px and previews at up to 1920 px, with fewer threads
  at lower priority. Shear decodes HEVC on the CPU, so 1440p playback can still
  stutter.
- **Correction:** Microsoft's HEVC extension is paid in most regions, not free as
  0.9.2's link said. The editor now says so and recommends **recording in AV1**
  (Settings → Video → Codec). AV1 files are smaller, Discord plays them, and they
  play smoothly on your GPU everywhere in Windows with Microsoft's free AV1 extension,
  which the editor links to.

## 0.9.3

- **No more freezing when opening HEVC clips.** The built-in HEVC decoder started too
  many threads at once and starved the window. It now uses at most a quarter of your
  CPU, with fewer helper threads. Playback, hover previews and thumbnails decode at
  lower priority, so the window and your game always come first, and playback
  stutters less.

## 0.9.2

- **The editor plays the right sound and draws the right waveforms.** On clips with
  separate tracks, Windows' MP4 reader sometimes handed Shear the wrong track: the
  editor played silence or only the mic, and the Game and Microphone lines looked
  identical. Shear now reads each audio track straight from the clip and decodes it
  itself, so playback uses the real mix and every line shows its own track. Clips
  saved by earlier versions are fine; the sound was always in them.
- **Smoother HEVC playback with the built-in decoder:**
  - Pictures appear right away instead of after a full second.
  - Up to half your CPU's threads decode in parallel.
  - Playback gets a short head start.
  - For perfectly smooth playback, the editor links Microsoft's free HEVC support,
    which decodes on your GPU.
- `recorder.log` notes each audio track's level once a minute.

## 0.9.1

- **HEVC clips play in the editor again with the built-in decoder.** When decoding was
  slower than real time, every picture was skipped, so you saw no video and the
  playhead stayed at 0:00. Now several one-second chunks of the clip are decoded at
  once on separate CPU cores, and if decoding still falls behind, a picture is shown
  at least 10 times a second.
- **The editor plays the clip's main sound track** (game + microphone), chosen
  explicitly. Before, it played whichever audio track Windows listed first.
- `ui.log` now notes which decoder and audio track the editor uses, and why a clip
  can't be decoded.

## 0.9.0

- **Louder, clearer mic** (Settings → Audio):
  - **Mono or stereo:** *Mono* (the default) puts your voice in both ears. If your mic
    or audio interface only sends sound on one channel (often the left), Shear now
    uses that channel instead of averaging it with silence, which made it half as loud.
  - **Auto level** (on by default): brings a quiet voice up to a steady level, up to
    +20 dB, and turns a loud one down a little. It never boosts background noise while
    you're not talking.
  - Your mic volume is applied on top. A soft limiter stops loud moments from
    clipping, in the mic and in the final mix.
- **Sound from every speaker and headset:** system audio now records every playback
  device, not just the Windows default. A media player, browser or game set to other
  speakers or headphones (in the app or in Windows' volume mixer) is now recorded too.
  It's on by default and can be switched off (Settings → Audio → *All outputs*).
- **HEVC clips play in the editor without Microsoft's HEVC extension:** Shear now
  includes its own HEVC decoder ([libde265](https://github.com/strukturag/libde265)).
  It's used for thumbnails, hover previews, the editor preview and playback whenever
  Windows can't decode HEVC itself. It decodes on the CPU, so very high-resolution
  60 fps clips may skip some frames during playback.
- **Game folders:** a clip from a game whose name starts a folder's name now goes into
  that folder, e.g. osu! (lazer) clips into `osu!(lazer)`. The recorder log now notes
  which game and folder each save used.
- `shear.exe` now includes the C/C++ runtime, so it needs no Visual C++
  redistributable.

## 0.8.1

- **Frame blending is one row now** (Settings → Video): an on/off switch next to a
  dropdown with *Every refresh*, *From 120 / 180 / 240 / 360 / 480 fps* (multiples of
  your frame rate) and a custom rate. The line underneath says what it does, e.g.
  "Captured at 240 fps, blended down to 60". Hover the (i) for the details.

## 0.8.0

- **Better picture quality:**
  - The GPU's video processor, which scales the screen and converts its colours for
    the encoder, now runs in its quality mode instead of its speed mode, so text and
    edges come out sharper and colours bleed less.
  - The encoder uses its better presets: *High* and *Ultra* ask for the best quality,
    *Medium* for balanced. These run on the GPU's separate video engine, not on the
    part that renders your game.
  - Higher bitrates on every quality level, about 20–25 % more (1440p60 *High* is now
    ~53 Mbps), and up to 150 Mbps.
- **Custom frame rate:** pick 30, 60, 120, 144 or 240 fps, or type any rate from 15 to
  240.
- **Choose the frame blending rate** (Settings → Video → *Blend from*):
  - *Every refresh* (the default) blends each screen refresh, weighted by how long it
    was shown.
  - Or pick 2× or 4× the clip's frame rate, or type any rate up to 2000 fps. The
    screen is then sampled that often, evenly spread over each frame, and the samples
    are averaged.
  - The sidebar shows the rate in use, e.g. "60 fps blended from 240".

## 0.7.0

- **Clicking a clip opens it in Shear's editor** and starts playing it, instead of
  opening Windows' video player. The editor is where you play, trim and save. The
  external player is still in the clip's menu (**···** → *Open in video player*).
- **Sharper editor:** clips play and preview at their full resolution (up to 4K), and
  downscaling to the window is smooth.
- **Separate microphone track.** With both system audio and the mic on, a clip now has
  three audio tracks:
  - *Game + Microphone*: what you heard. This is what Discord and other players play.
  - *Game* and *Microphone*, kept apart, so you can tell them apart in the editor or
    pick one in an editing program.
  Trimming keeps all of them.
- **Waveforms in the editor:** each audio track (game, microphone) gets its own
  waveform line under the timeline. It shows peaks and loudness, and the part outside
  your selection is dimmed.
- **Frame blending** (Settings → Video, on by default): every screen refresh between
  two clip frames is blended into that frame, weighted by how long it was on screen. A
  144 or 240 Hz game recorded at 60 fps gets smooth, natural motion blur instead of
  dropped frames. It runs on the GPU, in linear light. It changes nothing when the
  monitor runs at the clip's frame rate.
- **Less RAM:**
  - The buffer no longer keeps 10 extra seconds all the time just in case you
    double-press. A double press still makes the last clip longer, up to 10 s later.
  - The encoder reuses one output buffer instead of allocating a frame-sized one for
    every frame.
  - The sidebar shows how much RAM the buffer uses.

## 0.6.0

- **ezclip is now Shear**, with a new logo: an open pair of scissors. The app icon is
  white with a black outline; the tray icon no longer changes colour (hover it for the
  status).
- **Your install moves over by itself** the first time Shear runs after updating:
  - `ezclip.exe` becomes `shear.exe` in the same folder.
  - Your settings move from `%APPDATA%\ezclip` to `%APPDATA%\shear`.
  - "Start with Windows" is re-registered as Shear.
  - Pinned shortcuts to the old `ezclip.exe` need re-pinning.
- The Update button keeps working through the repository rename to `Tsumikaze/shear`.
  Clips saved by ezclip are still recognised by auto-cleanup.
- The app icon is now generated from the same code as the in-app logo at build time.

## 0.5.0

- **Choose your microphone** (Settings → Audio → *Microphone device*). Until now
  Shear always used Windows' *default* recording device, which often isn't the mic
  you talk into (e.g. a webcam mic, or a headset that's only the default for calls).
  If the chosen mic is unplugged, Shear uses the default and switches back when it
  returns.
- **Mic volume** (0–300 %), applied live without restarting the replay buffer, with a
  **live level meter**: talk and watch the bar to see that your mic is picked up.
- **Clear microphone problems:** the sidebar and Settings now say *why* the mic isn't
  recording: "blocked by Windows privacy settings" (with a button to open them),
  "device not found", or "silent: muted, or the wrong device?".
- **In-app updates:** Settings → General → *Updates* checks GitHub for a newer
  version, and a green **Update to vX** button appears in the sidebar when one is
  out. One click downloads it, checks it against GitHub's SHA-256 checksum, swaps
  it in and restarts Shear. If Shear lives in a protected folder (e.g. Program
  Files), Windows asks for admin rights once. There's an automatic check when the
  window opens, which can be turned off. Nothing runs in the background.
  - This is the last version you need to install by hand: from here on, use the
    Update button.

## 0.4.2

- **Trim now works on HEVC and AV1 clips too.** In fact it works on any MP4, whatever
  codec or recorder made it: clips with B-frames (e.g. from OBS) and multiple audio
  tracks are kept intact. It's still lossless and instant. The kept frames and the
  codec description are copied over unchanged.
- The trim editor explains when Windows can't show a preview of a clip (HEVC/AV1
  without Microsoft's video extensions) instead of showing a black box. Trimming
  still works in that case.
- Under the hood: Shear now reads and writes MP4 files entirely with its own code
  (no third-party MP4 library), shared by saving and trimming.

## 0.4.1

- **Play clips inside the trim editor**, with picture and sound.
  - The round **Play / Pause** button, clicking the picture, or **Space** plays
    from the red playhead. The playhead follows along.
  - **Play selection** plays exactly what the trimmed clip will contain, from
    the start handle to the end handle.
  - Touching the timeline pauses, so you can play, pause, nudge a handle and
    play again.

## 0.4.0

- **AV1 and HEVC recording** (Settings → Video → *Codec*). On GPUs with an AV1 or
  HEVC hardware encoder (like the RX 9070 XT), clips are about 35 % smaller at the same
  quality, and the replay buffer uses less RAM. H.264 stays the default because it plays
  everywhere. If the chosen encoder isn't available, Shear records H.264 and says so
  in the sidebar.
  - Playing AV1/HEVC clips in Windows' own apps (and their thumbnails) needs
    Microsoft's free *AV1 Video Extension* / the *HEVC Video Extensions*. VLC, mpv,
    browsers and Discord play them without that.
  - *Trim* works on H.264 clips only for now (it says so). *Shrink for Discord* works
    on all of them and always outputs H.264.
- **Hover to preview:** move the mouse across a clip's thumbnail to scrub through it.
  The time badge shows where you are. Click still plays it.
- **Save sound:** choose *Chirp*, *Click*, *Bell* or *Rise*, and set the volume
  (Settings → Saving). Each plays a preview when picked. Still nothing visual on save.
- Saved clips now carry a colour tag (BT.709), so players show the colours exactly as
  recorded.
- Under the hood: a new built-in MP4 writer (H.264 / HEVC / AV1 + AAC). It was
  checked against real streams with ffmpeg: zero decode errors, and codec config
  boxes byte-identical to ffmpeg's own.

## 0.3.2

- **Choose any size for Discord shrinking.** Settings → Sharing keeps the quick
  presets (10 MB Free, 50 MB Nitro Basic, 500 MB Nitro) and adds a *Custom size*
  field for any value, e.g. 25 MB. This is the size *Copy* fits clips to.
- **One-off sizes per clip:** ··· → *Shrink to size* → 10 / 25 / 50 / 100 / 250 / 500 MB
  (plus your custom size), without changing the setting.
- Shrunk copies are now named by size (`<name> (25 MB).mp4`), so different sizes
  of the same clip don't overwrite each other.

## 0.3.1

Fixes from the first real-hardware test ([#1](https://github.com/Tsumikaze/shear/issues/1)):

- **Fixed: "Show in folder" opened Documents** instead of the clip's folder, for clip
  paths containing spaces. It now asks Windows directly to open the folder with the
  clip selected.
- **Copy now fits Discord:** if a clip is over your upload limit (Settings →
  Sharing, default 10 MB), Copy shrinks it first and copies the small version when
  it's ready. An up-to-date small version is reused instantly next time. The
  full-size file is still available under ··· → *Copy original file*. This can be
  switched off in Settings → Sharing.
- **Easier to find favourites:** the ☆ next to *Play* is brighter. Click it to
  favourite a clip (it turns gold), or use ··· → *Add to favourites*.
- **Version shown** next to the logo and in Settings → General, with a link to the releases.

## 0.3.0

- **Trim clips** (··· menu → *Trim…*): a preview and a timeline with start/end
  handles. Trimming is lossless and instant: nothing is re-encoded, and the start
  snaps to the nearest keyframe (every second for Shear's clips). Save a trimmed copy,
  or replace the original. **I** / **O** set start / end at the playhead.
- **Favourites:** the ☆ on each clip. Favourites are never removed by auto-cleanup.
  The mark is stored with the file, so it survives renaming it in Explorer.
- **Auto-cleanup** (Settings → Cleanup, off by default): keep clips under a size
  limit (25–500 GB) and/or delete clips older than 7 days – 1 year, oldest first.
  Only clips made by Shear are ever touched, so older videos from other
  recorders in the same folders are safe. Uses the Recycle Bin by default.
  Settings shows exactly what would be removed before you turn it on.
- **Shrink for Discord** (··· menu): re-encodes on the GPU to fit your upload
  limit (10 / 50 / 500 MB, set in Settings → Sharing). It lowers resolution and
  frame rate as needed, then saves `<name> (discord).mp4` next to the clip and
  copies it, ready for Ctrl+V. Clips already under the limit are just copied.
- **Search, sort and filter** the clips list: search by name or game, filter by
  game or favourites, sort by newest / oldest / largest / longest / name. The
  list stays smooth with hundreds of clips.

## 0.2.0

- **Game folders.** Each clip is named after the game you're playing and saved
  into its folder, e.g. `E:\videos\Valorant\Valorant 2026-11-25 21-14-03.mp4`.
  Your existing folders are matched automatically (by window title, the
  game's product name, its install folder and its exe). Games without a folder
  get a new one (can be turned off). Saving from the tray or the Shear window
  still uses the game you were just in.
- **Clips folder path can be typed in** (Settings → Saving), as well as browsed.
- **Copy** button on every clip: puts the file on the clipboard, ready to paste
  into Discord (Ctrl+V). Optional: copy every new clip automatically.
- **Tray icon shows the recorder state:** red dot = recording, grey = starting,
  amber = problem (hover for details).
- **Nothing pops up when you save.** Save notifications are off by default (the
  chirp stays). Errors are always shown.
- **Double-press protection:** taps within 1.5 s count once; pressing the hotkey
  again within 10 s extends the clip you just saved instead of making a second one.
- Clips list includes the game folders, shows each clip's game, and reads
  .mp4/.mkv/.mov. Rename, show in folder and delete moved into a "···" menu
  (also on right-click).

## 0.1.0

First release.

- Replay buffer in the system tray: **Alt + F10** saves the last 30 s of screen + audio as MP4
- Hardware H.264 encoding on the GPU (AMD/NVIDIA/Intel). Frames never touch the CPU
- System audio + optional microphone
- Starts with Windows
- Black, minimal window: clips library with thumbnails, plus instant-apply settings (length, monitor, resolution, fps up to 144, quality, audio)
