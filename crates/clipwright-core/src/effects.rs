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
];

pub fn spec(id: &str) -> Option<&'static EffectSpec> {
    REGISTRY.iter().find(|s| s.id == id)
}

/// Transition kinds, named as FFmpeg's xfade filter names them.
pub const TRANSITIONS: &[(&str, &str)] = &[
    ("fade", "Cross dissolve"),
    ("fadeblack", "Fade through black"),
    ("wipeleft", "Wipe left"),
    ("wiperight", "Wipe right"),
    ("slideleft", "Slide left"),
    ("slideright", "Slide right"),
    ("circleopen", "Circle open"),
    ("pixelize", "Pixelate"),
];

pub fn transition_known(kind: &str) -> bool {
    TRANSITIONS.iter().any(|(k, _)| *k == kind)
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
