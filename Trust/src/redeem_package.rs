//! Redeem packages (.red): a zip of a redeem's settings (redeem.json) and
//! every file it needs — its custom script and the files that script names
//! (Lua, Rhai, pictures, sounds…), images, sounds, the water texture,
//! reaction scripts, a GLB prefab, and the Theater Puppet animations it plays
//! — so a redeem made on one PC works on another from that one file.
//! Importing unpacks it into its own folder in redeems/, after lua_shield has
//! checked its scripts; its animations go in Theater Puppet's library.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::lua_shield::LuaThreat;
use crate::studio_app::{RedeemConfig, RedeemItem};

/// The redeem's settings, inside a package
const SETTINGS: &str = "redeem.json";
/// The setting holding the custom redeem script's path
const SCRIPT_FIELD: &str = "customRedeemScript";
/// Settings holding a file's path, with the setting embedding that same file
/// as a data URI
const ASSET_FIELDS: &[(&str, Option<&str>)] = &[
    ("imageFilePath", Some("imageSrc")),
    ("startSoundPath", Some("startSound")),
    ("collisionSoundPath", Some("collisionSound")),
    ("contactSoundPath", Some("contactSound")),
    ("waterTexturePath", None),
];
/// Where a package keeps the Puppet animations its redeem plays
const ANIMATIONS: &str = "animations";
/// The setting listing them (package paths), read back on import
const ANIMATIONS_FIELD: &str = "theaterAnimations";
/// Settings whose text isn't looked through for files: names, and Puppet's
/// own (its GLB is handled apart)
const NOT_FILES: &[&str] = &["name", "target", "triggers", "wildcards", "puppet", "obsSource", ANIMATIONS_FIELD];
/// The files a full path in a script or a setting may bring along: pictures,
/// sounds and models, nothing that could be someone's documents
const MEDIA: &[&str] = &["mp3", "wav", "ogg", "flac", "aac", "m4a", "png", "jpg", "jpeg", "webp", "gif", "glb"];
/// Theater Puppet's procedure
const PUPPET_PROC: &str = "theater_puppet_command";

/// The most a package may unpack to (a zip can claim any size)
const MAX_UNPACKED: u64 = 512 * 1024 * 1024;
/// How far scripts naming scripts are followed
const MAX_SCRIPT_DEPTH: usize = 4;

#[derive(Debug)]
pub struct ExportReport {
    /// Files packed besides the settings
    pub files: usize,
    /// Files the redeem names that weren't found, so aren't in the package
    pub missing: Vec<String>,
}

/// An opened package, not unpacked yet.
#[derive(Debug)]
pub struct Package {
    pub settings: serde_json::Value,
    /// Each file's path in the package ("doom.lua", "filters/swirl.lua") and
    /// contents
    pub files: Vec<(String, Vec<u8>)>,
    /// Blocked calls in its scripts, with the script's path in the package
    pub threats: Vec<(String, LuaThreat)>,
}

/// Writes `config` and the files it needs to `out`, as a .red package. The
/// custom script goes at the package's root, and the files it names at the
/// same paths from it as from the Theater folder (see
/// custom_lua::localize_paths); every other file at the root.
pub fn export(config: &RedeemConfig, out: &Path) -> Result<ExportReport, String> {
    let clips = animation_clips(&serde_json::to_value(config).map_err(|e| e.to_string())?);
    let (files, avatars) = if clips.is_empty() { (Vec::new(), Vec::new()) } else { puppet_animation_files() };
    export_with(config, out, &files, &avatars)
}

/// The Puppet animations a redeem plays: its 🎭 Puppet action's, and its
/// impact reaction's
fn animation_clips(settings: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let puppet = settings.get("puppet");
    if puppet.and_then(|p| p.get("action")).and_then(|a| a.as_str()) == Some("animation")
        && puppet.and_then(|p| p.get("mode")).and_then(|m| m.as_str()) != Some("stop")
    {
        out.extend(text(settings, &["puppet", "clip"]));
    }
    if settings.pointer("/impactReactions/puppet_animation/enabled").and_then(|e| e.as_bool()) == Some(true) {
        out.extend(text(settings, &["impactReactions", "puppet_animation", "clip"]));
    }
    out.dedup();
    out
}

/// What the Puppets running say: (clip, the file it came from) for their
/// Animation folder's clips; and the clips that are part of their avatar
/// (its default animation: it travels with the avatar, not the redeem)
fn puppet_animation_files() -> (Vec<(String, PathBuf)>, Vec<String>) {
    let list = puppets().unwrap_or_default();
    let files: Vec<(String, PathBuf)> = list
        .iter()
        .flat_map(|p| p.get("animation_files").and_then(|a| a.as_array()).cloned().unwrap_or_default())
        .filter_map(|f| Some((f.get("clip")?.as_str()?.to_string(), PathBuf::from(f.get("file")?.as_str()?))))
        .collect();
    let avatars = list
        .iter()
        .flat_map(|p| p.get("animations").and_then(|a| a.as_array()).cloned().unwrap_or_default())
        .filter_map(|c| c.as_str().map(str::to_string))
        .filter(|c| !files.iter().any(|(f, _)| f == c))
        .collect();
    (files, avatars)
}

