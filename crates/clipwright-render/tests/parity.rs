//! Compares the CPU preview with FFmpeg's own filters on the same picture.
//! The tolerance is the mean absolute error per channel on a 0..255 scale.
//! Skipped when ffmpeg is not installed.

use clipwright_render::{blur, color, Frame};
use std::io::Write;
use std::process::{Command, Stdio};

const W: usize = 96;
const H: usize = 64;

/// A picture with smooth gradients and some edges, so filters have something to act on.
fn test_frame() -> Frame {
    let mut rgba = Vec::with_capacity(W * H * 4);
    for y in 0..H {
        for x in 0..W {
            let r = (x * 255 / (W - 1)) as u8;
            let g = (y * 255 / (H - 1)) as u8;
            let b = if (x / 12 + y / 12) % 2 == 0 { 200 } else { 60 };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    Frame::from_rgba(W, H, rgba).unwrap()
}

/// Runs one ffmpeg filter over the frame (as rgb24 raw video) and returns the result.
fn ffmpeg_filter(frame: &Frame, filter: &str) -> Option<Vec<u8>> {
    let rgb: Vec<u8> = frame
        .rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut child = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
        ])
        .args(["-s", &format!("{W}x{H}"), "-r", "1", "-i", "-"])
        .args([
            "-vf",
            filter,
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(&rgb).ok()?;
    let out = child.wait_with_output().ok()?;
    (out.status.success() && out.stdout.len() == W * H * 3).then_some(out.stdout)
}

fn mean_abs_error(cpu: &Frame, ff_rgb: &[u8]) -> f64 {
    let mut total = 0.0;
    let mut n = 0.0;
    for (i, px) in cpu.rgba.chunks_exact(4).enumerate() {
        for c in 0..3 {
            total += (px[c] as f64 - ff_rgb[i * 3 + c] as f64).abs();
            n += 1.0;
        }
    }
    total / n
}

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn colour_correction_matches_ffmpeg_eq() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not found; skipping");
        return;
    }
    let base = test_frame();
    let mut cpu = base.clone();
    color(&mut cpu, 0.1, 1.2, 1.3, 1.0);
    let ff = ffmpeg_filter(
        &base,
        "eq=brightness=0.1:contrast=1.2:saturation=1.3:eval=frame",
    )
    .unwrap();
    let mae = mean_abs_error(&cpu, &ff);
    eprintln!("colour parity: mean abs error {mae:.2}/255");
    // Measured 8.5/255 on this picture. FFmpeg's eq scales saturation in YUV
    // chroma; the preview does it in RGB, which accounts for most of the gap.
    assert!(
        mae < 10.0,
        "colour preview drifts from export: {mae:.2}/255"
    );
}

#[test]
fn blur_matches_ffmpeg_gblur_within_tolerance() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg not found; skipping");
        return;
    }
    let base = test_frame();
    let mut cpu = base.clone();
    blur(&mut cpu, 2.0);
    let ff = ffmpeg_filter(&base, "gblur=sigma=2").unwrap();
    let mae = mean_abs_error(&cpu, &ff);
    eprintln!("blur parity: mean abs error {mae:.2}/255");
    // Measured 11.5/255 on this picture. Three box passes approximate a
    // Gaussian, and the checkerboard edges show the difference most.
    assert!(mae < 14.0, "blur preview drifts from export: {mae:.2}/255");
}
