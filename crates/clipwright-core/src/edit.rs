//! Editing operations with undo and redo.
//!
//! Every mutating operation snapshots the timeline first. The timeline is a
//! small list of clips, so snapshots are cheap and keep undo logic obviously
//! correct.

use crate::effects::{self, Effect, Param, Transition};
use crate::timeline::{Clip, ClipKind, EditError, Timeline, MIN_CLIP_SECONDS};
use std::path::PathBuf;

/// Undo history is capped so long sessions stay small.
pub const UNDO_LIMIT: usize = 300;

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
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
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
            if self.undo.len() > UNDO_LIMIT {
                self.undo.remove(0);
            }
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

    // ----- clips on overlay tracks and generated clips ------------------------

    /// Adds a media clip on an overlay track at `start`.
    pub fn add_overlay(
        &mut self,
        track: u32,
        start: f64,
        source: PathBuf,
        duration: f64,
        has_audio: bool,
    ) -> usize {
        self.checkpoint();
        self.timeline
            .add_overlay(track, start, ClipKind::Media, source, duration, has_audio)
    }

    /// Adds a title card to the end of the main track.
    pub fn add_title(&mut self, text: &str, duration: f64) -> usize {
        self.checkpoint();
        self.timeline.append_generated(
            ClipKind::Title {
                text: text.to_string(),
                font_size: 96,
                color: "white".into(),
            },
            duration,
        )
    }

    /// Adds a solid colour card to the end of the main track.
    pub fn add_solid(&mut self, color: &str, duration: f64) -> usize {
        self.checkpoint();
        self.timeline.append_generated(
            ClipKind::Solid {
                color: color.to_string(),
            },
            duration,
        )
    }

    pub fn set_overlay_start(&mut self, index: usize, start: f64) -> Result<(), EditError> {
        let clip = self.clip(index)?;
        if clip.track == 0 {
            return Err(EditError::BadTransitionTarget);
        }
        self.checkpoint();
        self.timeline.clips[index].start = start.max(0.0);
        Ok(())
    }

    // ----- effects ---------------------------------------------------------

    pub fn add_effect(&mut self, index: usize, id: &str) -> Result<usize, EditError> {
        let effect = Effect::new(id).ok_or_else(|| EditError::UnknownEffect(id.to_string()))?;
        self.clip(index)?;
        self.checkpoint();
        let clip = &mut self.timeline.clips[index];
        clip.effects.push(effect);
        Ok(clip.effects.len() - 1)
    }

    pub fn remove_effect(&mut self, index: usize, effect: usize) -> Result<(), EditError> {
        self.effect_mut_check(index, effect)?;
        self.checkpoint();
        self.timeline.clips[index].effects.remove(effect);
        Ok(())
    }

    pub fn toggle_effect(&mut self, index: usize, effect: usize) -> Result<(), EditError> {
        self.effect_mut_check(index, effect)?;
        self.checkpoint();
        let e = &mut self.timeline.clips[index].effects[effect];
        e.enabled = !e.enabled;
        Ok(())
    }

    /// Sets the constant value of an effect parameter, clamped to its range.
    pub fn set_param(
        &mut self,
        index: usize,
        effect: usize,
        name: &str,
        value: f64,
    ) -> Result<(), EditError> {
        self.effect_mut_check(index, effect)?;
        self.checkpoint();
        self.set_param_untracked(index, effect, name, value);
        Ok(())
    }

    /// Sets a parameter's value without recording history (live slider drags).
    pub fn set_param_untracked(&mut self, index: usize, effect: usize, name: &str, value: f64) {
        let id = self.timeline.clips[index].effects[effect].id.clone();
        let value = effects::clamp_to_spec(&id, name, value);
        let e = &mut self.timeline.clips[index].effects[effect];
        e.params
            .entry(name.to_string())
            .or_insert_with(|| Param::constant(value))
            .value = value;
    }

    /// Adds or replaces a keyframe at clip-local time `t`.
    pub fn set_key(
        &mut self,
        index: usize,
        effect: usize,
        name: &str,
        t: f64,
        value: f64,
    ) -> Result<(), EditError> {
        self.effect_mut_check(index, effect)?;
        self.checkpoint();
        let id = self.timeline.clips[index].effects[effect].id.clone();
        let value = effects::clamp_to_spec(&id, name, value);
        self.timeline.clips[index].effects[effect]
            .params
            .entry(name.to_string())
            .or_insert_with(|| Param::constant(value))
            .set_key(t.max(0.0), value);
        Ok(())
    }

    /// Removes all keyframes from a parameter, keeping its constant value.
    pub fn clear_keys(&mut self, index: usize, effect: usize, name: &str) -> Result<(), EditError> {
        self.effect_mut_check(index, effect)?;
        self.checkpoint();
        if let Some(p) = self.timeline.clips[index].effects[effect]
            .params
            .get_mut(name)
        {
            p.keys.clear();
        }
        Ok(())
    }

    fn effect_mut_check(&self, index: usize, effect: usize) -> Result<(), EditError> {
        let clip = self.clip(index)?;
        if effect >= clip.effects.len() {
            return Err(EditError::NoSuchEffect(effect));
        }
        Ok(())
    }

    // ----- clip audio and transitions -------------------------------------

    pub fn set_volume(&mut self, index: usize, volume: Param) -> Result<(), EditError> {
        self.clip(index)?;
        self.checkpoint();
        self.timeline.clips[index].volume = volume;
        Ok(())
    }

    pub fn set_fades(
        &mut self,
        index: usize,
        fade_in: f64,
        fade_out: f64,
    ) -> Result<(), EditError> {
        let duration = self.clip(index)?.duration();
        self.checkpoint();
        let clip = &mut self.timeline.clips[index];
        clip.fade_in = fade_in.clamp(0.0, duration);
        clip.fade_out = fade_out.clamp(0.0, duration);
        Ok(())
    }

    /// Sets (or with `None` removes) the transition into a main-track clip.
    pub fn set_transition(
        &mut self,
        index: usize,
        transition: Option<Transition>,
    ) -> Result<(), EditError> {
        let clip = self.clip(index)?;
        if clip.track != 0 {
            return Err(EditError::BadTransitionTarget);
        }
        let main = self.timeline.main_indices();
        let pos = main
            .iter()
            .position(|&i| i == index)
            .ok_or(EditError::NoSuchClip(index))?;
        if let Some(t) = &transition {
            if pos == 0 {
                return Err(EditError::BadTransitionTarget);
            }
            if !effects::transition_known(&t.kind) {
                return Err(EditError::UnknownTransition(t.kind.clone()));
            }
            let prev = self.timeline.clips[main[pos - 1]].duration();
            let this = self.timeline.clips[index].duration();
            if t.duration <= 0.0 || t.duration >= prev.min(this) {
                return Err(EditError::TransitionTooLong);
            }
        }
        self.checkpoint();
        self.timeline.clips[index].transition_in = transition;
        Ok(())
    }

    fn clip(&self, index: usize) -> Result<&Clip, EditError> {
        self.timeline
            .clips
            .get(index)
            .ok_or(EditError::NoSuchClip(index))
    }
}
