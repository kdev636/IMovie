//! Effects: the registry of what can be applied, keyframed parameters, and
//! transitions. The registry is the single source of truth for names, ranges
//! and defaults. Export (FFmpeg) and preview (CPU) both read from it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One keyframe: a value at a time, relative to the start of the clip.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub t: f64,
    pub v: f64,
}

/// A numeric parameter. Without keyframes it is the constant `value`.
/// With keyframes, it interpolates linearly between them and holds at the ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Param {
    pub value: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Keyframe>,
}

impl Param {
    pub fn constant(value: f64) -> Self {
        Self {
            value,
            keys: Vec::new(),
        }
    }

    /// Value at clip-local time `t`.
    pub fn at(&self, t: f64) -> f64 {
        if self.keys.is_empty() {
            return self.value;
        }
        let keys = self.sorted_keys();
        if t <= keys[0].t {
            return keys[0].v;
        }
        for pair in keys.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if t < b.t {
                let span = b.t - a.t;
                if span <= 0.0 {
                    return b.v;
                }
                return a.v + (b.v - a.v) * (t - a.t) / span;
            }
        }
        keys[keys.len() - 1].v
    }

    /// Keyframes sorted by time. Stored order is not trusted.
    pub fn sorted_keys(&self) -> Vec<Keyframe> {
        let mut keys = self.keys.clone();
        keys.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
        keys
    }

    /// Adds or replaces the keyframe at `t` (within 1 ms).
    pub fn set_key(&mut self, t: f64, v: f64) {
        if let Some(k) = self.keys.iter_mut().find(|k| (k.t - t).abs() < 0.001) {
            k.v = v;
        } else {
            self.keys.push(Keyframe { t, v });
            self.keys
                .sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));
        }
    }

    /// FFmpeg expression for this parameter over clip-local time.
    /// `time_var` is the expression for the local time, such as `t` or `(t-3)`.
    pub fn ffmpeg_expr(&self, time_var: &str) -> String {
        if self.keys.is_empty() {
            return format!("{}", self.value);
        }
        let keys = self.sorted_keys();
        let last = keys[keys.len() - 1];
        // Build from the end: each segment chooses its linear interpolation,
        // and times past the last key hold its value.
        let mut expr = format!("{}", last.v);
        for pair in keys.windows(2).rev() {
            let (a, b) = (pair[0], pair[1]);
            let span = (b.t - a.t).max(1e-6);
            let lin = format!(
                "({:.6}+({:.6}-{:.6})*({}-{:.6})/{:.6})",
                a.v, b.v, a.v, time_var, a.t, span
            );
            expr = format!("if(lt({},{:.6}),{},{})", time_var, b.t, lin, expr);
        }
        format!(
            "if(lt({},{:.6}),{:.6},{})",
            time_var, keys[0].t, keys[0].v, expr
        )
    }
}

/// Where an effect may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    /// Applies to picture on any track.
    Video,
    /// Applies to picture on overlay tracks only.
    Overlay,
    /// Applies to sound.
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Color,
    Stylise,
    Motion,
    Keying,
    Sound,
}

#[derive(Debug, Clone, Copy)]
pub struct ParamSpec {
    pub name: &'static str,
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct EffectSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub category: Category,
    pub stage: Stage,
    pub params: &'static [ParamSpec],
}

const fn p(name: &'static str, label: &'static str, min: f64, max: f64, default: f64) -> ParamSpec {
    ParamSpec {
        name,
        label,
        min,
        max,
        default,
    }
}

