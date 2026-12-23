//! CPU rendering of effects for the live preview.
//!
//! Each effect here is the preview twin of an FFmpeg filter in the export
//! planner. Colour correction, blur, vignette and grain follow the same
//! formulas as their filters, and the parity test in `tests/` checks the
//! output against FFmpeg within a stated tolerance. Effects marked "export
//! only" in `supports` are not previewed yet.

use clipwright_core::effects::{Effect, Param};
use clipwright_core::{blend_matrix, ChannelMatrix, IDENTITY, NIGHT_VISION, SWAP_RED_BLUE};

mod transition;
pub use transition::{is_directional, transition};

/// Packed RGBA8 image.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; width * height * 4],
        }
    }

    pub fn from_rgba(width: usize, height: usize, rgba: Vec<u8>) -> Option<Self> {
        (rgba.len() == width * height * 4).then_some(Self {
            width,
            height,
            rgba,
        })
    }
}

/// Effects the preview can draw. Others are export only.
pub fn supports(id: &str) -> bool {
    matches!(
        id,
        "color"
            | "blur"
            | "vignette"
            | "grain"
            | "mirror"
            | "zoom"
            | "rotate"
            | "chroma"
            | "opacity"
            | "invert"
            | "vflip"
            | "sepia"
            | "warmth"
            | "posterize"
            | "pixelate"
            | "emboss"
            | "edgedetect"
            | "solarize"
            | "threshold"
            | "hflip"
            | "scanlines"
            | "rgbsplit"
            | "nightvision"
            | "letterbox"
            | "swapchannels"
    )
}

/// Applies the enabled, previewable effects to `frame` at clip-local time `t`.
pub fn render_clip(frame: &mut Frame, effects: &[Effect], t: f64) {
    for effect in effects.iter().filter(|e| e.enabled) {
        apply(frame, effect, t);
    }
}

fn apply(frame: &mut Frame, effect: &Effect, t: f64) {
    let at = |p: &Param| p.at(t);
    match effect.id.as_str() {
        "color" => {
            let brightness = at(&effect.param("brightness"));
            let contrast = at(&effect.param("contrast"));
            let saturation = at(&effect.param("saturation"));
            let gamma = at(&effect.param("gamma"));
            color(frame, brightness, contrast, saturation, gamma);
        }
        "blur" => {
            let sigma = at(&effect.param("sigma"));
            if sigma > 0.01 {
                blur(frame, sigma);
            }
        }
        "vignette" => {
            let s = at(&effect.param("strength"));
            if s > 0.01 {
                vignette(frame, s);
            }
        }
        "grain" => {
            let strength = at(&effect.param("strength"));
            if strength > 0.01 {
                grain(frame, strength, t);
            }
        }
        "mirror" => {
            if at(&effect.param("on")) > 0.5 {
                mirror(frame);
            }
        }
        "zoom" => {
            let z = at(&effect.param("amount"));
            if z > 1.001 {
                zoom(frame, z);
            }
        }
        "rotate" => {
            let deg = at(&effect.param("degrees"));
            if deg.abs() > 0.01 {
                rotate(frame, deg.to_radians());
            }
        }
        "chroma" => {
            let key = match at(&effect.param("key")).round() as i32 {
                1 => [0.0, 0.0, 1.0],
                2 => [1.0, 0.0, 0.0],
                _ => [0.0, 1.0, 0.0],
            };
            chroma_key(
                frame,
                key,
                at(&effect.param("similarity")),
                at(&effect.param("blend")),
            );
        }
        "invert" => {
            if at(&effect.param("on")) > 0.5 {
                invert(frame);
            }
        }
        "vflip" => {
            if at(&effect.param("on")) > 0.5 {
                flip_vertical(frame);
            }
        }
        "sepia" => {
            let s = at(&effect.param("strength")).clamp(0.0, 1.0);
            if s > 0.001 {
                sepia(frame, s);
            }
        }
        "warmth" => {
            let w = at(&effect.param("warmth")).clamp(-1.0, 1.0);
            if w.abs() > 0.001 {
                warmth(frame, w);
            }
        }
        "posterize" => {
            let levels = at(&effect.param("levels"));
            if levels < 15.9 {
                posterize(frame, levels);
            }
        }
        "pixelate" => {
            let block = at(&effect.param("block"));
            if block > 1.5 {
                pixelate(frame, block);
            }
        }
        "emboss" => {
            if at(&effect.param("on")) > 0.5 {
                convolve(frame, &EMBOSS, 128.0);
            }
        }
        "edgedetect" => {
            if at(&effect.param("on")) > 0.5 {
                convolve(frame, &EDGE, 0.0);
            }
        }
        "solarize" => {
            let level = at(&effect.param("level"));
            map_channels(frame, |v| if v >= level { 255.0 - v } else { v });
        }
        "threshold" => {
            let level = at(&effect.param("level"));
            if level > 0.5 {
                map_channels(frame, |v| if v >= level { 255.0 } else { 0.0 });
            }
        }
        "hflip" => {
            if at(&effect.param("on")) > 0.5 {
                flip_horizontal(frame);
            }
        }
        "scanlines" => {
            let s = at(&effect.param("strength")).clamp(0.0, 1.0);
            if s > 0.001 {
                scanlines(frame, s);
            }
        }
        "rgbsplit" => {
            let o = at(&effect.param("offset")).round().max(0.0) as usize;
            if o > 0 {
                rgb_split(frame, o);
            }
        }
        "nightvision" => {
            let s = at(&effect.param("strength")).clamp(0.0, 1.0);
            if s > 0.001 {
                channel_mix(frame, &blend_matrix(&IDENTITY, &NIGHT_VISION, s));
            }
        }
        "letterbox" => {
            let b = at(&effect.param("size")).clamp(0.0, 0.5);
            if b > 0.001 {
                letterbox(frame, b);
            }
        }
        "swapchannels" => {
            if at(&effect.param("on")) > 0.5 {
                channel_mix(frame, &SWAP_RED_BLUE);
            }
        }
        "opacity" => {
            let a = at(&effect.param("amount")).clamp(0.0, 1.0);
            for px in frame.rgba.chunks_exact_mut(4) {
                px[3] = (px[3] as f64 * a).round() as u8;
            }
        }
        _ => {}
    }
}

