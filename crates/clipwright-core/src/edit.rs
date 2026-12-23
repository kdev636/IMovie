//! Editing operations with undo and redo.
//!
//! Every mutating operation snapshots the timeline first. The timeline is a
//! small list of clips, so snapshots are cheap and keep undo logic obviously
//! correct.

use crate::timeline::{Clip, EditError, Timeline, MIN_CLIP_SECONDS};
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct Editor {
    timeline: Timeline,
    undo: Vec<Timeline>,
    redo: Vec<Timeline>,
}

impl Editor {
    pub fn new(timeline: Timeline) -> Self {
        Self {
            timeline,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Replaces the timeline without recording undo history. Used when a
    /// project is loaded.
    pub fn reset(&mut self, timeline: Timeline) {
        self.timeline = timeline;
        self.undo.clear();
        self.redo.clear();
    }

    fn checkpoint(&mut self) {
        self.undo.push(self.timeline.clone());
        self.redo.clear();
    }

    pub fn append_source(&mut self, source: PathBuf, duration: f64, has_audio: bool) -> usize {
        self.checkpoint();
        self.timeline.append_source(source, duration, has_audio)
    }

    /// Splits the clip under timeline time `t` into two clips at that point.
    /// Returns the index of the clip that starts at `t`.
    pub fn split_at(&mut self, t: f64) -> Result<usize, EditError> {
        let (index, src_t) = self
            .timeline
            .locate(t)
            .ok_or(EditError::NothingAtPlayhead)?;
        let clip = self.timeline.clips[index].clone();
        let left_len = src_t - clip.src_in;
        let right_len = clip.src_out - src_t;
        if left_len < MIN_CLIP_SECONDS || right_len < MIN_CLIP_SECONDS {
            return Err(EditError::TooShort);
        }
        self.checkpoint();
        let right_id = self.timeline.allocate_id();
        let left = Clip {
            src_out: src_t,
            ..clip.clone()
        };
        let right = Clip {
            id: right_id,
            src_in: src_t,
            ..clip
        };
        self.timeline.clips[index] = left;
        self.timeline.clips.insert(index + 1, right);
        Ok(index + 1)
    }

    /// Sets the used source range of the clip at `index`.
    pub fn set_range(&mut self, index: usize, src_in: f64, src_out: f64) -> Result<(), EditError> {
        if index >= self.timeline.clips.len() {
            return Err(EditError::NoSuchClip(index));
        }
        if src_in < 0.0 || src_out < src_in {
            return Err(EditError::OutOfRange);
        }
        if src_out - src_in < MIN_CLIP_SECONDS {
            return Err(EditError::TooShort);
        }
        self.checkpoint();
        let clip = &mut self.timeline.clips[index];
        clip.src_in = src_in;
        clip.src_out = src_out;
        Ok(())
    }

    /// Removes the clip at `index`.
    pub fn delete(&mut self, index: usize) -> Result<Clip, EditError> {
        if index >= self.timeline.clips.len() {
            return Err(EditError::NoSuchClip(index));
        }
        self.checkpoint();
        Ok(self.timeline.clips.remove(index))
    }

    /// Moves the clip at `from` so it ends up at index `to`.
    pub fn move_clip(&mut self, from: usize, to: usize) -> Result<(), EditError> {
        let len = self.timeline.clips.len();
        if from >= len {
            return Err(EditError::NoSuchClip(from));
        }
        if to >= len {
            return Err(EditError::NoSuchClip(to));
        }
        if from == to {
            return Ok(());
        }
        self.checkpoint();
        let clip = self.timeline.clips.remove(from);
        self.timeline.clips.insert(to, clip);
        Ok(())
    }

    /// Runs `f` on the timeline without recording undo history. Used for live
    /// feedback while a drag is in progress. When the drag ends, call
    /// `commit_history` with the snapshot taken before the drag began.
    pub fn edit_untracked<R>(&mut self, f: impl FnOnce(&mut Timeline) -> R) -> R {
        f(&mut self.timeline)
    }

    /// Records `before` as a single undo step if the timeline now differs from it.
    pub fn commit_history(&mut self, before: Timeline) {
        if before != self.timeline {
            self.undo.push(before);
            self.redo.clear();
        }
    }

    pub fn undo(&mut self) -> Result<(), EditError> {
        let previous = self.undo.pop().ok_or(EditError::NothingToUndo)?;
        let current = std::mem::replace(&mut self.timeline, previous);
        self.redo.push(current);
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), EditError> {
        let next = self.redo.pop().ok_or(EditError::NothingToRedo)?;
        let current = std::mem::replace(&mut self.timeline, next);
        self.undo.push(current);
        Ok(())
    }
}
