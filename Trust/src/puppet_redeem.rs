//! The "🎭 Puppet" redeem type: a redeem that drives a Theater Puppet avatar
//! (the Theater-Puppet OBS plugin) through its procedure
//! `theater_puppet_command`: play an animation, toggle or ping-pong a shape
//! key, animate a shape key, show or hide a GLB, set a colour slot, show a
//! tile (by name, or next / random in a set; and a shape key with it). Each but the shape-key animation takes a
//! timer: then Puppet puts back what it changed.
//!
//! A GLB prefab ("prefab"): Puppet spawns a GLB that plays one of its
//! animations once (baked in Blender, no physics) and goes. Its impact
//! frames (Blender markers named "impact", which Theater Rig exports; the
//! file calls them contacts) are its impacts, as a throwable's hit: its
//! Impact Audio, and its Screen Shake and Impact Reaction set to On Impact.
//!
//! A prefab can also send a second Puppet command at each impact frame (its
//! `puppetAtImpact` setting): hide a GLB with a timer when the prefab grabs
//! it, a shape key when it hits… With no Puppet source of its own, it goes to
//! the prefab's.
//!
//! The redeem keeps the command as its `puppet` setting (the procedure's own
//! JSON); its text settings take the redeem's wildcards ({1}, {2}…) when it
//! fires. The Studio's form fills its lists from what the Puppets have.

use serde_json::{Value, json};

const PROC: &str = "theater_puppet_command";

/// Every string in `v` with the event's wildcards put in
fn with_wildcards(v: &Value, wildcards: &[String]) -> Value {
    match v {
        Value::String(s) => Value::String(crate::physics::resolve_wildcards(s, wildcards)),
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| (k.clone(), with_wildcards(v, wildcards))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(|v| with_wildcards(v, wildcards)).collect()),
        other => other.clone(),
    }
}

/// An impact reaction's Puppet animation (`impactReactions.puppet_animation`):
/// `clip` played once on `target` if it's a Puppet source, else on every
/// Puppet. Off the caller's thread (the physics step calls it).
pub fn play_reaction_animation(clip: &str, target: &str) {
    // (A second copy in the scene, "Puppet #2", is the same Puppet)
    let (clip, target) = (clip.to_string(), crate::obs_source::studio_key_source_name(target));
    let _ = std::thread::Builder::new().name("puppet-reaction-animation".into()).spawn(move || {
        let ask = |source: &str| {
            let args = json!({ "action": "animation", "mode": "once", "clip": clip, "source": source });
            crate::obs_procs::call_proc_json(PROC, &args.to_string()).and_then(|s| serde_json::from_str::<Value>(&s).ok())
        };
        let is_puppet = !target.is_empty() && puppets().iter().any(|p| p.get("source").and_then(|s| s.as_str()) == Some(target.as_str()));
        let mut out = ask(if is_puppet { &target } else { "" });
        if no_animation(out.as_ref(), &clip) && bring_back(&clip) {
            out = once_loaded(&clip, || ask(if is_puppet { &target } else { "" }));
        }
        match out {
            None => crate::obs_source::trust_log("[Puppet reaction] ⚠️ Theater Puppet isn't loaded"),
            Some(o) if o.get("ok").and_then(|v| v.as_bool()) == Some(false) => {
                crate::obs_source::trust_log(&format!("[Puppet reaction] ⚠️ \"{clip}\": {}", o.get("error").and_then(|e| e.as_str()).unwrap_or("failed")))
            }
            Some(_) => crate::obs_source::trust_log(&format!("[Puppet reaction] 🎬 \"{clip}\" on {}", if is_puppet { target.as_str() } else { "every Puppet" })),
        }
    });
}

/// Puppet's answer is that it has no animation `clip`
fn no_animation(answer: Option<&Value>, clip: &str) -> bool {
    !clip.is_empty() && answer.and_then(|o| o.get("error")).and_then(|e| e.as_str()) == Some(format!("no animation \"{clip}\"").as_str())
}

/// Asks again until Puppet has read `clip` (a few seconds at most)
fn once_loaded(clip: &str, ask: impl Fn() -> Option<Value>) -> Option<Value> {
    let start = std::time::Instant::now();
    loop {
        let out = ask();
        if !no_animation(out.as_ref(), clip) || start.elapsed().as_secs() >= 5 {
            return out;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

/// The file of the animation `clip` in `dir` or the folders in it (a DAE's or
/// a GLB's clip by its file's name)
fn clip_file(dir: &std::path::Path, clip: &str, deep: u32) -> Option<std::path::PathBuf> {
    let mut folders = Vec::new();
    for at in std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()) {
        if at.is_dir() {
            folders.push(at);
        } else if at.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(clip))
            && at.extension().is_some_and(|e| ["dae", "glb"].iter().any(|k| e.eq_ignore_ascii_case(k)))
        {
            return Some(at);
        }
    }
    folders.iter().filter(|_| deep > 0).find_map(|f| clip_file(f, clip, deep - 1))
}

/// A redeem imported before 0.2.8 had its animation put in Theater Scene's
/// own folder, which an update empties: its file, still with the redeem, goes
/// in Puppet's library. True when the library has it (Puppet reads it next).
fn bring_back(clip: &str) -> bool {
    let config = crate::paths::config_dir();
    let library = config.parent().unwrap_or(&config).join("theater-puppet").join("animations");
    if clip_file(&library, clip, 0).is_some() {
        return true;
    }
    let found = clip_file(&crate::paths::redeems_dir(), clip, 3)
        .or_else(|| clip_file(&crate::paths::data_dir().join("animations"), clip, 0));
    let Some(file) = found else { return false };
    let args = json!({ "action": "anim_add", "path": file.to_string_lossy() });
    let out = crate::obs_procs::call_proc_json(PROC, &args.to_string()).and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let ok = out.as_ref().and_then(|o| o.get("ok")).and_then(|v| v.as_bool()) == Some(true);
    crate::obs_source::trust_log(&if ok {
        format!("[Puppet redeem] 🎞 \"{clip}\" put in Puppet's animations, from {}", file.display())
    } else {
        format!("[Puppet redeem] ⚠️ \"{clip}\" not added to Puppet: {:?}", out.and_then(|o| o.get("error").cloned()))
    });
    ok
}

/// An animation picked in a dropdown of `names` (and the `specials`: (value,
/// label), like "its first"), or typed (Type: a name, or {1} for the viewer's
/// text). One not loaded any more is shown so. True when it changed
pub fn animation_picker(ui: &mut egui::Ui, id: &str, label: &str, value: &mut String, names: &[String], specials: &[(&str, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        let shown = specials
            .iter()
            .find(|(v, _)| *v == value.as_str())
            .map(|(_, l)| l.to_string())
            .unwrap_or_else(|| {
                if value.trim().is_empty() {
                    "(choose one)".to_string()
                } else if names.contains(value) || value.contains('{') {
                    value.clone()
                } else {
                    format!("{value} (not loaded)")
                }
            });
        egui::ComboBox::from_id_salt(id).selected_text(shown).width(240.0).show_ui(ui, |ui| {
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (v, l) in specials {
                    if ui.selectable_label(value.as_str() == *v, *l).clicked() {
                        *value = v.to_string();
                        changed = true;
                    }
                }
                for n in names {
                    if ui.selectable_label(value == n, n).clicked() {
                        *value = n.clone();
                        changed = true;
                    }
                }
                if names.is_empty() {
                    ui.label(egui::RichText::new("No animation loaded: ⚙ Puppet Configuration → 🎬 Animations → ➕ Add").italics());
                }
            });
        });
        // Typed instead: a name, or {1} (the viewer's text)
        let typing_id = ui.make_persistent_id((id, "typing"));
        let mut typing = ui.data(|d| d.get_temp::<bool>(typing_id)).unwrap_or_else(|| value.contains('{'));
        if ui.small_button("Type").on_hover_text("Type it instead: a name, or {1} for the viewer's text").clicked() {
            typing = !typing;
            ui.data_mut(|d| d.insert_temp(typing_id, typing));
        }
        if typing && ui.add(egui::TextEdit::singleline(value).desired_width(140.0)).changed() {
            changed = true;
        }
    });
    changed
}

