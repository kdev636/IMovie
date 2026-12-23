//! The Clipwright window: media bin, viewer, inspector, timeline and export.

use crate::audio::{self, AudioPreview, PEAKS_PER_SECOND};
use clipwright_core::effects::{self, Effect, Param, Stage, Transition, REGISTRY, TRANSITIONS};
use clipwright_core::AUDIO_TRACK;
use clipwright_core::{
    ffmpeg_args, Clip, ClipKind, Editor, ExportSettings, Project, Timeline, MIN_CLIP_SECONDS,
};
use clipwright_media::{probe, FrameDecoder, MediaInfo};
use clipwright_render::{composite_over, render_clip, transition as blend_transition, Frame};
use eframe::egui::{
    self, Align2, Color32, FontId, Key, KeyboardShortcut, Modifiers, Pos2, Rect, Sense, Stroke,
    Vec2,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

/// The transition playing at `t`: (outgoing clip, incoming clip, progress 0..1, kind).
fn transition_at(tl: &Timeline, starts: &[f64], t: f64) -> Option<(usize, usize, f64, String)> {
    let main = tl.main_indices();
    for pos in 1..main.len() {
        let i = main[pos];
        let Some(tr) = tl.clips[i].transition_in.as_ref() else {
            continue;
        };
        let d = tr.duration.max(0.01);
        if t >= starts[i] && t < starts[i] + d {
            let progress = ((t - starts[i]) / d).clamp(0.0, 1.0);
            return Some((main[pos - 1], i, progress, tr.kind.clone()));
        }
    }
    None
}

const PANEL_BG: Color32 = Color32::from_rgb(31, 27, 38);
const CANVAS_BG: Color32 = Color32::from_rgb(18, 16, 23);
const RULER_BG: Color32 = Color32::from_rgb(44, 39, 52);
const CARD_BG: Color32 = Color32::from_rgb(42, 36, 51);
const CARD_HOVER: Color32 = Color32::from_rgb(58, 49, 70);
const TEXT: Color32 = Color32::from_rgb(242, 237, 230);
const TEXT_DIM: Color32 = Color32::from_rgb(154, 144, 160);
const ACCENT: Color32 = Color32::from_rgb(255, 122, 89);
const PLAYHEAD: Color32 = Color32::from_rgb(127, 232, 208);
const MISSING: Color32 = Color32::from_rgb(232, 84, 96);
const LANE_BG: Color32 = Color32::from_rgb(24, 21, 30);
const CLIP_COLORS: [Color32; 6] = [
    Color32::from_rgb(104, 62, 118),
    Color32::from_rgb(62, 92, 128),
    Color32::from_rgb(132, 76, 60),
    Color32::from_rgb(64, 110, 90),
    Color32::from_rgb(120, 100, 52),
    Color32::from_rgb(82, 68, 130),
];
const OVERLAY_COLOR: Color32 = Color32::from_rgb(150, 84, 140);
const SOUND_COLOR: Color32 = Color32::from_rgb(40, 112, 104);
const SOUND_WAVE: Color32 = Color32::from_rgb(140, 230, 210);
const TITLE_COLOR: Color32 = Color32::from_rgb(190, 110, 60);
const THUMB_W: u32 = 188;
const THUMB_H: u32 = 106;

const RULER_H: f32 = 24.0;
const PAD: f32 = 12.0;
const HANDLE_PX: f32 = 9.0;
const PLUS_RADIUS: f32 = 10.0;
const MIN_ZOOM: f32 = 10.0;
const MAX_ZOOM: f32 = 240.0;
const PREVIEW_MAX: (f64, f64) = (960.0, 540.0);

const ASPECTS: [(&str, u32, u32); 3] = [
    ("16:9", 1920, 1080),
    ("9:16", 1080, 1920),
    ("1:1", 1080, 1080),
];
const FRAME_RATES: [u32; 4] = [24, 25, 30, 60];
const LOUDNESS_TARGET: f64 = -16.0;

/// A step in a look: an effect id and the parameter values to set on it.
type Step = (&'static str, &'static [(&'static str, f64)]);

/// One-click looks for the Effects tab: (name, description, steps).
const LOOKS: &[(&str, &str, &[Step])] = &[
    (
        "Cinematic",
        "Muted colour, gentle contrast, dark edges",
        &[
            ("color", &[("contrast", 1.15), ("saturation", 0.85)]),
            ("vignette", &[]),
        ],
    ),
    (
        "Warm sunset",
        "Warmer colour with richer tones",
        &[
            ("warmth", &[("warmth", 0.5)]),
            ("color", &[("saturation", 1.15)]),
        ],
    ),
    (
        "Cool night",
        "Blue tint and a darker image",
        &[
            ("warmth", &[("warmth", -0.5)]),
            ("color", &[("brightness", -0.05)]),
        ],
    ),
    (
        "Retro print",
        "Fewer colour levels with grain",
        &[("posterize", &[("levels", 6.0)]), ("grain", &[])],
    ),
    (
        "Pixel art",
        "Large blocky pixels",
        &[("pixelate", &[("block", 12.0)])],
    ),
    (
        "Punchy",
        "More contrast and colour",
        &[("color", &[("contrast", 1.25), ("saturation", 1.35)])],
    ),
    (
        "Soft light",
        "Lifted shadows, gentle contrast",
        &[("color", &[("brightness", 0.06), ("contrast", 0.9)])],
    ),
    (
        "Black and white",
        "Removes all colour",
        &[("color", &[("saturation", 0.0)])],
    ),
    (
        "Vintage",
        "Faded colour, film grain and a vignette",
        &[
            ("color", &[("saturation", 0.7), ("gamma", 1.1)]),
            ("grain", &[]),
            ("vignette", &[]),
        ],
    ),
    (
        "Dreamy",
        "Soft blur with a brighter image",
        &[("blur", &[]), ("color", &[("brightness", 0.05)])],
    ),
    (
        "Corner shade",
        "A vignette that draws the eye inward",
        &[("vignette", &[])],
    ),
];

/// Tabs in the left panel.
#[derive(Clone, Copy, PartialEq)]
enum LeftTab {
    Media,
    Titles,
    Effects,
    Transitions,
}

impl LeftTab {
    const ALL: [LeftTab; 4] = [
        LeftTab::Media,
        LeftTab::Titles,
        LeftTab::Effects,
        LeftTab::Transitions,
    ];

    fn label(self) -> &'static str {
        match self {
            LeftTab::Media => "Media",
            LeftTab::Titles => "Titles",
            LeftTab::Effects => "Effects",
            LeftTab::Transitions => "Transitions",
        }
    }
}

/// Sets the look used across the app.
pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL_BG;
    visuals.window_fill = PANEL_BG;
    visuals.extreme_bg_color = CANVAS_BG;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.5);
    visuals.hyperlink_color = ACCENT;
    ctx.set_visuals(visuals);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cmd {
    Undo,
    Redo,
    Split,
    DeleteSelected,
    TogglePlay,
    Step(i32),
    Start,
    TrimStart,
    TrimEnd,
    Save,
}

/// What the pointer is doing on the timeline between press and release.
#[derive(Clone)]
enum Gesture {
    Idle,
    Scrub,
    MoveMain {
        from: usize,
        press_x: f32,
    },
    MoveOverlay {
        index: usize,
        press_x: f32,
        orig_start: f64,
        before: Timeline,
    },
    Trim {
        index: usize,
        left: bool,
        press_x: f32,
        orig_in: f64,
        orig_out: f64,
        max_out: f64,
        overlay: bool,
        orig_start: f64,
        before: Timeline,
    },
}

struct BinItem {
    path: PathBuf,
    info: MediaInfo,
    thumb: Option<egui::TextureHandle>,
    thumb_tried: bool,
}

struct ExportJob {
    rx: Receiver<Result<PathBuf, String>>,
}

/// One clip laid out on the timeline, with its rectangle for hit testing and drawing.
struct Item {
    index: usize,
    rect: Rect,
    overlay: bool,
    label: String,
    duration: f64,
    missing: bool,
    kind: ClipKind,
    audio_lane: bool,
    source: PathBuf,
    has_sound: bool,
    src_in: f64,
}

pub struct ClipwrightApp {
    project: Project,
    editor: Editor,
    project_path: Option<PathBuf>,
    bin: Vec<BinItem>,
    durations: HashMap<PathBuf, f64>,
    selected: Option<usize>,
    playhead: f64,
    playing: bool,
    last_tick: Option<Instant>,
    zoom: f32,
    gesture: Gesture,
    slider_before: Option<Timeline>,
    decoders: HashMap<PathBuf, FrameDecoder>,
    preview: Option<egui::TextureHandle>,
    preview_key: Option<u64>,
    preview_title: Option<String>,
    export: Option<ExportJob>,
    title_text: String,
    loudness_on: bool,
    left_tab: LeftTab,
    audio: AudioPreview,
    peaks: HashMap<PathBuf, Vec<f32>>,
    audio_last_pos: f64,
    audio_warned: bool,
    status: String,
}

impl ClipwrightApp {
    pub fn new() -> Self {
        Self {
            project: Project::new("Untitled"),
            editor: Editor::default(),
            project_path: None,
            bin: Vec::new(),
            durations: HashMap::new(),
            selected: None,
            playhead: 0.0,
            playing: false,
            last_tick: None,
            zoom: 60.0,
            gesture: Gesture::Idle,
            slider_before: None,
            decoders: HashMap::new(),
            preview: None,
            preview_key: None,
            preview_title: None,
            export: None,
            title_text: "Title".into(),
            loudness_on: false,
            left_tab: LeftTab::Media,
            audio: AudioPreview::new(std::env::temp_dir().join("clipwright-preview")),
            peaks: HashMap::new(),
            audio_last_pos: 0.0,
            audio_warned: false,
            status: "Import video, or drop it here. Click a card to add it to the main track, or use + overlay."
                .into(),
        }
    }

    /// Imports the given files and appends each one to the main track.
    pub fn open_on_start(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.import_paths(paths);
        for index in 0..self.bin.len() {
            self.add_bin_item_to_main(index);
        }
    }

    fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
    }

    fn total(&self) -> f64 {
        self.editor.timeline().total_duration()
    }

    fn clamp_state(&mut self) {
        let total = self.total();
        self.playhead = self.playhead.clamp(0.0, total.max(0.0));
        if let Some(i) = self.selected {
            if i >= self.editor.timeline().clips.len() {
                self.selected = None;
            }
        }
    }

    // ----- slider history ----------------------------------------------------

    /// Call when a slider starts changing a value. Keeps the snapshot from before the change.
    fn begin_slider(&mut self) {
        if self.slider_before.is_none() {
            self.slider_before = Some(self.editor.timeline().clone());
        }
    }

    /// Call after a slider. Records one undo step when the change is finished.
    fn finish_slider(&mut self, response: &egui::Response) {
        if response.drag_stopped() || (response.changed() && !response.dragged()) {
            if let Some(before) = self.slider_before.take() {
                self.editor.commit_history(before);
            }
        }
    }

    // ----- media -------------------------------------------------------------

    fn import_paths(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0;
        let mut rejected = Vec::new();
        for path in paths {
            match probe(&path) {
                Ok(info) if (info.has_video || info.has_audio) && info.duration > 0.0 => {
                    self.durations.insert(path.clone(), info.duration);
                    self.bin.push(BinItem {
                        path,
                        info,
                        thumb: None,
                        thumb_tried: false,
                    });
                    added += 1;
                }
                _ => rejected.push(file_name(&path)),
            }
        }
        let message = match (added, rejected.is_empty()) {
            (n, true) => format!("Imported {n} file(s). Click a card to add it to the main track."),
            (0, false) => format!(
                "Could not import: {}. Files need a video or sound stream.",
                rejected.join(", ")
            ),
            (n, false) => format!(
                "Imported {n} file(s). Could not import: {}.",
                rejected.join(", ")
            ),
        };
        self.set_status(message);
    }

    fn import_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Import video")
            .add_filter(
                "Video and sound",
                &[
                    "mp4", "mov", "mkv", "webm", "avi", "m4v", "mpg", "mpeg", "ts", "mts", "3gp",
                    "mp3", "wav", "m4a", "aac", "ogg", "flac", "opus",
                ],
            )
            .pick_files()
        {
            self.import_paths(paths);
        }
    }

    fn add_bin_item_to_main(&mut self, bin_index: usize) {
        if !self.bin.get(bin_index).is_some_and(|b| b.info.has_video) {
            self.add_bin_item_as_audio(bin_index);
            return;
        }
        let Some(item) = self.bin.get(bin_index) else {
            return;
        };
        let (path, duration, has_audio) =
            (item.path.clone(), item.info.duration, item.info.has_audio);
        let name = file_name(&path);
        let index = self.editor.append_source(path, duration, has_audio);
        self.selected = Some(index);
        self.set_status(format!("Added {name} to the main track."));
    }

    fn add_bin_item_as_overlay(&mut self, bin_index: usize) {
        if !self.bin.get(bin_index).is_some_and(|b| b.info.has_video) {
            self.add_bin_item_as_audio(bin_index);
            return;
        }
        let Some(item) = self.bin.get(bin_index) else {
            return;
        };
        let (path, duration, has_audio) =
            (item.path.clone(), item.info.duration, item.info.has_audio);
        let name = file_name(&path);
        let start = self.playhead;
        let index = self.editor.add_overlay(1, start, path, duration, has_audio);
        self.selected = Some(index);
        self.set_status(format!(
            "Placed {name} on the overlay track at the playhead."
        ));
    }

    /// Adds a file's sound to the audio lane under the video, at the playhead.
    fn add_bin_item_as_audio(&mut self, bin_index: usize) {
        let Some(item) = self.bin.get(bin_index) else {
            return;
        };
        let (path, duration, has_audio) =
            (item.path.clone(), item.info.duration, item.info.has_audio);
        let name = file_name(&path);
        if !has_audio {
            self.set_status(format!("{name} has no sound to add."));
            return;
        }
        let index = self
            .editor
            .add_overlay(AUDIO_TRACK, self.playhead, path, duration, true);
        self.selected = Some(index);
        self.set_status(format!("Added {name} to the audio track at the playhead."));
    }

    /// Reads a file's sound peaks once, for drawing waveforms.
    fn ensure_peaks(&mut self, path: &Path) {
        if !self.peaks.contains_key(path) {
            self.peaks
                .insert(path.to_path_buf(), audio::load_peaks(path));
        }
    }

    /// Decodes one thumbnail per bin item, once.
    fn ensure_thumbnails(&mut self, ctx: &egui::Context) {
        for i in 0..self.bin.len() {
            if self.bin[i].thumb.is_some() || self.bin[i].thumb_tried {
                continue;
            }
            self.bin[i].thumb_tried = true;
            let path = self.bin[i].path.clone();
            let at = self.bin[i].info.duration * 0.25;
            if !self.decoders.contains_key(&path) {
                if let Ok(decoder) = FrameDecoder::open(&path) {
                    self.decoders.insert(path.clone(), decoder);
                }
            }
            let Some(decoder) = self.decoders.get_mut(&path) else {
                continue;
            };
            if let Ok(rgba) = decoder.frame_at(at, THUMB_W, THUMB_H) {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [THUMB_W as usize, THUMB_H as usize],
                    &rgba,
                );
                self.bin[i].thumb =
                    Some(ctx.load_texture(format!("bin-{i}"), image, egui::TextureOptions::LINEAR));
            }
        }
    }

    fn ensure_duration(&mut self, path: &Path) -> f64 {
        if let Some(d) = self.durations.get(path) {
            return *d;
        }
        let d = probe(path).map(|i| i.duration).unwrap_or(0.0);
        self.durations.insert(path.to_path_buf(), d);
        d
    }

    // ----- project files -----------------------------------------------------

    fn new_project(&mut self) {
        self.project = Project::new("Untitled");
        self.editor.reset(Timeline::new());
        self.project_path = None;
        self.bin.clear();
        self.selected = None;
        self.playhead = 0.0;
        self.playing = false;
        self.preview_key = None;
        self.set_status("Started a new project.");
    }

    fn save_project(&mut self) {
        let path = match self.project_path.clone() {
            Some(p) => p,
            None => match rfd::FileDialog::new()
                .set_title("Save project")
                .add_filter("Clipwright project", &["json"])
                .set_file_name("project.clipwright.json")
                .save_file()
            {
                Some(p) => p,
                None => return,
            },
        };
        self.project.timeline = self.editor.timeline().clone();
        match self.project.save(&path) {
            Ok(()) => {
                self.set_status(format!("Saved {}", path.display()));
                self.project_path = Some(path);
            }
            Err(e) => self.set_status(format!("Could not save: {e}")),
        }
    }

    fn open_project(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Open project")
            .add_filter("Clipwright project", &["json"])
            .pick_file()
        else {
            return;
        };
        match Project::load(&path) {
            Ok(project) => {
                let sources: Vec<PathBuf> = project
                    .timeline
                    .clips
                    .iter()
                    .filter(|c| matches!(c.kind, ClipKind::Media))
                    .map(|c| c.source.clone())
                    .collect();
                for source in &sources {
                    if source.exists() {
                        self.ensure_duration(source);
                    }
                }
                let missing = sources.iter().filter(|s| !s.exists()).count();
                self.editor.reset(project.timeline.clone());
                self.project = project;
                self.project_path = Some(path.clone());
                self.bin.clear();
                self.selected = None;
                self.playhead = 0.0;
                self.playing = false;
                self.preview_key = None;
                self.set_status(if missing == 0 {
                    format!("Opened {}", path.display())
                } else {
                    format!(
                        "Opened {}. {missing} source file(s) are missing and shown in red.",
                        path.display()
                    )
                });
            }
            Err(e) => self.set_status(format!("Could not open: {e}")),
        }
    }

    // ----- export ------------------------------------------------------------

    fn start_export(&mut self) {
        if self.export.is_some() {
            return;
        }
        if self.editor.timeline().main_indices().is_empty() {
            self.set_status("Nothing to export yet. Add a clip to the main track first.");
            return;
        }
        let Some(output) = rfd::FileDialog::new()
            .set_title("Export movie")
            .add_filter("MP4 video", &["mp4"])
            .set_file_name("movie.mp4")
            .save_file()
        else {
            return;
        };
        let timeline = self.editor.timeline().clone();
        let settings = ExportSettings {
            output: output.clone(),
            width: self.project.width,
            height: self.project.height,
            fps: self.project.fps,
            crf: 20,
            loudness: self.loudness_on.then_some(LOUDNESS_TARGET),
        };
        let args = match ffmpeg_args(&timeline, &settings) {
            Ok(args) => args,
            Err(e) => {
                self.set_status(format!("Cannot export: {e}"));
                return;
            }
        };
        let (tx, rx) = mpsc::channel();
        let output_for_thread = output.clone();
        thread::spawn(move || {
            let result = match Command::new("ffmpeg").args(&args).output() {
                Ok(out) if out.status.success() => Ok(output_for_thread),
                Ok(out) => Err(last_lines(&out.stderr, 4)),
                Err(e) => Err(format!(
                    "Could not run ffmpeg ({e}). Install it with: sudo apt install ffmpeg"
                )),
            };
            let _ = tx.send(result);
        });
        self.set_status(format!("Exporting to {} ...", output.display()));
        self.export = Some(ExportJob { rx });
    }

    fn poll_export(&mut self, ctx: &egui::Context) {
        if self.export.is_none() {
            return;
        }
        let outcome = self.export.as_ref().map(|job| job.rx.try_recv());
        match outcome {
            Some(Ok(Ok(path))) => {
                self.export = None;
                self.set_status(format!("Export finished: {}", path.display()));
            }
            Some(Ok(Err(message))) => {
                self.export = None;
                self.set_status(format!("Export failed: {message}"));
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.export = None;
                self.set_status("Export stopped unexpectedly.");
            }
            Some(Err(TryRecvError::Empty)) | None => {
                ctx.request_repaint_after(Duration::from_millis(200));
            }
        }
    }

    // ----- playback and viewer ----------------------------------------------

    /// Keeps the sound preview in step with playback. It renders the mix when the
    /// sound changes, plays it while playing, and restarts it after a jump.
    fn tick_audio(&mut self, ctx: &egui::Context) {
        let key = self.audio_state_key();
        let loudness = self.loudness_on.then_some(LOUDNESS_TARGET);
        if self.playing {
            if !self.audio.has_device() && !self.audio_warned {
                self.audio_warned = true;
                let detail = self.audio.device_error().unwrap_or("no output").to_string();
                self.set_status(format!(
                    "No sound output found, so the preview is silent ({detail}). The export still includes sound."
                ));
            }
            let timeline = self.editor.timeline().clone();
            if let Err(message) = self.audio.prepare(&timeline, key, loudness) {
                self.set_status(format!("Sound preview: {message}"));
            }
            let jumped =
                self.playhead < self.audio_last_pos || self.playhead - self.audio_last_pos > 0.5;
            if jumped {
                self.audio.stop();
            }
            if let Err(message) = self.audio.sync(key, self.playhead) {
                if self.audio.has_device() {
                    self.set_status(format!("Sound preview: {message}"));
                }
            }
            if self.audio.is_rendering() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        } else {
            self.audio.stop();
        }
        if let Some(message) = self.audio.poll() {
            self.set_status(format!("Sound preview: {message}"));
        }
        self.audio_last_pos = self.playhead;
    }

    /// A hash of everything that changes the sound: clips, their timing, gain and fades.
    /// Visual effects are left out, so they do not trigger a re-mix.
    fn audio_state_key(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.loudness_on.hash(&mut hasher);
        for clip in &self.editor.timeline().clips {
            clip.track.hash(&mut hasher);
            clip.source.hash(&mut hasher);
            clip.has_audio.hash(&mut hasher);
            clip.src_in.to_bits().hash(&mut hasher);
            clip.src_out.to_bits().hash(&mut hasher);
            clip.start.to_bits().hash(&mut hasher);
            clip.fade_in.to_bits().hash(&mut hasher);
            clip.fade_out.to_bits().hash(&mut hasher);
            format!("{:?}{:?}{:?}", clip.volume, clip.transition_in, clip.kind).hash(&mut hasher);
        }
        hasher.finish()
    }

    fn tick_playback(&mut self, ctx: &egui::Context) {
        if !self.playing {
            self.last_tick = None;
            return;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_tick {
            self.playhead += now.duration_since(prev).as_secs_f64();
        }
        self.last_tick = Some(now);
        let total = self.total();
        if self.playhead >= total {
            self.playhead = total;
            self.playing = false;
            self.last_tick = None;
        }
        ctx.request_repaint();
    }

    fn preview_size(&self) -> (u32, u32) {
        let (w, h) = (self.project.width as f64, self.project.height as f64);
        let scale = (PREVIEW_MAX.0 / w).min(PREVIEW_MAX.1 / h).min(1.0);
        let even = |v: f64| ((v as u32).max(2)) & !1;
        (even(w * scale), even(h * scale))
    }

    fn decode_frame(&mut self, path: &Path, src_t: f64, w: u32, h: u32) -> Option<Vec<u8>> {
        if !self.decoders.contains_key(path) {
            match FrameDecoder::open(path) {
                Ok(decoder) => {
                    self.decoders.insert(path.to_path_buf(), decoder);
                }
                Err(e) => {
                    let name = file_name(path);
                    self.set_status(format!("Cannot preview {name}: {e}"));
                    return None;
                }
            }
        }
        let decoder = self.decoders.get_mut(path)?;
        match decoder.frame_at(src_t, w, h) {
            Ok(rgba) => Some(rgba),
            Err(e) => {
                let name = file_name(path);
                self.set_status(format!("Could not decode a frame from {name}: {e}"));
                None
            }
        }
    }

    /// One clip's picture `local` seconds into it, with its picture effects applied.
    fn clip_frame(&mut self, clip: &Clip, local: f64, w: u32, h: u32) -> Frame {
        let blank = || Frame::new(w as usize, h as usize);
        if !matches!(clip.kind, ClipKind::Media) {
            return blank();
        }
        let local = local.max(0.0);
        let src_t = (clip.src_in + local).min(clip.src_out.max(clip.src_in));
        let Some(rgba) = self.decode_frame(&clip.source.clone(), src_t, w, h) else {
            return blank();
        };
        let Some(mut frame) = Frame::from_rgba(w as usize, h as usize, rgba) else {
            return blank();
        };
        let picture_effects: Vec<Effect> = clip
            .effects
            .iter()
            .filter(|e| {
                effects::spec(&e.id)
                    .map(|s| s.stage != Stage::Overlay)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        render_clip(&mut frame, &picture_effects, local);
        frame
    }

    /// Draws the frame under the playhead: the main-track clip with its effects, then overlays on top.
    fn refresh_preview(&mut self, ctx: &egui::Context) {
        let (w, h) = self.preview_size();
        let t = self.playhead;
        let tl = self.editor.timeline().clone();
        let starts = tl.starts();
        let fps = self.project.fps.max(1) as f64;
        let base = tl.locate(t);
        let active = transition_at(&tl, &starts, t);
        let overlays: Vec<usize> = {
            let mut v: Vec<usize> = (0..tl.clips.len())
                .filter(|&i| {
                    let c = &tl.clips[i];
                    c.track > 0
                        && !c.is_audio_lane()
                        && t >= starts[i]
                        && t < starts[i] + c.duration()
                })
                .collect();
            v.sort_by_key(|&i| (tl.clips[i].track, i));
            v
        };

        // Title text is drawn live over the canvas, so it is not part of the cached texture.
        self.preview_title = base.and_then(|(i, _)| match &tl.clips[i].kind {
            ClipKind::Title { text, .. } => Some(text.clone()),
            _ => None,
        });

        let mut hasher = DefaultHasher::new();
        (w, h).hash(&mut hasher);
        if let Some((i, _)) = base {
            tl.clips[i].id.hash(&mut hasher);
            format!("{:?}{:?}", tl.clips[i].effects, tl.clips[i].kind).hash(&mut hasher);
            (((t - starts[i]).max(0.0)) * fps)
                .round()
                .to_bits()
                .hash(&mut hasher);
        }
        for &i in &overlays {
            tl.clips[i].id.hash(&mut hasher);
            format!("{:?}", tl.clips[i].effects).hash(&mut hasher);
            (((t - starts[i]) * fps).round() as i64).hash(&mut hasher);
        }
        if let Some((out_i, in_i, _, kind)) = &active {
            tl.clips[*out_i].id.hash(&mut hasher);
            tl.clips[*in_i].id.hash(&mut hasher);
            kind.hash(&mut hasher);
            ((t * fps).round() as i64).hash(&mut hasher);
        }
        let key = hasher.finish();
        if base.is_none() && overlays.is_empty() {
            self.preview = None;
            self.preview_key = None;
            return;
        }
        if self.preview_key == Some(key) {
            return;
        }

        let mut canvas = Frame::new(w as usize, h as usize);
        if let Some((out_i, in_i, progress, kind)) = &active {
            // During a transition both clips play, with their effects, and are blended.
            let out_clip = tl.clips[*out_i].clone();
            let in_clip = tl.clips[*in_i].clone();
            let a = self.clip_frame(&out_clip, t - starts[*out_i], w, h);
            let b = self.clip_frame(&in_clip, t - starts[*in_i], w, h);
            canvas = blend_transition(&a, &b, kind, *progress);
        } else if let Some((i, src_t)) = base {
            let clip = tl.clips[i].clone();
            let local = (t - starts[i]).max(0.0);
            if let ClipKind::Media = clip.kind {
                if let Some(rgba) = self.decode_frame(&clip.source.clone(), src_t, w, h) {
                    if let Some(mut frame) = Frame::from_rgba(w as usize, h as usize, rgba) {
                        let base_effects: Vec<Effect> = clip
                            .effects
                            .iter()
                            .filter(|e| {
                                effects::spec(&e.id)
                                    .map(|s| s.stage != Stage::Overlay)
                                    .unwrap_or(false)
                            })
                            .cloned()
                            .collect();
                        render_clip(&mut frame, &base_effects, local);
                        canvas = frame;
                    }
                }
            }
        }
        for &i in &overlays {
            let clip = tl.clips[i].clone();
            let local = t - starts[i];
            if let ClipKind::Media = clip.kind {
                let src_t = clip.src_in + local;
                if let Some(rgba) = self.decode_frame(&clip.source.clone(), src_t, w, h) {
                    if let Some(mut frame) = Frame::from_rgba(w as usize, h as usize, rgba) {
                        render_clip(&mut frame, &clip.effects, local);
                        composite_over(&mut canvas, &frame);
                    }
                }
            }
        }

        let image =
            egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &canvas.rgba);
        match &mut self.preview {
            Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
            None => {
                self.preview = Some(ctx.load_texture("viewer", image, egui::TextureOptions::LINEAR))
            }
        }
        self.preview_key = Some(key);
    }

    // ----- commands ----------------------------------------------------------

    fn apply(&mut self, cmd: Cmd) {
        let fps = self.project.fps.max(1) as f64;
        match cmd {
            Cmd::Undo => match self.editor.undo() {
                Ok(()) => self.set_status("Undid the last change."),
                Err(e) => self.set_status(e.to_string()),
            },
            Cmd::Redo => match self.editor.redo() {
                Ok(()) => self.set_status("Redid the change."),
                Err(e) => self.set_status(e.to_string()),
            },
            Cmd::Split => match self.editor.split_at(self.playhead) {
                Ok(index) => {
                    self.selected = Some(index);
                    self.set_status("Split the main-track clip at the playhead.");
                }
                Err(e) => self.set_status(format!("Cannot split: {e}")),
            },
            Cmd::DeleteSelected => match self.selected {
                Some(index) => match self.editor.delete(index) {
                    Ok(_) => {
                        self.selected = None;
                        self.set_status("Removed the clip.");
                    }
                    Err(e) => self.set_status(e.to_string()),
                },
                None => self.set_status("Select a clip to delete it."),
            },
            Cmd::TogglePlay => {
                if self.total() <= 0.0 {
                    self.set_status("The timeline is empty.");
                    return;
                }
                if !self.playing && self.playhead >= self.total() {
                    self.playhead = 0.0;
                }
                self.playing = !self.playing;
            }
            Cmd::Step(frames) => {
                self.playing = false;
                self.playhead += frames as f64 / fps;
            }
            Cmd::Start => {
                self.playing = false;
                self.playhead = 0.0;
            }
            Cmd::TrimStart => self.trim_selected(true),
            Cmd::TrimEnd => self.trim_selected(false),
            Cmd::Save => self.save_project(),
        }
        self.clamp_state();
    }

    /// Trims the selected main-track clip's start or end to the playhead.
    fn trim_selected(&mut self, from_start: bool) {
        let Some(index) = self.selected else {
            self.set_status("Select a clip first, then move the playhead inside it.");
            return;
        };
        let tl = self.editor.timeline();
        let clip = tl.clips[index].clone();
        if clip.track != 0 {
            self.set_status("Trim overlay clips from the inspector's Start slider.");
            return;
        }
        let clip_start = tl.start_of(index);
        let local = self.playhead - clip_start;
        if local <= 0.0 || local >= clip.duration() {
            self.set_status("Move the playhead inside the selected clip to trim it there.");
            return;
        }
        let cut = clip.src_in + local;
        let result = if from_start {
            self.editor.set_range(index, cut, clip.src_out)
        } else {
            self.editor.set_range(index, clip.src_in, cut)
        };
        match result {
            Ok(()) => {
                if from_start {
                    self.playhead = clip_start;
                }
                self.set_status(if from_start {
                    "Trimmed the start."
                } else {
                    "Trimmed the end."
                });
            }
            Err(e) => self.set_status(format!("Cannot trim: {e}")),
        }
    }

    fn read_shortcuts(&mut self, ctx: &egui::Context) -> Vec<Cmd> {
        let typing = ctx.egui_wants_keyboard_input();
        let mut cmds = Vec::new();
        ctx.input_mut(|i| {
            let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
            if i.consume_shortcut(&sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) {
                cmds.push(Cmd::Redo);
            } else if i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Z)) {
                cmds.push(Cmd::Undo);
            }
            if i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Y)) {
                cmds.push(Cmd::Redo);
            }
            if i.consume_shortcut(&sc(Modifiers::COMMAND, Key::S)) {
                cmds.push(Cmd::Save);
            }
            if typing {
                return;
            }
            if i.consume_key(Modifiers::NONE, Key::Space) {
                cmds.push(Cmd::TogglePlay);
            }
            if i.consume_key(Modifiers::NONE, Key::S) {
                cmds.push(Cmd::Split);
            }
            if i.consume_key(Modifiers::NONE, Key::Delete)
                || i.consume_key(Modifiers::NONE, Key::Backspace)
            {
                cmds.push(Cmd::DeleteSelected);
            }
            if i.consume_key(Modifiers::NONE, Key::Home) {
                cmds.push(Cmd::Start);
            }
            if i.consume_key(Modifiers::NONE, Key::OpenBracket) {
                cmds.push(Cmd::TrimStart);
            }
            if i.consume_key(Modifiers::NONE, Key::CloseBracket) {
                cmds.push(Cmd::TrimEnd);
            }
            let big = i.modifiers.shift;
            if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                cmds.push(Cmd::Step(if big { 30 } else { 1 }));
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                cmds.push(Cmd::Step(if big { -30 } else { -1 }));
            }
        });
        cmds
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            self.import_paths(dropped);
        }
        for cmd in self.read_shortcuts(ctx) {
            self.apply(cmd);
        }
    }

    // ----- layout: toolbar, status, library ---------------------------------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Clipwright")
                    .strong()
                    .color(ACCENT)
                    .size(17.0),
            );
            ui.add_space(6.0);
            ui.add(egui::TextEdit::singleline(&mut self.project.name).desired_width(170.0))
                .on_hover_text("Project name");
            ui.separator();
            ui.label(egui::RichText::new("Frame").color(TEXT_DIM));
            for (label, w, h) in ASPECTS {
                let active = self.project.width == w && self.project.height == h;
                if ui
                    .selectable_label(active, label)
                    .on_hover_text("Frame shape for the movie")
                    .clicked()
                    && !active
                {
                    self.project.width = w;
                    self.project.height = h;
                    self.preview_key = None;
                    self.set_status(format!("Frame set to {label}."));
                }
            }
            egui::ComboBox::from_id_salt("fps")
                .selected_text(format!("{} fps", self.project.fps))
                .show_ui(ui, |ui| {
                    for fps in FRAME_RATES {
                        if ui
                            .selectable_label(self.project.fps == fps, format!("{fps} fps"))
                            .clicked()
                        {
                            self.project.fps = fps;
                            self.preview_key = None;
                        }
                    }
                });
            ui.separator();
            if ui.button("New").clicked() {
                self.new_project();
            }
            if ui.button("Open").clicked() {
                self.open_project();
            }
            if ui.button("Save").on_hover_text("Ctrl+S").clicked() {
                self.apply(Cmd::Save);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_export =
                    self.export.is_none() && !self.editor.timeline().main_indices().is_empty();
                let export =
                    egui::Button::new(egui::RichText::new("Export").strong().color(Color32::BLACK))
                        .fill(ACCENT)
                        .min_size(Vec2::new(104.0, 30.0));
                if ui
                    .add_enabled(can_export, export)
                    .on_hover_text("Render an MP4 file")
                    .clicked()
                {
                    self.start_export();
                }
                ui.checkbox(&mut self.loudness_on, "Even volume (-16 LUFS)")
                    .on_hover_text("Normalise loudness in the export");
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if self.export.is_some() {
                ui.spinner();
            }
            ui.label(egui::RichText::new(&self.status).color(TEXT_DIM));
        });
    }

    fn media_bin(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.ensure_thumbnails(&ctx);
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("MEDIA")
                .small()
                .strong()
                .color(TEXT_DIM),
        );
        ui.label(
            egui::RichText::new(
                "Click a video for the main track. Sound files go to the audio track.",
            )
            .small()
            .color(TEXT_DIM),
        );
        ui.add_space(6.0);
        if self.bin.is_empty() {
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("No media yet. Use Import or drop video files here.")
                    .color(TEXT_DIM),
            );
        }
        for i in 0..self.bin.len() {
            if self.bin[i].info.has_audio {
                let path = self.bin[i].path.clone();
                self.ensure_peaks(&path);
            }
        }
        let mut main: Option<usize> = None;
        let mut overlay: Option<usize> = None;
        let mut audio_add: Option<usize> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, item) in self.bin.iter().enumerate() {
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 66.0), Sense::click());
                let painter = ui.painter();
                let fill = if response.hovered() {
                    CARD_HOVER
                } else {
                    CARD_BG
                };
                painter.rect_filled(rect, 6.0, fill);
                let thumb = Rect::from_min_size(rect.min + Vec2::splat(6.0), Vec2::new(94.0, 54.0));
                match &item.thumb {
                    Some(texture) => {
                        painter.image(
                            texture.id(),
                            thumb,
                            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => {
                        painter.rect_filled(thumb, 4.0, CANVAS_BG);
                        if let Some(peaks) = self.peaks.get(&item.path) {
                            let per_px = peaks.len() as f64 / thumb.width() as f64;
                            draw_waveform(painter, thumb, peaks, 0.0, per_px, SOUND_WAVE);
                        }
                    }
                }
                let tx = thumb.right() + 10.0;
                painter.text(
                    Pos2::new(tx, rect.top() + 10.0),
                    Align2::LEFT_TOP,
                    truncate(&file_name(&item.path), 22),
                    FontId::proportional(13.0),
                    TEXT,
                );
                painter.text(
                    Pos2::new(tx, rect.top() + 30.0),
                    Align2::LEFT_TOP,
                    format!(
                        "{}  ·  {}",
                        fmt_clock(item.info.duration),
                        resolution_label(&item.info)
                    ),
                    FontId::proportional(11.0),
                    TEXT_DIM,
                );
                if response.clicked() {
                    main = Some(i);
                }
                ui.horizontal(|ui| {
                    ui.add_space(100.0);
                    if item.info.has_video && ui.small_button("+ overlay at playhead").clicked() {
                        overlay = Some(i);
                    }
                    if ui
                        .small_button("+ audio at playhead")
                        .on_hover_text("Adds this file's sound to the audio track")
                        .clicked()
                    {
                        audio_add = Some(i);
                    }
                });
                ui.add_space(4.0);
            }
        });
        if let Some(i) = main {
            self.add_bin_item_to_main(i);
        }
        if let Some(i) = audio_add {
            self.add_bin_item_as_audio(i);
        }
        if let Some(i) = overlay {
            self.add_bin_item_as_overlay(i);
        }
    }

    // ----- inspector ---------------------------------------------------------

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for tab in LeftTab::ALL {
                ui.selectable_value(&mut self.left_tab, tab, tab.label());
            }
        });
        ui.separator();
        match self.left_tab {
            LeftTab::Media => {
                let import = egui::Button::new("+ Import media")
                    .min_size(Vec2::new(ui.available_width(), 30.0));
                if ui.add(import).clicked() {
                    self.import_dialog();
                }
                self.media_bin(ui);
            }
            LeftTab::Titles => self.titles_tab(ui),
            LeftTab::Effects => self.effects_tab(ui),
            LeftTab::Transitions => self.transitions_tab(ui),
        }
    }

    fn selected_clip(&self) -> Option<usize> {
        self.selected
            .filter(|&i| i < self.editor.timeline().clips.len())
    }

    fn titles_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label("Title text");
        ui.add(egui::TextEdit::singleline(&mut self.title_text).desired_width(f32::INFINITY));
        ui.add_space(8.0);
        let width = ui.available_width();
        if ui
            .add(egui::Button::new("Add title card (3 s)").min_size(Vec2::new(width, 30.0)))
            .clicked()
        {
            let text = self.title_text.clone();
            let index = self.editor.add_title(&text, 3.0);
            self.selected = Some(index);
            self.set_status("Added a title card to the end of the main track.");
        }
        if ui
            .add(egui::Button::new("Add black card (3 s)").min_size(Vec2::new(width, 30.0)))
            .clicked()
        {
            let index = self.editor.add_solid("black", 3.0);
            self.selected = Some(index);
            self.set_status("Added a black card to the end of the main track.");
        }
    }

    fn effects_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        let Some(index) = self.selected_clip() else {
            ui.label("Select a clip on the timeline, then pick a look.");
            return;
        };
        ui.label(
            egui::RichText::new(
                "Click a look for the selected clip. Fine-tune it in the Inspector.",
            )
            .color(TEXT_DIM),
        );
        ui.add_space(6.0);
        for &(name, hint, steps) in LOOKS {
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
            let fill = if response.hovered() {
                CARD_HOVER
            } else {
                CARD_BG
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 8.0, fill);
            painter.text(
                rect.left_top() + Vec2::new(12.0, 10.0),
                Align2::LEFT_TOP,
                name,
                FontId::proportional(14.0),
                TEXT,
            );
            painter.text(
                rect.left_top() + Vec2::new(12.0, 30.0),
                Align2::LEFT_TOP,
                hint,
                FontId::proportional(11.0),
                TEXT_DIM,
            );
            if response.clicked() {
                self.apply_look(index, name, steps);
            }
            ui.add_space(6.0);
        }

        ui.add_space(10.0);
        ui.label(
            egui::RichText::new("ALL EFFECTS")
                .small()
                .strong()
                .color(TEXT_DIM),
        );
        ui.label(egui::RichText::new("Adds one effect with its default values.").color(TEXT_DIM));
        ui.add_space(4.0);
        let (on_main, audio_lane) = {
            let tl = self.editor.timeline();
            (
                tl.main_indices().contains(&index),
                tl.clips[index].is_audio_lane(),
            )
        };
        let specs: Vec<&'static effects::EffectSpec> = REGISTRY
            .iter()
            .filter(|s| match s.stage {
                Stage::Video => !audio_lane,
                Stage::Overlay => !on_main && !audio_lane,
                Stage::Audio => true,
            })
            .collect();
        let width = ui.available_width();
        egui::ScrollArea::vertical()
            .max_height(ui.available_height().max(120.0))
            .show(ui, |ui| {
                for spec in specs {
                    if ui
                        .add(egui::Button::new(spec.name).min_size(Vec2::new(width, 26.0)))
                        .clicked()
                    {
                        match self.editor.add_effect(index, spec.id) {
                            Ok(_) => self.set_status(format!("Added {}.", spec.name)),
                            Err(e) => self.set_status(format!("Effect: {e}")),
                        }
                    }
                }
            });
    }

    fn apply_look(&mut self, index: usize, name: &str, steps: &[Step]) {
        for (id, params) in steps {
            let effect = match self.editor.add_effect(index, id) {
                Ok(e) => e,
                Err(err) => {
                    self.set_status(err.to_string());
                    return;
                }
            };
            for (param, value) in params.iter() {
                let v = effects::clamp_to_spec(id, param, *value);
                self.editor.set_param_untracked(index, effect, param, v);
            }
        }
        self.set_status(format!("Applied the {name} look."));
    }

    fn transitions_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        let Some(index) = self.selected_clip() else {
            ui.label("Select a clip that follows another clip on the main track.");
            return;
        };
        ui.label(
            egui::RichText::new("Click a transition to play it into the selected clip.")
                .color(TEXT_DIM),
        );
        ui.add_space(6.0);
        let width = ui.available_width();
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 40.0)
            .show(ui, |ui| {
                let mut last_group = "";
                for spec in TRANSITIONS.iter() {
                    if spec.group != last_group {
                        last_group = spec.group;
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(spec.group.to_uppercase())
                                .small()
                                .strong()
                                .color(TEXT_DIM),
                        );
                    }
                    if ui
                        .add(egui::Button::new(spec.name).min_size(Vec2::new(width, 26.0)))
                        .clicked()
                    {
                        let transition = Transition {
                            kind: spec.id.to_string(),
                            duration: 1.0,
                        };
                        match self.editor.set_transition(index, Some(transition)) {
                            Ok(()) => {
                                self.set_status(format!("Added the {} transition.", spec.name))
                            }
                            Err(e) => self.set_status(format!("Transition: {e}")),
                        }
                    }
                }
            });
        ui.add_space(6.0);
        if ui
            .add(egui::Button::new("Remove transition").min_size(Vec2::new(width, 30.0)))
            .clicked()
        {
            match self.editor.set_transition(index, None) {
                Ok(()) => self.set_status("Removed the transition."),
                Err(e) => self.set_status(format!("Transition: {e}")),
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("INSPECTOR")
                .small()
                .strong()
                .color(TEXT_DIM),
        );
        ui.separator();
        let count = self.editor.timeline().clips.len();
        let Some(index) = self.selected.filter(|&i| i < count) else {
            ui.label("Nothing selected. Try this:\n1. Import media in the Media tab.\n2. Click a clip card to add it to the timeline.\n3. Click a clip on the timeline to edit it here.");
            return;
        };
        let tl = self.editor.timeline().clone();
        let clip = tl.clips[index].clone();
        let starts = tl.starts();
        let total = self.total().max(10.0);
        let local = (self.playhead - starts[index]).max(0.0);

        ui.label(egui::RichText::new(clip.label()).strong());
        let lane = if clip.track == 0 {
            "Main track".to_string()
        } else {
            if clip.is_audio_lane() {
                "Audio track".to_string()
            } else {
                format!("Overlay track {}", clip.track)
            }
        };
        ui.label(
            egui::RichText::new(format!("{lane}  ·  {}", fmt_clock(clip.duration())))
                .color(TEXT_DIM),
        );
        ui.separator();

        if clip.track > 0 {
            let mut start = clip.start;
            let resp = ui.add(egui::Slider::new(&mut start, 0.0..=total).text("Start (s)"));
            if resp.changed() {
                self.begin_slider();
                self.editor
                    .edit_untracked(|tl| tl.clips[index].start = start.max(0.0));
            }
            self.finish_slider(&resp);
        }

        let main = tl.main_indices();
        if clip.track == 0 {
            if let Some(pos) = main.iter().position(|&i| i == index) {
                if pos > 0 {
                    ui.label("Transition in");
                    let current = clip.transition_in.clone();
                    let shown = current
                        .as_ref()
                        .and_then(|t| {
                            effects::transition_spec(&t.kind).map(|spec| spec.name.to_string())
                        })
                        .unwrap_or_else(|| "None".into());
                    let mut change: Option<Option<Transition>> = None;
                    egui::ComboBox::from_id_salt("transition")
                        .height(320.0)
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(current.is_none(), "None").clicked() {
                                change = Some(None);
                            }
                            for spec in TRANSITIONS.iter() {
                                let (kind, name) = (spec.id, spec.name);
                                let selected =
                                    current.as_ref().map(|t| t.kind == kind).unwrap_or(false);
                                if ui.selectable_label(selected, name).clicked() {
                                    let duration =
                                        current.as_ref().map(|t| t.duration).unwrap_or(1.0);
                                    change = Some(Some(Transition {
                                        kind: kind.to_string(),
                                        duration,
                                    }));
                                }
                            }
                        });
                    if let Some(new) = change {
                        if let Err(e) = self.editor.set_transition(index, new) {
                            self.set_status(format!("Transition: {e}"));
                        }
                    }
                    if let Some(t) = clip.transition_in.clone() {
                        let prev = tl.clips[main[pos - 1]].duration();
                        let max = (prev.min(clip.duration()) - 0.05).max(0.2);
                        let mut d = t.duration.min(max);
                        let resp =
                            ui.add(egui::Slider::new(&mut d, 0.2..=max).text("Duration (s)"));
                        if resp.changed() {
                            self.begin_slider();
                            self.editor.edit_untracked(|tl| {
                                if let Some(tr) = tl.clips[index].transition_in.as_mut() {
                                    tr.duration = d;
                                }
                            });
                        }
                        self.finish_slider(&resp);
                    }
                    ui.separator();
                }
            }
        }

        ui.label(egui::RichText::new("Sound").strong());
        let mut gain = clip.volume.value;
        let resp = ui.add(egui::Slider::new(&mut gain, -40.0..=12.0).text("Gain (dB)"));
        if resp.changed() {
            self.begin_slider();
            self.editor
                .edit_untracked(|tl| tl.clips[index].volume.value = gain);
        }
        self.finish_slider(&resp);
        let mut fade_in = clip.fade_in;
        let resp = ui.add(
            egui::Slider::new(&mut fade_in, 0.0..=(clip.duration() / 2.0).max(0.0))
                .text("Fade in (s)"),
        );
        if resp.changed() {
            self.begin_slider();
            self.editor
                .edit_untracked(|tl| tl.clips[index].fade_in = fade_in);
        }
        self.finish_slider(&resp);
        let mut fade_out = clip.fade_out;
        let resp = ui.add(
            egui::Slider::new(&mut fade_out, 0.0..=(clip.duration() / 2.0).max(0.0))
                .text("Fade out (s)"),
        );
        if resp.changed() {
            self.begin_slider();
            self.editor
                .edit_untracked(|tl| tl.clips[index].fade_out = fade_out);
        }
        self.finish_slider(&resp);
        ui.separator();

        if clip.is_audio_lane() {
            return;
        }
        ui.label(egui::RichText::new("Effects").strong());
        let overlay = clip.track > 0;
        let mut add: Option<&'static str> = None;
        egui::ComboBox::from_id_salt("add-effect")
            .selected_text("Add effect…")
            .show_ui(ui, |ui| {
                for spec in REGISTRY {
                    if !overlay && spec.stage == Stage::Overlay {
                        continue;
                    }
                    if ui.selectable_label(false, spec.name).clicked() {
                        add = Some(spec.id);
                    }
                }
            });
        if let Some(id) = add {
            match self.editor.add_effect(index, id) {
                Ok(_) => self.set_status(format!(
                    "Added {}.",
                    effects::spec(id).map(|s| s.name).unwrap_or(id)
                )),
                Err(e) => self.set_status(e.to_string()),
            }
        }

        let mut remove: Option<usize> = None;
        let mut toggle: Option<usize> = None;
        for (e_idx, effect) in clip.effects.iter().enumerate() {
            let Some(spec) = effects::spec(&effect.id) else {
                continue;
            };
            ui.push_id(e_idx, |ui| {
                ui.horizontal(|ui| {
                    let mut on = effect.enabled;
                    if ui.checkbox(&mut on, spec.name).changed() {
                        toggle = Some(e_idx);
                    }
                    if ui.small_button("Remove").clicked() {
                        remove = Some(e_idx);
                    }
                });
                for p in spec.params {
                    let param = effect.param(p.name);
                    let mut v = param.at(local);
                    let resp = ui.add(egui::Slider::new(&mut v, p.min..=p.max).text(p.label));
                    if resp.changed() {
                        self.begin_slider();
                        self.editor.edit_untracked(|tl| {
                            let slot = &mut tl.clips[index].effects[e_idx];
                            let entry = slot
                                .params
                                .entry(p.name.to_string())
                                .or_insert_with(|| Param::constant(v));
                            if entry.keys.is_empty() {
                                entry.value = effects::clamp_to_spec(&slot.id, p.name, v);
                            } else {
                                entry.set_key(local, effects::clamp_to_spec(&slot.id, p.name, v));
                            }
                        });
                    }
                    self.finish_slider(&resp);
                    ui.horizontal(|ui| {
                        if ui
                            .small_button("Key here")
                            .on_hover_text("Set a keyframe at the playhead")
                            .clicked()
                        {
                            let current = param.at(local);
                            if let Err(e) =
                                self.editor.set_key(index, e_idx, p.name, local, current)
                            {
                                self.set_status(e.to_string());
                            }
                        }
                        if !param.keys.is_empty() {
                            ui.label(
                                egui::RichText::new(format!("{} keys", param.keys.len()))
                                    .small()
                                    .color(TEXT_DIM),
                            );
                            if ui.small_button("Clear keys").clicked() {
                                let _ = self.editor.clear_keys(index, e_idx, p.name);
                            }
                        }
                    });
                }
                ui.add_space(6.0);
            });
        }
        if let Some(e) = remove {
            let _ = self.editor.remove_effect(index, e);
        }
        if let Some(e) = toggle {
            let _ = self.editor.toggle_effect(index, e);
        }
    }

    // ----- viewer and timeline ----------------------------------------------

    fn preview_panel(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        self.refresh_preview(ctx);
        let transport_h = 44.0;
        let avail = ui.available_size() - Vec2::new(0.0, transport_h);
        let (pw, ph) = (self.project.width as f32, self.project.height as f32);
        let scale = (avail.x / pw).min(avail.y / ph).max(0.05);
        let size = Vec2::new(pw * scale, ph * scale);

        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 4.0, CANVAS_BG);
            match &self.preview {
                Some(texture) => {
                    painter.image(
                        texture.id(),
                        rect,
                        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                None => {
                    let message = if self.editor.timeline().clips.is_empty() {
                        "Empty timeline. Add a clip from the media bin."
                    } else {
                        "No picture at the playhead"
                    };
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        message,
                        FontId::proportional(16.0),
                        TEXT_DIM,
                    );
                }
            }
            if let Some(title) = &self.preview_title {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    title,
                    FontId::proportional((rect.height() * 0.12).max(14.0)),
                    Color32::WHITE,
                );
            }
        });

        ui.horizontal(|ui| {
            let label = if self.playing { "Pause" } else { "Play" };
            if ui.button(label).on_hover_text("Space").clicked() {
                self.apply(Cmd::TogglePlay);
            }
            if ui.button("Start").on_hover_text("Home").clicked() {
                self.apply(Cmd::Start);
            }
            if ui
                .button("Previous frame")
                .on_hover_text("Left arrow")
                .clicked()
            {
                self.apply(Cmd::Step(-1));
            }
            if ui
                .button("Next frame")
                .on_hover_text("Right arrow")
                .clicked()
            {
                self.apply(Cmd::Step(1));
            }
            ui.separator();
            ui.label(
                egui::RichText::new(format!(
                    "{}  /  {}",
                    timecode(self.playhead, self.project.fps),
                    timecode(self.total(), self.project.fps)
                ))
                .monospace()
                .size(15.0),
            );
        });
    }

    fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Split").on_hover_text("Split at the playhead (S)").clicked() {
                self.apply(Cmd::Split);
            }
            if ui.button("Trim start").on_hover_text("Trim to the playhead ([)").clicked() {
                self.apply(Cmd::TrimStart);
            }
            if ui.button("Trim end").on_hover_text("Trim to the playhead (])").clicked() {
                self.apply(Cmd::TrimEnd);
            }
            if ui.button("Delete").on_hover_text("Remove the selected clip (Delete)").clicked() {
                self.apply(Cmd::DeleteSelected);
            }
            ui.separator();
            if ui
                .add_enabled(self.editor.can_undo(), egui::Button::new("Undo"))
                .on_hover_text("Ctrl+Z")
                .clicked()
            {
                self.apply(Cmd::Undo);
            }
            if ui
                .add_enabled(self.editor.can_redo(), egui::Button::new("Redo"))
                .on_hover_text("Ctrl+Shift+Z")
                .clicked()
            {
                self.apply(Cmd::Redo);
            }
            ui.separator();
            ui.label("Zoom");
            ui.add(egui::Slider::new(&mut self.zoom, MIN_ZOOM..=MAX_ZOOM).show_value(false));
            ui.separator();
            let tl = self.editor.timeline();
            ui.label(format!("{} clip(s), {}", tl.clips.len(), fmt_clock(tl.total_duration())));
            ui.separator();
            ui.label(
                egui::RichText::new("Drag main clips to reorder, overlays to move them. Drag selected edges to trim.")
                    .small()
                    .color(TEXT_DIM),
            );
        });
        ui.add_space(4.0);
        let content_w = self.total() as f32 * self.zoom + 2.0 * PAD + 240.0;
        egui::ScrollArea::horizontal()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let width = content_w.max(ui.available_width());
                let height = ui.available_height().max(180.0);
                let (response, painter) =
                    ui.allocate_painter(Vec2::new(width, height), Sense::click_and_drag());
                self.draw_timeline(ui.ctx(), &response, &painter);
            });
    }

    fn draw_timeline(
        &mut self,
        ctx: &egui::Context,
        response: &egui::Response,
        painter: &egui::Painter,
    ) {
        let rect = response.rect;
        let zoom = self.zoom;
        let x0 = rect.left() + PAD;
        let x_of = |t: f64| x0 + t as f32 * zoom;
        let t_of = |x: f32| (((x - x0) / zoom).max(0.0)) as f64;
        let ruler = Rect::from_min_size(rect.min, Vec2::new(rect.width(), RULER_H));
        let body_top = rect.top() + RULER_H + 6.0;
        let body_h = rect.height() - RULER_H - 12.0;
        let main_h = body_h * 0.46;
        let over_h = body_h * 0.22;
        let main_lane = Rect::from_min_max(
            Pos2::new(rect.left(), body_top),
            Pos2::new(rect.right(), body_top + main_h),
        );
        let over_lane = Rect::from_min_max(
            Pos2::new(rect.left(), body_top + main_h + 4.0),
            Pos2::new(rect.right(), body_top + main_h + over_h),
        );
        let audio_lane = Rect::from_min_max(
            Pos2::new(rect.left(), body_top + main_h + over_h + 8.0),
            Pos2::new(rect.right(), rect.bottom() - 6.0),
        );
        let total = self.total();
        let tl = self.editor.timeline().clone();
        let starts = tl.starts();

        let sources: Vec<PathBuf> = tl
            .clips
            .iter()
            .filter(|c| c.has_audio && matches!(c.kind, ClipKind::Media))
            .map(|c| c.source.clone())
            .collect();
        for source in &sources {
            self.ensure_peaks(source);
        }

        let items: Vec<Item> = tl
            .clips
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let overlay = c.track > 0;
                let lane = if c.is_audio_lane() {
                    audio_lane
                } else if overlay {
                    over_lane
                } else {
                    main_lane
                };
                let xa = x_of(starts[i]);
                let xb = x_of(starts[i] + c.duration());
                Item {
                    index: i,
                    rect: Rect::from_min_max(
                        Pos2::new(xa + 1.0, lane.top()),
                        Pos2::new(xb - 1.0, lane.bottom()),
                    ),
                    overlay,
                    label: c.label(),
                    duration: c.duration(),
                    missing: matches!(c.kind, ClipKind::Media) && !c.source.exists(),
                    kind: c.kind.clone(),
                    audio_lane: c.is_audio_lane(),
                    source: c.source.clone(),
                    has_sound: matches!(c.kind, ClipKind::Media) && c.has_audio,
                    src_in: c.src_in,
                }
            })
            .collect();

        painter.rect_filled(rect, 0.0, CANVAS_BG);
        painter.rect_filled(ruler, 0.0, RULER_BG);
        painter.rect_filled(main_lane, 0.0, LANE_BG);
        painter.rect_filled(over_lane, 0.0, LANE_BG);
        painter.rect_filled(audio_lane, 0.0, LANE_BG);
        painter.text(
            Pos2::new(audio_lane.left() + 4.0, audio_lane.top() + 2.0),
            Align2::LEFT_TOP,
            "AUDIO",
            FontId::proportional(9.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(main_lane.left() + 4.0, main_lane.top() + 2.0),
            Align2::LEFT_TOP,
            "MAIN",
            FontId::proportional(9.0),
            TEXT_DIM,
        );
        painter.text(
            Pos2::new(over_lane.left() + 4.0, over_lane.top() + 2.0),
            Align2::LEFT_TOP,
            "OVERLAY",
            FontId::proportional(9.0),
            TEXT_DIM,
        );

        let step = tick_step(zoom);
        let mut t = 0.0;
        while x_of(t) < rect.right() {
            let x = x_of(t);
            painter.line_segment(
                [
                    Pos2::new(x, ruler.bottom() - 6.0),
                    Pos2::new(x, ruler.bottom()),
                ],
                Stroke::new(1.0, TEXT_DIM),
            );
            painter.text(
                Pos2::new(x + 3.0, ruler.top() + 4.0),
                Align2::LEFT_TOP,
                short_clock(t, step),
                FontId::proportional(11.0),
                TEXT_DIM,
            );
            t += step;
        }

        let press = ctx.input(|i| i.pointer.press_origin());
        let latest = ctx.input(|i| i.pointer.latest_pos());
        let moving = match self.gesture {
            Gesture::MoveMain { from, .. } => Some(from),
            _ => None,
        };
        let moving_overlay = match self.gesture {
            Gesture::MoveOverlay { index, .. } => Some(index),
            _ => None,
        };
        let drag_dx = match (&self.gesture, latest) {
            (Gesture::MoveMain { press_x, .. }, Some(p))
            | (Gesture::MoveOverlay { press_x, .. }, Some(p)) => p.x - press_x,
            _ => 0.0,
        };

        // "+" markers between main-track clips. Click one to choose a transition for that cut.
        let main_order = tl.main_indices();
        let plus_spots: Vec<(usize, Pos2, bool)> = items
            .iter()
            .filter(|it| !it.overlay && !it.audio_lane && main_order.first() != Some(&it.index))
            .map(|it| {
                (
                    it.index,
                    Pos2::new(it.rect.left(), main_lane.center().y),
                    tl.clips[it.index].transition_in.is_some(),
                )
            })
            .collect();
        let plus_at = |p: Pos2| {
            plus_spots
                .iter()
                .find(|(_, c, _)| c.distance(p) <= PLUS_RADIUS + 4.0)
                .map(|(i, _, _)| *i)
        };

        for it in &items {
            let mut r = it.rect;
            if moving == Some(it.index) || moving_overlay == Some(it.index) {
                r = r.translate(Vec2::new(drag_dx, 0.0));
            }
            let base = match &it.kind {
                ClipKind::Media if it.audio_lane => SOUND_COLOR,
                ClipKind::Media if it.overlay => OVERLAY_COLOR,
                ClipKind::Media => CLIP_COLORS[it.index % CLIP_COLORS.len()],
                ClipKind::Title { .. } => TITLE_COLOR,
                ClipKind::Solid { .. } => Color32::from_rgb(90, 90, 96),
            };
            painter.rect_filled(r, 3.0, base);
            if it.has_sound {
                if let Some(peaks) = self.peaks.get(&it.source) {
                    draw_waveform(
                        painter,
                        r.shrink2(Vec2::new(0.0, 4.0)),
                        peaks,
                        it.src_in * PEAKS_PER_SECOND,
                        PEAKS_PER_SECOND / zoom as f64,
                        SOUND_WAVE,
                    );
                }
            }
            painter.rect_filled(
                Rect::from_min_size(r.min, Vec2::new(r.width(), 20.0)),
                egui::CornerRadius {
                    nw: 3,
                    ne: 3,
                    sw: 0,
                    se: 0,
                },
                base.gamma_multiply(0.55),
            );
            if self.selected == Some(it.index) {
                painter.rect_stroke(r, 3.0, Stroke::new(2.0, TEXT), egui::StrokeKind::Inside);
            } else if it.missing {
                painter.rect_stroke(r, 3.0, Stroke::new(2.0, MISSING), egui::StrokeKind::Inside);
            }
            let max_chars = ((r.width() - 12.0) / 7.0).max(0.0) as usize;
            if max_chars >= 3 {
                let label = if it.missing {
                    format!(
                        "Missing: {}",
                        truncate(&it.label, max_chars.saturating_sub(9))
                    )
                } else {
                    truncate(&it.label, max_chars)
                };
                painter.text(
                    r.left_top() + Vec2::new(7.0, 3.0),
                    Align2::LEFT_TOP,
                    label,
                    FontId::proportional(12.0),
                    TEXT,
                );
                painter.text(
                    r.right_bottom() - Vec2::new(7.0, 5.0),
                    Align2::RIGHT_BOTTOM,
                    fmt_clock(it.duration),
                    FontId::proportional(11.0),
                    TEXT.gamma_multiply(0.85),
                );
            }
        }

        if let Some(sel) = self.selected {
            if let Some(it) = items.iter().find(|it| it.index == sel) {
                for x in [it.rect.left(), it.rect.right()] {
                    let grip = Rect::from_center_size(
                        Pos2::new(x, it.rect.center().y),
                        Vec2::new(4.0, (it.rect.height() * 0.5).min(30.0)),
                    );
                    painter.rect_filled(grip, 2.0, TEXT);
                }
            }
        }
        for &(_, c, has_transition) in &plus_spots {
            let fill = if has_transition { ACCENT } else { CARD_BG };
            painter.circle_filled(c, PLUS_RADIUS, fill);
            painter.circle_stroke(c, PLUS_RADIUS, Stroke::new(1.5, TEXT));
            let label = if has_transition { "T" } else { "+" };
            painter.text(
                c,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(14.0),
                TEXT,
            );
        }

        let px = x_of(self.playhead);
        painter.line_segment(
            [Pos2::new(px, ruler.top()), Pos2::new(px, rect.bottom())],
            Stroke::new(2.0, PLAYHEAD),
        );
        painter.rect_filled(
            Rect::from_center_size(Pos2::new(px, ruler.top() + 6.0), Vec2::splat(10.0)),
            2.0,
            PLAYHEAD,
        );
        let _ = total;

        let hit = |p: Pos2| items.iter().rev().find(|it| it.rect.contains(p));
        let lanes_contain =
            |p: Pos2| main_lane.contains(p) || over_lane.contains(p) || audio_lane.contains(p);

        if response.drag_started() {
            if let Some(p) = press {
                match (p.y < ruler.bottom(), hit(p)) {
                    (false, _) if plus_at(p).is_some() => {}
                    (false, Some(it)) if lanes_contain(p) => {
                        let index = it.index;
                        let clip = tl.clips[index].clone();
                        self.selected = Some(index);
                        let near_left = (p.x - it.rect.left()).abs() <= HANDLE_PX;
                        let near_right = (p.x - it.rect.right()).abs() <= HANDLE_PX;
                        if near_left || near_right {
                            let max_out = match self.durations.get(&clip.source) {
                                Some(d) if matches!(clip.kind, ClipKind::Media) => {
                                    d.max(clip.src_out)
                                }
                                _ => clip.src_out,
                            };
                            self.gesture = Gesture::Trim {
                                index,
                                left: near_left,
                                press_x: p.x,
                                orig_in: clip.src_in,
                                orig_out: clip.src_out,
                                max_out,
                                overlay: it.overlay,
                                orig_start: starts[index],
                                before: tl.clone(),
                            };
                        } else if it.overlay {
                            self.gesture = Gesture::MoveOverlay {
                                index,
                                press_x: p.x,
                                orig_start: starts[index],
                                before: tl.clone(),
                            };
                        } else {
                            self.gesture = Gesture::MoveMain {
                                from: index,
                                press_x: p.x,
                            };
                        }
                    }
                    _ => self.gesture = Gesture::Scrub,
                }
            }
        }

        match self.gesture.clone() {
            Gesture::Scrub => {
                if response.dragged() {
                    if let Some(p) = latest {
                        self.playhead = t_of(p.x).min(total);
                        self.playing = false;
                    }
                }
            }
            Gesture::Trim {
                index,
                left,
                press_x,
                orig_in,
                orig_out,
                max_out,
                overlay,
                orig_start,
                ..
            } => {
                if response.dragged() {
                    if let Some(p) = latest {
                        let dt = ((p.x - press_x) / zoom) as f64;
                        let mut length = None;
                        self.editor.edit_untracked(|tl| {
                            if let Some(clip) = tl.clips.get_mut(index) {
                                if left {
                                    // Overlay and sound clips keep their place on the timeline,
                                    // so when the left edge moves the start moves with the cut.
                                    let lowest = if overlay {
                                        (orig_in - orig_start).max(0.0)
                                    } else {
                                        0.0
                                    };
                                    let new_in =
                                        (orig_in + dt).clamp(lowest, orig_out - MIN_CLIP_SECONDS);
                                    clip.src_in = new_in;
                                    if overlay {
                                        clip.start = (orig_start + (new_in - orig_in)).max(0.0);
                                    }
                                } else {
                                    clip.src_out =
                                        (orig_out + dt).clamp(orig_in + MIN_CLIP_SECONDS, max_out);
                                }
                                length = Some(clip.duration());
                            }
                        });
                        if let Some(len) = length {
                            self.set_status(format!("Trimmed to {}", fmt_clock(len)));
                        }
                    }
                }
            }
            Gesture::MoveOverlay {
                index,
                press_x,
                orig_start,
                ..
            } => {
                if response.dragged() {
                    if let Some(p) = latest {
                        let start = (orig_start + ((p.x - press_x) / zoom) as f64).max(0.0);
                        self.editor.edit_untracked(|tl| {
                            if let Some(clip) = tl.clips.get_mut(index) {
                                clip.start = start;
                            }
                        });
                    }
                }
            }
            Gesture::MoveMain { .. } | Gesture::Idle => {}
        }

        if response.drag_stopped() {
            let finished = std::mem::replace(&mut self.gesture, Gesture::Idle);
            match finished {
                Gesture::Trim { before, .. } | Gesture::MoveOverlay { before, .. } => {
                    self.editor.commit_history(before);
                    self.set_status("Updated the clip.");
                }
                Gesture::MoveMain { from, .. } => {
                    if let Some(p) = latest {
                        let tp = t_of(p.x);
                        let others: Vec<usize> = tl
                            .main_indices()
                            .into_iter()
                            .filter(|&i| i != from)
                            .collect();
                        let target_pos = others
                            .iter()
                            .filter(|&&i| starts[i] + tl.clips[i].duration() / 2.0 < tp)
                            .count();
                        let to = if target_pos < others.len() {
                            let g = others[target_pos];
                            if g > from {
                                g - 1
                            } else {
                                g
                            }
                        } else {
                            tl.clips.len() - 1
                        };
                        if to != from && self.editor.move_clip(from, to).is_ok() {
                            self.selected = Some(to);
                            self.set_status("Moved the clip.");
                        }
                    }
                }
                _ => {}
            }
        } else if response.clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                if let Some(index) = plus_at(p) {
                    self.selected = Some(index);
                    self.left_tab = LeftTab::Transitions;
                    self.set_status("Pick a transition for this cut.");
                } else {
                    self.playing = false;
                    self.playhead = t_of(p.x).min(total);
                    if p.y >= ruler.bottom() {
                        self.selected = hit(p).map(|it| it.index);
                    }
                }
            }
        }

        if response.hovered() {
            if let Some(p) = latest {
                if plus_at(p).is_some() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
        }
        if response.hovered() {
            if let (Some(p), Some(i)) = (latest, self.selected) {
                if let Some(it) = items.iter().find(|it| it.index == i) {
                    if lanes_contain(p)
                        && plus_at(p).is_none()
                        && ((p.x - it.rect.left()).abs() <= HANDLE_PX
                            || (p.x - it.rect.right()).abs() <= HANDLE_PX)
                    {
                        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                }
            }
        }
    }
}

