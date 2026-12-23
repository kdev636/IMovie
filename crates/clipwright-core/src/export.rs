//! Export planning. Builds one FFmpeg filtergraph for the whole timeline:
//! main-track clips joined with transitions, overlay tracks composited on top,
//! titles and colour cards generated inline, and audio mixed with fades,
//! per-clip gain and optional loudness normalisation.
//!
//! Arguments are returned as a vector, never a shell string, so file names
//! with spaces or quotes are safe.

use crate::effects::{self, spec, Effect, Stage, Transition};
use crate::project::Project;
use crate::timeline::{Clip, ClipKind, EditError, Timeline};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct ExportSettings {
    pub output: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// libx264 constant rate factor. Lower is higher quality.
    pub crf: u8,
    /// Integrated loudness target in LUFS (EBU R128), or `None` to leave levels alone.
    pub loudness: Option<f64>,
}

impl ExportSettings {
    pub fn for_project(project: &Project, output: PathBuf) -> Self {
        Self {
            output,
            width: project.width,
            height: project.height,
            fps: project.fps,
            crf: 20,
            loudness: None,
        }
    }
}

const FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
];

fn font_file() -> Option<&'static str> {
    FONT_CANDIDATES
        .iter()
        .copied()
        .find(|p| std::path::Path::new(p).exists())
}

/// Escapes text for drawtext's text= option, which is single-quoted in the graph.
fn drawtext_escape(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\'' => '’',
            '\\' => '/',
            ':' => '\u{2236}',
            '%' => '\u{FF05}',
            other => other,
        })
        .collect()
}

/// A 3x3 colour matrix: rows are the output red, green and blue, columns the input.
pub type ChannelMatrix = [[f64; 3]; 3];
pub const IDENTITY: ChannelMatrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
/// Maps every colour to a green image that follows its brightness.
pub const NIGHT_VISION: ChannelMatrix = [[0.2, 0.6, 0.2], [0.2, 0.7, 0.2], [0.1, 0.4, 0.1]];
/// Exchanges red and blue.
pub const SWAP_RED_BLUE: ChannelMatrix = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];

/// Blends two matrices: `s` = 0 gives `a`, `s` = 1 gives `b`.
pub fn blend_matrix(a: &ChannelMatrix, b: &ChannelMatrix, s: f64) -> ChannelMatrix {
    let mut m = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            m[r][c] = a[r][c] * (1.0 - s) + b[r][c] * s;
        }
    }
    m
}

/// The FFmpeg `colorchannelmixer` options for a matrix.
pub fn channel_matrix_args(m: &ChannelMatrix) -> String {
    format!(
        "rr={:.4}:rg={:.4}:rb={:.4}:gr={:.4}:gg={:.4}:gb={:.4}:br={:.4}:bg={:.4}:bb={:.4}",
        m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2]
    )
}

/// The colour matrix that blends a picture toward sepia by `s` (0..1).
/// Used by both the FFmpeg export and the preview, so they agree.
pub fn sepia_matrix(s: f64) -> String {
    let k = 1.0 - s;
    format!(
        "rr={:.4}:rg={:.4}:rb={:.4}:gr={:.4}:gg={:.4}:gb={:.4}:br={:.4}:bg={:.4}:bb={:.4}",
        k + s * 0.393,
        s * 0.769,
        s * 0.189,
        s * 0.349,
        k + s * 0.686,
        s * 0.168,
        s * 0.272,
        s * 0.534,
        k + s * 0.131
    )
}

/// The FFmpeg transition name, and the extra option for custom patterns.
fn xfade_args(kind: &str) -> (&'static str, String) {
    match effects::transition_spec(kind) {
        Some(spec) => (
            spec.xfade,
            spec.expr
                .map(|e| format!(":expr='{e}'"))
                .unwrap_or_default(),
        ),
        None => ("fade", String::new()),
    }
}

