//! Redeem scripts in Rhai: a `.rhai` file picked as a redeem's custom script
//! runs here when the redeem fires, on a worker thread of its own (as Lua
//! ones do), so `trust::sleep` and long animations never hold up OBS.
//!
//! ```text
//! // @param strength 1 0 2 Strength      (a slider in the redeem editor: params.strength)
//! fn on_redeem(params) {
//!     let t = trust::get_target_info(params.target);
//!     trust::spawn_water(#{ target: params.target, count: 40 });
//!     trust::sleep(0.5);
//! }
//! ```
//!
//! `trust::` has what Lua's `trust.` has (redeem_api: the same code for
//! both): trigger, spawn_water / spawn_fluid, spawn_throwable / spawn_shape,
//! spawn_fire, spawn_lightning, trigger_reaction, play_sound, sleep,
//! get_canvas_size ([w, h]), get_target_pos ([cx, cy, w, h, active]),
//! get_target_info, get_targets, get_sources, set_source_transform,
//! move_source, reset_source, reset_sources, save_source_poses; plus
//! puppet(command) (a Theater Puppet command, as its procedure's JSON: its
//! answer), puppet_point(spec) ([x, y, depth]: "root" is the first Puppet's root bone, "Puppet 2:Head"…; () when there's none), random() (0 to 1, Rhai has none) and log(text) (Theater's log, as print
//! does). Numbers can be whole or not. Relative file paths are looked for next
//! to the script first. The top level runs first with `params` in scope, then
//! `on_redeem(params)`.
//!
//! A script can't touch files, programs or the network (Rhai has none of
//! that); a runaway loop is stopped.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rhai::{Array, Dynamic, Engine, FuncRegistration, ImmutableString, Map, Module, Scope, AST};

use crate::redeem_api::{self as api, Spawn};

/// Most operations one redeem may take: generous (an animation loop of a few
/// thousand steps is far below), but a loop that never ends is stopped
const MAX_OPERATIONS: u64 = 200_000_000;

/// What the trust:: functions know of the script running
struct Running {
    script: PathBuf,
    redeem_key: String,
}

/// A number from a script value, whole or not
fn number(value: &Dynamic) -> Option<f64> {
    value.as_float().ok().or_else(|| value.as_int().ok().map(|i| i as f64))
}

fn to_json(value: &Dynamic) -> serde_json::Value {
    rhai::serde::from_dynamic(value).unwrap_or(serde_json::Value::Null)
}

fn to_dynamic(value: &serde_json::Value) -> Dynamic {
    rhai::serde::to_dynamic(value).unwrap_or(Dynamic::UNIT)
}

/// A random number from 0 to 1 (xorshift, seeded from the clock once a thread)
fn random() -> f64 {
    thread_local! {
        static STATE: std::cell::Cell<u64> = std::cell::Cell::new(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64) | 1,
        );
    }
    STATE.with(|s| {
        let mut x = s.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        s.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    })
}

