//! Body parts of a Theater Puppet source (Theater Puppet, its own plugin):
//! a redeem can aim at one, and a hit says which one it landed on.
//!
//! A target names a part after a colon, `Puppet:head`, or alone, `head`
//! (the avatar in slot 1). Parts: torso, head, left_arm, right_arm,
//! left_hand, right_hand, left_leg, right_leg, left_foot, right_foot (the
//! avatar's own left and right). Everything else about the target (its box,
//! its mask) is the source's, as without a part, so a throw aimed at the
//! head still hits the arm in its way.
//!
//! Puppet answers through OBS's procedures (obs_procs::puppet_parts /
//! puppet_part_at) in its source's own pixels; the target's collision mask
//! turns them into canvas points and back. Every hit is announced on the
//! `theater_scene_impact` signal, with the part for a Puppet source.
//!
//! A Puppet Character (an avatar Puppet draws in a Puppet's picture: a
//! friend…) is a target of its own, by its source's name, with its own mask:
//! the Puppet's scan shares its pixels out by whose they are (Figures, from
//! obs_procs::puppet_figures), so the Puppet's mask is only its own avatar
//! and each Character's only that Character. Its parts are as a Puppet's
//! (`Friend:head`); it moves with its Puppet's scene item (host_of).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::tracker::CollisionMask;

pub const PARTS: [&str; 10] = [
    "torso", "head", "left_arm", "right_arm", "left_hand", "right_hand", "left_leg", "right_leg", "left_foot", "right_foot",
];

/// How long a source's parts are kept before asking Puppet again (it
/// redraws them ten times a second)
const FRESH: Duration = Duration::from_millis(100);
const NOT_PUPPET_FRESH: Duration = Duration::from_secs(2);

/// Each Puppet source's parts as hitboxes of their own, "Source:part":
/// the source's box and mass, centred on the part. Every effect aims at a
/// target's centre (resolve_target_hitbox), so they all aim at the part,
/// and still collide with the whole source. Called every frame (the
/// Throwables Layer's tick), it works at most every FRESH.
pub fn refresh_hitboxes() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < FRESH) {
            return;
        }
        *last = Some(Instant::now());
    }
    let state = crate::state::get_state();
    // The masks' placements, copied (no lock held while Puppet is asked)
    let placed: Vec<(String, u32, u32, crate::types::SourceTransform, f32, f32)> = state
        .masks
        .read()
        .iter()
        .filter(|(name, _)| split_named(name).1.is_none())
        .map(|(name, m)| (name.clone(), m.width, m.height, m.transform, m.pitch, m.yaw))
        .collect();
    let mut found: Vec<(String, Vec<(&'static str, (f32, f32))>)> = Vec::new();
    for (name, w, h, t, pitch, yaw) in placed {
        let Some(parts) = parts_of(&name) else { continue };
        // A Puppet's Characters (each gets its own mask at its next scan)
        if !parts.character {
            refresh_figures(&name);
        }
        let points = PARTS
            .iter()
            .filter_map(|&part| {
                let &(cx, cy) = parts.centres.get(part)?;
                let (lx, ly) = (cx * w as f32 / parts.width.max(1.0), cy * h as f32 / parts.height.max(1.0));
                Some((part, crate::tracker::local_to_world(w, h, &t, pitch, yaw, lx, ly)))
            })
            .collect();
        found.push((name, points));
    }
    let mut hitboxes = state.hitboxes.write();
    hitboxes.retain(|name, _| split_named(name).1.is_none());
    for (name, points) in found {
        let Some(whole) = hitboxes.get(&name).copied() else { continue };
        for (part, (x, y)) in points {
            let mut hb = whole;
            hb.world_center_x = x;
            hb.world_center_y = y;
            hitboxes.insert(with_part(&name, Some(part)), hb);
        }
    }
}

// ---------------------------------------------------------------------------
// Puppet Characters: each its own mask

/// Whose each pixel of a Puppet's picture is: its own avatar, or one of the
/// Characters drawn in it (theater_puppet_figures)
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figures {
    /// The Characters' source names: figure 1, 2…
    pub characters: Vec<String>,
    map_width: u32,
    map_height: u32,
    /// A byte a pixel of the map, rows from the top: 0 nothing drawn, 255
    /// the avatar, k `characters[k - 1]`
    figure: Vec<u8>,
}

impl Figures {
    pub fn parse(json: &str) -> Option<Figures> {
        use base64::prelude::*;
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let characters: Vec<String> = v.get("characters")?.as_array()?.iter().filter_map(|c| c.as_str().map(String::from)).collect();
        let (map_width, map_height) = (v.get("map_width")?.as_u64()? as u32, v.get("map_height")?.as_u64()? as u32);
        let figure = BASE64_STANDARD.decode(v.get("figure")?.as_str()?).ok()?;
        (figure.len() == (map_width * map_height) as usize).then_some(Figures { characters, map_width, map_height, figure })
    }

    /// Whose the pixel (x, y) of a `width` x `height` picture of the
    /// Puppet is: 0 the Puppet, k the Character `characters[k - 1]`. A pixel
    /// the map has nothing at (blended hair, the edge of the smaller map) is
    /// the figure next to it.
    pub fn figure_at(&self, x: u32, y: u32, width: u32, height: u32) -> usize {
        let (w, h) = (self.map_width as i64, self.map_height as i64);
        let mx = (x as i64 * w / width.max(1) as i64).clamp(0, w - 1);
        let my = (y as i64 * h / height.max(1) as i64).clamp(0, h - 1);
        let at = |x: i64, y: i64| if x < 0 || y < 0 || x >= w || y >= h { 0 } else { self.figure[(y * w + x) as usize] };
        let mut v = at(mx, my);
        if v == 0 {
            v = [(0, -1), (-1, 0), (1, 0), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)].iter().map(|(dx, dy)| at(mx + dx, my + dy)).find(|&v| v != 0).unwrap_or(0);
        }
        if v == 255 || v as usize > self.characters.len() { 0 } else { v as usize }
    }
}