/// The Puppet sources (Puppet's `list`); None when Theater Puppet isn't loaded
pub(crate) fn puppets() -> Option<Vec<serde_json::Value>> {
    let out = crate::obs_procs::call_proc_json(PUPPET_PROC, r#"{"action":"list"}"#)?;
    let v: serde_json::Value = serde_json::from_str(&out).ok()?;
    Some(v.get("puppets").and_then(|p| p.as_array()).cloned().unwrap_or_default())
}

/// `export`, the Puppets' animation files given (clip, file), and the clips
/// that are part of their avatar
fn export_with(config: &RedeemConfig, out: &Path, animation_files: &[(String, PathBuf)], avatar_clips: &[String]) -> Result<ExportReport, String> {
    let mut settings = serde_json::to_value(config).map_err(|e| e.to_string())?;
    let mut files = Files::default();
    let mut missing = Vec::new();

    if let Some(raw) = text(&settings, &[SCRIPT_FIELD]) {
        match find_script(&raw) {
            Some(disk) => {
                let at = files.add_at_root(&disk);
                pack_named_files(&disk, &at, &mut files, &mut missing, 0);
                set_text(&mut settings, &[SCRIPT_FIELD], at);
            }
            None => missing.push(raw),
        }
    }

    for &(field, embedded) in ASSET_FIELDS {
        let raw = text(&settings, &[field]);
        // A sound only the settings still have (its file moved or deleted)
        // goes back to being a file
        if let (Some(key), None) = (embedded.filter(|_| field != "imageFilePath"), raw.as_deref().and_then(find_asset)) {
            if let Some((uri, bytes)) = text(&settings, &[key]).and_then(|uri| data_uri_bytes(&uri).map(|b| (uri, b))) {
                let name = raw.as_deref().and_then(|r| Path::new(r).file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| key.to_string());
                let at = files.add_bytes_at_root(&format!("{}.{}", file_stem_from(&name), crate::studio_app::sound_extension(&uri)), bytes);
                if let Some(map) = settings.as_object_mut() {
                    map.insert(field.to_string(), serde_json::Value::String(at));
                    map.remove(key);
                }
                continue;
            }
        }
        let Some(raw) = raw else { continue };
        match find_asset(&raw) {
            Some(disk) => {
                let at = files.add_at_root(&disk);
                set_text(&mut settings, &[field], at);
                if let (Some(embedded), Some(map)) = (embedded, settings.as_object_mut()) {
                    // The picture is in the settings too (as the file is now):
                    // it shows even where its file can't be read back. A
                    // sound's file travels alone
                    match (field == "imageFilePath").then(|| crate::studio_app::encode_file_path_to_data_uri(&disk)).flatten() {
                        Some(uri) => {
                            map.insert(embedded.to_string(), serde_json::Value::String(uri));
                        }
                        None => {
                            map.remove(embedded);
                        }
                    }
                }
            }
            // Still embedded in the settings, and travels that way
            None if embedded.is_some_and(|e| text(&settings, &[e]).is_some()) => {}
            None => missing.push(raw),
        }
    }

    // Reaction scripts: impactReactions.<reaction>.path
    let reactions: Vec<String> = settings
        .get("impactReactions")
        .and_then(|r| r.as_object())
        .map(|r| r.keys().cloned().collect())
        .unwrap_or_default();
    for reaction in reactions {
        let keys = ["impactReactions", reaction.as_str(), "path"];
        let Some(raw) = text(&settings, &keys) else { continue };
        match find_script(&raw) {
            Some(disk) => {
                let at = files.add_at_root(&disk);
                pack_named_files(&disk, &at, &mut files, &mut missing, 0);
                set_text(&mut settings, &keys, at);
            }
            None => missing.push(raw),
        }
    }

    // A GLB prefab: its GLB
    if settings.pointer("/puppet/action").and_then(|a| a.as_str()) == Some("prefab") {
        if let Some(raw) = text(&settings, &["puppet", "glb"]) {
            match find_asset(&raw) {
                Some(disk) => {
                    let at = files.add_at_root(&disk);
                    set_text(&mut settings, &["puppet", "glb"], at);
                }
                None => missing.push(raw),
            }
        }
    }

    // Any other setting naming a picture or a sound
    if let Some(map) = settings.as_object_mut() {
        for (key, value) in map.iter_mut() {
            let known = key == SCRIPT_FIELD || ASSET_FIELDS.iter().any(|(f, e)| key == f || e.is_some_and(|e| key == e));
            if !known && !NOT_FILES.contains(&key.as_str()) {
                pack_media(value, &mut files, &mut missing);
            }
        }
    }

    // The Puppet animations it plays: their files (the Animation folder's)
    let mut packed = Vec::new();
    for clip in animation_clips(&settings) {
        match animation_files.iter().find(|(c, f)| *c == clip && f.is_file()) {
            Some((_, disk)) => {
                let name = disk.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| format!("{clip}.glb"));
                let mut at = format!("{ANIMATIONS}/{name}");
                let mut n = 2;
                while files.has(&at) && !files.entries.iter().any(|(p, d)| *p == at && same_file(d, disk)) {
                    at = format!("{ANIMATIONS}/{n}-{name}");
                    n += 1;
                }
                files.add_at(&at, disk);
                packed.push(serde_json::Value::String(at));
            }
            // The avatar's default animation: it comes with the avatar
            None if avatar_clips.contains(&clip) => {}
            None => missing.push(format!("the animation \"{clip}\" (in no running Puppet's Animation folder, nor its avatar: is Puppet loaded?)")),
        }
    }
    if let Some(map) = settings.as_object_mut() {
        if packed.is_empty() {
            map.remove(ANIMATIONS_FIELD);
        } else {
            map.insert(ANIMATIONS_FIELD.to_string(), serde_json::Value::Array(packed));
        }
    }

    // Written aside first: a failed export doesn't leave half a package
    let mut part = out.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let written = write_zip(&part, &settings, &files).and_then(|()| {
        std::fs::rename(&part, out).map_err(|e| format!("Couldn't write {}: {}", out.display(), e))
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written?;
    Ok(ExportReport { files: files.entries.len(), missing })
}

/// Reads a .red package and checks its scripts (lua_shield::scan).
pub fn open(path: &Path) -> Result<Package, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Couldn't open {}: {}", path.display(), e))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("{} isn't a redeem package: {}", path.display(), e))?;
    let mut settings = None;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut unpacked = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        // A name like "../../x" would unpack outside the redeem's folder
        let at = entry
            .enclosed_name()
            .and_then(|p| package_path(&p.to_string_lossy()))
            .ok_or_else(|| format!("The package has a file that would land outside its folder: {}", entry.name()))?;
        let mut bytes = Vec::new();
        (&mut entry)
            .take(MAX_UNPACKED - unpacked + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Couldn't read {} in the package: {}", at, e))?;
        unpacked += bytes.len() as u64;
        if unpacked > MAX_UNPACKED {
            return Err(format!("The package unpacks to more than {} MB", MAX_UNPACKED / (1024 * 1024)));
        }
        files.push((at, bytes));
    }
    // Unzipped and zipped again, it may all be in a folder: the settings
    // nearest the root say which
    let is_settings = |at: &str| at.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(SETTINGS));
    let found = files
        .iter()
        .enumerate()
        .filter(|(_, (at, _))| is_settings(at) && !at.starts_with("__MACOSX/"))
        .min_by_key(|(_, (at, _))| at.matches('/').count())
        .map(|(i, _)| i);
    if let Some(i) = found {
        let (at, bytes) = files.remove(i);
        let folder = at[..at.len() - SETTINGS.len()].to_string();
        // (Some editors save a mark at the start of the text)
        let json = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
        settings = Some(serde_json::from_slice(json).map_err(|e| format!("Its {} doesn't read: {}", SETTINGS, e))?);
        files = files.into_iter().filter_map(|(at, b)| at.strip_prefix(folder.as_str()).map(|a| (a.to_string(), b))).collect();
    }
    let settings: serde_json::Value =
        settings.ok_or_else(|| format!("The package has no {}: it isn't a redeem", SETTINGS))?;
    serde_json::from_value::<RedeemConfig>(settings.clone())
        .map_err(|e| format!("Its {} isn't a redeem: {}", SETTINGS, e))?;
    let threats = files
        .iter()
        .filter(|(at, _)| at.to_lowercase().ends_with(".lua"))
        .flat_map(|(at, bytes)| {
            crate::lua_shield::scan(&String::from_utf8_lossy(bytes))
                .into_iter()
                .map(move |t| (at.clone(), t))
        })
        .collect();
    Ok(Package { settings, files, threats })
}

