//! Runs the planned ffmpeg export on real generated clips and checks the result
//! with ffprobe. Skipped when ffmpeg or ffprobe is not installed.

use clipwright_core::{plan_export, Project};
use std::path::{Path, PathBuf};
use std::process::Command;

fn tools_available() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|t| {
        Command::new(t)
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

fn generate(dir: &Path, name: &str, seconds: u32, audio: bool, size: &str) -> PathBuf {
    let out = dir.join(name);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=size={size}:rate=25:duration={seconds}"),
        ]);
    if audio {
        cmd.args(["-f", "lavfi", "-i", &format!("sine=duration={seconds}")]);
    }
    cmd.args(["-c:v", "mpeg4", "-pix_fmt", "yuv420p"]);
    if audio {
        cmd.args(["-c:a", "aac"]);
    }
    cmd.arg(&out);
    assert!(cmd.status().unwrap().success(), "failed to generate {name}");
    out
}

fn duration_of(path: &Path) -> f64 {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[test]
fn exported_movie_has_expected_duration_and_size() {
    if !tools_available() {
        eprintln!("ffmpeg/ffprobe not found; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("clipwright-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // A 4 s clip with audio, and a 3 s clip without audio, in a different size.
    let a = generate(&dir, "with audio.mp4", 4, true, "640x360");
    let b = generate(&dir, "silent.mp4", 3, false, "320x240");

    let mut project = Project::new("e2e");
    project.width = 320;
    project.height = 180;
    project.fps = 25;
    project.timeline.append_source(a, 4.0, true);
    project.timeline.append_source(b, 3.0, false);
    // Trim the first clip to 1.0 .. 3.0 s of its source: a 2 s segment.
    project.timeline.clips[0].src_in = 1.0;
    project.timeline.clips[0].src_out = 3.0;

    let output = dir.join("movie.mp4");
    let args = plan_export(&project, output.clone()).unwrap();
    let status = Command::new("ffmpeg").args(&args).status().unwrap();
    assert!(status.success(), "ffmpeg export failed");

    let d = duration_of(&output);
    assert!((d - 5.0).abs() < 0.2, "expected about 5 s (2 + 3), got {d}");

    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "320,180");

    std::fs::remove_dir_all(&dir).ok();
}