/// Maps an effect to FFmpeg filters. Returns (before format conversion, after it).
/// Keyframed parameters for eq and volume use per-frame expressions. Others use the value at clip start.
fn picture_effect(effect: &Effect, w: u32, h: u32, time_var: &str) -> (Vec<String>, Vec<String>) {
    let mut pre = Vec::new();
    let mut post = Vec::new();
    let v = |name: &str| effect.value(name);
    let at0 = |name: &str| effect.param(name).at(0.0);
    match effect.id.as_str() {
        "color" => {
            let expr = |name: &str| effect.param(name).ffmpeg_expr(time_var);
            pre.push(format!(
                "eq=brightness='{}':contrast='{}':saturation='{}':gamma='{}':eval=frame",
                expr("brightness"),
                expr("contrast"),
                expr("saturation"),
                expr("gamma")
            ));
            let hue = at0("hue");
            if hue.abs() > 0.01 {
                pre.push(format!("hue=h={hue:.4}"));
            }
        }
        "blur" => {
            let sigma = at0("sigma");
            if sigma > 0.01 {
                pre.push(format!("gblur=sigma={sigma:.4}"));
            }
        }
        "sharpen" => {
            let amount = at0("amount");
            if amount > 0.01 {
                pre.push(format!(
                    "unsharp=luma_msize_x=5:luma_msize_y=5:luma_amount={amount:.4}"
                ));
            }
        }
        "grain" => {
            let strength = at0("strength");
            if strength > 0.01 {
                pre.push(format!("noise=alls={strength:.2}:allf=t+u"));
            }
        }
        "vignette" => {
            let s = at0("strength");
            if s > 0.01 {
                // Smaller lens angle darkens the edges more.
                let angle = 0.2 + (1.0 - s) * (std::f64::consts::FRAC_PI_2 - 0.2);
                pre.push(format!("vignette=angle={angle:.4}"));
            }
        }
        "rotate" => {
            let deg = at0("degrees");
            if deg.abs() > 0.01 {
                pre.push(format!("rotate=a={:.6}:c=black", deg.to_radians()));
            }
        }
        "mirror" => {
            if at0("on") > 0.5 {
                pre.push("hflip".into());
            }
        }
        "zoom" => {
            let z = at0("amount");
            if z > 1.001 {
                let (cw, ch) = (w as f64 / z, h as f64 / z);
                pre.push(format!(
                    "crop=w={cw:.2}:h={ch:.2}:x={:.2}:y={:.2},scale={w}:{h}",
                    (w as f64 - cw) / 2.0,
                    (h as f64 - ch) / 2.0
                ));
            }
        }
        "chroma" => {
            let colour = match at0("key").round() as i32 {
                1 => "0x0000FF",
                2 => "0xFF0000",
                _ => "0x00FF00",
            };
            pre.push(format!(
                "chromakey=color={colour}:similarity={:.4}:blend={:.4}",
                at0("similarity"),
                at0("blend")
            ));
        }
        "opacity" => {
            let a = at0("amount");
            if a < 0.999 {
                post.push(format!("colorchannelmixer=aa={a:.4}"));
            }
        }
        "invert" => {
            if at0("on") > 0.5 {
                pre.push("negate".into());
            }
        }
        "vflip" => {
            if at0("on") > 0.5 {
                pre.push("vflip".into());
            }
        }
        "sepia" => {
            let s = at0("strength");
            if s > 0.001 {
                let m = sepia_matrix(s);
                pre.push("format=rgb24".into());
                pre.push(format!("colorchannelmixer={m}"));
                pre.push("format=yuv420p".into());
            }
        }
        "warmth" => {
            let w = at0("warmth");
            if w.abs() > 0.001 {
                pre.push("format=rgb24".into());
                pre.push(format!(
                    "colorchannelmixer=rr={:.4}:bb={:.4}",
                    1.0 + 0.2 * w,
                    1.0 - 0.2 * w
                ));
                pre.push("format=yuv420p".into());
            }
        }
        "posterize" => {
            let levels = at0("levels");
            if levels < 15.9 {
                let step = 256.0 / levels.max(2.0);
                let f = format!("floor(val/{step:.4})*{step:.4}");
                pre.push(format!("lutyuv=y='{f}':u='{f}':v='{f}'"));
            }
        }
        "pixelate" => {
            let block = at0("block");
            if block > 1.5 {
                let bw = ((w as f64 / block).round() as u32).max(2) & !1;
                let bh = ((h as f64 / block).round() as u32).max(2) & !1;
                pre.push(format!(
                    "scale={bw}:{bh}:flags=area,scale={w}:{h}:flags=neighbor"
                ));
            }
        }
        "emboss" => {
            if at0("on") > 0.5 {
                pre.push("format=yuv420p".into());
                pre.push(
                    "convolution=-2 -1 0 -1 1 1 0 1 2:-2 -1 0 -1 1 1 0 1 2:-2 -1 0 -1 1 1 0 1 2:-2 -1 0 -1 1 1 0 1 2:1:1:1:1:0.5:0.5:0.5:0.5".into(),
                );
            }
        }
        "edgedetect" => {
            if at0("on") > 0.5 {
                pre.push("format=yuv420p".into());
                pre.push(
                    "convolution=-1 -1 -1 -1 8 -1 -1 -1 -1:-1 -1 -1 -1 8 -1 -1 -1 -1:-1 -1 -1 -1 8 -1 -1 -1 -1:-1 -1 -1 -1 8 -1 -1 -1 -1:1:1:1:1:0:0:0:0".into(),
                );
            }
        }
        "solarize" => {
            let l = at0("level").round();
            if l < 254.5 {
                let f = format!("if(gte(val,{l:.0}),255-val,val)");
                pre.push("format=rgb24".into());
                pre.push(format!("lutrgb=r='{f}':g='{f}':b='{f}'"));
                pre.push("format=yuv420p".into());
            }
        }
        "threshold" => {
            let l = at0("level").round();
            if l > 0.5 {
                let f = format!("if(gte(val,{l:.0}),255,0)");
                pre.push("format=rgb24".into());
                pre.push(format!("lutrgb=r='{f}':g='{f}':b='{f}'"));
                pre.push("format=yuv420p".into());
            }
        }
        "hflip" => {
            if at0("on") > 0.5 {
                pre.push("hflip".into());
            }
        }
        "scanlines" => {
            let s = at0("strength");
            if s > 0.001 {
                pre.push(format!(
                    "geq=lum='p(X,Y)*(1-{s:.4}*mod(Y,2))':cb='cb(X,Y)':cr='cr(X,Y)'"
                ));
            }
        }
        "rgbsplit" => {
            let o = at0("offset").round();
            if o > 0.5 {
                pre.push(format!("rgbashift=rh={o:.0}:bh={:.0}", -o));
            }
        }
        "nightvision" => {
            let s = at0("strength");
            if s > 0.001 {
                pre.push("format=rgb24".into());
                pre.push(format!(
                    "colorchannelmixer={}",
                    channel_matrix_args(&blend_matrix(&IDENTITY, &NIGHT_VISION, s))
                ));
                pre.push("format=yuv420p".into());
            }
        }
        "letterbox" => {
            let b = at0("size");
            if b > 0.001 {
                pre.push(format!(
                    "drawbox=x=0:y=0:w=iw:h=ih*{b:.4}:color=black:t=fill,drawbox=x=0:y=ih*(1-{b:.4}):w=iw:h=ih*{b:.4}:color=black:t=fill"
                ));
            }
        }
        "swapchannels" => {
            if at0("on") > 0.5 {
                pre.push("format=rgb24".into());
                pre.push(format!(
                    "colorchannelmixer={}",
                    channel_matrix_args(&SWAP_RED_BLUE)
                ));
                pre.push("format=yuv420p".into());
            }
        }
        _ => {}
    }
    let _ = v;
    (pre, post)
}