impl eframe::App for ClipwrightApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_input(&ctx);
        self.tick_playback(&ctx);
        self.tick_audio(&ctx);
        self.poll_export(&ctx);
        self.clamp_state();

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("timeline")
            .default_size(300.0)
            .resizable(true)
            .show(ui, |ui| self.timeline_panel(ui));
        egui::Panel::left("bin")
            .default_size(240.0)
            .resizable(true)
            .show(ui, |ui| self.left_panel(ui));
        egui::Panel::right("inspector")
            .default_size(300.0)
            .resizable(true)
            .show(ui, |ui| self.inspector(ui));
        egui::CentralPanel::default().show(ui, |ui| self.preview_panel(&ctx, ui));
    }
}

/// Draws a waveform inside `rect`. Column `x` shows the peaks starting at
/// `first + (x - rect.left()) * peaks_per_px`.
fn draw_waveform(
    painter: &egui::Painter,
    rect: Rect,
    peaks: &[f32],
    first: f64,
    peaks_per_px: f64,
    color: Color32,
) {
    if peaks.is_empty() || rect.width() < 1.0 {
        return;
    }
    let mid = rect.center().y;
    let half = (rect.height() / 2.0 - 2.0).max(1.0);
    let mut x = rect.left();
    while x < rect.right() {
        let from = first + (x - rect.left()) as f64 * peaks_per_px;
        if from >= peaks.len() as f64 {
            break;
        }
        let lo = from.max(0.0) as usize;
        let hi = ((first + (x + 1.0 - rect.left()) as f64 * peaks_per_px) as usize)
            .clamp(lo + 1, peaks.len());
        let loud = peaks[lo..hi].iter().copied().fold(0.0_f32, f32::max);
        let h = (loud * half).max(0.5);
        painter.line_segment(
            [Pos2::new(x, mid - h), Pos2::new(x, mid + h)],
            Stroke::new(1.0, color),
        );
        x += 1.0;
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 1 {
        return String::new();
    }
    let kept: String = text.chars().take(max_chars - 1).collect();
    format!("{kept}…")
}

fn resolution_label(info: &MediaInfo) -> String {
    if info.width == 0 {
        return String::new();
    }
    format!("{}x{}", info.width, info.height)
}

/// Shows a duration as m:ss.s.
fn fmt_clock(seconds: f64) -> String {
    let total = seconds.max(0.0);
    let minutes = (total / 60.0).floor() as u64;
    let secs = total - minutes as f64 * 60.0;
    format!("{minutes}:{secs:04.1}")
}

fn short_clock(t: f64, step: f64) -> String {
    let minutes = (t / 60.0).floor() as u64;
    if step < 1.0 {
        let secs = t - minutes as f64 * 60.0;
        format!("{minutes}:{secs:04.1}")
    } else {
        let secs = (t.round() as u64) % 60;
        format!("{minutes}:{secs:02}")
    }
}

fn timecode(t: f64, fps: u32) -> String {
    let fps = fps.max(1) as u64;
    let frames = (t.max(0.0) * fps as f64).round() as u64;
    let secs = frames / fps;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60,
        frames % fps
    )
}

fn tick_step(zoom: f32) -> f64 {
    for step in [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0] {
        if step as f32 * zoom >= 70.0 {
            return step;
        }
    }
    120.0
}

fn last_lines(bytes: &[u8], count: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(count);
    let joined = lines[start..].join(" ");
    if joined.is_empty() {
        "ffmpeg exited with an error".into()
    } else {
        joined
    }
}
