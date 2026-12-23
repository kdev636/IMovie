//! Exercises the C layer on real media. A short test clip is generated with the
//! ffmpeg command line tool; the test is skipped when ffmpeg is not installed.

use clipwright_media::{probe, FrameDecoder};
use std::path::{Path, PathBuf};
use std::process::Command;

fn make_clip(name: &str, with_audio: bool) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join(format!("clipwright-media-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(name);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=4",
        ]);
    if with_audio {
        cmd.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4"]);
    }
    cmd.args(["-c:v", "mpeg4", "-q:v", "5", "-pix_fmt", "yuv420p"]);
    if with_audio {
        cmd.args(["-c:a", "aac"]);
    }
    cmd.arg(&out);
    let status = cmd.status().ok()?;
    status.success().then_some(out)
}

#[test]
fn probe_reports_duration_size_and_streams() {
    let Some(path) = make_clip("probe.mp4", true) else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let info = probe(&path).unwrap();
    assert!(
        (info.duration - 4.0).abs() < 0.2,
        "duration was {}",
        info.duration
    );
    assert_eq!((info.width, info.height), (320, 240));
    assert!((info.fps - 25.0).abs() < 0.5);
    assert!(info.has_video && info.has_audio);
}

#[test]
fn probe_rejects_missing_file() {
    assert!(probe(Path::new("/definitely/not/here.mp4")).is_err());
}

#[test]
fn decoder_returns_frames_for_forward_and_backward_requests() {
    let Some(path) = make_clip("frames.mp4", false) else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let mut dec = FrameDecoder::open(&path).unwrap();
    let (w, h) = (160u32, 120u32);

    // Sequential playback: decode forward.
    for i in 0..10 {
        let frame = dec.frame_at(i as f64 * 0.1, w, h).unwrap();
        assert_eq!(frame.len(), (w * h * 4) as usize);
        assert!(frame.iter().any(|&b| b != 0), "frame {i} is all black");
    }
    // Backward seek, then a forward jump far ahead.
    assert!(dec.frame_at(0.5, w, h).is_ok());
    assert!(dec.frame_at(3.5, w, h).is_ok());
    // Past the end still returns the last frame rather than failing.
    assert!(dec.frame_at(60.0, w, h).is_ok());
}

#[test]
fn different_times_give_different_pictures() {
    let Some(path) = make_clip("differ.mp4", false) else {
        eprintln!("ffmpeg not found; skipping");
        return;
    };
    let mut dec = FrameDecoder::open(&path).unwrap();
    let a = dec.frame_at(0.1, 64, 48).unwrap();
    let b = dec.frame_at(2.0, 64, 48).unwrap();
    assert_ne!(a, b, "testsrc changes over time, so frames should differ");
}

#[test]
fn opening_a_non_video_file_fails_cleanly() {
    let dir = std::env::temp_dir().join(format!("clipwright-media-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("notes.txt");
    std::fs::write(&path, "not media").unwrap();
    assert!(FrameDecoder::open(&path).is_err());
    assert!(probe(&path).is_err());
}
