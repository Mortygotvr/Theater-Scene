//! What a redeem script can have Theater do (`trust.*` in Lua, `trust::*` in
//! Rhai), on JSON values, so both languages do exactly the same: spawn water,
//! throwables, fire, lightning and reactions through the redeem engine, play
//! sounds, wait, read the canvas, targets and sources, and move sources (each
//! put back as it was when the script ends: `reset_source(s)`).

use std::path::Path;

use crate::custom_lua::{PRE_REDEEM_POSES, restore_source_to_last_pose};
use crate::studio_app::SourceTransformSnapshot;

/// Paths a script hands over that are relative and name a file next to the
/// script become that file's full path: an imported redeem (.red) brings
/// its own files, like doom's "filters/swirl.lua". Anything else is left to
/// the usual lookup (the Theater folder, filters).
pub fn localize_paths(script: Option<&Path>, val: &mut serde_json::Value) {
    fn localize(dir: &Path, val: &mut serde_json::Value) {
        match val {
            serde_json::Value::String(s) => {
                let path = Path::new(s.as_str());
                if !s.starts_with("data:") && s.len() < 1024 && path.is_relative() && path.extension().is_some() {
                    let full = dir.join(path);
                    if full.is_file() {
                        *s = full.to_string_lossy().into_owned();
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(|v| localize(dir, v)),
            serde_json::Value::Object(map) => map.values_mut().for_each(|v| localize(dir, v)),
            _ => {}
        }
    }
    if let Some(dir) = script.and_then(|s| s.parent()) {
        localize(dir, val);
    }
}

/// Fires what a script built, as a redeem dispatch.
pub fn dispatch(script: Option<&Path>, mut val: serde_json::Value) -> bool {
    localize_paths(script, &mut val);
    match serde_json::to_string(&val) {
        Ok(json) => crate::studio_app::dispatch_test_redeem_json(&json),
        Err(_) => false,
    }
}

/// `trigger(text)`: JSON text, or (when it isn't JSON) a dispatch as is.
pub fn trigger_text(script: Option<&Path>, text: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(val) => dispatch(script, val),
        Err(_) => crate::studio_app::dispatch_test_redeem_json(text),
    }
}

/// What a spawn call makes: the dispatch's type
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spawn {
    Water,
    /// A throwable: its own `type` if it has one, else "image"
    Throwable,
    Fire,
    Lightning,
    Reaction,
}

/// Spawns `opts` as `kind`. `redeem_key`: the redeem's own (its params'),
/// given to what it spawns unless the script gave one.
pub fn spawn(script: Option<&Path>, redeem_key: &str, kind: Spawn, mut opts: serde_json::Value) -> bool {
    if let serde_json::Value::Object(map) = &mut opts {
        let type_ = match kind {
            Spawn::Water => Some("webgl-water"),
            Spawn::Throwable => (!map.contains_key("type")).then_some("image"),
            Spawn::Fire => Some("webgl-fire"),
            Spawn::Lightning => Some("webgl-lightning"),
            Spawn::Reaction => Some("reaction"),
        };
        if let Some(t) = type_ {
            map.insert("type".to_string(), serde_json::json!(t));
        }
        if kind != Spawn::Reaction && !map.contains_key("redeem_key") && !redeem_key.is_empty() {
            map.insert("redeem_key".to_string(), serde_json::json!(redeem_key));
        }
    }
    dispatch(script, opts)
}

/// A Theater Puppet command: its `theater_puppet_command` procedure's JSON
/// (remote.rs in Theater-Puppet), files named next to the script made full
/// paths. Puppet's answer, or {ok: false, error} when Puppet isn't loaded.
pub fn puppet(script: Option<&Path>, mut val: serde_json::Value) -> serde_json::Value {
    localize_paths(script, &mut val);
    crate::obs_procs::call_proc_json("theater_puppet_command", &val.to_string())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({ "ok": false, "error": "Theater Puppet isn't loaded" }))
}

pub fn play_sound(script: Option<&Path>, sound: &str) {
    let mut sound = serde_json::Value::String(sound.to_string());
    localize_paths(script, &mut sound);
    crate::play_sound_str(sound.as_str().unwrap_or_default());
}

/// Waits (at most a minute at a time): scripts run on a thread of their own
pub fn sleep(seconds: f64) {
    if seconds > 0.0 {
        std::thread::sleep(std::time::Duration::from_secs_f64(seconds.min(60.0)));
    }
}

pub fn canvas_size() -> (u32, u32) {
    crate::obs_source::get_obs_canvas_resolution()
}

/// A target's place: {name, x, y, width, height, center_x, center_y, active};
/// one not found is the whole canvas, not active.
pub fn target_info(target_name: &str) -> serde_json::Value {
    let state = crate::state::get_state();
    let hitboxes = state.hitboxes.read();
    let slots = state.target_slots.read();
    if let Some((name, hb)) = crate::resolve_target_hitbox(target_name, &slots, &hitboxes) {
        let cx = if hb.world_center_x > 0.0 { hb.world_center_x } else { hb.world_x + hb.world_width * 0.5 };
        let cy = if hb.world_center_y > 0.0 { hb.world_center_y } else { hb.world_y + hb.world_height * 0.5 };
        serde_json::json!({
            "name": name, "x": hb.world_x, "y": hb.world_y, "width": hb.world_width, "height": hb.world_height,
            "center_x": cx, "center_y": cy, "active": hb.active,
        })
    } else {
        let (cw, ch) = canvas_size();
        serde_json::json!({
            "name": target_name, "x": 0.0, "y": 0.0, "width": cw as f32, "height": ch as f32,
            "center_x": cw as f32 * 0.5, "center_y": ch as f32 * 0.5, "active": false,
        })
    }
}

/// The names of the sources that are targets
pub fn targets() -> Vec<String> {
    let state = crate::state::get_state();
    let sources = state.studio_sources.read();
    sources.iter().filter(|s| s.is_target).map(|s| s.name.clone()).collect()
}

/// Every Studio source: where it is now, its default and its last pose sent
pub fn sources() -> Vec<serde_json::Value> {
    let state = crate::state::get_state();
    let sources = state.studio_sources.read();
    sources
        .iter()
        .map(|s| {
            let last = crate::studio_app::LAST_SENT_POSE
                .read()
                .get(&s.name)
                .cloned()
                .or_else(|| PRE_REDEEM_POSES.lock().get(&s.name).cloned())
                .unwrap_or_else(|| snapshot(s));
            serde_json::json!({
                "name": s.name, "scene": s.scene, "slot": s.slot,
                "x": s.x, "y": s.y, "width": s.width, "height": s.height,
                "roll": s.roll, "pitch": s.pitch, "yaw": s.yaw,
                "is_target": s.is_target, "match_obs": s.match_obs, "is_visible": s.is_visible,
                "default_x": s.default_x, "default_y": s.default_y,
                "default_width": s.default_width, "default_height": s.default_height, "default_roll": s.default_roll,
                "last_pose_x": last.x, "last_pose_y": last.y,
                "last_pose_width": last.width, "last_pose_height": last.height,
                "last_pose_roll": last.roll, "last_pose_pitch": last.pitch, "last_pose_yaw": last.yaw,
                "last_pose_visible": last.is_visible,
            })
        })
        .collect()
}

fn snapshot(s: &crate::StudioSource) -> SourceTransformSnapshot {
    SourceTransformSnapshot {
        source_name: s.name.clone(),
        x: s.x,
        y: s.y,
        width: s.width,
        height: s.height,
        roll: s.roll,
        pitch: s.pitch,
        yaw: s.yaw,
        is_visible: s.is_visible,
        filters: None,
        volume: None,
    }
}

/// Every source's pose now, for `reset_source(s)` to go back to (a script
/// starting does it).
pub fn snapshot_poses() {
    let state = crate::state::get_state();
    let sources = state.studio_sources.read();
    let mut pre = PRE_REDEEM_POSES.lock();
    pre.clear();
    for s in sources.iter() {
        pre.insert(s.name.clone(), snapshot(s));
    }
}

/// Changes a source's transform: the fields of `opts` given (x, y, width,
/// height, roll, pitch, yaw: numbers; is_visible). False when there's none.
pub fn set_source_transform(source_name: &str, opts: &serde_json::Value) -> bool {
    let state = crate::state::get_state();
    let mut sources = state.studio_sources.write();
    let Some(s) = sources.iter_mut().find(|s| s.name.eq_ignore_ascii_case(source_name)) else { return false };
    PRE_REDEEM_POSES.lock().entry(s.name.clone()).or_insert_with(|| snapshot(s));
    let num = |k: &str| opts.get(k).and_then(|v| v.as_f64()).map(|v| v as f32);
    if let Some(v) = num("x") { s.x = v; }
    if let Some(v) = num("y") { s.y = v; }
    if let Some(v) = num("width") { s.width = v; }
    if let Some(v) = num("height") { s.height = v; }
    if let Some(v) = num("roll") { s.roll = v; }
    if let Some(v) = num("pitch") { s.pitch = v; }
    if let Some(v) = num("yaw") { s.yaw = v; }
    if let Some(v) = opts.get("is_visible").and_then(|v| v.as_bool()) { s.is_visible = v; }
    true
}

pub fn move_source(source_name: &str, x: f32, y: f32) -> bool {
    set_source_transform(source_name, &serde_json::json!({ "x": x, "y": y }))
}

/// Puts a source back to its last pose sent
pub fn reset_source(source_name: &str) -> bool {
    let state = crate::state::get_state();
    let mut sources = state.studio_sources.write();
    let Some(s) = sources.iter_mut().find(|s| s.name.eq_ignore_ascii_case(source_name)) else { return false };
    restore_source_to_last_pose(s);
    let src = s.clone();
    drop(sources);
    crate::queue_studio_transform_update(&src);
    true
}

/// Puts every source back to its last pose sent; how many
pub fn reset_sources() -> usize {
    let state = crate::state::get_state();
    let mut sources = state.studio_sources.write();
    let updated: Vec<crate::StudioSource> = sources
        .iter_mut()
        .map(|s| {
            restore_source_to_last_pose(s);
            s.clone()
        })
        .collect();
    drop(sources);
    for src in &updated {
        crate::queue_studio_transform_update(src);
    }
    updated.len()
}

/// Makes every source's pose now the one to go back to; how many
pub fn save_source_poses() -> usize {
    let state = crate::state::get_state();
    let sources = state.studio_sources.read();
    let mut pre = PRE_REDEEM_POSES.lock();
    let mut last_pose = crate::studio_app::LAST_SENT_POSE.write();
    for s in sources.iter() {
        pre.insert(s.name.clone(), snapshot(s));
        last_pose.insert(s.name.clone(), snapshot(s));
    }
    sources.len()
}

/// A Theater Puppet's point on the canvas: "root" (the first Puppet's root
/// bone), "Puppet 2:Head", a palm…, as [x, y, depth] (depth: metres from
/// Puppet's camera, for sizing things with the avatar). None: no such Puppet
/// or point.
pub fn puppet_point(spec: &str) -> Option<[f32; 3]> {
    let state = crate::state::get_state();
    let slots = state.target_slots.read().clone();
    let masks = state.masks.read();
    crate::puppet_parts::point(spec, &slots, &masks).map(|(x, y, d)| [x, y, d])
}

/// Pictures read for masks, by path: (width, height, RGBA)
static MASK_PICTURES: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<String, std::sync::Arc<(u32, u32, Vec<u8>)>>>> =
    std::sync::LazyLock::new(Default::default);

/// A collision mask named `name` from a picture file (its solid pixels, by
/// alpha), at (x, y) on the canvas, `w` × `h`: what water, throwables and
/// reactions aimed at `name` hit, with no OBS source (nothing on screen).
/// Called again with the same picture, it only moves (no rescan). With
/// `with_target`, that target's solid pixels are solid in it too, made again
/// each call (a jar's milk lands on the avatar in it). The picture is read at
/// most 256 pixels a side. False when the picture can't be read.
pub fn set_mask(script: Option<&Path>, name: &str, picture: &str, x: f32, y: f32, w: f32, h: f32, with_target: Option<&str>) -> bool {
    let mut path = serde_json::Value::String(picture.to_string());
    localize_paths(script, &mut path);
    let path = path.as_str().unwrap_or_default().to_string();
    let pic = {
        let mut cache = MASK_PICTURES.lock();
        match cache.get(&path) {
            Some(p) => p.clone(),
            None => {
                let found = Path::new(&path).is_file().then(|| std::path::PathBuf::from(&path)).or_else(|| crate::paths::find_file(&path));
                let Some(img) = found.and_then(|f| image::open(f).ok()) else { return false };
                let img = if img.width().max(img.height()) > 256 { img.resize(256, 256, image::imageops::FilterType::Triangle) } else { img };
                let rgba = img.to_rgba8();
                let p = std::sync::Arc::new((rgba.width(), rgba.height(), rgba.into_raw()));
                cache.insert(path.clone(), p.clone());
                p
            }
        }
    };
    let (pw, ph, ref rgba) = *pic;
    let transform = crate::types::SourceTransform {
        pos_x: x,
        pos_y: y,
        scale_x: w / pw.max(1) as f32,
        scale_y: h / ph.max(1) as f32,
        rot_deg: 0.0,
        ..Default::default()
    };
    let state = crate::state::get_state();
    {
        // hitboxes before masks, as everywhere else
        let mut hitboxes = state.hitboxes.write();
        let mut masks = state.masks.write();
        if let Some(mask) = masks.get_mut(name).filter(|m| with_target.is_none() && (m.width, m.height) == (pw, ph)) {
            mask.transform = transform;
            if let Some(hb) = hitboxes.get_mut(name) {
                crate::tracker::reproject_hitbox(hb, mask);
            }
            return true;
        }
    }
    let config = *state.config.read();
    let (hitbox, mut mask, grid) = crate::tracker::scan_rgba_with_transform(rgba, pw, ph, pw * 4, &transform, &config);
    if let Some(other) = with_target {
        let slots = state.target_slots.read();
        let masks = state.masks.read();
        if let Some((_, other)) = crate::resolve_target_mask(other, &slots, &masks) {
            for ly in 0..mask.height {
                for lx in 0..mask.width {
                    let i = (ly * mask.width + lx) as usize;
                    if !mask.mask[i] {
                        let (wx, wy) = mask.local_to_world(lx as f32 + 0.5, ly as f32 + 0.5);
                        mask.mask[i] = other.is_solid_world(wx, wy);
                    }
                }
            }
        }
    }
    state.hitboxes.write().insert(name.to_string(), hitbox);
    state.masks.write().insert(name.to_string(), mask);
    state.pixel_grids.write().insert(name.to_string(), grid);
    true
}

/// Takes a mask set_mask made away
pub fn remove_mask(name: &str) {
    let state = crate::state::get_state();
    state.hitboxes.write().remove(name);
    state.masks.write().remove(name);
    state.pixel_grids.write().remove(name);
}

/// A picture a redeem draws itself in Theater's overlay (no OBS source),
/// moved by the redeem each frame: `draw_picture` / `draw_picture_behind`.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// Its file, found (next to the script, the Theater folders)
    pub path: String,
    /// Where on the canvas: top left, size
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Drawn behind a Puppet's avatar: (its Puppet source, "" the first; the
    /// distance from Puppet's camera it's at, metres), hidden where the
    /// avatar is nearer. None: over everything.
    pub behind: Option<(String, f32)>,
    /// Turned about its middle, degrees clockwise
    pub angle: f32,
}