/// Every effect the editor knows. Order is the order shown in the UI.
pub const REGISTRY: &[EffectSpec] = &[
    EffectSpec {
        id: "emboss",
        name: "Emboss",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "edgedetect",
        name: "Edge outline",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "solarize",
        name: "Solarise",
        category: Category::Color,
        stage: Stage::Video,
        params: &[p("level", "Level (0-255)", 0.0, 255.0, 128.0)],
    },
    EffectSpec {
        id: "threshold",
        name: "Black and white threshold",
        category: Category::Color,
        stage: Stage::Video,
        params: &[p("level", "Level (0-255)", 0.0, 255.0, 128.0)],
    },
    EffectSpec {
        id: "hflip",
        name: "Flip horizontally",
        category: Category::Motion,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "scanlines",
        name: "Scan lines",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("strength", "Strength", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "rgbsplit",
        name: "Colour split",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("offset", "Offset (px)", 0.0, 20.0, 0.0)],
    },
    EffectSpec {
        id: "nightvision",
        name: "Night vision",
        category: Category::Color,
        stage: Stage::Video,
        params: &[p("strength", "Strength", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "letterbox",
        name: "Letterbox bars",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("size", "Bar height (share of frame)", 0.0, 0.25, 0.0)],
    },
    EffectSpec {
        id: "swapchannels",
        name: "Swap red and blue",
        category: Category::Color,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "chorus",
        name: "Chorus",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "flanger",
        name: "Flanger",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "tremolo",
        name: "Tremolo",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("depth", "Depth", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "vibrato",
        name: "Vibrato",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("depth", "Depth", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "bitcrush",
        name: "Bit crush",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("bits", "Bits (16 = off)", 2.0, 16.0, 16.0)],
    },
    EffectSpec {
        id: "muffle",
        name: "Muffled sound",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p(
            "cutoff",
            "Cutoff (Hz, 4000 = off)",
            200.0,
            4000.0,
            4000.0,
        )],
    },
    EffectSpec {
        id: "color",
        name: "Colour correction",
        category: Category::Color,
        stage: Stage::Video,
        params: &[
            p("brightness", "Brightness", -1.0, 1.0, 0.0),
            p("contrast", "Contrast", 0.0, 2.0, 1.0),
            p("saturation", "Saturation", 0.0, 3.0, 1.0),
            p("gamma", "Gamma", 0.1, 4.0, 1.0),
            p("hue", "Hue (degrees)", -180.0, 180.0, 0.0),
        ],
    },
    EffectSpec {
        id: "blur",
        name: "Gaussian blur",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("sigma", "Radius", 0.0, 30.0, 0.0)],
    },
    EffectSpec {
        id: "sharpen",
        name: "Sharpen",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("amount", "Amount", 0.0, 3.0, 0.0)],
    },
    EffectSpec {
        id: "grain",
        name: "Film grain",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("strength", "Strength", 0.0, 100.0, 0.0)],
    },
    EffectSpec {
        id: "vignette",
        name: "Vignette",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("strength", "Strength", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "rotate",
        name: "Rotate",
        category: Category::Motion,
        stage: Stage::Video,
        params: &[p("degrees", "Degrees", -180.0, 180.0, 0.0)],
    },
    EffectSpec {
        id: "mirror",
        name: "Mirror horizontally",
        category: Category::Motion,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "zoom",
        name: "Zoom in",
        category: Category::Motion,
        stage: Stage::Video,
        params: &[p("amount", "Zoom", 1.0, 3.0, 1.0)],
    },
    EffectSpec {
        id: "chroma",
        name: "Chroma key",
        category: Category::Keying,
        stage: Stage::Overlay,
        params: &[
            p("key", "Key colour (0 green, 1 blue, 2 red)", 0.0, 2.0, 0.0),
            p("similarity", "Similarity", 0.01, 0.5, 0.15),
            p("blend", "Edge softness", 0.0, 0.3, 0.05),
        ],
    },
    EffectSpec {
        id: "opacity",
        name: "Opacity",
        category: Category::Keying,
        stage: Stage::Overlay,
        params: &[p("amount", "Opacity", 0.0, 1.0, 1.0)],
    },
    EffectSpec {
        id: "eq",
        name: "Equaliser",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[
            p("bass", "Bass (dB)", -15.0, 15.0, 0.0),
            p("treble", "Treble (dB)", -15.0, 15.0, 0.0),
        ],
    },
    EffectSpec {
        id: "compress",
        name: "Compressor",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("amount", "Amount", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "invert",
        name: "Invert colours",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "sepia",
        name: "Sepia tone",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("strength", "Strength", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "warmth",
        name: "Warm or cool",
        category: Category::Color,
        stage: Stage::Video,
        params: &[p("warmth", "Warmth (-1 cool, 1 warm)", -1.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "posterize",
        name: "Posterise",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("levels", "Levels", 2.0, 16.0, 16.0)],
    },
    EffectSpec {
        id: "pixelate",
        name: "Pixelate",
        category: Category::Stylise,
        stage: Stage::Video,
        params: &[p("block", "Block size (px)", 1.0, 64.0, 1.0)],
    },
    EffectSpec {
        id: "vflip",
        name: "Flip vertically",
        category: Category::Motion,
        stage: Stage::Video,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
    EffectSpec {
        id: "echo",
        name: "Echo",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[
            p("delay", "Delay (ms)", 0.0, 1000.0, 0.0),
            p("decay", "Decay", 0.0, 0.95, 0.5),
        ],
    },
    EffectSpec {
        id: "telephone",
        name: "Telephone voice",
        category: Category::Sound,
        stage: Stage::Audio,
        params: &[p("on", "On (1 = yes)", 0.0, 1.0, 0.0)],
    },
];

pub fn spec(id: &str) -> Option<&'static EffectSpec> {
    REGISTRY.iter().find(|s| s.id == id)
}

/// One transition in the picker. `id` is what a project stores. `xfade` is the
/// FFmpeg transition it maps to. `expr` is the per-pixel expression used by the
/// custom patterns, where `xfade` is "custom".
#[derive(Debug, Clone, Copy)]
pub struct TransitionSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub xfade: &'static str,
    pub expr: Option<&'static str>,
}

const fn built_in(id: &'static str, name: &'static str, group: &'static str) -> TransitionSpec {
    TransitionSpec {
        id,
        name,
        group,
        xfade: id,
        expr: None,
    }
}

const fn pattern(id: &'static str, name: &'static str, expr: &'static str) -> TransitionSpec {
    TransitionSpec {
        id,
        name,
        group: "Pattern",
        xfade: "custom",
        expr: Some(expr),
    }
}

/// Transitions shown in the picker, grouped. 58 are built into FFmpeg's xfade
/// filter and 7 are per-pixel patterns written as xfade expressions.
pub const TRANSITIONS: &[TransitionSpec] = &[
    built_in("fade", "Cross dissolve", "Basic"),
    built_in("dissolve", "Soft dissolve", "Basic"),
    built_in("fadeblack", "Fade through black", "Basic"),
    built_in("fadewhite", "Fade through white", "Basic"),
    built_in("fadegrays", "Fade to grey", "Basic"),
    built_in("fadefast", "Quick fade", "Basic"),
    built_in("fadeslow", "Slow fade", "Basic"),
    built_in("hblur", "Horizontal blur", "Basic"),
    built_in("slideleft", "Slide left", "Slide"),
    built_in("slideright", "Slide right", "Slide"),
    built_in("slideup", "Slide up", "Slide"),
    built_in("slidedown", "Slide down", "Slide"),
    built_in("smoothleft", "Smooth left", "Slide"),
    built_in("smoothright", "Smooth right", "Slide"),
    built_in("smoothup", "Smooth up", "Slide"),
    built_in("smoothdown", "Smooth down", "Slide"),
    built_in("coverleft", "Cover left", "Slide"),
    built_in("coverright", "Cover right", "Slide"),
    built_in("coverup", "Cover up", "Slide"),
    built_in("coverdown", "Cover down", "Slide"),
    built_in("revealleft", "Reveal left", "Slide"),
    built_in("revealright", "Reveal right", "Slide"),
    built_in("revealup", "Reveal up", "Slide"),
    built_in("revealdown", "Reveal down", "Slide"),
    built_in("wipeleft", "Wipe left", "Wipe"),
    built_in("wiperight", "Wipe right", "Wipe"),
    built_in("wipeup", "Wipe up", "Wipe"),
    built_in("wipedown", "Wipe down", "Wipe"),
    built_in("wipetl", "Wipe from top-left", "Wipe"),
    built_in("wipetr", "Wipe from top-right", "Wipe"),
    built_in("wipebl", "Wipe from bottom-left", "Wipe"),
    built_in("wipebr", "Wipe from bottom-right", "Wipe"),
    built_in("hlwind", "Wind left", "Wipe"),
    built_in("hrwind", "Wind right", "Wipe"),
    built_in("vuwind", "Wind up", "Wipe"),
    built_in("vdwind", "Wind down", "Wipe"),
    built_in("circleopen", "Circle open", "Shape"),
    built_in("circleclose", "Circle close", "Shape"),
    built_in("circlecrop", "Circle crop", "Shape"),
    built_in("rectcrop", "Rectangle crop", "Shape"),
    built_in("radial", "Radial sweep", "Shape"),
    built_in("distance", "Distance blend", "Shape"),
    built_in("vertopen", "Vertical open", "Shape"),
    built_in("vertclose", "Vertical close", "Shape"),
    built_in("horzopen", "Horizontal open", "Shape"),
    built_in("horzclose", "Horizontal close", "Shape"),
    built_in("diagtl", "Diagonal from top-left", "Shape"),
    built_in("diagtr", "Diagonal from top-right", "Shape"),
    built_in("diagbl", "Diagonal from bottom-left", "Shape"),
    built_in("diagbr", "Diagonal from bottom-right", "Shape"),
    built_in("hlslice", "Slice left", "Slice"),
    built_in("hrslice", "Slice right", "Slice"),
    built_in("vuslice", "Slice up", "Slice"),
    built_in("vdslice", "Slice down", "Slice"),
    built_in("zoomin", "Zoom in", "Zoom"),
    built_in("squeezeh", "Squeeze horizontal", "Zoom"),
    built_in("squeezev", "Squeeze vertical", "Zoom"),
    built_in("pixelize", "Pixelate", "Zoom"),
    pattern(
        "checker",
        "Checkerboard flip",
        "if(gt(P,0.5*mod(floor(8*X/W)+floor(8*Y/H),2)),B,A)",
    ),
    pattern(
        "ringpulse",
        "Ring pulse",
        "if(gt(hypot(X-W/2,Y-H/2)/hypot(W/2,H/2),1-P),B,A)",
    ),
    pattern("diagsweep", "Diagonal sweep", "if(gt((X+Y)/(W+H),1-P),B,A)"),
    pattern(
        "weave",
        "Weave",
        "if(gt(P,0.25+0.5*(0.5+0.5*sin(6.28318*6*X/W))),B,A)",
    ),
    pattern("shutter", "Shutter blinds", "if(gt(P,mod(10*X/W,1)),B,A)"),
    pattern(
        "tilegrid",
        "Tile grid",
        "if(gt(P,0.25+0.5*mod(floor(4*X/W)+floor(4*Y/H),2)),B,A)",
    ),
    pattern(
        "zigzagrows",
        "Zigzag rows",
        "if(gt(P,0.5*(0.5+0.5*sin(6.28318*4*Y/H))),B,A)",
    ),
    pattern(
        "diamond",
        "Diamond",
        "if(gt(P,(abs(X-W/2)/(W/2)+abs(Y-H/2)/(H/2))/2),B,A)",
    ),
    pattern(
        "hstripes",
        "Horizontal stripes",
        "if(gt(P,mod(Y*6/H,1)),B,A)",
    ),
    pattern("vstripes", "Vertical stripes", "if(gt(P,mod(X*6/W,1)),B,A)"),
    pattern(
        "rings",
        "Ripple rings",
        "if(gt(P,mod(hypot(X-W/2,Y-H/2)/hypot(W/2,H/2)*4,1)),B,A)",
    ),
    pattern(
        "wavecols",
        "Wave columns",
        "if(gt(P,0.5*(0.5+0.5*sin(6.28318*4*X/W))),B,A)",
    ),
    pattern(
        "diagstripes",
        "Diagonal stripes",
        "if(gt(P,mod((X+Y)*5/(W+H),1)),B,A)",
    ),
    pattern(
        "antidiag",
        "Reverse diagonal stripes",
        "if(gt(P,mod((X-Y+H)*5/(W+H),1)),B,A)",
    ),
    pattern(
        "dither",
        "Dither",
        "if(gt(P,mod(X*0.618034+Y*0.755,1)),B,A)",
    ),
    pattern(
        "bricks",
        "Bricks",
        "if(gt(P,0.5*mod(floor(6*X/W)+floor(6*Y/H),2)+0.25*mod(floor(12*Y/H),2)),B,A)",
    ),
    pattern(
        "checkerfine",
        "Fine checker",
        "if(gt(P,0.5*mod(floor(16*X/W)+floor(16*Y/H),2)),B,A)",
    ),
    pattern("cornergrow", "Corner grow", "if(gt(P,max(X/W,Y/H)),B,A)"),
    pattern(
        "cornergrow2",
        "Corner grow from bottom-right",
        "if(gt(P,max(1-(X+0.5)/W,1-(Y+0.5)/H)),B,A)",
    ),
    pattern(
        "wavebands",
        "Wave bands",
        "if(gt(P,0.5+0.25*sin(6.28318*2*X/W)+0.25*sin(6.28318*3*Y/H)),B,A)",
    ),
    pattern("cornerdiag", "Corner diagonal", "if(gt(P,(X/W+Y/H)/2),B,A)"),
];

/// The transition with this id, if the picker offers it.
pub fn transition_spec(id: &str) -> Option<&'static TransitionSpec> {
    TRANSITIONS.iter().find(|t| t.id == id)
}

pub fn transition_known(kind: &str) -> bool {
    transition_spec(kind).is_some()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: String,
    pub duration: f64,
}

/// An effect applied to a clip, with its parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: String,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, Param>,
}

