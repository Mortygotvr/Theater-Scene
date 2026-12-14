// ============================================================================
// 🥛 Milk Jar — a Rhai redeem: a jar on the redeem's target, filled with milk
// ============================================================================
// Theater draws the jar itself, from milk_jar/ next to this script (no OBS
// sources to add):
//   • jar_back.png: the jar's back, hidden wherever the avatar is in front of it
//   • jar_front.png: the jar's front, over the avatar and the milk
//   • jar_mask.png: what the milk fills (nothing on screen). Solid outside the
//     jar, see-through inside and open at the top: the milk pours in through
//     the opening and settles in that hole.
//
// While it's shown, the jar follows the redeem's target: on the body part it
// names (a Theater Puppet's "Avatar:torso", "Avatar:head"…), else on the
// avatar mask's centre of mass, big enough that the whole model fits in the
// jar's body (Size over that), plus the offset sliders (in jar heights). The
// milk lands in the jar and on the avatar. With a Puppet, the jar's back is
// hidden where the avatar is in front of it (its waist's depth).
// ============================================================================

// @param size 1 0.1 5 Size
// @param offset_x 0 -3 3 Offset X (jar heights)
// @param offset_y 0 -3 3 Offset Y (jar heights)
// @param shown 12 1 120 Seconds shown (when the redeem has no Duration)
// The milk: the water redeem's own controls (same ranges). Many small drops,
// fused: a liquid, not a pile of balls
// @param drops 1200 1 3000 💧 Particle Count
// @param radius 4 1 20 🔵 Particle Radius (px)
// @param viscosity 0.5 0 2 🍯 Viscosity
// @param splash 0.95 0 0.99 🌊 Splash (lively and splashing, or calm)
// @param pressure 1 0 1.8 🫸 Pressure (1 can't be squeezed, less squishy, more springy)
// @param resolution 1 0.5 4 🔬 Resolution (finer liquid, costs more)
// @param tension 1 0 3 💧 Surface Tension (how hard the milk holds together)
// @param gravity 0.8 0 10 🌍 Gravity
// @param pour_speed 1 0.1 3 💨 Speed
// @param fill_time 5 0.1 30 ⏱️ Duration (seconds pouring)
// @param nozzle_width 20 0 2000 ↔️ Nozzle Width (px)
// @param cone_spread 10 0 2000 📐 Beam Cone Spread (px)
// @param over_model 50 0 100 💦 Drip-Through % (passes in front of the avatar, never through the jar)
// @param color_r 244 0 255 🎨 Color red
// @param color_g 241 0 255 🎨 Color green
// @param color_b 234 0 255 🎨 Color blue
// @param shadow_r 232 0 255 🌑 Shadow red (cream)
// @param shadow_g 214 0 255 🌑 Shadow green
// @param shadow_b 170 0 255 🌑 Shadow blue
// @param texture_size 160 20 600 🔍 Texture Size (px)
// @param texture_scroll 12 0 100 ⬇️ Texture Scroll Speed (px/s)
// @param refraction 1 0 1 🌊 Refraction (0 off, 1 on)
// @param refraction_strength 350 50 1000 🔍 Optical Distortion (px)
// @param round_edge 0 0 1 ⭕ Round Particles (0 off, 1 on)
// @param metaball_size 15 2 50 🔵 Metaball Size (on an 800 px jar: grows and shrinks with the jar)
// @param edge 0.6 0.2 1.5 ↔ Drop Spacing (how far apart the drops sit)
// @param wall_gap 0.6 0 1.5 ⇥ Mask Edge Gap (how far the milk keeps from the jar's walls and the avatar)

const BACK_PICTURE = "milk_jar/jar_back.png";
const FRONT_PICTURE = "milk_jar/jar_front.png";
// The mask's name (what the milk is aimed at) and its picture
const MASK = "Milk Jar Mask";
const MASK_PICTURE = "milk_jar/jar_mask.png";
// The Puppet point whose depth hides the jar's back behind the avatar, the
// first found: the waist bone (Mixamo's name for it is Hips)
const POINTS = ["Waist", "Hips", "root"];
// The jar's body in its pictures (fractions of the picture): the model fits in it
const BODY_WIDTH = 0.62;
const BODY_HEIGHT = 0.70;
// Where the body's middle is, down the picture
const BODY_MIDDLE = 0.61;
// How far behind the waist the jar's back is (metres): the avatar hides it
const BACK_BEHIND = 0.15;
// The jar height the Metaball Size slider is for: a bigger jar, bigger drops
const METABALL_JAR = 800.0;

fn num(value, fallback) {
    switch type_of(value) {
        "f64" => value,
        "i64" => value.to_float(),
        "string" => { try { parse_float(value) } catch { fallback } }
        _ => fallback,
    }
}

// A colour slider's value: 0 to 255
fn colour(value, fallback) {
    let c = num(value, fallback).to_int();
    if c < 0 { 0 } else if c > 255 { 255 } else { c }
}

// The waist of the target's Puppet: [name, depth], or () without a Puppet
fn waist(target) {
    let source = target.split(":")[0];
    for name in global::POINTS {
        for spec in [`${source}:${name}`, name] {
            let p = trust::puppet_point(spec);
            if type_of(p) != "()" { return [spec, p[2]]; }
        }
    }
    ()
}

