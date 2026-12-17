// ============================================================================
// Trust — SPH Fluid Engine (2D Smoothed Particle Hydrodynamics)
// ============================================================================
// Ports WebGLWaterStream.js physics into native Rust.
// Supports presets: water, slime, lava, sand, goo via config tuning.

use std::collections::HashMap;
use crate::types::Hitbox;

// ---------------------------------------------------------------------------
// Per-engine LCG RNG (avoids the time-based xorshift collision issue)
// ---------------------------------------------------------------------------
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed.max(1) }
    }
    pub fn next_f32(&mut self) -> f32 {
        // LCG: Knuth's constants
        self.state = self.state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        // Top 32 bits as the output word. (Previously shifted by 33, keeping
        // only 31 bits while still dividing by u32::MAX — that silently
        // capped every output at ~0.5, so every "(r - 0.5) * spread" idiom
        // anywhere in fluid/fire was always <= 0: a hard bias toward
        // left/up instead of a true centered spread.)
        ((self.state >> 32) as u32 as f32) / (u32::MAX as f32)
    }
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct SphConfig {
    pub particle_count: usize,
    /// Smoothing radius in pixels
    pub h: f32,
    pub rest_density: f32,
    /// Pressure stiffness
    pub pressure_k: f32,
    /// Viscosity coefficient
    pub viscosity: f32,
    /// Pixels/frame² downward (use negative for upward/fire-like)
    pub gravity: f32,
    pub duration_ms: f32,
    /// Base color [0–1]
    pub color: [f32; 3],
    /// Highlight / inner color [0–1]
    pub color2: [f32; 3],
    pub color_a: f32,
    pub color2_a: f32,
    /// % of particles that pass through hitbox vs slide around
    pub drip_through_percent: f32,
    /// Splash (0 to 1): how lively the water is (FLIP's share; see liquid)
    pub splash: f32,
    /// Cling: how hard the avatar holds water to it (pixels/frame²)
    pub cling: f32,
    /// Skin drag: the share of its speed water running over the avatar
    /// loses each frame
    pub skin_drag: f32,
    /// Pressure (0 to 1.8): 1 water that can't be squeezed, less squishy,
    /// more springy (see liquid::Settings)
    pub pressure: f32,
    /// Resolution (0.5 to 4): how many of the liquid's drops make one of the
    /// redeem's, against the default. More: finer, sheets and thin streams
    /// stay whole; costs more
    pub resolution: f32,
    /// Surface tension (0 to 3): how hard the water holds together
    pub tension: f32,
    /// Spawn spread width in pixels
    pub fluid_width: f32,
    /// Expanding beam cone spread width in pixels at target
    pub cone_spread: f32,
    /// "grid" = arc toward target  |  "top" = falls from above
    pub stream_mode: String,
    /// Overall travel speed multiplier — separate from gravity (arc shape
    /// only) and viscosity (drag after emission only). 1.0 = normal.
    pub stream_speed: f32,
    /// Optional Screen Shake fired at stream start (no discrete "impact" here).
    pub shake: crate::physics::ShakeConfig,
    /// Optional avatar reaction fired at stream start (see `shake` above — same reasoning).
    pub impact_reaction: crate::physics::ImpactReactionConfig,
    /// When true, settled/dripping particles never fade or shrink away — lets
    /// water actually accumulate and stay put (e.g. filling a cup/recipient)
    /// instead of every particle dissolving a few seconds after landing.
    pub no_decay: bool,
    /// The target is a container (a jar's mask): its solid pixels are walls
    /// and floor, drops pile up inside it and move with it
    pub contain: bool,
    /// A drop's radius in the liquid (how near a wall comes, half the spacing
    /// of water at rest), times its size × the blob size × 0.25 (`edge`)
    pub contain_edge: f32,
    /// How far the drops keep from a mask's edge, on the same scale as
    /// `contain_edge` (None: the same as it)
    pub wall_gap: Option<f32>,
    /// In a container: another target its drops land on too (the avatar in
    /// the jar), but `drip_through_percent` of them pass over it (in front
    /// of it). The container's own walls hold every drop.
    pub contain_also: Option<String>,
    /// Per-redeem metaball rendering look (texture/scale/refraction/edge
    /// style/blob size) — see `WaterVisualSettings`.
    pub water_visual: WaterVisualSettings,
    /// Optional redeem key or name associating this fluid stream with a specific redeem
    pub redeem_key: Option<String>,
    /// Optional sound to play on contact with target or ground (e.g. splash, splat, sizzle)
    pub contact_sound: Option<String>,
    /// Cooldown between contact sound triggers in milliseconds (debounces high-frequency particle hits)
    pub contact_sound_cooldown_ms: f32,
    /// When true, only plays contact sound on the very first contact of the stream
    pub contact_sound_first_only: bool,
    /// Whether contact sound triggers when fluid hits canvas ground
    pub contact_sound_on_ground: bool,
}

impl Default for SphConfig {
    fn default() -> Self {
        Self {
            particle_count: 120,
            h: 18.0,
            rest_density: 1.0,
            pressure_k: 200.0,
            viscosity: 0.5,
            gravity: 0.8,
            duration_ms: 6000.0,
            color: [0.0, 0.667, 1.0],
            color2: [0.392, 0.824, 1.0],
            color_a: 0.95,
            color2_a: 0.85,
            drip_through_percent: 50.0,
            splash: 0.95,
            cling: 0.3,
            skin_drag: 0.12,
            pressure: 1.0,
            resolution: 1.0,
            tension: 1.0,
            fluid_width: 30.0,
            cone_spread: 30.0,
            stream_mode: "grid".to_string(),
            stream_speed: 1.0,
            shake: crate::physics::ShakeConfig::default(),
            impact_reaction: crate::physics::ImpactReactionConfig::default(),
            no_decay: false,
            contain: false,
            contain_edge: 0.45,
            wall_gap: None,
            contain_also: None,
            water_visual: WaterVisualSettings::default(),
            redeem_key: None,
            contact_sound: None,
            contact_sound_cooldown_ms: 120.0,
            contact_sound_first_only: false,
            contact_sound_on_ground: true,
        }
    }
}

/// Per-redeem metaball rendering look. Carried from `SphConfig` (parsed from
/// the redeem's own saved JSON — see `RedeemConfig` in studio_app.rs) into
/// the render layer via a small process-wide registry: the flat particle
/// export buffer only has room for plain floats per particle, so each engine
/// registers its settings once at spawn time and bakes the resulting index
/// into every one of its particles (see `fill_render_buf`) — the renderer
/// (obs_source.rs) resolves that index back into these settings, and groups
/// particles by (color, index) instead of just color, so two simultaneous
/// streams with different textures/settings never bleed into each other.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterVisualSettings {
    pub texture_path: Option<String>,
    pub texture_scale: f32,
    /// Pixels/second the water texture drifts downward — see the
    /// hardcoded-then-slider fix in filters/metaball.effect.
    pub texture_scroll_speed: f32,
    pub refraction_enabled: bool,
    pub refraction_strength: f32,
    pub round_edge: bool,
    pub metaball_size: f32,
    /// An opaque liquid (milk, paint): its own colour only, nothing of the
    /// scene behind it showing through (`waterOpaque`)
    pub opaque: bool,
    /// The colour its shaded side turns to (`shadowR/G/B`, 0-255), instead
    /// of its own colour darkened
    pub shadow: Option<[f32; 3]>,
    /// The field inside water at rest (set by its engine, see
    /// `rest_fullness`): the renderer's measure of how thick it is
    pub fullness: f32,
}

impl Default for WaterVisualSettings {
    fn default() -> Self {
        Self {
            texture_path: None,
            texture_scale: 160.0,
            texture_scroll_speed: 12.0,
            refraction_enabled: true,
            refraction_strength: 350.0,
            round_edge: false,
            metaball_size: 9.5,
            opaque: false,
            shadow: None,
            fullness: 2.5,
        }
    }
}

static WATER_VISUAL_REGISTRY: std::sync::LazyLock<parking_lot::Mutex<Vec<WaterVisualSettings>>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(Vec::new()));

/// Registers a copy of `settings`, returning an index that can round-trip
/// through the particle export buffer as a plain `f32` (see `water_visual_settings`).
pub fn register_water_visual_settings(settings: WaterVisualSettings) -> u32 {
    let mut reg = WATER_VISUAL_REGISTRY.lock();
    // Reuse an existing entry if one already matches exactly, so a long
    // session re-triggering the same redeem over and over doesn't grow this
    // registry unboundedly.
    if let Some(idx) = reg.iter().position(|s| *s == settings) {
        return idx as u32;
    }
    reg.push(settings);
    (reg.len() - 1) as u32
}

/// The renderer's field inside water at rest: drops `edge` of their drawn
/// radius apart (a hexagonal pack), each adding (1 - d²)³ out to its drawn
/// radius (filters/metaball.effect's kernel)
/// How far a drop's kernel reaches, in its drawn radii: the surface (where
/// the field is the shader's threshold) then sits about where the drawn
/// drops' edges are
pub const SURFACE_REACH: f32 = 1.35;

pub fn rest_fullness(edge: f32) -> f32 {
    let s = edge.max(0.15);
    let rows = (1.0 / (s * 0.866)).ceil() as i32 + 1;
    let mut sum = 0.0f32;
    for row in -rows..=rows {
        let y = row as f32 * s * 0.866;
        let shift = if row.rem_euclid(2) == 1 { s * 0.5 } else { 0.0 };
        for col in -rows - 1..=rows + 1 {
            let x = col as f32 * s + shift;
            let d2 = x * x + y * y;
            if d2 < 1.0 {
                sum += (1.0 - d2).powi(3);
            }
        }
    }
    sum
}

pub fn water_visual_settings(idx: u32) -> Option<WaterVisualSettings> {
    WATER_VISUAL_REGISTRY.lock().get(idx as usize).cloned()
}

fn parse_hex_color(s: &str) -> Option<([f32; 3], Option<f32>)> {
    let clean = s.trim().trim_start_matches('#');
    if clean.len() == 6 {
        let r = u8::from_str_radix(&clean[0..2], 16).ok()? as f32 / 255.0;
        let g = u8::from_str_radix(&clean[2..4], 16).ok()? as f32 / 255.0;
        let b = u8::from_str_radix(&clean[4..6], 16).ok()? as f32 / 255.0;
        Some(([r, g, b], None))
    } else if clean.len() == 8 {
        let r = u8::from_str_radix(&clean[0..2], 16).ok()? as f32 / 255.0;
        let g = u8::from_str_radix(&clean[2..4], 16).ok()? as f32 / 255.0;
        let b = u8::from_str_radix(&clean[4..6], 16).ok()? as f32 / 255.0;
        let a = u8::from_str_radix(&clean[6..8], 16).ok()? as f32 / 255.0;
        Some(([r, g, b], Some(a)))
    } else {
        None
    }
}

fn parse_color_value(val: &serde_json::Value) -> Option<([f32; 3], Option<f32>)> {
    if let Some(s) = val.as_str() {
        parse_hex_color(s)
    } else if let Some(arr) = val.as_array() {
        if arr.len() >= 3 {
            let r_val = arr[0].as_f64()? as f32;
            let g_val = arr[1].as_f64()? as f32;
            let b_val = arr[2].as_f64()? as f32;
            let max_val = r_val.max(g_val).max(b_val);
            let scale = if max_val > 1.0 { 255.0 } else { 1.0 };
            let r = (r_val / scale).clamp(0.0, 1.0);
            let g = (g_val / scale).clamp(0.0, 1.0);
            let b = (b_val / scale).clamp(0.0, 1.0);
            let a = if arr.len() >= 4 {
                let a_val = arr[3].as_f64()? as f32;
                Some(if a_val > 1.0 { (a_val / 255.0).clamp(0.0, 1.0) } else { a_val.clamp(0.0, 1.0) })
            } else {
                None
            };
            Some(([r, g, b], a))
        } else {
            None
        }
    } else {
        None
    }
}

