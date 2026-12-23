//! Core of Clipwright: the timeline model, editing operations with undo, the
//! project file format and export planning. Nothing here touches the GPU or
//! decodes media, so the logic can be tested quickly on its own.

pub mod edit;
pub mod export;
pub mod project;
pub mod timeline;

pub use edit::Editor;
pub use export::{ffmpeg_args, plan_export, ExportSettings};
pub use project::{Project, ProjectError};
pub use timeline::{Clip, EditError, Timeline, MIN_CLIP_SECONDS};