/// Brightness, contrast, gamma and saturation on 0..1 values, in the same order as FFmpeg's eq.
pub fn color(frame: &mut Frame, brightness: f64, contrast: f64, saturation: f64, gamma: f64) {
    let inv_gamma = 1.0 / gamma.max(1e-6);
    for px in frame.rgba.chunks_exact_mut(4) {
        let mut c = [0.0f64; 3];
        for k in 0..3 {
            let v = px[k] as f64 / 255.0;
            let v = ((v - 0.5) * contrast + 0.5 + brightness).clamp(0.0, 1.0);
            c[k] = v.powf(inv_gamma);
        }
        let lum = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        for k in 0..3 {
            let v = (lum + (c[k] - lum) * saturation).clamp(0.0, 1.0);
            px[k] = (v * 255.0).round() as u8;
        }
    }
}

/// Approximates a Gaussian blur with three box blurs per axis.
pub fn blur(frame: &mut Frame, sigma: f64) {
    // Three box passes of width w have variance (w^2 - 1) / 4 per pass, so
    // pick w to match sigma^2 and convert to a radius.
    let radius = (((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0)
        .round()
        .max(1.0) as usize;
    for _ in 0..3 {
        box_blur_h(frame, radius);
        box_blur_v(frame, radius);
    }
}

fn box_blur_h(frame: &mut Frame, r: usize) {
    let (w, h) = (frame.width, frame.height);
    let src = frame.rgba.clone();
    let window = (2 * r + 1) as u32;
    for y in 0..h {
        for c in 0..4 {
            let mut sum: u32 = 0;
            for x in 0..=r.min(w - 1) {
                sum += src[(y * w + x) * 4 + c] as u32;
            }
            for x in 0..w {
                let out = (sum + window / 2) / window;
                frame.rgba[(y * w + x) * 4 + c] = out as u8;
                let add = x + r + 1;
                if add < w {
                    sum += src[(y * w + add) * 4 + c] as u32;
                }
                if x >= r {
                    sum -= src[(y * w + (x - r)) * 4 + c] as u32;
                }
            }
        }
    }
}

fn box_blur_v(frame: &mut Frame, r: usize) {
    let (w, h) = (frame.width, frame.height);
    let src = frame.rgba.clone();
    let window = (2 * r + 1) as u32;
    for x in 0..w {
        for c in 0..4 {
            let mut sum: u32 = 0;
            for y in 0..=r.min(h - 1) {
                sum += src[(y * w + x) * 4 + c] as u32;
            }
            for y in 0..h {
                let out = (sum + window / 2) / window;
                frame.rgba[(y * w + x) * 4 + c] = out as u8;
                let add = y + r + 1;
                if add < h {
                    sum += src[(add * w + x) * 4 + c] as u32;
                }
                if y >= r {
                    sum -= src[((y - r) * w + x) * 4 + c] as u32;
                }
            }
        }
    }
}

/// Darkens the corners. `strength` 0..1, following the export's lens-angle mapping.
pub fn vignette(frame: &mut Frame, strength: f64) {
    let (w, h) = (frame.width as f64, frame.height as f64);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let max_d = (cx * cx + cy * cy).sqrt();
    for y in 0..frame.height {
        for x in 0..frame.width {
            let d = (((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt()) / max_d;
            let factor = (1.0 - strength * d * d).clamp(0.0, 1.0);
            let i = (y * frame.width + x) * 4;
            for c in 0..3 {
                frame.rgba[i + c] = (frame.rgba[i + c] as f64 * factor).round() as u8;
            }
        }
    }
}

/// Adds seeded per-pixel noise. The seed changes with time, so grain moves.
pub fn grain(frame: &mut Frame, strength: f64, t: f64) {
    let seed = (t * 25.0).floor() as u64;
    let amp = strength / 100.0 * 255.0 * 0.5;
    for (i, px) in frame.rgba.chunks_exact_mut(4).enumerate() {
        let n = hash01(seed, i as u64) * 2.0 - 1.0;
        for c in 0..3 {
            px[c] = (px[c] as f64 + n * amp).clamp(0.0, 255.0).round() as u8;
        }
    }
}

fn hash01(seed: u64, i: u64) -> f64 {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ i.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

pub fn mirror(frame: &mut Frame) {
    let w = frame.width;
    for y in 0..frame.height {
        for x in 0..w / 2 {
            let a = (y * w + x) * 4;
            let b = (y * w + (w - 1 - x)) * 4;
            for c in 0..4 {
                frame.rgba.swap(a + c, b + c);
            }
        }
    }
}

/// Crops the centre by `zoom` and scales it back to the frame size (nearest neighbour).
pub fn zoom(frame: &mut Frame, zoom: f64) {
    let src = frame.clone();
    let (w, h) = (frame.width as f64, frame.height as f64);
    let (cw, ch) = (w / zoom, h / zoom);
    let (ox, oy) = ((w - cw) / 2.0, (h - ch) / 2.0);
    for y in 0..frame.height {
        for x in 0..frame.width {
            let sx = (ox + (x as f64 + 0.5) * cw / w).floor().clamp(0.0, w - 1.0) as usize;
            let sy = (oy + (y as f64 + 0.5) * ch / h).floor().clamp(0.0, h - 1.0) as usize;
            let (di, si) = ((y * frame.width + x) * 4, (sy * src.width + sx) * 4);
            frame.rgba[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
        }
    }
}

/// Rotates about the centre (nearest neighbour), filling with black.
pub fn rotate(frame: &mut Frame, radians: f64) {
    let src = frame.clone();
    let (w, h) = (frame.width as f64, frame.height as f64);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let (s, c) = radians.sin_cos();
    for y in 0..frame.height {
        for x in 0..frame.width {
            let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
            let sx = cx + dx * c + dy * s;
            let sy = cy - dx * s + dy * c;
            let di = (y * frame.width + x) * 4;
            if sx >= 0.0 && sy >= 0.0 && sx < w && sy < h {
                let si = (sy as usize * src.width + sx as usize) * 4;
                frame.rgba[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
            } else {
                frame.rgba[di..di + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
}

/// Sets alpha from the distance to a key colour (0..1 RGB). Pixels near the key become transparent.
/// The preview uses RGB distance. The export uses FFmpeg's chromakey, so edges differ slightly.
pub fn chroma_key(frame: &mut Frame, key: [f64; 3], similarity: f64, blend: f64) {
    let blend = blend.max(1e-3);
    for px in frame.rgba.chunks_exact_mut(4) {
        let dr = px[0] as f64 / 255.0 - key[0];
        let dg = px[1] as f64 / 255.0 - key[1];
        let db = px[2] as f64 / 255.0 - key[2];
        let d = ((dr * dr + dg * dg + db * db) / 3.0).sqrt();
        let alpha = ((d - similarity) / blend).clamp(0.0, 1.0);
        px[3] = (px[3] as f64 * alpha).round() as u8;
    }
}

/// Alpha-composites `over` onto `base` using `over`'s alpha channel. Sizes must match.
pub fn composite_over(base: &mut Frame, over: &Frame) {
    if base.width != over.width || base.height != over.height {
        return;
    }
    for (b, o) in base.rgba.chunks_exact_mut(4).zip(over.rgba.chunks_exact(4)) {
        let a = o[3] as f64 / 255.0;
        if a <= 0.0 {
            continue;
        }
        for c in 0..3 {
            b[c] = (o[c] as f64 * a + b[c] as f64 * (1.0 - a)).round() as u8;
        }
        b[3] = 255;
    }
}

pub fn invert(frame: &mut Frame) {
    for px in frame.rgba.chunks_exact_mut(4) {
        px[0] = 255 - px[0];
        px[1] = 255 - px[1];
        px[2] = 255 - px[2];
    }
}

pub fn flip_vertical(frame: &mut Frame) {
    let row = frame.width * 4;
    for y in 0..frame.height / 2 {
        let (top, bottom) = frame.rgba.split_at_mut((frame.height - 1 - y) * row);
        top[y * row..(y + 1) * row].swap_with_slice(&mut bottom[..row]);
    }
}

/// Blends each pixel toward sepia by `s`. Same matrix as the export.
pub fn sepia(frame: &mut Frame, s: f64) {
    let k = 1.0 - s;
    let m = [
        [k + s * 0.393, s * 0.769, s * 0.189],
        [s * 0.349, k + s * 0.686, s * 0.168],
        [s * 0.272, s * 0.534, k + s * 0.131],
    ];
    for px in frame.rgba.chunks_exact_mut(4) {
        let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
        for (c, row) in m.iter().enumerate() {
            let v = row[0] * r + row[1] * g + row[2] * b;
            px[c] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Warms (w > 0) or cools (w < 0) by scaling red and blue, as the export does.
pub fn warmth(frame: &mut Frame, w: f64) {
    let (rr, bb) = (1.0 + 0.2 * w, 1.0 - 0.2 * w);
    for px in frame.rgba.chunks_exact_mut(4) {
        px[0] = (px[0] as f64 * rr).round().clamp(0.0, 255.0) as u8;
        px[2] = (px[2] as f64 * bb).round().clamp(0.0, 255.0) as u8;
    }
}

/// Reduces each channel to `levels` steps.
pub fn posterize(frame: &mut Frame, levels: f64) {
    let step = 256.0 / levels.max(2.0);
    for px in frame.rgba.chunks_exact_mut(4) {
        for c in &mut px[..3] {
            *c = ((*c as f64 / step).floor() * step).clamp(0.0, 255.0) as u8;
        }
    }
}

/// Replaces each square block of about `block` pixels with its average colour.
pub fn pixelate(frame: &mut Frame, block: f64) {
    let (w, h) = (frame.width, frame.height);
    let cell = block.max(1.0);
    let mut by = 0usize;
    while by < h {
        let ey = ((by as f64 + cell) as usize).min(h);
        let mut bx = 0usize;
        while bx < w {
            let ex = ((bx as f64 + cell) as usize).min(w);
            let mut sum = [0u64; 3];
            let mut n = 0u64;
            for y in by..ey {
                for x in bx..ex {
                    let i = (y * w + x) * 4;
                    for c in 0..3 {
                        sum[c] += frame.rgba[i + c] as u64;
                    }
                    n += 1;
                }
            }
            if n > 0 {
                let avg = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
                for y in by..ey {
                    for x in bx..ex {
                        let i = (y * w + x) * 4;
                        frame.rgba[i..i + 3].copy_from_slice(&avg);
                    }
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

const EMBOSS: [f64; 9] = [-2.0, -1.0, 0.0, -1.0, 1.0, 1.0, 0.0, 1.0, 2.0];
const EDGE: [f64; 9] = [-1.0, -1.0, -1.0, -1.0, 8.0, -1.0, -1.0, -1.0, -1.0];

/// 3x3 convolution on each colour channel, edges clamped, then `bias` added.
pub fn convolve(frame: &mut Frame, kernel: &[f64; 9], bias: f64) {
    let (w, h) = (frame.width as isize, frame.height as isize);
    let src = frame.rgba.clone();
    for y in 0..h {
        for x in 0..w {
            let mut acc = [bias; 3];
            for ky in 0..3 {
                for kx in 0..3 {
                    let sx = (x + kx - 1).clamp(0, w - 1) as usize;
                    let sy = (y + ky - 1).clamp(0, h - 1) as usize;
                    let i = (sy * frame.width + sx) * 4;
                    let k = kernel[(ky * 3 + kx) as usize];
                    for c in 0..3 {
                        acc[c] += k * src[i + c] as f64;
                    }
                }
            }
            let o = (y as usize * frame.width + x as usize) * 4;
            for c in 0..3 {
                frame.rgba[o + c] = acc[c].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Applies the same function to every colour channel of every pixel.
pub fn map_channels(frame: &mut Frame, f: impl Fn(f64) -> f64) {
    for px in frame.rgba.chunks_exact_mut(4) {
        for c in &mut px[..3] {
            *c = f(*c as f64).round().clamp(0.0, 255.0) as u8;
        }
    }
}

pub fn flip_horizontal(frame: &mut Frame) {
    let w = frame.width;
    for row in frame.rgba.chunks_exact_mut(w * 4) {
        for x in 0..w / 2 {
            let (a, b) = (x * 4, (w - 1 - x) * 4);
            for c in 0..4 {
                row.swap(a + c, b + c);
            }
        }
    }
}

/// Darkens every other row by `s`.
pub fn scanlines(frame: &mut Frame, s: f64) {
    let w = frame.width;
    for (y, row) in frame.rgba.chunks_exact_mut(w * 4).enumerate() {
        if y % 2 == 1 {
            for c in row
                .iter_mut()
                .enumerate()
                .filter(|(i, _)| i % 4 != 3)
                .map(|(_, c)| c)
            {
                *c = (*c as f64 * (1.0 - s)).round() as u8;
            }
        }
    }
}

/// Moves the red channel right and the blue channel left by `o` pixels, clamped at the edges.
pub fn rgb_split(frame: &mut Frame, o: usize) {
    let (w, h) = (frame.width, frame.height);
    let src = frame.rgba.clone();
    for y in 0..h {
        for x in 0..w {
            let xr = x.saturating_sub(o);
            let xb = (x + o).min(w - 1);
            let i = (y * w + x) * 4;
            frame.rgba[i] = src[(y * w + xr) * 4];
            frame.rgba[i + 2] = src[(y * w + xb) * 4 + 2];
        }
    }
}

/// Multiplies each pixel's colour by a 3x3 matrix.
pub fn channel_mix(frame: &mut Frame, m: &ChannelMatrix) {
    for px in frame.rgba.chunks_exact_mut(4) {
        let (r, g, b) = (px[0] as f64, px[1] as f64, px[2] as f64);
        for c in 0..3 {
            let v = m[c][0] * r + m[c][1] * g + m[c][2] * b;
            px[c] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Blacks out the top and bottom `b` share of the frame.
pub fn letterbox(frame: &mut Frame, b: f64) {
    let (w, h) = (frame.width, frame.height);
    let bar = (h as f64 * b).round() as usize;
    for y in 0..h {
        if y < bar || y >= h - bar {
            for px in frame.rgba[y * w * 4..(y + 1) * w * 4].chunks_exact_mut(4) {
                px[..3].fill(0);
            }
        }
    }
}