impl SphConfig {
    /// Parse from a flat key=value map produced by JSON decoding on the Lua side
    pub fn from_json_map(m: &HashMap<String, serde_json::Value>) -> Self {
        // 1. Check for nested material object if present
        let mat_obj = m.get("material").and_then(|v| v.as_object());

        let preset_str = mat_obj
            .and_then(|mat| mat.get("preset").and_then(|v| v.as_str()))
            .or_else(|| m.get("preset").or_else(|| m.get("fluidPreset")).and_then(|v| v.as_str()));

        let mut c = if let Some(p_str) = preset_str {
            Self::preset(p_str)
        } else {
            Self::default()
        };

        // 2. Parse general fluid properties (supporting camelCase & snake_case Lua aliases)
        if let Some(v) = m.get("fluidCount")
            .or_else(|| m.get("particle_count"))
            .or_else(|| m.get("particleCount"))
            .or_else(|| m.get("fluid_count"))
            .or_else(|| m.get("count"))
            .or_else(|| m.get("particles"))
            .and_then(|v| v.as_f64())
        {
            c.particle_count = (v as usize).max(1);
        }

        // Capped at 20 — matches the Studio slider's max, and keeps old saved
        // redeems (from before that cap existed) from loading a much larger
        // particle size than is now allowed.
        if let Some(v) = m.get("fluidRadius")
            .or_else(|| m.get("fluid_radius"))
            .or_else(|| m.get("particleRadius"))
            .or_else(|| m.get("particle_radius"))
            .or_else(|| m.get("radius"))
            .or_else(|| m.get("h"))
            .and_then(|v| v.as_f64())
        {
            c.h = (v as f32).clamp(1.0, 20.0);
        }

        if let Some(v) = m.get("rest_density")
            .or_else(|| m.get("restDensity"))
            .or_else(|| m.get("density"))
            .and_then(|v| v.as_f64())
        {
            c.rest_density = v as f32;
        }

        if let Some(v) = m.get("pressure_k")
            .or_else(|| m.get("pressureK"))
            .or_else(|| m.get("stiffness"))
            .or_else(|| m.get("pressure"))
            .and_then(|v| v.as_f64())
        {
            c.pressure_k = v as f32;
        }

        if let Some(v) = m.get("fluidViscosity")
            .or_else(|| m.get("fluid_viscosity"))
            .or_else(|| m.get("viscosity"))
            .and_then(|v| v.as_f64())
        {
            c.viscosity = (v as f32).clamp(0.01, 3.0);
        }

        if let Some(v) = m.get("fluidGravity")
            .or_else(|| m.get("fluid_gravity"))
            .or_else(|| m.get("gravity"))
            .and_then(|v| v.as_f64())
        {
            c.gravity = v as f32;
        }

        if let Some(v) = m.get("fluidDuration")
            .or_else(|| m.get("fluid_duration"))
            .or_else(|| m.get("duration_ms"))
            .or_else(|| m.get("durationMs"))
            .or_else(|| m.get("duration"))
            .and_then(|v| v.as_f64())
        {
            // If specified in seconds (e.g. 3.5), convert to milliseconds
            c.duration_ms = if v > 0.0 && v < 50.0 { (v * 1000.0) as f32 } else { v as f32 };
        }

        if let Some(v) = m.get("waterSplash").or_else(|| m.get("water_splash")).and_then(|v| v.as_f64()) {
            c.splash = (v as f32).clamp(0.0, 0.99);
        }
        if let Some(v) = m.get("waterCling").or_else(|| m.get("water_cling")).and_then(|v| v.as_f64()) {
            c.cling = (v as f32).clamp(0.0, 2.0);
        }
        if let Some(v) = m.get("waterSkinDrag").or_else(|| m.get("water_skin_drag")).and_then(|v| v.as_f64()) {
            c.skin_drag = (v as f32).clamp(0.0, 1.0);
        }

        if let Some(v) = m.get("waterPressure").or_else(|| m.get("water_pressure")).and_then(|v| v.as_f64()) {
            c.pressure = (v as f32).clamp(0.0, 1.8);
        }
        if let Some(v) = m.get("waterTension").or_else(|| m.get("water_tension")).and_then(|v| v.as_f64()) {
            c.tension = (v as f32).clamp(0.0, 3.0);
        }
        if let Some(v) = m.get("waterResolution").or_else(|| m.get("water_resolution")).and_then(|v| v.as_f64()) {
            c.resolution = (v as f32).clamp(0.5, 4.0);
        }

        if let Some(v) = m.get("dripThroughPercent")
            .or_else(|| m.get("drip_through_percent"))
            .or_else(|| m.get("dripThrough"))
            .or_else(|| m.get("drip_through"))
            .or_else(|| m.get("drip"))
            .and_then(|v| v.as_f64())
        {
            c.drip_through_percent = (v as f32).clamp(0.0, 100.0);
        }

        if let Some(v) = m.get("fluidWidth")
            .or_else(|| m.get("fluid_width"))
            .or_else(|| m.get("fluidSpread"))
            .or_else(|| m.get("fluid_spread"))
            .or_else(|| m.get("spread"))
            .or_else(|| m.get("generatorSpread"))
            .and_then(|v| v.as_f64())
        {
            c.fluid_width = v as f32;
        }

        if let Some(v) = m.get("coneSpread")
            .or_else(|| m.get("cone_spread"))
            .or_else(|| m.get("fluidConeSpread"))
            .or_else(|| m.get("fluid_cone_spread"))
            .or_else(|| m.get("beamSpread"))
            .and_then(|v| v.as_f64())
        {
            c.cone_spread = v as f32;
        }

        if let Some(v) = m.get("streamMode")
            .or_else(|| m.get("stream_mode"))
            .or_else(|| m.get("mode"))
            .and_then(|v| v.as_str())
        {
            c.stream_mode = v.to_string();
        }

        if let Some(v) = m.get("streamSpeed")
            .or_else(|| m.get("stream_speed"))
            .or_else(|| m.get("speed"))
            .and_then(|v| v.as_f64())
        {
            c.stream_speed = v as f32;
        }

        if let Some(v) = m.get("noDecay")
            .or_else(|| m.get("no_decay"))
            .and_then(|v| v.as_bool())
        {
            c.no_decay = v;
        }
        if let Some(v) = m.get("contain").and_then(|v| v.as_bool()) {
            c.contain = v;
        }
        if let Some(v) = m.get("also_hit").or_else(|| m.get("contain_also")).and_then(|v| v.as_str()) {
            c.contain_also = (!v.is_empty()).then(|| v.to_string());
        }
        if let Some(v) = m.get("edge").or_else(|| m.get("contain_edge")).and_then(|v| v.as_f64()) {
            c.contain_edge = (v as f32).clamp(0.0, 5.0);
        }
        if let Some(v) = m.get("waterWallGap").or_else(|| m.get("water_wall_gap")).and_then(|v| v.as_f64()) {
            c.wall_gap = Some((v as f32).clamp(0.0, 5.0));
        }

        // 3. Metaball visual look properties
        if let Some(v) = m.get("waterTexturePath")
            .or_else(|| m.get("water_texture_path"))
            .or_else(|| m.get("texturePath"))
            .or_else(|| m.get("texture_path"))
            .or_else(|| m.get("texture"))
            .and_then(|v| v.as_str())
        {
            c.water_visual.texture_path = Some(v.to_string());
        }

        if let Some(v) = m.get("waterTextureScale")
            .or_else(|| m.get("water_texture_scale"))
            .or_else(|| m.get("textureScale"))
            .or_else(|| m.get("texture_scale"))
            .and_then(|v| v.as_f64())
        {
            c.water_visual.texture_scale = v as f32;
        }

        if let Some(v) = m.get("waterTextureScrollSpeed")
            .or_else(|| m.get("water_texture_scroll_speed"))
            .or_else(|| m.get("textureScrollSpeed"))
            .or_else(|| m.get("texture_scroll_speed"))
            .or_else(|| m.get("scrollSpeed"))
            .or_else(|| m.get("scroll_speed"))
            .and_then(|v| v.as_f64())
        {
            c.water_visual.texture_scroll_speed = v as f32;
        }

        if let Some(v) = m.get("waterRefractionEnabled")
            .or_else(|| m.get("water_refraction_enabled"))
            .or_else(|| m.get("refractionEnabled"))
            .or_else(|| m.get("refraction_enabled"))
            .or_else(|| m.get("refraction"))
            .and_then(|v| v.as_bool())
        {
            c.water_visual.refraction_enabled = v;
        }

        if let Some(v) = m.get("waterRefractionStrength")
            .or_else(|| m.get("water_refraction_strength"))
            .or_else(|| m.get("refractionStrength"))
            .or_else(|| m.get("refraction_strength"))
            .or_else(|| m.get("refractStrength"))
            .or_else(|| m.get("refract_strength"))
            .and_then(|v| v.as_f64())
        {
            c.water_visual.refraction_strength = v as f32;
        }

        if let Some(v) = m.get("waterOpaque").or_else(|| m.get("opaque")).and_then(|v| v.as_bool()) {
            c.water_visual.opaque = v;
        }
        {
            let channel = |k: &str| m.get(k).and_then(|v| v.as_f64()).map(|v| if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 });
            if let (Some(r), Some(g), Some(b)) = (channel("shadowR"), channel("shadowG"), channel("shadowB")) {
                c.water_visual.shadow = Some([r, g, b]);
            }
        }

        if let Some(v) = m.get("waterRoundEdge")
            .or_else(|| m.get("water_round_edge"))
            .or_else(|| m.get("roundEdge"))
            .or_else(|| m.get("round_edge"))
            .and_then(|v| v.as_bool())
        {
            c.water_visual.round_edge = v;
        }

        if let Some(v) = m.get("waterMetaballSize")
            .or_else(|| m.get("water_metaball_size"))
            .or_else(|| m.get("metaballSize"))
            .or_else(|| m.get("metaball_size"))
            .or_else(|| m.get("blobSize"))
            .or_else(|| m.get("blob_size"))
            .and_then(|v| v.as_f64())
        {
            c.water_visual.metaball_size = v as f32;
        }

        // 4. Contact Sound properties
        if let Some(v) = m.get("contactSound")
            .or_else(|| m.get("contact_sound"))
            .or_else(|| m.get("contactSoundPath"))
            .or_else(|| m.get("contact_sound_path"))
            .or_else(|| m.get("collisionSound"))
            .or_else(|| m.get("collision_sound"))
            .or_else(|| m.get("collisionSoundPath"))
            .or_else(|| m.get("collision_sound_path"))
            .or_else(|| m.get("onContactSound"))
            .or_else(|| m.get("on_contact_sound"))
            .or_else(|| m.get("impactSound"))
            .or_else(|| m.get("impact_sound"))
            .and_then(|v| v.as_str())
        {
            if !v.is_empty() {
                c.contact_sound = Some(v.to_string());
            }
        }

        if let Some(v) = m.get("contactSoundCooldownMs")
            .or_else(|| m.get("contact_sound_cooldown_ms"))
            .or_else(|| m.get("contactSoundCooldown"))
            .or_else(|| m.get("contact_sound_cooldown"))
            .or_else(|| m.get("collisionSoundCooldown"))
            .or_else(|| m.get("collision_sound_cooldown"))
            .or_else(|| m.get("soundCooldown"))
            .or_else(|| m.get("sound_cooldown"))
            .or_else(|| m.get("cooldown"))
            .and_then(|v| v.as_f64())
        {
            c.contact_sound_cooldown_ms = (v as f32).max(20.0);
        }

        if let Some(v) = m.get("contactSoundFirstOnly")
            .or_else(|| m.get("contact_sound_first_only"))
            .or_else(|| m.get("firstContactOnly"))
            .or_else(|| m.get("first_contact_only"))
            .or_else(|| m.get("firstOnly"))
            .or_else(|| m.get("first_only"))
            .and_then(|v| v.as_bool())
        {
            c.contact_sound_first_only = v;
        }

        if let Some(v) = m.get("contactSoundOnGround")
            .or_else(|| m.get("contact_sound_on_ground"))
            .or_else(|| m.get("groundContactSound"))
            .or_else(|| m.get("ground_contact_sound"))
            .or_else(|| m.get("soundOnGround"))
            .or_else(|| m.get("sound_on_ground"))
            .and_then(|v| v.as_bool())
        {
            c.contact_sound_on_ground = v;
        }

        // 5. Encapsulated Material Block — a coarse-grained bundle snapshotted
        // whenever a preset was last applied (see RedeemConfig::apply_fluid_preset).
        // Now that there's just one fluid type with one live color picker, this
        // is stale historical data, not the user's current intent — it must be
        // applied BEFORE (so it's overridden by) the flat color fields below.
        if let Some(mat) = mat_obj {
            if let Some(bc) = mat.get("baseColor").and_then(|v| v.as_array()) {
                if bc.len() >= 3 {
                    c.color[0] = bc[0].as_f64().unwrap_or(0.0) as f32 / 255.0;
                    c.color[1] = bc[1].as_f64().unwrap_or(0.0) as f32 / 255.0;
                    c.color[2] = bc[2].as_f64().unwrap_or(0.0) as f32 / 255.0;
                }
                if bc.len() >= 4 {
                    c.color_a = bc[3].as_f64().unwrap_or(0.95) as f32;
                }
            }
            if let Some(ba) = mat.get("baseAlpha").and_then(|v| v.as_f64()) {
                c.color_a = ba as f32;
            }
            if let Some(sc) = mat.get("secondaryColor").and_then(|v| v.as_array()) {
                if sc.len() >= 3 {
                    c.color2[0] = sc[0].as_f64().unwrap_or(0.0) as f32 / 255.0;
                    c.color2[1] = sc[1].as_f64().unwrap_or(0.0) as f32 / 255.0;
                    c.color2[2] = sc[2].as_f64().unwrap_or(0.0) as f32 / 255.0;
                }
                if sc.len() >= 4 {
                    c.color2_a = sc[3].as_f64().unwrap_or(0.90) as f32;
                }
            }
            if let Some(sa) = mat.get("secondaryAlpha").and_then(|v| v.as_f64()) {
                c.color2_a = sa as f32;
            }
        }

