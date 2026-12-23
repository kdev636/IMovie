//! Export planning. Builds the FFmpeg argument list that renders the timeline
//! into one MP4 file. Arguments are returned as a vector, never a shell
//! string, so file names with spaces or quotes are safe.

use crate::project::Project;
use crate::timeline::{EditError, Timeline};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct ExportSettings {
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// libx264 constant rate factor. Lower is higher quality.
    pub crf: u8,
}

impl ExportSettings {
    pub fn for_project(project: &Project, output: PathBuf) -> Self {
        Self {
            output,
            width: project.width,
            height: project.height,
            fps: project.fps,
            crf: 20,
        }
    }
}

/// Produces the ffmpeg arguments (excluding the program name) that render the
/// timeline. Every clip is trimmed, scaled and padded to the output frame,
/// then all clips are concatenated.
pub fn ffmpeg_args(
    timeline: &Timeline,
    settings: &ExportSettings,
) -> Result<Vec<OsString>, EditError> {
    if timeline.clips.is_empty() {
        return Err(EditError::NothingAtPlayhead);
    }
    let (w, h, fps) = (settings.width, settings.height, settings.fps);
    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-stats".into(),
    ];

    // One input per clip. Repeating a source is fine; each clip trims its own range.
    for clip in &timeline.clips {
        args.push("-i".into());
        args.push(clip.source.clone().into_os_string());
    }

    let mut graph = String::new();
    let mut concat_inputs = String::new();
    for (i, clip) in timeline.clips.iter().enumerate() {
        let (s, e) = (clip.src_in, clip.src_out);
        graph.push_str(&format!(
            "[{i}:v]trim=start={s:.6}:end={e:.6},setpts=PTS-STARTPTS,\
             scale={w}:{h}:force_original_aspect_ratio=decrease,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},\
             format=yuv420p[v{i}];"
        ));
        if clip.has_audio {
            graph.push_str(&format!(
                "[{i}:a]atrim=start={s:.6}:end={e:.6},asetpts=PTS-STARTPTS,\
                 aformat=sample_rates=48000:channel_layouts=stereo[a{i}];"
            ));
        } else {
            graph.push_str(&format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={:.6},\
                 asetpts=PTS-STARTPTS[a{i}];",
                clip.duration()
            ));
        }
        concat_inputs.push_str(&format!("[v{i}][a{i}]"));
    }
    let n = timeline.clips.len();
    graph.push_str(&format!("{concat_inputs}concat=n={n}:v=1:a=1[outv][outa]"));

    args.push("-filter_complex".into());
    args.push(graph.into());
    args.push("-map".into());
    args.push("[outv]".into());
    args.push("-map".into());
    args.push("[outa]".into());
    for part in ["-c:v", "libx264", "-preset", "medium", "-crf"] {
        args.push(part.into());
    }
    args.push(settings.crf.to_string().into());
    for part in [
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "192k",
        "-movflags",
        "+faststart",
    ] {
        args.push(part.into());
    }
    args.push(settings.output.clone().into_os_string());
    Ok(args)
}

/// Convenience wrapper: plans the full export for a project.
pub fn plan_export(project: &Project, output: PathBuf) -> Result<Vec<OsString>, EditError> {
    let settings = ExportSettings::for_project(project, output);
    ffmpeg_args(&project.timeline, &settings)
}