/// The `trust` module, for the script at `run.script`
fn trust_module(run: Arc<Running>) -> Module {
    let mut m = Module::new();
    let script = |run: &Arc<Running>| run.script.clone();

    let r = run.clone();
    FuncRegistration::new("trigger").set_into_module(&mut m, move |val: Dynamic| -> bool {
        match val.clone().into_immutable_string() {
            Ok(text) => api::trigger_text(Some(&script(&r)), &text),
            Err(_) => api::dispatch(Some(&script(&r)), to_json(&val)),
        }
    });
    for (name, kind) in [
        ("spawn_water", Spawn::Water),
        ("spawn_fluid", Spawn::Water),
        ("spawn_throwable", Spawn::Throwable),
        ("spawn_shape", Spawn::Throwable),
        ("spawn_fire", Spawn::Fire),
        ("spawn_lightning", Spawn::Lightning),
        ("trigger_reaction", Spawn::Reaction),
    ] {
        let r = run.clone();
        FuncRegistration::new(name).set_into_module(&mut m, move |opts: Map| -> bool {
            api::spawn(Some(&r.script), &r.redeem_key, kind, to_json(&Dynamic::from_map(opts)))
        });
    }
    let r = run.clone();
    FuncRegistration::new("play_sound").set_into_module(&mut m, move |sound: ImmutableString| api::play_sound(Some(&r.script), &sound));
    FuncRegistration::new("sleep").set_into_module(&mut m, |seconds: Dynamic| api::sleep(number(&seconds).unwrap_or(0.0)));
    FuncRegistration::new("get_canvas_size").set_into_module(&mut m, || -> Array {
        let (w, h) = api::canvas_size();
        vec![Dynamic::from_int(w as i64), Dynamic::from_int(h as i64)]
    });
    FuncRegistration::new("get_target_pos").set_into_module(&mut m, |name: ImmutableString| -> Array {
        let t = api::target_info(&name);
        let f = |k: &str| Dynamic::from_float(t[k].as_f64().unwrap_or(0.0));
        vec![f("center_x"), f("center_y"), f("width"), f("height"), Dynamic::from_bool(t["active"].as_bool().unwrap_or(false))]
    });
    FuncRegistration::new("get_target_info").set_into_module(&mut m, |name: ImmutableString| to_dynamic(&api::target_info(&name)));
    FuncRegistration::new("get_targets").set_into_module(&mut m, || -> Array { api::targets().into_iter().map(Dynamic::from).collect() });
    FuncRegistration::new("get_sources").set_into_module(&mut m, || -> Array { api::sources().iter().map(to_dynamic).collect() });
    FuncRegistration::new("set_source_transform").set_into_module(&mut m, |name: ImmutableString, opts: Map| -> bool {
        api::set_source_transform(&name, &to_json(&Dynamic::from_map(opts)))
    });
    FuncRegistration::new("move_source").set_into_module(&mut m, |name: ImmutableString, x: Dynamic, y: Dynamic| -> bool {
        api::move_source(&name, number(&x).unwrap_or(0.0) as f32, number(&y).unwrap_or(0.0) as f32)
    });
    FuncRegistration::new("reset_source").set_into_module(&mut m, |name: ImmutableString| api::reset_source(&name));
    FuncRegistration::new("reset_sources").set_into_module(&mut m, || api::reset_sources() as i64);
    FuncRegistration::new("save_source_poses").set_into_module(&mut m, || api::save_source_poses() as i64);
    FuncRegistration::new("random").set_into_module(&mut m, random);
    // Pictures the redeem draws itself, over everything or behind an avatar
    let r = run.clone();
    FuncRegistration::new("draw_picture").set_into_module(
        &mut m,
        move |id: ImmutableString, picture: ImmutableString, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic| -> bool {
            let n = |v: &Dynamic| number(v).unwrap_or(0.0) as f32;
            api::draw_picture(Some(&r.script), &id, &picture, n(&x), n(&y), n(&w), n(&h), 0.0, None)
        },
    );
    // The same, turned about its middle (degrees, clockwise)
    let r = run.clone();
    FuncRegistration::new("draw_picture").set_into_module(
        &mut m,
        move |id: ImmutableString, picture: ImmutableString, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, angle: Dynamic| -> bool {
            let n = |v: &Dynamic| number(v).unwrap_or(0.0) as f32;
            api::draw_picture(Some(&r.script), &id, &picture, n(&x), n(&y), n(&w), n(&h), n(&angle), None)
        },
    );
    let r = run.clone();
    FuncRegistration::new("draw_picture_behind").set_into_module(
        &mut m,
        move |id: ImmutableString, picture: ImmutableString, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, puppet: ImmutableString, depth: Dynamic| -> bool {
            let n = |v: &Dynamic| number(v).unwrap_or(0.0) as f32;
            let behind = Some((crate::puppet_parts::point_source(&puppet).to_string(), n(&depth)));
            api::draw_picture(Some(&r.script), &id, &picture, n(&x), n(&y), n(&w), n(&h), 0.0, behind)
        },
    );
    FuncRegistration::new("remove_picture").set_into_module(&mut m, |id: ImmutableString| api::remove_picture(&id));
    // A collision mask from a picture, with nothing on screen (redeem_api::set_mask)
    let r = run.clone();
    FuncRegistration::new("set_mask").set_into_module(
        &mut m,
        move |name: ImmutableString, picture: ImmutableString, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic| -> bool {
            let n = |v: &Dynamic| number(v).unwrap_or(0.0) as f32;
            api::set_mask(Some(&r.script), &name, &picture, n(&x), n(&y), n(&w), n(&h), None)
        },
    );
    // The same, with another target's solid pixels solid in it too
    let r = run.clone();
    FuncRegistration::new("set_mask").set_into_module(
        &mut m,
        move |name: ImmutableString, picture: ImmutableString, x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, with: ImmutableString| -> bool {
            let n = |v: &Dynamic| number(v).unwrap_or(0.0) as f32;
            let with = (!with.is_empty()).then_some(with.as_str());
            api::set_mask(Some(&r.script), &name, &picture, n(&x), n(&y), n(&w), n(&h), with)
        },
    );
    FuncRegistration::new("remove_mask").set_into_module(&mut m, |name: ImmutableString| api::remove_mask(&name));
    // A Theater Puppet command (a map, as its procedure's JSON): Puppet's answer
    let r = run.clone();
    FuncRegistration::new("puppet").set_into_module(&mut m, move |command: Map| -> Dynamic {
        to_dynamic(&api::puppet(Some(&r.script), to_json(&Dynamic::from_map(command))))
    });
    // [x, y, depth] on the canvas, or () when there's no such Puppet or point
    FuncRegistration::new("puppet_point").set_into_module(&mut m, |spec: ImmutableString| -> Dynamic {
        api::puppet_point(&spec).map_or(Dynamic::UNIT, |p| Dynamic::from_array(p.iter().map(|v| Dynamic::from_float(*v as f64)).collect()))
    });
    let r = run;
    FuncRegistration::new("log").set_into_module(&mut m, move |text: Dynamic| log(&r.script, &text.to_string()));
    m
}

