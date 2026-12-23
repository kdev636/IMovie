//! The timeline: an ordered list of clips laid end to end.
//!
//! Each clip references a slice of a source file (`src_in..src_out`). Clips
//! play back-to-back, so a clip's position on the timeline is the sum of the
//! durations of the clips before it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Shortest clip (in seconds) the editor will produce. Keeps trims and splits
/// from creating zero-length or sub-frame slivers.
pub const MIN_CLIP_SECONDS: f64 = 0.04;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    pub source: PathBuf,
    /// Start of the used part of the source, in seconds.
    pub src_in: f64,
    /// End of the used part of the source, in seconds (exclusive).
    pub src_out: f64,
    /// Whether the source has an audio stream. Export substitutes silence
    /// when it does not.
    #[serde(default = "default_true")]
    pub has_audio: bool,
}

fn default_true() -> bool {
    true
}

impl Clip {
    pub fn duration(&self) -> f64 {
        self.src_out - self.src_in
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub clips: Vec<Clip>,
    #[serde(default = "first_id")]
    pub next_id: u64,
}

fn first_id() -> u64 {
    1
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
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            clips: Vec::new(),
            next_id: 1,
        }
    }

    pub fn total_duration(&self) -> f64 {
        self.clips.iter().map(Clip::duration).sum()
    }

    /// Start time on the timeline of the clip at `index`.
    pub fn start_of(&self, index: usize) -> f64 {
        self.clips.iter().take(index).map(Clip::duration).sum()
    }

    /// The clip under timeline time `t` and the offset into that clip's
    /// source where `t` falls. Times at or past the end map to the last clip's
    /// final frame.
    pub fn locate(&self, t: f64) -> Option<(usize, f64)> {
        if self.clips.is_empty() {
            return None;
        }
        let mut start = 0.0;
        for (i, clip) in self.clips.iter().enumerate() {
            let end = start + clip.duration();
            if t < end {
                return Some((i, clip.src_in + (t - start).max(0.0)));
            }
            start = end;
        }
        let last = self.clips.last()?;
        Some((self.clips.len() - 1, last.src_out))
    }

    /// Appends a whole source file as a clip and returns its index.
    pub fn append_source(&mut self, source: PathBuf, duration: f64, has_audio: bool) -> usize {
        let id = self.allocate_id();
        self.clips.push(Clip {
            id,
            source,
            src_in: 0.0,
            src_out: duration,
            has_audio,
        });
        self.clips.len() - 1
    }

    pub(crate) fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}