fn audio_effect(effect: &Effect) -> Vec<String> {
    let mut out = Vec::new();
    match effect.id.as_str() {
        "eq" => {
            let bass = effect.value("bass");
            if bass.abs() > 0.01 {
                out.push(format!("bass=g={bass:.2}"));
            }
            let treble = effect.value("treble");
            if treble.abs() > 0.01 {
                out.push(format!("treble=g={treble:.2}"));
            }
        }
        "compress" => {
            let amount = effect.value("amount");
            if amount > 0.01 {
                let ratio = 1.0 + 9.0 * amount;
                out.push(format!(
                    "acompressor=threshold=-20dB:ratio={ratio:.2}:attack=20:release=250"
                ));
            }
        }
        "echo" => {
            let delay = effect.value("delay");
            if delay > 0.5 {
                out.push(format!(
                    "aecho=0.8:0.88:{delay:.0}:{:.2}",
                    effect.value("decay")
                ));
            }
        }
        "telephone" => {
            if effect.value("on") > 0.5 {
                out.push("highpass=f=300".into());
                out.push("lowpass=f=3400".into());
            }
        }
        "chorus" => {
            if effect.value("on") > 0.5 {
                out.push("chorus=0.6:0.8:40:0.4:0.25:2".into());
            }
        }
        "flanger" => {
            if effect.value("on") > 0.5 {
                out.push("flanger=delay=0:depth=2:speed=0.5".into());
            }
        }
        "tremolo" => {
            let d = effect.value("depth");
            if d > 0.001 {
                out.push(format!("tremolo=f=5:d={d:.3}"));
            }
        }
        "vibrato" => {
            let d = effect.value("depth");
            if d > 0.001 {
                out.push(format!("vibrato=f=5:d={d:.3}"));
            }
        }
        "bitcrush" => {
            let bits = effect.value("bits").round();
            if bits < 15.5 {
                out.push(format!("acrusher=bits={bits:.0}:mode=log"));
            }
        }
        "muffle" => {
            let c = effect.value("cutoff").round();
            if c < 3999.5 {
                out.push(format!("lowpass=f={c:.0}"));
            }
        }
        _ => {}
    }
    out
}

