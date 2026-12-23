# Clipwright overhaul plan

Status: proposal. Nothing in this document is implemented yet beyond the
version 0.1 foundation (timeline, undo, FFmpeg decode and export, coral theme).

Clipwright's design is original. It does not copy any other editor's layout,
icons, title styles, effect names or branding. Where this plan mentions common
editing ideas (a media browser, an inspector, a timeline, keyframes), they are
generic and are implemented here from scratch.

## 1. Goals

- A complete, approachable editor for home and small-studio work on Linux.
- Effects and VFX that feel immediate: what you see in the viewer is what
  exports.
- Every edit is undoable, every project is plain, versioned JSON, and nothing
  breaks if the app crashes mid-edit.
- Keyboard-first, with a command palette, and usable with a mouse.

Non-goals for now: a node compositor with arbitrary graphs, 3D, multi-user
collaboration, and mobile.

## 2. Workspace redesign

Layout (resizable, dockable panels, saved per user):

- **Library** (left): media, generated media (solid colours, gradients,
  procedural noise), titles, and saved effect presets. Thumbnails, search,
  tags, and a "used in project" filter.
- **Viewer** (centre): live preview at full quality or proxy quality, with
  safe-area and grid overlays, a before/after split, and a split-screen mode
  for comparing two versions of a grade.
- **Inspector** (right): context-sensitive controls for the selection. Clip
  properties, the effect stack (ordered, toggleable, reorderable), keyframes,
  and per-effect presets.
- **Timeline** (bottom): multiple tracks (video, overlay, audio, title, effect
  adjustment layer), markers, a ruler with timecode, zoom and snapping.
- **Scopes** (toggle): waveform, vectorscope, histogram and RGB parade, all
  computed on the GPU from the viewer frame.

Interaction rules:

- Command palette (Ctrl+K) lists every action with its shortcut.
- Single-key tools: selection (V), trim (T), blade (B), hand (H), zoom (Z).
- Trim in the timeline shows the outgoing and incoming frames side by side.
- Drag-and-drop from the library onto the viewer applies an effect or title;
  onto the timeline places a clip.
- Empty states offer one next step, not a tour.

## 3. Editing model

- **Sequences:** a project holds one or more sequences, each with its own frame
  size, frame rate and colour space. Nested sequences (compound clips) let a
  group of clips be treated as one.
- **Tracks:** unlimited video and audio tracks. Track targeting and lock.
  Optional magnetic mode that closes gaps on delete.
- **Trimming:** ripple, roll, slip and slide. Split, join, and insert/overwrite
  edits.
- **Transitions** are clip-boundary effects with a duration and an easing curve.
- **Markers** with names and colours, plus chapter markers for export.
- **Keyframes** on any numeric parameter, with linear, hold, ease-in/out and
  bezier curves. A graph editor shows curves for each parameter.
- **Speed:** constant speed changes and speed ramps (keyframed).
- **Proxies:** automatic low-resolution proxies for heavy sources, switched on
  per project.
- **Undo:** operation log instead of whole-timeline snapshots, so long sessions
  stay small. Drag operations record as one step.

## 4. Effects and VFX catalogue

Each effect has a stable identifier, parameters with ranges and defaults, and
two implementations: a GPU shader for the viewer and an FFmpeg filter chain for
export. A shared test suite checks that both produce matching output within a
tolerance.

### Colour

- Exposure, contrast, saturation, vibrance, temperature and tint
- Lift, gamma and gain colour wheels; curves (RGB and per channel)
- HSL qualifier: adjust hue, saturation and luminance within a selected range
- LUT import (.cube, 3D) with intensity control
- Scopes-driven auto-balance (white balance from a picked neutral point)

### Stylise

- Gaussian and directional blur, sharpen, unsharp mask
- Vignette, film grain (procedural, seedable), and halation
- Posterise, pixelate, edge detect, and a cartoon outline
- Colour split toning and duotone

### Transitions

- Dissolve, dip to colour, wipe (directional and shaped), slide, push, zoom
- Blur dissolve and light-leak overlay (procedural, original art)
- Glitch: RGB split, slice displacement, scanlines (seeded)