/// Each Puppet's Figures, while Characters are drawn in it (refresh_hitboxes)
static FIGURES: Mutex<Option<HashMap<String, std::sync::Arc<Figures>>>> = Mutex::new(None);
/// Each Character with a mask: its Puppet
static HOSTS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Asks Puppet `source` again whose its pixels are
fn refresh_figures(source: &str) {
    let found = crate::obs_procs::puppet_figures(source).and_then(|j| Figures::parse(&j)).filter(|f| !f.characters.is_empty());
    let mut all = FIGURES.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    match found {
        Some(f) => {
            all.insert(source.to_string(), std::sync::Arc::new(f));
        }
        None => {
            all.remove(source);
        }
    }
}

/// The Figures of the Puppet `source`, for its scan (none: no Character in
/// it, or not a Puppet). Never waits (the render thread scans).
pub fn figures_for_scan(source: &str) -> Option<std::sync::Arc<Figures>> {
    FIGURES.try_lock().ok()?.as_ref()?.get(source).cloned()
}

/// The Puppet `puppet`'s scan gave masks to `characters`: the Characters
/// that had one from it before and no longer do, whose masks go
pub fn note_characters(puppet: &str, characters: &[String]) -> Vec<String> {
    let mut hosts = HOSTS.lock().unwrap_or_else(|e| e.into_inner());
    let hosts = hosts.get_or_insert_with(HashMap::new);
    let gone: Vec<String> = hosts.iter().filter(|(c, h)| *h == puppet && !characters.contains(c)).map(|(c, _)| c.clone()).collect();
    for c in &gone {
        hosts.remove(c);
    }
    for c in characters {
        hosts.insert(c.clone(), puppet.to_string());
    }
    gone
}

/// The Characters drawn in the Puppet `puppet` now (targets of their own)
pub fn characters_in(puppet: &str) -> Vec<String> {
    FIGURES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|all| all.get(puppet)).map(|f| f.characters.clone()).unwrap_or_default()
}

/// The Puppet a Character target is drawn in (its scene item is the
/// Puppet's); None for anything else
pub fn host_of(target: &str) -> Option<String> {
    HOSTS.try_lock().ok()?.as_ref()?.get(split_named(target).0).cloned()
}