fn enabled_effects(clip: &Clip) -> impl Iterator<Item = &Effect> {
    clip.effects.iter().filter(|e| e.enabled)
}

fn is_overlay_only(id: &str) -> bool {
    spec(id).map(|s| s.stage == Stage::Overlay).unwrap_or(false)
}

/// Video filters for a clip. `overlay` clips place time with an offset,
/// so keyframe expressions subtract the start time.
fn clip_picture_filters(
    clip: &Clip,
    w: u32,
    h: u32,
    overlay: bool,
    start: f64,
) -> (Vec<String>, Vec<String>) {
    let time_var = if overlay {
        format!("(t-{start:.6})")
    } else {
        "t".to_string()
    };
    let mut pre = Vec::new();
    let mut post = Vec::new();
    for effect in enabled_effects(clip) {
        let Some(s) = spec(&effect.id) else { continue };
        match s.stage {
            Stage::Audio => continue,
            Stage::Overlay if !overlay => continue,
            _ => {}
        }
        let (p, q) = picture_effect(effect, w, h, &time_var);
        pre.extend(p);
        post.extend(q);
    }
    let _ = is_overlay_only;
    (pre, post)
}

/// Audio filters for a clip, applied after the clip's own trim and timestamp reset.
fn clip_audio_filters(clip: &Clip, dur: f64) -> Vec<String> {
    let mut out = Vec::new();
    let vol = &clip.volume;
    if vol.value.abs() > 1e-6 || !vol.keys.is_empty() {
        out.push(format!(
            "volume='pow(10,({})/20)':eval=frame",
            vol.ffmpeg_expr("t")
        ));
    }
    if clip.fade_in > 0.0 {
        out.push(format!("afade=t=in:st=0:d={:.6}", clip.fade_in));
    }
    if clip.fade_out > 0.0 {
        let st = (dur - clip.fade_out).max(0.0);
        out.push(format!("afade=t=out:st={st:.6}:d={:.6}", clip.fade_out));
    }
    for effect in enabled_effects(clip) {
        out.extend(audio_effect(effect));
    }
    out
}