/// Adds `package` to the Studio's redeems, named after `name`; its Puppet
/// animations go in Puppet's library, which every Puppet plays (Puppet
/// Configuration → 🎬 Animations). Returns the redeem and what to tell.
pub fn install(package: &Package, name: &str) -> Result<(RedeemItem, Vec<String>), String> {
    let redeems = crate::studio_app::get_redeems_dir();
    let animations = packed_animations(&package.settings);
    let puppet_here = animations.is_empty() || puppets().is_some();
    // Without Puppet running, its library's folder: it reads it when it starts
    let library = crate::paths::config_dir().parent().unwrap_or(Path::new("")).join("theater-puppet").join(ANIMATIONS);
    let dirs = if puppet_here { Vec::new() } else { vec![library] };
    let (mut item, mut notes) = install_into(package, name, &redeems, &dirs)?;
    if puppet_here {
        let folder = redeems.join(Path::new(&item.filename).file_stem().unwrap_or_default());
        let mut renamed = false;
        for at in &animations {
            let args = serde_json::json!({ "action": "anim_add", "path": on_disk(&folder, at).to_string_lossy() });
            let (note, clips) = animation_added(at, crate::obs_procs::call_proc_json(PUPPET_PROC, &args.to_string()).as_deref());
            notes.push(note);
            if let Some((from, to)) = clips {
                renamed |= rename_clip(&mut item.config, &from, &to);
            }
        }
        if renamed {
            crate::studio_app::save_redeem_to_disk(&mut item)?;
        }
    } else {
        notes.push("Theater Puppet isn't loaded: it plays them once it is".to_string());
    }
    // Made for a Puppet source by name: its maker's
    if let (Some(source), Some(list)) = (text(&package.settings, &["puppet", "source"]), puppets()) {
        if !source.contains('{') && !list.iter().any(|p| p.get("source").and_then(|s| s.as_str()) == Some(source.as_str())) {
            notes.push(format!("⚠ it's for the Puppet source \"{source}\", which isn't here: pick yours in the redeem"));
        }
    }
    Ok((item, notes))
}

/// The package paths of the Puppet animations it brings
fn packed_animations(settings: &serde_json::Value) -> Vec<String> {
    settings
        .get(ANIMATIONS_FIELD)
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().and_then(package_path)).collect())
        .unwrap_or_default()
}

/// What Puppet's `anim_add` answered for the animation `at`: what to tell,
/// and (its clip's name, the name it goes by here) when the library had
/// another file of that name.
fn animation_added(at: &str, answer: Option<&str>) -> (String, Option<(String, String)>) {
    let file = at.rsplit('/').next().unwrap_or(at);
    let v: serde_json::Value = answer.and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
    if v.get("ok").and_then(|o| o.as_bool()) != Some(true) {
        let why = v.get("error").and_then(|e| e.as_str()).unwrap_or("Puppet didn't answer");
        return (format!("⚠ animation {file} not added to Puppet: {why}"), None);
    }
    // A DAE's clip is named after its file
    let stem = |f: &str| Path::new(f).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let added = v.get("file").and_then(|f| f.as_str()).unwrap_or(file);
    let renamed = file.to_lowercase().ends_with(".dae") && stem(added) != stem(file);
    (format!("Animation {added} added to Puppet"), renamed.then(|| (stem(file), stem(added))))
}

/// The redeem's animation `from` (its Puppet action's, its reaction's) made `to`
fn rename_clip(config: &mut RedeemConfig, from: &str, to: &str) -> bool {
    let reaction = config.impact_reactions.as_mut().and_then(|r| r.pointer_mut("/puppet_animation/clip"));
    let action = config.puppet.as_mut().and_then(|p| p.get_mut("clip"));
    let mut changed = false;
    for clip in [reaction, action].into_iter().flatten() {
        if clip.as_str() == Some(from) {
            *clip = serde_json::json!(to);
            changed = true;
        }
    }
    changed
}