/// The pictures redeems draw, by their id (drawn in id order)
pub static PICTURES: std::sync::LazyLock<parking_lot::Mutex<std::collections::BTreeMap<String, Picture>>> =
    std::sync::LazyLock::new(Default::default);

/// Shows (or moves) the picture `id`. False when its file isn't found.
pub fn draw_picture(script: Option<&Path>, id: &str, picture: &str, x: f32, y: f32, w: f32, h: f32, angle: f32, behind: Option<(String, f32)>) -> bool {
    let mut path = serde_json::Value::String(picture.to_string());
    localize_paths(script, &mut path);
    let path = path.as_str().unwrap_or_default().to_string();
    let found = if Path::new(&path).is_file() { Some(std::path::PathBuf::from(&path)) } else { crate::paths::find_file(&path) };
    let Some(found) = found else { return false };
    let path = found.to_string_lossy().into_owned();
    PICTURES.lock().insert(id.to_string(), Picture { path, x, y, w, h, behind, angle });
    true
}

pub fn remove_picture(id: &str) {
    PICTURES.lock().remove(id);
}

/// The pictures to draw: those behind avatars, or those over everything
pub fn pictures(behind: bool) -> Vec<Picture> {
    PICTURES.lock().values().filter(|p| p.behind.is_some() == behind).cloned().collect()
}

