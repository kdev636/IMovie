//! CPU transitions for the live preview.
//!
//! Each transition decides, per output pixel, how much of the outgoing and
//! incoming picture to show. The rules follow the FFmpeg transitions and the
//! per-pixel patterns in `clipwright-core`, so the preview and the export agree.
//! Transitions this module does not know fall back to a cross dissolve.

use crate::Frame;
use std::f64::consts::PI;

/// Where one output pixel takes its colour from. `a` and `b` are positions in the
/// outgoing and incoming frames. A missing side uses `fill`. `wb` is the weight of `b`.
struct Pick {
    a: Option<(usize, usize)>,
    b: Option<(usize, usize)>,
    wb: f64,
    fill: f64,
}

#[derive(Clone, Copy)]
enum Family {
    Slide,
    Cover,
    Reveal,
}

#[derive(Clone, Copy)]
enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// Blends `a` (outgoing) into `b` (incoming) at progress `p` in 0..1.
pub fn transition(a: &Frame, b: &Frame, kind: &str, p: f64) -> Frame {
    let (w, h) = (a.width, a.height);
    let p = p.clamp(0.0, 1.0);
    let mut out = Frame::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let pick = pick(kind, x, y, w, h, p);
            let va = pick
                .a
                .map(|(sx, sy)| sample(a, sx, sy))
                .unwrap_or([pick.fill; 3]);
            let vb = pick
                .b
                .map(|(sx, sy)| sample(b, sx, sy))
                .unwrap_or([pick.fill; 3]);
            let i = (y * w + x) * 4;
            for c in 0..3 {
                let v = va[c] * (1.0 - pick.wb) + vb[c] * pick.wb;
                out.rgba[i + c] = v.round().clamp(0.0, 255.0) as u8;
            }
            out.rgba[i + 3] = 255;
        }
    }
    out
}

fn sample(f: &Frame, x: usize, y: usize) -> [f64; 3] {
    let i = (y * f.width + x) * 4;
    [f.rgba[i] as f64, f.rgba[i + 1] as f64, f.rgba[i + 2] as f64]
}

fn hard(on: bool) -> f64 {
    if on {
        1.0
    } else {
        0.0
    }
}

/// A plain blend at the same position in both frames.
fn mix(x: usize, y: usize, wb: f64) -> Pick {
    Pick {
        a: Some((x, y)),
        b: Some((x, y)),
        wb,
        fill: 0.0,
    }
}

/// Lines (rows or columns) that start a little before or after the others.
fn staggered(p: f64, line: usize) -> f64 {
    let r = ((line as u64).wrapping_mul(2_654_435_761) % 1000) as f64 / 1000.0;
    (p * 1.2 - 0.2 * r).clamp(0.0, 1.0)
}