// The jar around the avatar, on the redeem's target (the body part it names,
// else the centre of mass): [x, y, w, h, depth, point] (depth < 0: no
// Puppet), or () when the target isn't seen
fn place(params, avatar) {
    let t = trust::get_target_info(avatar);
    if !(t.active ?? false) || t.width <= 0.0 || t.height <= 0.0 { return (); }
    let h = max(t.width / global::BODY_WIDTH, t.height / global::BODY_HEIGHT) * num(params.size, 1.0);
    let w = h; // the pictures are square
    let cx = t.center_x + num(params.offset_x, 0.0) * h;
    let cy = t.center_y + num(params.offset_y, 0.0) * h;
    let p = waist(t.name);
    let depth = if type_of(p) == "()" { [ "", -1.0 ] } else { p };
    [cx - w * 0.5, cy - h * global::BODY_MIDDLE, w, h, depth[1], depth[0]]
}

// The jar's mask alone: its walls hold every drop (the avatar is the milk's
// second target, which some drops pass over)
fn show(at, avatar) {
    trust::set_mask(global::MASK, global::MASK_PICTURE, at[0], at[1], at[2], at[3]);
    if at[4] > 0.0 {
        trust::draw_picture_behind("milk_jar_back", global::BACK_PICTURE, at[0], at[1], at[2], at[3], at[5], at[4] + global::BACK_BEHIND);
    } else {
        // No Puppet depth: under the milk, over the avatar
        trust::draw_picture_behind("milk_jar_back", global::BACK_PICTURE, at[0], at[1], at[2], at[3], "", 0.0);
    }
    trust::draw_picture("milk_jar_front", global::FRONT_PICTURE, at[0], at[1], at[2], at[3]);
}

fn hide() {
    trust::remove_picture("milk_jar_back");
    trust::remove_picture("milk_jar_front");
    trust::remove_mask(global::MASK);
}

fn on_redeem(params) {
    // How long: the redeem's Duration (seconds, or milliseconds over a
    // minute), else the slider. 500 is the editor's default: not set (as doom)
    let duration = num(params.duration, -1.0);
    if duration == 500.0 { duration = -1.0; }
    let shown = if duration > 60.0 { duration / 1000.0 } else if duration > 0.0 { duration } else { num(params.shown, 12.0) };
    let fill_time = num(params.fill_time, 5.0);
    let avatar = params.target ?? "";
    if type_of(avatar) != "string" { avatar = ""; }
    let at = place(params, avatar);
    if type_of(at) == "()" {
        trust::log(`the target "${avatar}" has no mask now: no jar (pick the avatar as the redeem's target)`);
        return;
    }
    let canvas = trust::get_canvas_size();
    trust::log(`jar at x ${at[0].round()}, y ${at[1].round()}, ${at[2].round()} px (on "${avatar}", depth from ${if at[5] == "" { "no Puppet" } else { at[5] }}: ${at[4]} m; canvas ${canvas[0]} x ${canvas[1]}; the milk also lands on "${avatar}")`);
    show(at, avatar);

    // The milk: the water redeem, with its controls (the sliders), held by
    // the jar (contain)
    let count = num(params.drops, 1200.0).to_int();
    if count < 1 { count = 1; } else if count > 3000 { count = 3000; }
    let r = colour(params.color_r, 244.0);
    let g = colour(params.color_g, 241.0);
    let b = colour(params.color_b, 234.0);
    trust::log(`milk: ${count} drops, metaball ${num(params.metaball_size, 15.0) * at[3] / global::METABALL_JAR} (jar ${at[3].round()} px tall); shown ${shown} s`);
    trust::spawn_water(#{
        target: global::MASK,
        stream_mode: "top",
        fluidPreset: "water",
        fluidCount: count,
        fluidRadius: num(params.radius, 4.0),
        fluidViscosity: num(params.viscosity, 0.5),
        waterSplash: num(params.splash, 0.95),
        waterPressure: num(params.pressure, 1.0),
        waterResolution: num(params.resolution, 1.0),
        waterTension: num(params.tension, 1.0),
        fluidGravity: num(params.gravity, 0.8),
        fluidDuration: (fill_time * 1000.0).to_int(),
        fluidWidth: num(params.nozzle_width, 20.0),
        coneSpread: num(params.cone_spread, 10.0),
        streamSpeed: num(params.pour_speed, 1.0),
        enableMetaball: true,
        enableBloom: true,
        bloomSize: 1.0,
        waterMetaballSize: num(params.metaball_size, 15.0) * at[3] / global::METABALL_JAR,
        waterTextureScale: num(params.texture_size, 160.0),
        waterTextureScrollSpeed: num(params.texture_scroll, 12.0),
        waterRefractionEnabled: num(params.refraction, 1.0) >= 0.5,
        waterRefractionStrength: num(params.refraction_strength, 350.0),
        waterRoundEdge: num(params.round_edge, 0.0) >= 0.5,
        // Milk: opaque (nothing behind it shows through), its shaded side cream
        waterOpaque: true,
        colorR: r, colorG: g, colorB: b, colorA: 1.0,
        // Its highlights: the colour, lighter
        color2R: (r + 255) / 2, color2G: (g + 255) / 2, color2B: (b + 255) / 2, color2A: 1.0,
        shadowR: colour(params.shadow_r, 232.0), shadowG: colour(params.shadow_g, 214.0), shadowB: colour(params.shadow_b, 170.0),
        no_decay: true,
        // The jar holds it: walls and floor, moving with the jar
        contain: true,
        edge: num(params.edge, 0.6),
        waterWallGap: num(params.wall_gap, 0.6),
        // It lands on the avatar too, but this share passes over it
        also_hit: avatar,
        dripThroughPercent: num(params.over_model, 50.0),
    });

    // Follow the avatar about 60 times a second, for `shown` seconds of the clock
    let start = timestamp();
    while start.elapsed < shown {
        let now = place(params, avatar);
        if type_of(now) != "()" { show(now, avatar); }
        trust::sleep(1.0 / 60.0);
    }
    hide();
}