fn join_filters(parts: &[String]) -> String {
    let mut s = String::new();
    for p in parts {
        s.push(',');
        s.push_str(p);
    }
    s
}

/// Source of picture for a generated clip (title or solid), before scaling.
fn generated_source(kind: &ClipKind, w: u32, h: u32, fps: u32, dur: f64) -> String {
    match kind {
        ClipKind::Solid { color } => format!("color=c={color}:s={w}x{h}:r={fps}:d={dur:.6}"),
        ClipKind::Title {
            text,
            font_size,
            color,
        } => {
            let mut s =
                format!("color=c=black@0.0:s={w}x{h}:r={fps}:d={dur:.6},format=rgba,drawtext=");
            if let Some(font) = font_file() {
                let _ = write!(s, "fontfile={font}:");
            }
            let _ = write!(
                s,
                "text='{}':fontsize={font_size}:fontcolor={color}:x=(w-text_w)/2:y=(h-text_h)/2",
                drawtext_escape(text)
            );
            s
        }
        ClipKind::Media => String::new(),
    }
}

/// Produces the ffmpeg arguments (excluding the program name) that render the timeline.
/// Input arguments for every media clip, and the input index of each clip.
fn media_inputs(timeline: &Timeline) -> (Vec<OsString>, Vec<Option<usize>>) {
    let mut args: Vec<OsString> = Vec::new();
    let mut input_of = vec![None; timeline.clips.len()];
    let mut inputs = 0usize;
    for (i, clip) in timeline.clips.iter().enumerate() {
        if matches!(clip.kind, ClipKind::Media) {
            args.push("-i".into());
            args.push(clip.source.clone().into_os_string());
            input_of[i] = Some(inputs);
            inputs += 1;
        }
    }
    (args, input_of)
}

/// Main-track clips grouped into runs. Clips joined by a transition form one run.
fn main_runs(timeline: &Timeline) -> Vec<Vec<usize>> {
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for i in timeline.main_indices() {
        match runs.last_mut() {
            Some(run) if timeline.clips[i].transition_in.is_some() => run.push(i),
            _ => runs.push(vec![i]),
        }
    }
    runs
}

/// The transition into a clip. A clip without one joins with a zero-length fade.
fn transition_into(clip: &Clip) -> Transition {
    clip.transition_in.clone().unwrap_or(Transition {
        kind: "fade".into(),
        duration: 0.0,
    })
}

/// One clip's sound as a filter chain ending in `[out]`. `start` places the
/// chain on the timeline, for overlay and audio-lane clips.
fn clip_sound(clip: &Clip, input: Option<usize>, out: &str, start: Option<f64>) -> String {
    let dur = clip.duration();
    let afx = join_filters(&clip_audio_filters(clip, dur));
    let delay = start
        .map(|s| format!(",adelay={}:all=1", (s * 1000.0).round() as i64))
        .unwrap_or_default();
    match (matches!(clip.kind, ClipKind::Media) && clip.has_audio, input) {
        (true, Some(inp)) => format!(
            "[{inp}:a]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS,\
             aformat=sample_rates=48000:channel_layouts=stereo{afx}{delay}[{out}]",
            clip.src_in, clip.src_out
        ),
        _ => format!(
            "anullsrc=r=48000:cl=stereo,atrim=duration={dur:.6},asetpts=PTS-STARTPTS{afx}{delay}[{out}]"
        ),
    }
}