/// `Puppet:head` -> ("Puppet", Some("head")); `head` -> ("1", Some("head"))
/// (the avatar in slot 1); anything else -> (target, None)
pub fn split(target: &str) -> (&str, Option<&'static str>) {
    let part_named = |p: &str| PARTS.iter().copied().find(|k| k.eq_ignore_ascii_case(p.trim()));
    if let Some((base, part)) = target.rsplit_once(':') {
        if let Some(p) = part_named(part) {
            return (base.trim(), Some(p));
        }
    }
    if let Some(p) = part_named(target) {
        return ("1", Some(p));
    }
    (target, None)
}

/// Only `Source:part` -> ("Source", Some(part)), for the Studio's lists (a
/// bare part stays a name there)
pub fn split_named(target: &str) -> (&str, Option<&'static str>) {
    if let Some((base, part)) = target.rsplit_once(':') {
        if let Some(p) = PARTS.iter().copied().find(|k| k.eq_ignore_ascii_case(part.trim())) {
            return (base.trim(), Some(p));
        }
    }
    (target, None)
}

/// The source a target's reaction belongs to: a body part's source
/// ("Avatar:head" -> "Avatar", "head" -> slot 1's name); any other target
/// as it is
pub fn reaction_target(target: &str) -> String {
    let (base, part) = split(target);
    if part.is_none() {
        return target.to_string();
    }
    if let Ok(slot) = base.trim().parse::<usize>() {
        // try_read: this runs inside the physics step, which may hold it
        if let Some(name) = crate::state::get_state().target_slots.try_read().and_then(|s| s.get(&slot).cloned()) {
            return name;
        }
    }
    base.to_string()
}

/// A target naming `part` of `source` (none: the whole source)
pub fn with_part(source: &str, part: Option<&str>) -> String {
    match part {
        Some(p) => format!("{source}:{p}"),
        None => source.to_string(),
    }
}

/// A part's name in the Studio
pub fn label(part: &str) -> String {
    let words = part.replace('_', " ");
    let mut c = words.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Whether `source` is a Theater Puppet source (it has body parts)
pub fn is_puppet(source: &str) -> bool {
    parts_of(source).is_some()
}

/// A Puppet source's parts: its size and each part's centre, its pixels
#[derive(Clone, Debug, Default, PartialEq)]
struct Parts {
    width: f32,
    height: f32,
    centres: HashMap<String, (f32, f32)>,
    /// A Puppet Character's (its parts in its Puppet's picture)
    character: bool,
}

fn parse(json: &str) -> Option<Parts> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let f = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_f64()).map(|x| x as f32);
    let centres = v
        .get("parts")?
        .as_object()?
        .iter()
        .filter_map(|(name, b)| Some((name.clone(), (f(b, "cx")?, f(b, "cy")?))))
        .collect();
    Some(Parts { width: f(&v, "width")?, height: f(&v, "height")?, centres, character: v.get("in").is_some() })
}

static CACHE: Mutex<Option<HashMap<String, (Instant, Option<Parts>)>>> = Mutex::new(None);

/// `source`'s parts, asked of Puppet at most every FRESH (None: not a Puppet source)
fn parts_of(source: &str) -> Option<Parts> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((at, parts)) = cache.get(source) {
        // A source that isn't a Puppet is asked again less often
        if at.elapsed() < if parts.is_some() { FRESH } else { NOT_PUPPET_FRESH } {
            return parts.clone();
        }
    }
    let parts = crate::obs_procs::puppet_parts(source).and_then(|j| parse(&j));
    cache.insert(source.to_string(), (Instant::now(), parts.clone()));
    parts
}

/// A Puppet pixel as a pixel of the source's mask (the same unless sizes differ)
fn to_mask(mask: &CollisionMask, parts: &Parts, x: f32, y: f32) -> (f32, f32) {
    (x * mask.width as f32 / parts.width.max(1.0), y * mask.height as f32 / parts.height.max(1.0))
}