        // 6. Direct color array or hex parsing (Lua tables: color = {0, 0.5, 1.0} or color = "#0088ff")
        if let Some(val) = m.get("color").or_else(|| m.get("baseColor")).or_else(|| m.get("base_color")) {
            if let Some((rgb, alpha_opt)) = parse_color_value(val) {
                c.color = rgb;
                if let Some(a) = alpha_opt {
                    c.color_a = a;
                }
            }
        }
        if let Some(val) = m.get("color2").or_else(|| m.get("secondaryColor")).or_else(|| m.get("secondary_color")).or_else(|| m.get("highlightColor")) {
            if let Some((rgb, alpha_opt)) = parse_color_value(val) {
                c.color2 = rgb;
                if let Some(a) = alpha_opt {
                    c.color2_a = a;
                }
            }
        }

        // 7. Flat color / channel overrides — supports 0..1 floats and 0..255 ints
        if let Some(v) = m.get("colorR").or_else(|| m.get("color_r")).and_then(|v| v.as_f64()) {
            c.color[0] = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("colorG").or_else(|| m.get("color_g")).and_then(|v| v.as_f64()) {
            c.color[1] = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("colorB").or_else(|| m.get("color_b")).and_then(|v| v.as_f64()) {
            c.color[2] = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("colorA")
            .or_else(|| m.get("color_a"))
            .or_else(|| m.get("alpha"))
            .or_else(|| m.get("baseAlpha"))
            .or_else(|| m.get("base_alpha"))
            .and_then(|v| v.as_f64())
        {
            c.color_a = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("color2R").or_else(|| m.get("color2_r")).and_then(|v| v.as_f64()) {
            c.color2[0] = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("color2G").or_else(|| m.get("color2_g")).and_then(|v| v.as_f64()) {
            c.color2[1] = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("color2B").or_else(|| m.get("color2_b")).and_then(|v| v.as_f64()) {
            c.color2[2] = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }
        if let Some(v) = m.get("color2A")
            .or_else(|| m.get("color2_a"))
            .or_else(|| m.get("alpha2"))
            .or_else(|| m.get("secondaryAlpha"))
            .or_else(|| m.get("secondary_alpha"))
            .and_then(|v| v.as_f64())
        {
            c.color2_a = if v > 1.0 { (v as f32 / 255.0).clamp(0.0, 1.0) } else { v as f32 };
        }

        c.shake = crate::physics::parse_shake_config(m);
        c.impact_reaction = crate::physics::ImpactReactionConfig::parse(m.get("impactReactions"));
        c.redeem_key = m.get("redeem_key")
            .or_else(|| m.get("redeemKey"))
            .or_else(|| m.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        c
    }

    /// Named presets
    pub fn preset(name: &str) -> Self {
        let mut c = Self::default();
        match name {
            "gold" | "metal" => {
                c.viscosity = 0.70;
                c.gravity = 0.90;
                c.color = [0.92, 0.72, 0.18];
                c.color_a = 0.98;
                c.color2 = [1.0, 0.95, 0.65];
                c.color2_a = 0.98;
            }
            "glass" => {
                c.viscosity = 0.50;
                c.gravity = 0.80;
                c.color = [0.25, 0.78, 0.95];
                c.color_a = 0.75;
                c.color2 = [0.60, 0.92, 1.0];
                c.color2_a = 0.85;
                c.water_visual.texture_path = Some(crate::paths::texture("smooth_deformed_glass.png"));
                c.water_visual.texture_scale = 180.0;
                c.water_visual.texture_scroll_speed = 18.0;
                c.water_visual.refraction_enabled = true;
                c.water_visual.refraction_strength = 350.0;
            }
            "chemical" | "acid" => {
                c.viscosity = 0.40;
                c.gravity = 0.85;
                c.color = [0.04, 0.90, 0.25];
                c.color_a = 0.92;
                c.color2 = [0.72, 1.0, 0.12];
                c.color2_a = 0.90;
            }
            "milk" => {
                c.viscosity = 0.65;
                c.gravity = 0.85;
                c.color = [0.96, 0.96, 0.94];
                c.color_a = 0.98;
                c.color2 = [1.0, 1.0, 1.0];
                c.color2_a = 0.98;
            }
            "slime" => {
                c.viscosity = 0.85;
                c.pressure_k = 80.0;
                c.gravity = 0.6;
                c.color = [0.12, 0.78, 0.15];
                c.color_a = 0.95;
                c.color2 = [0.47, 1.0, 0.24];
                c.color2_a = 0.90;
            }
            "lava" => {
                c.viscosity = 0.90;
                c.pressure_k = 150.0;
                c.gravity = 0.7;
                c.color = [1.0, 0.24, 0.0];
                c.color_a = 0.98;
                c.color2 = [1.0, 0.78, 0.08];
                c.color2_a = 0.95;
            }
            "sand" => {
                c.viscosity = 0.3;
                c.pressure_k = 400.0;
                c.gravity = 1.2;
                c.color = [0.75, 0.59, 0.35];
                c.color_a = 0.95;
                c.color2 = [0.90, 0.78, 0.55];
                c.color2_a = 0.90;
                c.fluid_width = 50.0;
            }
            "blood" => {
                c.viscosity = 0.75;
                c.pressure_k = 120.0;
                c.gravity = 0.8;
                c.color = [0.63, 0.0, 0.06];
                c.color_a = 0.95;
                c.color2 = [0.90, 0.08, 0.12];
                c.color2_a = 0.90;
            }
            _ => { // water defaults
                c.viscosity = 0.5;
                c.gravity = 0.8;
                c.color = [0.12, 0.55, 0.95];
                c.color_a = 0.90;
                c.color2 = [0.39, 0.82, 1.0];
                c.color2_a = 0.85;
            }
        }
        c
    }
}

// ---------------------------------------------------------------------------
// Drop
// ---------------------------------------------------------------------------
#[derive(Debug, Clone)]
pub struct SphParticle {
    pub x: f32,
    pub y: f32,
    /// Pixels per frame (60 a second)
    pub vx: f32,
    pub vy: f32,
    /// How big it's drawn (its metaball's base size)
    pub size: f32,
    pub is_foam: bool,
    /// It has touched the target (counted, its sound played)
    pub has_collided: bool,
    /// What it does on the avatar: 1 runs down over its front (the
    /// Drip-Through share), 2 meets it and flows round it; in a container,
    /// 3 spilled (it landed outside it: it falls past it)
    pub drip_behavior: u8,
    /// How fast it fades once it fades (per frame)
    pub decay: f32,
    pub life: f32,
    /// Resting on a mask: which (0 the target's, 1 `contain_also`'s) and its
    /// place in the mask's own pixels, so it moves with it
    pub anchor: Option<(u8, f32, f32)>,
    /// Touching a wall or on a body this frame
    pub touching: bool,
}

impl SphParticle {
    /// A drop at (x, y) going (vx, vy), drawn `size` big, meeting the avatar
    pub fn new(x: f32, y: f32, vx: f32, vy: f32, size: f32) -> Self {
        Self { x, y, vx, vy, size, is_foam: false, has_collided: false, drip_behavior: 2, decay: 0.005, life: 1.0, anchor: None, touching: false }
    }
}

// ---------------------------------------------------------------------------
// Fluid Impact Event (For triggering dynamic splash crowns and ripples)
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Copy)]
pub struct FluidImpact {
    pub x: f32,
    pub y: f32,
    pub kind: u8, // 1 = Head/body impact crown, 2 = Ground settling ripple
    pub intensity: f32,
}

/// A frame at 60 a second (ms)
const FRAME_MS: f32 = 1000.0 / 60.0;
/// A container's walls: the share of its speed along them a drop loses each frame
const CONTAINER_FRICTION: f32 = 0.04;
/// The share of its speed a drop loses landing on the avatar's front
const LANDING: f32 = 0.6;
/// The liquid's own resolution: a redeem's drop is split into drops this big
/// when drawn (blob radius, pixels), the same water in all...
const LIQUID_DROP: f32 = 20.0;
/// ...into at most this many each, and never more than this many in all
const MOST_SPLIT: usize = 32;
const LIQUID_BUDGET: usize = 3000;

/// A wall's distance field, kept up to date with its mask (None without one)
fn refresh(slot: &mut Option<crate::liquid::Field>, mask: Option<&crate::tracker::CollisionMask>) {
    let Some(m) = mask else {
        *slot = None;
        return;
    };
    let ok = match slot {
        Some(f) => f.update(m),
        None => {
            *slot = crate::liquid::Field::new(m);
            slot.is_some()
        }
    };
    if !ok {
        *slot = None;
    }
}

// ---------------------------------------------------------------------------
// Engine: a stream of water, its drops a liquid (liquid.rs)
// ---------------------------------------------------------------------------
pub struct SphEngine {
    /// Unique instance ID across all active fluid engines — exported in the
    /// particle buffer so the renderer can isolate each redeem/stream into
    /// its own metaball field and draw pass without cross-contamination.
    pub id: u32,
    pub redeem_key: Option<String>,
    pub particles: Vec<SphParticle>,
    pub config: SphConfig,

    /// Canvas-space start position
    pub start_x: f32,
    pub start_y: f32,

    /// Canvas-space target center
    pub target_x: f32,
    pub target_y: f32,

    pub target_name: String,

    pub elapsed_ms: f32,
    pub emitted_count: usize,
    pub dead: bool,

    pub recent_impacts: Vec<FluidImpact>,

    /// Index into WATER_VISUAL_REGISTRY for this engine's own `water_visual`
    /// settings — baked into every exported particle (see `fill_render_buf`)
    /// so the renderer can resolve them back per particle group.
    visual_settings_idx: u32,

    rng: Rng,

    /// The walls' distance fields: the target's mask, `contain_also`'s
    fields: [Option<crate::liquid::Field>; 2],
    /// Each of the redeem's drops is this many in the liquid (see LIQUID_DROP)
    split: usize,

    /// Debounce timer in milliseconds since contact sound was last played on this stream
    pub contact_sound_timer: f32,
    /// Whether contact sound has triggered at least once (for first-only mode)
    pub has_played_contact_sound: bool,
    /// Its pour was written to the log
    reported: bool,
    /// Total particle impacts on target for this stream
    pub target_contacts: u32,
    /// Total particle impacts on canvas ground for this stream
    pub ground_contacts: u32,
}

impl SphEngine {
    pub fn new(
        id: u32,
        start_x: f32,
        start_y: f32,
        target_x: f32,
        target_y: f32,
        target_name: String,
        config: SphConfig,
        seed: u64,
    ) -> Self {
        let mut visual = config.water_visual.clone();
        visual.fullness = rest_fullness(config.contain_edge / SURFACE_REACH);
        let visual_settings_idx = register_water_visual_settings(visual);
        let redeem_key = config.redeem_key.clone();
        // The redeem's drop, drawn: split so each piece is LIQUID_DROP across
        // (area kept; finer by the resolution), within the budget
        let res = config.resolution.clamp(0.5, 4.0);
        let drawn = config.h * 0.9 * config.water_visual.metaball_size * 0.5;
        let split = ((drawn / LIQUID_DROP).powi(2) * res).round() as usize;
        let split = split
            .clamp(1, (MOST_SPLIT as f32 * res) as usize)
            .min(((LIQUID_BUDGET as f32 * res) as usize / config.particle_count.max(1)).max(1));
        Self {
            id,
            redeem_key,
            particles: Vec::with_capacity(config.particle_count + 32),
            config,
            start_x,
            start_y,
            target_x,
            target_y,
            target_name,
            elapsed_ms: 0.0,
            emitted_count: 0,
            dead: false,
            recent_impacts: Vec::with_capacity(32),
            visual_settings_idx,
            rng: Rng::new(seed),
            fields: [None, None],
            split,
            contact_sound_timer: 0.0,
            has_played_contact_sound: false,
            reported: false,
            target_contacts: 0,
            ground_contacts: 0,
        }
    }

    pub fn drain_impacts(&mut self) -> Vec<FluidImpact> {
        std::mem::take(&mut self.recent_impacts)
    }

    /// A drop's radius in the liquid: how near a wall comes, half the spacing
    /// of water at rest. A share (the drop edge) of the blob it's drawn as.
    pub fn drop_radius(&self) -> f32 {
        (self.drawn_radius() * self.config.contain_edge).max(1.5)
    }

    /// How far the drops' middles keep from a mask's edge (canvas pixels):
    /// its own setting, so the drops pack closer or looser without moving
    /// off the walls
    pub fn wall_gap(&self) -> f32 {
        self.config.wall_gap.map_or_else(|| self.drop_radius(), |g| self.drawn_radius() * g)
    }

    fn drawn_radius(&self) -> f32 {
        self.config.h * 0.9 / (self.split as f32).sqrt() * self.config.water_visual.metaball_size * 0.25
    }

    // -----------------------------------------------------------------------
    // Emission: the stream's aim (an arc to the target, or a fall from above)
    // -----------------------------------------------------------------------
    fn emit_particle(&mut self, frame_fraction: f32) {
        let mut px: f32;
        let mut py: f32;
        let pvx: f32;
        let mut pvy: f32;

        let gravity_val = self.config.gravity;

        let r = self.rng.next_f32();
        let r2 = self.rng.next_f32();
        let r3 = self.rng.next_f32();
        let r4 = self.rng.next_f32();
        let r5 = self.rng.next_f32();

        let nozzle_spread = self.config.fluid_width.max(0.0);
        let cone_spread = self.config.cone_spread.max(0.0);

        // Overall travel speed — separate from gravity (which only shapes the
        // arc's curve, not how long the trip takes) and viscosity.
        let speed = self.config.stream_speed.max(0.05);

        if self.config.stream_mode == "top" {
            // Straight down over the target, the nozzle's width across
            px = self.target_x + (r - 0.5) * nozzle_spread;
            py = -30.0;
            pvx = (r3 - 0.5) * (cone_spread * 0.03);
            pvy = (8.0 + r4 * 2.0) * speed;
        } else {
            // A ballistic arc from the nozzle to the target, spread over the cone
            let sx = self.start_x + (r3 - 0.5) * nozzle_spread;
            let sy = self.start_y + (r4 - 0.5) * (nozzle_spread * 0.5);
            let tx = self.target_x + (r - 0.5) * cone_spread;
            let ty = self.target_y + (r2 - 0.5) * (cone_spread * 0.4);
            let dx = tx - sx;
            let dy = ty - sy;
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            // The arc's shape from the distance alone; `speed` scales the
            // velocity and gravity by speed² (see step), so a faster stream
            // traces the same arc sooner
            let time_frames = (dist / 22.0).clamp(10.0, 60.0).round();
            let g = gravity_val;

            pvx = (dx / time_frames) * speed;
            pvy = ((dy - 0.5 * g * time_frames * (time_frames + 1.0)) / time_frames) * speed;
            px = sx;
            py = sy;
        }

        // Where it is within this frame
        let dt = frame_fraction;
        let g = gravity_val * speed * speed;
        px += pvx * dt;
        py += pvy * dt + 0.5 * g * dt * dt;
        pvy += g * dt;

        let is_foam = r4 < 0.2;
        let (size, decay) = if is_foam {
            (self.config.h * (0.35 + r5 * 0.35), 0.008 + r3 * 0.012)
        } else {
            (self.config.h * (0.75 + r5 * 0.35), 0.005 + r3 * 0.006)
        };
        // The Drip-Through share runs down over the avatar's front
        let behavior = if self.rng.next_f32() * 100.0 < self.config.drip_through_percent { 1 } else { 2 };

        // One of the liquid's smaller drops (a share of the redeem's drop:
        // they come out one after another, a continuous stream)
        self.particles.push(SphParticle {
            x: px,
            y: py,
            vx: pvx,
            vy: pvy,
            size: size / (self.split as f32).sqrt(),
            is_foam,
            has_collided: false,
            drip_behavior: behavior,
            decay,
            life: (1.0 - decay * dt).max(0.01),
            anchor: None,
            touching: false,
        });
    }

    fn play_contact_sound(&mut self) {
        if let Some(ref snd) = self.config.contact_sound {
            if !snd.is_empty()
                && (!self.config.contact_sound_first_only || !self.has_played_contact_sound)
                && self.contact_sound_timer <= 0.0
            {
                crate::play_sound_str(snd);
                self.has_played_contact_sound = true;
                self.contact_sound_timer = self.config.contact_sound_cooldown_ms.max(20.0);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Step
    // -----------------------------------------------------------------------
    pub fn step(
        &mut self,
        dt_ms: f32,
        canvas_w: f32,
        canvas_h: f32,
        hitboxes: &HashMap<String, Hitbox>,
        slots: &HashMap<usize, String>,
        masks: &HashMap<String, crate::tracker::CollisionMask>,
    ) {
        use crate::liquid::{Film, Settings, Shape, Wall};
        if self.dead {
            return;
        }

        self.elapsed_ms += dt_ms;
        self.contact_sound_timer = (self.contact_sound_timer - dt_ms).max(0.0);
        let frames = (dt_ms / FRAME_MS).clamp(0.25, 3.0);
        let speed: f32 = self.config.stream_speed.max(0.05);
        // A faster stream traces the same arc: gravity by speed² (see emit_particle)
        let effective_gravity: f32 = self.config.gravity * speed * speed;

        // `hitboxes`/`slots`/`masks` are already locked by the caller: never
        // re-lock them here (a same-thread recursive read can deadlock
        // behind a queued writer)
        let hb = crate::resolve_target_hitbox(&self.target_name, slots, hitboxes).map(|(_, v)| v);
        let target_mask = crate::resolve_target_mask(&self.target_name, slots, masks).map(|(_, v)| v);

        // The target's middle now, before emitting
        if let Some(h) = hb {
            if h.active && h.world_center_x > 0.0 && h.world_center_y > 0.0 {
                self.target_x = h.world_center_x;
                self.target_y = h.world_center_y;
            } else if h.active && h.world_width > 0.0 {
                self.target_x = h.world_x + h.world_width * 0.5;
                self.target_y = h.world_y + h.world_height * 0.5;
            }
        }

        // The walls now: the target's mask, and in a container the avatar's
        let also_mask = if self.config.contain {
            self.config.contain_also.as_deref().and_then(|n| crate::resolve_target_mask(n, slots, masks)).map(|(_, m)| m)
        } else {
            None
        };
        refresh(&mut self.fields[0], target_mask);
        refresh(&mut self.fields[1], also_mask);

        // Drops resting on a mask move with it
        for p in self.particles.iter_mut() {
            if let Some((which, lx, ly)) = p.anchor {
                match &self.fields[which as usize] {
                    Some(f) => (p.x, p.y) = f.to_world(lx, ly),
                    None => p.anchor = None,
                }
            }
        }

        // Emission: particle_count drops over the duration, each as `split`
        // of the liquid's, one after another
        if self.elapsed_ms < self.config.duration_ms {
            let total = (self.config.particle_count * self.split) as f32;
            let emit_rate = total / self.config.duration_ms.max(1.0);
            let target_emitted = (self.elapsed_ms * emit_rate).min(total) as usize;
            let to_emit = target_emitted.saturating_sub(self.emitted_count);
            for i in 0..to_emit {
                let frac = (i as f32 + 0.5) / (to_emit as f32).max(1.0);
                self.emit_particle(frac);
                self.emitted_count += 1;
            }
        }

        // The liquid
        let radius = self.drop_radius();
        let wall_gap = self.wall_gap();
        let contain = self.config.contain && self.fields[0].is_some();
        let target_shape: Option<Shape> = match &self.fields[0] {
            Some(f) => Some(Shape::Mask(f)),
            None => hb.filter(|h| h.active && h.world_width > 0.0).map(|h| Shape::Ellipse {
                cx: self.target_x,
                cy: self.target_y,
                a: (h.world_width * 0.35).max(20.0),
                b: (h.world_height * 0.35).max(20.0),
            }),
        };
        let mut walls: Vec<Wall> = Vec::with_capacity(2);
        let mut film: Option<Film> = None;
        if contain {
            if let Some(f) = &self.fields[0] {
                walls.push(Wall { shape: Shape::Mask(f), holds: |b| b != 3, friction: CONTAINER_FRICTION, adhesion: 0.0 });
            }
            if let Some(f) = &self.fields[1] {
                walls.push(Wall { shape: Shape::Mask(f), holds: |b| b == 2, friction: self.config.skin_drag, adhesion: self.config.cling });
                // In the jar too, the Drip-Through share lands on the avatar's
                // front and covers it (running down it to the jar's floor)
                film = Some(Film { shape: Shape::Mask(f), holds: |b| b == 1, drag: self.config.skin_drag, cling: self.config.cling, landing: LANDING });
            }
        } else if let Some(s) = target_shape {
            walls.push(Wall { shape: s, holds: |b| b == 2, friction: self.config.skin_drag, adhesion: self.config.cling });
            // The Drip-Through share lands on the avatar's front and covers it
            film = Some(Film { shape: s, holds: |b| b == 1, drag: self.config.skin_drag, cling: self.config.cling, landing: LANDING });
        }
        // An invisible floor along the screen's bottom edge holds the water
        // (an avatar or a jar running off the screen keeps what's on it) for
        // as long as there is any: it fades away on its own. Water that
        // never fades (a jar being filled) only while its jar is there
        let floor = (canvas_h > 100.0 && !(self.config.no_decay && self.fields[0].is_none() && self.elapsed_ms >= self.config.duration_ms))
            .then(|| Wall { shape: Shape::Floor { y: canvas_h }, holds: |_| true, friction: CONTAINER_FRICTION, adhesion: 0.0 });
        walls.extend(floor);
        // The water on the body's front: held by the jar's walls (first, as
        // for the rest: what it met reads the same), and the floor
        let mut front_walls: Vec<Wall> = Vec::with_capacity(2);
        if contain {
            front_walls.extend(walls.first().copied());
        }
        front_walls.extend(floor);
        let settings = Settings { radius, wall_gap, gravity: effective_gravity, viscosity: self.config.viscosity, splash: self.config.splash, pressure: self.config.pressure, tension: self.config.tension };
        // Two layers when there's a body's front: the water on it (the body
        // a surface under it) and the water round it (the body a wall)
        let met = match film.as_ref() {
            Some(f) => {
                let (mut front, mut round): (Vec<SphParticle>, Vec<SphParticle>) =
                    std::mem::take(&mut self.particles).into_iter().partition(|p| (f.holds)(p.drip_behavior));
                let mut met = crate::liquid::simulate(&mut round, frames, &settings, &walls, None);
                met.extend(crate::liquid::simulate(&mut front, frames, &settings, &front_walls, Some(f)));
                self.particles = round;
                self.particles.extend(front);
                met
            }
            None => crate::liquid::simulate(&mut self.particles, frames, &settings, &walls, None),
        };

        // What each drop met: the target (counted, a sound, a splash crown),
        // a container's rim (it spills), a mask to rest on
        let mut contacts = 0u32;
        let mut crowns: Vec<FluidImpact> = Vec::new();
        for (p, m) in self.particles.iter_mut().zip(&met) {
            let on_film = film.as_ref().is_some_and(|f| (f.holds)(p.drip_behavior) && f.shape.distance(p.x, p.y) < 0.0);
            p.touching = m.walls != 0 || on_film || m.floor;
            let on_target = if contain {
                m.walls != 0
            } else {
                on_film || target_shape.is_some_and(|s| p.drip_behavior == 2 && s.distance(p.x, p.y) < wall_gap + (radius * 0.3).max(1.5))
            };
            if on_target && !p.has_collided {
                p.has_collided = true;
                contacts += 1;
                if !contain && crowns.len() < 32 {
                    let speed = m.speed_before.max((p.vx * p.vx + p.vy * p.vy).sqrt());
                    crowns.push(FluidImpact { x: p.x, y: p.y, kind: 1, intensity: (speed / 12.0).clamp(0.6, 2.0) });
                }
            }
            // Where it rests
            p.anchor = None;
            if contain {
                if let Some(jar) = &self.fields[0] {
                    let inside = jar.enclosed_off_wall(p.x, p.y);
                    if m.walls & 1 != 0 && !inside && p.drip_behavior != 3 {
                        // Landed on its rim, outside it: it spills off
                        p.drip_behavior = 3;
                    }
                    if inside && p.drip_behavior != 3 {
                        let (lx, ly) = jar.to_local(p.x, p.y);
                        p.anchor = Some((0, lx, ly));
                    } else if m.walls & 2 != 0 {
                        if let Some(body) = &self.fields[1] {
                            let (lx, ly) = body.to_local(p.x, p.y);
                            p.anchor = Some((1, lx, ly));
                        }
                    }
                }
            } else if m.walls != 0 || on_film {
                if let Some(body) = &self.fields[0] {
                    let (lx, ly) = body.to_local(p.x, p.y);
                    p.anchor = Some((0, lx, ly));
                }
            }
            if !self.config.no_decay {
                // On something it fades slowly (leaving water behind), in the air faster
                p.life -= p.decay * if p.touching { 0.6 } else { 1.4 } * frames;
                if p.touching {
                    p.size *= 0.994f32.powf(frames);
                }
            }
        }
        if contacts > 0 {
            self.target_contacts += contacts;
            self.play_contact_sound();
        }
        for c in crowns {
            if self.recent_impacts.len() < 32 {
                self.recent_impacts.push(c);
            }
        }

        // Ground ripples & ground contact sound
        if canvas_h > 100.0 {
            let mut ground_hit = false;
            for p in &self.particles {
                if p.y >= canvas_h - 50.0 && p.vy > 3.0 {
                    ground_hit = true;
                    if self.recent_impacts.len() < 48 && self.rng.next_f32() < 0.20 {
                        self.recent_impacts.push(FluidImpact {
                            x: p.x,
                            y: canvas_h - 15.0,
                            kind: 2,
                            intensity: (p.size / self.config.h.max(1.0)).clamp(0.5, 1.5),
                        });
                    }
                }
            }
            if ground_hit {
                self.ground_contacts += 1;
                if self.config.contact_sound_on_ground {
                    self.play_contact_sound();
                }
            }
        }

        // Gone: faded, shrunk away, or falling off the canvas. Water held on
        // a mask (the avatar, in a jar) stays wherever it is, on the canvas
        // or past its edge (an avatar or a jar running off the screen)
        self.particles.retain(|p| {
            let held = p.anchor.is_some() || p.touching;
            let (margin, far) = if held { (2000.0, 2000.0) } else { (150.0, 150.0) };
            p.life > 0.0 && p.size >= 1.0 && p.x > -margin && p.x < canvas_w + margin && p.y < canvas_h + far
        });

        // Once, when the pour ends: where it went (trust_debug.log)
        if self.elapsed_ms >= self.config.duration_ms && !self.reported {
            self.reported = true;
            let seen = self.particles.iter().filter(|p| p.x >= 0.0 && p.x <= canvas_w && p.y >= 0.0 && p.y <= canvas_h).count();
            let held = self.particles.iter().filter(|p| p.touching).count();
            crate::obs_source::trust_log(&format!(
                "[Liquid] Poured {} drops on \"{}\" at ({:.0}, {:.0}) ({}): {} left, {seen} on the {canvas_w:.0} x {canvas_h:.0} canvas, {held} touching something",
                self.emitted_count,
                self.target_name,
                self.target_x,
                self.target_y,
                if self.fields[0].is_some() { "its mask found" } else if hb.is_some() { "no mask, its box only" } else { "target not found" },
                self.particles.len(),
            ));
        }

        if self.elapsed_ms >= self.config.duration_ms && self.particles.is_empty() {
            self.dead = true;
        }
    }

    // -----------------------------------------------------------------------
    // Export: [x, y, size, r, g, b, a, vx, vy, visual_settings_idx, engine_id] (11 f32/particle)
    // -----------------------------------------------------------------------
    pub fn fill_render_buf(&self, buf: &mut Vec<f32>) {
        // One size for all (the surface is the water's, not each drop's: a
        // drop of its own size would show as a bead); fading is its alpha
        let size = self.config.h * 0.9 / (self.split as f32).sqrt() * SURFACE_REACH;
        for p in &self.particles {
            buf.push(p.x);
            buf.push(p.y);
            buf.push(size);
            buf.push(self.config.color[0]);
            buf.push(self.config.color[1]);
            buf.push(self.config.color[2]);
            buf.push(p.life.min(1.0) * self.config.color_a);
            buf.push(p.vx);
            buf.push(p.vy);
            buf.push(self.visual_settings_idx as f32);
            buf.push(self.id as f32);
        }
    }

    pub fn particle_count(&self) -> usize {
        self.particles.len()
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_hitboxes() -> HashMap<String, Hitbox> {
        HashMap::new()
    }

    fn dummy_slots() -> HashMap<usize, String> {
        HashMap::new()
    }

    fn dummy_masks() -> HashMap<String, crate::tracker::CollisionMask> {
        HashMap::new()
    }

    #[test]
    fn test_sph_spawns_particles() {
        let config = SphConfig::default();
        let mut eng = SphEngine::new(1, 100.0, 100.0, 500.0, 500.0, "avatar".into(), config, 42);
        eng.step(200.0, 1920.0, 1080.0, &dummy_hitboxes(), &dummy_slots(), &dummy_masks());
        assert!(eng.particle_count() > 0, "Should have emitted particles");
    }

    /// Water covering an avatar that runs off the bottom of the screen: it's
    /// still running down it after the pour ends, and the invisible floor at
    /// the screen's edge still holds it (none goes off the screen)
    #[test]
    fn water_on_an_avatar_off_the_screen_stays_after_the_pour() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        // The body from y 700 to 1300: 220 px past a 1080 px canvas
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Low Body", "milk_jar/jar_front.png", 660.0, 700.0, 600.0, 600.0, None));
        let m: HashMap<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
            "fluidPreset": "water", "fluidCount": 60, "fluidRadius": 18.0, "fluidViscosity": 0.5,
            "fluidGravity": 0.8, "fluidDuration": 1500, "fluidWidth": 40.0, "coneSpread": 30.0,
            "streamSpeed": 1.0, "dripThroughPercent": 100.0, "waterMetaballSize": 9.5
        })).unwrap();
        let config = SphConfig::from_json_map(&m);
        let state = crate::state::get_state();
        let (tx, ty) = { let hb = state.hitboxes.read(); let h = hb.get("Test Low Body").unwrap(); (h.world_center_x, h.world_center_y) };
        let mut eng = SphEngine::new(11, 960.0, -50.0, tx, ty, "Test Low Body".into(), config, 11);
        let (mut most_on_body, mut lowest) = (0usize, 0f32);
        for frame in 0..360 {
            {
                let hb = state.hitboxes.read();
                let masks = state.masks.read();
                eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
            }
            for p in &eng.particles {
                lowest = lowest.max(p.y);
            }
            if eng.elapsed_ms > 1500.0 {
                most_on_body = most_on_body.max(eng.particles.iter().filter(|p| p.touching).count());
            }
            let _ = frame;
        }
        crate::redeem_api::remove_mask("Test Low Body");
        eprintln!("after the pour: up to {most_on_body} drops on the body or the floor; lowest drop y {lowest}");
        assert!(most_on_body > 50, "water stays on the body after the pour: {most_on_body}");
        assert!(lowest <= 1080.0, "none went off the bottom of the screen: lowest y {lowest}");
    }

    /// A jar running off the bottom of the screen: the milk in it stays, held
    /// by the invisible floor at the screen's edge
    #[test]
    fn milk_in_a_jar_past_the_screen_edge_stays() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        // The jar's floor ~350 px below a 1080 px canvas
        let (jx, jy, js) = (615.0_f32, 740.0_f32, 695.0_f32);
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Low Jar", "milk_jar/jar_mask.png", jx, jy, js, js, None));
        let mut m = HashMap::new();
        for (k, v) in [
            ("stream_mode", serde_json::json!("top")),
            ("count", serde_json::json!(130)),
            ("fluidRadius", serde_json::json!(14.0)),
            ("fluidDuration", serde_json::json!(4000)),
            ("fluidWidth", serde_json::json!(40.0)),
            ("waterMetaballSize", serde_json::json!(9.5 * 695.0 / 800.0)),
            ("no_decay", serde_json::json!(true)),
            ("contain", serde_json::json!(true)),
        ] {
            m.insert(k.to_string(), v);
        }
        let config = SphConfig::from_json_map(&m);
        let state = crate::state::get_state();
        let (tx, ty) = {
            let hb = state.hitboxes.read();
            let h = hb.get("Test Low Jar").unwrap();
            (h.world_center_x, h.world_center_y)
        };
        let mut eng = SphEngine::new(9, tx, 0.0, tx, ty, "Test Low Jar".into(), config, 9);
        for _ in 0..(8000 / 16) {
            let hb = state.hitboxes.read();
            let masks = state.masks.read();
            eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
        }
        let on_screen = eng.particles.iter().filter(|p| p.y <= 1080.0).count();
        let in_jar = eng.particles.iter().filter(|p| p.x > jx + js * 0.1 && p.x < jx + js * 0.9 && p.y > jy).count();
        crate::redeem_api::remove_mask("Test Low Jar");
        eprintln!("{} drops, {} in the jar, {} on the screen", eng.particles.len(), in_jar, on_screen);
        assert!(eng.particles.len() > 500, "the milk stays (held on the screen's floor): {}", eng.particles.len());
        assert!(on_screen == eng.particles.len(), "none fell off the screen: {} of {}", on_screen, eng.particles.len());
        assert!(in_jar * 10 >= eng.particles.len() * 7, "most of the milk is in the jar: {in_jar} of {}", eng.particles.len());
    }

    /// The milk jar redeem: milk poured from the top into a jar mask made
    /// from its picture (redeem_api::set_mask, no OBS source) stays in the
    /// jar, as live: x 615, y 218, 695 px on a 1920 x 1080 canvas.
    #[test]
    fn milk_poured_into_a_picture_mask_stays_in_the_jar() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        let (jx, jy, js) = (615.0_f32, 218.0_f32, 695.0_f32);
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Milk Jar", "milk_jar/jar_mask.png", jx, jy, js, js, None));
        let mut m = HashMap::new();
        for (k, v) in [
            ("stream_mode", serde_json::json!("top")),
            // As the jar redeem pours it at its defaults: 2% drops (14 px), 60% full
            ("count", serde_json::json!(130)),
            ("radius", serde_json::json!(6.4)),
            ("duration", serde_json::json!(5.0)),
            ("no_decay", serde_json::json!(true)),
            ("contain", serde_json::json!(true)),
            ("spread", serde_json::json!(120.0)),
            ("viscosity", serde_json::json!(0.9)),
            ("drip_through_percent", serde_json::json!(0.0)),
        ] {
            m.insert(k.to_string(), v);
        }
        let config = SphConfig::from_json_map(&m);
        let state = crate::state::get_state();
        let (tx, ty) = {
            let hb = state.hitboxes.read();
            let h = hb.get("Test Milk Jar").expect("the mask's hitbox");
            eprintln!("hitbox {:?}", (h.world_x, h.world_y, h.world_width, h.world_height, h.world_center_x, h.world_center_y, h.active));
            (h.world_center_x, h.world_center_y)
        };
        let mut eng = SphEngine::new(7, tx, 0.0, tx, ty, "Test Milk Jar".into(), config, 7);
        for _ in 0..(8000 / 16) {
            let hb = state.hitboxes.read();
            let masks = state.masks.read();
            eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
        }
        let n = eng.particles.len();
        let inside = eng.particles.iter().filter(|p| p.x > jx + js * 0.15 && p.x < jx + js * 0.85 && p.y > jy + js * 0.3 && p.y < jy + js * 0.98).count();
        let below = eng.particles.iter().filter(|p| p.y > jy + js).count();
        eprintln!("{} particles: {} in the jar, {} fell below it; first: {:?}", n, inside, below, eng.particles.first().map(|p| (p.x, p.y)));
        {
            let ys: Vec<i32> = eng.particles.iter().map(|p| p.y as i32).collect();
            let xs: Vec<i32> = eng.particles.iter().map(|p| p.x as i32).collect();
            eprintln!("radius {} (size {}), y {}..{}, x {}..{}", eng.particles[0].size * eng.config.water_visual.metaball_size * 0.25, eng.particles[0].size, ys.iter().min().unwrap(), ys.iter().max().unwrap(), xs.iter().min().unwrap(), xs.iter().max().unwrap());
        }
        assert!(n > 20, "milk was poured");
        assert!(inside * 10 >= n * 7, "most of the milk is in the jar: {} of {}", inside, n);
        // A liquid: its surface level, not a heap (the top on the left and on the
        // right of the jar's middle within two drops of each other)
        {
            let mid = jx + js * 0.5;
            let r = eng.drop_radius();
            let top = |left: bool| eng.particles.iter().filter(|p| (p.x < mid - js * 0.1) == left && (p.x > mid + js * 0.1) != left).map(|p| p.y).fold(f32::MAX, f32::min);
            let (tl, tr, tm) = (top(true), top(false), eng.particles.iter().filter(|p| (p.x - mid).abs() < js * 0.1).map(|p| p.y).fold(f32::MAX, f32::min));
            eprintln!("surface: left {} middle {} right {} (drop radius {})", tl, tm, tr, r);
            assert!((tl - tm).abs() < r * 4.0 && (tr - tm).abs() < r * 4.0, "a heap, not a level: left {} middle {} right {}", tl, tm, tr);
        }
        // No drop's edge (its radius in the liquid) is in the jar's walls or
        // floor (not only its middle)
        {
            let masks = state.masks.read();
            let m = masks.get("Test Milk Jar").unwrap();
            for p in &eng.particles {
                let r = eng.drop_radius() * 0.9;
                for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.707, 0.707), (-0.707, 0.707)] {
                    assert!(!m.is_solid_world(p.x + dx * r, p.y + dy * r), "a drop (radius {}) at {:?} is in the wall", r, (p.x, p.y));
                }
            }
        }

        // The jar moves 300 px right: the milk with it
        let before: Vec<(f32, f32)> = eng.particles.iter().map(|p| (p.x, p.y)).collect();
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Milk Jar", "milk_jar/jar_mask.png", jx + 300.0, jy, js, js, None));
        {
            let hb = state.hitboxes.read();
            let masks = state.masks.read();
            eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
        }
        for (p, (bx, by)) in eng.particles.iter().zip(&before) {
            // (Milk spilled outside it, resting on the screen's floor, stays)
            if *by > 1080.0 - 3.0 * eng.drop_radius() && !(jx + js * 0.15..jx + js * 0.85).contains(bx) {
                continue;
            }
            // With the jar (a liquid keeps flowing a little: within a few px)
            assert!((p.x - bx - 300.0).abs() < 8.0 && (p.y - by).abs() < 8.0, "a drop stayed behind: {:?} from {:?}", (p.x, p.y), (bx, by));
        }

        // The jar gone: the milk falls out of the picture
        crate::redeem_api::remove_mask("Test Milk Jar");
        for _ in 0..200 {
            let hb = state.hitboxes.read();
            let masks = state.masks.read();
            eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
        }
        assert!(eng.particles.is_empty(), "{} drops left floating", eng.particles.len());
    }