/// Every animation the Puppets have (their own and their Animation folder's), once each
pub fn animation_names() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in puppets() {
        for a in p.get("animations").and_then(|a| a.as_array()).into_iter().flatten() {
            if let Some(n) = a.as_str() {
                if !out.iter().any(|o| o == n) {
                    out.push(n.to_string());
                }
            }
        }
    }
    out
}

/// The command a redeem's `puppet` setting holds, its wildcards put in
pub fn command(puppet: &Value, wildcards: &[String]) -> Value {
    with_wildcards(puppet, wildcards)
}

/// Fires a Puppet redeem (its settings `val`); false when Puppet isn't there
/// or said no
pub fn fire(val: &Value, wildcards: &[String]) -> bool {
    let Some(puppet) = val.get("puppet").filter(|p| p.is_object()) else {
        crate::obs_source::trust_log("[Puppet redeem] ⚠️ No Puppet command set");
        return false;
    };
    let args = command(puppet, wildcards);
    match crate::obs_procs::call_proc_json(PROC, &args.to_string()) {
        None => {
            crate::obs_source::trust_log("[Puppet redeem] ⚠️ Theater Puppet isn't loaded");
            false
        }
        Some(out) => {
            let out: Value = serde_json::from_str(&out).unwrap_or(json!({}));
            let clip = args.get("clip").and_then(|c| c.as_str()).unwrap_or("").to_string();
            if no_animation(Some(&out), &clip) && bring_back(&clip) {
                let ask = move || crate::obs_procs::call_proc_json(PROC, &args.to_string()).and_then(|s| serde_json::from_str(&s).ok());
                std::thread::spawn(move || once_loaded(&clip, ask));
                true
            } else if out.get("ok").and_then(|v| v.as_bool()) == Some(false) {
                crate::obs_source::trust_log(&format!("[Puppet redeem] ⚠️ {}", out.get("error").and_then(|v| v.as_str()).unwrap_or("failed")));
                false
            } else {
                crate::obs_source::trust_log(&format!("[Puppet redeem] 🎭 {}", args));
                // A GLB prefab: its contact section, timed by its contact frames
                if is_prefab(Some(&args)) {
                    prefab_effects(val, &out, at_impact(val, &args, wildcards));
                }
                true
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The Studio's form

/// What the Puppets have (Puppet's `list`), asked again every second while
/// the form is shown
fn puppets() -> Vec<Value> {
    static CACHE: parking_lot::Mutex<Option<(std::time::Instant, Vec<Value>)>> = parking_lot::Mutex::new(None);
    let mut cache = CACHE.lock();
    if cache.as_ref().is_none_or(|(t, _)| t.elapsed().as_secs_f32() > 1.0) {
        let list = crate::obs_procs::call_proc_json(PROC, r#"{"action":"list"}"#)
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.get("puppets").and_then(|p| p.as_array()).cloned())
            .unwrap_or_default();
        *cache = Some((std::time::Instant::now(), list));
    }
    cache.as_ref().map(|(_, l)| l.clone()).unwrap_or_default()
}

/// Pictures of a Puppet's tiles (Puppet's `tile_previews`, `ask` its
/// request without the action), as textures, asked again every 5 seconds
/// (name, set, picture)
fn tile_pictures(ctx: &egui::Context, ask: Value) -> Vec<(String, String, egui::TextureHandle)> {
    use base64::Engine;
    type Cache = std::collections::HashMap<String, (std::time::Instant, Vec<(String, String, egui::TextureHandle)>)>;
    static CACHE: parking_lot::Mutex<Option<Cache>> = parking_lot::Mutex::new(None);
    let mut args = ask;
    args["action"] = json!("tile_previews");
    args["size"] = json!(64);
    let key = args.to_string();
    let mut cache = CACHE.lock();
    let cache = cache.get_or_insert_with(Default::default);
    if let Some((t, pics)) = cache.get(&key) {
        if t.elapsed().as_secs_f32() < 5.0 {
            return pics.clone();
        }
    }
    let previews = crate::obs_procs::call_proc_json(PROC, &key)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("previews").and_then(|p| p.as_array()).cloned())
        .unwrap_or_default();
    let pics: Vec<(String, String, egui::TextureHandle)> = previews
        .iter()
        .filter_map(|p| {
            let name = p.get("name")?.as_str()?.to_string();
            let png = base64::prelude::BASE64_STANDARD.decode(p.get("png")?.as_str()?).ok()?;
            let img = image::load_from_memory(&png).ok()?.to_rgba8();
            let color = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            let set = p.get("set").and_then(|s| s.as_str()).unwrap_or("").to_string();
            Some((name.clone(), set, ctx.load_texture(format!("puppet_tile {key} {name}"), color, egui::TextureOptions::NEAREST)))
        })
        .collect();
    cache.insert(key, (std::time::Instant::now(), pics.clone()));
    pics
}

/// The pictures as buttons, the one named `current` lit; the name clicked
fn picture_picker(ui: &mut egui::Ui, pics: &[(String, egui::TextureHandle)], current: &str) -> Option<String> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        for (name, tex) in pics {
            ui.vertical(|ui| {
                let size = tex.size_vec2();
                let k = 56.0 / size.y.max(1.0);
                let lit = name.eq_ignore_ascii_case(current.trim());
                if ui.add(egui::ImageButton::new(egui::Image::new(tex).fit_to_exact_size(size * k)).selected(lit)).on_hover_text(name).clicked() {
                    picked = Some(name.clone());
                }
                ui.label(egui::RichText::new(name).small());
            });
        }
    });
    picked
}