/// Where a throw at `target` aims when it names a body part: that part's
/// centre on the canvas. None for no part, or a part not in view.
pub fn aim(target: &str, slots: &HashMap<usize, String>, masks: &HashMap<String, CollisionMask>) -> Option<(f32, f32)> {
    let (base, part) = split(target);
    let part = part?;
    let (name, mask) = crate::resolve_target_mask(base, slots, masks)?;
    let parts = parts_of(name)?;
    let &(cx, cy) = parts.centres.get(part)?;
    let (lx, ly) = to_mask(mask, &parts, cx, cy);
    Some(mask.local_to_world(lx, ly))
}

/// The body part at canvas point (x, y) of `target`'s source, if it's a
/// Puppet source: (source name, part)
pub fn part_at(target: &str, slots: &HashMap<usize, String>, masks: &HashMap<String, CollisionMask>, x: f32, y: f32) -> Option<(String, String)> {
    let (base, _) = split(target);
    let (name, mask) = crate::resolve_target_mask(base, slots, masks)?;
    let parts = parts_of(name)?;
    let (lx, ly) = mask.world_to_local(x, y)?;
    // The mask's pixel as Puppet's
    let (px, py) = (lx * parts.width / mask.width.max(1) as f32, ly * parts.height / mask.height.max(1) as f32);
    let part = crate::obs_procs::puppet_part_at(name, px, py)?;
    Some((name.to_string(), part))
}