fn log(script: &Path, text: &str) {
    let name = script.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    crate::obs_source::trust_log(&format!("[Rhai redeem {}] {}", name, text));
}

/// The engine a redeem script runs in, with `trust::`
fn engine(run: Arc<Running>) -> Engine {
    let mut engine = Engine::new();
    engine.set_max_operations(MAX_OPERATIONS);
    // Rhai's own limits are half these in a debug build: a script compiles
    // in both or in neither
    engine.set_max_expr_depths(64, 32);
    let script = run.script.clone();
    engine.on_print(move |text| log(&script, text));
    let script = run.script.clone();
    engine.on_debug(move |text, _, pos| log(&script, &format!("{} ({})", text, pos)));
    engine.register_static_module("trust", trust_module(run).into());
    engine
}

/// Whether `source` is a Rhai redeem script (it has `fn on_redeem`)
pub fn is_redeem(source: &str) -> bool {
    source.contains("fn on_redeem")
}

/// Compiles a redeem script, to say what's wrong with it before it runs
pub fn check(source: &str) -> Result<(), String> {
    let run = Arc::new(Running { script: PathBuf::new(), redeem_key: String::new() });
    engine(run).compile(source).map(|_| ()).map_err(|e| e.to_string())
}

/// The string literals of a Rhai script ("…" with its escapes, `…`), not
/// those in comments: what a package looks through for the files it names.
pub fn string_literals(source: &str) -> Vec<String> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match (chars[i], chars.get(i + 1).copied()) {
            ('/', Some('/')) => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            ('/', Some('*')) => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
            }
            (quote @ ('"' | '`'), _) => {
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    if quote == '"' && chars[i] == '\\' && i + 1 < chars.len() {
                        i += 1;
                        s.push(match chars[i] {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            c => c,
                        });
                    } else {
                        s.push(chars[i]);
                    }
                    i += 1;
                }
                out.push(s);
                i += 1;
            }
            // A character literal ('x', '\''): not a string
            ('\'', _) => {
                i += 1;
                if chars.get(i) == Some(&'\\') {
                    i += 1;
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    out
}

fn has_on_redeem(ast: &AST) -> bool {
    ast.iter_functions().any(|f| f.name == "on_redeem" && f.params.len() == 1)
}

/// Runs the redeem script at `script_path` (its text `code`) with `params`:
/// its top level, then `on_redeem(params)`.
pub fn execute(script_path: &str, code: &str, params: serde_json::Value) -> Result<(), String> {
    let run = Arc::new(Running {
        script: PathBuf::from(script_path),
        redeem_key: params.get("redeem_key").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
    });
    let engine = engine(run);
    let ast = engine
        .compile(code)
        .map_err(|e| format!("[Trust Rhai] ❌ '{}' doesn't compile: {}", script_path, e))?;
    let params = to_dynamic(&params);
    let mut scope = Scope::new();
    scope.push("params", params.clone());
    engine
        .run_ast_with_scope(&mut scope, &ast)
        .map_err(|e| format!("[Trust Rhai] ❌ Error running '{}': {}", script_path, e))?;
    if has_on_redeem(&ast) {
        // What it returns, if anything, is not used
        let _: Dynamic = engine
            .call_fn::<Dynamic>(&mut scope, &ast, "on_redeem", (params,))
            .map_err(|e| format!("[Trust Rhai] ❌ Error in on_redeem() for '{}': {}", script_path, e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(code: &str, params: serde_json::Value) -> Result<(), String> {
        execute("C:/nowhere/test.rhai", code, params)
    }

    #[test]
    fn on_redeem_gets_the_params_and_trust_works() {
        let code = r#"
            fn on_redeem(params) {
                if params.target != "Avatar" { throw "target: " + params.target; }
                if params.strength != 1.5 { throw "strength"; }
                let size = trust::get_canvas_size();
                if size.len() != 2 { throw "canvas"; }
                let info = trust::get_target_info(params.target);
                if info.name != "Avatar" { throw "info: " + info.name; }
                let pos = trust::get_target_pos("Avatar");
                if pos.len() != 5 { throw "pos"; }
                trust::sleep(0);
                trust::sleep(0.001);
                let r = trust::random();
                if r < 0.0 || r >= 1.0 { throw "random " + r; }
                let sources = trust::get_sources();
                let targets = trust::get_targets();
                if trust::set_source_transform("no such source", #{ x: 1, y: 2.5 }) { throw "moved nothing"; }
                if trust::move_source("no such source", 1, 2) { throw "moved nothing"; }
            }
        "#;
        run(code, serde_json::json!({ "target": "Avatar", "strength": 1.5 })).unwrap();
    }

    #[test]
    fn the_top_level_sees_params_too() {
        run(r#"if params.n != 3 { throw "n"; }"#, serde_json::json!({ "n": 3 })).unwrap();
    }

    #[test]
    fn errors_say_where() {
        let err = run("fn on_redeem(params) { throw \"boom\"; }", serde_json::json!({})).unwrap_err();
        assert!(err.contains("on_redeem") && err.contains("boom"), "{}", err);
        let err = run("fn on_redeem(params) { let x = ; }", serde_json::json!({})).unwrap_err();
        assert!(err.contains("doesn't compile"), "{}", err);
        assert!(check("fn on_redeem(params) { let x = ; }").is_err());
        assert!(check("fn on_redeem(params) { trust::sleep(1); }").is_ok());
    }

    #[test]
    fn a_runaway_loop_is_stopped() {
        let err = run("fn on_redeem(params) { loop { } }", serde_json::json!({})).unwrap_err();
        assert!(err.to_lowercase().contains("operations"), "{}", err);
    }

    #[test]
    fn the_math_scripts_need_is_there() {
        run(
            r#"
            let a = atan(1.0, 1.0);
            if (a - PI() / 4.0).abs() > 1e-9 { throw "atan(y, x) " + a; }
            let p = 0.5 ** 1.6;
            let m = max(1.0, 2.0) + min(1, 2);
            let f = floor(2.7);
            let s = sin(0.0) + cos(0.0) + sqrt(4.0);
            "#,
            serde_json::json!({}),
        )
        .unwrap();
    }

    #[test]
    fn string_literals_skip_comments() {
        let src = "// doom's \"not.me\"\nlet a = \"filters/swirl.lua\"; /* 'x.png' \"no.png\" */ let b = `img/jar.png`; let c = \"a\\\"b.png\"; let d = '\"';";
        assert_eq!(string_literals(src), ["filters/swirl.lua", "img/jar.png", "a\"b.png"]);
    }

    #[test]
    fn doom_rhai_compiles_and_is_a_redeem() {
        let path = crate::paths::scripts_dir().join("doom.rhai");
        let source = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {}", path.display(), e));
        assert!(is_redeem(&source));
        check(&source).unwrap();
        let sliders = crate::studio_app::script_sliders(&source);
        assert_eq!(sliders.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["swirl_intensity", "swirl_radius", "swirl_speed", "tumble_speed"]);
    }

    #[test]
    fn the_milk_jar_compiles_and_without_a_puppet_does_nothing() {
        let path = crate::paths::scripts_dir().join("milk_jar.rhai");
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(is_redeem(&source));
        check(&source).unwrap();
        let names: Vec<String> = crate::studio_app::script_sliders(&source).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["size", "offset_x", "offset_y", "shown", "drops", "radius", "viscosity", "splash", "pressure", "resolution", "tension", "gravity", "pour_speed", "fill_time", "nozzle_width", "cone_spread", "over_model", "color_r", "color_g", "color_b", "shadow_r", "shadow_g", "shadow_b", "texture_size", "texture_scroll", "refraction", "refraction_strength", "round_edge", "metaball_size", "edge", "wall_gap"]);
        // No Puppet in tests: it says so and stops at once
        execute(&path.to_string_lossy(), &source, serde_json::json!({ "target": "", "size": 1 })).unwrap();
        // With a target: it lasts the redeem's Duration by the clock (0.5 s
        // here), however long each frame's work takes
        let state = crate::state::get_state();
        state.hitboxes.write().insert("Test Avatar".into(), crate::types::Hitbox { world_x: 800.0, world_y: 300.0, world_width: 300.0, world_height: 500.0, world_center_x: 950.0, world_center_y: 550.0, active: true, ..Default::default() });
        let t = std::time::Instant::now();
        execute(&path.to_string_lossy(), &source, serde_json::json!({ "target": "Test Avatar", "duration": 0.5 })).unwrap();
        let took = t.elapsed().as_secs_f32();
        state.hitboxes.write().remove("Test Avatar");
        assert!((0.45..1.0).contains(&took), "lasted {} s for a 0.5 s Duration", took);
        assert!(crate::redeem_api::pictures(false).is_empty() && crate::redeem_api::pictures(true).is_empty(), "the jar is gone after");
    }

    #[test]
    fn summon_food_compiles_and_without_puppet_stops_at_once() {
        let path = crate::paths::scripts_dir().join("summon_food.rhai");
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(is_redeem(&source));
        check(&source).unwrap();
        let sliders: Vec<String> = crate::studio_app::script_sliders(&source).into_iter().map(|s| s.name).collect();
        assert_eq!(sliders, ["sound_at", "food_size"]);
        // Food size (%): the food's width times it (none set: as made)
        let engine = rhai::Engine::new();
        let ast = engine.compile(&source).unwrap();
        let width = |params: rhai::Map| engine.call_fn::<f64>(&mut rhai::Scope::new(), &ast, "food_size", (params,)).unwrap();
        let made = width(rhai::Map::new());
        let mut big = rhai::Map::new();
        big.insert("food_size".into(), rhai::Dynamic::from(150_i64));
        assert!(made > 0.05 && (width(big) - made * 1.5).abs() < 1e-9, "{made}");
        let lists = crate::studio_app::script_lists(&source);
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["picture", "sound", "chance"]);
        // Its files are there, next to it
        for f in ["summon_food/Summon Food.glb", "summon_food/cookie.png", "food_circle/letters.png", "food_circle/spinner.png", "food_circle/plate.png"] {
            assert!(path.parent().unwrap().join(f).is_file(), "{f} is missing");
        }
        // No Puppet in tests: the animation can't play, it stops there
        let t = std::time::Instant::now();
        execute(&path.to_string_lossy(), &source, serde_json::json!({ "target": "", "foods": [{ "picture": "C:/nope.png", "chance": 50 }] })).unwrap();
        assert!(t.elapsed().as_secs_f32() < 1.0, "it waited without a Puppet");
    }

    #[test]
    fn the_food_circle_turns_its_ring_for_its_duration_then_goes() {
        let path = crate::paths::scripts_dir().join("food_circle.rhai");
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(is_redeem(&source));
        check(&source).unwrap();
        let names: Vec<String> = crate::studio_app::script_sliders(&source).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["size", "pos_x", "pos_y", "spin_speed", "shown"]);
        let script = path.to_string_lossy().into_owned();
        let run = std::thread::spawn(move || execute(&script, &source, serde_json::json!({ "duration": 0.5, "spin_speed": 90 })).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(250));
        let shown = crate::redeem_api::pictures(false);
        let ring = shown.iter().find(|p| p.path.ends_with("spinner.png")).expect("the ring is drawn");
        assert!(ring.angle > 5.0, "the ring turns: {}°", ring.angle);
        assert!(shown.iter().any(|p| p.path.ends_with("plate.png") && p.angle == 0.0), "the plate stays still");
        let letters = shown.iter().find(|p| p.path.ends_with("letters.png")).expect("the letters are drawn");
        assert!((letters.angle + ring.angle).abs() < 1e-3, "the letters turn the other way: {}° and {}°", letters.angle, ring.angle);
        run.join().unwrap();
        assert!(!crate::redeem_api::pictures(false).iter().any(|p| p.path.contains("food_circle")), "gone after");
    }

    fn source(name: &str, x: f32, y: f32, w: f32, h: f32, is_target: bool) -> crate::StudioSource {
        crate::StudioSource {
            scene: "Scène".to_string(),
            name: name.to_string(),
            slot: 1,
            x,
            y,
            width: w,
            height: h,
            roll: 0.0,
            pitch: 0.0,
            yaw: 0.0,
            is_target,
            match_obs: false,
            is_visible: true,
            file_path: String::new(),
            default_x: x,
            default_y: y,
            default_width: w,
            default_height: h,
            default_roll: 0.0,
            mask_alpha: None,
            ignore: false,
        }
    }

    /// Run as a redeem runs it (custom_lua's dispatch by extension): the
    /// other source is pulled in and shrunk while it runs, and put back after.
    /// (Global sources: run with --test-threads=1, as custom_lua's doom test.)
    #[test]
    fn doom_rhai_pulls_a_source_in_and_puts_it_back() {
        let state = crate::state::get_state();
        {
            let mut sources = state.studio_sources.write();
            sources.clear();
            sources.push(source("TargetAvatar", 800.0, 400.0, 300.0, 400.0, true));
            sources.push(source("VictimSource", 100.0, 100.0, 200.0, 200.0, false));
        }
        let path = crate::paths::scripts_dir().join("doom.rhai").to_string_lossy().into_owned();
        let params = serde_json::json!({ "target": "TargetAvatar", "duration": 1.0, "speed": 4.5 });
        let run = std::thread::spawn(move || crate::custom_lua::execute_custom_script_sync(&path, params));

        std::thread::sleep(std::time::Duration::from_millis(450));
        let mid = state.studio_sources.read().iter().find(|s| s.name == "VictimSource").cloned().unwrap();
        assert!(mid.width < 200.0 && mid.height < 200.0, "not shrinking: {} x {}", mid.width, mid.height);
        assert!((mid.x, mid.y) != (100.0, 100.0), "not pulled");
        assert!(mid.roll != 0.0 && (mid.pitch != 0.0 || mid.yaw != 0.0), "not spinning and tumbling");

        run.join().unwrap().unwrap();
        let sources = state.studio_sources.read();
        let v = sources.iter().find(|s| s.name == "VictimSource").unwrap();
        assert_eq!((v.x, v.y, v.width, v.height, v.roll, v.pitch, v.yaw, v.is_visible), (100.0, 100.0, 200.0, 200.0, 0.0, 0.0, 0.0, true));
        let t = sources.iter().find(|s| s.name == "TargetAvatar").unwrap();
        assert_eq!((t.x, t.y, t.width, t.height), (800.0, 400.0, 300.0, 400.0), "the target itself isn't pulled");
    }
}