### Motion

- Crop, scale, position and rotation with keyframes
- Ken Burns preset (generated from keyframes)
- Stabilisation (two-pass, using vidstab)
- Speed ramps and reverse; frame blending for slow motion

### Keying and masks

- Chroma key (colour picker, tolerance, edge softness, spill suppression)
- Luma key and luma matte
- Shape masks (rectangle, ellipse, freehand bezier) with feather, applied
  per effect or per clip
- Phase 3: point tracking, which can drive a mask or a title's position

### Titles and graphics

- Text with font selection (open-licence fonts bundled), fill, gradient,
  outline, shadow and glow
- Animated presets (in, hold, out) built from keyframes
- Lower-third and caption templates in original designs
- Simple shapes and vector overlays (SVG import)

### Particles and VFX

- Procedural overlays: dust, snow, rain, sparks, bokeh, and lens flare
  (original generators with seeds and density controls)
- Particle emitters placed on the timeline as overlay clips
- Compositing modes: normal, add, screen, multiply and overlay

### Audio

- Gain, pan and fades with curves
- Parametric EQ (low shelf, bell, high shelf)
- Compressor and limiter; noise reduction (FFT-based, using ffmpeg's afftdn)
- Loudness normalisation to a target (EBU R128 via ffmpeg's loudnorm)
- Auto-ducking: lower music under dialogue detected from a speech track

## 5. Architecture

- **clipwright-core:** the document model: sequences, tracks, clips, effects,
  keyframes and the operation log. Pure Rust, no GPU or media access, so tests
  stay fast. Adds an effect registry with parameter schemas.
- **clipwright-media (C + Rust):** probing, decoding, hardware decode through
  VA-API when available, proxy generation, and audio peak extraction for the
  timeline waveform.
- **clipwright-render (new crate):** the GPU preview pipeline. Uses wgpu with
  shaders for each effect; frames are cached by a hash of their inputs so
  scrubbing is cheap.
- **clipwright-export (new crate):** turns a sequence into an FFmpeg filter
  graph and runs it, with progress parsed from ffmpeg's machine-readable
  output. Presets for web, archive and social formats.
- **clipwright-app:** UI only. Talks to core through commands, never edits the
  document directly.

Threading: the UI thread never decodes. A decode worker pool fills frame
caches; a render worker produces preview frames; export runs as a child
process with cancellation.

Project format: versioned JSON, with a migration step for each version. Media is
referenced by path and by a content fingerprint, so relinking after a move is
automatic.

## 6. Phases

**Phase 1: Foundation (4–6 weeks)**
- Multi-track document model, operation-log undo, versioned project format
- Workspace layout with dockable panels, command palette, and shortcuts
- Proxies and background decode workers
- Acceptance: a 4-track, 30-minute project edits without frame drops on a
  mid-range laptop; save and reopen round-trips exactly.

**Phase 2: Effects core (6–8 weeks)**
- Effect registry, GPU preview pipeline, FFmpeg export for colour, stylise,
  motion and transitions
- Keyframes with curves and the graph editor
- Scopes
- Acceptance: each effect's GPU and FFmpeg outputs match within tolerance on a
  test set; exports match what the viewer showed.

**Phase 3: Titles, keying and VFX (6–8 weeks)**
- Text and title templates, shape masks, chroma and luma keys
- Particle and overlay generators, compositing modes
- Point tracking for masks and titles
- Acceptance: a chroma-keyed clip over a generated background exports
  correctly; a tracked title stays on its target through a 10-second clip.

**Phase 4: Audio and polish (4–6 weeks)**
- Audio EQ, compression, noise reduction, loudness normalisation, ducking
- Preset library, onboarding, accessibility (keyboard-only use, high-contrast
  theme, scalable text)
- Packaging: Flatpak, AppImage and a Debian package
- Acceptance: a dialogue clip with background music exports at the target
  loudness with the music ducked under speech.

Estimates assume one developer working full time. Phases can overlap after
Phase 2.

## 7. Testing

- **Core:** property tests for the operation log (apply then undo equals
  original; redo equals apply) and round-trip tests for project files.
- **Effects:** golden-image tests for each effect at fixed parameters, with a
  tolerance. GPU and FFmpeg outputs compared on the same frames.
- **Media:** a corpus of short clips covering common codecs, variable frame
  rate, rotated phone footage, and audio-only and video-only files.
- **Export:** every export preset tested end to end with ffprobe checks for
  duration, size, frame rate, and loudness.
- **UI:** scripted interaction tests on a virtual display, with screenshot
  comparison for the layout.

## 8. Risks and mitigations

- **Preview and export drift.** Mitigated by shared parameter schemas and the
  golden-image comparison.
- **GPU driver differences.** Mitigated by a CPU fallback path that uses the
  same shaders in software (llvmpipe) for tests and low-end machines.
- **Scope.** Phases 3 and 4 are optional for a first public release. Phase 1
  and 2 alone make a usable editor.
- **Licences.** Bundled fonts must be open-licence. LUTs and sample media are
  either original or licensed for redistribution. Project licence still to be
  chosen.
- **FFmpeg version differences.** Pin a minimum version and test against it in
  CI.

## 9. Immediate next steps

1. Decide the licence and create a LICENSE file.
2. Write the operation log and migrate the current document model to it.
3. Add the effect registry with three effects (exposure, blur, cross dissolve)
   end to end, GPU and FFmpeg, with the golden-image test harness.
4. Build the dockable workspace shell and command palette.

## 10. Implementation status (this branch)

Done and tested:

- **Model:** main track plus overlay tracks, clip kinds (media, title, colour card),
  effects with registry defaults and clamped ranges, keyframed parameters
  (linear, hold at ends), transitions, clip gain, fades. Project format v2, with v1
  files loading through serde defaults (covered by a test).
- **Undo:** snapshot history capped at 300 steps. Slider drags record one step.
  This replaces the operation log in the plan; it gives the same user-visible
  behaviour with simpler code.
- **Export (FFmpeg):** one filtergraph. Transitions use xfade and acrossfade.
  Overlays use setpts offsets with overlay, and chroma key uses chromakey.
  Titles use drawtext with DejaVu when present. Effects: colour (eq with
  keyframed expressions), hue, blur, sharpen, grain, vignette, rotate, mirror,
  zoom, chroma, opacity. Audio: gain with keyframed volume, fades, EQ, compressor,
  and EBU R128 loudness normalisation. Verified by ffprobe on a 9 s render with
  a crossfade, a title, a keyed overlay, and effects.
- **Preview (CPU):** colour, blur, vignette, grain, mirror, zoom, rotate, chroma
  and opacity. Overlays are composited. Blur and colour are checked against
  FFmpeg. Measured mean error is 8.5/255 for colour and 11.5/255 for blur, and the
  tests allow 10 and 14. The gap comes from FFmpeg's YUV-space saturation and
  from the box-blur approximation.
- **GUI:** media bin cards with thumbnails, "+ overlay at playhead", an overlay
  lane under the main track, an inspector with transition, start, gain, fades,
  effect stack (enable, remove, sliders, keyframes), title and colour cards, and a
  loudness toggle.

Not done:

- GPU (wgpu) preview. Preview is CPU only, so it is slower at high resolution.
- Scopes, dockable panels, command palette, and proxies or hardware decode.
- Titles are drawn by egui in the viewer. Export uses drawtext, so fonts and
  placement can differ slightly.
- Shape masks, point tracking, nested sequences, speed ramps, LUT import,
  auto-ducking, and transitions in the preview.
- Packaging (Flatpak, AppImage, .deb) and a chosen licence.

### Audio lane (added after the phases above)

- Done: a sound-only lane under the video (`AUDIO_TRACK`), sound file import, waveforms,
  gain and fades, mixed into the export with the same FFmpeg graph used for preview,
  and played through the system output (rodio). Tested end to end: a tone placed at
  2 s is silent before and audible after in the rendered MP4.
- Still open: ducking, per-clip meters, live (sample-accurate) sync between the
  preview picture and sound, and extracting sound from a video onto the audio lane.
