// ============================================================================
// 🍪 Summon Food — a Rhai redeem: the avatar casts a summoning circle, a
// food appears over it, and she eats it in 20 bites
// ============================================================================
// Three parts, all drawn by Theater Puppet:
//   • the animation "Summon Food" (summon_food/Summon Food.glb, put in
//     Puppet's animation library the first time): hands up at the circle's
//     sides casting, a summoning sweep, then the bites. It takes all of her
//     bones while it plays (Puppet's "whole"); the face is the streamer's
//     choice (the Puppet's "Animations take over the face")
//   • the circle: a plane of three pictures (food_circle/), the ring turning
//     one way and its letters the other, at her chin; it shrinks away when
//     the spell ends
//   • the food: a plane in front of her mouth, a picture picked from the
//     redeem's Foods (each with its sound and its chance), bitten where her
//     mouth lands, bite by bite
//
// The places were made on an avatar with its hips 0.939 m up and its
// Head bone at 1.42 m: on another avatar they keep their place from
// its Head bone (Puppet's "head") and grow or shrink with its hips ("fit").
// The redeem's target: a Puppet source ("Puppet:head"…) to do it in; else the
// first Puppet.
// ============================================================================

// @rows foods Foods | picture:image Picture | sound:sound Sound | chance:percent Chance
// @param sound_at 0 0 1 Sound at (0 when the food appears, 1 at the first bite)
// @param food_size 100 25 300 Food size (%)

