# Clipwright

A free, open-source desktop video editor for Linux, written in Rust with a C
media layer on top of FFmpeg. Clipwright is an independent project. It is not
made by, endorsed by, or affiliated with Apple, and it does not reuse any Apple
code, artwork or trademarks. Its layout follows the common pattern of desktop
editors: media bin, preview, and a timeline.

## Features

- Import MP4, MOV, MKV, WebM, AVI and similar files that have a video stream
- Timeline with clips laid end to end, a ruler, zoom, and a playhead
- Split at the playhead, trim either edge by dragging or with `[` / `]`,
  delete, and reorder clips by dragging
- Undo and redo for every edit (drag edits are recorded as one step)
- Preview frames decoded by FFmpeg, with play/pause and frame stepping
- Projects saved as readable JSON (`*.clipwright.json`)
- Export to H.264/AAC MP4 through FFmpeg, with clips trimmed, scaled to the
  project frame size, and silence added for clips that have no audio

## Layout

```
crates/clipwright-core    Pure Rust: timeline model, edits and undo, project file,
                          export planning (no media decoding, fast to test)
crates/clipwright-media   Rust wrapper over the C layer (probe, frame decoding)
crates/clipwright-app     The desktop app (egui/eframe) and the `clipwright` binary
native/clipwright_media.c C implementation over libavformat/libavcodec/libswscale
native/clipwright_media.h C interface, documented in the header
```

Export is planned as an argument vector and run by the `ffmpeg` command-line
tool. No shell is involved, so file names with spaces or quotes are safe.

## Building

Requirements (Debian/Ubuntu):

```sh
sudo apt install build-essential pkg-config \
  libavformat-dev libavcodec-dev libavutil-dev libswscale-dev \
  ffmpeg libxkbcommon-x11-0 libgl1 libegl1
```

Then:

```sh
cargo build --release
./target/release/clipwright                 # start with an empty project
./target/release/clipwright a.mp4 b.mov     # import and place files on the timeline
```

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| Space | Play / pause |
| Left / Right | Previous / next frame (Shift: 1 second) |
| Home | Go to start |
| S | Split the clip at the playhead |
| [ / ] | Trim the selected clip's start / end to the playhead |
| Delete / Backspace | Delete the selected clip |
| Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y) | Undo / redo |
| Ctrl+S | Save project |

## Testing

```sh
cargo test --workspace
```

The media and export tests generate small clips with the `ffmpeg` command-line
tool and skip themselves when it is not installed.

## Limits of this version

- One video track with an optional audio track per clip. No transitions,
  titles, effects, or separate audio lanes yet.
- Preview decodes on the UI thread, so playback can drop frames at high
  resolutions.
- Timeline thumbnails are not drawn yet; clips show their name and duration.
- Export uses H.264 at CRF 20 with fixed settings. There are no options yet.

## License

Not yet chosen. Add a LICENSE file before distributing a release.

## Status

See `docs/PLAN.md` section 10 for what is implemented, what is tested, and what
is still missing. Highlights: overlay tracks, titles, colour cards, transitions,
keyframed effects, a CPU preview, and FFmpeg export with loudness normalisation.

## Audio

- **Audio lane:** a lane under the video for music, voice-over and other sound
  files (mp3, wav, m4a, aac, ogg, flac, opus). Add a file with the **+ audio at
  playhead** button or click a sound card. The file is placed at the playhead and
  can be moved, trimmed by its start, and given gain and fades in the Inspector.
- **Video sound:** each video clip's own sound shows as a waveform on its clip.
- **Preview:** the sound you hear is the same mix the export uses. FFmpeg renders
  it to a WAV file, which plays from the playhead. After an edit to sound, the
  next Play renders the mix again, so playback starts a moment later.
- **Export:** the audio lane is mixed into the MP4. It ends with the main track,
  like overlays do.

Limits: no per-clip volume meters, no automatic ducking under voice-over, and
sound is not previewed live while you scrub.

## Transitions and effects

- **65 transitions**, grouped in the Transitions tab: Basic, Slide, Wipe, Shape,
  Slice, Zoom and Pattern. 58 come from FFmpeg's built-in transition engine. The
  other 7 are per-pixel patterns (checkerboard, ring pulse, diagonal sweep, weave,
  shutter blinds, tile grid, zigzag rows). Each is listed under an original name.
  The preview does not show transitions yet; the export does.
- **New effects:** invert colours, sepia tone, warm or cool, posterise, pixelate,
  flip vertically (picture), echo and telephone voice (sound). The picture effects
  appear in the preview too. Sound effects are heard in the preview because the
  preview uses the export's sound mix.

## Editing shortcuts

- Click the **+** between two main-track clips to choose a transition for that cut.
  A cut with a transition shows **T**.
- Drag the left or right edge of any clip to trim it. Overlay and sound clips move
  their start with the left edge. The length shows in the status bar while dragging.
- The Effects tab has one-click looks and an **All effects** list that adds a single
  effect to the selected clip.
- **Live preview:** while the playhead passes through a transition, the viewer shows
  both clips blended, with their effects applied. The rules follow the export. A few
  transitions (zoom in, distance, grey fade and wind) show a plain cross dissolve in
  the preview; the export uses FFmpeg's own version.

## More effects and transitions (0.6)

- **Picture effects (live preview and export):** emboss, edge outline, solarise,
  black and white threshold, flip horizontally, scan lines, colour split, night
  vision, letterbox bars, swap red and blue.
- **Sound effects (export and the sound preview):** chorus, flanger, tremolo,
  vibrato, bit crush, muffled sound.
- **Transitions (79 in total):** 14 new pattern transitions: diamond, horizontal and
  vertical stripes, ripple rings, wave columns, diagonal stripes, dither, bricks,
  fine checker, corner grow (two versions), wave bands and corner diagonal. All
  14 show in the live preview.