/// Unpacks `package` as a new redeem named after `name` (made unique): its
/// files in `redeems/<name>/`, its settings in `redeems/<name>.json` pointing
/// at them; its Puppet animations copied into each of `animation_dirs` (a file
/// of that name already there and different is kept: noted).
fn install_into(package: &Package, name: &str, redeems: &Path, animation_dirs: &[PathBuf]) -> Result<(RedeemItem, Vec<String>), String> {
    std::fs::create_dir_all(redeems).map_err(|e| format!("Couldn't create {}: {}", redeems.display(), e))?;
    let stem = unique_stem(redeems, &file_stem_from(name));
    let folder = redeems.join(&stem);
    for (at, bytes) in &package.files {
        let dest = on_disk(&folder, at);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't create {}: {}", parent.display(), e))?;
        }
        std::fs::write(&dest, bytes).map_err(|e| format!("Couldn't write {}: {}", dest.display(), e))?;
    }

    // Paths into the package now name the unpacked files
    let unpacked = |raw: &str| -> Option<String> {
        let at = package_path(raw)?;
        package
            .files
            .iter()
            .any(|(p, _)| *p == at)
            .then(|| on_disk(&folder, &at).to_string_lossy().into_owned())
    };
    let mut settings = package.settings.clone();
    // The picture and sounds go in the settings straight from the package:
    // not read back from the files just written, which an antivirus may hold
    for &(field, embedded) in ASSET_FIELDS {
        let Some(key) = embedded else { continue };
        let Some(at) = text(&settings, &[field]).and_then(|raw| package_path(&raw)) else { continue };
        if let (Some((_, bytes)), Some(map)) = (package.files.iter().find(|(p, _)| *p == at), settings.as_object_mut()) {
            map.insert(key.to_string(), serde_json::Value::String(crate::studio_app::bytes_to_data_uri(Path::new(&at), bytes)));
        }
    }
    let mut fields: Vec<Vec<String>> = std::iter::once(SCRIPT_FIELD)
        .chain(ASSET_FIELDS.iter().map(|(f, _)| *f))
        .map(|f| vec![f.to_string()])
        .collect();
    fields.push(vec!["puppet".to_string(), "glb".to_string()]);
    if let Some(reactions) = settings.get("impactReactions").and_then(|r| r.as_object()) {
        fields.extend(reactions.keys().map(|r| vec!["impactReactions".to_string(), r.clone(), "path".to_string()]));
    }
    for keys in fields {
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        if let Some(full) = text(&settings, &keys).and_then(|raw| unpacked(&raw)) {
            set_text(&mut settings, &keys, full);
        }
    }

    if let Some(map) = settings.as_object_mut() {
        for (key, value) in map.iter_mut() {
            if !NOT_FILES.contains(&key.as_str()) {
                localize_media(value, &unpacked);
            }
        }
    }

    let mut notes = Vec::new();
    if let Some(script) = text(&settings, &[SCRIPT_FIELD]) {
        if let Some(why) = script_problem(Path::new(&script)) {
            notes.push(format!("⚠ its script can't run here: {why}"));
        }
    }
    for &(field, embedded) in ASSET_FIELDS {
        let Some(raw) = text(&settings, &[field]) else { continue };
        if find_asset(&raw).is_none() && !embedded.is_some_and(|e| text(&settings, &[e]).is_some()) {
            notes.push(format!("⚠ {} isn't in the package: choose that file again", raw.rsplit(['/', '\\']).next().unwrap_or(&raw)));
        }
    }

    // Its Puppet animations: where the Puppets look
    let wanted = packed_animations(&settings);
    for at in wanted {
        let Some((_, bytes)) = package.files.iter().find(|(p, _)| *p == at) else { continue };
        let name = at.rsplit('/').next().unwrap_or(&at).to_string();
        for dir in animation_dirs {
            let dest = dir.join(&name);
            match std::fs::read(&dest) {
                Ok(have) if have == *bytes => {}
                Ok(_) => notes.push(format!("{} is already there and different: kept yours", dest.display())),
                Err(_) => {
                    std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {}", dir.display(), e))?;
                    std::fs::write(&dest, bytes).map_err(|e| format!("Couldn't write {}: {}", dest.display(), e))?;
                    notes.push(format!("Animation {name} added to {}", dir.display()));
                }
            }
        }
    }
    if let Some(map) = settings.as_object_mut() {
        map.remove(ANIMATIONS_FIELD);
    }

    let mut config: RedeemConfig = serde_json::from_value(settings).map_err(|e| e.to_string())?;
    // Images and sounds are embedded in the settings too, as when redeems load
    fn embed(data: &mut Option<String>, path: &Option<String>) {
        if data.as_deref().unwrap_or("").is_empty() {
            if let Some(uri) = path.as_deref().and_then(crate::studio_app::resolve_and_encode_asset) {
                *data = Some(uri);
            }
        }
    }
    embed(&mut config.image_src, &config.image_file_path);
    embed(&mut config.start_sound, &config.start_sound_path);
    embed(&mut config.collision_sound, &config.collision_sound_path);
    embed(&mut config.contact_sound, &config.contact_sound_path);

    let filename = format!("{}.json", stem);
    let mut item = RedeemItem {
        path: redeems.join(&filename),
        filename,
        triggers_input: config.triggers.as_ref().map(|t| t.join(", ")).unwrap_or_default(),
        config,
        is_dirty: false,
    };
    crate::studio_app::save_redeem_to_disk(&mut item)?;
    Ok((item, notes))
}

/// What goes in a package besides its settings: each file's path in the
/// package and where it is on disk.
#[derive(Default)]
struct Files {
    entries: Vec<(String, PathBuf)>,
    /// What to write, by path in the package, for those that aren't their
    /// file on disk as it is
    contents: std::collections::HashMap<String, Vec<u8>>,
}

impl Files {
    fn has(&self, at: &str) -> bool {
        self.entries.iter().any(|(p, _)| p == at)
    }

    /// Packs `disk` at `at`. False if something is there already (this file,
    /// or another one).
    fn add_at(&mut self, at: &str, disk: &Path) -> bool {
        if self.has(at) {
            return false;
        }
        self.entries.push((at.to_string(), disk.to_path_buf()));
        true
    }

    /// Packs `disk` at the package's root under its own name, or 2-name,
    /// 3-name… when another file has it. Where it is in the package (where it
    /// already was, if it's in).
    fn add_at_root(&mut self, disk: &Path) -> String {
        if let Some((at, _)) = self.entries.iter().find(|(_, d)| same_file(d, disk)) {
            return at.clone();
        }
        let name = disk
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let at = self.free_at_root(&name);
        self.entries.push((at.clone(), disk.to_path_buf()));
        at
    }

    /// Packs `bytes` at the package's root as `name` (add_at_root's naming).
    fn add_bytes_at_root(&mut self, name: &str, bytes: Vec<u8>) -> String {
        if let Some((at, _)) = self.contents.iter().find(|(_, b)| **b == bytes) {
            return at.clone();
        }
        let at = self.free_at_root(name);
        self.entries.push((at.clone(), PathBuf::new()));
        self.contents.insert(at.clone(), bytes);
        at
    }