    /// In the jar with an avatar: the share set to pass over the model lands
    /// on its front, covers it and runs down it to the jar's floor; the
    /// others land on it and flow round it; the jar's walls hold them all. (The jar's front picture stands in for a model
    /// filling the jar's body.)
    #[test]
    fn a_share_of_the_milk_passes_over_the_model_never_the_jar() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        let (jx, jy, js) = (615.0_f32, 218.0_f32, 695.0_f32);
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Jar 2", "milk_jar/jar_mask.png", jx, jy, js, js, None));
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Model", "milk_jar/jar_front.png", jx, jy + js * 0.45, js, js * 0.5, None));
        let state = crate::state::get_state();
        let pour = |over: f64| {
            let mut m = HashMap::new();
            for (k, v) in [
                ("stream_mode", serde_json::json!("top")),
                ("count", serde_json::json!(60)),
                ("radius", serde_json::json!(4.0)),
                ("duration", serde_json::json!(2.0)),
                ("no_decay", serde_json::json!(true)),
                ("contain", serde_json::json!(true)),
                ("spread", serde_json::json!(120.0)),
                ("also_hit", serde_json::json!("Test Model")),
                ("drip_through_percent", serde_json::json!(over)),
            ] {
                m.insert(k.to_string(), v);
            }
            let (tx, ty) = { let hb = state.hitboxes.read(); let h = hb.get("Test Jar 2").unwrap(); (h.world_center_x, h.world_center_y) };
            let mut eng = SphEngine::new(9, tx, 0.0, tx, ty, "Test Jar 2".into(), SphConfig::from_json_map(&m), 9);
            // The most drops covering the model's front at once
            let mut covered = 0usize;
            for _ in 0..(6000 / 16) {
                let hb = state.hitboxes.read();
                let masks = state.masks.read();
                eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
                let model = masks.get("Test Model").unwrap();
                covered = covered.max(eng.particles.iter().filter(|p| p.drip_behavior == 1 && p.touching && model.is_solid_world(p.x, p.y)).count());
            }
            let n = eng.particles.len();
            let on_floor = eng.particles.iter().filter(|p| p.y > jy + js * 0.8).count();
            let in_jar = eng.particles.iter().filter(|p| p.x > jx && p.x < jx + js && p.y < jy + js).count();
            (n, on_floor, in_jar, covered)
        };
        let (n0, floor0, jar0, _) = pour(0.0);
        let (n1, floor1, jar1, covered1) = pour(100.0);
        eprintln!("at 100%: up to {covered1} of {n1} drops covering the model at once");
        assert!(covered1 * 4 >= n1, "at 100% the milk lands on the model's front and covers it: up to {covered1} of {n1}");
        crate::redeem_api::remove_mask("Test Jar 2");
        crate::redeem_api::remove_mask("Test Model");
        assert!(n0 > 20 && n1 > 20);
        assert_eq!((jar0, jar1), (n0, n1), "the jar holds every drop");
        assert_eq!(floor0, 0, "none passes over the model at 0%");
        assert!(floor1 * 10 >= n1 * 8, "at 100% they pass over it to the floor: {} of {}", floor1, n1);
    }

    /// The live jar (1462 px, past the screen's top and bottom) with an avatar
    /// in it, every drop passing over the avatar: the jar fills from the
    /// screen's floor up (it used to lie squashed along the bottom edge)
    #[test]
    fn a_low_jar_fills_with_every_drop_over_the_model() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        let (jx, jy, js) = (248.0_f32, -256.0_f32, 1462.0_f32);
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Low Jar 3", "milk_jar/jar_mask.png", jx, jy, js, js, None));
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Low Model", "milk_jar/jar_front.png", jx + js * 0.25, jy + js * 0.3, js * 0.5, js * 0.6, None));
        let state = crate::state::get_state();
        let mut m = HashMap::new();
        for (k, v) in [
            ("stream_mode", serde_json::json!("top")),
            ("fluidCount", serde_json::json!(1200)),
            ("fluidRadius", serde_json::json!(4.0)),
            ("fluidViscosity", serde_json::json!(0.5)),
            ("fluidGravity", serde_json::json!(0.8)),
            ("fluidDuration", serde_json::json!(5000)),
            ("fluidWidth", serde_json::json!(20.0)),
            ("coneSpread", serde_json::json!(10.0)),
            ("enableMetaball", serde_json::json!(true)),
            ("waterMetaballSize", serde_json::json!(15.0 * 1462.0 / 800.0)),
            ("edge", serde_json::json!(0.6)),
            ("no_decay", serde_json::json!(true)),
            ("contain", serde_json::json!(true)),
            ("also_hit", serde_json::json!("Test Low Model")),
            ("drip_through_percent", serde_json::json!(100.0)),
        ] {
            m.insert(k.to_string(), v);
        }
        let (tx, ty) = { let hb = state.hitboxes.read(); let h = hb.get("Test Low Jar 3").unwrap(); (h.world_center_x, h.world_center_y) };
        let mut eng = SphEngine::new(9, tx, 0.0, tx, ty, "Test Low Jar 3".into(), SphConfig::from_json_map(&m), 9);
        let mut most = 0usize;
        for _ in 0..(9000 / 16) {
            let hb = state.hitboxes.read();
            let masks = state.masks.read();
            eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
            most = most.max(eng.particles.len());
        }
        let n = eng.particles.len();
        let on_screen = eng.particles.iter().filter(|p| p.y <= 1081.0).count();
        let in_jar = eng.particles.iter().filter(|p| p.x > jx + js * 0.1 && p.x < jx + js * 0.9 && p.y > jy).count();
        crate::redeem_api::remove_mask("Test Low Jar 3");
        crate::redeem_api::remove_mask("Test Low Model");
        let top = eng.particles.iter().map(|p| p.y).fold(f32::MAX, f32::min);
        let low = eng.particles.iter().filter(|p| p.y > 1040.0).count();
        eprintln!("{n} drops (most {most}), {in_jar} in the jar, {on_screen} on the screen; top y {top:.0}, {low} in the bottom 40 px");
        assert!(n * 10 >= most * 9, "the milk stays: {n} of {most}");
        assert_eq!(on_screen, n, "none fell off the screen");
        assert!(in_jar * 10 >= n * 7, "most of it is in the jar: {in_jar} of {n}");
        // Filled up, not squashed flat along the screen's bottom (the drops
        // over the avatar are water like the rest, pressure and all)
        assert!(low * 10 < n, "the jar fills, not a flat layer on the floor: {low} of {n} in the bottom 40 px");
        assert!(top < 600.0, "the milk rises in the jar: its top at y {top}");
    }

    /// The gap to the mask's edge and the drops' spacing are two settings:
    /// each changes its own distance, not the other's
    #[test]
    fn the_wall_gap_and_the_drop_spacing_are_apart() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        assert!(crate::redeem_api::set_mask(Some(&script), "Test Gap Jar", "milk_jar/jar_mask.png", 615.0, 218.0, 695.0, 695.0, None));
        let state = crate::state::get_state();
        // (the drop radius, the nearest drops' distance to the jar's walls, drops out of the jar)
        let pour = |edge: f64, gap: f64| {
            let m: HashMap<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
                "stream_mode": "top", "fluidCount": 600, "fluidRadius": 4.0, "fluidDuration": 3000, "fluidWidth": 20.0,
                "waterMetaballSize": 13.0, "no_decay": true, "contain": true, "edge": edge, "waterWallGap": gap
            })).unwrap();
            let (tx, ty) = { let hb = state.hitboxes.read(); let h = hb.get("Test Gap Jar").unwrap(); (h.world_center_x, h.world_center_y) };
            let mut eng = SphEngine::new(9, tx, 0.0, tx, ty, "Test Gap Jar".into(), SphConfig::from_json_map(&m), 9);
            for _ in 0..(6000 / 16) {
                let hb = state.hitboxes.read();
                let masks = state.masks.read();
                eng.step(16.0, 1920.0, 1080.0, &hb, &dummy_slots(), &masks);
            }
            let jar = eng.fields[0].as_ref().unwrap();
            let mut d: Vec<f32> = eng.particles.iter().map(|p| jar.distance(p.x, p.y)).collect();
            d.sort_by(f32::total_cmp);
            let out = eng.particles.iter().filter(|p| p.drip_behavior == 3 || !jar.enclosed_off_wall(p.x, p.y)).count();
            eprintln!("edge {edge} gap {gap}: {} drops, radius {:.2}, gap {:.2}, nearest {:.2}, {out} out", d.len(), eng.drop_radius(), eng.wall_gap(), d[d.len() / 50]);
            (eng.drop_radius(), d[d.len() / 50], out)
        };
        let (r0, near0, out0) = pour(0.6, 0.6);
        let (r1, near1, out1) = pour(0.6, 0.0);
        let (r2, near2, out2) = pour(0.6, 1.5);
        let (r3, near3, out3) = pour(0.35, 0.6);
        crate::redeem_api::remove_mask("Test Gap Jar");
        assert!(r0 == r1 && r0 == r2, "the gap leaves the spacing alone");
        assert!(near1 < near0 - 2.0 && near2 > near0 + 4.0, "the gap moves the milk off the walls: {near1} {near0} {near2}");
        assert!(r3 < r0 * 0.7 && (near3 - near0).abs() < 1.0, "the spacing leaves the gap alone: {near3} {near0}");
        assert_eq!((out0, out1, out2, out3), (0, 0, 0, 0), "none through the jar");
    }

    #[test]
    fn test_sph_particles_move() {
        let config = SphConfig::default();
        let mut eng = SphEngine::new(2, 100.0, 50.0, 500.0, 500.0, "avatar".into(), config, 99);
        eng.step(100.0, 1920.0, 1080.0, &dummy_hitboxes(), &dummy_slots(), &dummy_masks());
        let y0 = eng.particles.first().map(|p| p.y).unwrap_or(0.0);
        eng.step(100.0, 1920.0, 1080.0, &dummy_hitboxes(), &dummy_slots(), &dummy_masks());
        let y1 = eng.particles.first().map(|p| p.y).unwrap_or(0.0);
        // Particles should have moved
        assert!((y1 - y0).abs() > 0.0, "Particles should move");
    }

    #[test]
    fn test_sph_dies_when_done() {
        let mut config = SphConfig::default();
        config.duration_ms = 50.0;
        config.particle_count = 2;
        let mut eng = SphEngine::new(3, 100.0, 100.0, 500.0, 500.0, "avatar".into(), config, 7);
        for _ in 0..500 {
            if eng.dead { break; }
            eng.step(16.0, 1920.0, 1080.0, &dummy_hitboxes(), &dummy_slots(), &dummy_masks());
        }
        assert!(eng.dead, "Engine should be dead after duration expires");
    }

    #[test]
    fn test_fill_render_buf_correct_stride() {
        let config = SphConfig::default();
        let mut eng = SphEngine::new(4, 100.0, 100.0, 500.0, 500.0, "avatar".into(), config, 1);
        eng.step(200.0, 1920.0, 1080.0, &dummy_hitboxes(), &dummy_slots(), &dummy_masks());
        let mut buf = Vec::new();
        eng.fill_render_buf(&mut buf);
        let count = eng.particle_count();
        assert_eq!(buf.len(), count * 11, "Buffer stride must be 11 floats per particle");
    }

    #[test]
    fn test_sph_pressure_particles_spread_from_each_other() {
        let mut config = SphConfig::default();
        config.pressure_k = 300.0;
        let mut eng = SphEngine::new(5, 100.0, 100.0, 500.0, 500.0, "avatar".into(), config, 1);
        // Two drops very close together, at rest
        eng.particles.push(SphParticle::new(200.0, 200.0, 0.0, 0.0, 20.0));
        eng.particles.push(SphParticle::new(204.0, 200.0, 0.0, 0.0, 20.0));

        let dist_initial = (eng.particles[0].x - eng.particles[1].x).abs();
        eng.step(16.0, 1920.0, 1080.0, &dummy_hitboxes(), &dummy_slots(), &dummy_masks());
        let dist_after = (eng.particles[0].x - eng.particles[1].x).abs();
        assert!(dist_after > dist_initial, "SPH pressure repulsion should push collided neighboring particles apart! Initial: {}, After: {}", dist_initial, dist_after);
    }

    #[test]
    fn test_glass_preset_has_deformed_glass_texture_and_valid_asset() {
        let cfg = SphConfig::preset("glass");
        assert_eq!(cfg.color, [0.25, 0.78, 0.95]);
        assert_eq!(cfg.water_visual.texture_scale, 180.0);
        assert_eq!(cfg.water_visual.texture_scroll_speed, 18.0);
        assert!(cfg.water_visual.refraction_enabled);
        assert_eq!(cfg.water_visual.refraction_strength, 350.0);
        let path_str = cfg.water_visual.texture_path.expect("Glass preset should configure texture path");
        assert!(path_str.ends_with("deformed_glass.png"));
        assert!(std::path::Path::new(&path_str).exists(), "Deformed glass texture must exist at configured path");
    }

    #[test]
    fn test_deformed_glass_texture_assets_and_refraction_independence() {
        let smooth_path = &crate::paths::texture("smooth_deformed_glass.png");
        let rippled_path = &crate::paths::texture("deformed_glass.png");
        assert!(std::path::Path::new(smooth_path).exists(), "Smooth deformed glass texture must exist");
        assert!(std::path::Path::new(rippled_path).exists(), "Rippled deformed glass texture must exist");

        let img_smooth = image::open(smooth_path).expect("Smooth deformed glass must be valid image");
        let img_rippled = image::open(rippled_path).expect("Rippled deformed glass must be valid image");
        assert_eq!(img_smooth.width(), 1024);
        assert_eq!(img_smooth.height(), 1024);
        assert_eq!(img_rippled.width(), 1024);
        assert_eq!(img_rippled.height(), 1024);

        let mut visual = WaterVisualSettings::default();
        visual.refraction_enabled = false;
        visual.texture_path = Some(smooth_path.to_string());
        assert!(!visual.refraction_enabled);
        assert!(visual.texture_path.is_some());
    }

    #[test]
    fn test_lua_sph_config_from_json_map_aliases() {
        let mut m = HashMap::new();
        m.insert("count".to_string(), serde_json::json!(85));
        m.insert("radius".to_string(), serde_json::json!(14.5));
        m.insert("viscosity".to_string(), serde_json::json!(0.75));
        m.insert("gravity".to_string(), serde_json::json!(-0.2));
        m.insert("duration".to_string(), serde_json::json!(4.5)); // seconds -> 4500 ms
        m.insert("spread".to_string(), serde_json::json!(45.0));
        m.insert("cone_spread".to_string(), serde_json::json!(50.0));
        m.insert("speed".to_string(), serde_json::json!(1.4));
        m.insert("no_decay".to_string(), serde_json::json!(true));
        m.insert("metaball_size".to_string(), serde_json::json!(11.2));
        m.insert("round_edge".to_string(), serde_json::json!(true));
        m.insert("refraction".to_string(), serde_json::json!(false));
        m.insert("refraction_strength".to_string(), serde_json::json!(250.0));
        m.insert("texture_path".to_string(), serde_json::json!("textures/bubbles.png"));
        m.insert("texture_scale".to_string(), serde_json::json!(140.0));
        m.insert("texture_scroll_speed".to_string(), serde_json::json!(25.0));
        m.insert("contact_sound".to_string(), serde_json::json!("sounds/splash.wav"));
        m.insert("contact_sound_cooldown_ms".to_string(), serde_json::json!(160.0));
        m.insert("contact_sound_first_only".to_string(), serde_json::json!(true));
        m.insert("color".to_string(), serde_json::json!("#1188ff"));
        m.insert("color2".to_string(), serde_json::json!([200, 240, 255, 230]));
        m.insert("redeem_key".to_string(), serde_json::json!("custom_water_spell"));

        let cfg = SphConfig::from_json_map(&m);
        assert_eq!(cfg.particle_count, 85);
        assert!((cfg.h - 14.5).abs() < 1e-3);
        assert!((cfg.viscosity - 0.75).abs() < 1e-3);
        assert!((cfg.gravity - (-0.2)).abs() < 1e-3);
        assert!((cfg.duration_ms - 4500.0).abs() < 1e-3);
        assert!((cfg.fluid_width - 45.0).abs() < 1e-3);
        assert!((cfg.cone_spread - 50.0).abs() < 1e-3);
        assert!((cfg.stream_speed - 1.4).abs() < 1e-3);
        assert!(cfg.no_decay);
        assert!((cfg.water_visual.metaball_size - 11.2).abs() < 1e-3);
        assert!(cfg.water_visual.round_edge);
        assert!(!cfg.water_visual.refraction_enabled);
        assert!((cfg.water_visual.refraction_strength - 250.0).abs() < 1e-3);
        assert_eq!(cfg.water_visual.texture_path.as_deref(), Some("textures/bubbles.png"));
        assert!((cfg.water_visual.texture_scale - 140.0).abs() < 1e-3);
        assert!((cfg.water_visual.texture_scroll_speed - 25.0).abs() < 1e-3);
        assert_eq!(cfg.contact_sound.as_deref(), Some("sounds/splash.wav"));
        assert!((cfg.contact_sound_cooldown_ms - 160.0).abs() < 1e-3);
        assert!(cfg.contact_sound_first_only);
        assert!((cfg.color[0] - 0x11 as f32 / 255.0).abs() < 1e-3);
        assert!((cfg.color[1] - 0x88 as f32 / 255.0).abs() < 1e-3);
        assert!((cfg.color[2] - 1.0).abs() < 1e-3);
        assert!((cfg.color2[0] - 200.0 / 255.0).abs() < 1e-3);
        assert_eq!(cfg.redeem_key.as_deref(), Some("custom_water_spell"));
    }

    #[test]
    fn test_sph_engine_contact_sound_and_cooldown_isolation() {
        let mut cfg1 = SphConfig::default();
        cfg1.contact_sound = Some("sound1.wav".to_string());
        cfg1.contact_sound_cooldown_ms = 100.0;

        let mut cfg2 = SphConfig::default();
        cfg2.contact_sound = Some("sound2.wav".to_string());
        cfg2.contact_sound_cooldown_ms = 150.0;

        let mut eng1 = SphEngine::new(1, 0.0, 0.0, 500.0, 500.0, "avatar".into(), cfg1, 123);
        let mut eng2 = SphEngine::new(2, 0.0, 0.0, 500.0, 500.0, "avatar".into(), cfg2, 456);

        // Add a particle that immediately collides with target
        let mut hb_map = HashMap::new();
        hb_map.insert("avatar".to_string(), Hitbox {
            world_x: 400.0,
            world_y: 400.0,
            world_width: 200.0,
            world_height: 200.0,
            world_center_x: 500.0,
            world_center_y: 500.0,
            active: true,
            ..Hitbox::default()
        });

        // A drop on the target's front (the Drip-Through share)
        let mut p = SphParticle::new(500.0, 500.0, 0.0, 5.0, 10.0);
        p.drip_behavior = 1;
        eng1.particles.push(p);

        // Step 1 frame (16ms)
        eng1.step(16.0, 1920.0, 1080.0, &hb_map, &dummy_slots(), &dummy_masks());
        assert_eq!(eng1.target_contacts, 1);
        assert!(eng1.has_played_contact_sound);
        assert!(eng1.contact_sound_timer > 80.0);

        // eng2 must remain untouched and isolated!
        assert_eq!(eng2.target_contacts, 0);
        assert!(!eng2.has_played_contact_sound);
        assert_eq!(eng2.contact_sound_timer, 0.0);
    }
}

