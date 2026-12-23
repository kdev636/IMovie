//! The timeline: clips on a main track plus overlay tracks.
//!
//! Track 0 is the main track. Its clips play back to back, and a clip with a
//! transition overlaps the clip before it by the transition's length. Overlay
//! tracks (1 and up) place each clip at an explicit `start`. The audio lane
//! ([`AUDIO_TRACK`]) holds sound-only clips placed the same way.

use crate::effects::{Effect, Transition};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Shortest clip (in seconds) the editor will produce.
pub const MIN_CLIP_SECONDS: f64 = 0.04;

/// Track number of the audio lane. Clips here play sound only: they are placed
/// at `start` like overlay clips, but are never drawn as pictures.
pub const AUDIO_TRACK: u32 = u32::MAX;

/// What a clip shows. Media clips read a file. Title and solid clips are generated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClipKind {
    #[default]
    Media,
    Title {
        text: String,
        font_size: u32,
        color: String,
    },
    Solid {
        color: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    /// Source file for media clips. Empty for generated clips.
    pub source: PathBuf,
    /// Start of the used part of the source, in seconds.
    pub src_in: f64,
    /// End of the used part of the source (exclusive). For generated clips
    /// this is the clip length, since `src_in` is 0.
    pub src_out: f64,
    /// Whether the source has an audio stream.
    #[serde(default = "default_true")]
    pub has_audio: bool,
    #[serde(default)]
    pub kind: ClipKind,
    /// 0 is the main track. 1 and up are overlay tracks.
    #[serde(default)]
    pub track: u32,
    /// Timeline start, used only on overlay tracks.
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// Transition from the previous main-track clip into this one.
    #[serde(default)]
    pub transition_in: Option<Transition>,
    /// Clip gain in dB. Keyframeable.
    #[serde(default)]
    pub volume: crate::effects::Param,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
}

fn default_true() -> bool {
    true
}

impl Clip {
    /// True for clips on the audio lane under the video.
    pub fn is_audio_lane(&self) -> bool {
        self.track == AUDIO_TRACK
    }

    pub fn duration(&self) -> f64 {
        self.src_out - self.src_in
    }

    /// Short human name for the clip.
    pub fn label(&self) -> String {
        match &self.kind {
            ClipKind::Media => self
                .source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ClipKind::Title { text, .. } => format!("Title: {text}"),
            ClipKind::Solid { .. } => "Solid colour".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub clips: Vec<Clip>,
    #[serde(default = "first_id")]
    pub next_id: u64,
}

fn first_id() -> u64 {
    1
}

impl Default for Timeline {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum EditError {
    #[error("no clip at index {0}")]
    NoSuchClip(usize),
    #[error("no clip under the playhead")]
    NothingAtPlayhead,
    #[error("clip would be shorter than {MIN_CLIP_SECONDS}s")]
    TooShort,
    #[error("trim range is outside the source clip")]
    OutOfRange,
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    #[error("unknown effect '{0}'")]
    UnknownEffect(String),
    #[error("no effect at position {0}")]
    NoSuchEffect(usize),
    #[error("unknown transition '{0}'")]
    UnknownTransition(String),
    #[error("transitions apply only to main-track clips after the first")]
    BadTransitionTarget,
    #[error("transition is longer than the clips it joins")]
    TransitionTooLong,
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            clips: Vec::new(),
            next_id: 1,
        }
    }

    pub(crate) fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Indices of main-track clips, in playback order.
    pub fn main_indices(&self) -> Vec<usize> {
        self.clips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.track == 0)
            .map(|(i, _)| i)
            .collect()
    }

    /// Start time on the timeline of every clip, indexed like `clips`.
    pub fn starts(&self) -> Vec<f64> {
        let mut starts = vec![0.0; self.clips.len()];
        let mut cursor = 0.0_f64;
        let mut prev_end: Option<f64> = None;
        for (i, clip) in self.clips.iter().enumerate() {
            if clip.track == 0 {
                let overlap = clip
                    .transition_in
                    .as_ref()
                    .map(|t| t.duration)
                    .unwrap_or(0.0);
                let start = match prev_end {
                    Some(end) => (end - overlap).max(0.0),
                    None => 0.0,
                };
                starts[i] = start;
                cursor = start + clip.duration();
                prev_end = Some(cursor);
            } else {
                starts[i] = clip.start;
            }
        }
        let _ = cursor;
        starts
    }

    pub fn start_of(&self, index: usize) -> f64 {
        self.starts().get(index).copied().unwrap_or(0.0)
    }

    /// End time of the whole timeline, including overlay clips.
    pub fn total_duration(&self) -> f64 {
        let starts = self.starts();
        self.clips
            .iter()
            .zip(starts)
            .map(|(c, s)| s + c.duration())
            .fold(0.0, f64::max)
    }

    /// Main-track clip under timeline time `t`, and the source time shown there.
    /// Times past the end map to the last main-track clip's final frame.
    pub fn locate(&self, t: f64) -> Option<(usize, f64)> {
        let main = self.main_indices();
        let starts = self.starts();
        let last = *main.last()?;
        for &i in &main {
            let clip = &self.clips[i];
            let end = starts[i] + clip.duration();
            if t >= starts[i] && t < end {
                return Some((i, clip.src_in + (t - starts[i]).max(0.0)));
            }
        }
        let clip = &self.clips[last];
        if t < starts[last] {
            return Some((last, clip.src_in));
        }
        Some((last, clip.src_out))
    }

    /// Appends a whole source file to the main track and returns its index.
    pub fn append_source(&mut self, source: PathBuf, duration: f64, has_audio: bool) -> usize {
        let id = self.allocate_id();
        self.clips.push(Clip {
            id,
            source,
            src_in: 0.0,
            src_out: duration,
            has_audio,
            kind: ClipKind::Media,
            track: 0,
            start: 0.0,
            effects: Vec::new(),
            transition_in: None,
            volume: Default::default(),
            fade_in: 0.0,
            fade_out: 0.0,
        });
        self.clips.len() - 1
    }

    /// Adds a clip on an overlay track at a given timeline time.
    pub fn add_overlay(
        &mut self,
        track: u32,
        start: f64,
        kind: ClipKind,
        source: PathBuf,
        duration: f64,
        has_audio: bool,
    ) -> usize {
        let id = self.allocate_id();
        self.clips.push(Clip {
            id,
            source,
            src_in: 0.0,
            src_out: duration,
            has_audio,
            kind,
            track: track.max(1),
            start: start.max(0.0),
            effects: Vec::new(),
            transition_in: None,
            volume: Default::default(),
            fade_in: 0.0,
            fade_out: 0.0,
        });
        self.clips.len() - 1
    }

    /// Adds a generated clip (title or solid colour) to the end of the main track.
    pub fn append_generated(&mut self, kind: ClipKind, duration: f64) -> usize {
        let id = self.allocate_id();
        self.clips.push(Clip {
            id,
            source: PathBuf::new(),
            src_in: 0.0,
            src_out: duration,
            has_audio: false,
            kind,
            track: 0,
            start: 0.0,
            effects: Vec::new(),
            transition_in: None,
            volume: Default::default(),
            fade_in: 0.0,
            fade_out: 0.0,
        });
        self.clips.len() - 1
    }
}