/// The whole sound of the timeline: main clips joined with their transitions,
/// then overlay and audio-lane clips at their start times, mixed to `[outa]`.
fn sound_graph(
    timeline: &Timeline,
    input_of: &[Option<usize>],
    starts: &[f64],
    loudness: Option<f64>,
) -> Vec<String> {
    let mut g: Vec<String> = Vec::new();
    for i in timeline.main_indices() {
        g.push(clip_sound(
            &timeline.clips[i],
            input_of[i],
            &format!("a{i}"),
            None,
        ));
    }
    let mut run_labels: Vec<String> = Vec::new();
    for (r, run) in main_runs(timeline).iter().enumerate() {
        let mut acc = format!("a{}", run[0]);
        for &j in &run[1..] {
            let d = transition_into(&timeline.clips[j]).duration;
            let next = format!("xa{j}");
            g.push(format!("[{acc}][a{j}]acrossfade=d={d:.6}[{next}]"));
            acc = next;
        }
        let ra = format!("ra{r}");
        g.push(format!("[{acc}]anull[{ra}]"));
        run_labels.push(ra);
    }
    let joined: String = run_labels.iter().map(|l| format!("[{l}]")).collect();
    g.push(format!(
        "{joined}concat=n={}:v=0:a=1[maina]",
        run_labels.len()
    ));

    // Overlay clips with sound, and every audio-lane clip, placed at their start.
    let mut mix = vec!["maina".to_string()];
    for (i, clip) in timeline.clips.iter().enumerate() {
        let placed = clip.track > 0 && (clip.is_audio_lane() || clip.has_audio);
        if placed {
            let label = format!("oa{i}");
            g.push(clip_sound(clip, input_of[i], &label, Some(starts[i])));
            mix.push(label);
        }
    }

    if mix.len() == 1 {
        g.push("[maina]anull[mixa]".into());
    } else {
        let ins: String = mix.iter().map(|l| format!("[{l}]")).collect();
        g.push(format!(
            "{ins}amix=inputs={}:duration=first:dropout_transition=0:normalize=0[mixa]",
            mix.len()
        ));
    }
    match loudness {
        Some(lufs) => g.push(format!("[mixa]loudnorm=I={lufs:.1}:TP=-1.5:LRA=11[outa]")),
        None => g.push("[mixa]anull[outa]".into()),
    }
    g
}

