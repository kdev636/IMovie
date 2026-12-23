//! End-to-end check of the new export features against real FFmpeg:
//! transitions, overlay tracks with chroma key and opacity, title cards,
//! effects with keyframes, clip volume keyframes and loudness normalisation.
//! Skipped when ffmpeg or ffprobe is missing.

use clipwright_core::effects::{Effect, Param, Transition};
use clipwright_core::export::{ffmpeg_args, ExportSettings};
use clipwright_core::{ClipKind, Editor, Timeline};
use std::path::{Path, PathBuf};
use std::process::Command;

fn tools() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|t| {
        Command::new(t)
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

fn generate(dir: &Path, name: &str, lavfi: &str, audio: bool) -> PathBuf {
    let out = dir.join(name);
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        lavfi,
    ]);
    if audio {
        cmd.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4"]);
    }
    cmd.args(["-c:v", "libx264", "-pix_fmt", "yuv420p"]);
    if audio {
        cmd.args(["-c:a", "aac"]);
    }
    cmd.arg(&out);
    assert!(cmd.status().unwrap().success(), "generate {name}");
    out
}

fn probe(path: &Path, entries: &str) -> String {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            entries,
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn full_feature_export_renders_expected_length() {
    if !tools() {
        eprintln!("ffmpeg/ffprobe not found; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("clipwright-feat-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let a = generate(
        &dir,
        "a.mp4",
        "testsrc2=size=640x360:rate=25:duration=4",
        true,
    );
    let b = generate(
        &dir,
        "b.mp4",
        "mandelbrot=size=640x360:rate=25:maxiter=60,trim=duration=4",
        true,
    );
    // A green-screen clip for the chroma key overlay.
    let green = generate(
        &dir,
        "green.mp4",
        "color=c=0x00ff00:size=320x180:rate=25:duration=2",
        false,
    );

    let mut e = Editor::new(Timeline::new());
    e.append_source(a, 4.0, true);
    e.append_source(b, 4.0, true);
    // Crossfade of 1 s into clip 2: main track is 4 + 4 - 1 = 7 s.
    e.set_transition(
        1,
        Some(Transition {
            kind: "fade".into(),
            duration: 1.0,
        }),
    )
    .unwrap();

    let colour = e.add_effect(0, "color").unwrap();
    e.set_key(0, colour, "brightness", 0.0, -0.2).unwrap();
    e.set_key(0, colour, "brightness", 3.0, 0.2).unwrap();
    e.add_effect(1, "blur").unwrap();
    e.set_param(1, 0, "sigma", 2.0).unwrap();
    e.add_effect(1, "grain").unwrap();
    e.set_param(1, 1, "strength", 10.0).unwrap();

    // Title card at the end of the main track.
    e.add_title("Clipwright: test", 2.0);

    // Green-screen overlay on track 1 from 1 s, keyed out and at 70% opacity.
    let ov = e.add_overlay(1, 1.0, green, 2.0, false);
    let chroma = e.add_effect(ov, "chroma").unwrap();
    let _ = chroma;
    e.add_effect(ov, "opacity").unwrap();
    e.set_param(ov, 1, "amount", 0.7).unwrap();

    // Clip gain keyframed from 0 dB to -12 dB over the first clip.
    let mut vol = Param::constant(0.0);
    vol.set_key(0.0, 0.0);
    vol.set_key(4.0, -12.0);
    e.set_volume(0, vol).unwrap();
    e.set_fades(1, 0.5, 0.5).unwrap();

    let _ = Effect::new("eq");
    let out = dir.join("out.mp4");
    let settings = ExportSettings {
        output: out.clone(),
        width: 640,
        height: 360,
        fps: 25,
        crf: 28,
        loudness: Some(-16.0),
    };
    let args = ffmpeg_args(&e.timeline().clone(), &settings).unwrap();
    let output = Command::new("ffmpeg").args(&args).output().unwrap();
    assert!(
        output.status.success(),
        "ffmpeg failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Main track: 4 + 4 - 1 (crossfade) + 2 (title) = 9 s. The overlay ends at 3 s, inside the main track.
    let duration: f64 = probe(&out, "format=duration").parse().unwrap();
    assert!((duration - 9.0).abs() < 0.2, "duration was {duration}");
    assert_eq!(probe(&out, "stream=width,height"), "640\n360");
    assert!(probe(&out, "stream=codec_type").contains("audio"));

    std::fs::remove_dir_all(&dir).ok();
}