fn pick(kind: &str, x: usize, y: usize, w: usize, h: usize, p: f64) -> Pick {
    let (wf, hf) = (w as f64, h as f64);
    let xn = (x as f64 + 0.5) / wf;
    let yn = (y as f64 + 0.5) / hf;
    let dist = (xn - 0.5).hypot(yn - 0.5) / 0.5_f64.hypot(0.5);
    let fill = if kind == "fadewhite" { 255.0 } else { 0.0 };

    // Pattern transitions: the same expressions as the export, with pixel coordinates.
    let (px, py) = (x as f64, y as f64);
    let pattern = match kind {
        "checker" => Some(p > 0.5 * (((8.0 * px / wf).floor() + (8.0 * py / hf).floor()) % 2.0)),
        "ringpulse" => {
            Some((px - wf / 2.0).hypot(py - hf / 2.0) / (wf / 2.0).hypot(hf / 2.0) > 1.0 - p)
        }
        "diagsweep" => Some((px + py) / (wf + hf) > 1.0 - p),
        "weave" => Some(p > 0.25 + 0.5 * (0.5 + 0.5 * (2.0 * PI * 6.0 * px / wf).sin())),
        "shutter" => Some(p > (10.0 * px / wf) % 1.0),
        "tilegrid" => {
            Some(p > 0.25 + 0.5 * (((4.0 * px / wf).floor() + (4.0 * py / hf).floor()) % 2.0))
        }
        "zigzagrows" => Some(p > 0.5 * (0.5 + 0.5 * (2.0 * PI * 4.0 * py / hf).sin())),
        "diamond" => Some(
            p > ((px - wf / 2.0).abs() / (wf / 2.0) + (py - hf / 2.0).abs() / (hf / 2.0)) / 2.0,
        ),
        "hstripes" => Some(p > (py * 6.0 / hf) % 1.0),
        "vstripes" => Some(p > (px * 6.0 / wf) % 1.0),
        "rings" => Some(
            p > ((px - wf / 2.0).hypot(py - hf / 2.0) / (wf / 2.0).hypot(hf / 2.0) * 4.0) % 1.0,
        ),
        "wavecols" => Some(p > 0.5 * (0.5 + 0.5 * (2.0 * PI * 4.0 * px / wf).sin())),
        "diagstripes" => Some(p > ((px + py) * 5.0 / (wf + hf)) % 1.0),
        "antidiag" => Some(p > ((px - py + hf) * 5.0 / (wf + hf)) % 1.0),
        "dither" => Some(p > (px * 0.618034 + py * 0.755) % 1.0),
        "bricks" => Some(
            p > 0.5 * (((6.0 * px / wf).floor() + (6.0 * py / hf).floor()) % 2.0)
                + 0.25 * ((12.0 * py / hf).floor() % 2.0),
        ),
        "checkerfine" => {
            Some(p > 0.5 * (((16.0 * px / wf).floor() + (16.0 * py / hf).floor()) % 2.0))
        }
        "cornergrow" => Some(p > (px / wf).max(py / hf)),
        "cornergrow2" => Some(p > (1.0 - (px + 0.5) / wf).max(1.0 - (py + 0.5) / hf)),
        "wavebands" => Some(
            p > 0.5
                + 0.25 * (2.0 * PI * 2.0 * px / wf).sin()
                + 0.25 * (2.0 * PI * 3.0 * py / hf).sin(),
        ),
        "cornerdiag" => Some(p > (px / wf + py / hf) / 2.0),
        _ => None,
    };
    if let Some(on) = pattern {
        return mix(x, y, hard(on));
    }

    match kind {
        "fadeblack" | "fadewhite" => {
            // Fade the outgoing picture to the colour, then the colour to the incoming one.
            if p < 0.5 {
                Pick {
                    a: Some((x, y)),
                    b: None,
                    wb: 2.0 * p,
                    fill,
                }
            } else {
                Pick {
                    a: None,
                    b: Some((x, y)),
                    wb: 2.0 * p - 1.0,
                    fill,
                }
            }
        }
        "wipeleft" => mix(x, y, hard(xn < p)),
        "wiperight" => mix(x, y, hard(xn > 1.0 - p)),
        "wipeup" => mix(x, y, hard(yn > 1.0 - p)),
        "wipedown" => mix(x, y, hard(yn < p)),
        "wipetl" | "diagtl" => mix(x, y, hard((xn + yn) / 2.0 < p)),
        "wipetr" | "diagtr" => mix(x, y, hard(((1.0 - xn) + yn) / 2.0 < p)),
        "wipebl" | "diagbl" => mix(x, y, hard((xn + (1.0 - yn)) / 2.0 < p)),
        "wipebr" | "diagbr" => mix(x, y, hard(((1.0 - xn) + (1.0 - yn)) / 2.0 < p)),
        "hlslice" | "hlwind" => mix(x, y, hard(xn < staggered(p, y))),
        "hrslice" | "hrwind" => mix(x, y, hard(xn > 1.0 - staggered(p, y))),
        "vuslice" | "vuwind" => mix(x, y, hard(yn > 1.0 - staggered(p, x))),
        "vdslice" | "vdwind" => mix(x, y, hard(yn < staggered(p, x))),
        "circleopen" | "circlecrop" => mix(x, y, hard(dist < p)),
        "circleclose" => mix(x, y, hard(dist > 1.0 - p)),
        "rectcrop" => mix(x, y, hard((xn - 0.5).abs().max((yn - 0.5).abs()) / 0.5 < p)),
        "radial" => {
            let angle = (xn - 0.5).atan2(0.5 - yn);
            mix(x, y, hard((angle + PI) / (2.0 * PI) < p))
        }
        "vertopen" | "squeezev" => mix(x, y, hard((xn - 0.5).abs() * 2.0 < p)),
        "vertclose" => mix(x, y, hard((xn - 0.5).abs() * 2.0 > 1.0 - p)),
        "horzopen" | "squeezeh" => mix(x, y, hard((yn - 0.5).abs() * 2.0 < p)),
        "horzclose" => mix(x, y, hard((yn - 0.5).abs() * 2.0 > 1.0 - p)),
        "pixelize" => {
            let (bx, by) = (x / 24, y / 24);
            let r = ((bx * 73_856_093) ^ (by * 19_349_663)) as u64 % 1000;
            mix(x, y, hard((r as f64 / 1000.0) < p))
        }
        "slideleft" | "smoothleft" => directional(Family::Slide, Dir::Left, x, y, w, h, p),
        "slideright" | "smoothright" => directional(Family::Slide, Dir::Right, x, y, w, h, p),
        "slideup" | "smoothup" => directional(Family::Slide, Dir::Up, x, y, w, h, p),
        "slidedown" | "smoothdown" => directional(Family::Slide, Dir::Down, x, y, w, h, p),
        "coverleft" => directional(Family::Cover, Dir::Left, x, y, w, h, p),
        "coverright" => directional(Family::Cover, Dir::Right, x, y, w, h, p),
        "coverup" => directional(Family::Cover, Dir::Up, x, y, w, h, p),
        "coverdown" => directional(Family::Cover, Dir::Down, x, y, w, h, p),
        "revealleft" => directional(Family::Reveal, Dir::Left, x, y, w, h, p),
        "revealright" => directional(Family::Reveal, Dir::Right, x, y, w, h, p),
        "revealup" => directional(Family::Reveal, Dir::Up, x, y, w, h, p),
        "revealdown" => directional(Family::Reveal, Dir::Down, x, y, w, h, p),
        // Cross dissolve and everything else: a straight blend.
        _ => mix(x, y, p),
    }
}

