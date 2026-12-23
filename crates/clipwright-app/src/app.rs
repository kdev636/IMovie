//! The Clipwright window: media bin, preview, timeline and export.

use clipwright_core::{plan_export, Editor, Project, Timeline, MIN_CLIP_SECONDS};
use clipwright_media::{probe, FrameDecoder, MediaInfo};
use eframe::egui::{
    self, Align2, Color32, FontId, Key, KeyboardShortcut, Modifiers, Pos2, Rect, Sense, Stroke,
    Vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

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
const CLIP_COLORS: [Color32; 6] = [
    Color32::from_rgb(104, 62, 118),
    Color32::from_rgb(62, 92, 128),
    Color32::from_rgb(132, 76, 60),
    Color32::from_rgb(64, 110, 90),
    Color32::from_rgb(120, 100, 52),
    Color32::from_rgb(82, 68, 130),
];
const THUMB_W: u32 = 188;
const THUMB_H: u32 = 106;

const RULER_H: f32 = 24.0;
const PAD: f32 = 12.0;
const HANDLE_PX: f32 = 7.0;
const MIN_ZOOM: f32 = 10.0;
const MAX_ZOOM: f32 = 240.0;
const PREVIEW_MAX: (f64, f64) = (960.0, 540.0);

const RESOLUTIONS: [(&str, u32, u32); 2] = [("720p", 1280, 720), ("1080p", 1920, 1080)];
const FRAME_RATES: [u32; 4] = [24, 25, 30, 60];

/// Sets the look used across the app: dark panels with a teal accent.
pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = PANEL_BG;
    visuals.window_fill = PANEL_BG;
    visuals.extreme_bg_color = CANVAS_BG;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.5);
    visuals.hyperlink_color = ACCENT;
    ctx.set_visuals(visuals);
}

