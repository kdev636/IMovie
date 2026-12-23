//! Audio lane: sound-only clips placed under the video must reach the exported
//! file. The end-to-end test renders real media and measures the loudness of
//! the output before and after the tone starts. It is skipped when ffmpeg is not
//! installed.

use clipwright_core::{ffmpeg_args, Editor, ExportSettings, Timeline, AUDIO_TRACK};
use std::path::{Path, PathBuf};
use std::process::Command;

fn tools_available() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "ffmpeg failed for {args:?}");
}

/// Mean loudness in dB of `dur` seconds of `path` starting at `start`.
fn mean_volume(path: &Path, start: f64, dur: f64) -> f64 {
    let out = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-nostats",
            "-ss",
            &format!("{start}"),
            "-t",
            &format!("{dur}"),
        ])
        .arg("-i")
        .arg(path)
        .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .expect("ffmpeg runs");
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text
        .lines()
        .find(|l| l.contains("mean_volume:"))
        .unwrap_or_else(|| panic!("no volume report in: {text}"));
    line.split("mean_volume:")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|num| num.parse().ok())
        .unwrap_or_else(|| panic!("could not parse volume from: {line}"))
}

#[test]
fn audio_lane_tone_is_heard_only_where_placed() {
    if !tools_available() {
        eprintln!("ffmpeg not found; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("clipwright-audio-lane-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let main: PathBuf = dir.join("silent-picture.mp4");
    let tone: PathBuf = dir.join("tone.wav");
    let movie: PathBuf = dir.join("movie.mp4");

    // A four-second picture with no sound, and a two-second tone.
    run(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=320x240:rate=25:duration=4",
        "-c:v",
        "mpeg4",
        "-pix_fmt",
        "yuv420p",
        main.to_str().unwrap(),
    ]);
    run(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=880:duration=2",
        tone.to_str().unwrap(),
    ]);

    // The tone starts two seconds into the movie, on the audio lane under the video.
    let mut editor = Editor::new(Timeline::new());
    editor.append_source(main.clone(), 4.0, false);
    editor.add_overlay(AUDIO_TRACK, 2.0, tone.clone(), 2.0, true);

    let settings = ExportSettings {
        output: movie.clone(),
        width: 320,
        height: 240,
        fps: 25,
        crf: 30,
        loudness: None,
    };
    let args = ffmpeg_args(editor.timeline(), &settings).expect("plan builds");
    let status = Command::new("ffmpeg")
        .args(&args)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "export with an audio lane failed");

    let before = mean_volume(&movie, 0.2, 1.4);
    let during = mean_volume(&movie, 2.4, 1.2);
    assert!(before < -60.0, "silence before the tone, got {before} dB");
    assert!(
        during > -30.0,
        "tone heard under the video, got {during} dB"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_lane_clips_are_never_drawn_as_pictures() {
    let mut editor = Editor::new(Timeline::new());
    editor.append_source(PathBuf::from("/media/picture.mp4"), 4.0, true);
    editor.add_overlay(
        AUDIO_TRACK,
        1.0,
        PathBuf::from("/media/music.mp3"),
        3.0,
        true,
    );
    let settings = ExportSettings {
        output: PathBuf::from("/out/movie.mp4"),
        width: 1920,
        height: 1080,
        fps: 30,
        crf: 20,
        loudness: None,
    };
    let joined: String = ffmpeg_args(editor.timeline(), &settings)
        .unwrap()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    // No picture overlay: the only overlay would have been [ov1].
    assert!(
        !joined.contains("[ov"),
        "audio-lane clip became a picture overlay"
    );
    // The music is mixed in, placed one second in.
    assert!(
        joined.contains("adelay=1000"),
        "music is delayed to its start"
    );
    assert!(
        joined.contains("amix=inputs=2"),
        "music is mixed with the picture's sound"
    );
}