/// The water as OBS draws it (filters/metaball.effect, its field from
/// obs_source's render_fluid_field), on the CPU: to look at in tests
#[cfg(test)]
pub(crate) mod surface_preview {
    use super::*;

    /// The engine's water over `behind` (world x, y to colour 0-1), the
    /// canvas rectangle (ox, oy, w, h)
    pub fn render(eng: &SphEngine, behind: &dyn Fn(f32, f32) -> [f32; 3], (ox, oy, w, h): (f32, f32, usize, usize)) -> image::RgbImage {
        let v = &eng.config.water_visual;
        let threshold = 0.45f32;
        let full = rest_fullness(eng.config.contain_edge / SURFACE_REACH).max(0.6);
        let reach = eng.config.h * 0.9 / (eng.split as f32).sqrt() * SURFACE_REACH * v.metaball_size * 0.5;
        // The field: each drop's (1 - d²)³, by its weight (its life)
        let mut field = vec![0f32; w * h];
        for p in &eng.particles {
            let weight = p.life.clamp(0.0, 1.0);
            if weight * eng.config.color_a <= 0.02 {
                continue;
            }
            let (cx, cy) = (p.x - ox, p.y - oy);
            let (x0, x1) = ((cx - reach).floor().max(0.0) as usize, ((cx + reach).ceil().max(0.0) as usize).min(w));
            let (y0, y1) = ((cy - reach).floor().max(0.0) as usize, ((cy + reach).ceil().max(0.0) as usize).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    let (dx, dy) = ((x as f32 + 0.5 - cx) / reach, (y as f32 + 0.5 - cy) / reach);
                    let q = 1.0 - (dx * dx + dy * dy);
                    if q > 0.0 {
                        field[y * w + x] += q * q * q * weight;
                    }
                }
            }
        }
        let at = |x: f32, y: f32| -> f32 {
            let x = (x - 0.5).clamp(0.0, w as f32 - 1.001);
            let y = (y - 0.5).clamp(0.0, h as f32 - 1.001);
            let (i, j) = (x as usize, y as usize);
            let (fx, fy) = (x - i as f32, y - j as f32);
            let k = j * w + i;
            field[k] * (1.0 - fx) * (1.0 - fy) + field[k + 1] * fx * (1.0 - fy) + field[k + w] * (1.0 - fx) * fy + field[k + w + 1] * fx * fy
        };
        let tint = eng.config.color;
        let backdrop = v.refraction_enabled || v.texture_path.is_some();
        let refract = if v.refraction_strength > 0.0 { v.refraction_strength } else { 350.0 };
        let norm = |a: [f32; 3]| {
            let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            [a[0] / l, a[1] / l, a[2] / l]
        };
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let light = norm([-0.4, -0.6, 0.65]);
        let half = norm([light[0], light[1], light[2] + 1.0]);
        let mut img = image::RgbImage::new(w as u32, h as u32);
        for y in 0..h {
            for x in 0..w {
                let (sx, sy) = (x as f32 + 0.5, y as f32 + 0.5);
                let bg = behind(sx + ox, sy + oy);
                let mut out = bg;
                let f = at(sx, sy);
                let st = 1.5;
                let g = [(at(sx + st, sy) - at(sx - st, sy)) / (2.0 * st), (at(sx, sy + st) - at(sx, sy - st)) / (2.0 * st)];
                let inside = (f - threshold) / (g[0] * g[0] + g[1] * g[1]).sqrt().max(1e-5);
                let cover = (inside + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    let span = (full - threshold).max(0.2);
                    let thick = ((f - threshold) / span).clamp(0.0, 1.0);
                    let height = thick.sqrt();
                    let k = 0.5 / height.max(0.2) * 26.0 / span;
                    let n = norm([-g[0] * k, -g[1] * k, 1.0]);
                    let ndotl = dot(n, light).clamp(0.0, 1.0);
                    let ndoth = dot(n, half).clamp(0.0, 1.0);
                    let spec = ndoth.powf(80.0) * 0.9 + ndoth.powf(12.0) * 0.12;
                    let fres = (1.0 - n[2].clamp(0.0, 1.0)).powi(3);
                    let (rgb, alpha) = if v.opaque {
                        let lit: Vec<f32> = (0..3)
                            .map(|i| match v.shadow {
                                Some(sh) => sh[i] + (tint[i] - sh[i]) * ndotl,
                                None => tint[i] * (0.62 + 0.38 * ndotl),
                            })
                            .collect();
                        ([0, 1, 2].map(|i| lit[i] + spec * 0.45 + fres * 0.08), cover)
                    } else if backdrop {
                        let bend = refract * 0.035 * (0.35 + 0.65 * height);
                        let seen = behind(sx + ox - n[0] * bend, sy + oy - n[1] * bend);
                        let absorb = if v.refraction_enabled { eng.config.color_a.clamp(0.0, 0.85) } else { 0.0 } * (0.3 + 0.7 * height);
                        ([0, 1, 2].map(|i| {
                            let through = seen[i] * (1.0 + (tint[i] - 1.0) * absorb);
                            let sky = tint[i] + (1.0 - tint[i]) * 0.6;
                            through + (sky - through) * fres * 0.55 + spec
                        }), cover)
                    } else {
                        ([0, 1, 2].map(|i| {
                            let deep = tint[i] * 0.72;
                            let thin = tint[i] + (1.0 - tint[i]) * 0.25;
                            (thin + (deep - thin) * height) * (0.75 + 0.25 * ndotl) + spec + fres * 0.3
                        }), cover * eng.config.color_a * (0.6 + 0.4 * height))
                    };
                    out = [0, 1, 2].map(|i| bg[i] + (rgb[i].clamp(0.0, 1.0) - bg[i]) * alpha);
                }
                img.put_pixel(x as u32, y as u32, image::Rgb(out.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8)));
            }
        }
        img
    }
}