const ACTIONS: [(&str, &str); 8] = [
    ("animation", "🎬 Play an animation"),
    ("shape", "🙂 Shape key on / off / ping-pong"),
    ("shape_anim", "📈 Animate a shape key"),
    ("glb", "👁 Show / hide a GLB"),
    ("group", "🔀 Show a GLB of a group"),
    ("tile", "🧩 Tile texture"),
    ("color", "🎨 Set a colour slot"),
    ("prefab", "📦 Spawn a GLB (prefab: plays once, then goes)"),
];

/// Whether a redeem's Puppet command spawns a GLB prefab (its contact section applies)
pub fn is_prefab(puppet: Option<&Value>) -> bool {
    puppet.and_then(|p| p.get("action")).and_then(|a| a.as_str()) == Some("prefab")
}

/// A GLB prefab's contact section (its redeem's settings `val`, Puppet's
/// `plan`): the Screen Shake and Impact Reaction set On Start now; at each
/// contact frame (seconds from now), the Impact Audio, and the shake and the
/// reaction set On Contact. On the avatar the prefab spawned with.
fn prefab_effects(val: &Value, plan: &Value, at_impact: Option<Value>) {
    use crate::physics::{ImpactReactionConfig, ShakeTiming};
    let text = |keys: &[&str]| keys.iter().find_map(|k| val.get(*k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty())).map(str::to_string);
    let sound = text(&["collisionSound", "collision_sound", "collisionSoundPath", "collision_sound_path"]);
    let map: std::collections::HashMap<String, Value> = val.as_object().map(|m| m.clone().into_iter().collect()).unwrap_or_default();
    let shake = crate::physics::parse_shake_config(&map);
    let reaction = ImpactReactionConfig::parse(val.get("impactReactions").or_else(|| val.get("impact_reactions")));
    let target = plan.get("source").and_then(|s| s.as_str()).unwrap_or("").to_string();
    let (w, h) = crate::obs_source::get_obs_canvas_resolution();
    let (cx, cy) = (w.max(1) as f32 * 0.5, h.max(1) as f32 * 0.5);
    let shakes = |when: ShakeTiming| shake.enabled && shake.timing == when;
    if shakes(ShakeTiming::Start) {
        crate::state::get_state().trigger_screen_shake(shake.duration, shake.intensity);
    }
    if let Some(r) = reaction.at(ShakeTiming::Start) {
        crate::physics::fire_impact_reaction(&r, &target, cx, cy);
    }
    let contacts: Vec<f64> = plan.get("contacts").and_then(|c| c.as_array()).map(|a| a.iter().filter_map(|t| t.as_f64()).filter(|t| t.is_finite() && *t >= 0.0).collect()).unwrap_or_default();
    let on_contact = reaction.at(ShakeTiming::Impact);
    let shake_on = shakes(ShakeTiming::Impact);
    if contacts.is_empty() || (sound.is_none() && !shake_on && on_contact.is_none() && at_impact.is_none()) {
        return;
    }
    let _ = std::thread::Builder::new().name("puppet-prefab-contacts".into()).spawn(move || {
        let start = std::time::Instant::now();
        for t in contacts {
            let at = start + std::time::Duration::from_secs_f64(t);
            if let Some(wait) = at.checked_duration_since(std::time::Instant::now()) {
                std::thread::sleep(wait);
            }
            if let Some(s) = &sound {
                let _ = crate::play_sound_str(s);
            }
            if shake_on {
                crate::state::get_state().trigger_screen_shake(shake.duration, shake.intensity);
            }
            if let Some(r) = &on_contact {
                crate::physics::fire_impact_reaction(r, &target, cx, cy);
            }
            if let Some(cmd) = &at_impact {
                let out = crate::obs_procs::call_proc_json(PROC, &cmd.to_string()).and_then(|s| serde_json::from_str::<Value>(&s).ok());
                match out {
                    Some(o) if o.get("ok").and_then(|v| v.as_bool()) == Some(false) => {
                        crate::obs_source::trust_log(&format!("[Puppet redeem] ⚠️ At the impact: {}", o.get("error").and_then(|e| e.as_str()).unwrap_or("failed")))
                    }
                    None => crate::obs_source::trust_log("[Puppet redeem] ⚠️ At the impact: Theater Puppet isn't loaded"),
                    Some(_) => crate::obs_source::trust_log(&format!("[Puppet redeem] 🎭 At the impact: {cmd}")),
                }
            }
            crate::obs_source::trust_log(&format!("[Puppet redeem] 💥 Prefab impact at {t:.2} s"));
        }
    });
}

/// A prefab redeem's command for its impact frames (`puppetAtImpact`), the
/// wildcards put in, to the prefab's Puppet source when it names none
fn at_impact(val: &Value, prefab: &Value, wildcards: &[String]) -> Option<Value> {
    let cmd = val.get("puppetAtImpact").filter(|c| c.get("action").and_then(|a| a.as_str()).is_some_and(|a| !a.is_empty()))?;
    let mut cmd = command(cmd, wildcards);
    if get_str(&cmd, "source", "").trim().is_empty() {
        cmd["source"] = prefab.get("source").cloned().unwrap_or(json!(""));
    }
    Some(cmd)
}

/// The prefab form's "At each impact frame, also" part: on, and its command
/// (the same form as the redeem's). True when it changed
pub fn at_impact_ui(ui: &mut egui::Ui, setting: &mut Option<Value>) -> bool {
    let mut changed = false;
    ui.add_space(8.0);
    let mut on = setting.is_some();
    if ui.checkbox(&mut on, "💥 At each impact frame, also a Puppet command").on_hover_text("Sent at each of the prefab's impact frames: hide a GLB of the avatar (with a timer to bring it back), a shape key, a tile… With no Puppet source, the prefab's.").changed() {
        *setting = on.then(|| json!({ "action": "glb", "source": "", "visible": false, "timer": 0.0 }));
        changed = true;
    }
    if setting.is_some() {
        ui.push_id("puppet_at_impact", |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                changed |= editor_ui(ui, setting);
            });
        });
    }
    changed
}

/// A GLB's animations (Puppet's `prefab_info`: name, seconds, contacts),
/// asked again every 2 seconds while the form shows it
fn prefab_clips(glb: &str) -> Option<Vec<(String, f64, usize)>> {
    type Cache = std::collections::HashMap<String, (std::time::Instant, Option<Vec<(String, f64, usize)>>)>;
    static CACHE: std::sync::LazyLock<parking_lot::Mutex<Cache>> = std::sync::LazyLock::new(|| parking_lot::Mutex::new(Cache::new()));
    let mut cache = CACHE.lock();
    if let Some((at, clips)) = cache.get(glb) {
        if at.elapsed().as_secs_f32() < 2.0 {
            return clips.clone();
        }
    }
    let clips = crate::obs_procs::call_proc_json(PROC, &json!({ "action": "prefab_info", "glb": glb }).to_string())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|v| v.get("ok").and_then(|o| o.as_bool()) == Some(true))
        .and_then(|v| v.get("clips").and_then(|c| c.as_array()).cloned())
        .map(|a| {
            a.iter()
                .map(|c| (c.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), c.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0), c.get("contacts").and_then(|k| k.as_array()).map_or(0, |k| k.len())))
                .collect()
        });
    cache.insert(glb.to_string(), (std::time::Instant::now(), clips.clone()));
    clips
}