    fn free_at_root(&self, name: &str) -> String {
        let mut at = name.to_string();
        let mut n = 2;
        while at.eq_ignore_ascii_case(SETTINGS) || self.entries.iter().any(|(p, _)| p.eq_ignore_ascii_case(&at)) {
            at = format!("{}-{}", n, name);
            n += 1;
        }
        at
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The bytes of a base64 data URI
fn data_uri_bytes(uri: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let (head, data) = uri.split_once(";base64,")?;
    head.starts_with("data:").then_some(())?;
    base64::prelude::BASE64_STANDARD.decode(data.trim()).ok().filter(|b| !b.is_empty())
}

fn is_media(path: &str) -> bool {
    path.len() < 1024
        && !path.starts_with("data:")
        && !path.contains("://")
        && Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| MEDIA.contains(&e.to_lowercase().as_str()))
}

/// Packs the pictures and sounds `value` names, which then names them in the
/// package. A full path to no file is missing; another text may not be a file.
fn pack_media(value: &mut serde_json::Value, files: &mut Files, missing: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) if is_media(s) && !files.has(s) => match find_asset(s) {
            Some(disk) => *s = files.add_at_root(&disk),
            None if package_path(s).is_none() && !missing.contains(s) => missing.push(s.clone()),
            None => {}
        },
        serde_json::Value::Array(a) => a.iter_mut().for_each(|v| pack_media(v, files, missing)),
        serde_json::Value::Object(m) => m.values_mut().for_each(|v| pack_media(v, files, missing)),
        _ => {}
    }
}

/// pack_media's way back: names in the package become the unpacked files.
fn localize_media(value: &mut serde_json::Value, unpacked: &dyn Fn(&str) -> Option<String>) {
    match value {
        serde_json::Value::String(s) if is_media(s) => {
            if let Some(full) = unpacked(s) {
                *s = full;
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|v| localize_media(v, unpacked)),
        serde_json::Value::Object(m) => m.values_mut().for_each(|v| localize_media(v, unpacked)),
        _ => {}
    }
}

/// Why a custom redeem script can't run on this PC: not there, or it doesn't
/// compile (nothing of it is run).
fn script_problem(script: &Path) -> Option<String> {
    let found = find_script(&script.to_string_lossy());
    let name = script.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let Some(found) = found else { return Some(format!("{name} isn't in the package")) };
    let source = match std::fs::read_to_string(&found) {
        Ok(s) => s,
        Err(e) => return Some(format!("{name}: {e}")),
    };
    let checked = if crate::custom_lua::is_rhai_script(&found.to_string_lossy()) {
        crate::custom_rhai::check(&source)
    } else {
        crate::lua_shield::sandboxed_lua().and_then(|lua| lua.load(&source).into_function().map(|_| ())).map_err(|e| e.to_string())
    };
    checked.err().map(|e| format!("{name}: {e}"))
}

/// `source` with the full path `from` in quotes made `to`; None when it isn't
/// written there that way.
fn rewrite_path(source: &str, from: &str, to: &str) -> Option<String> {
    let mut out = source.to_string();
    for raw in [from.to_string(), from.replace('\\', "\\\\")] {
        for (open, close) in [("\"", "\""), ("'", "'"), ("`", "`"), ("[[", "]]")] {
            out = out.replace(&format!("{open}{raw}{close}"), &format!("{open}{to}{close}"));
        }
    }
    (out != source).then_some(out)
}

/// Packs the files `script` names (named_files), and the ones the scripts
/// among them name. `packed_at`: where the script is in the package. A
/// picture or sound it names by its full path goes at the package's root, and
/// the packed script names it there.
fn pack_named_files(script: &Path, packed_at: &str, files: &mut Files, missing: &mut Vec<String>, depth: usize) {
    let Ok(mut source) = std::fs::read_to_string(script) else { return };
    let script_dir = script.parent().unwrap_or(Path::new("")).to_path_buf();
    let rhai = script.extension().is_some_and(|e| e.eq_ignore_ascii_case("rhai"));
    let (literals, declared) = named_files(&source, rhai);
    let mut rewritten = false;
    let strings = if rhai { crate::custom_rhai::string_literals(&source) } else { crate::lua_shield::string_literals(&source) };
    for full in strings.into_iter().filter(|s| is_media(s) && Path::new(s).is_absolute()) {
        if !Path::new(&full).is_file() {
            if !missing.contains(&full) {
                missing.push(full);
            }
            continue;
        }
        let at = files.add_at_root(Path::new(&full));
        // (Written twice, the first rewrite did both)
        if let Some(new) = rewrite_path(&source, &full, &at) {
            source = new;
            rewritten = true;
        }
    }
    if rewritten {
        files.contents.insert(packed_at.to_string(), source.into_bytes());
    }
    let named = literals.into_iter().map(|n| (n, false)).chain(declared.into_iter().map(|n| (n, true)));
    for (name, is_declared) in named {
        let found = package_path(&name).and_then(|at| {
            [script_dir.join(&at), crate::paths::config_dir().join(&at), crate::paths::data_dir().join(&at)]
                .into_iter()
                .find(|p| p.is_file())
                .map(|disk| (at, disk))
        });
        match found {
            Some((at, disk)) => {
                let is_script = disk.extension().is_some_and(|e| e.eq_ignore_ascii_case("lua") || e.eq_ignore_ascii_case("rhai"));
                if files.add_at(&at, &disk) && is_script && depth < MAX_SCRIPT_DEPTH {
                    pack_named_files(&disk, &at, files, missing, depth + 1);
                }
            }
            // Only a string that looked like a file: nothing's missing
            None if !is_declared => {}
            None => missing.push(name),
        }
    }
}

/// Files a script names: its string literals that look like a relative path
/// to a file ("filters/swirl.lua"), and its `-- @asset <path>` lines (`//
/// @asset` in Rhai), for a file whose path the script builds instead of
/// writing out.
fn named_files(source: &str, rhai: bool) -> (Vec<String>, Vec<String>) {
    let literals = if rhai { crate::custom_rhai::string_literals(source) } else { crate::lua_shield::string_literals(source) };
    let literals = literals.into_iter().filter(|s| looks_like_file(s)).collect();
    let declared = source
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix(if rhai { "//" } else { "--" })?.trim().strip_prefix("@asset")?;
            rest.starts_with(char::is_whitespace).then(|| rest.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .collect();
    (literals, declared)
}

fn looks_like_file(s: &str) -> bool {
    let extension_ok = Path::new(s)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()));
    s.len() < 260 && !s.contains(['\n', '\r']) && !s.contains("://") && extension_ok && package_path(s).is_some()
}