/// Slides, covers and reveals move along one axis. Right and down reuse the left
/// and up rules on a mirrored axis, then map positions back.
fn directional(family: Family, dir: Dir, x: usize, y: usize, w: usize, h: usize, p: f64) -> Pick {
    let horizontal = matches!(dir, Dir::Left | Dir::Right);
    let reversed = matches!(dir, Dir::Right | Dir::Down);
    let (len, c, q) = if horizontal { (w, x, y) } else { (h, y, x) };
    let c = if reversed { len - 1 - c } else { c };
    let lf = len as f64;
    let cf = c as f64 + 0.5;
    let s = p * lf;

    let (along_a, along_b, wb) = match family {
        Family::Slide => {
            let t = cf + s;
            if t < lf {
                (Some(t), None, 0.0)
            } else {
                (None, Some(t - lf), 1.0)
            }
        }
        Family::Cover => {
            if cf >= lf - s {
                (None, Some(cf - (lf - s)), 1.0)
            } else {
                (Some(cf), None, 0.0)
            }
        }
        Family::Reveal => {
            if cf < lf - s {
                (Some(cf + s), None, 0.0)
            } else {
                (None, Some(cf), 1.0)
            }
        }
    };

    let to_xy = |along: f64| {
        let mut i = (along.floor().max(0.0) as usize).min(len - 1);
        if reversed {
            i = len - 1 - i;
        }
        if horizontal {
            (i, q)
        } else {
            (q, i)
        }
    };
    Pick {
        a: along_a.map(to_xy),
        b: along_b.map(to_xy),
        wb,
        fill: 0.0,
    }
}

/// The transition family for a name such as `slideleft` or `coverdown`.
pub fn is_directional(kind: &str) -> bool {
    kind.starts_with("slide")
        || kind.starts_with("smooth")
        || kind.starts_with("cover")
        || kind.starts_with("reveal")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipwright_core::effects::TRANSITIONS;

    fn solid(w: usize, h: usize, v: u8) -> Frame {
        let mut f = Frame::new(w, h);
        for px in f.rgba.chunks_exact_mut(4) {
            px[0] = v;
            px[1] = v / 2;
            px[2] = 255 - v;
            px[3] = 255;
        }
        f
    }

    fn mean_error(x: &Frame, y: &Frame) -> f64 {
        let total: f64 = x
            .rgba
            .chunks_exact(4)
            .zip(y.rgba.chunks_exact(4))
            .map(|(a, b)| {
                (0..3)
                    .map(|c| (a[c] as f64 - b[c] as f64).abs())
                    .sum::<f64>()
            })
            .sum();
        total / (x.width * x.height * 3) as f64
    }

    #[test]
    fn every_transition_starts_on_a_and_ends_on_b() {
        let a = solid(64, 48, 40);
        let b = solid(64, 48, 200);
        for spec in TRANSITIONS {
            let start = transition(&a, &b, spec.id, 0.0);
            let end = transition(&a, &b, spec.id, 1.0);
            assert!(
                mean_error(&start, &a) < 2.0,
                "{} does not start on the outgoing clip",
                spec.id
            );
            assert!(
                mean_error(&end, &b) < 2.0,
                "{} does not end on the incoming clip",
                spec.id
            );
        }
    }

    #[test]
    fn dissolve_is_halfway_at_the_midpoint() {
        let a = solid(8, 8, 0);
        let b = solid(8, 8, 200);
        let mid = transition(&a, &b, "fade", 0.5);
        assert!((mid.rgba[0] as i32 - 100).abs() <= 1);
    }
}