#[cfg(test)]
mod milk_look {
    use super::*;

    /// Not a test: renders the milk as the metaball shader would (its field,
    /// threshold and shading) to MILK_LOOK_DIR, to look at
    #[test]
    #[ignore]
    fn render_the_milk() {
        let dir = std::env::var("MILK_LOOK_DIR").unwrap();
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        let (jx, jy, js) = (615.0_f32, 218.0_f32, 695.0_f32);
        assert!(crate::redeem_api::set_mask(Some(&script), "Look Milk Jar", "milk_jar/jar_mask.png", jx, jy, js, js, None));
        let mut m: HashMap<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
            "stream_mode": "top", "fluidPreset": "water", "fluidCount": 121, "fluidRadius": 18.0,
            "fluidViscosity": 0.5, "fluidGravity": 0.8, "fluidDuration": 5000, "fluidWidth": 40.0,
            "coneSpread": 30.0, "streamSpeed": 1.0, "waterMetaballSize": 9.5 * js / 800.0,
            "no_decay": true, "contain": true, "edge": 0.45, "dripThroughPercent": 50.0,
            "waterOpaque": true, "colorR": 244, "colorG": 241, "colorB": 234,
            "shadowR": 232, "shadowG": 214, "shadowB": 170
        })).unwrap();
        if let Ok(extra) = std::env::var("MILK_LOOK_WITH") {
            let extra: HashMap<String, serde_json::Value> = serde_json::from_str(&extra).unwrap();
            m.extend(extra);
        }
        let tag = std::env::var("MILK_LOOK_TAG").unwrap_or_default();
        let config = SphConfig::from_json_map(&m);
        let state = crate::state::get_state();
        let (tx, ty) = {
            let hb = state.hitboxes.read();
            let h = hb.get("Look Milk Jar").unwrap();
            (h.world_center_x, h.world_center_y)
        };
        let mut eng = SphEngine::new(7, tx, 0.0, tx, ty, "Look Milk Jar".into(), config, 7);
        let mb = eng.config.water_visual.metaball_size;
        for frame in 0..(9000 / 16) {
            {
                let hb = state.hitboxes.read();
                let masks = state.masks.read();
                eng.step(16.0, 1920.0, 1080.0, &hb, &HashMap::new(), &masks);
            }
            if frame == 120 || frame == 250 || frame == 560 {
                let (w, h) = (900usize, 900usize);
                let (ox, oy) = (jx - 100.0, jy - 100.0);
                let masks = state.masks.read();
                let jar = masks.get("Look Milk Jar").unwrap();
                let behind = |x: f32, y: f32| if jar.is_solid_world(x, y) { [0.24, 0.24, 0.27] } else { [0.08, 0.08, 0.1] };
                let img = surface_preview::render(&eng, &behind, (ox, oy, w, h));
                img.save(format!("{dir}/milk{tag}_{frame}.png")).unwrap();
                eprintln!("frame {frame}: {} drops, size {:.2}, drawn radius {:.1}, metaball {:.2}", eng.particles.len(), eng.particles.first().map_or(0.0, |p| p.size), eng.particles.first().map_or(0.0, |p| p.size * mb * 0.5), mb);
            }
        }
        crate::redeem_api::remove_mask("Look Milk Jar");
    }
}