fn get_str<'a>(cmd: &'a Value, key: &str, default: &'a str) -> &'a str {
    cmd.get(key).and_then(|v| v.as_str()).unwrap_or(default)
}

fn get_f(cmd: &Value, key: &str, default: f64) -> f64 {
    cmd.get(key).and_then(|v| v.as_f64()).unwrap_or(default)
}

/// A text setting with a List menu of the known values (▾ has no glyph in the font: a square); true when it changed
fn text_with_choices(ui: &mut egui::Ui, label: &str, cmd: &mut Value, key: &str, choices: &[String], hint: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        let mut s = get_str(cmd, key, "").to_string();
        if ui.add(egui::TextEdit::singleline(&mut s).hint_text(hint).desired_width(180.0)).changed() {
            cmd[key] = json!(s);
            changed = true;
        }
        if !choices.is_empty() {
            ui.menu_button("List", |ui| {
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for c in choices {
                        if ui.button(c).clicked() {
                            cmd[key] = json!(c);
                            changed = true;
                            ui.close_menu();
                        }
                    }
                });
            });
        }
    });
    changed
}

/// A tile's shape keys, `keys`: [{key, value}], each with its strength, one
/// added, one taken off. An old redeem's single `key` + `key_value` becomes
/// the first. `choices`: the GLB's keys. True when they changed
fn tile_keys_ui(ui: &mut egui::Ui, cmd: &mut Value, choices: &[String]) -> bool {
    let mut changed = false;
    if let Some(m) = cmd.as_object_mut() {
        let old = m.remove("key").and_then(|k| k.as_str().map(|s| s.trim().to_string())).filter(|k| !k.is_empty());
        let old_value = m.remove("key_value").and_then(|v| v.as_f64()).unwrap_or(1.0);
        if !m.get("keys").is_some_and(|k| k.is_array()) {
            m.insert("keys".into(), json!([]));
        }
        if let Some(k) = old {
            m["keys"].as_array_mut().unwrap().insert(0, json!({ "key": k, "value": old_value }));
            changed = true;
        }
    }
    ui.label("Shape keys with it (fading with the crossfade):");
    let list = cmd["keys"].as_array_mut().unwrap();
    let mut remove = None;
    for (i, entry) in list.iter_mut().enumerate() {
        ui.push_id(("tile_key", i), |ui| {
            if !entry.is_object() {
                *entry = json!({ "key": "", "value": 1.0 });
            }
            ui.horizontal(|ui| {
                changed |= text_with_choices(ui, "  Key:", entry, "key", choices, "its name in Blender, or {1}");
                if ui.small_button("✖").on_hover_text("Take this key off").clicked() {
                    remove = Some(i);
                }
            });
            changed |= slider(ui, "Its strength", entry, "value", 0.0..=1.0, 1.0, "");
        });
    }
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    if ui.small_button("➕ Shape key").on_hover_text("Another shape key held while the tile shows").clicked() {
        list.push(json!({ "key": "", "value": 1.0 }));
        changed = true;
    }
    changed
}

/// A choice among fixed (value, label) pairs; true when it changed
fn choice(ui: &mut egui::Ui, label: &str, cmd: &mut Value, key: &str, options: &[(&str, &str)]) -> bool {
    let current = get_str(cmd, key, options[0].0).to_string();
    let shown = options.iter().find(|(v, _)| *v == current).map(|(_, l)| *l).unwrap_or(options[0].1);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(("puppet_redeem", key)).selected_text(shown).show_ui(ui, |ui| {
            for (v, l) in options {
                if ui.selectable_label(current == *v, *l).clicked() && current != *v {
                    cmd[key] = json!(v);
                    changed = true;
                }
            }
        });
    });
    // A new form keeps its first choice
    if cmd.get(key).is_none() {
        cmd[key] = json!(options[0].0);
        changed = true;
    }
    changed
}

/// A number slider; true when it changed
fn slider(ui: &mut egui::Ui, label: &str, cmd: &mut Value, key: &str, range: std::ops::RangeInclusive<f64>, default: f64, suffix: &str) -> bool {
    let mut v = get_f(cmd, key, default);
    let changed = ui.add(egui::Slider::new(&mut v, range).text(label).suffix(suffix)).changed();
    if changed || cmd.get(key).is_none() {
        cmd[key] = json!(v);
    }
    changed
}