/// A throwable hit `target` at (x, y): announced on `theater_scene_impact`,
/// with the body part when the target is a Puppet source.
pub fn report_hit(target: &str, slots: &HashMap<usize, String>, masks: &HashMap<String, CollisionMask>, x: f32, y: f32, force: f32) {
    let (source, part) = match part_at(target, slots, masks, x, y) {
        Some(found) => found,
        None => {
            let (base, _) = split(target);
            let name = crate::resolve_target_mask(base, slots, masks).map(|(n, _)| n.to_string()).unwrap_or_else(|| base.to_string());
            (name, String::new())
        }
    };
    if !part.is_empty() {
        crate::obs_source::trust_log(&format!("[Trust Puppet] 🎯 Hit {source}'s {part} at ({x:.0}, {y:.0}), force {force:.1}"));
    }
    crate::obs_procs::emit_impact(&source, &part, x, y, force);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_gets_its_own_mask() {
        use base64::prelude::*;
        // A 4x2 map of an 8x4 Puppet: its avatar on the left (255), the
        // Character "Friend" (1) on the right, nothing in the middle column
        let map = [255u8, 0, 0, 1, 255, 0, 0, 1];
        let json = serde_json::json!({ "source": "P", "width": 8, "height": 4, "map_width": 4, "map_height": 2, "characters": ["Friend"], "figure": BASE64_STANDARD.encode(map) }).to_string();
        let f = Figures::parse(&json).unwrap();
        assert_eq!(f.characters, vec!["Friend".to_string()]);
        // Whose each pixel is; an empty map pixel takes the figure next to it
        assert_eq!(f.figure_at(0, 0, 8, 4), 0);
        assert_eq!(f.figure_at(7, 3, 8, 4), 1);
        assert_eq!(f.figure_at(2, 0, 8, 4), 0);
        assert_eq!(f.figure_at(5, 0, 8, 4), 1);
        // A whole opaque 8x4 picture: the Puppet's mask is only its own side
        let rgba = vec![255u8; 8 * 4 * 4];
        let t = crate::types::SourceTransform { pos_x: 0.0, pos_y: 0.0, scale_x: 1.0, scale_y: 1.0, rot_deg: 0.0, crop_left: 0, crop_top: 0, crop_right: 0, crop_bottom: 0 };
        let config = crate::types::TrackingConfig::default();
        let out = crate::tracker::scan_rgba_split(&rgba, 8, 4, 32, &t, 0.0, 0.0, &config, 2, |x, y| f.figure_at(x, y, 8, 4));
        assert_eq!(out.len(), 2);
        let (own, friend) = (&out[0], &out[1]);
        assert!(own.1.is_solid_local(0, 0) && !own.1.is_solid_local(7, 0));
        assert!(friend.1.is_solid_local(7, 0) && !friend.1.is_solid_local(0, 0));
        assert_eq!(own.0.mass + friend.0.mass, 32);
        assert!(friend.0.active && friend.0.world_center_x > own.0.world_center_x);
        // The same as the plain scan with one figure
        let whole = crate::tracker::scan_rgba_with_3d_transform(&rgba, 8, 4, 32, &t, 0.0, 0.0, &config);
        assert_eq!(whole.0.mass, 32);
        // A Character that stops being drawn loses its mask, once
        assert!(note_characters("P", &["Friend".to_string()]).is_empty());
        assert_eq!(host_of("Friend:head").as_deref(), Some("P"));
        assert_eq!(note_characters("P", &[]), vec!["Friend".to_string()]);
        assert_eq!(host_of("Friend"), None);
    }

    #[test]
    fn targets_name_parts() {
        assert_eq!(split("Puppet:head"), ("Puppet", Some("head")));
        assert_eq!(split("My Avatar : Left_Hand"), ("My Avatar", Some("left_hand")));
        assert_eq!(split("torso"), ("1", Some("torso")));
        assert_eq!(split("Avatar"), ("Avatar", None));
        // A colon that isn't a part stays in the name
        assert_eq!(split("Scene: Cam"), ("Scene: Cam", None));
        // The Studio's lists: only Source:part splits
        assert_eq!(split_named("head"), ("head", None));
        assert_eq!(split_named("🎭 Theater Puppet:right_foot"), ("🎭 Theater Puppet", Some("right_foot")));
        assert_eq!(with_part("🎭 Theater Puppet", Some("head")), "🎭 Theater Puppet:head");
        assert_eq!(with_part("Cam", None), "Cam");
        assert_eq!(label("left_hand"), "Left hand");
    }

    #[test]
    fn a_part_target_resolves_to_its_own_hitbox() {
        use crate::types::Hitbox;
        let whole = Hitbox { world_x: 0.0, world_y: 0.0, world_width: 1080.0, world_height: 1080.0, world_center_x: 540.0, world_center_y: 600.0, active: true, ..Hitbox::default() };
        let head = Hitbox { world_center_x: 541.0, world_center_y: 245.0, ..whole };
        let mut hitboxes = HashMap::new();
        hitboxes.insert("Avatar".to_string(), whole);
        hitboxes.insert("Avatar:head".to_string(), head);
        let mut slots = HashMap::new();
        slots.insert(1usize, "Avatar".to_string());
        // Named, and by slot 1
        for target in ["Avatar:head", "head", "1:head"] {
            let (name, hb) = crate::resolve_target_hitbox(target, &slots, &hitboxes).unwrap();
            assert_eq!((name, hb.world_center_y), ("Avatar:head", 245.0), "{target}");
        }
        // Its reaction is the source's
        assert_eq!(reaction_target("Avatar:head"), "Avatar");
        assert_eq!(reaction_target("Avatar"), "Avatar");
        assert_eq!(reaction_target("2"), "2");
        // A part not in view: the whole source
        let (name, hb) = crate::resolve_target_hitbox("Avatar:left_hand", &slots, &hitboxes).unwrap();
        assert_eq!((name, hb.world_center_y), ("Avatar", 600.0));
        // The whole source as before, and Random never picks a part
        assert_eq!(crate::resolve_target_hitbox("Avatar", &slots, &hitboxes).unwrap().0, "Avatar");
        for _ in 0..50 {
            assert_eq!(crate::resolve_target_hitbox("random", &slots, &hitboxes).unwrap().0, "Avatar");
        }
    }

    #[test]
    fn puppet_answers_are_read() {
        let json = r#"{"source":"Puppet","width":1080,"height":1080,"parts":{"head":{"x":320,"y":16,"w":440,"h":588,"cx":540.5,"cy":245.0,"pixels":78528}}}"#;
        let p = parse(json).unwrap();
        assert_eq!((p.width, p.height), (1080.0, 1080.0));
        assert_eq!(p.centres.get("head"), Some(&(540.5, 245.0)));
        assert!(parse("{}").is_none());
    }

    #[test]
    fn mask_points_go_both_ways() {
        let t = crate::types::SourceTransform { pos_x: 100.0, pos_y: 50.0, scale_x: 0.5, scale_y: 0.5, rot_deg: 20.0, ..Default::default() };
        let mask = CollisionMask::new(1080, 1080, t);
        let (wx, wy) = mask.local_to_world(540.0, 245.0);
        let (lx, ly) = mask.world_to_local(wx, wy).unwrap();
        assert!((lx - 540.0).abs() < 0.01 && (ly - 245.0).abs() < 0.01, "{lx}, {ly}");
        // The middle of the source is the middle of its box on the canvas
        let (mx, my) = mask.local_to_world(540.0, 540.0);
        assert!((mx - 370.0).abs() < 0.01 && (my - 320.0).abs() < 0.01, "{mx}, {my}");
    }
}