/// A user action, produced from keyboard shortcuts or buttons and applied in one place.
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
    Move {
        from: usize,
        press_x: f32,
    },
    Trim {
        index: usize,
        left: bool,
        press_x: f32,
        orig_in: f64,
        orig_out: f64,
        max_out: f64,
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

/// Clip data copied out of the timeline so drawing does not hold a borrow of the editor.
struct ClipView {
    start: f64,
    duration: f64,
    label: String,
    missing: bool,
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
    decoders: HashMap<PathBuf, FrameDecoder>,
    preview: Option<egui::TextureHandle>,
    preview_key: Option<(PathBuf, i64, u32, u32)>,
    export: Option<ExportJob>,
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
            decoders: HashMap::new(),
            preview: None,
            preview_key: None,
            export: None,
            status: "Import video files, or drop them here. Click a file in the bin to add it to the timeline."
                .into(),
        }
    }

    /// Imports the given files and appends each one to the timeline.
    pub fn open_on_start(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.import_paths(paths);
        for index in 0..self.bin.len() {
            self.add_bin_item_to_timeline(index);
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

    // ----- media -------------------------------------------------------------

    fn import_paths(&mut self, paths: Vec<PathBuf>) {
        let mut added = 0;
        let mut rejected = Vec::new();
        for path in paths {
            match probe(&path) {
                Ok(info) if info.has_video && info.duration > 0.0 => {
                    self.durations.insert(path.clone(), info.duration);
                    self.bin.push(BinItem {
                        path,
                        info,
                        thumb: None,
                        thumb_tried: false,
                    });
                    added += 1;
                }
                Ok(_) => rejected.push(file_name(&path)),
                Err(_) => rejected.push(file_name(&path)),
            }
        }
        let message = match (added, rejected.is_empty()) {
            (n, true) => {
                format!("Imported {n} file(s). Click one in the bin to add it to the timeline.")
            }
            (0, false) => format!(
                "Could not import: {}. Files need a video stream.",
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
                "Video",
                &[
                    "mp4", "mov", "mkv", "webm", "avi", "m4v", "mpg", "mpeg", "ts", "mts", "3gp",
                ],
            )
            .pick_files()
        {
            self.import_paths(paths);
        }
    }

    fn add_bin_item_to_timeline(&mut self, bin_index: usize) {
        let Some(item) = self.bin.get(bin_index) else {
            return;
        };
        let (path, duration, has_audio) =
            (item.path.clone(), item.info.duration, item.info.has_audio);
        let name = file_name(&path);
        let index = self.editor.append_source(path, duration, has_audio);
        self.selected = Some(index);
        self.set_status(format!("Added {name} to the timeline."));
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
        if self.editor.timeline().clips.is_empty() {
            self.set_status("Nothing to export yet. Add a clip to the timeline first.");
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
        let mut project = self.project.clone();
        project.timeline = self.editor.timeline().clone();
        let args = match plan_export(&project, output.clone()) {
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

    // ----- playback and preview ---------------------------------------------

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

    /// Decodes the frame under the playhead into the preview texture, skipping work when the frame is unchanged.
    fn refresh_preview(&mut self, ctx: &egui::Context) {
        let Some((index, src_t)) = self.editor.timeline().locate(self.playhead) else {
            self.preview = None;
            self.preview_key = None;
            return;
        };
        let path = self.editor.timeline().clips[index].source.clone();
        let fps = self.project.fps.max(1) as f64;
        let (dw, dh) = self.preview_size();
        let key = (path.clone(), (src_t * fps).round() as i64, dw, dh);
        if self.preview_key.as_ref() == Some(&key) {
            return;
        }

        if !self.decoders.contains_key(&path) {
            match FrameDecoder::open(&path) {
                Ok(decoder) => {
                    self.decoders.insert(path.clone(), decoder);
                }
                Err(e) => {
                    self.set_status(format!("Cannot preview {}: {e}", file_name(&path)));
                    self.preview_key = None;
                    return;
                }
            }
        }
        let Some(decoder) = self.decoders.get_mut(&path) else {
            return;
        };
        match decoder.frame_at(src_t, dw, dh) {
            Ok(rgba) => {
                let image =
                    egui::ColorImage::from_rgba_unmultiplied([dw as usize, dh as usize], &rgba);
                match &mut self.preview {
                    Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                    None => {
                        self.preview =
                            Some(ctx.load_texture("preview", image, egui::TextureOptions::LINEAR));
                    }
                }
                self.preview_key = Some(key);
            }
            Err(e) => {
                self.set_status(format!(
                    "Could not decode a frame from {}: {e}",
                    file_name(&path)
                ));
                self.preview_key = None;
            }
        }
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
                    self.set_status("Split the clip at the playhead.");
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
                let step = if frames.abs() > 1 {
                    frames as f64 / fps
                } else {
                    frames as f64 / fps
                };
                self.playhead += step;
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

    /// Trims the selected clip's start or end to the playhead, when the playhead is inside it.
    fn trim_selected(&mut self, from_start: bool) {
        let Some(index) = self.selected else {
            self.set_status("Select a clip first, then move the playhead inside it.");
            return;
        };
        let timeline = self.editor.timeline();
        let clip = timeline.clips[index].clone();
        let clip_start = timeline.start_of(index);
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

    /// Reads keyboard shortcuts and returns the commands they request.
    fn read_shortcuts(&mut self, ctx: &egui::Context) -> Vec<Cmd> {
        let typing = ctx.egui_wants_keyboard_input();
        let mut cmds = Vec::new();
        ctx.input_mut(|i| {
            let shortcut = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
            if i.consume_shortcut(&shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) {
                cmds.push(Cmd::Redo);
            } else if i.consume_shortcut(&shortcut(Modifiers::COMMAND, Key::Z)) {
                cmds.push(Cmd::Undo);
            }
            if i.consume_shortcut(&shortcut(Modifiers::COMMAND, Key::Y)) {
                cmds.push(Cmd::Redo);
            }
            if i.consume_shortcut(&shortcut(Modifiers::COMMAND, Key::S)) {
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
            let step_secs = if i.modifiers.shift { 1 } else { 0 };
            if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                cmds.push(Cmd::Step(if step_secs == 1 { 30 } else { 1 }));
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                cmds.push(Cmd::Step(if step_secs == 1 { -30 } else { -1 }));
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

    // ----- layout ------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Clipwright")
                    .strong()
                    .color(ACCENT)
                    .size(16.0),
            );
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
            ui.separator();
            if ui.button("Import").clicked() {
                self.import_dialog();
            }
            let can_export = self.export.is_none() && !self.editor.timeline().clips.is_empty();
            if ui
                .add_enabled(can_export, egui::Button::new("Export MP4"))
                .clicked()
            {
                self.start_export();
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
            if ui.button("Split").on_hover_text("S").clicked() {
                self.apply(Cmd::Split);
            }
            if ui.button("Delete").on_hover_text("Delete").clicked() {
                self.apply(Cmd::DeleteSelected);
            }
            ui.separator();
            let (res_label, _, _) = RESOLUTIONS
                .iter()
                .find(|(_, w, h)| *w == self.project.width && *h == self.project.height)
                .copied()
                .unwrap_or(RESOLUTIONS[1]);
            egui::ComboBox::from_id_salt("resolution")
                .selected_text(res_label)
                .show_ui(ui, |ui| {
                    for (label, w, h) in RESOLUTIONS {
                        if ui
                            .selectable_label(self.project.width == w, label)
                            .clicked()
                        {
                            self.project.width = w;
                            self.project.height = h;
                            self.preview_key = None;
                        }
                    }
                });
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
        });
        ui.horizontal(|ui| {
            ui.label("Project");
            ui.add(egui::TextEdit::singleline(&mut self.project.name).desired_width(200.0));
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

    /// Decodes one thumbnail per bin item, once, from a frame a quarter of the way in.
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
            egui::RichText::new("Click a card to add it to the timeline")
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
        let mut add: Option<usize> = None;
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
                    }
                }
                let tx = thumb.right() + 10.0;
                painter.text(
                    Pos2::new(tx, rect.top() + 12.0),
                    Align2::LEFT_TOP,
                    truncate(&file_name(&item.path), 22),
                    FontId::proportional(13.0),
                    TEXT,
                );
                painter.text(
                    Pos2::new(tx, rect.top() + 34.0),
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
                    add = Some(i);
                }
                ui.add_space(4.0);
            }
        });
        if let Some(i) = add {
            self.add_bin_item_to_timeline(i);
        }
    }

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
                        "No preview"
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
        });

        ui.horizontal(|ui| {
            let playing_label = if self.playing { "Pause" } else { "Play" };
            if ui.button(playing_label).on_hover_text("Space").clicked() {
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
            ui.label("Zoom");
            ui.add(egui::Slider::new(&mut self.zoom, MIN_ZOOM..=MAX_ZOOM).show_value(false));
            ui.separator();
            let tl = self.editor.timeline();
            ui.label(format!(
                "{} clip(s), {}",
                tl.clips.len(),
                fmt_clock(tl.total_duration())
            ));
            ui.separator();
            ui.label(
                egui::RichText::new(
                    "Drag a clip to reorder. Drag its edges to trim. S splits at the playhead.",
                )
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
                let height = ui.available_height().max(140.0);
                let (response, painter) =
                    ui.allocate_painter(Vec2::new(width, height), Sense::click_and_drag());
                self.draw_timeline(ui.ctx(), &response, &painter);
            });
    }

    fn clip_views(&self) -> Vec<ClipView> {
        let mut start = 0.0;
        self.editor
            .timeline()
            .clips
            .iter()
            .map(|c| {
                let view = ClipView {
                    start,
                    duration: c.duration(),
                    label: file_name(&c.source),
                    missing: !c.source.exists(),
                };
                start += c.duration();
                view
            })
            .collect()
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
        let tracks = Rect::from_min_max(Pos2::new(rect.left(), rect.top() + RULER_H), rect.max);
        let total = self.total();
        let views = self.clip_views();

        painter.rect_filled(rect, 0.0, CANVAS_BG);
        painter.rect_filled(ruler, 0.0, RULER_BG);

        // Ruler ticks.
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

        // Clip rectangles.
        let spans: Vec<(usize, f32, f32)> = views
            .iter()
            .enumerate()
            .map(|(i, v)| (i, x_of(v.start), x_of(v.start + v.duration)))
            .collect();
        let press = ctx.input(|i| i.pointer.press_origin());
        let latest = ctx.input(|i| i.pointer.latest_pos());
        let moving_from = match self.gesture {
            Gesture::Move { from, .. } => Some(from),
            _ => None,
        };
        let move_dx = match (&self.gesture, latest) {
            (Gesture::Move { press_x, .. }, Some(p)) => p.x - press_x,
            _ => 0.0,
        };
        for (i, view) in views.iter().enumerate() {
            let (_, xa, xb) = spans[i];
            let mut clip_rect = Rect::from_min_max(
                Pos2::new(xa + 1.0, tracks.top() + 10.0),
                Pos2::new(xb - 1.0, tracks.bottom() - 10.0),
            );
            if moving_from == Some(i) {
                clip_rect = clip_rect.translate(Vec2::new(move_dx, 0.0));
            }
            let color = CLIP_COLORS[i % CLIP_COLORS.len()];
            painter.rect_filled(clip_rect, 3.0, color);
            let band = Rect::from_min_size(clip_rect.min, Vec2::new(clip_rect.width(), 20.0));
            painter.rect_filled(
                band,
                egui::CornerRadius {
                    nw: 3,
                    ne: 3,
                    sw: 0,
                    se: 0,
                },
                color.gamma_multiply(0.55),
            );
            let stroke = if self.selected == Some(i) {
                Stroke::new(2.0, TEXT)
            } else if view.missing {
                Stroke::new(2.0, MISSING)
            } else {
                Stroke::NONE
            };
            if stroke != Stroke::NONE {
                painter.rect_stroke(clip_rect, 3.0, stroke, egui::StrokeKind::Inside);
            }
            let max_chars = ((clip_rect.width() - 12.0) / 7.0).max(0.0) as usize;
            let label = if view.missing {
                format!(
                    "Missing: {}",
                    truncate(&view.label, max_chars.saturating_sub(9))
                )
            } else {
                truncate(&view.label, max_chars)
            };
            if max_chars >= 3 {
                painter.text(
                    clip_rect.left_top() + Vec2::new(7.0, 3.0),
                    Align2::LEFT_TOP,
                    label,
                    FontId::proportional(12.0),
                    TEXT,
                );
                painter.text(
                    clip_rect.right_bottom() - Vec2::new(7.0, 5.0),
                    Align2::RIGHT_BOTTOM,
                    fmt_clock(view.duration),
                    FontId::proportional(11.0),
                    TEXT.gamma_multiply(0.85),
                );
            }
        }

        // Playhead.
        let px = x_of(self.playhead);
        painter.line_segment(
            [Pos2::new(px, ruler.top()), Pos2::new(px, tracks.bottom())],
            Stroke::new(2.0, PLAYHEAD),
        );
        painter.rect_filled(
            Rect::from_center_size(Pos2::new(px, ruler.top() + 6.0), Vec2::splat(10.0)),
            2.0,
            PLAYHEAD,
        );

        // Gestures.
        let hit = |x: f32| spans.iter().find(|(_, a, b)| x >= *a && x < *b).copied();

        if response.drag_started() {
            if let Some(p) = press {
                if p.y < ruler.bottom() {
                    self.gesture = Gesture::Scrub;
                } else if let Some((index, xa, xb)) = hit(p.x) {
                    let clip = self.editor.timeline().clips[index].clone();
                    let selected = self.selected == Some(index);
                    let max_out = self
                        .durations
                        .get(&clip.source)
                        .copied()
                        .unwrap_or(clip.src_out)
                        .max(clip.src_out);
                    self.gesture = if selected && (p.x - xa).abs() <= HANDLE_PX {
                        Gesture::Trim {
                            index,
                            left: true,
                            press_x: p.x,
                            orig_in: clip.src_in,
                            orig_out: clip.src_out,
                            max_out,
                            before: self.editor.timeline().clone(),
                        }
                    } else if selected && (p.x - xb).abs() <= HANDLE_PX {
                        Gesture::Trim {
                            index,
                            left: false,
                            press_x: p.x,
                            orig_in: clip.src_in,
                            orig_out: clip.src_out,
                            max_out,
                            before: self.editor.timeline().clone(),
                        }
                    } else {
                        Gesture::Move {
                            from: index,
                            press_x: p.x,
                        }
                    };
                    self.selected = Some(index);
                } else {
                    self.gesture = Gesture::Scrub;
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
                ..
            } => {
                if response.dragged() {
                    if let Some(p) = latest {
                        let dt = ((p.x - press_x) / zoom) as f64;
                        self.editor.edit_untracked(|tl| {
                            if let Some(clip) = tl.clips.get_mut(index) {
                                if left {
                                    clip.src_in =
                                        (orig_in + dt).clamp(0.0, orig_out - MIN_CLIP_SECONDS);
                                } else {
                                    clip.src_out =
                                        (orig_out + dt).clamp(orig_in + MIN_CLIP_SECONDS, max_out);
                                }
                            }
                        });
                    }
                }
            }
            Gesture::Move { .. } | Gesture::Idle => {}
        }

        if response.drag_stopped() {
            let finished = std::mem::replace(&mut self.gesture, Gesture::Idle);
            match finished {
                Gesture::Trim { before, .. } => {
                    self.editor.commit_history(before);
                    self.set_status("Trimmed the clip.");
                }
                Gesture::Move { from, .. } => {
                    if let Some(p) = latest {
                        let tp = t_of(p.x);
                        let target = views
                            .iter()
                            .enumerate()
                            .filter(|(i, _)| *i != from)
                            .filter(|(_, v)| v.start + v.duration / 2.0 < tp)
                            .count();
                        if target != from && self.editor.move_clip(from, target).is_ok() {
                            self.selected = Some(target);
                            self.set_status("Moved the clip.");
                        }
                    }
                }
                _ => {}
            }
        } else if response.clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                if p.y < ruler.bottom() {
                    self.playhead = t_of(p.x).min(total);
                } else {
                    self.selected = hit(p.x).map(|(i, _, _)| i);
                    self.playhead = t_of(p.x).min(total);
                }
                self.playing = false;
            }
        }

        if response.hovered() {
            if let Some(p) = latest {
                if p.y >= ruler.bottom() {
                    if let Some(i) = self.selected {
                        if let Some((_, xa, xb)) = spans.get(i).copied() {
                            if (p.x - xa).abs() <= HANDLE_PX || (p.x - xb).abs() <= HANDLE_PX {
                                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                            }
                        }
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
        self.poll_export(&ctx);
        self.clamp_state();

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("timeline")
            .default_size(250.0)
            .resizable(true)
            .show(ui, |ui| self.timeline_panel(ui));
        egui::Panel::left("bin")
            .default_size(240.0)
            .resizable(true)
            .show(ui, |ui| self.media_bin(ui));
        egui::CentralPanel::default().show(ui, |ui| self.preview_panel(&ctx, ui));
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

/// Shows a duration as m:ss.
fn fmt_clock(seconds: f64) -> String {
    let total = seconds.max(0.0);
    let minutes = (total / 60.0).floor() as u64;
    let secs = total - minutes as f64 * 60.0;
    format!("{minutes}:{secs:04.1}")
}

/// Ruler label: whole seconds, with decimals when ticks are finer than a second.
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

/// Timecode as hh:mm:ss:ff, using the project frame rate for the frame count.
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

/// Picks a ruler tick spacing that keeps labels at least ~70 px apart.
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