/// `rel` as a path inside a package ("a/b.png"), or None for a path that
/// isn't relative or leaves ("C:\\x", "/x", "../x").
fn package_path(rel: &str) -> Option<String> {
    let rel = rel.trim().replace('\\', "/");
    if rel.starts_with('/') || rel.contains(':') {
        return None;
    }
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

fn on_disk(folder: &Path, at: &str) -> PathBuf {
    at.split('/').fold(folder.to_path_buf(), |path, part| path.join(part))
}

fn find_script(raw: &str) -> Option<PathBuf> {
    let found = PathBuf::from(crate::studio_app::resolve_script_path(raw));
    found.is_file().then_some(found)
}

fn find_asset(raw: &str) -> Option<PathBuf> {
    crate::paths::find_file(raw)
}

/// The non-empty text at `keys` in the settings.
fn text(settings: &serde_json::Value, keys: &[&str]) -> Option<String> {
    let mut value = settings;
    for key in keys {
        value = value.get(key)?;
    }
    value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn set_text(settings: &mut serde_json::Value, keys: &[&str], text: String) {
    let mut value = settings;
    for key in keys {
        match value.get_mut(key) {
            Some(v) => value = v,
            None => return,
        }
    }
    *value = serde_json::Value::String(text);
}

/// `name` made a file name: characters Windows refuses become _
pub fn file_stem_from(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let stem = stem.trim().trim_end_matches('.').trim();
    if stem.is_empty() { "imported_redeem".to_string() } else { stem.to_string() }
}

/// `stem`, or "stem (2)", "stem (3)"…: the first no redeem (or redeem
/// folder) in `redeems` has.
fn unique_stem(redeems: &Path, stem: &str) -> String {
    let taken = |s: &str| {
        redeems.join(s).exists()
            || ["json", "rdm"].iter().any(|ext| redeems.join(format!("{}.{}", s, ext)).exists())
    };
    let mut candidate = stem.to_string();
    let mut n = 2;
    while taken(&candidate) {
        candidate = format!("{} ({})", stem, n);
        n += 1;
    }
    candidate
}

fn write_zip(path: &Path, settings: &serde_json::Value, files: &Files) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("Couldn't create {}: {}", path.display(), e))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    zip.start_file(SETTINGS, options).map_err(|e| e.to_string())?;
    zip.write_all(&json).map_err(|e| e.to_string())?;
    for (at, disk) in &files.entries {
        let bytes = match files.contents.get(at) {
            Some(bytes) => bytes.clone(),
            None => std::fs::read(disk).map_err(|e| format!("Couldn't read {}: {}", disk.display(), e))?,
        };
        zip.start_file(at.as_str(), options).map_err(|e| e.to_string())?;
        zip.write_all(&bytes).map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trust_red_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1,
        8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89,
    ];

    #[test]
    fn a_rhai_script_names_its_files_and_its_comments_dont() {
        let src = "// it's the jar's \"old.png\"\n// @asset img/fill.png\nfn on_redeem(params) { trust::spawn_throwable(#{ image: \"img/jar_front.png\" }); }";
        let (literals, declared) = named_files(src, true);
        assert_eq!(literals, ["img/jar_front.png"]);
        assert_eq!(declared, ["img/fill.png"]);
        // Lua's `-- @asset` isn't a Rhai comment
        assert!(named_files("-- @asset x.png", true).1.is_empty());
    }

    #[test]
    fn package_paths_stay_inside() {
        assert_eq!(package_path("filters/swirl.lua").as_deref(), Some("filters/swirl.lua"));
        assert_eq!(package_path(".\\sounds\\boom.mp3").as_deref(), Some("sounds/boom.mp3"));
        for outside in ["../x.lua", "a/../../x.lua", "/etc/passwd", "C:\\Windows\\x.dll", "c:x.lua", "", "./"] {
            assert_eq!(package_path(outside), None, "{}", outside);
        }
    }

    #[test]
    fn export_packs_what_the_redeem_needs_and_import_unpacks_it() {
        let root = temp_dir("roundtrip");
        let src = root.join("src");
        write(
            &src.join("main.lua"),
            br#"-- @asset img/extra.png
function on_redeem(params)
    trust.trigger_reaction({ impactReactions = { custom_script = { enabled = true, path = "fx/glow.lua" } } })
    trust.play_sound("sounds/boom.mp3")
    trust.play_sound("not/here.mp3")
    os.execute("calc")
end
"#,
        );
        write(&src.join("fx/glow.lua"), b"shader_code = [[ ]]");
        write(&src.join("sounds/boom.mp3"), b"ID3");
        write(&src.join("img/extra.png"), PNG_1X1);
        write(&src.join("pics/pic.png"), PNG_1X1);

        let mut config = RedeemConfig::default();
        config.name = "Glow".into();
        config.redeem_type = "custom".into();
        config.custom_redeem_script = Some(src.join("main.lua").to_string_lossy().into_owned());
        config.image_file_path = Some(src.join("pics/pic.png").to_string_lossy().into_owned());
        config.image_src = Some("data:image/png;base64,AAAA".into());
        config.start_sound_path = Some(root.join("gone.ogg").to_string_lossy().into_owned());
        config.impact_reactions = Some(serde_json::json!({
            "custom_script": { "enabled": true, "path": src.join("fx/glow.lua").to_string_lossy() },
            "bounce": { "enabled": false }
        }));

        let out = root.join("Glow.red");
        let report = export(&config, &out).unwrap();
        assert_eq!(report.missing, [root.join("gone.ogg").to_string_lossy().into_owned()]);
        assert!(!root.join("Glow.red.part").exists());

        let package = open(&out).unwrap();
        let mut paths: Vec<&str> = package.files.iter().map(|(p, _)| p.as_str()).collect();
        paths.sort();
        assert_eq!(paths, ["fx/glow.lua", "img/extra.png", "main.lua", "pic.png", "sounds/boom.mp3"]);
        assert_eq!(report.files, 5);
        assert_eq!(package.settings["customRedeemScript"], "main.lua");
        assert_eq!(package.settings["imageFilePath"], "pic.png");
        // The image travels as a file, and in the settings as that file is now
        // (not the old copy they had)
        let uri = crate::studio_app::encode_file_path_to_data_uri(&src.join("pics/pic.png")).unwrap();
        assert_eq!(package.settings["imageSrc"], uri.as_str());
        // The reaction script is the file the script names: packed once
        assert_eq!(package.settings["impactReactions"]["custom_script"]["path"], "fx/glow.lua");
        let threats: Vec<(&str, &str)> = package.threats.iter().map(|(f, t)| (f.as_str(), t.call.as_str())).collect();
        assert_eq!(threats, [("main.lua", "os.execute")]);

        let redeems = root.join("redeems");
        let (item, _) = install_into(&package, "Glow", &redeems, &[]).unwrap();
        assert_eq!(item.filename, "Glow.json");
        assert!(redeems.join("Glow.json").is_file());
        let folder = redeems.join("Glow");
        let script = folder.join("main.lua");
        assert_eq!(item.config.custom_redeem_script.as_deref(), Some(script.to_string_lossy().as_ref()));
        assert!(folder.join("fx").join("glow.lua").is_file());
        assert!(folder.join("sounds").join("boom.mp3").is_file());
        let reaction = &item.config.impact_reactions.as_ref().unwrap()["custom_script"]["path"];
        assert!(Path::new(reaction.as_str().unwrap()).is_file(), "{}", reaction);
        assert!(item.config.image_src.as_deref().unwrap_or("").starts_with("data:image/png;base64,"));

        // Its picture's file gone from the package: the redeem has it still
        let mut lost = open(&out).unwrap();
        lost.files.retain(|(at, _)| at != "pic.png");
        let (bare, _) = install_into(&lost, "Bare", &redeems, &[]).unwrap();
        assert_eq!(bare.config.image_src.as_deref(), Some(uri.as_str()));

        // A second import doesn't replace the first
        let (again, _) = install_into(&package, "Glow", &redeems, &[]).unwrap();
        assert_eq!(again.filename, "Glow (2).json");
        assert!(redeems.join("Glow (2)").join("main.lua").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_puppet_redeem_brings_its_animations_and_prefab() {
        let root = temp_dir("puppet");
        let src = root.join("src");
        write(&src.join("anims/Knocked Out.glb"), b"glTF knocked");
        write(&src.join("anims/Wave.dae"), b"<COLLADA/>");
        write(&src.join("pie.glb"), b"glTF pie");
        let files = vec![
            ("Knocked Out".to_string(), src.join("anims/Knocked Out.glb")),
            ("Wave".to_string(), src.join("anims/Wave.dae")),
        ];

        // A prefab redeem whose reaction plays "Knocked Out"
        let mut config = RedeemConfig::default();
        config.name = "Pie".into();
        config.redeem_type = "puppet".into();
        config.puppet = Some(serde_json::json!({ "action": "prefab", "glb": src.join("pie.glb").to_string_lossy() }));
        config.impact_reactions = Some(serde_json::json!({ "puppet_animation": { "enabled": true, "clip": "Knocked Out", "timing": "impact" } }));
        let out = root.join("Pie.red");
        let report = export_with(&config, &out, &files, &[]).unwrap();
        assert!(report.missing.is_empty(), "{:?}", report.missing);
        let package = open(&out).unwrap();
        let mut paths: Vec<&str> = package.files.iter().map(|(p, _)| p.as_str()).collect();
        paths.sort();
        assert_eq!(paths, ["animations/Knocked Out.glb", "pie.glb"]);
        assert_eq!(package.settings["puppet"]["glb"], "pie.glb");

        // Imported: the prefab points at its unpacked GLB, the animation lands
        // in each Animation folder (one already has it, one has another file by that name)
        let (a, b, c) = (root.join("folderA"), root.join("folderB"), root.join("folderC"));
        write(&b.join("Knocked Out.glb"), b"glTF knocked");
        write(&c.join("Knocked Out.glb"), b"someone else's");
        let (item, notes) = install_into(&package, "Pie", &root.join("redeems"), &[a.clone(), b.clone(), c.clone()]).unwrap();
        println!("{notes:?}");
        let glb = item.config.puppet.as_ref().unwrap()["glb"].as_str().unwrap().to_string();
        assert!(Path::new(&glb).is_file() && glb.ends_with("pie.glb"), "{glb}");
        assert_eq!(std::fs::read(a.join("Knocked Out.glb")).unwrap(), b"glTF knocked");
        assert_eq!(std::fs::read(c.join("Knocked Out.glb")).unwrap(), b"someone else's", "another file of that name was replaced");
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(item.config.extra.get(ANIMATIONS_FIELD).is_none());

        // A Puppet action playing "Wave" (a DAE); one playing the avatar's own clip: noted missing
        let mut wave = RedeemConfig::default();
        wave.name = "Wave".into();
        wave.redeem_type = "puppet".into();
        wave.puppet = Some(serde_json::json!({ "action": "animation", "mode": "once", "clip": "Wave" }));
        let report = export_with(&wave, &root.join("Wave.red"), &files, &[]).unwrap();
        assert!(report.missing.is_empty());
        assert_eq!(open(&root.join("Wave.red")).unwrap().settings[ANIMATIONS_FIELD], serde_json::json!(["animations/Wave.dae"]));
        // The avatar's default animation: part of the avatar, not missing; a clip nowhere: missing
        wave.puppet = Some(serde_json::json!({ "action": "animation", "mode": "once", "clip": "Breathe" }));
        let report = export_with(&wave, &root.join("Own.red"), &files, &["Breathe".to_string()]).unwrap();
        assert!(report.missing.is_empty(), "{:?}", report.missing);
        assert!(open(&root.join("Own.red")).unwrap().settings.get(ANIMATIONS_FIELD).is_none());
        wave.puppet = Some(serde_json::json!({ "action": "animation", "mode": "once", "clip": "Gone Dance" }));
        let report = export_with(&wave, &root.join("Gone.red"), &files, &["Breathe".to_string()]).unwrap();
        assert_eq!(report.missing.len(), 1);
        assert!(report.missing[0].contains("Gone Dance"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn puppets_answer_about_an_animation_is_told() {
        let (note, renamed) = animation_added("animations/Knocked Out.dae", Some(r#"{"ok":true,"file":"Knocked Out.dae","clips":[]}"#));
        assert!(note.contains("added") && renamed.is_none(), "{note}");
        // Another "Knocked Out" was there: the redeem plays its own
        let (_, renamed) = animation_added("animations/Knocked Out.dae", Some(r#"{"ok":true,"file":"Knocked Out (2).dae","clips":[]}"#));
        let (from, to) = renamed.unwrap();
        let mut c = RedeemConfig::default();
        c.impact_reactions = Some(serde_json::json!({ "puppet_animation": { "enabled": true, "clip": "Knocked Out" } }));
        assert!(rename_clip(&mut c, &from, &to));
        assert_eq!(c.impact_reactions.unwrap()["puppet_animation"]["clip"], "Knocked Out (2)");
        assert!(animation_added("animations/x.dae", Some(r#"{"ok":false,"error":"no Hips bone"}"#)).0.contains("no Hips bone"));
        assert!(animation_added("animations/x.dae", None).0.starts_with('⚠'));
    }

    #[test]
    fn a_package_reaching_outside_its_folder_is_refused() {
        let root = temp_dir("zipslip");
        let evil = root.join("evil.red");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&evil).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(SETTINGS, options).unwrap();
        zip.write_all(br#"{"name":"Evil","type":"custom"}"#).unwrap();
        zip.start_file("../../outside.lua", options).unwrap();
        zip.write_all(b"-- boo").unwrap();
        zip.finish().unwrap();

        let err = open(&evil).unwrap_err();
        assert!(err.contains("outside its folder"), "{}", err);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A zip of these files
    fn zipped(to: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
        for (at, bytes) in entries {
            zip.start_file(*at, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn every_sound_comes_along() {
        let root = temp_dir("sounds");
        let src = root.join("src");
        for name in ["launch.mp3", "full.wav", "other.ogg"] {
            write(&src.join(name), name.as_bytes());
        }
        let full = |name: &str| src.join(name).to_string_lossy().into_owned();
        write(
            &src.join("main.rhai"),
            format!("fn on_redeem(params) {{ trust::play_sound(\"{}\"); trust::play_sound(\"{}\"); }}", full("full.wav").replace('\\', "\\\\"), full("gone.wav").replace('\\', "\\\\")).as_bytes(),
        );
        let mut config = RedeemConfig::default();
        config.redeem_type = "custom".into();
        config.custom_redeem_script = Some(full("main.rhai"));
        // Pasted with Windows' quotes
        config.start_sound_path = Some(format!("\"{}\"", full("launch.mp3")));
        config.extra.insert("sound".into(), serde_json::json!(full("other.ogg")));
        let out = root.join("S.red");
        let report = export(&config, &out).unwrap();
        assert_eq!(report.missing, [full("gone.wav")]);
        let package = open(&out).unwrap();
        // The script names its sound as packed, so it finds it on another PC
        let script = &package.files.iter().find(|(p, _)| p == "main.rhai").unwrap().1;
        assert!(String::from_utf8_lossy(script).contains("play_sound(\"full.wav\")"), "{}", String::from_utf8_lossy(script));

        std::fs::remove_dir_all(&src).unwrap();
        let (item, notes) = install_into(&package, "S", &root.join("redeems"), &[]).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let folder = root.join("redeems").join("S");
        assert_eq!(std::fs::read(folder.join("full.wav")).unwrap(), b"full.wav");
        assert_eq!(std::fs::read(item.config.extra["sound"].as_str().unwrap()).unwrap(), b"other.ogg");
        assert_eq!(data_uri_bytes(item.config.start_sound.as_deref().unwrap()).unwrap(), b"launch.mp3");

        // Its files gone, the settings still have the launch sound: a file again
        std::fs::remove_dir_all(&folder).unwrap();
        let mut left = item.config.clone();
        left.custom_redeem_script = None;
        left.extra.clear();
        left.redeem_type = "reaction".into();
        let report = export(&left, &out).unwrap();
        assert!(report.missing.is_empty(), "{:?}", report.missing);
        let package = open(&out).unwrap();
        assert_eq!(package.files, [("launch.mp3".to_string(), b"launch.mp3".to_vec())]);
        assert_eq!(package.settings["startSoundPath"], "launch.mp3");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_picture_only_in_the_package_is_drawn() {
        let root = temp_dir("picture");
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(7, 5, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        // As packages were before December 2026: the picture a file, nothing
        // in the settings
        let f = root.join("Anvil.red");
        zipped(&f, &[(SETTINGS, br#"{"name":"Anvil","type":"image","action":"drop","imageFilePath":"anvil.png"}"#), ("anvil.png", &png)]);
        let (item, notes) = install_into(&open(&f).unwrap(), "Anvil", &root.join("redeems"), &[]).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(data_uri_bytes(item.config.image_src.as_deref().unwrap()).unwrap(), png);
        // Its file gone since: thrown, it still has its picture
        std::fs::remove_dir_all(root.join("redeems").join("Anvil")).unwrap();
        let json = crate::studio_app::build_redeem_dispatch_json(&item.filename, &item.config).unwrap();
        let mut physics = crate::physics::PhysicsEngine::new();
        physics.next_redeem_id = 990_001;
        physics.spawn(serde_json::from_str(&json).unwrap(), 1920.0, 1080.0);
        let id = physics.throwables[0].redeem_id;
        let pixels = crate::physics::get_or_load_redeem_pixels_internal(id, Some(&physics.redeem_images), Some(&physics.id_to_redeem_key)).unwrap();
        assert_eq!((pixels.width, pixels.height), (7, 5));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn zipped_again_or_edited_it_still_opens() {
        let root = temp_dir("rezipped");
        let f = root.join("x.red");
        zipped(&f, &[("Frog/a.mp3", b"a"), ("__MACOSX/Frog/b", b"b"), ("Frog/Redeem.json", b"\xEF\xBB\xBF{\"name\":\"Frog\",\"startSoundPath\":\"a.mp3\"}")]);
        let package = open(&f).unwrap();
        assert_eq!(package.files, [("a.mp3".to_string(), b"a".to_vec())]);
        assert_eq!(package.settings["name"], "Frog");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn importing_says_what_wont_work() {
        let root = temp_dir("notes");
        let f = root.join("x.red");
        zipped(&f, &[
            (SETTINGS, br#"{"name":"X","type":"custom","customRedeemScript":"bad.rhai","startSoundPath":"C:\\theirs\\boom.mp3"}"#),
            ("bad.rhai", b"fn on_redeem(params) { let = ; }"),
        ]);
        let (item, notes) = install_into(&open(&f).unwrap(), "X", &root.join("redeems"), &[]).unwrap();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("bad.rhai") && notes[1].contains("boom.mp3"), "{notes:?}");
        assert_eq!(item.config.name, "X");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn not_a_redeem_is_refused() {
        let root = temp_dir("notredeem");
        let file = root.join("x.red");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
        zip.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"hi").unwrap();
        zip.finish().unwrap();
        assert!(open(&file).unwrap_err().contains("no redeem.json"));
        std::fs::write(&file, b"not a zip").unwrap();
        assert!(open(&file).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