// ---------------------------------------------------------------------------
// 2D in 3D: a Puppet's points (a bolt from the palm) and its depth (the
// fingers in front of the bolt, the body behind it)

/// A Puppet point named `spec` ("Puppet:right_palm", or "right_palm" for the
/// first Puppet; any bone too: "Head", "LeftHandIndex4"…) on the canvas, and
/// how far it is from Puppet's camera (metres). None: no such Puppet or point.
pub fn point(spec: &str, slots: &HashMap<usize, String>, masks: &HashMap<String, CollisionMask>) -> Option<(f32, f32, f32)> {
    let (source, name) = spec.rsplit_once(':').unwrap_or(("", spec));
    let json = crate::obs_procs::puppet_points(source.trim())?;
    let v: serde_json::Value = serde_json::from_str(&json).ok()?;
    let real = v.get("source")?.as_str()?.to_string();
    let (w, h) = (v.get("width")?.as_f64()? as f32, v.get("height")?.as_f64()? as f32);
    // Its exact name, else the same name in other capitals ("root": a rig's "Root")
    let points = v.get("points")?.as_object()?;
    let name = name.trim();
    let p = points
        .get(name)
        .or_else(|| points.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, p)| p))?
        .as_array()?;
    let (px, py, depth) = (p.first()?.as_f64()? as f32, p.get(1)?.as_f64()? as f32, p.get(2)?.as_f64()? as f32);
    let place = placement(&real, slots, masks);
    let (x, y) = place(px / w.max(1.0), py / h.max(1.0));
    Some((x, y, depth))
}

/// The bones a reaction's `bone` setting names: 1 is the first (0: none). Each
/// with its name in the Studio and the bones it can be, the first there is
pub const REACTION_BONES: [(&str, &[&str]); 11] = [
    ("Head", &["Head"]),
    ("Neck", &["Neck", "Head"]),
    ("Chest", &["Spine2", "Spine1", "Spine"]),
    ("Hips", &["Hips"]),
    ("Left arm", &["LeftForeArm"]),
    ("Right arm", &["RightForeArm"]),
    ("Left hand", &["left_palm", "LeftHand"]),
    ("Right hand", &["right_palm", "RightHand"]),
    ("Left leg", &["LeftLeg"]),
    ("Right leg", &["RightLeg"]),
    ("Root", &["Root", "Hips"]),
];

/// The REACTION_BONES entry `which` of the Puppet source `source`, on its
/// picture: the bone and the place above it (turned with it), as fractions
/// across and down. None: no bone asked, or not a Puppet with it
pub fn reaction_bone(source: &str, which: f32) -> Option<[(f32, f32); 2]> {
    let (_, names) = REACTION_BONES.get((which.round() as i32 - 1).try_into().ok().filter(|_: &usize| !source.is_empty())?)?;
    bone_in(&crate::obs_procs::puppet_points(source)?, names)
}

fn bone_in(json: &str, names: &[&str]) -> Option<[(f32, f32); 2]> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let (w, h) = ((v.get("width")?.as_f64()? as f32).max(1.0), (v.get("height")?.as_f64()? as f32).max(1.0));
    let read = |list: &str, name: &str| {
        let p = v.get(list)?.get(name)?;
        Some((p.get(0)?.as_f64()? as f32 / w, p.get(1)?.as_f64()? as f32 / h))
    };
    names.iter().find_map(|name| {
        let at = read("points", name)?;
        // (A Puppet from before `ups`: followed, not turned)
        Some([at, read("ups", name).unwrap_or((at.0, at.1 - 0.1))])
    })
}