const CLIP = "Summon Food";
const CLIP_FILE = "summon_food/Summon Food.glb";
// The food when the redeem has none in its Foods
const DEFAULT_FOOD = "summon_food/cookie.png";
// The avatar's hip height the places were made for (metres)
const FIT = 0.939;
// Where that avatar's Head bone stood (metres: right, up, toward the camera)
const HEAD = [0.0, 1.42, -0.024];
// The circle: where (metres from the feet: right, up, toward the camera), how
// far its top leans back, its pictures, when it goes
const CIRCLE_AT = [0.0, 1.21, 0.31];
const CIRCLE_TILT = 40.0;
const CIRCLE_LAYERS = [#{ picture: "food_circle/letters.png", size: 0.2874, offset: [-0.0002, -0.0071], depth: 0.0, spin: -30.0 }, #{ picture: "food_circle/spinner.png", size: 0.2312, offset: [0.0005, -0.0079], depth: 0.002, spin: 30.0 }, #{ picture: "food_circle/plate.png", size: [0.3, 0.3149], offset: [0.0, 0.0], depth: 0.004, spin: 0.0 }];
const CIRCLE_OUT = 6.0;
const CIRCLE_SHRINK = 0.45;
// The food: where, how wide, when it shows (seconds into the animation)
const FOOD_AT = [0.005, 1.3563, 0.2462];
const FOOD_SIZE = 0.12;
const FOOD_APPEARS = 6.3;
// Each bite: seconds after the food shows, its spot on the picture (0–1 from
// the top left), how wide (a share of the picture's width)
const BITES = [
    #{ at: 0.9, u: 0.2277, v: 0.2177, r: 0.2833 },
    #{ at: 1.2, u: 0.3588, v: 0.1981, r: 0.2833 },
    #{ at: 1.5, u: 0.4943, v: 0.1819, r: 0.2833 },
    #{ at: 1.8, u: 0.6339, v: 0.1745, r: 0.2833 },
    #{ at: 2.1, u: 0.6059, v: 0.3137, r: 0.2833 },
    #{ at: 2.4, u: 0.4009, v: 0.3876, r: 0.2833 },
    #{ at: 2.7, u: 0.2117, v: 0.4481, r: 0.2833 },
    #{ at: 3.0, u: 0.0478, v: 0.476, r: 0.2833 },
    #{ at: 3.3, u: 0.0979, v: 0.609, r: 0.2833 },
    #{ at: 3.6, u: 0.3715, v: 0.6125, r: 0.2833 },
    #{ at: 3.9, u: 0.6487, v: 0.571, r: 0.2833 },
    #{ at: 4.2, u: 0.9061, v: 0.4975, r: 0.2833 },
    #{ at: 4.5, u: 0.9522, v: 0.5649, r: 0.2833 },
    #{ at: 4.8, u: 0.7674, v: 0.5472, r: 0.2833 },
    #{ at: 5.1, u: 0.5494, v: 0.5272, r: 0.2833 },
    #{ at: 5.4, u: 0.3105, v: 0.5118, r: 0.2833 },
    #{ at: 5.7, u: 0.246, v: 0.6694, r: 0.2833 },
    #{ at: 6.0, u: 0.3749, v: 0.7519, r: 0.2833 },
    #{ at: 6.3, u: 0.507, v: 0.8101, r: 0.2833 },
    #{ at: 6.6, u: 0.6428, v: 0.8255, r: 0.2833 }
];

fn num(value, fallback) {
    switch type_of(value) {
        "f64" => value,
        "i64" => value.to_float(),
        "string" => { try { parse_float(value) } catch { fallback } }
        _ => fallback,
    }
}

// The redeem's target, when it's a Puppet source; else "" (the first Puppet)
fn puppet_source(target) {
    if type_of(target) != "string" || target == "" { return ""; }
    let name = target.split(":")[0];
    let list = trust::puppet(#{ action: "list" });
    for p in list.puppets ?? [] {
        if p.source == name { return name; }
    }
    ""
}

// A food of the redeem's Foods, by their chances: #{ picture, sound }
fn pick_food(foods) {
    let rows = [];
    let total = 0.0;
    if type_of(foods) == "array" {
        for f in foods {
            if type_of(f) != "map" { continue; }
            let picture = f.picture ?? "";
            let chance = num(f.chance, 100.0);
            if type_of(picture) == "string" && picture != "" && chance > 0.0 {
                rows.push(#{ picture: picture, sound: f.sound ?? "", chance: chance });
                total += chance;
            }
        }
    }
    if rows.len() == 0 { return #{ picture: global::DEFAULT_FOOD, sound: "" }; }
    let roll = trust::random() * total;
    for r in rows {
        roll -= r.chance;
        if roll <= 0.0 { return r; }
    }
    rows[rows.len() - 1]
}

// Plays the animation once; the first time, puts it in Puppet's library and
// waits until Puppet has read it
fn play(source) {
    // Whole: the animation takes all of her bones (the face: the Puppet's setting)
    let ask = #{ action: "animation", mode: "once", whole: true, clip: global::CLIP, source: source };
    let out = trust::puppet(ask);
    if !(out.ok ?? false) && (out.error ?? "").contains("no animation") {
        let added = trust::puppet(#{ action: "anim_add", path: global::CLIP_FILE });
        trust::log(`"${global::CLIP}" put in Puppet's animation library: ${added.ok ?? false} ${added.error ?? ""}`);
        let start = timestamp();
        while start.elapsed < 20.0 {
            trust::sleep(0.2);
            out = trust::puppet(ask);
            if out.ok ?? false { break; }
        }
    }
    out
}

// The food's width: its size here, times the redeem's Food size (%)
fn food_size(params) {
    let k = num(params.food_size, 100.0) / 100.0;
    if k < 0.01 { k = 0.01; }
    global::FOOD_SIZE * k
}

fn sleep_until(start, t) {
    let wait = t - start.elapsed;
    if wait > 0.0 { trust::sleep(wait); }
}

fn on_redeem(params) {
    let source = puppet_source(params.target ?? "");
    let food = pick_food(params.foods);
    let played = play(source);
    if !(played.ok ?? false) {
        trust::log(`no "${global::CLIP}" animation: ${played.error ?? "?"}`);
        return;
    }
    let start = timestamp();
    trust::log(`summoning ${food.picture} on ${if source == "" { "the first Puppet" } else { source }}`);

    // The circle, from the start, until the spell ends
    let circle = trust::puppet(#{
        action: "plane", source: source, name: "summon_circle",
        layers: global::CIRCLE_LAYERS, position: global::CIRCLE_AT, tilt: global::CIRCLE_TILT,
        hold: global::CIRCLE_OUT, pop: 0.4, end: "shrink", shrink: global::CIRCLE_SHRINK, fit: global::FIT, head: global::HEAD,
    });
    if !(circle.ok ?? false) { trust::log(`the circle: ${circle.error ?? "?"}`); }

    // The food, when the spell calls it, until the last bite
    sleep_until(start, global::FOOD_APPEARS);
    let last = global::BITES[global::BITES.len() - 1].at;
    let shown = trust::puppet(#{
        action: "plane", source: source, name: "summon_food",
        picture: food.picture, size: food_size(params), position: global::FOOD_AT,
        hold: last + 0.02, pop: 0.3, end: "cut", bites: global::BITES, eat_down: true, fit: global::FIT, head: global::HEAD,
    });
    if !(shown.ok ?? false) { trust::log(`the food: ${shown.error ?? "?"}`); return; }

    // Its sound: as it appears, or at the first bite
    if food.sound != "" {
        if num(params.sound_at, 0.0) >= 0.5 { sleep_until(start, global::FOOD_APPEARS + global::BITES[0].at); }
        trust::play_sound(food.sound);
    }
}
