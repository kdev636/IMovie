//! Core of Clipwright: the timeline model, effects and keyframes, editing
//! operations with undo, the versioned project file, and export planning.
//! Nothing here decodes media or touches the GPU, so the logic tests quickly.

pub mod edit;
pub mod effects;
pub mod export;
pub mod project;
pub mod timeline;

pub use edit::Editor;
pub use effects::{Effect, Param, Stage, Transition, REGISTRY, TRANSITIONS};
pub use export::{audio_preview_args, ffmpeg_args, plan_export, ExportSettings};
pub use project::{Project, ProjectError, PROJECT_VERSION};
pub use timeline::{Clip, ClipKind, EditError, Timeline, AUDIO_TRACK, MIN_CLIP_SECONDS};

pub use export::{blend_matrix, ChannelMatrix, IDENTITY, NIGHT_VISION, SWAP_RED_BLUE};