#[cfg(test)]
#[test]
fn a_reactions_bone_is_read() {
    let json = r#"{"source":"P","width":200,"height":100,"points":{"Spine1":[100.0,50.0,2.0],"Hips":[20.0,50.0,2.0]},"ups":{"Spine1":[110.0,50.0]}}"#;
    assert_eq!(bone_in(json, REACTION_BONES[2].1), Some([(0.5, 0.5), (0.55, 0.5)]));
    let [at, up] = bone_in(json, &["Hips"]).unwrap();
    assert!(at == (0.1, 0.5) && up.0 == 0.1 && up.1 < 0.5, "an older Puppet: upright");
    assert_eq!(bone_in(json, &["Head"]), None);
    assert_eq!(reaction_bone("P", 0.0), None);
}

/// Where a Puppet source's picture is on the canvas: (fraction across,
/// fraction down) of it to a canvas point. Its target mask's when it's a
/// target (exact, tilts too); else its place in the Studio (moved, sized,
/// turned); else the whole canvas (a full-screen source, the usual)
fn placement<'a>(source: &str, slots: &'a HashMap<usize, String>, masks: &'a HashMap<String, CollisionMask>) -> Box<dyn Fn(f32, f32) -> (f32, f32) + 'a> {
    if let Some((_, mask)) = crate::resolve_target_mask(source, slots, masks) {
        return Box::new(move |fx, fy| mask.local_to_world(fx * mask.width as f32, fy * mask.height as f32));
    }
    let placed = crate::state::get_state().studio_sources.read().iter().find(|s| s.name == source).map(|s| (s.x, s.y, s.width, s.height, s.roll));
    if let Some((x, y, w, h, roll)) = placed.filter(|p| p.2 > 0.0 && p.3 > 0.0) {
        let (c, s) = (roll.to_radians().cos(), roll.to_radians().sin());
        let (cx, cy) = (x + w * 0.5, y + h * 0.5);
        return Box::new(move |fx, fy| {
            let (lx, ly) = ((fx - 0.5) * w, (fy - 0.5) * h);
            (cx + lx * c - ly * s, cy + lx * s + ly * c)
        });
    }
    let (cw, ch) = crate::obs_source::get_obs_canvas_resolution();
    let (cw, ch) = (cw.max(1) as f32, ch.max(1) as f32);
    Box::new(move |fx, fy| (fx * cw, fy * ch))
}

/// The Puppet source a point names ("" the first one)
pub fn point_source(spec: &str) -> &str {
    spec.rsplit_once(':').map_or("", |(s, _)| s.trim())
}

/// A Puppet's depth, ready to test a canvas point against: its texture
/// (gs_texture_t*), and the canvas to its picture (u = dot((x, y, 1), to_u))
#[derive(Clone, Copy, Debug)]
pub struct DepthView {
    pub texture: usize,
    pub to_u: [f32; 3],
    pub to_v: [f32; 3],
}

/// `source`'s depth now (asking keeps Puppet drawing it); None until it's
/// drawn, or when it isn't a Puppet on screen. The graphics thread, this frame.
pub fn depth_view(source: &str, slots: &HashMap<usize, String>, masks: &HashMap<String, CollisionMask>) -> Option<DepthView> {
    let json = crate::obs_procs::puppet_depth(source)?;
    let v: serde_json::Value = serde_json::from_str(&json).ok()?;
    let texture = v.get("texture")?.as_u64()? as usize;
    if texture == 0 {
        return None;
    }
    let real = v.get("source")?.as_str()?.to_string();
    let place = placement(&real, slots, masks);
    affine_to_uv(place(0.0, 0.0), place(1.0, 0.0), place(0.0, 1.0)).map(|(to_u, to_v)| DepthView { texture, to_u, to_v })
}