#[cfg(test)]
mod tests {
    /// A redeem's pictures: found next to its script, moved, sorted into
    /// behind / over, then gone; a file that isn't there is refused.
    #[test]
    fn a_redeems_pictures_are_found_moved_and_removed() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        assert!(super::draw_picture(Some(&script), "t_front", "milk_jar/jar_front.png", 1.0, 2.0, 30.0, 40.0, 0.0, None));
        assert!(super::draw_picture(Some(&script), "t_back", "milk_jar/jar_back.png", 1.0, 2.0, 30.0, 40.0, 0.0, Some((String::new(), 2.15))));
        assert!(super::draw_picture(Some(&script), "t_front", "milk_jar/jar_front.png", 5.0, 6.0, 30.0, 40.0, 0.0, None));
        let over: Vec<_> = super::pictures(false).into_iter().filter(|p| p.path.ends_with("jar_front.png")).collect();
        assert_eq!(over.len(), 1);
        assert_eq!((over[0].x, over[0].y), (5.0, 6.0), "moved, not doubled");
        assert!(std::path::Path::new(&over[0].path).is_file());
        assert!(super::pictures(true).iter().any(|p| p.path.ends_with("jar_back.png") && p.behind == Some((String::new(), 2.15))));
        assert!(!super::draw_picture(Some(&script), "t_none", "milk_jar/nothing.png", 0.0, 0.0, 1.0, 1.0, 0.0, None));
        super::remove_picture("t_front");
        super::remove_picture("t_back");
        assert!(!super::pictures(false).iter().any(|p| p.path.ends_with("jar_front.png")));
    }

    /// The milk jar's mask: its glass a wall following the jar (open inside
    /// and outside it), where the redeem puts it (no OBS source); moved
    /// without a rescan; then gone.
    #[test]
    fn a_mask_from_a_picture_is_solid_where_the_picture_is() {
        let script = crate::paths::scripts_dir().join("milk_jar.rhai");
        let name = "Test Jar Mask";
        // The 2048² picture at (100, 50), 512² on the canvas: 1/4 scale
        assert!(super::set_mask(Some(&script), name, "milk_jar/jar_mask.png", 100.0, 50.0, 512.0, 512.0, None));
        let solid = |x: f32, y: f32| crate::state::get_state().masks.read().get(name).unwrap().is_solid_world(x, y);
        // The picture's left wall (290, 1000) and its bottom are cyan; its
        // corner (10, 10), its middle and (1024, 1950) clear
        assert!(solid(100.0 + 290.0 / 4.0, 50.0 + 1000.0 / 4.0), "the jar's wall is solid");
        assert!(!solid(100.0 + 10.0 / 4.0, 50.0 + 10.0 / 4.0), "outside the jar is open");
        assert!(!solid(100.0 + 256.0, 50.0 + 256.0), "the middle of the jar is open");
        assert!(!solid(100.0 + 256.0, 50.0 + 1950.0 / 4.0), "low inside is open");
        assert!(solid(100.0 + 256.0, 50.0 + 2030.0 / 4.0), "under the bottom is solid");
        // Moved 300 px right: the same, there
        assert!(super::set_mask(Some(&script), name, "milk_jar/jar_mask.png", 400.0, 50.0, 512.0, 512.0, None));
        assert!(!solid(400.0 + 256.0, 50.0 + 256.0));
        assert!(solid(400.0 + 256.0, 50.0 + 2030.0 / 4.0));
        super::remove_mask(name);
        assert!(crate::state::get_state().masks.read().get(name).is_none());
        assert!(!super::set_mask(Some(&script), name, "milk_jar/nothing.png", 0.0, 0.0, 10.0, 10.0, None));
    }
}