fn enabled_default() -> bool {
    true
}

impl Effect {
    /// A new effect with every parameter at its registry default.
    pub fn new(id: &str) -> Option<Self> {
        let spec = spec(id)?;
        let params = spec
            .params
            .iter()
            .map(|p| (p.name.to_string(), Param::constant(p.default)))
            .collect();
        Some(Self {
            id: id.to_string(),
            enabled: true,
            params,
        })
    }

    /// Constant value of a parameter, or its default when absent.
    pub fn value(&self, name: &str) -> f64 {
        self.params
            .get(name)
            .map(|p| p.value)
            .or_else(|| {
                spec(&self.id)
                    .and_then(|s| s.params.iter().find(|p| p.name == name))
                    .map(|p| p.default)
            })
            .unwrap_or(0.0)
    }

    /// Parameter, with its default if missing.
    pub fn param(&self, name: &str) -> Param {
        match self.params.get(name) {
            Some(p) => p.clone(),
            None => Param::constant(self.value(name)),
        }
    }
}

/// Parameter values are clamped to the registry range when edited.
pub fn clamp_to_spec(id: &str, name: &str, value: f64) -> f64 {
    spec(id)
        .and_then(|s| s.params.iter().find(|p| p.name == name))
        .map(|p| value.clamp(p.min, p.max))
        .unwrap_or(value)
}