/// The Puppet redeem's settings; true when they changed
pub fn editor_ui(ui: &mut egui::Ui, setting: &mut Option<Value>) -> bool {
    let mut changed = false;
    let cmd = setting.get_or_insert_with(|| {
        changed = true;
        json!({ "action": "animation", "source": "", "mode": "once" })
    });
    if !cmd.is_object() {
        *cmd = json!({ "action": "animation" });
        changed = true;
    }
    let puppets = puppets();
    if puppets.is_empty() {
        ui.label(egui::RichText::new("Theater Puppet isn't running, or has no Puppet source: the lists below stay empty (you can still type the names).").italics().color(egui::Color32::from_rgb(148, 163, 184)));
    }
    ui.label(egui::RichText::new("Text fields take the redeem's wildcards: {1}, {2}… (e.g. a colour or a shape key a viewer typed).").italics().color(egui::Color32::from_rgb(148, 163, 184)));
    ui.add_space(4.0);

    // Which Puppet: its lists
    let names: Vec<String> = puppets.iter().filter_map(|p| p.get("source").and_then(|s| s.as_str()).map(String::from)).collect();
    changed |= text_with_choices(ui, "Puppet source:", cmd, "source", &names, "empty: every Puppet");
    let source = get_str(cmd, "source", "").to_string();
    // That Puppet's lists (none: the first's); a name not found shows none,
    // never another Puppet's
    let named = !source.trim().is_empty() && !source.contains('{');
    let puppet = if named { puppets.iter().find(|p| p.get("source").and_then(|s| s.as_str()) == Some(source.trim())) } else { puppets.first() };
    if named && puppet.is_none() && !puppets.is_empty() {
        ui.label(egui::RichText::new(format!("No Puppet source called \"{}\" now: pick one from the List.", source.trim())).small().color(egui::Color32::from_rgb(234, 179, 8)));
    }
    let list = |key: &str| -> Vec<String> {
        puppet.and_then(|p| p.get(key)).and_then(|a| a.as_array()).map(|a| a.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect()).unwrap_or_default()
    };
    let glbs: Vec<Value> = puppet.and_then(|p| p.get("glbs")).and_then(|g| g.as_array()).cloned().unwrap_or_default();
    let glb_choices: Vec<String> = glbs.iter().filter_map(|g| g.get("name").and_then(|n| n.as_str()).map(String::from)).collect();

    changed |= choice(ui, "Action:", cmd, "action", &ACTIONS);
    let action = get_str(cmd, "action", "animation").to_string();
    // The shape keys of the GLB picked (by name or number)
    let keys = |cmd: &Value| -> Vec<String> {
        let glb = get_str(cmd, "glb", "0").trim().to_string();
        let g = glb.parse::<usize>().ok().and_then(|i| glbs.get(i)).or_else(|| glbs.iter().find(|g| g.get("name").and_then(|n| n.as_str()).is_some_and(|n| n.eq_ignore_ascii_case(&glb))));
        g.and_then(|g| g.get("keys")).and_then(|k| k.as_array()).map(|k| k.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
    };

    match action.as_str() {
        "animation" => {
            changed |= choice(ui, "Play:", cmd, "mode", &[("once", "Once, then back"), ("loop", "Loop (in place of the idle motion)"), ("stop", "Stop the one playing once")]);
            if get_str(cmd, "mode", "once") != "stop" {
                // Every Puppet's (no source chosen), else that one's
                let names = if source.trim().is_empty() { animation_names() } else { list("animations") };
                let mut clip = get_str(cmd, "clip", "").to_string();
                if animation_picker(ui, "puppet_redeem_animation", "Animation:", &mut clip, &names, &[]) {
                    cmd["clip"] = json!(clip);
                    changed = true;
                }
            }
        }
        "shape" | "shape_anim" => {
            changed |= text_with_choices(ui, "GLB:", cmd, "glb", &glb_choices, "0 = the avatar, or its name");
            let k = keys(cmd);
            changed |= text_with_choices(ui, "Shape key:", cmd, "key", &k, "its name in Blender");
            if action == "shape" {
                changed |= choice(ui, "State:", cmd, "state", &[("on", "On (held)"), ("off", "Off (back to normal)"), ("pingpong", "Ping-pong (until turned off)")]);
                changed |= slider(ui, "Strength (on, ping-pong's top)", cmd, "value", 0.0..=1.0, 1.0, "");
                if get_str(cmd, "state", "on") == "pingpong" {
                    changed |= slider(ui, "Ping-pong: there and back", cmd, "period", 0.1..=10.0, 1.0, " s");
                }
            } else {
                changed |= slider(ui, "Range: from", cmd, "from", 0.0..=1.0, 0.0, "");
                changed |= slider(ui, "Range: to", cmd, "to", 0.0..=1.0, 1.0, "");
                changed |= slider(ui, "Duration", cmd, "duration", 0.1..=30.0, 1.0, " s");
                changed |= choice(ui, "Type:", cmd, "type", &[("up", "Increasing (from → to)"), ("down", "Decreasing (to → from)"), ("pingpong", "Ping-pong (from → to → from)")]);
                let mut show = cmd.get("show_at_start").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut hide = cmd.get("hide_at_end").and_then(|v| v.as_bool()).unwrap_or(false);
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut show, "Show the GLB at the start").changed() {
                        changed = true;
                    }
                    if ui.checkbox(&mut hide, "Hide it at the end").changed() {
                        changed = true;
                    }
                });
                cmd["show_at_start"] = json!(show);
                cmd["hide_at_end"] = json!(hide);
            }
        }
        "glb" => {
            changed |= text_with_choices(ui, "GLB:", cmd, "glb", &glb_choices, "0 = the avatar, or its name");
            // "visible": true, false or "toggle", as the procedure takes it
            let current = match cmd.get("visible") {
                Some(Value::Bool(true)) => "show",
                Some(Value::Bool(false)) => "hide",
                _ => "toggle",
            };
            let mut pick = json!({ "v": current });
            if choice(ui, "Visibility:", &mut pick, "v", &[("toggle", "Toggle"), ("show", "Show"), ("hide", "Hide")]) {
                changed = true;
            }
            cmd["visible"] = match get_str(&pick, "v", "toggle") {
                "show" => json!(true),
                "hide" => json!(false),
                _ => json!("toggle"),
            };
        }
        "group" => {
            changed |= text_with_choices(ui, "Group:", cmd, "group", &list("groups"), "as in the Puppet's properties");
            // That group's GLBs, then next / none
            let group = get_str(cmd, "group", "").trim().to_string();
            let mut picks: Vec<String> = glbs
                .iter()
                .filter(|g| g.get("group").and_then(|v| v.as_str()).is_some_and(|v| !group.is_empty() && v.trim().eq_ignore_ascii_case(&group)))
                .filter_map(|g| g.get("name").and_then(|n| n.as_str()).map(String::from))
                .collect();
            picks.extend(["next".to_string(), "none".to_string()]);
            if cmd.get("glb").is_none() {
                cmd["glb"] = json!("next");
                changed = true;
            }
            changed |= text_with_choices(ui, "Show:", cmd, "glb", &picks, "a GLB, next or none");
        }
        "tile" => {
            changed |= text_with_choices(ui, "GLB:", cmd, "glb", &glb_choices, "0 = the avatar, or its name");
            // The GLB picked: its tiles and materials
            let glb = get_str(cmd, "glb", "0").trim().to_string();
            let g = glb.parse::<usize>().ok().and_then(|i| glbs.get(i)).or_else(|| glbs.iter().find(|g| g.get("name").and_then(|n| n.as_str()).is_some_and(|n| n.eq_ignore_ascii_case(&glb))));
            // Its tile sets, each tile in order (Theater Rig: Make Tiles, or
            // the VRM's expressions converted: "expressions")
            let sets: Vec<(String, Vec<String>)> = g
                .and_then(|g| g.get("tile_sets"))
                .and_then(|m| m.as_object())
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(String::from)).collect()).unwrap_or_default())).collect())
                .unwrap_or_default();
            // An old redeem's grid (material, columns, rows, cell): it still works
            let old_grid = cmd.get("material").and_then(|v| v.as_str()).is_some_and(|m| !m.is_empty());
            if old_grid {
                ui.label(egui::RichText::new("This redeem uses the old grid form (material / columns / rows / cell): it still works. Pick a tile to switch it to the standard one.").small().color(egui::Color32::from_rgb(234, 179, 8)));
            }
            if cmd.get("name").is_none() {
                cmd["name"] = json!("next");
                changed = true;
            }
            let mut choices: Vec<String> = sets.iter().flat_map(|(_, n)| n.clone()).collect();
            choices.extend(["next".to_string(), "random".to_string()]);
            let before = get_str(cmd, "name", "").to_string();
            changed |= text_with_choices(ui, "Tile:", cmd, "name", &choices, "its name, next, random or {1}");
            let mut picked: Option<(String, String)> = None;
            let name = get_str(cmd, "name", "").trim().to_ascii_lowercase();
            if name == "next" || name == "random" {
                let set_names: Vec<String> = sets.iter().map(|(s, _)| s.clone()).collect();
                changed |= text_with_choices(ui, "In set:", cmd, "set", &set_names, "empty: all the GLB's tiles");
            }
            // Each set, its tiles seen (a wildcard GLB has none to show)
            if !glb.contains('{') && !sets.is_empty() {
                let pics = tile_pictures(ui.ctx(), json!({ "source": source, "glb": glb }));
                let current = get_str(cmd, "name", "").to_string();
                for (set, _) in &sets {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(if set.is_empty() { "(no set)" } else { set.as_str() }).strong());
                        if ui.small_button("▶ next").on_hover_text("Each time: the next tile of this set").clicked() {
                            picked = Some(("next".into(), set.clone()));
                        }
                        if ui.small_button("🎲 random").on_hover_text("Each time: another tile of this set").clicked() {
                            picked = Some(("random".into(), set.clone()));
                        }
                    });
                    let mine: Vec<(String, egui::TextureHandle)> = pics.iter().filter(|(_, s, _)| s == set).map(|(n, _, t)| (n.clone(), t.clone())).collect();
                    if let Some(name) = picture_picker(ui, &mine, &current) {
                        picked = Some((name, set.clone()));
                    }
                }
            } else if sets.is_empty() && !glb.contains('{') {
                ui.label(egui::RichText::new("This GLB has no tiles: make them in Theater Rig (Tile textures → Make Tiles, or Convert VRM Tiles), then export.").small().color(egui::Color32::from_rgb(148, 163, 184)));
            }
            if let Some((name, set)) = picked {
                cmd["name"] = json!(name);
                cmd["set"] = json!(set);
                changed = true;
            }
            // A tile picked: the old grid's settings go
            if old_grid && get_str(cmd, "name", "") != before {
                if let Some(m) = cmd.as_object_mut() {
                    for k in ["material", "columns", "rows", "cell"] {
                        m.remove(k);
                    }
                }
            }
            changed |= choice(ui, "State:", cmd, "state", &[("on", "On"), ("off", "Off (back to its own)"), ("toggle", "Toggle")]);
            // The shape keys held while the tile shows: they fade in and out
            // with its crossfade, and go with it
            changed |= tile_keys_ui(ui, cmd, &keys(cmd));
            // (A strength would slide the texture between tiles, not fade: the crossfade does that)
            if let Some(m) = cmd.as_object_mut() {
                m.remove("value");
            }
        }
        "color" => {
            let slots = list("colour_slots");
            // One slot, each slot its own colour, or the rainbow
            let mut mode = if cmd.get("reset").is_some() { "reset" } else if cmd.get("rainbow").is_some() { "rainbow" } else if cmd.get("gradient").is_some() { "gradient" } else if cmd.get("colors").is_some_and(|c| c.is_object()) { "each" } else { "one" }.to_string();
            ui.horizontal_wrapped(|ui| {
                ui.label("Set:");
                for (value, label) in [("one", "One slot"), ("each", "Each slot its own"), ("gradient", "🌗 Gradient"), ("rainbow", "🌈 Rainbow"), ("reset", "⏹ Back to normal")] {
                    if ui.selectable_label(mode == value, label).clicked() && mode != value {
                        mode = value.to_string();
                        changed = true;
                    }
                }
            });
            // A colour: the picker writes #rrggbb; the text can be a name, random, a wildcard or reset
            let colour_row = |ui: &mut egui::Ui, text: &mut String, hint: &str| -> bool {
                let mut changed = false;
                let parsed = text.trim_start_matches('#');
                let mut rgb = if parsed.len() == 6 { [0, 2, 4].map(|i| u8::from_str_radix(&parsed[i..i + 2], 16).unwrap_or(255)) } else { [255, 64, 128] };
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    *text = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                    changed = true;
                }
                if ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(120.0)).changed() {
                    changed = true;
                }
                if ui.button("Reset").on_hover_text("Back to the slot's own colour").clicked() {
                    *text = "reset".to_string();
                    changed = true;
                }
                changed
            };
            let hint = "#rrggbb, red, random, {1}";
            let keep = |cmd: &mut Value, keys: &[&str]| {
                if let Some(map) = cmd.as_object_mut() {
                    for k in ["slot", "color", "colors", "rainbow", "gradient", "reset"] {
                        if !keys.contains(&k) {
                            map.remove(k);
                        }
                    }
                }
            };
            match mode.as_str() {
                "each" => {
                    keep(cmd, &["colors"]);
                    let mut colors = cmd.get("colors").and_then(|c| c.as_object()).cloned().unwrap_or_default();
                    // A new list starts with the avatar's slots; any slot number can be added
                    if colors.is_empty() {
                        for sl in &slots {
                            colors.insert(sl.clone(), json!("random"));
                        }
                        changed = true;
                    }
                    let mut all: Vec<String> = colors.keys().cloned().collect();
                    all.sort_by_key(|s| s.parse::<u32>().unwrap_or(u32::MAX));
                    let mut remove = None;
                    let mut renumber = None;
                    for slot in &all {
                        let mut text = colors.get(slot).and_then(|c| c.as_str()).unwrap_or("").to_string();
                        let mut n: i64 = slot.parse().unwrap_or(0);
                        ui.horizontal(|ui| {
                            ui.label("Slot");
                            if ui.add(egui::DragValue::new(&mut n).range(0..=99)).on_hover_text("Its number: one this avatar has, or another avatar's").changed() {
                                renumber = Some((slot.clone(), n.to_string()));
                            }
                            if colour_row(ui, &mut text, hint) {
                                changed = true;
                            }
                            if ui.small_button("✕").on_hover_text("Not in this redeem").clicked() {
                                remove = Some(slot.clone());
                            }
                            if !slots.is_empty() && !slots.contains(slot) {
                                ui.label(egui::RichText::new("(not on this avatar)").small());
                            }
                        });
                        colors.insert(slot.clone(), json!(text));
                    }
                    if let Some((from, to)) = renumber.filter(|(_, to)| !colors.contains_key(to)) {
                        if let Some(v) = colors.remove(&from) {
                            colors.insert(to, v);
                            changed = true;
                        }
                    }
                    if let Some(r) = remove {
                        colors.remove(&r);
                        changed = true;
                    }
                    if ui.button("➕ Add slot").on_hover_text("Any slot number: one this avatar has, or another avatar's").clicked() {
                        let next = (0..100u32).find(|n| !colors.contains_key(&n.to_string())).unwrap_or(0);
                        colors.insert(next.to_string(), json!("random"));
                        changed = true;
                    }
                    cmd["colors"] = Value::Object(colors);
                    ui.label(egui::RichText::new("All at once, each its own: \"random\" on several slots gives each a different colour; an empty one stays as it is; a slot the avatar doesn't have is skipped.").small().color(egui::Color32::from_rgb(148, 163, 184)));
                }
                "reset" => {
                    keep(cmd, &["reset"]);
                    cmd["reset"] = json!(true);
                    ui.label(egui::RichText::new("The rainbow and the gradient off, every colour slot its own colour again (over the Transition), and the colour timers still running dropped. Test it here when a colour stays on.").small().color(egui::Color32::from_rgb(148, 163, 184)));
                }
                "gradient" => {
                    keep(cmd, &["gradient"]);
                    let g = cmd.get("gradient").filter(|g| g.is_object()).cloned().unwrap_or_else(|| json!({ "top": "#ff66b3", "bottom": "#3366ff", "direction": "down" }));
                    let mut top = g.get("top").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let mut bottom = g.get("bottom").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let mut direction = g.get("direction").and_then(|v| v.as_str()).unwrap_or("down").to_string();
                    let mut slots_text = g.get("slots").and_then(|v| v.as_array()).map(|a| a.iter().map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label("Direction:");
                        for (value, label) in [("down", "Top → bottom"), ("side", "Left → right (as seen)"), ("front", "Front → back")] {
                            if ui.selectable_label(direction == value, label).clicked() && direction != value {
                                direction = value.to_string();
                                changed = true;
                            }
                        }
                    });
                    let (first, second) = match direction.as_str() { "side" => ("Left:", "Right:"), "front" => ("Front:", "Back:"), _ => ("Top:", "Bottom:") };
                    ui.horizontal(|ui| {
                        ui.label(first);
                        if colour_row(ui, &mut top, hint) {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(second);
                        if colour_row(ui, &mut bottom, hint) {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Slots:");
                        if ui.add(egui::TextEdit::singleline(&mut slots_text).hint_text("empty: every slot; or 2, 3").desired_width(120.0)).changed() {
                            changed = true;
                        }
                        if !slots.is_empty() {
                            ui.label(egui::RichText::new(format!("(this avatar has: {})", slots.join(", "))).small());
                        }
                    });
                    let list: Vec<Value> = slots_text.split(',').map(str::trim).filter(|t| !t.is_empty()).map(|t| t.parse::<u64>().map(Value::from).unwrap_or_else(|_| json!(t))).collect();
                    let mut g = json!({ "top": top, "bottom": bottom, "direction": direction });
                    if !list.is_empty() {
                        g["slots"] = Value::Array(list);
                    }
                    cmd["gradient"] = g;
                    ui.label(egui::RichText::new("On the avatar standing still: hair from its roots to its tips, a skirt from the waist down; it stays on the body when she moves. The timer takes it off (over the Transition).").small().color(egui::Color32::from_rgb(148, 163, 184)));
                }
                "rainbow" => {
                    keep(cmd, &["rainbow"]);
                    let mut speed = cmd.pointer("/rainbow/speed").and_then(|v| v.as_f64()).unwrap_or(0.25);
                    let mut flow = cmd.pointer("/rainbow/flow").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if ui.add(egui::Slider::new(&mut speed, 0.0..=2.0).text("Turning (turns a second; 0 still)")).changed() {
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label("Flow:");
                        for (value, label) in [("", "One hue a slot"), ("down", "Down the part"), ("side", "Across"), ("front", "Front to back")] {
                            if ui.selectable_label(flow == value, label).clicked() && flow != value {
                                flow = value.to_string();
                                changed = true;
                            }
                        }
                    });
                    cmd["rainbow"] = if flow.is_empty() { json!({ "speed": speed }) } else { json!({ "speed": speed, "flow": flow }) };
                    ui.label(egui::RichText::new("Every slot of the avatar its own hue round the colour wheel. The timer turns it off (it fades out over the Transition).").small().color(egui::Color32::from_rgb(148, 163, 184)));
                }
                _ => {
                    keep(cmd, &["slot", "color"]);
                    let mut slot = get_f(cmd, "slot", slots.first().and_then(|s| s.parse().ok()).unwrap_or(0.0)) as i64;
                    ui.horizontal(|ui| {
                        ui.label("Colour slot:");
                        if ui.add(egui::DragValue::new(&mut slot).range(0..=99)).changed() {
                            changed = true;
                        }
                        if !slots.is_empty() {
                            ui.label(egui::RichText::new(format!("(this avatar has: {})", slots.join(", "))).small());
                        }
                    });
                    cmd["slot"] = json!(slot);
                    let mut text = get_str(cmd, "color", "#ff4080").to_string();
                    ui.horizontal(|ui| {
                        ui.label("Colour:");
                        if colour_row(ui, &mut text, hint) {
                            changed = true;
                        }
                    });
                    cmd["color"] = json!(text);
                }
            }
            // The change gliding: red, green and blue moving from the old to the new
            changed |= slider(ui, "Transition", cmd, "fade", 0.0..=10.0, 0.0, " s");
        }
        "prefab" => {
            ui.horizontal(|ui| {
                ui.label("GLB file:");
                let mut path = get_str(cmd, "glb", "").to_string();
                if ui.add(egui::TextEdit::singleline(&mut path).hint_text("C:\\path\\to\\prefab.glb").desired_width(260.0)).changed() {
                    cmd["glb"] = json!(path);
                    changed = true;
                }
                if ui.button("📂").on_hover_text("Pick the GLB").clicked() {
                    if let Some(p) = crate::studio_app::pick_file_dialog("GLB prefab", "glTF (*.glb, *.gltf) | *.glb *.gltf") {
                        cmd["glb"] = json!(p.to_string_lossy());
                        changed = true;
                    }
                }
            });
            let glb = get_str(cmd, "glb", "").trim().to_string();
            let clips = if glb.is_empty() || glb.contains('{') { None } else { prefab_clips(&glb) };
            let names: Vec<String> = clips.iter().flatten().map(|(n, _, _)| n.clone()).collect();
            let mut clip = get_str(cmd, "clip", "").to_string();
            if animation_picker(ui, "puppet_prefab_animation", "Animation:", &mut clip, &names, &[("", "Its first"), ("random", "Random")]) {
                cmd["clip"] = json!(clip);
                changed = true;
            }
            let wanted = get_str(cmd, "clip", "").trim().to_string();
            match &clips {
                None if !glb.is_empty() && !glb.contains('{') => {
                    ui.label(egui::RichText::new("Puppet can't read this GLB (is Theater Puppet running, and the path right?).").small().color(egui::Color32::from_rgb(234, 179, 8)));
                }
                Some(c) if c.is_empty() => {
                    ui.label(egui::RichText::new("This GLB has no animation: it shows for the time below, then goes.").small().color(egui::Color32::from_rgb(148, 163, 184)));
                }
                Some(c) => {
                    let shown = if wanted.is_empty() { c.first() } else { c.iter().find(|(n, _, _)| *n == wanted) };
                    let line = match shown {
                        Some((n, d, k)) if *k > 0 => format!("{n}: {d:.2} s, {k} impact frame(s): the Impact settings (below), and the command at each impact frame (further down) if on, run at each."),
                        Some((n, d, _)) => format!("{n}: {d:.2} s, no impact frame (in Blender: timeline markers named \"impact\", exported with Theater Rig enabled)."),
                        None if wanted == "random" => format!("One of its {} animations, picked each time.", c.len()),
                        None => "No animation of that name in this GLB.".to_string(),
                    };
                    ui.label(egui::RichText::new(line).small().color(egui::Color32::from_rgb(148, 163, 184)));
                }
                None => {}
            }
            // An armature with the avatar's bones (Hips, Spine…): it can follow the avatar's pose
            let mut follow = cmd.get("follow").and_then(|v| v.as_bool()).unwrap_or(true);
            if ui.checkbox(&mut follow, "🦴 Follow the avatar's armature").on_hover_text("When the GLB's armature has the avatar's bones (Theater Rig's names: Hips, Spine…), each bone moves with the avatar's, its shape keys too, and its own animation plays over that, lined up with the avatar. A GLB without them is placed below.").changed() {
                cmd["follow"] = json!(follow);
                changed = true;
            }
            let where_ = if follow { "Where, when it doesn't follow (no avatar bones): from the avatar's feet (metres), its right as seen, up, toward the camera" } else { "Where, from the avatar's feet (metres): its right as seen, up, toward the camera" };
            ui.label(egui::RichText::new(where_).small());
            changed |= slider(ui, "Right (-) / left (+)", cmd, "x", -3.0..=3.0, 0.0, " m");
            changed |= slider(ui, "Down (-) / up (+)", cmd, "y", -1.0..=3.0, 0.0, " m");
            changed |= slider(ui, "Back (-) / forward (+)", cmd, "z", -3.0..=3.0, 0.0, " m");
            changed |= slider(ui, "Size", cmd, "scale", 0.05..=10.0, 1.0, "×");
            changed |= slider(ui, "Turn", cmd, "turn", -180.0..=180.0, 0.0, "°");
            if clips.as_ref().is_some_and(|c| c.is_empty()) {
                changed |= slider(ui, "Shows for (no animation)", cmd, "hold", 0.5..=60.0, 3.0, " s");
            }
            ui.label(egui::RichText::new("At each impact frame: the Impact Audio, and the Screen Shake and Impact Reaction set to On Impact (Audio & Screen Shake, Impact Reactions below).").small().italics().color(egui::Color32::from_rgb(148, 163, 184)));
        }
        _ => {}
    }
    // A GLB dissolving in or out, a tile crossfading
    if matches!(action.as_str(), "glb" | "group" | "shape_anim" | "tile") {
        let label = if action == "tile" { "Crossfade" } else { "Fade (GLB in / out)" };
        changed |= slider(ui, label, cmd, "fade", 0.0..=5.0, 0.0, " s");
    }
    // Back as it was after that long (a shape-key animation and a prefab end by themselves; Back to normal is one already)
    if action != "shape_anim" && action != "prefab" && !(action == "color" && cmd.get("reset").is_some()) {
        if action == "color" && (cmd.get("rainbow").is_some() || cmd.get("gradient").is_some()) && get_f(cmd, "timer", 0.0) <= 0.0 {
            ui.colored_label(egui::Color32::from_rgb(234, 179, 8), "Timer 0: it stays on until a ⏹ Back to normal (and a second fire with 0 cancels the first one's timer).");
        }
        changed |= slider(ui, "Timer (then back as it was; 0 = it stays)", cmd, "timer", 0.0..=600.0, 0.0, " s");
        ui.label(egui::RichText::new("A colour, a GLB or group's Show, a tile and its shape key, a shape key, an animation: undone when the timer runs out.").small().color(egui::Color32::from_rgb(148, 163, 184)));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_go_into_every_text() {
        let cmd = json!({ "action": "color", "slot": 0, "color": "#{1}", "source": "Puppet {2}" });
        let out = command(&cmd, &["ff0000".to_string(), "Main".to_string()]);
        assert_eq!(out, json!({ "action": "color", "slot": 0, "color": "#ff0000", "source": "Puppet Main" }));
    }

    #[test]
    fn a_minimal_colour_redeem_file_loads() {
        // As written for the 🎨 Colour redeem: name, type and the command only
        let text = r#"{ "name": "🎨 Colour", "version": "1.0", "type": "puppet", "puppet": { "action": "color", "colors": { "3": "random" }, "timer": 120 } }"#;
        let c: crate::studio_app::RedeemConfig = serde_json::from_str(text).unwrap();
        assert_eq!((c.name.as_str(), c.redeem_type.as_str()), ("🎨 Colour", "puppet"));
        assert_eq!(c.puppet.unwrap()["colors"]["3"], "random");
    }

    #[test]
    fn every_slots_colour_takes_the_wildcards() {
        let cmd = json!({ "action": "color", "colors": { "0": "#{1}", "3": "#00ff88", "5": "reset" } });
        let out = command(&cmd, &["ff0000".to_string()]);
        assert_eq!(out["colors"], json!({ "0": "#ff0000", "3": "#00ff88", "5": "reset" }));
    }

    #[test]
    fn a_redeems_own_animation_file_is_found() {
        let dir = std::env::temp_dir().join(format!("theater_clip_{}", std::process::id()));
        let at = dir.join("Smash (2)").join("animations");
        std::fs::create_dir_all(&at).unwrap();
        std::fs::write(at.join("Knocked Out.dae"), "x").unwrap();
        std::fs::write(at.join("Other.mp3"), "x").unwrap();
        assert_eq!(clip_file(&dir, "knocked out", 3), Some(at.join("Knocked Out.dae")));
        assert_eq!(clip_file(&dir, "Other", 3), None);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(no_animation(Some(&json!({ "ok": false, "error": "no animation \"A\"" })), "A"));
        assert!(!no_animation(Some(&json!({ "ok": true })), "A") && !no_animation(None, "A"));
    }

    #[test]
    fn a_prefabs_impact_command_goes_to_its_puppet() {
        let prefab = json!({ "action": "prefab", "glb": "thief.glb", "source": "🎭 Theater Puppet 3" });
        // No source of its own: the prefab's; the wildcards put in
        let val = json!({ "puppetAtImpact": { "action": "glb", "glb": "{1}", "visible": false, "timer": 2.5, "source": "" } });
        let cmd = at_impact(&val, &prefab, &["Beard".to_string()]).unwrap();
        assert_eq!(cmd, json!({ "action": "glb", "glb": "Beard", "visible": false, "timer": 2.5, "source": "🎭 Theater Puppet 3" }));
        // Its own source is kept
        let val = json!({ "puppetAtImpact": { "action": "shape", "key": "Blink", "source": "Other" } });
        assert_eq!(at_impact(&val, &prefab, &[]).unwrap()["source"], "Other");
        // None set (or no action): nothing sent
        assert!(at_impact(&json!({}), &prefab, &[]).is_none());
        assert!(at_impact(&json!({ "puppetAtImpact": {} }), &prefab, &[]).is_none());
        // Saved in the redeem's file as puppetAtImpact
        let c: crate::studio_app::RedeemConfig = serde_json::from_str(r#"{ "name": "Thief", "version": "1.0", "type": "puppet", "puppet": { "action": "prefab" }, "puppetAtImpact": { "action": "glb" } }"#).unwrap();
        assert_eq!(c.puppet_at_impact.unwrap()["action"], "glb");
    }

    #[test]
    fn a_redeem_without_puppet_or_command_says_no() {
        // No OBS in tests: no Puppet to call
        assert!(!fire(&json!({ "type": "puppet" }), &[]));
        assert!(!fire(&json!({ "type": "puppet", "puppet": { "action": "list" } }), &[]));
    }
}