/// The canvas to a picture whose corners are `o` (top left), `a` (top
/// right), `b` (bottom left) on it: u and v rows, (x, y, 1) dotted
fn affine_to_uv(o: (f32, f32), a: (f32, f32), b: (f32, f32)) -> Option<([f32; 3], [f32; 3])> {
    let (ux, uy) = (a.0 - o.0, a.1 - o.1);
    let (vx, vy) = (b.0 - o.0, b.1 - o.1);
    let det = ux * vy - uy * vx;
    if det.abs() < 1e-6 {
        return None;
    }
    // [u v] = inverse([U V]) (p - o)
    let (i00, i01, i10, i11) = (vy / det, -vx / det, -uy / det, ux / det);
    Some(([i00, i01, -(i00 * o.0 + i01 * o.1)], [i10, i11, -(i10 * o.0 + i11 * o.1)]))
}

#[cfg(test)]
mod depth_tests {
    use super::*;

    /// A picture at (100, 50), 400 x 200 on the canvas, turned or not: its
    /// corners and middle land on uv 0, 1 and 0.5
    #[test]
    fn the_canvas_maps_onto_the_puppets_picture() {
        let (u, v) = affine_to_uv((100.0, 50.0), (500.0, 50.0), (100.0, 250.0)).unwrap();
        let at = |x: f32, y: f32| (u[0] * x + u[1] * y + u[2], v[0] * x + v[1] * y + v[2]);
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4;
        assert!(near(at(100.0, 50.0), (0.0, 0.0)) && near(at(500.0, 250.0), (1.0, 1.0)) && near(at(300.0, 150.0), (0.5, 0.5)));
        // Turned a quarter: its top runs down the canvas
        let (u, v) = affine_to_uv((300.0, 100.0), (300.0, 500.0), (100.0, 100.0)).unwrap();
        let at = |x: f32, y: f32| (u[0] * x + u[1] * y + u[2], v[0] * x + v[1] * y + v[2]);
        assert!(near(at(300.0, 500.0), (1.0, 0.0)) && near(at(100.0, 100.0), (0.0, 1.0)));
    }

    /// A Puppet that isn't a target: its place in the Studio (here at
    /// (100, 50), 800 x 400, then turned a quarter) puts its points
    #[test]
    fn a_puppet_not_a_target_is_placed_as_in_the_studio() {
        let state = crate::state::get_state();
        let src = crate::StudioSource {
            scene: String::new(), name: "PlacedPuppetTest".into(), slot: 0, x: 100.0, y: 50.0, width: 800.0, height: 400.0,
            roll: 0.0, pitch: 0.0, yaw: 0.0, is_target: false, match_obs: false, is_visible: true, file_path: String::new(),
            default_x: 0.0, default_y: 0.0, default_width: 800.0, default_height: 400.0, default_roll: 0.0, mask_alpha: None, ignore: false,
        };
        state.studio_sources.write().push(src);
        let (slots, masks) = (HashMap::new(), HashMap::new());
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        {
            let place = placement("PlacedPuppetTest", &slots, &masks);
            assert!(near(place(0.0, 0.0), (100.0, 50.0)) && near(place(1.0, 1.0), (900.0, 450.0)) && near(place(0.5, 0.5), (500.0, 250.0)));
        }
        state.studio_sources.write().iter_mut().find(|s| s.name == "PlacedPuppetTest").unwrap().roll = 90.0;
        {
            let place = placement("PlacedPuppetTest", &slots, &masks);
            // Turned a quarter round its middle: its top right corner below the middle
            assert!(near(place(0.5, 0.5), (500.0, 250.0)) && near(place(1.0, 0.0), (700.0, 650.0)), "{:?}", place(1.0, 0.0));
        }
        state.studio_sources.write().retain(|s| s.name != "PlacedPuppetTest");
    }

    #[test]
    fn a_points_source_is_before_its_last_colon() {
        assert_eq!(point_source("Puppet:right_palm"), "Puppet");
        assert_eq!(point_source("right_palm"), "");
        assert_eq!(point_source("My: Puppet:Head"), "My: Puppet");
    }
}
