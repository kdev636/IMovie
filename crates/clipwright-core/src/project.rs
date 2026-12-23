//! Project files. A project is saved as readable JSON so it can be inspected
//! and diffed like any other text file.

use crate::timeline::Timeline;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::Path;

pub const PROJECT_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub format_version: u32,
    pub name: String,
    /// Output frame size in pixels.
    pub width: u32,
    pub height: u32,
    /// Output frame rate.
    pub fps: u32,
    pub timeline: Timeline,
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("could not read or write project file: {0}")]
    Io(#[from] io::Error),
    #[error("project file is not valid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("project was saved by a newer version ({0}) of Clipwright")]
    TooNew(u32),
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            format_version: PROJECT_VERSION,
            name: name.into(),
            width: 1920,
            height: 1080,
            fps: 30,
            timeline: Timeline::new(),
        }
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let text = fs::read_to_string(path)?;
        let project: Project = serde_json::from_str(&text)?;
        if project.format_version > PROJECT_VERSION {
            return Err(ProjectError::TooNew(project.format_version));
        }
        Ok(project)
    }

    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        let mut project = self.clone();
        project.format_version = PROJECT_VERSION;
        let text = serde_json::to_string_pretty(&project)?;
        // Write to a temporary file first so a crash cannot leave a half-written project.
        let tmp = path.with_extension("clipwright.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }
}