pub fn ffmpeg_args(
    timeline: &Timeline,
    settings: &ExportSettings,
) -> Result<Vec<OsString>, EditError> {
    let main = timeline.main_indices();
    if main.is_empty() {
        return Err(EditError::NothingAtPlayhead);
    }
    let (w, h, fps) = (settings.width, settings.height, settings.fps);
    let starts = timeline.starts();
    let (inputs, input_of) = media_inputs(timeline);

    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-stats".into(),
    ];
    args.extend(inputs);

    let mut g: Vec<String> = Vec::new();

    // Picture for each main-track clip, labelled v{i}.
    for &i in &main {
        let clip = &timeline.clips[i];
        let dur = clip.duration();
        let (pre, post) = clip_picture_filters(clip, w, h, false, 0.0);
        let fx = join_filters(&pre);
        let gx = join_filters(&post);
        match &clip.kind {
            ClipKind::Media => {
                let inp = input_of[i].unwrap_or(0);
                g.push(format!(
                    "[{inp}:v]trim=start={:.6}:end={:.6},setpts=PTS-STARTPTS,\
                     scale={w}:{h}:force_original_aspect_ratio=decrease,\
                     pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p{fx}{gx}[v{i}]",
                    clip.src_in, clip.src_out
                ));
            }
            kind => {
                let src = generated_source(kind, w, h, fps, dur);
                g.push(format!("{src},format=yuv420p{fx}{gx}[v{i}]"));
            }
        }
    }

    // Join main clips with transitions. Each run becomes one picture stream.
    let mut run_labels: Vec<String> = Vec::new();
    for (r, run) in main_runs(timeline).iter().enumerate() {
        let first = run[0];
        let mut acc = format!("v{first}");
        let mut len = timeline.clips[first].duration();
        for &j in &run[1..] {
            let tr = transition_into(&timeline.clips[j]);
            let d = tr.duration;
            let offset = (len - d).max(0.0);
            let next = format!("xv{j}");
            let (xname, xextra) = xfade_args(&tr.kind);
            g.push(format!(
                "[{acc}][v{j}]xfade=transition={xname}:duration={d:.6}:offset={offset:.6}{xextra}[{next}]"
            ));
            acc = next;
            len += timeline.clips[j].duration() - d;
        }
        let rv = format!("rv{r}");
        g.push(format!("[{acc}]null[{rv}]"));
        run_labels.push(rv);
    }
    let joined: String = run_labels.iter().map(|l| format!("[{l}]")).collect();
    g.push(format!(
        "{joined}concat=n={}:v=1:a=0[mainv]",
        run_labels.len()
    ));

    // Overlay tracks (not the audio lane): lower tracks first so higher tracks sit on top.
    let mut overlays: Vec<usize> = timeline
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.track > 0 && !c.is_audio_lane())
        .map(|(i, _)| i)
        .collect();
    overlays.sort_by_key(|&i| (timeline.clips[i].track, i));

    let mut base = "mainv".to_string();
    for (k, &i) in overlays.iter().enumerate() {
        let clip = &timeline.clips[i];
        let start = starts[i];
        let dur = clip.duration();
        let (pre, post) = clip_picture_filters(clip, w, h, true, start);
        let fx = join_filters(&pre);
        let gx = join_filters(&post);
        let timing = format!("setpts=PTS-STARTPTS+{start:.6}/TB");
        match &clip.kind {
            ClipKind::Media => {
                let inp = input_of[i].unwrap_or(0);
                g.push(format!(
                    "[{inp}:v]trim=start={:.6}:end={:.6},{timing},\
                     scale={w}:{h}:force_original_aspect_ratio=decrease,\
                     pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black@0,fps={fps}{fx},format=yuva420p{gx}[ov{i}]",
                    clip.src_in, clip.src_out
                ));
            }
            kind => {
                let src = generated_source(kind, w, h, fps, dur);
                g.push(format!("{src},{timing},format=yuva420p{gx}[ov{i}]"));
            }
        }
        let out = format!("c{k}");
        g.push(format!(
            "[{base}][ov{i}]overlay=format=yuv420:eof_action=pass[{out}]"
        ));
        base = out;
    }
    g.push(format!("[{base}]null[outv]"));

    g.extend(sound_graph(timeline, &input_of, &starts, settings.loudness));

    args.push("-filter_complex".into());
    args.push(g.join(";").into());
    for part in [
        "-map", "[outv]", "-map", "[outa]", "-c:v", "libx264", "-preset", "medium", "-crf",
    ] {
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

/// Arguments that mix only the sound of the timeline into a WAV file. The app
/// plays this file, so what you hear matches what the export will contain.
pub fn audio_preview_args(
    timeline: &Timeline,
    output: &Path,
    loudness: Option<f64>,
) -> Result<Vec<OsString>, EditError> {
    if timeline.main_indices().is_empty() {
        return Err(EditError::NothingAtPlayhead);
    }
    let starts = timeline.starts();
    let (inputs, input_of) = media_inputs(timeline);
    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
    ];
    args.extend(inputs);
    args.push("-filter_complex".into());
    args.push(
        sound_graph(timeline, &input_of, &starts, loudness)
            .join(";")
            .into(),
    );
    for part in [
        "-map",
        "[outa]",
        "-vn",
        "-ac",
        "2",
        "-ar",
        "48000",
        "-c:a",
        "pcm_s16le",
    ] {
        args.push(part.into());
    }
    args.push(output.as_os_str().to_owned());
    Ok(args)
}

/// Convenience wrapper: plans the full export for a project.
pub fn plan_export(project: &Project, output: PathBuf) -> Result<Vec<OsString>, EditError> {
    let settings = ExportSettings::for_project(project, output);
    ffmpeg_args(&project.timeline, &settings)
}