#[cfg(test)]
mod water_look {
    use super::*;

    /// Draws the water as the metaball shader would (its field, threshold
    /// and shading) over a mask, to `path`
    fn draw(eng: &SphEngine, wall: &crate::tracker::CollisionMask, rect: (f32, f32, usize, usize), path: &str) {
        // A backdrop with something to see through the water: a checker
        let behind = |x: f32, y: f32| {
            if wall.is_solid_world(x, y) {
                [0.27, 0.24, 0.31]
            } else if ((x / 40.0).floor() as i32 + (y / 40.0).floor() as i32) % 2 == 0 {
                [0.08, 0.08, 0.1]
            } else {
                [0.13, 0.13, 0.16]
            }
        };
        let img = super::surface_preview::render(eng, &behind, rect);
        img.save(path).unwrap();
    }

    /// Not a test: hydrate (the water redeem's own settings) poured on a
    /// body (the jar's silhouette standing in for an avatar), frames to
    /// WATER_LOOK_DIR
    #[test]
    #[ignore]
    fn render_the_water() {
        let dir = std::env::var("WATER_LOOK_DIR").unwrap();
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        assert!(crate::redeem_api::set_mask(Some(&script), "Look Body", "milk_jar/jar_front.png", 660.0, 380.0, 600.0, 600.0, None));
        let mut m: HashMap<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
            "fluidPreset": "water", "fluidCount": 121, "fluidRadius": 18.0, "fluidViscosity": 0.5,
            "fluidGravity": 0.8, "fluidDuration": 5000, "fluidWidth": 40.0, "coneSpread": 30.0,
            "streamSpeed": 1.0, "dripThroughPercent": 50.0, "waterMetaballSize": 9.5,
            "colorR": 38, "colorG": 155, "colorB": 230, "colorA": 0.95
        })).unwrap();
        if let Ok(extra) = std::env::var("WATER_LOOK_WITH") {
            let extra: HashMap<String, serde_json::Value> = serde_json::from_str(&extra).unwrap();
            m.extend(extra);
        }
        let tag = std::env::var("WATER_LOOK_TAG").unwrap_or_default();
        let config = SphConfig::from_json_map(&m);
        let state = crate::state::get_state();
        let (tx, ty) = { let hb = state.hitboxes.read(); let h = hb.get("Look Body").unwrap(); (h.world_center_x, h.world_center_y) };
        let mut eng = SphEngine::new(8, 960.0, -50.0, tx, ty, "Look Body".into(), config, 8);
        let frames: Vec<usize> = std::env::var("WATER_LOOK_FRAMES").map(|v| v.split(',').map(|f| f.parse().unwrap()).collect()).unwrap_or(vec![60, 150, 300, 420]);
        let (mut busiest, mut total) = (0f64, 0f64);
        for frame in 0..=*frames.iter().max().unwrap() {
            {
                let hb = state.hitboxes.read();
                let masks = state.masks.read();
                let t = std::time::Instant::now();
                eng.step(16.0, 1920.0, 1080.0, &hb, &HashMap::new(), &masks);
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                busiest = busiest.max(ms);
                total += ms;
                if frame % 30 == 0 {
                    eprintln!("step ms: average {:.2}, busiest {:.2}", total / (frame + 1) as f64, busiest);
                }
            }
            if frames.contains(&frame) {
                let masks = state.masks.read();
                draw(&eng, masks.get("Look Body").unwrap(), (360.0, 0.0, 1200, 1080), &format!("{dir}/water{tag}_{frame}.png"));
                eprintln!("frame {frame}: {} drops, radius {:.1}, contacts {}", eng.particles.len(), eng.drop_radius(), eng.target_contacts);
            }
        }
        crate::redeem_api::remove_mask("Look Body");
    }
}

