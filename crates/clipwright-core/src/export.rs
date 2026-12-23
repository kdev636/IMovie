//! Export planning. Builds one FFmpeg filtergraph for the whole timeline:
//! main-track clips joined with transitions, overlay tracks composited on top,
//! titles and colour cards generated inline, and audio mixed with fades,
//! per-clip gain and optional loudness normalisation.
//!
//! Arguments are returned as a vector, never a shell string, so file names
//! with spaces or quotes are safe.

use crate::effects::{spec, Effect, Stage};
use crate::project::Project;
use crate::timeline::{Clip, ClipKind, EditError, Timeline};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;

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

    let mut args: Vec<OsString> = vec![
        "-hide_banner".into(),
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-stats".into(),
    ];

    // One input per media clip. Generated clips need no input.
    let mut input_of: Vec<Option<usize>> = vec![None; timeline.clips.len()];
    let mut inputs = 0usize;
    for (i, clip) in timeline.clips.iter().enumerate() {
        if matches!(clip.kind, ClipKind::Media) {
            args.push("-i".into());
            args.push(clip.source.clone().into_os_string());
            input_of[i] = Some(inputs);
            inputs += 1;
        }
    }

    let mut g: Vec<String> = Vec::new();

    // Picture and sound for each main-track clip, labelled v{i} and a{i}.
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
        let afx = join_filters(&clip_audio_filters(clip, dur));
        if matches!(clip.kind, ClipKind::Media) && clip.has_audio {
            let inp = input_of[i].unwrap_or(0);
            g.push(format!(
                "[{inp}:a]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS,\
                 aformat=sample_rates=48000:channel_layouts=stereo{afx}[a{i}]",
                clip.src_in, clip.src_out
            ));
        } else {
            g.push(format!(
                "anullsrc=r=48000:cl=stereo,atrim=duration={dur:.6},asetpts=PTS-STARTPTS{afx}[a{i}]"
            ));
        }
    }

    // Join main clips. Clips joined by a transition form one run, chained with xfade.
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for &i in &main {
        match runs.last_mut() {
            Some(run) if timeline.clips[i].transition_in.is_some() => run.push(i),
            _ => runs.push(vec![i]),
        }
    }
    let mut run_labels: Vec<(String, String)> = Vec::new();
    for (r, run) in runs.iter().enumerate() {
        let first = run[0];
        let mut acc_v = format!("v{first}");
        let mut acc_a = format!("a{first}");
        let mut len = timeline.clips[first].duration();
        for &j in &run[1..] {
            let tr =
                timeline.clips[j]
                    .transition_in
                    .clone()
                    .unwrap_or(crate::effects::Transition {
                        kind: "fade".into(),
                        duration: 0.0,
                    });
            let d = tr.duration;
            let offset = (len - d).max(0.0);
            let nv = format!("xv{j}");
            let na = format!("xa{j}");
            g.push(format!(
                "[{acc_v}][v{j}]xfade=transition={}:duration={d:.6}:offset={offset:.6}[{nv}]",
                tr.kind
            ));
            g.push(format!("[{acc_a}][a{j}]acrossfade=d={d:.6}[{na}]"));
            acc_v = nv;
            acc_a = na;
            len += timeline.clips[j].duration() - d;
        }
        let (rv, ra) = (format!("rv{r}"), format!("ra{r}"));
        g.push(format!("[{acc_v}]null[{rv}]"));
        g.push(format!("[{acc_a}]anull[{ra}]"));
        run_labels.push((rv, ra));
    }
    let mut concat_in = String::new();
    for (rv, ra) in &run_labels {
        let _ = write!(concat_in, "[{rv}][{ra}]");
    }
    g.push(format!(
        "{concat_in}concat=n={}:v=1:a=1[mainv][maina]",
        run_labels.len()
    ));

    // Overlay tracks: lower tracks first so higher tracks sit on top.
    let mut overlays: Vec<usize> = timeline
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.track > 0)
        .map(|(i, _)| i)
        .collect();
    overlays.sort_by_key(|&i| (timeline.clips[i].track, i));

    let mut base = "mainv".to_string();
    let mut mix_audio: Vec<String> = vec!["maina".to_string()];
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

        if matches!(clip.kind, ClipKind::Media) && clip.has_audio {
            let inp = input_of[i].unwrap_or(0);
            let delay = (start * 1000.0).round() as i64;
            let afx = join_filters(&clip_audio_filters(clip, dur));
            g.push(format!(
                "[{inp}:a]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS,\
                 aformat=sample_rates=48000:channel_layouts=stereo{afx},adelay={delay}:all=1[oa{i}]",
                clip.src_in, clip.src_out
            ));
            mix_audio.push(format!("oa{i}"));
        }
    }

    // Final video label.
    g.push(format!("[{base}]null[outv]"));

    // Sound: mix main audio with any overlay audio, then optional loudness normalisation.
    if mix_audio.len() == 1 {
        g.push("[maina]anull[mixa]".into());
    } else {
        let mut ins = String::new();
        for label in &mix_audio {
            let _ = write!(ins, "[{label}]");
        }
        g.push(format!(
            "{ins}amix=inputs={}:duration=first:dropout_transition=0:normalize=0[mixa]",
            mix_audio.len()
        ));
    }
    match settings.loudness {
        Some(lufs) => g.push(format!("[mixa]loudnorm=I={lufs:.1}:TP=-1.5:LRA=11[outa]")),
        None => g.push("[mixa]anull[outa]".into()),
    }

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

/// Convenience wrapper: plans the full export for a project.
pub fn plan_export(project: &Project, output: PathBuf) -> Result<Vec<OsString>, EditError> {
    let settings = ExportSettings::for_project(project, output);
    ffmpeg_args(&project.timeline, &settings)
}
