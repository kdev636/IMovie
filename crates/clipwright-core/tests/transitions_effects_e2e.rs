//! The transition picker and the new effects, checked two ways: the list itself
//! (65 unique transitions), and real FFmpeg renders of every transition and
//! every new effect. The render tests are skipped when ffmpeg is not installed.

use clipwright_core::effects::{transition_spec, Transition, TRANSITIONS};
use clipwright_core::{ffmpeg_args, Editor, ExportSettings, Timeline};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_ffmpeg(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "ffmpeg failed for {args:?}");
}

/// A short test clip with picture and sound.
fn make_clip(dir: &Path, name: &str, seconds: f64) -> PathBuf {
    let out = dir.join(name);
    run_ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc=size=320x240:rate=25:duration={seconds}"),
        "-f",
        "lavfi",
        "-i",
        &format!("sine=frequency=440:duration={seconds}"),
        "-c:v",
        "mpeg4",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        out.to_str().unwrap(),
    ]);
    out
}

fn settings(output: PathBuf) -> ExportSettings {
    ExportSettings {
        output,
        width: 320,
        height: 240,
        fps: 25,
        crf: 30,
        loudness: None,
    }
}

fn export(editor: &Editor, output: &Path) {
    let args =
        ffmpeg_args(editor.timeline(), &settings(output.to_path_buf())).expect("plan builds");
    let status = Command::new("ffmpeg")
        .args(&args)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "export failed");
}

#[test]
fn picker_offers_79_unique_transitions_in_groups() {
    assert_eq!(TRANSITIONS.len(), 79);
    let ids: HashSet<&str> = TRANSITIONS.iter().map(|t| t.id).collect();
    assert_eq!(ids.len(), 79, "transition ids must be unique");
    let names: HashSet<&str> = TRANSITIONS.iter().map(|t| t.name).collect();
    assert_eq!(names.len(), 79, "transition names must be unique");
    for t in TRANSITIONS {
        assert!(!t.group.is_empty());
        assert!(transition_spec(t.id).is_some());
    }
}

#[test]
fn every_transition_renders_between_two_clips() {
    if !ffmpeg_available() {
        eprintln!("ffmpeg not found; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("clipwright-transitions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = make_clip(&dir, "a.mp4", 1.5);
    let b = make_clip(&dir, "b.mp4", 1.5);

    for spec in TRANSITIONS {
        let mut editor = Editor::new(Timeline::new());
        editor.append_source(a.clone(), 1.5, true);
        editor.append_source(b.clone(), 1.5, true);
        editor
            .set_transition(
                1,
                Some(Transition {
                    kind: spec.id.to_string(),
                    duration: 0.5,
                }),
            )
            .unwrap_or_else(|e| panic!("{} rejected: {e}", spec.id));
        let out = dir.join(format!("t-{}.mp4", spec.id));
        export(&editor, &out);
        // Two 1.5 s clips joined with a 0.5 s transition make a 2.5 s movie.
        let len = duration_of(&out);
        assert!(
            (len - 2.5).abs() < 0.15,
            "{} made a {len:.2}s movie",
            spec.id
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_new_effect_exports() {
    if !ffmpeg_available() {
        eprintln!("ffmpeg not found; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("clipwright-effects-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = make_clip(&dir, "clip.mp4", 1.0);

    // Each new effect with a value that changes the picture or sound.
    let cases: &[(&str, &str, f64)] = &[
        ("invert", "on", 1.0),
        ("sepia", "strength", 0.8),
        ("warmth", "warmth", 0.6),
        ("posterize", "levels", 4.0),
        ("pixelate", "block", 8.0),
        ("vflip", "on", 1.0),
        ("echo", "delay", 300.0),
        ("telephone", "on", 1.0),
        ("emboss", "on", 1.0),
        ("edgedetect", "on", 1.0),
        ("solarize", "level", 128.0),
        ("threshold", "level", 128.0),
        ("hflip", "on", 1.0),
        ("scanlines", "strength", 0.5),
        ("rgbsplit", "offset", 4.0),
        ("nightvision", "strength", 0.8),
        ("letterbox", "size", 0.1),
        ("swapchannels", "on", 1.0),
        ("chorus", "on", 1.0),
        ("flanger", "on", 1.0),
        ("tremolo", "depth", 0.5),
        ("vibrato", "depth", 0.5),
        ("bitcrush", "bits", 6.0),
        ("muffle", "cutoff", 800.0),
    ];
    for &(id, param, value) in cases {
        let mut editor = Editor::new(Timeline::new());
        editor.append_source(clip.clone(), 1.0, true);
        let effect = editor
            .add_effect(0, id)
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        editor
            .set_param(0, effect, param, value)
            .unwrap_or_else(|e| panic!("{id}.{param}: {e}"));
        let out = dir.join(format!("fx-{id}.mp4"));
        export(&editor, &out);
        assert!(duration_of(&out) > 0.8, "{id} export is too short");
    }
    let _ = std::fs::remove_dir_all(&dir);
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
        .expect("ffprobe runs");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("duration")
}