#[cfg(test)]
mod jar_wall_tool {
    /// Not a test: the jar mask as a wall following the glass (MASK_IN ->
    /// MASK_OUT): the old mask's solid outside kept only within WALL px of
    /// the jar's inside, and nothing above the rim (FRONT's first opaque row)
    #[test]
    #[ignore]
    fn make_the_jar_wall() {
        let input = image::open(std::env::var("MASK_IN").unwrap()).unwrap().to_rgba8();
        let front = image::open(std::env::var("FRONT").unwrap()).unwrap().to_rgba8();
        let wall: f32 = std::env::var("WALL").unwrap().parse().unwrap();
        let (w, h) = input.dimensions();
        let (wu, hu) = (w as usize, h as usize);
        let rim = (0..h).find(|&y| (0..w).any(|x| front.get_pixel(x, y)[3] > 10)).unwrap();
        // Distance to the jar's inside (chamfer, two passes)
        let mut d = vec![f32::MAX; wu * hu];
        for y in 0..hu {
            for x in 0..wu {
                if input.get_pixel(x as u32, y as u32)[3] <= 128 {
                    d[y * wu + x] = 0.0;
                }
            }
        }
        let (a, b) = (1.0f32, std::f32::consts::SQRT_2);
        for y in 0..hu {
            for x in 0..wu {
                let mut v = d[y * wu + x];
                if x > 0 { v = v.min(d[y * wu + x - 1] + a); }
                if y > 0 {
                    v = v.min(d[(y - 1) * wu + x] + a);
                    if x > 0 { v = v.min(d[(y - 1) * wu + x - 1] + b); }
                    if x + 1 < wu { v = v.min(d[(y - 1) * wu + x + 1] + b); }
                }
                d[y * wu + x] = v;
            }
        }
        for y in (0..hu).rev() {
            for x in (0..wu).rev() {
                let mut v = d[y * wu + x];
                if x + 1 < wu { v = v.min(d[y * wu + x + 1] + a); }
                if y + 1 < hu {
                    v = v.min(d[(y + 1) * wu + x] + a);
                    if x + 1 < wu { v = v.min(d[(y + 1) * wu + x + 1] + b); }
                    if x > 0 { v = v.min(d[(y + 1) * wu + x - 1] + b); }
                }
                d[y * wu + x] = v;
            }
        }
        let mut out = image::RgbaImage::new(w, h);
        let mut solid = 0usize;
        for y in 0..h {
            for x in 0..w {
                let dist = d[y as usize * wu + x as usize];
                if y >= rim && dist > 0.0 && dist <= wall {
                    out.put_pixel(x, y, image::Rgba([0, 204, 230, 255]));
                    solid += 1;
                }
            }
        }
        // Light: the alpha is all that counts (a mask is read at 256 px at most),
        // so grey + alpha, at SIZE px
        let size: u32 = std::env::var("SIZE").ok().and_then(|v| v.parse().ok()).unwrap_or(w);
        let small = image::imageops::resize(&out, size, size * h / w, image::imageops::FilterType::Triangle);
        let mut light = image::GrayAlphaImage::new(small.width(), small.height());
        for (x, y, px) in small.enumerate_pixels() {
            light.put_pixel(x, y, image::LumaA([0, if px[3] >= 128 { 255 } else { 0 }]));
        }
        light.save(std::env::var("MASK_OUT").unwrap()).unwrap();
        eprintln!("rim at row {rim}; {solid} wall pixels of {}", w * h);
    }
}
